use super::*;

fn fixture() -> (tempfile::TempDir, RecoveryJob, RecoveryToolPaths) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let seven_zip = locate_seven_zip().expect("7-Zip required for checkpoint acceptance");
    let source = root.join("资料.txt");
    fs::write(&source, "恢复内容").unwrap();
    let archive = root.join("[测试分组] 加密归档.dll");
    create_encrypted_archive(&seven_zip, "-t7z", "正确密码", &archive, &source);
    let dictionary = root.join("字典.txt");
    fs::write(&dictionary, "错误一\n错误二\n错误三\n正确密码\n").unwrap();
    let job = RecoveryJob {
        archive_path: archive,
        output_directory: root.join("输出"),
        dictionary_path: dictionary,
        dictionary_count: 4,
        known_password: None,
        work_directory: root.join("临时工作"),
        checkpoint: Some(RecoveryCheckpointOptions {
            recursive: false,
            directory: root.join("断点"),
            resume_id: None,
            output_directory: None,
        }),
    };
    let tools = RecoveryToolPaths {
        seven_zip,
        hashcat: root.join("missing"),
        john_tools_directory: root.join("missing"),
        perl: root.join("missing"),
    };
    (directory, job, tools)
}

fn interrupt(job: &RecoveryJob, tools: &RecoveryToolPaths) -> RecoveryCheckpointInfo {
    let cancellation = CancellationToken::default();
    let outcome = recover_and_extract(job, tools, &cancellation, |update| {
        if update
            .dictionary_progress
            .is_some_and(|p| p.current_index == Some(3))
        {
            cancellation.cancel();
        }
    });
    assert!(
        matches!(outcome, Err(RecoveryError::Cancelled)),
        "{outcome:?}"
    );
    let items = list_recovery_checkpoints(&job.checkpoint.as_ref().unwrap().directory).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].completed_candidates, 2);
    assert!(!items[0].busy);
    items.into_iter().next().unwrap()
}

#[test]
fn checkpoint_resumes_after_last_verified_candidate_using_frozen_dictionary() {
    let (_directory, mut job, tools) = fixture();
    let info = interrupt(&job, &tools);
    fs::write(&job.dictionary_path, "后来修改的字典\n").unwrap();
    job.checkpoint.as_mut().unwrap().resume_id = Some(info.id);
    let mut first = None;
    let result = recover_and_extract_lazy(
        &job,
        &tools,
        &CancellationToken::default(),
        || panic!("resume must not export the current dictionary"),
        |update| {
            if let Some(index) = update.dictionary_progress.and_then(|p| p.current_index) {
                first.get_or_insert(index);
            }
        },
    )
    .unwrap();
    assert_eq!(first, Some(3));
    assert!(result.success);
    assert_eq!(
        fs::read_to_string(job.output_directory.join("资料.txt")).unwrap(),
        "恢复内容"
    );
    assert!(
        list_recovery_checkpoints(&job.checkpoint.unwrap().directory)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn checkpoint_rejects_changed_archive_and_dictionary_and_allows_explicit_deletion() {
    let (_directory, mut job, tools) = fixture();
    let info = interrupt(&job, &tools);
    job.checkpoint.as_mut().unwrap().resume_id = Some(info.id.clone());
    let original = fs::read(&job.archive_path).unwrap();
    let mut changed = original.clone();
    changed.extend_from_slice(b"changed");
    fs::write(&job.archive_path, changed).unwrap();
    let error =
        recover_and_extract(&job, &tools, &CancellationToken::default(), |_| {}).unwrap_err();
    assert!(error.to_string().contains("内容已经改变"), "{error}");
    fs::write(&job.archive_path, original).unwrap();
    let root = &job.checkpoint.as_ref().unwrap().directory;
    fs::write(root.join(&info.id).join("dictionary.txt"), "替换快照").unwrap();
    let error =
        recover_and_extract(&job, &tools, &CancellationToken::default(), |_| {}).unwrap_err();
    assert!(error.to_string().contains("字典快照"), "{error}");
    assert!(delete_recovery_checkpoint(root, "../unrelated").is_err());
    delete_recovery_checkpoint(root, &info.id).unwrap();
    assert!(list_recovery_checkpoints(root).unwrap().is_empty());
}

#[test]
fn checkpoint_cannot_be_deleted_or_resumed_while_worker_owns_it() {
    let (_directory, job, tools) = fixture();
    let root = &job.checkpoint.as_ref().unwrap().directory;
    let cancellation = CancellationToken::default();
    let mut checked = false;
    let _ = recover_and_extract(&job, &tools, &cancellation, |update| {
        if update.dictionary_progress.is_some() {
            let info = list_recovery_checkpoints(root).unwrap().pop().unwrap();
            assert!(info.busy);
            assert!(delete_recovery_checkpoint(root, &info.id).is_err());
            let mut resumed = job.clone();
            resumed.checkpoint.as_mut().unwrap().resume_id = Some(info.id);
            assert!(
                recover_and_extract(&resumed, &tools, &CancellationToken::default(), |_| {})
                    .is_err()
            );
            checked = true;
            cancellation.cancel();
        }
    });
    assert!(checked);
}

#[test]
fn checkpoint_is_removed_after_dictionary_exhaustion_and_known_password_success() {
    for known in [false, true] {
        let (_directory, mut job, tools) = fixture();
        if known {
            job.known_password = Some("正确密码".into());
        } else {
            fs::write(&job.dictionary_path, "错误一\n错误二\n错误三\n错误四\n").unwrap();
        }
        let result =
            recover_and_extract(&job, &tools, &CancellationToken::default(), |_| {}).unwrap();
        assert_eq!(result.success, known);
        assert!(
            list_recovery_checkpoints(&job.checkpoint.unwrap().directory)
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
#[ignore = "expands bundled real Hashcat/John and waits for native engine checkpoints"]
fn checkpoint_real_external_engines_resume_saved_search_state() {
    let resources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src-tauri/resources");
    let engines = tempfile::tempdir().unwrap();
    let manager =
        super::super::super::super::FullEngineBundleManager::new(&resources, engines.path());
    manager.install().unwrap();
    for john in [false, true] {
        let (_directory, mut job, mut tools) = fixture();
        // Perl's Windows glob adapter cannot read bracketed archive basenames.
        // Path compatibility is exercised by the CPU tests above; this case
        // must reach each actual external engine to validate its restore format.
        let engine_archive = _directory.path().join("encrypted.7z");
        fs::rename(&job.archive_path, &engine_archive).unwrap();
        job.archive_path = engine_archive;
        job.checkpoint.as_mut().unwrap().directory = _directory.path().join("checkpoints");
        tools.hashcat = if john {
            engines.path().join("missing")
        } else {
            manager.hashcat_executable()
        };
        tools.john_tools_directory = manager.john_tools_directory();
        tools.perl = manager.perl_executable();
        let mut dictionary = BufWriter::new(fs::File::create(&job.dictionary_path).unwrap());
        for index in 0..2_000_000 {
            writeln!(dictionary, "candidate-{index:08}").unwrap();
        }
        dictionary.flush().unwrap();
        job.dictionary_count = 2_000_000;
        let root = job.checkpoint.as_ref().unwrap().directory.clone();
        let engine = if john { "John" } else { "Hashcat" };
        for resumed in [false, true] {
            let cancellation = CancellationToken::default();
            let deadline = cancellation.clone();
            let (done, receiver) = std::sync::mpsc::channel::<()>();
            let watchdog = std::thread::spawn(move || {
                if receiver.recv_timeout(Duration::from_secs(180)).is_err() {
                    deadline.cancel();
                }
            });
            let mut saved = false;
            let mut resumed_event = false;
            let mut active = false;
            let mut last_phase = None;
            let mut last_restore_report = std::time::Instant::now();
            let outcome =
                recover_and_extract(&job, &tools, &cancellation, |update| {
                    if update.timing.is_some() {
                        return;
                    }
                    if last_phase != Some(update.phase) {
                        eprintln!("{engine} phase {:?}: {}", update.phase, update.message);
                        last_phase = Some(update.phase);
                    }
                    if update.phase == RecoveryPhase::Internal && !saved {
                        cancellation.cancel();
                    }
                    resumed_event |= update.message.contains(&format!("从 {engine} 已保存"));
                    active |= if john {
                        update.dictionary_progress.as_ref().is_some_and(|p| p.batch)
                    } else {
                        update
                            .hashcat_progress
                            .as_ref()
                            .is_some_and(|p| p.completed > 0)
                    };
                    if active
                        && let Ok(items) = list_recovery_checkpoints(&root)
                        && let Some(item) = items.first()
                    {
                        let work = root.join(&item.id).join("work");
                        let has_saved = fs::read_dir(work).unwrap().filter_map(Result::ok).any(
                            |entry| {
                                let path = entry.path();
                                if path.extension().is_some_and(|s| s == "restore")
                                    && last_restore_report.elapsed().as_secs() >= 15
                                {
                                    if let Ok(data) = fs::read(&path)
                                        && data.len() >= 296
                                    {
                                        eprintln!(
                                            "restore len={}, words={}, argc={}, active={active}",
                                            data.len(),
                                            u64::from_le_bytes(data[272..280].try_into().unwrap()),
                                            u32::from_le_bytes(data[280..284].try_into().unwrap())
                                        );
                                    }
                                    last_restore_report = std::time::Instant::now();
                                }
                                if john {
                                    path.extension().is_some_and(|s| s == "rec")
                                        && fs::read_to_string(&path).is_ok_and(|data| {
                                            let lines: Vec<_> = data.lines().collect();
                                            let Some(argc) = lines
                                                .get(1)
                                                .and_then(|line| line.parse::<usize>().ok())
                                            else {
                                                return false;
                                            };
                                            // recovery.c saves the checked-candidate counter as low/high hex words.
                                            lines.first() == Some(&"REC4")
                                                && [argc + 8, argc + 9].iter().any(|index| {
                                                    lines
                                                        .get(*index)
                                                        .and_then(|line| {
                                                            u64::from_str_radix(line, 16).ok()
                                                        })
                                                        .is_some_and(|count| count > 0)
                                                })
                                        })
                                } else {
                                    path.extension().is_some_and(|s| s == "restore")
                                        && fs::read(&path).is_ok_and(|data| {
                                            data.len() > 296
                                                && u64::from_le_bytes(
                                                    data[272..280].try_into().unwrap(),
                                                ) > 0
                                        })
                                }
                            },
                        );
                        if has_saved && (!resumed || resumed_event) {
                            saved = true;
                            cancellation.cancel();
                        }
                    }
                });
            let _ = done.send(());
            watchdog.join().unwrap();
            assert!(
                matches!(outcome, Err(RecoveryError::Cancelled)),
                "{engine}: {outcome:?}"
            );
            assert!(
                saved && active,
                "{engine} did not produce a usable checkpoint; resumed={resumed}, active={active}"
            );
            if resumed {
                assert!(resumed_event);
            }
            let info = list_recovery_checkpoints(&root).unwrap().pop().unwrap();
            if !resumed {
                let work = root.join(&info.id).join("work");
                let restore = fs::read_dir(&work)
                    .unwrap()
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .find(|path| {
                        path.extension()
                            .is_some_and(|ext| ext == if john { "rec" } else { "restore" })
                    })
                    .unwrap();
                assert!(restore.with_extension("last-checkpoint").is_file());
                fs::write(restore, b"interrupted native checkpoint write").unwrap();
            }
            job.checkpoint.as_mut().unwrap().resume_id = Some(info.id);
            eprintln!(
                "{engine}: actual native checkpoint {}",
                if resumed { "resumed" } else { "saved" }
            );
        }
    }
}

#[test]
fn checkpoint_nested_archive_retains_real_source_and_final_output_after_cancel() {
    let (directory, mut job, tools) = fixture();
    let outer = directory.path().join("外层归档.7z");
    run_seven_zip(
        &tools.seven_zip,
        &[
            "a",
            "-t7z",
            "-y",
            outer.to_str().unwrap(),
            job.archive_path.to_str().unwrap(),
        ],
    );
    job.archive_path = outer;
    let cancellation = CancellationToken::default();
    let result = recover_and_extract_recursive_lazy(
        &job,
        &tools,
        &cancellation,
        RecursiveRecoveryOptions::default(),
        None,
        || {
            Ok(RecoveryDictionary {
                path: job.dictionary_path.clone(),
                candidate_count: job.dictionary_count,
            })
        },
        |update| {
            if update.recursive_depth == Some(1)
                && update
                    .dictionary_progress
                    .is_some_and(|p| p.current_index == Some(3))
            {
                cancellation.cancel();
            }
        },
    )
    .unwrap();
    assert!(result.root.cancelled);
    let info = list_recovery_checkpoints(&job.checkpoint.as_ref().unwrap().directory)
        .unwrap()
        .pop()
        .unwrap();
    assert!(Path::new(&info.archive_path).is_file());
    assert!(!info.output_directory.contains("staging"));
    job.archive_path = info.archive_path.into();
    job.output_directory = info.output_directory.into();
    job.checkpoint.as_mut().unwrap().resume_id = Some(info.id);
    let resumed = recover_and_extract_lazy(
        &job,
        &tools,
        &CancellationToken::default(),
        || panic!("resume uses snapshot"),
        |_| {},
    )
    .unwrap();
    assert!(resumed.success);
    assert_eq!(
        fs::read_to_string(job.output_directory.join("资料.txt")).unwrap(),
        "恢复内容"
    );
}

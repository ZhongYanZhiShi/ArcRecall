use super::*;

fn tools(seven_zip: PathBuf) -> RecoveryToolPaths {
    RecoveryToolPaths {
        seven_zip,
        hashcat: "unused".into(),
        john_tools_directory: "unused".into(),
        perl: "unused".into(),
    }
}
fn job(archive: &Path, directory: &Path, name: &str) -> RecoveryJob {
    RecoveryJob {
        archive_path: archive.into(),
        output_directory: directory.join(format!("输出-{name}")),
        checkpoint: None,
        work_directory: directory.join(format!("工作-{name}")),
        dictionary_path: directory.join("unused.dict"),
        dictionary_count: 0,
        known_password: None,
    }
}
fn find_payload(directory: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            find_payload(&entry.path(), files);
        } else if entry.file_name() == "资料.txt" {
            files.push(entry.path());
        }
    }
}

#[test]
fn stream_and_tar_formats_detect_content_and_expand_nested_archives_without_dictionary() {
    let Some(seven_zip) = locate_seven_zip() else {
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let payload = root.join("资料.txt");
    fs::write(&payload, b"nested-format-contents").unwrap();
    let tar = root.join("嵌套归档.tar");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-ttar",
            "-y",
            tar.to_str().unwrap(),
            payload.to_str().unwrap(),
        ],
    );
    let tool_paths = tools(seven_zip.clone());
    for (kind, format) in [
        ("tar", ArchiveFormat::Tar),
        ("gzip", ArchiveFormat::Gzip),
        ("xz", ArchiveFormat::Xz),
    ] {
        let archive = root.join(format!("伪装-{kind}.dll"));
        if kind == "tar" {
            fs::copy(&tar, &archive).unwrap();
        } else {
            run_seven_zip(
                &seven_zip,
                &[
                    "a",
                    &format!("-t{kind}"),
                    "-y",
                    archive.to_str().unwrap(),
                    tar.to_str().unwrap(),
                ],
            );
        }
        assert_eq!(analyze_archive(&archive).unwrap().format, format);
        assert_eq!(detect_nested_archive_format(&archive).unwrap(), format);
        let current = job(&archive, root, kind);
        let result = recover_and_extract_recursive_lazy(
            &current,
            &tool_paths,
            &CancellationToken::default(),
            RecursiveRecoveryOptions::default(),
            None,
            || panic!("unencrypted formats must not request passwords"),
            |_| {},
        )
        .unwrap();
        assert!(result.root.success, "{}", result.root.message);
        assert_eq!(
            result.skipped_nested_archives, 0,
            "{kind}: {:?}",
            result.archive_issues
        );
        assert_eq!(result.extracted_nested_archives, u32::from(kind != "tar"));
        let mut files = Vec::new();
        find_payload(&current.output_directory, &mut files);
        assert_eq!(files.len(), 1);
        assert_eq!(fs::read(&files[0]).unwrap(), b"nested-format-contents");
        if kind != "tar" {
            let mut damaged = fs::read(&archive).unwrap();
            damaged.truncate(damaged.len() / 2);
            fs::write(&archive, damaged).unwrap();
            assert!(
                recover_and_extract_lazy(
                    &job(&archive, root, &format!("损坏-{kind}")),
                    &tool_paths,
                    &CancellationToken::default(),
                    || panic!("corruption must not trigger dictionary recovery"),
                    |_| {}
                )
                .is_err()
            );
        }
    }
    let mut fake = vec![b'x'; 512];
    fake[257..262].copy_from_slice(b"ustar");
    let fake_path = root.join("校验错误.tar");
    fs::write(&fake_path, fake).unwrap();
    assert!(detect_nested_archive_format(&fake_path).is_err());
}

fn vint(mut number: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let byte = (number & 0x7f) as u8;
        number >>= 7;
        bytes.push(byte | if number > 0 { 0x80 } else { 0 });
        if number == 0 {
            return bytes;
        }
    }
}
fn block5(kind: u8, flags: u64, fields: &[u8], data: &[u8]) -> Vec<u8> {
    let mut body = vec![kind];
    body.extend(vint(flags));
    if flags & 2 != 0 {
        body.extend(vint(data.len() as u64));
    }
    body.extend_from_slice(fields);
    let mut encoded = vint(body.len() as u64);
    encoded.extend(body);
    let mut result = test_crc32(&encoded).to_le_bytes().to_vec();
    result.extend(encoded);
    result.extend_from_slice(data);
    result
}
fn block3(kind: u8, flags: u16, fields: &[u8], data: &[u8]) -> Vec<u8> {
    let mut body = vec![kind];
    body.extend(flags.to_le_bytes());
    body.extend(((7 + fields.len()) as u16).to_le_bytes());
    body.extend_from_slice(fields);
    let mut result = (test_crc32(&body) as u16).to_le_bytes().to_vec();
    result.extend(body);
    result.extend_from_slice(data);
    result
}

// Small original stored-mode RAR fixtures, independently validated by real 7-Zip.
fn rar_volumes(directory: &Path, format: ArchiveFormat, old: bool) -> Vec<PathBuf> {
    let content = b"stored multipart archive payload";
    let mut paths = Vec::new();
    for (index, chunk) in content.chunks(11).enumerate() {
        let last = index == 2;
        let checksum = test_crc32(if last { content.as_slice() } else { chunk });
        let bytes = if format == ArchiveFormat::Rar5 {
            let mut bytes = RAR5_SIGNATURE.to_vec();
            let main_fields = if index == 0 {
                vec![1]
            } else {
                vec![3, index as u8]
            };
            bytes.extend(block5(1, 0, &main_fields, &[]));
            let mut fields = vec![4];
            fields.extend(vint(content.len() as u64));
            fields.extend(vint(0x20));
            fields.extend(checksum.to_le_bytes());
            fields.extend([0, 0]);
            fields.extend(vint(11));
            fields.extend(b"payload.txt");
            bytes.extend(block5(
                2,
                2 | if index > 0 { 8 } else { 0 } | if last { 0 } else { 16 },
                &fields,
                chunk,
            ));
            bytes.extend(block5(5, 0, &[u8::from(!last)], &[]));
            bytes
        } else {
            let mut bytes = b"Rar!\x1a\x07\0".to_vec();
            bytes.extend(block3(
                0x73,
                1 | if index == 0 { 0x100 } else { 0 } | if old { 0 } else { 0x10 },
                &[0; 6],
                &[],
            ));
            let mut fields = (chunk.len() as u32).to_le_bytes().to_vec();
            fields.extend((content.len() as u32).to_le_bytes());
            fields.push(2);
            fields.extend(checksum.to_le_bytes());
            fields.extend(0u32.to_le_bytes());
            fields.extend([20, 0x30]);
            fields.extend(11u16.to_le_bytes());
            fields.extend(0x20u32.to_le_bytes());
            fields.extend(b"payload.txt");
            bytes.extend(block3(
                0x74,
                0x8000 | if index > 0 { 1 } else { 0 } | if last { 0 } else { 2 },
                &fields,
                chunk,
            ));
            bytes.extend(block3(
                0x7b,
                8 | u16::from(!last),
                &(index as u16).to_le_bytes(),
                &[],
            ));
            bytes
        };
        let path = directory.join(if old {
            if index == 0 {
                "归档.rar".into()
            } else {
                format!("归档.r{:02}", index - 1)
            }
        } else {
            format!("[测试分组] 分卷.part{:02}.dll", index + 1)
        });
        fs::write(&path, bytes).unwrap();
        paths.push(path);
    }
    paths
}

#[test]
fn rar_sets_from_any_volume_preserve_order_and_extract_with_real_seven_zip() {
    let Some(seven_zip) = locate_seven_zip() else {
        return;
    };
    let tools = tools(seven_zip);
    for (format, old) in [
        (ArchiveFormat::Rar3, false),
        (ArchiveFormat::Rar3, true),
        (ArchiveFormat::Rar5, false),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let volumes = rar_volumes(directory.path(), format, old);
        let first = analyze_archive(&volumes[0]).unwrap();
        for volume in &volumes {
            let current = analyze_archive(volume).unwrap();
            assert_eq!(current.archive_path, first.archive_path);
            assert_eq!(current.volume_count, 3);
            assert_eq!(
                fingerprint_archive_sha256(&current).unwrap(),
                fingerprint_archive_sha256(&first).unwrap()
            );
        }
        let current = job(&volumes[2], directory.path(), "分卷");
        let result = recover_and_extract_lazy(
            &current,
            &tools,
            &CancellationToken::default(),
            || panic!("stored fixture is not encrypted"),
            |_| {},
        )
        .unwrap();
        assert!(result.success, "{}", result.message);
        assert_eq!(
            fs::read(current.output_directory.join("payload.txt")).unwrap(),
            b"stored multipart archive payload"
        );
        fs::remove_file(&volumes[2]).unwrap();
        assert!(
            analyze_archive(&volumes[0])
                .unwrap_err()
                .to_string()
                .contains("末尾")
        );
        fs::remove_file(&volumes[0]).unwrap();
        assert!(
            analyze_archive(&volumes[1])
                .unwrap_err()
                .to_string()
                .contains("首卷")
        );
    }
}

#[test]
fn rar_sets_reject_duplicate_numbers_swapped_parts_and_header_corruption() {
    let directory = tempfile::tempdir().unwrap();
    let volumes = rar_volumes(directory.path(), ArchiveFormat::Rar5, false);
    let duplicate = directory.path().join("[测试分组] 分卷.part1.dll");
    fs::copy(&volumes[0], &duplicate).unwrap();
    assert!(
        analyze_archive(&volumes[0])
            .unwrap_err()
            .to_string()
            .contains("重复")
    );
    fs::remove_file(duplicate).unwrap();
    let second = fs::read(&volumes[1]).unwrap();
    fs::copy(&volumes[2], &volumes[1]).unwrap();
    assert!(
        analyze_archive(&volumes[0])
            .unwrap_err()
            .to_string()
            .contains("卷内编号")
    );
    let mut damaged = second;
    damaged[8] ^= 1;
    fs::write(&volumes[1], damaged).unwrap();
    assert!(
        analyze_archive(&volumes[0])
            .unwrap_err()
            .to_string()
            .contains("校验")
    );
}

#[test]
fn nested_rar_set_is_scheduled_once_and_missing_volumes_remain_visible() {
    let Some(seven_zip) = locate_seven_zip() else {
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("输入");
    fs::create_dir(&source).unwrap();
    let volumes = rar_volumes(&source, ArchiveFormat::Rar5, false);
    let tools = tools(seven_zip.clone());
    for missing in [false, true] {
        if missing {
            fs::remove_file(&volumes[2]).unwrap();
        }
        let archive = directory.path().join(format!("外层-{missing}.7z"));
        run_seven_zip(
            &seven_zip,
            &[
                "a",
                "-t7z",
                "-y",
                archive.to_str().unwrap(),
                source.to_str().unwrap(),
            ],
        );
        let result = recover_and_extract_recursive_lazy(
            &job(&archive, directory.path(), &format!("嵌套-{missing}")),
            &tools,
            &CancellationToken::default(),
            RecursiveRecoveryOptions::default(),
            None,
            || panic!("unencrypted fixture"),
            |_| {},
        )
        .unwrap();
        assert!(result.root.success);
        if missing {
            assert_eq!(result.extracted_nested_archives, 0);
            assert!(
                !result.archive_issues.is_empty(),
                "missing volumes cannot silently disappear from nested results"
            );
        } else {
            assert_eq!(result.extracted_nested_archives, 1);
            assert_eq!(result.skipped_nested_archives, 0);
            assert!(result.archive_issues.is_empty());
        }
    }
}

#[test]
fn encrypted_rar_volumes_starting_new_files_recover_with_dictionary_and_full_set_verification() {
    let Some(seven_zip) = locate_seven_zip() else {
        return;
    };
    let tools = tools(seven_zip);
    for format in [ArchiveFormat::Rar3, ArchiveFormat::Rar5] {
        let directory = tempfile::tempdir().unwrap();
        let source: &[u8] = if format == ArchiveFormat::Rar3 {
            include_bytes!("../../../../tests/fixtures/rar/rar3-p0.rar")
        } else {
            include_bytes!("../../../../tests/fixtures/rar/rar5-p0-password.rar")
        };
        // Preserve the public fixture's encrypted file block and ciphertext,
        // only rebuilding its unencrypted filename CRC and volume envelopes.
        let mut at = if format == ArchiveFormat::Rar3 { 7 } else { 8 };
        let (block, header_size) = loop {
            let (kind, size, data_size) = if format == ArchiveFormat::Rar3 {
                let size = u16::from_le_bytes(source[at + 5..at + 7].try_into().unwrap()) as usize;
                let flags = u16::from_le_bytes(source[at + 3..at + 5].try_into().unwrap());
                (
                    source[at + 2],
                    size,
                    if flags & 0x8000 != 0 {
                        u32::from_le_bytes(source[at + 7..at + 11].try_into().unwrap()) as usize
                    } else {
                        0
                    },
                )
            } else {
                let mut cursor = at + 4;
                let size = read_fixture_vint(source, &mut cursor);
                let end = cursor + size;
                let kind = read_fixture_vint(source, &mut cursor) as u8;
                let flags = read_fixture_vint(source, &mut cursor);
                if flags & 1 != 0 {
                    read_fixture_vint(source, &mut cursor);
                }
                let data_size = if flags & 2 != 0 {
                    read_fixture_vint(source, &mut cursor)
                } else {
                    0
                };
                (kind, end - at, data_size)
            };
            if kind == 2 || kind == 0x74 {
                break (source[at..at + size + data_size].to_vec(), size);
            }
            at += size + data_size;
        };
        for index in 0..2 {
            let mut file = block.clone();
            let name: &[u8] = if format == ArchiveFormat::Rar3 {
                b"test.txt"
            } else {
                b"secret.txt"
            };
            let name_at = file[..header_size]
                .windows(name.len())
                .position(|value| value == name)
                .unwrap();
            file[name_at] = b'0' + index;
            let bytes = if format == ArchiveFormat::Rar3 {
                let checksum = test_crc32(&file[2..header_size]) as u16;
                file[..2].copy_from_slice(&checksum.to_le_bytes());
                let mut bytes = b"Rar!\x1a\x07\0".to_vec();
                bytes.extend(block3(
                    0x73,
                    1 | 0x10 | if index == 0 { 0x100 } else { 0 },
                    &[0; 6],
                    &[],
                ));
                bytes.extend(file);
                bytes.extend(block3(
                    0x7b,
                    8 | if index == 0 { 1 } else { 0 },
                    &(index as u16).to_le_bytes(),
                    &[],
                ));
                bytes
            } else {
                let checksum = test_crc32(&file[4..header_size]);
                file[..4].copy_from_slice(&checksum.to_le_bytes());
                let mut bytes = RAR5_SIGNATURE.to_vec();
                let fields = if index == 0 { vec![1] } else { vec![3, index] };
                bytes.extend(block5(1, 0, &fields, &[]));
                bytes.extend(file);
                bytes.extend(block5(5, 0, &[u8::from(index == 0)], &[]));
                bytes
            };
            fs::write(
                directory
                    .path()
                    .join(format!("加密归档.part{}.rar", index + 1)),
                bytes,
            )
            .unwrap();
        }
        let archive = directory.path().join("加密归档.part2.rar");
        assert_eq!(analyze_archive(&archive).unwrap().volume_count, 2);
        let mut current = job(&archive, directory.path(), "字典验证");
        current.dictionary_count = 2;
        fs::write(&current.dictionary_path, "incorrect\npassword\n").unwrap();
        let result =
            recover_and_extract(&current, &tools, &CancellationToken::default(), |_| {}).unwrap();
        assert!(result.success, "{}", result.message);
        assert_eq!(result.password.as_deref(), Some("password"));
        assert_eq!(fs::read_dir(&current.output_directory).unwrap().count(), 2);
    }
}

fn read_fixture_vint(bytes: &[u8], cursor: &mut usize) -> usize {
    let mut value = 0;
    for shift in (0..63).step_by(7) {
        let byte = bytes[*cursor];
        *cursor += 1;
        value |= ((byte & 127) as usize) << shift;
        if byte & 128 == 0 {
            return value;
        }
    }
    panic!("invalid fixture integer")
}

#[test]
fn standalone_numbered_encrypted_seven_zip_files_recover_preview_and_verify_independently() {
    let Some(seven_zip) = locate_seven_zip() else {
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let folder = directory.path().join("[测试分组] 中文目录");
    fs::create_dir(&folder).unwrap();
    let tool_paths = tools(seven_zip.clone());
    let cancel = CancellationToken::default();

    let specs = [
        (
            "01",
            "alpha-1",
            true,
            "内容-01.txt",
            b"payload-one".as_slice(),
        ),
        (
            "02",
            "beta-2",
            false,
            "内容-02.txt",
            b"payload-two".as_slice(),
        ),
        (
            "03",
            "gamma-3",
            true,
            "内容-03.txt",
            b"payload-three".as_slice(),
        ),
    ];
    let mut archives = Vec::new();
    for (suffix, password, encrypt_headers, entry_name, body) in specs {
        let source_dir = directory.path().join(format!("src-{suffix}"));
        fs::create_dir(&source_dir).unwrap();
        let payload = source_dir.join(entry_name);
        fs::write(&payload, body).unwrap();
        let temp_archive = directory.path().join(format!("temp-{suffix}.7z"));
        let pw_arg = format!("-p{password}");
        let mut args = vec!["a", "-t7z", &pw_arg, "-y"];
        if encrypt_headers {
            args.push("-mhe=on");
        }
        args.push(temp_archive.to_str().unwrap());
        args.push(payload.to_str().unwrap());
        run_seven_zip(&seven_zip, &args);
        let numbered = folder.join(format!("独立归档.{suffix}"));
        fs::copy(&temp_archive, &numbered).unwrap();
        archives.push(numbered);
    }

    for (index, (suffix, password, encrypt_headers, entry_name, body)) in specs.iter().enumerate() {
        let archive = &archives[index];
        let analysis = analyze_archive(archive).unwrap();
        assert_eq!(analysis.format, ArchiveFormat::SevenZip);
        assert_eq!(analysis.volume_count, 1);
        assert_eq!(analysis.seven_zip_single_volume_type_arg(), Some("-t7z"));

        let mut current = job(archive, directory.path(), &format!("独立-{suffix}"));
        if index == 0 {
            fs::write(&current.dictionary_path, format!("wrong\n{password}\n")).unwrap();
            current.dictionary_count = 2;
        } else {
            current.known_password = Some((*password).into());
        }
        let result = recover_and_extract(&current, &tool_paths, &cancel, |_| {}).unwrap();
        assert!(result.success, "{suffix}: {}", result.message);
        assert_eq!(result.password.as_deref(), Some(*password));
        assert_eq!(
            fs::read(current.output_directory.join(entry_name)).unwrap(),
            *body
        );
        assert_eq!(fs::read_dir(&current.output_directory).unwrap().count(), 1);

        let preview_work = directory.path().join(format!("preview-{suffix}"));
        fs::create_dir(&preview_work).unwrap();
        if *encrypt_headers {
            assert!(
                crate::tools::ArchivePreviewIndex::build(
                    archive,
                    Some("wrong-password"),
                    &seven_zip,
                    &preview_work,
                    &cancel,
                )
                .is_err(),
                "{suffix}: wrong password preview must not expose Split pseudo-entry"
            );
        }
        let index_view = crate::tools::ArchivePreviewIndex::build(
            archive,
            Some(password),
            &seven_zip,
            &preview_work,
            &cancel,
        )
        .unwrap();
        let listing = index_view
            .query(&crate::tools::ArchivePreviewQuery::default())
            .unwrap();
        assert_eq!(listing.total_entries, 1);
        assert_eq!(listing.entries[0].path, *entry_name);

        let action_work = directory.path().join(format!("action-{suffix}"));
        fs::create_dir(&action_work).unwrap();
        assert!(
            run_archive_action(
                &ArchiveActionRequest {
                    path: archive.clone(),
                    password: Some("wrong-password".into()),
                    selected_paths: None,
                    output_parent: None,
                },
                &seven_zip,
                &action_work,
                &cancel,
            )
            .is_err()
        );
        let check = run_archive_action(
            &ArchiveActionRequest {
                path: archive.clone(),
                password: Some((*password).into()),
                selected_paths: None,
                output_parent: None,
            },
            &seven_zip,
            &action_work,
            &cancel,
        )
        .unwrap();
        assert!(check.message.contains("通过"));

        let select_parent = directory.path().join(format!("select-{suffix}"));
        fs::create_dir(&select_parent).unwrap();
        let selected = run_archive_action(
            &ArchiveActionRequest {
                path: archive.clone(),
                password: Some((*password).into()),
                selected_paths: Some(vec![(*entry_name).into()]),
                output_parent: Some(select_parent),
            },
            &seven_zip,
            &action_work,
            &cancel,
        )
        .unwrap();
        let selected_dir = PathBuf::from(selected.output_directory.unwrap());
        assert_eq!(fs::read(selected_dir.join(entry_name)).unwrap(), *body);
    }
}

#[test]
fn solo_numbered_header_encrypted_seven_zip_never_false_passes_empty_password() {
    let Some(seven_zip) = locate_seven_zip() else {
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let payload = directory.path().join("机密.txt");
    fs::write(&payload, b"header-encrypted-solo-payload").unwrap();
    let created = directory.path().join("created.7z");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-t7z",
            "-psolo-secret",
            "-mhe=on",
            "-y",
            created.to_str().unwrap(),
            payload.to_str().unwrap(),
        ],
    );
    let solo = directory.path().join("单文件加密.01");
    fs::copy(&created, &solo).unwrap();
    let tool_paths = tools(seven_zip.clone());
    let cancel = CancellationToken::default();

    let analysis = analyze_archive(&solo).unwrap();
    assert_eq!(analysis.format, ArchiveFormat::SevenZip);
    assert_eq!(analysis.volume_count, 1);

    assert!(
        validate_archive_container(
            &solo,
            ArchiveFormat::SevenZip,
            analysis.seven_zip_single_volume_type_arg(),
            &tool_paths,
            &cancel,
        )
        .is_ok()
    );
    assert!(
        !verify_password(
            &solo,
            "",
            analysis.seven_zip_single_volume_type_arg(),
            &tool_paths,
            &cancel,
        )
        .unwrap(),
        "empty password must not pass on a solo .01 header-encrypted 7z"
    );

    let action_work = directory.path().join("action-solo");
    fs::create_dir(&action_work).unwrap();
    assert!(
        run_archive_action(
            &ArchiveActionRequest {
                path: solo.clone(),
                password: None,
                selected_paths: None,
                output_parent: None,
            },
            &seven_zip,
            &action_work,
            &cancel,
        )
        .is_err()
    );

    let mut current = job(&solo, directory.path(), "单文件字典");
    fs::write(&current.dictionary_path, "nope\nsolo-secret\n").unwrap();
    current.dictionary_count = 2;
    let result = recover_and_extract(&current, &tool_paths, &cancel, |_| {}).unwrap();
    assert!(result.success, "{}", result.message);
    assert_eq!(result.password.as_deref(), Some("solo-secret"));
    assert_eq!(
        fs::read(current.output_directory.join("机密.txt")).unwrap(),
        b"header-encrypted-solo-payload"
    );
}

#[test]
fn standalone_numbered_archives_across_formats_and_carriers_avoid_split_concatenation() {
    let Some(seven_zip) = locate_seven_zip() else {
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let tool_paths = tools(seven_zip.clone());
    let cancel = CancellationToken::default();

    let first_payload = directory.path().join("第一份.txt");
    let second_payload = directory.path().join("第二份.txt");
    fs::write(&first_payload, b"first-stream-only").unwrap();
    fs::write(&second_payload, b"second-stream-only").unwrap();

    // Unencrypted ZIP and TAR pairs named .01 and .02 stay independent.
    for (kind, format, stem) in [
        ("zip", ArchiveFormat::Zip, "独立zip"),
        ("tar", ArchiveFormat::Tar, "独立tar"),
    ] {
        let built_first = directory.path().join(format!("{stem}-1.tmp"));
        let built_second = directory.path().join(format!("{stem}-2.tmp"));
        run_seven_zip(
            &seven_zip,
            &[
                "a",
                &format!("-t{kind}"),
                "-y",
                built_first.to_str().unwrap(),
                first_payload.to_str().unwrap(),
            ],
        );
        run_seven_zip(
            &seven_zip,
            &[
                "a",
                &format!("-t{kind}"),
                "-y",
                built_second.to_str().unwrap(),
                second_payload.to_str().unwrap(),
            ],
        );
        let part1 = directory.path().join(format!("{stem}.01"));
        let part2 = directory.path().join(format!("{stem}.02"));
        fs::copy(&built_first, &part1).unwrap();
        fs::copy(&built_second, &part2).unwrap();

        let analysis = analyze_archive(&part1).unwrap();
        assert_eq!(analysis.format, format);
        assert_eq!(analysis.volume_count, 1);
        assert!(analysis.is_confirmed_standalone());

        let current = job(&part1, directory.path(), stem);
        let result = recover_and_extract_lazy(
            &current,
            &tool_paths,
            &cancel,
            || panic!("{kind} fixture is unencrypted"),
            |_| {},
        )
        .unwrap();
        assert!(result.success, "{kind}: {}", result.message);
        let extracted_files: Vec<_> = fs::read_dir(&current.output_directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(
            extracted_files.len(),
            1,
            "{kind}: expected single extracted output"
        );
        assert_eq!(
            fs::read(&extracted_files[0]).unwrap(),
            b"first-stream-only",
            "{kind}: .01 extraction must not concatenate .02"
        );
    }

    // Concatenable stream formats (GZIP / XZ):
    // - Solo `.01` (no numbered sibling) is confirmed standalone and uses `-tgzip`/`-txz`.
    // - Stream-boundary split `.001` + `.002` keeps Split enabled so both members extract.
    for (kind, format, stem) in [
        ("gzip", ArchiveFormat::Gzip, "流gzip"),
        ("xz", ArchiveFormat::Xz, "流xz"),
    ] {
        let built_first = directory.path().join(format!("{stem}-1.tmp"));
        let built_second = directory.path().join(format!("{stem}-2.tmp"));
        run_seven_zip(
            &seven_zip,
            &[
                "a",
                &format!("-t{kind}"),
                "-y",
                built_first.to_str().unwrap(),
                first_payload.to_str().unwrap(),
            ],
        );
        run_seven_zip(
            &seven_zip,
            &[
                "a",
                &format!("-t{kind}"),
                "-y",
                built_second.to_str().unwrap(),
                second_payload.to_str().unwrap(),
            ],
        );

        let solo = directory.path().join(format!("单文件{stem}.01"));
        fs::copy(&built_first, &solo).unwrap();
        let solo_analysis = analyze_archive(&solo).unwrap();
        assert_eq!(solo_analysis.format, format);
        assert!(solo_analysis.is_confirmed_standalone());
        let solo_job = job(&solo, directory.path(), &format!("单文件{stem}"));
        let solo_result = recover_and_extract_lazy(
            &solo_job,
            &tool_paths,
            &cancel,
            || panic!("{kind} solo fixture is unencrypted"),
            |_| {},
        )
        .unwrap();
        assert!(solo_result.success, "{kind} solo: {}", solo_result.message);
        let solo_files: Vec<_> = fs::read_dir(&solo_job.output_directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(solo_files.len(), 1);
        assert_eq!(fs::read(&solo_files[0]).unwrap(), b"first-stream-only");

        let split1 = directory.path().join(format!("分卷{stem}.001"));
        let split2 = directory.path().join(format!("分卷{stem}.002"));
        fs::copy(&built_first, &split1).unwrap();
        fs::copy(&built_second, &split2).unwrap();
        let split_analysis = analyze_archive(&split1).unwrap();
        assert_eq!(split_analysis.format, format);
        assert!(!split_analysis.is_confirmed_standalone());
        assert_eq!(split_analysis.seven_zip_single_volume_type_arg(), None);
        let split_job = job(&split1, directory.path(), &format!("分卷{stem}"));
        let split_result = recover_and_extract_lazy(
            &split_job,
            &tool_paths,
            &cancel,
            || panic!("{kind} split fixture is unencrypted"),
            |_| {},
        )
        .unwrap();
        assert!(
            split_result.success,
            "{kind} split: {}",
            split_result.message
        );
        let split_files: Vec<_> = fs::read_dir(&split_job.output_directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        assert_eq!(split_files.len(), 1);
        assert_eq!(
            fs::read(&split_files[0]).unwrap(),
            b"first-stream-onlysecond-stream-only",
            "{kind}: stream-boundary split must preserve both members"
        );
    }

    // Standalone RAR3 and RAR5 named .01 and .02.
    for (fixture, format, stem, expected_name) in [
        (
            include_bytes!("../../../../tests/fixtures/rar/rar3-p0.rar").as_slice(),
            ArchiveFormat::Rar3,
            "独立rar3",
            "test.txt",
        ),
        (
            include_bytes!("../../../../tests/fixtures/rar/rar5-p0-password.rar").as_slice(),
            ArchiveFormat::Rar5,
            "独立rar5",
            "secret.txt",
        ),
    ] {
        let part1 = directory.path().join(format!("{stem}.01"));
        let part2 = directory.path().join(format!("{stem}.02"));
        fs::write(&part1, fixture).unwrap();
        fs::write(&part2, fixture).unwrap();
        let analysis = analyze_archive(&part1).unwrap();
        assert_eq!(analysis.format, format);
        assert_eq!(analysis.volume_count, 1);

        let mut current = job(&part1, directory.path(), stem);
        current.known_password = Some("password".into());
        let result = recover_and_extract(&current, &tool_paths, &cancel, |_| {}).unwrap();
        assert!(result.success, "{stem}: {}", result.message);
        assert!(current.output_directory.join(expected_name).is_file());
    }

    // Carrier-prepended standalone 7z (PNG header + 7z) named .01 and .02.
    let plain_7z = directory.path().join("plain-carrier.7z");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-t7z",
            "-y",
            plain_7z.to_str().unwrap(),
            first_payload.to_str().unwrap(),
        ],
    );
    let mut carrier_bytes = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0d".to_vec();
    carrier_bytes.extend(fs::read(&plain_7z).unwrap());
    let carrier1 = directory.path().join("伪装载体.01");
    let carrier2 = directory.path().join("伪装载体.02");
    fs::write(&carrier1, &carrier_bytes).unwrap();
    fs::write(&carrier2, &carrier_bytes).unwrap();
    let analysis = analyze_archive(&carrier1).unwrap();
    assert_eq!(analysis.format, ArchiveFormat::SevenZip);
    assert_eq!(analysis.volume_count, 1);
    let current = job(&carrier1, directory.path(), "载体");
    let result = recover_and_extract_lazy(
        &current,
        &tool_paths,
        &cancel,
        || panic!("carrier fixture is unencrypted"),
        |_| {},
    )
    .unwrap();
    assert!(result.success, "{}", result.message);
    assert_eq!(
        fs::read(current.output_directory.join("第一份.txt")).unwrap(),
        b"first-stream-only"
    );
}

#[test]
fn real_two_part_numeric_seven_zip_split_still_extracts_as_split() {
    let Some(seven_zip) = locate_seven_zip() else {
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let payload = directory.path().join("分卷内容.bin");
    let body: Vec<u8> = (0..4096).map(|index| (index % 251) as u8).collect();
    fs::write(&payload, &body).unwrap();
    let whole = directory.path().join("whole.7z");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-t7z",
            "-psplit-pw",
            "-mhe=on",
            "-y",
            whole.to_str().unwrap(),
            payload.to_str().unwrap(),
        ],
    );
    let raw = fs::read(&whole).unwrap();
    let mid = raw.len() / 2;
    let first = directory.path().join("真实分卷.01");
    let second = directory.path().join("真实分卷.02");
    fs::write(&first, &raw[..mid]).unwrap();
    fs::write(&second, &raw[mid..]).unwrap();

    let analysis = analyze_archive(&first).unwrap();
    assert_eq!(analysis.format, ArchiveFormat::SevenZip);
    assert_eq!(analysis.volume_count, 2);
    assert_eq!(analysis.seven_zip_single_volume_type_arg(), None);

    let tool_paths = tools(seven_zip.clone());
    let cancel = CancellationToken::default();
    let mut current = job(&first, directory.path(), "真实分卷");
    current.known_password = Some("split-pw".into());
    let result = recover_and_extract(&current, &tool_paths, &cancel, |_| {}).unwrap();
    assert!(result.success, "{}", result.message);
    assert_eq!(
        fs::read(current.output_directory.join("分卷内容.bin")).unwrap(),
        body
    );

    let action_work = directory.path().join("action-split");
    fs::create_dir(&action_work).unwrap();
    assert!(
        run_archive_action(
            &ArchiveActionRequest {
                path: first.clone(),
                password: Some("split-pw".into()),
                selected_paths: None,
                output_parent: None,
            },
            &seven_zip,
            &action_work,
            &cancel,
        )
        .is_ok()
    );

    let preview_work = directory.path().join("preview-split");
    fs::create_dir(&preview_work).unwrap();
    assert!(
        crate::tools::ArchivePreviewIndex::build(
            &first,
            Some("wrong-pw"),
            &seven_zip,
            &preview_work,
            &cancel,
        )
        .is_err(),
        "wrong password preview on stemless encrypted split must not expose raw Split"
    );
    let preview = crate::tools::ArchivePreviewIndex::build(
        &first,
        Some("split-pw"),
        &seven_zip,
        &preview_work,
        &cancel,
    )
    .unwrap()
    .query(&crate::tools::ArchivePreviewQuery::default())
    .unwrap();
    assert_eq!(preview.total_entries, 1);
    assert_eq!(preview.entries[0].path, "分卷内容.bin");
    assert_eq!(preview.total_bytes, body.len() as u64);

    let select_parent = directory.path().join("select-split");
    fs::create_dir(&select_parent).unwrap();
    let selected = run_archive_action(
        &ArchiveActionRequest {
            path: first.clone(),
            password: Some("split-pw".into()),
            selected_paths: Some(vec!["分卷内容.bin".into()]),
            output_parent: Some(select_parent),
        },
        &seven_zip,
        &action_work,
        &cancel,
    )
    .unwrap();
    let selected_dir = PathBuf::from(selected.output_directory.unwrap());
    assert_eq!(fs::read(selected_dir.join("分卷内容.bin")).unwrap(), body);
}

#[test]
fn stemless_numeric_zip_split_extracts_previews_and_verifies_via_split_handler() {
    let Some(seven_zip) = locate_seven_zip() else {
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let payload = directory.path().join("长数据.bin");
    let body: Vec<u8> = (0..8192).map(|index| ((index * 17) % 251) as u8).collect();
    fs::write(&payload, &body).unwrap();
    let whole = directory.path().join("whole.zip");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-tzip",
            "-mx=0",
            "-y",
            whole.to_str().unwrap(),
            payload.to_str().unwrap(),
        ],
    );
    let raw = fs::read(&whole).unwrap();
    let chunk = raw.len().div_ceil(4);
    let mut parts = Vec::new();
    for (index, slice) in raw.chunks(chunk).enumerate() {
        let part = directory.path().join(format!("字节分卷.{:03}", index + 1));
        fs::write(&part, slice).unwrap();
        parts.push(part);
    }
    assert_eq!(parts.len(), 4);

    let first = &parts[0];
    let analysis = analyze_archive(first).unwrap();
    assert_eq!(analysis.format, ArchiveFormat::Zip);
    assert!(!analysis.is_confirmed_standalone());
    assert_eq!(analysis.seven_zip_single_volume_type_arg(), None);

    let tool_paths = tools(seven_zip.clone());
    let cancel = CancellationToken::default();
    let current = job(first, directory.path(), "无主干分卷");
    let result = recover_and_extract_lazy(
        &current,
        &tool_paths,
        &cancel,
        || panic!("unencrypted zip split must not request dictionary"),
        |_| {},
    )
    .unwrap();
    assert!(result.success, "{}", result.message);
    assert_eq!(
        fs::read(current.output_directory.join("长数据.bin")).unwrap(),
        body
    );

    let preview_work = directory.path().join("preview-stemless");
    fs::create_dir(&preview_work).unwrap();
    let preview =
        crate::tools::ArchivePreviewIndex::build(first, None, &seven_zip, &preview_work, &cancel)
            .unwrap()
            .query(&crate::tools::ArchivePreviewQuery::default())
            .unwrap();
    assert_eq!(preview.total_entries, 1);
    assert_eq!(preview.entries[0].path, "长数据.bin");
    assert_eq!(preview.total_bytes, body.len() as u64);

    let action_work = directory.path().join("action-stemless");
    fs::create_dir(&action_work).unwrap();
    assert!(
        run_archive_action(
            &ArchiveActionRequest {
                path: first.clone(),
                password: None,
                selected_paths: None,
                output_parent: None,
            },
            &seven_zip,
            &action_work,
            &cancel,
        )
        .is_ok()
    );
    let select_parent = directory.path().join("select-stemless");
    fs::create_dir(&select_parent).unwrap();
    let selected = run_archive_action(
        &ArchiveActionRequest {
            path: first.clone(),
            password: None,
            selected_paths: Some(vec!["长数据.bin".into()]),
            output_parent: Some(select_parent),
        },
        &seven_zip,
        &action_work,
        &cancel,
    )
    .unwrap();
    let selected_dir = PathBuf::from(selected.output_directory.unwrap());
    assert_eq!(fs::read(selected_dir.join("长数据.bin")).unwrap(), body);
}

#[test]
fn entry_boundary_tar_split_and_embedded_stored_zip_split_stay_multi_volume() {
    let Some(seven_zip) = locate_seven_zip() else {
        return;
    };
    let directory = tempfile::tempdir().unwrap();
    let tool_paths = tools(seven_zip.clone());
    let cancel = CancellationToken::default();

    // 1. Byte-split TAR whose first part ends right at an entry boundary (no zero end blocks).
    let tar_src = directory.path().join("tar-src");
    fs::create_dir(&tar_src).unwrap();
    fs::write(tar_src.join("第一条.txt"), b"tar-entry-one").unwrap();
    fs::write(tar_src.join("第二条.txt"), b"tar-entry-two").unwrap();
    let whole_tar = directory.path().join("whole.tar");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-ttar",
            "-y",
            whole_tar.to_str().unwrap(),
            tar_src.join("第一条.txt").to_str().unwrap(),
            tar_src.join("第二条.txt").to_str().unwrap(),
        ],
    );
    let tar_bytes = fs::read(&whole_tar).unwrap();
    // 512-byte header + 512-byte padded payload = exact boundary after first entry.
    let tar_part1 = directory.path().join("分卷tar.001");
    let tar_part2 = directory.path().join("分卷tar.002");
    fs::write(&tar_part1, &tar_bytes[..1024]).unwrap();
    fs::write(&tar_part2, &tar_bytes[1024..]).unwrap();

    let tar_analysis = analyze_archive(&tar_part1).unwrap();
    assert_eq!(tar_analysis.format, ArchiveFormat::Tar);
    assert!(!tar_analysis.is_confirmed_standalone());
    assert_eq!(tar_analysis.seven_zip_single_volume_type_arg(), None);
    // Selecting the tail volume `.002` must keep it associated with `.001`.
    assert!(
        !analyze_archive(&tar_part2)
            .unwrap()
            .is_confirmed_standalone()
    );
    let tar_diag = crate::tools::volume_diagnostics::diagnose_volumes(&tar_part2).unwrap();
    assert_eq!(
        tar_diag.primary_path,
        path_for_display(&tar_part1.canonicalize().unwrap())
    );
    let tar_job = job(&tar_part1, directory.path(), "tar分卷");
    let tar_result = recover_and_extract_lazy(
        &tar_job,
        &tool_paths,
        &cancel,
        || panic!("unencrypted tar split must not request dictionary"),
        |_| {},
    )
    .unwrap();
    assert!(tar_result.success, "{}", tar_result.message);
    assert_eq!(
        fs::read(tar_job.output_directory.join("第一条.txt")).unwrap(),
        b"tar-entry-one"
    );
    assert_eq!(
        fs::read(tar_job.output_directory.join("第二条.txt")).unwrap(),
        b"tar-entry-two"
    );

    // 2. Byte-split ZIP whose first part ends right after a stored nested ZIP entry.
    let inner_payload = directory.path().join("内层.txt");
    fs::write(&inner_payload, b"nested-zip-data").unwrap();
    let inner_zip = directory.path().join("inner.zip");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-tzip",
            "-mx=0",
            "-y",
            inner_zip.to_str().unwrap(),
            inner_payload.to_str().unwrap(),
        ],
    );
    let inner_bytes = fs::read(&inner_zip).unwrap();
    let outer_note = directory.path().join("外层说明.txt");
    fs::write(&outer_note, b"outer-zip-entry").unwrap();
    let outer_zip = directory.path().join("outer.zip");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-tzip",
            "-mx=0",
            "-y",
            outer_zip.to_str().unwrap(),
            inner_zip.to_str().unwrap(),
            outer_note.to_str().unwrap(),
        ],
    );
    let outer_bytes = fs::read(&outer_zip).unwrap();
    let inner_pos = outer_bytes
        .windows(inner_bytes.len())
        .position(|window| window == inner_bytes.as_slice())
        .expect("stored inner.zip bytes must appear verbatim inside outer.zip");
    let split_at = inner_pos + inner_bytes.len();
    assert!(split_at < outer_bytes.len());

    // Named `.zip.001` + `.zip.002` must resolve as a 2-volume ZIP set.
    let named_part1 = directory.path().join("分卷嵌套.zip.001");
    let named_part2 = directory.path().join("分卷嵌套.zip.002");
    fs::write(&named_part1, &outer_bytes[..split_at]).unwrap();
    fs::write(&named_part2, &outer_bytes[split_at..]).unwrap();
    let named_analysis = analyze_archive(&named_part1).unwrap();
    assert_eq!(named_analysis.format, ArchiveFormat::Zip);
    assert_eq!(named_analysis.volume_count, 2);
    let named_job = job(&named_part1, directory.path(), "嵌套zip分卷");
    let named_result = recover_and_extract_lazy(
        &named_job,
        &tool_paths,
        &cancel,
        || panic!("unencrypted zip split must not request dictionary"),
        |_| {},
    )
    .unwrap();
    assert!(named_result.success, "{}", named_result.message);
    assert_eq!(
        fs::read(named_job.output_directory.join("外层说明.txt")).unwrap(),
        b"outer-zip-entry"
    );

    // Stemless `.001` + `.002` must not treat the embedded inner.zip as standalone.
    let stemless_part1 = directory.path().join("无主干嵌套.001");
    let stemless_part2 = directory.path().join("无主干嵌套.002");
    fs::write(&stemless_part1, &outer_bytes[..split_at]).unwrap();
    fs::write(&stemless_part2, &outer_bytes[split_at..]).unwrap();
    let stemless_analysis = analyze_archive(&stemless_part1).unwrap();
    assert_eq!(stemless_analysis.format, ArchiveFormat::Zip);
    assert!(!stemless_analysis.is_confirmed_standalone());
    assert_eq!(stemless_analysis.seven_zip_single_volume_type_arg(), None);
    let stemless_job = job(&stemless_part1, directory.path(), "无主干嵌套zip");
    let stemless_result = recover_and_extract_lazy(
        &stemless_job,
        &tool_paths,
        &cancel,
        || panic!("unencrypted stemless zip split must not request dictionary"),
        |_| {},
    )
    .unwrap();
    assert!(stemless_result.success, "{}", stemless_result.message);
    assert_eq!(
        fs::read(stemless_job.output_directory.join("外层说明.txt")).unwrap(),
        b"outer-zip-entry"
    );

    // 3. Byte-split `.zip.001` + `.zip.002` where `.zip.002` begins at a stored 7z entry payload.
    let inner_7z = directory.path().join("inner.7z");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-t7z",
            "-y",
            inner_7z.to_str().unwrap(),
            inner_payload.to_str().unwrap(),
        ],
    );
    let inner_7z_bytes = fs::read(&inner_7z).unwrap();
    let raw_follow_part2 = directory.path().join("无主干裸后续.002");
    fs::write(&raw_follow_part2, &inner_7z_bytes).unwrap();
    fs::write(
        directory.path().join("无主干裸后续.003"),
        b"raw-continuation-payload-bytes",
    )
    .unwrap();
    assert!(
        !analyze_archive(&raw_follow_part2)
            .unwrap()
            .is_confirmed_standalone()
    );
    let raw_diag = crate::tools::volume_diagnostics::diagnose_volumes(&raw_follow_part2).unwrap();
    assert!(!raw_diag.recognizable);
    assert_eq!(raw_diag.missing, vec!["无主干裸后续.001"]);

    let xz_input = directory.path().join("流数据.bin");
    fs::write(
        &xz_input,
        (0..=255u8).cycle().take(8192).collect::<Vec<_>>(),
    )
    .unwrap();
    let xz_source = directory.path().join("测试流.xz");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-txz",
            "-y",
            xz_source.to_str().unwrap(),
            xz_input.to_str().unwrap(),
        ],
    );
    let mut xz_bytes = fs::read(&xz_source).unwrap();
    assert!(xz_bytes.len() > 64);
    let valid_xz = directory.path().join("完好流.001");
    fs::write(&valid_xz, &xz_bytes).unwrap();
    assert!(
        analyze_archive(&valid_xz)
            .unwrap()
            .is_confirmed_standalone()
    );
    let middle = xz_bytes.len() / 2;
    xz_bytes.drain(middle..middle + 4);
    let damaged_xz = directory.path().join("损坏流.001");
    fs::write(&damaged_xz, xz_bytes).unwrap();
    assert!(
        !analyze_archive(&damaged_xz)
            .unwrap()
            .is_confirmed_standalone()
    );

    let outer_with_7z = directory.path().join("outer-with-7z.zip");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-tzip",
            "-mx=0",
            "-y",
            outer_with_7z.to_str().unwrap(),
            inner_7z.to_str().unwrap(),
            outer_note.to_str().unwrap(),
        ],
    );
    let outer_7z_bytes = fs::read(&outer_with_7z).unwrap();
    let inner_7z_pos = outer_7z_bytes
        .windows(inner_7z_bytes.len())
        .position(|window| window == inner_7z_bytes.as_slice())
        .expect("stored inner.7z bytes must appear verbatim inside outer-with-7z.zip");
    assert!(inner_7z_pos > 0);
    let zip7z_part1 = directory.path().join("内嵌7z分卷.zip.001");
    let zip7z_part2 = directory.path().join("内嵌7z分卷.zip.002");
    fs::write(&zip7z_part1, &outer_7z_bytes[..inner_7z_pos]).unwrap();
    fs::write(&zip7z_part2, &outer_7z_bytes[inner_7z_pos..]).unwrap();
    // Selecting `.zip.002` must resolve the enclosing 2-part ZIP, not hijack as standalone 7z.
    let from_part2 = analyze_archive(&zip7z_part2).unwrap();
    assert_eq!(from_part2.format, ArchiveFormat::Zip);
    assert_eq!(from_part2.volume_count, 2);
    assert_eq!(
        from_part2.archive_path,
        path_for_display(&zip7z_part1.canonicalize().unwrap())
    );
    let zip7z_job = job(&zip7z_part2, directory.path(), "内嵌7z分卷");
    let zip7z_result = recover_and_extract_lazy(
        &zip7z_job,
        &tool_paths,
        &cancel,
        || panic!("unencrypted outer zip split must not request dictionary"),
        |_| {},
    )
    .unwrap();
    assert!(zip7z_result.success, "{}", zip7z_result.message);
    assert_eq!(
        fs::read(zip7z_job.output_directory.join("外层说明.txt")).unwrap(),
        b"outer-zip-entry"
    );

    // Removing `.zip.001` must still report the missing first volume instead of
    // silently opening the embedded 7z inside `.zip.002`.
    fs::remove_file(&zip7z_part1).unwrap();
    let missing_first = analyze_archive(&zip7z_part2).unwrap_err().to_string();
    assert!(
        missing_first.contains("缺少卷号 1"),
        "expected missing volume 1 error, got: {missing_first}"
    );

    // 4. Stemless `.001` + `.002` byte-split ZIP where `.002` begins at a stored 7z entry:
    // diagnostics on `.002` must keep it associated with `.001` instead of treating `.002`
    // as an independent 7z archive.
    let stemless_7z_part1 = directory.path().join("无主干内嵌7z.001");
    let stemless_7z_part2 = directory.path().join("无主干内嵌7z.002");
    fs::write(&stemless_7z_part1, &outer_7z_bytes[..inner_7z_pos]).unwrap();
    fs::write(&stemless_7z_part2, &outer_7z_bytes[inner_7z_pos..]).unwrap();
    assert!(
        !analyze_archive(&stemless_7z_part2)
            .unwrap()
            .is_confirmed_standalone()
    );
    let stemless_diag =
        crate::tools::volume_diagnostics::diagnose_volumes(&stemless_7z_part2).unwrap();
    assert_eq!(
        stemless_diag.primary_path,
        path_for_display(&stemless_7z_part1.canonicalize().unwrap())
    );
    fs::remove_file(&stemless_7z_part1).unwrap();
    assert!(
        !analyze_archive(&stemless_7z_part2)
            .unwrap()
            .is_confirmed_standalone()
    );
    let stemless_missing =
        crate::tools::volume_diagnostics::diagnose_volumes(&stemless_7z_part2).unwrap();
    assert_eq!(stemless_missing.missing, vec!["无主干内嵌7z.001"]);
    assert!(!stemless_missing.recognizable);

    let z02_with_trailing = directory.path().join("跨卷内嵌7z.z02");
    let mut z02_bytes = inner_7z_bytes.clone();
    z02_bytes.extend_from_slice(b"trailing-outer-zip-bytes");
    fs::write(&z02_with_trailing, z02_bytes).unwrap();
    assert!(
        !analyze_archive(&z02_with_trailing)
            .unwrap()
            .is_confirmed_standalone()
    );
    let z02_diag = crate::tools::volume_diagnostics::diagnose_volumes(&z02_with_trailing).unwrap();
    assert!(!z02_diag.recognizable);
    for missing in ["跨卷内嵌7z.z01", "跨卷内嵌7z.zip"] {
        assert!(z02_diag.missing.iter().any(|name| name == missing));
    }

    // 5. Three-part stemless ZIP split where `.002` matches an exact stored 7z entry and `.003`
    // holds the enclosing ZIP central directory/EOCD: removing `.001` must still report missing
    // `.001` rather than confirming `.002` as a standalone 7z archive.
    let inner_7z_end = inner_7z_pos + inner_7z_bytes.len();
    assert!(inner_7z_end < outer_7z_bytes.len());
    let three_part1 = directory.path().join("无主干三卷内嵌7z.001");
    let three_part2 = directory.path().join("无主干三卷内嵌7z.002");
    let three_part3 = directory.path().join("无主干三卷内嵌7z.003");
    fs::write(&three_part1, &outer_7z_bytes[..inner_7z_pos]).unwrap();
    fs::write(&three_part2, &outer_7z_bytes[inner_7z_pos..inner_7z_end]).unwrap();
    fs::write(&three_part3, &outer_7z_bytes[inner_7z_end..]).unwrap();
    assert!(
        !analyze_archive(&three_part2)
            .unwrap()
            .is_confirmed_standalone()
    );
    fs::remove_file(&three_part1).unwrap();
    assert!(
        !analyze_archive(&three_part2)
            .unwrap()
            .is_confirmed_standalone()
    );
    let three_missing = crate::tools::volume_diagnostics::diagnose_volumes(&three_part2).unwrap();
    assert_eq!(three_missing.missing, vec!["无主干三卷内嵌7z.001"]);
    assert!(!three_missing.recognizable);

    // Replacing `.003` with a complete standalone ZIP must not block `.002` from being
    // recognized as an independent standalone 7z archive.
    fs::copy(&inner_zip, &three_part3).unwrap();
    assert!(
        analyze_archive(&three_part2)
            .unwrap()
            .is_confirmed_standalone()
    );

    // 6. Independent standalone TAR archives disguised with `.zip.01` / `.zip.02` suffixes
    // must both be recognized as standalone TARs, and oversized trailing zero padding on a
    // non-first numeric TAR must remain bounded and conservatively unconfirmed.
    let zip_named_tar1 = directory.path().join("伪装压缩.zip.01");
    let zip_named_tar2 = directory.path().join("伪装压缩.zip.02");
    fs::copy(&whole_tar, &zip_named_tar1).unwrap();
    fs::copy(&whole_tar, &zip_named_tar2).unwrap();
    for (idx, tar_path) in [&zip_named_tar1, &zip_named_tar2].into_iter().enumerate() {
        let tar_standalone = analyze_archive(tar_path).unwrap();
        assert_eq!(tar_standalone.format, ArchiveFormat::Tar);
        assert_eq!(tar_standalone.volume_count, 1);
        assert!(tar_standalone.is_confirmed_standalone());
        assert_eq!(
            tar_standalone.seven_zip_single_volume_type_arg(),
            Some("-ttar")
        );
        let tar_standalone_job = job(tar_path, directory.path(), &format!("伪装tar-{idx}"));
        let tar_standalone_result = recover_and_extract_lazy(
            &tar_standalone_job,
            &tool_paths,
            &cancel,
            || panic!("unencrypted standalone tar must not request dictionary"),
            |_| {},
        )
        .unwrap();
        assert!(
            tar_standalone_result.success,
            "{}",
            tar_standalone_result.message
        );
        assert_eq!(
            fs::read(tar_standalone_job.output_directory.join("第二条.txt")).unwrap(),
            b"tar-entry-two"
        );
    }

    let padded_tar = directory.path().join("超大填充.002");
    let mut padded_tar_bytes = fs::read(&whole_tar).unwrap();
    padded_tar_bytes.extend(vec![0u8; 128 * 1024]);
    fs::write(&padded_tar, &padded_tar_bytes).unwrap();
    assert!(
        !analyze_archive(&padded_tar)
            .unwrap()
            .is_confirmed_standalone()
    );

    // 7. Four-part ZIP split (both `.zip.001`..`.zip.004` and stemless `.001`..`.004`) where
    // `.001` is missing, `.002` is an exact stored 7z entry, and the enclosing ZIP's 22-byte
    // EOCD straddles `.003` and `.004`: must still report missing `.001` instead of accepting
    // `.002` as a standalone 7z archive.
    let eocd_split_at = outer_7z_bytes.len() - 10;
    assert!(eocd_split_at > inner_7z_end);
    let named_straddle2 = directory.path().join("跨卷尾目录.zip.002");
    let named_straddle3 = directory.path().join("跨卷尾目录.zip.003");
    let named_straddle4 = directory.path().join("跨卷尾目录.zip.004");
    fs::write(
        &named_straddle2,
        &outer_7z_bytes[inner_7z_pos..inner_7z_end],
    )
    .unwrap();
    fs::write(
        &named_straddle3,
        &outer_7z_bytes[inner_7z_end..eocd_split_at],
    )
    .unwrap();
    fs::write(&named_straddle4, &outer_7z_bytes[eocd_split_at..]).unwrap();
    let named_straddle_err = analyze_archive(&named_straddle2).unwrap_err().to_string();
    assert!(
        named_straddle_err.contains("缺少卷号 1"),
        "expected missing volume 1 error for straddling EOCD, got: {named_straddle_err}"
    );

    let stemless_straddle2 = directory.path().join("无主干跨卷尾目录.002");
    let stemless_straddle3 = directory.path().join("无主干跨卷尾目录.003");
    let stemless_straddle4 = directory.path().join("无主干跨卷尾目录.004");
    fs::write(
        &stemless_straddle2,
        &outer_7z_bytes[inner_7z_pos..inner_7z_end],
    )
    .unwrap();
    fs::write(
        &stemless_straddle3,
        &outer_7z_bytes[inner_7z_end..eocd_split_at],
    )
    .unwrap();
    fs::write(&stemless_straddle4, &outer_7z_bytes[eocd_split_at..]).unwrap();
    assert!(
        !analyze_archive(&stemless_straddle2)
            .unwrap()
            .is_confirmed_standalone()
    );
    let stemless_straddle_diag =
        crate::tools::volume_diagnostics::diagnose_volumes(&stemless_straddle2).unwrap();
    assert_eq!(stemless_straddle_diag.missing, vec!["无主干跨卷尾目录.001"]);
    assert!(!stemless_straddle_diag.recognizable);

    // 8. Three-part entry-boundary TAR split where `.001` is removed and `.002` + `.003`
    // remain: `.003` (containing the final entry and zero end blocks) must not be accepted as
    // standalone because the preceding `.002` is an incomplete TAR volume.
    fs::write(tar_src.join("第三条.txt"), b"tar-entry-three").unwrap();
    let three_tar = directory.path().join("three.tar");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-ttar",
            "-y",
            three_tar.to_str().unwrap(),
            tar_src.join("第一条.txt").to_str().unwrap(),
            tar_src.join("第二条.txt").to_str().unwrap(),
            tar_src.join("第三条.txt").to_str().unwrap(),
        ],
    );
    let three_tar_bytes = fs::read(&three_tar).unwrap();
    let three_tar_part2 = directory.path().join("三卷tar.002");
    let three_tar_part3 = directory.path().join("三卷tar.003");
    fs::write(&three_tar_part2, &three_tar_bytes[1024..2048]).unwrap();
    fs::write(&three_tar_part3, &three_tar_bytes[2048..]).unwrap();
    assert!(
        !analyze_archive(&three_tar_part3)
            .unwrap()
            .is_confirmed_standalone()
    );
    let three_tar_diag =
        crate::tools::volume_diagnostics::diagnose_volumes(&three_tar_part3).unwrap();
    assert_eq!(three_tar_diag.missing, vec!["三卷tar.001"]);
    assert!(!three_tar_diag.recognizable);

    let zip_tar_part2 = directory.path().join("伪装三卷tar.zip.002");
    let zip_tar_part3 = directory.path().join("伪装三卷tar.zip.003");
    fs::write(&zip_tar_part2, &three_tar_bytes[1024..2048]).unwrap();
    fs::write(&zip_tar_part3, &three_tar_bytes[2048..]).unwrap();
    let zip_tar_err = analyze_archive(&zip_tar_part3).unwrap_err().to_string();
    assert!(
        zip_tar_err.contains("缺少卷号 1"),
        "expected missing volume 1 error for disguised 3-part TAR split, got: {zip_tar_err}"
    );

    // Mid-entry TAR split where `.001` is removed, `.002` starts with raw entry payload
    // bytes (unrecognized header), and `.003` starts right at the next TAR header and ends
    // with zero terminators: `.003` must still not be accepted as standalone.
    let mid_tar_src = directory.path().join("mid-tar-src");
    fs::create_dir(&mid_tar_src).unwrap();
    fs::write(mid_tar_src.join("大条目.bin"), vec![b'Z'; 1536]).unwrap();
    fs::write(mid_tar_src.join("尾条目.txt"), b"tail-tar-entry").unwrap();
    let mid_tar = directory.path().join("mid.tar");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-ttar",
            "-y",
            mid_tar.to_str().unwrap(),
            mid_tar_src.join("大条目.bin").to_str().unwrap(),
            mid_tar_src.join("尾条目.txt").to_str().unwrap(),
        ],
    );
    let mid_tar_bytes = fs::read(&mid_tar).unwrap();
    // 512-byte header + 1536-byte payload = 2048 bytes for the first entry.
    // Split at 1024 (mid-payload) and 2048 (exact start of second TAR entry).
    let mid_tar_part2 = directory.path().join("中段tar.002");
    let mid_tar_part3 = directory.path().join("中段tar.003");
    fs::write(&mid_tar_part2, &mid_tar_bytes[1024..2048]).unwrap();
    fs::write(&mid_tar_part3, &mid_tar_bytes[2048..]).unwrap();
    assert!(
        !analyze_archive(&mid_tar_part3)
            .unwrap()
            .is_confirmed_standalone()
    );
    let mid_tar_diag = crate::tools::volume_diagnostics::diagnose_volumes(&mid_tar_part3).unwrap();
    assert_eq!(mid_tar_diag.missing, vec!["中段tar.001"]);
    assert!(!mid_tar_diag.recognizable);

    let mid_zip_tar_part2 = directory.path().join("伪装中段tar.zip.002");
    let mid_zip_tar_part3 = directory.path().join("伪装中段tar.zip.003");
    fs::write(&mid_zip_tar_part2, &mid_tar_bytes[1024..2048]).unwrap();
    fs::write(&mid_zip_tar_part3, &mid_tar_bytes[2048..]).unwrap();
    let mid_zip_tar_err = analyze_archive(&mid_zip_tar_part3).unwrap_err().to_string();
    assert!(
        mid_zip_tar_err.contains("缺少卷号 1"),
        "expected missing volume 1 error for mid-entry disguised TAR split, got: {mid_zip_tar_err}"
    );

    // Volume number width growth from `.999` to `.1000` must preserve preceding incomplete
    // TAR evidence instead of accepting `.1000` as a standalone archive.
    let rollover_999 = directory.path().join("进位tar.999");
    let rollover_1000 = directory.path().join("进位tar.1000");
    fs::write(&rollover_999, &three_tar_bytes[1024..2048]).unwrap();
    fs::write(&rollover_1000, &three_tar_bytes[2048..]).unwrap();
    assert!(
        !analyze_archive(&rollover_1000)
            .unwrap()
            .is_confirmed_standalone()
    );
    let rollover_diag = crate::tools::volume_diagnostics::diagnose_volumes(&rollover_1000).unwrap();
    assert!(!rollover_diag.recognizable);

    // Lone `.zip.002` with an unrecognized raw prefix followed by an exact stored 7z entry
    // (missing both `.zip.001` and `.zip.003`) must preserve the missing-volume error instead
    // of hijacking the embedded 7z as a standalone archive.
    let mut raw_prefix_embedded_7z = b"raw-unrecognized-zip-payload-tail-bytes".to_vec();
    raw_prefix_embedded_7z.extend_from_slice(&inner_7z_bytes);
    let raw_zip_part2 = directory.path().join("裸前缀内嵌7z.zip.002");
    fs::write(&raw_zip_part2, &raw_prefix_embedded_7z).unwrap();
    let raw_zip_err = analyze_archive(&raw_zip_part2).unwrap_err().to_string();
    assert!(
        raw_zip_err.contains("缺少卷号 1"),
        "expected missing volume 1 error for raw-prefix embedded 7z, got: {raw_zip_err}"
    );

    // Lone `.zip.002` with an unrecognized raw prefix followed by an exact stored ZIP entry
    // must likewise preserve the missing-volume error instead of accepting the inner ZIP.
    let mut raw_prefix_embedded_zip = b"raw-unrecognized-zip-payload-tail-bytes".to_vec();
    raw_prefix_embedded_zip.extend_from_slice(&inner_bytes);
    let raw_embedded_zip_part2 = directory.path().join("裸前缀内嵌zip.zip.002");
    fs::write(&raw_embedded_zip_part2, &raw_prefix_embedded_zip).unwrap();
    let raw_embedded_zip_err = analyze_archive(&raw_embedded_zip_part2)
        .unwrap_err()
        .to_string();
    assert!(
        raw_embedded_zip_err.contains("缺少卷号 1"),
        "expected missing volume 1 error for raw-prefix embedded ZIP, got: {raw_embedded_zip_err}"
    );

    // Consecutive complete GZIP streams named `.zip.99` and `.zip.100` (missing `.zip.01`)
    // must treat each other as width-compatible siblings and preserve the missing-volume error.
    let gz_source = directory.path().join("流文件.gz");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-tgzip",
            "-y",
            gz_source.to_str().unwrap(),
            inner_payload.to_str().unwrap(),
        ],
    );
    let gz_rollover_99 = directory.path().join("进位流.zip.99");
    let gz_rollover_100 = directory.path().join("进位流.zip.100");
    fs::copy(&gz_source, &gz_rollover_99).unwrap();
    fs::copy(&gz_source, &gz_rollover_100).unwrap();
    for gz_part in [&gz_rollover_99, &gz_rollover_100] {
        let gz_err = analyze_archive(gz_part).unwrap_err().to_string();
        assert!(
            gz_err.contains("缺少卷号 1"),
            "expected missing volume 1 error for width-rollover GZIP sibling, got: {gz_err}"
        );
    }

    // 9. Append-updated byte-split ZIP: `.zip.001` ends with a valid earlier ZIP central
    // directory and EOCD, while `.zip.002` appends a second entry plus the updated central
    // directory and final EOCD referencing offset 0. Both `.zip.001` and `.zip.002` must
    // resolve as the enclosing 2-volume ZIP set and extract both entries.
    let v1_file = directory.path().join("旧文件.txt");
    let v2_file = directory.path().join("新文件.txt");
    fs::write(&v1_file, b"first-generation-payload").unwrap();
    fs::write(&v2_file, b"appended-generation-payload").unwrap();
    let v1_zip = directory.path().join("v1.zip");
    let v2_extra_zip = directory.path().join("v2-extra.zip");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-tzip",
            "-mx=0",
            "-y",
            v1_zip.to_str().unwrap(),
            v1_file.to_str().unwrap(),
        ],
    );
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-tzip",
            "-mx=0",
            "-y",
            v2_extra_zip.to_str().unwrap(),
            v2_file.to_str().unwrap(),
        ],
    );
    let v1_bytes = fs::read(&v1_zip).unwrap();
    let v2_extra_bytes = fs::read(&v2_extra_zip).unwrap();
    let read_u32 = |buf: &[u8], off: usize| -> u32 {
        u32::from_le_bytes(buf[off..off + 4].try_into().unwrap())
    };
    let v1_eocd_pos = v1_bytes.len() - 22;
    assert_eq!(&v1_bytes[v1_eocd_pos..v1_eocd_pos + 4], b"PK\x05\x06");
    let v1_cd_size = read_u32(&v1_bytes, v1_eocd_pos + 12) as usize;
    let v1_cd_offset = read_u32(&v1_bytes, v1_eocd_pos + 16) as usize;
    let v1_cd = &v1_bytes[v1_cd_offset..v1_cd_offset + v1_cd_size];

    let extra_eocd_pos = v2_extra_bytes.len() - 22;
    assert_eq!(
        &v2_extra_bytes[extra_eocd_pos..extra_eocd_pos + 4],
        b"PK\x05\x06"
    );
    let extra_cd_size = read_u32(&v2_extra_bytes, extra_eocd_pos + 12) as usize;
    let extra_cd_offset = read_u32(&v2_extra_bytes, extra_eocd_pos + 16) as usize;
    let extra_local = &v2_extra_bytes[..extra_cd_offset];
    let mut extra_cd = v2_extra_bytes[extra_cd_offset..extra_cd_offset + extra_cd_size].to_vec();
    extra_cd[42..46].copy_from_slice(&(v1_bytes.len() as u32).to_le_bytes());

    let mut appended_tail = Vec::new();
    appended_tail.extend_from_slice(extra_local);
    let v2_cd_offset = (v1_bytes.len() + appended_tail.len()) as u32;
    appended_tail.extend_from_slice(v1_cd);
    appended_tail.extend_from_slice(&extra_cd);
    let v2_cd_size = (v1_cd.len() + extra_cd.len()) as u32;
    let mut v2_eocd = [0u8; 22];
    v2_eocd[..4].copy_from_slice(b"PK\x05\x06");
    v2_eocd[8..10].copy_from_slice(&2u16.to_le_bytes());
    v2_eocd[10..12].copy_from_slice(&2u16.to_le_bytes());
    v2_eocd[12..16].copy_from_slice(&v2_cd_size.to_le_bytes());
    v2_eocd[16..20].copy_from_slice(&v2_cd_offset.to_le_bytes());
    appended_tail.extend_from_slice(&v2_eocd);

    let append_part1 = directory.path().join("增量更新.zip.001");
    let append_part2 = directory.path().join("增量更新.zip.002");
    fs::write(&append_part1, &v1_bytes).unwrap();
    fs::write(&append_part2, &appended_tail).unwrap();
    let append_from1 = analyze_archive(&append_part1).unwrap();
    assert_eq!(append_from1.format, ArchiveFormat::Zip);
    assert_eq!(append_from1.volume_count, 2);
    let append_from2 = analyze_archive(&append_part2).unwrap();
    assert_eq!(append_from2.volume_count, 2);
    assert_eq!(append_from2.archive_path, append_from1.archive_path);
    let append_job = job(&append_part1, directory.path(), "增量更新zip");
    let append_result = recover_and_extract_lazy(
        &append_job,
        &tool_paths,
        &cancel,
        || panic!("unencrypted append-updated zip split must not request dictionary"),
        |_| {},
    )
    .unwrap();
    assert!(append_result.success, "{}", append_result.message);
    assert_eq!(
        fs::read(append_job.output_directory.join("旧文件.txt")).unwrap(),
        b"first-generation-payload"
    );
    assert_eq!(
        fs::read(append_job.output_directory.join("新文件.txt")).unwrap(),
        b"appended-generation-payload"
    );

    // Stemless append-updated byte-split ZIP must also keep `.001` unconfirmed as standalone.
    let stemless_append1 = directory.path().join("无主干增量.001");
    let stemless_append2 = directory.path().join("无主干增量.002");
    fs::write(&stemless_append1, &v1_bytes).unwrap();
    fs::write(&stemless_append2, &appended_tail).unwrap();
    assert!(
        !analyze_archive(&stemless_append1)
            .unwrap()
            .is_confirmed_standalone()
    );

    // Truncating `.zip.002` (removing the final EOCD) must preserve the split ZIP error
    // instead of silently falling back to the stale v1 ZIP in `.zip.001`.
    let truncated_tail = &appended_tail[..appended_tail.len() - 22];
    let trunc_append1 = directory.path().join("截断增量.zip.001");
    let trunc_append2 = directory.path().join("截断增量.zip.002");
    fs::write(&trunc_append1, &v1_bytes).unwrap();
    fs::write(&trunc_append2, truncated_tail).unwrap();
    let trunc_err = analyze_archive(&trunc_append1).unwrap_err().to_string();
    assert!(
        trunc_err.contains("尾卷缺少完整的 ZIP 结束目录"),
        "expected truncated split ZIP error, got: {trunc_err}"
    );
    let stemless_trunc1 = directory.path().join("无主干截断增量.001");
    let stemless_trunc2 = directory.path().join("无主干截断增量.002");
    fs::write(&stemless_trunc1, &v1_bytes).unwrap();
    fs::write(&stemless_trunc2, truncated_tail).unwrap();
    assert!(
        !analyze_archive(&stemless_trunc1)
            .unwrap()
            .is_confirmed_standalone()
    );
    let stemless_tiny_trunc1 = directory.path().join("无主干极短截断增量.001");
    fs::write(&stemless_tiny_trunc1, &v1_bytes).unwrap();
    fs::write(directory.path().join("无主干极短截断增量.002"), b"PK").unwrap();
    assert!(
        !analyze_archive(&stemless_tiny_trunc1)
            .unwrap()
            .is_confirmed_standalone()
    );

    let diff_width_part002 = directory.path().join("不同位宽.zip.002");
    fs::write(
        directory.path().join("不同位宽.zip.01"),
        b"PK\x03\x04truncated",
    )
    .unwrap();
    fs::write(&diff_width_part002, &v1_bytes).unwrap();
    let diff_width = analyze_archive(&diff_width_part002).unwrap();
    assert_eq!(diff_width.format, ArchiveFormat::Zip);
    assert_eq!(diff_width.volume_count, 1);
    assert!(diff_width.is_confirmed_standalone());

    // 10. Lone offset-adjusted non-PE DOS-stub (`MZ`) SFX ZIP named `.zip.001` retains
    // confirmed ZIP recognition instead of failing PE overlay parsing.
    let dos_stub = b"MZ\x90\x00non-pe-dos-stub-padding";
    let stub_len = dos_stub.len() as u32;
    let mut dos_sfx = Vec::new();
    dos_sfx.extend_from_slice(dos_stub);
    dos_sfx.extend_from_slice(&v1_bytes[..v1_cd_offset]);
    let mut dos_cd = v1_cd.to_vec();
    dos_cd[42..46].copy_from_slice(&stub_len.to_le_bytes());
    let dos_cd_offset = (dos_sfx.len()) as u32;
    dos_sfx.extend_from_slice(&dos_cd);
    let mut dos_eocd = [0u8; 22];
    dos_eocd[..4].copy_from_slice(b"PK\x05\x06");
    dos_eocd[8..10].copy_from_slice(&1u16.to_le_bytes());
    dos_eocd[10..12].copy_from_slice(&1u16.to_le_bytes());
    dos_eocd[12..16].copy_from_slice(&(dos_cd.len() as u32).to_le_bytes());
    dos_eocd[16..20].copy_from_slice(&dos_cd_offset.to_le_bytes());
    dos_sfx.extend_from_slice(&dos_eocd);
    let dos_sfx_path = directory.path().join("非PE自解压.zip.001");
    fs::write(&dos_sfx_path, &dos_sfx).unwrap();
    let dos_sfx_analysis = analyze_archive(&dos_sfx_path).unwrap();
    assert_eq!(dos_sfx_analysis.format, ArchiveFormat::Zip);
    assert_eq!(dos_sfx_analysis.volume_count, 1);
    assert!(dos_sfx_analysis.is_confirmed_standalone());
    assert_eq!(
        dos_sfx_analysis.seven_zip_single_volume_type_arg(),
        Some("-tzip")
    );

    // Two independent non-PE DOS-stub SFX ZIPs `.zip.001` and `.zip.002` must both
    // retain confirmed ZIP recognition through the standalone fallback path.
    let dos_pair1 = directory.path().join("双非PE自解压.zip.001");
    let dos_pair2 = directory.path().join("双非PE自解压.zip.002");
    fs::write(&dos_pair1, &dos_sfx).unwrap();
    fs::write(&dos_pair2, &dos_sfx).unwrap();
    for dos_pair in [&dos_pair1, &dos_pair2] {
        let pair_analysis = analyze_archive(dos_pair).unwrap();
        assert_eq!(pair_analysis.format, ArchiveFormat::Zip);
        assert_eq!(pair_analysis.volume_count, 1);
        assert!(pair_analysis.is_confirmed_standalone());
        assert_eq!(
            pair_analysis.seven_zip_single_volume_type_arg(),
            Some("-tzip")
        );
    }

    // Standalone media-carrier ZIP (nonzero base offset) renamed to `.zip.002` with
    // `.zip.001` absent must also succeed through the standalone fallback path.
    let mut png_carrier_zip = b"\x89PNG\r\n\x1a\nfake-image-header-padding".to_vec();
    png_carrier_zip.extend_from_slice(&v1_bytes);
    let carrier_part2 = directory.path().join("图片载体.zip.002");
    fs::write(&carrier_part2, &png_carrier_zip).unwrap();
    let carrier_analysis = analyze_archive(&carrier_part2).unwrap();
    assert_eq!(carrier_analysis.format, ArchiveFormat::Zip);
    assert_eq!(carrier_analysis.volume_count, 1);
    assert!(carrier_analysis.is_confirmed_standalone());
    assert_eq!(
        carrier_analysis.seven_zip_single_volume_type_arg(),
        Some("-tzip")
    );

    let mut audio_carrier = b"ID3fake-audio-header-padding".to_vec();
    audio_carrier.extend_from_slice(&inner_7z_bytes);
    let audio_part = directory.path().join("音频载体.zip.002");
    fs::write(&audio_part, audio_carrier).unwrap();
    let audio_analysis = analyze_archive(&audio_part).unwrap();
    assert_eq!(audio_analysis.format, ArchiveFormat::SevenZip);
    assert!(audio_analysis.is_confirmed_standalone());
    assert_eq!(
        audio_analysis.seven_zip_single_volume_type_arg(),
        Some("-t7z")
    );

    // Standalone PNG-prefixed 7z carrier renamed to `.zip.002` (with `.zip.001` absent)
    // and paired `.zip.001`/`.zip.002` PNG-prefixed 7z carriers must both be recognized.
    let mut png_carrier_7z = b"\x89PNG\r\n\x1a\nfake-image-header-padding".to_vec();
    png_carrier_7z.extend_from_slice(&inner_7z_bytes);
    let carrier_7z_part2 = directory.path().join("图片7z载体.zip.002");
    fs::write(&carrier_7z_part2, &png_carrier_7z).unwrap();
    let carrier_7z_analysis = analyze_archive(&carrier_7z_part2).unwrap();
    assert_eq!(carrier_7z_analysis.format, ArchiveFormat::SevenZip);
    assert_eq!(carrier_7z_analysis.volume_count, 1);
    assert!(carrier_7z_analysis.is_confirmed_standalone());
    assert_eq!(
        carrier_7z_analysis.seven_zip_single_volume_type_arg(),
        Some("-t7z")
    );
    let carrier_7z_pair1 = directory.path().join("双图片7z载体.zip.001");
    let carrier_7z_pair2 = directory.path().join("双图片7z载体.zip.002");
    fs::write(&carrier_7z_pair1, &png_carrier_7z).unwrap();
    fs::write(&carrier_7z_pair2, &png_carrier_7z).unwrap();
    for carrier_pair in [&carrier_7z_pair1, &carrier_7z_pair2] {
        let pair_analysis = analyze_archive(carrier_pair).unwrap();
        assert_eq!(pair_analysis.format, ArchiveFormat::SevenZip);
        assert_eq!(pair_analysis.volume_count, 1);
        assert!(pair_analysis.is_confirmed_standalone());
        assert_eq!(
            pair_analysis.seven_zip_single_volume_type_arg(),
            Some("-t7z")
        );
    }

    // Repairing an interior byte (outside first/last 64 bytes) of a sibling while
    // preserving its exact length and modification timestamp must immediately refresh
    // standalone classification on the next analysis.
    let large_payload_file = directory.path().join("大内容.txt");
    fs::write(&large_payload_file, vec![b'A'; 512]).unwrap();
    let large_zip = directory.path().join("large.zip");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-tzip",
            "-mx=0",
            "-y",
            large_zip.to_str().unwrap(),
            large_payload_file.to_str().unwrap(),
        ],
    );
    let large_zip_bytes = fs::read(&large_zip).unwrap();
    let large_eocd = large_zip_bytes.len() - 22;
    let large_cd_offset = read_u32(&large_zip_bytes, large_eocd + 16) as usize;
    assert!(large_cd_offset > 64 && large_zip_bytes.len() - large_cd_offset > 64);
    let mut interior_damaged = large_zip_bytes.clone();
    interior_damaged[large_cd_offset] ^= 0xff;
    let refresh_part1 = directory.path().join("同尺寸替换.zip.001");
    let refresh_part2 = directory.path().join("同尺寸替换.zip.002");
    fs::write(&refresh_part1, &v1_bytes).unwrap();
    fs::write(&refresh_part2, &interior_damaged).unwrap();
    let orig_mtime = fs::metadata(&refresh_part2).unwrap().modified().unwrap();
    assert!(analyze_archive(&refresh_part1).is_err());
    fs::write(&refresh_part2, &large_zip_bytes).unwrap();
    fs::File::options()
        .write(true)
        .open(&refresh_part2)
        .unwrap()
        .set_modified(orig_mtime)
        .unwrap();
    let refreshed = analyze_archive(&refresh_part1).unwrap();
    assert_eq!(refreshed.format, ArchiveFormat::Zip);
    assert_eq!(refreshed.volume_count, 1);
    assert!(refreshed.is_confirmed_standalone());

    // Valid mixed-width byte-split ZIP (`.zip.01` + `.zip.002`) must still resolve as
    // a 2-volume ZIP set and extract cleanly from either volume.
    let mixed_split_at = large_zip_bytes.len() / 2;
    let mixed_part1 = directory.path().join("混宽分卷.zip.01");
    let mixed_part2 = directory.path().join("混宽分卷.zip.002");
    fs::write(&mixed_part1, &large_zip_bytes[..mixed_split_at]).unwrap();
    fs::write(&mixed_part2, &large_zip_bytes[mixed_split_at..]).unwrap();
    let mixed_from1 = analyze_archive(&mixed_part1).unwrap();
    let mixed_from2 = analyze_archive(&mixed_part2).unwrap();
    assert_eq!(mixed_from1.format, ArchiveFormat::Zip);
    assert_eq!(mixed_from1.volume_count, 2);
    assert_eq!(mixed_from2, mixed_from1);
    let mixed_job = job(&mixed_part2, directory.path(), "混宽分卷zip");
    let mixed_result = recover_and_extract_lazy(
        &mixed_job,
        &tool_paths,
        &cancel,
        || panic!("unencrypted mixed-width zip split must not request dictionary"),
        |_| {},
    )
    .unwrap();
    assert!(mixed_result.success, "{}", mixed_result.message);
    assert_eq!(
        fs::read(mixed_job.output_directory.join("大内容.txt")).unwrap(),
        vec![b'A'; 512]
    );

    // 11. Standalone sibling inspection and ZIP fallback analysis honor cancellation.
    let cancelled = CancellationToken::default();
    cancelled.cancel();
    assert!(matches!(
        analyze_archive_cancellable(&named_straddle2, Some(&cancelled)),
        Err(RecoveryError::Cancelled)
    ));
    let tar_standalone_analysis = analyze_archive(&zip_named_tar2).unwrap();
    assert!(matches!(
        tar_standalone_analysis.seven_zip_single_volume_type_arg_cancellable(Some(&cancelled)),
        Err(RecoveryError::Cancelled)
    ));
}

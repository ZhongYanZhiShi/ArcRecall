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

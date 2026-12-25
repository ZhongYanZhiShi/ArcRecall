use super::*;

fn fixture(root: &Path) -> Vec<PathBuf> {
    let first = root.join("[测试分组] 资料包.7z.001");
    let middle = first.with_extension("002");
    let last = first.with_extension("003");
    write_two_part_seven_zip_fixture(&first, &last);
    let bytes = fs::read(&first).unwrap();
    fs::write(&first, &bytes[..64]).unwrap();
    fs::write(&middle, &bytes[64..]).unwrap();
    vec![first, middle, last]
}

#[test]
fn any_member_identifies_the_same_first_volume_and_output() {
    let root = tempfile::tempdir().unwrap();
    let parts = fixture(root.path());
    let expected = analyze_archive(&parts[0]).unwrap();
    assert_eq!(expected.volume_count, 3);
    assert_eq!(expected.file_size, 152);
    for part in &parts[1..] {
        assert_eq!(analyze_archive(part).unwrap(), expected);
    }
}

#[test]
fn numbers_can_grow_past_the_original_padding_without_mixing_numbering_schemes() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("长序列.7z.01");
    let last = first.with_extension("100");
    write_two_part_seven_zip_fixture(&first, &last);
    let mut header = fs::read(&first).unwrap();
    let original = u64::from_le_bytes(header[12..20].try_into().unwrap());
    header[12..20].copy_from_slice(&(original + 98 * 128).to_le_bytes());
    let crc = test_crc32(&header[12..32]);
    header[8..12].copy_from_slice(&crc.to_le_bytes());
    fs::write(&first, header).unwrap();
    fs::write(first.with_extension("002"), b"unrelated").unwrap();

    let diagnosis = crate::tools::volume_diagnostics::diagnose_volumes(&last).unwrap();
    assert_eq!(diagnosis.missing.len(), 98);
    assert_eq!(diagnosis.missing[0], "长序列.7z.02");
    assert_eq!(diagnosis.missing[97], "长序列.7z.99");
    for index in 2..100 {
        fs::write(first.with_extension(format!("{index:02}")), [0; 128]).unwrap();
    }
    let expected = analyze_archive(&first).unwrap();
    assert_eq!(expected.volume_count, 100);
    assert_eq!(analyze_archive(&last).unwrap(), expected);
}

#[test]
fn missing_first_middle_or_last_is_named_when_opening_another_member() {
    for missing in 0..3 {
        let root = tempfile::tempdir().unwrap();
        let parts = fixture(root.path());
        fs::remove_file(&parts[missing]).unwrap();
        let name = parts[missing].file_name().unwrap().to_str().unwrap();
        for selected in parts.iter().filter(|p| p.exists()) {
            let message = analyze_archive(selected).unwrap_err().to_string();
            assert!(
                message.contains("缺少") && message.contains(name),
                "{message}"
            );
            let diagnosis = crate::tools::volume_diagnostics::diagnose_volumes(selected).unwrap();
            assert!(!diagnosis.recognizable);
            assert_eq!(diagnosis.missing, [name]);
        }
    }
}

#[test]
fn missing_only_tail_is_named_even_without_any_remaining_sibling() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("两卷归档.7z.001");
    let last = first.with_extension("002");
    write_two_part_seven_zip_fixture(&first, &last);
    fs::remove_file(&last).unwrap();
    let message = analyze_archive(&first).unwrap_err().to_string();
    assert!(
        message.contains("缺少") && message.contains("两卷归档.7z.002"),
        "{message}"
    );
    let diagnosis = crate::tools::volume_diagnostics::diagnose_volumes(&first).unwrap();
    assert_eq!(diagnosis.missing, ["两卷归档.7z.002"]);
}

#[test]
fn mixed_suffixes_and_archive_signatures_inside_a_middle_volume_do_not_change_the_group() {
    let root = tempfile::tempdir().unwrap();
    let original = fixture(root.path());
    let mut parts = vec![];
    for (part, suffix) in original.iter().zip([".bak", " (1)", ""]) {
        let path = root.path().join(format!(
            "资料包.7Z.{}{suffix}",
            part.extension().unwrap().to_str().unwrap()
        ));
        fs::rename(part, &path).unwrap();
        parts.push(path);
    }
    let mut middle = fs::read(&parts[1]).unwrap();
    middle[..4].copy_from_slice(b"PK\x03\x04");
    fs::write(&parts[1], &middle).unwrap();
    let expected = analyze_archive(&parts[0]).unwrap();
    assert_eq!(
        Path::new(&expected.suggested_output_directory)
            .file_name()
            .unwrap(),
        "资料包.7Z",
        "restoring the original .001 filename must remain possible"
    );
    for part in &parts {
        assert_eq!(analyze_archive(part).unwrap(), expected);
        let diagnosis = crate::tools::volume_diagnostics::diagnose_volumes(part).unwrap();
        assert!(diagnosis.recognizable);
        assert_eq!(diagnosis.existing.len(), 3);
        assert_eq!(diagnosis.primary_path, expected.archive_path);
    }
    fs::remove_file(&parts[1]).unwrap();
    let diagnosis = crate::tools::volume_diagnostics::diagnose_volumes(&parts[2]).unwrap();
    assert_eq!(diagnosis.missing, ["资料包.7Z.002"]);
}

#[test]
fn unrelated_files_and_ambiguous_first_volumes_cannot_redirect_the_selection() {
    let root = tempfile::tempdir().unwrap();
    let parts = fixture(root.path());
    let extra = parts[0].with_extension("004");
    fs::write(&extra, b"unused").unwrap();
    assert!(analyze_archive(&extra).is_err());
    let duplicate = parts[0].with_extension("001.bak");
    fs::copy(&parts[0], &duplicate).unwrap();
    for selected in &parts {
        let error = analyze_archive(selected).unwrap_err().to_string();
        assert!(
            error.contains("编号 .001") && error.contains("多个"),
            "{error}"
        );
    }
}

#[test]
fn complete_single_archive_with_a_numbered_name_remains_independent() {
    let root = tempfile::tempdir().unwrap();
    let parts = fixture(root.path());
    let whole = root.path().join("独立文件.7z.002");
    fs::write(
        &whole,
        parts
            .iter()
            .flat_map(|p| fs::read(p).unwrap())
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let analysis = analyze_archive(&whole).unwrap();
    assert_eq!(analysis.volume_count, 1);
    assert_eq!(analysis.volume_paths, [whole.canonicalize().unwrap()]);
}

#[test]
fn missing_multiple_volumes_is_reported_in_order_and_only_once_per_folder() {
    let root = tempfile::tempdir().unwrap();
    let parts = fixture(root.path());
    fs::remove_file(&parts[1]).unwrap();
    let scan = crate::tools::scan_archive_folder(root.path(), false, &CancellationToken::default())
        .unwrap();
    assert!(scan.entries.is_empty());
    assert_eq!(scan.warnings.len(), 1);
    assert!(scan.warnings[0].message.contains("资料包.7z.002"));
    fs::remove_file(&parts[2]).unwrap();
    let diagnosis = crate::tools::volume_diagnostics::diagnose_volumes(&parts[0]).unwrap();
    assert_eq!(
        diagnosis.missing,
        ["[测试分组] 资料包.7z.002", "[测试分组] 资料包.7z.003"]
    );
}

#[test]
fn a_truncated_final_volume_does_not_invent_a_fourth_volume() {
    let root = tempfile::tempdir().unwrap();
    let parts = fixture(root.path());
    fs::write(&parts[2], b"short").unwrap();
    let error = analyze_archive(&parts[1]).unwrap_err().to_string();
    assert!(error.contains(".003") && !error.contains(".004"), "{error}");
    let diagnosis = crate::tools::volume_diagnostics::diagnose_volumes(&parts[1]).unwrap();
    assert!(!diagnosis.recognizable);
    assert!(diagnosis.missing.is_empty());
}

#[test]
fn real_plain_seven_zip_extracts_the_same_bytes_from_every_volume() {
    let Some(seven_zip) = locate_seven_zip() else {
        eprintln!("skip: 7z.exe not found");
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let payload = root.path().join("测试 数据.bin");
    let bytes: Vec<u8> = (0..2500).map(|n| (n % 251) as u8).collect();
    fs::write(&payload, &bytes).unwrap();
    let archive = root.path().join("普通分卷.7z");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-t7z",
            "-mx=0",
            "-v1k",
            "-y",
            archive.to_str().unwrap(),
            payload.to_str().unwrap(),
        ],
    );
    let tools = RecoveryToolPaths {
        seven_zip,
        hashcat: PathBuf::new(),
        john_tools_directory: PathBuf::new(),
        perl: PathBuf::new(),
    };
    for index in 1..=3 {
        let path = root.path().join(format!("普通分卷.7z.{index:03}"));
        let analysis = analyze_archive(&path).unwrap();
        assert_eq!(analysis.file_name, "普通分卷.7z.001");
        assert_eq!(analysis.volume_count, 3);
        let job = RecoveryJob {
            archive_path: path,
            output_directory: root.path().join(format!("输出{index}")),
            dictionary_path: PathBuf::new(),
            dictionary_count: 0,
            known_password: None,
            checkpoint: None,
            work_directory: root.path().join(format!("临时{index}")),
        };
        fs::create_dir_all(&job.work_directory).unwrap();
        let result = recover_and_extract_lazy(
            &job,
            &tools,
            &CancellationToken::default(),
            || panic!("plain volumes should extract without a dictionary"),
            |_| {},
        )
        .unwrap();
        assert!(result.success, "{}", result.message);
        assert_eq!(
            fs::read(job.output_directory.join("测试 数据.bin")).unwrap(),
            bytes
        );
    }
}

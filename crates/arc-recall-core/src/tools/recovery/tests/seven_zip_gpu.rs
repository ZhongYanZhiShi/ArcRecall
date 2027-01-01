use std::time::Instant;

use super::*;
use crate::tools::recovery::archive::extract_truncated_seven_zip_hash;
use crate::tools::recovery::cracking::hash_extraction_request_with_staging_for_test;

fn bundled_tool_paths(seven_zip: PathBuf) -> Option<RecoveryToolPaths> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let root = PathBuf::from(local).join("ArcRecall").join("tools");
    let hashcat = root.join("hashcat").join("7.1.2").join("hashcat.exe");
    let john_tools_directory = root.join("john").join("1.9.0-jumbo-1").join("run");
    let perl = root
        .join("perl")
        .join("5.42.2.1")
        .join("perl")
        .join("bin")
        .join("perl.exe");
    (hashcat.is_file() && john_tools_directory.is_dir() && perl.is_file()).then_some(
        RecoveryToolPaths {
            seven_zip,
            hashcat,
            john_tools_directory,
            perl,
        },
    )
}

#[test]
fn seven_zip_with_brackets_and_unicode_stages_safe_ascii_inputs_and_cleans_up() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("[测试分组] 中文目录");
    fs::create_dir_all(&dir).unwrap();
    let single = dir.join("加密归档[2026-01-01].7z");
    fs::write(&single, b"7z\xbc\xaf\x27\x1cplaceholder").unwrap();

    let john_dir = root.path().join("john");
    fs::create_dir_all(&john_dir).unwrap();
    let script = john_dir.join("7z2john.pl");
    fs::write(&script, b"fixture").unwrap();
    let perl = root.path().join("perl.exe");
    fs::write(&perl, b"fixture").unwrap();

    let work_dir = root.path().join("work-single");
    let tools = RecoveryToolPaths {
        seven_zip: root.path().join("7z.exe"),
        hashcat: root.path().join("hashcat.exe"),
        john_tools_directory: john_dir.clone(),
        perl: perl.clone(),
    };
    let job = RecoveryJob {
        archive_path: single.clone(),
        output_directory: root.path().join("out"),
        dictionary_path: root.path().join("dict.txt"),
        dictionary_count: 0,
        known_password: None,
        checkpoint: None,
        work_directory: work_dir.clone(),
    };

    let (request, staged_path_check) = hash_extraction_request_with_staging_for_test(
        &job,
        &tools,
        ArchiveFormat::SevenZip,
        &[single],
    )
    .unwrap();
    assert_eq!(request.current_dir.as_deref(), Some(work_dir.as_path()));
    assert_eq!(
        request.args[1],
        Path::new(".").join("converter-input.7z").as_os_str()
    );
    assert!(
        staged_path_check
            .iter()
            .any(|path| path.ends_with("converter-input.7z"))
    );
    assert!(!work_dir.join("converter-input.7z").exists());

    // Multi-volume 7z with brackets in every part filename preserves numeric suffixes.
    let part1 = dir.join("分卷归档[分组].7z.001");
    let part2 = dir.join("分卷归档[分组].7z.002");
    fs::write(&part1, b"part1").unwrap();
    fs::write(&part2, b"part2").unwrap();
    let work_multi = root.path().join("work-multi");
    let multi_job = RecoveryJob {
        archive_path: part1.clone(),
        work_directory: work_multi.clone(),
        ..job.clone()
    };
    let (multi_request, multi_staged) = hash_extraction_request_with_staging_for_test(
        &multi_job,
        &tools,
        ArchiveFormat::SevenZip,
        &[part1, part2],
    )
    .unwrap();
    assert_eq!(
        multi_request.current_dir.as_deref(),
        Some(work_multi.as_path())
    );
    assert_eq!(
        multi_request.args[1],
        Path::new(".").join("converter-input.7z.001").as_os_str()
    );
    assert_eq!(
        multi_request.args[2],
        Path::new(".").join("converter-input.7z.002").as_os_str()
    );
    assert_eq!(multi_staged.len(), 2);
    assert!(!work_multi.join("converter-input.7z.001").exists());
    assert!(!work_multi.join("converter-input.7z.002").exists());

    // When only the parent directory has brackets/unicode and filenames are ASCII-safe,
    // staging switches cwd to the parent directory without creating extra links.
    let ascii_part1 = dir.join("archive.7z.001");
    let ascii_part2 = dir.join("archive.7z.002");
    fs::write(&ascii_part1, b"part1").unwrap();
    fs::write(&ascii_part2, b"part2").unwrap();
    let dir_only_job = RecoveryJob {
        archive_path: ascii_part1.clone(),
        work_directory: root.path().join("work-dir-only"),
        ..job
    };
    let (dir_request, dir_staged) = hash_extraction_request_with_staging_for_test(
        &dir_only_job,
        &tools,
        ArchiveFormat::SevenZip,
        &[ascii_part1, ascii_part2],
    )
    .unwrap();
    assert_eq!(dir_request.current_dir.as_deref(), Some(dir.as_path()));
    assert_eq!(
        dir_request.args[1],
        Path::new(".").join("archive.7z.001").as_os_str()
    );
    assert_eq!(
        dir_request.args[2],
        Path::new(".").join("archive.7z.002").as_os_str()
    );
    assert!(dir_staged.is_empty());
}

#[test]
fn real_seven_zip_with_brackets_extracts_hash_via_7z2john() {
    let Some(seven_zip) = locate_seven_zip() else {
        eprintln!("skip: 7z.exe not found");
        return;
    };
    let Some(tools) = bundled_tool_paths(seven_zip.clone()) else {
        eprintln!("skip: bundled recovery tools not found");
        return;
    };

    let root = tempfile::tempdir().unwrap();
    let payload = root.path().join("样本.bin");
    fs::write(&payload, b"hello-arc-recall-7z-test-payload").unwrap();
    let archive = root.path().join("加密归档[2026-01-01].7z");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-t7z",
            "-mx=0",
            "-pTestPass123",
            "-y",
            archive.to_str().unwrap(),
            payload.to_str().unwrap(),
        ],
    );
    let dict = root.path().join("dict.txt");
    fs::write(&dict, "wrong1\nTestPass123\nwrong2\n").unwrap();
    let job_gpu = RecoveryJob {
        archive_path: archive,
        output_directory: root.path().join("out-gpu"),
        dictionary_path: dict,
        dictionary_count: 3,
        known_password: None,
        checkpoint: None,
        work_directory: root.path().join("work-gpu"),
    };
    let result =
        recover_and_extract(&job_gpu, &tools, &CancellationToken::default(), |_| {}).unwrap();
    assert!(result.success, "{}", result.message);
    assert_eq!(result.engine.as_deref(), Some("Hashcat GPU"));
    assert_eq!(result.password.as_deref(), Some("TestPass123"));
}

#[test]
fn truncated_seven_zip_hash_matches_copy_aes_and_skips_encrypted_headers() {
    let Some(seven_zip) = locate_seven_zip() else {
        eprintln!("skip: 7z.exe not found");
        return;
    };
    let root = tempfile::tempdir().unwrap();
    // 51 bytes => packed AES length 64, padding = 13 (> 3 bytes, <= 16 bytes).
    let payload = root.path().join("未压缩数据.bin");
    let content: Vec<u8> = (0..51u8).map(|index| index.wrapping_mul(7)).collect();
    fs::write(&payload, &content).unwrap();

    let unencrypted_header = root.path().join("未加密头[样本].7z");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-t7z",
            "-mx=0",
            "-pShortHash42",
            "-y",
            unencrypted_header.to_str().unwrap(),
            payload.to_str().unwrap(),
        ],
    );
    let hash = extract_truncated_seven_zip_hash(&unencrypted_header, 32)
        .expect("should produce a compact $7z$128$ hash");
    assert!(hash.starts_with("$7z$128$"), "unexpected hash: {hash}");
    let fields: Vec<&str> = hash.split('$').collect();
    // ["", "7z", "128", cycles, salt_len, salt_hex, "16", iv_hex, crc, "16", unpack_mod_16, data_hex]
    assert_eq!(fields.len(), 12, "unexpected field count: {fields:?}");
    assert_eq!(fields[6], "16");
    assert_eq!(fields[7].len(), 32);
    assert_eq!(fields[9], "16");
    assert_eq!(fields[10], "3"); // 51 % 16 == 3
    assert_eq!(fields[11].len(), 32);

    // Threshold prevents truncation for smaller streams that 7z2john handles natively.
    assert!(extract_truncated_seven_zip_hash(&unencrypted_header, 1024).is_none());

    // Encrypted headers (-mhe=on) cannot be parsed without a password and must return None.
    let encrypted_header = root.path().join("加密头.7z");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-t7z",
            "-mx=0",
            "-mhe=on",
            "-pShortHash42",
            "-y",
            encrypted_header.to_str().unwrap(),
            payload.to_str().unwrap(),
        ],
    );
    assert!(extract_truncated_seven_zip_hash(&encrypted_header, 32).is_none());

    // Padding <= 3 bytes (62 bytes => packed 64, padding = 2) must return None.
    let small_padding_payload = root.path().join("短填充.bin");
    fs::write(&small_padding_payload, vec![0x42u8; 62]).unwrap();
    let small_padding_archive = root.path().join("短填充.7z");
    run_seven_zip(
        &seven_zip,
        &[
            "a",
            "-t7z",
            "-mx=0",
            "-pShortHash42",
            "-y",
            small_padding_archive.to_str().unwrap(),
            small_padding_payload.to_str().unwrap(),
        ],
    );
    assert!(extract_truncated_seven_zip_hash(&small_padding_archive, 32).is_none());

    // End-to-end check with real John CPU if installed: Hashcat 7.1.2 -m 11600 rejects
    // `$7z$128$`, whereas John natively cracks it using AES-CBC zero-padding checks.
    let Some(tools) = bundled_tool_paths(seven_zip) else {
        eprintln!("skip: bundled john not found");
        return;
    };
    let hash_file = root.path().join("john.hash");
    fs::write(&hash_file, format!("archive:{hash}\n")).unwrap();
    let pot_file = root.path().join("john.pot");
    let dict = root.path().join("dict.txt");
    fs::write(&dict, "wrong1\nwrong2\nShortHash42\nwrong3\n").unwrap();
    let john = tools.john_tools_directory.join("john.exe");
    let mut request = ProcessRequest::new(&john);
    request.current_dir = Some(tools.john_tools_directory.clone());
    request.args = vec![
        format!("--wordlist={}", dict.display()),
        format!("--pot={}", pot_file.display()),
        "--nolog".to_owned(),
        hash_file.display().to_string(),
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    request.timeout = Duration::from_secs(60);
    let output = run_process(&request, None).unwrap();
    assert!(
        output.success && pot_file.is_file(),
        "john failed to crack truncated hash: code={:?} stdout={} stderr={}",
        output.exit_code,
        output.stdout,
        output.stderr
    );
    let pot = fs::read_to_string(&pot_file).unwrap();
    assert!(
        pot.contains(":ShortHash42"),
        "expected cracked password in pot file: {pot}"
    );
}

#[test]
#[ignore = "requires ARC_RECALL_TEST_7Z_ARCHIVE pointing to a large local Copy+AES 7z archive"]
fn real_large_seven_zip_extracts_truncated_hash_for_john_cpu() {
    let archive = PathBuf::from(
        std::env::var_os("ARC_RECALL_TEST_7Z_ARCHIVE").expect("set ARC_RECALL_TEST_7Z_ARCHIVE"),
    );
    let seven_zip = locate_seven_zip().expect("7z.exe required");
    let tools = bundled_tool_paths(seven_zip).expect("bundled tools required");

    let started = Instant::now();
    let hash = extract_truncated_seven_zip_hash(&archive, 4 * 1024 * 1024)
        .expect("large Copy+AES archive should yield a truncated hash");
    let elapsed = started.elapsed();
    assert!(hash.starts_with("$7z$128$"));
    eprintln!(
        "extracted truncated hash in {:?} ({} bytes)",
        elapsed,
        hash.len()
    );

    let root = tempfile::tempdir().unwrap();
    let hash_file = root.path().join("large.hash");
    fs::write(&hash_file, format!("archive:{hash}\n")).unwrap();
    let pot_file = root.path().join("john.pot");
    let dict = root.path().join("smoke.txt");
    let candidates: Vec<String> = (1..=500).map(|i| format!("smoke-candidate-{i}")).collect();
    fs::write(&dict, candidates.join("\n") + "\n").unwrap();
    let john = tools.john_tools_directory.join("john.exe");
    let mut request = ProcessRequest::new(&john);
    request.current_dir = Some(tools.john_tools_directory.clone());
    request.args = vec![
        format!("--wordlist={}", dict.display()),
        format!("--pot={}", pot_file.display()),
        "--nolog".to_owned(),
        hash_file.display().to_string(),
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    request.timeout = Duration::from_secs(60);
    let run_started = Instant::now();
    let output = run_process(&request, None).unwrap();
    assert!(
        output.success,
        "john rejected or failed on truncated hash: stdout={} stderr={}",
        output.stdout, output.stderr
    );
    assert!(
        output.stdout.contains("Loaded 1 password hash (7z"),
        "expected John 7z loader output:\n{}",
        output.stdout
    );
    eprintln!(
        "john processed 500 smoke candidates in {:?}\n{}",
        run_started.elapsed(),
        output.stderr.trim()
    );
}

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::super::runner::{CancellationToken, ProcessOutput, ProcessRequest};
use super::{
    ArchiveFormat, RecoveryError, RecoveryInput, RecoveryOperation, RecoveryPhase,
    RecoveryToolPaths, RecoveryUpdate, ensure_not_cancelled, is_password_rejection,
    path_for_display, process_failure, process_failure_detail, run_checked, timed_operation,
};

const SEVEN_ZIP_LIST_OUTPUT_LIMIT: usize = 32 * 1024 * 1024;
// Both `t` and `x` decode archive contents. Verification must allow the same
// long-running work as extraction; cancellation remains handled by the runner.
const ARCHIVE_CONTENT_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);

fn archive_content_request(seven_zip: &Path) -> ProcessRequest {
    let mut request = ProcessRequest::new(seven_zip);
    request.current_dir = seven_zip.parent().map(Path::to_path_buf);
    request.timeout = ARCHIVE_CONTENT_TIMEOUT;
    request
}

/// Build the 7-Zip `-p{Password}` switch as a single argv entry.
///
/// 7-Zip 26.x does **not** read the password from stdin when given a bare `-p`
/// (it expects a console prompt via ReadConsole). Piping the secret therefore
/// fails under `CREATE_NO_WINDOW` / redirected stdio. Embedding the password in
/// the switch is the only reliable non-interactive interface on Windows.
pub(super) fn seven_zip_password_arg(password: &str) -> OsString {
    let mut arg = OsString::from("-p");
    arg.push(password);
    arg
}

pub(super) fn validate_archive_container(
    archive: &Path,
    expected_format: ArchiveFormat,
    tools: &RecoveryToolPaths,
    cancellation: &CancellationToken,
) -> Result<Option<ArchiveExtractionBudget>, RecoveryError> {
    let mut request = ProcessRequest::new(&tools.seven_zip);
    request.args = vec![
        OsString::from("l"),
        OsString::from("-slt"),
        OsString::from("-y"),
        OsString::from("-bd"),
        OsString::from("-p__arcrecall_probe__"),
        archive.as_os_str().to_owned(),
    ];
    request.current_dir = tools.seven_zip.parent().map(Path::to_path_buf);
    request.timeout = Duration::from_secs(2 * 60);
    request.max_output_bytes = SEVEN_ZIP_LIST_OUTPUT_LIMIT;
    let output = run_checked(&request, cancellation)?;
    let detected_types = seven_zip_archive_types(&output);

    if detected_types
        .iter()
        .any(|detected| archive_type_matches(expected_format, detected))
        || (detected_types.is_empty() && is_password_rejection(&output))
    {
        // Only a complete, successful listing can replace the extraction preflight.
        return Ok(output
            .success
            .then(|| parse_seven_zip_extraction_budget(&output).ok())
            .flatten());
    }

    if !detected_types.is_empty() {
        return Err(RecoveryError::InvalidArchive(format!(
            "7-Zip 将候选识别为 {}，不是受支持的 {} 归档",
            detected_types.join(" / "),
            expected_format.label()
        )));
    }
    Err(RecoveryError::InvalidArchive(process_failure_detail(
        &output,
    )))
}

pub(super) fn seven_zip_archive_types(output: &ProcessOutput) -> Vec<String> {
    output
        .stdout
        .lines()
        .chain(output.stderr.lines())
        .filter_map(|line| {
            line.trim()
                .strip_prefix("Type = ")
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        })
        .collect()
}

pub(super) fn archive_type_matches(format: ArchiveFormat, detected: &str) -> bool {
    match format {
        ArchiveFormat::SevenZip => detected.eq_ignore_ascii_case("7z"),
        ArchiveFormat::Zip => detected.eq_ignore_ascii_case("zip"),
        ArchiveFormat::Tar => detected.eq_ignore_ascii_case("tar"),
        ArchiveFormat::Gzip => detected.eq_ignore_ascii_case("gzip"),
        ArchiveFormat::Xz => detected.eq_ignore_ascii_case("xz"),
        ArchiveFormat::Rar3 | ArchiveFormat::Rar5 => detected
            .get(..3)
            .is_some_and(|value| value.eq_ignore_ascii_case("rar")),
    }
}

pub(super) fn verify_password(
    archive: &Path,
    password: &str,
    tools: &RecoveryToolPaths,
    cancellation: &CancellationToken,
) -> Result<bool, RecoveryError> {
    let mut request = archive_content_request(&tools.seven_zip);
    request.args = vec![
        OsString::from("t"),
        OsString::from("-y"),
        OsString::from("-bd"),
        OsString::from("-bso0"),
        seven_zip_password_arg(password),
        archive.as_os_str().to_owned(),
    ];
    request.max_output_bytes = 1024 * 1024;
    let output = run_checked(&request, cancellation)?;
    if output.success {
        return Ok(true);
    }
    if is_password_rejection(&output) {
        return Ok(false);
    }
    Err(RecoveryError::InvalidArchive(process_failure_detail(
        &output,
    )))
}

pub(super) fn extract_with_password(
    input: &RecoveryInput<'_>,
    tools: &RecoveryToolPaths,
    password: &str,
    cancellation: &CancellationToken,
    report: &mut impl FnMut(RecoveryUpdate),
) -> Result<(), RecoveryError> {
    let job = input.job;
    ensure_not_cancelled(cancellation)?;
    let declared = timed_operation(RecoveryOperation::Preflight, report, |_| {
        if let Some(listing) = input.cached_listing.filter(|listing| listing.is_current()) {
            check_extraction_budget(listing.budget, input.archive_bytes, input.disk_budget)?;
            Ok(listing.budget)
        } else {
            validate_extraction_budget(
                &job.archive_path,
                input.archive_bytes,
                password,
                tools,
                cancellation,
                input.disk_budget,
            )
        }
    })?;
    timed_operation(RecoveryOperation::Extraction, report, |report| {
        extract_preflighted(input, tools, password, cancellation, declared, report, None)
    })
}

pub(super) fn extract_preflighted(
    input: &RecoveryInput<'_>,
    tools: &RecoveryToolPaths,
    password: &str,
    cancellation: &CancellationToken,
    declared: ArchiveExtractionBudget,
    report: &mut dyn FnMut(RecoveryUpdate),
    selection_file: Option<&Path>,
) -> Result<(), RecoveryError> {
    let job = input.job;
    let (remaining_bytes, remaining_entries) = input.disk_budget.remaining();
    check_extraction_budget(declared, input.archive_bytes, input.disk_budget)?;
    super::disk_budget::check_free_space(&job.output_directory, declared.total_bytes)?;
    let baseline = super::disk_budget::directory_usage(
        &job.output_directory,
        u64::MAX,
        u64::MAX,
        cancellation,
    )?;
    // Reserve before spawning. Failed extractions still count conservatively.
    input
        .disk_budget
        .consume(declared.total_bytes, declared.entry_count)?;
    report(RecoveryUpdate::stage(
        RecoveryPhase::Extracting,
        Some("7-Zip"),
        format!(
            "正在安全解压到 {}。",
            path_for_display(&job.output_directory)
        ),
    ));
    fs::create_dir_all(&job.output_directory)?;
    let mut request = archive_content_request(&tools.seven_zip);
    request.args = vec![
        OsString::from("x"),
        OsString::from("-y"),
        // Rename incoming files on collision instead of silently overwriting
        // anything already present in a custom output directory.
        OsString::from("-aou"),
        OsString::from("-bd"),
        OsString::from("-bso0"),
        seven_zip_password_arg(password),
        OsString::from(format!("-o{}", job.output_directory.display())),
        job.archive_path.as_os_str().to_owned(),
    ];
    request.max_output_bytes = 4 * 1024 * 1024;
    if let Some(list) = selection_file {
        request.args.extend([
            "-spd".into(),
            "-scsUTF-8".into(),
            OsString::from(format!("-i@{}", list.display())),
        ]);
    }
    let mut last_check = std::time::Instant::now();
    let mut limit_error = None;
    let output = super::super::runner::run_process_observed(
        &request,
        Some(cancellation),
        |_| {},
        || {
            if last_check.elapsed() < Duration::from_millis(500) {
                return Ok(());
            }
            let result =
                super::disk_budget::check_free_space(&job.output_directory, 0).and_then(|_| {
                    super::disk_budget::directory_usage(
                        &job.output_directory,
                        baseline.0.saturating_add(remaining_bytes),
                        baseline.1.saturating_add(remaining_entries),
                        cancellation,
                    )
                    .map(|_| ())
                });
            // A slow scan must still leave time before the next scan.
            last_check = std::time::Instant::now();
            if let Err(error) = result {
                if matches!(error, RecoveryError::Cancelled) {
                    // Let the runner terminate the child with its cancellation error.
                    return Ok(());
                }
                let message = error.to_string();
                limit_error = Some(error);
                return Err(std::io::Error::other(message));
            }
            Ok(())
        },
    );
    if let Some(error) = limit_error {
        return Err(error);
    }
    let output = output.map_err(|error| match error {
        super::super::runner::ProcessRunnerError::Cancelled => RecoveryError::Cancelled,
        other => RecoveryError::Process(other.to_string()),
    })?;
    if !output.success {
        return Err(process_failure("7-Zip 解压", &output));
    }
    let actual = super::disk_budget::directory_usage(
        &job.output_directory,
        baseline.0.saturating_add(remaining_bytes),
        baseline.1.saturating_add(remaining_entries),
        cancellation,
    )?;
    input.disk_budget.consume(
        actual
            .0
            .saturating_sub(baseline.0)
            .saturating_sub(declared.total_bytes),
        actual
            .1
            .saturating_sub(baseline.1)
            .saturating_sub(declared.entry_count),
    )?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ArchiveExtractionBudget {
    pub(super) entry_count: u64,
    pub(super) total_bytes: u64,
}

/// Task-local cache bound to every volume, invalidated when any volume changes.
pub(super) struct CachedArchiveListing {
    budget: ArchiveExtractionBudget,
    volumes: Vec<(PathBuf, u64, std::time::SystemTime)>,
}

impl CachedArchiveListing {
    pub(super) fn capture(budget: ArchiveExtractionBudget, paths: &[PathBuf]) -> Option<Self> {
        let volumes = paths
            .iter()
            .map(|path| {
                let metadata = fs::metadata(path).ok()?;
                Some((path.clone(), metadata.len(), metadata.modified().ok()?))
            })
            .collect::<Option<Vec<_>>>()?;
        (!volumes.is_empty()).then_some(Self { budget, volumes })
    }

    fn is_current(&self) -> bool {
        self.volumes.iter().all(|(path, length, modified)| {
            fs::metadata(path).is_ok_and(|metadata| {
                metadata.len() == *length && metadata.modified().ok() == Some(*modified)
            })
        })
    }

    pub(super) fn with_budget(mut self, budget: ArchiveExtractionBudget) -> Option<Self> {
        self.budget = budget;
        self.is_current().then_some(self)
    }
}

fn validate_extraction_budget(
    archive: &Path,
    archive_bytes: u64,
    password: &str,
    tools: &RecoveryToolPaths,
    cancellation: &CancellationToken,
    disk_budget: &super::TaskDiskBudget,
) -> Result<ArchiveExtractionBudget, RecoveryError> {
    let mut request = ProcessRequest::new(&tools.seven_zip);
    request.args = vec![
        OsString::from("l"),
        OsString::from("-slt"),
        OsString::from("-y"),
        OsString::from("-bd"),
        seven_zip_password_arg(password),
        archive.as_os_str().to_owned(),
    ];
    request.current_dir = tools.seven_zip.parent().map(Path::to_path_buf);
    request.timeout = Duration::from_secs(5 * 60);
    request.max_output_bytes = SEVEN_ZIP_LIST_OUTPUT_LIMIT;
    let output = run_checked(&request, cancellation)?;
    if !output.success {
        return Err(process_failure("7-Zip 安全预检", &output));
    }
    let budget = parse_seven_zip_extraction_budget(&output)?;
    check_extraction_budget(budget, archive_bytes, disk_budget)?;
    Ok(budget)
}

pub(super) fn check_extraction_budget(
    budget: ArchiveExtractionBudget,
    archive_bytes: u64,
    disk_budget: &super::TaskDiskBudget,
) -> Result<(), RecoveryError> {
    let (max_bytes, max_entries) = disk_budget.remaining();
    super::disk_budget::check_extraction_limits(
        max_bytes,
        max_entries,
        archive_bytes,
        budget.total_bytes,
        budget.entry_count,
    )
}

pub(super) fn parse_seven_zip_extraction_budget(
    output: &ProcessOutput,
) -> Result<ArchiveExtractionBudget, RecoveryError> {
    if output.stdout_truncated || output.stderr_truncated {
        return Err(RecoveryError::Message(
            "归档条目清单过大，无法在安全预算内完成预检。".into(),
        ));
    }

    let mut inside_entries = false;
    let mut saw_separator = false;
    let mut entry_count = 0u64;
    let mut total_bytes = 0u64;
    let mut entry_has_name = false;
    let mut entry_has_size = false;
    for line in output.stdout.lines() {
        let line = line.trim();
        if line == "----------" {
            inside_entries = true;
            saw_separator = true;
            continue;
        }
        if !inside_entries {
            continue;
        }
        if line.is_empty() {
            entry_has_name = false;
            entry_has_size = false;
            continue;
        }
        if line.strip_prefix("Path = ").is_some() {
            entry_count = entry_count.saturating_add(1);
            entry_has_name = true;
        } else if let Some(size) = line.strip_prefix("Size = ") {
            if !entry_has_name && !entry_has_size {
                entry_count = entry_count.saturating_add(1);
            }
            entry_has_size = true;
            let size = size.trim().parse::<u64>().map_err(|_| {
                RecoveryError::Message("7-Zip 返回了无法解析的归档展开大小。".into())
            })?;
            total_bytes = total_bytes.saturating_add(size);
        }
    }

    if !saw_separator {
        return Err(RecoveryError::Message(
            "7-Zip 未返回可验证的归档条目清单。".into(),
        ));
    }

    Ok(ArchiveExtractionBudget {
        entry_count,
        total_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_cache_is_invalidated_by_any_changed_or_missing_volume() {
        let directory = tempfile::tempdir().unwrap();
        let paths = vec![
            directory.path().join("sample.z01"),
            directory.path().join("sample.zip"),
        ];
        for path in &paths {
            fs::write(path, b"volume").unwrap();
        }
        let budget = ArchiveExtractionBudget {
            entry_count: 1,
            total_bytes: 7,
        };
        let cache = CachedArchiveListing::capture(budget, &paths).unwrap();
        assert!(cache.is_current());
        fs::write(&paths[1], b"changed-volume").unwrap();
        assert!(!cache.is_current());
        assert!(cache.with_budget(budget).is_none());
        let cache = CachedArchiveListing::capture(budget, &paths).unwrap();
        fs::remove_file(&paths[0]).unwrap();
        assert!(!cache.is_current());
        assert!(CachedArchiveListing::capture(budget, &paths).is_none());
    }

    #[test]
    fn content_processing_allows_long_archives_and_keeps_the_tool_directory() {
        let executable = Path::new("tools").join("7z.exe");
        let request = archive_content_request(&executable);
        assert_eq!(request.timeout, Duration::from_secs(24 * 60 * 60));
        assert_eq!(request.current_dir.as_deref(), Some(Path::new("tools")));
    }

    #[test]
    fn expansion_ratio_uses_the_entire_physical_archive_size() {
        let limits = super::super::TaskDiskBudget::default();
        let budget = ArchiveExtractionBudget {
            entry_count: 1,
            total_bytes: 20 * 1024 * 1024 * 1024,
        };
        assert!(check_extraction_budget(budget, 100 * 1024 * 1024, &limits).is_ok());
        assert!(check_extraction_budget(budget, 1024 * 1024, &limits).is_err());
    }

    #[test]
    fn large_inputs_do_not_bypass_absolute_or_entry_limits() {
        let limits = super::super::TaskDiskBudget::default();
        assert!(
            check_extraction_budget(
                ArchiveExtractionBudget {
                    entry_count: 1,
                    total_bytes: super::super::disk_budget::DEFAULT_TASK_MAX_BYTES + 1,
                },
                u64::MAX,
                &limits,
            )
            .is_err()
        );
        assert!(
            check_extraction_budget(
                ArchiveExtractionBudget {
                    entry_count: super::super::disk_budget::DEFAULT_TASK_MAX_ENTRIES + 1,
                    total_bytes: 1,
                },
                u64::MAX,
                &limits,
            )
            .is_err()
        );
    }

    #[test]
    fn configured_and_remaining_budgets_apply_to_cached_and_selected_entries() {
        let declared = ArchiveExtractionBudget {
            total_bytes: 101 * 1024 * 1024 * 1024,
            entry_count: 100_001,
        };
        let limits = super::super::TaskDiskBudget::new(200 * 1024 * 1024 * 1024, 200_000);
        assert!(check_extraction_budget(declared, 1024 * 1024 * 1024, &limits).is_ok());
        assert!(check_extraction_budget(declared, 1024, &limits).is_err());
        limits.consume(100 * 1024 * 1024 * 1024, 100_000).unwrap();
        assert!(check_extraction_budget(declared, u64::MAX, &limits).is_err());
        let small = super::super::TaskDiskBudget::new(1024, 1);
        assert!(
            check_extraction_budget(
                ArchiveExtractionBudget {
                    total_bytes: 2,
                    entry_count: 2
                },
                1024,
                &small
            )
            .is_err()
        );
    }
}

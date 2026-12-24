use super::*;
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveActionRequest {
    pub path: PathBuf,
    pub password: Option<String>,
    /// None tests the whole archive; Some selects exact files or directory subtrees.
    pub selected_paths: Option<Vec<String>>,
    pub output_parent: Option<PathBuf>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveActionResult {
    pub output_directory: Option<String>,
    pub entry_count: usize,
    pub message: String,
}

pub fn run_archive_action(
    request: &ArchiveActionRequest,
    seven_zip: &Path,
    workspace: &Path,
    cancellation: &CancellationToken,
) -> Result<ArchiveActionResult, String> {
    run_archive_action_with_limits(
        request,
        seven_zip,
        workspace,
        cancellation,
        &crate::settings::ExtractionLimits::default(),
    )
}

pub fn run_archive_action_with_limits(
    request: &ArchiveActionRequest,
    seven_zip: &Path,
    workspace: &Path,
    cancellation: &CancellationToken,
    limits: &crate::settings::ExtractionLimits,
) -> Result<ArchiveActionResult, String> {
    action(request, seven_zip, workspace, cancellation, limits).map_err(|error| {
        if cancellation.is_cancelled() && !error.contains("无法清理") {
            "操作已取消。".into()
        } else {
            error
        }
    })
}

fn action(
    request: &ArchiveActionRequest,
    seven_zip: &Path,
    workspace: &Path,
    cancellation: &CancellationToken,
    limits: &crate::settings::ExtractionLimits,
) -> Result<ArchiveActionResult, String> {
    let (analysis, mut explicit_type) = {
        let _stem_cache = ScopedStemGroupCache::enter();
        let analysis = analyze_archive_cancellable(&request.path, Some(cancellation))
            .map_err(|e| e.to_string())?;
        let explicit_type = analysis
            .seven_zip_single_volume_type_arg_cancellable(Some(cancellation))
            .map_err(|e| e.to_string())?;
        (analysis, explicit_type)
    };
    let budget = TaskDiskBudget::new(
        u64::from(limits.max_gib) * 1024 * 1024 * 1024,
        u64::from(limits.max_entries),
    );
    let materialized = materialize_split_archive(&analysis, workspace, cancellation, &budget)
        .map_err(|e| e.to_string())?;
    let mut archive = materialized
        .as_ref()
        .map(|m| m.primary_path().to_path_buf())
        .unwrap_or_else(|| PathBuf::from(&analysis.archive_path));
    let mut archive_bytes = analysis.file_size;
    if is_lz4_frame(&archive).map_err(|e| e.to_string())? {
        archive =
            materialize_lz4_archive(&archive, analysis.format, workspace, cancellation, &budget)
                .map_err(|e| e.to_string())?
                .ok_or("无法准备内部归档。")?;
        archive_bytes = fs::metadata(&archive).map_err(|e| e.to_string())?.len();
        explicit_type = Some(analysis.format.seven_zip_type_arg());
    }
    let tools = RecoveryToolPaths {
        seven_zip: seven_zip.into(),
        hashcat: PathBuf::new(),
        john_tools_directory: PathBuf::new(),
        perl: PathBuf::new(),
    };
    let password = request
        .password
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("__arcrecall_probe__");
    if request.selected_paths.is_none() {
        let mut process = ProcessRequest::new(seven_zip);
        process.current_dir = seven_zip.parent().map(Path::to_path_buf);
        process.timeout = std::time::Duration::from_secs(24 * 60 * 60);
        process.max_output_bytes = 1024 * 1024;
        process.args = vec!["t".into(), "-y".into(), "-bd".into(), "-bso0".into()];
        if let Some(type_arg) = explicit_type {
            process.args.push(type_arg.into());
        }
        process.args.extend([
            seven_zip::seven_zip_password_arg(password),
            "--".into(),
            archive.into_os_string(),
        ]);
        let output =
            run_process(&process, Some(cancellation)).map_err(|_| "完整性检查未完成，请重试。")?;
        if !output.success {
            return Err(
                "检查未通过：密码不正确、分卷缺失或归档损坏。请确认密码与所有分卷后重试。".into(),
            );
        }
        return Ok(ArchiveActionResult {
            output_directory: None,
            entry_count: 0,
            message: "完整性检查通过，当前归档所有条目均可读取；未展开检查嵌套归档。".into(),
        });
    }
    // Rebuild from the current source before extraction; a retained UI index is
    // never used as authority for filesystem writes.
    let listing = super::super::preview::ArchivePreviewIndex::build_prepared(
        &archive,
        analysis.format,
        explicit_type,
        Some(password),
        seven_zip,
        workspace,
        cancellation,
    )?;
    let selected = listing.select(request.selected_paths.as_deref().unwrap_or_default())?;
    let declared = seven_zip::ArchiveExtractionBudget {
        entry_count: selected.len() as u64,
        total_bytes: selected
            .iter()
            .map(|e| e.size)
            .fold(0u64, u64::saturating_add),
    };
    seven_zip::check_extraction_budget(declared, archive_bytes, &budget)
        .map_err(|e| e.to_string())?;
    let parent = request
        .output_parent
        .as_ref()
        .ok_or("请选择输出位置。")?
        .canonicalize()
        .map_err(|_| "输出位置不存在或无法访问。")?;
    if !parent.is_dir() {
        return Err("输出位置必须是文件夹。".into());
    }
    // A fresh directory prevents collisions and preexisting links. Failed outputs are removed.
    let output = tempfile::Builder::new()
        .prefix("ArcRecall-selected-")
        .tempdir_in(parent)
        .map_err(|e| e.to_string())?;
    let list_path = workspace.join("selected.txt");
    fs::write(
        &list_path,
        selected
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .map_err(|e| e.to_string())?;
    let job = RecoveryJob {
        archive_path: archive,
        output_directory: output.path().into(),
        dictionary_path: PathBuf::new(),
        dictionary_count: 0,
        known_password: None,
        checkpoint: None,
        work_directory: workspace.into(),
    };
    let input = RecoveryInput {
        job: &job,
        archive_bytes,
        disk_budget: &budget,
        cached_listing: None,
        seven_zip_type_arg: explicit_type,
    };
    let extraction = seven_zip::extract_preflighted(
        &input,
        &tools,
        password,
        cancellation,
        declared,
        &mut |_| {},
        Some(&list_path),
    )
    .and_then(|_| ensure_not_cancelled(cancellation));
    if extraction.is_err() {
        let output_path = path_for_display(output.path());
        output
            .close()
            .map_err(|_| format!("操作未完成，无法清理临时输出，请检查：{output_path}"))?;
        return Err("选择性解压未完成：请检查密码、归档和磁盘空间；未完成的输出已清理。".into());
    }
    let count = selected.len();
    Ok(ArchiveActionResult {
        output_directory: Some(path_for_display(&output.keep())),
        entry_count: count,
        message: format!("已提取 {count} 个条目，保留归档内部目录结构。"),
    })
}

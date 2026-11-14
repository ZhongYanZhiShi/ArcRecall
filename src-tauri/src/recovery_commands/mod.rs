mod task;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use arc_recall_core::{
    ArchiveAnalysis, CancellationToken, DEFAULT_RECURSIVE_MAX_ARCHIVES, DictionaryCandidateStore,
    DictionaryError, RecoveryComputeDevice, RecoveryComputeMode, RecoveryDictionary, RecoveryError,
    RecoveryHistoryStore, RecoveryJob, RecoveryOperation, RecoveryPhase, RecoveryTiming,
    RecursiveRecoveryOptions, analyze_archive, fingerprint_archive_sha256_with_cancellation,
    path_for_display, recover_and_extract_recursive_lazy, resume_recursive_scan_lazy,
};
use serde::Deserialize;
use tauri::State;

use crate::LogLevel;
use crate::engine_commands::{recovery_tool_paths, require_seven_zip};
use crate::history_support::{history_password_by_fingerprint, save_recovered_history};
use crate::task_coordination::TaskStartReservation;
use crate::{AppState, current_time_ms, ensure_no_active_archive_task, write_log};
use task::{
    RecoveryResumeContext, RecoveryTaskCompletionGuard, RecoveryTaskEvent, accumulate_timing,
    append_current_recovery_event, append_recovery_update_event, catch_recovery_panic,
    persist_recovery_completion, recovery_failure_kind, update_recovery_preparation,
};

pub(crate) use task::{RecoveryTaskHandle, RecoveryTaskStatus};

static RECOVERY_TASK_SEQUENCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecoveryStartRequest {
    #[serde(default)]
    checkpoint_id: Option<String>,
    queue_entry_id: Option<u32>,
    #[serde(default)]
    dictionary_group: Option<String>,
    archive_path: String,
    #[serde(default)]
    rescan_task_id: Option<String>,
    output_directory: Option<String>,
    known_password: Option<String>,
    #[serde(default)]
    avoid_output_collision: bool,
    #[serde(default = "default_recursive_recovery")]
    recursive: bool,
    #[serde(default)]
    compute_mode: RecoveryComputeMode,
}

fn default_recursive_recovery() -> bool {
    true
}

#[tauri::command]
pub(crate) async fn archive_analyze(
    state: State<'_, AppState>,
    path: String,
) -> Result<ArchiveAnalysis, String> {
    let result = tauri::async_runtime::spawn_blocking(move || {
        analyze_archive(path).map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())
    .and_then(|result| result);
    match &result {
        Ok(analysis) => write_log(
            &state.logger,
            LogLevel::Debug,
            "recovery",
            "archive.analyzed",
            "归档分析已完成。",
            [("format".into(), analysis.format_label.clone())],
        ),
        Err(_) => write_log(
            &state.logger,
            LogLevel::Warn,
            "recovery",
            "archive.analysis_failed",
            "归档分析失败。",
            std::iter::empty(),
        ),
    }
    result
}

#[tauri::command]
pub(crate) async fn recovery_start(
    state: State<'_, AppState>,
    request: RecoveryStartRequest,
) -> Result<RecoveryTaskStatus, String> {
    ensure_no_active_archive_task(&state)?;
    let mut record = arc_recall_core::task_records::TaskRecord {
        task_id: next_recovery_task_id(),
        archive_path: request.archive_path.clone(),
        output_directory: request.output_directory.clone().unwrap_or_default(),
        started_at_ms: current_time_ms(),
        elapsed_ms: 0,
        state: "failed".into(),
        failure_kind: Some("Preparation".into()),
        recursive: request.recursive,
        compute_mode: if request.compute_mode == RecoveryComputeMode::CpuOnly {
            "cpuOnly"
        } else {
            "gpuPreferred"
        }
        .into(),
        dictionary_group: request.dictionary_group.clone(),
        pending_archive_paths: Vec::new(),
        skipped_scan_directories: Vec::new(),
        ..Default::default()
    };
    let result = recovery_start_inner(state.clone(), request).await;
    if result.is_err() {
        let _maintenance = state.data_maintenance.lock().map_err(|e| e.to_string())?;
        record.elapsed_ms = current_time_ms().saturating_sub(record.started_at_ms);
        let saved = arc_recall_core::task_records::TaskRecordStore::open(
            &state.paths.root.join("task-records.db"),
        )
        .and_then(|store| store.save(&record));
        if saved.is_err() {
            return result.map_err(|error| format!("{error}（任务记录也未能保存）"));
        }
    }
    result
}

async fn recovery_start_inner(
    state: State<'_, AppState>,
    mut request: RecoveryStartRequest,
) -> Result<RecoveryTaskStatus, String> {
    let task_lease = state.lifecycle.begin()?;
    let cancellation = task_lease.cancellation.clone();
    let start_reservation = TaskStartReservation::acquire(
        &state.archive_task_starting,
        "另一个归档任务正在启动，请勿重复提交。",
    )?;
    if let Some(id) = request.checkpoint_id.clone() {
        if request.queue_entry_id.is_some() || request.rescan_task_id.is_some() {
            return Err("断点继续不能与队列或补扫请求混用。".into());
        }
        let root = state.paths.root.join("recovery-checkpoints");
        let checkpoint = tauri::async_runtime::spawn_blocking(move || {
            arc_recall_core::recovery_checkpoint_info(&root, &id).map_err(|e| e.to_string())
        })
        .await
        .map_err(|e| e.to_string())??;
        if checkpoint.busy {
            return Err("该断点正在使用。".into());
        }
        request.archive_path = checkpoint.archive_path;
        request.output_directory = Some(checkpoint.output_directory);
        request.compute_mode = checkpoint.compute_mode;
        request.recursive = checkpoint.recursive;
        request.dictionary_group = None;
        request.known_password = None;
        request.avoid_output_collision = true;
    }
    write_log(
        &state.logger,
        LogLevel::Debug,
        "recovery",
        "recovery.requested",
        "收到恢复任务请求。",
        [(
            "mode".into(),
            if request.known_password.is_some() {
                "known".into()
            } else {
                "dictionary".into()
            },
        )],
    );
    ensure_no_active_archive_task(&state)?;

    if let Some(id) = request.queue_entry_id {
        let journal = Arc::clone(&state.queue_journal);
        let path = request.archive_path.clone();
        tauri::async_runtime::spawn_blocking(move || {
            journal
                .lock()
                .map_err(|e| e.to_string())?
                .validate(id, &path)
        })
        .await
        .map_err(|e| e.to_string())??;
    }

    let resume = if let Some(task_id) = request.rescan_task_id.as_deref() {
        let current = state
            .recovery_task
            .lock()
            .map_err(|error| error.to_string())?;
        let handle = current
            .as_ref()
            .filter(|handle| handle.id == task_id)
            .ok_or("该任务已不在当前会话中，无法补扫；请直接选择未扫描目录中的归档。")?;
        let previous = handle.status.lock().map_err(|error| error.to_string())?;
        let resume = previous
            .resume
            .clone()
            .filter(|context| !context.result.skipped_scan_directories.is_empty())
            .ok_or("当前任务没有可补扫目录。")?;
        request.output_directory = Some(previous.output_directory.clone());
        request.known_password = previous.recovered_password.clone();
        request.avoid_output_collision = false;
        request.compute_mode = previous.compute_mode;
        request.recursive = true;
        request.dictionary_group = previous.dictionary_group.clone();
        Some(resume)
    } else {
        None
    };
    let (archive_path, analysis) = if let Some(resume) = &resume {
        (
            PathBuf::from(&resume.analysis.archive_path),
            resume.analysis.clone(),
        )
    } else {
        let requested_path = PathBuf::from(&request.archive_path);
        tauri::async_runtime::spawn_blocking(move || {
            let path = std::fs::canonicalize(requested_path)
                .map_err(|error| format!("无法解析归档路径：{error}"))?;
            let analysis = analyze_archive(&path).map_err(|error| error.to_string())?;
            Ok::<_, String>((path, analysis))
        })
        .await
        .map_err(|error| error.to_string())??
    };
    if cancellation.is_cancelled() {
        return Err("恢复任务已取消。".into());
    }
    let manual_password = request
        .known_password
        .as_deref()
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let mut output_directory = request
        .output_directory
        .as_deref()
        .filter(|path| !path.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(&analysis.suggested_output_directory));
    if !output_directory.is_absolute() {
        return Err("输出目录必须使用绝对路径。".into());
    }
    if request.avoid_output_collision {
        output_directory = resolve_available_output_directory(&output_directory);
    }
    if output_directory.is_file() {
        return Err("输出位置已存在且不是目录。".into());
    }

    require_seven_zip(&state).await?;
    if cancellation.is_cancelled() {
        return Err("恢复任务已取消。".into());
    }
    let tools = recovery_tool_paths(&state)?;
    let recovery_settings = state
        .settings
        .lock()
        .map_err(|error| error.to_string())?
        .load()
        .map_err(|error| error.to_string())?
        .recovery;

    if let Some(group) = &request.dictionary_group {
        let groups = state
            .dictionary
            .lock()
            .map_err(|e| e.to_string())?
            .groups()
            .map_err(|e| e.to_string())?;
        if !groups.contains(group) {
            return Err("所选字典分组已不存在，请重新选择。".into());
        }
    }
    let task_id = next_recovery_task_id();
    let work_directory = state.recovery_session.directory().join(&task_id);
    let dictionary_path = work_directory.join("dictionary.txt");
    let started_at_ms = current_time_ms();
    let initial_message = if resume.is_some() {
        "补扫任务已启动，将检查此前未扫描的目录（本次不限直属文件数）。"
    } else if manual_password.is_some() {
        "恢复任务已启动，正在优先检查免密与手动密码。"
    } else {
        "恢复任务已启动。"
    }
    .to_owned();
    let initial_events = VecDeque::from([RecoveryTaskEvent {
        sequence: 1,
        elapsed_ms: 0,
        phase: RecoveryPhase::Preparing,
        engine: None,
        message: initial_message.clone(),
        archive_path: Some(analysis.archive_path.clone()),
        recursive_depth: 0,
        attempted_count: None,
        total_count: None,
        scanned_file_count: None,
        scan_progress: false,
    }]);

    let status = Arc::new(Mutex::new(RecoveryTaskStatus {
        task_id: task_id.clone(),
        dictionary_group: request.dictionary_group.clone(),
        phase: RecoveryPhase::Preparing,
        running: true,
        completed: false,
        success: false,
        cancelled: false,
        failure_kind: None,
        failure_phase: None,
        gpu_started: false,
        hashcat_progress: None,
        dictionary_progress: None,
        archive_path: analysis.archive_path.clone(),
        archive_format: analysis.format,
        archive_format_label: analysis.format_label.clone(),
        engine: None,
        message: initial_message,
        candidate_count: 0,
        attempted_count: 0,
        started_at_ms,
        elapsed_ms: 0,
        recovered_password: None,
        output_directory: path_for_display(&output_directory),
        compute_mode: request.compute_mode,
        recursive_enabled: request.recursive,
        recursive_max_depth: recovery_settings.extraction_limits.max_depth,
        recursive_depth: 0,
        current_archive_path: Some(analysis.archive_path.clone()),
        current_archive_format_label: Some(analysis.format_label.clone()),
        nested_archive_count: 0,
        extracted_nested_archive_count: 0,
        skipped_nested_archive_count: 0,
        scanned_file_count: 0,
        root_extraction_completed: false,
        depth_limit_reached: false,
        count_limit_reached: false,
        events: initial_events,
        archive_tree: Vec::new(),
        completed_archive_paths: Vec::new(),
        skipped_archive_paths: Vec::new(),
        pending_archive_paths: Vec::new(),
        scan_interrupted: false,
        budget_limit_reached: false,
        skipped_scan_directories: Vec::new(),
        content_directories: Vec::new(),
        timings: Vec::new(),
        resume: None,
    }));
    let record_path = state.paths.root.join("task-records.db");
    arc_recall_core::task_records::TaskRecordStore::open(&record_path)?.save_for_session(
        &status.lock().map_err(|e| e.to_string())?.record(),
        state.recovery_session.directory(),
    )?;
    {
        let mut current = state
            .recovery_task
            .lock()
            .map_err(|error| error.to_string())?;
        *current = Some(RecoveryTaskHandle {
            id: task_id,
            cancellation: cancellation.clone(),
            status: Arc::clone(&status),
        });
    }

    let initial = status.lock().map_err(|error| error.to_string())?.clone();
    write_log(
        &state.logger,
        LogLevel::Info,
        "recovery",
        "recovery.started",
        "恢复任务已启动。",
        [
            ("task_id".into(), initial.task_id.clone()),
            (
                "archive_format".into(),
                initial.archive_format_label.clone(),
            ),
            (
                "candidate_count".into(),
                initial.candidate_count.to_string(),
            ),
        ],
    );
    let job = RecoveryJob {
        archive_path,
        output_directory,
        dictionary_path: dictionary_path.clone(),
        dictionary_count: 0,
        known_password: manual_password,
        checkpoint: Some(arc_recall_core::RecoveryCheckpointOptions {
            directory: state.paths.root.join("recovery-checkpoints"),
            resume_id: request.checkpoint_id.clone(),
            output_directory: None,
            recursive: request.recursive,
        }),
        work_directory: work_directory.clone(),
    };
    let status_for_worker = Arc::clone(&status);
    let status_for_history = Arc::clone(&status);
    let status_for_updates = Arc::clone(&status);
    let status_for_dictionary = Arc::clone(&status);
    let dictionary_database_path = state.paths.database.clone();
    let dictionary_cancellation = cancellation.clone();
    let history_database_path = state.paths.database.clone();
    let success_database_path = state.paths.database.clone();
    let analysis_for_history = analysis.clone();
    let logger_for_worker = Arc::clone(&state.logger);
    let logger_for_updates = Arc::clone(&state.logger);
    let worker_task_id = initial.task_id.clone();
    let update_task_id = initial.task_id.clone();
    let queue_journal = Arc::clone(&state.queue_journal);
    let queue_entry_id = request.queue_entry_id;
    std::thread::spawn(move || {
        let _task_lease = task_lease;
        let mut job = job;
        let mut precomputed_fingerprint_sha256 = None;
        let mut completion_guard =
            RecoveryTaskCompletionGuard::new(Arc::clone(&status_for_worker), work_directory)
                .with_record_path(record_path);
        let mut last_logged_phase = None;
        let outcome = catch_recovery_panic(|| {
            if resume.is_none() && job.known_password.is_none() && request.checkpoint_id.is_none() {
                update_recovery_preparation(
                    &status_for_history,
                    "正在后台计算完整归档指纹并查找本机历史密码。",
                );
                let fingerprint_started = std::time::Instant::now();
                let (preferred_password, fingerprint_sha256) = resolve_preferred_recovery_password(
                    &analysis_for_history,
                    &history_database_path,
                    &cancellation,
                )?;
                if let Ok(mut status) = status_for_history.lock() {
                    accumulate_timing(
                        &mut status,
                        RecoveryTiming {
                            operation: RecoveryOperation::Fingerprint,
                            duration_ms: fingerprint_started.elapsed().as_millis() as u64,
                        },
                    );
                }
                job.known_password = preferred_password;
                precomputed_fingerprint_sha256 = fingerprint_sha256;
                update_recovery_preparation(
                    &status_for_history,
                    if job.known_password.is_some() {
                        "已命中本机历史密码，正在优先复验。"
                    } else {
                        "未命中可复用的历史密码，正在检查归档。"
                    },
                );
            }
            let prepare_dictionary = move || {
                if dictionary_cancellation.is_cancelled() {
                    return Err(RecoveryError::Cancelled);
                }
                let store =
                    DictionaryCandidateStore::open(dictionary_database_path).map_err(|error| {
                        RecoveryError::Message(format!("打开全局字典失败：{error}"))
                    })?;
                let candidate_count = store
                    .export_wordlist_group(
                        &dictionary_path,
                        &dictionary_cancellation,
                        request.dictionary_group.as_deref(),
                    )
                    .map_err(|error| match error {
                        DictionaryError::Cancelled => RecoveryError::Cancelled,
                        other => RecoveryError::Message(format!("准备恢复字典失败：{other}")),
                    })?;
                if let Ok(mut task_status) = status_for_dictionary.lock() {
                    task_status.candidate_count = candidate_count;
                }
                Ok(RecoveryDictionary {
                    path: dictionary_path,
                    candidate_count,
                })
            };
            let report = |update: arc_recall_core::RecoveryUpdate| {
                if let Some(timing) = update.timing.clone() {
                    if let Ok(mut status) = status_for_updates.lock() {
                        accumulate_timing(&mut status, timing);
                    }
                    return;
                }
                let event_update = update.clone();
                if last_logged_phase != Some(update.phase) {
                    write_log(
                        &logger_for_updates,
                        LogLevel::Debug,
                        "recovery",
                        "recovery.phase_changed",
                        "恢复任务阶段已切换。",
                        [
                            ("task_id".into(), update_task_id.clone()),
                            ("phase".into(), format!("{:?}", update.phase).to_lowercase()),
                            ("engine".into(), update.engine.clone().unwrap_or_default()),
                        ],
                    );
                    last_logged_phase = Some(update.phase);
                }
                if let Ok(mut task_status) = status_for_updates.lock() {
                    if update.compute_device == Some(RecoveryComputeDevice::Gpu) {
                        task_status.gpu_started = true;
                    }
                    task_status.dictionary_progress = update.dictionary_progress;
                    task_status.hashcat_progress = update.hashcat_progress;
                    task_status.phase = update.phase;
                    task_status.engine = update.engine;
                    task_status.message = update.message;
                    if let Some(format) = update.archive_format {
                        task_status.current_archive_format_label = Some(format.label().into());
                    }
                    if let Some(attempted_count) = update.attempted_count {
                        task_status.attempted_count = attempted_count;
                    }
                    if let Some(total_count) = update.total_count {
                        task_status.candidate_count = total_count;
                    }
                    if let Some(recursive_depth) = update.recursive_depth {
                        task_status.recursive_depth = recursive_depth;
                    }
                    if let Some(current_archive_path) = update.current_archive_path {
                        task_status.current_archive_path = Some(current_archive_path);
                    }
                    if let Some(nested_archive_count) = update.nested_archive_count {
                        task_status.nested_archive_count = nested_archive_count;
                    }
                    if let Some(extracted_count) = update.extracted_nested_archive_count {
                        task_status.extracted_nested_archive_count = extracted_count;
                    }
                    if let Some(skipped_count) = update.skipped_nested_archive_count {
                        task_status.skipped_nested_archive_count = skipped_count;
                    }
                    if let Some(scanned_file_count) = update.scanned_file_count {
                        task_status.scanned_file_count = scanned_file_count;
                    }
                    if let Some(root_extraction_completed) = update.root_extraction_completed {
                        task_status.root_extraction_completed = root_extraction_completed;
                    }
                    append_recovery_update_event(&mut task_status, &event_update);
                }
            };
            let options = RecursiveRecoveryOptions {
                enabled: initial.recursive_enabled,
                max_files_per_directory: recovery_settings.scan_max_files_per_directory,
                remove_empty_directories: recovery_settings.remove_empty_directories,
                flatten_output_directories: recovery_settings.flatten_output_directories,
                max_depth: recovery_settings.extraction_limits.max_depth,
                max_total_bytes: u64::from(recovery_settings.extraction_limits.max_gib)
                    * 1024
                    * 1024
                    * 1024,
                max_total_entries: u64::from(recovery_settings.extraction_limits.max_entries),
                max_nested_archives: DEFAULT_RECURSIVE_MAX_ARCHIVES,
                compute_mode: initial.compute_mode,
            };
            if let Some(resume) = resume {
                resume_recursive_scan_lazy(
                    &job,
                    &tools,
                    &cancellation,
                    options,
                    resume.result.clone(),
                    prepare_dictionary,
                    report,
                )
            } else {
                recover_and_extract_recursive_lazy(
                    &job,
                    &tools,
                    &cancellation,
                    options,
                    precomputed_fingerprint_sha256,
                    prepare_dictionary,
                    report,
                )
            }
        });
        // Persistence can wait on SQLite or the OS credential provider. Keep
        // status readable until it is ready to publish the final result.
        let (history_save, dictionary_update_failed_count) = match &outcome {
            Ok(result) if result.root.success => {
                if let Ok(mut status) = status_for_worker.lock() {
                    status.message = "正在保存已完成归档的本机历史记录。".into();
                }
                let history_save = save_recovered_history(
                    &success_database_path,
                    &result.recovered_archives,
                    current_time_ms(),
                );
                let failed_count = DictionaryCandidateStore::open(&success_database_path)
                    .and_then(|store| store.increment_success_many(&result.recovered_passwords))
                    .map(|_| 0)
                    .unwrap_or(result.recovered_passwords.len());
                (history_save, failed_count)
            }
            _ => (Default::default(), 0),
        };
        let mut task_status = match status_for_worker.lock() {
            Ok(status) => status,
            Err(poisoned) => poisoned.into_inner(),
        };
        {
            task_status.running = false;
            task_status.dictionary_progress = None;
            task_status.completed = true;
            task_status.elapsed_ms = current_time_ms().saturating_sub(task_status.started_at_ms);
            match outcome {
                Ok(result) => {
                    task_status.resume = (result.root.success
                        && !result.skipped_scan_directories.is_empty())
                    .then(|| {
                        Arc::new(RecoveryResumeContext {
                            analysis: analysis_for_history.clone(),
                            result: result.clone(),
                        })
                    });
                    task_status.skipped_scan_directories = result
                        .skipped_scan_directories
                        .iter()
                        .map(|directory| path_for_display(&directory.path))
                        .collect();
                    task_status.archive_tree =
                        task::archive_tree(&task_status.archive_path, &result);
                    task_status.content_directories = result
                        .content_directories
                        .iter()
                        .map(|path| path_for_display(path))
                        .collect();
                    task_status.success = result.root.success
                        && !result.root.cancelled
                        && !result.budget_limit_reached;
                    task_status.budget_limit_reached = result.budget_limit_reached;
                    task_status.cancelled = result.root.cancelled;
                    task_status.phase = if result.root.cancelled {
                        RecoveryPhase::Cancelled
                    } else if result.budget_limit_reached {
                        RecoveryPhase::Failed
                    } else if result.root.success {
                        RecoveryPhase::Completed
                    } else {
                        RecoveryPhase::Exhausted
                    };
                    task_status.engine = result.root.engine.clone();
                    task_status.message = result.root.message;
                    if history_save.failed_count > 0 {
                        task_status.message.push_str(&format!(
                            " 注意：有 {} 条恢复历史未能安全保存。",
                            history_save.failed_count
                        ));
                    }
                    if dictionary_update_failed_count > 0 {
                        task_status.message.push_str(&format!(
                            " 注意：有 {dictionary_update_failed_count} 条候选的成功次数未能更新。"
                        ));
                    }
                    task_status.recovered_password = result
                        .root
                        .password
                        .clone()
                        .or_else(|| result.recovered_passwords.first().cloned());
                    task_status.output_directory = path_for_display(&result.root.output_directory);
                    task_status.nested_archive_count = result.discovered_nested_archives;
                    task_status.extracted_nested_archive_count = result.extracted_nested_archives;
                    task_status.skipped_nested_archive_count = result.skipped_nested_archives;
                    task_status.scanned_file_count = result.scanned_files;
                    task_status.root_extraction_completed = result.root.success;
                    task_status.depth_limit_reached = result.depth_limit_reached;
                    task_status.count_limit_reached = result.count_limit_reached;
                    task_status.completed_archive_paths = result
                        .completed_archive_paths
                        .iter()
                        .map(|path| path_for_display(path))
                        .collect();
                    task_status.skipped_archive_paths = result
                        .skipped_archive_paths
                        .iter()
                        .map(|path| path_for_display(path))
                        .collect();
                    task_status.pending_archive_paths = result
                        .pending_archive_paths
                        .iter()
                        .map(|path| path_for_display(path))
                        .collect();
                    task_status.scan_interrupted = result.scan_interrupted;
                    task_status.current_archive_path = None;
                    task_status.recursive_depth = 0;
                    append_current_recovery_event(&mut task_status);
                    drop(task_status);
                    write_log(
                        &logger_for_worker,
                        if result.root.success || result.root.cancelled {
                            LogLevel::Info
                        } else {
                            LogLevel::Warn
                        },
                        "recovery",
                        if result.root.cancelled {
                            "recovery.cancelled"
                        } else if result.budget_limit_reached {
                            "recovery.budget_exceeded"
                        } else if result.root.success {
                            "recovery.completed"
                        } else {
                            "recovery.unsuccessful"
                        },
                        if result.root.cancelled {
                            "恢复任务已取消，已保留完成部分。"
                        } else if result.budget_limit_reached {
                            "已达到累计磁盘预算，保留完成部分。"
                        } else if result.root.success {
                            "恢复任务已完成。"
                        } else {
                            "恢复任务已结束，但当前候选未找到可用密码。"
                        },
                        [
                            ("task_id".into(), worker_task_id.clone()),
                            (
                                "engine".into(),
                                result.root.engine.clone().unwrap_or_default(),
                            ),
                            (
                                "nested_extracted".into(),
                                result.extracted_nested_archives.to_string(),
                            ),
                            (
                                "nested_skipped".into(),
                                result.skipped_nested_archives.to_string(),
                            ),
                            ("history_saved".into(), history_save.saved_count.to_string()),
                            (
                                "history_save_failed".into(),
                                history_save.failed_count.to_string(),
                            ),
                            (
                                "dictionary_update_failed".into(),
                                dictionary_update_failed_count.to_string(),
                            ),
                        ],
                    );
                    if history_save.failed_count > 0 {
                        write_log(
                            &logger_for_worker,
                            LogLevel::Error,
                            "history",
                            "history.save_failed",
                            "恢复成功，但部分历史记录未能安全保存。",
                            [
                                ("task_id".into(), worker_task_id.clone()),
                                ("failed_count".into(), history_save.failed_count.to_string()),
                            ],
                        );
                    }
                    if dictionary_update_failed_count > 0 {
                        write_log(
                            &logger_for_worker,
                            LogLevel::Warn,
                            "dictionary",
                            "dictionary.success_count_update_failed",
                            "恢复成功，但部分候选的成功次数未能更新。",
                            [
                                ("task_id".into(), worker_task_id.clone()),
                                (
                                    "failed_count".into(),
                                    dictionary_update_failed_count.to_string(),
                                ),
                            ],
                        );
                    }
                }
                Err(RecoveryError::Cancelled) => {
                    task_status.cancelled = true;
                    task_status.phase = RecoveryPhase::Cancelled;
                    task_status.message = "密码恢复任务已取消。".into();
                    append_current_recovery_event(&mut task_status);
                    drop(task_status);
                    write_log(
                        &logger_for_worker,
                        LogLevel::Info,
                        "recovery",
                        "recovery.cancelled",
                        "恢复任务已取消。",
                        [("task_id".into(), worker_task_id.clone())],
                    );
                }
                Err(error) => {
                    task_status.failure_kind = Some(recovery_failure_kind(&error));
                    task_status.failure_phase = Some(task_status.phase);
                    task_status.phase = RecoveryPhase::Failed;
                    task_status.message = error.to_string();
                    append_current_recovery_event(&mut task_status);
                    drop(task_status);
                    write_log(
                        &logger_for_worker,
                        LogLevel::Error,
                        "recovery",
                        "recovery.failed",
                        "恢复任务执行失败。",
                        [("task_id".into(), worker_task_id.clone())],
                    );
                }
            }
        }
        if let Some(id) = queue_entry_id {
            let result = persist_recovery_completion(&status_for_worker, |success, cancelled| {
                queue_journal
                    .lock()
                    .map_err(|e| e.to_string())?
                    .finish(id, success, cancelled)
            });
            if result.is_err() {
                write_log(
                    &logger_for_worker,
                    LogLevel::Warn,
                    "recovery",
                    "queue.checkpoint_failed",
                    "任务状态保存失败；下次启动请核对输出后再运行。",
                    std::iter::empty(),
                );
            }
        }
        completion_guard.mark_finalized();
    });

    start_reservation.release();

    Ok(initial)
}

#[tauri::command]
pub(crate) fn recovery_status(
    state: State<'_, AppState>,
    task_id: Option<String>,
) -> Result<Option<RecoveryTaskStatus>, String> {
    let current = state
        .recovery_task
        .lock()
        .map_err(|error| error.to_string())?;
    let Some(task) = current.as_ref() else {
        return Ok(None);
    };
    if task_id.as_deref().is_some_and(|id| id != task.id) {
        return Ok(None);
    }
    let mut status = task
        .status
        .lock()
        .map_err(|error| error.to_string())?
        .clone();
    if status.running {
        status.elapsed_ms = current_time_ms().saturating_sub(status.started_at_ms);
    }
    Ok(Some(status))
}

#[tauri::command]
pub(crate) fn recovery_cancel(state: State<'_, AppState>, task_id: String) -> Result<bool, String> {
    let current = state
        .recovery_task
        .lock()
        .map_err(|error| error.to_string())?;
    let Some(task) = current.as_ref().filter(|task| task.id == task_id) else {
        return Ok(false);
    };
    if !task.request_cancel()? {
        return Ok(false);
    }
    write_log(
        &state.logger,
        LogLevel::Info,
        "recovery",
        "recovery.cancel_requested",
        "已请求停止恢复任务。",
        [("task_id".into(), task_id)],
    );
    Ok(true)
}

fn resolve_preferred_recovery_password(
    analysis: &ArchiveAnalysis,
    database_path: &Path,
    cancellation: &CancellationToken,
) -> Result<(Option<String>, Option<String>), RecoveryError> {
    let fingerprint = fingerprint_archive_sha256_with_cancellation(analysis, cancellation)?;
    let store = RecoveryHistoryStore::open(database_path)
        .map_err(|error| RecoveryError::Message(format!("打开恢复历史失败：{error}")))?;
    let password = history_password_by_fingerprint(&store, &fingerprint)
        .map_err(|error| RecoveryError::Message(format!("读取恢复历史失败：{error}")))?;
    Ok((password, Some(fingerprint)))
}

fn resolve_available_output_directory(preferred: &Path) -> PathBuf {
    if !preferred.exists() {
        return preferred.to_path_buf();
    }

    let Some(parent) = preferred.parent() else {
        return preferred.join(format!("ArcRecall 输出-{}", current_time_ms()));
    };
    let base_name = preferred
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("ArcRecall 输出");
    for suffix in 2..=9_999 {
        let candidate = parent.join(format!("{base_name} ({suffix})"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{base_name}-{}", current_time_ms()))
}

fn next_recovery_task_id() -> String {
    let timestamp = current_time_ms();
    let sequence = RECOVERY_TASK_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("recovery-{timestamp}-{}-{sequence}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_recall_core::{ArchiveFormat, RecoveredArchive};

    #[test]
    fn output_collision_uses_next_available_sibling_directory() {
        let directory = tempfile::tempdir().expect("tempdir");
        let preferred = directory.path().join("archive");
        let second = directory.path().join("archive (2)");
        std::fs::create_dir_all(&preferred).expect("preferred");
        std::fs::create_dir_all(&second).expect("second");

        assert_eq!(
            resolve_available_output_directory(&preferred),
            directory.path().join("archive (3)")
        );
    }

    #[test]
    fn output_without_collision_keeps_preferred_directory() {
        let directory = tempfile::tempdir().expect("tempdir");
        let preferred = directory.path().join("archive");

        assert_eq!(resolve_available_output_directory(&preferred), preferred);
    }

    #[cfg(windows)]
    #[test]
    fn multi_volume_history_password_is_reused_by_full_fingerprint() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("archive.7z.001");
        let second = directory.path().join("archive.7z.002");
        std::fs::write(&first, b"first-volume").unwrap();
        std::fs::write(&second, b"second-volume").unwrap();
        let analysis = ArchiveAnalysis {
            archive_path: path_for_display(&first),
            file_name: "archive.7z.001".into(),
            format: ArchiveFormat::SevenZip,
            format_label: "7z".into(),
            file_size: 25,
            volume_count: 2,
            volume_paths: vec![first, second],
            suggested_output_directory: path_for_display(&directory.path().join("archive")),
        };
        let fingerprint = arc_recall_core::fingerprint_archive_sha256(&analysis).unwrap();
        let database = directory.path().join("history.db");
        let report = save_recovered_history(
            &database,
            &[RecoveredArchive {
                fingerprint_sha256: fingerprint.clone(),
                archive_name: analysis.file_name.clone(),
                archive_path: analysis.archive_path.clone(),
                output_directory: analysis.suggested_output_directory.clone(),
                archive_format: ArchiveFormat::SevenZip,
                file_size: analysis.file_size,
                volume_count: analysis.volume_count,
                password: Some("remembered-password".into()),
            }],
            current_time_ms(),
        );
        assert_eq!(report.saved_count, 1);

        let (resolved, resolved_fingerprint) = resolve_preferred_recovery_password(
            &analysis,
            &database,
            &CancellationToken::default(),
        )
        .unwrap();

        assert_eq!(resolved.as_deref(), Some("remembered-password"));
        assert_eq!(resolved_fingerprint.as_deref(), Some(fingerprint.as_str()));
    }
}

#[tauri::command]
pub(crate) async fn archive_repair_copy(
    state: State<'_, AppState>,
    path: String,
) -> Result<String, String> {
    let _reservation = TaskStartReservation::acquire(
        &state.archive_task_starting,
        "当前有归档操作，请稍后创建副本。",
    )?;
    ensure_no_active_archive_task(&state)?;
    let lease = state.lifecycle.begin()?;
    tauri::async_runtime::spawn_blocking(move || {
        let result =
            arc_recall_core::create_repaired_archive_copy(Path::new(&path), &lease.cancellation)
                .map(|path| path_for_display(&path))
                .map_err(|error| error.to_string());
        drop(lease);
        result
    })
    .await
    .map_err(|error| error.to_string())?
}

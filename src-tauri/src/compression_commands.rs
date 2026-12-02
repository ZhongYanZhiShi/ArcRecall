use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use arc_recall_core::task_records::{CompressionVerification, TaskRecord, TaskRecordStore};
use arc_recall_core::{
    CancellationToken, CompressionError, CompressionFormat, CompressionJob, CompressionPhase,
    CompressionResult, CompressionUpdate, compress_archive, path_for_display, prepare_compression,
};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::engine_commands::require_seven_zip;
use crate::logging::LogLevel;
use crate::task_coordination::TaskStartReservation;
use crate::{
    AppState, current_time_ms, ensure_no_active_archive_task, panic_payload_message, write_log,
};

static COMPRESSION_TASK_SEQUENCE: AtomicU64 = AtomicU64::new(1);
const COMPRESSION_PASSWORD_KEYRING_SERVICE: &str = "ArcRecall Archive Password";
const COMPRESSION_PASSWORD_KEYRING_ACCOUNT: &str = "permanent";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CompressionStartRequest {
    #[serde(default)]
    volume_size_mib: Option<u32>,
    #[serde(default)]
    verify_after_compression: bool,
    sources: Vec<String>,
    output_directory: Option<String>,
    base_name: String,
    #[serde(default)]
    format: CompressionFormat,
    #[serde(default = "default_compression_level")]
    level: u8,
    password: Option<String>,
    #[serde(default)]
    use_permanent_password: bool,
    #[serde(default)]
    encrypt_file_names: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CompressionTaskStatus {
    compression_succeeded: bool,
    verification: Option<CompressionVerification>,
    task_id: String,
    phase: CompressionPhase,
    running: bool,
    completed: bool,
    success: bool,
    cancelled: bool,
    message: String,
    processed_source_count: u64,
    total_source_count: u64,
    started_at_ms: u64,
    elapsed_ms: u64,
    output_path: String,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CompressionPasswordStatus {
    has_password: bool,
}

pub(crate) struct CompressionTaskHandle {
    id: String,
    cancellation: CancellationToken,
    status: Arc<Mutex<CompressionTaskStatus>>,
}

impl CompressionTaskHandle {
    pub(crate) fn is_running(&self) -> Result<bool, String> {
        self.status
            .lock()
            .map(|status| status.running)
            .map_err(|error| error.to_string())
    }

    fn request_cancel(&self) -> Result<bool, String> {
        let mut status = self.status.lock().map_err(|error| error.to_string())?;
        if !status.running || status.phase == CompressionPhase::SavingRecord {
            return Ok(false);
        }
        self.cancellation.cancel();
        status.message = if status.phase == CompressionPhase::Verifying {
            "正在停止校验，已生成的归档将保留…"
        } else {
            "正在停止 7-Zip 并清理临时归档…"
        }
        .into();
        Ok(true)
    }
}

const fn default_compression_level() -> u8 {
    5
}

#[tauri::command]
pub(crate) fn compression_password_status() -> Result<CompressionPasswordStatus, String> {
    Ok(CompressionPasswordStatus {
        has_password: get_permanent_compression_password()?.is_some(),
    })
}

#[tauri::command]
pub(crate) fn compression_password_save(
    state: State<'_, AppState>,
    password: String,
) -> Result<CompressionPasswordStatus, String> {
    set_permanent_compression_password(&password)?;
    write_log(
        &state.logger,
        LogLevel::Info,
        "compression",
        "compression.password_saved",
        "归档永久密码已保存到系统凭据库。",
        std::iter::empty(),
    );
    Ok(CompressionPasswordStatus { has_password: true })
}

#[tauri::command]
pub(crate) fn compression_password_delete(
    state: State<'_, AppState>,
) -> Result<CompressionPasswordStatus, String> {
    delete_permanent_compression_password()?;
    write_log(
        &state.logger,
        LogLevel::Info,
        "compression",
        "compression.password_deleted",
        "归档永久密码已从系统凭据库删除。",
        std::iter::empty(),
    );
    Ok(CompressionPasswordStatus {
        has_password: false,
    })
}

#[tauri::command]
pub(crate) async fn compression_start(
    state: State<'_, AppState>,
    request: CompressionStartRequest,
) -> Result<CompressionTaskStatus, String> {
    let task_lease = state.lifecycle.begin()?;
    let cancellation = task_lease.cancellation.clone();
    let start_reservation = TaskStartReservation::acquire(
        &state.archive_task_starting,
        "另一个归档任务正在启动，请勿重复提交。",
    )?;
    ensure_no_active_archive_task(&state)?;

    let task_id = next_compression_task_id();
    let compression_options = arc_recall_core::compression_presets::CompressionRecordOptions {
        options: arc_recall_core::compression_presets::CompressionOptions {
            volume_size_mib: request.volume_size_mib,
            verify_after_compression: request.verify_after_compression,
            format: request.format,
            level: request.level,
            encrypt_file_names: request.encrypt_file_names,
            output_directory: request
                .output_directory
                .clone()
                .filter(|p| !p.trim().is_empty()),
        },
        base_name: request.base_name.clone(),
        password_required: request.use_permanent_password
            || request.password.as_ref().is_some_and(|p| !p.is_empty()),
    };
    let record_path = state.paths.root.join("task-records.db");
    let mut record = TaskRecord {
        compression: compression_options
            .validate()
            .is_ok()
            .then_some(compression_options),
        task_id: task_id.clone(),
        operation: arc_recall_core::task_records::TaskOperation::Compression,
        archive_path: request.sources.first().cloned().unwrap_or_default(),
        source_paths: request.sources.clone(),
        started_at_ms: current_time_ms(),
        state: "running".into(),
        ..Default::default()
    };
    TaskRecordStore::open(&record_path)?
        .save_for_session(&record, state.recovery_session.directory())?;
    let preparation = async {
        let seven_zip = require_seven_zip(&state).await?;
        if cancellation.is_cancelled() {
            return Err("压缩任务已取消。".into());
        }

        let password = resolve_compression_password(
            request.password,
            request.use_permanent_password,
            get_permanent_compression_password,
        )?;
        let verification_password = request
            .verify_after_compression
            .then(|| password.clone())
            .flatten();
        let job = CompressionJob {
            volume_size_mib: request.volume_size_mib,
            sources: request.sources.into_iter().map(PathBuf::from).collect(),
            output_directory: request
                .output_directory
                .as_deref()
                .filter(|path| !path.trim().is_empty())
                .map(PathBuf::from),
            base_name: request.base_name,
            format: request.format,
            level: request.level,
            password,
            encrypt_file_names: request.encrypt_file_names,
            work_id: task_id.clone(),
        };
        let prepared = tauri::async_runtime::spawn_blocking(move || prepare_compression(job))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| error.to_string())?;
        if cancellation.is_cancelled() {
            return Err("压缩任务已取消。".into());
        }
        Ok::<_, String>((seven_zip, prepared, verification_password))
    }
    .await;
    let (seven_zip, prepared, verification_password) = match preparation {
        Ok(value) => value,
        Err(error) => {
            record.state = if cancellation.is_cancelled() {
                "cancelled"
            } else {
                "failed"
            }
            .into();
            record.failure_kind = Some("Preparation".into());
            record.elapsed_ms = current_time_ms().saturating_sub(record.started_at_ms);
            TaskRecordStore::open(&record_path)?.save(&record)?;
            return Err(error);
        }
    };
    record.output_directory = prepared
        .output_path()
        .parent()
        .map(path_for_display)
        .unwrap_or_default();
    record.output_path = Some(path_for_display(prepared.output_path()));
    TaskRecordStore::open(&record_path)?
        .save_for_session(&record, state.recovery_session.directory())?;
    let started_at_ms = record.started_at_ms;
    let initial = CompressionTaskStatus {
        compression_succeeded: false,
        verification: None,
        task_id: task_id.clone(),
        phase: CompressionPhase::Preparing,
        running: true,
        completed: false,
        success: false,
        cancelled: false,
        message: format!(
            "已准备 {} 个来源，等待 7-Zip 启动。",
            prepared.source_count()
        ),
        processed_source_count: 0,
        total_source_count: prepared.source_count(),
        started_at_ms,
        elapsed_ms: 0,
        output_path: path_for_display(prepared.output_path()),
    };
    let status = Arc::new(Mutex::new(initial.clone()));
    {
        let mut current = state
            .compression_task
            .lock()
            .map_err(|error| error.to_string())?;
        *current = Some(CompressionTaskHandle {
            id: task_id.clone(),
            cancellation: cancellation.clone(),
            status: Arc::clone(&status),
        });
    }

    write_log(
        &state.logger,
        LogLevel::Info,
        "compression",
        "compression.started",
        "压缩任务已启动。",
        [
            ("task_id".into(), task_id.clone()),
            (
                "source_count".into(),
                initial.total_source_count.to_string(),
            ),
            (
                "format".into(),
                format!("{:?}", request.format).to_lowercase(),
            ),
        ],
    );

    let status_for_updates = Arc::clone(&status);
    let status_for_result = Arc::clone(&status);
    let logger = Arc::clone(&state.logger);
    let verification_root = state.recovery_session.directory().to_path_buf();
    std::thread::spawn(move || {
        let _task_lease = task_lease;
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            let result = compress_archive(
                prepared,
                &seven_zip,
                &cancellation,
                |update: CompressionUpdate| {
                    if let Ok(mut task_status) = status_for_updates.lock() {
                        // The engine has produced an archive. Verification and the
                        // terminal task record still belong to this worker.
                        if update.phase != CompressionPhase::Completed {
                            task_status.phase = update.phase;
                            task_status.message = update.message;
                        }
                        task_status.processed_source_count = update.processed_source_count;
                        task_status.total_source_count = update.total_source_count;
                    }
                },
            );
            if let Ok(compressed) = &result {
                record.compression_succeeded = true;
                record.output_path = Some(path_for_display(&compressed.output_path));
                if request.verify_after_compression {
                    record.compression_verification = Some(CompressionVerification::Running);
                    if let Ok(mut status) = status_for_updates.lock() {
                        status.compression_succeeded = true;
                        status.verification = Some(CompressionVerification::Running);
                        status.phase = CompressionPhase::Verifying;
                        status.message = "压缩完成，正在校验归档完整性…".into();
                    }
                    if TaskRecordStore::open(&record_path)
                        .and_then(|store| store.save_for_session(&record, &verification_root))
                        .is_err()
                    {
                        write_log(
                            &logger,
                            LogLevel::Error,
                            "compression",
                            "compression.checkpoint_failed",
                            "压缩完成，但校验阶段记录保存失败。",
                            std::iter::empty(),
                        );
                    }
                    let checked = tempfile::tempdir_in(&verification_root)
                        .map_err(|e| e.to_string())
                        .and_then(|workspace| {
                            arc_recall_core::tools::run_archive_action(
                                &arc_recall_core::tools::ArchiveActionRequest {
                                    path: compressed.output_path.clone(),
                                    password: verification_password,
                                    selected_paths: None,
                                    output_parent: None,
                                },
                                &seven_zip,
                                workspace.path(),
                                &cancellation,
                            )
                        });
                    record.compression_verification = Some(if cancellation.is_cancelled() {
                        CompressionVerification::Cancelled
                    } else if checked.is_ok() {
                        CompressionVerification::Passed
                    } else {
                        CompressionVerification::Failed
                    });
                }
            }
            result
        }));
        finish_compression(&status_for_result, record, result, &record_path, &logger);
    });

    start_reservation.release();

    Ok(initial)
}

#[tauri::command]
pub(crate) fn compression_status(
    state: State<'_, AppState>,
    task_id: Option<String>,
) -> Result<Option<CompressionTaskStatus>, String> {
    let current = state
        .compression_task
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
    if status.running && status.phase != CompressionPhase::SavingRecord {
        status.elapsed_ms = current_time_ms().saturating_sub(status.started_at_ms);
    }
    Ok(Some(status))
}

#[tauri::command]
pub(crate) fn compression_cancel(
    state: State<'_, AppState>,
    task_id: String,
) -> Result<bool, String> {
    let current = state
        .compression_task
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
        LogLevel::Warn,
        "compression",
        "compression.cancel_requested",
        "已请求停止压缩任务。",
        [("task_id".into(), task_id)],
    );
    Ok(true)
}

fn compression_password_keyring_entry() -> Result<keyring::Entry, String> {
    keyring::Entry::new(
        COMPRESSION_PASSWORD_KEYRING_SERVICE,
        COMPRESSION_PASSWORD_KEYRING_ACCOUNT,
    )
    .map_err(|error| format!("无法访问系统凭据存储：{error}"))
}

fn get_permanent_compression_password() -> Result<Option<String>, String> {
    match compression_password_keyring_entry()?.get_password() {
        Ok(value) if value.is_empty() => Ok(None),
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(format!("无法读取系统凭据存储：{error}")),
    }
}

fn set_permanent_compression_password(password: &str) -> Result<(), String> {
    let password = validate_permanent_compression_password(password)?;
    compression_password_keyring_entry()?
        .set_password(password)
        .map_err(|error| format!("无法写入系统凭据存储：{error}"))
}

fn delete_permanent_compression_password() -> Result<(), String> {
    match compression_password_keyring_entry()?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(format!("无法删除系统凭据：{error}")),
    }
}

fn resolve_compression_password(
    supplied_password: Option<String>,
    use_permanent_password: bool,
    load_permanent_password: impl FnOnce() -> Result<Option<String>, String>,
) -> Result<Option<String>, String> {
    let supplied_password = supplied_password.filter(|password| !password.is_empty());
    if supplied_password.is_some() || !use_permanent_password {
        return Ok(supplied_password);
    }
    load_permanent_password()?
        .filter(|password| !password.is_empty())
        .map(Some)
        .ok_or_else(|| "已保存的永久密码不存在，请重新保存密码或关闭本次使用后重试。".into())
}

fn validate_permanent_compression_password(password: &str) -> Result<&str, String> {
    if password.is_empty() {
        return Err("永久密码不能为空。".into());
    }
    Ok(password)
}

fn next_compression_task_id() -> String {
    let timestamp = current_time_ms();
    let sequence = COMPRESSION_TASK_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("compression-{timestamp}-{sequence}")
}

fn finish_compression(
    status: &Mutex<CompressionTaskStatus>,
    mut record: TaskRecord,
    result: std::thread::Result<Result<CompressionResult, CompressionError>>,
    record_path: &std::path::Path,
    logger: &crate::logging::LogStore,
) {
    if result.is_err() && record.compression_succeeded {
        record.compression_verification = Some(CompressionVerification::Failed);
    }
    // The queue may start its next task as soon as it sees a terminal status.
    // Keep polling available while the worker still owns the record and lease.
    let mut finished = {
        let mut live = status.lock().unwrap_or_else(|e| e.into_inner());
        live.phase = CompressionPhase::SavingRecord;
        live.elapsed_ms = current_time_ms().saturating_sub(live.started_at_ms);
        live.message = "正在保存压缩任务记录…".into();
        live.compression_succeeded = record.compression_succeeded;
        live.verification = record.compression_verification;
        if let Some(path) = &record.output_path {
            live.output_path.clone_from(path);
        }
        live.clone()
    };
    finished.running = false;
    finished.completed = true;
    record.elapsed_ms = finished.elapsed_ms;
    let mut context = vec![("task_id".into(), record.task_id.clone())];
    let (level, event, message) = match result {
        Ok(Ok(result)) => {
            finished.phase = CompressionPhase::Completed;
            finished.success = true;
            finished.message = "压缩完成。".into();
            finished.processed_source_count = result.source_count;
            finished.output_path = path_for_display(&result.output_path);
            record.state = "success".into();
            if let Some(verification) = record.compression_verification {
                if verification == CompressionVerification::Passed {
                    finished.message = "压缩完成，完整性校验通过。".into();
                } else {
                    finished.success = false;
                    finished.phase = CompressionPhase::Failed;
                    finished.cancelled = verification == CompressionVerification::Cancelled;
                    finished.message = if finished.cancelled {
                        "压缩完成，校验已取消；归档已保留，可单独重新校验。"
                    } else {
                        "压缩完成，但完整性校验未通过；归档已保留，请重新校验。"
                    }
                    .into();
                    record.state = "partial".into();
                    record.failure_kind = Some("Verification".into());
                }
            }
            record.output_path = Some(finished.output_path.clone());

            context.push(("source_count".into(), result.source_count.to_string()));
            (LogLevel::Info, "compression.completed", "压缩任务已完成。")
        }
        Ok(Err(CompressionError::Cancelled)) => {
            finished.phase = CompressionPhase::Cancelled;
            finished.cancelled = true;
            finished.message = "压缩任务已取消，临时归档已清理。".into();
            record.state = "cancelled".into();

            (LogLevel::Warn, "compression.cancelled", "压缩任务已取消。")
        }
        Ok(Err(error)) => {
            finished.phase = CompressionPhase::Failed;
            finished.message = error.to_string();
            record.state = "failed".into();
            record.failure_kind = Some("Process".into());

            (LogLevel::Error, "compression.failed", "压缩任务执行失败。")
        }
        Err(payload) => {
            finished.phase = CompressionPhase::Failed;
            finished.message = format!(
                "压缩后台任务异常终止：{}",
                panic_payload_message(payload.as_ref())
            );
            record.state = if record.compression_succeeded {
                "partial"
            } else {
                "failed"
            }
            .into();
            record.failure_kind = Some("Process".into());

            (
                LogLevel::Error,
                "compression.panicked",
                "压缩后台任务异常终止。",
            )
        }
    };
    if TaskRecordStore::open(record_path)
        .and_then(|store| store.save(&record))
        .is_err()
    {
        finished
            .message
            .push_str(" 任务记录保存失败，请保留当前结果。");
        write_log(
            logger,
            LogLevel::Error,
            "compression",
            "compression.record_failed",
            "压缩任务已结束，但任务记录保存失败。",
            std::iter::empty(),
        );
    }
    *status.lock().unwrap_or_else(|e| e.into_inner()) = finished;
    write_log(logger, level, "compression", event, message, context);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running_task() -> CompressionTaskHandle {
        let status = CompressionTaskStatus {
            compression_succeeded: false,
            verification: None,
            task_id: "test".into(),
            phase: CompressionPhase::Compressing,
            running: true,
            completed: false,
            success: false,
            cancelled: false,
            message: "正在压缩".into(),
            processed_source_count: 0,
            total_source_count: 1,
            started_at_ms: 0,
            elapsed_ms: 0,
            output_path: "archive.7z".into(),
        };
        CompressionTaskHandle {
            id: "test".into(),
            cancellation: CancellationToken::default(),
            status: Arc::new(Mutex::new(status)),
        }
    }

    #[test]
    fn cancellation_preserves_completed_compression_result() {
        let task = running_task();
        let status = &task.status;
        assert!(task.request_cancel().unwrap());
        assert!(task.cancellation.is_cancelled());
        {
            let mut status = status.lock().unwrap();
            status.phase = CompressionPhase::Completed;
            status.running = false;
            status.completed = true;
            status.success = true;
            status.message = "压缩完成。".into();
        }
        assert!(!task.request_cancel().unwrap());
        let status = status.lock().unwrap();
        assert_eq!(status.message, "压缩完成。");
        assert_eq!(status.phase, CompressionPhase::Completed);
        assert!(status.success);
    }

    #[test]
    fn busy_record_write_keeps_status_readable_and_defers_queue_completion() {
        use std::time::{Duration, Instant};
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("records.db");
        let logger = crate::logging::LogStore::new(directory.path().join("logs")).unwrap();
        let task = running_task();
        let record = TaskRecord {
            task_id: task.id.clone(),
            operation: arc_recall_core::task_records::TaskOperation::Compression,
            state: "running".into(),
            compression_succeeded: true,
            compression_verification: Some(CompressionVerification::Failed),
            ..Default::default()
        };
        let store = TaskRecordStore::open(&database).unwrap();
        store.save(&record).unwrap();
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection.execute_batch("BEGIN EXCLUSIVE").unwrap();
        let output = directory.path().join("已生成的归档.zip");
        std::fs::write(&output, b"archive").unwrap();
        std::thread::scope(|scope| {
            let result = Ok(Ok(CompressionResult {
                output_path: output.clone(),
                source_count: 1,
            }));
            let worker = scope
                .spawn(|| finish_compression(&task.status, record, result, &database, &logger));
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                if let Ok(status) = task.status.try_lock()
                    && status.phase == CompressionPhase::SavingRecord
                {
                    assert!(status.running && !status.completed);
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "status must be readable while SQLite is busy"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(task.is_running().unwrap());
            assert!(!task.request_cancel().unwrap());
            connection.execute_batch("ROLLBACK").unwrap();
            worker.join().unwrap();
        });
        assert!(!task.is_running().unwrap());
        let status = task.status.lock().unwrap();
        let saved = store.find(&task.id).unwrap().unwrap();
        assert!(status.completed && !status.success && status.compression_succeeded);
        assert_eq!(saved.state, "partial");
        assert_eq!(saved.failure_kind.as_deref(), Some("Verification"));
        assert_eq!(saved.compression_verification, status.verification);
        assert_eq!(saved.output_path.as_ref(), Some(&status.output_path));
        assert_eq!(std::fs::read(output).unwrap(), b"archive");
    }

    #[test]
    fn cancellation_process_failure_and_worker_panic_persist_the_terminal_result() {
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("records.db");
        let logger = crate::logging::LogStore::new(directory.path().join("logs")).unwrap();
        let store = TaskRecordStore::open(&database).unwrap();
        let output = directory.path().join("压缩输出.zip");
        std::fs::write(&output, b"archive").unwrap();
        for (result, phase, state, failure_kind, archived) in [
            (
                Ok(Err(CompressionError::Cancelled)),
                CompressionPhase::Cancelled,
                "cancelled",
                None,
                false,
            ),
            (
                Ok(Err(CompressionError::SevenZip("读取源文件失败".into()))),
                CompressionPhase::Failed,
                "failed",
                Some("Process"),
                false,
            ),
            (
                Err(Box::new("校验线程中断") as Box<dyn std::any::Any + Send>),
                CompressionPhase::Failed,
                "partial",
                Some("Process"),
                true,
            ),
        ] {
            let task = running_task();
            let record = TaskRecord {
                task_id: task.id.clone(),
                operation: arc_recall_core::task_records::TaskOperation::Compression,
                compression_succeeded: archived,
                compression_verification: archived.then_some(CompressionVerification::Running),
                output_path: archived.then(|| path_for_display(&output)),
                ..Default::default()
            };
            finish_compression(&task.status, record, result, &database, &logger);

            let status = task.status.lock().unwrap();
            let saved = store.find(&task.id).unwrap().unwrap();
            assert!(status.completed && !status.running && !status.success);
            assert_eq!(status.phase, phase);
            assert_eq!(status.cancelled, phase == CompressionPhase::Cancelled);
            assert_eq!(saved.state, state);
            assert_eq!(saved.failure_kind.as_deref(), failure_kind);
            assert_eq!(saved.compression_succeeded, archived);
            assert_eq!(
                status.verification,
                archived.then_some(CompressionVerification::Failed)
            );
            assert_eq!(saved.compression_verification, status.verification);
            assert_eq!(
                saved.output_path,
                archived.then(|| path_for_display(&output))
            );
        }
        assert_eq!(std::fs::read(output).unwrap(), b"archive");
    }

    #[test]
    fn record_write_failure_keeps_the_completed_archive_and_reports_the_error() {
        let directory = tempfile::tempdir().unwrap();
        let logger = crate::logging::LogStore::new(directory.path().join("logs")).unwrap();
        let output = directory.path().join("已完成的归档.zip");
        std::fs::write(&output, b"archive").unwrap();
        let task = running_task();
        let record = TaskRecord {
            task_id: task.id.clone(),
            operation: arc_recall_core::task_records::TaskOperation::Compression,
            compression_succeeded: true,
            ..Default::default()
        };
        let result = Ok(Ok(CompressionResult {
            output_path: output.clone(),
            source_count: 1,
        }));
        // Opening a directory as a database fails on every supported filesystem.
        finish_compression(&task.status, record, result, directory.path(), &logger);
        let status = task.status.lock().unwrap();
        assert!(status.completed && !status.running && status.success);
        assert_eq!(status.phase, CompressionPhase::Completed);
        assert!(status.message.contains("任务记录保存失败"));
        assert_eq!(status.output_path, path_for_display(&output));
        assert_eq!(std::fs::read(output).unwrap(), b"archive");
    }

    #[test]
    fn permanent_compression_password_is_reused_when_no_password_is_supplied() {
        let resolved = resolve_compression_password(None, true, || Ok(Some("永久密码".into())))
            .expect("resolve password");

        assert_eq!(resolved.as_deref(), Some("永久密码"));
    }

    #[test]
    fn empty_permanent_compression_password_is_rejected() {
        let error = validate_permanent_compression_password("").expect_err("empty password");

        assert_eq!(error, "永久密码不能为空。");
    }

    #[test]
    fn selected_permanent_password_must_still_exist() {
        for password in [None, Some(String::new())] {
            assert!(resolve_compression_password(None, true, || Ok(password)).is_err());
        }
        assert_eq!(
            resolve_compression_password(None, true, || Err("unavailable".into())),
            Err("unavailable".into())
        );
        assert_eq!(
            resolve_compression_password(None, true, || Ok(Some(" ".into()))).unwrap(),
            Some(" ".into())
        );
    }

    #[test]
    fn explicit_or_unencrypted_jobs_do_not_load_saved_credentials() {
        assert_eq!(
            resolve_compression_password(Some("本次密码".into()), true, || panic!("unused"))
                .unwrap(),
            Some("本次密码".into())
        );
        assert_eq!(
            resolve_compression_password(None, false, || panic!("unused")).unwrap(),
            None
        );
    }
}

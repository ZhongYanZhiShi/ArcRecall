use std::collections::VecDeque;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use arc_recall_core::{
    ArchiveAnalysis, ArchiveFormat, CancellationToken, RecoveryComputeMode, RecoveryError,
    RecoveryPhase, RecoveryTiming, RecoveryUpdate, RecursiveRecoveryResult, path_for_display,
};
use serde::Serialize;

use crate::{current_time_ms, panic_payload_message};

const RECOVERY_EVENT_LIMIT: usize = 80;

pub(crate) struct RecoveryTaskHandle {
    pub(super) id: String,
    pub(super) cancellation: CancellationToken,
    pub(super) status: Arc<Mutex<RecoveryTaskStatus>>,
}

impl RecoveryTaskHandle {
    pub(crate) fn is_running(&self) -> Result<bool, String> {
        self.status
            .lock()
            .map(|status| status.running)
            .map_err(|error| error.to_string())
    }

    pub(super) fn request_cancel(&self) -> Result<bool, String> {
        let mut status = self.status.lock().map_err(|error| error.to_string())?;
        if !status.running || status.phase == RecoveryPhase::SavingRecord {
            return Ok(false);
        }
        self.cancellation.cancel();
        status.message = "正在停止外部引擎…".into();
        Ok(true)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RecoveryTaskEvent {
    pub(super) sequence: u64,
    pub(super) elapsed_ms: u64,
    pub(super) phase: RecoveryPhase,
    pub(super) engine: Option<String>,
    pub(super) message: String,
    pub(super) archive_path: Option<String>,
    pub(super) recursive_depth: u32,
    pub(super) attempted_count: Option<u64>,
    pub(super) total_count: Option<u64>,
    pub(super) scanned_file_count: Option<u64>,
    pub(super) scan_progress: bool,
}

#[derive(Debug, Clone)]
pub(super) struct RecoveryResumeContext {
    pub(super) analysis: ArchiveAnalysis,
    pub(super) result: RecursiveRecoveryResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum RecoveryFailureKind {
    InvalidArchive,
    UnsupportedFormat,
    MissingTool,
    NotFound,
    Io,
    Process,
    Other,
}

pub(crate) use arc_recall_core::task_records::ArchiveTreeNode;
pub(super) fn archive_tree(
    root_path: &str,
    result: &RecursiveRecoveryResult,
) -> Vec<ArchiveTreeNode> {
    // Worker paths may use Windows' extended prefix while UI paths never do.
    // Normalize before identity and ancestry comparisons, not only at serialization.
    let normalize = |path: &Path| PathBuf::from(path_for_display(path));
    let root = normalize(Path::new(root_path));
    let completed: std::collections::BTreeSet<_> = result
        .completed_archive_paths
        .iter()
        .map(|p| normalize(p))
        .collect();
    let skipped: std::collections::BTreeSet<_> = result
        .skipped_archive_paths
        .iter()
        .map(|p| normalize(p))
        .collect();
    let outputs: std::collections::BTreeMap<_, _> = result
        .archive_outputs
        .iter()
        .map(|(p, output)| (normalize(p), normalize(output)))
        .collect();
    let issues: std::collections::BTreeMap<_, _> = result
        .archive_issues
        .iter()
        .map(|(p, issue)| (normalize(p), issue))
        .collect();
    let mut paths = std::collections::BTreeSet::from([root.clone()]);
    paths.extend(completed.iter().cloned());
    paths.extend(skipped.iter().cloned());
    paths.extend(result.pending_archive_paths.iter().map(|p| normalize(p)));
    paths
        .into_iter()
        .map(|path| {
            let parent = if path == root {
                None
            } else {
                outputs
                    .iter()
                    .filter(|(archive, output)| **archive != path && path.starts_with(output))
                    .max_by_key(|(_, output)| output.components().count())
                    .map(|(archive, _)| path_for_display(archive))
                    .or_else(|| Some(path_for_display(&root)))
            };
            let state = if completed.contains(&path) {
                "success"
            } else if skipped.contains(&path) {
                "skipped"
            } else if path == root {
                "failed"
            } else {
                "pending"
            };
            ArchiveTreeNode {
                parent,
                output: outputs.get(&path).map(|p| path_for_display(p)),
                state: state.into(),
                message: issues.get(&path).map(|s| (*s).clone()).unwrap_or_else(|| {
                    if path == root {
                        result.root.message.clone()
                    } else {
                        String::new()
                    }
                }),
                path: path_for_display(&path),
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecoveryTaskStatus {
    pub(super) archive_tree: Vec<ArchiveTreeNode>,
    pub(super) task_id: String,
    pub(super) dictionary_group: Option<String>,
    pub(super) phase: RecoveryPhase,
    pub(super) running: bool,
    pub(super) completed: bool,
    pub(super) success: bool,
    pub(super) cancelled: bool,
    pub(super) failure_kind: Option<RecoveryFailureKind>,
    pub(super) failure_phase: Option<RecoveryPhase>,
    pub(super) gpu_started: bool,
    pub(super) dictionary_progress: Option<arc_recall_core::DictionaryProgress>,
    pub(super) hashcat_progress: Option<arc_recall_core::HashcatProgress>,
    pub(super) archive_path: String,
    pub(super) archive_format: ArchiveFormat,
    pub(super) archive_format_label: String,
    pub(super) engine: Option<String>,
    pub(super) message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) save_warning: Option<String>,
    pub(super) candidate_count: u64,
    pub(super) attempted_count: u64,
    pub(super) started_at_ms: u64,
    pub(super) elapsed_ms: u64,
    pub(super) recovered_password: Option<String>,
    pub(super) output_directory: String,
    pub(super) compute_mode: RecoveryComputeMode,
    pub(super) recursive_enabled: bool,
    pub(super) recursive_max_depth: u32,
    pub(super) recursive_depth: u32,
    pub(super) current_archive_path: Option<String>,
    pub(super) current_archive_format_label: Option<String>,
    pub(super) nested_archive_count: u32,
    pub(super) extracted_nested_archive_count: u32,
    pub(super) skipped_nested_archive_count: u32,
    pub(super) scanned_file_count: u64,
    pub(super) root_extraction_completed: bool,
    pub(super) depth_limit_reached: bool,
    pub(super) count_limit_reached: bool,
    pub(super) completed_archive_paths: Vec<String>,
    pub(super) skipped_archive_paths: Vec<String>,
    pub(super) pending_archive_paths: Vec<String>,
    pub(super) scan_interrupted: bool,
    pub(super) budget_limit_reached: bool,
    pub(super) events: VecDeque<RecoveryTaskEvent>,
    pub(super) skipped_scan_directories: Vec<String>,
    pub(super) content_directories: Vec<String>,
    pub(super) timings: Vec<RecoveryTiming>,
    #[serde(skip)]
    pub(super) resume: Option<Arc<RecoveryResumeContext>>,
}

impl RecoveryTaskStatus {
    pub(super) fn add_save_warning(&mut self, warning: &str) {
        let warnings = self.save_warning.get_or_insert_with(String::new);
        if !warnings.is_empty() {
            warnings.push(' ');
        }
        warnings.push_str(warning);
        self.message.push(' ');
        self.message.push_str(warning);
    }

    pub(super) fn record(&self) -> arc_recall_core::task_records::TaskRecord {
        arc_recall_core::task_records::TaskRecord {
            archive_tree: self.archive_tree.clone(),
            task_id: self.task_id.clone(),
            archive_path: self.archive_path.clone(),
            output_directory: self.output_directory.clone(),
            started_at_ms: self.started_at_ms,
            elapsed_ms: self.elapsed_ms,
            state: (if self.running {
                "running"
            } else if self.cancelled {
                "cancelled"
            } else if self.success
                && self.pending_archive_paths.is_empty()
                && self.skipped_archive_paths.is_empty()
                && self.skipped_scan_directories.is_empty()
                && !self.scan_interrupted
                && !self.depth_limit_reached
                && !self.count_limit_reached
            {
                "success"
            } else if self.root_extraction_completed {
                "partial"
            } else {
                "failed"
            })
            .into(),
            failure_kind: self.failure_kind.map(|kind| format!("{kind:?}")),
            recursive: self.recursive_enabled,
            compute_mode: if self.compute_mode == RecoveryComputeMode::CpuOnly {
                "cpuOnly"
            } else {
                "gpuPreferred"
            }
            .into(),
            dictionary_group: self.dictionary_group.clone(),
            pending_archive_paths: self
                .pending_archive_paths
                .iter()
                .chain(self.skipped_archive_paths.iter())
                .cloned()
                .collect(),
            skipped_scan_directories: self.skipped_scan_directories.clone(),
            ..Default::default()
        }
    }
}

pub(super) struct RecoveryTaskCompletionGuard {
    status: Arc<Mutex<RecoveryTaskStatus>>,
    work_directory: PathBuf,
    finalized: bool,
    record_path: Option<PathBuf>,
}

impl RecoveryTaskCompletionGuard {
    pub(super) fn new(status: Arc<Mutex<RecoveryTaskStatus>>, work_directory: PathBuf) -> Self {
        Self {
            status,
            work_directory,
            finalized: false,
            record_path: None,
        }
    }

    pub(super) fn with_record_path(mut self, path: PathBuf) -> Self {
        self.record_path = Some(path);
        self
    }

    // Keep a readable, non-cancellable status while the worker prepares and
    // persists the result. Only the worker owns the pending terminal snapshot.
    pub(super) fn begin_saving(&self) -> RecoveryTaskStatus {
        let mut live = self.status.lock().unwrap_or_else(|p| p.into_inner());
        live.elapsed_ms = current_time_ms().saturating_sub(live.started_at_ms);
        live.dictionary_progress = None;
        live.hashcat_progress = None;
        let finished = live.clone();
        live.phase = RecoveryPhase::SavingRecord;
        live.message = "正在保存任务记录…".into();
        live.running = true;
        live.completed = false;
        finished
    }

    pub(super) fn finish(
        &mut self,
        mut finished: RecoveryTaskStatus,
        persist_queue: impl FnOnce(bool, bool) -> Result<(), String>,
    ) {
        finished.running = false;
        finished.completed = true;
        if persist_queue(finished.success, finished.cancelled).is_err() {
            finished.add_save_warning("队列状态保存失败，下次启动请核对输出后再运行。");
        }
        if let Some(path) = self.record_path.take() {
            let result =
                arc_recall_core::task_records::TaskRecordStore::open(&path).and_then(|store| {
                    store.save_for_session(
                        &finished.record(),
                        self.work_directory.parent().unwrap_or(&self.work_directory),
                    )
                });
            if result.is_err() {
                finished.add_save_warning("任务记录保存失败，请保留当前结果。");
            }
        }
        append_current_recovery_event(&mut finished);
        *self.status.lock().unwrap_or_else(|p| p.into_inner()) = finished;
        self.finalized = true;
    }
}

impl Drop for RecoveryTaskCompletionGuard {
    fn drop(&mut self) {
        if !self.finalized {
            let mut status = self.begin_saving();
            if status.running {
                status.failure_kind = Some(RecoveryFailureKind::Other);
                status.failure_phase = Some(status.phase);
                status.success = false;
                status.phase = RecoveryPhase::Failed;
                status.message = "后台恢复任务异常终止，已自动停止并清理临时文件。".into();
            }
            self.finish(status, |_, _| Ok(()));
        }
        let _ = std::fs::remove_dir_all(&self.work_directory);
    }
}

pub(super) fn append_recovery_update_event(
    status: &mut RecoveryTaskStatus,
    update: &RecoveryUpdate,
) {
    let archive_path = update
        .current_archive_path
        .as_deref()
        .or(status.current_archive_path.as_deref())
        .map(|path| path_for_display(Path::new(path)));
    // Coalesce only consecutive progress samples, never warnings or completion.
    if update.scan_progress
        && let Some(latest) = status.events.front_mut()
        && latest.scan_progress
        && latest.archive_path == archive_path
        && latest.recursive_depth == update.recursive_depth.unwrap_or(status.recursive_depth)
    {
        latest.message = update.message.clone();
        latest.scanned_file_count = update.scanned_file_count;
        latest.elapsed_ms = current_time_ms().saturating_sub(status.started_at_ms);
        return;
    }
    push_recovery_event(
        status,
        update.phase,
        update.engine.clone(),
        update.message.clone(),
        archive_path,
        update.recursive_depth.unwrap_or(status.recursive_depth),
        update.attempted_count,
        update.total_count,
        update.scanned_file_count,
    );
    if let Some(latest) = status.events.front_mut() {
        latest.scan_progress = update.scan_progress;
    }
}

pub(super) fn accumulate_timing(status: &mut RecoveryTaskStatus, timing: RecoveryTiming) {
    if let Some(existing) = status
        .timings
        .iter_mut()
        .find(|value| value.operation == timing.operation)
    {
        existing.duration_ms = existing.duration_ms.saturating_add(timing.duration_ms);
    } else {
        status.timings.push(timing);
    }
}

pub(super) fn append_current_recovery_event(status: &mut RecoveryTaskStatus) {
    let phase = status.phase;
    let engine = status.engine.clone();
    let message = status.message.clone();
    let archive_path = status.current_archive_path.clone();
    let recursive_depth = status.recursive_depth;
    let attempted_count = (status.attempted_count > 0).then_some(status.attempted_count);
    let total_count = (status.candidate_count > 0).then_some(status.candidate_count);
    let scanned_file_count = (status.scanned_file_count > 0).then_some(status.scanned_file_count);
    push_recovery_event(
        status,
        phase,
        engine,
        message,
        archive_path,
        recursive_depth,
        attempted_count,
        total_count,
        scanned_file_count,
    );
}

#[allow(clippy::too_many_arguments)]
fn push_recovery_event(
    status: &mut RecoveryTaskStatus,
    phase: RecoveryPhase,
    engine: Option<String>,
    message: String,
    archive_path: Option<String>,
    recursive_depth: u32,
    attempted_count: Option<u64>,
    total_count: Option<u64>,
    scanned_file_count: Option<u64>,
) {
    if let Some(latest) = status.events.front()
        && latest.phase == phase
        && latest.engine == engine
        && latest.archive_path == archive_path
        && latest.recursive_depth == recursive_depth
    {
        if let (Some(attempted), Some(total), Some(previous_attempted), Some(previous_total)) = (
            attempted_count,
            total_count,
            latest.attempted_count,
            latest.total_count,
        ) {
            let bucket = recovery_progress_bucket(attempted, total);
            let previous_bucket = recovery_progress_bucket(previous_attempted, previous_total);
            if bucket == previous_bucket && attempted < total {
                return;
            }
        } else if latest.message == message && latest.scanned_file_count == scanned_file_count {
            return;
        }
    }

    let sequence = status
        .events
        .front()
        .map(|event| event.sequence.saturating_add(1))
        .unwrap_or(1);
    status.events.push_front(RecoveryTaskEvent {
        sequence,
        elapsed_ms: current_time_ms().saturating_sub(status.started_at_ms),
        phase,
        engine,
        message,
        archive_path,
        recursive_depth,
        attempted_count,
        total_count,
        scanned_file_count,
        scan_progress: false,
    });
    if status.events.len() > RECOVERY_EVENT_LIMIT {
        status.events.pop_back();
    }
}

fn recovery_progress_bucket(attempted: u64, total: u64) -> u64 {
    attempted
        .saturating_mul(20)
        .checked_div(total)
        .unwrap_or(attempted)
}

pub(super) fn catch_recovery_panic<T>(
    operation: impl FnOnce() -> Result<T, RecoveryError>,
) -> Result<T, RecoveryError> {
    match std::panic::catch_unwind(AssertUnwindSafe(operation)) {
        Ok(outcome) => outcome,
        Err(payload) => Err(RecoveryError::Message(format!(
            "后台恢复任务异常终止：{}",
            panic_payload_message(payload.as_ref())
        ))),
    }
}

pub(super) fn recovery_failure_kind(error: &RecoveryError) -> RecoveryFailureKind {
    match error {
        RecoveryError::InvalidArchive(_) | RecoveryError::MissingSevenZipVolumes { .. } => {
            RecoveryFailureKind::InvalidArchive
        }
        RecoveryError::UnsupportedFormat => RecoveryFailureKind::UnsupportedFormat,
        RecoveryError::MissingTool(_) => RecoveryFailureKind::MissingTool,
        RecoveryError::NotFound(_) => RecoveryFailureKind::NotFound,
        RecoveryError::Io(_) => RecoveryFailureKind::Io,
        RecoveryError::Process(_) | RecoveryError::ProcessStart(_) => RecoveryFailureKind::Process,
        RecoveryError::BudgetExceeded(_)
        | RecoveryError::Cancelled
        | RecoveryError::Message(_)
        | RecoveryError::Checkpoint(_) => RecoveryFailureKind::Other,
    }
}

pub(super) fn update_recovery_preparation(
    status: &Arc<Mutex<RecoveryTaskStatus>>,
    message: impl Into<String>,
) {
    let Ok(mut status) = status.lock() else {
        return;
    };
    status.phase = RecoveryPhase::Preparing;
    status.engine = Some("本机历史".into());
    status.message = message.into();
    append_current_recovery_event(&mut status);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durable_record_excludes_passwords_and_raw_messages() {
        let mut status = test_recovery_status();
        status.recovered_password = Some("sensitive-test-secret".into());
        status.message = "sensitive-engine-output".into();
        status.running = false;
        status.success = true;
        status.root_extraction_completed = true;
        status.skipped_scan_directories.push("未扫描目录".into());
        let record = status.record();
        assert_eq!(record.state, "partial");
        let serialized = serde_json::to_string(&record).unwrap();
        assert!(!serialized.contains("sensitive"));
        assert!(!serialized.contains("password"));
    }

    fn test_recovery_status() -> RecoveryTaskStatus {
        RecoveryTaskStatus {
            dictionary_group: None,
            task_id: "test".into(),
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
            archive_path: "archive.7z".into(),
            archive_format: ArchiveFormat::SevenZip,
            archive_format_label: "7z".into(),
            engine: None,
            message: "test".into(),
            save_warning: None,
            candidate_count: 0,
            attempted_count: 0,
            started_at_ms: current_time_ms(),
            elapsed_ms: 0,
            recovered_password: None,
            output_directory: "output".into(),
            compute_mode: RecoveryComputeMode::GpuPreferred,
            recursive_enabled: true,
            recursive_max_depth: 5,
            recursive_depth: 0,
            current_archive_path: Some("archive.7z".into()),
            current_archive_format_label: Some("7z".into()),
            nested_archive_count: 0,
            extracted_nested_archive_count: 0,
            skipped_nested_archive_count: 0,
            scanned_file_count: 0,
            root_extraction_completed: false,
            depth_limit_reached: false,
            count_limit_reached: false,
            events: VecDeque::new(),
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
        }
    }

    #[test]
    fn cancellation_preserves_completed_recovery_result() {
        let status = Arc::new(Mutex::new(test_recovery_status()));
        let task = RecoveryTaskHandle {
            id: "test".into(),
            cancellation: CancellationToken::default(),
            status: Arc::clone(&status),
        };
        assert!(task.request_cancel().unwrap());
        assert!(task.cancellation.is_cancelled());
        {
            let mut status = status.lock().unwrap();
            status.phase = RecoveryPhase::Completed;
            status.running = false;
            status.completed = true;
            status.success = true;
            status.message = "恢复完成。".into();
        }
        assert!(!task.request_cancel().unwrap());
        let status = status.lock().unwrap();
        assert_eq!(status.message, "恢复完成。");
        assert_eq!(status.phase, RecoveryPhase::Completed);
        assert!(status.success);
    }

    #[test]
    fn completion_checkpoint_does_not_block_status_reads_while_persisting() {
        let directory = tempfile::tempdir().unwrap();
        let task = RecoveryTaskHandle {
            id: "test".into(),
            cancellation: CancellationToken::default(),
            status: Arc::new(Mutex::new(test_recovery_status())),
        };
        let mut guard = RecoveryTaskCompletionGuard::new(
            Arc::clone(&task.status),
            directory.path().join("work"),
        )
        .with_record_path(directory.path().to_path_buf());
        let mut finished = guard.begin_saving();
        finished.phase = RecoveryPhase::Completed;
        finished.success = true;
        finished.output_directory = "output".into();
        guard.finish(finished, |success, cancelled| {
            assert!(success && !cancelled);
            let live = task
                .status
                .try_lock()
                .expect("polling must remain available");
            assert!(live.running && !live.completed);
            assert_eq!(live.phase, RecoveryPhase::SavingRecord);
            drop(live);
            assert!(!task.request_cancel().unwrap());
            assert!(!task.cancellation.is_cancelled());
            Err("checkpoint failed".into())
        });
        let published = task.status.lock().unwrap();
        assert!(!published.running && published.completed && published.success);
        assert_eq!(published.output_directory, "output");
        let warning = published.save_warning.as_deref().unwrap();
        assert!(warning.contains("队列状态保存失败") && warning.contains("任务记录保存失败"));
    }

    #[test]
    fn final_record_persistence_does_not_hold_status_lock_while_sqlite_is_busy() {
        use arc_recall_core::task_records::TaskRecordStore;
        let directory = tempfile::tempdir().unwrap();
        let database = directory.path().join("records.db");
        TaskRecordStore::open(&database).unwrap();
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection.execute_batch("BEGIN EXCLUSIVE").unwrap();
        let status = Arc::new(Mutex::new(test_recovery_status()));
        let worker_status = Arc::clone(&status);
        let work = directory.path().join("work");
        std::fs::create_dir(&work).unwrap();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker_database = database.clone();
        let worker = std::thread::spawn(move || {
            let guard = RecoveryTaskCompletionGuard::new(worker_status, work)
                .with_record_path(worker_database);
            started_tx.send(()).unwrap();
            drop(guard);
            done_tx.send(()).unwrap();
        });
        started_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let blocked = done_rx
            .recv_timeout(std::time::Duration::from_millis(200))
            .is_err();
        let readable = status.try_lock().map(|s| (s.running, s.completed)).ok();
        connection.execute_batch("ROLLBACK").unwrap();
        worker.join().unwrap();
        assert!(
            blocked,
            "the database write should wait for the exclusive transaction"
        );
        assert_eq!(
            readable,
            Some((true, false)),
            "polling must stay available and completion must wait for the database"
        );
        assert_eq!(
            TaskRecordStore::open(&database)
                .unwrap()
                .list_filtered(0, false, None)
                .unwrap()[0]
                .state,
            "failed"
        );

        // Failure still reaches the visible status after releasing the lock.
        drop(
            RecoveryTaskCompletionGuard::new(
                Arc::clone(&status),
                directory.path().join("other-work"),
            )
            .with_record_path(directory.path().to_path_buf()),
        );
        assert!(status.lock().unwrap().message.contains("任务记录保存失败"));
    }

    #[test]
    fn scan_progress_coalesces_without_hiding_warnings_or_completions() {
        let mut status = test_recovery_status();
        let update = |message: &str, scanned: u64, progress: bool| -> RecoveryUpdate {
            serde_json::from_value(serde_json::json!({
                "phase": "recursive", "message": message, "currentArchivePath": "output",
                "recursiveDepth": 2, "scannedFileCount": scanned, "scanProgress": progress
            }))
            .unwrap()
        };
        append_recovery_update_event(&mut status, &update("first", 1, true));
        append_recovery_update_event(&mut status, &update("latest", 128, true));
        assert_eq!(status.events.len(), 1);
        assert_eq!(status.events[0].scanned_file_count, Some(128));
        append_recovery_update_event(&mut status, &update("directory skipped", 128, false));
        append_recovery_update_event(&mut status, &update("continue", 256, true));
        append_recovery_update_event(&mut status, &update("complete", 256, false));
        assert_eq!(status.events.len(), 4);
        assert_eq!(status.events[2].message, "directory skipped");
        assert_eq!(status.events[0].message, "complete");
        accumulate_timing(
            &mut status,
            RecoveryTiming {
                operation: arc_recall_core::RecoveryOperation::Scan,
                duration_ms: 20,
            },
        );
        accumulate_timing(
            &mut status,
            RecoveryTiming {
                operation: arc_recall_core::RecoveryOperation::Scan,
                duration_ms: 30,
            },
        );
        assert_eq!(status.timings[0].duration_ms, 50);
        assert_eq!(
            status.events.len(),
            4,
            "timing does not consume event history"
        );
        let serialized = serde_json::to_value(status).unwrap();
        assert!(
            serialized.get("resume").is_none(),
            "private scan baseline is not sent over IPC"
        );
    }

    #[test]
    fn recovery_event_history_is_bounded_and_latest_first() {
        let mut status = test_recovery_status();
        for index in 0..100 {
            push_recovery_event(
                &mut status,
                RecoveryPhase::Preparing,
                None,
                format!("event-{index}"),
                None,
                0,
                None,
                None,
                None,
            );
        }

        assert_eq!(status.events.len(), RECOVERY_EVENT_LIMIT);
        assert_eq!(
            status.events.front().map(|event| event.message.as_str()),
            Some("event-99")
        );
        assert_eq!(
            status.events.back().map(|event| event.message.as_str()),
            Some("event-20")
        );
    }

    #[test]
    fn recovery_candidate_events_are_recorded_in_five_percent_buckets() {
        let mut status = test_recovery_status();
        for attempted in [1, 2, 4, 5, 6, 9, 10] {
            push_recovery_event(
                &mut status,
                RecoveryPhase::Internal,
                Some("7-Zip CPU".into()),
                format!("attempted {attempted}"),
                Some("archive.7z".into()),
                0,
                Some(attempted),
                Some(100),
                None,
            );
        }

        assert_eq!(status.events.len(), 3);
        assert_eq!(
            status
                .events
                .iter()
                .map(|event| event.attempted_count)
                .collect::<Vec<_>>(),
            vec![Some(10), Some(5), Some(1)]
        );
    }

    #[test]
    fn recovery_panics_become_failed_outcomes() {
        let outcome: Result<(), RecoveryError> =
            catch_recovery_panic(|| panic!("simulated recovery panic"));

        assert!(matches!(
            outcome,
            Err(RecoveryError::Message(message))
                if message.contains("simulated recovery panic")
        ));
    }

    #[test]
    fn recovery_errors_map_to_structured_failure_kinds() {
        assert_eq!(
            recovery_failure_kind(&RecoveryError::InvalidArchive("broken".into())),
            RecoveryFailureKind::InvalidArchive
        );
        assert_eq!(
            recovery_failure_kind(&RecoveryError::Io(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "denied",
            ))),
            RecoveryFailureKind::Io
        );
    }

    #[test]
    fn recovery_completion_guard_finalizes_and_cleans_after_unwind() {
        let directory = tempfile::tempdir().expect("tempdir");
        let work_directory = directory.path().join("recovery-work");
        std::fs::create_dir_all(&work_directory).expect("work directory");
        std::fs::write(work_directory.join("partial"), b"partial").expect("partial output");
        let status = Arc::new(Mutex::new(test_recovery_status()));

        {
            let _guard =
                RecoveryTaskCompletionGuard::new(Arc::clone(&status), work_directory.clone());
        }

        let status = status.lock().expect("status");
        assert!(!status.running);
        assert!(status.completed);
        assert_eq!(status.phase, RecoveryPhase::Failed);
        assert_eq!(status.failure_kind, Some(RecoveryFailureKind::Other));
        assert_eq!(status.failure_phase, Some(RecoveryPhase::Preparing));
        assert!(!work_directory.exists());
    }
}

use crate::AppState;
use arc_recall_core::{
    CancellationToken, RecoveryHistoryStore,
    tools::{ArchiveDuplicateReport, check_archive_duplicates},
};
use std::sync::{Arc, Mutex};
use tauri::State;

type CheckSlot = Arc<Mutex<Option<(String, CancellationToken)>>>;
struct CheckGuard(CheckSlot);
impl Drop for CheckGuard {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = None;
        }
    }
}

#[tauri::command]
pub(crate) async fn archive_duplicates_check(
    state: State<'_, AppState>,
    id: String,
    paths: Vec<String>,
) -> Result<ArchiveDuplicateReport, String> {
    let lease = state.lifecycle.begin()?;
    if id.is_empty() || id.len() > 128 {
        return Err("无效的检查标识。".into());
    }
    {
        let mut slot = state.duplicate_check.lock().map_err(|e| e.to_string())?;
        if slot.is_some() {
            return Err("已有重复归档检查正在运行。".into());
        }
        *slot = Some((id, lease.cancellation.clone()));
    }
    let guard = CheckGuard(Arc::clone(&state.duplicate_check));
    let database = state.paths.database.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let history = RecoveryHistoryStore::open(database).map_err(|e| e.to_string())?;
        check_archive_duplicates(&paths, &history, &lease.cancellation)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) fn archive_duplicates_cancel(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    if let Some((active, token)) = state
        .duplicate_check
        .lock()
        .map_err(|e| e.to_string())?
        .as_ref()
        && active == &id
    {
        token.cancel();
    }
    Ok(())
}

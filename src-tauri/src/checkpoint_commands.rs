use crate::AppState;
use arc_recall_core::RecoveryCheckpointInfo;
use tauri::State;

#[tauri::command]
pub(crate) async fn recovery_checkpoints(
    state: State<'_, AppState>,
) -> Result<Vec<RecoveryCheckpointInfo>, String> {
    let root = state.paths.root.join("recovery-checkpoints");
    tauri::async_runtime::spawn_blocking(move || {
        arc_recall_core::list_recovery_checkpoints(&root).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn recovery_checkpoint_delete(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let lease = state.lifecycle.begin()?;
    let root = state.paths.root.join("recovery-checkpoints");
    tauri::async_runtime::spawn_blocking(move || {
        let _lease = lease;
        arc_recall_core::delete_recovery_checkpoint(&root, &id).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

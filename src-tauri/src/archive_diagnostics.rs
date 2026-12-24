use crate::AppState;
use serde::Serialize;
use tauri::State;
#[tauri::command]
pub(crate) async fn archive_volume_diagnostics(
    path: String,
) -> Result<arc_recall_core::tools::volume_diagnostics::VolumeDiagnostics, String> {
    tauri::async_runtime::spawn_blocking(move || {
        arc_recall_core::tools::volume_diagnostics::diagnose_volumes(std::path::Path::new(&path))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preflight {
    declared_bytes: u64,
    entries: usize,
    available_bytes: Option<u64>,
    exceeds_limit: bool,
    insufficient_space: bool,
}
#[tauri::command]
pub(crate) async fn archive_space_preflight(
    state: State<'_, AppState>,
    path: String,
    output: String,
    password: Option<String>,
) -> Result<Preflight, String> {
    let lease = state.lifecycle.begin()?;
    let seven_zip = crate::engine_commands::require_seven_zip(&state).await?;
    let limits = state
        .settings
        .lock()
        .map_err(|e| e.to_string())?
        .load()
        .map_err(|e| e.to_string())?
        .recovery
        .extraction_limits;
    let workspace = state.recovery_session.directory().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || {
        let listing = arc_recall_core::tools::ArchivePreviewIndex::build_with_limits(
            std::path::Path::new(&path),
            password.as_deref(),
            &seven_zip,
            &workspace,
            &lease.cancellation,
            &limits,
        )?
        .query(&arc_recall_core::tools::ArchivePreviewQuery::default())?;
        let output_path = std::path::Path::new(&output);
        let available =
            arc_recall_core::tools::available_space(output_path).map_err(|e| e.to_string())?;
        let workspace_available = if listing.prepared_bytes > 0 {
            arc_recall_core::tools::available_space(&workspace).map_err(|e| e.to_string())?
        } else {
            None
        };
        let max_bytes = u64::from(limits.max_gib) * 1024 * 1024 * 1024;
        let remaining_bytes = max_bytes.saturating_sub(listing.prepared_bytes);
        let same_volume = arc_recall_core::tools::same_filesystem_volume(&workspace, output_path);
        let output_needed = if same_volume {
            listing
                .total_bytes
                .saturating_add(listing.prepared_bytes)
                .saturating_add(256 * 1024 * 1024)
        } else {
            listing.total_bytes.saturating_add(256 * 1024 * 1024)
        };
        let workspace_insufficient = !same_volume
            && listing.prepared_bytes > 0
            && workspace_available.is_some_and(|bytes| {
                bytes < listing.prepared_bytes.saturating_add(256 * 1024 * 1024)
            });
        Ok(Preflight {
            declared_bytes: listing.total_bytes,
            entries: listing.total_entries,
            available_bytes: available,
            exceeds_limit: arc_recall_core::tools::check_extraction_limits(
                remaining_bytes,
                u64::from(limits.max_entries),
                listing.effective_archive_bytes,
                listing.total_bytes,
                listing.total_entries as u64,
            )
            .is_err(),
            insufficient_space: available.is_some_and(|bytes| bytes < output_needed)
                || workspace_insufficient,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

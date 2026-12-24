use crate::AppState;
use arc_recall_core::{
    CancellationToken,
    tools::{ArchivePreview, ArchivePreviewIndex, ArchivePreviewQuery},
};
use serde::Serialize;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use tauri::State;

#[derive(Default)]
pub(crate) struct PreviewSessions {
    ready: Mutex<VecDeque<(String, Arc<ArchivePreviewIndex>)>>,
    building: Mutex<Option<(String, CancellationToken)>>,
}

struct BuildingPreview {
    sessions: Arc<PreviewSessions>,
    id: String,
}
impl Drop for BuildingPreview {
    fn drop(&mut self) {
        if let Ok(mut current) = self.sessions.building.lock()
            && current.as_ref().is_some_and(|(id, _)| id == &self.id)
        {
            *current = None;
        }
    }
}

impl PreviewSessions {
    fn get(&self, id: &str) -> Result<Arc<ArchivePreviewIndex>, String> {
        self.ready
            .lock()
            .map_err(|e| e.to_string())?
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, value)| Arc::clone(value))
            .ok_or_else(|| "目录预览已释放，请重新读取。".into())
    }
    fn close(&self, id: &str) -> Result<(), String> {
        if let Some((key, token)) = self.building.lock().map_err(|e| e.to_string())?.as_ref()
            && key == id
        {
            token.cancel();
        }
        self.ready
            .lock()
            .map_err(|e| e.to_string())?
            .retain(|(key, _)| key != id);
        Ok(())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PreviewResponse {
    session_id: String,
    #[serde(flatten)]
    page: ArchivePreview,
}

#[tauri::command]
pub(crate) async fn archive_preview(
    state: State<'_, AppState>,
    path: String,
    password: Option<String>,
    id: Option<String>,
) -> Result<PreviewResponse, String> {
    let lease = state.lifecycle.begin()?;
    let id = id.unwrap_or_else(|| format!("preview-{}", crate::current_time_ms()));
    if id.is_empty() || id.len() > 128 {
        return Err("无效的预览标识。".into());
    }
    let sessions = Arc::clone(&state.preview_sessions);
    {
        let mut building = sessions.building.lock().map_err(|e| e.to_string())?;
        if building.is_some() {
            return Err("正在读取另一个归档目录，请等待完成或取消。".into());
        }
        *building = Some((id.clone(), lease.cancellation.clone()));
    }
    let guard = BuildingPreview {
        sessions: Arc::clone(&sessions),
        id: id.clone(),
    };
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
        let _guard = guard;
        let index = Arc::new(ArchivePreviewIndex::build_with_limits(
            std::path::Path::new(&path),
            password.as_deref(),
            &seven_zip,
            &workspace,
            &lease.cancellation,
            &limits,
        )?);
        let page = index.query(&ArchivePreviewQuery::default())?;
        let _building = sessions.building.lock().map_err(|e| e.to_string())?;
        if lease.cancellation.is_cancelled() {
            return Err("读取目录已取消。".into());
        }
        let mut ready = sessions.ready.lock().map_err(|e| e.to_string())?;
        ready.retain(|(key, _)| key != &id);
        while ready.len() >= 4 {
            ready.pop_front();
        }
        ready.push_back((id.clone(), index));
        Ok(PreviewResponse {
            session_id: id,
            page,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn archive_preview_query(
    state: State<'_, AppState>,
    id: String,
    query: ArchivePreviewQuery,
) -> Result<PreviewResponse, String> {
    let lease = state.lifecycle.begin()?;
    let index = state.preview_sessions.get(&id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lease = lease;
        Ok(PreviewResponse {
            session_id: id,
            page: index.query(&query)?,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn archive_preview_matches(
    state: State<'_, AppState>,
    id: String,
    query: ArchivePreviewQuery,
) -> Result<Vec<String>, String> {
    let lease = state.lifecycle.begin()?;
    let index = state.preview_sessions.get(&id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lease = lease;
        index.matching_paths(&query)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) fn archive_preview_close(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.preview_sessions.close(&id)
}

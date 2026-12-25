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
    state: Mutex<PreviewState>,
}

#[derive(Default)]
struct PreviewState {
    ready: VecDeque<(String, Arc<ArchivePreviewIndex>)>,
    building: Option<(String, CancellationToken)>,
    closed_before_start: VecDeque<String>,
}

const MAX_EARLY_CLOSES: usize = 32;
const PREVIEW_CANCELLED: &str = "读取目录已取消。";

struct BuildingPreview {
    sessions: Arc<PreviewSessions>,
    id: String,
}
impl Drop for BuildingPreview {
    fn drop(&mut self) {
        if let Ok(mut state) = self.sessions.state.lock()
            && state
                .building
                .as_ref()
                .is_some_and(|(id, _)| id == &self.id)
        {
            state.building = None;
        }
    }
}

impl PreviewSessions {
    fn begin(
        self: &Arc<Self>,
        id: &str,
        token: &CancellationToken,
    ) -> Result<BuildingPreview, String> {
        if id.is_empty() || id.len() > 128 {
            return Err("无效的预览标识。".into());
        }
        let mut state = self.state.lock().map_err(|e| e.to_string())?;
        if let Some(position) = state.closed_before_start.iter().position(|key| key == id) {
            state.closed_before_start.remove(position);
            return Err(PREVIEW_CANCELLED.into());
        }
        if state.building.is_some() {
            return Err("正在读取另一个归档目录，请等待完成或取消。".into());
        }
        state.building = Some((id.to_owned(), token.clone()));
        Ok(BuildingPreview {
            sessions: Arc::clone(self),
            id: id.to_owned(),
        })
    }

    fn get(&self, id: &str) -> Result<Arc<ArchivePreviewIndex>, String> {
        self.state
            .lock()
            .map_err(|e| e.to_string())?
            .ready
            .iter()
            .find(|(key, _)| key == id)
            .map(|(_, value)| Arc::clone(value))
            .ok_or_else(|| "目录预览已释放，请重新读取。".into())
    }
    fn close(&self, id: &str) -> Result<(), String> {
        if id.is_empty() || id.len() > 128 {
            return Err("无效的预览标识。".into());
        }
        let mut state = self.state.lock().map_err(|e| e.to_string())?;
        let active = state.building.as_ref().filter(|(key, _)| key == id);
        if let Some((_, token)) = active {
            token.cancel();
        } else if !state.ready.iter().any(|(key, _)| key == id)
            && !state.closed_before_start.iter().any(|key| key == id)
        {
            // The synchronous close command can run before Tauri polls the
            // async preview command. Retain only a bounded set of request IDs.
            if state.closed_before_start.len() == MAX_EARLY_CLOSES {
                state.closed_before_start.pop_front();
            }
            state.closed_before_start.push_back(id.to_owned());
        }
        state.ready.retain(|(key, _)| key != id);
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
    let sessions = Arc::clone(&state.preview_sessions);
    let guard = sessions.begin(&id, &lease.cancellation)?;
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
        let index = ArchivePreviewIndex::build_with_limits(
            std::path::Path::new(&path),
            password.as_deref(),
            &seven_zip,
            &workspace,
            &lease.cancellation,
            &limits,
        );
        // The shared engine reports a generic recovery error on cancellation.
        if lease.cancellation.is_cancelled() {
            return Err(PREVIEW_CANCELLED.into());
        }
        let index = Arc::new(index?);
        let page = index.query(&ArchivePreviewQuery::default())?;
        let mut state = sessions.state.lock().map_err(|e| e.to_string())?;
        if lease.cancellation.is_cancelled() {
            return Err(PREVIEW_CANCELLED.into());
        }
        let ready = &mut state.ready;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_before_registration_cancels_only_the_matching_request_once() {
        let sessions = Arc::new(PreviewSessions::default());
        let token = CancellationToken::default();
        sessions.close("pending").unwrap();
        sessions.close("pending").unwrap();
        let other = sessions.begin("other", &token).unwrap();
        assert!(
            matches!(sessions.begin("pending", &token), Err(reason) if reason.contains("已取消"))
        );
        assert!(!token.is_cancelled());
        drop(other);
        assert!(sessions.begin("pending", &token).is_ok());
    }

    #[test]
    fn closing_an_active_preview_cancels_the_worker_and_releases_its_slot_on_drop() {
        let sessions = Arc::new(PreviewSessions::default());
        let token = CancellationToken::default();
        let guard = sessions.begin("active", &token).unwrap();
        sessions.close("active").unwrap();
        assert!(token.is_cancelled());
        let next = CancellationToken::default();
        assert!(sessions.begin("next", &next).is_err());
        drop(guard);
        assert!(sessions.begin("next", &next).is_ok());
        assert!(!next.is_cancelled());
    }

    #[test]
    fn early_close_history_is_bounded_and_rejects_invalid_ids() {
        let sessions = Arc::new(PreviewSessions::default());
        assert!(sessions.close("").is_err());
        assert!(sessions.close(&"x".repeat(129)).is_err());
        for id in 0..=MAX_EARLY_CLOSES {
            sessions.close(&id.to_string()).unwrap();
        }
        let state = sessions.state.lock().unwrap();
        assert_eq!(state.closed_before_start.len(), MAX_EARLY_CLOSES);
        assert_eq!(state.closed_before_start.front().unwrap(), "1");
    }
}

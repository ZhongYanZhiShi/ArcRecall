use crate::AppState;
use arc_recall_core::{
    CancellationToken, RecoveryError,
    tools::{ScopedStemGroupCache, analyze_archive_cancellable, path_for_display},
};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
};
use tauri::State;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArchiveGroup {
    pub(crate) path: String,
    // Integrity checks map results back to selected files. The queue also needs
    // unselected siblings to recognize a volume from an earlier import.
    #[serde(skip)]
    pub(crate) source_paths: Vec<String>,
    volume_paths: Vec<String>,
    warning: Option<String>,
}

fn path_key(path: &Path) -> String {
    let text = path_for_display(path);
    if cfg!(windows) {
        text.replace('/', "\\").to_lowercase()
    } else {
        text
    }
}

pub(crate) fn normalize_archive_paths(paths: Vec<String>) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    let mut normalized = Vec::new();
    for path in paths {
        let path = Path::new(&path);
        if !path.is_absolute() || path.as_os_str().len() > 32_768 {
            return Err("归档路径必须是有效的绝对路径。".into());
        }
        // Missing files remain items so one unavailable archive cannot reject an entire batch.
        let mut clean = PathBuf::new();
        for component in path.components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    clean.pop();
                }
                other => clean.push(other.as_os_str()),
            }
        }
        if seen.insert(path_key(&clean)) {
            normalized.push(path_for_display(&clean));
        }
    }
    Ok(normalized)
}

fn resolve_group(path: &Path, cancellation: &CancellationToken) -> Option<ArchiveGroup> {
    let (primary, volumes, warning) = match analyze_archive_cancellable(path, Some(cancellation)) {
        Ok(analysis) => (analysis.archive_path, analysis.volume_paths, None),
        Err(ref error @ RecoveryError::MissingSevenZipVolumes { ref existing, .. }) => {
            // When .001 itself is missing, an existing member still gives an
            // actionable diagnosis and can be retried after the set is repaired.
            (
                path_for_display(existing.first()?),
                existing.clone(),
                Some(error.to_string()),
            )
        }
        Err(_) => return None,
    };
    Some(ArchiveGroup {
        path: primary,
        source_paths: Vec::new(),
        volume_paths: volumes
            .iter()
            .map(|member| path_for_display(member))
            .collect(),
        warning,
    })
}

pub(crate) fn group_volume_paths(
    paths: &[String],
    cancellation: &CancellationToken,
) -> Vec<ArchiveGroup> {
    let _stem_cache = ScopedStemGroupCache::enter();
    let mut aliases = HashMap::new();
    let mut groups = HashMap::new();
    let mut inputs = Vec::new();
    let mut seen = HashSet::new();
    for source in paths {
        if !seen.insert(source) {
            continue;
        }
        // Keep unvisited sources in the integrity report without further I/O.
        let cancelled = cancellation.is_cancelled();
        let path = if cancelled {
            PathBuf::from(source)
        } else {
            Path::new(source)
                .canonicalize()
                .unwrap_or_else(|_| source.into())
        };
        let key = path_key(&path);
        if !cancelled
            && !aliases.contains_key(&key)
            && let Some(group) = resolve_group(&path, cancellation)
        {
            let primary = path_key(Path::new(&group.path));
            aliases.insert(key.clone(), primary.clone());
            aliases.insert(primary.clone(), primary.clone());
            for member in &group.volume_paths {
                aliases.insert(path_key(Path::new(member)), primary.clone());
            }
            groups.insert(primary, group);
        }
        inputs.push((source, path, key));
    }

    // A later primary can identify an earlier member. Preserve the order of
    // first appearance even for interleaved groups and unavailable files.
    let mut order = Vec::new();
    for (source, path, key) in inputs {
        let primary = aliases.get(&key).cloned().unwrap_or(key);
        let group = groups
            .entry(primary.clone())
            .or_insert_with(|| ArchiveGroup {
                path: path_for_display(&path),
                source_paths: Vec::new(),
                volume_paths: Vec::new(),
                warning: None,
            });
        if group.source_paths.is_empty() {
            order.push(primary);
        }
        group.source_paths.push(source.clone());
    }
    order
        .into_iter()
        .filter_map(|key| groups.remove(&key))
        .collect()
}

#[tauri::command]
pub(crate) async fn archive_group_paths(
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> Result<Vec<ArchiveGroup>, String> {
    let lease = state.lifecycle.begin()?;
    tauri::async_runtime::spawn_blocking(move || {
        // A single archive may have many more parts than the queue's 200 jobs.
        let paths = normalize_archive_paths(paths)?;
        let groups = group_volume_paths(&paths, &lease.cancellation);
        if lease.cancellation.is_cancelled() {
            return Err("已取消添加归档。".to_string());
        }
        Ok(groups)
    })
    .await
    .map_err(|_| "分卷识别意外终止，请重新添加。".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn volume_gaps_produce_one_actionable_entry_per_directory_in_selection_order() {
        let root = tempfile::tempdir().unwrap();
        let mut paths = Vec::new();
        for directory in ["资料 乙", "资料 甲"] {
            let folder = root.path().join(directory);
            fs::create_dir(&folder).unwrap();
            let first = folder.join("[测试分组] 资料.7z.001");
            let last = first.with_extension("003");
            // The start header declares a 72-byte archive, split at 32 and 64 bytes.
            fs::write(
                &first,
                hex::decode("377abcaf271c0004eca31f942000000000000000080000000000000081ee5914")
                    .unwrap(),
            )
            .unwrap();
            fs::write(&last, b"nexthead").unwrap();
            paths.extend([path_for_display(&last), path_for_display(&first)]);
        }
        paths.swap(1, 2);
        let grouped = group_volume_paths(&paths, &CancellationToken::default());
        assert_eq!(grouped.len(), 2);
        for (item, first) in grouped.iter().zip(&paths[2..]) {
            assert_eq!(
                fs::canonicalize(&item.path).unwrap(),
                fs::canonicalize(first).unwrap()
            );
            assert_eq!(item.source_paths.len(), 2);
            assert_eq!(item.volume_paths.len(), 2);
            assert!(
                item.warning
                    .as_deref()
                    .unwrap()
                    .contains("[测试分组] 资料.7z.002")
            );
        }
    }

    #[test]
    fn missing_first_volume_keeps_one_selectable_member_and_names_the_gap() {
        let root = tempfile::tempdir().unwrap();
        let paths = ["资料.7z.003", "资料.7z.002"].map(|name| {
            let file = root.path().join(name);
            fs::write(&file, b"part").unwrap();
            path_for_display(&file)
        });
        let groups = group_volume_paths(&paths, &CancellationToken::default());
        assert_eq!(groups.len(), 1);
        assert!(groups[0].path.ends_with("资料.7z.002"));
        assert_eq!(groups[0].source_paths, paths);
        assert!(
            groups[0]
                .warning
                .as_deref()
                .unwrap()
                .contains("资料.7z.001")
        );
    }

    #[test]
    fn complete_independent_archives_with_sequential_names_stay_separate() {
        let root = tempfile::tempdir().unwrap();
        let mut bytes =
            hex::decode("377abcaf271c0004e7f3e38e0000000000000000080000000000000081ee5914")
                .unwrap();
        bytes.extend_from_slice(b"nexthead");
        let paths = ["独立归档.7z.002", "独立归档.7z.001"].map(|name| {
            let file = root.path().join(name);
            fs::write(&file, &bytes).unwrap();
            path_for_display(&file)
        });
        let groups = group_volume_paths(&paths, &CancellationToken::default());
        assert_eq!(groups.len(), 2);
        for (group, file) in groups.iter().zip(paths) {
            assert_eq!(group.source_paths, [file]);
            assert_eq!(group.volume_paths.len(), 1);
            assert!(group.warning.is_none());
        }
    }

    #[test]
    fn cancelled_grouping_keeps_unvisited_sources_for_the_integrity_report() {
        let root = tempfile::tempdir().unwrap();
        let paths =
            ["未检查.zip", "未读取.7z"].map(|name| path_for_display(&root.path().join(name)));
        let token = CancellationToken::default();
        token.cancel();
        let groups = group_volume_paths(&paths, &token);
        assert_eq!(
            groups
                .into_iter()
                .flat_map(|g| g.source_paths)
                .collect::<Vec<_>>(),
            paths
        );
    }
}

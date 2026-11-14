use super::{CancellationToken, analyze_archive, fingerprint_archive_sha256_with_cancellation};
use crate::{RecoveryHistoryStore, history::RecoveredArchiveLocation};
use serde::Serialize;
use std::{collections::HashMap, fs, path::Path, time::SystemTime};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveDuplicate {
    pub path: String,
    pub same_as: Option<String>,
    pub previous: Option<RecoveredArchiveLocation>,
    pub output_available: bool,
    pub error: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveDuplicateReport {
    pub items: Vec<ArchiveDuplicate>,
    pub cancelled: bool,
}

/// Read-only content comparison. Missing or changed sources are inconclusive,
/// never evidence that a queue entry can be removed or a task can be skipped.
pub fn check_archive_duplicates(
    paths: &[String],
    history: &RecoveryHistoryStore,
    cancellation: &CancellationToken,
) -> Result<ArchiveDuplicateReport, String> {
    if paths.is_empty() || paths.len() > 200 {
        return Err("每次可检查 1–200 个归档。".into());
    }
    let mut seen = HashMap::<String, String>::new();
    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        if cancellation.is_cancelled() {
            break;
        }
        let mut item = ArchiveDuplicate {
            path: path.clone(),
            same_as: None,
            previous: None,
            output_available: false,
            error: None,
        };
        let check = || -> Result<String, String> {
            let analysis = analyze_archive(path).map_err(|e| e.to_string())?;
            let before = stamps(&analysis.volume_paths)?;
            let hash = fingerprint_archive_sha256_with_cancellation(&analysis, cancellation)
                .map_err(|e| e.to_string())?;
            let after = analyze_archive(path).map_err(|e| e.to_string())?;
            if analysis.volume_paths != after.volume_paths || before != stamps(&after.volume_paths)?
            {
                return Err("归档在检查期间发生变化，请重新检查。".into());
            }
            Ok(hash)
        };
        match check() {
            Ok(hash) => {
                item.same_as = seen.get(&hash).cloned();
                seen.entry(hash.clone()).or_insert_with(|| path.clone());
                match history.location_by_fingerprint(&hash) {
                    Ok(previous) => {
                        item.output_available = previous
                            .as_ref()
                            .and_then(|value| value.output_directory.as_deref())
                            .is_some_and(|output| !output.is_empty() && Path::new(output).is_dir());
                        item.previous = previous;
                    }
                    Err(error) => item.error = Some(format!("读取历史记录失败：{error}")),
                }
            }
            Err(error) => item.error = Some(error),
        }
        items.push(item);
    }
    Ok(ArchiveDuplicateReport {
        items,
        cancelled: cancellation.is_cancelled(),
    })
}

fn stamps(paths: &[std::path::PathBuf]) -> Result<Vec<(u64, SystemTime)>, String> {
    paths
        .iter()
        .map(|path| {
            let metadata = fs::metadata(path).map_err(|e| e.to_string())?;
            Ok((
                metadata.len(),
                metadata.modified().map_err(|e| e.to_string())?,
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RecoveryHistoryRecord;
    #[test]
    fn copies_match_history_without_credentials_and_missing_outputs_are_reported() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("资料.txt");
        fs::write(&source, "test contents").unwrap();
        let archive = directory.path().join("归档.7z");
        sevenz_rust::compress_to_path(&source, &archive).unwrap();
        let copy = directory.path().join("[测试分组] 副本.dll");
        fs::copy(&archive, &copy).unwrap();
        let output = directory.path().join("输出");
        fs::create_dir(&output).unwrap();
        let token = CancellationToken::default();
        let hash = fingerprint_archive_sha256_with_cancellation(
            &analyze_archive(&archive).unwrap(),
            &token,
        )
        .unwrap();
        let history = RecoveryHistoryStore::open(directory.path().join("history.db")).unwrap();
        history
            .upsert(&RecoveryHistoryRecord {
                fingerprint_sha256: hash,
                archive_name: Some("归档.7z".into()),
                archive_path: Some(archive.to_string_lossy().into()),
                output_directory: Some(output.to_string_lossy().into()),
                archive_format: "7z".into(),
                file_size: fs::metadata(&archive).unwrap().len(),
                volume_count: 1,
                verified_at_ms: 100,
                protected_password: Some("private-history-value".into()),
                root_fingerprint_sha256: None,
            })
            .unwrap();
        let paths = vec![
            archive.to_string_lossy().into_owned(),
            copy.to_string_lossy().into_owned(),
            directory
                .path()
                .join("缺失.zip")
                .to_string_lossy()
                .into_owned(),
        ];
        let report = check_archive_duplicates(&paths, &history, &token).unwrap();
        assert_eq!(report.items[1].same_as.as_deref(), Some(paths[0].as_str()));
        assert!(report.items[1].output_available);
        assert_eq!(
            report.items[1].previous.as_ref().unwrap().verified_at_ms,
            100
        );
        assert!(report.items[2].error.is_some());
        assert!(
            !serde_json::to_string(&report)
                .unwrap()
                .contains("private-history-value")
        );
        fs::remove_dir(output).unwrap();
        assert!(
            !check_archive_duplicates(&paths[1..2], &history, &token)
                .unwrap()
                .items[0]
                .output_available
        );
        fs::write(&source, "different test contents").unwrap();
        let other = directory.path().join("不同内容.7z");
        sevenz_rust::compress_to_path(&source, &other).unwrap();
        let changed =
            check_archive_duplicates(&[other.to_string_lossy().into()], &history, &token).unwrap();
        assert!(changed.items[0].previous.is_none());
        token.cancel();
        assert!(
            check_archive_duplicates(&paths, &history, &token)
                .unwrap()
                .cancelled
        );
    }
}

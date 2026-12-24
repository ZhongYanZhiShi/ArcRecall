use super::{CancellationToken, fingerprint_archive_sha256_with_cancellation};
use crate::{RecoveryHistoryStore, history::RecoveredArchiveLocation};
use serde::Serialize;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_CREATION, FILE_NOTIFY_CHANGE_DIR_NAME,
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
        FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
    },
    System::Threading::WaitForSingleObject,
};

fn is_zip_volume_candidate_name(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    let number = |s: &str| s.len() >= 2 && s.bytes().all(|b| b.is_ascii_digit());
    if let Some(digits) = ext.strip_prefix(['z', 'Z']) {
        return number(digits);
    }
    number(ext)
        && path
            .with_extension("")
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("zip") || s.eq_ignore_ascii_case("zipx"))
}

#[cfg(not(windows))]
struct DirectoryChangeWatch;

#[cfg(windows)]
struct DirectoryChangeWatch {
    handle: HANDLE,
    failed: bool,
}

#[cfg(windows)]
impl DirectoryChangeWatch {
    fn new(parent: &Path) -> Self {
        use std::os::windows::ffi::OsStrExt;
        let wide: Vec<_> = parent.as_os_str().encode_wide().chain([0]).collect();
        let flags = FILE_NOTIFY_CHANGE_ATTRIBUTES
            | FILE_NOTIFY_CHANGE_CREATION
            | FILE_NOTIFY_CHANGE_DIR_NAME
            | FILE_NOTIFY_CHANGE_FILE_NAME
            | FILE_NOTIFY_CHANGE_LAST_WRITE
            | FILE_NOTIFY_CHANGE_SIZE;
        // SAFETY: wide is NUL-terminated and lives through the call.
        let handle = unsafe { FindFirstChangeNotificationW(wide.as_ptr(), 0, flags) };
        let failed = handle.is_null() || handle == INVALID_HANDLE_VALUE;
        Self {
            handle: if failed { INVALID_HANDLE_VALUE } else { handle },
            failed,
        }
    }

    fn poll_changed(&mut self) -> bool {
        if self.failed {
            return true;
        }
        let mut changed = false;
        for _ in 0..64 {
            // SAFETY: the active watch owns the notification handle.
            match unsafe { WaitForSingleObject(self.handle, 0) } {
                WAIT_TIMEOUT => return changed,
                WAIT_OBJECT_0 => {
                    changed = true;
                    // SAFETY: the handle just signaled and is still live.
                    if unsafe { FindNextChangeNotification(self.handle) } != 0 {
                        continue;
                    }
                }
                _ => {}
            }
            self.close();
            return true;
        }
        true
    }

    fn close(&mut self) {
        if !self.failed && self.handle != INVALID_HANDLE_VALUE && !self.handle.is_null() {
            // SAFETY: this watch owns the handle and closes it exactly once.
            unsafe {
                FindCloseChangeNotification(self.handle);
            }
        }
        self.failed = true;
        self.handle = INVALID_HANDLE_VALUE;
    }
}

#[cfg(windows)]
impl Drop for DirectoryChangeWatch {
    fn drop(&mut self) {
        self.close();
    }
}

fn refresh_post_sibling_cache(
    path: &Path,
    #[cfg_attr(not(windows), allow(unused_variables))] watches: &mut HashMap<
        PathBuf,
        DirectoryChangeWatch,
    >,
    cancellation: &CancellationToken,
) -> Result<(), super::RecoveryError> {
    if !is_zip_volume_candidate_name(path) {
        return Ok(());
    }
    if cancellation.is_cancelled() {
        return Err(super::RecoveryError::Cancelled);
    }
    let canonical = path.canonicalize()?;
    let Some(parent) = canonical.parent() else {
        return Ok(());
    };
    #[cfg(windows)]
    {
        if let Some(watch) = watches.get_mut(parent) {
            if watch.poll_changed() {
                super::ScopedStemGroupCache::invalidate_parent(parent);
            }
        } else {
            let watch = DirectoryChangeWatch::new(parent);
            if watch.failed {
                super::ScopedStemGroupCache::invalidate_parent(parent);
            }
            watches.insert(parent.to_path_buf(), watch);
        }
    }
    #[cfg(not(windows))]
    super::ScopedStemGroupCache::invalidate_parent(parent);
    Ok(())
}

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
    let mut prepared = Vec::with_capacity(paths.len());
    {
        let _pre_cache = super::ScopedStemGroupCache::enter();
        for path in paths {
            if cancellation.is_cancelled() {
                break;
            }
            let result =
                match super::recovery::analyze_archive_cancellable(path, Some(cancellation)) {
                    Ok(analysis) => stamps(&analysis.volume_paths).map(|before| (analysis, before)),
                    Err(super::RecoveryError::Cancelled) => break,
                    Err(error) => Err(error.to_string()),
                };
            prepared.push((path, result));
        }
    }

    let _post_cache = super::ScopedStemGroupCache::enter();
    let mut post_dir_watches = HashMap::new();
    let mut seen = HashMap::<String, String>::new();
    let mut items = Vec::with_capacity(prepared.len());
    for (path, pre_result) in prepared {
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
        let (analysis, before) = match pre_result {
            Ok(value) => value,
            Err(error) => {
                item.error = Some(error);
                items.push(item);
                continue;
            }
        };
        let hash = match fingerprint_archive_sha256_with_cancellation(&analysis, cancellation) {
            Ok(value) => value,
            Err(super::RecoveryError::Cancelled) => break,
            Err(error) => {
                item.error = Some(error.to_string());
                items.push(item);
                continue;
            }
        };
        match refresh_post_sibling_cache(Path::new(path), &mut post_dir_watches, cancellation) {
            Err(super::RecoveryError::Cancelled) => break,
            Err(error) => {
                item.error = Some(error.to_string());
                items.push(item);
                continue;
            }
            Ok(()) => {}
        }
        let after = match super::recovery::analyze_archive_cancellable(path, Some(cancellation)) {
            Ok(value) => value,
            Err(super::RecoveryError::Cancelled) => break,
            Err(error) => {
                item.error = Some(error.to_string());
                items.push(item);
                continue;
            }
        };
        if cancellation.is_cancelled() {
            break;
        }
        let after_stamps = match stamps(&after.volume_paths) {
            Ok(value) => value,
            Err(error) => {
                item.error = Some(error);
                items.push(item);
                continue;
            }
        };
        if analysis.volume_paths != after.volume_paths || before != after_stamps {
            item.error = Some("归档在检查期间发生变化，请重新检查。".into());
            items.push(item);
            continue;
        }
        if cancellation.is_cancelled() {
            break;
        }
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
    use crate::tools::analyze_archive;

    #[test]
    fn only_zip_volume_names_need_directory_watches() {
        for name in ["包.z01", "包.Z123", "包.ZIP.01", "包.zipX.001"] {
            assert!(is_zip_volume_candidate_name(Path::new(name)), "{name}");
        }
        for name in [
            "包.zip",
            "包.zipx",
            "包.7z",
            "包.rar",
            "包.tar",
            "包.001",
            ".01",
            ".001",
            "包.z1",
            "包.zip.1",
            "包.zip.２３",
        ] {
            assert!(!is_zip_volume_candidate_name(Path::new(name)), "{name}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn directory_watch_detects_same_size_write_with_restored_mtime() {
        use std::io::Write;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("归档.zip.001");
        fs::write(&path, b"first").unwrap();
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let mut watch = DirectoryChangeWatch::new(&directory.path().canonicalize().unwrap());
        assert!(!watch.poll_changed());
        {
            let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.write_all(b"other").unwrap();
            file.set_modified(modified).unwrap();
        }
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
        assert!(watch.poll_changed());
        assert!(!watch.poll_changed());
    }

    #[test]
    fn standalone_numbered_zips_match_an_ordinary_zip_without_grouping_volumes() {
        let directory = tempfile::tempdir().unwrap();
        let token = CancellationToken::default();
        let history = RecoveryHistoryStore::open(directory.path().join("history.db")).unwrap();
        let mut empty_zip = [0u8; 22];
        empty_zip[..4].copy_from_slice(b"PK\x05\x06");
        let paths = ["独立包.zip.001", "独立包.zip.002", "普通.zip"].map(|name| {
            let path = directory.path().join(name);
            fs::write(&path, empty_zip).unwrap();
            path.to_string_lossy().into_owned()
        });
        #[cfg(windows)]
        let _locked_log = {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(0)
                .open(directory.path().join("独立包.zip.log"))
                .unwrap()
        };
        let report = check_archive_duplicates(&paths, &history, &token).unwrap();
        assert_eq!(report.items.len(), 3);
        for (index, item) in report.items.iter().enumerate() {
            assert_eq!(item.error, None, "{item:?}");
            assert_eq!(
                item.same_as.as_deref(),
                (index > 0).then_some(paths[0].as_str())
            );
        }
    }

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

use std::cell::Cell;
use std::fs;
use std::io;
use std::path::Path;

use super::super::runner::CancellationToken;
use super::{RecoveryError, ensure_not_cancelled};

pub const DEFAULT_TASK_MAX_BYTES: u64 = 100 * 1024 * 1024 * 1024;
pub const DEFAULT_TASK_MAX_ENTRIES: u64 = 100_000;
const DISK_RESERVE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ARCHIVE_EXPANSION_RATIO: u64 = 10_000;

/// Shared by space preflight and every extraction entry point. The configured
/// task budget may change; the expansion-ratio protection always applies.
pub fn check_extraction_limits(
    max_bytes: u64,
    max_entries: u64,
    archive_bytes: u64,
    total_bytes: u64,
    entry_count: u64,
) -> Result<(), RecoveryError> {
    let byte_limit = max_bytes.min(
        archive_bytes
            .max(1)
            .saturating_mul(MAX_ARCHIVE_EXPANSION_RATIO),
    );
    if entry_count > max_entries {
        return Err(RecoveryError::BudgetExceeded(format!(
            "归档包含 {entry_count} 个条目，超过剩余 {max_entries} 个条目的任务预算。"
        )));
    }
    if total_bytes > byte_limit {
        return Err(RecoveryError::BudgetExceeded(format!(
            "归档声明展开后约 {} MiB，超过 {} MiB 的任务预算或展开比例安全上限。",
            total_bytes / (1024 * 1024),
            byte_limit / (1024 * 1024)
        )));
    }
    Ok(())
}

/// Shared by root, decoded wrappers and every nested archive in one task.
pub(crate) struct TaskDiskBudget {
    max_bytes: u64,
    max_entries: u64,
    bytes: Cell<u64>,
    entries: Cell<u64>,
}

impl TaskDiskBudget {
    pub(crate) fn new(max_bytes: u64, max_entries: u64) -> Self {
        Self {
            max_bytes,
            max_entries,
            bytes: Cell::new(0),
            entries: Cell::new(0),
        }
    }

    pub(crate) fn remaining(&self) -> (u64, u64) {
        (
            self.max_bytes.saturating_sub(self.bytes.get()),
            self.max_entries.saturating_sub(self.entries.get()),
        )
    }

    pub(super) fn consume(&self, bytes: u64, entries: u64) -> Result<(), RecoveryError> {
        let (remaining_bytes, remaining_entries) = self.remaining();
        if bytes > remaining_bytes || entries > remaining_entries {
            return Err(RecoveryError::BudgetExceeded(format!(
                "累计展开量超过任务预算（最多 {} MiB / {} 项）；已完成输出保留。",
                self.max_bytes / (1024 * 1024),
                self.max_entries
            )));
        }
        self.bytes.set(self.bytes.get() + bytes);
        self.entries.set(self.entries.get() + entries);
        Ok(())
    }
}

impl Default for TaskDiskBudget {
    fn default() -> Self {
        Self::new(DEFAULT_TASK_MAX_BYTES, DEFAULT_TASK_MAX_ENTRIES)
    }
}

pub(super) fn check_free_space(path: &Path, needed: u64) -> Result<(), RecoveryError> {
    if let Some(available) = available_space(path)?
        && available < needed.saturating_add(DISK_RESERVE_BYTES)
    {
        return Err(RecoveryError::BudgetExceeded(
            "目标磁盘可用空间不足，需保留至少 256 MiB 空余空间。".into(),
        ));
    }
    Ok(())
}

fn nearest_existing_directory(path: &Path) -> io::Result<&Path> {
    let mut existing = path;
    while !existing.exists() {
        existing = existing
            .parent()
            .ok_or_else(|| io::Error::other("无法定位目标磁盘"))?;
    }
    if existing.is_file() {
        existing = existing
            .parent()
            .ok_or_else(|| io::Error::other("无法定位目标目录"))?;
    }
    Ok(existing)
}

#[cfg(windows)]
pub fn available_space(path: &Path) -> io::Result<Option<u64>> {
    use std::os::windows::ffi::OsStrExt;
    let existing = nearest_existing_directory(path)?;
    let wide: Vec<u16> = existing.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut available = 0;
    // SAFETY: NUL-terminated path and a valid writable u64; other outputs optional.
    let result = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Some(available))
}

#[cfg(not(windows))]
pub fn available_space(_path: &Path) -> io::Result<Option<u64>> {
    Ok(None)
}

#[cfg(windows)]
fn volume_identity(path: &Path) -> Option<String> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let existing = nearest_existing_directory(path).ok()?;
    let wide: Vec<u16> = existing.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut mount = vec![0u16; wide.len().saturating_add(260)];
    // SAFETY: NUL-terminated input path and writable mount buffer with its length in u16s.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW(
            wide.as_ptr(),
            mount.as_mut_ptr(),
            mount.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }
    let mount_len = mount.iter().position(|&c| c == 0).unwrap_or(mount.len());
    let mut guid = vec![0u16; 64];
    // SAFETY: NUL-terminated mount point from GetVolumePathNameW and writable 64-u16 buffer.
    let guid_ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetVolumeNameForVolumeMountPointW(
            mount.as_ptr(),
            guid.as_mut_ptr(),
            guid.len() as u32,
        )
    };
    let chosen = if guid_ok != 0 {
        let len = guid.iter().position(|&c| c == 0).unwrap_or(guid.len());
        std::ffi::OsString::from_wide(&guid[..len])
    } else {
        std::ffi::OsString::from_wide(&mount[..mount_len])
    };
    Some(chosen.to_string_lossy().to_ascii_lowercase())
}

#[cfg(unix)]
fn volume_identity(path: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    let existing = nearest_existing_directory(path).ok()?;
    Some(fs::metadata(existing).ok()?.dev())
}

/// Returns whether two paths resolve to the same backing filesystem volume.
/// Conservatively returns `true` when volume identity cannot be determined.
pub fn same_filesystem_volume(left: &Path, right: &Path) -> bool {
    match (volume_identity(left), volume_identity(right)) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    }
}

/// Do not traverse symlinks/reparse points. Stop early at the configured bound.
pub(super) fn directory_usage(
    path: &Path,
    max_bytes: u64,
    max_entries: u64,
    cancellation: &CancellationToken,
) -> Result<(u64, u64), RecoveryError> {
    directory_usage_checked(path, max_bytes, max_entries, || {
        ensure_not_cancelled(cancellation)
    })
}

fn directory_usage_checked(
    path: &Path,
    max_bytes: u64,
    max_entries: u64,
    mut check_cancelled: impl FnMut() -> Result<(), RecoveryError>,
) -> Result<(u64, u64), RecoveryError> {
    check_cancelled()?;
    if !path.exists() {
        return Ok((0, 0));
    }
    let mut pending = vec![path.to_path_buf()];
    let (mut bytes, mut entries) = (0u64, 0u64);
    while let Some(directory) = pending.pop() {
        check_cancelled()?;
        for entry in fs::read_dir(directory)? {
            check_cancelled()?;
            let entry = entry?;
            // ReadDir already supplies this metadata on Windows. Reopening every
            // path makes each 500 ms budget check contend with extraction I/O.
            // DirEntry::metadata, like symlink_metadata, does not follow links.
            let meta = entry.metadata()?;
            entries = entries.saturating_add(1);
            if entries > max_entries {
                return Err(RecoveryError::BudgetExceeded(
                    "实时展开量已超过任务磁盘预算".into(),
                ));
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    continue;
                }
            }
            if meta.is_file() {
                bytes = bytes.saturating_add(meta.len());
            } else if meta.is_dir() {
                pending.push(entry.path());
            }
            if bytes > max_bytes {
                return Err(RecoveryError::BudgetExceeded(
                    "实时展开量已超过任务磁盘预算".into(),
                ));
            }
        }
    }
    Ok((bytes, entries))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cumulative_budget_counts_siblings_and_wrappers() {
        let budget = TaskDiskBudget::new(100, 5);
        budget.consume(40, 2).unwrap();
        budget.consume(50, 2).unwrap();
        assert!(budget.consume(11, 1).is_err());
        assert_eq!(budget.remaining(), (10, 1));
        budget.consume(10, 1).unwrap();
        assert!(budget.consume(0, 1).is_err());
        assert!(budget.consume(u64::MAX, 0).is_err());
    }
    #[test]
    fn actual_output_enforces_bytes_and_entries() {
        let directory = tempfile::tempdir().unwrap();
        let cancellation = CancellationToken::default();
        fs::write(directory.path().join("a"), [0; 12]).unwrap();
        assert!(matches!(
            directory_usage(directory.path(), 11, 10, &cancellation),
            Err(RecoveryError::BudgetExceeded(_))
        ));
        assert!(matches!(
            directory_usage(directory.path(), 100, 0, &cancellation),
            Err(RecoveryError::BudgetExceeded(_))
        ));
        assert_eq!(
            directory_usage(directory.path(), 12, 1, &cancellation).unwrap(),
            (12, 1)
        );
        #[cfg(windows)]
        assert!(available_space(directory.path()).unwrap().unwrap() > 0);
    }

    #[test]
    fn directory_scan_stops_during_traversal_and_before_io_when_cancelled() {
        let directory = tempfile::tempdir().unwrap();
        for index in 0..20 {
            fs::write(directory.path().join(index.to_string()), [0; 12]).unwrap();
        }
        let cancellation = CancellationToken::default();
        let mut checks = 0;
        let result = directory_usage_checked(directory.path(), u64::MAX, u64::MAX, || {
            checks += 1;
            if checks == 5 {
                cancellation.cancel();
            }
            ensure_not_cancelled(&cancellation)
        });
        assert!(matches!(result, Err(RecoveryError::Cancelled)));
        assert_eq!(checks, 5);
        assert!(matches!(
            directory_usage(&directory.path().join("missing"), 0, 0, &cancellation),
            Err(RecoveryError::Cancelled)
        ));
    }

    #[test]
    fn repeated_scans_observe_growing_files_and_new_entries() {
        let directory = tempfile::tempdir().unwrap();
        let cancellation = CancellationToken::default();
        let file = directory.path().join("growing.bin");
        fs::write(&file, [0; 4]).unwrap();
        assert_eq!(
            directory_usage(directory.path(), 8, 2, &cancellation).unwrap(),
            (4, 1)
        );
        fs::write(&file, [0; 9]).unwrap();
        assert!(matches!(
            directory_usage(directory.path(), 8, 2, &cancellation),
            Err(RecoveryError::BudgetExceeded(_))
        ));
        fs::write(&file, [0; 4]).unwrap();
        fs::write(directory.path().join("new.bin"), [0; 1]).unwrap();
        assert!(matches!(
            directory_usage(directory.path(), 8, 1, &cancellation),
            Err(RecoveryError::BudgetExceeded(_))
        ));
    }

    #[cfg(windows)]
    #[test]
    fn junctions_are_counted_but_their_targets_are_not_traversed() {
        use std::os::windows::process::CommandExt;
        let directory = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("outside.bin"), [0; 100]).unwrap();
        let junction = directory.path().join("junction");
        let output = std::process::Command::new("cmd.exe")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(outside.path())
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(output.status.success());
        let cancellation = CancellationToken::default();
        let usage = directory_usage(directory.path(), 0, 1, &cancellation);
        let exceeded = directory_usage(directory.path(), 0, 0, &cancellation);
        fs::remove_dir(&junction).unwrap();
        assert_eq!(usage.unwrap(), (0, 1));
        assert!(matches!(exceeded, Err(RecoveryError::BudgetExceeded(_))));
        assert!(outside.path().join("outside.bin").exists());
    }
}

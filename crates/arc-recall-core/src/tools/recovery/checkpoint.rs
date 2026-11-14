//! Durable password-search state. Temporary extraction output is never a checkpoint.
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::super::runner::CancellationToken;
use super::{
    ArchiveAnalysis, RecoveryComputeMode, RecoveryDictionary, RecoveryError, RecoveryJob,
    ensure_not_cancelled, fingerprint_archive_sha256_with_cancellation, fingerprint_file_sha256,
    path_for_display,
};

#[derive(Debug, Clone)]
pub struct RecoveryCheckpointOptions {
    pub recursive: bool,
    pub directory: PathBuf,
    pub resume_id: Option<String>,
    /// Nested extraction uses a staging directory, but continuing must use its final destination.
    pub output_directory: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecoveryCheckpointInfo {
    pub recursive: bool,
    pub id: String,
    pub archive_path: String,
    pub output_directory: String,
    pub created_at_ms: u64,
    pub candidate_count: u64,
    pub compute_mode: RecoveryComputeMode,
    pub completed_candidates: u64,
    pub engine: Option<String>,
    pub busy: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CpuCursor {
    pub offset: u64,
    pub attempted: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct EngineState {
    pub executable_sha256: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub exhausted_limit: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CheckpointState {
    version: u32,
    pub info: RecoveryCheckpointInfo,
    archive_sha256: String,
    dictionary_sha256: Option<String>,
    pub cpu: BTreeMap<String, CpuCursor>,
    pub engines: BTreeMap<String, EngineState>,
}

fn failure(message: &str) -> RecoveryError {
    RecoveryError::Checkpoint(message.into())
}

pub(super) fn read_state(directory: &Path) -> Result<CheckpointState, RecoveryError> {
    let path = directory.join("checkpoint.json");
    if fs::metadata(&path)?.len() > 1024 * 1024 {
        return Err(failure("断点记录过大，无法读取。"));
    }
    let state: CheckpointState = serde_json::from_slice(&fs::read(path)?)
        .map_err(|_| failure("断点记录损坏或格式不受支持。"))?;
    if state.version != 1 {
        return Err(failure("断点版本不受支持，请重新开始任务。"));
    }
    Ok(state)
}

fn copy_dictionary_snapshot(
    source: &mut impl Read,
    destination: &mut impl Write,
    cancellation: &CancellationToken,
) -> Result<String, RecoveryError> {
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        ensure_not_cancelled(cancellation)?;
        let read = source.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        destination.write_all(&buffer[..read])?;
        hash.update(&buffer[..read]);
    }
    Ok(hex::encode(hash.finalize()))
}

pub(super) fn save_state(directory: &Path, state: &CheckpointState) -> Result<(), RecoveryError> {
    let mut pending = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut pending, state).map_err(|_| failure("断点状态无法序列化。"))?;
    pending.flush()?;
    pending.as_file().sync_all()?;
    pending
        .persist(directory.join("checkpoint.json"))
        .map_err(|e| e.error)?;
    Ok(())
}

fn plain_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return false;
            }
        }
        m.is_dir() && !m.file_type().is_symlink()
    })
}

fn entry_directory(root: &Path, id: &str) -> Result<PathBuf, RecoveryError> {
    if !id.starts_with("resume-")
        || id.len() > 80
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(failure("断点标识无效。"));
    }
    let directory = root.join(id);
    if !plain_directory(root) || !plain_directory(&directory) {
        return Err(failure("断点目录不存在或不是普通目录。"));
    }
    Ok(directory)
}

fn lock(directory: &Path) -> Result<File, RecoveryError> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(directory.join("owner.lock"))?;
    file.try_lock()
        .map_err(|_| failure("该断点正在使用，暂时无法继续或删除。"))?;
    Ok(file)
}

pub fn recovery_checkpoint_info(
    root: &Path,
    id: &str,
) -> Result<RecoveryCheckpointInfo, RecoveryError> {
    let directory = entry_directory(root, id)?;
    let mut state = read_state(&directory)?;
    if state.info.id != id || state.dictionary_sha256.is_none() {
        return Err(failure("断点尚未准备完成，无法继续。"));
    }
    state.info.busy = lock(&directory).is_err();
    Ok(state.info)
}

pub fn list_recovery_checkpoints(
    root: &Path,
) -> Result<Vec<RecoveryCheckpointInfo>, RecoveryError> {
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut items = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let id = entry.file_name().to_string_lossy().into_owned();
        if entry_directory(root, &id).is_err() {
            continue;
        }
        let directory = entry.path();
        match read_state(&directory) {
            Ok(state) => {
                let mut info = state.info;
                info.id = id;
                info.busy = lock(&directory).is_err();
                if state.dictionary_sha256.is_none() {
                    if info.busy {
                        continue;
                    }
                    info.error =
                        Some("任务在准备字典前中断，尚无可继续的验密进度，可删除此记录。".into());
                }
                items.push(info);
            }
            Err(_) => items.push(RecoveryCheckpointInfo {
                id,
                recursive: false,
                archive_path: String::new(),
                output_directory: String::new(),
                created_at_ms: 0,
                candidate_count: 0,
                compute_mode: RecoveryComputeMode::default(),
                completed_candidates: 0,
                engine: None,
                busy: lock(&directory).is_err(),
                error: Some("断点记录损坏，可删除后重新开始。".into()),
            }),
        }
    }
    items.sort_by_key(|item| std::cmp::Reverse(item.created_at_ms));
    Ok(items)
}

pub fn delete_recovery_checkpoint(root: &Path, id: &str) -> Result<(), RecoveryError> {
    let directory = entry_directory(root, id)?;
    let _owner = lock(&directory)?;
    fs::remove_dir_all(directory)?;
    Ok(())
}

pub(super) struct CheckpointWorkspace {
    pub directory: PathBuf,
    _owner: File,
    keep: bool,
}

impl CheckpointWorkspace {
    pub fn open(
        job: &RecoveryJob,
        analysis: &ArchiveAnalysis,
        mode: RecoveryComputeMode,
        cancellation: &CancellationToken,
        fingerprint: Option<&str>,
    ) -> Result<Option<Self>, RecoveryError> {
        let Some(options) = &job.checkpoint else {
            return Ok(None);
        };
        fs::create_dir_all(&options.directory)?;
        if !plain_directory(&options.directory) {
            return Err(failure("断点存储位置不是普通目录。"));
        }
        if let Some(id) = &options.resume_id {
            let directory = entry_directory(&options.directory, id)?;
            let owner = lock(&directory)?;
            let state = read_state(&directory)?;
            if state.info.id != *id
                || state.info.compute_mode != mode
                || Path::new(&state.info.archive_path) != Path::new(&analysis.archive_path)
            {
                return Err(failure("归档或计算模式与断点不一致，请重新开始任务。"));
            }
            if fingerprint_archive_sha256_with_cancellation(analysis, cancellation)?
                != state.archive_sha256
            {
                return Err(failure("归档或分卷内容已经改变，不能继续旧断点。"));
            }
            let Some(expected) = &state.dictionary_sha256 else {
                return Err(failure("断点尚未保存字典。"));
            };
            ensure_not_cancelled(cancellation)?;
            if super::archive::fingerprint_file_sha256_with_cancellation(
                &directory.join("dictionary.txt"),
                cancellation,
            )? != *expected
            {
                return Err(failure("断点字典快照已经改变或损坏，不能继续旧进度。"));
            }
            // A killed process may leave normalized input copies behind. They are recreated
            // from the verified original volume set at exactly the same paths.
            let work = directory.join("work");
            if work.exists() && !plain_directory(&work) {
                return Err(failure("断点工作目录不是普通目录。"));
            }
            let split = directory.join("work/split-volumes");
            if split.exists() {
                if !plain_directory(&split) {
                    return Err(failure("断点工作目录包含无效链接。"));
                }
                fs::remove_dir_all(split)?;
            }
            return Ok(Some(Self {
                directory,
                _owner: owner,
                keep: true,
            }));
        }
        let directory = tempfile::Builder::new()
            .prefix("resume-")
            .tempdir_in(&options.directory)?
            .keep();
        let owner = lock(&directory)?;
        let workspace = Self {
            directory,
            _owner: owner,
            keep: false,
        };
        let state = CheckpointState {
            version: 1,
            info: RecoveryCheckpointInfo {
                recursive: options.recursive,
                id: workspace
                    .directory
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                archive_path: analysis.archive_path.clone(),
                output_directory: path_for_display(
                    options
                        .output_directory
                        .as_deref()
                        .unwrap_or(&job.output_directory),
                ),
                created_at_ms: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis() as u64,
                candidate_count: 0,
                compute_mode: mode,
                completed_candidates: 0,
                engine: None,
                busy: false,
                error: None,
            },
            archive_sha256: match fingerprint {
                Some(fingerprint) => fingerprint.to_owned(),
                None => fingerprint_archive_sha256_with_cancellation(analysis, cancellation)?,
            },
            dictionary_sha256: None,
            cpu: BTreeMap::new(),
            engines: BTreeMap::new(),
        };
        save_state(&workspace.directory, &state)?;
        Ok(Some(workspace))
    }

    pub fn dictionary(
        &mut self,
        prepare: &mut impl FnMut() -> Result<RecoveryDictionary, RecoveryError>,
        cancellation: &CancellationToken,
    ) -> Result<RecoveryDictionary, RecoveryError> {
        let mut state = read_state(&self.directory)?;
        let path = self.directory.join("dictionary.txt");
        if state.dictionary_sha256.is_none() {
            let dictionary = prepare()?;
            let mut source = File::open(dictionary.path)?;
            let mut pending = tempfile::NamedTempFile::new_in(&self.directory)?;
            let hash = copy_dictionary_snapshot(&mut source, &mut pending, cancellation)?;
            pending.as_file().sync_all()?;
            ensure_not_cancelled(cancellation)?;
            pending.persist(&path).map_err(|e| e.error)?;
            state.info.candidate_count = dictionary.candidate_count;
            state.dictionary_sha256 = Some(hash);
            save_state(&self.directory, &state)?;
        }
        self.keep = true;
        Ok(RecoveryDictionary {
            path,
            candidate_count: state.info.candidate_count,
        })
    }

    pub fn complete(&mut self) {
        self.keep = false;
    }
}

impl Drop for CheckpointWorkspace {
    fn drop(&mut self) {
        if !self.keep {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

pub(super) fn state_directory(job: &RecoveryJob) -> Option<&Path> {
    job.checkpoint.as_ref()?;
    job.work_directory.parent()
}

pub(super) fn cpu_cursor(job: &RecoveryJob, key: &str) -> Result<CpuCursor, RecoveryError> {
    let Some(directory) = state_directory(job) else {
        return Ok(CpuCursor::default());
    };
    Ok(read_state(directory)?
        .cpu
        .get(key)
        .cloned()
        .unwrap_or_default())
}

pub(super) fn save_cpu_cursor(
    job: &RecoveryJob,
    key: &str,
    cursor: CpuCursor,
) -> Result<(), RecoveryError> {
    let Some(directory) = state_directory(job) else {
        return Ok(());
    };
    let mut state = read_state(directory)?;
    state.info.completed_candidates = cursor.attempted;
    state.info.engine = Some("7-Zip CPU".into());
    state.cpu.insert(key.into(), cursor);
    save_state(directory, &state)
}

pub(super) fn prepare_engine(
    job: &RecoveryJob,
    key: &str,
    request: &super::super::runner::ProcessRequest,
) -> Result<Option<EngineState>, RecoveryError> {
    let Some(directory) = state_directory(job) else {
        return Ok(None);
    };
    let mut state = read_state(directory)?;
    let expected = EngineState {
        executable_sha256: fingerprint_file_sha256(&request.program)?,
        args: request
            .args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect(),
        cwd: request
            .current_dir
            .as_deref()
            .map(path_for_display)
            .unwrap_or_default(),
        exhausted_limit: None,
    };
    if let Some(previous) = state.engines.get(key) {
        // Workload can change between sessions without changing the candidate domain.
        let candidates = |args: &[String]| {
            args.iter()
                .filter(|arg| !arg.starts_with("--workload-profile="))
                .cloned()
                .collect::<Vec<_>>()
        };
        if previous.executable_sha256 != expected.executable_sha256
            || candidates(&previous.args) != candidates(&expected.args)
            || previous.cwd != expected.cwd
        {
            return Err(failure(
                "引擎、哈希或启动参数与断点不一致，请重新开始任务。",
            ));
        }
        return Ok(Some(previous.clone()));
    }
    state.info.engine = Some(
        if key.starts_with("hashcat") {
            "Hashcat"
        } else {
            "John CPU"
        }
        .into(),
    );
    state.engines.insert(key.into(), expected.clone());
    save_state(directory, &state)?;
    Ok(Some(expected))
}

pub(super) fn engine_exhausted(
    job: &RecoveryJob,
    key: &str,
    limit: usize,
) -> Result<(), RecoveryError> {
    let Some(directory) = state_directory(job) else {
        return Ok(());
    };
    let mut state = read_state(directory)?;
    state
        .engines
        .get_mut(key)
        .ok_or_else(|| failure("缺少引擎断点记录。"))?
        .exhausted_limit = Some(limit);
    save_state(directory, &state)
}

pub(super) fn write_hash(path: &Path, content: &str, durable: bool) -> Result<(), RecoveryError> {
    if durable && path.exists() {
        if fs::read(path)? != content.as_bytes() {
            return Err(failure("验密哈希与断点不一致，不能继续旧进度。"));
        }
    } else {
        fs::write(path, content)?;
    }
    Ok(())
}

// Bundled Hashcat 7.1.2 uses the 64-bit restore_data_t layout (296 bytes),
// followed by argc newline-delimited arguments. Never execute arbitrary saved argv.
pub(super) fn validate_hashcat_restore(
    path: &Path,
    expected: &EngineState,
) -> Result<(), RecoveryError> {
    let data = bounded_restore(path)?;
    let invalid = || failure("Hashcat 恢复文件损坏或参数不匹配，请删除断点后重新开始。");
    if data.len() < 296 || u32::from_le_bytes(data[..4].try_into().unwrap()) != 611 {
        return Err(invalid());
    }
    let cwd_end = data[4..260]
        .iter()
        .position(|b| *b == 0)
        .ok_or_else(invalid)?;
    let cwd = std::str::from_utf8(&data[4..4 + cwd_end]).map_err(|_| invalid())?;
    if Path::new(cwd) != Path::new(&expected.cwd) {
        return Err(invalid());
    }
    let argc = u32::from_le_bytes(data[280..284].try_into().unwrap()) as usize;
    let lines: Vec<_> = std::str::from_utf8(&data[296..])
        .map_err(|_| invalid())?
        .lines()
        .collect();
    if argc != expected.args.len() + 1 || lines.len() != argc || lines[1..] != expected.args {
        return Err(invalid());
    }
    // This application uses exactly one dictionary, no mask and no rule expansion.
    if data[260..268].iter().any(|b| *b != 0) {
        return Err(invalid());
    }
    Ok(())
}

fn bounded_restore(path: &Path) -> Result<Vec<u8>, RecoveryError> {
    if fs::metadata(path)?.len() > 1024 * 1024 {
        return Err(failure("引擎恢复文件过大。"));
    }
    Ok(fs::read(path)?)
}

pub(super) fn validate_john_restore(
    path: &Path,
    expected: &EngineState,
) -> Result<(), RecoveryError> {
    let data = bounded_restore(path)?;
    let invalid = || failure("John 恢复文件损坏或参数不匹配，请删除断点后重新开始。");
    let text = std::str::from_utf8(&data).map_err(|_| invalid())?;
    let mut lines = text.lines();
    if !matches!(lines.next(), Some("REC4")) {
        return Err(invalid());
    }
    let count: usize = lines
        .next()
        .ok_or_else(invalid)?
        .parse()
        .map_err(|_| invalid())?;
    if !(2..=250).contains(&count) {
        return Err(invalid());
    }
    let args: Vec<_> = lines.by_ref().take(count - 1).collect();
    if args.len() != count - 1 || args.len() < expected.args.len() {
        return Err(invalid());
    }
    for (actual, expected) in args.iter().zip(&expected.args) {
        if *actual != expected && !(expected == "--nolog" && *actual == "--no-log") {
            return Err(invalid());
        }
    }
    let mut extra = std::collections::HashSet::new();
    for arg in &args[expected.args.len()..] {
        let (key, value) = arg.split_once('=').ok_or_else(invalid)?;
        if !matches!(
            key,
            "--format" | "--input-encoding" | "--internal-codepage" | "--target-encoding"
        ) || !extra.insert(key)
            || value.is_empty()
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(invalid());
        }
    }
    if lines.count() < 13 {
        return Err(invalid());
    }
    Ok(())
}

fn validate_restore(path: &Path, expected: &EngineState, john: bool) -> Result<(), RecoveryError> {
    if john {
        validate_john_restore(path, expected)
    } else {
        validate_hashcat_restore(path, expected)
    }
}

/// Keep an atomically published copy of a complete engine checkpoint. In particular,
/// John rewrites its .rec in place, so a process killed mid-write can damage that file.
pub(super) fn capture_restore(path: &Path, expected: &EngineState, john: bool) {
    let capture = || -> Result<(), RecoveryError> {
        let data = bounded_restore(path)?;
        let mut copy = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        copy.write_all(&data)?;
        copy.flush()?;
        validate_restore(copy.path(), expected, john)?;
        if bounded_restore(path)? != data {
            return Ok(());
        }
        copy.as_file().sync_all()?;
        copy.persist(path.with_extension("last-checkpoint"))
            .map_err(|e| e.error)?;
        Ok(())
    };
    // The original file can briefly disappear during Hashcat's atomic replacement.
    // Failure here leaves the previous known-good copy intact.
    let _ = capture();
}

pub(super) fn restore_available(
    path: &Path,
    expected: &EngineState,
    john: bool,
) -> Result<bool, RecoveryError> {
    let backup = path.with_extension("last-checkpoint");
    if path.is_file()
        && fs::metadata(path)?.len() > 0
        && validate_restore(path, expected, john).is_ok()
    {
        return Ok(true);
    }
    if backup.is_file() {
        validate_restore(&backup, expected, john)?;
        fs::copy(backup, path)?;
        return Ok(true);
    }
    if path.is_file() && fs::metadata(path)?.len() > 0 {
        validate_restore(path, expected, john)?;
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_snapshot_hash_matches_published_bytes_and_copy_can_be_cancelled() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("字典快照.txt");
        let contents = "中文候选\r\n".repeat(20000);
        let mut output = File::create(&path).unwrap();
        let hash = copy_dictionary_snapshot(
            &mut contents.as_bytes(),
            &mut output,
            &CancellationToken::default(),
        )
        .unwrap();
        drop(output);
        assert_eq!(hash, fingerprint_file_sha256(&path).unwrap());
        assert_eq!(fs::read(&path).unwrap(), contents.as_bytes());
        struct CancellingReader(CancellationToken);
        impl Read for CancellingReader {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                buffer[0] = b'x';
                self.0.cancel();
                Ok(1)
            }
        }
        let token = CancellationToken::default();
        let mut pending = tempfile::NamedTempFile::new_in(directory.path()).unwrap();
        let pending_path = pending.path().to_path_buf();
        assert!(matches!(
            copy_dictionary_snapshot(&mut CancellingReader(token.clone()), &mut pending, &token),
            Err(RecoveryError::Cancelled)
        ));
        drop(pending);
        assert!(!pending_path.exists());
        assert_eq!(fingerprint_file_sha256(&path).unwrap(), hash);
        assert!(matches!(
            super::super::archive::fingerprint_file_sha256_with_cancellation(&path, &token),
            Err(RecoveryError::Cancelled)
        ));
    }

    #[test]
    fn checkpoint_restore_rejects_changed_arguments_and_recovers_last_complete_copy() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("engine.restore");
        let expected = EngineState {
            executable_sha256: "test".into(),
            args: vec!["--status".into(), "dictionary.txt".into()],
            cwd: "C:/engine".into(),
            exhausted_limit: None,
        };
        let mut header = vec![0u8; 296];
        header[..4].copy_from_slice(&611u32.to_le_bytes());
        header[4..13].copy_from_slice(b"C:/engine");
        header[272..280].copy_from_slice(&100u64.to_le_bytes());
        header[280..284].copy_from_slice(&3u32.to_le_bytes());
        header.extend_from_slice(b"hashcat.exe\n--status\ndictionary.txt\n");
        fs::write(&path, &header).unwrap();
        validate_hashcat_restore(&path, &expected).unwrap();
        capture_restore(&path, &expected, false);
        fs::write(&path, b"interrupted write").unwrap();
        assert!(restore_available(&path, &expected, false).unwrap());
        assert_eq!(fs::read(&path).unwrap(), header);
        let mut changed = expected.clone();
        changed.args[1] = "another-dictionary.txt".into();
        assert!(restore_available(&path, &changed, false).is_err());
        let rec = directory.path().join("john.rec");
        let john = EngineState {
            args: vec!["--nolog".into(), "hash.txt".into()],
            ..expected
        };
        let counters = "0\n".repeat(13);
        fs::write(
            &rec,
            format!("REC4\n5\n--no-log\nhash.txt\n--format=7z\n--input-encoding=UTF-8\n{counters}"),
        )
        .unwrap();
        validate_john_restore(&rec, &john).unwrap();
        fs::write(
            &rec,
            format!("REC4\n4\n--no-log\nhash.txt\n--pot=elsewhere\n{counters}"),
        )
        .unwrap();
        assert!(validate_john_restore(&rec, &john).is_err());
    }
}

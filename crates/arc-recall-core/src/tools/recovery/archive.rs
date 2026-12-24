use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use lz4::Decoder as Lz4Decoder;
use sha2::{Digest, Sha256};

use super::super::runner::CancellationToken;
use super::{ArchiveAnalysis, ArchiveFormat, RecoveryError, ensure_not_cancelled};

mod rar_volumes;
mod zip_volumes;

pub(super) use zip_volumes::{
    SingleZipInspection, ZipCryptoEntrySample, extract_zipcrypto_samples, inspect_single_zip,
    stage_compact_zip,
};

pub(super) const SEVEN_ZIP_SIGNATURE: &[u8] = b"\x37\x7a\xbc\xaf\x27\x1c";
const RAR3_SIGNATURE: &[u8] = b"Rar!\x1a\x07\x00";
pub(super) const RAR5_SIGNATURE: &[u8] = b"Rar!\x1a\x07\x01\x00";
pub(super) const ZIP_SIGNATURES: [&[u8]; 3] = [b"PK\x03\x04", b"PK\x05\x06", b"PK\x07\x08"];
const LZ4_FRAME_SIGNATURE: &[u8] = b"\x04\x22\x4d\x18";
const SIGNATURE_SCAN_LIMIT: u64 = 4 * 1024 * 1024;
const HEADER_PROBE_LIMIT: usize = 512;
const DOS_HEADER_PROBE_LIMIT: usize = 64;
const PE_SECTION_HEADER_SIZE: u64 = 40;
const PE_MAX_SECTION_COUNT: u16 = 96;
const LZ4_COPY_BUFFER_SIZE: usize = 256 * 1024;
pub(super) const MAX_LZ4_DECODED_BYTES: u64 = 100 * 1024 * 1024 * 1024;
const MAX_LZ4_EXPANSION_RATIO: u64 = 10_000;
const FINGERPRINT_READ_BUFFER_SIZE: usize = 1024 * 1024;
const SEVEN_ZIP_START_HEADER_SIZE: usize = 32;
const CRC_READ_BUFFER_SIZE: usize = 64 * 1024;
const SPLIT_COPY_BUFFER_SIZE: usize = 1024 * 1024;
const MAX_GZIP_STANDALONE_COMPRESSED_BYTES: u64 = 4 * 1024 * 1024;
const MAX_GZIP_STANDALONE_DECODED_BYTES: u64 = 16 * 1024 * 1024;
const MAX_XZ_TRAILING_ZERO_PADDING: u64 = 4096;
const MAX_XZ_INDEX_BYTES: u64 = 4 * 1024 * 1024;
const MAX_XZ_INDEX_RECORDS: u64 = 100_000;
const MAX_XZ_STREAMS: usize = 64;
const MAX_TAR_TRAILING_ZERO_PADDING: u64 = 64 * 1024;
const MAX_TAR_STANDALONE_ENTRIES: usize = 100_000;
const MAX_STEM_GROUP_CACHE_ENTRIES: usize = 1024;

pub fn analyze_archive(path: impl AsRef<Path>) -> Result<ArchiveAnalysis, RecoveryError> {
    analyze_archive_cancellable(path, None)
}

pub fn analyze_archive_cancellable(
    path: impl AsRef<Path>,
    cancellation: Option<&CancellationToken>,
) -> Result<ArchiveAnalysis, RecoveryError> {
    if let Some(token) = cancellation {
        ensure_not_cancelled(token)?;
    }
    let path = path.as_ref();
    if !path.is_file() {
        return Err(RecoveryError::NotFound(path_for_display(path)));
    }
    let absolute = path.canonicalize()?;
    let (absolute, format, volume_paths) =
        if let Some(zip) = zip_volumes::resolve(&absolute, cancellation)? {
            (zip.primary, ArchiveFormat::Zip, zip.paths)
        } else if let Some(rar) = rar_volumes::resolve(&absolute, cancellation)? {
            (rar.primary, rar.format, rar.paths)
        } else {
            let format = detect_archive_format(&absolute)?;
            let volumes = resolve_archive_volumes(&absolute, format, cancellation)?;
            (absolute, format, volumes)
        };
    let file_size = volume_paths.iter().try_fold(0u64, |total, volume| {
        total
            .checked_add(volume.metadata()?.len())
            .ok_or_else(|| RecoveryError::Message("归档分卷总大小超出支持范围。".into()))
    })?;
    let file_name = absolute
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("archive")
        .to_owned();
    let output_name = absolute
        .file_stem()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("archive");
    let suggested_output_directory = absolute
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(output_name);

    Ok(ArchiveAnalysis {
        archive_path: path_for_display(&absolute),
        file_name,
        format,
        format_label: format.label().into(),
        file_size,
        volume_count: volume_paths.len() as u32,
        volume_paths,
        suggested_output_directory: path_for_display(&suggested_output_directory),
    })
}

pub(super) fn resolve_zip_archive_paths(
    path: &Path,
    cancellation: Option<&CancellationToken>,
) -> Result<Option<(PathBuf, Vec<PathBuf>)>, RecoveryError> {
    Ok(zip_volumes::resolve(path, cancellation)?.map(|zip| (zip.primary, zip.paths)))
}

pub(super) fn resolve_named_archive_paths(
    path: &Path,
    cancellation: Option<&CancellationToken>,
) -> Result<Option<(PathBuf, Vec<PathBuf>)>, RecoveryError> {
    if let Some(zip) = resolve_zip_archive_paths(path, cancellation)? {
        return Ok(Some(zip));
    }
    Ok(rar_volumes::resolve(path, cancellation)?.map(|rar| (rar.primary, rar.paths)))
}

pub fn fingerprint_file_sha256(path: impl AsRef<Path>) -> Result<String, RecoveryError> {
    fingerprint_file_sha256_inner(path.as_ref(), None)
}

pub(super) fn fingerprint_file_sha256_with_cancellation(
    path: &Path,
    cancellation: &CancellationToken,
) -> Result<String, RecoveryError> {
    super::ensure_not_cancelled(cancellation)?;
    fingerprint_file_sha256_inner(path, Some(cancellation))
}

fn fingerprint_file_sha256_inner(
    path: &Path,
    cancellation: Option<&CancellationToken>,
) -> Result<String, RecoveryError> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; FINGERPRINT_READ_BUFFER_SIZE];
    update_sha256_from_file(&mut hasher, path, &mut buffer, cancellation)?;
    Ok(hex::encode(hasher.finalize()))
}

pub fn fingerprint_archive_sha256(analysis: &ArchiveAnalysis) -> Result<String, RecoveryError> {
    fingerprint_archive_sha256_inner(analysis, None)
}

pub fn fingerprint_archive_sha256_with_cancellation(
    analysis: &ArchiveAnalysis,
    cancellation: &CancellationToken,
) -> Result<String, RecoveryError> {
    fingerprint_archive_sha256_inner(analysis, Some(cancellation))
}

fn fingerprint_archive_sha256_inner(
    analysis: &ArchiveAnalysis,
    cancellation: Option<&CancellationToken>,
) -> Result<String, RecoveryError> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; FINGERPRINT_READ_BUFFER_SIZE];
    for volume in &analysis.volume_paths {
        update_sha256_from_file(&mut hasher, volume, &mut buffer, cancellation)?;
    }
    Ok(hex::encode(hasher.finalize()))
}

fn update_sha256_from_file(
    hasher: &mut Sha256,
    path: &Path,
    buffer: &mut [u8],
    cancellation: Option<&CancellationToken>,
) -> Result<(), RecoveryError> {
    let file = fs::File::open(path)?;
    let mut reader = BufReader::with_capacity(FINGERPRINT_READ_BUFFER_SIZE, file);
    update_sha256_from_reader(hasher, &mut reader, buffer, cancellation)
}

fn update_sha256_from_reader(
    hasher: &mut Sha256,
    reader: &mut impl Read,
    buffer: &mut [u8],
    cancellation: Option<&CancellationToken>,
) -> Result<(), RecoveryError> {
    loop {
        if let Some(cancellation) = cancellation {
            ensure_not_cancelled(cancellation)?;
        }
        let count = reader.read(buffer)?;
        if count == 0 {
            return Ok(());
        }
        hasher.update(&buffer[..count]);
    }
}

pub(super) fn is_confirmed_standalone_archive(
    path: &Path,
    format: ArchiveFormat,
    cancellation: Option<&CancellationToken>,
) -> Result<bool, RecoveryError> {
    if let Some(token) = cancellation {
        ensure_not_cancelled(token)?;
    }
    if !path.is_file() || is_lz4_frame(path)? {
        return Ok(false);
    }
    if !is_confirmed_standalone_file(path, format, cancellation)? {
        return Ok(false);
    }
    Ok(!has_enclosing_split_sibling(path, cancellation)?)
}

fn is_confirmed_standalone_file(
    path: &Path,
    format: ArchiveFormat,
    cancellation: Option<&CancellationToken>,
) -> Result<bool, RecoveryError> {
    is_confirmed_standalone_file_with_sibling_hint(path, format, None, cancellation)
}

fn is_confirmed_standalone_file_with_sibling_hint(
    path: &Path,
    format: ArchiveFormat,
    has_other_sibling_hint: Option<bool>,
    cancellation: Option<&CancellationToken>,
) -> Result<bool, RecoveryError> {
    if let Some(token) = cancellation {
        ensure_not_cancelled(token)?;
    }
    if format != ArchiveFormat::Zip
        && (has_numeric_extension(path) || parse_z_part_number(path).is_some())
        && zip_volumes::has_zip_end_record(path)?
    {
        return Ok(false);
    }
    let non_first_part = is_non_first_split_extension(path);
    match format {
        ArchiveFormat::SevenZip => {
            is_complete_standalone_seven_zip_with_mode(path, true, non_first_part)
        }
        ArchiveFormat::Zip => zip_volumes::is_complete_single_zip(path, true),
        ArchiveFormat::Rar3 | ArchiveFormat::Rar5 => {
            rar_volumes::is_complete_standalone_rar(path, cancellation)
        }
        ArchiveFormat::Tar => is_complete_standalone_tar(path, non_first_part, cancellation),
        ArchiveFormat::Gzip => {
            let has_sibling = match has_other_sibling_hint {
                Some(value) => value,
                None => has_other_numbered_sibling(path, cancellation)?,
            };
            Ok(!has_sibling && is_complete_standalone_gzip(path, cancellation)?)
        }
        ArchiveFormat::Xz => {
            let has_sibling = match has_other_sibling_hint {
                Some(value) => value,
                None => has_other_numbered_sibling(path, cancellation)?,
            };
            Ok(!has_sibling && is_complete_standalone_xz(path, cancellation)?)
        }
    }
}

pub(super) fn is_non_first_split_extension(path: &Path) -> bool {
    parse_numeric_extension(path).is_some_and(|(_, index)| index > 1)
        || parse_z_part_number(path).is_some_and(|index| index > 1)
}

pub(super) fn has_numeric_extension(path: &Path) -> bool {
    parse_numeric_extension(path).is_some()
}

pub(super) fn is_exact_standalone_seven_zip(path: &Path) -> Result<bool, RecoveryError> {
    is_complete_standalone_seven_zip_with_mode(path, true, true)
}

fn is_complete_standalone_seven_zip_with_mode(
    path: &Path,
    allow_carrier: bool,
    exact_size: bool,
) -> Result<bool, RecoveryError> {
    let mut file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    if let Some(header) = read_seven_zip_start_header_at(&mut file, 0)? {
        // A valid outer 7z start header at offset 0 is conclusive: never fall
        // through to carrier scanning and mistake a nested uncompressed 7z inside
        // an incomplete split volume for a complete outer archive.
        let Some(declared_end) = (SEVEN_ZIP_START_HEADER_SIZE as u64)
            .checked_add(header.next_header_offset)
            .and_then(|pos| pos.checked_add(header.next_header_size))
        else {
            return Ok(false);
        };
        return Ok(if exact_size {
            declared_end == size
        } else {
            declared_end <= size
        });
    }
    if !allow_carrier {
        return Ok(false);
    }

    file.seek(SeekFrom::Start(0))?;
    let mut prefix = [0u8; HEADER_PROBE_LIMIT];
    let prefix_len = file.read(&mut prefix)?;
    let prefix = &prefix[..prefix_len];
    // Never scan past an outer ZIP signature and mistake an embedded stored 7z
    // inside a truncated ZIP split volume for a standalone carrier-prefixed 7z.
    // For strict exact-size checks (ZIP fallback and non-first numeric parts),
    // require a recognized carrier prefix so raw split continuation bytes
    // followed by a stored nested 7z cannot masquerade as a standalone archive.
    if prefix.starts_with(b"PK\x03\x04")
        || prefix.starts_with(b"PK\x05\x06")
        || prefix.starts_with(b"PK\x07\x08")
        || prefix.starts_with(b"PK\x30\x30")
        || (exact_size && !starts_with_known_carrier_magic(prefix))
    {
        return Ok(false);
    }
    let scan_start = if prefix.starts_with(b"MZ") {
        let Some(offset) = pe_overlay_offset(&mut file, size) else {
            return Ok(false);
        };
        offset
    } else {
        0
    };
    if scan_start >= size {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(scan_start))?;
    let scan_length = size.saturating_sub(scan_start).min(SIGNATURE_SCAN_LIMIT) as usize;
    let mut buffer = Vec::with_capacity(scan_length);
    (&mut file)
        .take(scan_length as u64)
        .read_to_end(&mut buffer)?;
    for (relative, window) in buffer.windows(SEVEN_ZIP_SIGNATURE.len()).enumerate() {
        if window == SEVEN_ZIP_SIGNATURE {
            let offset = scan_start.saturating_add(relative as u64);
            if let Some(header) = read_seven_zip_start_header_at(&mut file, offset)? {
                let Some(declared_end) = offset
                    .checked_add(SEVEN_ZIP_START_HEADER_SIZE as u64)
                    .and_then(|pos| pos.checked_add(header.next_header_offset))
                    .and_then(|pos| pos.checked_add(header.next_header_size))
                else {
                    return Ok(false);
                };
                return Ok(if exact_size {
                    declared_end == size
                } else {
                    declared_end <= size
                });
            }
        }
    }
    Ok(false)
}

fn read_xz_vli(bytes: &[u8], pos: &mut usize) -> Option<u64> {
    let mut value = 0;
    for i in 0..9 {
        let byte = *bytes.get(*pos)?;
        *pos += 1;
        if i > 0 && byte == 0 {
            return None;
        }
        value |= u64::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Some(value);
        }
    }
    None
}

fn is_complete_standalone_xz(
    path: &Path,
    cancellation: Option<&CancellationToken>,
) -> Result<bool, RecoveryError> {
    let mut file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    if size < 24 || size % 4 != 0 {
        return Ok(false);
    }
    let mut cursor = size;
    for _ in 0..MAX_XZ_STREAMS {
        if let Some(token) = cancellation {
            ensure_not_cancelled(token)?;
        }
        let tail_len = cursor.min(MAX_XZ_TRAILING_ZERO_PADDING + 12) as usize;
        let tail_start = cursor - tail_len as u64;
        file.seek(SeekFrom::Start(tail_start))?;
        let mut tail = vec![0u8; tail_len];
        file.read_exact(&mut tail)?;
        let mut end = tail.len();
        while end >= 4 && tail[end - 4..end] == [0, 0, 0, 0] {
            end -= 4;
        }
        if end < 12 || tail_start + (end as u64) < 24 {
            return Ok(false);
        }
        let footer = &tail[end - 12..end];
        if &footer[10..12] != b"YZ"
            || footer[8] != 0
            || footer[9] > 0x0f
            || crc32(&footer[4..10]) != u32::from_le_bytes(footer[0..4].try_into().unwrap())
        {
            return Ok(false);
        }
        let backward_size =
            (u64::from(u32::from_le_bytes(footer[4..8].try_into().unwrap())) + 1) * 4;
        let footer_pos = tail_start + (end - 12) as u64;
        if !(8..=MAX_XZ_INDEX_BYTES).contains(&backward_size) || footer_pos < 12 + backward_size {
            return Ok(false);
        }
        let index_pos = footer_pos - backward_size;
        file.seek(SeekFrom::Start(index_pos))?;
        let mut index = vec![0; backward_size as usize];
        file.read_exact(&mut index)?;
        let (body, checksum) = index.split_at(index.len() - 4);
        if body[0] != 0 || crc32(body) != u32::from_le_bytes(checksum.try_into().unwrap()) {
            return Ok(false);
        }
        let mut pos = 1;
        let Some(records) = read_xz_vli(body, &mut pos).filter(|&n| n <= MAX_XZ_INDEX_RECORDS)
        else {
            return Ok(false);
        };
        let mut total_blocks_bytes = 0u64;
        for record in 0..records {
            if record.is_multiple_of(4096)
                && let Some(token) = cancellation
            {
                ensure_not_cancelled(token)?;
            }
            let Some(unpadded_size) = read_xz_vli(body, &mut pos).filter(|&n| n >= 5) else {
                return Ok(false);
            };
            let Some(_uncompressed_size) = read_xz_vli(body, &mut pos) else {
                return Ok(false);
            };
            let Some(padded) = unpadded_size.checked_add(3).map(|n| n & !3) else {
                return Ok(false);
            };
            let Some(total) = total_blocks_bytes.checked_add(padded) else {
                return Ok(false);
            };
            total_blocks_bytes = total;
        }
        if body[pos..].len() >= 4 || body[pos..].iter().any(|&b| b != 0) {
            return Ok(false);
        }
        let Some(header_pos) = index_pos
            .checked_sub(total_blocks_bytes)
            .and_then(|p| p.checked_sub(12))
        else {
            return Ok(false);
        };
        file.seek(SeekFrom::Start(header_pos))?;
        let mut header = [0u8; 12];
        file.read_exact(&mut header)?;
        if !header.starts_with(b"\xfd7zXZ\0")
            || header[6..8] != footer[8..10]
            || crc32(&header[6..8]) != u32::from_le_bytes(header[8..12].try_into().unwrap())
        {
            return Ok(false);
        }
        cursor = header_pos;
        if cursor == 0 {
            return Ok(true);
        }
    }
    Ok(false)
}

fn parse_numeric_extension(path: &Path) -> Option<(usize, u64)> {
    let ext = path.extension()?.to_str()?;
    if ext.len() < 2 || !ext.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let index = ext.parse::<u64>().ok()?;
    (index >= 1).then_some((ext.len(), index))
}

fn decimal_digits(mut n: u64) -> usize {
    let mut digits = 1;
    while n >= 10 {
        n /= 10;
        digits += 1;
    }
    digits
}

fn numeric_extensions_compatible(
    width_a: usize,
    has_leading_zero_a: bool,
    width_b: usize,
    index_b: u64,
) -> bool {
    let has_leading_zero_b = width_b > decimal_digits(index_b);
    match (has_leading_zero_a, has_leading_zero_b) {
        (true, true) => width_a == width_b,
        (true, false) => width_b >= width_a,
        (false, true) => width_a >= width_b,
        (false, false) => true,
    }
}

pub(super) fn has_other_numbered_sibling(
    path: &Path,
    cancellation: Option<&CancellationToken>,
) -> Result<bool, RecoveryError> {
    let Some((width, self_index)) = parse_numeric_extension(path) else {
        return Ok(false);
    };
    let self_has_leading_zero = width > decimal_digits(self_index);
    let Some(stem) = path.file_stem().and_then(|value| value.to_str()) else {
        return Ok(false);
    };
    let Some(parent) = path.parent() else {
        return Ok(false);
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return Ok(true);
    };
    for (entry_idx, entry) in entries.enumerate() {
        if entry_idx.is_multiple_of(1024)
            && let Some(token) = cancellation
        {
            ensure_not_cancelled(token)?;
        }
        let Ok(entry) = entry else {
            return Ok(true);
        };
        let file_name = entry.file_name();
        let Some(candidate_stem) = Path::new(&file_name)
            .file_stem()
            .and_then(|value| value.to_str())
        else {
            continue;
        };
        let stem_matches = if cfg!(windows) {
            candidate_stem.eq_ignore_ascii_case(stem)
        } else {
            candidate_stem == stem
        };
        if !stem_matches || !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        if let Some((candidate_width, candidate_index)) =
            parse_numeric_extension(Path::new(&file_name))
            && candidate_index != self_index
            && numeric_extensions_compatible(
                width,
                self_has_leading_zero,
                candidate_width,
                candidate_index,
            )
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn parse_z_part_number(path: &Path) -> Option<u64> {
    let ext = path.extension()?.to_str()?;
    let digits = ext.strip_prefix(['z', 'Z'])?;
    if digits.len() < 2 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok().filter(|&n| n >= 1)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct StemGroupKey {
    parent: PathBuf,
    stem: String,
    case_insensitive_stem: bool,
    z_prefix: bool,
    numeric_filter: Option<(usize, bool)>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct StemGroupSummary {
    pub(super) min_incomplete_index: Option<u64>,
    pub(super) max_non_standalone_index: Option<u64>,
    pub(super) min_split_zip_tail_index: Option<u64>,
    pub(super) max_split_zip_tail_index: Option<u64>,
    pub(super) has_split_terminal_zip: bool,
    multi_lz_width_mask: u32,
    multi_no_lz_width_mask: u32,
}

impl StemGroupSummary {
    pub(super) fn has_other_compatible_numeric_sibling(
        &self,
        width: usize,
        index: u64,
    ) -> Option<bool> {
        if width >= 32 {
            return None;
        }
        let mask = if width > decimal_digits(index) {
            self.multi_lz_width_mask
        } else {
            self.multi_no_lz_width_mask
        };
        Some((mask & (1u32 << width)) != 0)
    }
}

#[derive(Default)]
struct ScopedCacheState {
    stem_summaries: HashMap<StemGroupKey, StemGroupSummary>,
    numbered_zip_errors: HashMap<(PathBuf, String, usize, bool), String>,
}

thread_local! {
    static SCOPED_STEM_GROUP_CACHE: RefCell<Option<ScopedCacheState>> =
        const { RefCell::new(None) };
}

/// Scopes an in-memory sibling-group summary cache to a single read-only scan or
/// analysis operation so batch checks avoid quadratic directory and file reads
/// while ensuring subsequent operations always observe fresh filesystem state.
/// Non-`Send` so the guard always drops on the thread that installed the cache.
pub struct ScopedStemGroupCache {
    active: bool,
    _not_send: PhantomData<*const ()>,
}

impl ScopedStemGroupCache {
    pub fn invalidate_parent(parent: &Path) {
        SCOPED_STEM_GROUP_CACHE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                state.stem_summaries.retain(|key, _| key.parent != parent);
                state
                    .numbered_zip_errors
                    .retain(|(dir, ..), _| dir != parent);
            }
        });
    }

    pub fn enter() -> Self {
        let active = SCOPED_STEM_GROUP_CACHE.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                *slot = Some(ScopedCacheState::default());
                true
            } else {
                false
            }
        });
        Self {
            active,
            _not_send: PhantomData,
        }
    }
}

impl Drop for ScopedStemGroupCache {
    fn drop(&mut self) {
        if self.active {
            SCOPED_STEM_GROUP_CACHE.with(|cell| {
                *cell.borrow_mut() = None;
            });
        }
    }
}

pub(super) fn cached_numbered_zip_error(
    parent: &Path,
    stem: &str,
    width: usize,
    has_lz: bool,
) -> Option<String> {
    let key = (
        parent.to_path_buf(),
        stem.to_ascii_lowercase(),
        width,
        has_lz,
    );
    SCOPED_STEM_GROUP_CACHE.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|state| state.numbered_zip_errors.get(&key).cloned())
    })
}

pub(super) fn cache_numbered_zip_error(
    parent: &Path,
    stem: &str,
    width: usize,
    has_lz: bool,
    message: String,
) {
    let key = (
        parent.to_path_buf(),
        stem.to_ascii_lowercase(),
        width,
        has_lz,
    );
    SCOPED_STEM_GROUP_CACHE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            if state.numbered_zip_errors.len() >= MAX_STEM_GROUP_CACHE_ENTRIES {
                state.numbered_zip_errors.clear();
            }
            state.numbered_zip_errors.insert(key, message);
        }
    });
}

pub(super) fn stem_group_summary(
    parent: &Path,
    stem: &str,
    z_prefix: bool,
    numeric_filter: Option<(usize, bool)>,
    case_insensitive_stem: bool,
    cancellation: Option<&CancellationToken>,
) -> Result<StemGroupSummary, RecoveryError> {
    if let Some(token) = cancellation {
        ensure_not_cancelled(token)?;
    }
    let key = StemGroupKey {
        parent: parent.to_path_buf(),
        case_insensitive_stem,
        stem: if case_insensitive_stem {
            stem.to_ascii_lowercase()
        } else {
            stem.to_owned()
        },
        z_prefix,
        numeric_filter,
    };
    if let Some(cached) = SCOPED_STEM_GROUP_CACHE.with(|cell| {
        cell.borrow()
            .as_ref()
            .and_then(|state| state.stem_summaries.get(&key).copied())
    }) {
        return Ok(cached);
    }

    let entries = fs::read_dir(parent)?;

    let mut numbered_members: Vec<(u64, Option<usize>, String, PathBuf)> = Vec::new();
    let mut terminal_zips: Vec<(String, PathBuf)> = Vec::new();
    let mut lz_counts = [0usize; 32];
    let mut no_lz_counts = [0usize; 32];
    for (entry_idx, entry) in entries.enumerate() {
        if entry_idx.is_multiple_of(1024)
            && let Some(token) = cancellation
        {
            ensure_not_cancelled(token)?;
        }
        let entry = entry?;
        let file_name = entry.file_name();
        let Some(candidate_stem) = Path::new(&file_name)
            .file_stem()
            .and_then(|value| value.to_str())
        else {
            continue;
        };
        let stem_matches = if case_insensitive_stem {
            candidate_stem.eq_ignore_ascii_case(stem)
        } else {
            candidate_stem == stem
        };
        if !stem_matches || !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let candidate = entry.path();
        let name_key = file_name.to_string_lossy().into_owned();
        if z_prefix {
            if let Some(candidate_index) = parse_z_part_number(&candidate) {
                numbered_members.push((candidate_index, None, name_key, candidate));
            } else if candidate
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("zip") || ext.eq_ignore_ascii_case("zipx")
                })
            {
                terminal_zips.push((name_key, candidate));
            }
        } else if let Some((candidate_width, candidate_index)) = parse_numeric_extension(&candidate)
            && numeric_filter.is_none_or(|(filter_width, filter_has_leading_zero)| {
                numeric_extensions_compatible(
                    filter_width,
                    filter_has_leading_zero,
                    candidate_width,
                    candidate_index,
                )
            })
        {
            if candidate_width < lz_counts.len() {
                if candidate_width > decimal_digits(candidate_index) {
                    lz_counts[candidate_width] += 1;
                } else {
                    no_lz_counts[candidate_width] += 1;
                }
            }
            numbered_members.push((candidate_index, Some(candidate_width), name_key, candidate));
        }
    }

    numbered_members.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.2.cmp(&b.2)));
    terminal_zips.sort_by(|a, b| a.0.cmp(&b.0));

    if numbered_members.len() <= 1 && terminal_zips.is_empty() {
        let empty = StemGroupSummary {
            min_incomplete_index: None,
            max_non_standalone_index: None,
            min_split_zip_tail_index: None,
            max_split_zip_tail_index: None,
            has_split_terminal_zip: false,
            multi_lz_width_mask: 0,
            multi_no_lz_width_mask: 0,
        };
        SCOPED_STEM_GROUP_CACHE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                if state.stem_summaries.len() >= MAX_STEM_GROUP_CACHE_ENTRIES {
                    state.stem_summaries.clear();
                }
                state.stem_summaries.insert(key, empty);
            }
        });
        return Ok(empty);
    }

    let total_no_lz: usize = no_lz_counts.iter().sum();
    let mut multi_lz_width_mask = 0u32;
    let mut multi_no_lz_width_mask = 0u32;
    for width in 0..lz_counts.len() {
        let compat_lz = lz_counts[width] + no_lz_counts[width..].iter().sum::<usize>();
        if compat_lz > 1 {
            multi_lz_width_mask |= 1u32 << width;
        }
        let compat_no_lz = lz_counts[..=width].iter().sum::<usize>() + total_no_lz;
        if compat_no_lz > 1 {
            multi_no_lz_width_mask |= 1u32 << width;
        }
    }

    let mut min_incomplete_index = None;
    let mut max_non_standalone_index = None;
    for (index, width_opt, _, candidate) in &numbered_members {
        if let Some(token) = cancellation {
            ensure_not_cancelled(token)?;
        }
        let has_other_hint = if z_prefix {
            Some(false)
        } else if numeric_filter.is_some() {
            Some(numbered_members.len() > 1)
        } else {
            width_opt.filter(|&width| width < 32).map(|width| {
                let mask = if width > decimal_digits(*index) {
                    multi_lz_width_mask
                } else {
                    multi_no_lz_width_mask
                };
                (mask & (1u32 << width)) != 0
            })
        };
        match probe_sibling_header(candidate) {
            SiblingHeaderProbe::Format(candidate_format) => {
                if !is_confirmed_standalone_file_with_sibling_hint(
                    candidate,
                    candidate_format,
                    has_other_hint,
                    cancellation,
                )? {
                    min_incomplete_index.get_or_insert(*index);
                    max_non_standalone_index = Some(*index);
                }
            }
            SiblingHeaderProbe::ZipContinuation => {
                min_incomplete_index.get_or_insert(*index);
                max_non_standalone_index = Some(*index);
            }
            SiblingHeaderProbe::Unknown { maybe_carrier } => {
                let is_standalone_carrier = zip_volumes::is_complete_single_zip(candidate, true)?
                    || (maybe_carrier && is_exact_standalone_seven_zip(candidate)?);
                if !is_standalone_carrier {
                    min_incomplete_index.get_or_insert(*index);
                    max_non_standalone_index = Some(*index);
                }
            }
        }
    }

    let numbered_paths: Vec<(u64, PathBuf)> = numbered_members
        .iter()
        .map(|(index, _, _, path)| (*index, path.clone()))
        .collect();
    let (min_split_zip_tail_index, max_split_zip_tail_index) =
        zip_volumes::split_zip_tail_index_bounds(&numbered_paths, !z_prefix, cancellation)?;

    let mut has_split_terminal_zip = false;
    if z_prefix {
        for (_, candidate) in &terminal_zips {
            if let Some(token) = cancellation {
                ensure_not_cancelled(token)?;
            }
            if zip_volumes::has_zip_end_record(candidate)?
                && !zip_volumes::is_complete_single_zip(candidate, true)?
            {
                has_split_terminal_zip = true;
                break;
            }
        }
    }

    let summary = StemGroupSummary {
        min_incomplete_index,
        max_non_standalone_index,
        min_split_zip_tail_index,
        max_split_zip_tail_index,
        has_split_terminal_zip,
        multi_lz_width_mask,
        multi_no_lz_width_mask,
    };
    SCOPED_STEM_GROUP_CACHE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            if state.stem_summaries.len() >= MAX_STEM_GROUP_CACHE_ENTRIES {
                state.stem_summaries.clear();
            }
            state.stem_summaries.insert(key, summary);
        }
    });
    Ok(summary)
}

enum SiblingHeaderProbe {
    Format(ArchiveFormat),
    ZipContinuation,
    Unknown { maybe_carrier: bool },
}

fn starts_with_known_carrier_magic(prefix: &[u8]) -> bool {
    looks_like_embedded_archive_carrier(prefix)
        || prefix.starts_with(b"MZ")
        || prefix.starts_with(b"RIFF")
        || prefix.starts_with(b"OggS")
        || prefix.starts_with(b"fLaC")
        || (prefix.len() >= 8 && &prefix[4..8] == b"ftyp")
}

fn probe_sibling_header(path: &Path) -> SiblingHeaderProbe {
    let Ok(mut file) = fs::File::open(path) else {
        return SiblingHeaderProbe::Unknown {
            maybe_carrier: false,
        };
    };
    let mut prefix = [0u8; HEADER_PROBE_LIMIT];
    let Ok(length) = file.read(&mut prefix) else {
        return SiblingHeaderProbe::Unknown {
            maybe_carrier: false,
        };
    };
    let prefix = &prefix[..length];
    if let Some(format) = detect_header_format(prefix) {
        return SiblingHeaderProbe::Format(format);
    }
    if prefix.starts_with(b"PK\x01\x02")
        || prefix.starts_with(b"PK\x06\x06")
        || prefix.starts_with(b"PK\x06\x07")
    {
        return SiblingHeaderProbe::ZipContinuation;
    }
    if prefix.starts_with(b"MZ")
        && let Ok(format) = detect_archive_format(path)
    {
        return SiblingHeaderProbe::Format(format);
    }
    SiblingHeaderProbe::Unknown {
        maybe_carrier: starts_with_known_carrier_magic(prefix),
    }
}

pub(super) fn has_enclosing_split_sibling(
    path: &Path,
    cancellation: Option<&CancellationToken>,
) -> Result<bool, RecoveryError> {
    let (z_prefix, numeric_filter, self_index) =
        if let Some((width, index)) = parse_numeric_extension(path) {
            (false, Some((width, width > decimal_digits(index))), index)
        } else if let Some(index) = parse_z_part_number(path) {
            (true, None, index)
        } else {
            return Ok(false);
        };
    let Some(stem) = path.file_stem().and_then(|value| value.to_str()) else {
        return Ok(false);
    };
    let Some(parent) = path.parent() else {
        return Ok(false);
    };
    let summary = stem_group_summary(
        parent,
        stem,
        z_prefix,
        numeric_filter,
        z_prefix || cfg!(windows),
        cancellation,
    )?;
    Ok(summary
        .min_incomplete_index
        .is_some_and(|min| min < self_index)
        || summary
            .max_non_standalone_index
            .is_some_and(|max| max > self_index)
        || summary
            .max_split_zip_tail_index
            .is_some_and(|max| max > self_index)
        || (z_prefix && summary.has_split_terminal_zip))
}

fn is_complete_standalone_tar(
    path: &Path,
    require_zero_tail: bool,
    cancellation: Option<&CancellationToken>,
) -> Result<bool, RecoveryError> {
    let mut file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    if size < 1536 {
        return Ok(false);
    }
    let mut offset = 0u64;
    let mut entries = 0usize;
    let mut block = [0u8; 512];
    while offset < size && entries < MAX_TAR_STANDALONE_ENTRIES {
        if entries.is_multiple_of(256)
            && let Some(token) = cancellation
        {
            ensure_not_cancelled(token)?;
        }
        if size - offset < 512 {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut block)?;
        if block.iter().all(|&b| b == 0) {
            if entries == 0 || size - offset < 1024 {
                return Ok(false);
            }
            let mut second_zero = [0u8; 512];
            file.read_exact(&mut second_zero)?;
            if !second_zero.iter().all(|&b| b == 0) {
                return Ok(false);
            }
            if !require_zero_tail {
                return Ok(true);
            }
            let remaining = size - offset - 1024;
            if remaining > MAX_TAR_TRAILING_ZERO_PADDING {
                return Ok(false);
            }
            let mut tail = vec![0u8; remaining as usize];
            file.read_exact(&mut tail)?;
            return Ok(tail.iter().all(|&b| b == 0));
        }
        if !valid_tar_header(&block) {
            return Ok(false);
        }
        let Some(entry_size) = parse_tar_size(&block[124..136]) else {
            return Ok(false);
        };
        let Some(padded) = entry_size.checked_add(511).map(|n| n & !511) else {
            return Ok(false);
        };
        let Some(next) = offset.checked_add(512).and_then(|n| n.checked_add(padded)) else {
            return Ok(false);
        };
        if next > size {
            return Ok(false);
        }
        offset = next;
        entries += 1;
    }
    Ok(false)
}

fn parse_tar_size(field: &[u8]) -> Option<u64> {
    if field.len() != 12 {
        return None;
    }
    if field[0] & 0x80 != 0 {
        if field[0] != 0x80 || field[1..4].iter().any(|&b| b != 0) {
            return None;
        }
        return Some(u64::from_be_bytes(field[4..12].try_into().ok()?));
    }
    let text = std::str::from_utf8(field).ok()?.trim_matches([' ', '\0']);
    if text.is_empty() {
        Some(0)
    } else {
        u64::from_str_radix(text, 8).ok()
    }
}

fn is_complete_standalone_gzip(
    path: &Path,
    cancellation: Option<&CancellationToken>,
) -> Result<bool, RecoveryError> {
    let file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    if !(18..=MAX_GZIP_STANDALONE_COMPRESSED_BYTES).contains(&size) {
        return Ok(false);
    }
    let mut decoder = flate2::read::MultiGzDecoder::new(BufReader::new(file));
    let mut buffer = [0u8; 32 * 1024];
    let mut decoded = 0u64;
    loop {
        if let Some(token) = cancellation {
            ensure_not_cancelled(token)?;
        }
        match decoder.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => {
                decoded = decoded.saturating_add(count as u64);
                if decoded > MAX_GZIP_STANDALONE_DECODED_BYTES {
                    return Ok(false);
                }
            }
            Err(_) => return Ok(false),
        }
    }
    let mut inner = decoder.into_inner();
    let mut trailing = [0u8; 1];
    Ok(matches!(inner.read(&mut trailing), Ok(0)))
}

fn resolve_archive_volumes(
    archive_path: &Path,
    format: ArchiveFormat,
    cancellation: Option<&CancellationToken>,
) -> Result<Vec<PathBuf>, RecoveryError> {
    if format != ArchiveFormat::SevenZip {
        return Ok(vec![archive_path.to_path_buf()]);
    }

    let Some(header) = read_seven_zip_start_header(archive_path)? else {
        return Ok(vec![archive_path.to_path_buf()]);
    };
    let first_size = archive_path.metadata()?.len();
    let declared_end = (SEVEN_ZIP_START_HEADER_SIZE as u64)
        .checked_add(header.next_header_offset)
        .and_then(|offset| offset.checked_add(header.next_header_size))
        .ok_or_else(|| RecoveryError::Message("7z 起始头声明的归档大小无效。".into()))?;
    if declared_end <= first_size {
        return Ok(vec![archive_path.to_path_buf()]);
    }

    let volumes = resolve_split_volumes_by_content(
        archive_path,
        first_size,
        declared_end,
        &header,
        cancellation,
    )?;
    validate_seven_zip_next_header_crc(&volumes, &header, cancellation)?;
    Ok(volumes)
}

fn resolve_split_volumes_by_content(
    first_volume: &Path,
    first_size: u64,
    declared_end: u64,
    header: &SevenZipStartHeader,
    cancellation: Option<&CancellationToken>,
) -> Result<Vec<PathBuf>, RecoveryError> {
    // Once sibling filenames establish a numbered set, do not hide gaps or
    // duplicate numbers by falling back to content-based guesses.
    if let Some(volumes) =
        resolve_numbered_split_volumes(first_volume, first_size, declared_end, cancellation)?
    {
        return Ok(volumes);
    }
    let missing_size = declared_end - first_size;
    let exact_tail_candidates =
        find_tail_candidates(first_volume, missing_size, header, cancellation)?;
    match exact_tail_candidates.len() {
        1 => {
            return Ok(vec![
                first_volume.to_path_buf(),
                exact_tail_candidates.into_iter().next().unwrap(),
            ]);
        }
        count if count > 1 => {
            return Err(RecoveryError::Message(format!(
                "检测到 {count} 个长度和末端头 CRC 都匹配的匿名尾卷，无法安全确定分卷组合。"
            )));
        }
        _ => {}
    }

    let full_part_count = missing_size / first_size;
    let remainder = missing_size % first_size;
    let additional_count = full_part_count.saturating_add(u64::from(remainder > 0));
    let last_size = if remainder == 0 {
        first_size
    } else {
        remainder
    };
    let middle_count = additional_count.saturating_sub(1);
    let middle_count = usize::try_from(middle_count)
        .map_err(|_| RecoveryError::Message("7z 分卷数量超出支持范围。".into()))?;

    if header.next_header_size == 0 || header.next_header_size > last_size {
        return Err(RecoveryError::Message(
            "匿名 7z 分卷的末端头跨越了多个文件，无法仅凭内容安全确定顺序；请保留或补充分卷序号。"
                .into(),
        ));
    }

    let mut last_candidates = find_tail_candidates(first_volume, last_size, header, cancellation)?;
    let parent = first_volume.parent().unwrap_or_else(|| Path::new("."));
    let mut middle_candidates = Vec::new();
    for (entry_idx, entry) in fs::read_dir(parent)?.enumerate() {
        if entry_idx.is_multiple_of(1024)
            && let Some(token) = cancellation
        {
            ensure_not_cancelled(token)?;
        }
        let entry = entry?;
        let candidate = entry.path();
        if candidate == first_volume || !entry.file_type()?.is_file() {
            continue;
        }
        let size = entry.metadata()?.len();
        if size == first_size {
            middle_candidates.push(candidate.canonicalize()?);
        }
    }

    if last_candidates.len() != 1 {
        return Err(RecoveryError::Message(match last_candidates.len() {
            0 => format!(
                "检测到 7z 数据尚缺少 {missing_size} 字节，但未找到通过末端头 CRC 校验的匿名尾卷。"
            ),
            count => {
                format!("检测到 {count} 个通过末端头 CRC 校验的匿名尾卷，无法安全确定分卷组合。")
            }
        }));
    }
    let last = last_candidates.remove(0);
    middle_candidates.retain(|candidate| candidate != &last);

    if middle_candidates.len() == middle_count && middle_count <= 1 {
        let mut volumes = Vec::with_capacity(additional_count as usize + 1);
        volumes.push(first_volume.to_path_buf());
        volumes.extend(middle_candidates);
        volumes.push(last);
        return Ok(volumes);
    }

    Err(RecoveryError::Message(format!(
        "已按内容识别出 7z 首卷和尾卷，但仍有 {middle_count} 个等长匿名中间卷；7z 中间数据块没有独立序号，无法安全判断它们的先后顺序。"
    )))
}

fn find_tail_candidates(
    first_volume: &Path,
    expected_size: u64,
    header: &SevenZipStartHeader,
    cancellation: Option<&CancellationToken>,
) -> Result<Vec<PathBuf>, RecoveryError> {
    if header.next_header_size == 0 || header.next_header_size > expected_size {
        return Ok(Vec::new());
    }
    let parent = first_volume.parent().unwrap_or_else(|| Path::new("."));
    let mut candidates = Vec::new();
    for (entry_idx, entry) in fs::read_dir(parent)?.enumerate() {
        if entry_idx.is_multiple_of(1024)
            && let Some(token) = cancellation
        {
            ensure_not_cancelled(token)?;
        }
        let entry = entry?;
        let candidate = entry.path();
        if candidate == first_volume
            || !entry.file_type()?.is_file()
            || entry.metadata()?.len() != expected_size
        {
            continue;
        }
        let next_header_offset = expected_size - header.next_header_size;
        let crc = !update_crc32_from_range(
            u32::MAX,
            &candidate,
            next_header_offset,
            header.next_header_size,
            cancellation,
        )?;
        if crc == header.next_header_crc {
            candidates.push(candidate.canonicalize()?);
        }
    }
    Ok(candidates)
}

fn resolve_numbered_split_volumes(
    first_volume: &Path,
    first_size: u64,
    declared_end: u64,
    cancellation: Option<&CancellationToken>,
) -> Result<Option<Vec<PathBuf>>, RecoveryError> {
    let Some(numbered_first) = numbered_first_volume_path(first_volume) else {
        return Ok(None);
    };
    let extension = numbered_first.extension().unwrap().to_str().unwrap();
    let width = extension.len();
    let candidates = numbered_volume_candidates(&numbered_first, width, cancellation)?;
    if candidates.is_empty() {
        return Ok(None);
    }
    let mut volumes = vec![first_volume.to_path_buf()];
    let mut total_size = first_size;
    let mut index = 2u64;
    while total_size < declared_end {
        if let Some(token) = cancellation {
            ensure_not_cancelled(token)?;
        }
        let next_extension = format!("{index:0width$}");
        if next_extension.len() > width {
            return Err(RecoveryError::Message(format!(
                "标准 7z 分卷数量超过 .{extension} 编号可表示的范围。"
            )));
        }
        let expected = numbered_first.with_extension(&next_extension);
        let Some(matches) = candidates.get(&index) else {
            return Err(RecoveryError::Message(format!(
                "标准 7z 分卷不完整：缺少 {}。",
                path_for_display(&expected)
            )));
        };
        if matches.len() != 1 {
            return Err(RecoveryError::Message(format!(
                "7z 分卷编号 .{next_extension} 对应多个文件，无法安全选择：{}。",
                matches
                    .iter()
                    .map(|path| path_for_display(path))
                    .collect::<Vec<_>>()
                    .join("、")
            )));
        }
        let next_volume = &matches[0];
        let next_size = next_volume.metadata()?.len();
        total_size = total_size
            .checked_add(next_size)
            .ok_or_else(|| RecoveryError::Message("7z 分卷总大小超出支持范围。".into()))?;
        if total_size > declared_end {
            return Err(RecoveryError::Message(format!(
                "标准 7z 分卷 {} 超出了起始头声明的归档总大小。",
                path_for_display(next_volume)
            )));
        }
        volumes.push(next_volume.canonicalize()?);
        index = index.saturating_add(1);
    }
    Ok(Some(volumes))
}

fn numbered_volume_candidates(
    numbered_first: &Path,
    width: usize,
    cancellation: Option<&CancellationToken>,
) -> Result<BTreeMap<u64, Vec<PathBuf>>, RecoveryError> {
    let mut candidates: BTreeMap<u64, Vec<PathBuf>> = BTreeMap::new();
    let Some(name) = numbered_first.file_name().and_then(|name| name.to_str()) else {
        return Ok(candidates);
    };
    let prefix = &name[..name.len() - width];
    for (entry_idx, entry) in
        fs::read_dir(numbered_first.parent().unwrap_or_else(|| Path::new(".")))?.enumerate()
    {
        if entry_idx.is_multiple_of(1024)
            && let Some(token) = cancellation
        {
            ensure_not_cancelled(token)?;
        }
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let Some(candidate_prefix) = name.get(..prefix.len()) else {
            continue;
        };
        let prefix_matches = if cfg!(windows) {
            candidate_prefix.eq_ignore_ascii_case(prefix)
        } else {
            candidate_prefix == prefix
        };
        if !prefix_matches {
            continue;
        }
        let remainder = &name[prefix.len()..];
        let digit_count = remainder.bytes().take_while(u8::is_ascii_digit).count();
        // Read the complete digit run: .0020 must never match .002.
        if digit_count != width {
            continue;
        }
        if let Ok(index) = remainder[..digit_count].parse::<u64>()
            && index > 1
        {
            candidates.entry(index).or_default().push(entry.path());
        }
    }
    Ok(candidates)
}

// This is only a lookup template: keep the actual first path for reading and
// engine staging, and never rename the user's archive.
fn numbered_first_volume_path(first_volume: &Path) -> Option<PathBuf> {
    let is_first_number = |number: &str| {
        number.len() >= 2
            && number.bytes().all(|byte| byte.is_ascii_digit())
            && number.parse::<u64>().ok() == Some(1)
    };
    if first_volume
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(is_first_number)
    {
        return Some(first_volume.to_path_buf());
    }
    let name = first_volume.file_name()?.to_str()?;
    // Restrict suffix recovery to explicit .7z.<number> names so arbitrary
    // digits elsewhere in a disguised filename are not treated as volume IDs.
    let number_start = name.to_ascii_lowercase().rfind(".7z.")? + 4;
    let width = name[number_start..]
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    let number_end = number_start + width;
    if !is_first_number(&name[number_start..number_end]) {
        return None;
    }
    Some(first_volume.with_file_name(&name[..number_end]))
}

#[derive(Debug, Clone, Copy)]
struct SevenZipStartHeader {
    next_header_offset: u64,
    next_header_size: u64,
    next_header_crc: u32,
}

fn read_seven_zip_start_header(
    archive_path: &Path,
) -> Result<Option<SevenZipStartHeader>, RecoveryError> {
    let mut file = fs::File::open(archive_path)?;
    read_seven_zip_start_header_at(&mut file, 0)
}

fn read_seven_zip_start_header_at(
    file: &mut fs::File,
    offset: u64,
) -> Result<Option<SevenZipStartHeader>, RecoveryError> {
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = [0u8; SEVEN_ZIP_START_HEADER_SIZE];
    match file.read_exact(&mut bytes) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    if !bytes.starts_with(SEVEN_ZIP_SIGNATURE) {
        return Ok(None);
    }
    let stored_start_crc = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    if crc32(&bytes[12..32]) != stored_start_crc {
        return Ok(None);
    }
    Ok(Some(SevenZipStartHeader {
        next_header_offset: u64::from_le_bytes(bytes[12..20].try_into().unwrap()),
        next_header_size: u64::from_le_bytes(bytes[20..28].try_into().unwrap()),
        next_header_crc: u32::from_le_bytes(bytes[28..32].try_into().unwrap()),
    }))
}

fn validate_seven_zip_next_header_crc(
    volumes: &[PathBuf],
    header: &SevenZipStartHeader,
    cancellation: Option<&CancellationToken>,
) -> Result<(), RecoveryError> {
    if seven_zip_next_header_crc(volumes, header, cancellation)? != header.next_header_crc {
        return Err(RecoveryError::Message(
            "7z 分卷末端头 CRC 校验失败，分卷顺序错误或内容已损坏。".into(),
        ));
    }
    Ok(())
}

fn seven_zip_next_header_crc(
    volumes: &[PathBuf],
    header: &SevenZipStartHeader,
    cancellation: Option<&CancellationToken>,
) -> Result<u32, RecoveryError> {
    let mut cursor = (SEVEN_ZIP_START_HEADER_SIZE as u64)
        .checked_add(header.next_header_offset)
        .ok_or_else(|| RecoveryError::Message("7z 下一头偏移无效。".into()))?;
    let mut remaining = header.next_header_size;
    let mut crc = u32::MAX;
    let mut volume_start = 0u64;
    for volume in volumes {
        if let Some(token) = cancellation {
            ensure_not_cancelled(token)?;
        }
        let volume_size = volume.metadata()?.len();
        let volume_end = volume_start
            .checked_add(volume_size)
            .ok_or_else(|| RecoveryError::Message("7z 分卷偏移超出支持范围。".into()))?;
        if remaining == 0 {
            break;
        }
        if cursor < volume_end {
            if cursor < volume_start {
                return Err(RecoveryError::Message("7z 分卷之间存在数据缺口。".into()));
            }
            let offset = cursor - volume_start;
            let length = remaining.min(volume_end - cursor);
            crc = update_crc32_from_range(crc, volume, offset, length, cancellation)?;
            cursor += length;
            remaining -= length;
        }
        volume_start = volume_end;
    }
    if remaining != 0 {
        return Err(RecoveryError::Message(
            "7z 分卷不足以读取完整的末端头。".into(),
        ));
    }
    Ok(!crc)
}

fn update_crc32_from_range(
    mut crc: u32,
    path: &Path,
    offset: u64,
    mut remaining: u64,
    cancellation: Option<&CancellationToken>,
) -> Result<u32, RecoveryError> {
    let mut file = fs::File::open(path)?;
    file.seek(SeekFrom::Start(offset))?;
    let mut buffer = [0u8; CRC_READ_BUFFER_SIZE];
    while remaining > 0 {
        if let Some(token) = cancellation {
            ensure_not_cancelled(token)?;
        }
        let wanted = remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..wanted])?;
        crc = update_crc32(crc, &buffer[..wanted]);
        remaining -= wanted as u64;
    }
    Ok(crc)
}

fn crc32(bytes: &[u8]) -> u32 {
    !update_crc32(u32::MAX, bytes)
}

fn update_crc32(mut crc: u32, bytes: &[u8]) -> u32 {
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = 0u32.wrapping_sub(crc & 1);
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    crc
}

pub(crate) struct SplitArchiveMaterialization {
    primary_path: PathBuf,
    volume_paths: Vec<PathBuf>,
    directory: PathBuf,
}

impl SplitArchiveMaterialization {
    pub(crate) fn primary_path(&self) -> &Path {
        &self.primary_path
    }

    pub(super) fn volume_paths(&self) -> &[PathBuf] {
        &self.volume_paths
    }
}

impl Drop for SplitArchiveMaterialization {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

pub(crate) fn materialize_split_archive(
    analysis: &ArchiveAnalysis,
    work_directory: &Path,
    cancellation: &CancellationToken,
    disk_budget: &super::TaskDiskBudget,
) -> Result<Option<SplitArchiveMaterialization>, RecoveryError> {
    if analysis.volume_paths.len() <= 1 || is_standard_numbered_volume_sequence(analysis) {
        return Ok(None);
    }
    ensure_not_cancelled(cancellation)?;
    let directory = work_directory.join("split-volumes");
    fs::create_dir(&directory)?;
    let volume_paths = analysis
        .volume_paths
        .iter()
        .enumerate()
        .map(|(index, _)| directory.join(split_volume_name(analysis, index)))
        .collect::<Vec<_>>();
    let materialization = SplitArchiveMaterialization {
        primary_path: if is_spanned_zip(analysis) {
            volume_paths.last().unwrap().clone()
        } else {
            volume_paths[0].clone()
        },
        volume_paths,
        directory,
    };

    for (source, destination) in analysis
        .volume_paths
        .iter()
        .zip(&materialization.volume_paths)
    {
        ensure_not_cancelled(cancellation)?;
        materialize_volume(source, destination, cancellation, disk_budget)?;
    }
    Ok(Some(materialization))
}

fn is_spanned_zip(analysis: &ArchiveAnalysis) -> bool {
    analysis.format == ArchiveFormat::Zip
        && analysis
            .volume_paths
            .last()
            .and_then(|p| p.extension())
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("zip") || s.eq_ignore_ascii_case("zipx"))
}

pub(super) fn split_volume_name(analysis: &ArchiveAnalysis, index: usize) -> String {
    if matches!(analysis.format, ArchiveFormat::Rar3 | ArchiveFormat::Rar5) {
        let old_naming = analysis
            .volume_paths
            .get(1)
            .and_then(|p| p.extension())
            .is_some_and(|s| s.eq_ignore_ascii_case("r00"));
        if old_naming {
            if index == 0 {
                "archive.rar".into()
            } else {
                format!(
                    "archive.{}{:02}",
                    char::from(b'r' + ((index - 1) / 100) as u8),
                    (index - 1) % 100
                )
            }
        } else {
            format!("archive.part{:04}.rar", index + 1)
        }
    } else if is_spanned_zip(analysis) {
        if index + 1 == analysis.volume_paths.len() {
            "archive.zip".into()
        } else {
            format!("archive.z{:02}", index + 1)
        }
    } else {
        format!("archive.{}.{:03}", analysis.format.extension(), index + 1)
    }
}

fn is_standard_numbered_volume_sequence(analysis: &ArchiveAnalysis) -> bool {
    let volumes = &analysis.volume_paths;
    let Some(first) = volumes.first() else {
        return false;
    };
    let Some(extension) = first.extension().and_then(|value| value.to_str()) else {
        return false;
    };
    if extension.len() < 2
        || !extension.bytes().all(|byte| byte.is_ascii_digit())
        || extension.parse::<u64>().ok() != Some(1)
    {
        return false;
    }
    // 7-Zip relies on the inner stem extension (e.g. `.7z` in `archive.7z.001`)
    // when probing encrypted headers inside a `Split` container. A numbered split
    // missing that format stem (e.g. `archive.01` + `archive.02`) must be staged
    // with the format stem so 7-Zip does not fall back to exposing raw `Split`.
    let inner = first.with_extension("");
    let inner_ext = inner.extension().and_then(|value| value.to_str());
    let has_format_stem = match analysis.format {
        ArchiveFormat::Zip => inner_ext
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip") || ext.eq_ignore_ascii_case("zipx")),
        other => inner_ext.is_some_and(|ext| ext.eq_ignore_ascii_case(other.extension())),
    };
    if !has_format_stem {
        return false;
    }
    let width = extension.len();
    volumes.iter().enumerate().all(|(index, volume)| {
        let expected_extension = format!("{:0width$}", index + 1);
        volume == &first.with_extension(expected_extension)
    })
}

fn materialize_volume(
    source: &Path,
    destination: &Path,
    cancellation: &CancellationToken,
    disk_budget: &super::TaskDiskBudget,
) -> Result<(), RecoveryError> {
    materialize_volume_with_budget(
        source,
        destination,
        cancellation,
        Some(disk_budget),
        |source, destination| fs::hard_link(source, destination),
    )
}

#[cfg(test)]
pub(super) fn materialize_volume_with(
    source: &Path,
    destination: &Path,
    cancellation: &CancellationToken,
    create_hard_link: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), RecoveryError> {
    materialize_volume_with_budget(source, destination, cancellation, None, create_hard_link)
}

fn materialize_volume_with_budget(
    source: &Path,
    destination: &Path,
    cancellation: &CancellationToken,
    disk_budget: Option<&super::TaskDiskBudget>,
    create_hard_link: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), RecoveryError> {
    ensure_not_cancelled(cancellation)?;
    if create_hard_link(source, destination).is_ok() {
        return Ok(());
    }

    let mut input = BufReader::with_capacity(SPLIT_COPY_BUFFER_SIZE, fs::File::open(source)?);
    let output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    let mut output = BufWriter::with_capacity(SPLIT_COPY_BUFFER_SIZE, output);
    let mut buffer = vec![0u8; SPLIT_COPY_BUFFER_SIZE];
    let result = (|| {
        loop {
            ensure_not_cancelled(cancellation)?;
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            if let Some(budget) = disk_budget {
                budget.consume(count as u64, 0)?;
            }
            super::disk_budget::check_free_space(destination, count as u64)?;
            output.write_all(&buffer[..count])?;
        }
        output.flush()?;
        Ok::<_, RecoveryError>(())
    })();
    if result.is_err() {
        drop(output);
        let _ = fs::remove_file(destination);
    }
    result
}

pub fn detect_archive_format(path: &Path) -> Result<ArchiveFormat, RecoveryError> {
    detect_format(path, false)
}

pub(super) fn detect_nested_archive_format(path: &Path) -> Result<ArchiveFormat, RecoveryError> {
    detect_format(path, true)
}

fn detect_format(path: &Path, nested: bool) -> Result<ArchiveFormat, RecoveryError> {
    if !path.is_file() {
        return Err(RecoveryError::NotFound(path_for_display(path)));
    }
    let mut file = fs::File::open(path)?;
    let metadata = file.metadata()?;
    let mut prefix = [0u8; HEADER_PROBE_LIMIT];
    let prefix_length = file.read(&mut prefix)?;
    let prefix = &prefix[..prefix_length];

    if prefix.starts_with(LZ4_FRAME_SIGNATURE) {
        return detect_lz4_inner_format(path, file);
    }
    if let Some(format) = detect_header_format(prefix) {
        return Ok(format);
    }

    let carrier = !prefix.starts_with(b"MZ") && looks_like_embedded_archive_carrier(prefix);
    let scan_start = if prefix.starts_with(b"MZ") {
        pe_overlay_offset(&mut file, metadata.len()).ok_or(RecoveryError::UnsupportedFormat)?
    } else if !nested || carrier {
        0
    } else {
        return Err(RecoveryError::UnsupportedFormat);
    };
    if scan_start >= metadata.len() {
        return Err(RecoveryError::UnsupportedFormat);
    }

    file.seek(SeekFrom::Start(scan_start))?;
    let scan_length = metadata
        .len()
        .saturating_sub(scan_start)
        .min(SIGNATURE_SCAN_LIMIT) as usize;
    let mut buffer = Vec::with_capacity(scan_length);
    (&mut file)
        .take(scan_length as u64)
        .read_to_end(&mut buffer)?;
    if let Some(format) = (0..buffer.len()).find_map(|i| detect_format_at_offset(&buffer[i..])) {
        return Ok(format);
    }
    if carrier
        && metadata.len() > SIGNATURE_SCAN_LIMIT
        && zip_volumes::has_appended_zip(&mut file, metadata.len())?
    {
        return Ok(ArchiveFormat::Zip);
    }
    Err(RecoveryError::UnsupportedFormat)
}

fn detect_lz4_inner_format(
    path: &Path,
    mut file: fs::File,
) -> Result<ArchiveFormat, RecoveryError> {
    file.seek(SeekFrom::Start(0))?;
    let mut decoder =
        Lz4Decoder::new(BufReader::new(file)).map_err(|error| lz4_decode_error(path, error))?;
    let mut header = [0u8; HEADER_PROBE_LIMIT];
    let header_length = decoder
        .read(&mut header)
        .map_err(|error| lz4_decode_error(path, error))?;
    detect_header_format(&header[..header_length]).ok_or(RecoveryError::UnsupportedFormat)
}

fn pe_overlay_offset(file: &mut fs::File, file_size: u64) -> Option<u64> {
    let mut dos_header = [0u8; DOS_HEADER_PROBE_LIMIT];
    file.seek(SeekFrom::Start(0)).ok()?;
    file.read_exact(&mut dos_header).ok()?;
    if !dos_header.starts_with(b"MZ") {
        return None;
    }

    let pe_offset = u32::from_le_bytes(dos_header[0x3c..0x40].try_into().ok()?) as u64;
    let mut coff_header = [0u8; 24];
    file.seek(SeekFrom::Start(pe_offset)).ok()?;
    file.read_exact(&mut coff_header).ok()?;
    if !coff_header.starts_with(b"PE\0\0") {
        return None;
    }

    let section_count = u16::from_le_bytes(coff_header[6..8].try_into().ok()?);
    if section_count == 0 || section_count > PE_MAX_SECTION_COUNT {
        return None;
    }
    let optional_header_size = u16::from_le_bytes(coff_header[20..22].try_into().ok()?) as u64;
    let section_table_offset = pe_offset
        .checked_add(24)?
        .checked_add(optional_header_size)?;
    let section_table_size = u64::from(section_count).checked_mul(PE_SECTION_HEADER_SIZE)?;
    if section_table_offset.checked_add(section_table_size)? > file_size {
        return None;
    }

    let mut overlay_offset = section_table_offset.checked_add(section_table_size)?;
    let mut section_header = [0u8; PE_SECTION_HEADER_SIZE as usize];
    for index in 0..section_count {
        let offset = section_table_offset
            .checked_add(u64::from(index).checked_mul(PE_SECTION_HEADER_SIZE)?)?;
        file.seek(SeekFrom::Start(offset)).ok()?;
        file.read_exact(&mut section_header).ok()?;
        let raw_size = u32::from_le_bytes(section_header[16..20].try_into().ok()?) as u64;
        let raw_offset = u32::from_le_bytes(section_header[20..24].try_into().ok()?) as u64;
        overlay_offset = overlay_offset.max(raw_offset.checked_add(raw_size)?);
    }
    Some(overlay_offset.min(file_size))
}

// Stream wrappers and TAR must start at the file boundary. Scanning arbitrary
// document bytes for their short signatures creates false nested candidates.
fn detect_header_format(buffer: &[u8]) -> Option<ArchiveFormat> {
    if buffer.len() >= 10 && buffer.starts_with(b"\x1f\x8b\x08") && buffer[3] & 0xe0 == 0 {
        return Some(ArchiveFormat::Gzip);
    }
    if buffer.starts_with(b"\xfd7zXZ\0") {
        return Some(ArchiveFormat::Xz);
    }
    if valid_tar_header(buffer) {
        return Some(ArchiveFormat::Tar);
    }
    detect_format_at_offset(buffer)
}

fn valid_tar_header(buffer: &[u8]) -> bool {
    let Some(header) = buffer.get(..512) else {
        return false;
    };
    if header[0] == 0 {
        return false;
    }
    let Ok(checksum) = std::str::from_utf8(&header[148..156]) else {
        return false;
    };
    let Ok(expected) = u32::from_str_radix(checksum.trim_matches([' ', '\0']), 8) else {
        return false;
    };
    let mut unsigned = 0u32;
    let mut signed = 0i32;
    for (index, byte) in header.iter().enumerate() {
        let value = if (148..156).contains(&index) {
            b' '
        } else {
            *byte
        };
        unsigned += u32::from(value);
        signed += i32::from(value as i8);
    }
    expected == unsigned || i64::from(expected) == i64::from(signed)
}

fn detect_format_at_offset(buffer: &[u8]) -> Option<ArchiveFormat> {
    match buffer.first().copied()? {
        0x37 if buffer.starts_with(SEVEN_ZIP_SIGNATURE) => Some(ArchiveFormat::SevenZip),
        b'R' if buffer.starts_with(RAR5_SIGNATURE) => Some(ArchiveFormat::Rar5),
        b'R' if buffer.starts_with(RAR3_SIGNATURE) => Some(ArchiveFormat::Rar3),
        b'P' if ZIP_SIGNATURES
            .iter()
            .any(|signature| buffer.starts_with(signature)) =>
        {
            Some(ArchiveFormat::Zip)
        }
        _ => None,
    }
}

fn lz4_decode_error(path: &Path, error: std::io::Error) -> RecoveryError {
    RecoveryError::Message(format!(
        "LZ4 外层解码失败（{}）：{error}",
        path_for_display(path)
    ))
}

pub(crate) fn is_lz4_frame(path: &Path) -> Result<bool, RecoveryError> {
    let mut file = fs::File::open(path)?;
    let mut signature = [0u8; LZ4_FRAME_SIGNATURE.len()];
    let length = file.read(&mut signature)?;
    Ok(length == signature.len() && signature == LZ4_FRAME_SIGNATURE)
}

pub(crate) fn materialize_lz4_archive(
    source: &Path,
    format: ArchiveFormat,
    work_directory: &Path,
    cancellation: &CancellationToken,
    disk_budget: &super::TaskDiskBudget,
) -> Result<Option<PathBuf>, RecoveryError> {
    if !is_lz4_frame(source)? {
        return Ok(None);
    }

    let normalized_path = work_directory.join(format!("lz4-decoded.{}", format.extension()));
    let partial_path = work_directory.join("lz4-decoded.partial");
    let compressed_bytes = fs::metadata(source)?.len();
    let decoded_limit = lz4_decoded_byte_limit(compressed_bytes);
    let result = (|| {
        let input = BufReader::new(fs::File::open(source)?);
        let mut decoder =
            Lz4Decoder::new(input).map_err(|error| lz4_decode_error(source, error))?;
        let mut output = BufWriter::new(fs::File::create(&partial_path)?);
        let mut buffer = vec![0u8; LZ4_COPY_BUFFER_SIZE];
        let mut decoded_bytes = 0u64;

        loop {
            ensure_not_cancelled(cancellation)?;
            let length = decoder
                .read(&mut buffer)
                .map_err(|error| lz4_decode_error(source, error))?;
            if length == 0 {
                break;
            }
            decoded_bytes = decoded_bytes.saturating_add(length as u64);
            if decoded_bytes > decoded_limit {
                return Err(RecoveryError::Message(format!(
                    "LZ4 外层展开后超过安全上限（最多 {} MiB）。",
                    decoded_limit / (1024 * 1024)
                )));
            }
            disk_budget.consume(length as u64, 0)?;
            super::disk_budget::check_free_space(work_directory, length as u64)?;
            output.write_all(&buffer[..length])?;
        }
        ensure_not_cancelled(cancellation)?;
        output.flush()?;
        drop(output);
        let (_, finish_result) = decoder.finish();
        finish_result.map_err(|error| lz4_decode_error(source, error))?;

        let mut normalized = fs::File::open(&partial_path)?;
        let mut header = [0u8; HEADER_PROBE_LIMIT];
        let header_length = normalized.read(&mut header)?;
        let decoded_format = detect_header_format(&header[..header_length])
            .ok_or(RecoveryError::UnsupportedFormat)?;
        if decoded_format != format {
            return Err(RecoveryError::Message(format!(
                "LZ4 解包后的归档格式与分析结果不一致：预期 {}，实际 {}。",
                format.label(),
                decoded_format.label()
            )));
        }

        fs::rename(&partial_path, &normalized_path)?;
        Ok(normalized_path.clone())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&partial_path);
        let _ = fs::remove_file(&normalized_path);
    }
    result.map(Some)
}

pub(super) fn lz4_decoded_byte_limit(compressed_bytes: u64) -> u64 {
    compressed_bytes
        .saturating_mul(MAX_LZ4_EXPANSION_RATIO)
        .min(MAX_LZ4_DECODED_BYTES)
}

fn looks_like_embedded_archive_carrier(prefix: &[u8]) -> bool {
    prefix.starts_with(b"\xff\xd8\xff")
        || prefix.starts_with(b"\x89PNG\r\n\x1a\n")
        || prefix.starts_with(b"GIF87a")
        || prefix.starts_with(b"GIF89a")
        || prefix.starts_with(b"BM")
        || prefix.starts_with(b"%PDF")
        || prefix.starts_with(b"ID3")
        || prefix.starts_with(b"\x1aE\xdf\xa3")
        || (prefix.len() >= 12 && &prefix[4..8] == b"ftyp")
        || (prefix.len() >= 12 && prefix.starts_with(b"RIFF") && &prefix[8..12] == b"WEBP")
}

pub fn path_for_display(path: &Path) -> String {
    strip_windows_verbatim_prefix(&path.to_string_lossy())
}

fn strip_windows_verbatim_prefix(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = path.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        path.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_stops_before_reading_another_chunk_after_cancellation() {
        struct CancellingReader {
            token: CancellationToken,
            reads: usize,
        }
        impl Read for CancellingReader {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                self.reads += 1;
                buffer[0] = b'a';
                self.token.cancel();
                Ok(1)
            }
        }

        let cancellation = CancellationToken::default();
        let mut reader = CancellingReader {
            token: cancellation.clone(),
            reads: 0,
        };
        let result = update_sha256_from_reader(
            &mut Sha256::new(),
            &mut reader,
            &mut [0u8; 8],
            Some(&cancellation),
        );

        assert!(matches!(result, Err(RecoveryError::Cancelled)));
        assert_eq!(reader.reads, 1);
    }
}

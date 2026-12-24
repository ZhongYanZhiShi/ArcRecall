//! Resolve ZIP disk sets before scanning individual parts for embedded signatures.
//! Disk fields and ZIP64 layout follow PKWARE APPNOTE sections 4.3.14–16 and 8.
use std::collections::BTreeMap;

use super::*;

const END_SIZE: usize = 22;
const END_SEARCH_SIZE: u64 = END_SIZE as u64 + u16::MAX as u64 + 20;
const MAX_CENTRAL_DIRECTORY_SIZE: u64 = 64 * 1024 * 1024;
pub(crate) const HASHCAT_PKZIP_INLINE_LIMIT: u64 = 320 * 1024;
const COMPACT_AES_STAGE_LIMIT: u64 = 7 * 1024 * 1024;
const ZIPCRYPTO_SAMPLE_CIPHER_LEN: usize = 512;
const COMPACT_COPY_BUFFER_SIZE: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ZipEncryptionKind {
    ZipCrypto,
    WinZipAes,
}

#[derive(Debug, Clone)]
pub(crate) struct ZipEncryptedEntry {
    pub encryption: ZipEncryptionKind,
    pub flags: u16,
    pub compression_method: u16,
    pub mod_time: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
    cd_record: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct SingleZipInspection {
    pub base_offset: u64,
    pub encrypted_entries: Vec<ZipEncryptedEntry>,
}

impl SingleZipInspection {
    /// Select a minimal set of encrypted entries that fit within zip2john and
    /// Hashcat inline limits so prepended or multi-file ZIPs do not copy huge payloads.
    pub(crate) fn select_compact_entries_for_zip2john(&self) -> Vec<&ZipEncryptedEntry> {
        let mut zipcrypto: Vec<&ZipEncryptedEntry> = self
            .encrypted_entries
            .iter()
            .filter(|entry| {
                entry.encryption == ZipEncryptionKind::ZipCrypto
                    && entry.compressed_size <= HASHCAT_PKZIP_INLINE_LIMIT
            })
            .collect();
        if !zipcrypto.is_empty() {
            zipcrypto.sort_by_key(|entry| entry.compressed_size);
            zipcrypto.truncate(3);
            return zipcrypto;
        }
        let mut aes: Vec<&ZipEncryptedEntry> = self
            .encrypted_entries
            .iter()
            .filter(|entry| {
                entry.encryption == ZipEncryptionKind::WinZipAes
                    && entry.compressed_size <= COMPACT_AES_STAGE_LIMIT
            })
            .collect();
        if !aes.is_empty() {
            aes.sort_by_key(|entry| entry.compressed_size);
            aes.truncate(1);
            return aes;
        }
        Vec::new()
    }

    pub(crate) fn should_use_zipcrypto_prefilter(&self) -> bool {
        self.select_compact_entries_for_zip2john().is_empty()
            && self
                .encrypted_entries
                .iter()
                .any(|entry| entry.encryption == ZipEncryptionKind::ZipCrypto)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ZipCryptoEntrySample {
    pub compression_method: u16,
    pub check_bytes: Vec<u8>,
    pub enc_header: [u8; 12],
    pub sample_cipher: Vec<u8>,
}

pub(super) struct ZipVolumes {
    pub primary: PathBuf,
    pub paths: Vec<PathBuf>,
}

struct EndRecord {
    bytes: Vec<u8>,
    offset: u64,
    locator: Option<[u8; 20]>,
}

impl EndRecord {
    fn is_single_disk(&self) -> bool {
        if let Some(locator) = self.locator {
            u32_at(&locator, 16) == 1
                && [4, 6]
                    .iter()
                    .all(|&at| [0, u16::MAX].contains(&u16_at(&self.bytes, at)))
        } else {
            u16_at(&self.bytes, 4) == 0 && u16_at(&self.bytes, 6) == 0
        }
    }
}

fn invalid(message: impl Into<String>) -> RecoveryError {
    RecoveryError::InvalidArchive(format!("ZIP 分卷：{}", message.into()))
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

pub(super) fn has_zip_end_record(path: &Path) -> Result<bool, RecoveryError> {
    Ok(read_end(path)?.is_some())
}

fn read_end(path: &Path) -> Result<Option<EndRecord>, RecoveryError> {
    let mut file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    read_end_from(&mut file, size)
}

fn read_end_from(file: &mut fs::File, size: u64) -> Result<Option<EndRecord>, RecoveryError> {
    let start = size.saturating_sub(END_SEARCH_SIZE);
    file.seek(SeekFrom::Start(start))?;
    let mut tail = Vec::new();
    file.take(END_SEARCH_SIZE).read_to_end(&mut tail)?;
    Ok(find_end(&tail, start))
}

struct SingleZipDirectory {
    base_offset: u64,
    central_offset: u64,
    central_size: u64,
    entry_count: u64,
}

fn resolve_single_zip_directory(
    file: &mut fs::File,
    size: u64,
) -> Result<Option<SingleZipDirectory>, RecoveryError> {
    let Some(end) = read_end_from(file, size)? else {
        return Ok(None);
    };
    if !end.is_single_disk() {
        return Ok(None);
    }
    if let Some(locator) = end.locator {
        let record_disk = u32_at(&locator, 4);
        let record_offset = u64_at(&locator, 8);
        let Some(locator_pos) = end.offset.checked_sub(20) else {
            return Ok(None);
        };
        if record_disk != 0 {
            return Ok(None);
        }
        let mut candidate_positions = Vec::with_capacity(2);
        if record_offset
            .checked_add(56)
            .is_some_and(|n| n <= locator_pos)
        {
            candidate_positions.push((0u64, record_offset));
        }
        if let Some(record_pos) = locator_pos.checked_sub(56)
            && let Some(base) = record_pos.checked_sub(record_offset)
            && base > 0
        {
            candidate_positions.push((base, record_pos));
        }
        for (base, record_pos) in candidate_positions {
            file.seek(SeekFrom::Start(record_pos))?;
            let mut record = [0u8; 56];
            if file.read_exact(&mut record).is_err() {
                continue;
            }
            let record_size = u64_at(&record, 4);
            if !record.starts_with(b"PK\x06\x06")
                || record_size < 44
                || record_pos
                    .checked_add(12)
                    .and_then(|n| n.checked_add(record_size))
                    != Some(locator_pos)
                || u32_at(&record, 16) != 0
                || u32_at(&record, 20) != 0
            {
                continue;
            }
            let entry_count = u64_at(&record, 32);
            let central_size = u64_at(&record, 40);
            let central_offset = u64_at(&record, 48);
            if entry_count == 0
                || u64_at(&record, 24) != entry_count
                || entry_count
                    .checked_mul(46)
                    .is_none_or(|min_size| central_size < min_size)
                || base
                    .checked_add(central_offset)
                    .and_then(|n| n.checked_add(central_size))
                    .is_none_or(|n| n > record_pos)
            {
                return Ok(None);
            }
            return Ok(Some(SingleZipDirectory {
                base_offset: base,
                central_offset,
                central_size,
                entry_count,
            }));
        }
        return Ok(None);
    }

    let entries = u16_at(&end.bytes, 10);
    let directory_size = u64::from(u32_at(&end.bytes, 12));
    let directory_offset = u64::from(u32_at(&end.bytes, 16));
    if [4, 6, 8, 10]
        .iter()
        .any(|&at| u16_at(&end.bytes, at) == u16::MAX)
        || [12, 16]
            .iter()
            .any(|&at| u32_at(&end.bytes, at) == u32::MAX)
        || entries == 0
        || entries != u16_at(&end.bytes, 8)
        || directory_size < 46 * u64::from(entries)
    {
        return Ok(None);
    }
    let Some(base) = directory_size
        .checked_add(directory_offset)
        .and_then(|total| end.offset.checked_sub(total))
    else {
        return Ok(None);
    };
    Ok(Some(SingleZipDirectory {
        base_offset: base,
        central_offset: directory_offset,
        central_size: directory_size,
        entry_count: u64::from(entries),
    }))
}

fn parse_zip64_extra(
    extra: &[u8],
    need_uncompressed: bool,
    need_compressed: bool,
    need_local_offset: bool,
) -> Option<(Option<u64>, Option<u64>, Option<u64>)> {
    let mut pos = 0usize;
    while pos + 4 <= extra.len() {
        let header_id = u16_at(extra, pos);
        let data_size = usize::from(u16_at(extra, pos + 2));
        pos += 4;
        if pos + data_size > extra.len() {
            return None;
        }
        if header_id == 0x0001 {
            let field = &extra[pos..pos + data_size];
            let mut cursor = 0usize;
            let uncompressed = if need_uncompressed {
                if cursor + 8 > field.len() {
                    return None;
                }
                let value = u64_at(field, cursor);
                cursor += 8;
                Some(value)
            } else {
                None
            };
            let compressed = if need_compressed {
                if cursor + 8 > field.len() {
                    return None;
                }
                let value = u64_at(field, cursor);
                cursor += 8;
                Some(value)
            } else {
                None
            };
            let local_offset = if need_local_offset {
                if cursor + 8 > field.len() {
                    return None;
                }
                Some(u64_at(field, cursor))
            } else {
                None
            };
            return Some((uncompressed, compressed, local_offset));
        }
        pos += data_size;
    }
    None
}

fn patch_cd_local_offset(cd_record: &mut [u8], new_local_offset: u64) -> bool {
    let raw_local = u32_at(cd_record, 42);
    if raw_local != u32::MAX {
        let Ok(offset32) = u32::try_from(new_local_offset) else {
            return false;
        };
        cd_record[42..46].copy_from_slice(&offset32.to_le_bytes());
        return true;
    }
    let need_uncompressed = u32_at(cd_record, 24) == u32::MAX;
    let need_compressed = u32_at(cd_record, 20) == u32::MAX;
    let name_len = usize::from(u16_at(cd_record, 28));
    let extra_len = usize::from(u16_at(cd_record, 30));
    let extra_start = 46 + name_len;
    if extra_start + extra_len > cd_record.len() {
        return false;
    }
    let extra = &mut cd_record[extra_start..extra_start + extra_len];
    let mut pos = 0usize;
    while pos + 4 <= extra.len() {
        let header_id = u16_at(extra, pos);
        let data_size = usize::from(u16_at(extra, pos + 2));
        pos += 4;
        if pos + data_size > extra.len() {
            return false;
        }
        if header_id == 0x0001 {
            let offset_slot = usize::from(need_uncompressed) * 8 + usize::from(need_compressed) * 8;
            if offset_slot + 8 > data_size {
                return false;
            }
            extra[pos + offset_slot..pos + offset_slot + 8]
                .copy_from_slice(&new_local_offset.to_le_bytes());
            return true;
        }
        pos += data_size;
    }
    false
}

// A concatenated ZIP stores offsets relative to its own start, after the carrier.
// Check both headers before accepting a footer beyond the normal signature scan.
pub(super) fn has_appended_zip(file: &mut fs::File, size: u64) -> Result<bool, RecoveryError> {
    has_valid_single_zip(file, size, true)
}

fn has_valid_single_zip(
    file: &mut fs::File,
    size: u64,
    allow_nonzero_base: bool,
) -> Result<bool, RecoveryError> {
    let Some(dir) = resolve_single_zip_directory(file, size)? else {
        return Ok(false);
    };
    if !allow_nonzero_base && dir.base_offset != 0 {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(dir.base_offset + dir.central_offset))?;
    let mut central = [0; 46];
    file.read_exact(&mut central)?;
    if !central.starts_with(b"PK\x01\x02") {
        return Ok(false);
    }
    let disk_start = u16_at(&central, 34);
    if disk_start != 0 && disk_start != u16::MAX {
        return Ok(false);
    }
    let raw_local = u32_at(&central, 42);
    let local_offset = if raw_local == u32::MAX {
        let name_len = usize::from(u16_at(&central, 28));
        let extra_len = usize::from(u16_at(&central, 30));
        file.seek(SeekFrom::Current(name_len as i64))?;
        let mut extra = vec![0u8; extra_len];
        file.read_exact(&mut extra)?;
        let Some((_, _, Some(offset))) = parse_zip64_extra(
            &extra,
            u32_at(&central, 24) == u32::MAX,
            u32_at(&central, 20) == u32::MAX,
            true,
        ) else {
            return Ok(false);
        };
        offset
    } else {
        u64::from(raw_local)
    };
    if local_offset
        .checked_add(30)
        .is_none_or(|n| n > dir.central_offset)
    {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(dir.base_offset + local_offset))?;
    let mut local = [0; 4];
    file.read_exact(&mut local)?;
    Ok(local == *b"PK\x03\x04")
}

pub(crate) fn inspect_single_zip(
    path: &Path,
) -> Result<Option<SingleZipInspection>, RecoveryError> {
    let mut file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    let Some(dir) = resolve_single_zip_directory(&mut file, size)? else {
        return Ok(None);
    };
    if dir.central_size > MAX_CENTRAL_DIRECTORY_SIZE {
        return Ok(None);
    }
    let cd_len = usize::try_from(dir.central_size).ok();
    let Some(cd_len) = cd_len else {
        return Ok(None);
    };
    file.seek(SeekFrom::Start(dir.base_offset + dir.central_offset))?;
    let mut cd_bytes = vec![0u8; cd_len];
    file.read_exact(&mut cd_bytes)?;

    let mut pos = 0usize;
    let mut encrypted_entries = Vec::new();
    for _ in 0..dir.entry_count {
        if pos + 46 > cd_bytes.len() || !cd_bytes[pos..].starts_with(b"PK\x01\x02") {
            return Ok(None);
        }
        let header = &cd_bytes[pos..pos + 46];
        let flags = u16_at(header, 8);
        let compression_method = u16_at(header, 10);
        let mod_time = u16_at(header, 12);
        let crc32 = u32_at(header, 16);
        let raw_comp = u32_at(header, 20);
        let raw_uncomp = u32_at(header, 24);
        let name_len = usize::from(u16_at(header, 28));
        let extra_len = usize::from(u16_at(header, 30));
        let comment_len = usize::from(u16_at(header, 32));
        let raw_local = u32_at(header, 42);
        let record_len = 46usize
            .checked_add(name_len)
            .and_then(|n| n.checked_add(extra_len))
            .and_then(|n| n.checked_add(comment_len));
        let Some(record_len) = record_len.filter(|len| pos + len <= cd_bytes.len()) else {
            return Ok(None);
        };
        let name = &cd_bytes[pos + 46..pos + 46 + name_len];
        let extra = &cd_bytes[pos + 46 + name_len..pos + 46 + name_len + extra_len];

        let mut uncompressed_size = u64::from(raw_uncomp);
        let mut compressed_size = u64::from(raw_comp);
        let mut local_header_offset = u64::from(raw_local);
        if raw_uncomp == u32::MAX || raw_comp == u32::MAX || raw_local == u32::MAX {
            let Some((u, c, o)) = parse_zip64_extra(
                extra,
                raw_uncomp == u32::MAX,
                raw_comp == u32::MAX,
                raw_local == u32::MAX,
            ) else {
                return Ok(None);
            };
            if let Some(value) = u {
                uncompressed_size = value;
            }
            if let Some(value) = c {
                compressed_size = value;
            }
            if let Some(value) = o {
                local_header_offset = value;
            }
        }

        if (flags & 0x0001) != 0 && !name.ends_with(b"/") && compressed_size > 0 {
            let encryption = if compression_method == 99 {
                ZipEncryptionKind::WinZipAes
            } else {
                ZipEncryptionKind::ZipCrypto
            };
            let min_payload = if encryption == ZipEncryptionKind::ZipCrypto {
                12
            } else {
                18
            };
            if compressed_size >= min_payload
                && local_header_offset
                    .checked_add(30)
                    .is_some_and(|n| n <= dir.central_offset)
            {
                encrypted_entries.push(ZipEncryptedEntry {
                    encryption,
                    flags,
                    compression_method,
                    mod_time,
                    crc32,
                    compressed_size,
                    uncompressed_size,
                    local_header_offset,
                    cd_record: cd_bytes[pos..pos + record_len].to_vec(),
                });
            }
        }
        pos += record_len;
    }

    if let Some(first) = encrypted_entries.first() {
        file.seek(SeekFrom::Start(dir.base_offset + first.local_header_offset))?;
        let mut sig = [0u8; 4];
        if file.read_exact(&mut sig).is_err() || sig != *b"PK\x03\x04" {
            return Ok(None);
        }
    }

    Ok(Some(SingleZipInspection {
        base_offset: dir.base_offset,
        encrypted_entries,
    }))
}

/// Build a minimal, offset-0 single-disk ZIP containing only the selected
/// encrypted entries so zip2john handles prepended/carrier ZIPs without
/// scanning or copying large prefixes or payloads.
pub(crate) fn stage_compact_zip(
    source: &Path,
    base_offset: u64,
    entries: &[&ZipEncryptedEntry],
    destination: &Path,
    cancellation: &CancellationToken,
) -> Result<(), RecoveryError> {
    if entries.is_empty() || entries.len() > usize::from(u16::MAX) {
        return Err(RecoveryError::Message(
            "无法为 ZIP 哈希提取构造有效条目。".into(),
        ));
    }
    let mut input = fs::File::open(source)?;
    let out_file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(destination)?;
    let mut output = BufWriter::with_capacity(COMPACT_COPY_BUFFER_SIZE, out_file);
    let mut written = 0u64;
    let mut patched_cd: Vec<Vec<u8>> = Vec::with_capacity(entries.len());
    let mut copy_buf = vec![0u8; COMPACT_COPY_BUFFER_SIZE];

    let result = (|| -> Result<(), RecoveryError> {
        for entry in entries {
            ensure_not_cancelled(cancellation)?;
            let new_local_offset = written;
            let source_local_pos = base_offset
                .checked_add(entry.local_header_offset)
                .ok_or_else(|| RecoveryError::Message("ZIP 本地文件头偏移溢出。".into()))?;
            input.seek(SeekFrom::Start(source_local_pos))?;
            let mut local_header = [0u8; 30];
            input.read_exact(&mut local_header)?;
            if !local_header.starts_with(b"PK\x03\x04") {
                return Err(RecoveryError::Message("ZIP 本地文件头签名无效。".into()));
            }
            let local_name_len = usize::from(u16_at(&local_header, 26));
            let local_extra_len = usize::from(u16_at(&local_header, 28));
            let mut local_tail = vec![0u8; local_name_len + local_extra_len];
            input.read_exact(&mut local_tail)?;

            output.write_all(&local_header)?;
            output.write_all(&local_tail)?;
            written = written
                .checked_add(30 + local_tail.len() as u64)
                .ok_or_else(|| RecoveryError::Message("暂存 ZIP 大小溢出。".into()))?;

            let mut remaining = entry.compressed_size;
            while remaining > 0 {
                ensure_not_cancelled(cancellation)?;
                let want = remaining.min(copy_buf.len() as u64) as usize;
                input.read_exact(&mut copy_buf[..want])?;
                output.write_all(&copy_buf[..want])?;
                written = written
                    .checked_add(want as u64)
                    .ok_or_else(|| RecoveryError::Message("暂存 ZIP 大小溢出。".into()))?;
                remaining -= want as u64;
            }

            if (entry.flags & 0x0008) != 0 {
                output.write_all(b"PK\x07\x08")?;
                output.write_all(&entry.crc32.to_le_bytes())?;
                if entry.compressed_size > u64::from(u32::MAX)
                    || entry.uncompressed_size > u64::from(u32::MAX)
                {
                    output.write_all(&entry.compressed_size.to_le_bytes())?;
                    output.write_all(&entry.uncompressed_size.to_le_bytes())?;
                    written += 24;
                } else {
                    output.write_all(&(entry.compressed_size as u32).to_le_bytes())?;
                    output.write_all(&(entry.uncompressed_size as u32).to_le_bytes())?;
                    written += 16;
                }
            }

            let mut cd = entry.cd_record.clone();
            if !patch_cd_local_offset(&mut cd, new_local_offset) {
                return Err(RecoveryError::Message(
                    "无法重写暂存 ZIP 中央目录偏移。".into(),
                ));
            }
            patched_cd.push(cd);
        }

        let cd_offset = u32::try_from(written)
            .map_err(|_| RecoveryError::Message("暂存 ZIP 偏移超出 32 位范围。".into()))?;
        let mut cd_size = 0u64;
        for cd in &patched_cd {
            output.write_all(cd)?;
            cd_size += cd.len() as u64;
        }
        let cd_size = u32::try_from(cd_size)
            .map_err(|_| RecoveryError::Message("暂存 ZIP 目录超出 32 位范围。".into()))?;
        let count = entries.len() as u16;
        let mut eocd = [0u8; END_SIZE];
        eocd[..4].copy_from_slice(b"PK\x05\x06");
        eocd[8..10].copy_from_slice(&count.to_le_bytes());
        eocd[10..12].copy_from_slice(&count.to_le_bytes());
        eocd[12..16].copy_from_slice(&cd_size.to_le_bytes());
        eocd[16..20].copy_from_slice(&cd_offset.to_le_bytes());
        output.write_all(&eocd)?;
        output.flush()?;
        Ok(())
    })();

    if result.is_err() {
        drop(output);
        let _ = fs::remove_file(destination);
    }
    result
}

pub(crate) fn extract_zipcrypto_samples(
    source: &Path,
    inspection: &SingleZipInspection,
) -> Result<Vec<ZipCryptoEntrySample>, RecoveryError> {
    let mut entries: Vec<&ZipEncryptedEntry> = inspection
        .encrypted_entries
        .iter()
        .filter(|entry| entry.encryption == ZipEncryptionKind::ZipCrypto)
        .collect();
    entries.sort_by_key(|entry| entry.compressed_size);
    entries.truncate(3);

    let mut file = fs::File::open(source)?;
    let mut samples = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(local_pos) = inspection
            .base_offset
            .checked_add(entry.local_header_offset)
        else {
            return Ok(Vec::new());
        };
        file.seek(SeekFrom::Start(local_pos))?;
        let mut local = [0u8; 30];
        if file.read_exact(&mut local).is_err() || !local.starts_with(b"PK\x03\x04") {
            return Ok(Vec::new());
        }
        let local_flags = u16_at(&local, 6);
        let local_method = u16_at(&local, 8);
        let local_mod_time = u16_at(&local, 10);
        let local_crc = u32_at(&local, 14);
        let local_name_len = u64::from(u16_at(&local, 26));
        let local_extra_len = u64::from(u16_at(&local, 28));
        file.seek(SeekFrom::Current((local_name_len + local_extra_len) as i64))?;

        let mut enc_header = [0u8; 12];
        if file.read_exact(&mut enc_header).is_err() {
            return Ok(Vec::new());
        }
        let sample_len = (entry.compressed_size.saturating_sub(12))
            .min(ZIPCRYPTO_SAMPLE_CIPHER_LEN as u64) as usize;
        let mut sample_cipher = vec![0u8; sample_len];
        if sample_len > 0 && file.read_exact(&mut sample_cipher).is_err() {
            return Ok(Vec::new());
        }

        let mut check_bytes = Vec::with_capacity(4);
        let mut push_unique = |byte: u8| {
            if !check_bytes.contains(&byte) {
                check_bytes.push(byte);
            }
        };
        if (entry.flags & 0x0008) != 0 || (local_flags & 0x0008) != 0 {
            push_unique((entry.mod_time >> 8) as u8);
            push_unique((local_mod_time >> 8) as u8);
            if entry.crc32 != 0 {
                push_unique((entry.crc32 >> 24) as u8);
            }
            if local_crc != 0 {
                push_unique((local_crc >> 24) as u8);
            }
        } else {
            push_unique((entry.crc32 >> 24) as u8);
            if local_crc != 0 {
                push_unique((local_crc >> 24) as u8);
            }
        }

        let compression_method = if local_method == entry.compression_method {
            entry.compression_method
        } else {
            u16::MAX
        };
        samples.push(ZipCryptoEntrySample {
            compression_method,
            check_bytes,
            enc_header,
            sample_cipher,
        });
    }
    Ok(samples)
}

fn find_end(tail: &[u8], start: u64) -> Option<EndRecord> {
    if tail.len() < END_SIZE {
        return None;
    }
    // Match the comment length, not just four magic bytes inside a comment.
    for index in (0..=tail.len() - END_SIZE).rev() {
        if tail[index..].starts_with(b"PK\x05\x06")
            && index + END_SIZE + usize::from(u16_at(tail, index + 20)) == tail.len()
        {
            let locator = index.checked_sub(20).and_then(|at| {
                tail[at..]
                    .starts_with(b"PK\x06\x07")
                    .then(|| tail[at..index].try_into().unwrap())
            });
            return Some(EndRecord {
                bytes: tail[index..index + END_SIZE].to_vec(),
                offset: start + index as u64,
                locator,
            });
        }
    }
    None
}

fn zip_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("zip") || s.eq_ignore_ascii_case("zipx"))
}

fn part_number(extension: &str, numbered: bool) -> Option<u32> {
    let digits = if numbered {
        extension
    } else {
        if !extension.get(..1)?.eq_ignore_ascii_case("z") {
            return None;
        }
        &extension[1..]
    };
    if digits.len() < 2 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok().filter(|n| *n > 0)
}

pub(super) fn is_complete_single_zip(
    path: &Path,
    allow_nonzero_base: bool,
) -> Result<bool, RecoveryError> {
    let mut file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    // A file starting with a ZIP signature may be the first volume of a split ZIP
    // containing a stored nested ZIP entry; require base_offset == 0 for those.
    // On non-first numeric/spanned continuation parts, require a recognized carrier
    // prefix for nonzero base offsets so raw continuation bytes followed by a stored
    // nested ZIP cannot masquerade as a standalone archive.
    let allow_nonzero_base = if allow_nonzero_base {
        let mut head = [0u8; HEADER_PROBE_LIMIT];
        let read = file.read(&mut head)?;
        let head = &head[..read];
        let starts_with_zip = head.len() >= 4
            && matches!(
                &head[..4],
                b"PK\x03\x04" | b"PK\x05\x06" | b"PK\x07\x08" | b"PK\x30\x30"
            );
        let non_first_part = is_non_first_split_extension(path);
        !starts_with_zip && (!non_first_part || starts_with_known_carrier_magic(head))
    } else {
        false
    };
    if has_valid_single_zip(&mut file, size, allow_nonzero_base)? {
        return Ok(true);
    }
    let Some(end) = read_end_from(&mut file, size)? else {
        return Ok(false);
    };
    Ok(end.is_single_disk()
        && end.locator.is_none()
        && u16_at(&end.bytes, 8) == 0
        && u16_at(&end.bytes, 10) == 0
        && u32_at(&end.bytes, 12) == 0
        && u32_at(&end.bytes, 16) == 0
        && end.offset == 0)
}

fn is_standalone_non_zip_candidate(
    path: &Path,
    has_other_same_width_sibling: Option<bool>,
    cancellation: Option<&CancellationToken>,
) -> Result<bool, RecoveryError> {
    if let Some(token) = cancellation {
        ensure_not_cancelled(token)?;
    }
    // Do not treat an embedded 7z/RAR/TAR inside a ZIP part as standalone when the
    // file also ends with an enclosing ZIP EOCD (e.g. a `.zip.002` whose `.zip.001`
    // is missing) or when a 7z has trailing outer bytes.
    if read_end(path)?.is_some() {
        return Ok(false);
    }
    if is_exact_standalone_seven_zip(path)?
        || super::rar_volumes::is_complete_standalone_rar(path, cancellation)?
        || is_complete_standalone_tar(path, true, cancellation)?
    {
        return Ok(true);
    }
    let has_other = match has_other_same_width_sibling {
        Some(value) => value,
        None => has_other_numbered_sibling(path, cancellation)?,
    };
    Ok(!has_other
        && (is_complete_standalone_gzip(path, cancellation)?
            || is_complete_standalone_xz(path, cancellation)?))
}

pub(super) fn split_zip_tail_index_bounds(
    members: &[(u64, PathBuf)],
    allow_straddle: bool,
    cancellation: Option<&CancellationToken>,
) -> Result<(Option<u64>, Option<u64>), RecoveryError> {
    let mut prev_index: Option<u64> = None;
    let mut rolling_tail = Vec::new();
    let mut min_tail = None;
    let mut max_tail = None;
    for (index, candidate) in members {
        if let Some(token) = cancellation {
            ensure_not_cancelled(token)?;
        }
        let is_duplicate = prev_index == Some(*index);
        if !allow_straddle {
            if read_end(candidate)?.is_some() && !is_complete_single_zip(candidate, true)? {
                min_tail.get_or_insert(*index);
                max_tail = Some(*index);
            }
            continue;
        }
        if is_duplicate {
            if read_end(candidate)?.is_some() && !is_complete_single_zip(candidate, true)? {
                min_tail.get_or_insert(*index);
                max_tail = Some(*index);
            }
            continue;
        }
        if prev_index.is_some_and(|prev| prev.checked_add(1) != Some(*index)) {
            rolling_tail.clear();
        }
        prev_index = Some(*index);

        let mut file = fs::File::open(candidate)?;
        let size = file.metadata()?.len();
        if size == 0 {
            rolling_tail.clear();
            continue;
        }
        let read_start = size.saturating_sub(END_SEARCH_SIZE);
        file.seek(SeekFrom::Start(read_start))?;
        let mut chunk = Vec::new();
        file.take(END_SEARCH_SIZE).read_to_end(&mut chunk)?;

        let found_end = if size >= END_SEARCH_SIZE {
            rolling_tail = chunk;
            find_end(&rolling_tail, read_start).is_some()
        } else {
            rolling_tail.extend_from_slice(&chunk);
            if rolling_tail.len() > END_SEARCH_SIZE as usize {
                let drop_len = rolling_tail.len() - END_SEARCH_SIZE as usize;
                rolling_tail.drain(..drop_len);
            }
            find_end(&rolling_tail, 0).is_some()
        };
        if found_end && !is_complete_single_zip(candidate, true)? {
            min_tail.get_or_insert(*index);
            max_tail = Some(*index);
        }
    }
    Ok((min_tail, max_tail))
}

fn inspect_enclosing_zip_sibling_evidence(
    path: &Path,
    base: &Path,
    numbered: bool,
    cancellation: Option<&CancellationToken>,
) -> Result<(bool, Option<bool>), RecoveryError> {
    let Some(stem) = base.file_name().and_then(|value| value.to_str()) else {
        return Ok((false, None));
    };
    let Some(parent) = path.parent() else {
        return Ok((false, None));
    };
    let ext_str = path.extension().and_then(|value| value.to_str());
    let self_index = ext_str
        .and_then(|ext| part_number(ext, numbered))
        .map(u64::from);
    let numeric_filter = if numbered {
        ext_str
            .zip(self_index)
            .map(|(ext, index)| (ext.len(), ext.len() > decimal_digits(index)))
    } else {
        None
    };
    let summary = stem_group_summary(parent, stem, !numbered, numeric_filter, true, cancellation)?;
    let has_incomplete_preceding = summary
        .min_incomplete_index
        .is_some_and(|min| self_index.is_none_or(|index| min < index));
    let has_non_standalone_later = summary
        .max_non_standalone_index
        .is_some_and(|max| self_index.is_some_and(|index| max > index));
    let has_other_split_zip_tail = summary
        .min_split_zip_tail_index
        .is_some_and(|min| self_index != Some(min))
        || summary
            .max_split_zip_tail_index
            .is_some_and(|max| self_index != Some(max));
    let has_other_terminal_zip =
        !numbered && self_index.is_some() && summary.has_split_terminal_zip;
    let has_other_same_width = if !numbered {
        Some(false)
    } else {
        ext_str
            .zip(self_index)
            .and_then(|(ext, index)| summary.has_other_compatible_numeric_sibling(ext.len(), index))
    };
    Ok((
        has_incomplete_preceding
            || has_non_standalone_later
            || has_other_split_zip_tail
            || has_other_terminal_zip,
        has_other_same_width,
    ))
}

pub(super) fn resolve(
    path: &Path,
    cancellation: Option<&CancellationToken>,
) -> Result<Option<ZipVolumes>, RecoveryError> {
    if let Some(token) = cancellation {
        ensure_not_cancelled(token)?;
    }
    let Some(extension) = path.extension().and_then(|s| s.to_str()) else {
        return Ok(None);
    };
    let base = path.with_extension("");
    let numbered = part_number(extension, true).is_some() && zip_extension(&base);
    if !numbered && !zip_extension(path) && part_number(extension, false).is_none() {
        return Ok(None);
    }
    let self_numeric_filter = if numbered {
        part_number(extension, true).map(|n| {
            (
                extension.len(),
                extension.len() > decimal_digits(u64::from(n)),
            )
        })
    } else {
        None
    };
    let numbered_cache_key = if numbered && part_number(extension, true) != Some(1) {
        path.parent()
            .zip(base.file_name().and_then(|value| value.to_str()))
    } else {
        None
    };
    let volume_result = if let Some((parent, stem)) = numbered_cache_key
        && let Some((width, has_lz)) = self_numeric_filter
        && let Some(cached_error) = cached_numbered_zip_error(parent, stem, width, has_lz)
    {
        Err(RecoveryError::InvalidArchive(cached_error))
    } else {
        let result = resolve_volume_set(path, &base, extension, numbered, cancellation);
        if numbered
            && let Some((width, has_lz)) = self_numeric_filter
            && let Err(RecoveryError::InvalidArchive(ref message)) = result
            && let Some(parent) = path.parent()
            && let Some(stem) = base.file_name().and_then(|value| value.to_str())
        {
            cache_numbered_zip_error(parent, stem, width, has_lz, message.clone());
        }
        result
    };
    match volume_result {
        Ok(result) => Ok(result),
        Err(RecoveryError::Cancelled) => Err(RecoveryError::Cancelled),
        Err(error) => {
            // Only fall back to standalone recognition after verifying surrounding
            // siblings do not form a valid enclosing ZIP set or show evidence of
            // an incomplete enclosing ZIP volume set.
            let (has_enclosing_evidence, has_other_same_width) =
                inspect_enclosing_zip_sibling_evidence(path, &base, numbered, cancellation)?;
            if !has_enclosing_evidence {
                if is_complete_single_zip(path, true)? {
                    let canonical = path.canonicalize()?;
                    return Ok(Some(ZipVolumes {
                        primary: canonical.clone(),
                        paths: vec![canonical],
                    }));
                }
                if is_standalone_non_zip_candidate(path, has_other_same_width, cancellation)? {
                    return Ok(None);
                }
            }
            Err(error)
        }
    }
}

fn resolve_volume_set(
    path: &Path,
    base: &Path,
    extension: &str,
    numbered: bool,
    cancellation: Option<&CancellationToken>,
) -> Result<Option<ZipVolumes>, RecoveryError> {
    if let Some(token) = cancellation {
        ensure_not_cancelled(token)?;
    }
    let self_numeric_filter = if numbered {
        part_number(extension, true).map(|n| {
            (
                extension.len(),
                extension.len() > decimal_digits(u64::from(n)),
            )
        })
    } else {
        None
    };
    // A misleading ZIP suffix must not override another format's actual header.
    let mut prefix = [0; HEADER_PROBE_LIMIT];
    let length = fs::File::open(path)?.read(&mut prefix)?;
    let prefix = &prefix[..length];
    let other_format = prefix.starts_with(LZ4_FRAME_SIGNATURE)
        || detect_header_format(prefix).is_some_and(|format| format != ArchiveFormat::Zip);
    if numbered && part_number(extension, true) == Some(1) && other_format {
        return Ok(None);
    }
    // A standalone ZIP wins over stale, similarly named .zNN files.
    let selected_end = if zip_extension(path) {
        read_end(path)?
    } else {
        None
    };
    if selected_end.as_ref().is_some_and(EndRecord::is_single_disk) {
        return Ok(None);
    }
    let mut parts = BTreeMap::new();
    let mut all_numbered_parts = BTreeMap::new();
    let mut duplicate_all_numbered = false;
    let mut tail = None;
    let stem = base.file_name().and_then(|s| s.to_str()).unwrap_or("");
    for (entry_idx, entry) in
        fs::read_dir(path.parent().unwrap_or_else(|| Path::new(".")))?.enumerate()
    {
        if entry_idx.is_multiple_of(1024)
            && let Some(token) = cancellation
        {
            ensure_not_cancelled(token)?;
        }
        let entry = entry?;
        let file_name = entry.file_name();
        if !Path::new(&file_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case(stem))
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        let candidate = entry.path();
        let Some(ext) = candidate.extension().and_then(|s| s.to_str()) else {
            continue;
        };
        if !numbered && zip_extension(&candidate) {
            if tail.replace(candidate).is_some() {
                return Err(invalid("存在多个同名尾卷，无法确定分卷组。"));
            }
        } else if let Some(number) = part_number(ext, numbered) {
            if numbered
                && all_numbered_parts
                    .insert(number, candidate.clone())
                    .is_some()
            {
                duplicate_all_numbered = true;
            }
            if self_numeric_filter.is_none_or(|(width, has_lz)| {
                numeric_extensions_compatible(width, has_lz, ext.len(), u64::from(number))
            }) && parts.insert(number, candidate).is_some()
            {
                return Err(invalid(format!("卷号 {number} 重复，无法确定分卷顺序。")));
            }
        }
    }
    if other_format
        && !numbered
        && (tail.is_none() || (zip_extension(path) && selected_end.is_none()))
    {
        return Ok(None);
    }
    // Preserve content-based recognition of a standalone ZIP renamed to .zNN.
    if !numbered
        && tail.is_none()
        && (prefix.starts_with(b"PK\x03\x04")
            || prefix.starts_with(b"PK\x05\x06")
            || prefix.starts_with(b"PK\x07\x08"))
        && read_end(path)?
            .as_ref()
            .is_some_and(EndRecord::is_single_disk)
    {
        return Ok(None);
    }
    if !numbered && parts.is_empty() && selected_end.is_none() && zip_extension(path) {
        return Ok(None);
    }
    if numbered
        && !duplicate_all_numbered
        && all_numbered_parts.len() > parts.len()
        && all_numbered_parts.len() > 1
    {
        match validate_volume_parts(&all_numbered_parts, None, stem, true, cancellation) {
            Ok(Some(mixed)) => return Ok(Some(mixed)),
            Err(RecoveryError::Cancelled) => return Err(RecoveryError::Cancelled),
            Ok(None) | Err(_) => {}
        }
    }
    validate_volume_parts(&parts, tail, stem, numbered, cancellation)
}

fn validate_volume_parts(
    parts: &BTreeMap<u32, PathBuf>,
    tail: Option<PathBuf>,
    stem: &str,
    numbered: bool,
    cancellation: Option<&CancellationToken>,
) -> Result<Option<ZipVolumes>, RecoveryError> {
    let tail = if numbered {
        parts
            .last_key_value()
            .map(|(_, path)| path.clone())
            .ok_or_else(|| invalid("缺少尾卷。"))?
    } else {
        tail.ok_or_else(|| invalid(format!("缺少 {stem}.zip 尾卷。")))?
    };
    let mut paths = Vec::new();
    for (index, (number, part)) in parts.iter().enumerate() {
        if let Some(token) = cancellation {
            ensure_not_cancelled(token)?;
        }
        let expected = index as u32 + 1;
        if *number != expected {
            return Err(invalid(format!(
                "缺少卷号 {expected}（{}）。",
                if numbered {
                    format!("{stem}.{expected:03}")
                } else {
                    format!("{stem}.z{expected:02}")
                }
            )));
        }
        paths.push(part.canonicalize()?);
    }
    if let Some(token) = cancellation {
        ensure_not_cancelled(token)?;
    }
    if !numbered {
        paths.push(tail.canonicalize()?);
    } else if paths.len() == 1 && is_complete_single_zip(&paths[0], true)? {
        return Ok(Some(ZipVolumes {
            primary: paths[0].clone(),
            paths,
        }));
    } else if paths.len() > 1 && is_complete_single_zip(&tail, true)? {
        return Err(invalid("尾卷是独立 ZIP，与所选分卷不属于同一组。"));
    }
    let disks = Disks::new(&paths)?;
    // Byte-split ZIPs may split the EOCD or ZIP64 locator across files.
    let end = if numbered {
        let total = *disks.starts.last().unwrap();
        let start = total.saturating_sub(END_SEARCH_SIZE);
        let mut bytes = vec![0; (total - start) as usize];
        disks.read_into(start, &mut bytes)?;
        find_end(&bytes, start)
    } else {
        read_end(&tail)?
    };
    let end = end.ok_or_else(|| invalid("尾卷缺少完整的 ZIP 结束目录；尾卷缺失或已截断。"))?;
    let last_disk = end.locator.as_ref().map_or_else(
        || Ok(u32::from(u16_at(&end.bytes, 4))),
        |locator| {
            u32_at(locator, 16)
                .checked_sub(1)
                .ok_or_else(|| invalid("ZIP64 总卷数无效。"))
        },
    )?;
    if numbered && last_disk != 0 {
        return Err(invalid(
            "数字后缀分卷的目录包含磁盘卷号，不能按连续字节分卷读取。",
        ));
    }
    if !numbered {
        if last_disk == 0 {
            return Err(invalid("尾卷是独立 ZIP，与所选分卷不属于同一组。"));
        }
        if parts.len() < last_disk as usize {
            return Err(invalid(format!(
                "缺少卷号 {}（{stem}.z{:02}）。",
                parts.len() + 1,
                parts.len() + 1
            )));
        }
        if parts.len() != last_disk as usize {
            return Err(invalid("文件数量与尾卷声明的总卷数不一致。"));
        }
    }
    validate_directory(&disks, &end, numbered, last_disk)?;
    let primary = if numbered {
        paths[0].clone()
    } else {
        paths.last().unwrap().clone()
    };
    Ok(Some(ZipVolumes { primary, paths }))
}

struct Disks<'a> {
    paths: &'a [PathBuf],
    starts: Vec<u64>,
}

impl<'a> Disks<'a> {
    fn new(paths: &'a [PathBuf]) -> Result<Self, RecoveryError> {
        let mut starts = vec![0u64];
        for path in paths {
            let length = path.metadata()?.len();
            if length == 0 {
                return Err(invalid(format!("分卷为空：{}", path_for_display(path))));
            }
            starts.push(
                starts
                    .last()
                    .unwrap()
                    .checked_add(length)
                    .ok_or_else(|| invalid("总大小溢出。"))?,
            );
        }
        Ok(Self { paths, starts })
    }

    fn position(&self, disk: u32, offset: u64, numbered: bool) -> Result<u64, RecoveryError> {
        if numbered {
            if disk == 0 && offset <= *self.starts.last().unwrap() {
                return Ok(offset);
            }
        } else if let Some(bounds) = self.starts.get(disk as usize..disk as usize + 2)
            && offset <= bounds[1] - bounds[0]
        {
            return Ok(bounds[0] + offset);
        }
        Err(invalid("目录卷号或偏移超出分卷范围。"))
    }

    fn read<const N: usize>(&self, position: u64) -> Result<[u8; N], RecoveryError> {
        let mut bytes = [0; N];
        self.read_into(position, &mut bytes)?;
        Ok(bytes)
    }

    fn read_into(&self, mut position: u64, bytes: &mut [u8]) -> Result<(), RecoveryError> {
        let mut written = 0;
        for (index, path) in self.paths.iter().enumerate() {
            if position >= self.starts[index + 1] {
                continue;
            }
            let mut file = fs::File::open(path)?;
            file.seek(SeekFrom::Start(position - self.starts[index]))?;
            let count =
                (self.starts[index + 1] - position).min((bytes.len() - written) as u64) as usize;
            file.read_exact(&mut bytes[written..written + count])?;
            written += count;
            position += count as u64;
            if written == bytes.len() {
                return Ok(());
            }
        }
        Err(invalid("目录数据已截断。"))
    }
}

fn validate_directory(
    disks: &Disks<'_>,
    end: &EndRecord,
    numbered: bool,
    last_disk: u32,
) -> Result<(), RecoveryError> {
    let end_position = if numbered {
        end.offset
    } else {
        disks.starts[disks.paths.len() - 1] + end.offset
    };
    let (central_disk, central_offset, central_size, entries, boundary) =
        if let Some(locator) = end.locator {
            let record_disk = u32_at(&locator, 4);
            let record_position = disks.position(record_disk, u64_at(&locator, 8), numbered)?;
            let record = disks.read::<56>(record_position)?;
            let record_size = u64_at(&record, 4);
            if !record.starts_with(b"PK\x06\x06")
                || record_size < 44
                || record_position
                    .checked_add(12)
                    .and_then(|n| n.checked_add(record_size))
                    != end_position.checked_sub(20)
                || u32_at(&record, 16) != record_disk
                || record_disk > last_disk
                || u64_at(&record, 24) > u64_at(&record, 32)
            {
                return Err(invalid("ZIP64 结束目录或定位记录无效。"));
            }
            let classic_disk = u16_at(&end.bytes, 4);
            if classic_disk != u16::MAX && u32::from(classic_disk) != last_disk {
                return Err(invalid("ZIP64 与 ZIP 目录的卷数不一致。"));
            }
            (
                u32_at(&record, 20),
                u64_at(&record, 48),
                u64_at(&record, 40),
                u64_at(&record, 32),
                record_position,
            )
        } else {
            if [4, 6, 8, 10]
                .iter()
                .any(|&at| u16_at(&end.bytes, at) == u16::MAX)
                || [12, 16]
                    .iter()
                    .any(|&at| u32_at(&end.bytes, at) == u32::MAX)
            {
                return Err(invalid("缺少 ZIP64 目录定位记录。"));
            }
            if u16_at(&end.bytes, 8) > u16_at(&end.bytes, 10) {
                return Err(invalid("目录条目数量无效。"));
            }
            (
                u32::from(u16_at(&end.bytes, 6)),
                u64::from(u32_at(&end.bytes, 16)),
                u64::from(u32_at(&end.bytes, 12)),
                u64::from(u16_at(&end.bytes, 10)),
                end_position,
            )
        };
    let central_position = disks.position(central_disk, central_offset, numbered)?;
    if central_position
        .checked_add(central_size)
        .is_none_or(|n| n > boundary)
        || (entries > 0 && central_size < 46)
    {
        return Err(invalid("中央目录大小超出分卷范围或已截断。"));
    }
    if entries > 0 && disks.read::<4>(central_position)? != *b"PK\x01\x02" {
        return Err(invalid("中央目录标识无效，分卷内容不匹配或目录已加密。"));
    }
    let prefix = disks.read::<4>(0)?;
    if ![
        *b"PK\x03\x04",
        *b"PK\x07\x08",
        *b"PK\x30\x30",
        *b"PK\x05\x06",
    ]
    .contains(&prefix)
        && !prefix.starts_with(b"MZ")
    {
        return Err(invalid("首卷缺少 ZIP 文件头，分卷内容不匹配。"));
    }
    Ok(())
}

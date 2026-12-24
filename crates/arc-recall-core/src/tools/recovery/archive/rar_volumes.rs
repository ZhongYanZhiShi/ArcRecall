//! Resolve named RAR volume sets without concatenating their independent headers.
//! Header layouts: https://www.rarlab.com/technote.htm and UnRAR headers.hpp.
use super::*;

pub(super) struct RarVolumes {
    pub primary: PathBuf,
    pub format: ArchiveFormat,
    pub paths: Vec<PathBuf>,
}

#[derive(Default)]
struct VolumeInfo {
    volume: Option<bool>,
    number: Option<u64>,
    first: Option<bool>,
    next: Option<bool>,
    end_header: bool,
    at_eof: bool,
}

enum Naming {
    Part { prefix: String, suffix: String },
    Old { stem: String },
}
impl Naming {
    fn parse(name: &str) -> Option<(Self, u64)> {
        let name = name.to_ascii_lowercase();
        if let Some((prefix, tail)) = name.rsplit_once(".part") {
            let (digits, suffix) = tail.split_once('.')?;
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                return Some((
                    Self::Part {
                        prefix: prefix.into(),
                        suffix: suffix.into(),
                    },
                    digits.parse::<u64>().ok()?.checked_sub(1)?,
                ));
            }
        }
        let (stem, extension) = name.rsplit_once('.')?;
        let index = if extension == "rar" {
            0
        } else {
            old_index(extension)?
        };
        Some((Self::Old { stem: stem.into() }, index))
    }
    fn index(&self, name: &str) -> Option<u64> {
        let name = name.to_ascii_lowercase();
        match self {
            Self::Part { prefix, suffix } => {
                let tail = name.strip_prefix(&format!("{prefix}.part"))?;
                let digits = tail.strip_suffix(&format!(".{suffix}"))?;
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                digits.parse::<u64>().ok()?.checked_sub(1)
            }
            Self::Old { stem } => {
                let extension = name.strip_prefix(&format!("{stem}."))?;
                if extension == "rar" {
                    Some(0)
                } else {
                    old_index(extension)
                }
            }
        }
    }
}
fn old_index(extension: &str) -> Option<u64> {
    let bytes = extension.as_bytes();
    if bytes.len() != 3
        || !(b'r'..=b'z').contains(&bytes[0])
        || !bytes[1..].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    Some(1 + u64::from(bytes[0] - b'r') * 100 + extension[1..].parse::<u64>().ok()?)
}
fn invalid(message: &str) -> RecoveryError {
    RecoveryError::InvalidArchive(format!("RAR 分卷：{message}"))
}

pub(super) fn is_complete_standalone_rar(
    path: &Path,
    cancellation: Option<&CancellationToken>,
) -> Result<bool, RecoveryError> {
    if let Some(token) = cancellation {
        ensure_not_cancelled(token)?;
    }
    let Some(format) = signature(path)? else {
        return Ok(false);
    };
    let info = match inspect_inner(path, format, true, cancellation) {
        Ok(info) => info,
        Err(RecoveryError::Cancelled) => return Err(RecoveryError::Cancelled),
        Err(_) => return Ok(false),
    };
    if is_non_first_split_extension(path) && !info.at_eof {
        return Ok(false);
    }
    Ok(info.volume == Some(false)
        && match format {
            ArchiveFormat::Rar5 => info.end_header && info.next == Some(false),
            ArchiveFormat::Rar3 => {
                info.next != Some(true)
                    && (info.end_header || !has_other_numbered_sibling(path, cancellation)?)
            }
            _ => false,
        })
}

pub(super) fn resolve(
    path: &Path,
    cancellation: Option<&CancellationToken>,
) -> Result<Option<RarVolumes>, RecoveryError> {
    if let Some(token) = cancellation {
        ensure_not_cancelled(token)?;
    }
    let Some(format) = signature(path)? else {
        return Ok(None);
    };
    let Some((naming, _)) = path
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(Naming::parse)
    else {
        return Ok(None);
    };
    let selected = inspect_inner(path, format, false, cancellation)?;
    if selected.volume == Some(false) {
        return Ok(None);
    }
    let mut parts = BTreeMap::new();
    for (count, entry) in fs::read_dir(path.parent().unwrap())?.enumerate() {
        if count.is_multiple_of(1024)
            && let Some(token) = cancellation
        {
            ensure_not_cancelled(token)?;
        }
        if count >= 20_000 {
            return Err(invalid("同级目录条目过多，无法完整检查卷组。"));
        }
        let entry = entry?;
        let Some(index) = entry
            .file_name()
            .to_str()
            .and_then(|name| naming.index(name))
        else {
            continue;
        };
        if index >= 10_000 {
            return Err(invalid("分卷序号超过上限。"));
        }
        if !entry.file_type()?.is_file() {
            return Err(invalid("分卷必须是普通文件。"));
        }
        if parts.insert(index, entry.path().canonicalize()?).is_some() {
            return Err(invalid("存在重复的分卷序号。"));
        }
    }
    let mut paths = Vec::new();
    let last = parts.len().saturating_sub(1);
    for (position, (number, part)) in parts.into_iter().enumerate() {
        if let Some(token) = cancellation {
            ensure_not_cancelled(token)?;
        }
        if number != position as u64 {
            return Err(invalid("缺少首卷或中间分卷，请补齐连续卷组。"));
        }
        if signature(&part)? != Some(format) {
            return Err(invalid("分卷格式不一致或文件头已损坏。"));
        }
        let info = inspect_inner(&part, format, false, cancellation)?;
        if info.volume == Some(false) && (last > 0 || selected.volume == Some(true))
            || info.number.is_some_and(|value| value != number)
            || info.first.is_some_and(|value| value != (position == 0))
        {
            return Err(invalid("卷内编号与文件序号不一致，或混入了其他归档。"));
        }
        if info.next == Some(true) && position == last {
            return Err(invalid("缺少末尾分卷，请补齐卷组。"));
        }
        if info.next == Some(false) && position != last {
            return Err(invalid("结束卷之后存在多余分卷，无法安全确定卷组。"));
        }
        paths.push(part);
    }
    let primary = paths
        .first()
        .cloned()
        .ok_or_else(|| invalid("未找到首卷。"))?;
    Ok(Some(RarVolumes {
        primary,
        format,
        paths,
    }))
}

fn signature(path: &Path) -> Result<Option<ArchiveFormat>, RecoveryError> {
    let mut bytes = [0; 8];
    let length = fs::File::open(path)?.read(&mut bytes)?;
    Ok(if bytes[..length].starts_with(RAR5_SIGNATURE) {
        Some(ArchiveFormat::Rar5)
    } else if bytes[..length].starts_with(RAR3_SIGNATURE) {
        Some(ArchiveFormat::Rar3)
    } else {
        None
    })
}

fn vint(bytes: &[u8], cursor: &mut usize) -> Result<u64, RecoveryError> {
    let mut value = 0u64;
    for shift in (0..70).step_by(7) {
        let byte = *bytes
            .get(*cursor)
            .ok_or_else(|| invalid("文件头整数被截断。"))?;
        *cursor += 1;
        if shift == 63 && byte > 1 {
            return Err(invalid("文件头整数溢出。"));
        }
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(invalid("文件头整数过长。"))
}

fn inspect_inner(
    path: &Path,
    format: ArchiveFormat,
    verify_complete: bool,
    cancellation: Option<&CancellationToken>,
) -> Result<VolumeInfo, RecoveryError> {
    let mut file = fs::File::open(path)?;
    let length = file.metadata()?.len();
    let mut offset = if format == ArchiveFormat::Rar5 { 8 } else { 7 };
    let mut info = VolumeInfo::default();
    let mut header_bytes = 0u64;
    for index in 0usize..100_000 {
        if index.is_multiple_of(256)
            && let Some(token) = cancellation
        {
            ensure_not_cancelled(token)?;
        }
        if offset == length && format == ArchiveFormat::Rar3 && info.volume.is_some() {
            info.at_eof = true;
            return Ok(info);
        }
        if offset >= length {
            return Err(invalid("缺少结束头或文件被截断。"));
        }
        file.seek(SeekFrom::Start(offset))?;
        let (header_size, data_size) = if format == ArchiveFormat::Rar5 {
            let mut checksum = [0; 4];
            file.read_exact(&mut checksum)?;
            let mut encoded_size = Vec::new();
            for _ in 0..3 {
                let mut byte = [0];
                file.read_exact(&mut byte)?;
                encoded_size.push(byte[0]);
                if byte[0] & 0x80 == 0 {
                    break;
                }
            }
            let size = vint(&encoded_size, &mut 0)? as usize;
            if size > 2 * 1024 * 1024 {
                return Err(invalid("文件头超过大小上限。"));
            }
            let mut body = vec![0; size];
            file.read_exact(&mut body)?;
            let mut crc_input = encoded_size.clone();
            crc_input.extend_from_slice(&body);
            if crc32fast::hash(&crc_input) != u32::from_le_bytes(checksum) {
                return Err(invalid("文件头校验失败。"));
            }
            let mut cursor = 0;
            let kind = vint(&body, &mut cursor)?;
            let flags = vint(&body, &mut cursor)?;
            let extra_size = if flags & 1 != 0 {
                vint(&body, &mut cursor)?
            } else {
                0
            };
            let data_size = if flags & 2 != 0 {
                vint(&body, &mut cursor)?
            } else {
                0
            };
            let end = size
                .checked_sub(usize::try_from(extra_size).map_err(|_| invalid("扩展头大小无效。"))?)
                .ok_or_else(|| invalid("扩展头大小无效。"))?;
            let fields = body
                .get(..end)
                .filter(|_| cursor <= end)
                .ok_or_else(|| invalid("文件头边界无效。"))?;
            if kind == 4 {
                if verify_complete {
                    return Err(invalid("加密文件头无法在不提供密码时确认完整性。"));
                }
                return Ok(info);
            } // Encrypted headers: completeness is checked by 7-Zip after supplying a password.
            if kind == 1 {
                let archive_flags = vint(fields, &mut cursor)?;
                info.volume = Some(archive_flags & 1 != 0);
                info.number = Some(if archive_flags & 2 != 0 {
                    vint(fields, &mut cursor)?
                } else {
                    0
                });
                info.first = info.number.map(|number| number == 0);
                if !verify_complete && info.volume == Some(false) {
                    return Ok(info);
                }
            } else if kind == 5 {
                info.end_header = true;
                info.next = Some(vint(fields, &mut cursor)? & 1 != 0);
                let header_size = (4 + encoded_size.len() + size) as u64;
                info.at_eof = offset
                    .checked_add(header_size)
                    .and_then(|v| v.checked_add(data_size))
                    == Some(length);
                return Ok(info);
            }
            ((4 + encoded_size.len() + size) as u64, data_size)
        } else {
            let mut short = [0; 7];
            file.read_exact(&mut short)?;
            let size = u16::from_le_bytes([short[5], short[6]]) as usize;
            if size < 7 {
                return Err(invalid("文件头长度无效。"));
            }
            let mut body = vec![0; size];
            body[..7].copy_from_slice(&short);
            file.read_exact(&mut body[7..])?;
            let flags = u16::from_le_bytes([body[3], body[4]]);
            let kind = body[2];
            // Legacy main headers may contain a separately checksummed comment.
            let checked_end = if kind == 0x73 { size.min(13) } else { size };
            if crc32fast::hash(&body[2..checked_end]) as u16
                != u16::from_le_bytes([body[0], body[1]])
            {
                return Err(invalid("文件头校验失败。"));
            }
            if kind == 0x73 {
                if size < 13 {
                    return Err(invalid("主文件头被截断。"));
                }
                info.volume = Some(flags & 1 != 0);
                // Old RAR versions did not store FIRSTVOLUME; file split flags below cover those.
                if flags & 0x100 != 0 {
                    info.first = Some(true);
                }
                if flags & 0x80 != 0 {
                    if verify_complete {
                        return Err(invalid("加密文件头无法在不提供密码时确认完整性。"));
                    }
                    return Ok(info);
                }
                if !verify_complete && info.volume == Some(false) {
                    return Ok(info);
                }
            }
            if kind == 0x7b {
                info.end_header = true;
                info.next = Some(flags & 1 != 0);
                if flags & 8 != 0 {
                    let start = 7 + if flags & 2 != 0 { 4 } else { 0 };
                    let bytes = body
                        .get(start..start + 2)
                        .ok_or_else(|| invalid("结束头卷号被截断。"))?;
                    info.number = Some(u16::from_le_bytes(bytes.try_into().unwrap()) as u64);
                }
                info.at_eof = offset.checked_add(size as u64) == Some(length);
                return Ok(info);
            }
            let mut data_size = if flags & 0x8000 != 0 {
                u32::from_le_bytes(
                    body.get(7..11)
                        .ok_or_else(|| invalid("数据长度被截断。"))?
                        .try_into()
                        .unwrap(),
                ) as u64
            } else {
                0
            };
            if kind == 0x74 || kind == 0x7a {
                if flags & 0x100 != 0 {
                    data_size |= (u32::from_le_bytes(
                        body.get(32..36)
                            .ok_or_else(|| invalid("大文件长度被截断。"))?
                            .try_into()
                            .unwrap(),
                    ) as u64)
                        << 32;
                }
                if kind == 0x74 {
                    if flags & 1 != 0 {
                        info.first.get_or_insert(false);
                    }
                    info.next = Some(flags & 2 != 0);
                }
            }
            (size as u64, data_size)
        };
        header_bytes += header_size;
        if header_bytes > 64 * 1024 * 1024 {
            return Err(invalid("文件头总大小超过上限。"));
        }
        offset = offset
            .checked_add(header_size)
            .and_then(|v| v.checked_add(data_size))
            .filter(|v| *v <= length)
            .ok_or_else(|| invalid("数据不完整或声明大小无效。"))?;
    }
    Err(invalid("文件头数量超过上限。"))
}

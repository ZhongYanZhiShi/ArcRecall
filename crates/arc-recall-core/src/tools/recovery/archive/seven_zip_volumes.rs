use super::*;

type Candidates = BTreeMap<u64, Vec<PathBuf>>;

// Match the number, including its padding, independently of any suffix.
// Only explicit .7z.NNN names can have extra text after the number.
struct VolumeName<'a> {
    directory: &'a Path,
    prefix: &'a str,
    width: usize,
    index: u64,
    explicit: bool,
}

impl<'a> VolumeName<'a> {
    fn parse(path: &'a Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        let marker = name.to_ascii_lowercase().rfind(".7z.");
        let (start, width, index) = if let Some(marker) = marker {
            let start = marker + 4;
            let width = name[start..].bytes().take_while(u8::is_ascii_digit).count();
            let index = name[start..start + width].parse().ok()?;
            if width < 2 || index == 0 {
                return None;
            }
            (start, width, index)
        } else {
            let (width, index) = parse_numeric_extension(path)?;
            (name.len() - width, width, index)
        };
        Some(Self {
            directory: path.parent()?,
            prefix: &name[..start],
            width,
            index,
            explicit: marker.is_some(),
        })
    }

    fn filename(&self, index: u64) -> String {
        format!("{}{index:0width$}", self.prefix, width = self.width)
    }

    fn missing(&self, candidates: &Candidates, last: u64) -> RecoveryError {
        // Bound the display list even for a huge number in a filename or header.
        let missing = (1..=last)
            .filter(|index| !candidates.contains_key(index))
            .take(super::super::MAX_MISSING_VOLUME_NAMES)
            .map(|index| self.filename(index))
            .collect();
        RecoveryError::MissingSevenZipVolumes {
            primary: candidates
                .get(&1)
                .and_then(|paths| paths.first())
                .cloned()
                .unwrap_or_else(|| self.directory.join(self.filename(1))),
            existing: candidates.values().flatten().cloned().collect(),
            missing,
        }
    }

    fn candidates(
        &self,
        cancellation: Option<&CancellationToken>,
    ) -> Result<Candidates, RecoveryError> {
        let mut candidates = Candidates::new();
        let padded = self.width > decimal_digits(self.index);
        for (position, entry) in fs::read_dir(self.directory)?.enumerate() {
            if position.is_multiple_of(1024)
                && let Some(token) = cancellation
            {
                ensure_not_cancelled(token)?;
            }
            let entry = entry?;
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            let Some(prefix) = name.get(..self.prefix.len()) else {
                continue;
            };
            if prefix != self.prefix && !(cfg!(windows) && prefix.eq_ignore_ascii_case(self.prefix))
            {
                continue;
            }
            // Read the entire digit run, so .0020 can never stand in for .002.
            let rest = &name[prefix.len()..];
            let width = rest.bytes().take_while(u8::is_ascii_digit).count();
            if width >= 2
                && let Ok(index) = rest[..width].parse::<u64>()
                && index > 0
                && numeric_extensions_compatible(self.width, padded, width, index)
                && entry.file_type()?.is_file()
            {
                candidates.entry(index).or_default().push(entry.path());
            }
        }
        Ok(candidates)
    }
}

// An output folder named "data.7z.001" would prevent the user from restoring
// a first part like "data.7z.001.bak" to its standard name.
pub(super) fn output_stem(primary: &Path) -> Option<&str> {
    let name = VolumeName::parse(primary)?;
    if name.explicit && name.index == 1 {
        return name.prefix.strip_suffix('.');
    }
    None
}

fn unique_part(paths: &[PathBuf], index: u64, width: usize) -> Result<&Path, RecoveryError> {
    if let [path] = paths {
        return Ok(path);
    }
    Err(RecoveryError::Message(format!(
        "7z 分卷编号 .{index:0width$} 对应多个文件，无法安全选择：{}。",
        paths
            .iter()
            .map(|path| path_for_display(path))
            .collect::<Vec<_>>()
            .join("、")
    )))
}

fn is_standalone(
    path: &Path,
    cancellation: Option<&CancellationToken>,
) -> Result<bool, RecoveryError> {
    match detect_archive_format(path) {
        Ok(format) => is_confirmed_standalone_file(path, format, cancellation),
        Err(RecoveryError::UnsupportedFormat) => Ok(false),
        Err(error) => Err(error),
    }
}

pub(super) fn resolve(
    selected: &Path,
    cancellation: Option<&CancellationToken>,
) -> Result<Option<NamedArchive>, RecoveryError> {
    let Some(mut name) = VolumeName::parse(selected) else {
        return Ok(None);
    };
    // A bare number may be an independent archive or a member of another format.
    // Avoid scanning the directory unless there is evidence of a partial 7z.
    let bare_header = if !name.explicit {
        let first = name.directory.join(name.filename(1));
        if !first.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
            return Ok(None);
        }
        let Some(header) = read_seven_zip_start_header(&first)? else {
            return Ok(None);
        };
        if header.declared_end()? <= first.metadata()?.len() {
            return Ok(None);
        }
        Some(header)
    } else {
        None
    };
    let mut candidates = name.candidates(cancellation)?;
    let Some(first) = candidates.get(&1) else {
        if !name.explicit || name.index == 1 || is_standalone(selected, cancellation)? {
            return Ok(None);
        }
        if name.width == decimal_digits(name.index) {
            name.width = 3;
        }
        return Err(name.missing(
            &candidates,
            *candidates.keys().next_back().unwrap_or(&name.index),
        ));
    };
    let primary = unique_part(first, 1, name.width)?.canonicalize()?;
    // At .1000 the selected extension no longer tells us the original padding.
    // Use the first volume to exclude other sequences such as .0002 or .02.
    if name.width == decimal_digits(name.index)
        && let Some(first_name) = VolumeName::parse(&primary)
    {
        name.width = first_name.width;
        candidates.retain(|index, paths| {
            let width = name.width.max(decimal_digits(*index));
            paths.retain(|path| VolumeName::parse(path).is_some_and(|part| part.width == width));
            !paths.is_empty()
        });
    }
    let header = match bare_header {
        Some(header) => Some(header),
        None => read_seven_zip_start_header(&primary)?,
    };
    let Some(header) = header else {
        if name.explicit && name.index > 1 && !is_standalone(selected, cancellation)? {
            return Err(RecoveryError::Message(format!(
                "无法读取 7z 首卷的有效归档头，请检查 {} 是否完整。",
                path_for_display(&primary)
            )));
        }
        return Ok(None);
    };
    let first_size = primary.metadata()?.len();
    if first_size < SEVEN_ZIP_START_HEADER_SIZE as u64 {
        return Err(RecoveryError::Message(format!(
            "读取期间 7z 首卷长度发生变化，请检查 {}。",
            path_for_display(&primary)
        )));
    }
    let declared_end = header.declared_end()?;
    if declared_end <= first_size || (!name.explicit && candidates.len() == 1) {
        return Ok(None);
    }

    let mut paths = vec![primary.clone()];
    let mut total = first_size;
    let mut short_part = None;
    let expected_count = declared_end.div_ceil(first_size);
    while total < declared_end {
        if let Some(token) = cancellation {
            ensure_not_cancelled(token)?;
        }
        let index = paths.len() as u64 + 1;
        let Some(matches) = candidates.get(&index) else {
            // A short final part with too few bytes is likely truncated.
            // Do not ask the user to find a fictitious next volume.
            if index > expected_count
                && let Some(part) = short_part
            {
                return Err(RecoveryError::Message(format!(
                    "7z 分卷总长度不足，请检查 {} 是否下载完整。",
                    path_for_display(part)
                )));
            }
            let last = if short_part.is_none() {
                expected_count.max(index)
            } else {
                index
            };
            return Err(name.missing(&candidates, last));
        };
        let part = unique_part(matches, index, name.width)?;
        let size = part.metadata()?.len();
        if size < first_size {
            short_part.get_or_insert(part);
        }
        total = total
            .checked_add(size)
            .ok_or_else(|| RecoveryError::Message("7z 分卷总大小超出支持范围。".into()))?;
        if total > declared_end {
            return Err(RecoveryError::Message(format!(
                "标准 7z 分卷 {} 超出了起始头声明的归档总大小。",
                path_for_display(part)
            )));
        }
        paths.push(part.canonicalize()?);
    }
    // A leftover file past the declared archive end is never part of this set.
    if !paths.contains(&selected.canonicalize()?) {
        return Ok(None);
    }
    validate_seven_zip_next_header_crc(&paths, &header, cancellation)?;
    Ok(Some(NamedArchive {
        primary,
        format: ArchiveFormat::SevenZip,
        paths,
    }))
}

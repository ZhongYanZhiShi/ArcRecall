use super::CancellationToken;
use std::io::{BufRead, Read};

pub(super) enum ListingUse<'a> {
    Preview(&'a CancellationToken),
    ExtractionBudget,
}

#[derive(Default)]
pub(super) struct ListedEntry {
    pub path: String,
    pub size: Option<u64>,
    pub directory: bool,
    pub encrypted: bool,
    pub link: bool,
}

impl ListedEntry {
    fn has_content(&self) -> bool {
        !self.path.is_empty() || self.size.is_some()
    }
}

/// Read the member section of `7z l -slt`. Only one entry is held at a time.
/// Budget accounting accepts tightly packed listings and counts every declared
/// size. The index needs unambiguous member names for selective extraction.
pub(super) fn read_entries(
    mut reader: impl BufRead,
    usage: ListingUse<'_>,
    mut visit: impl FnMut(ListedEntry) -> Result<(), String>,
) -> Result<(), String> {
    const MAX_INDEX_LINE: u64 = 65536;
    let mut line = String::new();
    let mut in_entries = false;
    let mut entry = ListedEntry::default();
    loop {
        line.clear();
        let read = match usage {
            ListingUse::Preview(token) => {
                if token.is_cancelled() {
                    return Err("读取目录已取消。".into());
                }
                let length = Read::take(&mut reader, MAX_INDEX_LINE + 1)
                    .read_line(&mut line)
                    .map_err(|e| e.to_string())?;
                if length as u64 > MAX_INDEX_LINE {
                    return Err("归档目录包含过长的条目，无法可靠读取。".into());
                }
                length
            }
            ListingUse::ExtractionBudget => {
                reader.read_line(&mut line).map_err(|e| e.to_string())?
            }
        };
        let value = match usage {
            ListingUse::Preview(_) => line.trim_end_matches(['\r', '\n']),
            ListingUse::ExtractionBudget => line.trim(),
        };
        if value == "----------" {
            in_entries = true;
            continue;
        }
        if read == 0 && !in_entries {
            return Err("7-Zip 未返回可验证的归档条目清单。".into());
        }
        if !in_entries {
            continue;
        }
        if value.is_empty() {
            if entry.has_content() {
                visit(std::mem::take(&mut entry))?;
            }
            if read == 0 {
                return Ok(());
            }
        } else if let Some(path) = value.strip_prefix("Path = ") {
            match usage {
                ListingUse::Preview(_) if !entry.path.is_empty() => {
                    return Err("归档目录条目存在歧义，无法可靠读取。".into());
                }
                ListingUse::ExtractionBudget if entry.has_content() => {
                    visit(std::mem::take(&mut entry))?;
                }
                _ => {}
            }
            path.clone_into(&mut entry.path);
        } else if let Some(raw) = value.strip_prefix("Size = ") {
            entry.size = Some(match usage {
                ListingUse::Preview(_) => raw.parse().map_err(|_| "无效的目录大小。")?,
                ListingUse::ExtractionBudget => {
                    let size = raw
                        .trim()
                        .parse()
                        .map_err(|_| "7-Zip 返回了无法解析的归档展开大小。")?;
                    entry.size.unwrap_or(0).saturating_add(size)
                }
            });
        } else if let Some(attributes) = value.strip_prefix("Attributes = ") {
            entry.directory |= attributes.starts_with('D');
            entry.link |= attributes.split_whitespace().any(|a| a.starts_with('l'));
        } else if value == "Folder = +" {
            entry.directory = true;
        } else if value == "Encrypted = +" {
            entry.encrypted = true;
        } else if ["Symbolic Link = ", "Hard Link = ", "Copy Link = "]
            .iter()
            .any(|prefix| {
                value
                    .strip_prefix(prefix)
                    .is_some_and(|target| !target.is_empty())
            })
        {
            entry.link = true;
        }
    }
}

#[cfg(test)]
pub(super) const UNNAMED_STREAM_LISTING: &str =
    "Type = xz\n\n----------\nSize = 2048\nPacked Size = 100\n";

use super::seven_zip_listing::{ListingUse, read_entries};
use super::{CancellationToken, ProcessRequest, run_process};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

const MAX_LISTING_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 1_000_000;
const MAX_SELECTION: usize = 100_000;

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivePreviewEntry {
    pub path: String,
    pub size: u64,
    pub directory: bool,
    pub encrypted: bool,
    pub link: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivePreview {
    pub entries: Vec<ArchivePreviewEntry>,
    pub total_entries: usize,
    pub total_bytes: u64,
    /// Bytes consumed by temporary split/LZ4 preparation while building the preview.
    #[serde(skip)]
    pub prepared_bytes: u64,
    /// Effective archive byte size used for expansion-ratio checks (decoded inner
    /// archive size for LZ4 wrappers, matching recovery and selective extraction).
    #[serde(skip)]
    pub effective_archive_bytes: u64,
    /// An incomplete index is never published.
    pub truncated: bool,
    pub matched_count: usize,
    pub selection_error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ArchivePreviewQuery {
    pub text: String,
    pub kind: PreviewKind,
    pub extension: String,
    pub skip: u32,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreviewKind {
    #[default]
    All,
    Files,
    Directories,
}

/// Immutable disk-backed directory. Each query owns its connection; dropping
/// the last owner deletes the index. Passwords are never stored in it.
pub struct ArchivePreviewIndex {
    directory: tempfile::TempDir,
    total_entries: usize,
    total_bytes: u64,
    prepared_bytes: u64,
    effective_archive_bytes: u64,
    selection_error: Option<String>,
    matched_count: Mutex<Option<(PreviewFilter, usize)>>,
}

impl ArchivePreviewIndex {
    pub fn build(
        path: &Path,
        password: Option<&str>,
        seven_zip: &Path,
        workspace: &Path,
        cancellation: &CancellationToken,
    ) -> Result<Self, String> {
        Self::build_with_limits(
            path,
            password,
            seven_zip,
            workspace,
            cancellation,
            &crate::settings::ExtractionLimits::default(),
        )
    }

    pub fn build_with_limits(
        path: &Path,
        password: Option<&str>,
        seven_zip: &Path,
        workspace: &Path,
        cancellation: &CancellationToken,
        limits: &crate::settings::ExtractionLimits,
    ) -> Result<Self, String> {
        let budget = super::recovery::TaskDiskBudget::new(
            u64::from(limits.max_gib) * 1024 * 1024 * 1024,
            u64::from(limits.max_entries),
        );
        Self::build_with_budget(path, password, seven_zip, workspace, cancellation, &budget)
    }

    pub(super) fn build_with_budget(
        path: &Path,
        password: Option<&str>,
        seven_zip: &Path,
        workspace: &Path,
        cancellation: &CancellationToken,
        budget: &super::recovery::TaskDiskBudget,
    ) -> Result<Self, String> {
        let (analysis, mut explicit_type) = {
            let _stem_cache = super::ScopedStemGroupCache::enter();
            let analysis = super::recovery::analyze_archive_cancellable(path, Some(cancellation))
                .map_err(|e| e.to_string())?;
            let explicit_type = analysis
                .seven_zip_single_volume_type_arg_cancellable(Some(cancellation))
                .map_err(|e| e.to_string())?;
            (analysis, explicit_type)
        };
        let directory = tempfile::Builder::new()
            .prefix("archive-index-")
            .tempdir_in(workspace)
            .map_err(|e| e.to_string())?;
        let budget_before = budget.remaining().0;
        let materialized = super::recovery::materialize_split_archive(
            &analysis,
            directory.path(),
            cancellation,
            budget,
        )
        .map_err(|e| e.to_string())?;
        let mut archive_path = materialized
            .as_ref()
            .map(|m| m.primary_path().to_path_buf())
            .unwrap_or_else(|| PathBuf::from(&analysis.archive_path));
        let mut effective_archive_bytes = analysis.file_size;
        let mut lz4_temp = None;
        if super::recovery::is_lz4_frame(&archive_path).map_err(|e| e.to_string())? {
            let decoded = super::recovery::materialize_lz4_archive(
                &archive_path,
                analysis.format,
                directory.path(),
                cancellation,
                budget,
            )
            .map_err(|e| e.to_string())?
            .ok_or("无法准备内部归档。")?;
            effective_archive_bytes = fs::metadata(&decoded).map_err(|e| e.to_string())?.len();
            lz4_temp = Some(decoded.clone());
            archive_path = decoded;
            explicit_type = Some(analysis.format.seven_zip_type_arg());
        }
        let prepared_bytes = budget_before.saturating_sub(budget.remaining().0);
        Self::build_from_prepared_in_dir(
            directory,
            &archive_path,
            analysis.format,
            explicit_type,
            password,
            seven_zip,
            cancellation,
            prepared_bytes,
            effective_archive_bytes,
            materialized,
            lz4_temp,
        )
    }

    pub(super) fn build_prepared(
        archive_path: &Path,
        format: super::ArchiveFormat,
        explicit_type: Option<&str>,
        password: Option<&str>,
        seven_zip: &Path,
        workspace: &Path,
        cancellation: &CancellationToken,
    ) -> Result<Self, String> {
        let directory = tempfile::Builder::new()
            .prefix("archive-index-")
            .tempdir_in(workspace)
            .map_err(|e| e.to_string())?;
        Self::build_from_prepared_in_dir(
            directory,
            archive_path,
            format,
            explicit_type,
            password,
            seven_zip,
            cancellation,
            0,
            0,
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build_from_prepared_in_dir(
        directory: tempfile::TempDir,
        archive_path: &Path,
        format: super::ArchiveFormat,
        explicit_type: Option<&str>,
        password: Option<&str>,
        seven_zip: &Path,
        cancellation: &CancellationToken,
        prepared_bytes: u64,
        effective_archive_bytes: u64,
        materialized: Option<super::recovery::SplitArchiveMaterialization>,
        lz4_temp: Option<PathBuf>,
    ) -> Result<Self, String> {
        let listing_path = directory.path().join("listing.txt");
        let mut request = ProcessRequest::new(seven_zip);
        request.current_dir = seven_zip.parent().map(Path::to_path_buf);
        request.timeout = Duration::from_secs(10 * 60);
        request.max_output_bytes = 64 * 1024;
        request.stdout_file = Some((listing_path.clone(), MAX_LISTING_BYTES));
        request.args = vec![
            "l".into(),
            "-slt".into(),
            "-sccUTF-8".into(),
            "-bd".into(),
            "-y".into(),
        ];
        if let Some(type_arg) = explicit_type {
            request.args.push(type_arg.into());
        }
        request.args.extend([
            OsString::from(format!("-p{}", password.unwrap_or("__arcrecall_preview__"))),
            "--".into(),
            archive_path.as_os_str().to_owned(),
        ]);
        let output = run_process(&request, Some(cancellation))
            .map_err(|e| format!("无法读取归档目录：{e}"))?;
        drop(materialized);
        if let Some(temp) = lz4_temp {
            let _ = fs::remove_file(temp);
        }
        if !output.success {
            return Err("无法读取目录：请检查分卷是否齐全；加密目录需要正确的已知密码。".into());
        }
        if output.stdout_truncated || output.stderr_truncated {
            return Err("归档目录超过读取上限（目录最多 512 MiB），未生成不完整预览。".into());
        }
        let reader = BufReader::new(fs::File::open(&listing_path).map_err(|e| e.to_string())?);
        let unnamed_stream = matches!(
            format,
            super::ArchiveFormat::Gzip | super::ArchiveFormat::Xz
        );
        let mut index =
            Self::from_listing_with_stream(reader, directory, cancellation, unnamed_stream)?;
        index.prepared_bytes = prepared_bytes;
        index.effective_archive_bytes = effective_archive_bytes;
        fs::remove_file(listing_path).map_err(|e| e.to_string())?;
        Ok(index)
    }

    #[cfg(test)]
    fn from_listing(
        reader: impl BufRead,
        directory: tempfile::TempDir,
        cancellation: &CancellationToken,
    ) -> Result<Self, String> {
        Self::from_listing_with_stream(reader, directory, cancellation, false)
    }

    fn from_listing_with_stream(
        reader: impl BufRead,
        directory: tempfile::TempDir,
        cancellation: &CancellationToken,
        unnamed_stream: bool,
    ) -> Result<Self, String> {
        let mut db =
            Connection::open(directory.path().join("entries.db")).map_err(|e| e.to_string())?;
        db.execute_batch("PRAGMA journal_mode=OFF; PRAGMA temp_store=FILE;
            CREATE TABLE entries(id INTEGER PRIMARY KEY, path TEXT NOT NULL, normalized TEXT NOT NULL,
            size INTEGER NOT NULL, directory INTEGER NOT NULL, encrypted INTEGER NOT NULL, link INTEGER NOT NULL, extension TEXT NOT NULL);") .map_err(|e| e.to_string())?;
        let tx = db.transaction().map_err(|e| e.to_string())?;
        let mut insert = tx.prepare("INSERT INTO entries(path,normalized,size,directory,encrypted,link,extension) VALUES (?1,?2,?3,?4,?5,?6,?7)").map_err(|e| e.to_string())?;
        let (mut total_entries, mut total_bytes) = (0usize, 0u64);
        let mut selection_error = None;
        read_entries(reader, ListingUse::Preview(cancellation), |mut entry| {
            if entry.path.is_empty() {
                if !unnamed_stream {
                    return Err("目录条目缺少路径，无法可靠读取。".into());
                }
                entry.path = "未命名数据流".into();
                selection_error = Some("此数据流未保存文件名，请使用整包解压。".into());
            }
            let size = entry.size.unwrap_or(0);
            total_entries += 1;
            if total_entries > MAX_ENTRIES {
                return Err("归档超过 100 万项索引上限，未生成不完整预览。".into());
            }
            if size > i64::MAX as u64 {
                return Err("无效的条目大小。".into());
            }
            if !entry.directory {
                total_bytes = total_bytes.checked_add(size).ok_or("归档声明大小溢出。")?;
            }
            if entry.link || !safe_member(&entry.path) {
                selection_error = Some("归档包含链接或不安全路径，无法选择性解压。".into());
            }
            let normalized = entry.path.replace('\\', "/").to_lowercase();
            let name = normalized.rsplit('/').next().unwrap_or("");
            let extension = if entry.directory {
                ""
            } else {
                name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("")
            };
            insert
                .execute(params![
                    entry.path,
                    normalized,
                    size,
                    entry.directory,
                    entry.encrypted,
                    entry.link,
                    extension
                ])
                .map_err(|e| e.to_string())?;
            Ok(())
        })?;
        drop(insert);
        tx.execute_batch("CREATE INDEX entry_path ON entries(path); CREATE INDEX entry_normalized ON entries(normalized); CREATE INDEX entry_extension ON entries(extension,directory,id);").map_err(|e| e.to_string())?;
        let duplicate: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM entries GROUP BY normalized HAVING count(*)>1)",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        if duplicate {
            selection_error = Some("归档包含重名路径，无法可靠选择条目，请使用整包解压。".into());
        }
        tx.commit().map_err(|e| e.to_string())?;
        drop(db);
        Ok(Self {
            directory,
            total_entries,
            total_bytes,
            prepared_bytes: 0,
            effective_archive_bytes: 0,
            selection_error,
            matched_count: Mutex::new(None),
        })
    }

    fn connection(&self) -> Result<Connection, String> {
        Connection::open_with_flags(
            self.directory.path().join("entries.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|e| e.to_string())
    }

    pub fn query(&self, query: &ArchivePreviewQuery) -> Result<ArchivePreview, String> {
        let filter = query.filter()?;
        let db = self.connection()?;
        let cached = self
            .matched_count
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()
            .filter(|(key, _)| key == &filter)
            .map(|(_, count)| *count);
        let matched_count = if filter.is_empty() {
            self.total_entries
        } else if let Some(count) = cached {
            count
        } else {
            let count = db
                .query_row(
                    &format!("SELECT count(*) FROM entries WHERE {}", filter.clause),
                    rusqlite::params_from_iter(&filter.values),
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            // The immutable index needs no invalidation. Retain only the latest
            // filter so arbitrary search strings cannot grow this cache.
            *self.matched_count.lock().unwrap_or_else(|p| p.into_inner()) =
                Some((filter.clone(), count));
            count
        };
        let mut values = filter.values.clone();
        values.push(i64::from(query.skip).into());
        let sql = if filter.is_empty() {
            // IDs are contiguous from 1: the immutable index only inserts rows.
            "SELECT path,size,directory,encrypted,link FROM entries WHERE id>?1 ORDER BY id LIMIT 100".to_owned()
        } else {
            format!(
                "SELECT path,size,directory,encrypted,link FROM entries WHERE {} ORDER BY id LIMIT 100 OFFSET ?{}",
                filter.clause,
                values.len()
            )
        };
        let mut statement = db.prepare(&sql).map_err(|e| e.to_string())?;
        let entries = statement
            .query_map(rusqlite::params_from_iter(&values), read_entry)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(ArchivePreview {
            entries,
            total_entries: self.total_entries,
            total_bytes: self.total_bytes,
            prepared_bytes: self.prepared_bytes,
            effective_archive_bytes: self.effective_archive_bytes,
            truncated: false,
            matched_count,
            selection_error: self.selection_error.clone(),
        })
    }

    pub fn matching_paths(&self, query: &ArchivePreviewQuery) -> Result<Vec<String>, String> {
        if let Some(error) = &self.selection_error {
            return Err(error.clone());
        }
        let filter = query.filter()?;
        let db = self.connection()?;
        let mut statement = db
            .prepare(&format!(
                "SELECT path FROM entries WHERE {} ORDER BY id LIMIT {}",
                filter.clause,
                MAX_SELECTION + 1
            ))
            .map_err(|e| e.to_string())?;
        let paths = statement
            .query_map(rusqlite::params_from_iter(&filter.values), |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        if paths.len() > MAX_SELECTION {
            return Err("匹配项超过单次提取的 10 万项上限，请缩小筛选范围。".into());
        }
        Ok(paths)
    }

    /// Validate the entire index, then expand directory selections with indexed
    /// range queries that preserve subtree boundaries.
    pub(crate) fn select(&self, paths: &[String]) -> Result<Vec<ArchivePreviewEntry>, String> {
        if let Some(error) = &self.selection_error {
            return Err(error.clone());
        }
        if paths.is_empty() || paths.len() > MAX_SELECTION {
            return Err("请选择 1–100000 个条目。".into());
        }
        let mut db = self.connection()?;
        db.execute_batch(
            "PRAGMA temp_store=FILE; CREATE TEMP TABLE chosen(id INTEGER PRIMARY KEY);",
        )
        .map_err(|e| e.to_string())?;
        let tx = db.transaction().map_err(|e| e.to_string())?;
        for path in paths {
            let (id, directory, normalized): (i64, bool, String) = tx
                .query_row(
                    "SELECT id,directory,normalized FROM entries WHERE path=?1",
                    [path],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .map_err(|_| "所选条目已不存在，请重新读取归档目录。")?;
            tx.execute("INSERT OR IGNORE INTO chosen VALUES (?1)", [id])
                .map_err(|e| e.to_string())?;
            if directory {
                tx.execute("INSERT OR IGNORE INTO chosen SELECT id FROM entries WHERE normalized>=?1 AND normalized<?2", params![format!("{normalized}/"),format!("{normalized}0")]).map_err(|e| e.to_string())?;
            }
        }
        let count: usize = tx
            .query_row("SELECT count(*) FROM chosen", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if count > MAX_SELECTION {
            return Err("所选目录展开后超过单次提取的 10 万项上限，请缩小选择范围。".into());
        }
        let mut statement = tx.prepare("SELECT path,size,directory,encrypted,link FROM entries JOIN chosen USING(id) ORDER BY id").map_err(|e| e.to_string())?;
        statement
            .query_map([], read_entry)
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }
}

#[derive(Clone, PartialEq)]
struct PreviewFilter {
    clause: String,
    values: Vec<rusqlite::types::Value>,
}
impl PreviewFilter {
    fn is_empty(&self) -> bool {
        self.clause == "1"
    }
}
impl ArchivePreviewQuery {
    fn filter(&self) -> Result<PreviewFilter, String> {
        if self.text.len() > 4096 || self.extension.len() > 128 {
            return Err("搜索条件过长。".into());
        }
        let text = self.text.replace('\\', "/").to_lowercase();
        let extension = self.extension.trim().trim_start_matches('.').to_lowercase();
        let mut clauses = Vec::new();
        let mut values = Vec::new();
        if !text.is_empty() {
            values.push(text.into());
            clauses.push(format!("instr(normalized,?{})>0", values.len()));
        }
        match self.kind {
            PreviewKind::All => {}
            PreviewKind::Files => clauses.push("directory=0".into()),
            PreviewKind::Directories => clauses.push("directory=1".into()),
        }
        if !extension.is_empty() {
            values.push(extension.into());
            clauses.push(format!("directory=0 AND extension=?{}", values.len()));
        }
        Ok(PreviewFilter {
            clause: if clauses.is_empty() {
                "1".into()
            } else {
                clauses.join(" AND ")
            },
            values,
        })
    }
}
fn read_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<ArchivePreviewEntry> {
    Ok(ArchivePreviewEntry {
        path: row.get(0)?,
        size: row.get(1)?,
        directory: row.get(2)?,
        encrypted: row.get(3)?,
        link: row.get(4)?,
    })
}
fn safe_member(path: &str) -> bool {
    !path.is_empty()
        && !path.chars().any(char::is_control)
        && !path.contains(':')
        && !path.contains(['*', '?', '<', '>', '"', '|'])
        && !path.starts_with(['/', '\\'])
        && path.split(['/', '\\']).all(|part| {
            let stem = part.split('.').next().unwrap_or("").to_ascii_uppercase();
            let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.len() == 4
                    && stem.as_bytes()[3].is_ascii_digit();
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.ends_with(['.', ' '])
                && !reserved
        })
}

/// One-shot summary for space preflight. Interactive callers retain the index.
pub fn preview_archive(
    path: &Path,
    password: Option<&str>,
    seven_zip: &Path,
    cancellation: &CancellationToken,
) -> Result<ArchivePreview, String> {
    preview_archive_with_limits(
        path,
        password,
        seven_zip,
        cancellation,
        &crate::settings::ExtractionLimits::default(),
    )
}

pub fn preview_archive_with_limits(
    path: &Path,
    password: Option<&str>,
    seven_zip: &Path,
    cancellation: &CancellationToken,
    limits: &crate::settings::ExtractionLimits,
) -> Result<ArchivePreview, String> {
    ArchivePreviewIndex::build_with_limits(
        path,
        password,
        seven_zip,
        &std::env::temp_dir(),
        cancellation,
        limits,
    )?
    .query(&ArchivePreviewQuery::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unnamed_streams_are_visible_but_not_selectable_and_empty_link_fields_are_plain_files() {
        let listing = ArchivePreviewIndex::from_listing_with_stream(
            crate::tools::seven_zip_listing::UNNAMED_STREAM_LISTING.as_bytes(),
            tempfile::tempdir().unwrap(),
            &CancellationToken::default(),
            true,
        )
        .unwrap();
        let page = listing.query(&ArchivePreviewQuery::default()).unwrap();
        assert_eq!(page.total_entries, 1);
        assert_eq!(page.total_bytes, 2048);
        assert!(page.selection_error.is_some());
        let plain =
            index("Path = 资料.txt\nSize = 1\nSymbolic Link = \nHard Link = \nCopy Link = \n");
        assert_eq!(plain.select(&["资料.txt".into()]).unwrap().len(), 1);
    }
    fn index(body: &str) -> ArchivePreviewIndex {
        ArchivePreviewIndex::from_listing(
            format!("Path = 归档.zip\r\n\r\n----------\r\n{body}").as_bytes(),
            tempfile::tempdir().unwrap(),
            &CancellationToken::default(),
        )
        .unwrap()
    }
    #[test]
    fn full_index_search_and_selection_cross_old_preview_limit() {
        let mut body = String::from("Path = [测试分组] 中文目录\nFolder = +\nSize = 0\n\n");
        for n in 0..6005 {
            body.push_str(&format!(
                "Path = [测试分组] 中文目录/文件{n:05}.TXT\nSize = 1\nEncrypted = +\n\n"
            ));
        }
        body.push_str("Path = [测试分组] 中文目录-其他/图片.png\nSize = 9\n\n");
        let index = index(&body);
        let first = index.query(&ArchivePreviewQuery::default()).unwrap();
        assert_eq!(first.entries.len(), 100);
        assert_eq!(first.total_entries, 6007);
        assert_eq!(first.total_bytes, 6014);
        let q = ArchivePreviewQuery {
            text: "文件06004".into(),
            extension: ".txt".into(),
            kind: PreviewKind::Files,
            ..Default::default()
        };
        let last = index.query(&q).unwrap();
        assert_eq!(last.matched_count, 1);
        assert!(last.entries[0].encrypted);
        assert_eq!(index.matching_paths(&q).unwrap().len(), 1);
        assert_eq!(
            index.select(&["[测试分组] 中文目录".into()]).unwrap().len(),
            6006
        );
        assert!(index.select(&["不存在.txt".into()]).is_err());
        assert_eq!(
            index
                .query(&ArchivePreviewQuery {
                    skip: 6000,
                    ..Default::default()
                })
                .unwrap()
                .entries
                .len(),
            7
        );
    }
    #[test]
    fn dangerous_entries_outside_current_page_block_selection() {
        for tail in [
            "Path = ../外部.txt\nSize = 1",
            "Path = 文件00000.TXT\nSize = 1",
            "Path = 链接\nSymbolic Link = 外部",
        ] {
            let mut body = String::new();
            for n in 0..5001 {
                body.push_str(&format!("Path = 文件{n:05}.txt\nSize = 1\n\n"));
            }
            body.push_str(tail);
            let index = index(&body);
            assert!(
                index
                    .query(&ArchivePreviewQuery::default())
                    .unwrap()
                    .selection_error
                    .is_some()
            );
            assert!(index.select(&["文件00000.txt".into()]).is_err());
        }
    }
    #[test]
    fn literal_search_and_temp_index_cleanup() {
        let index = index("Path = 资料_100%.txt\nSize = 2\n\nPath = 资料_other.txt\nSize = 3\n");
        assert_eq!(
            index
                .query(&ArchivePreviewQuery {
                    text: "100%".into(),
                    ..Default::default()
                })
                .unwrap()
                .matched_count,
            1
        );
        let directory = index.directory.path().to_path_buf();
        drop(index);
        assert!(!directory.exists());
    }

    #[test]
    fn indexed_filters_preserve_page_order_counts_and_literal_search() {
        let mut body = String::from("Path = 中文目录\nFolder = +\nSize = 0\n\n");
        for i in 0..305 {
            body.push_str(&format!(
                "Path = 中文目录/资料_{i:04}.{}\nSize = 1\n\n",
                if i % 2 == 0 { "TXT" } else { "png" }
            ));
        }
        let index = index(&body);
        let mut q = ArchivePreviewQuery {
            extension: " .TXT ".into(),
            ..Default::default()
        };
        let first = index.query(&q).unwrap();
        q.skip = 100;
        let second = index.query(&q).unwrap();
        assert_eq!((first.matched_count, second.matched_count), (153, 153));
        assert_eq!(second.entries[0].path, "中文目录/资料_0200.TXT");
        q.text = "资料_030".into();
        q.skip = 0;
        assert_eq!(index.query(&q).unwrap().matched_count, 3);
        assert_eq!(index.matching_paths(&q).unwrap().len(), 3);
        q.kind = PreviewKind::Directories;
        assert_eq!(index.query(&q).unwrap().matched_count, 0);
        assert_eq!(
            index
                .query(&ArchivePreviewQuery {
                    kind: PreviewKind::Directories,
                    ..Default::default()
                })
                .unwrap()
                .matched_count,
            1
        );
        let filter = ArchivePreviewQuery {
            extension: "txt".into(),
            ..Default::default()
        }
        .filter()
        .unwrap();
        let db = index.connection().unwrap();
        let mut stmt = db
            .prepare(&format!(
                "EXPLAIN QUERY PLAN SELECT path FROM entries WHERE {} ORDER BY id",
                filter.clause
            ))
            .unwrap();
        let plan = stmt
            .query_map(rusqlite::params_from_iter(&filter.values), |r| {
                r.get::<_, String>(3)
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
            .join(" ");
        assert!(
            plan.contains("SEARCH entries USING INDEX entry_extension"),
            "{plan}"
        );
    }

    #[test]
    fn malformed_or_cancelled_listing_never_publishes_partial_results() {
        for text in [
            "invalid",
            "\n----------\nPath = 文件\nSize = invalid\n",
            "\n----------\nPath = one\nPath = two\n",
        ] {
            assert!(
                ArchivePreviewIndex::from_listing(
                    text.as_bytes(),
                    tempfile::tempdir().unwrap(),
                    &CancellationToken::default()
                )
                .is_err()
            );
        }
        let token = CancellationToken::default();
        token.cancel();
        assert!(
            ArchivePreviewIndex::from_listing(
                "\n----------\n".as_bytes(),
                tempfile::tempdir().unwrap(),
                &token
            )
            .is_err()
        );
    }

    #[test]
    fn selected_paths_reject_escape_and_line_injection_but_allow_literal_prefixes() {
        for path in [
            "../outside",
            "C:/outside",
            "/outside",
            "folder\nextra",
            "folder/../file",
            "folder/file.",
        ] {
            assert!(!safe_member(path));
        }
        assert!(safe_member("[测试分组] 中文目录/资料.txt"));
        let listing = index("Path = @literal.txt\nSize = 1\n");
        assert_eq!(listing.select(&["@literal.txt".into()]).unwrap().len(), 1);
    }
}

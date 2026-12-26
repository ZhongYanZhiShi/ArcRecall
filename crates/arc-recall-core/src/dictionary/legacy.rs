//! One-time retirement of the metadata from the old dictionary layout.
use rusqlite::Connection;

use super::DictionaryError;

/// The preset and record files have independent schemas. Upgrade each once
/// rather than scanning task history on every open.
pub(crate) fn migrate_options(db: &Connection, cleanup: &str) -> Result<(), String> {
    let version: i64 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if version != 0 {
        return Ok(());
    }
    let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
    tx.execute(cleanup, []).map_err(|e| e.to_string())?;
    tx.pragma_update(None, "user_version", 1)
        .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

/// Entries and their success counts already live in dictionary_candidates.
pub(super) fn remove_group_tables(db: &Connection) -> Result<(), DictionaryError> {
    let tx = db.unchecked_transaction()?;
    tx.execute_batch(
        "DROP TABLE IF EXISTS main.dictionary_group_members;
         DROP TABLE IF EXISTS main.dictionary_groups;",
    )?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DictionaryCandidateStore;

    const OLD_TABLES: &str = "
        CREATE TABLE dictionary_groups(name TEXT PRIMARY KEY);
        CREATE TABLE dictionary_group_members(
            group_name TEXT NOT NULL REFERENCES dictionary_groups(name) ON DELETE CASCADE,
            candidate_id INTEGER NOT NULL REFERENCES dictionary_candidates(id) ON DELETE CASCADE,
            PRIMARY KEY(group_name,candidate_id)
        );";

    fn tables(conn: &Connection) -> usize {
        conn.query_row("SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN ('dictionary_groups','dictionary_group_members')", [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn upgrade_removes_groups_without_exporting_or_changing_entries() {
        let root = tempfile::tempdir().unwrap();
        let store = DictionaryCandidateStore::open(root.path().join("local.db")).unwrap();
        let exports = root.path().join("exports");
        let conn = Connection::open(store.database_path()).unwrap();
        store.add_candidates([" private value ", "second"]).unwrap();
        store.increment_success(" private value ").unwrap();
        store.increment_success(" private value ").unwrap();
        let original = store.list_entries(&Default::default()).unwrap();
        assert_eq!(original[0].success_count, 2);
        assert_eq!(original[1].success_count, 0);
        conn.execute_batch(OLD_TABLES).unwrap();
        conn.execute_batch(
            "INSERT INTO dictionary_groups VALUES ('甲'), ('乙'), ('空组');
            INSERT INTO dictionary_group_members VALUES ('甲',1), ('乙',1);
            CREATE TABLE recovery_history (id INTEGER PRIMARY KEY, archive_path TEXT);
            INSERT INTO recovery_history VALUES (1,'私有目录');",
        )
        .unwrap();
        store.remove_legacy_groups().unwrap();
        assert!(!exports.exists());
        assert_eq!(tables(&conn), 0);
        assert_eq!(store.list_entries(&Default::default()).unwrap(), original);

        let reopened = DictionaryCandidateStore::open(store.database_path()).unwrap();
        reopened.remove_legacy_groups().unwrap();
        assert!(!exports.exists());
        assert_eq!(tables(&conn), 0);
        assert_eq!(
            reopened.list_entries(&Default::default()).unwrap(),
            original
        );
        assert_eq!(
            conn.query_row("SELECT archive_path FROM recovery_history", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "私有目录"
        );
    }

    #[test]
    fn failure_to_drop_the_second_table_rolls_back_the_first_drop() {
        let conn = Connection::open_in_memory().unwrap();
        // An unexpected view with the same name makes the second DROP TABLE fail.
        conn.execute_batch(
            "CREATE TABLE dictionary_group_members (group_name TEXT, candidate_id INTEGER);
             INSERT INTO dictionary_group_members VALUES ('甲',1);
             CREATE VIEW dictionary_groups AS SELECT '甲' AS name;",
        )
        .unwrap();
        assert!(remove_group_tables(&conn).is_err());
        assert_eq!(
            conn.query_row("SELECT group_name FROM dictionary_group_members", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
            "甲"
        );
    }
}

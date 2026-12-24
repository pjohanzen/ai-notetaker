//! What the Audio Inbox has imported. Owned by `audio-inbox`.
//!
//! `inbox_files` also holds one row with an empty name for a folder whose files have yet to be
//! recorded as already there. It is written with the save that turns the inbox on, so that
//! quitting before the folder was read cannot make its old files look new.

use std::collections::HashMap;

use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::{
    contracts::{AppResult, InboxImport, InboxImportState},
    inbox::records::{ImportRow, SeenFile, Stamp},
};

use super::{Store, db::storage_err};

const RECENT_IMPORTS: u32 = 10;
/// No file has an empty name.
const BASELINE_OWED: &str = "";

fn state_name(state: InboxImportState) -> &'static str {
    match state {
        InboxImportState::Importing => "importing",
        InboxImportState::Imported => "imported",
        InboxImportState::Failed => "failed",
    }
}

/// The column's `CHECK` allows these three only.
fn state_from(name: &str) -> InboxImportState {
    match name {
        "importing" => InboxImportState::Importing,
        "imported" => InboxImportState::Imported,
        _ => InboxImportState::Failed,
    }
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn sql_size(size: u64) -> i64 {
    i64::try_from(size).unwrap_or(i64::MAX)
}

const IMPORT_COLUMNS: &str = "content_hash, file_name, byte_size, meeting_id, status";

fn import_row(row: &Row<'_>) -> rusqlite::Result<ImportRow> {
    Ok(ImportRow {
        hash: row.get(0)?,
        file_name: row.get(1)?,
        byte_size: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
        meeting_id: row.get(3)?,
        state: state_from(&row.get::<_, String>(4)?),
    })
}

fn put_seen(
    conn: &Connection,
    folder: &str,
    file_name: &str,
    stamp: Stamp,
    hash: Option<&str>,
) -> AppResult<()> {
    conn.execute(
        "INSERT INTO inbox_files (folder, file_name, byte_size, modified_ms, content_hash)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (folder, file_name) DO UPDATE SET byte_size = excluded.byte_size,
             modified_ms = excluded.modified_ms, content_hash = excluded.content_hash",
        params![
            folder,
            file_name,
            sql_size(stamp.size),
            stamp.modified_ms,
            hash
        ],
    )
    .map_err(storage_err)?;
    Ok(())
}

impl Store {
    pub(crate) fn inbox_import(&self, hash: &str) -> AppResult<Option<ImportRow>> {
        self.with_conn(|conn| {
            conn.query_row(
                &[
                    "SELECT ",
                    IMPORT_COLUMNS,
                    " FROM inbox_imports WHERE content_hash = ?1",
                ]
                .concat(),
                [hash],
                import_row,
            )
            .optional()
            .map_err(storage_err)
        })
    }

    /// Imports that were started and never settled, oldest first.
    pub(crate) fn inbox_interrupted(&self) -> AppResult<Vec<ImportRow>> {
        self.with_conn(|conn| {
            let mut query = conn
                .prepare(
                    &[
                        "SELECT ",
                        IMPORT_COLUMNS,
                        " FROM inbox_imports WHERE status = 'importing' ORDER BY created_at, rowid",
                    ]
                    .concat(),
                )
                .map_err(storage_err)?;
            query
                .query_map([], import_row)
                .and_then(Iterator::collect)
                .map_err(storage_err)
        })
    }

    /// The state of every file ever taken in, by hash: one query for a whole folder.
    pub(crate) fn inbox_states(&self) -> AppResult<HashMap<String, InboxImportState>> {
        self.with_conn(|conn| {
            let mut query = conn
                .prepare("SELECT content_hash, status FROM inbox_imports")
                .map_err(storage_err)?;
            query
                .query_map([], |row| {
                    Ok((row.get(0)?, state_from(&row.get::<_, String>(1)?)))
                })
                .and_then(Iterator::collect)
                .map_err(storage_err)
        })
    }

    /// Starts an import, without a meeting yet. Starting one again forgets how it went before.
    pub(crate) fn inbox_begin_import(
        &self,
        hash: &str,
        file_name: &str,
        byte_size: u64,
    ) -> AppResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO inbox_imports (content_hash, file_name, byte_size, meeting_id,
                     status, error, created_at, updated_at)
                 VALUES (?1, ?2, ?3, NULL, 'importing', NULL, ?4, ?4)
                 ON CONFLICT (content_hash) DO UPDATE SET file_name = excluded.file_name,
                     meeting_id = NULL, status = 'importing', error = NULL,
                     updated_at = excluded.updated_at",
                params![hash, file_name, sql_size(byte_size), now()],
            )
            .map_err(storage_err)?;
            Ok(())
        })
    }

    pub(crate) fn inbox_link_meeting(&self, hash: &str, meeting_id: &str) -> AppResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE inbox_imports SET meeting_id = ?2, updated_at = ?3
                 WHERE content_hash = ?1",
                params![hash, meeting_id, now()],
            )
            .map_err(storage_err)?;
            Ok(())
        })
    }

    pub(crate) fn inbox_settle(
        &self,
        hash: &str,
        state: InboxImportState,
        error: Option<&str>,
    ) -> AppResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "UPDATE inbox_imports SET status = ?2, error = ?3, updated_at = ?4
                 WHERE content_hash = ?1",
                params![hash, state_name(state), error, now()],
            )
            .map_err(storage_err)?;
            Ok(())
        })
    }

    /// Takes an import back, so the file counts as new again.
    pub(crate) fn inbox_forget_import(&self, hash: &str) -> AppResult<()> {
        self.with_conn(|conn| {
            conn.execute("DELETE FROM inbox_imports WHERE content_hash = ?1", [hash])
                .map_err(storage_err)?;
            Ok(())
        })
    }

    /// Newest first.
    pub(crate) fn inbox_recent(&self) -> AppResult<Vec<InboxImport>> {
        self.with_conn(|conn| {
            let mut query = conn
                .prepare(
                    "SELECT file_name, meeting_id, status, error, created_at FROM inbox_imports
                     ORDER BY created_at DESC, rowid DESC LIMIT ?1",
                )
                .map_err(storage_err)?;
            query
                .query_map([RECENT_IMPORTS], |row| {
                    Ok(InboxImport {
                        file_name: row.get(0)?,
                        meeting_id: row.get(1)?,
                        state: state_from(&row.get::<_, String>(2)?),
                        error: row.get(3)?,
                        created_at: row.get(4)?,
                    })
                })
                .and_then(Iterator::collect)
                .map_err(storage_err)
        })
    }

    /// The files of `folder` already looked at, by name.
    pub(crate) fn inbox_seen(&self, folder: &str) -> AppResult<HashMap<String, SeenFile>> {
        self.with_conn(|conn| {
            let mut query = conn
                .prepare(
                    "SELECT file_name, byte_size, modified_ms, content_hash FROM inbox_files
                     WHERE folder = ?1 AND file_name <> ?2",
                )
                .map_err(storage_err)?;
            query
                .query_map([folder, BASELINE_OWED], |row| {
                    let stamp = Stamp {
                        size: u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                        modified_ms: row.get(2)?,
                    };
                    Ok((
                        row.get(0)?,
                        SeenFile {
                            stamp,
                            hash: row.get(3)?,
                        },
                    ))
                })
                .and_then(Iterator::collect)
                .map_err(storage_err)
        })
    }

    pub(crate) fn inbox_see(
        &self,
        folder: &str,
        file_name: &str,
        stamp: Stamp,
        hash: Option<&str>,
    ) -> AppResult<()> {
        self.with_conn(|conn| put_seen(conn, folder, file_name, stamp, hash))
    }

    pub(crate) fn inbox_unsee(&self, folder: &str, file_name: &str) -> AppResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "DELETE FROM inbox_files WHERE folder = ?1 AND file_name = ?2",
                [folder, file_name],
            )
            .map_err(storage_err)?;
            Ok(())
        })
    }

    /// Where a file with these bytes was seen, as folder and name.
    pub(crate) fn inbox_places(&self, hash: &str) -> AppResult<Vec<(String, String)>> {
        self.with_conn(|conn| {
            let mut query = conn
                .prepare("SELECT folder, file_name FROM inbox_files WHERE content_hash = ?1")
                .map_err(storage_err)?;
            query
                .query_map([hash], |row| Ok((row.get(0)?, row.get(1)?)))
                .and_then(Iterator::collect)
                .map_err(storage_err)
        })
    }

    /// Records that the files now in `folder` still have to be recorded as already there.
    pub(crate) fn inbox_owe_baseline(&self, folder: &str) -> AppResult<()> {
        let none = Stamp {
            size: 0,
            modified_ms: 0,
        };
        self.inbox_see(folder, BASELINE_OWED, none, None)
    }

    pub(crate) fn inbox_baseline_owed(&self, folder: &str) -> AppResult<bool> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM inbox_files WHERE folder = ?1 AND file_name = ?2)",
                [folder, BASELINE_OWED],
                |row| row.get(0),
            )
            .map_err(storage_err)
        })
    }

    /// Records `files` as already there, except those unchanged since they were taken in.
    pub(crate) fn inbox_save_baseline(
        &self,
        folder: &str,
        files: &[(String, Stamp)],
    ) -> AppResult<()> {
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            for (name, stamp) in files {
                let known: bool = tx
                    .prepare_cached(
                        "SELECT EXISTS (SELECT 1 FROM inbox_files f JOIN inbox_imports i
                             ON i.content_hash = f.content_hash
                         WHERE f.folder = ?1 AND f.file_name = ?2 AND f.byte_size = ?3
                             AND f.modified_ms = ?4)",
                    )
                    .and_then(|mut query| {
                        query.query_row(
                            params![folder, name, sql_size(stamp.size), stamp.modified_ms],
                            |row| row.get(0),
                        )
                    })
                    .map_err(storage_err)?;
                if !known {
                    put_seen(&tx, folder, name, *stamp, None)?;
                }
            }
            tx.execute(
                "DELETE FROM inbox_files WHERE folder = ?1 AND file_name = ?2",
                [folder, BASELINE_OWED],
            )
            .map_err(storage_err)?;
            tx.commit().map_err(storage_err)
        })
    }

    /// Makes the files that were already there count as new, when the user asks for them.
    pub(crate) fn inbox_release_existing(&self, folder: &str) -> AppResult<()> {
        self.with_conn(|conn| {
            conn.execute(
                "DELETE FROM inbox_files
                 WHERE folder = ?1 AND file_name <> ?2 AND content_hash IS NULL",
                [folder, BASELINE_OWED],
            )
            .map_err(storage_err)?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use crate::{
        contracts::{InboxImportState, MeetingStatus, Settings},
        inbox::records::Stamp,
        storage::Store,
    };

    fn store() -> (TempDir, Store) {
        let root = TempDir::new().unwrap();
        let (vault, audio) = (root.path().join("vault"), root.path().join("audio"));
        fs::create_dir_all(&vault).unwrap();
        fs::create_dir_all(&audio).unwrap();
        let store = Store::open_with_trasher(
            &root.path().join("db.sqlite3"),
            &audio,
            Box::new(|path| {
                let _ = fs::remove_file(path);
                Ok(())
            }),
        )
        .unwrap();
        store
            .save_settings(&Settings {
                vault_path: Some(vault.to_string_lossy().into_owned()),
                ..Settings::default()
            })
            .unwrap();
        (root, store)
    }

    fn hash(digit: char) -> String {
        std::iter::repeat_n(digit, 64).collect()
    }

    const STAMP: Stamp = Stamp {
        size: 10,
        modified_ms: 1_000,
    };

    #[test]
    fn an_import_is_importing_until_it_settles_and_outlives_its_meeting() {
        let (_root, store) = store();
        let a = hash('a');
        assert_eq!(store.inbox_import(&a).unwrap(), None);
        store.inbox_begin_import(&a, "memo.m4a", 10).unwrap();
        let meeting = store
            .create_meeting(Some("memo"), MeetingStatus::Processing)
            .unwrap();
        store.inbox_link_meeting(&a, &meeting.id).unwrap();
        let rows = store.inbox_interrupted().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].meeting_id.as_deref(), Some(meeting.id.as_str()));
        assert_eq!(rows[0].file_name, "memo.m4a");
        assert_eq!(rows[0].byte_size, 10);

        store
            .inbox_settle(&a, InboxImportState::Imported, Some("note"))
            .unwrap();
        assert!(store.inbox_interrupted().unwrap().is_empty());
        store.delete_meeting(&meeting.id).unwrap();
        let row = store.inbox_import(&a).unwrap().unwrap();
        assert_eq!(row.state, InboxImportState::Imported);
        assert_eq!(row.meeting_id, None);
        let recent = store.inbox_recent().unwrap();
        assert_eq!(recent[0].error.as_deref(), Some("note"));
        assert_eq!(recent[0].meeting_id, None);

        store.inbox_forget_import(&a).unwrap();
        assert_eq!(store.inbox_import(&a).unwrap(), None);
    }

    #[test]
    fn recent_imports_are_the_newest_ten() {
        let (_root, store) = store();
        for n in 0..12 {
            let key = format!("{n:064}");
            store
                .inbox_begin_import(&key, &format!("{n}.m4a"), 1)
                .unwrap();
        }
        let names: Vec<String> = store
            .inbox_recent()
            .unwrap()
            .into_iter()
            .map(|import| import.file_name)
            .collect();
        assert_eq!(names.len(), 10);
        assert_eq!((names[0].as_str(), names[9].as_str()), ("11.m4a", "2.m4a"));
    }

    #[test]
    fn seen_files_are_per_folder_and_found_again_by_their_hash() {
        let (_root, store) = store();
        let a = hash('a');
        store.inbox_see("/in", "one.m4a", STAMP, Some(&a)).unwrap();
        store.inbox_see("/in", "two.m4a", STAMP, None).unwrap();
        store.inbox_see("/other", "three.m4a", STAMP, None).unwrap();
        let seen = store.inbox_seen("/in").unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen["one.m4a"].hash.as_deref(), Some(a.as_str()));
        assert_eq!(seen["two.m4a"].stamp, STAMP);
        assert_eq!(
            store.inbox_places(&a).unwrap(),
            vec![("/in".to_owned(), "one.m4a".to_owned())]
        );
        store.inbox_unsee("/in", "one.m4a").unwrap();
        assert_eq!(store.inbox_seen("/in").unwrap().len(), 1);
    }

    #[test]
    fn a_baseline_leaves_known_files_and_marks_the_rest_as_already_there() {
        let (_root, store) = store();
        let (a, b) = (hash('a'), hash('b'));
        store.inbox_begin_import(&a, "done.m4a", 10).unwrap();
        store
            .inbox_settle(&a, InboxImportState::Imported, None)
            .unwrap();
        store.inbox_see("/in", "done.m4a", STAMP, Some(&a)).unwrap();
        // Looked at, but its import was taken back.
        store
            .inbox_see("/in", "taken back.m4a", STAMP, Some(&b))
            .unwrap();

        assert!(!store.inbox_baseline_owed("/in").unwrap());
        store.inbox_owe_baseline("/in").unwrap();
        assert!(store.inbox_baseline_owed("/in").unwrap());
        assert!(!store.inbox_baseline_owed("/other").unwrap());
        // The marker is not a file.
        assert_eq!(store.inbox_seen("/in").unwrap().len(), 2);

        let there = ["done.m4a", "taken back.m4a", "old.m4a"].map(|name| (name.to_owned(), STAMP));
        store.inbox_save_baseline("/in", &there).unwrap();
        assert!(!store.inbox_baseline_owed("/in").unwrap());
        let seen = store.inbox_seen("/in").unwrap();
        assert_eq!(seen["done.m4a"].hash.as_deref(), Some(a.as_str()));
        assert_eq!(seen["taken back.m4a"].hash, None);
        assert_eq!(seen["old.m4a"].hash, None);

        store.inbox_release_existing("/in").unwrap();
        let seen = store.inbox_seen("/in").unwrap();
        assert_eq!(seen.keys().collect::<Vec<_>>(), ["done.m4a"]);
    }
}

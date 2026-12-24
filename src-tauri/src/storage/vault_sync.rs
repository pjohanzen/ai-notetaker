//! Takes in meeting files changed by other apps. Owned by `vault-watcher`.
//!
//! The rules are in `docs/swarm/phase3.5/PLAN.md` ("Watcher rules"). The owner may add more
//! `Store` methods and private helpers in this file; the two below are what the watcher needs.

use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use rusqlite::{Connection, OptionalExtension, params};

use super::{Store, db, search, spaces::space_of_file, vault};
use crate::{
    contracts::{AppError, AppResult, Meeting, VaultChange, VaultMeetingUpdated},
    watcher::{canonical_key, forget_self_writes},
};

/// Trims a frontmatter title and collapses any line breaks to single spaces. Blank titles are
/// ignored so an outside edit can never blank out a meeting's name.
fn normalize_title(raw: &str) -> Option<String> {
    let collapsed = raw
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

fn is_markdown_filename(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.starts_with('.') {
        return false;
    }
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

/// The Space a file of the vault is in, and the path to store for it, both spelled as on disk.
/// `None` when it is outside the vault, behind a hidden folder or a symlink, or too deep.
fn place_in_vault(vault_dir: &Path, path: &Path) -> Option<(String, PathBuf)> {
    let canon_vault = fs::canonicalize(vault_dir).ok()?;
    // As written first: resolving the path would hide a symlinked folder on the way.
    space_of_file(vault_dir, &canon_vault, path)?;
    // APFS finds `clients` when the folder is `Clients`; this gives the name it has.
    let real = fs::canonicalize(path).ok()?;
    let space = space_of_file(vault_dir, &canon_vault, &real)?.into_string();
    let stored = vault_dir.join(&space).join(real.file_name()?);
    Some((space, stored))
}

/// Whether two paths name one file, however each is spelled.
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

const MAX_READ_ATTEMPTS: u32 = 3;

/// Which file is at a path and what it held when stat was taken. Every rewrite, ours by rename
/// included, changes the inode or the size and nanosecond mtime.
#[derive(Debug, PartialEq, Eq)]
struct FileStamp {
    dev: u64,
    ino: u64,
    len: u64,
    mtime: i64,
    mtime_nsec: i64,
}

impl FileStamp {
    /// `None` when the path is gone, a symlink or not a regular file.
    fn of(path: &Path) -> Option<Self> {
        let meta = fs::symlink_metadata(path).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return None;
        }
        Some(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            len: meta.size(),
            mtime: meta.mtime(),
            mtime_nsec: meta.mtime_nsec(),
        })
    }
}

fn find_meeting_by_vault_path(conn: &Connection, path: &Path) -> AppResult<Option<Meeting>> {
    let exact = path.to_string_lossy();
    let direct: Option<String> = conn
        .prepare_cached("SELECT id FROM meetings WHERE vault_path = ?1 LIMIT 1")
        .map_err(db::storage_err)?
        .query_row(params![exact.as_ref()], |row| row.get(0))
        .optional()
        .map_err(db::storage_err)?;
    if let Some(id) = direct {
        return db::get_meeting(conn, &id).map(Some);
    }

    let target = canonical_key(path);
    for meeting in db::list_meetings(conn)? {
        if canonical_key(Path::new(&meeting.vault_path)) == target {
            return Ok(Some(meeting));
        }
    }
    Ok(None)
}

fn read_notes_fts(
    conn: &Connection,
    meeting_id: &str,
) -> AppResult<Option<(String, String, String)>> {
    conn.prepare_cached(
        "SELECT title, raw_notes, enhanced_notes
         FROM notes_fts WHERE meeting_id = ?1 LIMIT 1",
    )
    .map_err(db::storage_err)?
    .query_row(params![meeting_id], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })
    .optional()
    .map_err(db::storage_err)
}

impl Store {
    /// Reads a changed vault file and brings the index in step with it: the title and both note
    /// sections in `meetings` and `notes_fts`, and `vault_path` when the file moved. `None` when
    /// the file is not a meeting file, cannot be read or parsed, looks half-written, or holds
    /// nothing the index does not already have. Never deletes a row, and never takes status,
    /// duration, `audio_path` or expiry from the file.
    pub fn sync_vault_file(&self, path: &Path) -> AppResult<Option<VaultMeetingUpdated>> {
        self.sync_vault_file_inner(path, &mut || {})
    }

    /// `between_read_and_lock` runs after each read, before the lock is taken: tests use it to
    /// land one of our own writes in that gap.
    fn sync_vault_file_inner(
        &self,
        path: &Path,
        between_read_and_lock: &mut dyn FnMut(),
    ) -> AppResult<Option<VaultMeetingUpdated>> {
        // Read and parse before taking the Store lock: cloud-synced folders can block on I/O.
        if !is_markdown_filename(path) {
            return Ok(None);
        }
        let canon_path = canonical_key(path);

        // One of our own writes can land while we wait for the lock. Its event is then skipped as
        // ours, so taking in the older text read here would leave the index stale: read again.
        let mut attempts = 0;
        let (mut conn, doc) = loop {
            if attempts == MAX_READ_ATTEMPTS {
                return Ok(None);
            }
            attempts += 1;
            let Some(stamp) = FileStamp::of(path) else {
                return Ok(None);
            };
            // A blank file has no frontmatter either; this only spares the parse.
            if stamp.len == 0 {
                return Ok(None);
            }
            let Ok(doc) = vault::read_doc(path) else {
                return Ok(None);
            };
            if !doc.has_frontmatter || !doc.has_raw_markers() {
                return Ok(None);
            }
            between_read_and_lock();
            let conn = self.lock_conn();
            if FileStamp::of(path) == Some(stamp) {
                break (conn, doc);
            }
            drop(conn);
        };

        let fm_id = doc
            .frontmatter_str("id")
            .map(str::trim)
            .filter(|id| !id.is_empty());

        let settings = db::read_settings(&conn)?;
        // With a vault folder chosen, only a file in it or in a folder below it counts.
        let place = match settings.vault_path.as_deref() {
            Some(vault_dir) => match place_in_vault(Path::new(vault_dir), path) {
                Some(place) => Some(place),
                None => return Ok(None),
            },
            None => None,
        };

        let (mut meeting, elsewhere) = match fm_id {
            Some(id) => match db::get_meeting(&conn, id) {
                Ok(meeting) => {
                    let row = Path::new(&meeting.vault_path);
                    if canonical_key(row) == canon_path || same_file(row, path) {
                        (meeting, false)
                    } else {
                        // Two files claiming one id: the existing file at the row's vault_path wins.
                        if row.symlink_metadata().is_ok() {
                            return Ok(None);
                        }
                        if place.is_none() {
                            return Ok(None);
                        }
                        // Never steal a path already owned by another meeting.
                        if let Some(other) = find_meeting_by_vault_path(&conn, path)?
                            && other.id != meeting.id
                        {
                            return Ok(None);
                        }
                        (meeting, true)
                    }
                }
                Err(AppError::NotFound(_)) => match find_meeting_by_vault_path(&conn, path)? {
                    Some(meeting) => (meeting, false),
                    None => return Ok(None),
                },
                Err(err) => return Err(err),
            },
            None => match find_meeting_by_vault_path(&conn, path)? {
                Some(meeting) => (meeting, false),
                None => return Ok(None),
            },
        };
        // Moved too when only the spelling of its folder or name changed.
        let place = place.filter(|(space, stored)| {
            elsewhere
                || meeting.space != *space
                || Path::new(&meeting.vault_path).file_name() != stored.file_name()
        });
        let moved = place.is_some();

        let fts_row = read_notes_fts(&conn, &meeting.id)?;
        let indexed_raw = fts_row.as_ref().map(|(_, r, _)| r.as_str()).unwrap_or("");
        let indexed_enhanced = fts_row.as_ref().map(|(_, _, e)| e.as_str()).unwrap_or("");

        // A file that had enhanced notes indexed and lost its enhanced markers looks truncated.
        if !indexed_enhanced.is_empty() && !doc.has_enhanced_markers() {
            return Ok(None);
        }

        let new_title = doc
            .frontmatter_str("title")
            .and_then(normalize_title)
            .unwrap_or_else(|| meeting.title.clone());
        let title_changed = new_title != meeting.title;
        let raw_changed = doc.raw_notes != indexed_raw;
        let new_enhanced = doc.enhanced_notes.as_deref().unwrap_or("");
        let enhanced_changed = new_enhanced != indexed_enhanced;

        if !moved && !title_changed && !raw_changed && !enhanced_changed {
            return Ok(None);
        }

        if title_changed {
            meeting.title = new_title;
        }
        if let Some((space, stored)) = place {
            meeting.vault_path = stored.to_string_lossy().into_owned();
            meeting.space = space;
        }

        let tx = conn.transaction().map_err(db::storage_err)?;
        if title_changed || moved {
            tx.prepare_cached(
                "UPDATE meetings SET title = ?2, vault_path = ?3, space = ?4 WHERE id = ?1",
            )
            .map_err(db::storage_err)?
            .execute(params![
                meeting.id,
                meeting.title,
                meeting.vault_path,
                meeting.space
            ])
            .map_err(db::storage_err)?;
        }
        search::upsert_notes_fts_tx(
            &tx,
            &meeting.id,
            &meeting.title,
            &doc.raw_notes,
            doc.enhanced_notes.as_deref(),
        )?;
        tx.commit().map_err(db::storage_err)?;
        forget_self_writes(path);

        Ok(Some(VaultMeetingUpdated {
            meeting_id: meeting.id.clone(),
            change: if moved {
                VaultChange::Moved
            } else {
                VaultChange::Modified
            },
            title_changed,
            raw_changed,
            enhanced_changed,
            meeting,
        }))
    }

    /// A vault file is gone: the meeting it held, reported as `Missing`, with nothing changed.
    /// `None` when no meeting used that file.
    pub fn vault_file_missing(&self, path: &Path) -> AppResult<Option<VaultMeetingUpdated>> {
        if path.symlink_metadata().is_ok() {
            return Ok(None);
        }
        let conn = self.lock_conn();
        let Some(meeting) = find_meeting_by_vault_path(&conn, path)? else {
            return Ok(None);
        };
        Ok(Some(VaultMeetingUpdated {
            meeting_id: meeting.id.clone(),
            change: VaultChange::Missing,
            title_changed: false,
            raw_changed: false,
            enhanced_changed: false,
            meeting,
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        os::unix::fs::symlink,
        path::{Path, PathBuf},
    };

    use tempfile::TempDir;

    use crate::{
        contracts::{
            AppError, MeetingStatus, PrivacyMode, SearchSource, SegmentDraft, Settings, Track,
            VaultChange,
        },
        storage::Store,
        watcher,
    };

    struct TestEnv {
        _root: TempDir,
        vault_dir: PathBuf,
        store: Store,
    }

    impl TestEnv {
        fn new() -> Self {
            Self::with_privacy(PrivacyMode::CloudFast)
        }

        fn with_privacy(privacy_mode: PrivacyMode) -> Self {
            let root = TempDir::new().unwrap();
            let db_path = root.path().join("data").join("notetaker.sqlite3");
            let audio_dir = root.path().join("audio");
            let vault_dir = root.path().join("vault");
            fs::create_dir_all(&audio_dir).unwrap();
            fs::create_dir_all(&vault_dir).unwrap();

            let store = Store::open_with_trasher(
                &db_path,
                &audio_dir,
                Box::new(|path: &Path| {
                    fs::remove_file(path).map_err(|e| AppError::Storage(e.to_string()))
                }),
            )
            .unwrap();
            store
                .save_settings(&Settings {
                    vault_path: Some(vault_dir.to_string_lossy().into_owned()),
                    privacy_mode,
                    ..Settings::default()
                })
                .unwrap();

            Self {
                _root: root,
                vault_dir,
                store,
            }
        }
    }

    fn rewrite_file_like_editor(path: &Path, content: &str) {
        let tmp = path.with_extension("md.editor-tmp");
        fs::write(&tmp, content).unwrap();
        fs::rename(&tmp, path).unwrap();
    }

    #[test]
    fn outside_raw_notes_edit_updates_fts_and_search() {
        let env = TestEnv::new();
        let meeting = env
            .store
            .create_meeting(Some("Weekly Sync"), MeetingStatus::Ready)
            .unwrap();
        let path = PathBuf::from(&meeting.vault_path);

        let orig = fs::read_to_string(&path).unwrap();
        let edited = orig.replace(
            "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
            "<!-- notetaker:raw:start -->\n- discussed zephyrus deployment\n<!-- notetaker:raw:end -->",
        );
        rewrite_file_like_editor(&path, &edited);

        let update = env.store.sync_vault_file(&path).unwrap().unwrap();
        assert_eq!(update.meeting_id, meeting.id);
        assert_eq!(update.change, VaultChange::Modified);
        assert!(!update.title_changed);
        assert!(update.raw_changed);
        assert!(!update.enhanced_changed);

        let hits = env.store.search("zephyrus", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].meeting_id, meeting.id);
        assert_eq!(hits[0].source, SearchSource::Notes);

        // Syncing again with no further change reports None.
        assert_eq!(env.store.sync_vault_file(&path).unwrap(), None);
    }

    #[test]
    fn outside_title_edit_updates_meetings_and_notes_fts() {
        let env = TestEnv::new();
        let meeting = env
            .store
            .create_meeting(Some("Old Title"), MeetingStatus::Ready)
            .unwrap();
        let path = PathBuf::from(&meeting.vault_path);

        let orig = fs::read_to_string(&path).unwrap();
        let edited = orig.replace("title: Old Title", "title: \"  Quarterly\\n  Review  \"");
        rewrite_file_like_editor(&path, &edited);

        let update = env.store.sync_vault_file(&path).unwrap().unwrap();
        assert_eq!(update.change, VaultChange::Modified);
        assert!(update.title_changed);
        assert!(!update.raw_changed);
        assert!(!update.enhanced_changed);
        assert_eq!(update.meeting.title, "Quarterly Review");

        let detail = env.store.meeting(&meeting.id).unwrap();
        assert_eq!(detail.meeting.title, "Quarterly Review");

        let hits = env.store.search("Quarterly", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source, SearchSource::Title);
    }

    #[test]
    fn own_writes_are_recognised_including_two_quick_writes() {
        let env = TestEnv::new();
        let meeting = env
            .store
            .create_meeting(Some("Self Write"), MeetingStatus::Recording)
            .unwrap();
        let path = PathBuf::from(&meeting.vault_path);

        env.store
            .save_raw_notes(&meeting.id, "raw line 1", &[])
            .unwrap();
        let bytes_after_raw = fs::read(&path).unwrap();

        env.store
            .save_enhanced_notes(&meeting.id, "enhanced summary")
            .unwrap();
        let bytes_after_enhanced = fs::read(&path).unwrap();

        env.store
            .set_status(&meeting.id, MeetingStatus::Ready)
            .unwrap();
        let bytes_after_status = fs::read(&path).unwrap();

        assert!(watcher::is_self_write(&path, &bytes_after_raw));
        assert!(watcher::is_self_write(&path, &bytes_after_enhanced));
        // A metadata write may carry an outside edit, so it is not recorded; comparing the file
        // with the index finds nothing.
        assert!(!watcher::is_self_write(&path, &bytes_after_status));
        assert_eq!(env.store.sync_vault_file(&path).unwrap(), None);

        // An outside change to the same file is not ours.
        assert!(!watcher::is_self_write(&path, b"different outside bytes"));
    }

    #[test]
    fn outside_edit_survives_a_status_write_before_the_watcher_looks() {
        let env = TestEnv::new();
        let meeting = env
            .store
            .create_meeting(Some("Weekly"), MeetingStatus::Processing)
            .unwrap();
        env.store
            .save_raw_notes(&meeting.id, "- as saved here", &[])
            .unwrap();
        let path = PathBuf::from(&meeting.vault_path);
        let edited = fs::read_to_string(&path)
            .unwrap()
            .replace("title: Weekly", "title: Weekly budget")
            .replace("- as saved here", "- edited in obsidian");
        rewrite_file_like_editor(&path, &edited);

        env.store
            .set_status(&meeting.id, MeetingStatus::Ready)
            .unwrap();

        let update = env.store.sync_vault_file(&path).unwrap().unwrap();
        assert_eq!(update.change, VaultChange::Modified);
        assert!(update.raw_changed);
        assert!(update.title_changed);
        assert!(!update.enhanced_changed);
        assert_eq!(update.meeting.title, "Weekly budget");
        assert_eq!(update.meeting.status, MeetingStatus::Ready);
        assert_eq!(env.store.search("obsidian", 10).unwrap().len(), 1);
    }

    /// Our own save lands between the read and the lock. Taking in the older text would leave
    /// the index stale, because the event for our save is skipped as ours.
    #[test]
    fn own_write_between_read_and_lock_is_not_overwritten_by_the_older_text() {
        let env = TestEnv::new();
        let meeting = env
            .store
            .create_meeting(Some("Race"), MeetingStatus::Ready)
            .unwrap();
        let path = PathBuf::from(&meeting.vault_path);
        let edited = fs::read_to_string(&path).unwrap().replace(
            "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
            "<!-- notetaker:raw:start -->\n- outside walrus\n<!-- notetaker:raw:end -->",
        );
        rewrite_file_like_editor(&path, &edited);

        let mut calls = 0;
        let result = env
            .store
            .sync_vault_file_inner(&path, &mut || {
                calls += 1;
                if calls == 1 {
                    env.store
                        .save_raw_notes(&meeting.id, "- app narwhal", &[])
                        .unwrap();
                }
            })
            .unwrap();

        // The second read sees our save, which the index already holds.
        assert_eq!(result, None);
        assert_eq!(calls, 2);
        assert_eq!(env.store.search("narwhal", 10).unwrap().len(), 1);
        assert!(env.store.search("walrus", 10).unwrap().is_empty());
        assert_eq!(env.store.sync_vault_file(&path).unwrap(), None);
    }

    #[test]
    fn a_file_that_keeps_changing_under_the_read_is_left_alone() {
        let env = TestEnv::new();
        let meeting = env
            .store
            .create_meeting(Some("Busy"), MeetingStatus::Ready)
            .unwrap();
        let path = PathBuf::from(&meeting.vault_path);
        let mut calls = 0;
        let result = env
            .store
            .sync_vault_file_inner(&path, &mut || {
                calls += 1;
                env.store
                    .save_raw_notes(&meeting.id, &format!("- save {calls}"), &[])
                    .unwrap();
            })
            .unwrap();
        assert_eq!(result, None);
        assert_eq!(calls, 3);
    }

    #[test]
    fn malformed_partial_marker_stripped_and_empty_files_leave_index_unchanged() {
        let env = TestEnv::new();
        let meeting = env
            .store
            .create_meeting(Some("Protected Notes"), MeetingStatus::Ready)
            .unwrap();
        env.store
            .save_raw_notes(&meeting.id, "keep raw falcon", &[])
            .unwrap();
        env.store
            .save_enhanced_notes(&meeting.id, "keep enhanced osprey")
            .unwrap();
        let path = PathBuf::from(&meeting.vault_path);

        let bad_cases = [
            // Malformed YAML
            "---\nid: [\n---\n<!-- notetaker:raw:start -->\nbad\n<!-- notetaker:raw:end -->\n"
                .to_string(),
            // Unclosed frontmatter
            format!(
                "---\nid: {}\ntitle: Broken\n<!-- notetaker:raw:start -->\nbad\n<!-- notetaker:raw:end -->\n",
                meeting.id
            ),
            // Stripped raw markers
            format!(
                "---\nid: {}\ntitle: Stripped\n---\njust plain text\n",
                meeting.id
            ),
            // Stripped enhanced markers while enhanced notes are indexed
            format!(
                "---\nid: {}\ntitle: Protected Notes\n---\n<!-- notetaker:raw:start -->\nchanged raw\n<!-- notetaker:raw:end -->\n",
                meeting.id
            ),
            // Empty file
            String::new(),
            // Whitespace-only file
            "   \n\t\n".to_string(),
        ];

        for bad in bad_cases {
            rewrite_file_like_editor(&path, &bad);
            assert_eq!(env.store.sync_vault_file(&path).unwrap(), None);

            // Original index entries must still be intact.
            assert_eq!(env.store.search("falcon", 10).unwrap().len(), 1);
            assert_eq!(env.store.search("osprey", 10).unwrap().len(), 1);
            assert!(env.store.search("changed", 10).unwrap().is_empty());
        }
    }

    #[test]
    fn status_duration_and_audio_path_are_never_taken_from_file() {
        let env = TestEnv::new();
        let meeting = env
            .store
            .create_meeting(Some("Metadata Guard"), MeetingStatus::Recording)
            .unwrap();
        let audio = env._root.path().join("audio").join("rec.m4a");
        fs::write(&audio, b"audio").unwrap();
        let finished = env
            .store
            .finish_meeting(&meeting.id, 1234, Some(&audio))
            .unwrap();
        let path = PathBuf::from(&finished.vault_path);

        let orig = fs::read_to_string(&path).unwrap();
        let tampered = orig
            .replace("status: ready", "status: failed")
            .replace("duration_sec: 1234", "duration_sec: 99999")
            .replace(&audio.to_string_lossy().into_owned(), "/tmp/evil/other.m4a");
        rewrite_file_like_editor(&path, &tampered);

        // No title/notes changed, so sync returns None and row is unchanged.
        assert_eq!(env.store.sync_vault_file(&path).unwrap(), None);

        // Even when raw notes also change, status/duration/audio_path remain ours.
        let tampered_with_note = tampered.replace(
            "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
            "<!-- notetaker:raw:start -->\n- new note\n<!-- notetaker:raw:end -->",
        );
        rewrite_file_like_editor(&path, &tampered_with_note);
        let update = env.store.sync_vault_file(&path).unwrap().unwrap();
        assert_eq!(update.meeting.status, MeetingStatus::Ready);
        assert_eq!(update.meeting.duration_sec, 1234);
        assert_eq!(
            update.meeting.audio_path.as_deref(),
            Some(audio.to_string_lossy().as_ref())
        );
        assert_eq!(update.meeting.audio_expires_at, finished.audio_expires_at);
    }

    #[test]
    fn rename_is_moved_and_a_copy_or_symlink_is_ignored() {
        let env = TestEnv::new();
        let meeting = env
            .store
            .create_meeting(Some("Move Test"), MeetingStatus::Ready)
            .unwrap();
        let orig_path = PathBuf::from(&meeting.vault_path);
        let orig_content = fs::read_to_string(&orig_path).unwrap();

        // 1. Copy while original still exists -> ignored.
        let copy_path = env.vault_dir.join("copy.md");
        fs::write(&copy_path, &orig_content).unwrap();
        assert_eq!(env.store.sync_vault_file(&copy_path).unwrap(), None);
        fs::remove_file(&copy_path).unwrap();

        // 2. Symlink in the vault -> skipped.
        let external = env._root.path().join("outside.md");
        fs::write(&external, &orig_content).unwrap();
        let link_path = env.vault_dir.join("linked.md");
        symlink(&external, &link_path).unwrap();
        assert_eq!(env.store.sync_vault_file(&link_path).unwrap(), None);
        fs::remove_file(&link_path).unwrap();

        // 3. Copy in a subfolder while the original still exists -> ignored.
        let sub = env.vault_dir.join("nested");
        fs::create_dir_all(&sub).unwrap();
        let nested_path = sub.join("nested.md");
        fs::write(&nested_path, &orig_content).unwrap();
        assert_eq!(env.store.sync_vault_file(&nested_path).unwrap(), None);

        // 4. Rename inside the vault -> Moved with updated vault_path.
        let moved_path = env.vault_dir.join("2026-12-24 Renamed.md");
        fs::rename(&orig_path, &moved_path).unwrap();
        let update = env.store.sync_vault_file(&moved_path).unwrap().unwrap();
        assert_eq!(update.change, VaultChange::Moved);
        assert_eq!(update.meeting.vault_path, moved_path.to_string_lossy());
        assert_eq!(
            env.store.meeting(&meeting.id).unwrap().meeting.vault_path,
            moved_path.to_string_lossy()
        );
    }

    #[test]
    fn a_file_in_a_subfolder_takes_its_folder_as_the_space() {
        let env = TestEnv::new();
        let meeting = env
            .store
            .create_meeting(Some("Filed"), MeetingStatus::Ready)
            .unwrap();
        let name = Path::new(&meeting.vault_path).file_name().unwrap();
        let folder = env.vault_dir.join("Clients/Acme");
        fs::create_dir_all(&folder).unwrap();
        fs::rename(&meeting.vault_path, folder.join(name)).unwrap();

        // Asked for in another spelling, stored in the one on disk.
        let asked = env.vault_dir.join("clients/ACME").join(name);
        let update = env.store.sync_vault_file(&asked).unwrap().unwrap();
        assert_eq!(update.change, VaultChange::Moved);
        assert_eq!(update.meeting.space, "Clients/Acme");
        assert_eq!(Path::new(&update.meeting.vault_path), folder.join(name));
        let row = env.store.meeting(&meeting.id).unwrap().meeting;
        assert_eq!(row, update.meeting);
        assert_eq!(env.store.sync_vault_file(&folder.join(name)).unwrap(), None);

        // An edit there is taken in like any other.
        let edited = fs::read_to_string(folder.join(name)).unwrap().replace(
            "<!-- notetaker:raw:start -->\n",
            "<!-- notetaker:raw:start -->\n- filed ocelot\n",
        );
        rewrite_file_like_editor(&folder.join(name), &edited);
        let update = env
            .store
            .sync_vault_file(&folder.join(name))
            .unwrap()
            .unwrap();
        assert_eq!(update.change, VaultChange::Modified);
        assert_eq!(env.store.search("ocelot", 10).unwrap().len(), 1);

        // Only the folder's spelling changes: the row follows.
        fs::rename(env.vault_dir.join("Clients"), env.vault_dir.join("CLIENTS")).unwrap();
        let update = env
            .store
            .sync_vault_file(&folder.join(name))
            .unwrap()
            .unwrap();
        assert_eq!(update.change, VaultChange::Moved);
        assert_eq!(update.meeting.space, "CLIENTS/Acme");
    }

    #[test]
    fn a_file_behind_a_hidden_or_symlinked_folder_or_too_deep_is_ignored() {
        let env = TestEnv::new();
        let meeting = env
            .store
            .create_meeting(Some("Out Of Reach"), MeetingStatus::Ready)
            .unwrap();
        let name = Path::new(&meeting.vault_path).file_name().unwrap();
        let content = fs::read_to_string(&meeting.vault_path).unwrap();
        fs::remove_file(&meeting.vault_path).unwrap();

        let outside = env._root.path().join("outside");
        let real = env.vault_dir.join("Real");
        let hidden = env.vault_dir.join(".trash");
        let deep = env.vault_dir.join("1/2/3/4/5/6/7/8/9");
        for folder in [&outside, &real, &hidden, &deep] {
            fs::create_dir_all(folder).unwrap();
        }
        symlink(&outside, env.vault_dir.join("Out")).unwrap();
        symlink(&real, env.vault_dir.join("Alias")).unwrap();
        for folder in [&outside, &real, &hidden, &deep] {
            fs::write(folder.join(name), &content).unwrap();
        }

        for path in [
            outside.join(name),
            env.vault_dir.join("Out").join(name),
            env.vault_dir.join("Alias").join(name),
            hidden.join(name),
            deep.join(name),
        ] {
            assert_eq!(
                env.store.sync_vault_file(&path).unwrap(),
                None,
                "{}",
                path.display()
            );
        }
        assert_eq!(env.store.list_meetings().unwrap(), [meeting]);
    }

    #[test]
    fn deleted_file_is_missing_with_row_transcript_and_fts_intact() {
        let env = TestEnv::new();
        let meeting = env
            .store
            .create_meeting(Some("Deleted File"), MeetingStatus::Ready)
            .unwrap();
        env.store
            .save_raw_notes(&meeting.id, "important quartz note", &[])
            .unwrap();
        env.store
            .insert_segments(
                &meeting.id,
                &[SegmentDraft {
                    track: Track::Me,
                    speaker_label: "Me".into(),
                    start_ms: 0,
                    end_ms: 1500,
                    text: "transcript line stays".into(),
                    is_final: true,
                }],
            )
            .unwrap();

        let path = PathBuf::from(&meeting.vault_path);
        fs::remove_file(&path).unwrap();

        let update = env.store.vault_file_missing(&path).unwrap().unwrap();
        assert_eq!(update.change, VaultChange::Missing);
        assert_eq!(update.meeting_id, meeting.id);
        assert!(!update.title_changed);
        assert!(!update.raw_changed);
        assert!(!update.enhanced_changed);

        // Row, transcript, and FTS entry remain intact.
        let meetings = env.store.list_meetings().unwrap();
        assert_eq!(meetings.len(), 1);
        assert_eq!(meetings[0].id, meeting.id);
        assert_eq!(env.store.search("quartz", 10).unwrap().len(), 1);
        assert_eq!(env.store.search("transcript", 10).unwrap().len(), 1);
    }

    #[test]
    fn local_only_update_carries_flag() {
        let env = TestEnv::with_privacy(PrivacyMode::LocalOnly);
        let meeting = env
            .store
            .create_meeting(Some("Private Sync"), MeetingStatus::Ready)
            .unwrap();
        assert!(meeting.local_only);
        let path = PathBuf::from(&meeting.vault_path);

        let orig = fs::read_to_string(&path).unwrap();
        let edited = orig.replace(
            "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
            "<!-- notetaker:raw:start -->\n- confidential local note\n<!-- notetaker:raw:end -->",
        );
        rewrite_file_like_editor(&path, &edited);

        let update = env.store.sync_vault_file(&path).unwrap().unwrap();
        assert!(update.meeting.local_only);
        assert!(update.raw_changed);
    }
}

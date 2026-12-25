//! Vault files, the SQLite index, and recording retention. Owned by `storage-vault`.
//!
//! The public signatures below are the contract.

mod calendar_cache;
mod db;
mod glossary_repo;
mod inbox_repo;
mod memory_repo;
mod people;
#[cfg(test)]
mod qa4_tests;
mod retention;
mod search;
pub(crate) mod spaces;
mod transcript_repo;
mod vault;
mod vault_sync;
mod workflow_repo;

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use chrono::{DateTime, Local, SecondsFormat, Utc};
use rusqlite::Connection;

use crate::contracts::{
    AnchorDraft, AppError, AppResult, Meeting, MeetingDetail, MeetingStatus, NewMeeting,
    PrivacyMode, SearchHit, SegmentDraft, Settings, SpeakerMatchState, TranscriptSegment,
};

use retention::TrashFn;
use spaces::{SpacePath, resolve_space};

/// The app's bundle identifier, which names its data folder.
pub const APP_IDENTIFIER: &str = "com.ainotetaker.desktop";
pub const DB_FILE_NAME: &str = "notetaker.sqlite3";

/// Where the app keeps its database, found without Tauri so that a second process (the
/// MCP server) can find it: `~/Library/Application Support/<identifier>/notetaker.sqlite3`.
pub fn default_db_path() -> AppResult<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .ok_or_else(|| AppError::Storage("HOME is not set.".into()))?;
    Ok(PathBuf::from(home)
        .join("Library/Application Support")
        .join(APP_IDENTIFIER)
        .join(DB_FILE_NAME))
}

pub(crate) use vault::MAX_FILE_STEM_BYTES;

/// A file name stem made from a title, as meeting files are named: no path separators, no
/// characters other systems reject, at most [`MAX_FILE_STEM_BYTES`], never empty.
pub fn safe_file_stem(title: &str) -> String {
    vault::sanitize_filename_title(title)
}

fn read_detail(conn: &Connection, id: &str) -> AppResult<MeetingDetail> {
    let meeting = db::get_meeting(conn, id)?;
    let doc = vault::read_doc(Path::new(&meeting.vault_path))?;
    Ok(MeetingDetail {
        segments: db::list_segments(conn, &meeting.id)?,
        anchors: db::list_anchors(conn, &meeting.id)?,
        speakers: people::list_meeting_speakers(conn, &meeting.id)?,
        attendees: people::list_attendees(conn, &meeting.id)?,
        enhanced_origins: transcript_repo::line_origins(
            conn,
            &meeting.id,
            doc.enhanced_notes.as_deref(),
        )?,
        raw_notes: doc.raw_notes,
        enhanced_notes: doc.enhanced_notes,
        meeting,
    })
}

fn set_audio(
    conn: &Connection,
    meeting: &mut Meeting,
    duration_sec: u32,
    audio_path: Option<&Path>,
) -> AppResult<()> {
    meeting.duration_sec = duration_sec;
    meeting.audio_path = audio_path.map(|path| path.to_string_lossy().into_owned());
    meeting.audio_expires_at = match meeting.audio_path {
        Some(_) => retention::compute_expiry(Utc::now(), db::read_settings(conn)?.audio_retention),
        None => None,
    };
    Ok(())
}

/// Writes the row even when the file is gone: another app may have just moved it, and the watcher
/// follows it a moment later. A recording must not be lost for that.
fn save_metadata(conn: &Connection, meeting: &Meeting) -> AppResult<()> {
    match vault::sync_frontmatter_file(Path::new(&meeting.vault_path), meeting) {
        Ok(()) | Err(AppError::NotFound(_)) => {}
        Err(error) => {
            db::update_meeting_metadata(conn, meeting)?;
            return Err(error);
        }
    }
    db::update_meeting_metadata(conn, meeting)
}

pub struct Store {
    conn: Mutex<Connection>,
    audio_dir: PathBuf,
    trash: TrashFn,
}

impl Store {
    /// Open or create the database, apply migrations, and remember where recordings live.
    pub fn open(db_path: &Path, audio_dir: &Path) -> AppResult<Self> {
        Self::open_with_trasher(db_path, audio_dir, Box::new(retention::trash_file))
    }

    pub(crate) fn open_with_trasher(
        db_path: &Path,
        audio_dir: &Path,
        trash: TrashFn,
    ) -> AppResult<Self> {
        let conn = db::open_and_migrate(db_path)?;
        Ok(Self {
            conn: Mutex::new(conn),
            audio_dir: audio_dir.to_path_buf(),
            trash,
        })
    }

    /// Opens the app's database for reading only: no migrations, and every write fails.
    /// For the MCP server, which runs beside the app.
    pub fn open_read_only(db_path: &Path) -> AppResult<Self> {
        Ok(Self {
            conn: Mutex::new(db::open_read_only(db_path)?),
            audio_dir: PathBuf::new(),
            trash: Box::new(|_| Err(AppError::Storage("This connection is read-only.".into()))),
        })
    }

    fn lock_conn(&self) -> MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Runs `work` on the database connection. For modules that own their own queries.
    /// The lock is not reentrant: `work` must not call other `Store` methods.
    pub(crate) fn with_conn<T>(
        &self,
        work: impl FnOnce(&mut Connection) -> AppResult<T>,
    ) -> AppResult<T> {
        work(&mut self.lock_conn())
    }

    /// Copies named speakers and attendees into the meeting's frontmatter. Call after
    /// changing either.
    pub fn sync_people(&self, meeting_id: &str) -> AppResult<()> {
        let conn = self.lock_conn();
        let meeting = db::get_meeting(&conn, meeting_id)?;
        let speakers: Vec<(String, String)> = people::list_meeting_speakers(&conn, meeting_id)?
            .into_iter()
            .filter(|speaker| {
                matches!(
                    speaker.state,
                    SpeakerMatchState::Auto | SpeakerMatchState::Confirmed
                )
            })
            .filter_map(|speaker| Some((speaker.label, speaker.speaker_name?)))
            .collect();
        let attendees: Vec<String> = people::list_attendees(&conn, meeting_id)?
            .into_iter()
            .filter_map(|attendee| match (attendee.name, attendee.email) {
                (Some(name), Some(email)) => Some(format!("{name} <{email}>")),
                (name, email) => name.or(email),
            })
            .collect();
        vault::sync_people_file(Path::new(&meeting.vault_path), &speakers, &attendees)
    }

    pub fn settings(&self) -> AppResult<Settings> {
        let conn = self.lock_conn();
        db::read_settings(&conn)
    }

    /// Validates the vault folder. Returns what was stored.
    pub fn save_settings(&self, settings: &Settings) -> AppResult<Settings> {
        let validated = db::normalize_and_validate_settings(settings, &self.audio_dir)?;
        let mut conn = self.lock_conn();
        db::write_settings(&mut conn, &validated)?;
        Ok(validated)
    }

    /// The settings to use for a request about these meetings. If any of them was recorded in
    /// Local-Only mode, that mode applies to the request, whatever the app is set to now.
    pub fn settings_for(&self, meeting_ids: &[&str]) -> AppResult<Settings> {
        let conn = self.lock_conn();
        let mut settings = db::read_settings(&conn)?;
        for id in meeting_ids {
            let local_only: bool = conn
                .prepare_cached("SELECT local_only FROM meetings WHERE id = ?1")
                .map_err(db::storage_err)?
                .query_row([id], |row| row.get(0))
                .map_err(db::storage_err)?;
            if local_only {
                settings.privacy_mode = PrivacyMode::LocalOnly;
            }
        }
        Ok(settings)
    }

    /// Creates the row and the `.md` file in the vault folder itself. `VaultMissing` when no vault
    /// is chosen. A missing title becomes one based on the local date and time.
    pub fn create_meeting(&self, title: Option<&str>, status: MeetingStatus) -> AppResult<Meeting> {
        self.create_meeting_in(title, status, &NewMeeting::default())
    }

    /// As `create_meeting`, in a Space. When that folder is gone or cannot be used the meeting goes
    /// to the vault folder itself: a recording always starts.
    pub fn create_meeting_in(
        &self,
        title: Option<&str>,
        status: MeetingStatus,
        options: &NewMeeting,
    ) -> AppResult<Meeting> {
        let conn = self.lock_conn();
        let settings = db::read_settings(&conn)?;
        let vault_path_str = settings.vault_path.ok_or_else(|| {
            AppError::VaultMissing(
                "Choose a vault folder in Settings before creating meetings.".into(),
            )
        })?;
        let vault_dir = Path::new(&vault_path_str);
        if !vault_dir.is_dir() {
            return Err(AppError::VaultMissing(format!(
                "Vault folder does not exist: {vault_path_str}"
            )));
        }
        let (space, dir) = match options.space.as_deref().filter(|space| !space.is_empty()) {
            Some(space) => SpacePath::parse(space)
                .and_then(|space| resolve_space(vault_dir, &space))
                .unwrap_or_else(|error| {
                    eprintln!("spaces: using the vault folder instead: {error}");
                    (SpacePath::default(), vault_dir.to_path_buf())
                }),
            None => (SpacePath::default(), vault_dir.to_path_buf()),
        };

        let now_utc = Utc::now();
        let now_local: DateTime<Local> = now_utc.with_timezone(&Local);
        let created_at = now_utc.to_rfc3339_opts(SecondsFormat::Secs, true);

        let resolved_title = title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("Meeting {}", now_local.format("%Y-%m-%d %H:%M")));

        let id = uuid::Uuid::new_v4().to_string();
        let local_only = options.local_only || settings.privacy_mode == PrivacyMode::LocalOnly;
        let mut meeting = Meeting {
            id: id.clone(),
            title: resolved_title,
            created_at,
            duration_sec: 0,
            audio_path: None,
            audio_expires_at: None,
            status,
            vault_path: String::new(),
            local_only,
            space: space.into_string(),
            audio_layout: options.audio_layout,
            kind: options.kind,
        };

        let file_path = vault::create_meeting_file(&dir, now_local, &meeting)?;
        meeting.vault_path = file_path.to_string_lossy().into_owned();

        if let Err(err) = db::insert_meeting(&conn, &meeting) {
            let _ = std::fs::remove_file(&file_path);
            return Err(err);
        }
        if let Err(err) = search::upsert_notes_fts(&conn, &meeting.id, &meeting.title, "", None) {
            let _ = db::delete_meeting_row(&conn, &meeting.id);
            let _ = std::fs::remove_file(&file_path);
            return Err(err);
        }

        Ok(meeting)
    }

    /// Newest first.
    pub fn list_meetings(&self) -> AppResult<Vec<Meeting>> {
        let conn = self.lock_conn();
        db::list_meetings(&conn)
    }

    /// Note text is read from the `.md` file, so edits made in other apps show up. Never changes
    /// the index: an outside edit it reads stays there for the watcher to take in and report.
    pub fn meeting(&self, id: &str) -> AppResult<MeetingDetail> {
        read_detail(&self.lock_conn(), id)
    }

    /// As `meeting`, for the window, which shows what it gets: an outside edit goes into the
    /// index at once. Returns whether there was one. The watcher then finds nothing left to
    /// report, so the caller sees to what follows an outside edit.
    pub fn open_meeting(&self, id: &str) -> AppResult<(MeetingDetail, bool)> {
        let conn = self.lock_conn();
        let detail = read_detail(&conn, id)?;
        let edited_outside = search::refresh_notes_fts_if_changed(
            &conn,
            &detail.meeting.id,
            &detail.meeting.title,
            &detail.raw_notes,
            detail.enhanced_notes.as_deref(),
        )?;
        if edited_outside {
            crate::watcher::forget_self_writes(Path::new(&detail.meeting.vault_path));
        }
        Ok((detail, edited_outside))
    }

    /// Changes the title only; the file keeps its name so links to it survive.
    pub fn rename_meeting(&self, id: &str, title: &str) -> AppResult<Meeting> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput("Title cannot be empty.".into()));
        }

        let conn = self.lock_conn();
        let mut meeting = db::get_meeting(&conn, id)?;
        let path = Path::new(&meeting.vault_path);
        let doc = vault::read_doc(path)?;

        meeting.title = trimmed.to_string();
        vault::rename_in_file(path, &meeting)?;
        db::update_meeting_metadata(&conn, &meeting)?;
        search::upsert_notes_fts(
            &conn,
            &meeting.id,
            &meeting.title,
            &doc.raw_notes,
            doc.enhanced_notes.as_deref(),
        )?;
        Ok(meeting)
    }

    pub fn set_status(&self, id: &str, status: MeetingStatus) -> AppResult<Meeting> {
        let conn = self.lock_conn();
        let mut meeting = db::get_meeting(&conn, id)?;
        meeting.status = status;
        save_metadata(&conn, &meeting)?;
        Ok(meeting)
    }

    /// Records where the audio is as soon as it is complete, before anything slow or fallible such
    /// as transcription. Sets the audio expiry from the current retention setting (`None` for
    /// `AfterEnhancement`). The status stays.
    pub fn attach_audio(&self, id: &str, duration_sec: u32, audio_path: &Path) -> AppResult<()> {
        let conn = self.lock_conn();
        let mut meeting = db::get_meeting(&conn, id)?;
        set_audio(&conn, &mut meeting, duration_sec, Some(audio_path))?;
        save_metadata(&conn, &meeting)
    }

    /// Marks the meeting `Ready` and sets the audio expiry from the current retention
    /// setting (`None` for `AfterEnhancement`).
    pub fn finish_meeting(
        &self,
        id: &str,
        duration_sec: u32,
        audio_path: Option<&Path>,
    ) -> AppResult<Meeting> {
        let conn = self.lock_conn();
        let mut meeting = db::get_meeting(&conn, id)?;
        meeting.status = MeetingStatus::Ready;
        set_audio(&conn, &mut meeting, duration_sec, audio_path)?;
        save_metadata(&conn, &meeting)?;
        Ok(meeting)
    }

    /// Replaces the raw notes and all anchors together. Never touches enhanced notes.
    pub fn save_raw_notes(
        &self,
        id: &str,
        raw_notes: &str,
        anchors: &[AnchorDraft],
    ) -> AppResult<()> {
        self.save_raw_notes_over(id, raw_notes, anchors, None)
    }

    /// As `save_raw_notes`, but only over `base`: the raw notes the UI last read or saved. If the
    /// file holds anything else, another app changed it, and `Conflict` is returned with nothing
    /// written. `None` writes whatever the file holds ("Keep mine").
    pub fn save_raw_notes_over(
        &self,
        id: &str,
        raw_notes: &str,
        anchors: &[AnchorDraft],
        base: Option<&str>,
    ) -> AppResult<()> {
        db::validate_anchors(anchors)?;
        // As the file will hold it, so the index and the file always compare equal.
        let raw_notes = &raw_notes.replace("\r\n", "\n");

        let mut conn = self.lock_conn();
        let meeting = db::get_meeting(&conn, id)?;
        let path = Path::new(&meeting.vault_path);
        let mut doc = vault::read_doc(path)?;
        if let Some(base) = base
            && base.replace("\r\n", "\n") != doc.raw_notes
        {
            return Err(AppError::Conflict(
                "This meeting's notes were changed in another app.".into(),
            ));
        }

        doc.sync_metadata(&meeting);
        doc.set_raw_notes(raw_notes);
        vault::write_doc(path, &doc, &meeting)?;

        let tx = conn.transaction().map_err(db::storage_err)?;
        db::replace_anchors_tx(&tx, id, anchors)?;
        search::upsert_notes_fts_tx(
            &tx,
            &meeting.id,
            &meeting.title,
            raw_notes,
            doc.enhanced_notes.as_deref(),
        )?;
        tx.commit().map_err(db::storage_err)?;
        Ok(())
    }

    /// Puts notes that could not be saved in a new file beside the meeting's, and returns its name.
    /// For quitting: there is no time left to ask what to do with them.
    pub fn save_notes_copy(&self, id: &str, raw_notes: &str) -> AppResult<String> {
        let meeting = db::get_meeting(&self.lock_conn(), id)?;
        vault::write_notes_copy(Path::new(&meeting.vault_path), raw_notes)
    }

    /// Replaces the enhanced notes. Never touches raw notes or anchors.
    pub fn save_enhanced_notes(&self, id: &str, enhanced_notes: &str) -> AppResult<()> {
        let enhanced_notes = &enhanced_notes.replace("\r\n", "\n");
        let mut conn = self.lock_conn();
        let meeting = db::get_meeting(&conn, id)?;
        let path = Path::new(&meeting.vault_path);
        let mut doc = vault::read_doc(path)?;

        doc.sync_metadata(&meeting);
        doc.set_enhanced_notes(enhanced_notes);
        vault::write_doc(path, &doc, &meeting)?;

        let tx = conn.transaction().map_err(db::storage_err)?;
        tx.execute(
            "DELETE FROM enhanced_provenance WHERE meeting_id = ?1",
            rusqlite::params![id],
        )
        .map_err(db::storage_err)?;
        search::upsert_notes_fts_tx(
            &tx,
            &meeting.id,
            &meeting.title,
            &doc.raw_notes,
            Some(enhanced_notes),
        )?;
        tx.commit().map_err(db::storage_err)?;
        Ok(())
    }

    /// Stores final segments; interim ones are rejected as `InvalidInput`.
    pub fn insert_segments(
        &self,
        meeting_id: &str,
        segments: &[SegmentDraft],
    ) -> AppResult<Vec<TranscriptSegment>> {
        let mut conn = self.lock_conn();
        db::insert_segments(&mut conn, meeting_id, segments)
    }

    /// Prefix search over titles, notes and transcripts. Any user input is safe,
    /// including FTS5 operators and unbalanced quotes. Blank input returns nothing.
    pub fn search(&self, query: &str, limit: u32) -> AppResult<Vec<SearchHit>> {
        let conn = self.lock_conn();
        search::search(&conn, query, limit, true, None)
    }

    /// As `search`, leaving out Local-Only meetings unless `include_local_only`, and keeping to
    /// `space` when there is one: `""` for the vault folder itself, and a Space's path for that
    /// folder and the ones below it.
    pub fn search_scoped(
        &self,
        query: &str,
        limit: u32,
        include_local_only: bool,
        space: Option<&str>,
    ) -> AppResult<Vec<SearchHit>> {
        let space = space.map(SpacePath::parse).transpose()?;
        let conn = self.lock_conn();
        let spaces = spaces::scope_json(&conn, space.as_ref())?;
        search::search(&conn, query, limit, include_local_only, spaces.as_deref())
    }

    /// Deletes the recording and clears `audio_path` and `audio_expires_at`. Only ever
    /// deletes a file inside the audio directory.
    pub fn purge_audio(&self, id: &str) -> AppResult<Meeting> {
        let conn = self.lock_conn();
        let mut meeting = db::get_meeting(&conn, id)?;
        self.purge_meeting_audio(&conn, &mut meeting, true)?;
        Ok(meeting)
    }

    /// Purges recordings whose expiry is at or before `now`. Returns how many.
    pub fn purge_expired_audio(&self, now: DateTime<Utc>) -> AppResult<u32> {
        let conn = self.lock_conn();
        let candidates = db::list_with_audio_expiry(&conn)?;
        let mut purged: u32 = 0;

        for mut meeting in candidates {
            let Some(ref expires_at) = meeting.audio_expires_at else {
                continue;
            };
            if retention::is_expired(expires_at, now)? {
                self.purge_meeting_audio(&conn, &mut meeting, false)?;
                purged = purged.saturating_add(1);
            }
        }
        Ok(purged)
    }

    fn purge_meeting_audio(
        &self,
        conn: &Connection,
        meeting: &mut Meeting,
        require_vault_file: bool,
    ) -> AppResult<()> {
        let vault_path = Path::new(&meeting.vault_path);
        if require_vault_file && !vault_path.exists() {
            return Err(AppError::NotFound(format!(
                "Meeting file is missing: {}",
                vault_path.display()
            )));
        }

        if let Some(ref audio_path) = meeting.audio_path {
            retention::delete_audio_file(&self.audio_dir, audio_path)?;
        }
        meeting.audio_path = None;
        meeting.audio_expires_at = None;

        match vault::sync_frontmatter_file(vault_path, meeting) {
            Ok(()) => {}
            Err(AppError::NotFound(_)) if !require_vault_file => {}
            Err(err) => return Err(err),
        }
        db::update_meeting_metadata(conn, meeting)?;
        Ok(())
    }

    /// Removes the row, its recording, and its `.md` file (moved to the Trash).
    pub fn delete_meeting(&self, id: &str) -> AppResult<()> {
        let conn = self.lock_conn();
        let meeting = db::get_meeting(&conn, id)?;

        if let Some(ref audio_path) = meeting.audio_path {
            // Best-effort safe delete: never touch paths outside audio_dir.
            let _ = retention::delete_audio_file(&self.audio_dir, audio_path);
        }

        let vault_path = Path::new(&meeting.vault_path);
        if vault_path.symlink_metadata().is_ok() {
            (self.trash)(vault_path)?;
        }

        db::delete_meeting_row(&conn, id)?;
        Ok(())
    }

    /// Run at startup: meetings left `Recording` or `Processing` by a crash become
    /// `Failed`, keeping their notes and transcript. Returns how many.
    pub fn recover_interrupted(&self) -> AppResult<u32> {
        let conn = self.lock_conn();
        let interrupted = db::list_interrupted_meetings(&conn)?;
        let mut count: u32 = 0;

        for mut meeting in interrupted {
            meeting.status = MeetingStatus::Failed;
            let vault_path = Path::new(&meeting.vault_path);
            if vault_path.is_file() {
                let _ = vault::sync_frontmatter_file(vault_path, &meeting);
            }
            db::update_meeting_metadata(&conn, &meeting)?;
            count = count.saturating_add(1);
        }
        Ok(count)
    }
}

#[cfg(test)]
mod phase4_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;

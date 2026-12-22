//! Vault files, the SQLite index, and recording retention. Owned by `storage-vault`.
//!
//! The public signatures below are the contract. Bodies returning `NotImplemented` are
//! the Wave 0 baseline: they fail loudly and never return invented data.

use std::path::Path;

use chrono::{DateTime, Utc};

use crate::contracts::{
    AnchorDraft, AppError, AppResult, Meeting, MeetingDetail, MeetingStatus, SearchHit,
    SegmentDraft, Settings, TranscriptSegment,
};

pub struct Store {}

fn todo<T>(what: &str) -> AppResult<T> {
    Err(AppError::NotImplemented(format!("storage: {what}")))
}

impl Store {
    /// Open or create the database, apply migrations, and remember where recordings live.
    pub fn open(_db_path: &Path, _audio_dir: &Path) -> AppResult<Self> {
        Ok(Self {})
    }

    pub fn settings(&self) -> AppResult<Settings> {
        todo("settings")
    }

    /// Validates the vault folder. Returns what was stored.
    pub fn save_settings(&self, _settings: &Settings) -> AppResult<Settings> {
        todo("save_settings")
    }

    /// Creates the row and the `.md` file. `VaultMissing` when no vault is chosen.
    /// A missing title becomes one based on the local date and time.
    pub fn create_meeting(
        &self,
        _title: Option<&str>,
        _status: MeetingStatus,
    ) -> AppResult<Meeting> {
        todo("create_meeting")
    }

    /// Newest first.
    pub fn list_meetings(&self) -> AppResult<Vec<Meeting>> {
        todo("list_meetings")
    }

    /// Note text is read from the `.md` file, so edits made in other apps show up.
    pub fn meeting(&self, _id: &str) -> AppResult<MeetingDetail> {
        todo("meeting")
    }

    /// Changes the title only; the file keeps its name so links to it survive.
    pub fn rename_meeting(&self, _id: &str, _title: &str) -> AppResult<Meeting> {
        todo("rename_meeting")
    }

    pub fn set_status(&self, _id: &str, _status: MeetingStatus) -> AppResult<Meeting> {
        todo("set_status")
    }

    /// Marks the meeting `Ready` and sets the audio expiry from the current retention
    /// setting (`None` for `AfterEnhancement`).
    pub fn finish_meeting(
        &self,
        _id: &str,
        _duration_sec: u32,
        _audio_path: Option<&Path>,
    ) -> AppResult<Meeting> {
        todo("finish_meeting")
    }

    /// Replaces the raw notes and all anchors together. Never touches enhanced notes.
    pub fn save_raw_notes(
        &self,
        _id: &str,
        _raw_notes: &str,
        _anchors: &[AnchorDraft],
    ) -> AppResult<()> {
        todo("save_raw_notes")
    }

    /// Replaces the enhanced notes. Never touches raw notes or anchors.
    pub fn save_enhanced_notes(&self, _id: &str, _enhanced_notes: &str) -> AppResult<()> {
        todo("save_enhanced_notes")
    }

    /// Stores final segments; interim ones are rejected as `InvalidInput`.
    pub fn insert_segments(
        &self,
        _meeting_id: &str,
        _segments: &[SegmentDraft],
    ) -> AppResult<Vec<TranscriptSegment>> {
        todo("insert_segments")
    }

    /// Prefix search over titles, notes and transcripts. Any user input is safe,
    /// including FTS5 operators and unbalanced quotes. Blank input returns nothing.
    pub fn search(&self, _query: &str, _limit: u32) -> AppResult<Vec<SearchHit>> {
        todo("search")
    }

    /// Deletes the recording and clears `audio_path` and `audio_expires_at`. Only ever
    /// deletes a file inside the audio directory.
    pub fn purge_audio(&self, _id: &str) -> AppResult<Meeting> {
        todo("purge_audio")
    }

    /// Purges recordings whose expiry is at or before `now`. Returns how many.
    pub fn purge_expired_audio(&self, _now: DateTime<Utc>) -> AppResult<u32> {
        todo("purge_expired_audio")
    }

    /// Removes the row, its recording, and its `.md` file (moved to the Trash).
    pub fn delete_meeting(&self, _id: &str) -> AppResult<()> {
        todo("delete_meeting")
    }

    /// Run at startup: meetings left `Recording` or `Processing` by a crash become
    /// `Failed`, keeping their notes and transcript. Returns how many.
    pub fn recover_interrupted(&self) -> AppResult<u32> {
        todo("recover_interrupted")
    }
}

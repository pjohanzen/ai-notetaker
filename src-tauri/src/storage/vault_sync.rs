//! Takes in meeting files changed by other apps. Owned by `vault-watcher`.
//!
//! The rules are in `docs/swarm/phase3.5/PLAN.md` ("Watcher rules"). The owner may add more
//! `Store` methods and private helpers in this file; the two below are what the watcher needs.

use std::path::Path;

use super::Store;
use crate::contracts::{AppError, AppResult, VaultMeetingUpdated};

impl Store {
    /// Reads a changed vault file and brings the index in step with it: the title and both note
    /// sections in `meetings` and `notes_fts`, and `vault_path` when the file moved. `None` when
    /// the file is not a meeting file, cannot be read or parsed, looks half-written, or holds
    /// nothing the index does not already have. Never deletes a row, and never takes status,
    /// duration, `audio_path` or expiry from the file.
    pub fn sync_vault_file(&self, path: &Path) -> AppResult<Option<VaultMeetingUpdated>> {
        let _ = path;
        Err(AppError::NotImplemented("vault sync".into()))
    }

    /// A vault file is gone: the meeting it held, reported as `Missing`, with nothing changed.
    /// `None` when no meeting used that file.
    pub fn vault_file_missing(&self, path: &Path) -> AppResult<Option<VaultMeetingUpdated>> {
        let _ = path;
        Err(AppError::NotImplemented("vault sync".into()))
    }
}

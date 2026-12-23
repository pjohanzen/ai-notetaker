//! The vault watcher: takes in meeting files edited, moved or deleted by other apps. Owned by
//! `vault-watcher`.
//!
//! FSEvents through `notify`, our own debounce ([`VAULT_DEBOUNCE_MS`],
//! [`VAULT_DEBOUNCE_MAX_MS`]), and a registry of the app's own writes ([`note_self_write`],
//! [`SELF_WRITE_TTL_MS`]) so they never come back as outside edits. What a changed file means
//! for the index is decided by `Store::sync_vault_file` in `storage/vault_sync.rs`. The rules
//! are in `docs/swarm/phase3.5/PLAN.md` ("Watcher rules").
//!
//! The watcher never starts an embedding. It reports each change to its callback, and the
//! caller (`insights::notes_edited_outside`) never embeds for a Local-Only meeting.
//!
//! [`VAULT_DEBOUNCE_MS`]: crate::contracts::VAULT_DEBOUNCE_MS
//! [`VAULT_DEBOUNCE_MAX_MS`]: crate::contracts::VAULT_DEBOUNCE_MAX_MS
//! [`SELF_WRITE_TTL_MS`]: crate::contracts::SELF_WRITE_TTL_MS

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use crate::{
    contracts::{AppError, AppResult, VaultMeetingUpdated},
    storage::Store,
};

/// Receives each change the index took in, on the watcher's thread. Must return quickly.
pub type OnVaultUpdate = Arc<dyn Fn(VaultMeetingUpdated) + Send + Sync + 'static>;

/// Records that this app is about to put `bytes` at `path`. Called by `storage/vault.rs` before
/// the file appears there (before the rename), so its event can never arrive first. Cheap, and
/// never fails.
pub fn note_self_write(path: &Path, bytes: &[u8]) {
    let _ = (path, bytes);
}

/// Watches one vault folder. Dropping it stops the FSEvents stream and ends its thread.
pub struct VaultWatcher {
    vault_dir: PathBuf,
    _events: Option<notify::RecommendedWatcher>,
}

impl VaultWatcher {
    /// Starts watching `vault_dir`, and reconciles every meeting file in it once, in the
    /// background.
    pub fn start(vault_dir: &Path, store: Arc<Store>, on_update: OnVaultUpdate) -> AppResult<Self> {
        let _ = (vault_dir, store, on_update);
        Err(AppError::NotImplemented("the vault watcher".into()))
    }

    pub fn vault_dir(&self) -> &Path {
        &self.vault_dir
    }
}

/// Managed state: the watcher for the vault folder in Settings, if there is one.
pub struct VaultWatch {
    store: Arc<Store>,
    on_update: OnVaultUpdate,
    current: Mutex<Option<VaultWatcher>>,
}

impl VaultWatch {
    pub fn new(store: Arc<Store>, on_update: OnVaultUpdate) -> Self {
        Self {
            store,
            on_update,
            current: Mutex::new(None),
        }
    }

    /// Watches `vault_dir`, or nothing for `None`. A no-op when that folder is already watched.
    /// The old folder's stream stops before the new one starts.
    pub fn retarget(&self, vault_dir: Option<&Path>) -> AppResult<()> {
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if current.as_ref().map(VaultWatcher::vault_dir) == vault_dir {
            return Ok(());
        }
        *current = None;
        if let Some(dir) = vault_dir {
            *current = Some(VaultWatcher::start(
                dir,
                Arc::clone(&self.store),
                Arc::clone(&self.on_update),
            )?);
        }
        Ok(())
    }

    /// Stops watching. From `RunEvent::Exit`.
    pub fn stop(&self) {
        let _ = self
            .current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
    }
}

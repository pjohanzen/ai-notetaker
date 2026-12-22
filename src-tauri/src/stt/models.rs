//! Downloads, verifies and deletes local models. Owned by `offline-stt`.
//!
//! The public signatures below are the contract. Bodies returning `NotImplemented` are
//! the Wave 0 baseline.

use std::path::{Path, PathBuf};

use crate::contracts::{AppError, AppResult, ModelId, ModelInfo, ModelProgress};

pub struct ModelStore {
    dir: PathBuf,
}

impl ModelStore {
    /// `dir` is in Application Support: outside the vault, iCloud and the app bundle.
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Every model in the catalogue with its current state.
    pub fn list(&self) -> AppResult<Vec<ModelInfo>> {
        Err(AppError::NotImplemented("model manager".into()))
    }

    /// The `.bin` for Whisper, or the `.mlmodelc` folder for the voice model. `None` unless
    /// every file was verified.
    pub fn installed_path(&self, _id: ModelId) -> Option<PathBuf> {
        None
    }

    /// Downloads to a temporary place, checks SHA-256, then moves into position. Returns
    /// when finished; an interrupted or wrong download leaves nothing behind.
    /// `on_progress` is called at most about 10 times a second.
    pub async fn download(
        &self,
        _id: ModelId,
        _on_progress: Box<dyn Fn(ModelProgress) + Send + Sync>,
    ) -> AppResult<()> {
        Err(AppError::NotImplemented("model manager".into()))
    }

    /// Stops a running download. Does nothing when there is none.
    pub fn cancel(&self, _id: ModelId) {}

    pub fn delete(&self, _id: ModelId) -> AppResult<()> {
        Err(AppError::NotImplemented("model manager".into()))
    }
}

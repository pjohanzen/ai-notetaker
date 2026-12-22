//! Speech-to-text and audio file import. Owned by `stt-import`.
//!
//! The public signatures below are the contract. Bodies returning `NotImplemented` are
//! the Wave 0 baseline: they fail loudly and never return an invented transcript.
//!
//! PLANNED (Phase 2): an offline whisper.cpp provider behind the same `SttProvider`
//! trait. It is deliberately absent rather than stubbed.

use std::path::Path;

use crate::contracts::{AppError, AppResult, BoxFuture, SttProvider};

/// The provider the app transcribes with.
pub fn provider() -> AppResult<Box<dyn SttProvider>> {
    Err(AppError::NotImplemented("speech-to-text".into()))
}

/// Converts the audio of an MP3, MP4, M4A or WAV file to AAC `.m4a` at `dest` using
/// macOS frameworks, in constant memory. Returns the duration in milliseconds.
/// A file with no audio track is `InvalidInput`.
pub fn convert_to_m4a<'a>(_source: &'a Path, _dest: &'a Path) -> BoxFuture<'a, AppResult<i64>> {
    Box::pin(async { Err(AppError::NotImplemented("audio import".into())) })
}

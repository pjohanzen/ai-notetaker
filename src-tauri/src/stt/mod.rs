//! Speech-to-text and audio file import. Owned by `stt-import`.
//!
//! PLANNED (Phase 2): an offline whisper.cpp provider behind the same `SttProvider`
//! trait. It is deliberately absent rather than stubbed.

mod clock;
mod deepgram;
mod import;

use std::path::Path;

use crate::contracts::{AppResult, BoxFuture, SttProvider};

/// The provider the app transcribes with.
pub fn provider() -> AppResult<Box<dyn SttProvider>> {
    Ok(Box::new(deepgram::DeepgramProvider::new()?))
}

/// Converts the audio of an MP3, MP4, M4A or WAV file to AAC `.m4a` at `dest` using
/// macOS frameworks, in constant memory. Returns the duration in milliseconds.
/// A file with no audio track is `InvalidInput`.
pub fn convert_to_m4a<'a>(source: &'a Path, dest: &'a Path) -> BoxFuture<'a, AppResult<i64>> {
    import::convert_to_m4a(source, dest)
}

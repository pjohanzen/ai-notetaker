//! Speech-to-text and audio file import. Owned by `stt-import`.

mod clock;
mod deepgram;
mod glossary;
mod import;
pub mod models;
pub(crate) mod whisper;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::{
    contracts::{AppResult, BoxFuture, PrivacyMode, SttProvider},
    helper::ModelHelper,
    privacy,
};

/// Deepgram. Refuses to exist in Local-Only mode, so no caller can reach it by mistake.
pub fn cloud_provider(mode: PrivacyMode) -> AppResult<Box<dyn SttProvider>> {
    privacy::check_cloud_stt(mode)?;
    Ok(Box::new(deepgram::DeepgramProvider::new()?))
}

/// whisper.cpp on this Mac. Holds no network client.
pub fn local_provider(helper: Arc<ModelHelper>, model_path: PathBuf) -> Box<dyn SttProvider> {
    Box::new(whisper::WhisperLocalProvider::new(helper, model_path))
}

/// Converts the audio of an MP3, MP4, M4A or WAV file to AAC `.m4a` at `dest` using
/// macOS frameworks, in constant memory. Returns the duration in milliseconds.
/// A file with no audio track is `InvalidInput`.
pub fn convert_to_m4a<'a>(source: &'a Path, dest: &'a Path) -> BoxFuture<'a, AppResult<i64>> {
    import::convert_to_m4a(source, dest)
}

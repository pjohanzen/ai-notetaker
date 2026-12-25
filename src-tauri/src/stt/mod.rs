//! Speech-to-text and audio file import. Owned by `stt-import`.

pub mod apple_speech;
mod clock;
mod deepgram;
mod glossary;
mod import;
pub mod models;
#[cfg(test)]
mod qa4_tests;
pub(crate) mod whisper;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::{
    contracts::{
        AppError, AppResult, AppleSpeechAvailability, AppleSpeechStatus, BoxFuture, PrivacyMode,
        STT_LANGUAGES, SttProvider,
    },
    helper::ModelHelper,
    privacy,
};

/// The language to transcribe in, as one of [`STT_LANGUAGES`]; `None` detects it. Any other
/// code is `InvalidInput`.
pub(crate) fn check_language(language: Option<&str>) -> AppResult<Option<&'static str>> {
    let Some(code) = language else {
        return Ok(None);
    };
    STT_LANGUAGES
        .iter()
        .find(|known| **known == code)
        .map(|known| Some(*known))
        .ok_or_else(|| {
            AppError::InvalidInput("That transcription language is not supported.".into())
        })
}

/// Deepgram. Refuses to exist in Local-Only mode, so no caller can reach it by mistake.
pub fn cloud_provider(mode: PrivacyMode) -> AppResult<Box<dyn SttProvider>> {
    privacy::check_cloud_stt(mode)?;
    Ok(Box::new(deepgram::DeepgramProvider::new()?))
}

/// whisper.cpp on this Mac. Holds no network client.
pub fn local_provider(helper: Arc<ModelHelper>, model_path: PathBuf) -> Box<dyn SttProvider> {
    Box::new(whisper::WhisperLocalProvider::new(helper, model_path))
}

/// Apple Speech on this Mac. Holds no network client.
pub fn apple_speech_provider() -> Box<dyn SttProvider> {
    Box::new(apple_speech::AppleSpeechProvider)
}

fn unavailable_apple_speech_status(message: String) -> AppleSpeechStatus {
    AppleSpeechStatus {
        availability: AppleSpeechAvailability::Unavailable,
        message,
        installed_locales: 0,
        locale_installed: false,
    }
}

/// Checks Apple Speech availability off the async runtime thread. `status` blocks on the Swift
/// bridge semaphore, so async callers must not run it directly on a runtime worker. Keeps the
/// synchronous `apple_speech::status` signature for diagnostics and other blocking contexts.
pub(crate) fn apple_speech_status_blocking(language: Option<&str>) -> AppleSpeechStatus {
    let language = language.map(str::to_owned);
    match tokio::runtime::Handle::try_current() {
        Ok(handle) if handle.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(|| {
                handle.block_on(async move {
                    match tokio::task::spawn_blocking(move || {
                        apple_speech::status(language.as_deref())
                    })
                    .await
                    {
                        Ok(status) => status,
                        Err(error) => unavailable_apple_speech_status(format!(
                            "Apple Speech status task stopped: {error}"
                        )),
                    }
                })
            })
        }
        // No active runtime (already a blocking context) or a single-threaded test runtime where
        // `block_in_place` is unavailable: run on a fresh thread and join it.
        _ => match std::thread::Builder::new()
            .name("apple-speech-status".into())
            .spawn(move || apple_speech::status(language.as_deref()))
        {
            Ok(worker) => worker.join().unwrap_or_else(|_| {
                unavailable_apple_speech_status(
                    "Apple Speech status worker stopped unexpectedly.".into(),
                )
            }),
            Err(error) => unavailable_apple_speech_status(format!(
                "Could not start the Apple Speech status worker: {error}"
            )),
        },
    }
}

/// Converts the audio of an MP3, MP4, M4A or WAV file to AAC `.m4a` at `dest` using
/// macOS frameworks, in constant memory. Returns the duration in milliseconds.
/// A file with no audio track is `InvalidInput`.
pub fn convert_to_m4a<'a>(source: &'a Path, dest: &'a Path) -> BoxFuture<'a, AppResult<i64>> {
    import::convert_to_m4a(source, dest)
}

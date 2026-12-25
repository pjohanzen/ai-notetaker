//! Apple Speech (`SpeechAnalyzer` / `SpeechTranscriber`) on-device transcription.
//!
//! Availability comes from the Swift bridge in `swift/SpeechAnalyzerBridge.swift`, which is
//! weak-linked so older macOS versions still launch. Transcription itself is stubbed for now.

use std::ffi::{CString, c_char};

use tokio::sync::mpsc;

use crate::contracts::{
    AppError, AppResult, AppleSpeechAvailability, AppleSpeechStatus, AudioFrame, BoxFuture,
    SegmentDraft, SttBatchRequest, SttEvent, SttProvider, SttStreamRequest,
};

const STATUS_READY: i32 = 0;
const STATUS_ASSET_REQUIRED: i32 = 1;
const STATUS_REQUIRES_MACOS_26: i32 = 2;
const STATUS_UNAVAILABLE: i32 = 3;

unsafe extern "C" {
    fn ai_notetaker_speech_analyzer_status(
        language: *const c_char,
        installed_count_out: *mut u32,
        locale_installed_out: *mut bool,
    ) -> i32;
}

/// Checks whether Apple Speech can transcribe for `language` on this Mac.
pub fn status(language: Option<&str>) -> AppleSpeechStatus {
    let c_language = language.and_then(|code| CString::new(code).ok());
    let language_ptr = c_language
        .as_ref()
        .map_or(std::ptr::null(), |code| code.as_ptr());
    let mut installed_locales: u32 = 0;
    let mut locale_installed = false;
    // SAFETY: The pointer is either null or a valid NUL-terminated string that outlives the call,
    // and both out-pointers are valid for the duration of the call.
    let code = unsafe {
        ai_notetaker_speech_analyzer_status(
            language_ptr,
            &mut installed_locales as *mut u32,
            &mut locale_installed as *mut bool,
        )
    };
    let (availability, message) = match code {
        STATUS_READY => (
            AppleSpeechAvailability::Ready,
            "Apple Speech is ready on this Mac.".to_owned(),
        ),
        STATUS_ASSET_REQUIRED => (
            AppleSpeechAvailability::AssetRequired,
            "Download the Apple Speech model for this language in Settings.".to_owned(),
        ),
        STATUS_REQUIRES_MACOS_26 => (
            AppleSpeechAvailability::RequiresMacos26,
            "Apple Speech requires macOS 26 or later.".to_owned(),
        ),
        STATUS_UNAVAILABLE => (
            AppleSpeechAvailability::Unavailable,
            "Apple Speech is not available for this language on this Mac.".to_owned(),
        ),
        _ => (
            AppleSpeechAvailability::Unavailable,
            "Apple Speech could not be checked on this Mac.".to_owned(),
        ),
    };
    AppleSpeechStatus {
        availability,
        message,
        installed_locales,
        locale_installed,
    }
}

/// Downloads the Apple Speech model for `language`. Not implemented yet.
pub async fn install_asset(language: Option<&str>) -> AppResult<AppleSpeechStatus> {
    let _ = language;
    Err(AppError::NotImplemented(
        "Downloading the Apple Speech model is not implemented yet.".to_owned(),
    ))
}

/// Apple Speech through `SpeechAnalyzer`. Not implemented yet.
#[derive(Debug, Default)]
pub struct AppleSpeechProvider;

impl SttProvider for AppleSpeechProvider {
    fn stream<'a>(
        &'a self,
        _request: SttStreamRequest,
        _frames: mpsc::Receiver<AudioFrame>,
        _events: mpsc::Sender<SttEvent>,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "Apple Speech transcription is not implemented yet.".to_owned(),
            ))
        })
    }

    fn transcribe_file<'a>(
        &'a self,
        _request: SttBatchRequest,
    ) -> BoxFuture<'a, AppResult<Vec<SegmentDraft>>> {
        Box::pin(async {
            Err(AppError::NotImplemented(
                "Apple Speech transcription is not implemented yet.".to_owned(),
            ))
        })
    }
}

//! Offline transcription with whisper.cpp. Owned by `offline-stt`.
//!
//! `WhisperLocalProvider` runs in the app and cuts audio into utterances; `helper_handler`
//! runs in the helper process and owns the model. See `helper.rs` for why.

use std::{path::PathBuf, sync::Arc};

use tokio::sync::mpsc;

use crate::{
    contracts::{
        AppError, AppResult, AudioFrame, BoxFuture, SegmentDraft, SttBatchRequest, SttEvent,
        SttProvider, SttStreamRequest,
    },
    helper::{Handler, ModelHelper},
};

pub(crate) struct WhisperLocalProvider {
    _helper: Arc<ModelHelper>,
    _model_path: PathBuf,
}

impl WhisperLocalProvider {
    pub(crate) fn new(helper: Arc<ModelHelper>, model_path: PathBuf) -> Self {
        Self {
            _helper: helper,
            _model_path: model_path,
        }
    }
}

impl SttProvider for WhisperLocalProvider {
    fn stream<'a>(
        &'a self,
        _request: SttStreamRequest,
        _frames: mpsc::Receiver<AudioFrame>,
        _events: mpsc::Sender<SttEvent>,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async { Err(AppError::NotImplemented("offline transcription".into())) })
    }

    fn transcribe_file<'a>(
        &'a self,
        _request: SttBatchRequest,
    ) -> BoxFuture<'a, AppResult<Vec<SegmentDraft>>> {
        Box::pin(async { Err(AppError::NotImplemented("offline transcription".into())) })
    }
}

pub(crate) fn helper_handler() -> Handler {
    Box::new(|_, _| Err(AppError::NotImplemented("offline transcription".into())))
}

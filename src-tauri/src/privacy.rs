//! Decides what may leave this Mac. Owned by `offline-stt`.
//!
//! Every cloud call passes through here first. The Wave 0 baseline refuses everything.

use crate::contracts::{AppError, AppResult, EmbeddingProviderKind, LlmProviderKind, PrivacyMode};

/// `CloudBlocked` in Local-Only mode. Live audio has no override.
pub fn check_cloud_stt(_mode: PrivacyMode) -> AppResult<()> {
    Err(AppError::NotImplemented("privacy check".into()))
}

/// In Local-Only mode, allows a model that runs on this Mac, or anything when the user
/// overrode this one request. A provider's name is not proof that it is local: Ollama can
/// have a remote `base_url`, and forwards models tagged `cloud` to its own servers.
pub fn check_llm(
    _mode: PrivacyMode,
    _provider: LlmProviderKind,
    _base_url: Option<&str>,
    _model: &str,
    _allow_cloud: bool,
) -> AppResult<()> {
    Err(AppError::NotImplemented("privacy check".into()))
}

/// Same rule for embeddings, which run in the background and so have no override.
pub fn check_embeddings(
    _mode: PrivacyMode,
    _provider: EmbeddingProviderKind,
    _base_url: Option<&str>,
    _model: &str,
) -> AppResult<()> {
    Err(AppError::NotImplemented("privacy check".into()))
}

//! Grounded note enhancement. Owned by `llm-enhance` (Wave 2).
//!
//! The public signatures below are the contract. Bodies returning `NotImplemented` are
//! the Wave 0 baseline: they fail loudly and never return invented notes.

use crate::contracts::{AppError, AppResult, LlmProvider, LlmProviderKind, MeetingDetail};

pub struct Prompt {
    pub system: String,
    pub user: String,
}

pub fn provider(_kind: LlmProviderKind) -> AppResult<Box<dyn LlmProvider>> {
    Err(AppError::NotImplemented("note enhancement".into()))
}

/// Builds the grounded prompt from raw notes, their anchors and the transcript.
/// `InvalidInput` when there is no transcript to ground in.
pub fn build_prompt(_detail: &MeetingDetail) -> AppResult<Prompt> {
    Err(AppError::NotImplemented("note enhancement".into()))
}

/// Checks a response before it is saved: removes citations that point outside the
/// transcript, and rejects an empty response.
pub fn validate_response(_response: &str, _detail: &MeetingDetail) -> AppResult<String> {
    Err(AppError::NotImplemented("note enhancement".into()))
}

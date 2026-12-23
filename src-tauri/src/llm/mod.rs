//! Grounded note enhancement. Owned by the architect since Phase 3.
//!
//! Public signatures in this file are the module contract shared with `commands.rs`.

mod citations;
mod client;
mod prompt;

use crate::contracts::{AppResult, LlmProvider, LlmProviderKind, MeetingDetail};

pub struct Prompt {
    pub system: String,
    pub user: String,
}

pub fn provider(kind: LlmProviderKind) -> AppResult<Box<dyn LlmProvider>> {
    client::provider(kind)
}

/// Builds the grounded prompt from raw notes, their anchors and the transcript.
/// `InvalidInput` when there is no transcript to ground in.
pub fn build_prompt(detail: &MeetingDetail) -> AppResult<Prompt> {
    prompt::build_prompt(detail)
}

/// The grounding `build_prompt` sends: title and date, raw notes with `[MM:SS]` anchor
/// times, and the final transcript as `[MM:SS] Speaker: text` lines. For other prompts over
/// one meeting, such as recipes. `InvalidInput` when there is no transcript.
pub fn grounding(detail: &MeetingDetail) -> AppResult<String> {
    prompt::grounding(detail)
}

/// Checks a response before it is saved: removes citations that point outside the
/// transcript, and rejects an empty response.
pub fn validate_response(response: &str, detail: &MeetingDetail) -> AppResult<String> {
    citations::validate_response(response, detail)
}

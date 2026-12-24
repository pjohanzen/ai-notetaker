//! Grounded note enhancement. Owned by the architect since Phase 3.
//!
//! Public signatures in this file are the module contract shared with `commands.rs`.

mod citations;
mod client;
mod prompt;
mod provenance;
#[cfg(test)]
mod qa4_tests;

use crate::contracts::{AppResult, GlossaryTerm, LlmProvider, LlmProviderKind, MeetingDetail};

pub struct Prompt {
    pub system: String,
    pub user: String,
}

pub fn provider(kind: LlmProviderKind) -> AppResult<Box<dyn LlmProvider>> {
    client::provider(kind)
}

/// Builds the grounded prompt from raw notes, their anchors and the transcript.
/// `InvalidInput` when there is no transcript to ground in.
pub fn build_prompt(detail: &MeetingDetail, glossary: &[GlossaryTerm]) -> AppResult<Prompt> {
    prompt::build_prompt(detail, glossary)
}

/// The grounding `build_prompt` sends: title and date, raw notes with `[MM:SS]` anchor
/// times, the glossary, and the final transcript as `[MM:SS] Speaker: text` lines. For other
/// prompts over one meeting, such as recipes. `InvalidInput` when there is no transcript.
pub fn grounding(detail: &MeetingDetail, glossary: &[GlossaryTerm]) -> AppResult<String> {
    prompt::grounding(detail, glossary)
}

/// Enhanced notes ready to save.
pub struct EnhancedNotes {
    /// Plain Markdown, without a trace of who wrote what.
    pub markdown: String,
    /// The lines that keep the user's own words.
    pub user_lines: Vec<UserLine>,
}

/// A line of the enhanced notes, found again by its text wherever an edit moves it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UserLine(pub String, pub u32);

/// As `validate_response`, for the prompt of `build_prompt`: also takes out the marks that say
/// which lines are the user's, and checks them against the raw notes.
pub fn parse_enhanced(response: &str, detail: &MeetingDetail) -> AppResult<EnhancedNotes> {
    provenance::parse_enhanced(response, detail)
}

/// Maps each line of `enhanced` (as `str::lines()` splits it) to its origin using stored
/// [`UserLine`] entries.
pub(crate) fn line_origins_for(
    enhanced: &str,
    user_lines: &[UserLine],
) -> Vec<crate::contracts::LineOrigin> {
    provenance::line_origins_for(enhanced, user_lines)
}

/// Checks a response before it is saved: removes citations that point outside the
/// transcript, and rejects an empty response.
pub fn validate_response(response: &str, detail: &MeetingDetail) -> AppResult<String> {
    citations::validate_response(response, detail)
}

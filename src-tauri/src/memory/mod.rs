//! Cross-meeting memory: chunking, retrieval, grounded answers and commitments. Owned by
//! `memory-index`.
//!
//! The public signatures below are the contract. Bodies returning `NotImplemented` are
//! the Wave 0 baseline: they fail loudly and never return invented answers or scores.

use crate::{
    contracts::{
        ApiKey, AppError, AppResult, ChatTurn, CommitmentDraft, EmbeddingProvider,
        EmbeddingProviderKind, MeetingDetail, MemoryAnswer, MemoryCitation, RetrievalMode,
    },
    llm::Prompt,
    storage::Store,
};

fn todo<T>(what: &str) -> AppResult<T> {
    Err(AppError::NotImplemented(format!("memory: {what}")))
}

pub struct EmbeddingConfig {
    pub provider: Box<dyn EmbeddingProvider>,
    pub api_key: Option<ApiKey>,
    pub base_url: Option<String>,
    pub model: String,
}

pub struct Passage {
    pub citation: MemoryCitation,
    pub end_ms: Option<i64>,
    pub text: String,
}

pub struct Retrieval {
    /// Best first.
    pub passages: Vec<Passage>,
    pub mode: RetrievalMode,
}

/// `InvalidInput` for `None`.
pub fn embedding_provider(_kind: EmbeddingProviderKind) -> AppResult<Box<dyn EmbeddingProvider>> {
    todo("embedding_provider")
}

/// Brings a meeting's chunks up to date. Unchanged chunks keep their embedding. Uses named
/// speakers where they are known. No network.
pub fn index_meeting(_store: &Store, _meeting_id: &str) -> AppResult<()> {
    todo("index_meeting")
}

/// Indexes finished meetings that have no chunks, such as those from Phase 1. One bad
/// meeting does not stop the rest. Returns how many were indexed.
pub fn index_missing(_store: &Store) -> AppResult<u32> {
    todo("index_missing")
}

/// Embeds every chunk not yet embedded with `config.model`, in small batches. Safe to stop
/// at any point. Returns how many were embedded.
pub async fn embed_pending(_store: &Store, _config: &EmbeddingConfig) -> AppResult<u32> {
    todo("embed_pending")
}

/// Fuses keyword and vector rankings with Reciprocal Rank Fusion. Falls back to keywords
/// when `config` is `None`, nothing is embedded yet, or the provider fails.
pub async fn retrieve(
    _store: &Store,
    _question: &str,
    _config: Option<&EmbeddingConfig>,
    _limit: usize,
) -> AppResult<Retrieval> {
    todo("retrieve")
}

/// `InvalidInput` for a blank question or no passages.
pub fn build_answer_prompt(
    _question: &str,
    _history: &[ChatTurn],
    _retrieval: &Retrieval,
) -> AppResult<Prompt> {
    todo("build_answer_prompt")
}

/// Turns the model's source references into `[[n]]` markers and drops any that were not in
/// `retrieval`.
pub fn parse_answer(_response: &str, _retrieval: &Retrieval) -> AppResult<MemoryAnswer> {
    todo("parse_answer")
}

pub fn build_commitments_prompt(_detail: &MeetingDetail) -> AppResult<Prompt> {
    todo("build_commitments_prompt")
}

/// Keeps only commitments whose time lies inside the transcript. An empty list is a valid
/// answer; unreadable output is an error.
pub fn parse_commitments(
    _response: &str,
    _detail: &MeetingDetail,
) -> AppResult<Vec<CommitmentDraft>> {
    todo("parse_commitments")
}

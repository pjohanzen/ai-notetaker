//! Cross-meeting memory: chunking, retrieval, grounded answers and commitments. Owned by
//! `memory-index`.
//!
//! The public signatures below are the contract.

mod answer;
mod chunk;
mod commitments;
mod embed;
mod retrieve;

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::{
    contracts::{
        ApiKey, AppResult, ChatTurn, CommitmentDraft, EmbeddingProvider, EmbeddingProviderKind,
        MeetingDetail, MemoryAnswer, MemoryCitation, RetrievalMode,
    },
    llm::Prompt,
    storage::Store,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ChunkSource {
    Transcript,
    Notes,
    Enhanced,
}

#[derive(Debug, Clone)]
pub(crate) struct ChunkDraft {
    pub source: ChunkSource,
    pub ordinal: i64,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    pub text: String,
    pub content_hash: String,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingChunk {
    pub rowid: i64,
    pub id: String,
    pub content_hash: String,
    pub text: String,
}

#[derive(Debug, Clone)]
pub(crate) struct ChunkEmbeddingWrite {
    pub id: String,
    pub content_hash: String,
    pub embedding_le: Vec<u8>,
}

#[derive(Debug, Clone)]
pub(crate) struct StoredPassageRow {
    pub meeting_id: String,
    pub meeting_title: String,
    pub created_at: String,
    pub audio_path: Option<String>,
    pub audio_expires_at: Option<String>,
    pub source: ChunkSource,
    pub start_ms: Option<i64>,
    pub end_ms: Option<i64>,
    pub text: String,
}

/// Heap element ordered so the worst candidate sits at the top of a max-`BinaryHeap`
/// (lowest score, or largest `rowid` on an exact tie) for O(1) bounded top-k eviction.
#[derive(Debug, Clone, Copy)]
pub(crate) struct VectorHeapItem {
    pub score: f32,
    pub rowid: i64,
}

impl PartialEq for VectorHeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.score.total_cmp(&other.score) == Ordering::Equal && self.rowid == other.rowid
    }
}

impl Eq for VectorHeapItem {}

impl PartialOrd for VectorHeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for VectorHeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| self.rowid.cmp(&other.rowid))
    }
}

pub(crate) use chunk::chunk_meeting;

pub(crate) fn cosine_top_k_update(
    heap: &mut BinaryHeap<VectorHeapItem>,
    rowid: i64,
    query: &[f32],
    blob_le: &[u8],
    top_k: usize,
    min_cosine: f32,
) {
    retrieve::cosine_top_k_update(heap, rowid, query, blob_le, top_k, min_cosine);
}

pub struct EmbeddingConfig {
    pub provider: Box<dyn EmbeddingProvider>,
    pub api_key: Option<ApiKey>,
    pub base_url: Option<String>,
    pub model: String,
    /// Runs on this Mac. Only then are meetings recorded in Local-Only mode embedded.
    pub local: bool,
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
pub fn embedding_provider(kind: EmbeddingProviderKind) -> AppResult<Box<dyn EmbeddingProvider>> {
    embed::embedding_provider(kind)
}

/// For values that share a line of a prompt with its own markers, so that a title or name
/// cannot start a line of its own.
fn collapse_newlines(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\n', '\r'], " ")
}

/// Brings a meeting's chunks up to date. Unchanged chunks keep their embedding. Uses named
/// speakers where they are known. No network.
pub fn index_meeting(store: &Store, meeting_id: &str) -> AppResult<()> {
    chunk::index_meeting(store, meeting_id)
}

/// Indexes finished meetings that have no chunks, such as those from Phase 1. One bad
/// meeting does not stop the rest. Returns how many were indexed.
pub fn index_missing(store: &Store) -> AppResult<u32> {
    chunk::index_missing(store)
}

/// Embeds every chunk not yet embedded with `config.model`, in small batches. Safe to stop
/// at any point. Returns how many were embedded.
pub async fn embed_pending(store: &Store, config: &EmbeddingConfig) -> AppResult<u32> {
    embed::embed_pending(store, config).await
}

/// Fuses keyword and vector rankings with Reciprocal Rank Fusion. Falls back to keywords
/// when `config` is `None`, nothing is embedded yet, or the provider fails.
///
/// `scope` is `None` for every meeting, `""` for those in the vault folder itself, and a Space's
/// path for that folder and the ones below it. `InvalidInput` for anything else.
pub async fn retrieve(
    store: &Store,
    question: &str,
    config: Option<&EmbeddingConfig>,
    limit: usize,
    scope: Option<&str>,
) -> AppResult<Retrieval> {
    retrieve::retrieve(store, question, config, limit, scope).await
}

/// `InvalidInput` for a blank question or no passages.
pub fn build_answer_prompt(
    question: &str,
    history: &[ChatTurn],
    retrieval: &Retrieval,
) -> AppResult<Prompt> {
    answer::build_answer_prompt(question, history, retrieval)
}

/// Turns the model's source references into `[[n]]` markers and drops any that were not in
/// `retrieval`.
pub fn parse_answer(response: &str, retrieval: &Retrieval) -> AppResult<MemoryAnswer> {
    answer::parse_answer(response, retrieval)
}

pub fn build_commitments_prompt(detail: &MeetingDetail) -> AppResult<Prompt> {
    commitments::build_commitments_prompt(detail)
}

/// Keeps only commitments whose time lies inside the transcript. An empty list is a valid
/// answer; unreadable output is an error.
pub fn parse_commitments(
    response: &str,
    detail: &MeetingDetail,
) -> AppResult<Vec<CommitmentDraft>> {
    commitments::parse_commitments(response, detail)
}

#[cfg(test)]
mod tests;

//! Hybrid retrieval: FTS5 bm25 + streaming vector cosine top-k fused with RRF.

use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::Path;

use chrono::{DateTime, Utc};

use crate::contracts::{AppResult, EmbeddingRequest, MemoryCitation, RRF_K, RetrievalMode};
use crate::storage::{Store, spaces::SpacePath};

use super::embed::normalize_in_place;
use super::{ChunkSource, EmbeddingConfig, Passage, Retrieval, StoredPassageRow, VectorHeapItem};

const TOP_K_PER_SIGNAL: usize = 50;
const MAX_PASSAGES_PER_MEETING: usize = 4;
const MIN_COSINE_SIMILARITY: f32 = 0.3;
const MAX_QUERY_TERMS: usize = 32;
const TRANSCRIPT_OVERLAP_RATIO: f64 = 0.7;

const STOPWORDS: &[&str] = &[
    "a", "about", "after", "an", "and", "are", "as", "at", "be", "before", "by", "can", "could",
    "did", "do", "does", "for", "from", "has", "have", "he", "how", "i", "in", "into", "is", "it",
    "its", "me", "my", "no", "not", "of", "on", "or", "our", "over", "she", "should", "so", "that",
    "the", "their", "them", "they", "this", "to", "was", "we", "were", "what", "when", "where",
    "which", "who", "will", "with", "would", "you", "your",
];

fn is_stopword(term: &str) -> bool {
    let lower = term.to_ascii_lowercase();
    STOPWORDS.binary_search(&lower.as_str()).is_ok()
}

/// Converts arbitrary user input into quoted FTS5 terms joined with `OR`.
/// Every emitted token contains only alphanumeric characters, so no user input can be
/// parsed as FTS5 syntax. Common words are dropped unless dropping them leaves nothing.
pub(super) fn build_memory_fts_query(input: &str) -> Option<String> {
    let mut all_terms: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut current = String::new();

    let mut push_term = |word: &str| {
        if word.is_empty() {
            return;
        }
        let key = word.to_lowercase();
        if seen.insert(key) {
            all_terms.push(word.to_owned());
        }
    };

    for ch in input.chars() {
        if ch.is_alphanumeric() {
            current.push(ch);
        } else if !current.is_empty() {
            push_term(&current);
            current.clear();
        }
    }
    if !current.is_empty() {
        push_term(&current);
    }

    if all_terms.is_empty() {
        return None;
    }

    let filtered: Vec<&str> = all_terms
        .iter()
        .map(String::as_str)
        .filter(|term| !is_stopword(term))
        .collect();
    let chosen: Vec<&str> = if filtered.is_empty() {
        all_terms.iter().map(String::as_str).collect()
    } else {
        filtered
    };

    let terms: Vec<String> = chosen
        .into_iter()
        .take(MAX_QUERY_TERMS)
        .map(|term| format!("\"{term}\""))
        .collect();

    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" OR "))
    }
}

/// Computes Reciprocal Rank Fusion scores (`sum(1 / (k + rank))`, rank starting at 1).
/// Ties break deterministically by ascending `rowid`.
pub(super) fn rrf_fuse(keyword_ids: &[i64], vector_ids: &[i64], k: f64) -> Vec<(i64, f64)> {
    let mut scores: HashMap<i64, f64> =
        HashMap::with_capacity(keyword_ids.len() + vector_ids.len());

    for (idx, &rowid) in keyword_ids.iter().enumerate() {
        let rank = (idx + 1) as f64;
        *scores.entry(rowid).or_insert(0.0) += 1.0 / (k + rank);
    }
    for (idx, &rowid) in vector_ids.iter().enumerate() {
        let rank = (idx + 1) as f64;
        *scores.entry(rowid).or_insert(0.0) += 1.0 / (k + rank);
    }

    let mut ranked: Vec<(i64, f64)> = scores.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked
}

/// Streams one little-endian f32 embedding slice against `query` into a bounded top-k heap.
pub(super) fn cosine_top_k_update(
    heap: &mut BinaryHeap<VectorHeapItem>,
    rowid: i64,
    query: &[f32],
    blob_le: &[u8],
    top_k: usize,
    min_cosine: f32,
) {
    if top_k == 0 {
        return;
    }
    let (chunks, _) = blob_le.as_chunks::<4>();
    let mut dot: f32 = 0.0;
    for (&q, &bytes) in query.iter().zip(chunks) {
        dot += q * f32::from_le_bytes(bytes);
    }
    if !dot.is_finite() || dot < min_cosine {
        return;
    }

    let candidate = VectorHeapItem { score: dot, rowid };
    if heap.len() < top_k {
        heap.push(candidate);
    } else if let Some(&worst) = heap.peek()
        && candidate < worst
    {
        heap.pop();
        heap.push(candidate);
    }
}

fn has_audio(audio_path: Option<&str>, audio_expires_at: Option<&str>, now: DateTime<Utc>) -> bool {
    let Some(path_str) = audio_path.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if let Some(expires_at) = audio_expires_at {
        match DateTime::parse_from_rfc3339(expires_at) {
            Ok(dt) if dt.with_timezone(&Utc) <= now => return false,
            Ok(_) => {}
            Err(_) => return false,
        }
    }
    Path::new(path_str).exists()
}

fn word_set(text: &str) -> HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn transcript_mostly_repeats(candidate: &HashSet<String>, kept: &HashSet<String>) -> bool {
    if candidate.is_empty() {
        return true;
    }
    let overlap = candidate.intersection(kept).count();
    (overlap as f64) / (candidate.len() as f64) >= TRANSCRIPT_OVERLAP_RATIO
}

async fn try_vector_search(
    store: &Store,
    question: &str,
    config: Option<&EmbeddingConfig>,
    scope: Option<&SpacePath>,
) -> Option<Vec<i64>> {
    let config = config?;
    let model = config.model.trim();
    if model.is_empty() {
        return None;
    }

    // Avoid calling the provider when nothing in scope is embedded for this model yet.
    if !store.has_embeddings_for_model(model, scope).ok()? {
        return None;
    }

    // No database lock is held across the embedding request.
    let mut vectors = match config
        .provider
        .embed(EmbeddingRequest {
            api_key: config.api_key.clone(),
            base_url: config.base_url.clone(),
            model: model.to_owned(),
            inputs: vec![question.to_owned()],
        })
        .await
    {
        Ok(v) => v,
        Err(_) => {
            eprintln!("memory: embedding request failed; falling back to keyword search");
            return None;
        }
    };

    if vectors.len() != 1 {
        eprintln!("memory: unexpected embedding count; falling back to keyword search");
        return None;
    }
    let mut query_vec = vectors.pop()?;
    if normalize_in_place(&mut query_vec).is_err() {
        eprintln!("memory: invalid query embedding; falling back to keyword search");
        return None;
    }

    let (rowids, saw_matching_dim) = store
        .rank_chunk_vectors(
            model,
            &query_vec,
            TOP_K_PER_SIGNAL,
            MIN_COSINE_SIMILARITY,
            scope,
        )
        .ok()?;
    if !saw_matching_dim {
        eprintln!("memory: embedding dimension mismatch; falling back to keyword search");
        return None;
    }

    Some(rowids)
}

pub(super) async fn retrieve(
    store: &Store,
    question: &str,
    config: Option<&EmbeddingConfig>,
    limit: usize,
    scope: Option<&str>,
) -> AppResult<Retrieval> {
    let scope = scope.map(SpacePath::parse).transpose()?;
    let scope = scope.as_ref();
    if limit == 0 || question.trim().is_empty() {
        return Ok(Retrieval {
            passages: Vec::new(),
            mode: RetrievalMode::KeywordOnly,
        });
    }

    let keyword_ids = match build_memory_fts_query(question) {
        Some(fts_query) => store.search_chunk_keywords(&fts_query, TOP_K_PER_SIGNAL, scope)?,
        None => Vec::new(),
    };

    let (vector_ids, mode) = match try_vector_search(store, question, config, scope).await {
        Some(ids) => (ids, RetrievalMode::Hybrid),
        None => (Vec::new(), RetrievalMode::KeywordOnly),
    };

    let fused = rrf_fuse(&keyword_ids, &vector_ids, RRF_K);
    if fused.is_empty() {
        return Ok(Retrieval {
            passages: Vec::new(),
            mode,
        });
    }

    let rowids: Vec<i64> = fused.iter().map(|&(rowid, _)| rowid).collect();
    let rows = store.load_chunks_by_rowid(&rowids)?;

    let ordered: Vec<StoredPassageRow> = rowids
        .into_iter()
        .filter_map(|rowid| rows.get(&rowid).cloned())
        .collect();

    let distinct_meetings: HashSet<&str> = ordered.iter().map(|r| r.meeting_id.as_str()).collect();
    let enforce_meeting_cap = distinct_meetings.len() > 1;

    let now = Utc::now();
    let mut passages: Vec<Passage> = Vec::with_capacity(limit.min(ordered.len()));
    let mut per_meeting: HashMap<String, usize> = HashMap::new();
    let mut kept_transcript_words: HashMap<String, Vec<HashSet<String>>> = HashMap::new();

    for row in ordered {
        if passages.len() >= limit {
            break;
        }
        if enforce_meeting_cap
            && per_meeting.get(&row.meeting_id).copied().unwrap_or(0) >= MAX_PASSAGES_PER_MEETING
        {
            continue;
        }

        if row.source == ChunkSource::Transcript {
            let words = word_set(&row.text);
            let existing = kept_transcript_words
                .entry(row.meeting_id.clone())
                .or_default();
            if existing
                .iter()
                .any(|kept| transcript_mostly_repeats(&words, kept))
            {
                continue;
            }
            existing.push(words);
        }

        *per_meeting.entry(row.meeting_id.clone()).or_insert(0) += 1;
        let audio = has_audio(
            row.audio_path.as_deref(),
            row.audio_expires_at.as_deref(),
            now,
        );
        passages.push(Passage {
            citation: MemoryCitation {
                meeting_id: row.meeting_id,
                meeting_title: row.meeting_title,
                created_at: row.created_at,
                start_ms: row.start_ms,
                has_audio: audio,
            },
            end_ms: row.end_ms,
            text: row.text,
        });
    }

    Ok(Retrieval { passages, mode })
}

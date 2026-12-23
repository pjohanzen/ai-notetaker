//! Pure co-pilot state machine: bounded transcript window, agenda suggestion matching, and
//! local FTS5 prior-context recall.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use rusqlite::params;

use crate::{
    contracts::{
        AgendaItem, AgendaOwner, AgendaSuggestion, AppError, AppResult, COPILOT_MAX_CARDS,
        COPILOT_RECALL_INTERVAL_SECS, CopilotContext, MemoryCitation, PriorContextCard,
        TranscriptSegment,
    },
    storage::Store,
};

use super::{
    agenda_seed::truncate_at_word,
    terms::{
        build_fts_or_query, extract_match_terms, extract_recall_terms, split_alphanumeric_words,
    },
};

/// Bounded number of recent final segments kept for prior-context recall.
pub(crate) const WINDOW_MAX_SEGMENTS: usize = 40;
/// Cap on each stored segment's length so memory stays flat even on long monologues.
const SEGMENT_MAX_CHARS: usize = 2_000;
/// How often `Settings::copilot_enabled` is re-read from SQLite.
pub(crate) const SETTINGS_REFRESH_INTERVAL: Duration = Duration::from_secs(10);
/// How often the meeting's agenda items are reloaded from SQLite.
pub(crate) const AGENDA_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
/// Minimum interval between prior-context recall queries.
pub(crate) const RECALL_INTERVAL: Duration = Duration::from_secs(COPILOT_RECALL_INTERVAL_SECS);
/// Maximum distinctive terms included in a recall FTS5 query.
const RECALL_MAX_QUERY_TERMS: usize = 8;
/// Bounded number of candidate chunk rows fetched per recall query.
const RECALL_FETCH_LIMIT: i64 = 24;
/// Target maximum characters for a card's quoted excerpt.
const RECALL_EXCERPT_MAX_CHARS: usize = 280;
/// Minimum length for a single-term agenda item to trigger a suggestion on its own.
const SINGLE_TERM_MIN_CHARS: usize = 5;

/// Tracks which agenda items have already been suggested during one recording.
#[derive(Default)]
pub(crate) struct AgendaMatcher {
    suggested_ids: HashSet<String>,
}

impl AgendaMatcher {
    /// Checks one final segment against the meeting's agenda items. Returns any newly
    /// triggered suggestions. Checked items and previously suggested items are skipped.
    pub(crate) fn match_segment(
        &mut self,
        meeting_id: &str,
        items: &[AgendaItem],
        segment: &TranscriptSegment,
    ) -> Vec<AgendaSuggestion> {
        if !segment.is_final {
            return Vec::new();
        }
        let seg_terms: HashSet<String> = extract_match_terms(&segment.text).into_iter().collect();
        if seg_terms.is_empty() {
            return Vec::new();
        }

        let mut suggestions = Vec::new();
        for item in items {
            if item.checked || self.suggested_ids.contains(&item.id) {
                continue;
            }
            let item_terms = extract_match_terms(&item.text);
            if item_terms.is_empty() {
                continue;
            }
            let matched: Vec<String> = item_terms
                .iter()
                .filter(|term| seg_terms.contains(*term))
                .cloned()
                .collect();

            let enough = matched.len() >= 2
                || (item_terms.len() == 1
                    && matched.len() == 1
                    && item_terms[0].chars().count() >= SINGLE_TERM_MIN_CHARS);

            if enough {
                self.suggested_ids.insert(item.id.clone());
                suggestions.push(AgendaSuggestion {
                    meeting_id: meeting_id.to_owned(),
                    item_id: item.id.clone(),
                    segment_id: segment.id.clone(),
                    timestamp_ms: segment.start_ms,
                    matched_terms: matched,
                });
            }
        }
        suggestions
    }
}

/// Parameters for one blocking prior-context recall query.
#[derive(Debug, Clone)]
pub(crate) struct RecallPlan {
    pub meeting_id: String,
    pub terms: Vec<String>,
    pub fts_query: String,
}

/// Stateful, clock-driven co-pilot engine for a single recording.
pub(crate) struct CopilotEngine {
    meeting_id: String,
    window: VecDeque<String>,
    has_new_text: bool,
    copilot_enabled: bool,
    last_settings_check: Option<Instant>,
    agenda_items: Vec<AgendaItem>,
    last_agenda_check: Option<Instant>,
    matcher: AgendaMatcher,
    last_recall_at: Option<Instant>,
    latest_cards: Vec<PriorContextCard>,
}

impl CopilotEngine {
    pub(crate) fn new(meeting_id: impl Into<String>) -> Self {
        Self {
            meeting_id: meeting_id.into(),
            window: VecDeque::with_capacity(WINDOW_MAX_SEGMENTS),
            has_new_text: false,
            copilot_enabled: false,
            last_settings_check: None,
            agenda_items: Vec::new(),
            last_agenda_check: None,
            matcher: AgendaMatcher::default(),
            last_recall_at: None,
            latest_cards: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn window_len(&self) -> usize {
        self.window.len()
    }

    #[cfg(test)]
    pub(crate) fn latest_cards(&self) -> &[PriorContextCard] {
        &self.latest_cards
    }

    /// Reads `Settings::copilot_enabled` at most once every `SETTINGS_REFRESH_INTERVAL`.
    pub(crate) fn is_enabled(&mut self, store: &Store, now: Instant) -> bool {
        let should_refresh = self
            .last_settings_check
            .is_none_or(|last| now.saturating_duration_since(last) >= SETTINGS_REFRESH_INTERVAL);
        if should_refresh {
            self.copilot_enabled = store
                .settings()
                .map(|settings| settings.copilot_enabled)
                .unwrap_or(false);
            self.last_settings_check = Some(now);
        }
        self.copilot_enabled
    }

    fn refresh_agenda(&mut self, store: &Store, now: Instant) {
        let should_refresh = self
            .last_agenda_check
            .is_none_or(|last| now.saturating_duration_since(last) >= AGENDA_REFRESH_INTERVAL);
        if should_refresh {
            let owner = AgendaOwner::Meeting {
                meeting_id: self.meeting_id.clone(),
            };
            if let Ok(items) = store.agenda_items(&owner) {
                self.agenda_items = items;
            }
            self.last_agenda_check = Some(now);
        }
    }

    /// Processes one transcript segment. Ignores interim segments and does nothing while
    /// `copilot_enabled` is off.
    pub(crate) fn observe_segment(
        &mut self,
        store: &Store,
        segment: &TranscriptSegment,
        now: Instant,
    ) -> Vec<AgendaSuggestion> {
        if !segment.is_final || !self.is_enabled(store, now) {
            return Vec::new();
        }
        let clipped = truncate_at_word(&segment.text, SEGMENT_MAX_CHARS);
        if !clipped.is_empty() {
            if self.window.len() >= WINDOW_MAX_SEGMENTS {
                self.window.pop_front();
            }
            self.window.push_back(clipped);
            self.has_new_text = true;
        }
        self.refresh_agenda(store, now);
        self.matcher
            .match_segment(&self.meeting_id, &self.agenda_items, segment)
    }

    /// Decides whether a recall query should run now, returning the query plan if so.
    pub(crate) fn plan_recall(&mut self, store: &Store, now: Instant) -> Option<RecallPlan> {
        if !self.is_enabled(store, now) || !self.has_new_text {
            return None;
        }
        if let Some(last) = self.last_recall_at
            && now.saturating_duration_since(last) < RECALL_INTERVAL
        {
            return None;
        }

        self.has_new_text = false;
        self.last_recall_at = Some(now);

        let terms = top_window_terms(&self.window, RECALL_MAX_QUERY_TERMS);
        let fts_query = build_fts_or_query(&terms)?;
        Some(RecallPlan {
            meeting_id: self.meeting_id.clone(),
            terms,
            fts_query,
        })
    }

    /// Applies the results of a recall query. Returns `Some(CopilotContext)` only when
    /// non-empty results differ from the cards already shown.
    pub(crate) fn apply_recall_cards(
        &mut self,
        cards: Vec<PriorContextCard>,
    ) -> Option<CopilotContext> {
        if cards.is_empty() || cards == self.latest_cards {
            return None;
        }
        self.latest_cards = cards.clone();
        Some(CopilotContext {
            meeting_id: self.meeting_id.clone(),
            cards,
        })
    }

    /// How long to wait until the next recall is allowed, when new text is waiting.
    pub(crate) fn next_recall_delay(&self, now: Instant) -> Option<Duration> {
        if !self.copilot_enabled || !self.has_new_text {
            return None;
        }
        match self.last_recall_at {
            None => Some(Duration::ZERO),
            Some(last) => Some(RECALL_INTERVAL.saturating_sub(now.saturating_duration_since(last))),
        }
    }

    /// Convenience helper for synchronous tests: plans, runs, and applies recall in one step.
    #[cfg(test)]
    pub(crate) fn tick_recall(
        &mut self,
        store: &Store,
        now: Instant,
    ) -> AppResult<Option<CopilotContext>> {
        let Some(plan) = self.plan_recall(store, now) else {
            return Ok(None);
        };
        let cards = run_recall_query(store, &plan)?;
        Ok(self.apply_recall_cards(cards))
    }
}

/// Selects up to `limit` most frequent distinctive terms from the recent segment window.
fn top_window_terms(window: &VecDeque<String>, limit: usize) -> Vec<String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for segment_text in window {
        for term in extract_recall_terms(segment_text) {
            *counts.entry(term).or_insert(0) += 1;
        }
    }
    let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
    ranked.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| b.0.len().cmp(&a.0.len()))
            .then_with(|| a.0.cmp(&b.0))
    });
    ranked
        .into_iter()
        .take(limit)
        .map(|(term, _)| term)
        .collect()
}

struct RecallRow {
    meeting_id: String,
    meeting_title: String,
    created_at: String,
    audio_path: Option<String>,
    audio_expires_at: Option<String>,
    start_ms: Option<i64>,
    text: String,
    shared_attendees: i64,
}

/// Executes one bounded, parameterized FTS5 recall query over `chunks_fts`, excluding the
/// current meeting and boosting meetings that share attendees with it.
pub(crate) fn run_recall_query(
    store: &Store,
    plan: &RecallPlan,
) -> AppResult<Vec<PriorContextCard>> {
    let rows = store.with_conn(|conn| {
        let mut stmt = conn
            .prepare_cached(
                "WITH candidates AS (
                    SELECT c.rowid AS chunk_rowid,
                           c.meeting_id,
                           m.title,
                           m.created_at,
                           m.audio_path,
                           m.audio_expires_at,
                           c.start_ms,
                           c.text,
                           bm25(chunks_fts) AS bm25_score,
                           (
                               SELECT COUNT(*)
                               FROM meeting_attendees ma_cand
                               JOIN meeting_attendees ma_curr
                                 ON ma_curr.identity = ma_cand.identity
                               WHERE ma_cand.meeting_id = m.id
                                 AND ma_curr.meeting_id = ?2
                           ) AS shared_attendees
                    FROM chunks_fts
                    JOIN meeting_chunks c ON c.rowid = chunks_fts.rowid
                    JOIN meetings m ON m.id = c.meeting_id
                    WHERE chunks_fts MATCH ?1
                      AND c.meeting_id != ?2
                 )
                 SELECT meeting_id, title, created_at, audio_path, audio_expires_at,
                        start_ms, text, shared_attendees
                 FROM candidates
                 ORDER BY (bm25_score - (MIN(shared_attendees, 4) * 2.0)) ASC,
                          created_at DESC,
                          chunk_rowid ASC
                 LIMIT ?3",
            )
            .map_err(|e| AppError::Storage(e.to_string()))?;

        let mapped = stmt
            .query_map(
                params![plan.fts_query, plan.meeting_id, RECALL_FETCH_LIMIT],
                |row| {
                    Ok(RecallRow {
                        meeting_id: row.get(0)?,
                        meeting_title: row.get(1)?,
                        created_at: row.get(2)?,
                        audio_path: row.get(3)?,
                        audio_expires_at: row.get(4)?,
                        start_ms: row.get(5)?,
                        text: row.get(6)?,
                        shared_attendees: row.get(7)?,
                    })
                },
            )
            .map_err(|e| AppError::Storage(e.to_string()))?;

        mapped
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| AppError::Storage(e.to_string()))
    })?;

    let now = Utc::now();
    let mut seen_meetings = HashSet::new();
    let mut cards = Vec::with_capacity(COPILOT_MAX_CARDS);

    for row in rows {
        if !seen_meetings.insert(row.meeting_id.clone()) {
            continue;
        }
        let chunk_words: HashSet<String> =
            split_alphanumeric_words(&row.text).into_iter().collect();
        let matched_terms: Vec<String> = plan
            .terms
            .iter()
            .filter(|term| chunk_words.contains(*term))
            .cloned()
            .collect();
        let excerpt = format_excerpt(&row.text, RECALL_EXCERPT_MAX_CHARS);
        let shared_attendees = u32::try_from(row.shared_attendees.max(0)).unwrap_or(u32::MAX);

        cards.push(PriorContextCard {
            citation: MemoryCitation {
                meeting_id: row.meeting_id,
                meeting_title: row.meeting_title,
                created_at: row.created_at,
                start_ms: row.start_ms,
                has_audio: has_audio(
                    row.audio_path.as_deref(),
                    row.audio_expires_at.as_deref(),
                    now,
                ),
            },
            excerpt,
            matched_terms,
            shared_attendees,
        });

        if cards.len() >= COPILOT_MAX_CARDS {
            break;
        }
    }

    Ok(cards)
}

fn format_excerpt(text: &str, max_chars: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        return collapsed;
    }
    let cut = truncate_at_word(&collapsed, max_chars.saturating_sub(1));
    format!("{cut}…")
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

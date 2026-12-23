//! FTS5 indexing for `notes_fts` and safe prefix search across titles, notes, and transcripts.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::contracts::{AppResult, SearchHit, SearchSource};
use crate::storage::db::storage_err;

const SNIPPET_START: &str = "\u{E000}";
const SNIPPET_END: &str = "\u{E001}";
const SNIPPET_ELLIPSIS: &str = "…";
const SNIPPET_TOKENS: i64 = 16;
const MAX_QUERY_TERMS: usize = 32;
const MAX_HITS_PER_MEETING: usize = 3;

/// Converts arbitrary user input into quoted FTS5 prefix terms.
/// Because every emitted token contains only alphanumeric characters, no user input
/// can trigger an FTS5 syntax error.
pub(crate) fn build_fts_query(input: &str) -> Option<String> {
    let mut terms = Vec::new();
    let mut current = String::new();

    for ch in input.chars() {
        if ch.is_alphanumeric() {
            current.push(ch);
        } else if !current.is_empty() {
            terms.push(format!("\"{current}\"*"));
            current.clear();
            if terms.len() >= MAX_QUERY_TERMS {
                break;
            }
        }
    }
    if !current.is_empty() && terms.len() < MAX_QUERY_TERMS {
        terms.push(format!("\"{current}\"*"));
    }

    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" "))
    }
}

pub(crate) fn upsert_notes_fts(
    conn: &Connection,
    meeting_id: &str,
    title: &str,
    raw_notes: &str,
    enhanced_notes: Option<&str>,
) -> AppResult<()> {
    let enhanced = enhanced_notes.unwrap_or("");
    let exists: Option<i64> = conn
        .prepare_cached("SELECT rowid FROM notes_fts WHERE meeting_id = ?1 LIMIT 1")
        .map_err(storage_err)?
        .query_row(params![meeting_id], |row| row.get(0))
        .optional()
        .map_err(storage_err)?;

    if exists.is_some() {
        conn.prepare_cached(
            "UPDATE notes_fts
             SET title = ?2, raw_notes = ?3, enhanced_notes = ?4
             WHERE meeting_id = ?1",
        )
        .map_err(storage_err)?
        .execute(params![meeting_id, title, raw_notes, enhanced])
        .map_err(storage_err)?;
    } else {
        conn.prepare_cached(
            "INSERT INTO notes_fts (meeting_id, title, raw_notes, enhanced_notes)
             VALUES (?1, ?2, ?3, ?4)",
        )
        .map_err(storage_err)?
        .execute(params![meeting_id, title, raw_notes, enhanced])
        .map_err(storage_err)?;
    }
    Ok(())
}

pub(crate) fn upsert_notes_fts_tx(
    tx: &Transaction<'_>,
    meeting_id: &str,
    title: &str,
    raw_notes: &str,
    enhanced_notes: Option<&str>,
) -> AppResult<()> {
    upsert_notes_fts(tx, meeting_id, title, raw_notes, enhanced_notes)
}

/// Refreshes `notes_fts` if the row is missing or differs from what is currently on disk.
/// Whether the index held anything else.
pub(crate) fn refresh_notes_fts_if_changed(
    conn: &Connection,
    meeting_id: &str,
    title: &str,
    raw_notes: &str,
    enhanced_notes: Option<&str>,
) -> AppResult<bool> {
    let enhanced = enhanced_notes.unwrap_or("");
    let existing: Option<(String, String, String)> = conn
        .prepare_cached(
            "SELECT title, raw_notes, enhanced_notes
             FROM notes_fts WHERE meeting_id = ?1 LIMIT 1",
        )
        .map_err(storage_err)?
        .query_row(params![meeting_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()
        .map_err(storage_err)?;

    let needs_update = match existing {
        Some((t, r, e)) => t != title || r != raw_notes || e != enhanced,
        None => true,
    };
    if needs_update {
        upsert_notes_fts(conn, meeting_id, title, raw_notes, enhanced_notes)?;
    }
    Ok(needs_update)
}

struct RankedHit {
    hit: SearchHit,
    score: f64,
}

/// `include_local_only: false` leaves out meetings recorded in Local-Only mode.
pub(crate) fn search(
    conn: &Connection,
    query: &str,
    limit: u32,
    include_local_only: bool,
) -> AppResult<Vec<SearchHit>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let Some(fts_terms) = build_fts_query(query) else {
        return Ok(Vec::new());
    };

    let limit_usize = limit as usize;
    let fetch_cap =
        i64::try_from(limit_usize.saturating_mul(MAX_HITS_PER_MEETING).max(20)).unwrap_or(200);

    let title_query = format!("title : ({fts_terms})");
    let raw_query = format!("raw_notes : ({fts_terms})");
    let enhanced_query = format!("enhanced_notes : ({fts_terms})");

    let scope = Scope {
        fetch_cap,
        include_local_only,
    };
    let title_hits = query_notes_column(conn, &title_query, 1, SearchSource::Title, scope)?;
    let mut notes_hits = query_notes_column(conn, &raw_query, 2, SearchSource::Notes, scope)?;
    notes_hits.extend(query_notes_column(
        conn,
        &enhanced_query,
        3,
        SearchSource::Notes,
        scope,
    )?);
    let transcript_hits = query_transcript(conn, &fts_terms, scope)?;

    // Lower bm25() values in SQLite FTS5 indicate higher relevance.
    // bm25() scores are only comparable within the same FTS table, so order by
    // source tier (title, notes, transcript) and by relevance within each tier.
    notes_hits.sort_by(|a, b| {
        a.score
            .total_cmp(&b.score)
            .then_with(|| b.hit.created_at.cmp(&a.hit.created_at))
    });

    let mut results = Vec::with_capacity(
        limit_usize.min(title_hits.len() + notes_hits.len() + transcript_hits.len()),
    );
    let mut per_meeting: HashMap<String, usize> = HashMap::new();

    for ranked in title_hits
        .into_iter()
        .chain(notes_hits)
        .chain(transcript_hits)
    {
        if results.len() >= limit_usize {
            break;
        }
        let count = per_meeting
            .entry(ranked.hit.meeting_id.clone())
            .or_insert(0);
        if *count >= MAX_HITS_PER_MEETING {
            continue;
        }
        *count += 1;
        results.push(ranked.hit);
    }

    Ok(results)
}

#[derive(Clone, Copy)]
struct Scope {
    fetch_cap: i64,
    include_local_only: bool,
}

fn query_notes_column(
    conn: &Connection,
    match_expr: &str,
    col_idx: i64,
    source: SearchSource,
    scope: Scope,
) -> AppResult<Vec<RankedHit>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT m.id, m.title, m.created_at,
                    snippet(notes_fts, ?2, ?3, ?4, ?5, ?6),
                    bm25(notes_fts)
             FROM notes_fts
             JOIN meetings m ON m.id = notes_fts.meeting_id
             WHERE notes_fts MATCH ?1 AND (?8 OR m.local_only = 0)
             ORDER BY bm25(notes_fts) ASC, m.created_at DESC
             LIMIT ?7",
        )
        .map_err(storage_err)?;

    let rows = stmt
        .query_map(
            params![
                match_expr,
                col_idx,
                SNIPPET_START,
                SNIPPET_END,
                SNIPPET_ELLIPSIS,
                SNIPPET_TOKENS,
                scope.fetch_cap,
                scope.include_local_only,
            ],
            |row| {
                Ok(RankedHit {
                    hit: SearchHit {
                        meeting_id: row.get(0)?,
                        meeting_title: row.get(1)?,
                        created_at: row.get(2)?,
                        source,
                        snippet: row.get(3)?,
                        start_ms: None,
                    },
                    score: row.get(4)?,
                })
            },
        )
        .map_err(storage_err)?;

    let mut hits = Vec::new();
    for row in rows {
        hits.push(row.map_err(storage_err)?);
    }
    Ok(hits)
}

fn query_transcript(
    conn: &Connection,
    match_expr: &str,
    scope: Scope,
) -> AppResult<Vec<RankedHit>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT m.id, m.title, m.created_at, s.start_ms,
                    snippet(transcript_fts, 0, ?2, ?3, ?4, ?5),
                    bm25(transcript_fts)
             FROM transcript_fts
             JOIN transcript_segments s ON s.rowid = transcript_fts.rowid
             JOIN meetings m ON m.id = s.meeting_id
             WHERE transcript_fts MATCH ?1 AND (?7 OR m.local_only = 0)
             ORDER BY bm25(transcript_fts) ASC, m.created_at DESC
             LIMIT ?6",
        )
        .map_err(storage_err)?;

    let rows = stmt
        .query_map(
            params![
                match_expr,
                SNIPPET_START,
                SNIPPET_END,
                SNIPPET_ELLIPSIS,
                SNIPPET_TOKENS,
                scope.fetch_cap,
                scope.include_local_only,
            ],
            |row| {
                Ok(RankedHit {
                    hit: SearchHit {
                        meeting_id: row.get(0)?,
                        meeting_title: row.get(1)?,
                        created_at: row.get(2)?,
                        source: SearchSource::Transcript,
                        snippet: row.get(4)?,
                        start_ms: Some(row.get(3)?),
                    },
                    score: row.get(5)?,
                })
            },
        )
        .map_err(storage_err)?;

    let mut hits = Vec::new();
    for row in rows {
        hits.push(row.map_err(storage_err)?);
    }
    Ok(hits)
}

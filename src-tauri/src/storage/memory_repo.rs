//! Queries for memory chunks and commitments. Owned by `memory-index`.
//!
//! The public signatures below are the contract.

use std::collections::{HashMap, HashSet, VecDeque};

use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, params, params_from_iter};

use crate::contracts::{
    AppError, AppResult, Commitment, CommitmentDraft, CommitmentFilter, CommitmentHubFilter,
    CommitmentHubPage, CommitmentStatus,
};
use crate::memory::{
    ChunkDraft, ChunkEmbeddingWrite, ChunkSource, PendingChunk, StoredPassageRow, VectorHeapItem,
    cosine_top_k_update,
};

use super::Store;
use super::db::storage_err;
use super::spaces::{SpacePath, scope_json};

fn status_to_str(status: CommitmentStatus) -> &'static str {
    match status {
        CommitmentStatus::Open => "open",
        CommitmentStatus::Done => "done",
    }
}

fn status_from_str(value: &str) -> rusqlite::Result<CommitmentStatus> {
    match value {
        "open" => Ok(CommitmentStatus::Open),
        "done" => Ok(CommitmentStatus::Done),
        other => Err(rusqlite::Error::FromSqlConversionFailure(
            4,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("Unknown commitment status: {other}"),
            )),
        )),
    }
}

fn chunk_source_to_str(source: ChunkSource) -> &'static str {
    match source {
        ChunkSource::Transcript => "transcript",
        ChunkSource::Notes => "notes",
        ChunkSource::Enhanced => "enhanced",
    }
}

fn chunk_source_from_str(value: &str) -> rusqlite::Result<ChunkSource> {
    match value {
        "transcript" => Ok(ChunkSource::Transcript),
        "notes" => Ok(ChunkSource::Notes),
        "enhanced" => Ok(ChunkSource::Enhanced),
        other => Err(rusqlite::Error::FromSqlConversionFailure(
            3,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("Unknown chunk source: {other}"),
            )),
        )),
    }
}

fn optional_trimmed(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn validate_draft(draft: &CommitmentDraft) -> AppResult<(Option<String>, String, Option<String>)> {
    let text = draft.text.trim();
    if text.is_empty() {
        return Err(AppError::InvalidInput(
            "Commitment text cannot be empty.".into(),
        ));
    }
    if let Some(ts) = draft.timestamp_ms
        && ts < 0
    {
        return Err(AppError::InvalidInput(
            "Commitment timestamp must be non-negative.".into(),
        ));
    }
    Ok((
        optional_trimmed(draft.owner.as_deref()),
        text.to_owned(),
        optional_trimmed(draft.due_hint.as_deref()),
    ))
}

/// Normalizes commitment text for duplicate detection: case-insensitive, collapsed
/// whitespace, and trailing punctuation stripped.
pub(crate) fn normalize_commitment_text(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed
        .trim_end_matches(|c: char| {
            c.is_whitespace() || c.is_ascii_punctuation() || matches!(c, '…' | '—' | '–')
        })
        .trim_end();
    trimmed.to_lowercase()
}

fn commitment_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Commitment> {
    let status_str: String = row.get(5)?;
    Ok(Commitment {
        id: row.get(0)?,
        meeting_id: row.get(1)?,
        meeting_title: row.get(2)?,
        owner: row.get(3)?,
        text: row.get(4)?,
        status: status_from_str(&status_str)?,
        due_hint: row.get(6)?,
        timestamp_ms: row.get(7)?,
        created_at: row.get(8)?,
    })
}

fn get_commitment_conn(conn: &Connection, id: &str) -> AppResult<Commitment> {
    conn.prepare_cached(
        "SELECT c.id, c.meeting_id, m.title, c.owner, c.text, c.status,
                c.due_hint, c.timestamp_ms, c.created_at
         FROM commitments c
         JOIN meetings m ON m.id = c.meeting_id
         WHERE c.id = ?1",
    )
    .map_err(storage_err)?
    .query_row(params![id], commitment_from_row)
    .optional()
    .map_err(storage_err)?
    .ok_or_else(|| AppError::NotFound(format!("Commitment not found: {id}")))
}

fn ensure_meeting_exists(conn: &Connection, meeting_id: &str) -> AppResult<String> {
    conn.prepare_cached("SELECT title FROM meetings WHERE id = ?1")
        .map_err(storage_err)?
        .query_row(params![meeting_id], |row| row.get::<_, String>(0))
        .optional()
        .map_err(storage_err)?
        .ok_or_else(|| AppError::NotFound(format!("Meeting not found: {meeting_id}")))
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// As `Store::replace_meeting_chunks`, inside the caller's transaction.
pub(crate) fn replace_meeting_chunks_tx(
    tx: &Transaction<'_>,
    meeting_id: &str,
    chunks: &[ChunkDraft],
) -> AppResult<()> {
    struct ExistingRow {
        id: String,
        start_ms: Option<i64>,
        end_ms: Option<i64>,
        content_hash: String,
        has_embedding: bool,
    }

    let mut existing: HashMap<(ChunkSource, i64), ExistingRow> = HashMap::new();
    {
        let mut stmt = tx
            .prepare_cached(
                "SELECT id, source, ordinal, start_ms, end_ms, content_hash,
                        embedding IS NOT NULL
                 FROM meeting_chunks
                 WHERE meeting_id = ?1",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map(params![meeting_id], |row| {
                let source_str: String = row.get(1)?;
                Ok((
                    chunk_source_from_str(&source_str)?,
                    row.get::<_, i64>(2)?,
                    ExistingRow {
                        id: row.get(0)?,
                        start_ms: row.get(3)?,
                        end_ms: row.get(4)?,
                        content_hash: row.get(5)?,
                        has_embedding: row.get(6)?,
                    },
                ))
            })
            .map_err(storage_err)?;
        for row in rows {
            let (source, ordinal, info) = row.map_err(storage_err)?;
            existing.insert((source, ordinal), info);
        }
    }

    let desired_keys: HashMap<(ChunkSource, i64), &ChunkDraft> =
        chunks.iter().map(|c| ((c.source, c.ordinal), c)).collect();

    // Collect embeddings only from rows that are about to be replaced or deleted, so
    // shifted chunks with identical content keep their embeddings without reloading all blobs.
    type ReusableEmbeddings = HashMap<(ChunkSource, String), VecDeque<(Vec<u8>, String)>>;
    let mut reusable: ReusableEmbeddings = HashMap::new();
    let mut obsolete_ids: Vec<String> = Vec::new();
    for (&(source, ordinal), row) in &existing {
        let kept_in_place = desired_keys
            .get(&(source, ordinal))
            .is_some_and(|draft| draft.content_hash == row.content_hash);
        if kept_in_place {
            continue;
        }
        if row.has_embedding {
            let blob_pair: Option<(Vec<u8>, String)> = tx
                .prepare_cached(
                    "SELECT embedding, embedding_model FROM meeting_chunks
                     WHERE id = ?1 AND embedding IS NOT NULL",
                )
                .map_err(storage_err)?
                .query_row(params![row.id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()
                .map_err(storage_err)?;
            if let Some(pair) = blob_pair {
                reusable
                    .entry((source, row.content_hash.clone()))
                    .or_default()
                    .push_back(pair);
            }
        }
        if !desired_keys.contains_key(&(source, ordinal)) {
            obsolete_ids.push(row.id.clone());
        }
    }

    for id in &obsolete_ids {
        tx.prepare_cached("DELETE FROM meeting_chunks WHERE id = ?1")
            .map_err(storage_err)?
            .execute(params![id])
            .map_err(storage_err)?;
    }

    for chunk in chunks {
        let key = (chunk.source, chunk.ordinal);
        if let Some(old) = existing.get(&key) {
            if old.content_hash == chunk.content_hash {
                if old.start_ms != chunk.start_ms || old.end_ms != chunk.end_ms {
                    tx.prepare_cached(
                        "UPDATE meeting_chunks SET start_ms = ?2, end_ms = ?3 WHERE id = ?1",
                    )
                    .map_err(storage_err)?
                    .execute(params![old.id, chunk.start_ms, chunk.end_ms])
                    .map_err(storage_err)?;
                }
                continue;
            }
            let reused = reusable
                .get_mut(&(chunk.source, chunk.content_hash.clone()))
                .and_then(VecDeque::pop_front);
            let (embedding, embedding_model) = match reused {
                Some((emb, model)) => (Some(emb), Some(model)),
                None => (None, None),
            };
            tx.prepare_cached(
                "UPDATE meeting_chunks
                 SET start_ms = ?2, end_ms = ?3, text = ?4, content_hash = ?5,
                     embedding = ?6, embedding_model = ?7
                 WHERE id = ?1",
            )
            .map_err(storage_err)?
            .execute(params![
                old.id,
                chunk.start_ms,
                chunk.end_ms,
                chunk.text,
                chunk.content_hash,
                embedding,
                embedding_model,
            ])
            .map_err(storage_err)?;
        } else {
            let id = uuid::Uuid::new_v4().to_string();
            let reused = reusable
                .get_mut(&(chunk.source, chunk.content_hash.clone()))
                .and_then(VecDeque::pop_front);
            let (embedding, embedding_model) = match reused {
                Some((emb, model)) => (Some(emb), Some(model)),
                None => (None, None),
            };
            tx.prepare_cached(
                "INSERT INTO meeting_chunks
                    (id, meeting_id, source, ordinal, start_ms, end_ms, text,
                     content_hash, embedding, embedding_model)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )
            .map_err(storage_err)?
            .execute(params![
                id,
                meeting_id,
                chunk_source_to_str(chunk.source),
                chunk.ordinal,
                chunk.start_ms,
                chunk.end_ms,
                chunk.text,
                chunk.content_hash,
                embedding,
                embedding_model,
            ])
            .map_err(storage_err)?;
        }
    }
    Ok(())
}

impl Store {
    /// Open ones first, then newest first.
    pub fn list_commitments(&self, filter: &CommitmentFilter) -> AppResult<Vec<Commitment>> {
        let conn = self.lock_conn();
        let mut sql = String::from(
            "SELECT c.id, c.meeting_id, m.title, c.owner, c.text, c.status,
                    c.due_hint, c.timestamp_ms, c.created_at
             FROM commitments c
             JOIN meetings m ON m.id = c.meeting_id
             WHERE 1 = 1",
        );
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(ref meeting_id) = filter.meeting_id {
            sql.push_str(" AND c.meeting_id = ?");
            args.push(meeting_id.clone().into());
        }
        if let Some(status) = filter.status {
            sql.push_str(" AND c.status = ?");
            args.push(status_to_str(status).to_owned().into());
        }
        sql.push_str(
            " ORDER BY CASE c.status WHEN 'open' THEN 0 ELSE 1 END ASC,
                       c.created_at DESC,
                       c.rowid DESC",
        );

        let mut stmt = conn.prepare(&sql).map_err(storage_err)?;
        let rows = stmt
            .query_map(params_from_iter(args), commitment_from_row)
            .map_err(storage_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
    }

    /// Cross-meeting Commitments Hub. Implemented in Phase 6 Cycle 1.
    pub fn list_commitments_hub(
        &self,
        _filter: &CommitmentHubFilter,
    ) -> AppResult<CommitmentHubPage> {
        Err(AppError::NotImplemented("list_commitments_hub".into()))
    }

    /// One a person wrote. Blank text is `InvalidInput`.
    pub fn create_commitment(
        &self,
        meeting_id: &str,
        draft: &CommitmentDraft,
    ) -> AppResult<Commitment> {
        let (owner, text, due_hint) = validate_draft(draft)?;
        let conn = self.lock_conn();
        let meeting_title = ensure_meeting_exists(&conn, meeting_id)?;
        let id = uuid::Uuid::new_v4().to_string();
        let created_at = now_rfc3339();

        conn.prepare_cached(
            "INSERT INTO commitments
                (id, meeting_id, owner, text, status, due_hint, timestamp_ms, created_at, user_owned)
             VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6, ?7, 1)",
        )
        .map_err(storage_err)?
        .execute(params![
            id,
            meeting_id,
            owner,
            text,
            due_hint,
            draft.timestamp_ms,
            created_at,
        ])
        .map_err(storage_err)?;

        Ok(Commitment {
            id,
            meeting_id: meeting_id.to_owned(),
            meeting_title,
            owner,
            text,
            status: CommitmentStatus::Open,
            due_hint,
            timestamp_ms: draft.timestamp_ms,
            created_at,
        })
    }

    /// Marks it user-owned, so enhancing again leaves it alone.
    pub fn update_commitment(&self, id: &str, draft: &CommitmentDraft) -> AppResult<Commitment> {
        let (owner, text, due_hint) = validate_draft(draft)?;
        let mut conn = self.lock_conn();
        let tx = conn.transaction().map_err(storage_err)?;
        let existing: Option<(String, String)> = tx
            .prepare_cached("SELECT meeting_id, text FROM commitments WHERE id = ?1")
            .map_err(storage_err)?
            .query_row(params![id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()
            .map_err(storage_err)?;
        let Some((meeting_id, old_text)) = existing else {
            return Err(AppError::NotFound(format!("Commitment not found: {id}")));
        };
        let old_key = normalize_commitment_text(&old_text);
        let new_key = normalize_commitment_text(&text);
        if !old_key.is_empty() && old_key != new_key {
            tx.prepare_cached(
                "INSERT OR IGNORE INTO commitment_tombstones (meeting_id, text_key, created_at)
                 VALUES (?1, ?2, ?3)",
            )
            .map_err(storage_err)?
            .execute(params![meeting_id, old_key, now_rfc3339()])
            .map_err(storage_err)?;
        }
        tx.prepare_cached(
            "UPDATE commitments
             SET owner = ?2, text = ?3, due_hint = ?4, timestamp_ms = ?5, user_owned = 1
             WHERE id = ?1",
        )
        .map_err(storage_err)?
        .execute(params![id, owner, text, due_hint, draft.timestamp_ms])
        .map_err(storage_err)?;
        let updated = get_commitment_conn(&tx, id)?;
        tx.commit().map_err(storage_err)?;
        Ok(updated)
    }

    /// Also marks it user-owned.
    pub fn set_commitment_status(
        &self,
        id: &str,
        status: CommitmentStatus,
    ) -> AppResult<Commitment> {
        let conn = self.lock_conn();
        let changed = conn
            .prepare_cached("UPDATE commitments SET status = ?2, user_owned = 1 WHERE id = ?1")
            .map_err(storage_err)?
            .execute(params![id, status_to_str(status)])
            .map_err(storage_err)?;
        if changed == 0 {
            return Err(AppError::NotFound(format!("Commitment not found: {id}")));
        }
        get_commitment_conn(&conn, id)
    }

    pub fn delete_commitment(&self, id: &str) -> AppResult<()> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction().map_err(storage_err)?;
        let existing: Option<(String, String)> = tx
            .prepare_cached("SELECT meeting_id, text FROM commitments WHERE id = ?1")
            .map_err(storage_err)?
            .query_row(params![id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()
            .map_err(storage_err)?;
        let Some((meeting_id, text)) = existing else {
            return Err(AppError::NotFound(format!("Commitment not found: {id}")));
        };
        let text_key = normalize_commitment_text(&text);
        if !text_key.is_empty() {
            tx.prepare_cached(
                "INSERT OR IGNORE INTO commitment_tombstones (meeting_id, text_key, created_at)
                 VALUES (?1, ?2, ?3)",
            )
            .map_err(storage_err)?
            .execute(params![meeting_id, text_key, now_rfc3339()])
            .map_err(storage_err)?;
        }
        tx.prepare_cached("DELETE FROM commitments WHERE id = ?1")
            .map_err(storage_err)?
            .execute(params![id])
            .map_err(storage_err)?;
        tx.commit().map_err(storage_err)?;
        Ok(())
    }

    /// Replaces what earlier enhancement extracted from this meeting. User-owned rows stay
    /// as they are, and a draft that repeats one of them is skipped.
    pub fn replace_extracted_commitments(
        &self,
        meeting_id: &str,
        drafts: &[CommitmentDraft],
    ) -> AppResult<()> {
        let mut conn = self.lock_conn();
        let _ = ensure_meeting_exists(&conn, meeting_id)?;
        let tx = conn.transaction().map_err(storage_err)?;

        tx.prepare_cached("DELETE FROM commitments WHERE meeting_id = ?1 AND user_owned = 0")
            .map_err(storage_err)?
            .execute(params![meeting_id])
            .map_err(storage_err)?;

        let mut seen: HashSet<String> = {
            let mut stmt = tx
                .prepare_cached(
                    "SELECT text FROM commitments WHERE meeting_id = ?1 AND user_owned = 1",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![meeting_id], |row| row.get::<_, String>(0))
                .map_err(storage_err)?;
            let mut set = HashSet::new();
            for row in rows {
                set.insert(normalize_commitment_text(&row.map_err(storage_err)?));
            }
            set
        };
        {
            let mut stmt = tx
                .prepare_cached("SELECT text_key FROM commitment_tombstones WHERE meeting_id = ?1")
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![meeting_id], |row| row.get::<_, String>(0))
                .map_err(storage_err)?;
            for row in rows {
                seen.insert(row.map_err(storage_err)?);
            }
        }

        let created_at = now_rfc3339();
        let mut insert_stmt = tx
            .prepare_cached(
                "INSERT INTO commitments
                    (id, meeting_id, owner, text, status, due_hint, timestamp_ms, created_at, user_owned)
                 VALUES (?1, ?2, ?3, ?4, 'open', ?5, ?6, ?7, 0)",
            )
            .map_err(storage_err)?;

        for draft in drafts {
            let text = draft.text.trim();
            if text.is_empty() {
                continue;
            }
            if let Some(ts) = draft.timestamp_ms
                && ts < 0
            {
                continue;
            }
            let normalized = normalize_commitment_text(text);
            if normalized.is_empty() || !seen.insert(normalized) {
                continue;
            }
            let id = uuid::Uuid::new_v4().to_string();
            let owner = optional_trimmed(draft.owner.as_deref());
            let due_hint = optional_trimmed(draft.due_hint.as_deref());
            insert_stmt
                .execute(params![
                    id,
                    meeting_id,
                    owner,
                    text,
                    due_hint,
                    draft.timestamp_ms,
                    created_at,
                ])
                .map_err(storage_err)?;
        }
        drop(insert_stmt);
        tx.commit().map_err(storage_err)?;
        Ok(())
    }

    /// Chunks that can be embedded, and how many are, with `model`. Pass
    /// `include_local_only` as in `next_unembedded_chunks`.
    pub fn memory_counts(
        &self,
        model: Option<&str>,
        include_local_only: bool,
    ) -> AppResult<(u32, u32)> {
        let conn = self.lock_conn();
        let total: i64 = conn
            .prepare_cached(
                "SELECT COUNT(*) FROM meeting_chunks
                 WHERE ?1 OR meeting_id NOT IN (SELECT id FROM meetings WHERE local_only)",
            )
            .map_err(storage_err)?
            .query_row([include_local_only], |row| row.get(0))
            .map_err(storage_err)?;
        let embedded: i64 = match model.map(str::trim).filter(|m| !m.is_empty()) {
            Some(m) => conn
                .prepare_cached(
                    "SELECT COUNT(*) FROM meeting_chunks
                     WHERE embedding IS NOT NULL AND embedding_model = ?1
                       AND (?2 OR meeting_id NOT IN (SELECT id FROM meetings WHERE local_only))",
                )
                .map_err(storage_err)?
                .query_row(params![m, include_local_only], |row| row.get(0))
                .map_err(storage_err)?,
            None => 0,
        };
        Ok((
            u32::try_from(total).unwrap_or(u32::MAX),
            u32::try_from(embedded).unwrap_or(u32::MAX),
        ))
    }

    // ------------------------------------------------- chunk helpers (crate-internal)

    /// Syncs a meeting's chunks inside a single transaction. Unchanged chunks keep their
    /// row and embedding; shifted chunks with matching `(source, content_hash)` reuse the
    /// existing embedding; obsolete chunks are deleted.
    pub(crate) fn replace_meeting_chunks(
        &self,
        meeting_id: &str,
        chunks: &[ChunkDraft],
    ) -> AppResult<()> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction().map_err(storage_err)?;
        replace_meeting_chunks_tx(&tx, meeting_id, chunks)?;
        tx.commit().map_err(storage_err)
    }

    /// Finished meetings that have no rows in `meeting_chunks`.
    pub(crate) fn list_unindexed_ready_meetings(&self) -> AppResult<Vec<String>> {
        let conn = self.lock_conn();
        let mut stmt = conn
            .prepare_cached(
                "SELECT m.id
                 FROM meetings m
                 WHERE m.status = 'ready'
                   AND NOT EXISTS (
                       SELECT 1 FROM meeting_chunks c WHERE c.meeting_id = m.id
                   )
                 ORDER BY m.created_at ASC, m.id ASC",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(storage_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
    }

    /// Reads up to `limit` chunks missing an embedding for `model` after `after_rowid`.
    /// `include_local_only` must be false when embedding sends the text off this Mac.
    pub(crate) fn next_unembedded_chunks(
        &self,
        model: &str,
        include_local_only: bool,
        after_rowid: i64,
        limit: usize,
    ) -> AppResult<Vec<PendingChunk>> {
        let conn = self.lock_conn();
        let mut stmt = conn
            .prepare_cached(
                "SELECT rowid, id, content_hash, text
                 FROM meeting_chunks
                 WHERE (embedding IS NULL OR embedding_model != ?1)
                   AND rowid > ?2
                   AND (?4 OR meeting_id NOT IN (SELECT id FROM meetings WHERE local_only))
                 ORDER BY rowid ASC
                 LIMIT ?3",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map(
                params![model, after_rowid, limit as i64, include_local_only],
                |row| {
                    Ok(PendingChunk {
                        rowid: row.get(0)?,
                        id: row.get(1)?,
                        content_hash: row.get(2)?,
                        text: row.get(3)?,
                    })
                },
            )
            .map_err(storage_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
    }

    /// Writes embeddings only when each chunk still has the same `content_hash`.
    pub(crate) fn write_chunk_embeddings(
        &self,
        model: &str,
        writes: &[ChunkEmbeddingWrite],
    ) -> AppResult<u32> {
        let mut conn = self.lock_conn();
        let tx = conn.transaction().map_err(storage_err)?;
        let mut updated: u32 = 0;
        {
            let mut stmt = tx
                .prepare_cached(
                    "UPDATE meeting_chunks
                     SET embedding = ?2, embedding_model = ?3
                     WHERE id = ?1 AND content_hash = ?4",
                )
                .map_err(storage_err)?;
            for item in writes {
                let changed = stmt
                    .execute(params![
                        item.id,
                        item.embedding_le,
                        model,
                        item.content_hash
                    ])
                    .map_err(storage_err)?;
                if changed == 1 {
                    updated = updated.saturating_add(1);
                }
            }
        }
        tx.commit().map_err(storage_err)?;
        Ok(updated)
    }

    /// Returns whether any chunk in `scope` is embedded with `model`.
    pub(crate) fn has_embeddings_for_model(
        &self,
        model: &str,
        scope: Option<&SpacePath>,
    ) -> AppResult<bool> {
        let conn = self.lock_conn();
        let spaces = scope_json(&conn, scope)?;
        let found: Option<i64> = conn
            .prepare_cached(
                "SELECT 1 FROM meeting_chunks
                 WHERE embedding IS NOT NULL AND embedding_model = ?1
                   AND (?2 IS NULL OR meeting_id IN
                        (SELECT id FROM meetings
                         WHERE space IN (SELECT value FROM json_each(?2))))
                 LIMIT 1",
            )
            .map_err(storage_err)?
            .query_row(params![model, spaces], |row| row.get(0))
            .optional()
            .map_err(storage_err)?;
        Ok(found.is_some())
    }

    /// Keyword retrieval via FTS5 `bm25()`. `scope` is applied before `limit` is.
    pub(crate) fn search_chunk_keywords(
        &self,
        fts_query: &str,
        limit: usize,
        scope: Option<&SpacePath>,
    ) -> AppResult<Vec<i64>> {
        let conn = self.lock_conn();
        let spaces = scope_json(&conn, scope)?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT c.rowid
                 FROM chunks_fts f
                 JOIN meeting_chunks c ON c.rowid = f.rowid
                 JOIN meetings m ON m.id = c.meeting_id
                 WHERE chunks_fts MATCH ?1
                   AND (?3 IS NULL OR m.space IN (SELECT value FROM json_each(?3)))
                 ORDER BY bm25(chunks_fts) ASC, c.rowid ASC
                 LIMIT ?2",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map(params![fts_query, limit as i64, spaces], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(storage_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
    }

    /// Streams vectors for `model` through a bounded top-k heap without loading all vectors
    /// into memory. Returns `(top_rowids_best_first, saw_matching_dimension)`.
    pub(crate) fn rank_chunk_vectors(
        &self,
        model: &str,
        query: &[f32],
        top_k: usize,
        min_cosine: f32,
        scope: Option<&SpacePath>,
    ) -> AppResult<(Vec<i64>, bool)> {
        let conn = self.lock_conn();
        let spaces = scope_json(&conn, scope)?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT rowid, embedding
                 FROM meeting_chunks
                 WHERE embedding IS NOT NULL AND embedding_model = ?1
                   AND (?2 IS NULL OR meeting_id IN
                        (SELECT id FROM meetings
                         WHERE space IN (SELECT value FROM json_each(?2))))",
            )
            .map_err(storage_err)?;
        let mut rows = stmt.query(params![model, spaces]).map_err(storage_err)?;

        let expected_bytes = query.len().saturating_mul(4);
        let mut heap: std::collections::BinaryHeap<VectorHeapItem> =
            std::collections::BinaryHeap::with_capacity(top_k.saturating_add(1));
        let mut saw_matching_dim = false;

        while let Some(row) = rows.next().map_err(storage_err)? {
            let blob = row
                .get_ref(1)
                .map_err(storage_err)?
                .as_blob()
                .map_err(storage_err)?;
            if blob.len() != expected_bytes {
                continue;
            }
            saw_matching_dim = true;
            let rowid: i64 = row.get(0).map_err(storage_err)?;
            cosine_top_k_update(&mut heap, rowid, query, blob, top_k, min_cosine);
        }

        let mut ranked = heap.into_vec();
        ranked.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then_with(|| a.rowid.cmp(&b.rowid))
        });
        Ok((
            ranked.into_iter().map(|item| item.rowid).collect(),
            saw_matching_dim,
        ))
    }

    /// Fetches chunk and meeting metadata for the requested rowids.
    pub(crate) fn load_chunks_by_rowid(
        &self,
        rowids: &[i64],
    ) -> AppResult<HashMap<i64, StoredPassageRow>> {
        if rowids.is_empty() {
            return Ok(HashMap::new());
        }
        let conn = self.lock_conn();
        let placeholders = std::iter::repeat_n("?", rowids.len())
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT c.rowid, c.meeting_id, m.title, m.created_at, m.audio_path,
                    m.audio_expires_at, c.source, c.start_ms, c.end_ms, c.text
             FROM meeting_chunks c
             JOIN meetings m ON m.id = c.meeting_id
             WHERE c.rowid IN ({placeholders})"
        );
        let mut stmt = conn.prepare(&sql).map_err(storage_err)?;
        let rows = stmt
            .query_map(params_from_iter(rowids.iter().copied()), |row| {
                let source_str: String = row.get(6)?;
                Ok((
                    row.get::<_, i64>(0)?,
                    StoredPassageRow {
                        meeting_id: row.get(1)?,
                        meeting_title: row.get(2)?,
                        created_at: row.get(3)?,
                        audio_path: row.get(4)?,
                        audio_expires_at: row.get(5)?,
                        source: chunk_source_from_str(&source_str)?,
                        start_ms: row.get(7)?,
                        end_ms: row.get(8)?,
                        text: row.get(9)?,
                    },
                ))
            })
            .map_err(storage_err)?;
        let mut map = HashMap::with_capacity(rowids.len());
        for row in rows {
            let (rowid, data) = row.map_err(storage_err)?;
            map.insert(rowid, data);
        }
        Ok(map)
    }
}

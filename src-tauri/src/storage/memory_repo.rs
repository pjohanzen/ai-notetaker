//! Queries for memory chunks and commitments. Owned by `memory-index`.
//!
//! The public signatures below are the contract.

use std::collections::{HashMap, HashSet, VecDeque};

use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, Transaction, params, params_from_iter};

use crate::contracts::{
    AppError, AppResult, Commitment, CommitmentDraft, CommitmentFilter, CommitmentHubFilter,
    CommitmentHubItem, CommitmentHubPage, CommitmentStatus,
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

fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out
}

fn meeting_has_audio(
    audio_path: Option<&str>,
    audio_expires_at: Option<&str>,
    now: &DateTime<Utc>,
) -> bool {
    let Some(_path) = audio_path.map(str::trim).filter(|path| !path.is_empty()) else {
        return false;
    };
    match audio_expires_at {
        None => true,
        Some(expires_at) => DateTime::parse_from_rfc3339(expires_at)
            .is_ok_and(|expires| expires.with_timezone(&Utc) > *now),
    }
}

/// Applies the same folded, stored-spelling Space scope as the MCP tools: exact whole-name
/// matches, case/Unicode-folded, and no LIKE wildcards even when a Space name has `%`, `_` or
/// `\` in it.
fn push_hub_space_filter(
    sql: &mut String,
    args: &mut Vec<rusqlite::types::Value>,
    spaces_json: Option<&str>,
) {
    let Some(spaces) = spaces_json else {
        return;
    };
    sql.push_str(" AND m.space IN (SELECT value FROM json_each(?))");
    args.push(spaces.to_owned().into());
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

    /// Cross-meeting Commitments Hub: one page of items plus status counts and owner choices
    /// over the filtered scope.
    pub fn list_commitments_hub(
        &self,
        filter: &CommitmentHubFilter,
    ) -> AppResult<CommitmentHubPage> {
        let conn = self.lock_conn();
        let space_scope = match filter.space.as_deref() {
            None => None,
            Some(raw) if raw.trim().is_empty() => Some(SpacePath::default()),
            Some(raw) => Some(SpacePath::parse(raw)?),
        };
        let spaces_json = scope_json(&conn, space_scope.as_ref())?;

        let mut base_sql = String::from(
            " FROM commitments c
              JOIN meetings m ON m.id = c.meeting_id
              WHERE 1 = 1",
        );
        let mut base_args: Vec<rusqlite::types::Value> = Vec::new();
        push_hub_space_filter(&mut base_sql, &mut base_args, spaces_json.as_deref());

        if let Some(owner) = filter
            .owner
            .as_deref()
            .map(str::trim)
            .filter(|owner| !owner.is_empty())
        {
            base_sql.push_str(" AND LOWER(COALESCE(c.owner, '')) LIKE ? ESCAPE '\\'");
            base_args.push(format!("%{}%", escape_like(&owner.to_lowercase())).into());
        }
        if let Some(query) = filter
            .query
            .as_deref()
            .map(str::trim)
            .filter(|query| !query.is_empty())
        {
            let pattern = format!("%{}%", escape_like(&query.to_lowercase()));
            base_sql.push_str(
                " AND (LOWER(c.text) LIKE ? ESCAPE '\\'
                    OR LOWER(COALESCE(c.owner, '')) LIKE ? ESCAPE '\\'
                    OR LOWER(COALESCE(c.due_hint, '')) LIKE ? ESCAPE '\\'
                    OR LOWER(m.title) LIKE ? ESCAPE '\\')",
            );
            for _ in 0..4 {
                base_args.push(pattern.clone().into());
            }
        }

        let count_sql = format!(
            "SELECT COALESCE(SUM(CASE WHEN c.status = 'open' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN c.status = 'done' THEN 1 ELSE 0 END), 0){base_sql}"
        );
        let (open_raw, done_raw): (i64, i64) = conn
            .prepare(&count_sql)
            .map_err(storage_err)?
            .query_row(params_from_iter(base_args.iter()), |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .map_err(storage_err)?;
        let open_count = u32::try_from(open_raw).unwrap_or(u32::MAX);
        let done_count = u32::try_from(done_raw).unwrap_or(u32::MAX);
        let total = match filter.status {
            Some(CommitmentStatus::Open) => open_count,
            Some(CommitmentStatus::Done) => done_count,
            None => open_count.saturating_add(done_count),
        };

        let mut owners_sql = String::from(
            "SELECT c.owner
             FROM commitments c
             JOIN meetings m ON m.id = c.meeting_id
             WHERE c.owner IS NOT NULL",
        );
        let mut owners_args = Vec::new();
        push_hub_space_filter(&mut owners_sql, &mut owners_args, spaces_json.as_deref());
        let mut owners_stmt = conn.prepare(&owners_sql).map_err(storage_err)?;
        let owner_rows = owners_stmt
            .query_map(params_from_iter(owners_args), |row| row.get::<_, String>(0))
            .map_err(storage_err)?;
        let mut seen_owners = HashSet::new();
        let mut owners = Vec::new();
        for row in owner_rows {
            let raw = row.map_err(storage_err)?;
            let trimmed = raw.trim();
            if !trimmed.is_empty() && seen_owners.insert(trimmed.to_owned()) {
                owners.push(trimmed.to_owned());
            }
        }
        owners.sort_by(|a, b| {
            a.to_lowercase()
                .cmp(&b.to_lowercase())
                .then_with(|| a.cmp(b))
        });

        let mut item_sql = format!(
            "SELECT c.id, c.meeting_id, m.title, m.created_at, m.space, m.local_only,
                    m.audio_path, m.audio_expires_at, c.owner, c.text, c.status,
                    c.due_hint, c.timestamp_ms, c.created_at{base_sql}"
        );
        let mut item_args = base_args;
        if let Some(status) = filter.status {
            item_sql.push_str(" AND c.status = ?");
            item_args.push(status_to_str(status).to_owned().into());
        }
        item_sql.push_str(
            " ORDER BY CASE c.status WHEN 'open' THEN 0 ELSE 1 END ASC,
                       c.created_at DESC,
                       c.rowid DESC
               LIMIT ? OFFSET ?",
        );
        let limit = filter.limit.unwrap_or(100).clamp(1, 200);
        let offset = filter.offset.unwrap_or(0);
        item_args.push(i64::from(limit).into());
        item_args.push(i64::from(offset).into());

        let now = Utc::now();
        let mut item_stmt = conn.prepare(&item_sql).map_err(storage_err)?;
        let item_rows = item_stmt
            .query_map(params_from_iter(item_args), |row| {
                let status_str: String = row.get(10)?;
                let audio_path: Option<String> = row.get(6)?;
                let audio_expires_at: Option<String> = row.get(7)?;
                Ok(CommitmentHubItem {
                    id: row.get(0)?,
                    meeting_id: row.get(1)?,
                    meeting_title: row.get(2)?,
                    meeting_created_at: row.get(3)?,
                    meeting_space: row.get(4)?,
                    meeting_local_only: row.get::<_, i64>(5)? != 0,
                    meeting_has_audio: meeting_has_audio(
                        audio_path.as_deref(),
                        audio_expires_at.as_deref(),
                        &now,
                    ),
                    owner: row.get(8)?,
                    text: row.get(9)?,
                    status: status_from_str(&status_str)?,
                    due_hint: row.get(11)?,
                    timestamp_ms: row.get(12)?,
                    created_at: row.get(13)?,
                })
            })
            .map_err(storage_err)?;
        let items = item_rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(storage_err)?;

        Ok(CommitmentHubPage {
            items,
            total,
            open_count,
            done_count,
            owners,
        })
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

#[cfg(test)]
mod hub_tests {
    use std::collections::HashSet;
    use std::fs;
    use std::path::PathBuf;

    use rusqlite::params;
    use tempfile::TempDir;

    use crate::contracts::{
        AppError, Commitment, CommitmentDraft, CommitmentHubFilter, CommitmentHubPage,
        CommitmentStatus, Meeting, MeetingStatus, NewMeeting, Settings,
    };
    use crate::storage::Store;
    use crate::storage::db::storage_err;

    struct HubEnv {
        _root: TempDir,
        vault: PathBuf,
        store: Store,
    }

    impl HubEnv {
        fn new() -> Self {
            let root = TempDir::new().unwrap();
            let vault = root.path().join("vault");
            let audio = root.path().join("audio");
            fs::create_dir_all(&vault).unwrap();
            fs::create_dir_all(&audio).unwrap();
            let store = Store::open_with_trasher(
                &root.path().join("data").join("notetaker.sqlite3"),
                &audio,
                Box::new(|_| Ok(())),
            )
            .unwrap();
            store
                .save_settings(&Settings {
                    vault_path: Some(vault.to_string_lossy().into_owned()),
                    ..Settings::default()
                })
                .unwrap();
            Self {
                _root: root,
                vault,
                store,
            }
        }

        fn meeting(&self, title: &str, space: &str, local_only: bool) -> Meeting {
            if !space.is_empty() {
                fs::create_dir_all(self.vault.join(space)).unwrap();
            }
            self.store
                .create_meeting_in(
                    Some(title),
                    MeetingStatus::Ready,
                    &NewMeeting {
                        space: (!space.is_empty()).then(|| space.to_owned()),
                        local_only,
                        ..NewMeeting::default()
                    },
                )
                .unwrap()
        }

        fn commitment(&self, meeting_id: &str, owner: Option<&str>, text: &str) -> Commitment {
            self.store
                .create_commitment(meeting_id, &draft(owner, text, None, None))
                .unwrap()
        }

        fn hub(&self, filter: &CommitmentHubFilter) -> CommitmentHubPage {
            self.store.list_commitments_hub(filter).unwrap()
        }

        fn set_created_at(&self, id: &str, created_at: &str) {
            self.store
                .with_conn(|conn| {
                    conn.execute(
                        "UPDATE commitments SET created_at = ?2 WHERE id = ?1",
                        params![id, created_at],
                    )
                    .map(|_| ())
                    .map_err(storage_err)
                })
                .unwrap();
        }

        fn set_audio_fields(
            &self,
            meeting_id: &str,
            audio_path: Option<&str>,
            audio_expires_at: Option<&str>,
        ) {
            self.store
                .with_conn(|conn| {
                    conn.execute(
                        "UPDATE meetings SET audio_path = ?2, audio_expires_at = ?3 WHERE id = ?1",
                        params![meeting_id, audio_path, audio_expires_at],
                    )
                    .map(|_| ())
                    .map_err(storage_err)
                })
                .unwrap();
        }
    }

    fn draft(
        owner: Option<&str>,
        text: &str,
        due_hint: Option<&str>,
        timestamp_ms: Option<i64>,
    ) -> CommitmentDraft {
        CommitmentDraft {
            owner: owner.map(ToOwned::to_owned),
            text: text.to_owned(),
            due_hint: due_hint.map(ToOwned::to_owned),
            timestamp_ms,
        }
    }

    #[test]
    fn hub_empty_database_returns_empty_page() {
        let env = HubEnv::new();
        let page = env.hub(&CommitmentHubFilter::default());
        assert!(page.items.is_empty());
        assert_eq!(page.total, 0);
        assert_eq!(page.open_count, 0);
        assert_eq!(page.done_count, 0);
        assert!(page.owners.is_empty());
    }

    #[test]
    fn hub_aggregates_across_meetings_spaces_statuses_and_metadata() {
        let env = HubEnv::new();
        let root = env.meeting("Root Sync", "", false);
        let clients = env.meeting("Acme Kickoff", "Clients", false);
        let acme = env.meeting("Acme Follow-up", "Clients/Acme", true);

        let root_c = env
            .store
            .create_commitment(
                &root.id,
                &draft(Some("Zoe"), "Send proposal", Some("by Friday"), Some(4_000)),
            )
            .unwrap();
        let clients_c = env.commitment(&clients.id, Some("alice"), "Review contract");
        let acme_c = env.commitment(&acme.id, None, "Book room");

        env.set_created_at(&root_c.id, "2026-01-01T00:00:00Z");
        env.set_created_at(&clients_c.id, "2026-01-03T00:00:00Z");
        env.set_created_at(&acme_c.id, "2026-01-02T00:00:00Z");
        env.store
            .set_commitment_status(&clients_c.id, CommitmentStatus::Done)
            .unwrap();

        let page = env.hub(&CommitmentHubFilter::default());
        assert_eq!(page.total, 3);
        assert_eq!(page.open_count, 2);
        assert_eq!(page.done_count, 1);
        assert_eq!(page.owners, vec!["alice".to_owned(), "Zoe".to_owned()]);
        let ids: Vec<&str> = page.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                acme_c.id.as_str(),
                root_c.id.as_str(),
                clients_c.id.as_str()
            ]
        );

        let acme_item = page.items.iter().find(|item| item.id == acme_c.id).unwrap();
        assert_eq!(acme_item.meeting_id, acme.id);
        assert_eq!(acme_item.meeting_title, "Acme Follow-up");
        assert_eq!(acme_item.meeting_created_at, acme.created_at);
        assert_eq!(acme_item.meeting_space, "Clients/Acme");
        assert!(acme_item.meeting_local_only);
        assert!(!acme_item.meeting_has_audio);
        assert!(acme_item.owner.is_none());
        assert_eq!(acme_item.text, "Book room");
        assert_eq!(acme_item.status, CommitmentStatus::Open);
        assert!(acme_item.due_hint.is_none());
        assert!(acme_item.timestamp_ms.is_none());
        assert_eq!(acme_item.created_at, "2026-01-02T00:00:00Z");

        let root_item = page.items.iter().find(|item| item.id == root_c.id).unwrap();
        assert_eq!(root_item.meeting_id, root.id);
        assert_eq!(root_item.meeting_title, "Root Sync");
        assert_eq!(root_item.meeting_created_at, root.created_at);
        assert_eq!(root_item.meeting_space, "");
        assert!(!root_item.meeting_local_only);
        assert!(!root_item.meeting_has_audio);
        assert_eq!(root_item.owner.as_deref(), Some("Zoe"));
        assert_eq!(root_item.due_hint.as_deref(), Some("by Friday"));
        assert_eq!(root_item.timestamp_ms, Some(4_000));
        assert_eq!(root_item.status, CommitmentStatus::Open);

        let done_item = page
            .items
            .iter()
            .find(|item| item.id == clients_c.id)
            .unwrap();
        assert_eq!(done_item.status, CommitmentStatus::Done);
        assert_eq!(done_item.meeting_space, "Clients");
    }

    #[test]
    fn hub_space_filter_covers_root_nested_and_rejects_unsafe_paths() {
        let env = HubEnv::new();
        let root_m = env.meeting("Root", "", false);
        let clients_m = env.meeting("Clients", "Clients", false);
        let acme_m = env.meeting("Acme", "Clients/Acme", false);
        let extra_m = env.meeting("Extra", "ClientsExtra", false);
        let root_c = env.commitment(&root_m.id, None, "root item");
        let clients_c = env.commitment(&clients_m.id, None, "clients item");
        let acme_c = env.commitment(&acme_m.id, None, "acme item");
        let extra_c = env.commitment(&extra_m.id, None, "extra item");

        let all = env.hub(&CommitmentHubFilter::default());
        assert_eq!(all.total, 4);

        let root_page = env.hub(&CommitmentHubFilter {
            space: Some(String::new()),
            ..Default::default()
        });
        assert_eq!(root_page.total, 1);
        assert_eq!(root_page.items[0].id, root_c.id);

        let trimmed_root = env.hub(&CommitmentHubFilter {
            space: Some("   ".into()),
            ..Default::default()
        });
        assert_eq!(trimmed_root.total, 1);
        assert_eq!(trimmed_root.items[0].id, root_c.id);

        let clients_page = env.hub(&CommitmentHubFilter {
            space: Some("Clients".into()),
            ..Default::default()
        });
        let mut ids: Vec<&str> = clients_page
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        ids.sort_unstable();
        let mut expected = vec![clients_c.id.as_str(), acme_c.id.as_str()];
        expected.sort_unstable();
        assert_eq!(ids, expected);
        assert_eq!(clients_page.total, 2);
        assert_eq!(clients_page.open_count, 2);
        assert_eq!(clients_page.done_count, 0);
        assert!(clients_page.items.iter().all(|item| item.id != extra_c.id));

        let acme_page = env.hub(&CommitmentHubFilter {
            space: Some("Clients/Acme".into()),
            ..Default::default()
        });
        assert_eq!(acme_page.total, 1);
        assert_eq!(acme_page.items[0].id, acme_c.id);

        for bad in ["../escape", "a\\b"] {
            let err = env
                .store
                .list_commitments_hub(&CommitmentHubFilter {
                    space: Some(bad.into()),
                    ..Default::default()
                })
                .unwrap_err();
            assert!(matches!(err, AppError::InvalidInput(_)), "{bad}: {err:?}");
        }
    }

    #[test]
    fn hub_owner_and_query_filters_are_case_insensitive_and_escape_like() {
        let env = HubEnv::new();
        let m1 = env.meeting("Roadmap Review", "Clients", false);
        let m2 = env.meeting("Hiring Sync", "", false);
        let c1 = env
            .store
            .create_commitment(
                &m1.id,
                &draft(
                    Some("Alice Smith"),
                    "Send 50% discount",
                    Some("by Friday"),
                    None,
                ),
            )
            .unwrap();
        let c2 = env
            .store
            .create_commitment(
                &m1.id,
                &draft(
                    Some("Bob Jones"),
                    "Send 50x discount",
                    Some("next week"),
                    None,
                ),
            )
            .unwrap();
        let c3 = env.commitment(&m1.id, Some("QA_Team"), "Fix a_b issue");
        let c4 = env
            .store
            .create_commitment(
                &m1.id,
                &draft(Some("QAxTeam"), "Fix axb issue", Some("Friday"), None),
            )
            .unwrap();
        let c5 = env
            .store
            .create_commitment(
                &m2.id,
                &draft(Some("Carol"), "Call candidates", Some("by Monday"), None),
            )
            .unwrap();
        let c6 = env
            .store
            .create_commitment(&m2.id, &draft(Some("100% Team"), "Celebrate", None, None))
            .unwrap();

        let owner_page = env.hub(&CommitmentHubFilter {
            owner: Some("  ALICE ".into()),
            ..Default::default()
        });
        assert_eq!(owner_page.total, 1);
        assert_eq!(owner_page.items[0].id, c1.id);

        let trimmed_owner = env.hub(&CommitmentHubFilter {
            owner: Some("   ".into()),
            ..Default::default()
        });
        assert_eq!(trimmed_owner.total, 6);

        let percent_owner = env.hub(&CommitmentHubFilter {
            owner: Some("%".into()),
            ..Default::default()
        });
        assert_eq!(percent_owner.total, 1);
        assert_eq!(percent_owner.items[0].id, c6.id);

        let underscore_owner = env.hub(&CommitmentHubFilter {
            owner: Some("qa_".into()),
            ..Default::default()
        });
        assert_eq!(underscore_owner.total, 1);
        assert_eq!(underscore_owner.items[0].id, c3.id);

        let text_query = env.hub(&CommitmentHubFilter {
            query: Some("CANDIDATES".into()),
            ..Default::default()
        });
        assert_eq!(text_query.total, 1);
        assert_eq!(text_query.items[0].id, c5.id);

        let owner_query = env.hub(&CommitmentHubFilter {
            query: Some("  CAROL ".into()),
            ..Default::default()
        });
        assert_eq!(owner_query.total, 1);
        assert_eq!(owner_query.items[0].id, c5.id);

        let due_query = env.hub(&CommitmentHubFilter {
            query: Some("MONDAY".into()),
            ..Default::default()
        });
        assert_eq!(due_query.total, 1);
        assert_eq!(due_query.items[0].id, c5.id);

        let title_query = env.hub(&CommitmentHubFilter {
            query: Some("roadmap".into()),
            ..Default::default()
        });
        assert_eq!(title_query.total, 4);
        assert!(
            title_query
                .items
                .iter()
                .all(|item| item.meeting_id == m1.id)
        );

        let percent_query = env.hub(&CommitmentHubFilter {
            query: Some("50%".into()),
            ..Default::default()
        });
        assert_eq!(percent_query.total, 1);
        assert_eq!(percent_query.items[0].id, c1.id);

        let underscore_query = env.hub(&CommitmentHubFilter {
            query: Some("a_b".into()),
            ..Default::default()
        });
        assert_eq!(underscore_query.total, 1);
        assert_eq!(underscore_query.items[0].id, c3.id);
        assert!(underscore_query.items.iter().all(|item| item.id != c4.id));

        let combined = env.hub(&CommitmentHubFilter {
            owner: Some("bob".into()),
            query: Some("50x".into()),
            ..Default::default()
        });
        assert_eq!(combined.total, 1);
        assert_eq!(combined.items[0].id, c2.id);
    }

    #[test]
    fn hub_pagination_orders_counts_and_keeps_owner_choices() {
        let env = HubEnv::new();
        let m1 = env.meeting("Alpha", "", false);
        let m2 = env.meeting("Beta", "Clients", false);
        let a = env.commitment(&m1.id, Some("Alice"), "one");
        let b = env.commitment(&m2.id, Some("Bob"), "two");
        let c = env.commitment(&m1.id, Some("Alice"), "three");
        let d = env.commitment(&m2.id, Some("Carol"), "four");
        let e = env.commitment(&m1.id, Some("Bob"), "five");
        env.set_created_at(&a.id, "2026-01-01T00:00:00Z");
        env.set_created_at(&b.id, "2026-01-03T00:00:00Z");
        env.set_created_at(&c.id, "2026-01-04T00:00:00Z");
        env.set_created_at(&d.id, "2026-01-02T00:00:00Z");
        env.set_created_at(&e.id, "2026-01-05T00:00:00Z");
        env.store
            .set_commitment_status(&c.id, CommitmentStatus::Done)
            .unwrap();
        env.store
            .set_commitment_status(&e.id, CommitmentStatus::Done)
            .unwrap();

        let all_owners = vec!["Alice".to_owned(), "Bob".to_owned(), "Carol".to_owned()];
        let ids = |page: &CommitmentHubPage| -> Vec<String> {
            page.items.iter().map(|item| item.id.clone()).collect()
        };

        let first = env.hub(&CommitmentHubFilter {
            limit: Some(2),
            ..Default::default()
        });
        assert_eq!(ids(&first), vec![b.id.clone(), d.id.clone()]);
        assert_eq!(first.total, 5);
        assert_eq!(first.open_count, 3);
        assert_eq!(first.done_count, 2);
        assert_eq!(first.owners, all_owners);

        let second = env.hub(&CommitmentHubFilter {
            limit: Some(2),
            offset: Some(2),
            ..Default::default()
        });
        assert_eq!(ids(&second), vec![a.id.clone(), e.id.clone()]);
        assert_eq!(second.total, 5);
        assert_eq!(second.open_count, 3);
        assert_eq!(second.done_count, 2);
        assert_eq!(second.owners, all_owners);

        let third = env.hub(&CommitmentHubFilter {
            limit: Some(2),
            offset: Some(4),
            ..Default::default()
        });
        assert_eq!(ids(&third), vec![c.id.clone()]);
        assert_eq!(third.total, 5);
        assert_eq!(third.owners, all_owners);

        let beyond = env.hub(&CommitmentHubFilter {
            offset: Some(99),
            ..Default::default()
        });
        assert!(beyond.items.is_empty());
        assert_eq!(beyond.total, 5);
        assert_eq!(beyond.open_count, 3);
        assert_eq!(beyond.done_count, 2);
        assert_eq!(beyond.owners, all_owners);

        let zero_limit = env.hub(&CommitmentHubFilter {
            limit: Some(0),
            ..Default::default()
        });
        assert_eq!(ids(&zero_limit), vec![b.id.clone()]);
        assert_eq!(zero_limit.total, 5);

        let open_page = env.hub(&CommitmentHubFilter {
            status: Some(CommitmentStatus::Open),
            limit: Some(1),
            ..Default::default()
        });
        assert_eq!(ids(&open_page), vec![b.id.clone()]);
        assert_eq!(open_page.total, 3);
        assert_eq!(open_page.open_count, 3);
        assert_eq!(open_page.done_count, 2);
        assert_eq!(open_page.owners, all_owners);

        let done_page = env.hub(&CommitmentHubFilter {
            status: Some(CommitmentStatus::Done),
            ..Default::default()
        });
        assert_eq!(ids(&done_page), vec![e.id.clone(), c.id.clone()]);
        assert_eq!(done_page.total, 2);
        assert_eq!(done_page.open_count, 3);
        assert_eq!(done_page.done_count, 2);
        assert_eq!(done_page.owners, all_owners);

        let alice_page = env.hub(&CommitmentHubFilter {
            owner: Some("alice".into()),
            ..Default::default()
        });
        assert_eq!(ids(&alice_page), vec![a.id.clone(), c.id.clone()]);
        assert_eq!(alice_page.total, 2);
        assert_eq!(alice_page.open_count, 1);
        assert_eq!(alice_page.done_count, 1);
        assert_eq!(alice_page.owners, all_owners);

        let alice_done = env.hub(&CommitmentHubFilter {
            owner: Some("alice".into()),
            status: Some(CommitmentStatus::Done),
            ..Default::default()
        });
        assert_eq!(ids(&alice_done), vec![c.id.clone()]);
        assert_eq!(alice_done.total, 1);
        assert_eq!(alice_done.open_count, 1);
        assert_eq!(alice_done.done_count, 1);
        assert_eq!(alice_done.owners, all_owners);

        let query_page = env.hub(&CommitmentHubFilter {
            query: Some("three".into()),
            ..Default::default()
        });
        assert_eq!(ids(&query_page), vec![c.id.clone()]);
        assert_eq!(query_page.total, 1);
        assert_eq!(query_page.open_count, 0);
        assert_eq!(query_page.done_count, 1);
        assert_eq!(query_page.owners, all_owners);
    }

    #[test]
    fn hub_reports_meeting_has_audio_from_path_and_expiry() {
        let env = HubEnv::new();
        let active = env.meeting("Active Audio", "", false);
        let no_path = env.meeting("No Path", "", false);
        let expired = env.meeting("Expired Audio", "", false);
        let no_expiry = env.meeting("No Expiry", "", false);
        let blank = env.meeting("Blank Path", "", false);
        let malformed = env.meeting("Malformed Expiry", "", false);
        for meeting in [&active, &no_path, &expired, &no_expiry, &blank, &malformed] {
            env.commitment(&meeting.id, None, &format!("item {}", meeting.title));
        }

        env.set_audio_fields(
            &active.id,
            Some("/tmp/active.m4a"),
            Some("2999-01-01T00:00:00Z"),
        );
        env.set_audio_fields(
            &expired.id,
            Some("/tmp/expired.m4a"),
            Some("2000-01-01T00:00:00Z"),
        );
        env.set_audio_fields(&no_expiry.id, Some("/tmp/no_expiry.m4a"), None);
        env.set_audio_fields(&blank.id, Some("   "), Some("2999-01-01T00:00:00Z"));
        env.set_audio_fields(
            &malformed.id,
            Some("/tmp/malformed.m4a"),
            Some("not-a-timestamp"),
        );

        let page = env.hub(&CommitmentHubFilter::default());
        let has_audio = |meeting_id: &str| {
            page.items
                .iter()
                .find(|item| item.meeting_id == meeting_id)
                .unwrap()
                .meeting_has_audio
        };
        assert!(has_audio(&active.id));
        assert!(!has_audio(&no_path.id));
        assert!(!has_audio(&expired.id));
        assert!(has_audio(&no_expiry.id));
        assert!(!has_audio(&blank.id));
        assert!(!has_audio(&malformed.id));
    }

    #[test]
    fn hub_tombstones_keep_deleted_and_rewritten_commitments_from_returning() {
        let env = HubEnv::new();
        let meeting = env.meeting("Planning", "Clients", false);
        env.store
            .replace_extracted_commitments(
                &meeting.id,
                &[
                    draft(Some("Alice"), "Send proposal.", None, None),
                    draft(None, "Draft spec", None, None),
                ],
            )
            .unwrap();

        let initial = env.hub(&CommitmentHubFilter::default());
        assert_eq!(initial.total, 2);
        let deleted = initial
            .items
            .iter()
            .find(|item| item.text == "Send proposal.")
            .unwrap();
        let rewritten = initial
            .items
            .iter()
            .find(|item| item.text == "Draft spec")
            .unwrap();

        env.store.delete_commitment(&deleted.id).unwrap();
        env.store
            .update_commitment(
                &rewritten.id,
                &draft(
                    Some("Bob"),
                    "Draft final spec",
                    Some("Tuesday"),
                    Some(5_000),
                ),
            )
            .unwrap();

        let after_edit = env.hub(&CommitmentHubFilter::default());
        assert_eq!(after_edit.total, 1);
        assert!(after_edit.items.iter().all(|item| item.id != deleted.id));
        assert_eq!(after_edit.items[0].id, rewritten.id);
        assert_eq!(after_edit.items[0].text, "Draft final spec");

        env.store
            .replace_extracted_commitments(
                &meeting.id,
                &[
                    draft(Some("Alice"), "  send   PROPOSAL! ", None, None),
                    draft(None, "draft spec.", None, None),
                    draft(Some("Carol"), "New extracted item", None, None),
                ],
            )
            .unwrap();

        let final_page = env.hub(&CommitmentHubFilter::default());
        assert_eq!(final_page.total, 2);
        let texts: HashSet<&str> = final_page
            .items
            .iter()
            .map(|item| item.text.as_str())
            .collect();
        assert!(texts.contains("Draft final spec"));
        assert!(texts.contains("New extracted item"));
        assert!(
            !texts
                .iter()
                .any(|text| text.to_lowercase().contains("proposal"))
        );
        assert!(!texts.contains("Draft spec"));
    }

    #[test]
    fn hub_like_filters_escape_wildcards_backslashes_and_sql_injection() {
        let env = HubEnv::new();
        let meeting = env.meeting("Injection Review", "", false);
        let create = |owner: &str, text: &str, due_hint: Option<&str>| {
            env.store
                .create_commitment(&meeting.id, &draft(Some(owner), text, due_hint, None))
                .unwrap()
        };
        let percent = create("P%Owner", "Literal 50% off", Some("by Monday"));
        let underscore = create("U_Owner", "Literal a_b", Some("next_week"));
        let backslash = create("B\\Owner", "Literal a\\b", Some("by Friday"));
        let _plain_percent = create("PxOwner", "Literal 50x off", None);
        let _plain_underscore = create("UxOwner", "Literal axb", None);
        let _plain_backslash = create("BxOwner", "Literal axb path", None);

        let expect = |filter: CommitmentHubFilter| -> Vec<String> {
            let page = env.hub(&filter);
            page.items.into_iter().map(|item| item.id).collect()
        };

        assert_eq!(
            expect(CommitmentHubFilter {
                query: Some("%".into()),
                ..Default::default()
            }),
            vec![percent.id.clone()]
        );
        assert_eq!(
            expect(CommitmentHubFilter {
                query: Some("_".into()),
                ..Default::default()
            }),
            vec![underscore.id.clone()]
        );
        assert_eq!(
            expect(CommitmentHubFilter {
                query: Some("\\".into()),
                ..Default::default()
            }),
            vec![backslash.id.clone()]
        );
        assert_eq!(
            expect(CommitmentHubFilter {
                query: Some("50%".into()),
                ..Default::default()
            }),
            vec![percent.id.clone()]
        );
        assert_eq!(
            expect(CommitmentHubFilter {
                query: Some("a_b".into()),
                ..Default::default()
            }),
            vec![underscore.id.clone()]
        );
        assert_eq!(
            expect(CommitmentHubFilter {
                owner: Some("%".into()),
                ..Default::default()
            }),
            vec![percent.id.clone()]
        );
        assert_eq!(
            expect(CommitmentHubFilter {
                owner: Some("u_".into()),
                ..Default::default()
            }),
            vec![underscore.id.clone()]
        );
        assert_eq!(
            expect(CommitmentHubFilter {
                owner: Some("\\".into()),
                ..Default::default()
            }),
            vec![backslash.id.clone()]
        );

        for payload in [
            "%' OR '1'='1",
            "' OR 1=1 --",
            "\"; DROP TABLE commitments; --",
            "%') OR 1=1 --",
        ] {
            for filter in [
                CommitmentHubFilter {
                    query: Some(payload.into()),
                    ..Default::default()
                },
                CommitmentHubFilter {
                    owner: Some(payload.into()),
                    ..Default::default()
                },
            ] {
                let page = env.hub(&filter);
                assert_eq!(page.total, 0, "{payload}");
                assert!(page.items.is_empty(), "{payload}");
            }
        }

        let injection_space = env.hub(&CommitmentHubFilter {
            space: Some("x' OR 1=1 --".into()),
            ..Default::default()
        });
        assert_eq!(injection_space.total, 0);
        assert!(injection_space.items.is_empty());
        assert_eq!(env.hub(&CommitmentHubFilter::default()).total, 6);
    }

    #[test]
    fn hub_clamps_limits_and_handles_extreme_offsets() {
        let env = HubEnv::new();
        let meeting = env.meeting("Bulk", "", false);
        let drafts: Vec<CommitmentDraft> = (0..205)
            .map(|index| {
                draft(
                    None,
                    &format!("Bulk item {index}"),
                    None,
                    Some(i64::from(index)),
                )
            })
            .collect();
        env.store
            .replace_extracted_commitments(&meeting.id, &drafts)
            .unwrap();

        let default_page = env.hub(&CommitmentHubFilter::default());
        assert_eq!(default_page.items.len(), 100);
        assert_eq!(default_page.total, 205);

        let zero_limit = env.hub(&CommitmentHubFilter {
            limit: Some(0),
            ..Default::default()
        });
        assert_eq!(zero_limit.items.len(), 1);
        assert_eq!(zero_limit.total, 205);

        for (limit, expected) in [(1, 1), (200, 200), (201, 200), (9999, 200), (u32::MAX, 200)] {
            let page = env.hub(&CommitmentHubFilter {
                limit: Some(limit),
                ..Default::default()
            });
            assert_eq!(page.items.len(), expected, "limit={limit}");
            assert_eq!(page.total, 205, "limit={limit}");
            assert_eq!(page.open_count, 205, "limit={limit}");
        }

        let last_page = env.hub(&CommitmentHubFilter {
            offset: Some(204),
            limit: Some(10),
            ..Default::default()
        });
        assert_eq!(last_page.items.len(), 1);
        assert_eq!(last_page.total, 205);

        for offset in [205, 9999, u32::MAX] {
            let page = env.hub(&CommitmentHubFilter {
                offset: Some(offset),
                ..Default::default()
            });
            assert!(page.items.is_empty(), "offset={offset}");
            assert_eq!(page.total, 205, "offset={offset}");
            assert_eq!(page.open_count, 205, "offset={offset}");
        }
    }

    #[test]
    fn hub_space_filter_rejects_unsafe_paths_and_escapes_like_wildcards() {
        let env = HubEnv::new();
        let literal = env.meeting("Literal", "Work/a_%", false);
        let longer = env.meeting("Longer", "Work/a_% 2", false);
        let wild = env.meeting("Wild", "Work/abc", false);
        let deep = env.meeting("Deep", "Work/a_%/Deep", false);
        let literal_c = env.commitment(&literal.id, None, "literal");
        let longer_c = env.commitment(&longer.id, None, "longer");
        let wild_c = env.commitment(&wild.id, None, "wild");
        let deep_c = env.commitment(&deep.id, None, "deep");

        let page = env.hub(&CommitmentHubFilter {
            space: Some("Work/a_%".into()),
            ..Default::default()
        });
        let mut ids: Vec<&str> = page.items.iter().map(|item| item.id.as_str()).collect();
        ids.sort_unstable();
        let mut expected = vec![literal_c.id.as_str(), deep_c.id.as_str()];
        expected.sort_unstable();
        assert_eq!(ids, expected);
        assert_eq!(page.total, 2);
        assert!(page.items.iter().all(|item| item.id != longer_c.id));
        assert!(page.items.iter().all(|item| item.id != wild_c.id));

        // Space scope follows the rest of the app: case-folded and matching nested folders,
        // while still using whole names and literal wildcard characters.
        let folded = env.hub(&CommitmentHubFilter {
            space: Some("WORK/A_%".into()),
            ..Default::default()
        });
        let mut folded_ids: Vec<&str> = folded.items.iter().map(|item| item.id.as_str()).collect();
        folded_ids.sort_unstable();
        assert_eq!(folded_ids, expected);
        assert_eq!(folded.total, 2);
        assert!(folded.owners.is_empty());

        for bad in [
            "../x", "a\\b", ".hidden", "/etc", "a//b", "a/", ".", "..", "a/../b",
        ] {
            let error = env
                .store
                .list_commitments_hub(&CommitmentHubFilter {
                    space: Some(bad.into()),
                    ..Default::default()
                })
                .unwrap_err();
            assert!(
                matches!(error, AppError::InvalidInput(_)),
                "{bad}: {error:?}"
            );
        }
        assert_eq!(
            env.store
                .list_commitments_hub(&CommitmentHubFilter::default())
                .unwrap()
                .total,
            4
        );
    }

    #[test]
    fn hub_tombstones_persist_for_delete_and_edit_across_reopen_and_extractions() {
        let root = TempDir::new().unwrap();
        let vault = root.path().join("vault");
        let audio = root.path().join("audio");
        let db = root.path().join("data/db.sqlite3");
        fs::create_dir_all(&vault).unwrap();
        fs::create_dir_all(&audio).unwrap();
        let store = Store::open_with_trasher(&db, &audio, Box::new(|_| Ok(()))).unwrap();
        store
            .save_settings(&Settings {
                vault_path: Some(vault.to_string_lossy().into_owned()),
                ..Settings::default()
            })
            .unwrap();
        let meeting = store
            .create_meeting(Some("Planning"), MeetingStatus::Ready)
            .unwrap();
        store
            .replace_extracted_commitments(
                &meeting.id,
                &[
                    draft(Some("Alice"), "Send proposal.", None, None),
                    draft(None, "Draft spec", None, None),
                    draft(Some("Carol"), "Keep item", None, None),
                ],
            )
            .unwrap();
        let initial = store
            .list_commitments_hub(&CommitmentHubFilter::default())
            .unwrap();
        assert_eq!(initial.total, 3);
        let deleted = initial
            .items
            .iter()
            .find(|item| item.text == "Send proposal.")
            .unwrap();
        let edited = initial
            .items
            .iter()
            .find(|item| item.text == "Draft spec")
            .unwrap();
        store.delete_commitment(&deleted.id).unwrap();
        store
            .update_commitment(
                &edited.id,
                &draft(Some("Bob"), "Draft final spec", Some("Tuesday"), Some(500)),
            )
            .unwrap();

        store
            .replace_extracted_commitments(
                &meeting.id,
                &[
                    draft(None, "  SEND   proposal!!! ", None, None),
                    draft(None, "  DRAFT\tSPEC... ", None, None),
                    draft(None, "Draft final spec", None, None),
                    draft(None, "Keep   item.", None, None),
                    draft(None, "Brand new", None, None),
                ],
            )
            .unwrap();
        let after_replace = store
            .list_commitments_hub(&CommitmentHubFilter::default())
            .unwrap();
        let texts: HashSet<&str> = after_replace
            .items
            .iter()
            .map(|item| item.text.as_str())
            .collect();
        assert_eq!(after_replace.total, 3);
        assert!(texts.contains("Draft final spec"));
        assert!(texts.contains("Brand new"));
        assert!(texts.contains("Keep   item."));
        assert!(!texts.contains("Send proposal."));
        assert!(!texts.contains("Draft spec"));
        assert!(!texts.contains("Draft final spec."));

        // Delete the edited user-owned commitment too, then reopen SQLite.
        let edited_now = after_replace
            .items
            .iter()
            .find(|item| item.text == "Draft final spec")
            .unwrap();
        store.delete_commitment(&edited_now.id).unwrap();
        drop(store);
        let reopened = Store::open_with_trasher(&db, &audio, Box::new(|_| Ok(()))).unwrap();
        reopened
            .replace_extracted_commitments(
                &meeting.id,
                &[
                    draft(None, "send proposal", None, None),
                    draft(None, "draft spec", None, None),
                    draft(None, "DRAFT FINAL SPEC!", None, None),
                ],
            )
            .unwrap();
        let final_page = reopened
            .list_commitments_hub(&CommitmentHubFilter::default())
            .unwrap();
        assert!(final_page.items.is_empty(), "{:?}", final_page.items);
        assert_eq!(final_page.total, 0);
    }
}

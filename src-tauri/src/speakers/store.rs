//! SQLite operations for speakers, voiceprints, and meeting speaker assignments.

use chrono::{SecondsFormat, Utc};
use rusqlite::{OptionalExtension, Transaction, params};

use crate::{
    contracts::{AppError, AppResult, Speaker, SpeakerTarget, VOICE_MIN_ENROLL_MS},
    storage::Store,
};

use super::MAX_VOICEPRINTS_PER_SPEAKER;

fn storage_err(err: impl std::fmt::Display) -> AppError {
    AppError::Storage(err.to_string())
}

fn now_utc() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true)
}

fn sync_meetings(store: &Store, meeting_ids: &[String]) -> AppResult<()> {
    let mut first_err = None;
    for meeting_id in meeting_ids {
        if let Err(err) = store.sync_people(meeting_id)
            && first_err.is_none()
        {
            first_err = Some(err);
        }
    }
    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

fn enforce_voiceprint_limit(tx: &Transaction<'_>, speaker_id: &str) -> AppResult<()> {
    tx.prepare_cached(
        "DELETE FROM speaker_voiceprints
         WHERE speaker_id = ?1
           AND id NOT IN (
               SELECT id FROM speaker_voiceprints
               WHERE speaker_id = ?1
               ORDER BY created_at DESC, rowid DESC
               LIMIT ?2
           )",
    )
    .map_err(storage_err)?
    .execute(params![speaker_id, MAX_VOICEPRINTS_PER_SPEAKER])
    .map_err(storage_err)?;
    Ok(())
}

fn ensure_meeting_exists(tx: &Transaction<'_>, meeting_id: &str) -> AppResult<()> {
    let exists: Option<i64> = tx
        .prepare_cached("SELECT 1 FROM meetings WHERE id = ?1")
        .map_err(storage_err)?
        .query_row(params![meeting_id], |row| row.get(0))
        .optional()
        .map_err(storage_err)?;
    if exists.is_none() {
        return Err(AppError::NotFound(format!(
            "Meeting not found: {meeting_id}"
        )));
    }
    Ok(())
}

fn ensure_label_in_transcript(
    tx: &Transaction<'_>,
    meeting_id: &str,
    label: &str,
) -> AppResult<()> {
    let exists: Option<i64> = tx
        .prepare_cached(
            "SELECT 1 FROM transcript_segments WHERE meeting_id = ?1 AND speaker_label = ?2 LIMIT 1",
        )
        .map_err(storage_err)?
        .query_row(params![meeting_id, label], |row| row.get(0))
        .optional()
        .map_err(storage_err)?;
    if exists.is_none() {
        return Err(AppError::NotFound(
            "Speaker label not found in meeting transcript.".into(),
        ));
    }
    Ok(())
}

fn ensure_speaker_exists(tx: &Transaction<'_>, speaker_id: &str) -> AppResult<()> {
    let exists: Option<i64> = tx
        .prepare_cached("SELECT 1 FROM speakers WHERE id = ?1")
        .map_err(storage_err)?
        .query_row(params![speaker_id], |row| row.get(0))
        .optional()
        .map_err(storage_err)?;
    if exists.is_none() {
        return Err(AppError::NotFound("Speaker not found.".into()));
    }
    Ok(())
}

struct ExistingLabelRow {
    speaker_id: Option<String>,
    state: String,
    embedding: Option<Vec<u8>>,
    model: Option<String>,
}

fn fetch_existing_label_row(
    tx: &Transaction<'_>,
    meeting_id: &str,
    label: &str,
) -> AppResult<Option<ExistingLabelRow>> {
    tx.prepare_cached(
        "SELECT speaker_id, match_state, embedding, embedding_model
         FROM meeting_speakers
         WHERE meeting_id = ?1 AND label = ?2",
    )
    .map_err(storage_err)?
    .query_row(params![meeting_id, label], |row| {
        Ok(ExistingLabelRow {
            speaker_id: row.get(0)?,
            state: row.get(1)?,
            embedding: row.get(2)?,
            model: row.get(3)?,
        })
    })
    .optional()
    .map_err(storage_err)
}

fn delete_label_voiceprint(
    tx: &Transaction<'_>,
    meeting_id: &str,
    speaker_id: &str,
    embedding: &[u8],
    model: &str,
) -> AppResult<()> {
    tx.prepare_cached(
        "DELETE FROM speaker_voiceprints
         WHERE meeting_id = ?1 AND speaker_id = ?2
           AND embedding = ?3 AND embedding_model = ?4",
    )
    .map_err(storage_err)?
    .execute(params![meeting_id, speaker_id, embedding, model])
    .map_err(storage_err)?;
    Ok(())
}

/// Each method that changes a meeting's speakers finishes with [`Store::sync_people`].
impl Store {
    /// By name.
    pub fn list_speakers(&self) -> AppResult<Vec<Speaker>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT
                        s.id,
                        s.name,
                        (SELECT COUNT(*) FROM speaker_voiceprints vp WHERE vp.speaker_id = s.id),
                        (SELECT COUNT(DISTINCT ms.meeting_id)
                         FROM meeting_speakers ms
                         WHERE ms.speaker_id = s.id AND ms.match_state IN ('auto', 'confirmed'))
                     FROM speakers s
                     ORDER BY s.name COLLATE NOCASE ASC, s.id ASC",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map([], |row| {
                    let voiceprints: i64 = row.get(2)?;
                    let meetings: i64 = row.get(3)?;
                    Ok(Speaker {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        voiceprints: u32::try_from(voiceprints).unwrap_or(0),
                        meetings: u32::try_from(meetings).unwrap_or(0),
                    })
                })
                .map_err(storage_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
        })
    }

    /// Confirms who a voice is. Also stores its voiceprint when there is an embedding with
    /// enough speech behind it; naming works without one.
    pub fn assign_speaker(
        &self,
        meeting_id: &str,
        label: &str,
        target: &SpeakerTarget,
    ) -> AppResult<()> {
        if label == "Me" {
            return Err(AppError::InvalidInput(
                "The Me label cannot be assigned.".into(),
            ));
        }

        let trimmed_new_name = match target {
            SpeakerTarget::New { name } => {
                let trimmed = name.trim();
                if trimmed.is_empty() {
                    return Err(AppError::InvalidInput(
                        "Speaker name cannot be blank.".into(),
                    ));
                }
                Some(trimmed.to_owned())
            }
            SpeakerTarget::Existing { .. } => None,
        };

        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            ensure_meeting_exists(&tx, meeting_id)?;
            ensure_label_in_transcript(&tx, meeting_id, label)?;

            let target_id = match target {
                SpeakerTarget::Existing { speaker_id } => {
                    ensure_speaker_exists(&tx, speaker_id)?;
                    speaker_id.clone()
                }
                SpeakerTarget::New { .. } => {
                    let id = uuid::Uuid::new_v4().to_string();
                    let name = trimmed_new_name
                        .as_deref()
                        .ok_or_else(|| AppError::InvalidInput("Speaker name cannot be blank.".into()))?;
                    tx.prepare_cached(
                        "INSERT INTO speakers (id, name, created_at) VALUES (?1, ?2, ?3)",
                    )
                    .map_err(storage_err)?
                    .execute(params![id, name, now_utc()])
                    .map_err(storage_err)?;
                    id
                }
            };

            let existing: Option<(Option<Vec<u8>>, Option<String>, i64)> = tx
                .prepare_cached(
                    "SELECT embedding, embedding_model, speech_ms
                     FROM meeting_speakers
                     WHERE meeting_id = ?1 AND label = ?2",
                )
                .map_err(storage_err)?
                .query_row(params![meeting_id, label], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .optional()
                .map_err(storage_err)?;

            tx.prepare_cached(
                "INSERT INTO meeting_speakers
                    (meeting_id, label, speaker_id, match_state, score, embedding, embedding_model, speech_ms)
                 VALUES (?1, ?2, ?3, 'confirmed', NULL, NULL, NULL, 0)
                 ON CONFLICT(meeting_id, label) DO UPDATE SET
                    speaker_id = excluded.speaker_id,
                    match_state = 'confirmed',
                    score = NULL",
            )
            .map_err(storage_err)?
            .execute(params![meeting_id, label, target_id])
            .map_err(storage_err)?;

            if let Some((Some(embedding), Some(model), speech_ms)) = existing {
                // Re-assigning replaces any voiceprint this meeting previously contributed via this label.
                tx.prepare_cached(
                    "DELETE FROM speaker_voiceprints
                     WHERE meeting_id = ?1 AND embedding = ?2 AND embedding_model = ?3",
                )
                .map_err(storage_err)?
                .execute(params![meeting_id, embedding, model])
                .map_err(storage_err)?;

                if speech_ms >= VOICE_MIN_ENROLL_MS {
                    let vp_id = uuid::Uuid::new_v4().to_string();
                    tx.prepare_cached(
                        "INSERT INTO speaker_voiceprints
                            (id, speaker_id, meeting_id, embedding, embedding_model, speech_ms, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    )
                    .map_err(storage_err)?
                    .execute(params![
                        vp_id,
                        target_id,
                        meeting_id,
                        embedding,
                        model,
                        speech_ms,
                        now_utc(),
                    ])
                    .map_err(storage_err)?;
                    enforce_voiceprint_limit(&tx, &target_id)?;
                }
            }

            tx.commit().map_err(storage_err)?;
            Ok(())
        })?;

        self.sync_people(meeting_id)
    }

    /// Undoes an automatic or confirmed name, and removes any voiceprint this meeting
    /// contributed through it.
    pub fn clear_speaker(&self, meeting_id: &str, label: &str) -> AppResult<()> {
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            let Some(existing) = fetch_existing_label_row(&tx, meeting_id, label)? else {
                return Err(AppError::NotFound("Speaker label not found.".into()));
            };

            if let (Some(speaker_id), Some(embedding), Some(model)) =
                (existing.speaker_id, existing.embedding, existing.model)
            {
                delete_label_voiceprint(&tx, meeting_id, &speaker_id, &embedding, &model)?;
            }

            tx.prepare_cached(
                "UPDATE meeting_speakers
                 SET speaker_id = NULL, match_state = 'unknown', score = NULL
                 WHERE meeting_id = ?1 AND label = ?2",
            )
            .map_err(storage_err)?
            .execute(params![meeting_id, label])
            .map_err(storage_err)?;

            tx.commit().map_err(storage_err)?;
            Ok(())
        })?;

        self.sync_people(meeting_id)
    }

    /// Says no to a suggestion.
    pub fn dismiss_speaker(&self, meeting_id: &str, label: &str) -> AppResult<()> {
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            let existing = fetch_existing_label_row(&tx, meeting_id, label)?;

            match existing {
                Some(row) => {
                    if row.state == "confirmed"
                        && let (Some(speaker_id), Some(embedding), Some(model)) =
                            (row.speaker_id, row.embedding, row.model)
                    {
                        delete_label_voiceprint(&tx, meeting_id, &speaker_id, &embedding, &model)?;
                    }
                    tx.prepare_cached(
                        "UPDATE meeting_speakers
                         SET speaker_id = NULL, match_state = 'dismissed', score = NULL
                         WHERE meeting_id = ?1 AND label = ?2",
                    )
                    .map_err(storage_err)?
                    .execute(params![meeting_id, label])
                    .map_err(storage_err)?;
                }
                None => {
                    ensure_meeting_exists(&tx, meeting_id)?;
                    ensure_label_in_transcript(&tx, meeting_id, label)?;
                    tx.prepare_cached(
                        "INSERT INTO meeting_speakers
                            (meeting_id, label, speaker_id, match_state, score, embedding, embedding_model, speech_ms)
                         VALUES (?1, ?2, NULL, 'dismissed', NULL, NULL, NULL, 0)",
                    )
                    .map_err(storage_err)?
                    .execute(params![meeting_id, label])
                    .map_err(storage_err)?;
                }
            }

            tx.commit().map_err(storage_err)?;
            Ok(())
        })?;

        self.sync_people(meeting_id)
    }

    pub fn rename_speaker(&self, id: &str, name: &str) -> AppResult<()> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AppError::InvalidInput(
                "Speaker name cannot be blank.".into(),
            ));
        }

        let affected = self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            let changed = tx
                .prepare_cached("UPDATE speakers SET name = ?2 WHERE id = ?1")
                .map_err(storage_err)?
                .execute(params![id, trimmed])
                .map_err(storage_err)?;
            if changed == 0 {
                return Err(AppError::NotFound("Speaker not found.".into()));
            }
            let meeting_ids = {
                let mut stmt = tx
                    .prepare_cached(
                        "SELECT DISTINCT meeting_id
                         FROM meeting_speakers
                         WHERE speaker_id = ?1 AND match_state IN ('auto', 'confirmed')
                         ORDER BY meeting_id ASC",
                    )
                    .map_err(storage_err)?;
                let rows = stmt
                    .query_map(params![id], |row| row.get::<_, String>(0))
                    .map_err(storage_err)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)?
            };
            tx.commit().map_err(storage_err)?;
            Ok(meeting_ids)
        })?;

        sync_meetings(self, &affected)
    }

    /// Moves every meeting and voiceprint of `from` to `into`, then deletes `from`.
    pub fn merge_speakers(&self, from: &str, into: &str) -> AppResult<()> {
        if from == into {
            return Err(AppError::InvalidInput(
                "Cannot merge a speaker into themselves.".into(),
            ));
        }

        let affected = self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            ensure_speaker_exists(&tx, from)?;
            ensure_speaker_exists(&tx, into)?;

            let meeting_ids = {
                let mut stmt = tx
                    .prepare_cached(
                        "SELECT DISTINCT meeting_id
                         FROM meeting_speakers
                         WHERE speaker_id = ?1 AND match_state IN ('auto', 'confirmed')
                         ORDER BY meeting_id ASC",
                    )
                    .map_err(storage_err)?;
                let rows = stmt
                    .query_map(params![from], |row| row.get::<_, String>(0))
                    .map_err(storage_err)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)?
            };

            tx.prepare_cached(
                "UPDATE speaker_voiceprints SET speaker_id = ?2 WHERE speaker_id = ?1",
            )
            .map_err(storage_err)?
            .execute(params![from, into])
            .map_err(storage_err)?;
            enforce_voiceprint_limit(&tx, into)?;

            tx.prepare_cached("UPDATE meeting_speakers SET speaker_id = ?2 WHERE speaker_id = ?1")
                .map_err(storage_err)?
                .execute(params![from, into])
                .map_err(storage_err)?;

            tx.prepare_cached("DELETE FROM speakers WHERE id = ?1")
                .map_err(storage_err)?
                .execute(params![from])
                .map_err(storage_err)?;

            tx.commit().map_err(storage_err)?;
            Ok(meeting_ids)
        })?;

        sync_meetings(self, &affected)
    }

    /// Forgets the person: name, voiceprints, and their labels in every meeting.
    pub fn delete_speaker(&self, id: &str) -> AppResult<()> {
        let affected = self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            ensure_speaker_exists(&tx, id)?;

            let meeting_ids = {
                let mut stmt = tx
                    .prepare_cached(
                        "SELECT DISTINCT meeting_id
                         FROM meeting_speakers
                         WHERE speaker_id = ?1 AND match_state IN ('auto', 'confirmed')
                         ORDER BY meeting_id ASC",
                    )
                    .map_err(storage_err)?;
                let rows = stmt
                    .query_map(params![id], |row| row.get::<_, String>(0))
                    .map_err(storage_err)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)?
            };

            // Reset match_state and clear held embeddings before deleting the speaker row,
            // since the FK alone would only null speaker_id.
            tx.prepare_cached(
                "UPDATE meeting_speakers
                 SET speaker_id = NULL, match_state = 'unknown', score = NULL,
                     embedding = NULL, embedding_model = NULL
                 WHERE speaker_id = ?1",
            )
            .map_err(storage_err)?
            .execute(params![id])
            .map_err(storage_err)?;

            tx.prepare_cached("DELETE FROM speakers WHERE id = ?1")
                .map_err(storage_err)?
                .execute(params![id])
                .map_err(storage_err)?;

            tx.commit().map_err(storage_err)?;
            Ok(meeting_ids)
        })?;

        sync_meetings(self, &affected)
    }

    /// Forgets the voice but keeps the name on past meetings. Also clears the embeddings
    /// those meetings hold for this person.
    pub fn delete_voiceprints(&self, speaker_id: &str) -> AppResult<()> {
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            ensure_speaker_exists(&tx, speaker_id)?;

            tx.prepare_cached("DELETE FROM speaker_voiceprints WHERE speaker_id = ?1")
                .map_err(storage_err)?
                .execute(params![speaker_id])
                .map_err(storage_err)?;

            tx.prepare_cached(
                "UPDATE meeting_speakers
                 SET embedding = NULL, embedding_model = NULL
                 WHERE speaker_id = ?1",
            )
            .map_err(storage_err)?
            .execute(params![speaker_id])
            .map_err(storage_err)?;

            tx.commit().map_err(storage_err)?;
            Ok(())
        })
    }
}

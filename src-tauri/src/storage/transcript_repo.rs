//! Replacing a transcript as a whole, and who wrote which enhanced line. Owned by
//! `audio-glossary-retranscribe`.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::contracts::{
    AppError, AppResult, LineOrigin, MeetingDetail, MeetingStatus, SegmentDraft,
};
use crate::llm::{self, EnhancedNotes, UserLine};
use crate::memory;

use super::{Store, db, memory_repo, search, vault};

/// One entry per line of `enhanced`, or none when the origins are not known.
pub(super) fn line_origins(
    conn: &Connection,
    meeting_id: &str,
    enhanced: Option<&str>,
) -> AppResult<Vec<LineOrigin>> {
    let Some(enhanced) = enhanced else {
        return Ok(Vec::new());
    };
    let json: Option<String> = conn
        .prepare_cached("SELECT user_lines_json FROM enhanced_provenance WHERE meeting_id = ?1")
        .map_err(db::storage_err)?
        .query_row(params![meeting_id], |row| row.get(0))
        .optional()
        .map_err(db::storage_err)?;
    let Some(json) = json else {
        return Ok(Vec::new());
    };
    let Ok(user_lines) = serde_json::from_str::<Vec<UserLine>>(&json) else {
        return Ok(Vec::new());
    };
    Ok(llm::line_origins_for(enhanced, &user_lines))
}

impl Store {
    /// Puts a new transcript in place of the old one: segments, their search rows, the memory
    /// chunks, and the speakers, whose labels no longer mean the same voices. All or nothing. Raw
    /// notes, anchors, enhanced notes, commitments, markers and recipe outputs stay.
    /// `InvalidInput` for an empty one.
    pub fn replace_transcript(&self, meeting_id: &str, segments: &[SegmentDraft]) -> AppResult<()> {
        if !segments.iter().any(|seg| !seg.text.trim().is_empty()) {
            return Err(AppError::InvalidInput(
                "The new transcript is empty. Your existing transcript was kept.".into(),
            ));
        }
        if segments.iter().any(|seg| !seg.is_final) {
            return Err(AppError::InvalidInput(
                "Only final transcript segments can be stored.".into(),
            ));
        }

        let mut conn = self.lock_conn();
        let meeting = db::get_meeting(&conn, meeting_id)?;
        let doc = vault::read_doc(Path::new(&meeting.vault_path))?;

        let tx = conn.transaction().map_err(db::storage_err)?;
        let anchors = db::list_anchors(&tx, meeting_id)?;

        // Triggers on `transcript_segments` update `transcript_fts` automatically.
        tx.prepare_cached("DELETE FROM transcript_segments WHERE meeting_id = ?1")
            .map_err(db::storage_err)?
            .execute(params![meeting_id])
            .map_err(db::storage_err)?;
        let stored_segments = db::insert_segments_tx(&tx, meeting_id, segments)?;

        tx.prepare_cached("DELETE FROM meeting_speakers WHERE meeting_id = ?1")
            .map_err(db::storage_err)?
            .execute(params![meeting_id])
            .map_err(db::storage_err)?;

        let status_became_ready = meeting.status == MeetingStatus::Failed;
        let updated_meeting = if status_became_ready {
            let mut m = meeting.clone();
            m.status = MeetingStatus::Ready;
            db::update_meeting_metadata(&tx, &m)?;
            m
        } else {
            meeting.clone()
        };

        let detail = MeetingDetail {
            meeting: updated_meeting.clone(),
            raw_notes: doc.raw_notes,
            enhanced_notes: doc.enhanced_notes,
            segments: stored_segments,
            anchors,
            speakers: Vec::new(),
            attendees: Vec::new(),
            enhanced_origins: Vec::new(),
        };
        let chunks = memory::chunk_meeting(&detail);
        // Triggers on `meeting_chunks` update `chunks_fts` automatically.
        memory_repo::replace_meeting_chunks_tx(&tx, meeting_id, &chunks)?;

        tx.commit().map_err(db::storage_err)?;

        if status_became_ready {
            match vault::sync_frontmatter_file(
                Path::new(&updated_meeting.vault_path),
                &updated_meeting,
            ) {
                Ok(()) | Err(AppError::NotFound(_)) => {}
                Err(error) => {
                    eprintln!("retranscribe: could not update note frontmatter: {error}");
                }
            }
        }
        Ok(())
    }

    /// As `save_enhanced_notes`, and remembers which lines are the user's.
    pub fn save_enhanced(&self, id: &str, enhanced: &EnhancedNotes) -> AppResult<()> {
        let enhanced_notes = &enhanced.markdown.replace("\r\n", "\n");
        let user_lines_json = serde_json::to_string(&enhanced.user_lines)
            .map_err(|e| AppError::Storage(format!("Could not serialize line origins: {e}")))?;
        let mut conn = self.lock_conn();
        let meeting = db::get_meeting(&conn, id)?;
        let path = Path::new(&meeting.vault_path);
        let mut doc = vault::read_doc(path)?;

        doc.sync_metadata(&meeting);
        doc.set_enhanced_notes(enhanced_notes);
        vault::write_doc(path, &doc, &meeting)?;

        let tx = conn.transaction().map_err(db::storage_err)?;
        search::upsert_notes_fts_tx(
            &tx,
            &meeting.id,
            &meeting.title,
            &doc.raw_notes,
            Some(enhanced_notes),
        )?;
        tx.prepare_cached(
            "INSERT INTO enhanced_provenance (meeting_id, user_lines_json)
             VALUES (?1, ?2)
             ON CONFLICT(meeting_id) DO UPDATE SET user_lines_json = excluded.user_lines_json",
        )
        .map_err(db::storage_err)?
        .execute(params![&meeting.id, user_lines_json])
        .map_err(db::storage_err)?;
        tx.commit().map_err(db::storage_err)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;
    use crate::contracts::{AnchorDraft, MeetingStatus, Settings, Track};
    use crate::llm;

    fn env() -> (TempDir, Store) {
        let root = TempDir::new().unwrap();
        let vault = root.path().join("vault");
        let audio = root.path().join("audio");
        fs::create_dir_all(&vault).unwrap();
        fs::create_dir_all(&audio).unwrap();
        let store = Store::open(&root.path().join("db.sqlite3"), &audio).unwrap();
        store
            .save_settings(&Settings {
                vault_path: Some(vault.to_string_lossy().into_owned()),
                ..Settings::default()
            })
            .unwrap();
        (root, store)
    }

    fn seg(track: Track, speaker: &str, start_ms: i64, end_ms: i64, text: &str) -> SegmentDraft {
        SegmentDraft {
            track,
            speaker_label: speaker.into(),
            start_ms,
            end_ms,
            text: text.into(),
            is_final: true,
        }
    }

    #[test]
    fn replace_transcript_swaps_segments_fts_chunks_and_speakers_and_preserves_everything_else() {
        let (_root, store) = env();
        let meeting = store
            .create_meeting(Some("Weekly"), MeetingStatus::Failed)
            .unwrap();
        let id = meeting.id.clone();

        store
            .save_raw_notes(
                &id,
                "- keep my raw line\n- another note",
                &[AnchorDraft {
                    line_index: 0,
                    timestamp_ms: 1_000,
                }],
            )
            .unwrap();
        store
            .insert_segments(
                &id,
                &[seg(
                    Track::Others,
                    "Speaker 1",
                    0,
                    2_000,
                    "oldword alpha transcript",
                )],
            )
            .unwrap();

        let enhanced = llm::parse_enhanced(
            "- {me} keep my raw line [00:01]\n- ai summary",
            &store.meeting(&id).unwrap(),
        )
        .unwrap();
        store.save_enhanced(&id, &enhanced).unwrap();

        let file_bytes_before = fs::read(&meeting.vault_path).unwrap();
        let file_text_before = String::from_utf8(file_bytes_before).unwrap();
        assert!(file_text_before.contains("status: failed"));

        // Seed speaker, commitment, marker, agenda item, recipe run, and initial memory chunks.
        store
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO speakers (id, name, created_at) VALUES ('sp1', 'Alice', '2026-12-01T00:00:00Z')",
                    [],
                )
                .map_err(db::storage_err)?;
                conn.execute(
                    "INSERT INTO meeting_speakers (meeting_id, label, speaker_id, match_state, speech_ms)
                     VALUES (?1, 'Speaker 1', 'sp1', 'confirmed', 2000)",
                    params![&id],
                )
                .map_err(db::storage_err)?;
                conn.execute(
                    "INSERT INTO commitments (id, meeting_id, text, created_at, user_owned)
                     VALUES ('c1', ?1, 'send deck', '2026-12-01T00:00:00Z', 1)",
                    params![&id],
                )
                .map_err(db::storage_err)?;
                conn.execute(
                    "INSERT INTO meeting_markers (id, meeting_id, kind, timestamp_ms, text, created_at)
                     VALUES ('mk1', ?1, 'decision', 500, 'ship it', '2026-12-01T00:00:00Z')",
                    params![&id],
                )
                .map_err(db::storage_err)?;
                conn.execute(
                    "INSERT INTO agenda_items (id, meeting_id, position, text, source, created_at)
                     VALUES ('ag1', ?1, 0, 'budget', 'user', '2026-12-01T00:00:00Z')",
                    params![&id],
                )
                .map_err(db::storage_err)?;
                conn.execute(
                    "INSERT INTO recipe_runs (id, meeting_id, recipe_id, recipe_name, output_format, output, llm_provider, llm_model, created_at)
                     VALUES ('rr1', ?1, 'r1', 'Summary', 'markdown', 'recipe body', 'anthropic', 'claude', '2026-12-01T00:00:00Z')",
                    params![&id],
                )
                .map_err(db::storage_err)?;
                Ok(())
            })
            .unwrap();
        memory::index_meeting(&store, &id).unwrap();

        assert_eq!(store.search("oldword", 10).unwrap().len(), 1);
        assert!(store.search("newword", 10).unwrap().is_empty());

        let new_segments = vec![
            seg(Track::Me, "Me", 100, 1_500, "newword bravo from me"),
            seg(Track::Others, "Others", 1_600, 3_000, "delta reply"),
        ];
        store.replace_transcript(&id, &new_segments).unwrap();

        // FTS updated via triggers: old words gone, new words searchable.
        assert!(store.search("oldword", 10).unwrap().is_empty());
        assert_eq!(store.search("newword", 10).unwrap().len(), 1);
        assert_eq!(store.search("delta", 10).unwrap().len(), 1);

        // Chunks FTS also updated via triggers.
        let (old_chunk_hits, new_chunk_hits) = store
            .with_conn(|conn| {
                let old: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM chunks_fts WHERE chunks_fts MATCH 'oldword'",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(db::storage_err)?;
                let new: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM chunks_fts WHERE chunks_fts MATCH 'newword'",
                        [],
                        |r| r.get(0),
                    )
                    .map_err(db::storage_err)?;
                Ok((old, new))
            })
            .unwrap();
        assert_eq!(old_chunk_hits, 0);
        assert_eq!(new_chunk_hits, 1);

        let after = store.meeting(&id).unwrap();
        assert_eq!(after.meeting.status, MeetingStatus::Ready);
        assert_eq!(after.segments.len(), 2);
        assert_eq!(after.segments[0].text, "newword bravo from me");
        assert!(after.speakers.is_empty());
        assert_eq!(after.raw_notes, "- keep my raw line\n- another note");
        assert_eq!(after.anchors.len(), 1);
        assert_eq!(after.anchors[0].timestamp_ms, 1_000);
        assert_eq!(
            after.enhanced_notes.as_deref(),
            Some("- keep my raw line [00:01]\n- ai summary")
        );
        assert_eq!(
            after.enhanced_origins,
            vec![LineOrigin::User, LineOrigin::Ai]
        );

        // Unrelated rows stay intact.
        let counts = store
            .with_conn(|conn| {
                let count = |table: &str| -> AppResult<i64> {
                    conn.query_row(
                        &format!("SELECT COUNT(*) FROM {table} WHERE meeting_id = ?1"),
                        params![&id],
                        |r| r.get(0),
                    )
                    .map_err(db::storage_err)
                };
                Ok((
                    count("commitments")?,
                    count("meeting_markers")?,
                    count("agenda_items")?,
                    count("recipe_runs")?,
                    count("meeting_speakers")?,
                ))
            })
            .unwrap();
        assert_eq!(counts, (1, 1, 1, 1, 0));

        // Named speaker record itself stays in directory.
        let speaker_count: i64 = store
            .with_conn(|conn| {
                conn.query_row("SELECT COUNT(*) FROM speakers WHERE id = 'sp1'", [], |r| {
                    r.get(0)
                })
                .map_err(db::storage_err)
            })
            .unwrap();
        assert_eq!(speaker_count, 1);
    }

    #[test]
    fn replace_transcript_keeps_file_byte_for_byte_when_already_ready() {
        let (_root, store) = env();
        let meeting = store
            .create_meeting(Some("Ready Meeting"), MeetingStatus::Ready)
            .unwrap();
        store
            .save_raw_notes(&meeting.id, "- exact bytes", &[])
            .unwrap();
        store
            .insert_segments(
                &meeting.id,
                &[seg(Track::Others, "Others", 0, 1_000, "old text")],
            )
            .unwrap();
        let before = fs::read(&meeting.vault_path).unwrap();

        store
            .replace_transcript(
                &meeting.id,
                &[seg(Track::Others, "Others", 0, 1_000, "new text")],
            )
            .unwrap();
        let after = fs::read(&meeting.vault_path).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn replace_transcript_rejects_empty_or_whitespace_and_interim_segments() {
        let (_root, store) = env();
        let meeting = store
            .create_meeting(Some("Call"), MeetingStatus::Ready)
            .unwrap();
        store
            .insert_segments(
                &meeting.id,
                &[seg(Track::Others, "Others", 0, 1_000, "original")],
            )
            .unwrap();

        assert!(matches!(
            store.replace_transcript(&meeting.id, &[]),
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            store.replace_transcript(
                &meeting.id,
                &[seg(Track::Others, "Others", 0, 1_000, "   \t ")]
            ),
            Err(AppError::InvalidInput(_))
        ));
        let mut interim = seg(Track::Others, "Others", 0, 1_000, "hello");
        interim.is_final = false;
        assert!(matches!(
            store.replace_transcript(&meeting.id, &[interim]),
            Err(AppError::InvalidInput(_))
        ));
        assert_eq!(
            store.meeting(&meeting.id).unwrap().segments[0].text,
            "original"
        );
    }

    #[test]
    fn replace_transcript_failure_mid_transaction_rolls_back_everything() {
        let (_root, store) = env();
        let meeting = store
            .create_meeting(Some("Atomic"), MeetingStatus::Failed)
            .unwrap();
        let id = meeting.id.clone();
        store
            .insert_segments(
                &id,
                &[seg(Track::Others, "Speaker 1", 0, 1_000, "surviveword")],
            )
            .unwrap();
        store
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO meeting_speakers (meeting_id, label, match_state, speech_ms)
                     VALUES (?1, 'Speaker 1', 'unknown', 1000)",
                    params![&id],
                )
                .map_err(db::storage_err)?;
                // Fail right after deleting segments + inserting new ones + deleting speakers.
                conn.execute_batch(
                    "CREATE TRIGGER fail_chunk_insert BEFORE INSERT ON meeting_chunks
                     BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;",
                )
                .map_err(db::storage_err)?;
                Ok(())
            })
            .unwrap();

        let err =
            store.replace_transcript(&id, &[seg(Track::Others, "Others", 0, 1_500, "ghostword")]);
        assert!(err.is_err());

        // Everything rolled back to the exact state before the call.
        let after = store.meeting(&id).unwrap();
        assert_eq!(after.meeting.status, MeetingStatus::Failed);
        assert_eq!(after.segments.len(), 1);
        assert_eq!(after.segments[0].text, "surviveword");
        assert_eq!(after.speakers.len(), 1);
        assert_eq!(store.search("surviveword", 10).unwrap().len(), 1);
        assert!(store.search("ghostword", 10).unwrap().is_empty());
    }

    #[test]
    fn line_origins_empty_without_row_and_saved_with_save_enhanced() {
        let (_root, store) = env();
        let meeting = store
            .create_meeting(Some("Origins"), MeetingStatus::Ready)
            .unwrap();
        let id = meeting.id.clone();
        store
            .save_raw_notes(&id, "- budget approved today", &[])
            .unwrap();
        store
            .insert_segments(&id, &[seg(Track::Me, "Me", 0, 30_000, "Budget approved.")])
            .unwrap();

        // No provenance row yet -> empty origins even after save_enhanced_notes.
        store
            .save_enhanced_notes(&id, "- Budget approved today [00:10]\n- AI line")
            .unwrap();
        assert!(store.meeting(&id).unwrap().enhanced_origins.is_empty());

        let enhanced = llm::parse_enhanced(
            "- {me} Budget approved today [00:10]\n- AI line",
            &store.meeting(&id).unwrap(),
        )
        .unwrap();
        store.save_enhanced(&id, &enhanced).unwrap();
        let detail = store.meeting(&id).unwrap();
        assert_eq!(
            detail.enhanced_origins,
            vec![LineOrigin::User, LineOrigin::Ai]
        );
        assert!(!detail.enhanced_notes.unwrap().contains("{me}"));
    }
}

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, Utc};
use rusqlite::Connection;
use tempfile::TempDir;

use super::*;
use crate::contracts::{
    AnchorDraft, AppError, AudioRetention, CalendarEvent, EmbeddingProviderKind, HotkeyPreset,
    InboxAfterImport, LlmProviderKind, LocalSttEngine, MeetingStatus, ModelId, PrivacyMode,
    SearchHit, SearchSource, SegmentDraft, Settings, SpeakerMatchState, Track, VoiceStrictness,
    VoiceTypingHotkey, VoiceTypingMode,
};

struct TestEnv {
    _root: TempDir,
    audio_dir: PathBuf,
    vault_dir: PathBuf,
    trashed: Arc<Mutex<Vec<PathBuf>>>,
    store: Store,
}

impl TestEnv {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let db_path = root.path().join("data").join("notetaker.sqlite3");
        let audio_dir = root.path().join("audio");
        let vault_dir = root.path().join("vault");
        fs::create_dir_all(&audio_dir).unwrap();
        fs::create_dir_all(&vault_dir).unwrap();

        let trashed = Arc::new(Mutex::new(Vec::new()));
        let trashed_sink = Arc::clone(&trashed);
        let store = Store::open_with_trasher(
            &db_path,
            &audio_dir,
            Box::new(move |path: &Path| {
                trashed_sink.lock().unwrap().push(path.to_path_buf());
                fs::remove_file(path).map_err(|e| AppError::Storage(e.to_string()))
            }),
        )
        .unwrap();

        store
            .save_settings(&Settings {
                vault_path: Some(vault_dir.to_string_lossy().into_owned()),
                ..Settings::default()
            })
            .unwrap();

        Self {
            _root: root,
            audio_dir,
            vault_dir,
            trashed,
            store,
        }
    }

    fn create_audio_file(&self, name: &str) -> PathBuf {
        let path = self.audio_dir.join(name);
        fs::write(&path, b"fake-audio-bytes").unwrap();
        path
    }
}

fn seg(track: Track, speaker: &str, start_ms: i64, end_ms: i64, text: &str) -> SegmentDraft {
    SegmentDraft {
        track,
        speaker_label: speaker.to_string(),
        start_ms,
        end_ms,
        text: text.to_string(),
        is_final: true,
    }
}

#[test]
fn migration_fresh_repeated_and_newer_version_rejected() {
    let root = TempDir::new().unwrap();
    let db_path = root.path().join("db.sqlite3");
    let audio_dir = root.path().join("audio");
    fs::create_dir_all(&audio_dir).unwrap();

    // Fresh open applies v1 migration and configures pragmas.
    {
        let store = Store::open_with_trasher(&db_path, &audio_dir, Box::new(|_| Ok(()))).unwrap();
        let conn = store.lock_conn();
        let version: i64 = conn.pragma_query_one(None, "user_version").unwrap();
        assert_eq!(version, 6);
        let journal: String = conn.pragma_query_one(None, "journal_mode").unwrap();
        assert_eq!(journal.to_ascii_lowercase(), "wal");
        let fk: i64 = conn.pragma_query_one(None, "foreign_keys").unwrap();
        assert_eq!(fk, 1);
        let cache: i64 = conn.pragma_query_one(None, "cache_size").unwrap();
        assert_eq!(cache, -2048);
    }

    // Repeated open is a no-op.
    {
        let store = Store::open_with_trasher(&db_path, &audio_dir, Box::new(|_| Ok(()))).unwrap();
        let conn = store.lock_conn();
        let version: i64 = conn.pragma_query_one(None, "user_version").unwrap();
        assert_eq!(version, 6);
    }

    // Database newer than app version is rejected, never downgraded.
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.pragma_update(None, "user_version", 99).unwrap();
    }
    let err = match Store::open_with_trasher(&db_path, &audio_dir, Box::new(|_| Ok(()))) {
        Ok(_) => panic!("expected newer schema version to fail"),
        Err(err) => err,
    };
    assert!(matches!(err, AppError::Storage(_)));
    assert!(err.to_string().contains("99"));
}

#[test]
fn phase_1_database_upgrades_without_losing_anything() {
    let root = TempDir::new().unwrap();
    let db_path = root.path().join("db.sqlite3");
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(include_str!("../../migrations/0001_init.sql"))
            .unwrap();
        conn.execute_batch(
            "INSERT INTO meetings (id, title, created_at, duration_sec, status, vault_path)
             VALUES ('m1', 'Kickoff', '2026-01-05T09:00:00Z', 60, 'ready', '/vault/m1.md');
             INSERT INTO transcript_segments
                 (id, meeting_id, track, speaker_label, start_ms, end_ms, text, is_final)
             VALUES ('s1', 'm1', 'others', 'Speaker 1', 0, 900, 'Hello there', 1);
             INSERT INTO settings (key, value) VALUES ('stt_model', 'nova-3-medical');
             PRAGMA user_version = 1;",
        )
        .unwrap();
    }

    let store = Store::open_with_trasher(&db_path, root.path(), Box::new(|_| Ok(()))).unwrap();
    assert_eq!(store.list_meetings().unwrap()[0].title, "Kickoff");
    let settings = store.settings().unwrap();
    assert_eq!(settings.stt_model, "nova-3-medical");
    assert_eq!(settings.privacy_mode, PrivacyMode::CloudFast);
    let conn = store.lock_conn();
    let version: i64 = conn.pragma_query_one(None, "user_version").unwrap();
    assert_eq!(version, 6);
    assert_eq!(super::db::list_segments(&conn, "m1").unwrap().len(), 1);

    // The new search index follows its table, and a meeting takes its rows with it.
    let found = |conn: &Connection| -> i64 {
        conn.query_row(
            "SELECT count(*) FROM chunks_fts WHERE chunks_fts MATCH 'pricing'",
            [],
            |row| row.get(0),
        )
        .unwrap()
    };
    conn.execute(
        "INSERT INTO meeting_chunks (id, meeting_id, source, ordinal, text, content_hash)
         VALUES ('c1', 'm1', 'transcript', 0, 'We agreed the pricing', 'h')",
        [],
    )
    .unwrap();
    assert_eq!(found(&conn), 1);
    conn.execute("DELETE FROM meetings WHERE id = 'm1'", [])
        .unwrap();
    assert_eq!(found(&conn), 0);
}

#[test]
fn people_are_read_back_and_written_to_the_note() {
    let env = TestEnv::new();
    let meeting = env
        .store
        .create_meeting(Some("Review"), MeetingStatus::Ready)
        .unwrap();
    env.store
        .save_raw_notes(&meeting.id, "- mine", &[])
        .unwrap();
    {
        let conn = env.store.lock_conn();
        conn.execute_batch(&format!(
            "INSERT INTO speakers (id, name, created_at) VALUES ('p1', 'Ana: Lee', '2026-01-05');
             INSERT INTO meeting_speakers (meeting_id, label, speaker_id, match_state, score)
             VALUES ('{id}', 'Speaker 1', 'p1', 'confirmed', NULL),
                    ('{id}', 'Speaker 2', 'p1', 'suggested', 0.7);
             INSERT INTO meeting_attendees (meeting_id, identity, name, email)
             VALUES ('{id}', 'ana@example.com', 'Ana', 'ana@example.com');",
            id = meeting.id
        ))
        .unwrap();
    }
    env.store.sync_people(&meeting.id).unwrap();

    let detail = env.store.meeting(&meeting.id).unwrap();
    assert_eq!(detail.raw_notes, "- mine");
    assert_eq!(detail.speakers.len(), 2);
    assert_eq!(detail.speakers[0].speaker_name.as_deref(), Some("Ana: Lee"));
    assert_eq!(detail.speakers[1].state, SpeakerMatchState::Suggested);
    assert_eq!(
        detail.attendees[0].email.as_deref(),
        Some("ana@example.com")
    );

    assert_eq!(
        env.store.meetings_with_speaker("p1").unwrap(),
        [meeting.id.as_str()]
    );

    // Only a settled name is written to the file; a suggestion is not a fact yet.
    let file = fs::read_to_string(&meeting.vault_path).unwrap();
    assert!(file.contains("Speaker 1"), "{file}");
    assert!(file.contains("Ana: Lee"), "{file}");
    assert!(!file.contains("Speaker 2"), "{file}");
    assert!(file.contains("- mine"), "{file}");
}

#[test]
fn settings_round_trip_defaults_and_unknown_keys() {
    let env = TestEnv::new();

    // Unknown and invalid rows fall back cleanly to defaults.
    {
        let conn = env.store.lock_conn();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            rusqlite::params!["future_flag", "enabled"],
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            rusqlite::params!["llm_provider", "unknown_provider"],
        )
        .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            rusqlite::params!["audio_retention", "forever"],
        )
        .unwrap();
    }

    let loaded = env.store.settings().unwrap();
    assert_eq!(loaded.stt_model, "nova-3");
    assert_eq!(loaded.llm_provider, LlmProviderKind::Anthropic);
    assert_eq!(loaded.audio_retention, AudioRetention::Days14);
    assert_eq!(loaded.llm_base_url, None);
    assert_eq!(loaded.llm_model, "");

    // Save custom settings and read back.
    let updated = Settings {
        vault_path: Some(env.vault_dir.to_string_lossy().into_owned()),
        stt_model: "nova-3-general".into(),
        llm_provider: LlmProviderKind::OpenaiCompatible,
        llm_base_url: Some("http://127.0.0.1:8080/v1".into()),
        llm_model: "local-model".into(),
        audio_retention: AudioRetention::Days30,
        privacy_mode: PrivacyMode::LocalOnly,
        whisper_model: ModelId::WhisperTurbo,
        local_stt_engine: LocalSttEngine::AppleSpeech,
        embedding_provider: EmbeddingProviderKind::Ollama,
        embedding_base_url: Some("http://127.0.0.1:11434".into()),
        embedding_model: "nomic-embed-text".into(),
        mcp_allow_local_only: true,
        voice_strictness: VoiceStrictness::Strict,
        copilot_enabled: true,
        tray_enabled: false,
        keep_running_in_tray: true,
        meeting_detection_enabled: false,
        global_hotkey: Some(HotkeyPreset::CtrlOptionCmdR),
        stt_language: Some("de".into()),
        echo_suppression: true,
        disclosure_notice: "I take notes with an app.".into(),
        inbox_enabled: true,
        inbox_path: Some(
            env.vault_dir
                .with_file_name("memos")
                .to_string_lossy()
                .into_owned(),
        ),
        inbox_space: "Voice/Memos".into(),
        inbox_local_only: true,
        inbox_after_import: InboxAfterImport::MoveToImported,
        voice_memo_space: "Voice/Memos".into(),
        voice_typing_enabled: true,
        voice_typing_hotkey: Some(VoiceTypingHotkey::CtrlOptionD),
        voice_typing_mode: VoiceTypingMode::Hold,
        voice_typing_engine: Some(LocalSttEngine::AppleSpeech),
    };
    let saved = env.store.save_settings(&updated).unwrap();
    assert_eq!(saved, updated);
    assert_eq!(env.store.settings().unwrap(), updated);

    // Turning the shortcut off removes it; an unknown stored one registers nothing.
    let no_hotkey = Settings {
        global_hotkey: None,
        ..updated.clone()
    };
    assert_eq!(
        env.store.save_settings(&no_hotkey).unwrap().global_hotkey,
        None
    );
    assert_eq!(env.store.settings().unwrap().global_hotkey, None);
    env.store
        .lock_conn()
        .execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('global_hotkey', 'f13')",
            [],
        )
        .unwrap();
    assert_eq!(env.store.settings().unwrap().global_hotkey, None);
    env.store.save_settings(&updated).unwrap();

    // A damaged privacy setting must not open the cloud path.
    env.store
        .lock_conn()
        .execute(
            "UPDATE settings SET value = 'garbled' WHERE key = 'privacy_mode'",
            [],
        )
        .unwrap();
    assert_eq!(
        env.store.settings().unwrap().privacy_mode,
        PrivacyMode::LocalOnly
    );

    // Changing vault folder affects new meetings only.
    let m1 = env
        .store
        .create_meeting(Some("Old Vault Meeting"), MeetingStatus::Ready)
        .unwrap();
    let second_vault = env._root.path().join("vault-2");
    fs::create_dir_all(&second_vault).unwrap();
    env.store
        .save_settings(&Settings {
            vault_path: Some(second_vault.to_string_lossy().into_owned()),
            ..updated
        })
        .unwrap();
    let m2 = env
        .store
        .create_meeting(Some("New Vault Meeting"), MeetingStatus::Ready)
        .unwrap();

    assert!(Path::new(&m1.vault_path).starts_with(&env.vault_dir));
    assert!(Path::new(&m2.vault_path).starts_with(&second_vault));
    assert_eq!(
        env.store.meeting(&m1.id).unwrap().meeting.vault_path,
        m1.vault_path
    );

    // Missing vault folder is rejected.
    let missing_err = env
        .store
        .save_settings(&Settings {
            vault_path: Some(env._root.path().join("nope").to_string_lossy().into_owned()),
            ..Settings::default()
        })
        .unwrap_err();
    assert!(matches!(missing_err, AppError::VaultMissing(_)));
}

#[test]
fn frontmatter_markdown_round_trip_with_special_chars_and_markers() {
    let env = TestEnv::new();
    let title = "Weekly \"Sync\": Café / Q2 Budget — 日本語";
    let meeting = env
        .store
        .create_meeting(Some(title), MeetingStatus::Recording)
        .unwrap();

    // Duplicate title creates a collision-safe suffix without overwriting.
    let second = env
        .store
        .create_meeting(Some(title), MeetingStatus::Recording)
        .unwrap();
    assert_ne!(meeting.vault_path, second.vault_path);
    assert!(Path::new(&meeting.vault_path).exists());
    assert!(Path::new(&second.vault_path).exists());
    assert!(second.vault_path.ends_with(" 2.md"));

    let tricky_raw = concat!(
        "# Top Heading\n",
        "---\n",
        "## Nested Heading\n",
        "Literal markers:\n",
        "<!-- notetaker:raw:start -->\n",
        "<!-- notetaker:raw:end -->\n",
        "<!-- notetaker:enhanced:start -->\n",
        "<!-- notetaker:enhanced:end -->\n",
        "Already escaped-looking:\n",
        "<!-- \\notetaker:raw:end -->\n",
        "<!-- \\\\notetaker:enhanced:start -->\n",
        "Unicode: café, naïve, 🚀, 会議\n",
    );
    let tricky_enhanced = concat!(
        "## Summary [12:34]\n",
        "---\n",
        "<!-- notetaker:enhanced:end -->\n",
        "<!-- notetaker:raw:start -->\n",
        "Approved through Q2 [75:30]\n",
    );

    env.store
        .save_raw_notes(&meeting.id, tricky_raw, &[])
        .unwrap();
    env.store
        .save_enhanced_notes(&meeting.id, tricky_enhanced)
        .unwrap();

    let detail = env.store.meeting(&meeting.id).unwrap();
    assert_eq!(detail.meeting.title, title);
    assert_eq!(detail.raw_notes, tricky_raw);
    assert_eq!(detail.enhanced_notes.as_deref(), Some(tricky_enhanced));
}

#[test]
fn preserves_unknown_frontmatter_keys_outside_text_and_handles_removed_markers() {
    let env = TestEnv::new();
    let meeting = env
        .store
        .create_meeting(Some("Design Review"), MeetingStatus::Ready)
        .unwrap();
    env.store
        .save_raw_notes(&meeting.id, "- raw line", &[])
        .unwrap();
    env.store
        .save_enhanced_notes(&meeting.id, "- enhanced line")
        .unwrap();

    let path = Path::new(&meeting.vault_path);
    let original = fs::read_to_string(path).unwrap();
    let edited = original
        .replace(
            "status: ready\n",
            "status: ready\ncustom_tag: important\nattendees:\n- Alice\n- Bob\n",
        )
        .replace(
            "## My Notes",
            "Intro paragraph outside markers.\n\n## My Notes",
        )
        .replace(
            "## Enhanced Notes",
            "Middle note outside markers.\n\n## Enhanced Notes",
        )
        + "\nFooter outside markers.\n";
    fs::write(path, edited).unwrap();

    // Saving raw notes leaves enhanced untouched and keeps unknown keys & outside text.
    env.store
        .save_raw_notes(&meeting.id, "- updated raw", &[])
        .unwrap();
    let after_raw = fs::read_to_string(path).unwrap();
    assert!(after_raw.contains("custom_tag: important"));
    assert!(after_raw.contains("- Alice"));
    assert!(after_raw.contains("Intro paragraph outside markers."));
    assert!(after_raw.contains("Middle note outside markers."));
    assert!(after_raw.contains("Footer outside markers."));
    assert!(after_raw.contains("- updated raw"));
    assert!(after_raw.contains("- enhanced line"));

    // Saving enhanced notes leaves raw untouched and keeps unknown keys & outside text.
    env.store
        .save_enhanced_notes(&meeting.id, "- updated enhanced")
        .unwrap();
    let after_enh = fs::read_to_string(path).unwrap();
    assert!(after_enh.contains("custom_tag: important"));
    assert!(after_enh.contains("Intro paragraph outside markers."));
    assert!(after_enh.contains("Middle note outside markers."));
    assert!(after_enh.contains("Footer outside markers."));
    assert!(after_enh.contains("- updated raw"));
    assert!(after_enh.contains("- updated enhanced"));

    // Metadata updates keep body intact and sync frontmatter fields.
    let audio = env.create_audio_file("design.m4a");
    let finished = env
        .store
        .finish_meeting(&meeting.id, 1830, Some(&audio))
        .unwrap();
    let renamed = env
        .store
        .rename_meeting(&meeting.id, "Renamed Design Review")
        .unwrap();
    assert_eq!(renamed.vault_path, meeting.vault_path);

    let after_meta = fs::read_to_string(path).unwrap();
    assert!(after_meta.contains("duration_sec: 1830"));
    assert!(after_meta.contains("title: Renamed Design Review"));
    assert!(after_meta.contains("status: ready"));
    assert!(after_meta.contains(&audio.to_string_lossy().into_owned()));
    assert!(after_meta.contains(finished.audio_expires_at.as_deref().unwrap()));
    assert!(after_meta.contains("custom_tag: important"));
    assert!(after_meta.contains("- updated raw"));
    assert!(after_meta.contains("- updated enhanced"));

    // Removing all markers preserves body as raw notes and restores markers on next save.
    let no_markers = format!(
        "---\nid: {}\ntitle: Renamed Design Review\ncreated_at: {}\nduration_sec: 1830\nstatus: ready\ncustom_keep: yes\n---\n\nFreeform text with no markers\n",
        meeting.id, meeting.created_at
    );
    fs::write(path, no_markers).unwrap();

    let detail = env.store.meeting(&meeting.id).unwrap();
    assert_eq!(detail.raw_notes, "Freeform text with no markers");
    assert_eq!(detail.enhanced_notes, None);

    env.store
        .save_enhanced_notes(&meeting.id, "Generated enhancement")
        .unwrap();
    let restored = fs::read_to_string(path).unwrap();
    assert!(restored.contains("<!-- notetaker:raw:start -->"));
    assert!(restored.contains("Freeform text with no markers"));
    assert!(restored.contains("<!-- notetaker:raw:end -->"));
    assert!(restored.contains("<!-- notetaker:enhanced:start -->"));
    assert!(restored.contains("Generated enhancement"));
    assert!(restored.contains("<!-- notetaker:enhanced:end -->"));
    assert!(restored.contains("custom_keep: yes"));
}

#[test]
fn raw_save_leaves_enhanced_untouched_and_anchors_replace_together() {
    let env = TestEnv::new();
    let meeting = env
        .store
        .create_meeting(Some("Anchors Test"), MeetingStatus::Ready)
        .unwrap();

    env.store
        .save_raw_notes(
            &meeting.id,
            "line 0\nline 1\nline 2",
            &[
                AnchorDraft {
                    line_index: 2,
                    timestamp_ms: 90_000,
                },
                AnchorDraft {
                    line_index: 0,
                    timestamp_ms: 5_000,
                },
            ],
        )
        .unwrap();
    env.store
        .save_enhanced_notes(&meeting.id, "Enhanced v1")
        .unwrap();

    let detail = env.store.meeting(&meeting.id).unwrap();
    assert_eq!(detail.anchors.len(), 2);
    assert_eq!(detail.anchors[0].line_index, 0);
    assert_eq!(detail.anchors[0].timestamp_ms, 5_000);
    assert_eq!(detail.anchors[1].line_index, 2);
    assert_eq!(detail.anchors[1].timestamp_ms, 90_000);

    // Replace raw notes and anchors together; enhanced notes stay intact.
    env.store
        .save_raw_notes(
            &meeting.id,
            "new line 0",
            &[AnchorDraft {
                line_index: 0,
                timestamp_ms: 12_345,
            }],
        )
        .unwrap();
    let detail2 = env.store.meeting(&meeting.id).unwrap();
    assert_eq!(detail2.raw_notes, "new line 0");
    assert_eq!(detail2.enhanced_notes.as_deref(), Some("Enhanced v1"));
    assert_eq!(detail2.anchors.len(), 1);
    assert_eq!(detail2.anchors[0].timestamp_ms, 12_345);

    // Saving enhanced notes leaves raw notes and anchors intact.
    env.store
        .save_enhanced_notes(&meeting.id, "Enhanced v2")
        .unwrap();
    let detail3 = env.store.meeting(&meeting.id).unwrap();
    assert_eq!(detail3.raw_notes, "new line 0");
    assert_eq!(detail3.enhanced_notes.as_deref(), Some("Enhanced v2"));
    assert_eq!(detail3.anchors.len(), 1);
    assert_eq!(detail3.anchors[0].timestamp_ms, 12_345);

    // Duplicate line_index rejected without mutating existing anchors.
    let dup_err = env
        .store
        .save_raw_notes(
            &meeting.id,
            "should not save",
            &[
                AnchorDraft {
                    line_index: 0,
                    timestamp_ms: 1,
                },
                AnchorDraft {
                    line_index: 0,
                    timestamp_ms: 2,
                },
            ],
        )
        .unwrap_err();
    assert!(matches!(dup_err, AppError::InvalidInput(_)));
    assert_eq!(
        env.store.meeting(&meeting.id).unwrap().raw_notes,
        "new line 0"
    );
}

#[test]
fn a_raw_save_over_an_outside_edit_is_refused_and_writes_nothing() {
    let env = TestEnv::new();
    let meeting = env
        .store
        .create_meeting(Some("Conflict"), MeetingStatus::Ready)
        .unwrap();
    env.store
        .save_raw_notes_over(&meeting.id, "mine v1", &[], Some(""))
        .unwrap();

    // Another app rewrites the raw section.
    let path = Path::new(&meeting.vault_path);
    let edited = fs::read_to_string(path)
        .unwrap()
        .replace("mine v1", "theirs");
    fs::write(path, &edited).unwrap();

    let refused = env
        .store
        .save_raw_notes_over(&meeting.id, "mine v2", &[], Some("mine v1"));
    assert!(matches!(refused, Err(AppError::Conflict(_))), "{refused:?}");
    assert_eq!(fs::read_to_string(path).unwrap(), edited);

    // Over what is there now, or with no base ("Keep mine"), it goes through.
    env.store
        .save_raw_notes_over(&meeting.id, "mine v2", &[], Some("theirs"))
        .unwrap();
    env.store
        .save_raw_notes_over(&meeting.id, "mine v3", &[], None)
        .unwrap();
    assert_eq!(env.store.meeting(&meeting.id).unwrap().raw_notes, "mine v3");
}

#[test]
fn a_file_reports_what_it_lacks_for_the_watcher() {
    let env = TestEnv::new();
    let meeting = env
        .store
        .create_meeting(Some("Shape"), MeetingStatus::Ready)
        .unwrap();
    env.store
        .save_enhanced_notes(&meeting.id, "Summary")
        .unwrap();
    let path = Path::new(&meeting.vault_path);

    let doc = vault::read_doc(path).unwrap();
    assert!(doc.has_frontmatter);
    assert!(doc.has_raw_markers());
    assert!(doc.has_enhanced_markers());
    assert_eq!(doc.frontmatter_str("id"), Some(meeting.id.as_str()));
    assert_eq!(doc.frontmatter_str("title"), Some("Shape"));
    assert_eq!(doc.frontmatter_str("duration_sec"), None);

    // A closing `---` lost mid-write: nothing is known about the file.
    let original = fs::read_to_string(path).unwrap();
    let unclosed = original.replacen("\n---\n", "\n", 1);
    assert!(unclosed.starts_with("---\n"), "{unclosed}");
    fs::write(path, &unclosed).unwrap();
    let doc = vault::read_doc(path).unwrap();
    assert!(!doc.has_frontmatter);
    assert_eq!(doc.frontmatter_str("id"), None);

    // Markers stripped by another editor.
    let stripped = original
        .replace("<!-- notetaker:raw:start -->\n", "")
        .replace("<!-- notetaker:raw:end -->", "")
        .replace("<!-- notetaker:enhanced:start -->\n", "")
        .replace("<!-- notetaker:enhanced:end -->", "");
    fs::write(path, &stripped).unwrap();
    let doc = vault::read_doc(path).unwrap();
    assert!(doc.has_frontmatter);
    assert!(!doc.has_raw_markers());
    assert!(!doc.has_enhanced_markers());
}

#[test]
fn missing_file_errors_with_path_and_delete_still_works() {
    let env = TestEnv::new();
    let meeting = env
        .store
        .create_meeting(Some("Vanishing Meeting"), MeetingStatus::Ready)
        .unwrap();
    let path = PathBuf::from(&meeting.vault_path);
    fs::remove_file(&path).unwrap();

    let err = env.store.meeting(&meeting.id).unwrap_err();
    assert!(matches!(err, AppError::NotFound(_)));
    assert!(err.to_string().contains(&meeting.vault_path));
    assert!(!path.exists(), "must not recreate missing file");

    let save_err = env
        .store
        .save_raw_notes(&meeting.id, "nope", &[])
        .unwrap_err();
    assert!(matches!(save_err, AppError::NotFound(_)));
    assert!(save_err.to_string().contains(&meeting.vault_path));
    assert!(!path.exists(), "must not recreate missing file");

    let purge_err = env.store.purge_audio(&meeting.id).unwrap_err();
    assert!(matches!(purge_err, AppError::NotFound(_)));
    assert!(purge_err.to_string().contains(&meeting.vault_path));

    // delete_meeting still succeeds when the .md file is already gone.
    env.store.delete_meeting(&meeting.id).unwrap();
    assert!(env.store.list_meetings().unwrap().is_empty());
    assert!(env.trashed.lock().unwrap().is_empty());
}

#[test]
fn search_ranks_title_first_handles_hostile_input_refreshes_and_cleans_on_delete() {
    let env = TestEnv::new();

    let m_title = env
        .store
        .create_meeting(Some("Quarterly Budget Sync"), MeetingStatus::Ready)
        .unwrap();
    let m_body = env
        .store
        .create_meeting(Some("Product Roadmap"), MeetingStatus::Ready)
        .unwrap();

    env.store
        .save_raw_notes(&m_body.id, "Discuss budget allocation and forecasts", &[])
        .unwrap();
    env.store
        .save_enhanced_notes(&m_body.id, "Budget approved for Q2 infrastructure")
        .unwrap();
    env.store
        .insert_segments(
            &m_body.id,
            &[
                seg(
                    Track::Me,
                    "Me",
                    10_000,
                    12_000,
                    "Let's finalize the budget.",
                ),
                seg(
                    Track::Others,
                    "Speaker 1",
                    25_000,
                    28_000,
                    "The budget numbers match.",
                ),
                seg(
                    Track::Others,
                    "Speaker 1",
                    40_000,
                    43_000,
                    "No extra budget needed.",
                ),
                seg(
                    Track::Others,
                    "Speaker 1",
                    55_000,
                    58_000,
                    "Final budget review next week.",
                ),
            ],
        )
        .unwrap();

    // Interim segments must be rejected.
    let interim_err = env
        .store
        .insert_segments(
            &m_body.id,
            &[SegmentDraft {
                track: Track::Me,
                speaker_label: "Me".into(),
                start_ms: 1000,
                end_ms: 2000,
                text: "partial".into(),
                is_final: false,
            }],
        )
        .unwrap_err();
    assert!(matches!(interim_err, AppError::InvalidInput(_)));

    // Search hits title first, includes U+E000/U+E001 markers, caps per meeting.
    let hits = env.store.search("budg", 20).unwrap();
    assert!(!hits.is_empty());
    assert_eq!(hits[0].meeting_id, m_title.id);
    assert_eq!(hits[0].source, SearchSource::Title);
    assert!(hits[0].snippet.contains('\u{E000}'));
    assert!(hits[0].snippet.contains('\u{E001}'));

    let body_hits: Vec<_> = hits.iter().filter(|h| h.meeting_id == m_body.id).collect();
    assert!(body_hits.len() <= 3, "should cap hits per meeting");
    assert!(body_hits.iter().any(|h| h.source == SearchSource::Notes));
    assert!(
        hits.iter()
            .filter(|h| h.source == SearchSource::Transcript)
            .all(|h| h.start_ms.is_some())
    );

    // Editing file on disk refreshes notes_fts when open_meeting() opens it.
    let body_path = Path::new(&m_body.vault_path);
    let updated_disk = fs::read_to_string(body_path)
        .unwrap()
        .replace("allocation", "zephyrmarker");
    fs::write(body_path, updated_disk).unwrap();
    assert!(env.store.search("zephyrmarker", 10).unwrap().is_empty());
    let _ = env.store.open_meeting(&m_body.id).unwrap();
    let refreshed_hits = env.store.search("zephyrmarker", 10).unwrap();
    assert_eq!(refreshed_hits.len(), 1);
    assert_eq!(refreshed_hits[0].meeting_id, m_body.id);

    // Hostile inputs never return an FTS5 error.
    for hostile in [
        "",
        "   ",
        "\"",
        "\"\"\"",
        "*",
        "AND",
        "OR",
        "NOT",
        "NEAR",
        "(",
        ")",
        "budget AND (Q2*",
        "🚀🔥",
        "title:budget",
        "foo\"bar*baz",
    ] {
        let res = env.store.search(hostile, 10);
        assert!(res.is_ok(), "hostile query failed: {hostile:?} -> {res:?}");
    }
    assert!(env.store.search("", 10).unwrap().is_empty());
    assert!(env.store.search("budget", 0).unwrap().is_empty());

    // Delete removes from title, notes, transcript indexes and calls Trash seam.
    env.store.delete_meeting(&m_title.id).unwrap();
    env.store.delete_meeting(&m_body.id).unwrap();
    assert!(env.store.search("budget", 20).unwrap().is_empty());
    assert_eq!(env.trashed.lock().unwrap().len(), 2);
}

#[test]
fn expiry_for_each_retention_setting() {
    let env = TestEnv::new();

    for (retention, expected_days) in [
        (AudioRetention::Days7, Some(7)),
        (AudioRetention::Days14, Some(14)),
        (AudioRetention::Days30, Some(30)),
        (AudioRetention::AfterEnhancement, None),
    ] {
        env.store
            .save_settings(&Settings {
                vault_path: Some(env.vault_dir.to_string_lossy().into_owned()),
                audio_retention: retention,
                ..Settings::default()
            })
            .unwrap();
        let meeting = env
            .store
            .create_meeting(Some("Retention Test"), MeetingStatus::Recording)
            .unwrap();
        let audio = env.create_audio_file(&format!("{}.m4a", meeting.id));
        let before = Utc::now() - Duration::seconds(2);
        let finished = env
            .store
            .finish_meeting(&meeting.id, 120, Some(&audio))
            .unwrap();
        let after = Utc::now() + Duration::seconds(2);

        match expected_days {
            Some(days) => {
                let expires_str = finished.audio_expires_at.expect("expected expiry");
                let expires = DateTime::parse_from_rfc3339(&expires_str)
                    .unwrap()
                    .with_timezone(&Utc);
                assert!(expires >= before + Duration::days(days));
                assert!(expires <= after + Duration::days(days));
            }
            None => assert_eq!(finished.audio_expires_at, None),
        }
    }
}

#[test]
fn purge_boundary_at_exact_now_and_missing_file_counts_as_purged() {
    let env = TestEnv::new();
    let meeting = env
        .store
        .create_meeting(Some("Boundary Test"), MeetingStatus::Recording)
        .unwrap();
    let audio = env.create_audio_file("boundary.m4a");
    let finished = env
        .store
        .finish_meeting(&meeting.id, 60, Some(&audio))
        .unwrap();
    let expires_at = DateTime::parse_from_rfc3339(finished.audio_expires_at.as_deref().unwrap())
        .unwrap()
        .with_timezone(&Utc);

    // One second before expiry: nothing purged.
    assert_eq!(
        env.store
            .purge_expired_audio(expires_at - Duration::seconds(1))
            .unwrap(),
        0
    );
    assert!(audio.exists());

    // Exactly at expiry: purged.
    assert_eq!(env.store.purge_expired_audio(expires_at).unwrap(), 1);
    assert!(!audio.exists());
    let after = env.store.meeting(&meeting.id).unwrap().meeting;
    assert_eq!(after.audio_path, None);
    assert_eq!(after.audio_expires_at, None);

    // Already-gone file still counts as purged.
    let m2 = env
        .store
        .create_meeting(Some("Already Gone"), MeetingStatus::Recording)
        .unwrap();
    let ghost = env.audio_dir.join("ghost.m4a");
    let f2 = env.store.finish_meeting(&m2.id, 30, Some(&ghost)).unwrap();
    let e2 = DateTime::parse_from_rfc3339(f2.audio_expires_at.as_deref().unwrap())
        .unwrap()
        .with_timezone(&Utc);
    assert_eq!(env.store.purge_expired_audio(e2).unwrap(), 1);
}

#[test]
fn purge_refuses_paths_outside_audio_dir_parent_traversal_and_symlinks() {
    let env = TestEnv::new();
    let outside = env._root.path().join("secret.m4a");
    fs::write(&outside, b"do-not-delete").unwrap();

    // 1. Direct path outside audio_dir.
    let m_out = env
        .store
        .create_meeting(Some("Outside"), MeetingStatus::Recording)
        .unwrap();
    env.store
        .finish_meeting(&m_out.id, 10, Some(&outside))
        .unwrap();
    assert!(env.store.purge_audio(&m_out.id).is_err());
    assert!(outside.exists());

    // 2. Path with `..` escaping audio_dir.
    let traversal = env.audio_dir.join("..").join("secret.m4a");
    let m_dot = env
        .store
        .create_meeting(Some("Traversal"), MeetingStatus::Recording)
        .unwrap();
    env.store
        .finish_meeting(&m_dot.id, 10, Some(&traversal))
        .unwrap();
    assert!(env.store.purge_audio(&m_dot.id).is_err());
    assert!(outside.exists());

    // 3. Symlink inside audio_dir pointing outside.
    #[cfg(unix)]
    {
        let link = env.audio_dir.join("link.m4a");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let m_link = env
            .store
            .create_meeting(Some("Symlink"), MeetingStatus::Recording)
            .unwrap();
        env.store
            .finish_meeting(&m_link.id, 10, Some(&link))
            .unwrap();
        assert!(env.store.purge_audio(&m_link.id).is_err());
        assert!(outside.exists());
        assert!(link.symlink_metadata().is_ok());
    }
}

#[test]
fn recover_interrupted_marks_recording_and_processing_failed() {
    let env = TestEnv::new();

    let rec = env
        .store
        .create_meeting(Some("Crashed Recording"), MeetingStatus::Recording)
        .unwrap();
    let proc_m = env
        .store
        .create_meeting(Some("Crashed Processing"), MeetingStatus::Processing)
        .unwrap();
    let ready = env
        .store
        .create_meeting(Some("Already Ready"), MeetingStatus::Ready)
        .unwrap();
    let already_failed = env
        .store
        .create_meeting(Some("Already Failed"), MeetingStatus::Failed)
        .unwrap();

    env.store
        .save_raw_notes(&rec.id, "kept notes", &[])
        .unwrap();
    env.store
        .insert_segments(&rec.id, &[seg(Track::Me, "Me", 0, 1500, "kept transcript")])
        .unwrap();

    let count = env.store.recover_interrupted().unwrap();
    assert_eq!(count, 2);

    let rec_detail = env.store.meeting(&rec.id).unwrap();
    assert_eq!(rec_detail.meeting.status, MeetingStatus::Failed);
    assert_eq!(rec_detail.raw_notes, "kept notes");
    assert_eq!(rec_detail.segments.len(), 1);
    assert!(
        fs::read_to_string(&rec.vault_path)
            .unwrap()
            .contains("status: failed")
    );

    assert_eq!(
        env.store.meeting(&proc_m.id).unwrap().meeting.status,
        MeetingStatus::Failed
    );
    assert_eq!(
        env.store.meeting(&ready.id).unwrap().meeting.status,
        MeetingStatus::Ready
    );
    assert_eq!(
        env.store
            .meeting(&already_failed.id)
            .unwrap()
            .meeting
            .status,
        MeetingStatus::Failed
    );

    assert_eq!(env.store.recover_interrupted().unwrap(), 0);
}

#[test]
fn recovers_from_poisoned_mutex() {
    let env = TestEnv::new();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = env.store.conn.lock().unwrap();
        panic!("intentional poison");
    }));
    assert!(env.store.conn.is_poisoned());
    // Must still operate without panicking.
    assert_eq!(env.store.settings().unwrap().stt_model, "nova-3");
}

// ------------------------------------------------------------ phase 3 (wave 0)

fn db_path_of(env: &TestEnv) -> PathBuf {
    env._root.path().join("data").join("notetaker.sqlite3")
}

#[test]
fn meetings_remember_whether_they_were_local_only() {
    let env = TestEnv::new();
    let cloud = env
        .store
        .create_meeting(Some("Cloud"), MeetingStatus::Ready)
        .unwrap();
    env.store
        .save_settings(&Settings {
            privacy_mode: PrivacyMode::LocalOnly,
            ..env.store.settings().unwrap()
        })
        .unwrap();
    let local = env
        .store
        .create_meeting(Some("Local"), MeetingStatus::Ready)
        .unwrap();
    assert!(!cloud.local_only);
    assert!(local.local_only);
    let listed = env.store.list_meetings().unwrap();
    let flag = |id: &str| listed.iter().find(|m| m.id == id).unwrap().local_only;
    assert!(!flag(&cloud.id));
    assert!(flag(&local.id));
    assert!(env.store.meeting(&local.id).unwrap().meeting.local_only);
}

#[test]
fn scoped_search_leaves_out_local_only_meetings() {
    let env = TestEnv::new();
    let cloud = env
        .store
        .create_meeting(Some("Roadmap cloud"), MeetingStatus::Ready)
        .unwrap();
    env.store
        .save_raw_notes(&cloud.id, "zebra budget review", &[])
        .unwrap();
    env.store
        .save_settings(&Settings {
            privacy_mode: PrivacyMode::LocalOnly,
            ..env.store.settings().unwrap()
        })
        .unwrap();
    let local = env
        .store
        .create_meeting(Some("Roadmap local"), MeetingStatus::Ready)
        .unwrap();
    env.store
        .save_raw_notes(&local.id, "zebra budget secret", &[])
        .unwrap();
    env.store
        .insert_segments(
            &local.id,
            &[seg(Track::Others, "Speaker 1", 0, 900, "zebra")],
        )
        .unwrap();

    let ids = |hits: Vec<SearchHit>| {
        let mut ids: Vec<String> = hits.into_iter().map(|hit| hit.meeting_id).collect();
        ids.sort();
        ids.dedup();
        ids
    };
    assert_eq!(
        ids(env.store.search_scoped("zebra", 20, false, None).unwrap()),
        vec![cloud.id.clone()]
    );
    let mut both = vec![cloud.id.clone(), local.id.clone()];
    both.sort();
    assert_eq!(ids(env.store.search("zebra", 20).unwrap()), both);
    assert_eq!(
        ids(env.store.search_scoped("zebra", 20, true, None).unwrap()),
        both
    );
}

#[test]
fn read_only_store_reads_beside_the_app_and_never_writes() {
    let env = TestEnv::new();
    let meeting = env
        .store
        .create_meeting(Some("Shared"), MeetingStatus::Ready)
        .unwrap();
    let path = db_path_of(&env);

    // While the app has the database open.
    let reader = Store::open_read_only(&path).unwrap();
    assert_eq!(reader.list_meetings().unwrap().len(), 1);
    assert!(reader.rename_meeting(&meeting.id, "Changed").is_err());
    assert!(
        reader
            .save_calendar_cache(&[], "2026-12-24T10:00:00Z")
            .is_err()
    );
    drop(reader);

    // And after it closed and checkpointed the write-ahead log away.
    let TestEnv { _root, store, .. } = env;
    drop(store);
    let reader = Store::open_read_only(&path).unwrap();
    assert_eq!(reader.list_meetings().unwrap()[0].title, "Shared");
    drop(_root);
}

#[test]
fn read_only_store_refuses_a_missing_or_different_database() {
    let env = TestEnv::new();
    let missing = env._root.path().join("nowhere.sqlite3");
    assert!(matches!(
        Store::open_read_only(&missing),
        Err(AppError::NotFound(_))
    ));
    let path = db_path_of(&env);
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", 3).unwrap();
    drop(conn);
    assert!(matches!(
        Store::open_read_only(&path),
        Err(AppError::Storage(_))
    ));
}

#[test]
fn calendar_cache_round_trips_without_event_notes() {
    let env = TestEnv::new();
    assert_eq!(env.store.calendar_cache().unwrap(), None);
    let event = CalendarEvent {
        id: "ev-1".into(),
        series_id: Some("series".into()),
        title: "Design review".into(),
        starts_at: "2026-12-24T15:00:00Z".into(),
        ends_at: "2026-12-24T15:30:00Z".into(),
        calendar_name: "Work".into(),
        attendees: vec![crate::contracts::Attendee {
            name: Some("Ana".into()),
            email: Some("ana@example.com".into()),
        }],
        join_service: None,
        join_url: None,
        notes: Some("Dial-in PIN 4242".into()),
    };
    env.store
        .save_calendar_cache(std::slice::from_ref(&event), "2026-12-24T14:00:00Z")
        .unwrap();
    env.store
        .save_calendar_cache(std::slice::from_ref(&event), "2026-12-24T14:15:00Z")
        .unwrap();
    let cached = env.store.calendar_cache().unwrap().unwrap();
    assert_eq!(cached.fetched_at, "2026-12-24T14:15:00Z");
    assert_eq!(cached.events.len(), 1);
    assert_eq!(cached.events[0].notes, None);
    assert_eq!(cached.events[0].title, "Design review");
    let raw: String = env
        .store
        .with_conn(|conn| {
            conn.query_row("SELECT events_json FROM calendar_cache", [], |row| {
                row.get(0)
            })
            .map_err(db::storage_err)
        })
        .unwrap();
    assert!(!raw.contains("4242"));

    env.store.clear_calendar_cache().unwrap();
    assert_eq!(env.store.calendar_cache().unwrap(), None);
}

#[test]
fn default_db_path_is_the_tauri_data_folder() {
    let path = default_db_path().unwrap();
    assert!(
        path.ends_with("Library/Application Support/com.ainotetaker.desktop/notetaker.sqlite3")
    );
}

/// The audio purge at startup runs before the watcher looks at the vault, so it must not hide what
/// was edited while the app was closed.
#[test]
fn a_metadata_write_keeps_an_outside_edit_and_is_not_taken_for_ours() {
    let env = TestEnv::new();
    let meeting = env
        .store
        .create_meeting(Some("Weekly"), MeetingStatus::Processing)
        .unwrap();
    env.store
        .save_raw_notes(&meeting.id, "- as saved here", &[])
        .unwrap();
    let path = Path::new(&meeting.vault_path);
    let edited = fs::read_to_string(path)
        .unwrap()
        .replace("title: Weekly", "title: Weekly with finance")
        .replace("- as saved here", "- as edited elsewhere");
    fs::write(path, &edited).unwrap();

    env.store
        .set_status(&meeting.id, MeetingStatus::Ready)
        .unwrap();

    let doc = vault::read_doc(path).unwrap();
    assert_eq!(doc.frontmatter_str("title"), Some("Weekly with finance"));
    assert_eq!(doc.frontmatter_str("status"), Some("ready"));
    assert_eq!(doc.raw_notes, "- as edited elsewhere");

    // A rename here is the user's own choice and wins.
    env.store.rename_meeting(&meeting.id, "Finance").unwrap();
    let doc = vault::read_doc(path).unwrap();
    assert_eq!(doc.frontmatter_str("title"), Some("Finance"));
}

#[test]
fn opening_a_meeting_says_whether_it_took_in_an_outside_edit() {
    let env = TestEnv::new();
    let meeting = env
        .store
        .create_meeting(Some("Weekly"), MeetingStatus::Ready)
        .unwrap();
    // Windows line endings are stored as the file holds them, so our own save is no edit.
    env.store
        .save_raw_notes(&meeting.id, "- one\r\n- two", &[])
        .unwrap();
    env.store
        .save_enhanced_notes(&meeting.id, "# Notes\r\n- three")
        .unwrap();
    let (detail, edited) = env.store.open_meeting(&meeting.id).unwrap();
    assert_eq!(detail.raw_notes, "- one\n- two");
    assert!(!edited);

    let path = Path::new(&meeting.vault_path);
    let text = fs::read_to_string(path).unwrap().replace("- two", "- 2");
    fs::write(path, text).unwrap();
    // A read for a copy, a recipe or a webhook sees the edit and leaves reporting it to others.
    assert_eq!(
        env.store.meeting(&meeting.id).unwrap().raw_notes,
        "- one\n- 2"
    );
    assert!(env.store.open_meeting(&meeting.id).unwrap().1);
    assert!(!env.store.open_meeting(&meeting.id).unwrap().1);
}

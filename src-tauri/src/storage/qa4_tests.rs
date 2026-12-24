//! Phase 4 QA-1 adversarial tests for Spaces, paths, moves, renames, glossary, and schema-4 migration.

use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
};

use rusqlite::Connection;
use tempfile::TempDir;

use crate::contracts::{
    AppError, AudioLayout, GLOSSARY_MAX_TERMS, GLOSSARY_TERM_MAX_CHARS, GlossaryDraft, Meeting,
    MeetingStatus, NewMeeting, PrivacyMode, SPACE_MAX_DEPTH, SegmentDraft, Settings, Track,
};

use super::{Store, db, spaces::SpacePath};

struct Env {
    root: TempDir,
    vault: PathBuf,
    store: Arc<Store>,
}

impl Env {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let vault = root.path().join("vault");
        let audio = root.path().join("audio");
        fs::create_dir_all(&vault).unwrap();
        fs::create_dir_all(&audio).unwrap();
        let store = Store::open_with_trasher(
            &root.path().join("data/db.sqlite3"),
            &audio,
            Box::new(|p: &Path| {
                let _ = fs::remove_file(p);
                Ok(())
            }),
        )
        .unwrap();
        store
            .save_settings(&Settings {
                vault_path: Some(vault.to_string_lossy().into_owned()),
                privacy_mode: PrivacyMode::CloudFast,
                ..Settings::default()
            })
            .unwrap();
        Self {
            root,
            vault,
            store: Arc::new(store),
        }
    }

    fn dir(&self, rel: &str) -> PathBuf {
        let d = self.vault.join(rel);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn meeting(&self, space: &str, title: &str) -> Meeting {
        if !space.is_empty() {
            self.dir(space);
        }
        self.store
            .create_meeting_in(
                Some(title),
                MeetingStatus::Ready,
                &NewMeeting {
                    space: Some(space.to_owned()),
                    ..NewMeeting::default()
                },
            )
            .unwrap()
    }
}

#[test]
fn qa4_space_path_rejects_traversal_hidden_control_deep_and_long() {
    let nine_levels = ["a"; SPACE_MAX_DEPTH + 1].join("/");
    let long_256 = "z".repeat(256);
    for bad in [
        "..",
        "../x",
        "/etc",
        "a/../b",
        ".hidden",
        "a/.hidden",
        "a//b",
        "Clients/",
        "a\0b",
        "a\nb",
        "a\rb",
        "a\tb",
        &long_256,
        &nine_levels,
        "./Clients",
        "Clients/.",
        "   ",
    ] {
        assert!(
            matches!(SpacePath::parse(bad), Err(AppError::InvalidInput(_))),
            "expected InvalidInput for {bad:?}"
        );
        assert!(
            matches!(SpacePath::parse_new(bad), Err(AppError::InvalidInput(_))),
            "expected parse_new InvalidInput for {bad:?}"
        );
        // inbox_space in save_settings must also refuse it.
        let env = Env::new();
        let mut settings = env.store.settings().unwrap();
        settings.inbox_space = bad.to_owned();
        assert!(
            matches!(
                env.store.save_settings(&settings),
                Err(AppError::InvalidInput(_))
            ),
            "expected save_settings inbox_space InvalidInput for {bad:?}"
        );
    }

    // Backslash is rejected by parse_new.
    assert!(matches!(
        SpacePath::parse_new(r"a\b"),
        Err(AppError::InvalidInput(_))
    ));
}

/// Proves whether `SpacePath::parse` (used by `inbox_space`, `move_meeting`, `rename_space`,
/// `ask_memory`, and MCP `space` filter) rejects backslash `\`.
#[test]
#[ignore = "QA-1 finding 1: SpacePath::parse accepts backslash '\\' (only parse_new rejects it)"]
fn qa4_space_path_parse_rejects_backslash() {
    let env = Env::new();
    assert!(
        matches!(SpacePath::parse(r"a\b"), Err(AppError::InvalidInput(_))),
        "SpacePath::parse accepted backslash: {:?}",
        SpacePath::parse(r"a\b")
    );
    let mut settings = env.store.settings().unwrap();
    settings.inbox_space = r"a\b".to_owned();
    assert!(matches!(
        env.store.save_settings(&settings),
        Err(AppError::InvalidInput(_))
    ));
}

#[test]
fn qa4_space_path_nfc_nfd_and_case_folding() {
    let env = Env::new();
    let nfc = "Caf\u{00e9}";
    let nfd = "Cafe\u{0301}";
    let m = env.meeting(nfc, "Coffee");
    assert_eq!(m.space, nfc);

    // create_space with NFD or upper case resolves to the existing NFC spelling on disk.
    let via_nfd = env.store.create_space(nfd).unwrap();
    assert_eq!(via_nfd.path, nfc);
    let via_upper = env.store.create_space("CAF\u{00c9}").unwrap();
    assert_eq!(via_upper.path, nfc);

    // move_meeting with NFD spelling is a no-op on the same Space.
    let stayed = env.store.move_meeting(&m.id, nfd).unwrap();
    assert_eq!(stayed.vault_path, m.vault_path);
    assert_eq!(stayed.space, nfc);

    // CLIENTS vs Clients.
    env.dir("Clients");
    let c = env.store.create_space("CLIENTS").unwrap();
    assert_eq!(c.path, "Clients");
}

#[test]
fn qa4_symlink_swapped_between_calls_is_refused() {
    let env = Env::new();
    let outside = env.root.path().join("outside");
    let inside = env.vault.join("InsideReal");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&inside).unwrap();

    let space = env.store.create_space("Swapped").unwrap();
    assert_eq!(space.path, "Swapped");
    let m = env.meeting("", "Note");
    let orig_bytes = fs::read(&m.vault_path).unwrap();

    // Swap Swapped for a symlink pointing outside the vault between create and move.
    fs::remove_dir(env.vault.join("Swapped")).unwrap();
    symlink(&outside, env.vault.join("Swapped")).unwrap();
    assert!(matches!(
        env.store.move_meeting(&m.id, "Swapped"),
        Err(AppError::InvalidInput(_))
    ));
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    assert_eq!(fs::read(&m.vault_path).unwrap(), orig_bytes);

    // Swap Swapped for a symlink pointing inside the vault.
    fs::remove_file(env.vault.join("Swapped")).unwrap();
    symlink(&inside, env.vault.join("Swapped")).unwrap();
    assert!(matches!(
        env.store.move_meeting(&m.id, "Swapped"),
        Err(AppError::InvalidInput(_))
    ));
    assert_eq!(fs::read_dir(&inside).unwrap().count(), 0);
    assert_eq!(fs::read(&m.vault_path).unwrap(), orig_bytes);

    // Swap parent folder of a meeting file for a symlink.
    let nested = env.meeting("Parent/Child", "Nested");
    let nested_bytes = fs::read(&nested.vault_path).unwrap();
    let file_name = Path::new(&nested.vault_path)
        .file_name()
        .unwrap()
        .to_owned();
    fs::rename(
        env.vault.join("Parent/Child"),
        outside.join("MovedChildDir"),
    )
    .unwrap();
    symlink(
        outside.join("MovedChildDir"),
        env.vault.join("Parent/Child"),
    )
    .unwrap();
    assert!(matches!(
        env.store.move_meeting(&nested.id, "InsideReal"),
        Err(AppError::InvalidInput(_))
    ));
    assert_eq!(
        fs::read(outside.join("MovedChildDir").join(&file_name)).unwrap(),
        nested_bytes
    );

    // Swap meeting file itself for a symlink pointing inside vault.
    let own = env.meeting("InsideReal", "Own");
    let own_bytes = fs::read(&own.vault_path).unwrap();
    let other_file = env.vault.join("target.md");
    fs::rename(&own.vault_path, &other_file).unwrap();
    symlink(&other_file, &own.vault_path).unwrap();
    assert!(matches!(
        env.store.move_meeting(&own.id, ""),
        Err(AppError::InvalidInput(_))
    ));
    assert_eq!(fs::read(&other_file).unwrap(), own_bytes);
}

#[test]
fn qa4_concurrent_moves_preserve_bytes_and_never_overwrite() {
    let env = Env::new();
    env.dir("A");
    env.dir("B");
    env.dir("C");
    let m = env.meeting("", "Race Move");
    let orig_bytes = fs::read(&m.vault_path).unwrap();

    // Pre-place files with the same name in A, B, and C so collision numbering is stressed too.
    let name = Path::new(&m.vault_path).file_name().unwrap().to_owned();
    for dir in ["A", "B", "C"] {
        fs::write(env.vault.join(dir).join(&name), format!("occupied-{dir}")).unwrap();
    }

    let handles: Vec<_> = ["A", "B", "C", "A", "B", ""]
        .into_iter()
        .map(|target| {
            let store = Arc::clone(&env.store);
            let id = m.id.clone();
            thread::spawn(move || store.move_meeting(&id, target))
        })
        .collect();
    for h in handles {
        h.join().unwrap().unwrap();
    }

    let final_row = env.store.meeting(&m.id).unwrap().meeting;
    assert_eq!(fs::read(&final_row.vault_path).unwrap(), orig_bytes);
    for dir in ["A", "B", "C"] {
        assert_eq!(
            fs::read_to_string(env.vault.join(dir).join(&name)).unwrap(),
            format!("occupied-{dir}")
        );
    }
}

#[test]
fn qa4_rename_clients_never_catches_clients2_and_rolls_back_on_db_error() {
    let env = Env::new();
    let m1 = env.meeting("Clients", "One");
    let m2 = env.meeting("Clients/Acme", "Two");
    let m3 = env.meeting("Clients2", "Three");
    let m4 = env.meeting("Clients 2", "Four");
    let m1_bytes = fs::read(&m1.vault_path).unwrap();
    let m2_bytes = fs::read(&m2.vault_path).unwrap();

    // Inject DB failure mid-update: both folder and DB stay unchanged.
    env.store
        .with_conn(|conn| {
            conn.execute_batch(
                "CREATE TEMP TRIGGER qa4_fail_rename BEFORE UPDATE ON meetings
                 BEGIN SELECT RAISE(ABORT, 'qa4 rename boom'); END;",
            )
            .map_err(db::storage_err)
        })
        .unwrap();
    assert!(env.store.rename_space("Clients", "Customers").is_err());
    assert!(env.vault.join("Clients/Acme").is_dir());
    assert!(!env.vault.join("Customers").exists());
    assert_eq!(fs::read(&m1.vault_path).unwrap(), m1_bytes);
    assert_eq!(fs::read(&m2.vault_path).unwrap(), m2_bytes);

    env.store
        .with_conn(|conn| {
            conn.execute_batch("DROP TRIGGER qa4_fail_rename;")
                .map_err(db::storage_err)
        })
        .unwrap();

    env.store.rename_space("Clients", "Customers").unwrap();
    assert_eq!(
        env.store.meeting(&m1.id).unwrap().meeting.space,
        "Customers"
    );
    assert_eq!(
        env.store.meeting(&m2.id).unwrap().meeting.space,
        "Customers/Acme"
    );
    assert_eq!(env.store.meeting(&m3.id).unwrap().meeting.space, "Clients2");
    assert_eq!(
        env.store.meeting(&m4.id).unwrap().meeting.space,
        "Clients 2"
    );
    assert_eq!(
        env.store.meeting(&m3.id).unwrap().meeting.vault_path,
        m3.vault_path
    );
    assert_eq!(
        env.store.meeting(&m4.id).unwrap().meeting.vault_path,
        m4.vault_path
    );
}

#[test]
fn qa4_glossary_200_terms_special_chars_and_newlines_rejected() {
    let env = Env::new();
    // 200 valid terms of 60 characters including emoji, &, =, %, quotes.
    let prefixes = ["&=%\"'", "🚀&=é", "Q'\"%=", "αβγ&="];
    for i in 0..GLOSSARY_MAX_TERMS {
        let p = prefixes[i % prefixes.len()];
        let idx = format!("{i:03}");
        let pad_len = GLOSSARY_TERM_MAX_CHARS - p.chars().count() - idx.chars().count();
        let term = format!("{p}{idx}{}", "x".repeat(pad_len));
        assert_eq!(term.chars().count(), GLOSSARY_TERM_MAX_CHARS);
        env.store
            .add_glossary_term(&GlossaryDraft {
                term,
                hint: Some(format!("hint {i} & = % \" '")),
            })
            .unwrap();
    }
    assert_eq!(env.store.list_glossary().unwrap().len(), GLOSSARY_MAX_TERMS);
    assert!(matches!(
        env.store.add_glossary_term(&GlossaryDraft {
            term: "overflow".into(),
            hint: None,
        }),
        Err(AppError::InvalidInput(_))
    ));
    env.store
        .delete_glossary_term(&env.store.list_glossary().unwrap()[0].id)
        .unwrap();
    // Newline inside term or hint is refused.
    for bad in [
        GlossaryDraft {
            term: "a\nb".into(),
            hint: None,
        },
        GlossaryDraft {
            term: "ok".into(),
            hint: Some("line1\nline2".into()),
        },
        GlossaryDraft {
            term: "ok".into(),
            hint: Some("line1\u{2028}line2".into()),
        },
    ] {
        assert!(matches!(
            env.store.add_glossary_term(&bad),
            Err(AppError::InvalidInput(_))
        ));
    }
}

#[test]
fn qa4_migration_from_schema_4_preserves_data_and_sets_defaults() {
    let root = TempDir::new().unwrap();
    let db_path = root.path().join("legacy.sqlite3");
    let audio_dir = root.path().join("audio");
    fs::create_dir_all(&audio_dir).unwrap();

    // Build a genuine schema-4 database using migrations 0001..=0004.
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.pragma_update(None, "foreign_keys", "ON").unwrap();
        for sql in [
            include_str!("../../migrations/0001_init.sql"),
            include_str!("../../migrations/0002_phase2_memory_calendar.sql"),
            include_str!("../../migrations/0003_local_only_meetings.sql"),
            include_str!("../../migrations/0004_phase3_workflows.sql"),
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 4_i64).unwrap();

        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('vault_path', '/tmp/fake-vault'), ('privacy_mode', 'cloud_fast')",
            [],
        )
        .unwrap();

        // 4 meetings: (1) has 'me' segment, (2) has linked event, (3) has marker, (4) pure import.
        for (id, title) in [
            ("m-seg", "With Me Seg"),
            ("m-evt", "With Event"),
            ("m-mrk", "With Marker"),
            ("m-imp", "Imported Call"),
        ] {
            conn.execute(
                "INSERT INTO meetings (id, title, created_at, duration_sec, status, vault_path, local_only)
                 VALUES (?1, ?2, '2026-12-01T10:00:00Z', 60, 'ready', '/tmp/fake-vault/' || ?1 || '.md', 0)",
                [id, title],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO transcript_segments (id, meeting_id, track, speaker_label, start_ms, end_ms, text, is_final)
             VALUES ('s1', 'm-seg', 'me', 'Me', 0, 1000, 'hello', 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO meeting_events (meeting_id, event_id, series_id, starts_at)
             VALUES ('m-evt', 'evt-1', NULL, '2026-12-01T10:00:00Z')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO meeting_markers (id, meeting_id, kind, timestamp_ms, text, created_at)
             VALUES ('mk-1', 'm-mrk', 'decision', 500, 'ship', '2026-12-01T10:00:00Z')",
            [],
        )
        .unwrap();
    }

    let store = Store::open(&db_path, &audio_dir).unwrap();
    let settings = store.settings().unwrap();
    // Existing cloud install keeps English.
    assert_eq!(settings.stt_language.as_deref(), Some("en"));

    let m_seg = store.with_conn(|c| db::get_meeting(c, "m-seg")).unwrap();
    let m_evt = store.with_conn(|c| db::get_meeting(c, "m-evt")).unwrap();
    let m_mrk = store.with_conn(|c| db::get_meeting(c, "m-mrk")).unwrap();
    let m_imp = store.with_conn(|c| db::get_meeting(c, "m-imp")).unwrap();
    assert_eq!(m_seg.audio_layout, AudioLayout::MeOthers);
    assert_eq!(m_evt.audio_layout, AudioLayout::MeOthers);
    assert_eq!(m_mrk.audio_layout, AudioLayout::MeOthers);
    assert_eq!(m_imp.audio_layout, AudioLayout::Mixed);
    for m in [&m_seg, &m_evt, &m_mrk, &m_imp] {
        assert_eq!(m.space, "");
    }

    // Read-only Store works on the migrated schema-5 DB.
    let ro = Store::open_read_only(&db_path).unwrap();
    assert_eq!(ro.list_meetings().unwrap().len(), 4);

    // Schema-4 DB in local_only mode must NOT get stt_language='en'.
    let local_db = root.path().join("legacy-local.sqlite3");
    {
        let conn = Connection::open(&local_db).unwrap();
        for sql in [
            include_str!("../../migrations/0001_init.sql"),
            include_str!("../../migrations/0002_phase2_memory_calendar.sql"),
            include_str!("../../migrations/0003_local_only_meetings.sql"),
            include_str!("../../migrations/0004_phase3_workflows.sql"),
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 4_i64).unwrap();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('vault_path', '/tmp/v'), ('privacy_mode', 'local_only')",
            [],
        )
        .unwrap();
    }
    let local_store = Store::open(&local_db, &audio_dir).unwrap();
    assert_eq!(local_store.settings().unwrap().stt_language, None);

    // Verify FTS trigger sanity after migration.
    local_store
        .save_settings(&Settings {
            vault_path: Some(root.path().to_string_lossy().into_owned()),
            ..local_store.settings().unwrap()
        })
        .unwrap();
    let created = local_store
        .create_meeting(Some("PostMig"), MeetingStatus::Ready)
        .unwrap();
    local_store
        .insert_segments(
            &created.id,
            &[SegmentDraft {
                track: Track::Others,
                speaker_label: "Others".into(),
                start_ms: 0,
                end_ms: 1000,
                text: "migratedtoken".into(),
                is_final: true,
            }],
        )
        .unwrap();
    assert_eq!(local_store.search("migratedtoken", 5).unwrap().len(), 1);
}

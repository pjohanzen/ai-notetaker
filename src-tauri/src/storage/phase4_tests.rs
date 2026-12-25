//! Phase 4 foundations: migration 0005, the new settings, and meetings made in a Space.

use std::{
    fs,
    path::{Path, PathBuf},
};

use rusqlite::Connection;
use tempfile::TempDir;

use super::*;
use crate::contracts::{AudioLayout, DISCLOSURE_NOTICE_MAX_CHARS, MeetingKind};

struct Env {
    root: TempDir,
    vault: PathBuf,
    audio: PathBuf,
    store: Store,
}

impl Env {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let (vault, audio) = (root.path().join("vault"), root.path().join("audio"));
        fs::create_dir_all(&vault).unwrap();
        fs::create_dir_all(&audio).unwrap();
        let store = Store::open(&root.path().join("db.sqlite3"), &audio).unwrap();
        store.save_settings(&settings_for_vault(&vault)).unwrap();
        Self {
            root,
            vault,
            audio,
            store,
        }
    }
}

fn settings_for_vault(vault: &Path) -> Settings {
    Settings {
        vault_path: Some(vault.to_string_lossy().into_owned()),
        ..Settings::default()
    }
}

/// A database as Phase 3.5 left it.
fn v4_database(path: &Path, privacy_mode: Option<&str>) -> Connection {
    let conn = Connection::open(path).unwrap();
    for migration in [
        include_str!("../../migrations/0001_init.sql"),
        include_str!("../../migrations/0002_phase2_memory_calendar.sql"),
        include_str!("../../migrations/0003_local_only_meetings.sql"),
        include_str!("../../migrations/0004_phase3_workflows.sql"),
    ] {
        conn.execute_batch(migration).unwrap();
    }
    conn.pragma_update(None, "user_version", 4).unwrap();
    conn.execute(
        "INSERT INTO settings (key, value) VALUES ('vault_path', '/tmp/vault')",
        [],
    )
    .unwrap();
    if let Some(mode) = privacy_mode {
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('privacy_mode', ?1)",
            [mode],
        )
        .unwrap();
    }
    conn
}

#[test]
fn migration_5_keeps_every_meeting_and_tells_recordings_from_imports() {
    let root = TempDir::new().unwrap();
    let db = root.path().join("db.sqlite3");
    let conn = v4_database(&db, None);
    for (id, title) in [
        ("spoke", "I spoke"),
        ("event", "Listened"),
        ("import", "A file"),
    ] {
        conn.execute(
            "INSERT INTO meetings (id, title, created_at, duration_sec, status, vault_path)
             VALUES (?1, ?2, '2026-12-01T09:00:00Z', 60, 'ready', '/tmp/vault/' || ?1 || '.md')",
            [id, title],
        )
        .unwrap();
    }
    for (id, meeting, track) in [("s1", "spoke", "me"), ("s2", "import", "others")] {
        conn.execute(
            "INSERT INTO transcript_segments
                (id, meeting_id, track, speaker_label, start_ms, end_ms, text, is_final)
             VALUES (?1, ?2, ?3, 'X', 0, 10, 'hello', 1)",
            [id, meeting, track],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO meeting_events (meeting_id, event_id, starts_at)
         VALUES ('event', 'e1', '2026-12-01T09:00:00Z')",
        [],
    )
    .unwrap();
    drop(conn);

    let store = Store::open(&db, &root.path().join("audio")).unwrap();
    let meetings = store.list_meetings().unwrap();
    assert_eq!(meetings.len(), 3);
    for meeting in &meetings {
        assert_eq!(meeting.space, "");
        let expected = if meeting.id == "import" {
            AudioLayout::Mixed
        } else {
            AudioLayout::MeOthers
        };
        assert_eq!(meeting.audio_layout, expected, "{}", meeting.id);
    }
}

#[test]
fn migration_6_defaults_existing_meetings_and_round_trips_voice_memo_kind() {
    let root = TempDir::new().unwrap();
    let db = root.path().join("db.sqlite3");
    let audio = root.path().join("audio");
    let vault = root.path().join("vault");
    fs::create_dir_all(&vault).unwrap();
    let conn = v4_database(&db, None);
    conn.execute(
        "INSERT INTO meetings (id, title, created_at, duration_sec, status, vault_path)
         VALUES ('old', 'Before Phase 6', '2026-12-01T09:00:00Z', 60, 'ready', '/tmp/vault/old.md')",
        [],
    )
    .unwrap();
    drop(conn);

    let store = Store::open(&db, &audio).unwrap();
    let old = store
        .list_meetings()
        .unwrap()
        .into_iter()
        .find(|meeting| meeting.id == "old")
        .unwrap();
    assert_eq!(old.kind, MeetingKind::Meeting);

    let mut settings = store.settings().unwrap();
    settings.vault_path = Some(vault.to_string_lossy().into_owned());
    store.save_settings(&settings).unwrap();
    let memo = store
        .create_meeting_in(
            Some("Quick memo"),
            MeetingStatus::Ready,
            &NewMeeting {
                kind: MeetingKind::VoiceMemo,
                ..NewMeeting::default()
            },
        )
        .unwrap();
    assert_eq!(memo.kind, MeetingKind::VoiceMemo);
    assert_eq!(
        store.meeting(&memo.id).unwrap().meeting.kind,
        MeetingKind::VoiceMemo
    );
    drop(store);

    let reopened = Store::open_read_only(&db).unwrap();
    assert_eq!(
        reopened.meeting(&memo.id).unwrap().meeting.kind,
        MeetingKind::VoiceMemo
    );
}

#[test]
fn an_existing_cloud_setup_keeps_english_and_others_detect_the_language() {
    for (mode, expected) in [
        (None, Some("en")),
        (Some("cloud_fast"), Some("en")),
        (Some("local_only"), None),
    ] {
        let root = TempDir::new().unwrap();
        let db = root.path().join("db.sqlite3");
        drop(v4_database(&db, mode));
        let store = Store::open(&db, &root.path().join("audio")).unwrap();
        let language = store.settings().unwrap().stt_language;
        assert_eq!(language.as_deref(), expected, "{mode:?}");
    }
    let root = TempDir::new().unwrap();
    let new = Store::open(&root.path().join("db.sqlite3"), root.path()).unwrap();
    assert_eq!(new.settings().unwrap().stt_language, None);
}

#[test]
fn a_language_and_a_notice_are_checked_before_they_are_saved() {
    let env = Env::new();
    let base = settings_for_vault(&env.vault);
    for bad in ["english", "EN", "xx", "en-US"] {
        let settings = Settings {
            stt_language: Some(bad.into()),
            ..base.clone()
        };
        assert!(env.store.save_settings(&settings).is_err(), "{bad}");
    }
    let blank = Settings {
        stt_language: Some(" ".into()),
        disclosure_notice: "  \n ".into(),
        ..base.clone()
    };
    let saved = env.store.save_settings(&blank).unwrap();
    assert_eq!(saved.stt_language, None);
    assert_eq!(
        saved.disclosure_notice,
        Settings::default().disclosure_notice
    );
    let long = Settings {
        disclosure_notice: "é".repeat(DISCLOSURE_NOTICE_MAX_CHARS + 1),
        ..base
    };
    assert!(env.store.save_settings(&long).is_err());
}

#[test]
fn the_inbox_folder_may_be_missing_but_never_the_vault_or_our_own_recordings() {
    let env = Env::new();
    let inner = env.vault.join("Memos");
    fs::create_dir_all(&inner).unwrap();
    let link = env.root.path().join("link");
    std::os::unix::fs::symlink(&env.vault, &link).unwrap();
    let with_inbox = |path: Option<&Path>| Settings {
        inbox_enabled: true,
        inbox_path: path.map(|path| path.to_string_lossy().into_owned()),
        ..settings_for_vault(&env.vault)
    };
    for refused in [
        None,
        Some(env.vault.as_path()),
        Some(inner.as_path()),
        Some(link.as_path()),
        Some(env.audio.as_path()),
        Some(Path::new("memos")),
    ] {
        assert!(
            matches!(
                env.store.save_settings(&with_inbox(refused)),
                Err(AppError::InvalidInput(_))
            ),
            "{refused:?}"
        );
    }
    let missing = env.root.path().join("not mounted");
    let saved = env
        .store
        .save_settings(&with_inbox(Some(&missing)))
        .unwrap();
    assert_eq!(saved.inbox_path.as_deref(), missing.to_str());

    let escaping = Settings {
        inbox_space: "../outside".into(),
        ..with_inbox(Some(&missing))
    };
    assert!(env.store.save_settings(&escaping).is_err());
}

#[test]
fn a_meeting_goes_to_its_space_or_to_the_vault_folder_when_that_is_unusable() {
    let env = Env::new();
    fs::create_dir_all(env.vault.join("Clients/Acme")).unwrap();
    let outside = env.root.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, env.vault.join("Out")).unwrap();

    let create = |space: &str| {
        env.store
            .create_meeting_in(
                Some("Call"),
                MeetingStatus::Recording,
                &NewMeeting {
                    space: Some(space.into()),
                    local_only: false,
                    audio_layout: AudioLayout::MeOthers,
                    kind: Default::default(),
                },
            )
            .unwrap()
    };
    let acme = create("clients/acme");
    assert_eq!(acme.space, "Clients/Acme");
    assert_eq!(
        Path::new(&acme.vault_path).parent(),
        Some(env.vault.join("Clients/Acme").as_path())
    );
    assert_eq!(acme.audio_layout, AudioLayout::MeOthers);
    assert_eq!(env.store.meeting(&acme.id).unwrap().meeting, acme);

    for unusable in ["Gone", "Out", "../outside", ""] {
        let meeting = create(unusable);
        assert_eq!(meeting.space, "", "{unusable}");
        assert_eq!(
            Path::new(&meeting.vault_path).parent(),
            Some(env.vault.as_path())
        );
    }
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn a_new_meeting_can_be_more_private_than_the_app_and_never_less() {
    let env = Env::new();
    let create = |local_only| {
        env.store
            .create_meeting_in(
                Some("Memo"),
                MeetingStatus::Processing,
                &NewMeeting {
                    local_only,
                    ..NewMeeting::default()
                },
            )
            .unwrap()
            .local_only
    };
    assert!(create(true));
    assert!(!create(false));
    env.store
        .save_settings(&Settings {
            privacy_mode: PrivacyMode::LocalOnly,
            ..settings_for_vault(&env.vault)
        })
        .unwrap();
    assert!(create(false));
}

/// Finder may move the folder a meeting is in while it records. The watcher follows a moment
/// later; the recording must be on record by then.
#[test]
fn a_recording_is_kept_when_its_file_was_just_moved_away() {
    let env = Env::new();
    fs::create_dir_all(env.vault.join("Clients")).unwrap();
    let meeting = env
        .store
        .create_meeting_in(
            Some("Call"),
            MeetingStatus::Recording,
            &NewMeeting {
                space: Some("Clients".into()),
                ..NewMeeting::default()
            },
        )
        .unwrap();
    fs::rename(env.vault.join("Clients"), env.vault.join("Customers")).unwrap();

    let audio = env.audio.join("a.m4a");
    fs::write(&audio, b"audio").unwrap();
    env.store
        .set_status(&meeting.id, MeetingStatus::Processing)
        .unwrap();
    env.store.attach_audio(&meeting.id, 61, &audio).unwrap();
    let attached = &env.store.list_meetings().unwrap()[0];
    assert_eq!(attached.status, MeetingStatus::Processing);
    assert_eq!(attached.audio_path.as_deref(), audio.to_str());
    assert!(attached.audio_expires_at.is_some());

    let done = env
        .store
        .finish_meeting(&meeting.id, 61, Some(&audio))
        .unwrap();
    assert_eq!(done.status, MeetingStatus::Ready);
    assert_eq!(env.store.list_meetings().unwrap(), [done]);
}

/// Quitting while another app's change is in the way must not drop what was typed.
#[test]
fn notes_that_cannot_be_saved_go_to_a_new_file_beside_the_meeting() {
    let env = Env::new();
    let meeting = env
        .store
        .create_meeting(Some("Weekly"), MeetingStatus::Ready)
        .unwrap();
    let file = PathBuf::from(&meeting.vault_path);
    let theirs = fs::read(&file).unwrap();
    let stem = file.file_stem().unwrap().to_string_lossy().into_owned();

    let first = env.store.save_notes_copy(&meeting.id, "- mine").unwrap();
    let second = env
        .store
        .save_notes_copy(&meeting.id, "- mine, later")
        .unwrap();
    assert_eq!(first, format!("{stem} (unsaved notes).md"));
    assert_eq!(second, format!("{stem} (unsaved notes 2).md"));
    let read = |name: &str| fs::read_to_string(env.vault.join(name)).unwrap();
    assert_eq!(read(&first), "- mine");
    assert_eq!(read(&second), "- mine, later");
    assert_eq!(fs::read(&file).unwrap(), theirs);

    assert!(
        env.store
            .save_notes_copy("no-such-meeting", "- mine")
            .is_err()
    );
}

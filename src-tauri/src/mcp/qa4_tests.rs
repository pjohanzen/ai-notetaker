//! Phase 4 QA-1 adversarial tests for live MCP with nested Spaces, latency, leak checks,
//! self-move silence, and invalid space filter handling.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use chrono::Utc;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{
    contracts::{
        CalendarEvent, CommitmentDraft, CommitmentStatus, JoinService, MeetingKind, MeetingStatus,
        NewMeeting, PrivacyMode, Settings, VaultMeetingUpdated,
    },
    storage::Store,
    watcher::VaultWatch,
};

use super::tools::{
    TOOL_GET_MEETING, TOOL_GET_UPCOMING_BRIEF, TOOL_LIST_COMMITMENTS, TOOL_LIST_SPEAKERS,
    TOOL_SEARCH_MEETINGS, dispatch_tool,
};

struct Env {
    _root: TempDir,
    db_path: PathBuf,
    vault_dir: PathBuf,
    store: Arc<Store>,
}

impl Env {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let db_path = root.path().join("data/notetaker.sqlite3");
        let audio_dir = root.path().join("audio");
        let vault_dir = root.path().join("vault");
        fs::create_dir_all(&audio_dir).unwrap();
        fs::create_dir_all(&vault_dir).unwrap();
        let store = Store::open_with_trasher(
            &db_path,
            &audio_dir,
            Box::new(|p: &Path| {
                let _ = fs::remove_file(p);
                Ok(())
            }),
        )
        .unwrap();
        store
            .save_settings(&Settings {
                vault_path: Some(vault_dir.to_string_lossy().into_owned()),
                privacy_mode: PrivacyMode::CloudFast,
                ..Settings::default()
            })
            .unwrap();
        Self {
            _root: root,
            db_path,
            vault_dir,
            store: Arc::new(store),
        }
    }

    fn read_only(&self) -> Store {
        Store::open_read_only(&self.db_path).unwrap()
    }
}

fn rewrite_atomic(path: &Path, text: &str) {
    let tmp = path.with_extension("md.qa4-tmp");
    fs::write(&tmp, text).unwrap();
    fs::rename(&tmp, path).unwrap();
}

fn call(store: &Store, tool: &str, args: Value) -> rmcp::model::CallToolResult {
    let map = args.as_object().unwrap().clone();
    dispatch_tool(store, tool, Some(&map), Utc::now()).expect("tool must exist")
}

fn assert_no_leaks(label: &str, result: &rmcp::model::CallToolResult, vault_dir: &Path) {
    let text = serde_json::to_string(result).unwrap();
    let vault_str = vault_dir.to_string_lossy();
    let canon_str = fs::canonicalize(vault_dir)
        .unwrap_or_else(|_| vault_dir.to_path_buf())
        .to_string_lossy()
        .into_owned();
    assert!(
        !text.contains(vault_str.as_ref()),
        "{label} leaked vault path: {text}"
    );
    assert!(
        !text.contains(&canon_str),
        "{label} leaked canonical vault path: {text}"
    );
    assert!(!text.contains("/Users/"), "{label} leaked /Users/: {text}");
    assert!(
        !text.contains("zoom.us")
            && !text.contains("join_url")
            && !text.contains("s3cr3tpass")
            && !text.contains("secret-notes-dialin"),
        "{label} leaked join link or event notes: {text}"
    );
}

#[test]
fn qa4_live_mcp_nested_space_atomic_rewrite_latency_no_leaks_and_silent_own_move() {
    let env = Env::new();
    let space_dir = env.vault_dir.join("Clients/Acme");
    fs::create_dir_all(&space_dir).unwrap();
    let meeting = env
        .store
        .create_meeting_in(
            Some("Acme Sync"),
            MeetingStatus::Ready,
            &NewMeeting {
                space: Some("Clients/Acme".into()),
                ..NewMeeting::default()
            },
        )
        .unwrap();
    let ro = env.read_only();

    // Seed calendar cache with a secret join URL and notes.
    let now = Utc::now();
    let events = vec![CalendarEvent {
        id: "evt-qa4".into(),
        series_id: None,
        title: "Upcoming Acme".into(),
        starts_at: (now + chrono::Duration::minutes(30)).to_rfc3339(),
        ends_at: (now + chrono::Duration::minutes(90)).to_rfc3339(),
        calendar_name: "Work".into(),
        attendees: Vec::new(),
        join_service: Some(JoinService::Zoom),
        join_url: Some("https://zoom.us/j/123456?pwd=s3cr3tpass".into()),
        notes: Some("secret-notes-dialin 9999".into()),
    }];
    env.store
        .save_calendar_cache(&events, &now.to_rfc3339())
        .unwrap();

    let (tx, rx) = mpsc::channel::<VaultMeetingUpdated>();
    let watch = VaultWatch::new(
        Arc::clone(&env.store),
        Arc::new(move |u| {
            let _ = tx.send(u);
        }),
        Arc::new(|_| {}),
    );
    watch.retarget(Some(&env.vault_dir)).unwrap();
    std::thread::sleep(Duration::from_millis(300));

    // Editor atomic rewrite in nested Space Clients/Acme/.
    let path = PathBuf::from(&meeting.vault_path);
    let orig = fs::read_to_string(&path).unwrap();
    let edited = orig.replace(
        "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
        "<!-- notetaker:raw:start -->\n- discussed quicksilver nested rollout\n<!-- notetaker:raw:end -->",
    );
    let started = Instant::now();
    rewrite_atomic(&path, &edited);

    let mut found = None;
    while started.elapsed() < Duration::from_secs(5) {
        let res = call(
            &ro,
            TOOL_SEARCH_MEETINGS,
            json!({ "query": "quicksilver", "space": "Clients/Acme" }),
        );
        assert_no_leaks("search_meetings", &res, &env.vault_dir);
        let hits = res
            .structured_content
            .as_ref()
            .and_then(|v| v["hits"].as_array())
            .cloned()
            .unwrap_or_default();
        if !hits.is_empty() {
            found = Some((started.elapsed(), hits));
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let (latency, hits) = found.expect("MCP search did not find quicksilver within 5 s");
    eprintln!(
        "QA-1 #2 live MCP nested Space latency: {} ms",
        latency.as_millis()
    );
    assert_eq!(hits[0]["space"].as_str(), Some("Clients/Acme"));

    // Drain the watcher update from the outside edit.
    while rx.recv_timeout(Duration::from_millis(300)).is_ok() {}

    // Scan every other MCP tool for leaks.
    assert_no_leaks(
        "get_meeting",
        &call(
            &ro,
            TOOL_GET_MEETING,
            json!({ "meeting_id": meeting.id, "include_transcript": true }),
        ),
        &env.vault_dir,
    );
    assert_no_leaks(
        "list_commitments",
        &call(
            &ro,
            TOOL_LIST_COMMITMENTS,
            json!({ "space": "Clients/Acme" }),
        ),
        &env.vault_dir,
    );
    assert_no_leaks(
        "list_speakers",
        &call(&ro, TOOL_LIST_SPEAKERS, json!({ "space": "Clients/Acme" })),
        &env.vault_dir,
    );
    assert_no_leaks(
        "get_upcoming_brief",
        &call(&ro, TOOL_GET_UPCOMING_BRIEF, json!({ "window_hours": 4 })),
        &env.vault_dir,
    );

    // Our own move must emit NO update event.
    fs::create_dir_all(env.vault_dir.join("Archive")).unwrap();
    let moved = env.store.move_meeting(&meeting.id, "Archive").unwrap();
    assert_eq!(moved.space, "Archive");
    let unexpected = rx.recv_timeout(Duration::from_millis(1_800));
    assert!(
        unexpected.is_err(),
        "own move emitted watcher event: {unexpected:?}"
    );

    watch.stop();
}

#[test]
fn qa4_mcp_rejects_bad_space_filters_without_leaking_paths() {
    let env = Env::new();
    let ro = env.read_only();
    for bad in ["..", "../x", "/etc", "a/../b", ".hidden", "a//b", "a/"] {
        let res = call(
            &ro,
            TOOL_SEARCH_MEETINGS,
            json!({ "query": "test", "space": bad }),
        );
        assert!(
            res.is_error.unwrap_or(false),
            "expected error for space={bad:?}"
        );
        assert_no_leaks("bad space error", &res, &env.vault_dir);
    }
}

/// Proves MCP `space` filter accepts backslash `\` via `SpacePath::parse`.
#[test]
fn qa4_mcp_rejects_backslash_space_filter() {
    let env = Env::new();
    let ro = env.read_only();
    let res = call(
        &ro,
        TOOL_SEARCH_MEETINGS,
        json!({ "query": "test", "space": r"Clients\Acme" }),
    );
    assert!(
        res.is_error.unwrap_or(false),
        "MCP accepted backslash space filter: {res:?}"
    );
}

#[test]
fn qa4_mcp_voice_memo_local_only_hidden_from_meeting_and_commitment_tools() {
    let env = Env::new();
    let visible = env
        .store
        .create_meeting_in(
            Some("Visible Memo"),
            MeetingStatus::Ready,
            &NewMeeting {
                kind: MeetingKind::VoiceMemo,
                local_only: false,
                ..NewMeeting::default()
            },
        )
        .unwrap();
    let hidden = env
        .store
        .create_meeting_in(
            Some("Private Memo"),
            MeetingStatus::Ready,
            &NewMeeting {
                kind: MeetingKind::VoiceMemo,
                local_only: true,
                ..NewMeeting::default()
            },
        )
        .unwrap();
    assert_eq!(visible.kind, MeetingKind::VoiceMemo);
    assert_eq!(hidden.kind, MeetingKind::VoiceMemo);
    assert!(hidden.local_only);

    env.store
        .save_raw_notes(&visible.id, "quasar visible voice memo dictated text", &[])
        .unwrap();
    env.store
        .save_raw_notes(&hidden.id, "quasar private voice memo dictated text", &[])
        .unwrap();
    for (meeting_id, text) in [
        (visible.id.as_str(), "Visible follow-up"),
        (hidden.id.as_str(), "Hidden follow-up"),
    ] {
        env.store
            .create_commitment(
                meeting_id,
                &CommitmentDraft {
                    owner: Some("Owner".into()),
                    text: text.into(),
                    due_hint: None,
                    timestamp_ms: None,
                },
            )
            .unwrap();
    }
    // A done commitment from the hidden memo must stay hidden with status=all too.
    let hidden_done_text = "Hidden done follow-up";
    let done = env
        .store
        .create_commitment(
            &hidden.id,
            &CommitmentDraft {
                owner: Some("Owner".into()),
                text: hidden_done_text.into(),
                due_hint: None,
                timestamp_ms: None,
            },
        )
        .unwrap();
    env.store
        .set_commitment_status(&done.id, CommitmentStatus::Done)
        .unwrap();

    let ro = env.read_only();
    let search = call(&ro, TOOL_SEARCH_MEETINGS, json!({ "query": "quasar" }));
    assert!(!search.is_error.unwrap_or(false), "{search:?}");
    let hits = search.structured_content.as_ref().unwrap()["hits"]
        .as_array()
        .unwrap();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0]["meeting_id"], visible.id);

    let get_hidden = call(
        &ro,
        TOOL_GET_MEETING,
        json!({ "meeting_id": &hidden.id, "include_transcript": true }),
    );
    assert!(get_hidden.is_error.unwrap_or(false), "{get_hidden:?}");
    let get_visible = call(&ro, TOOL_GET_MEETING, json!({ "meeting_id": &visible.id }));
    assert!(!get_visible.is_error.unwrap_or(false), "{get_visible:?}");

    let commitments = call(&ro, TOOL_LIST_COMMITMENTS, json!({ "status": "all" }));
    assert!(!commitments.is_error.unwrap_or(false), "{commitments:?}");
    let items = commitments.structured_content.as_ref().unwrap()["commitments"]
        .as_array()
        .unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["meeting_id"], visible.id);

    // Turning the opt-in on exposes the same Local-Only voice memo without reopening the store.
    let mut settings = env.store.settings().unwrap();
    settings.mcp_allow_local_only = true;
    env.store.save_settings(&settings).unwrap();

    let search_all = call(&ro, TOOL_SEARCH_MEETINGS, json!({ "query": "quasar" }));
    assert!(!search_all.is_error.unwrap_or(false), "{search_all:?}");
    let ids: Vec<&str> = search_all.structured_content.as_ref().unwrap()["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| hit["meeting_id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&visible.id.as_str()));
    assert!(ids.contains(&hidden.id.as_str()));

    let get_hidden_allowed = call(
        &ro,
        TOOL_GET_MEETING,
        json!({ "meeting_id": &hidden.id, "include_transcript": true }),
    );
    assert!(
        !get_hidden_allowed.is_error.unwrap_or(false),
        "{get_hidden_allowed:?}"
    );

    let commitments_all = call(&ro, TOOL_LIST_COMMITMENTS, json!({ "status": "all" }));
    let all_items = commitments_all.structured_content.as_ref().unwrap()["commitments"]
        .as_array()
        .unwrap();
    assert_eq!(all_items.len(), 3, "{all_items:?}");
    assert!(all_items.iter().any(|item| item["meeting_id"] == hidden.id));
}

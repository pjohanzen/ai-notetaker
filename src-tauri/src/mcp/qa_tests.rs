//! QA-1 adversarial tests for Attack 1 (External edit to MCP, live) and Attack 2 (Local-Only).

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
        AppError, AppResult, BoxFuture, EmbeddingProvider, EmbeddingRequest, MeetingStatus,
        PrivacyMode, Settings, VaultChange, VaultMeetingUpdated,
    },
    memory::{self, EmbeddingConfig},
    storage::Store,
    watcher::{OnVaultUpdate, VaultWatch},
};

use super::tools::{TOOL_GET_MEETING, TOOL_SEARCH_MEETINGS, dispatch_tool};

struct QaEnv {
    _root: TempDir,
    db_path: PathBuf,
    audio_dir: PathBuf,
    vault_dir: PathBuf,
    store: Arc<Store>,
}

impl QaEnv {
    fn new(privacy_mode: PrivacyMode) -> Self {
        let root = TempDir::new().unwrap();
        let db_path = root.path().join("data").join("notetaker.sqlite3");
        let audio_dir = root.path().join("audio");
        let vault_dir = root.path().join("vault");
        fs::create_dir_all(&audio_dir).unwrap();
        fs::create_dir_all(&vault_dir).unwrap();

        let store = Store::open_with_trasher(
            &db_path,
            &audio_dir,
            Box::new(|path: &Path| {
                fs::remove_file(path).map_err(|e| AppError::Storage(e.to_string()))
            }),
        )
        .unwrap();
        store
            .save_settings(&Settings {
                vault_path: Some(vault_dir.to_string_lossy().into_owned()),
                privacy_mode,
                ..Settings::default()
            })
            .unwrap();

        Self {
            _root: root,
            db_path,
            audio_dir,
            vault_dir,
            store: Arc::new(store),
        }
    }

    fn open_read_only(&self) -> Store {
        Store::open_read_only(&self.db_path).unwrap()
    }
}

fn rewrite_like_editor(path: &Path, content: &str) {
    let tmp = path.with_extension("md.qa-editor-tmp");
    fs::write(&tmp, content).unwrap();
    fs::rename(&tmp, path).unwrap();
}

fn mcp_search(store: &Store, query: &str) -> Value {
    let args = json!({ "query": query }).as_object().unwrap().clone();
    let result = dispatch_tool(store, TOOL_SEARCH_MEETINGS, Some(&args), Utc::now())
        .expect("search_meetings tool must exist");
    assert!(
        !result.is_error.unwrap_or(false),
        "search_meetings error: {result:?}"
    );
    result
        .structured_content
        .expect("structured_content expected")
}

fn mcp_get_meeting(store: &Store, meeting_id: &str) -> rmcp::model::CallToolResult {
    let args = json!({ "meeting_id": meeting_id })
        .as_object()
        .unwrap()
        .clone();
    dispatch_tool(store, TOOL_GET_MEETING, Some(&args), Utc::now())
        .expect("get_meeting tool must exist")
}

#[test]
fn qa_attack1_external_edit_reaches_read_only_mcp_live() {
    let env = QaEnv::new(PrivacyMode::CloudFast);
    let meeting = env
        .store
        .create_meeting(Some("Architecture Sync"), MeetingStatus::Ready)
        .unwrap();
    let path = PathBuf::from(&meeting.vault_path);

    let (tx, rx) = mpsc::channel::<VaultMeetingUpdated>();
    let on_update: OnVaultUpdate = Arc::new(move |u| {
        let _ = tx.send(u);
    });
    let watch = VaultWatch::new(Arc::clone(&env.store), on_update, Arc::new(|_| {}));
    watch.retarget(Some(&env.vault_dir)).unwrap();
    // Let initial reconcile and FSEvents stream settle.
    std::thread::sleep(Duration::from_millis(300));

    let ro_store = env.open_read_only();
    assert_eq!(
        mcp_search(&ro_store, "albatross")["hits"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    // Editor-style atomic rewrite.
    let orig = fs::read_to_string(&path).unwrap();
    let edited = orig.replace(
        "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
        "<!-- notetaker:raw:start -->\n- shipped albatross protocol\n<!-- notetaker:raw:end -->",
    );
    let started = Instant::now();
    rewrite_like_editor(&path, &edited);

    let update = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("expected VaultMeetingUpdated within 5s");
    let watcher_ms = started.elapsed().as_millis();
    assert_eq!(update.meeting_id, meeting.id);
    assert_eq!(update.change, VaultChange::Modified);
    assert!(update.raw_changed);

    // Immediately query the read-only MCP Store (same code path as --mcp-stdio).
    let search_out = mcp_search(&ro_store, "albatross");
    let mcp_ms = started.elapsed().as_millis();
    eprintln!("QA-1 Attack 1 latency: watcher={watcher_ms} ms, read-only MCP search={mcp_ms} ms");
    let hits = search_out["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 1, "MCP search should find new word: {hits:?}");
    assert_eq!(hits[0]["meeting_id"], meeting.id);

    let got = mcp_get_meeting(&ro_store, &meeting.id);
    assert!(!got.is_error.unwrap_or(false));
    let raw_notes = got.structured_content.unwrap()["raw_notes"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(raw_notes.contains("albatross"));

    watch.stop();
}

#[test]
fn qa_attack1_own_store_writes_and_metadata_writes_cause_no_watcher_update() {
    let env = QaEnv::new(PrivacyMode::CloudFast);
    let meeting = env
        .store
        .create_meeting(Some("Own Writes"), MeetingStatus::Recording)
        .unwrap();
    let audio = env.audio_dir.join(format!("{}.m4a", meeting.id));
    fs::write(&audio, b"fake m4a audio bytes").unwrap();

    let (tx, rx) = mpsc::channel::<VaultMeetingUpdated>();
    let on_update: OnVaultUpdate = Arc::new(move |u| {
        let _ = tx.send(u);
    });
    let watch = VaultWatch::new(Arc::clone(&env.store), on_update, Arc::new(|_| {}));
    watch.retarget(Some(&env.vault_dir)).unwrap();
    std::thread::sleep(Duration::from_millis(300));

    // 1. Notes saves (recognised by self-write registry).
    env.store
        .save_raw_notes(&meeting.id, "- raw from app", &[])
        .unwrap();
    env.store
        .save_enhanced_notes(&meeting.id, "- enhanced from app")
        .unwrap();

    // 2. Metadata writes (not in registry; compared against index and found equal).
    env.store
        .set_status(&meeting.id, MeetingStatus::Processing)
        .unwrap();
    env.store
        .finish_meeting(&meeting.id, 420, Some(&audio))
        .unwrap();
    env.store.purge_audio(&meeting.id).unwrap();

    // Wait past debounce + slack; none of our own writes should trigger a callback.
    let unexpected = rx.recv_timeout(Duration::from_secs(2));
    assert!(
        unexpected.is_err(),
        "own Store writes must cause no watcher update, got: {unexpected:?}"
    );

    watch.stop();
}

#[test]
fn qa_attack1_outside_edit_survives_metadata_writes_and_reaches_mcp() {
    let env = QaEnv::new(PrivacyMode::CloudFast);
    let ro_store = env.open_read_only();

    // Test all three metadata writes: set_status, finish_meeting, purge_audio.
    for (idx, kind) in ["set_status", "finish_meeting", "purge_audio"]
        .iter()
        .enumerate()
    {
        let meeting = env
            .store
            .create_meeting(Some(&format!("Meta Case {idx}")), MeetingStatus::Recording)
            .unwrap();
        let path = PathBuf::from(&meeting.vault_path);
        let audio = env.audio_dir.join(format!("{}.m4a", meeting.id));
        fs::write(&audio, b"fake audio").unwrap();

        if *kind == "purge_audio" {
            env.store
                .finish_meeting(&meeting.id, 120, Some(&audio))
                .unwrap();
        }

        let unique_note = format!("cormorant{idx}");
        let unique_title = format!("EditedTitle{idx}");

        // Outside edit of both title and raw notes BEFORE the watcher looks.
        let orig = fs::read_to_string(&path).unwrap();
        let edited = orig
            .replace(
                &format!("title: Meta Case {idx}"),
                &format!("title: {unique_title}"),
            )
            .replace(
                "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
                &format!(
                    "<!-- notetaker:raw:start -->\n- {unique_note}\n<!-- notetaker:raw:end -->"
                ),
            );
        rewrite_like_editor(&path, &edited);

        // Metadata write happens before watcher syncs.
        match *kind {
            "set_status" => {
                env.store
                    .set_status(&meeting.id, MeetingStatus::Processing)
                    .unwrap();
            }
            "finish_meeting" => {
                env.store
                    .finish_meeting(&meeting.id, 300, Some(&audio))
                    .unwrap();
            }
            "purge_audio" => {
                env.store.purge_audio(&meeting.id).unwrap();
            }
            _ => unreachable!(),
        }

        // The outside edit must have survived in the file.
        let on_disk = fs::read_to_string(&path).unwrap();
        assert!(
            on_disk.contains(&unique_note),
            "{kind}: note lost from file"
        );
        assert!(
            on_disk.contains(&unique_title),
            "{kind}: title lost from file"
        );

        // Now the watcher looks (sync_vault_file); the edit must reach the index and MCP.
        let update = env
            .store
            .sync_vault_file(&path)
            .unwrap()
            .unwrap_or_else(|| panic!("{kind}: watcher missed outside edit after metadata write"));
        assert!(update.raw_changed, "{kind}: raw_changed");
        assert!(update.title_changed, "{kind}: title_changed");
        assert_eq!(update.meeting.title, unique_title);

        let hits = mcp_search(&ro_store, &unique_note);
        assert_eq!(
            hits["hits"].as_array().unwrap().len(),
            1,
            "{kind}: MCP search missed note"
        );
        let title_hits = mcp_search(&ro_store, &unique_title);
        assert_eq!(
            title_hits["hits"].as_array().unwrap().len(),
            1,
            "{kind}: MCP search missed title"
        );
    }
}

// ------------------------------------------------------------------ Attack 2

struct CountingEmbedder(Arc<std::sync::atomic::AtomicUsize>);

impl EmbeddingProvider for CountingEmbedder {
    fn embed<'a>(&'a self, request: EmbeddingRequest) -> BoxFuture<'a, AppResult<Vec<Vec<f32>>>> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let n = request.inputs.len();
        Box::pin(async move { Ok(vec![vec![1.0, 0.0]; n]) })
    }
}

#[tokio::test]
async fn qa_attack2_local_only_outside_edit_updates_fts_stays_hidden_from_mcp_and_never_embeds_to_cloud()
 {
    let env = QaEnv::new(PrivacyMode::LocalOnly);
    let meeting = env
        .store
        .create_meeting(Some("Confidential Board"), MeetingStatus::Ready)
        .unwrap();
    assert!(meeting.local_only, "created in LocalOnly mode");
    let path = PathBuf::from(&meeting.vault_path);

    let (tx, rx) = mpsc::channel::<VaultMeetingUpdated>();
    let on_update: OnVaultUpdate = Arc::new(move |u| {
        let _ = tx.send(u);
    });
    let watch = VaultWatch::new(Arc::clone(&env.store), on_update, Arc::new(|_| {}));
    watch.retarget(Some(&env.vault_dir)).unwrap();
    std::thread::sleep(Duration::from_millis(300));

    let ro_store = env.open_read_only();

    // Outside edit to the Local-Only meeting file.
    let orig = fs::read_to_string(&path).unwrap();
    let edited = orig.replace(
        "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
        "<!-- notetaker:raw:start -->\n- topsecret narwhal acquisition\n<!-- notetaker:raw:end -->",
    );
    rewrite_like_editor(&path, &edited);

    let update = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("watcher should take in Local-Only outside edit");
    assert!(update.meeting.local_only);
    assert!(update.raw_changed);

    // 1. In-app notes_fts IS updated.
    let app_hits = env.store.search("narwhal", 10).unwrap();
    assert_eq!(app_hits.len(), 1);
    assert_eq!(app_hits[0].meeting_id, meeting.id);

    // 2. MCP tools hide it while mcp_allow_local_only is off (default).
    let mcp_hits = mcp_search(&ro_store, "narwhal");
    assert_eq!(
        mcp_hits["hits"].as_array().unwrap().len(),
        0,
        "Local-Only meeting must stay hidden from MCP search"
    );
    let mcp_get = mcp_get_meeting(&ro_store, &meeting.id);
    assert!(
        mcp_get.is_error.unwrap_or(false),
        "Local-Only meeting must stay hidden from MCP get_meeting"
    );

    // 3. Rebuilding chunks (what notes_edited_outside does) creates chunks locally,
    //    and even if embed_pending is later invoked with a non-local (cloud) provider,
    //    zero requests are sent for the Local-Only meeting.
    memory::index_meeting(&env.store, &meeting.id).unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let cloud_config = EmbeddingConfig {
        provider: Box::new(CountingEmbedder(Arc::clone(&calls))),
        api_key: None,
        base_url: Some("https://api.openai.com/v1".into()),
        model: "text-embedding-3-small".into(),
        local: false,
    };
    let embedded = memory::embed_pending(&env.store, &cloud_config)
        .await
        .unwrap();
    assert_eq!(
        embedded, 0,
        "Local-Only chunks must never be embedded off-Mac"
    );
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "no outbound embedding request may be made for Local-Only chunks"
    );

    // Enabling mcp_allow_local_only makes the updated notes_fts visible to MCP immediately.
    let mut settings = env.store.settings().unwrap();
    settings.mcp_allow_local_only = true;
    env.store.save_settings(&settings).unwrap();
    let mcp_hits_allowed = mcp_search(&ro_store, "narwhal");
    assert_eq!(mcp_hits_allowed["hits"].as_array().unwrap().len(), 1);

    watch.stop();
}

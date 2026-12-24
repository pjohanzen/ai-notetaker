//! Phase 4 QA-1 adversarial tests for vault disappearing, replacement, missing at start, and stop bounds.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use tempfile::TempDir;

use crate::{
    contracts::{MeetingStatus, Settings, VaultChange, VaultMeetingUpdated, VaultState},
    storage::Store,
};

use super::{OnVaultSignal, OnVaultUpdate, VaultSignal, VaultWatch};

fn setup_store(root: &Path, vault: &Path) -> Arc<Store> {
    let audio = root.join("audio");
    fs::create_dir_all(&audio).unwrap();
    let store = Store::open(&root.join("data/db.sqlite3"), &audio).unwrap();
    store
        .save_settings(&Settings {
            vault_path: Some(vault.to_string_lossy().into_owned()),
            ..Settings::default()
        })
        .unwrap();
    Arc::new(store)
}

fn watch_with_interval(
    store: Arc<Store>,
    check_every: Duration,
) -> (
    VaultWatch,
    mpsc::Receiver<VaultMeetingUpdated>,
    mpsc::Receiver<VaultSignal>,
) {
    let (utx, urx) = mpsc::channel();
    let (stx, srx) = mpsc::channel();
    let on_update: OnVaultUpdate = Arc::new(move |u| {
        let _ = utx.send(u);
    });
    let on_signal: OnVaultSignal = Arc::new(move |s| {
        let _ = stx.send(s);
    });
    let mut watch = VaultWatch::new(store, on_update, on_signal);
    watch.check_every = check_every;
    (watch, urx, srx)
}

fn status_signals(srx: &mpsc::Receiver<VaultSignal>, wait: Duration) -> Vec<VaultState> {
    let mut out = Vec::new();
    let deadline = Instant::now() + wait;
    while Instant::now() < deadline {
        match srx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(VaultSignal::Status(st)) => out.push(st.state),
            Ok(VaultSignal::FoldersChanged) => {}
            Err(_) => break,
        }
    }
    out
}

#[test]
fn qa4_vault_renamed_away_edited_and_returned_emits_once_and_reindexes() {
    let root = TempDir::new().unwrap();
    let vault = root.path().join("vault");
    let away = root.path().join("vault-away");
    fs::create_dir_all(&vault).unwrap();
    let store = setup_store(root.path(), &vault);
    let meeting = store
        .create_meeting(Some("Away Test"), MeetingStatus::Ready)
        .unwrap();

    let (watch, urx, srx) = watch_with_interval(Arc::clone(&store), Duration::from_millis(120));
    watch.retarget(Some(&vault)).unwrap();
    std::thread::sleep(Duration::from_millis(250));

    fs::rename(&vault, &away).unwrap();
    let mut seen_missing = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(VaultSignal::Status(s)) = srx.recv_timeout(Duration::from_millis(100))
            && s.state == VaultState::Missing
        {
            seen_missing = true;
            break;
        }
    }
    assert!(
        seen_missing,
        "expected Missing signal when vault renamed away"
    );
    assert_eq!(watch.status().state, VaultState::Missing);

    // Wait several check intervals: no duplicate Missing and no Missing meeting event.
    let extra = status_signals(&srx, Duration::from_millis(500));
    assert!(
        extra.is_empty(),
        "unexpected duplicate signals while missing: {extra:?}"
    );
    assert!(
        urx.try_recv().is_err(),
        "no meeting update may be emitted while vault is missing"
    );

    // Edit while absent.
    let name = Path::new(&meeting.vault_path)
        .file_name()
        .unwrap()
        .to_owned();
    let moved_file = away.join(&name);
    let edited = fs::read_to_string(&moved_file).unwrap().replace(
        "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
        "<!-- notetaker:raw:start -->\n- edited while offline\n<!-- notetaker:raw:end -->",
    );
    fs::write(&moved_file, edited).unwrap();

    // Return the vault.
    fs::rename(&away, &vault).unwrap();
    let mut seen_watching = false;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(VaultSignal::Status(s)) = srx.recv_timeout(Duration::from_millis(100))
            && s.state == VaultState::Watching
        {
            seen_watching = true;
            break;
        }
    }
    assert!(seen_watching, "expected Watching signal on vault return");
    assert_eq!(watch.status().state, VaultState::Watching);
    assert_eq!(store.search("offline", 5).unwrap().len(), 1);

    let update = urx
        .recv_timeout(Duration::from_secs(2))
        .expect("expected Modified update for offline edit");
    assert_eq!(update.change, VaultChange::Modified);

    let extra_after = status_signals(&srx, Duration::from_millis(400));
    assert!(
        extra_after.is_empty(),
        "unexpected duplicate signals after return: {extra_after:?}"
    );

    let stop_start = Instant::now();
    watch.stop();
    assert!(stop_start.elapsed() < Duration::from_secs(2));
}

#[test]
fn qa4_vault_replaced_by_different_folder_same_name_detects_new_inode() {
    let root = TempDir::new().unwrap();
    let vault = root.path().join("vault");
    let old = root.path().join("vault-old");
    fs::create_dir_all(&vault).unwrap();
    let store = setup_store(root.path(), &vault);
    let meeting = store
        .create_meeting(Some("Replaced"), MeetingStatus::Ready)
        .unwrap();
    let orig_name = PathBuf::from(&meeting.vault_path)
        .file_name()
        .unwrap()
        .to_owned();
    let content = fs::read_to_string(&meeting.vault_path).unwrap().replace(
        "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
        "<!-- notetaker:raw:start -->\n- from replacement folder\n<!-- notetaker:raw:end -->",
    );

    let (watch, _urx, srx) = watch_with_interval(Arc::clone(&store), Duration::from_millis(120));
    watch.retarget(Some(&vault)).unwrap();
    std::thread::sleep(Duration::from_millis(250));

    // Swap vault atomically with a new folder having the same path but a new inode.
    fs::rename(&vault, &old).unwrap();
    fs::create_dir_all(&vault).unwrap();
    fs::write(vault.join(&orig_name), content).unwrap();

    let seq = status_signals(&srx, Duration::from_millis(1_500));
    assert!(
        seq.contains(&VaultState::Missing) && seq.contains(&VaultState::Watching),
        "expected Missing then Watching when vault inode changes, got {seq:?}"
    );
    assert_eq!(store.search("replacement", 5).unwrap().len(), 1);
    watch.stop();
}

#[test]
fn qa4_vault_missing_at_start_and_stop_bounded() {
    let root = TempDir::new().unwrap();
    let vault = root.path().join("does-not-exist-yet");
    fs::create_dir_all(&vault).unwrap();
    let store = setup_store(root.path(), &vault);
    fs::remove_dir(&vault).unwrap();

    let (watch, _urx, srx) = watch_with_interval(store, Duration::from_millis(150));
    watch.retarget(Some(&vault)).unwrap();
    assert_eq!(watch.status().state, VaultState::Missing);
    let first = srx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(
        first,
        VaultSignal::Status(crate::contracts::VaultStatus {
            state: VaultState::Missing
        })
    );

    // Stopping while missing must be prompt.
    let stop_start = Instant::now();
    watch.stop();
    assert!(
        stop_start.elapsed() < Duration::from_secs(2),
        "stop while missing took {:?}",
        stop_start.elapsed()
    );
}

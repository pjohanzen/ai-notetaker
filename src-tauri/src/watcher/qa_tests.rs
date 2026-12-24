//! QA-1 adversarial tests for Attack 3 (Watcher abuse).

use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::{
        Arc, Barrier,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use tempfile::TempDir;

use crate::{
    contracts::{
        AppError, MeetingStatus, Settings, VAULT_DEBOUNCE_MAX_MS, VaultChange, VaultMeetingUpdated,
    },
    storage::Store,
};

use super::{OnVaultUpdate, VaultWatch, VaultWatcher, debounce::Debouncer};

fn make_store(root: &Path, vault_dir: &Path) -> Arc<Store> {
    let db_path = root.join("data").join("notetaker.sqlite3");
    let audio_dir = root.join("audio");
    fs::create_dir_all(&audio_dir).unwrap();
    fs::create_dir_all(vault_dir).unwrap();
    let store = Store::open_with_trasher(
        &db_path,
        &audio_dir,
        Box::new(|path: &Path| fs::remove_file(path).map_err(|e| AppError::Storage(e.to_string()))),
    )
    .unwrap();
    store
        .save_settings(&Settings {
            vault_path: Some(vault_dir.to_string_lossy().into_owned()),
            ..Settings::default()
        })
        .unwrap();
    Arc::new(store)
}

fn rewrite_like_editor(path: &Path, content: &str) {
    let tmp = path.with_extension("md.qa-abuse-tmp");
    fs::write(&tmp, content).unwrap();
    fs::rename(&tmp, path).unwrap();
}

#[test]
fn qa_attack3_burst_50_writes_in_1s_coalesces_within_max_debounce() {
    // 1. Deterministic debouncer check: 50 events over 1000ms -> 1 flush at 1600ms (<= 2000ms).
    let quiet = Duration::from_millis(crate::contracts::VAULT_DEBOUNCE_MS);
    let max_wait = Duration::from_millis(VAULT_DEBOUNCE_MAX_MS);
    let mut debouncer = Debouncer::new(quiet, max_wait);
    let t0 = Instant::now();
    let p = PathBuf::from("/vault/burst.md");
    for i in 0..50u64 {
        debouncer.push(p.clone(), t0 + Duration::from_millis(i * 20));
    }
    let last_event = t0 + Duration::from_millis(49 * 20); // 980ms
    let expected_due = last_event + quiet; // 1580ms <= 2000ms
    assert!(expected_due <= t0 + max_wait);
    assert_eq!(debouncer.next_deadline(), Some(expected_due));
    assert!(
        debouncer
            .take_due(expected_due - Duration::from_millis(1))
            .is_empty()
    );
    assert_eq!(debouncer.take_due(expected_due), vec![p]);
    assert_eq!(debouncer.next_deadline(), None);

    // 2. Live FSEvents burst: 50 writes in 1s -> 1 update (at most 2 if FSEvents splits)
    //    and final text reaches the index within VAULT_DEBOUNCE_MAX_MS + FSEvents slack.
    let root = TempDir::new().unwrap();
    let vault_dir = root.path().join("vault");
    let store = make_store(root.path(), &vault_dir);
    let meeting = store
        .create_meeting(Some("Abuse Burst"), MeetingStatus::Ready)
        .unwrap();
    let path = PathBuf::from(&meeting.vault_path);
    let orig = fs::read_to_string(&path).unwrap();

    let (tx, rx) = mpsc::channel::<VaultMeetingUpdated>();
    let on_update: OnVaultUpdate = Arc::new(move |u| {
        let _ = tx.send(u);
    });
    let watcher = VaultWatcher::start(&vault_dir, Arc::clone(&store), on_update).unwrap();
    thread::sleep(Duration::from_millis(300));

    let burst_start = Instant::now();
    for i in 0..50u32 {
        let marker = if i == 49 {
            "- final kingfisher".to_string()
        } else {
            format!("- draft {i}")
        };
        let content = orig.replace(
            "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
            &format!("<!-- notetaker:raw:start -->\n{marker}\n<!-- notetaker:raw:end -->"),
        );
        rewrite_like_editor(&path, &content);
        thread::sleep(Duration::from_millis(20));
    }

    let first = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("expected update after 50-write burst");
    let first_elapsed_ms = burst_start.elapsed().as_millis();
    eprintln!("QA-1 Attack 3 burst: first update at {first_elapsed_ms} ms from burst start");
    let mut updates = vec![first];
    while let Ok(u) = rx.recv_timeout(Duration::from_millis(1_200)) {
        updates.push(u);
    }
    assert!(
        (1..=2).contains(&updates.len()),
        "expected coalesced updates, got {}",
        updates.len()
    );
    assert_eq!(store.search("kingfisher", 10).unwrap().len(), 1);
    assert!(store.search("draft", 10).unwrap().is_empty());
    drop(watcher);
}

#[test]
fn qa_attack3_corrupt_empty_binary_and_20mb_files_never_crash_or_alter_index() {
    let root = TempDir::new().unwrap();
    let vault_dir = root.path().join("vault");
    let store = make_store(root.path(), &vault_dir);
    let meeting = store
        .create_meeting(Some("Guarded Meeting"), MeetingStatus::Ready)
        .unwrap();
    store
        .save_raw_notes(&meeting.id, "- precious kestrel raw", &[])
        .unwrap();
    store
        .save_enhanced_notes(&meeting.id, "- precious merlin enhanced")
        .unwrap();
    let path = PathBuf::from(&meeting.vault_path);

    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "corrupt YAML",
            b"---\nid: [unclosed\ntitle: : :\n---\n<!-- notetaker:raw:start -->\nbad\n<!-- notetaker:raw:end -->\n".to_vec(),
        ),
        (
            "unclosed frontmatter",
            format!(
                "---\nid: {}\ntitle: Broken\n<!-- notetaker:raw:start -->\nbad\n<!-- notetaker:raw:end -->\n",
                meeting.id
            )
            .into_bytes(),
        ),
        (
            "stripped raw markers",
            format!("---\nid: {}\ntitle: Guarded Meeting\n---\nno markers here\n", meeting.id)
                .into_bytes(),
        ),
        (
            "stripped enhanced markers",
            format!(
                "---\nid: {}\ntitle: Guarded Meeting\n---\n<!-- notetaker:raw:start -->\nchanged\n<!-- notetaker:raw:end -->\n",
                meeting.id
            )
            .into_bytes(),
        ),
        ("0-byte file", Vec::new()),
        (
            "binary file",
            vec![0x00, 0xFF, 0xFE, 0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0xFF],
        ),
        (
            "20 MB file (no frontmatter)",
            vec![b'A'; 20 * 1024 * 1024],
        ),
    ];

    for (label, payload) in cases {
        let tmp = path.with_extension("md.qa-bad-tmp");
        fs::write(&tmp, &payload).unwrap();
        fs::rename(&tmp, &path).unwrap();

        let res = store.sync_vault_file(&path);
        assert!(
            matches!(res, Ok(None)),
            "case '{label}' should return Ok(None), got: {res:?}"
        );

        // Index must be completely untouched.
        assert_eq!(
            store.search("kestrel", 10).unwrap().len(),
            1,
            "case '{label}' lost raw FTS"
        );
        assert_eq!(
            store.search("merlin", 10).unwrap().len(),
            1,
            "case '{label}' lost enhanced FTS"
        );
        assert_eq!(store.list_meetings().unwrap().len(), 1);
    }
}

#[test]
fn qa_attack3_subfolder_move_external_symlink_and_duplicate_id() {
    let root = TempDir::new().unwrap();
    let vault_dir = root.path().join("vault");
    let store = make_store(root.path(), &vault_dir);
    let meeting = store
        .create_meeting(Some("Path Safety"), MeetingStatus::Ready)
        .unwrap();
    store
        .save_raw_notes(&meeting.id, "- original heron", &[])
        .unwrap();
    let orig_path = PathBuf::from(&meeting.vault_path);
    let orig_content = fs::read_to_string(&orig_path).unwrap();

    // 1. Two files with the same id: duplicate is ignored while original exists.
    let dup_path = vault_dir.join("duplicate-id.md");
    let dup_content = orig_content.replace("- original heron", "- rogue duplicate");
    fs::write(&dup_path, &dup_content).unwrap();
    assert_eq!(store.sync_vault_file(&dup_path).unwrap(), None);
    assert!(store.search("rogue", 10).unwrap().is_empty());
    assert_eq!(store.search("heron", 10).unwrap().len(), 1);
    fs::remove_file(&dup_path).unwrap();

    // 2. Symlink inside the vault pointing to a file outside the vault.
    let outside_file = root.path().join("outside-secret.md");
    let outside_content = orig_content.replace("- original heron", "- symlink escape");
    fs::write(&outside_file, &outside_content).unwrap();
    let link_in_vault = vault_dir.join("symlinked.md");
    symlink(&outside_file, &link_in_vault).unwrap();
    assert_eq!(store.sync_vault_file(&link_in_vault).unwrap(), None);
    assert!(store.search("escape", 10).unwrap().is_empty());
    fs::remove_file(&link_in_vault).unwrap();

    // 3. Move meeting file into a subfolder of the vault.
    let sub = vault_dir.join("archive");
    fs::create_dir_all(&sub).unwrap();
    let sub_path = sub.join("moved-into-sub.md");
    fs::rename(&orig_path, &sub_path).unwrap();
    // Phase 4: a subfolder is a Space, so the meeting follows its file there.
    let moved = store.sync_vault_file(&sub_path).unwrap().unwrap();
    assert_eq!(moved.change, VaultChange::Moved);
    assert_eq!(moved.meeting.space, "archive");
    assert_eq!(moved.meeting.vault_path, sub_path.to_string_lossy());
    assert_eq!(store.vault_file_missing(&orig_path).unwrap(), None);

    // 4. Even if the original path is replaced by a symlink to outside, it is ignored.
    symlink(&outside_file, &orig_path).unwrap();
    assert_eq!(store.sync_vault_file(&orig_path).unwrap(), None);
    assert!(store.search("escape", 10).unwrap().is_empty());
}

#[test]
fn qa_attack3_our_write_followed_immediately_by_outside_write_is_taken_in() {
    let root = TempDir::new().unwrap();
    let vault_dir = root.path().join("vault");
    let store = make_store(root.path(), &vault_dir);
    let meeting = store
        .create_meeting(Some("Immediate Outside"), MeetingStatus::Ready)
        .unwrap();
    let path = PathBuf::from(&meeting.vault_path);

    let (tx, rx) = mpsc::channel::<VaultMeetingUpdated>();
    let on_update: OnVaultUpdate = Arc::new(move |u| {
        let _ = tx.send(u);
    });
    let watcher = VaultWatcher::start(&vault_dir, Arc::clone(&store), on_update).unwrap();
    thread::sleep(Duration::from_millis(300));

    // Our write, immediately followed (no sleep) by an outside write.
    store
        .save_raw_notes(&meeting.id, "- written by app first", &[])
        .unwrap();
    let after_ours = fs::read_to_string(&path).unwrap();
    let outside = after_ours.replace("- written by app first", "- overwritten by vim osprey");
    rewrite_like_editor(&path, &outside);

    let update = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("outside write right after our write must be taken in");
    assert_eq!(update.meeting_id, meeting.id);
    assert_eq!(update.change, VaultChange::Modified);
    assert!(update.raw_changed);
    assert_eq!(store.search("osprey", 10).unwrap().len(), 1);

    drop(watcher);
}

#[test]
fn qa_attack3_retarget_while_batch_is_processing_emits_nothing_from_old_vault_after_return() {
    let root = TempDir::new().unwrap();
    let vault_a = root.path().join("vault_a");
    let vault_b = root.path().join("vault_b");
    fs::create_dir_all(&vault_b).unwrap();
    let store = make_store(root.path(), &vault_a);

    let m1 = store
        .create_meeting(Some("Vault A One"), MeetingStatus::Ready)
        .unwrap();
    let m2 = store
        .create_meeting(Some("Vault A Two"), MeetingStatus::Ready)
        .unwrap();
    let m1_id = m1.id.clone();
    let m2_id = m2.id.clone();

    let in_callback = Arc::new(Barrier::new(2));
    let in_callback_cb = Arc::clone(&in_callback);
    let retarget_done = Arc::new(AtomicBool::new(false));
    let retarget_done_cb = Arc::clone(&retarget_done);
    let leaked_after_retarget = Arc::new(AtomicUsize::new(0));
    let leaked_cb = Arc::clone(&leaked_after_retarget);
    let first_hit = Arc::new(AtomicBool::new(false));

    let on_update: OnVaultUpdate = Arc::new(move |u| {
        if u.meeting_id == m1_id || u.meeting_id == m2_id {
            if retarget_done_cb.load(Ordering::SeqCst) {
                leaked_cb.fetch_add(1, Ordering::SeqCst);
            }
            if !first_hit.swap(true, Ordering::SeqCst) {
                // Signal main thread that we are mid-batch, then linger briefly.
                in_callback_cb.wait();
                thread::sleep(Duration::from_millis(150));
            }
        }
    });

    let watch = VaultWatch::new(Arc::clone(&store), on_update, Arc::new(|_| {}));
    watch.retarget(Some(&vault_a)).unwrap();
    thread::sleep(Duration::from_millis(300));

    // Modify both files in vault_a so a multi-file batch fires.
    for p in [PathBuf::from(&m1.vault_path), PathBuf::from(&m2.vault_path)] {
        let orig = fs::read_to_string(&p).unwrap();
        let edited = orig.replace(
            "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
            "<!-- notetaker:raw:start -->\n- mid batch edit\n<!-- notetaker:raw:end -->",
        );
        rewrite_like_editor(&p, &edited);
    }

    // Wait until the callback for vault_a is actively running, then retarget to vault_b.
    in_callback.wait();
    watch.retarget(Some(&vault_b)).unwrap();
    retarget_done.store(true, Ordering::SeqCst);

    // Wait past debounce to be sure nothing from vault_a arrives after retarget returned.
    thread::sleep(Duration::from_millis(1_000));
    assert_eq!(
        leaked_after_retarget.load(Ordering::SeqCst),
        0,
        "no callback from old vault may fire after retarget returns"
    );

    watch.stop();
}

#[test]
fn qa_attack3_stop_stays_bounded_while_events_keep_arriving() {
    let root = TempDir::new().unwrap();
    let vault_dir = root.path().join("vault");
    let store = make_store(root.path(), &vault_dir);
    let meeting = store
        .create_meeting(Some("Hammered"), MeetingStatus::Ready)
        .unwrap();
    let path = PathBuf::from(&meeting.vault_path);
    let orig = fs::read_to_string(&path).unwrap();

    let stopped_flag = Arc::new(AtomicBool::new(false));
    let stopped_cb = Arc::clone(&stopped_flag);
    let after_stop_callbacks = Arc::new(AtomicUsize::new(0));
    let after_stop_cb = Arc::clone(&after_stop_callbacks);

    let on_update: OnVaultUpdate = Arc::new(move |_| {
        if stopped_cb.load(Ordering::SeqCst) {
            after_stop_cb.fetch_add(1, Ordering::SeqCst);
        }
    });

    let watch = VaultWatch::new(Arc::clone(&store), on_update, Arc::new(|_| {}));
    watch.retarget(Some(&vault_dir)).unwrap();
    thread::sleep(Duration::from_millis(200));

    let keep_hammering = Arc::new(AtomicBool::new(true));
    let hammer_flag = Arc::clone(&keep_hammering);
    let hammer_path = path.clone();
    let hammer = thread::spawn(move || {
        let mut i = 0u64;
        while hammer_flag.load(Ordering::Relaxed) {
            let content = orig.replace(
                "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
                &format!("<!-- notetaker:raw:start -->\n- hammer {i}\n<!-- notetaker:raw:end -->"),
            );
            let tmp = hammer_path.with_extension("md.hammer-tmp");
            let _ = fs::write(&tmp, content).and_then(|()| fs::rename(&tmp, &hammer_path));
            i += 1;
            thread::sleep(Duration::from_millis(10));
        }
    });

    thread::sleep(Duration::from_millis(250));
    let stop_started = Instant::now();
    watch.stop();
    let stop_elapsed = stop_started.elapsed();
    stopped_flag.store(true, Ordering::SeqCst);
    eprintln!(
        "QA-1 Attack 3 stop under load took {} ms",
        stop_elapsed.as_millis()
    );

    assert!(
        stop_elapsed < Duration::from_millis(2_500),
        "stop took too long: {stop_elapsed:?}"
    );

    // Let hammering continue briefly after stop to prove no late callback fires.
    thread::sleep(Duration::from_millis(300));
    keep_hammering.store(false, Ordering::Relaxed);
    let _ = hammer.join();

    assert_eq!(
        after_stop_callbacks.load(Ordering::SeqCst),
        0,
        "no callback may fire after stop returns"
    );
}

//! Phase 4 QA-1 adversarial tests for Audio Inbox (#10).

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::PathBuf,
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};

use tempfile::TempDir;
use tokio::sync::mpsc;

use crate::{
    contracts::{
        AppError, AppResult, AudioFrame, BoxFuture, InboxAfterImport, InboxImportState, InboxState,
        InboxStatus, Meeting, MeetingStatus, PrivacyMode, SegmentDraft, Settings, SttBatchRequest,
        SttEvent, SttHints, SttProvider, SttStreamRequest, Track,
    },
    importer::OpenedStt,
    storage::Store,
};

use super::{
    engine::{Engine, EngineSettings, Host, Import, Timing},
    files,
};

struct NoopStt;
impl SttProvider for NoopStt {
    fn stream<'a>(
        &'a self,
        _r: SttStreamRequest,
        _f: mpsc::Receiver<AudioFrame>,
        _e: mpsc::Sender<SttEvent>,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }
    fn transcribe_file<'a>(
        &'a self,
        _r: SttBatchRequest,
    ) -> BoxFuture<'a, AppResult<Vec<SegmentDraft>>> {
        Box::pin(async {
            Ok(vec![SegmentDraft {
                track: Track::Others,
                speaker_label: "Others".into(),
                start_ms: 0,
                end_ms: 1000,
                text: "ok".into(),
                is_final: true,
            }])
        })
    }
}

struct FakeHost {
    audio_dir: PathBuf,
    recording: bool,
    opened_modes: Arc<Mutex<Vec<PrivacyMode>>>,
    started: Vec<Import>,
    status: Mutex<Option<InboxStatus>>,
}

impl FakeHost {
    fn new(audio_dir: PathBuf) -> Self {
        Self {
            audio_dir,
            recording: false,
            opened_modes: Arc::default(),
            started: Vec::new(),
            status: Mutex::new(None),
        }
    }
}

impl Host for FakeHost {
    fn recording(&self) -> bool {
        self.recording
    }
    fn open_engine(&self, settings: &EngineSettings) -> AppResult<OpenedStt> {
        let mode = settings.settings().privacy_mode;
        self.opened_modes.lock().unwrap().push(mode);
        Ok(OpenedStt {
            provider: Box::new(NoopStt),
            api_key: None,
            model: "fake".into(),
            hints: SttHints::default(),
        })
    }
    fn recording_path(&self, meeting_id: &str) -> PathBuf {
        self.audio_dir.join(format!("{meeting_id}.m4a"))
    }
    fn start_import(&mut self, import: Import) {
        self.started.push(import);
    }
    fn meeting_added(&self, _meeting: &Meeting) {}
    fn status_changed(&self, status: &InboxStatus) {
        *self.status.lock().unwrap() = Some(status.clone());
    }
}

fn env(
    inbox_local_only: bool,
    after: InboxAfterImport,
) -> (TempDir, PathBuf, PathBuf, PathBuf, Arc<Store>) {
    let root = TempDir::new().unwrap();
    let vault = root.path().join("vault");
    let audio = root.path().join("audio");
    let inbox = root.path().join("inbox");
    for d in [&vault, &audio, &inbox] {
        fs::create_dir_all(d).unwrap();
    }
    let store = Store::open_with_trasher(
        &root.path().join("db.sqlite3"),
        &audio,
        Box::new(|p| {
            let _ = fs::remove_file(p);
            Ok(())
        }),
    )
    .unwrap();
    store
        .save_settings(&Settings {
            vault_path: Some(vault.to_string_lossy().into_owned()),
            privacy_mode: PrivacyMode::CloudFast,
            inbox_enabled: true,
            inbox_path: Some(inbox.to_string_lossy().into_owned()),
            inbox_local_only,
            inbox_after_import: after,
            ..Settings::default()
        })
        .unwrap();
    (root, vault, audio, inbox, Arc::new(store))
}

fn make_engine(store: Arc<Store>, audio: PathBuf) -> Engine<FakeHost> {
    let timing = Timing {
        stable: Duration::from_secs(4),
        retry: Duration::from_secs(15),
        waiting: Duration::from_secs(60),
        verdict: Duration::from_secs(2),
    };
    let mut engine = Engine::new(
        FakeHost::new(audio),
        store,
        PathBuf::new(),
        timing,
        Arc::new(AtomicBool::new(false)),
    );
    engine.settings_changed();
    engine
}

#[test]
fn qa4_inbox_ignores_empty_hidden_symlink_and_folder_named_x_mp3() {
    let (_root, _vault, audio, inbox, store) = env(false, InboxAfterImport::Leave);
    fs::write(inbox.join("zero.m4a"), b"").unwrap();
    fs::write(inbox.join(".hidden.m4a"), b"secret").unwrap();
    fs::write(inbox.join("outside.m4a"), b"orig").unwrap();
    symlink(inbox.join("outside.m4a"), inbox.join("link.m4a")).unwrap();
    fs::create_dir(inbox.join("x.mp3")).unwrap();

    let mut listed: Vec<String> = files::list(&inbox)
        .unwrap()
        .into_iter()
        .map(|f| f.name)
        .collect();
    listed.sort();
    assert_eq!(listed, ["outside.m4a", "zero.m4a"]);

    let mut eng = make_engine(store, audio);
    let t0 = Instant::now();
    eng.step(t0);
    // Only outside.m4a becomes ready after 4 s; zero.m4a never imports.
    eng.step(t0 + Duration::from_secs(5));
    assert_eq!(eng.host.started.len(), 1);
    assert!(eng.host.started[0].source.ends_with("outside.m4a"));
    // Originals untouched.
    assert_eq!(fs::read(inbox.join("outside.m4a")).unwrap(), b"orig");
    assert_eq!(fs::read(inbox.join("zero.m4a")).unwrap(), b"");
}

#[test]
fn qa4_inbox_growing_and_shrinking_file_waits_until_stable() {
    let (_root, _vault, audio, inbox, store) = env(false, InboxAfterImport::Leave);
    let mut eng = make_engine(Arc::clone(&store), audio);
    let file = inbox.join("growing.m4a");
    let t0 = Instant::now();

    // Growing in 1 s steps for 6 s: never imported while growing.
    let mut data = Vec::new();
    for s in 0..6 {
        data.extend_from_slice(b"chunk-12345");
        fs::write(&file, &data).unwrap();
        eng.step(t0 + Duration::from_secs(s));
        assert!(
            eng.host.started.is_empty(),
            "imported early while growing at {s}s"
        );
    }
    // Shrinks at 7 s: still not ready.
    data.truncate(10);
    fs::write(&file, &data).unwrap();
    eng.step(t0 + Duration::from_secs(7));
    eng.step(t0 + Duration::from_secs(10));
    assert!(
        eng.host.started.is_empty(),
        "imported early after shrinking"
    );

    // Stable for 4 s after shrinking: now imported once with complete bytes.
    eng.step(t0 + Duration::from_secs(11));
    assert_eq!(eng.host.started.len(), 1);
    assert_eq!(fs::read(&file).unwrap(), data);
}

#[test]
fn qa4_inbox_duplicate_bytes_two_names_simultaneously_imports_once() {
    let (_root, _vault, audio, inbox, store) = env(false, InboxAfterImport::Leave);
    let bytes = b"identical-audio-bytes-payload";
    fs::write(inbox.join("a.m4a"), bytes).unwrap();
    fs::write(inbox.join("b.m4a"), bytes).unwrap();

    let mut eng = make_engine(Arc::clone(&store), audio);
    let t0 = Instant::now();
    eng.step(t0);
    eng.step(t0 + Duration::from_secs(5));
    assert_eq!(eng.host.started.len(), 1);
    let first = eng.host.started.pop().unwrap();
    // Mark first import finished.
    store
        .set_status(&first.meeting_id, MeetingStatus::Ready)
        .unwrap();
    eng.import_finished(Ok(()), t0 + Duration::from_secs(6));
    eng.step(t0 + Duration::from_secs(7));

    // Second file with same bytes must NOT start a second import.
    assert!(eng.host.started.is_empty());
    assert_eq!(store.list_meetings().unwrap().len(), 1);
    // Both originals remain untouched.
    assert_eq!(fs::read(inbox.join("a.m4a")).unwrap(), bytes);
    assert_eq!(fs::read(inbox.join("b.m4a")).unwrap(), bytes);
}

#[test]
fn qa4_inbox_local_only_never_opens_cloud_engine() {
    let (_root, _vault, audio, inbox, store) = env(true, InboxAfterImport::Leave);
    fs::write(inbox.join("private.m4a"), b"private-bytes").unwrap();

    let mut eng = make_engine(Arc::clone(&store), audio);
    let t0 = Instant::now();
    eng.step(t0);
    eng.step(t0 + Duration::from_secs(5));
    let modes = eng.host.opened_modes.lock().unwrap().clone();
    assert_eq!(modes, vec![PrivacyMode::LocalOnly]);
    let meeting = &store.list_meetings().unwrap()[0];
    assert!(meeting.local_only);
}

#[test]
fn qa4_inbox_unreadable_file_and_corrupt_audio_leave_original_untouched() {
    let (_root, _vault, audio, inbox, store) = env(false, InboxAfterImport::Leave);
    let bad = inbox.join("corrupt.m4a");
    fs::write(&bad, b"this is plain text not m4a").unwrap();

    let mut eng = make_engine(Arc::clone(&store), audio);
    let t0 = Instant::now();
    eng.step(t0);
    eng.step(t0 + Duration::from_secs(5));
    assert_eq!(eng.host.started.len(), 1);
    eng.import_finished(
        Err(AppError::InvalidInput("cannot decode audio".into())),
        t0 + Duration::from_secs(6),
    );
    assert!(store.list_meetings().unwrap().is_empty());
    let recent = store.inbox_recent().unwrap();
    assert_eq!(recent[0].state, InboxImportState::Failed);
    // Original untouched.
    assert_eq!(fs::read(&bad).unwrap(), b"this is plain text not m4a");

    // Unreadable file (chmod 000): does not panic or delete, sets waiting note.
    let unreadable = inbox.join("noperm.m4a");
    fs::write(&unreadable, b"locked-bytes").unwrap();
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o000)).unwrap();
    eng.step(t0 + Duration::from_secs(7));
    eng.step(t0 + Duration::from_secs(12));
    assert!(eng.host.started.len() == 1);
    fs::set_permissions(&unreadable, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(fs::read(&unreadable).unwrap(), b"locked-bytes");
}

#[test]
fn qa4_inbox_folder_disappears_and_returns_and_imported_collision() {
    let (root, _vault, audio, inbox, store) = env(false, InboxAfterImport::MoveToImported);
    let away = root.path().join("inbox-away");
    let mut eng = make_engine(Arc::clone(&store), audio);
    let t0 = Instant::now();

    fs::rename(&inbox, &away).unwrap();
    eng.step(t0);
    assert_eq!(
        eng.host.status.lock().unwrap().as_ref().unwrap().state,
        InboxState::FolderMissing
    );

    fs::rename(&away, &inbox).unwrap();
    fs::create_dir(inbox.join("Imported")).unwrap();
    fs::write(inbox.join("Imported/note.m4a"), b"existing").unwrap();
    fs::write(inbox.join("note.m4a"), b"new-bytes").unwrap();
    eng.step(t0 + Duration::from_secs(16));
    eng.step(t0 + Duration::from_secs(21));
    assert_eq!(eng.host.started.len(), 1);
    let job = eng.host.started.pop().unwrap();
    store
        .set_status(&job.meeting_id, MeetingStatus::Ready)
        .unwrap();
    eng.import_finished(Ok(()), t0 + Duration::from_secs(22));
    assert_eq!(
        fs::read(inbox.join("Imported/note.m4a")).unwrap(),
        b"existing"
    );
    assert_eq!(
        fs::read(inbox.join("Imported/note 2.m4a")).unwrap(),
        b"new-bytes"
    );
}

/// Proves whether `inbox::files::refusal` blocks placing the vault INSIDE the inbox folder.
#[test]
#[ignore = "QA-1 finding 3: inbox::files::refusal allows vault (or audio_dir) to be inside the inbox folder"]
fn qa4_inbox_refuses_vault_inside_inbox() {
    let root = TempDir::new().unwrap();
    let inbox = root.path().join("inbox");
    let vault = inbox.join("vault");
    let audio = inbox.join("audio");
    fs::create_dir_all(&vault).unwrap();
    fs::create_dir_all(&audio).unwrap();
    assert!(
        files::refusal(&inbox, Some(&vault), &audio).is_some(),
        "inbox::files::refusal allowed vault/audio_dir inside inbox"
    );
}

#[test]
fn qa4_inbox_crash_recovery_after_begin_link_and_ready_no_dupes() {
    let (_root, _vault, audio, inbox, store) = env(false, InboxAfterImport::Leave);
    let file = inbox.join("recover.m4a");
    let bytes = b"recovery-audio-bytes-12345";
    fs::write(&file, bytes).unwrap();
    let hash = files::hash(&file, &AtomicBool::new(false))
        .unwrap()
        .unwrap();

    // Case 1: Crash right after `inbox_begin_import` (meeting_id is NULL).
    store
        .inbox_begin_import(&hash, "recover.m4a", bytes.len() as u64)
        .unwrap();
    let mut eng = make_engine(Arc::clone(&store), audio.clone());
    let t0 = Instant::now();
    eng.step(t0);
    assert_eq!(eng.host.started.len(), 1);
    let m1 = eng.host.started.pop().unwrap().meeting_id;
    assert_eq!(store.list_meetings().unwrap().len(), 1);

    // Case 2: Crash after linking meeting (status marked Failed by startup recovery), no audio yet.
    store.set_status(&m1, MeetingStatus::Failed).unwrap();
    let mut eng2 = make_engine(Arc::clone(&store), audio.clone());
    eng2.step(t0 + Duration::from_secs(1));
    assert_eq!(eng2.host.started.len(), 1);
    let resumed_id = eng2.host.started.pop().unwrap().meeting_id;
    assert_eq!(resumed_id, m1, "must resume into the same meeting");
    assert_eq!(store.list_meetings().unwrap().len(), 1);

    // Case 3: Crash after conversion & Ready status, before inbox settled.
    let dest = audio.join(format!("{m1}.m4a"));
    fs::write(&dest, b"converted-audio").unwrap();
    store.finish_meeting(&m1, 10, Some(&dest)).unwrap();
    let mut eng3 = make_engine(Arc::clone(&store), audio);
    eng3.step(t0 + Duration::from_secs(2));
    assert!(
        eng3.host.started.is_empty(),
        "already-ready meeting must settle without re-importing"
    );
    assert_eq!(
        store.inbox_recent().unwrap()[0].state,
        InboxImportState::Imported
    );
    assert_eq!(store.list_meetings().unwrap().len(), 1);
    assert_eq!(fs::read(&file).unwrap(), bytes);
}

//! The inbox's rules against a real folder, a real database and the real converter. Only speech
//! recognition is a fake, and time is made up.

use std::{
    collections::VecDeque,
    f32::consts::TAU,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc as std_mpsc,
    },
    time::{Duration, Instant},
};

use tempfile::TempDir;
use tokio::sync::mpsc;

use super::{
    engine::{Engine, EngineSettings, Host, Import, Timing, note_save},
    runner::{Message, Runner},
};
use crate::{
    contracts::{
        AppError, AppResult, AudioFrame, AudioLayout, BoxFuture, InboxAfterImport,
        InboxImportState, InboxState, InboxStatus, Meeting, MeetingStatus, NewMeeting, PrivacyMode,
        SegmentDraft, Settings, SttBatchRequest, SttEvent, SttProvider, SttStreamRequest, Track,
    },
    importer::{self, OpenedStt},
    storage::Store,
};

struct FakeStt {
    failure: Option<AppError>,
}

impl SttProvider for FakeStt {
    fn stream<'a>(
        &'a self,
        _request: SttStreamRequest,
        _frames: mpsc::Receiver<AudioFrame>,
        _events: mpsc::Sender<SttEvent>,
    ) -> BoxFuture<'a, AppResult<()>> {
        Box::pin(async { Ok(()) })
    }

    fn transcribe_file<'a>(
        &'a self,
        _request: SttBatchRequest,
    ) -> BoxFuture<'a, AppResult<Vec<SegmentDraft>>> {
        Box::pin(async move {
            if let Some(error) = &self.failure {
                return Err(error.clone());
            }
            Ok(vec![SegmentDraft {
                track: Track::Others,
                speaker_label: "Speaker 1".into(),
                start_ms: 0,
                end_ms: 900,
                text: "Hello there.".into(),
                is_final: true,
            }])
        })
    }
}

/// What the fake app does and saw.
#[derive(Default)]
struct App {
    recording: bool,
    /// What opening an engine fails with, as when a key or a model is missing.
    setup_error: Option<AppError>,
    stt_failure: Option<AppError>,
    /// Fails the test when a cloud engine is asked for.
    cloud_forbidden: bool,
    /// Imports are started and never run, as when the app quits during one.
    hold_imports: bool,
    asked: Vec<PrivacyMode>,
    held: Vec<Import>,
    finished: VecDeque<AppResult<()>>,
    added: Vec<Meeting>,
    statuses: Vec<InboxStatus>,
}

struct FakeHost {
    app: Arc<Mutex<App>>,
    store: Arc<Store>,
    audio: PathBuf,
    /// Set when the engine runs on its own thread.
    sender: Option<std_mpsc::Sender<Message>>,
}

impl Host for FakeHost {
    fn recording(&self) -> bool {
        self.app.lock().unwrap().recording
    }

    fn open_engine(&self, settings: &EngineSettings) -> AppResult<OpenedStt> {
        let mut app = self.app.lock().unwrap();
        let mode = settings.settings().privacy_mode;
        assert!(
            !app.cloud_forbidden || mode == PrivacyMode::LocalOnly,
            "a cloud engine was opened for a Local-Only import"
        );
        app.asked.push(mode);
        if let Some(error) = &app.setup_error {
            return Err(error.clone());
        }
        Ok(OpenedStt {
            provider: Box::new(FakeStt {
                failure: app.stt_failure.clone(),
            }),
            api_key: None,
            model: String::new(),
            hints: Default::default(),
        })
    }

    fn recording_path(&self, meeting_id: &str) -> PathBuf {
        self.audio.join(format!("{meeting_id}.m4a"))
    }

    fn start_import(&mut self, import: Import) {
        if self.app.lock().unwrap().hold_imports {
            self.app.lock().unwrap().held.push(import);
            return;
        }
        let result = run_import(&self.store, import);
        match &self.sender {
            Some(sender) => {
                let _ = sender.send(Message::Finished(result));
            }
            None => self.app.lock().unwrap().finished.push_back(result),
        }
    }

    fn meeting_added(&self, meeting: &Meeting) {
        self.app.lock().unwrap().added.push(meeting.clone());
    }

    fn status_changed(&self, status: &InboxStatus) {
        self.app.lock().unwrap().statuses.push(status.clone());
    }
}

fn run_import(store: &Store, import: Import) -> AppResult<()> {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(importer::run(
            store,
            &import.meeting_id,
            &import.source,
            &import.dest,
            import.opened,
            &|_| {},
        ))
        .map(|_| ())
}

/// A 16 kHz mono WAV with a tone in it. Another pitch gives other bytes.
fn tone(pitch: f32) -> Vec<u8> {
    let samples = (0..16_000).map(|n| ((n as f32 * pitch * TAU / 16_000.0).sin() * 8_000.0) as i16);
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((36_u32 + 32_000).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16_u32.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(1_u16.to_le_bytes());
    wav.extend(16_000_u32.to_le_bytes());
    wav.extend(32_000_u32.to_le_bytes());
    wav.extend(2_u16.to_le_bytes());
    wav.extend(16_u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(32_000_u32.to_le_bytes());
    for sample in samples {
        wav.extend(sample.to_le_bytes());
    }
    wav
}

struct Env {
    root: TempDir,
    inbox: PathBuf,
    audio: PathBuf,
    store: Arc<Store>,
    app: Arc<Mutex<App>>,
    engine: Engine<FakeHost>,
    now: Instant,
    /// Every recording the test put down. Each must still be somewhere, byte for byte.
    originals: Vec<Vec<u8>>,
}

impl Env {
    /// The inbox turned on over an empty folder, and looked at once.
    fn new() -> Self {
        let mut env = Self::off();
        env.save(|settings| settings.inbox_enabled = true);
        env.pass(1);
        env
    }

    fn off() -> Self {
        let root = TempDir::new().unwrap();
        let (vault, audio, inbox) = (
            root.path().join("vault"),
            root.path().join("audio"),
            root.path().join("inbox"),
        );
        for dir in [&vault, &audio, &inbox] {
            fs::create_dir_all(dir).unwrap();
        }
        let store = Arc::new(
            Store::open_with_trasher(
                &root.path().join("db.sqlite3"),
                &audio,
                Box::new(|path| {
                    fs::remove_file(path).map_err(|error| AppError::Storage(error.to_string()))
                }),
            )
            .unwrap(),
        );
        store
            .save_settings(&Settings {
                vault_path: Some(vault.to_string_lossy().into_owned()),
                inbox_path: Some(inbox.to_string_lossy().into_owned()),
                ..Settings::default()
            })
            .unwrap();
        let app = Arc::new(Mutex::new(App::default()));
        let engine = engine(&app, &store, &audio);
        Self {
            root,
            inbox,
            audio,
            store,
            app,
            engine,
            now: Instant::now(),
            originals: Vec::new(),
        }
    }

    /// As `save_settings` does it.
    fn save(&mut self, change: impl FnOnce(&mut Settings)) {
        let before = self.store.settings().unwrap();
        let mut settings = before.clone();
        change(&mut settings);
        let saved = self.store.save_settings(&settings).unwrap();
        note_save(&self.store, Some(&before), &saved);
        self.engine.settings_changed();
    }

    /// The app quits and starts again.
    fn restart(&mut self) {
        self.app.lock().unwrap().finished.clear();
        self.store.recover_interrupted().unwrap();
        self.engine = engine(&self.app, &self.store, &self.audio);
        let settings = self.store.settings().unwrap();
        note_save(&self.store, None, &settings);
        self.engine.settings_changed();
    }

    /// Lets `seconds` go by, doing everything that comes due in them.
    fn pass(&mut self, seconds: u64) {
        let end = self.now + Duration::from_secs(seconds);
        for _ in 0..10_000 {
            let next = self.engine.step(self.now);
            let finished = self.app.lock().unwrap().finished.pop_front();
            if let Some(result) = finished {
                self.engine.import_finished(result, self.now);
                continue;
            }
            match next {
                Some(next) if next <= end => self.now = next.max(self.now),
                _ => {
                    self.now = end;
                    return;
                }
            }
        }
        panic!("the inbox never came to rest");
    }

    fn put(&mut self, name: &str, pitch: f32) -> PathBuf {
        let path = self.inbox.join(name);
        fs::write(&path, tone(pitch)).unwrap();
        self.originals.push(tone(pitch));
        path
    }

    fn app(&self) -> std::sync::MutexGuard<'_, App> {
        self.app.lock().unwrap()
    }

    fn status(&self) -> InboxStatus {
        self.app().statuses.last().cloned().expect("no status")
    }

    fn meetings(&self) -> Vec<Meeting> {
        self.store.list_meetings().unwrap()
    }

    /// One meeting per imported recording, each ready with its transcript.
    fn assert_imported(&self, titles: &[&str]) {
        let mut found: Vec<String> = self
            .meetings()
            .into_iter()
            .map(|meeting| {
                assert_eq!(meeting.status, MeetingStatus::Ready, "{meeting:?}");
                assert_eq!(self.store.meeting(&meeting.id).unwrap().segments.len(), 1);
                meeting.title
            })
            .collect();
        found.sort();
        assert_eq!(found, titles);
    }
}

fn engine(app: &Arc<Mutex<App>>, store: &Arc<Store>, audio: &Path) -> Engine<FakeHost> {
    let host = FakeHost {
        app: Arc::clone(app),
        store: Arc::clone(store),
        audio: audio.to_path_buf(),
        sender: None,
    };
    Engine::new(
        host,
        Arc::clone(store),
        audio.to_path_buf(),
        Timing::default(),
        Arc::new(AtomicBool::new(false)),
    )
}

fn files_below(dir: &Path, found: &mut Vec<Vec<u8>>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => files_below(&path, found),
            Ok(meta) if meta.is_file() => {
                let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o644));
                found.extend(fs::read(&path));
            }
            _ => {}
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }
        let mut found = Vec::new();
        files_below(self.root.path(), &mut found);
        for original in &self.originals {
            let at = found.iter().position(|bytes| bytes == original);
            let at = at.expect("an original was lost or changed");
            found.swap_remove(at);
        }
    }
}

// ------------------------------------------------------------------ readiness

#[test]
fn a_new_file_becomes_one_meeting_once_it_is_still() {
    let mut env = Env::new();
    env.save(|settings| settings.inbox_space = "Voice".into());
    fs::create_dir(env.root.path().join("vault/Voice")).unwrap();
    env.put("Walk notes.wav", 440.0);
    env.pass(3);
    assert!(env.meetings().is_empty());
    env.pass(3);
    env.assert_imported(&["Walk notes"]);
    let meeting = env.meetings().remove(0);
    assert_eq!(meeting.space, "Voice");
    assert_eq!(meeting.audio_layout, AudioLayout::Mixed);
    assert!(!meeting.local_only);
    assert_eq!(env.app().added.len(), 1);
    assert_eq!(env.app().added[0].id, meeting.id);
    let status = env.status();
    assert_eq!(status.state, InboxState::Watching);
    assert_eq!((status.waiting, status.existing), (0, 0));
    assert_eq!(status.recent[0].file_name, "Walk notes.wav");
    assert_eq!(status.recent[0].state, InboxImportState::Imported);
    assert_eq!(
        status.recent[0].meeting_id.as_deref(),
        Some(meeting.id.as_str())
    );
    assert_eq!(status.recent[0].error, None);
    let states: Vec<InboxState> = env.app().statuses.iter().map(|s| s.state).collect();
    assert!(states.contains(&InboxState::Importing), "{states:?}");
    // The file is left where it is.
    assert!(env.inbox.join("Walk notes.wav").is_file());
}

#[test]
fn a_status_goes_out_only_when_it_changes() {
    let mut env = Env::new();
    env.put("a.wav", 440.0);
    env.pass(600);
    let statuses = env.app().statuses.clone();
    assert!(
        statuses.windows(2).all(|pair| pair[0] != pair[1]),
        "{statuses:#?}"
    );
    assert!(statuses.len() <= 6, "{statuses:#?}");
}

#[test]
fn a_slow_copy_gives_one_import_of_the_whole_file() {
    let mut env = Env::new();
    let whole = tone(440.0);
    let path = env.inbox.join("slow.wav");
    for part in [1_000, 12_000, 20_000] {
        fs::write(&path, &whole[..part]).unwrap();
        env.pass(3);
    }
    assert!(env.meetings().is_empty());
    env.put("slow.wav", 440.0);
    env.pass(30);
    env.assert_imported(&["slow"]);
    assert_eq!(env.status().recent.len(), 1);
}

#[test]
fn a_temporary_name_renamed_at_the_end_gives_one_import() {
    let mut env = Env::new();
    for temporary in [".rec.wav.a1b2", "rec.wav.part"] {
        let path = env.inbox.join(temporary);
        fs::write(&path, tone(440.0)).unwrap();
        env.pass(20);
        assert!(env.meetings().is_empty());
        fs::remove_file(&path).unwrap();
    }
    let part = env.inbox.join("rec.wav.part");
    fs::write(&part, tone(440.0)).unwrap();
    env.originals.push(tone(440.0));
    env.pass(2);
    fs::rename(&part, env.inbox.join("rec.wav")).unwrap();
    env.pass(30);
    env.assert_imported(&["rec"]);
}

#[test]
fn files_that_do_not_count_are_left_alone() {
    let mut env = Env::new();
    fs::write(env.inbox.join("empty.wav"), b"").unwrap();
    env.put(".hidden.wav", 300.0);
    env.put(".memo.m4a.icloud", 310.0);
    env.put("notes.md", 320.0);
    fs::create_dir(env.inbox.join("sub")).unwrap();
    env.put("sub/deep.wav", 330.0);
    let outside = env.root.path().join("outside.wav");
    fs::write(&outside, tone(340.0)).unwrap();
    symlink(&outside, env.inbox.join("link.wav")).unwrap();
    env.pass(120);
    assert!(env.meetings().is_empty());
    assert_eq!(env.status().state, InboxState::Watching);
    assert_eq!(env.status().waiting, 0);

    // A file that is deleted while it settles.
    fs::write(env.inbox.join("gone.wav"), tone(350.0)).unwrap();
    env.pass(2);
    fs::remove_file(env.inbox.join("gone.wav")).unwrap();
    env.pass(30);
    assert!(env.meetings().is_empty());
}

// ------------------------------------------------------------------ never twice

#[test]
fn the_same_bytes_are_imported_once_whatever_happens_to_them() {
    let mut env = Env::new();
    env.put("a.wav", 440.0);
    env.put("twin.wav", 440.0);
    env.pass(30);
    assert_eq!(env.meetings().len(), 1);

    env.put("copy.wav", 440.0);
    fs::rename(env.inbox.join("a.wav"), env.inbox.join("renamed.wav")).unwrap();
    env.pass(30);
    assert_eq!(env.meetings().len(), 1);

    env.restart();
    env.pass(30);
    assert_eq!(env.meetings().len(), 1);

    let meeting = env.meetings().remove(0);
    env.store.delete_meeting(&meeting.id).unwrap();
    env.put("again.wav", 440.0);
    env.pass(30);
    env.restart();
    env.pass(30);
    assert!(env.meetings().is_empty());
    assert_eq!(env.status().recent.len(), 1);
    assert_eq!(env.status().recent[0].meeting_id, None);

    // Other bytes under an old name are a new file.
    env.put("other.wav", 550.0);
    env.pass(30);
    fs::write(env.inbox.join("other.wav"), tone(660.0)).unwrap();
    env.originals.pop();
    env.originals.push(tone(660.0));
    env.pass(30);
    assert_eq!(env.meetings().len(), 2);
}

#[test]
fn an_unchanged_file_is_not_read_again() {
    let mut env = Env::new();
    let path = env.put("a.wav", 440.0);
    env.pass(30);
    // Reading it now would fail and be reported.
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    env.restart();
    env.pass(30);
    assert_eq!(env.status().message, None);
    assert_eq!(env.status().waiting, 0);
    assert_eq!(env.meetings().len(), 1);
}

#[test]
fn a_file_macos_will_not_let_us_read_waits_and_says_so() {
    let mut env = Env::new();
    let path = env.put("locked.wav", 440.0);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    env.pass(60);
    assert!(env.meetings().is_empty());
    assert!(env.status().message.is_some());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    env.save(|_| {});
    env.pass(30);
    env.assert_imported(&["locked"]);
}

// ------------------------------------------------------------------ what was there

#[test]
fn files_already_there_are_counted_and_imported_only_on_request() {
    let mut env = Env::off();
    env.put("old one.wav", 440.0);
    env.put("old two.wav", 550.0);
    env.save(|settings| settings.inbox_enabled = true);
    env.pass(120);
    assert!(env.meetings().is_empty());
    assert!(env.app().asked.is_empty());
    assert_eq!(env.status().existing, 2);
    assert_eq!(env.status().waiting, 0);

    // A new time or name does not make an old file new.
    let file = fs::File::options()
        .write(true)
        .open(env.inbox.join("old one.wav"))
        .unwrap();
    file.set_modified(std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000))
        .unwrap();
    drop(file);
    env.pass(30);
    fs::rename(env.inbox.join("old two.wav"), env.inbox.join("two.wav")).unwrap();
    env.pass(30);
    env.restart();
    env.pass(30);
    assert!(env.meetings().is_empty());
    assert_eq!(env.status().existing, 2);

    env.engine.import_existing();
    env.pass(30);
    env.assert_imported(&["old one", "two"]);
    assert_eq!(env.status().existing, 0);
}

#[test]
fn quitting_before_the_folder_was_read_still_leaves_its_files_alone() {
    let mut env = Env::off();
    env.put("old.wav", 440.0);
    let before = env.store.settings().unwrap();
    let mut settings = before.clone();
    settings.inbox_enabled = true;
    env.store.save_settings(&settings).unwrap();
    note_save(&env.store, Some(&before), &settings);
    env.restart();
    env.pass(30);
    assert!(env.meetings().is_empty());
    assert_eq!(env.status().existing, 1);
}

#[test]
fn files_that_arrived_while_the_app_was_closed_are_imported_at_start() {
    let mut env = Env::new();
    env.put("meanwhile.wav", 440.0);
    env.restart();
    env.pass(30);
    env.assert_imported(&["meanwhile"]);
}

#[test]
fn turning_it_off_and_on_or_elsewhere_leaves_what_is_there() {
    let mut env = Env::new();
    env.save(|settings| settings.inbox_enabled = false);
    env.put("while off.wav", 440.0);
    env.pass(30);
    assert_eq!(env.status().state, InboxState::Off);
    env.save(|settings| settings.inbox_enabled = true);
    env.pass(30);
    assert!(env.meetings().is_empty());
    assert_eq!(env.status().existing, 1);

    let other = env.root.path().join("other");
    fs::create_dir(&other).unwrap();
    fs::write(other.join("theirs.wav"), tone(550.0)).unwrap();
    env.save(|settings| settings.inbox_path = Some(other.to_string_lossy().into_owned()));
    env.pass(30);
    assert!(env.meetings().is_empty());
    assert_eq!(env.status().existing, 1);
    fs::write(other.join("new.wav"), tone(660.0)).unwrap();
    env.pass(30);
    env.assert_imported(&["new"]);
}

// ------------------------------------------------------------------ waiting

#[test]
fn a_recording_holds_the_queue() {
    let mut env = Env::new();
    env.app().recording = true;
    env.engine.recording_changed();
    env.put("a.wav", 440.0);
    env.put("b.wav", 550.0);
    env.pass(600);
    assert!(env.meetings().is_empty());
    assert!(env.app().asked.is_empty());
    let status = env.status();
    assert_eq!((status.state, status.waiting), (InboxState::Waiting, 2));
    assert!(status.message.unwrap().contains("recording"));
    env.app().recording = false;
    env.engine.recording_changed();
    env.pass(1);
    env.assert_imported(&["a", "b"]);
}

#[test]
fn a_missing_key_creates_nothing_and_is_tried_again() {
    let mut env = Env::new();
    let missing = AppError::MissingApiKey("Add a Deepgram API key in Settings.".into());
    env.app().setup_error = Some(missing);
    env.put("a.wav", 440.0);
    env.pass(30);
    assert!(env.meetings().is_empty());
    let status = env.status();
    assert_eq!((status.state, status.waiting), (InboxState::Waiting, 1));
    assert_eq!(
        status.message.as_deref(),
        Some("Add a Deepgram API key in Settings.")
    );
    assert!(status.recent.is_empty());

    // Once a minute, not in a loop.
    let asked = env.app().asked.len();
    env.pass(600);
    assert!(env.app().asked.len() - asked <= 11);

    // A save of Settings asks at once.
    env.app().setup_error = None;
    env.save(|_| {});
    env.pass(1);
    env.assert_imported(&["a"]);

    // So does a new file.
    env.app().setup_error = Some(AppError::ModelMissing("Download a model.".into()));
    env.put("b.wav", 550.0);
    env.pass(10);
    env.app().setup_error = None;
    env.put("c.wav", 660.0);
    env.pass(6);
    env.assert_imported(&["a", "b", "c"]);
}

#[test]
fn a_file_macos_cannot_read_as_audio_is_final_and_leaves_no_meeting() {
    let mut env = Env::new();
    let junk = b"this is not audio at all".to_vec();
    fs::write(env.inbox.join("broken.m4a"), &junk).unwrap();
    env.originals.push(junk);
    env.pass(30);
    assert!(env.meetings().is_empty());
    let import = env.status().recent.remove(0);
    assert_eq!(import.state, InboxImportState::Failed);
    assert_eq!(import.meeting_id, None);
    let error = import.error.unwrap();
    assert!(
        !error.contains(env.root.path().to_str().unwrap()),
        "{error}"
    );
    assert_eq!(fs::read_dir(&env.audio).unwrap().count(), 0);

    let asked = env.app().asked.len();
    env.restart();
    env.pass(600);
    assert_eq!(env.app().asked.len(), asked);
    assert_eq!(env.app().added.len(), 1);
}

#[test]
fn a_failed_transcription_keeps_the_meeting_and_pauses_the_queue() {
    let mut env = Env::new();
    env.app().stt_failure = Some(AppError::Network("The connection failed.".into()));
    env.save(|settings| settings.inbox_after_import = InboxAfterImport::MoveToImported);
    env.put("a.wav", 440.0);
    env.put("b.wav", 550.0);
    env.pass(12);
    let meetings = env.meetings();
    assert_eq!(meetings.len(), 1, "the second waits: {meetings:?}");
    assert_eq!(meetings[0].status, MeetingStatus::Failed);
    assert!(meetings[0].audio_path.is_some());
    let import = env.status().recent.remove(0);
    assert_eq!(import.state, InboxImportState::Imported);
    assert_eq!(import.meeting_id.as_deref(), Some(meetings[0].id.as_str()));
    assert!(import.error.unwrap().contains("The connection failed."));
    assert_eq!(env.status().state, InboxState::Waiting);

    env.app().stt_failure = None;
    env.pass(120);
    assert_eq!(env.meetings().len(), 2);
    // The failed one is not tried again, here or at the next start.
    let asked = env.app().asked.len();
    env.restart();
    env.pass(600);
    assert_eq!(env.app().asked.len(), asked);
}

#[test]
fn quitting_right_after_a_failed_transcription_leaves_the_import_open() {
    let mut env = Env::new();
    env.app().stt_failure = Some(AppError::Audio("The model stopped.".into()));
    env.put("a.wav", 440.0);
    env.pass(4);
    assert_eq!(env.store.inbox_interrupted().unwrap().len(), 1);
    env.app().stt_failure = None;
    env.restart();
    env.pass(30);
    env.assert_imported(&["a"]);
}

// ------------------------------------------------------------------ Local-Only

#[test]
fn a_local_only_inbox_never_opens_a_cloud_engine() {
    let mut env = Env::new();
    env.app().cloud_forbidden = true;
    env.save(|settings| settings.inbox_local_only = true);
    env.put("a.wav", 440.0);
    env.pass(30);
    assert_eq!(env.app().asked, [PrivacyMode::LocalOnly]);
    assert!(env.meetings()[0].local_only);
}

#[test]
fn local_only_mode_makes_local_only_imports() {
    let mut env = Env::new();
    env.app().cloud_forbidden = true;
    env.save(|settings| settings.privacy_mode = PrivacyMode::LocalOnly);
    env.put("a.wav", 440.0);
    env.pass(30);
    assert!(env.meetings()[0].local_only);
}

#[test]
fn a_resumed_local_only_import_stays_local_after_the_mode_changed() {
    let mut env = Env::new();
    env.app().hold_imports = true;
    env.save(|settings| settings.inbox_local_only = true);
    env.put("a.wav", 440.0);
    env.pass(30);
    env.save(|settings| settings.inbox_local_only = false);
    env.app().hold_imports = false;
    env.app().cloud_forbidden = true;
    env.restart();
    env.pass(30);
    env.assert_imported(&["a"]);
    assert!(env.meetings()[0].local_only);
}

#[test]
fn the_engine_settings_are_local_when_the_inbox_or_the_meeting_is() {
    let cloud = Settings::default();
    let inbox = Settings {
        inbox_local_only: true,
        ..Settings::default()
    };
    let mode = |settings: &Settings, meeting| {
        EngineSettings::new(settings, meeting)
            .settings()
            .privacy_mode
    };
    assert_eq!(mode(&cloud, false), PrivacyMode::CloudFast);
    assert_eq!(mode(&cloud, true), PrivacyMode::LocalOnly);
    assert_eq!(mode(&inbox, false), PrivacyMode::LocalOnly);
}

#[test]
fn a_file_that_changed_while_its_import_failed_is_not_given_up() {
    let mut env = Env::new();
    let import = cut_off(&mut env);
    // A sync client rewrites it under the converter.
    fs::write(env.inbox.join("a.wav"), b"half written").unwrap();
    let result = run_import(&env.store, import);
    assert!(result.is_err());
    env.engine.import_finished(result, env.now);
    fs::write(env.inbox.join("a.wav"), tone(440.0)).unwrap();
    env.pass(30);
    env.assert_imported(&["a"]);
}

#[test]
fn a_meeting_file_that_vanishes_during_an_import_does_not_loop() {
    let mut env = Env::new();
    let import = cut_off(&mut env);
    let meeting = env.meetings().remove(0);
    fs::remove_file(&meeting.vault_path).unwrap();
    let result = run_import(&env.store, import);
    assert!(matches!(result, Err(AppError::NotFound(_))), "{result:?}");
    env.engine.import_finished(result, env.now);
    env.pass(600);
    // Not tried again by itself: each try would leave another meeting behind.
    assert_eq!(env.app().asked.len(), 1);
    assert_eq!(env.app().added.len(), 1);
    assert!(env.status().message.is_some());

    // A save of Settings tries it again. Whether that makes a meeting is up to the wall clock: the
    // lost one still holds the file name of this minute.
    env.save(|_| {});
    env.pass(1);
    assert_eq!(env.app().asked.len(), 2);
}

// ------------------------------------------------------------------ cut off

/// An import that stops right after it started, as when the app quits.
fn cut_off(env: &mut Env) -> Import {
    env.app().hold_imports = true;
    env.put("a.wav", 440.0);
    env.pass(30);
    assert_eq!(env.status().state, InboxState::Importing);
    env.app().hold_imports = false;
    env.app().held.pop().expect("no import was started")
}

fn resumed(env: &mut Env, meeting_id: &str) {
    env.restart();
    env.pass(30);
    env.assert_imported(&["a"]);
    assert_eq!(env.meetings()[0].id, meeting_id);
    assert_eq!(env.status().recent.len(), 1);
    assert_eq!(env.status().recent[0].state, InboxImportState::Imported);
    assert!(env.store.inbox_interrupted().unwrap().is_empty());
}

/// Gets as far as `stt_failure` lets the pipeline get, without the inbox hearing of it.
fn run_so_far(env: &Env, mut import: Import) {
    import.opened.provider = Box::new(FakeStt {
        failure: Some(AppError::Audio("cut".into())),
    });
    assert!(run_import(&env.store, import).is_err());
}

#[test]
fn cut_off_before_conversion_it_goes_on_in_the_same_meeting() {
    let mut env = Env::new();
    let import = cut_off(&mut env);
    resumed(&mut env, &import.meeting_id);
}

#[test]
fn cut_off_after_conversion_it_goes_on_in_the_same_meeting() {
    let mut env = Env::new();
    let import = cut_off(&mut env);
    let id = import.meeting_id.clone();
    run_so_far(&env, import);
    resumed(&mut env, &id);
}

#[test]
fn a_source_that_is_gone_after_conversion_still_finishes() {
    let mut env = Env::new();
    let import = cut_off(&mut env);
    let id = import.meeting_id.clone();
    run_so_far(&env, import);
    fs::remove_file(env.inbox.join("a.wav")).unwrap();
    env.originals.clear();
    resumed(&mut env, &id);
}

#[test]
fn cut_off_after_the_transcript_it_only_settles() {
    let mut env = Env::new();
    let import = cut_off(&mut env);
    let id = import.meeting_id.clone();
    run_import(&env.store, import).unwrap();
    env.app().setup_error = Some(AppError::MissingApiKey("none".into()));
    resumed(&mut env, &id);
}

#[test]
fn a_source_that_is_gone_before_conversion_takes_its_empty_meeting_along() {
    let mut env = Env::new();
    cut_off(&mut env);
    fs::remove_file(env.inbox.join("a.wav")).unwrap();
    env.originals.clear();
    env.restart();
    env.pass(30);
    assert!(env.meetings().is_empty());
    assert!(env.status().recent.is_empty());

    // Should it come back, it is imported.
    env.put("a.wav", 440.0);
    env.pass(30);
    env.assert_imported(&["a"]);
}

#[test]
fn an_empty_meeting_with_notes_is_kept_when_the_source_is_gone() {
    let mut env = Env::new();
    let import = cut_off(&mut env);
    env.store
        .save_raw_notes(&import.meeting_id, "- remember", &[])
        .unwrap();
    fs::remove_file(env.inbox.join("a.wav")).unwrap();
    env.originals.clear();
    env.restart();
    env.pass(30);
    assert_eq!(env.meetings().len(), 1);
}

#[test]
fn a_deleted_interrupted_meeting_is_started_again() {
    let mut env = Env::new();
    let import = cut_off(&mut env);
    env.store.delete_meeting(&import.meeting_id).unwrap();
    env.restart();
    env.pass(30);
    env.assert_imported(&["a"]);
    assert_ne!(env.meetings()[0].id, import.meeting_id);
}

#[test]
fn cut_off_before_the_meeting_was_made_it_is_started() {
    let mut env = Env::new();
    env.app().setup_error = Some(AppError::MissingApiKey("none".into()));
    env.put("a.wav", 440.0);
    env.pass(30);
    // As if the app quit between the row and the meeting.
    let hash = {
        let go = AtomicBool::new(false);
        super::files::hash(&env.inbox.join("a.wav"), &go)
            .unwrap()
            .unwrap()
    };
    env.store
        .inbox_begin_import(&hash, "a.wav", 32_044)
        .unwrap();
    env.app().setup_error = None;
    env.restart();
    env.pass(30);
    env.assert_imported(&["a"]);
    assert_eq!(env.status().recent.len(), 1);
}

// ------------------------------------------------------------------ after the import

#[test]
fn an_imported_file_moves_under_a_free_name() {
    let mut env = Env::new();
    env.save(|settings| settings.inbox_after_import = InboxAfterImport::MoveToImported);
    fs::create_dir(env.inbox.join("Imported")).unwrap();
    env.put("Imported/a.wav", 300.0);
    env.put("a.wav", 440.0);
    env.pass(30);
    env.assert_imported(&["a"]);
    assert!(!env.inbox.join("a.wav").exists());
    assert_eq!(
        fs::read(env.inbox.join("Imported/a.wav")).unwrap(),
        tone(300.0)
    );
    assert_eq!(
        fs::read(env.inbox.join("Imported/a 2.wav")).unwrap(),
        tone(440.0)
    );
    assert_eq!(env.status().recent[0].error, None);
}

#[test]
fn a_file_that_cannot_be_moved_still_counts_and_says_so() {
    let mut env = Env::new();
    env.save(|settings| settings.inbox_after_import = InboxAfterImport::MoveToImported);
    env.put("Imported", 300.0);
    env.put("a.wav", 440.0);
    env.pass(30);
    env.assert_imported(&["a"]);
    assert!(env.inbox.join("a.wav").is_file());
    let import = env.status().recent.remove(0);
    assert_eq!(import.state, InboxImportState::Imported);
    let error = import.error.unwrap();
    assert!(error.contains("Imported/"), "{error}");
    assert!(
        !error.contains(env.root.path().to_str().unwrap()),
        "{error}"
    );
}

// ------------------------------------------------------------------ the folder

#[test]
fn a_folder_that_goes_away_is_waited_for_and_what_came_meanwhile_is_new() {
    let mut env = Env::new();
    env.put("before.wav", 440.0);
    env.pass(30);
    let away = env.root.path().join("away");
    fs::rename(&env.inbox, &away).unwrap();
    env.pass(20);
    assert_eq!(env.status().state, InboxState::FolderMissing);
    assert_eq!(env.engine.watch_target(), None);
    fs::write(away.join("meanwhile.wav"), tone(550.0)).unwrap();
    env.originals.push(tone(550.0));
    fs::rename(&away, &env.inbox).unwrap();
    env.pass(60);
    env.assert_imported(&["before", "meanwhile"]);
    assert_eq!(env.status().state, InboxState::Watching);
    assert_eq!(env.engine.watch_target().unwrap().0, env.inbox);
}

#[test]
fn the_vault_and_our_recordings_are_refused_at_run_time_too() {
    let mut env = Env::off();
    // Turned on while the folder was not there; it then turns out to lead into the vault.
    let link = env.root.path().join("link");
    env.save(|settings| {
        settings.inbox_enabled = true;
        settings.inbox_path = Some(link.to_string_lossy().into_owned());
    });
    env.pass(1);
    assert_eq!(env.status().state, InboxState::FolderMissing);
    for target in ["vault", "audio"] {
        let _ = fs::remove_file(&link);
        symlink(env.root.path().join(target), &link).unwrap();
        fs::write(env.root.path().join(target).join("x.wav"), tone(440.0)).unwrap();
        env.pass(60);
        assert!(env.meetings().is_empty(), "{target}");
        let status = env.status();
        assert_eq!(status.state, InboxState::Waiting, "{target}");
        assert!(status.message.unwrap().contains("folder"));
        assert_eq!(env.engine.watch_target(), None);
    }
}

#[test]
fn a_new_meeting_uses_the_settings_of_its_own_import() {
    let mut env = Env::new();
    env.app().hold_imports = true;
    env.put("a.wav", 440.0);
    env.pass(30);
    // Changed while the import runs: it applies to the next file.
    env.save(|settings| settings.inbox_after_import = InboxAfterImport::MoveToImported);
    env.app().hold_imports = false;
    let import = env.app().held.pop().unwrap();
    let result = run_import(&env.store, import);
    env.engine.import_finished(result, env.now);
    env.pass(30);
    assert!(env.inbox.join("a.wav").is_file());
    env.put("b.wav", 550.0);
    env.pass(30);
    assert!(env.inbox.join("Imported/b.wav").is_file());
}

#[test]
fn a_stopping_inbox_does_nothing_more() {
    let mut env = Env::new();
    let stop = Arc::new(AtomicBool::new(false));
    let host = FakeHost {
        app: Arc::clone(&env.app),
        store: Arc::clone(&env.store),
        audio: env.audio.clone(),
        sender: None,
    };
    env.engine = Engine::new(
        host,
        Arc::clone(&env.store),
        env.audio.clone(),
        Timing::default(),
        Arc::clone(&stop),
    );
    env.engine.settings_changed();
    env.put("a.wav", 440.0);
    env.pass(1);
    stop.store(true, Ordering::SeqCst);
    assert_eq!(env.engine.step(env.now + Duration::from_secs(60)), None);
    assert!(env.meetings().is_empty());
}

#[test]
fn a_meeting_made_elsewhere_is_not_touched() {
    let mut env = Env::new();
    let other = env
        .store
        .create_meeting_in(Some("Mine"), MeetingStatus::Ready, &NewMeeting::default())
        .unwrap();
    env.put("a.wav", 440.0);
    env.pass(30);
    assert_eq!(env.meetings().len(), 2);
    assert_eq!(
        env.store.meeting(&other.id).unwrap().meeting.status,
        MeetingStatus::Ready
    );
}

// ------------------------------------------------------------------ on its thread

/// The inbox as the app runs it: its own thread and real FSEvents, over the same folder.
fn live(env: &Env, retry: Duration) -> Runner {
    let (sender, messages) = std_mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let host = FakeHost {
        app: Arc::clone(&env.app),
        store: Arc::clone(&env.store),
        audio: env.audio.clone(),
        sender: Some(sender.clone()),
    };
    let timing = Timing {
        stable: Duration::from_millis(300),
        retry,
        waiting: Duration::from_secs(1),
        verdict: Duration::from_millis(100),
    };
    let engine = Engine::new(
        host,
        Arc::clone(&env.store),
        env.audio.clone(),
        timing,
        Arc::clone(&stop),
    );
    let runner = Runner::spawn(engine, sender, messages, stop).unwrap();
    runner.send(Message::SettingsChanged);
    runner
}

fn wait_for(env: &Env, what: &str, wanted: impl Fn(&InboxStatus) -> bool) {
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        if env.app().statuses.last().is_some_and(&wanted) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("never {what}: {:?}", env.app().statuses.last());
}

fn imported(count: usize) -> impl Fn(&InboxStatus) -> bool {
    move |status| {
        status.state == InboxState::Watching
            && status.recent.len() == count
            && status
                .recent
                .iter()
                .all(|import| import.state == InboxImportState::Imported)
    }
}

/// The folder is checked only once a minute here, so only FSEvents can report the file.
#[test]
fn live_fsevents_report_a_new_file() {
    let mut env = Env::new();
    env.app().statuses.clear();
    let runner = live(&env, Duration::from_secs(60));
    wait_for(&env, "watching", |status| {
        status.state == InboxState::Watching
    });
    std::thread::sleep(Duration::from_millis(500));
    env.put("live.wav", 440.0);
    wait_for(&env, "imported", imported(1));
    env.assert_imported(&["live"]);
    runner.shutdown();
}

#[test]
fn live_the_folder_is_removed_and_comes_back() {
    let mut env = Env::new();
    env.app().statuses.clear();
    let runner = live(&env, Duration::from_secs(1));
    wait_for(&env, "watching", |status| {
        status.state == InboxState::Watching
    });
    fs::remove_dir(&env.inbox).unwrap();
    wait_for(&env, "missing", |status| {
        status.state == InboxState::FolderMissing
    });
    fs::create_dir(&env.inbox).unwrap();
    wait_for(&env, "back", |status| status.state == InboxState::Watching);
    env.put("back.wav", 440.0);
    wait_for(&env, "imported", imported(1));

    let away = env.root.path().join("away");
    fs::rename(&env.inbox, &away).unwrap();
    wait_for(&env, "missing", |status| {
        status.state == InboxState::FolderMissing
    });
    fs::write(away.join("meanwhile.wav"), tone(550.0)).unwrap();
    env.originals.push(tone(550.0));
    fs::rename(&away, &env.inbox).unwrap();
    wait_for(&env, "imported", imported(2));
    env.assert_imported(&["back", "meanwhile"]);
    runner.shutdown();
}

#[test]
fn shutdown_does_not_wait_for_an_import_or_a_missing_key() {
    let mut env = Env::new();
    env.app().statuses.clear();
    env.app().hold_imports = true;
    let runner = live(&env, Duration::from_secs(60));
    env.put("a.wav", 440.0);
    wait_for(&env, "importing", |status| {
        status.state == InboxState::Importing
    });
    let started = Instant::now();
    runner.shutdown();
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(env.store.inbox_interrupted().unwrap().len(), 1);

    env.app().setup_error = Some(AppError::MissingApiKey("none".into()));
    env.app().statuses.clear();
    let runner = live(&env, Duration::from_secs(60));
    wait_for(&env, "waiting", |status| {
        status.state == InboxState::Waiting
    });
    let started = Instant::now();
    runner.shutdown();
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn shutdown_does_not_wait_for_a_long_file_to_be_read() {
    let env = Env::new();
    let big = env.inbox.join("big.wav");
    // Takes no room, and a few seconds to read through.
    fs::File::create(&big).unwrap().set_len(4 << 30).unwrap();
    let runner = live(&env, Duration::from_secs(60));
    std::thread::sleep(Duration::from_millis(700));
    let started = Instant::now();
    runner.shutdown();
    assert!(started.elapsed() < Duration::from_secs(1));
    // Had the hash finished, an import would have been started.
    let read_through = !env.store.inbox_recent().unwrap().is_empty();
    fs::remove_file(&big).unwrap();
    assert!(!read_through, "the file was read through before the stop");
}

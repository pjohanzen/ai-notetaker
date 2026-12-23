//! The vault watcher: takes in meeting files edited, moved or deleted by other apps. Owned by
//! `vault-watcher`.
//!
//! FSEvents through `notify`, our own debounce ([`VAULT_DEBOUNCE_MS`],
//! [`VAULT_DEBOUNCE_MAX_MS`]), and a registry of the app's own writes ([`note_self_write`],
//! [`SELF_WRITE_TTL_MS`]) so they never come back as outside edits. What a changed file means
//! for the index is decided by `Store::sync_vault_file` in `storage/vault_sync.rs`. The rules
//! are in `docs/swarm/phase3.5/PLAN.md` ("Watcher rules").
//!
//! The watcher never starts an embedding. It reports each change to its callback, and the
//! caller (`insights::notes_edited_outside`) never embeds for a Local-Only meeting.
//!
//! [`VAULT_DEBOUNCE_MS`]: crate::contracts::VAULT_DEBOUNCE_MS
//! [`VAULT_DEBOUNCE_MAX_MS`]: crate::contracts::VAULT_DEBOUNCE_MAX_MS
//! [`SELF_WRITE_TTL_MS`]: crate::contracts::SELF_WRITE_TTL_MS

mod debounce;
mod registry;

use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use notify::{RecursiveMode, Watcher};

use crate::{
    contracts::{
        AppError, AppResult, VAULT_DEBOUNCE_MAX_MS, VAULT_DEBOUNCE_MS, VaultMeetingUpdated,
    },
    storage::Store,
};

use debounce::Debouncer;

pub(crate) use registry::canonical_key;
#[cfg(test)]
pub(crate) use registry::is_self_write;

const STOP_JOIN_TIMEOUT: Duration = Duration::from_secs(2);
/// FSEvents reports the two halves of a rename as separate events, a moment apart. Paths due this
/// close together go in one batch, so the new path is seen as a move before the old one is missing.
const BATCH_SLACK: Duration = Duration::from_millis(100);
/// How much of an unknown file reconcile reads to decide whether it is worth reading whole.
const HEAD_BYTES: u64 = 4096;

/// Receives each change the index took in, on the watcher's thread. Must return quickly.
pub type OnVaultUpdate = Arc<dyn Fn(VaultMeetingUpdated) + Send + Sync + 'static>;

/// Records that this app is about to put `bytes` at `path`. Called by `storage/vault.rs` before
/// the file appears there (before the rename), so its event can never arrive first. Cheap, and
/// never fails.
pub fn note_self_write(path: &Path, bytes: &[u8]) {
    registry::record(path, bytes);
}

enum WatcherMsg {
    Notify(notify::Result<notify::Event>),
    Stop,
}

/// Signals completion when the worker thread exits, even on an early return.
struct DoneGuard(mpsc::Sender<()>);

impl Drop for DoneGuard {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

/// Watches one vault folder. Dropping it stops the FSEvents stream and ends its thread.
pub struct VaultWatcher {
    vault_dir: PathBuf,
    events: Option<notify::RecommendedWatcher>,
    stop_tx: Option<mpsc::Sender<WatcherMsg>>,
    stopped: Arc<AtomicBool>,
    done_rx: mpsc::Receiver<()>,
    worker: Option<JoinHandle<()>>,
}

impl VaultWatcher {
    /// Starts watching `vault_dir`, and reconciles every meeting file in it once, in the
    /// background.
    pub fn start(vault_dir: &Path, store: Arc<Store>, on_update: OnVaultUpdate) -> AppResult<Self> {
        if !vault_dir.is_dir() {
            return Err(AppError::VaultMissing(format!(
                "Vault folder does not exist: {}",
                vault_dir.display()
            )));
        }

        let vault_buf = vault_dir.to_path_buf();
        let canon_vault = fs::canonicalize(vault_dir).unwrap_or_else(|_| vault_buf.clone());

        let (tx, rx) = mpsc::channel::<WatcherMsg>();
        let event_tx = tx.clone();
        // Never take a lock or block inside the FSEvents callback: FsEventWatcher::stop spins
        // until its run loop is idle, so blocking here would deadlock retarget and quit.
        let mut events = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let _ = event_tx.send(WatcherMsg::Notify(res));
        })
        .map_err(|err| AppError::Storage(format!("Could not create vault watcher: {err}")))?;

        events
            .watch(vault_dir, RecursiveMode::NonRecursive)
            .map_err(|err| {
                AppError::Storage(format!(
                    "Could not watch vault folder {}: {err}",
                    vault_dir.display()
                ))
            })?;

        let stopped = Arc::new(AtomicBool::new(false));
        let worker_stopped = Arc::clone(&stopped);
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let worker_vault = vault_buf.clone();

        let worker = thread::Builder::new()
            .name("vault-watcher".into())
            .spawn(move || {
                let _guard = DoneGuard(done_tx);
                run_worker(
                    worker_vault,
                    canon_vault,
                    store,
                    on_update,
                    rx,
                    worker_stopped,
                );
            })
            .map_err(|err| {
                AppError::Storage(format!("Could not start vault watcher thread: {err}"))
            })?;

        Ok(Self {
            vault_dir: vault_buf,
            events: Some(events),
            stop_tx: Some(tx),
            stopped,
            done_rx,
            worker: Some(worker),
        })
    }

    pub fn vault_dir(&self) -> &Path {
        &self.vault_dir
    }
}

impl Drop for VaultWatcher {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        // Drop the FSEvents watcher first so no more callbacks can be queued.
        let _ = self.events.take();
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(WatcherMsg::Stop);
        }
        if let Some(handle) = self.worker.take() {
            match self.done_rx.recv_timeout(STOP_JOIN_TIMEOUT) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let _ = handle.join();
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    eprintln!(
                        "vault watcher: worker thread did not stop within {}s; detaching",
                        STOP_JOIN_TIMEOUT.as_secs()
                    );
                }
            }
        }
    }
}

fn run_worker(
    vault_dir: PathBuf,
    canon_vault: PathBuf,
    store: Arc<Store>,
    on_update: OnVaultUpdate,
    rx: mpsc::Receiver<WatcherMsg>,
    stopped: Arc<AtomicBool>,
) {
    let quiet = Duration::from_millis(VAULT_DEBOUNCE_MS);
    let max_wait = Duration::from_millis(VAULT_DEBOUNCE_MAX_MS);
    let mut debouncer = Debouncer::new(quiet, max_wait);
    let mut rescan_pending: Option<(Instant, Instant)> = None;

    // Initial background reconcile on start / retarget.
    if !stopped.load(Ordering::SeqCst) {
        reconcile(&vault_dir, &canon_vault, &store, &on_update, &stopped);
    }

    loop {
        if stopped.load(Ordering::SeqCst) {
            break;
        }

        let rescan_deadline =
            rescan_pending.map(|(first, last)| (last + quiet).min(first + max_wait));
        let next_deadline = match (debouncer.next_deadline(), rescan_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };

        let msg = match next_deadline {
            Some(deadline) => {
                let now = Instant::now();
                if now >= deadline {
                    flush_due(
                        now,
                        &mut debouncer,
                        &mut rescan_pending,
                        quiet,
                        max_wait,
                        &vault_dir,
                        &canon_vault,
                        &store,
                        &on_update,
                        &stopped,
                    );
                    continue;
                }
                match rx.recv_timeout(deadline.saturating_duration_since(now)) {
                    Ok(msg) => Some(msg),
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        flush_due(
                            Instant::now(),
                            &mut debouncer,
                            &mut rescan_pending,
                            quiet,
                            max_wait,
                            &vault_dir,
                            &canon_vault,
                            &store,
                            &on_update,
                            &stopped,
                        );
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            None => match rx.recv() {
                Ok(msg) => Some(msg),
                Err(_) => break,
            },
        };

        match msg {
            Some(WatcherMsg::Stop) => break,
            Some(WatcherMsg::Notify(Ok(event))) => {
                let now = Instant::now();
                if event.need_rescan() {
                    rescan_pending = Some(match rescan_pending {
                        Some((first, _)) => (first, now),
                        None => (now, now),
                    });
                }
                for path in event.paths {
                    if is_eligible_path(&path, &canon_vault) {
                        debouncer.push(path, now);
                    }
                }
            }
            Some(WatcherMsg::Notify(Err(err))) => {
                eprintln!("vault watcher: FSEvents error: {err}");
            }
            None => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn flush_due(
    now: Instant,
    debouncer: &mut Debouncer,
    rescan_pending: &mut Option<(Instant, Instant)>,
    quiet: Duration,
    max_wait: Duration,
    vault_dir: &Path,
    canon_vault: &Path,
    store: &Store,
    on_update: &OnVaultUpdate,
    stopped: &AtomicBool,
) {
    let due_paths = debouncer.take_due(now + BATCH_SLACK);
    if !due_paths.is_empty() {
        process_batch(due_paths, store, on_update, stopped);
    }

    if let Some((first, last)) = *rescan_pending {
        let due = (last + quiet).min(first + max_wait);
        if due <= now {
            *rescan_pending = None;
            if !stopped.load(Ordering::SeqCst) {
                reconcile(vault_dir, canon_vault, store, on_update, stopped);
            }
        }
    }
}

fn is_eligible_path(path: &Path, canon_vault: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if file_name.starts_with('.') {
        return false;
    }
    let is_md = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
    if !is_md {
        return false;
    }

    let Some(parent) = path.parent() else {
        return false;
    };
    let canon_parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    if canon_parent != canon_vault {
        return false;
    }

    match fs::symlink_metadata(path) {
        Ok(meta) => !meta.file_type().is_symlink() && meta.is_file(),
        Err(err) if err.kind() == io::ErrorKind::NotFound => true,
        Err(_) => false,
    }
}

fn process_batch(
    paths: Vec<PathBuf>,
    store: &Store,
    on_update: &OnVaultUpdate,
    stopped: &AtomicBool,
) {
    let mut existing = Vec::new();
    let mut gone = Vec::new();

    for path in paths {
        match fs::symlink_metadata(&path) {
            Ok(meta) => {
                if !meta.file_type().is_symlink() && meta.is_file() {
                    existing.push(path);
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => gone.push(path),
            Err(_) => {}
        }
    }

    // Existing files first so a rename updates `vault_path` before the old path is checked.
    for path in existing {
        if stopped.load(Ordering::SeqCst) {
            return;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        if registry::is_self_write(&path, &bytes) {
            continue;
        }
        match store.sync_vault_file(&path) {
            Ok(Some(update)) => {
                if !stopped.load(Ordering::SeqCst) {
                    (on_update)(update);
                }
            }
            Ok(None) => {}
            Err(err) => eprintln!("vault watcher: sync failed for {}: {err}", path.display()),
        }
    }

    for path in gone {
        if stopped.load(Ordering::SeqCst) {
            return;
        }
        match store.vault_file_missing(&path) {
            Ok(Some(update)) => {
                if !stopped.load(Ordering::SeqCst) {
                    (on_update)(update);
                }
            }
            Ok(None) => {}
            Err(err) => eprintln!(
                "vault watcher: missing check failed for {}: {err}",
                path.display()
            ),
        }
    }
}

/// Syncs every meeting whose file lives in `vault_dir`; if any of those files are gone, scans
/// unknown `.md` files in `vault_dir` to find moves. Reports `Modified` and `Moved`, never
/// `Missing`.
fn reconcile(
    vault_dir: &Path,
    canon_vault: &Path,
    store: &Store,
    on_update: &OnVaultUpdate,
    stopped: &AtomicBool,
) {
    let meetings = match store.list_meetings() {
        Ok(list) => list,
        Err(err) => {
            eprintln!("vault watcher: reconcile could not list meetings: {err}");
            return;
        }
    };

    let mut known_paths = HashSet::new();
    let mut missing_ids = HashSet::new();

    for meeting in meetings {
        if stopped.load(Ordering::SeqCst) {
            return;
        }
        let path = PathBuf::from(&meeting.vault_path);
        let Some(parent) = path.parent() else {
            continue;
        };
        let canon_parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
        if canon_parent != canon_vault {
            continue;
        }

        known_paths.insert(canonical_key(&path));

        match fs::symlink_metadata(&path) {
            Ok(meta) if !meta.file_type().is_symlink() && meta.is_file() => {
                let Ok(bytes) = fs::read(&path) else {
                    continue;
                };
                if registry::is_self_write(&path, &bytes) {
                    continue;
                }
                match store.sync_vault_file(&path) {
                    Ok(Some(update)) => {
                        if !stopped.load(Ordering::SeqCst) {
                            (on_update)(update);
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        eprintln!(
                            "vault watcher: reconcile sync failed for {}: {err}",
                            path.display()
                        );
                    }
                }
            }
            _ => {
                missing_ids.insert(meeting.id);
            }
        }
    }

    if missing_ids.is_empty() || stopped.load(Ordering::SeqCst) {
        return;
    }

    let Ok(entries) = fs::read_dir(vault_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if stopped.load(Ordering::SeqCst) {
            return;
        }
        let path = entry.path();
        if !is_eligible_path(&path, canon_vault) {
            continue;
        }
        if known_paths.contains(&canonical_key(&path)) {
            continue;
        }
        if !head_names_missing_meeting(&path, &missing_ids) {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        if registry::is_self_write(&path, &bytes) {
            continue;
        }
        match store.sync_vault_file(&path) {
            Ok(Some(update)) => {
                if !stopped.load(Ordering::SeqCst) {
                    (on_update)(update);
                }
            }
            Ok(None) => {}
            Err(err) => {
                eprintln!(
                    "vault watcher: reconcile move check failed for {}: {err}",
                    path.display()
                );
            }
        }
    }
}

// A vault can hold thousands of ordinary notes, so a file is read whole only when its first 4 KiB
// hold an `id:` line naming a missing meeting. Only such a file can be a move: sync_vault_file
// finds a moved file by its frontmatter id. That test costs the same 4 KiB read as looking for
// "notetaker", but also skips the other meeting files and every note that merely mentions the app,
// and `id` is the first key the app writes, so it sits before the raw marker however long the
// frontmatter grows. Quotes an editor may add around the value are allowed.
fn head_names_missing_meeting(path: &Path, missing_ids: &HashSet<String>) -> bool {
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let mut head = Vec::new();
    if file.take(HEAD_BYTES).read_to_end(&mut head).is_err() {
        return false;
    }
    String::from_utf8_lossy(&head).lines().any(|line| {
        line.strip_prefix("id:").is_some_and(|value| {
            let value = value.trim().trim_matches(|c| c == '"' || c == '\'');
            missing_ids.contains(value)
        })
    })
}

/// Managed state: the watcher for the vault folder in Settings, if there is one.
pub struct VaultWatch {
    store: Arc<Store>,
    on_update: OnVaultUpdate,
    current: Mutex<Option<VaultWatcher>>,
}

impl VaultWatch {
    pub fn new(store: Arc<Store>, on_update: OnVaultUpdate) -> Self {
        Self {
            store,
            on_update,
            current: Mutex::new(None),
        }
    }

    /// Watches `vault_dir`, or nothing for `None`. A no-op when that folder is already watched.
    /// The old folder's stream stops before the new one starts.
    pub fn retarget(&self, vault_dir: Option<&Path>) -> AppResult<()> {
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if current.as_ref().map(VaultWatcher::vault_dir) == vault_dir {
            return Ok(());
        }
        *current = None;
        if let Some(dir) = vault_dir {
            *current = Some(VaultWatcher::start(
                dir,
                Arc::clone(&self.store),
                Arc::clone(&self.on_update),
            )?);
        }
        Ok(())
    }

    /// Stops watching. From `RunEvent::Exit`.
    pub fn stop(&self) {
        let _ = self
            .current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::{Arc, mpsc},
        time::{Duration, Instant},
    };

    use tempfile::TempDir;

    use super::*;
    use crate::contracts::{MeetingStatus, Settings, VaultChange};

    fn make_store(root: &Path, vault_dir: &Path) -> Arc<Store> {
        let db_path = root.join("data").join("notetaker.sqlite3");
        let audio_dir = root.join("audio");
        fs::create_dir_all(&audio_dir).unwrap();
        fs::create_dir_all(vault_dir).unwrap();
        let store = Store::open(&db_path, &audio_dir).unwrap();
        store
            .save_settings(&Settings {
                vault_path: Some(vault_dir.to_string_lossy().into_owned()),
                ..Settings::default()
            })
            .unwrap();
        Arc::new(store)
    }

    fn rewrite_atomically(path: &Path, content: &str) {
        let tmp = path.with_extension("md.outside-tmp");
        fs::write(&tmp, content).unwrap();
        fs::rename(&tmp, path).unwrap();
    }

    #[test]
    fn live_fsevents_outside_rewrite_self_write_suppression_and_stop() {
        let root = TempDir::new().unwrap();
        let vault_dir = root.path().join("vault");
        let store = make_store(root.path(), &vault_dir);

        let meeting = store
            .create_meeting(Some("Live FSEvents"), MeetingStatus::Ready)
            .unwrap();
        let path = PathBuf::from(&meeting.vault_path);

        let (tx, rx) = mpsc::channel::<VaultMeetingUpdated>();
        let on_update: OnVaultUpdate = Arc::new(move |update| {
            let _ = tx.send(update);
        });

        let watcher = VaultWatcher::start(&vault_dir, Arc::clone(&store), on_update).unwrap();

        // Rewrite as another app would (temp file + rename).
        let orig = fs::read_to_string(&path).unwrap();
        let edited = orig.replace(
            "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
            "<!-- notetaker:raw:start -->\n- live outside edit\n<!-- notetaker:raw:end -->",
        );
        let started = Instant::now();
        rewrite_atomically(&path, &edited);

        let update = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("expected Modified event from live FSEvents within 5s");
        let elapsed_ms = started.elapsed().as_millis();
        eprintln!("live FSEvents outside edit delivered in {elapsed_ms} ms");

        assert_eq!(update.meeting_id, meeting.id);
        assert_eq!(update.change, VaultChange::Modified);
        assert!(update.raw_changed);

        // No duplicate event for the same edit.
        assert!(
            rx.recv_timeout(Duration::from_millis(800)).is_err(),
            "unexpected duplicate event"
        );

        // A write through the Store must be suppressed.
        store
            .save_raw_notes(&meeting.id, "- written by app itself", &[])
            .unwrap();
        assert!(
            rx.recv_timeout(Duration::from_secs(2)).is_err(),
            "self-write should not trigger a callback within 2s"
        );

        // Stop the watcher; subsequent outside edits must produce no callback.
        let stop_started = Instant::now();
        drop(watcher);
        assert!(stop_started.elapsed() < Duration::from_secs(2));

        let after_stop = fs::read_to_string(&path)
            .unwrap()
            .replace("- written by app itself", "- edit after stop");
        rewrite_atomically(&path, &after_stop);
        assert!(
            rx.recv_timeout(Duration::from_millis(1_200)).is_err(),
            "no callback should arrive after stop"
        );
    }

    const EMPTY_RAW: &str = "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->";

    fn with_raw(text: &str, raw: &str) -> String {
        text.replace(
            EMPTY_RAW,
            &format!("<!-- notetaker:raw:start -->\n{raw}\n<!-- notetaker:raw:end -->"),
        )
    }

    fn collector() -> (OnVaultUpdate, mpsc::Receiver<VaultMeetingUpdated>) {
        let (tx, rx) = mpsc::channel::<VaultMeetingUpdated>();
        let on_update: OnVaultUpdate = Arc::new(move |update| {
            let _ = tx.send(update);
        });
        (on_update, rx)
    }

    /// Everything that arrives until nothing has for `quiet`.
    fn drain(
        rx: &mpsc::Receiver<VaultMeetingUpdated>,
        quiet: Duration,
    ) -> Vec<VaultMeetingUpdated> {
        let mut updates = Vec::new();
        while let Ok(update) = rx.recv_timeout(quiet) {
            updates.push(update);
        }
        updates
    }

    /// The start reconcile runs first and the FSEvents stream only reports what follows its start.
    fn let_the_watcher_settle() {
        std::thread::sleep(Duration::from_millis(300));
    }

    #[test]
    fn reconcile_reads_whole_only_files_naming_a_missing_meeting() {
        let root = TempDir::new().unwrap();
        let vault_dir = root.path().join("vault");
        let store = make_store(root.path(), &vault_dir);
        let moved = store
            .create_meeting(Some("Moved Away"), MeetingStatus::Ready)
            .unwrap();
        let stays = store
            .create_meeting(Some("Stays Put"), MeetingStatus::Ready)
            .unwrap();

        // Ordinary notes beside the meeting files.
        let shopping = vault_dir.join("Shopping.md");
        fs::write(&shopping, "- eggs\n- milk\n").unwrap();
        let about = vault_dir.join("About notetaker.md");
        fs::write(
            &about,
            format!("---\ntags: [tools]\n---\nI take notes with notetaker.\n{EMPTY_RAW}\n"),
        )
        .unwrap();
        let long = vault_dir.join("Long note.md");
        fs::write(
            &long,
            format!(
                "---\ntags: [long]\n---\n{}\nid: {}\n",
                "x".repeat(5_000),
                moved.id
            ),
        )
        .unwrap();
        let renamed = vault_dir.join("Moved by Finder.md");
        fs::rename(&moved.vault_path, &renamed).unwrap();

        let missing = HashSet::from([moved.id.clone()]);
        assert!(head_names_missing_meeting(&renamed, &missing));
        assert!(!head_names_missing_meeting(&shopping, &missing));
        assert!(!head_names_missing_meeting(&about, &missing));
        // The id is there, but past the first 4 KiB.
        assert!(!head_names_missing_meeting(&long, &missing));
        assert!(!head_names_missing_meeting(
            Path::new(&stays.vault_path),
            &missing
        ));
        let quoted = vault_dir.join("Quoted.md");
        fs::write(&quoted, format!("---\nid: \"{}\"\n---\n", moved.id)).unwrap();
        assert!(head_names_missing_meeting(&quoted, &missing));
        fs::remove_file(&quoted).unwrap();

        let updates = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&updates);
        let on_update: OnVaultUpdate = Arc::new(move |update| {
            sink.lock().unwrap().push(update);
        });
        let canon_vault = fs::canonicalize(&vault_dir).unwrap();
        reconcile(
            &vault_dir,
            &canon_vault,
            &store,
            &on_update,
            &AtomicBool::new(false),
        );

        let updates = updates.lock().unwrap();
        assert_eq!(updates.len(), 1, "{updates:?}");
        assert_eq!(updates[0].meeting_id, moved.id);
        assert_eq!(updates[0].change, VaultChange::Moved);
        assert_eq!(updates[0].meeting.vault_path, renamed.to_string_lossy());
        assert_eq!(fs::read_to_string(&shopping).unwrap(), "- eggs\n- milk\n");
    }

    #[test]
    fn live_burst_of_rewrites_ends_in_one_or_two_updates_with_the_final_text() {
        let root = TempDir::new().unwrap();
        let vault_dir = root.path().join("vault");
        let store = make_store(root.path(), &vault_dir);
        let meeting = store
            .create_meeting(Some("Burst"), MeetingStatus::Ready)
            .unwrap();
        let path = PathBuf::from(&meeting.vault_path);
        let orig = fs::read_to_string(&path).unwrap();
        let (on_update, rx) = collector();
        let watcher = VaultWatcher::start(&vault_dir, Arc::clone(&store), on_update).unwrap();
        let_the_watcher_settle();

        let started = Instant::now();
        for i in 0..50 {
            let line = if i == 49 {
                "- final pelican".to_string()
            } else {
                format!("- draft {i}")
            };
            rewrite_atomically(&path, &with_raw(&orig, &line));
            std::thread::sleep(Duration::from_millis(20));
        }
        let burst = started.elapsed();
        let burst_done = Instant::now();
        let first = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("expected an update after the burst");
        eprintln!(
            "live burst: 50 rewrites in {} ms, first update {} ms after the last",
            burst.as_millis(),
            burst_done.elapsed().as_millis()
        );
        let mut updates = vec![first];
        updates.extend(drain(&rx, Duration::from_millis(1_500)));

        assert!(
            (1..=2).contains(&updates.len()),
            "expected one or two updates, got {}",
            updates.len()
        );
        assert!(
            updates
                .iter()
                .all(|u| u.change == VaultChange::Modified && u.raw_changed)
        );
        assert_eq!(store.search("pelican", 10).unwrap().len(), 1);
        assert!(store.search("draft", 10).unwrap().is_empty());
        drop(watcher);
    }

    #[test]
    fn live_rename_is_one_moved_and_no_missing() {
        let root = TempDir::new().unwrap();
        let vault_dir = root.path().join("vault");
        let store = make_store(root.path(), &vault_dir);
        let meeting = store
            .create_meeting(Some("Rename Me"), MeetingStatus::Ready)
            .unwrap();
        let (on_update, rx) = collector();
        let watcher = VaultWatcher::start(&vault_dir, Arc::clone(&store), on_update).unwrap();
        let_the_watcher_settle();

        let renamed = vault_dir.join("Renamed in Finder.md");
        let started = Instant::now();
        fs::rename(&meeting.vault_path, &renamed).unwrap();
        let update = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("expected Moved within 5s");
        eprintln!(
            "live rename delivered in {} ms",
            started.elapsed().as_millis()
        );
        assert_eq!(update.meeting_id, meeting.id);
        assert_eq!(update.change, VaultChange::Moved);
        assert_eq!(update.meeting.vault_path, renamed.to_string_lossy());
        let rest = drain(&rx, Duration::from_millis(1_500));
        assert!(rest.is_empty(), "unexpected after the move: {rest:?}");
        drop(watcher);
    }

    #[test]
    fn live_delete_is_one_missing() {
        let root = TempDir::new().unwrap();
        let vault_dir = root.path().join("vault");
        let store = make_store(root.path(), &vault_dir);
        let meeting = store
            .create_meeting(Some("Delete Me"), MeetingStatus::Ready)
            .unwrap();
        let (on_update, rx) = collector();
        let watcher = VaultWatcher::start(&vault_dir, Arc::clone(&store), on_update).unwrap();
        let_the_watcher_settle();

        let started = Instant::now();
        fs::remove_file(&meeting.vault_path).unwrap();
        let update = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("expected Missing within 5s");
        eprintln!(
            "live delete delivered in {} ms",
            started.elapsed().as_millis()
        );
        assert_eq!(update.meeting_id, meeting.id);
        assert_eq!(update.change, VaultChange::Missing);
        let rest = drain(&rx, Duration::from_millis(1_500));
        assert!(rest.is_empty(), "unexpected after the delete: {rest:?}");
        assert_eq!(store.list_meetings().unwrap().len(), 1);
        drop(watcher);
    }

    #[test]
    fn retarget_switches_folders_and_stop_returns_within_bound() {
        let root = TempDir::new().unwrap();
        let vault_a = root.path().join("vault_a");
        let vault_b = root.path().join("vault_b");
        fs::create_dir_all(&vault_b).unwrap();
        let store = make_store(root.path(), &vault_a);

        let meeting_a = store
            .create_meeting(Some("Vault A"), MeetingStatus::Ready)
            .unwrap();

        let (tx, rx) = mpsc::channel::<VaultMeetingUpdated>();
        let watch = VaultWatch::new(
            Arc::clone(&store),
            Arc::new(move |u| {
                let _ = tx.send(u);
            }),
        );

        watch.retarget(Some(&vault_a)).unwrap();
        // Retargeting to the same folder is a no-op.
        watch.retarget(Some(&vault_a)).unwrap();

        // Retarget to vault_b and back to vault_a.
        watch.retarget(Some(&vault_b)).unwrap();
        watch.retarget(Some(&vault_a)).unwrap();

        // Confirm vault_a is still actively watched after retargeting back.
        let path_a = PathBuf::from(&meeting_a.vault_path);
        let edited = fs::read_to_string(&path_a).unwrap().replace(
            "<!-- notetaker:raw:start -->\n<!-- notetaker:raw:end -->",
            "<!-- notetaker:raw:start -->\n- after retarget\n<!-- notetaker:raw:end -->",
        );
        rewrite_atomically(&path_a, &edited);

        let update = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("expected update after retargeting back to vault_a");
        assert_eq!(update.meeting_id, meeting_a.id);
        assert_eq!(update.change, VaultChange::Modified);

        // Retarget to None and call stop; both must complete well within the 2s bound.
        let started = Instant::now();
        watch.retarget(None).unwrap();
        watch.stop();
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}

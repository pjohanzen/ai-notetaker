//! The vault watcher: takes in meeting files edited, moved or deleted by other apps. Owned by
//! `vault-watcher`.
//!
//! FSEvents through `notify`, our own debounce ([`VAULT_DEBOUNCE_MS`],
//! [`VAULT_DEBOUNCE_MAX_MS`]), and a registry of the app's own writes ([`note_self_write`],
//! [`SELF_WRITE_TTL_MS`]) so they never come back as outside edits. What a changed file means
//! for the index is decided by `Store::sync_vault_file` in `storage/vault_sync.rs`. The rules
//! are in `docs/swarm/phase3.5/PLAN.md` ("Watcher rules").
//!
//! Phase 4 (`docs/swarm/phase4/1-hardening.md`): the folders below the vault are watched too.
//! Finder reports a renamed folder rather than the files in it, so an event for a folder looks at
//! the meetings below it. The whole vault is walked only at start, when it comes back and when
//! FSEvents lost events, and then only for a meeting whose file is missing. A vault folder that
//! goes away is looked for every [`VAULT_CHECK_MS`]; meanwhile nothing is reported or written.
//!
//! The watcher never starts an embedding. It reports each change to its callback, and the
//! caller (`insights::notes_edited_outside`) never embeds for a Local-Only meeting.
//!
//! [`VAULT_DEBOUNCE_MS`]: crate::contracts::VAULT_DEBOUNCE_MS
//! [`VAULT_DEBOUNCE_MAX_MS`]: crate::contracts::VAULT_DEBOUNCE_MAX_MS
//! [`SELF_WRITE_TTL_MS`]: crate::contracts::SELF_WRITE_TTL_MS
//! [`VAULT_CHECK_MS`]: crate::contracts::VAULT_CHECK_MS

mod debounce;
#[cfg(test)]
mod phase4_tests;
#[cfg(test)]
mod qa4_tests;
#[cfg(test)]
mod qa_tests;
mod registry;

use std::{
    collections::HashSet,
    fs,
    io::{self, Read},
    os::macos::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use notify::{
    EventKind, RecursiveMode, Watcher,
    event::{CreateKind, ModifyKind, RemoveKind},
};

use crate::{
    contracts::{
        AppError, AppResult, Meeting, SPACE_MAX_DEPTH, VAULT_CHECK_MS, VAULT_DEBOUNCE_MAX_MS,
        VAULT_DEBOUNCE_MS, VaultChange, VaultMeetingUpdated, VaultState, VaultStatus,
    },
    storage::{Store, spaces::space_of_file},
};

use debounce::Debouncer;

#[cfg(test)]
pub(crate) use registry::is_self_write;
pub(crate) use registry::{canonical_key, forget as forget_self_writes};

const STOP_JOIN_TIMEOUT: Duration = Duration::from_secs(2);
/// FSEvents reports the two halves of a rename as separate events, a moment apart. Paths due this
/// close together go in one batch, so the new path is seen as a move before the old one is missing.
const BATCH_SLACK: Duration = Duration::from_millis(100);
/// How much of an unknown file reconcile reads to decide whether it is worth reading whole.
const HEAD_BYTES: u64 = 4096;
/// The `st_flags` bit of a file that is only in iCloud. Opening such a file downloads it, so the
/// watcher never does.
const SF_DATALESS: u32 = 0x4000_0000;

/// Receives each change the index took in, on the watcher's thread. Must return quickly.
pub type OnVaultUpdate = Arc<dyn Fn(VaultMeetingUpdated) + Send + Sync + 'static>;

/// What the watcher noticed about the vault itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultSignal {
    /// The folder went away or came back.
    Status(VaultStatus),
    /// A folder below it was made, renamed, moved or removed by another app.
    FoldersChanged,
}

/// Receives each signal, on the watcher's thread. Must return quickly.
pub type OnVaultSignal = Arc<dyn Fn(VaultSignal) + Send + Sync + 'static>;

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

/// Watches one vault folder and everything below it, also across the folder going away and coming
/// back. Dropping it stops the FSEvents stream and ends its thread.
pub struct VaultWatcher {
    vault_dir: PathBuf,
    /// Set while the folder is gone.
    missing: Arc<AtomicBool>,
    stop_tx: Option<mpsc::Sender<WatcherMsg>>,
    stopped: Arc<AtomicBool>,
    done_rx: mpsc::Receiver<()>,
    worker: Option<JoinHandle<()>>,
}

impl VaultWatcher {
    /// Starts watching `vault_dir`, and reconciles every meeting file in it once, in the
    /// background. A folder that is not there is waited for.
    #[cfg(test)] // The app starts it through `VaultWatch`, which also wants the signals.
    pub fn start(vault_dir: &Path, store: Arc<Store>, on_update: OnVaultUpdate) -> AppResult<Self> {
        let check_every = Duration::from_millis(VAULT_CHECK_MS);
        Self::start_with(
            vault_dir,
            store,
            on_update,
            Arc::new(|_| {}),
            check_every,
            false,
        )
    }

    /// `announce` sends `Watching` once the folder has been reconciled, for a window that was last
    /// told the vault is missing.
    fn start_with(
        vault_dir: &Path,
        store: Arc<Store>,
        on_update: OnVaultUpdate,
        on_signal: OnVaultSignal,
        check_every: Duration,
        announce: bool,
    ) -> AppResult<Self> {
        let (tx, rx) = mpsc::channel::<WatcherMsg>();
        let stopped = Arc::new(AtomicBool::new(false));
        let missing = Arc::new(AtomicBool::new(false));
        let mut job = Worker::new(vault_dir, store, on_update, tx.clone());
        job.on_signal = on_signal;
        job.stopped = Arc::clone(&stopped);
        job.missing = Arc::clone(&missing);
        job.check_every = check_every;
        // Here rather than on the thread: from the moment this returns, edits are seen.
        missing.store(!job.attach(), Ordering::SeqCst);

        let (done_tx, done_rx) = mpsc::channel::<()>();
        let worker = thread::Builder::new()
            .name("vault-watcher".into())
            .spawn(move || {
                let _guard = DoneGuard(done_tx);
                job.run(&rx, announce);
            })
            .map_err(|err| {
                AppError::Storage(format!("Could not start vault watcher thread: {err}"))
            })?;

        Ok(Self {
            vault_dir: vault_dir.to_path_buf(),
            missing,
            stop_tx: Some(tx),
            stopped,
            done_rx,
            worker: Some(worker),
        })
    }

    pub fn vault_dir(&self) -> &Path {
        &self.vault_dir
    }

    fn is_missing(&self) -> bool {
        self.missing.load(Ordering::SeqCst)
    }
}

impl Drop for VaultWatcher {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(WatcherMsg::Stop);
        }
        // The thread owns the FSEvents stream and stops it on its way out.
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

/// The folder at `dir`, following a symlink: which one it is, and its path as FSEvents reports it.
fn folder_at(dir: &Path) -> Option<((u64, u64), PathBuf)> {
    let meta = fs::metadata(dir).ok().filter(fs::Metadata::is_dir)?;
    let canon = fs::canonicalize(dir).ok()?;
    Some(((meta.st_dev(), meta.st_ino()), canon))
}

/// Everything the watcher's thread does.
struct Worker {
    vault_dir: PathBuf,
    canon_vault: PathBuf,
    /// Device and inode of the folder the stream was started on.
    identity: (u64, u64),
    /// `None` while the folder is gone.
    stream: Option<notify::RecommendedWatcher>,
    events_tx: mpsc::Sender<WatcherMsg>,
    /// Folders seen below the vault. Once one is gone, nothing else says it was a folder.
    known_folders: HashSet<PathBuf>,
    store: Arc<Store>,
    on_update: OnVaultUpdate,
    on_signal: OnVaultSignal,
    missing: Arc<AtomicBool>,
    stopped: Arc<AtomicBool>,
    check_every: Duration,
}

impl Worker {
    fn new(
        vault_dir: &Path,
        store: Arc<Store>,
        on_update: OnVaultUpdate,
        events_tx: mpsc::Sender<WatcherMsg>,
    ) -> Self {
        Self {
            vault_dir: vault_dir.to_path_buf(),
            canon_vault: vault_dir.to_path_buf(),
            identity: (0, 0),
            stream: None,
            events_tx,
            known_folders: HashSet::new(),
            store,
            on_update,
            on_signal: Arc::new(|_| {}),
            missing: Arc::default(),
            stopped: Arc::default(),
            check_every: Duration::from_millis(VAULT_CHECK_MS),
        }
    }

    /// Starts a stream on the folder, when it is there.
    fn attach(&mut self) -> bool {
        let Some((identity, canon_vault)) = folder_at(&self.vault_dir) else {
            return false;
        };
        let tx = self.events_tx.clone();
        // Never take a lock or block inside the FSEvents callback: FsEventWatcher::stop spins
        // until its run loop is idle, so blocking here would deadlock retarget and quit.
        let stream = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let _ = tx.send(WatcherMsg::Notify(res));
        })
        .and_then(|mut stream| {
            stream.watch(&self.vault_dir, RecursiveMode::Recursive)?;
            Ok(stream)
        });
        match stream {
            Ok(stream) => {
                self.stream = Some(stream);
                self.identity = identity;
                self.canon_vault = canon_vault;
                true
            }
            Err(err) => {
                eprintln!(
                    "vault watcher: could not watch {}: {err}",
                    self.vault_dir.display()
                );
                false
            }
        }
    }

    /// Whether the folder the stream was started on is still at its path.
    fn folder_is_there(&self) -> bool {
        folder_at(&self.vault_dir)
            .is_some_and(|(identity, canon)| identity == self.identity && canon == self.canon_vault)
    }

    fn signal(&self, signal: VaultSignal) {
        if !self.is_stopped() {
            (self.on_signal)(signal);
        }
    }

    fn signal_status(&self, state: VaultState) {
        self.signal(VaultSignal::Status(VaultStatus { state }));
    }

    fn run(mut self, rx: &mpsc::Receiver<WatcherMsg>, announce: bool) {
        let quiet = Duration::from_millis(VAULT_DEBOUNCE_MS);
        let max_wait = Duration::from_millis(VAULT_DEBOUNCE_MAX_MS);
        let mut debouncer = Debouncer::new(quiet, max_wait);
        // FSEvents dropped events: look at the whole folder, once it is quiet.
        let mut rescan: Option<(Instant, Instant)> = None;

        if self.stream.is_some() {
            // Catches up with edits made while nothing was watching.
            self.reconcile();
            if announce {
                self.signal_status(VaultState::Watching);
            }
        } else {
            self.signal_status(VaultState::Missing);
        }
        let mut next_check = Instant::now() + self.check_every;

        while !self.is_stopped() {
            let rescan_due = rescan.map(|(first, last)| (last + quiet).min(first + max_wait));
            let deadline = [debouncer.next_deadline(), rescan_due]
                .into_iter()
                .flatten()
                .fold(next_check, Instant::min);
            let received = match rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(msg) => Some(msg),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            };

            let now = Instant::now();
            let mut vault_named = false;
            match received {
                Some(WatcherMsg::Stop) => return,
                Some(WatcherMsg::Notify(Ok(event))) if self.stream.is_some() => {
                    if event.need_rescan() {
                        rescan = Some((rescan.map_or(now, |(first, _)| first), now));
                    }
                    for path in event.paths {
                        if path == self.canon_vault || path == self.vault_dir {
                            vault_named = true;
                        } else if self.concerns_us(&path, event.kind) {
                            debouncer.push(path, now);
                        }
                    }
                }
                // Left over from a stream on a folder that is gone.
                Some(WatcherMsg::Notify(Ok(_))) | None => {}
                Some(WatcherMsg::Notify(Err(err))) => {
                    eprintln!("vault watcher: FSEvents error: {err}");
                }
            }

            // Also after an event, or a steady stream of them would hold back what is due.
            let batch_due = debouncer.next_deadline().is_some_and(|due| due <= now);
            let rescan_now = rescan_due.is_some_and(|due| due <= now);
            let check_due = next_check <= now;
            if self.stream.is_some() {
                if !(vault_named || batch_due || rescan_now || check_due) {
                    continue;
                }
                // Before anything is made of the events: with the folder gone, every file in it
                // looks deleted.
                if !self.folder_is_there() {
                    self.stream = None;
                    debouncer = Debouncer::new(quiet, max_wait);
                    rescan = None;
                    self.missing.store(true, Ordering::SeqCst);
                    self.signal_status(VaultState::Missing);
                    next_check = now + self.check_every;
                    continue;
                }
                if check_due {
                    next_check = now + self.check_every;
                }
                if batch_due {
                    self.process_batch(debouncer.take_due(now + BATCH_SLACK));
                }
                if rescan_now {
                    rescan = None;
                    self.reconcile();
                }
            } else if check_due {
                // The new stream first, so nothing falls between it and the reconcile.
                if self.attach() {
                    self.reconcile();
                    self.missing.store(false, Ordering::SeqCst);
                    self.signal_status(VaultState::Watching);
                }
                next_check = Instant::now() + self.check_every;
            }
        }
    }

    fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Whether an event path is worth a place in the batch: a meeting file, or something that is or
    /// was a visible folder.
    fn concerns_us(&mut self, path: &Path, kind: EventKind) -> bool {
        if is_eligible_path(path, &self.vault_dir, &self.canon_vault) {
            return true;
        }
        // A folder's own attributes changing moves nothing.
        let structural = !matches!(
            kind,
            EventKind::Access(_) | EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Metadata(_))
        );
        // `None` behind a hidden folder or a symlink, or too deep.
        if !structural
            || space_of_file(&self.vault_dir, &self.canon_vault, &path.join("_")).is_none()
        {
            return false;
        }
        if matches!(
            kind,
            EventKind::Create(CreateKind::Folder) | EventKind::Remove(RemoveKind::Folder)
        ) {
            self.known_folders.insert(path.to_path_buf());
        }
        match fs::symlink_metadata(path) {
            Ok(meta) => meta.is_dir(),
            Err(err) => err.kind() == io::ErrorKind::NotFound,
        }
    }

    fn report(&self, update: VaultMeetingUpdated) {
        // Nothing is reported once the watcher is told to stop.
        if !self.is_stopped() {
            (self.on_update)(update);
        }
    }

    /// Brings the index in step with a file. The meeting's id when the file had moved.
    fn take_in(&self, path: &Path) -> Option<String> {
        if fs::symlink_metadata(path).is_ok_and(|meta| is_dataless(&meta)) {
            return None;
        }
        match self.store.sync_vault_file(path) {
            Ok(Some(update)) => {
                let moved =
                    (update.change == VaultChange::Moved).then(|| update.meeting_id.clone());
                self.report(update);
                moved
            }
            Ok(None) => None,
            Err(err) => {
                eprintln!("vault watcher: {}: {err}", path.display());
                None
            }
        }
    }

    /// Takes in a file unless it still holds what this app wrote there.
    fn sync(&self, path: &Path) {
        if fs::symlink_metadata(path).map_or(true, |meta| is_dataless(&meta)) {
            return;
        }
        let Ok(bytes) = fs::read(path) else {
            return;
        };
        if !registry::is_self_write(path, &bytes) {
            self.take_in(path);
        }
    }

    fn report_missing(&self, path: &Path) {
        match self.store.vault_file_missing(path) {
            // Looked at again: the whole vault may have gone while the batch ran.
            Ok(Some(update)) if self.folder_is_there() => self.report(update),
            Ok(_) => {}
            Err(err) => eprintln!("vault watcher: {}: {err}", path.display()),
        }
    }

    fn process_batch(&mut self, paths: Vec<PathBuf>) {
        let mut folders = Vec::new();
        let mut gone = Vec::new();

        // Existing files first so a rename updates `vault_path` before the old path is checked.
        for path in paths {
            if self.is_stopped() {
                return;
            }
            match fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_file() && is_markdown(&path) => self.sync(&path),
                Ok(meta) if meta.is_dir() => folders.push(path),
                Err(err) if err.kind() == io::ErrorKind::NotFound => gone.push(path),
                _ => {}
            }
        }
        if folders.is_empty() && gone.is_empty() {
            return;
        }

        // Sets, not searches: a batch can name thousands of notes that are no meeting's.
        let meetings = self.meetings();
        let files: HashSet<PathBuf> = meetings
            .iter()
            .filter_map(|meeting| self.folded(Path::new(&meeting.vault_path)))
            .collect();
        let holding: HashSet<&Path> = files
            .iter()
            .flat_map(|file| file.ancestors().skip(1))
            .collect();
        let gone_folders: HashSet<&Path> = gone
            .iter()
            .map(PathBuf::as_path)
            .filter(|path| {
                self.known_folders.contains(*path)
                    || self
                        .folded(path)
                        .is_some_and(|folder| holding.contains(folder.as_path()))
            })
            .collect();
        if !folders.is_empty() || !gone_folders.is_empty() {
            self.folders_changed(&folders, &gone_folders, &meetings);
        }

        for path in &gone {
            if self.is_stopped() {
                return;
            }
            // What was inside a folder that went has been reported with it.
            let with_folder = path
                .ancestors()
                .skip(1)
                .any(|folder| gone_folders.contains(folder));
            if !with_folder && self.folded(path).is_some_and(|file| files.contains(&file)) {
                self.report_missing(path);
            }
        }
    }

    /// Folders appeared, or went. The meetings below them are looked at, and missing ones are
    /// looked for below those that are there, and only there.
    fn folders_changed(&mut self, there: &[PathBuf], gone: &HashSet<&Path>, meetings: &[Meeting]) {
        self.known_folders
            .retain(|known| !known.ancestors().any(|folder| gone.contains(folder)));
        self.known_folders.extend(there.iter().cloned());
        let changed: HashSet<PathBuf> = there
            .iter()
            .map(PathBuf::as_path)
            .chain(gone.iter().copied())
            .filter_map(|folder| self.folded(folder))
            .collect();

        let mut known = HashSet::new();
        let mut missing = HashSet::new();
        for meeting in meetings {
            if self.is_stopped() {
                return;
            }
            let path = Path::new(&meeting.vault_path);
            if !is_file(path) {
                missing.insert(meeting.id.clone());
                continue;
            }
            known.insert(canonical_key(path));
            // A folder renamed only in its spelling still answers to the old one.
            if self.is_inside(meeting, &changed) {
                self.take_in(path);
            }
        }
        if !missing.is_empty() {
            for folder in there {
                if let Some(space) =
                    space_of_file(&self.vault_dir, &self.canon_vault, &folder.join("_"))
                {
                    self.walk(folder, space.parts().count(), &mut missing, &known);
                }
            }
        }
        for meeting in self.meetings() {
            if self.is_stopped() {
                return;
            }
            let path = Path::new(&meeting.vault_path);
            if self.is_inside(&meeting, &changed) && !is_file(path) {
                self.report_missing(path);
            }
        }
        // Last, so whoever reads the folders again sees the meetings where they are now.
        self.signal(VaultSignal::FoldersChanged);
    }

    /// The meetings whose file belongs in this vault folder, at any depth.
    fn meetings(&self) -> Vec<Meeting> {
        match self.store.list_meetings() {
            Ok(meetings) => meetings
                .into_iter()
                .filter(|meeting| self.relative(Path::new(&meeting.vault_path)).is_some())
                .collect(),
            Err(err) => {
                eprintln!("vault watcher: could not list meetings: {err}");
                Vec::new()
            }
        }
    }

    /// A path below the vault, as parts after it.
    fn relative(&self, path: &Path) -> Option<PathBuf> {
        let below = [&self.vault_dir, &self.canon_vault]
            .into_iter()
            .find_map(|base| path.strip_prefix(base).ok().map(Path::to_path_buf));
        // A row written with another spelling of the vault folder.
        below.or_else(|| {
            let key = canonical_key(path);
            key.strip_prefix(&self.canon_vault)
                .ok()
                .map(Path::to_path_buf)
        })
    }

    /// A path below the vault, without regard to case, as the file system has it. This only picks
    /// what to look at again.
    fn folded(&self, path: &Path) -> Option<PathBuf> {
        self.relative(path)
            .map(|path| PathBuf::from(path.to_string_lossy().to_lowercase()))
    }

    /// Whether the meeting's file is below one of `folders`, as `folded` gives them.
    fn is_inside(&self, meeting: &Meeting, folders: &HashSet<PathBuf>) -> bool {
        self.folded(Path::new(&meeting.vault_path))
            .is_some_and(|file| {
                file.ancestors()
                    .skip(1)
                    .any(|folder| folders.contains(folder))
            })
    }

    /// Syncs every meeting whose file lives below the vault folder; if any of those files are gone,
    /// looks for them among the unknown `.md` files there. Reports `Modified` and `Moved`, never
    /// `Missing`.
    fn reconcile(&mut self) {
        // The folders a list of Spaces shows: the first level, and those that hold a meeting.
        if let Ok(entries) = fs::read_dir(&self.canon_vault) {
            self.known_folders.extend(
                entries
                    .flatten()
                    .filter(|entry| !is_hidden(&entry.file_name()))
                    .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
                    .map(|entry| entry.path()),
            );
        }

        let mut known = HashSet::new();
        let mut missing = HashSet::new();
        for meeting in self.meetings() {
            if self.is_stopped() {
                return;
            }
            let path = PathBuf::from(&meeting.vault_path);
            if let Some(relative) = self.relative(&path) {
                let folders = relative.ancestors().skip(1);
                self.known_folders.extend(
                    folders
                        .filter(|folder| !folder.as_os_str().is_empty())
                        .map(|folder| self.canon_vault.join(folder)),
                );
            }
            if is_file(&path) {
                known.insert(canonical_key(&path));
                self.sync(&path);
            } else {
                missing.insert(meeting.id);
            }
        }
        if !missing.is_empty() {
            let root = self.canon_vault.clone();
            self.walk(&root, 0, &mut missing, &known);
        }
    }

    /// Looks below `folder`, `depth` folders down from the vault, for the files of the `missing`
    /// meetings. Hidden folders and symlinks are not entered.
    fn walk(
        &mut self,
        folder: &Path,
        depth: usize,
        missing: &mut HashSet<String>,
        known: &HashSet<PathBuf>,
    ) {
        let Ok(entries) = fs::read_dir(folder) else {
            return;
        };
        for entry in entries.flatten() {
            if self.is_stopped() || missing.is_empty() {
                return;
            }
            if is_hidden(&entry.file_name()) {
                continue;
            }
            // Of the entry itself: a symlink is neither a folder nor a file here.
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                if depth < SPACE_MAX_DEPTH {
                    self.known_folders.insert(path.clone());
                    self.walk(&path, depth + 1, missing, known);
                }
            } else if kind.is_file()
                && is_markdown(&path)
                && !known.contains(&path)
                && entry.metadata().is_ok_and(|meta| !is_dataless(&meta))
                && head_names_missing_meeting(&path, missing)
                && let Some(id) = self.take_in(&path)
            {
                missing.remove(&id);
            }
        }
    }
}

fn is_dataless(meta: &fs::Metadata) -> bool {
    meta.st_flags() & SF_DATALESS != 0
}

fn is_hidden(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".")
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

/// A regular file, not a symlink to one.
fn is_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
}

/// A visible `.md` file below the vault, there or gone, with no hidden folder or symlink on the way.
fn is_eligible_path(path: &Path, vault_dir: &Path, canon_vault: &Path) -> bool {
    if path.file_name().is_none_or(is_hidden)
        || !is_markdown(path)
        || space_of_file(vault_dir, canon_vault, path).is_none()
    {
        return false;
    }
    match fs::symlink_metadata(path) {
        Ok(meta) => meta.is_file(),
        Err(err) => err.kind() == io::ErrorKind::NotFound,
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
    on_signal: OnVaultSignal,
    /// How often the folder is checked, and looked for again while it is gone.
    check_every: Duration,
    current: Mutex<Option<VaultWatcher>>,
}

impl VaultWatch {
    pub fn new(store: Arc<Store>, on_update: OnVaultUpdate, on_signal: OnVaultSignal) -> Self {
        Self {
            store,
            on_update,
            on_signal,
            check_every: Duration::from_millis(VAULT_CHECK_MS),
            current: Mutex::new(None),
        }
    }

    fn current(&self) -> std::sync::MutexGuard<'_, Option<VaultWatcher>> {
        self.current
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Watches `vault_dir`, or nothing for `None`. A no-op when that folder is already watched.
    /// The old folder's stream stops before the new one starts. A folder that is not there is not
    /// an error: it is waited for.
    pub fn retarget(&self, vault_dir: Option<&Path>) -> AppResult<()> {
        let mut current = self.current();
        if current.as_ref().map(VaultWatcher::vault_dir) == vault_dir {
            return Ok(());
        }
        let was_missing = current.as_ref().is_some_and(VaultWatcher::is_missing);
        *current = None;
        if let Some(dir) = vault_dir {
            *current = Some(VaultWatcher::start_with(
                dir,
                Arc::clone(&self.store),
                Arc::clone(&self.on_update),
                Arc::clone(&self.on_signal),
                self.check_every,
                was_missing,
            )?);
        } else if was_missing {
            drop(current);
            (self.on_signal)(VaultSignal::Status(VaultStatus {
                state: VaultState::Unset,
            }));
        }
        Ok(())
    }

    pub fn status(&self) -> VaultStatus {
        VaultStatus {
            state: match &*self.current() {
                Some(watcher) if watcher.is_missing() => VaultState::Missing,
                Some(_) => VaultState::Watching,
                None => VaultState::Unset,
            },
        }
    }

    /// Stops watching. From `RunEvent::Exit`.
    pub fn stop(&self) {
        let _ = self.current().take();
    }
}

#[tauri::command(async)]
pub fn vault_status(watch: tauri::State<'_, VaultWatch>) -> VaultStatus {
    watch.status()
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
        worker(&vault_dir, &store, on_update).reconcile();

        let updates = updates.lock().unwrap();
        assert_eq!(updates.len(), 1, "{updates:?}");
        assert_eq!(updates[0].meeting_id, moved.id);
        assert_eq!(updates[0].change, VaultChange::Moved);
        assert_eq!(updates[0].meeting.vault_path, renamed.to_string_lossy());
        assert_eq!(fs::read_to_string(&shopping).unwrap(), "- eggs\n- milk\n");
    }

    /// A worker with no stream, for calling its steps directly.
    fn worker(vault_dir: &Path, store: &Arc<Store>, on_update: OnVaultUpdate) -> Worker {
        let (tx, _) = mpsc::channel();
        let mut worker = Worker::new(vault_dir, Arc::clone(store), on_update, tx);
        let (identity, canon) = folder_at(vault_dir).unwrap();
        worker.identity = identity;
        worker.canon_vault = canon;
        worker
    }

    #[test]
    fn an_outside_edit_undone_at_once_is_taken_in_again() {
        let root = TempDir::new().unwrap();
        let vault_dir = root.path().join("vault");
        let store = make_store(root.path(), &vault_dir);
        let meeting = store
            .create_meeting(Some("Undo"), MeetingStatus::Ready)
            .unwrap();
        let path = PathBuf::from(&meeting.vault_path);
        store.save_raw_notes(&meeting.id, "- ours", &[]).unwrap();
        let ours = fs::read_to_string(&path).unwrap();
        let theirs = ours.replace("- ours", "- theirs");
        let (on_update, rx) = collector();
        let mut worker = worker(&vault_dir, &store, on_update);
        let mut look = || {
            worker.process_batch(vec![path.clone()]);
            rx.try_recv().ok().map(|update| update.raw_changed)
        };

        assert_eq!(look(), None, "our own write");
        rewrite_atomically(&path, &theirs);
        assert_eq!(look(), Some(true));
        // The other app undoes its edit: the file holds the very bytes this app wrote.
        rewrite_atomically(&path, &ours);
        assert_eq!(look(), Some(true));
        assert_eq!(store.search("theirs", 10).unwrap().len(), 0);

        // The same when opening the meeting took the edit in before the watcher looked.
        store.save_raw_notes(&meeting.id, "- ours", &[]).unwrap();
        rewrite_atomically(&path, &theirs);
        assert!(store.open_meeting(&meeting.id).unwrap().1);
        rewrite_atomically(&path, &ours);
        assert_eq!(look(), Some(true));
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
            Arc::new(|_| {}),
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

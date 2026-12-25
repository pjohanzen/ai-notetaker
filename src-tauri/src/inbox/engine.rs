//! Decides what the inbox does next, and does its file and database work. What only the app has
//! (is something recording, a speech engine, the import pipeline) comes through [`Host`], and
//! time is passed in, so the rules are tested without Tauri, FSEvents or waiting.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use super::{
    files::{self, Found, Kind},
    readiness::Tracker,
    records::{ImportRow, SeenFile, Stamp},
};
use crate::{
    contracts::{
        AppError, AppResult, AudioLayout, INBOX_RETRY_MS, INBOX_STABLE_MS, InboxAfterImport,
        InboxImportState, InboxState, InboxStatus, Meeting, MeetingStatus, NewMeeting, PrivacyMode,
        Settings,
    },
    importer::OpenedStt,
    storage::Store,
};

const RECORDING: &str = "Waiting for the recording to end.";
const FOLDER_GONE: &str = "The folder is not there. It is looked for again by itself.";
const FOLDER_CLOSED: &str = "macOS does not let the app read the Audio Inbox folder.";
const FILE_CLOSED: &str =
    "macOS does not let the app read a file in the folder. Save Settings to try it again.";
const MEETING_GONE: &str =
    "A meeting's file went away while it was imported. Save Settings to import it again.";
const DATABASE: &str = "The Audio Inbox could not use the app's database. It will try again.";

#[derive(Debug, Clone, Copy)]
pub(crate) struct Timing {
    /// How long a file must stay the same.
    pub stable: Duration,
    /// How often the folder is looked for.
    pub retry: Duration,
    /// How long something that is missing is waited for before asking again.
    pub waiting: Duration,
    /// How long a failed transcription waits before it counts. Quitting stops the local model
    /// just before it stops the inbox, and that must not settle the import.
    pub verdict: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            stable: Duration::from_millis(INBOX_STABLE_MS),
            retry: Duration::from_millis(INBOX_RETRY_MS),
            waiting: Duration::from_secs(60),
            verdict: Duration::from_secs(2),
        }
    }
}

/// The settings an import may use, and the only way to ask for a speech engine: Local-Only
/// whenever the inbox or the meeting says so.
pub(crate) struct EngineSettings(Settings);

impl EngineSettings {
    pub(crate) fn new(settings: &Settings, local_only_meeting: bool) -> Self {
        let mut settings = settings.clone();
        if settings.inbox_local_only || local_only_meeting {
            settings.privacy_mode = PrivacyMode::LocalOnly;
        }
        Self(settings)
    }

    pub(crate) fn settings(&self) -> &Settings {
        &self.0
    }
}

/// One file to turn into the meeting that was made for it.
pub(crate) struct Import {
    pub meeting_id: String,
    pub source: PathBuf,
    pub dest: PathBuf,
    pub opened: OpenedStt,
}

pub(crate) trait Host: Send {
    fn recording(&self) -> bool;
    fn open_engine(&self, settings: &EngineSettings) -> AppResult<OpenedStt>;
    fn recording_path(&self, meeting_id: &str) -> PathBuf;
    /// Starts the import and returns. [`Engine::import_finished`] takes the result.
    fn start_import(&mut self, import: Import);
    fn meeting_added(&self, meeting: &Meeting);
    fn status_changed(&self, status: &InboxStatus);
}

/// What keeps the next file from being imported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoldFor {
    Recording,
    /// A key, a model or a vault folder that is missing.
    Setup,
    /// A moment after a failed transcription, so that being offline does not turn a whole
    /// folder into failed meetings at once.
    Pause,
}

struct Hold {
    why: HoldFor,
    until: Instant,
    message: String,
}

/// The import that is running.
struct Job {
    hash: String,
    folder: PathBuf,
    name: String,
    /// The file as it was when it was taken. `None` when it is gone and only the audio is left.
    stamp: Option<Stamp>,
    meeting_id: String,
    dest: PathBuf,
    /// As Settings said when it started.
    after: InboxAfterImport,
    /// The transcription failed: why, and when that counts.
    failed: Option<(Instant, String)>,
}

/// Where the file of an interrupted import is now.
enum Source {
    Found(PathBuf, String, Stamp),
    /// It is there, and cannot be read yet.
    Later,
    Gone,
}

pub(crate) struct Engine<H> {
    pub(crate) host: H,
    store: Arc<Store>,
    audio_dir: PathBuf,
    timing: Timing,
    stop: Arc<AtomicBool>,
    /// The inbox folder while the inbox is on.
    folder: Option<PathBuf>,
    identity: Option<(u64, u64)>,
    tracker: Tracker,
    /// Hashes of files that are still waiting, so that they are read once.
    hashes: HashMap<String, (Stamp, String)>,
    /// The files that were ready at the last look: a new one is a reason to ask again.
    ready: HashSet<String>,
    /// Files not tried again until Settings are saved or the app starts again, and why.
    set_aside: HashMap<String, (Stamp, String)>,
    hold: Option<Hold>,
    job: Option<Job>,
    published: Option<InboxStatus>,
}

/// From a save of Settings, before the inbox hears of it: a folder that was turned on or changed
/// still has to have its files recorded as already there.
pub(crate) fn note_save(store: &Store, before: Option<&Settings>, settings: &Settings) {
    let (Some(before), Some(folder)) = (before, active_folder(settings)) else {
        return;
    };
    if active_folder(before).as_ref() != Some(&folder)
        && let Err(error) = store.inbox_owe_baseline(&folder_key(&folder))
    {
        eprintln!("inbox: {}", reason(&error));
    }
}

fn active_folder(settings: &Settings) -> Option<PathBuf> {
    let path = settings.inbox_path.as_deref()?;
    settings.inbox_enabled.then(|| PathBuf::from(path))
}

/// One spelling for one path, however it was typed.
fn folder_key(folder: &Path) -> String {
    folder
        .components()
        .collect::<PathBuf>()
        .to_string_lossy()
        .into_owned()
}

/// Words for the window and the log. Errors about files and folders can carry paths, which
/// neither gets.
fn reason(error: &AppError) -> String {
    match error {
        AppError::VaultMissing(_) => "Choose a vault folder in Settings to import files.".into(),
        AppError::Storage(_) => "The app could not save the file.".into(),
        AppError::NotFound(_) => "The file could not be found.".into(),
        other => other.to_string(),
    }
}

/// Whether the pipeline got as far as its own copy of the audio.
fn converted(meeting: &Meeting, dest: &Path) -> bool {
    meeting.audio_path.as_deref().map(Path::new) == Some(dest)
        && dest.symlink_metadata().is_ok_and(|meta| meta.is_file())
}

/// A file that was there before the inbox was turned on.
fn is_existing(seen: &HashMap<String, SeenFile>, file: &Found) -> bool {
    seen.get(&file.name)
        .is_some_and(|row| row.hash.is_none() && row.stamp.size == file.stamp.size)
}

impl<H: Host> Engine<H> {
    pub(crate) fn new(
        host: H,
        store: Arc<Store>,
        audio_dir: PathBuf,
        timing: Timing,
        stop: Arc<AtomicBool>,
    ) -> Self {
        Self {
            host,
            store,
            audio_dir,
            timing,
            stop,
            folder: None,
            identity: None,
            tracker: Tracker::default(),
            hashes: HashMap::new(),
            ready: HashSet::new(),
            set_aside: HashMap::new(),
            hold: None,
            job: None,
            published: None,
        }
    }

    /// After a save of Settings, and at start. Only another folder, or turning the inbox on or
    /// off, starts over; a running import goes on.
    pub(crate) fn settings_changed(&mut self) {
        let folder = match self.store.settings() {
            Ok(settings) => active_folder(&settings),
            Err(error) => {
                eprintln!("inbox: {}", reason(&error));
                return;
            }
        };
        if folder != self.folder {
            self.lose_folder();
            self.folder = folder;
        }
        // Whatever was missing may be there now.
        self.set_aside.clear();
        if self
            .hold
            .as_ref()
            .is_some_and(|hold| hold.why != HoldFor::Recording)
        {
            self.hold = None;
        }
    }

    pub(crate) fn recording_changed(&mut self) {
        if self
            .hold
            .as_ref()
            .is_some_and(|hold| hold.why == HoldFor::Recording)
        {
            self.hold = None;
        }
    }

    pub(crate) fn import_existing(&mut self) {
        let Some(folder) = &self.folder else {
            return;
        };
        if let Err(error) = self.store.inbox_release_existing(&folder_key(folder)) {
            eprintln!("inbox: {}", reason(&error));
        }
    }

    pub(crate) fn import_finished(&mut self, result: AppResult<()>, now: Instant) {
        // While the app quits, the import stays open and is taken up at the next start.
        if self.stop.load(Ordering::SeqCst) {
            return;
        }
        let Some(job) = self.job.take() else {
            return;
        };
        if let Err(error) = self.finish(job, result, now) {
            eprintln!("inbox: {}", reason(&error));
        }
    }

    /// Does what is due and says when to look again. `now` again means there is more to do.
    pub(crate) fn step(&mut self, now: Instant) -> Option<Instant> {
        if self.stop.load(Ordering::SeqCst) {
            return None;
        }
        match self.advance(now) {
            Ok(next) => next,
            Err(error) => {
                eprintln!("inbox: {}", reason(&error));
                self.publish(InboxState::Waiting, 0, 0, Some(DATABASE.into()));
                Some(now + self.timing.waiting)
            }
        }
    }

    /// The folder to watch, and which folder it is now.
    pub(crate) fn watch_target(&self) -> Option<(PathBuf, (u64, u64))> {
        Some((self.folder.clone()?, self.identity?))
    }

    fn lose_folder(&mut self) {
        self.identity = None;
        self.tracker = Tracker::default();
        self.hashes.clear();
        self.ready.clear();
    }

    fn advance(&mut self, now: Instant) -> AppResult<Option<Instant>> {
        if self.verdict_due().is_some_and(|due| due <= now) {
            self.settle_failed_transcription(now)?;
        }
        let Some(folder) = self.folder.clone() else {
            self.publish(InboxState::Off, 0, 0, None);
            return Ok(self.verdict_due());
        };
        let again = now + self.timing.retry;
        let again = Some(self.verdict_due().map_or(again, |due| due.min(again)));

        let settings = self.store.settings()?;
        // At run time too: a folder can become a link, or appear only after it was saved.
        let vault = settings.vault_path.as_deref().map(Path::new);
        if let Some(why) = files::refusal(&folder, vault, &self.audio_dir) {
            self.lose_folder();
            self.publish(InboxState::Waiting, 0, 0, Some(why.into()));
            return Ok(again);
        }
        let Some(identity) = files::identity(&folder) else {
            self.lose_folder();
            self.publish(InboxState::FolderMissing, 0, 0, Some(FOLDER_GONE.into()));
            return Ok(again);
        };
        if self.identity != Some(identity) {
            self.lose_folder();
            self.identity = Some(identity);
        }
        let Ok(found) = files::list(&folder) else {
            self.publish(InboxState::Waiting, 0, 0, Some(FOLDER_CLOSED.into()));
            return Ok(again);
        };

        let key = folder_key(&folder);
        if self.store.inbox_baseline_owed(&key)? {
            let there: Vec<(String, Stamp)> = found
                .iter()
                .map(|file| (file.name.clone(), file.stamp))
                .collect();
            self.store.inbox_save_baseline(&key, &there)?;
        }
        self.tracker.look(
            found
                .iter()
                .filter(|file| file.kind == Kind::Local)
                .map(|file| (file.name.as_str(), file.stamp)),
            now,
        );

        let states = self.store.inbox_states()?;
        let mut seen = self.store.inbox_seen(&key)?;
        self.follow_existing(&key, &found, &mut seen)?;
        let existing = found.iter().filter(|file| is_existing(&seen, file)).count();
        let running = self.job.as_ref();
        let pending: Vec<&Found> = found
            .iter()
            .filter(|file| {
                let handled = seen.get(&file.name).is_some_and(|row| {
                    row.stamp == file.stamp
                        && row
                            .hash
                            .as_ref()
                            .is_some_and(|hash| states.contains_key(hash))
                });
                file.kind == Kind::Local
                    && self.tracker.is_ready(&file.name, self.timing.stable, now)
                    && !is_existing(&seen, file)
                    && !handled
                    && !self.is_set_aside(&file.name, Some(file.stamp))
                    && !running.is_some_and(|job| job.folder == folder && job.name == file.name)
            })
            .collect();
        let interrupted: Vec<ImportRow> = self
            .store
            .inbox_interrupted()?
            .into_iter()
            .filter(|row| {
                running.is_none_or(|job| job.hash != row.hash)
                    && !self.set_aside.contains_key(&row.file_name)
            })
            .collect();
        let waiting = pending.len() + interrupted.len();

        // A new file is a reason to ask again for a key or a model.
        let arrived = pending.iter().any(|file| !self.ready.contains(&file.name));
        self.ready = pending.iter().map(|file| file.name.clone()).collect();
        if arrived
            && self
                .hold
                .as_ref()
                .is_some_and(|hold| hold.why == HoldFor::Setup)
        {
            self.hold = None;
        }

        // One at a time, and never while something records: the local models are shared.
        if self.job.is_none() && waiting > 0 {
            if self.host.recording() {
                self.hold_for(HoldFor::Recording, RECORDING.into(), now);
            } else {
                self.recording_changed();
            }
            if self.hold.as_ref().is_none_or(|hold| hold.until <= now) {
                self.hold = None;
                let mut acted = false;
                for row in &interrupted {
                    acted = self.resume(row, &folder, &settings, now)?;
                    if acted {
                        break;
                    }
                }
                if !acted && let Some(file) = pending.first() {
                    self.take(&folder, &file.name, file.stamp, &settings, now)?;
                    acted = true;
                }
                if acted {
                    if self.job.is_some() {
                        let left = waiting.saturating_sub(1);
                        self.publish(InboxState::Importing, left, existing, None);
                    }
                    return Ok(Some(now));
                }
            }
        }

        let held = self.hold.as_ref().filter(|_| waiting > 0);
        let (state, message) = match (&self.job, held) {
            (Some(_), _) => (InboxState::Importing, None),
            (None, Some(hold)) => (InboxState::Waiting, Some(hold.message.clone())),
            (None, None) => (InboxState::Watching, self.note(&found)),
        };
        let deadline = [
            self.tracker.next_ready(self.timing.stable, now),
            held.map(|hold| hold.until),
            again,
        ]
        .into_iter()
        .flatten()
        .min();
        let left = if self.job.is_some() {
            pending.len()
        } else {
            waiting
        };
        self.publish(state, left, existing, message);
        Ok(deadline)
    }

    /// Why a file that is there is not being imported, when nothing else holds the queue.
    fn note(&self, found: &[Found]) -> Option<String> {
        let set_aside = found.iter().find_map(|file| {
            let (stamp, why) = self.set_aside.get(&file.name)?;
            (*stamp == file.stamp).then(|| why.clone())
        });
        set_aside.or_else(|| {
            let online = found
                .iter()
                .filter(|file| file.kind == Kind::Online)
                .count();
            (online > 0).then(|| format!("Files still to be downloaded from iCloud: {online}."))
        })
    }

    fn is_set_aside(&self, name: &str, stamp: Option<Stamp>) -> bool {
        self.set_aside
            .get(name)
            .is_some_and(|(aside, _)| Some(*aside) == stamp)
    }

    /// An old file that only got a new time or name stays old.
    fn follow_existing(
        &self,
        key: &str,
        found: &[Found],
        seen: &mut HashMap<String, SeenFile>,
    ) -> AppResult<()> {
        let listed: HashSet<&str> = found.iter().map(|file| file.name.as_str()).collect();
        for file in found {
            let renamed_from = match seen.get(&file.name) {
                Some(row) if row.hash.is_none() && row.stamp != file.stamp => {
                    if row.stamp.size != file.stamp.size {
                        continue;
                    }
                    None
                }
                Some(_) => continue,
                None => {
                    let old = seen.iter().find(|(name, row)| {
                        row.hash.is_none()
                            && row.stamp == file.stamp
                            && !listed.contains(name.as_str())
                    });
                    let Some((old, _)) = old else {
                        continue;
                    };
                    Some(old.clone())
                }
            };
            if let Some(old) = renamed_from {
                self.store.inbox_unsee(key, &old)?;
                seen.remove(&old);
            }
            self.store.inbox_see(key, &file.name, file.stamp, None)?;
            seen.insert(
                file.name.clone(),
                SeenFile {
                    stamp: file.stamp,
                    hash: None,
                },
            );
        }
        Ok(())
    }

    fn hold_for(&mut self, why: HoldFor, message: String, now: Instant) {
        self.hold = Some(Hold {
            why,
            until: now + self.timing.waiting,
            message,
        });
    }

    /// `None` when something is missing, and then the queue waits.
    fn open(&mut self, settings: &EngineSettings, now: Instant) -> Option<OpenedStt> {
        match self.host.open_engine(settings) {
            Ok(opened) => Some(opened),
            Err(error) => {
                self.hold_for(HoldFor::Setup, reason(&error), now);
                None
            }
        }
    }

    /// A file that is ready: imports it, unless its bytes were taken in before.
    fn take(
        &mut self,
        folder: &Path,
        name: &str,
        stamp: Stamp,
        settings: &Settings,
        now: Instant,
    ) -> AppResult<()> {
        let path = folder.join(name);
        let hash = match self.hashes.get(name) {
            Some((read, hash)) if *read == stamp => hash.clone(),
            _ => match files::hash(&path, &self.stop) {
                Ok(Some(hash)) => hash,
                Ok(None) => return Ok(()),
                Err(_) => {
                    let aside = (stamp, FILE_CLOSED.to_owned());
                    self.set_aside.insert(name.to_owned(), aside);
                    return Ok(());
                }
            },
        };
        // Changed while it was read: the hash is of nothing in particular.
        if files::inspect(&path) != Some((stamp, Kind::Local)) {
            self.tracker.restart(name, now);
            return Ok(());
        }
        self.hashes.insert(name.to_owned(), (stamp, hash.clone()));
        if self.store.inbox_import(&hash)?.is_some() {
            let key = folder_key(folder);
            return self.store.inbox_see(&key, name, stamp, Some(&hash));
        }
        let Some(opened) = self.open(&EngineSettings::new(settings, false), now) else {
            return Ok(());
        };
        self.begin(folder, name, stamp, &hash, settings, opened, now)
    }

    /// Makes the meeting of a file and starts its import.
    #[expect(clippy::too_many_arguments)]
    fn begin(
        &mut self,
        folder: &Path,
        name: &str,
        stamp: Stamp,
        hash: &str,
        settings: &Settings,
        mut opened: OpenedStt,
        now: Instant,
    ) -> AppResult<()> {
        self.store.inbox_begin_import(hash, name, stamp.size)?;
        let title = Path::new(name).file_stem().and_then(|stem| stem.to_str());
        let options = NewMeeting {
            space: Some(settings.inbox_space.clone()).filter(|space| !space.is_empty()),
            local_only: settings.inbox_local_only,
            audio_layout: AudioLayout::Mixed,
            kind: Default::default(),
        };
        let meeting = match self
            .store
            .create_meeting_in(title, MeetingStatus::Processing, &options)
        {
            Ok(meeting) => meeting,
            Err(error) => {
                self.store.inbox_forget_import(hash)?;
                self.hold_for(HoldFor::Setup, reason(&error), now);
                return Ok(());
            }
        };
        // The app may have turned Local-Only since the engine was opened. The meeting counts.
        let opened_for = EngineSettings::new(settings, false).settings().privacy_mode;
        if meeting.local_only && opened_for != PrivacyMode::LocalOnly {
            let Some(local) = self.open(&EngineSettings::new(settings, true), now) else {
                self.store.delete_meeting(&meeting.id)?;
                return self.store.inbox_forget_import(hash);
            };
            opened = local;
        }
        self.store.inbox_link_meeting(hash, &meeting.id)?;
        self.store
            .inbox_see(&folder_key(folder), name, stamp, Some(hash))?;
        self.host.meeting_added(&meeting);
        let job = Job {
            hash: hash.to_owned(),
            folder: folder.to_path_buf(),
            name: name.to_owned(),
            stamp: Some(stamp),
            dest: self.host.recording_path(&meeting.id),
            meeting_id: meeting.id,
            after: settings.inbox_after_import,
            failed: None,
        };
        self.run(job, folder.join(name), opened);
        Ok(())
    }

    fn run(&mut self, job: Job, source: PathBuf, opened: OpenedStt) {
        let import = Import {
            meeting_id: job.meeting_id.clone(),
            source,
            dest: job.dest.clone(),
            opened,
        };
        self.job = Some(job);
        self.host.start_import(import);
    }

    /// Takes up an import that was cut off. False when it has to wait for its file.
    fn resume(
        &mut self,
        row: &ImportRow,
        current: &Path,
        settings: &Settings,
        now: Instant,
    ) -> AppResult<bool> {
        let meeting = match &row.meeting_id {
            Some(id) => self.meeting_row(id)?,
            None => None,
        };
        let source = self.find_source(row, current)?;
        let Some(meeting) = meeting else {
            // Never made, or deleted: it starts again.
            match source {
                Source::Later => return Ok(false),
                Source::Gone => self.store.inbox_forget_import(&row.hash)?,
                Source::Found(folder, name, stamp) => {
                    if let Some(opened) = self.open(&EngineSettings::new(settings, false), now) {
                        self.begin(&folder, &name, stamp, &row.hash, settings, opened, now)?;
                    }
                }
            }
            return Ok(true);
        };

        let dest = self.host.recording_path(&meeting.id);
        let converted = converted(&meeting, &dest);
        if !converted {
            match source {
                Source::Later => return Ok(false),
                Source::Gone => {
                    self.remove_if_empty(&meeting.id)?;
                    self.store.inbox_forget_import(&row.hash)?;
                    return Ok(true);
                }
                Source::Found(..) => {}
            }
        }
        let (folder, name, stamp) = match source {
            Source::Found(folder, name, stamp) => (folder, name, Some(stamp)),
            Source::Later | Source::Gone => (current.to_path_buf(), row.file_name.clone(), None),
        };
        let job = Job {
            hash: row.hash.clone(),
            folder,
            name,
            stamp,
            meeting_id: meeting.id.clone(),
            dest,
            after: settings.inbox_after_import,
            failed: None,
        };
        // Cut off between the last step of the pipeline and this module hearing of it.
        if converted && meeting.status == MeetingStatus::Ready {
            self.store
                .inbox_settle(&job.hash, InboxImportState::Imported, None)?;
            self.after_import(&job, None)?;
            return Ok(true);
        }
        let engine = EngineSettings::new(settings, meeting.local_only);
        if let Some(opened) = self.open(&engine, now) {
            // Startup marked it failed.
            self.store
                .set_status(&meeting.id, MeetingStatus::Processing)?;
            let source = job.folder.join(&job.name);
            self.run(job, source, opened);
        }
        Ok(true)
    }

    fn find_source(&self, row: &ImportRow, current: &Path) -> AppResult<Source> {
        let mut places: Vec<(PathBuf, String)> = self
            .store
            .inbox_places(&row.hash)?
            .into_iter()
            .map(|(folder, name)| (PathBuf::from(folder), name))
            .collect();
        places.push((current.to_path_buf(), row.file_name.clone()));
        let mut later = false;
        for (folder, name) in places {
            let path = folder.join(&name);
            match files::inspect(&path) {
                Some((stamp, Kind::Online)) if stamp.size == row.byte_size => later = true,
                Some((stamp, Kind::Local)) if stamp.size == row.byte_size => {
                    match files::hash(&path, &self.stop) {
                        Ok(Some(hash)) if hash == row.hash => {
                            return Ok(Source::Found(folder, name, stamp));
                        }
                        Ok(Some(_)) => {}
                        // Never give a meeting up because its file could not be read just now.
                        Ok(None) | Err(_) => later = true,
                    }
                }
                _ => {}
            }
        }
        Ok(if later { Source::Later } else { Source::Gone })
    }

    /// The row only: the meeting's file may be moving.
    fn meeting_row(&self, id: &str) -> AppResult<Option<Meeting>> {
        Ok(self
            .store
            .list_meetings()?
            .into_iter()
            .find(|meeting| meeting.id == id))
    }

    /// Takes back a meeting made for a file that gave nothing, unless someone wrote in it.
    fn remove_if_empty(&self, meeting_id: &str) -> AppResult<()> {
        let Ok(detail) = self.store.meeting(meeting_id) else {
            return Ok(());
        };
        if detail.raw_notes.trim().is_empty()
            && detail.enhanced_notes.is_none()
            && detail.segments.is_empty()
            && detail.meeting.audio_path.is_none()
        {
            self.store.delete_meeting(meeting_id)?;
        }
        Ok(())
    }

    fn finish(&mut self, job: Job, result: AppResult<()>, now: Instant) -> AppResult<()> {
        let Err(error) = result else {
            self.store
                .inbox_settle(&job.hash, InboxImportState::Imported, None)?;
            return self.after_import(&job, None);
        };
        let Some(meeting) = self.meeting_row(&job.meeting_id)? else {
            // Deleted while it was imported: that does not bring the file back.
            return self
                .store
                .inbox_settle(&job.hash, InboxImportState::Imported, None);
        };
        if converted(&meeting, &job.dest) {
            self.job = Some(Job {
                failed: Some((now + self.timing.verdict, reason(&error))),
                ..job
            });
            return Ok(());
        }
        self.remove_if_empty(&job.meeting_id)?;
        let source = files::inspect(&job.folder.join(&job.name)).map(|(stamp, _)| stamp);
        let why = match error {
            // It went away or was written again meanwhile, so the error says nothing about it.
            _ if source != job.stamp => return self.store.inbox_forget_import(&job.hash),
            // macOS cannot read it: final.
            AppError::InvalidInput(_) => {
                return self.store.inbox_settle(
                    &job.hash,
                    InboxImportState::Failed,
                    Some(&reason(&error)),
                );
            }
            // Not the audio file, which is still there.
            AppError::NotFound(_) => MEETING_GONE.to_owned(),
            _ => reason(&error),
        };
        // Not the file's fault. Trying at once would make a meeting each time, for ever.
        if let Some(stamp) = job.stamp {
            self.set_aside.insert(job.name, (stamp, why));
        }
        self.store.inbox_forget_import(&job.hash)
    }

    fn verdict_due(&self) -> Option<Instant> {
        let (due, _) = self.job.as_ref()?.failed.as_ref()?;
        Some(*due)
    }

    /// The audio is kept with its meeting, so the import counts and the user can transcribe it
    /// again.
    fn settle_failed_transcription(&mut self, now: Instant) -> AppResult<()> {
        let Some(job) = self.job.take() else {
            return Ok(());
        };
        let why = job.failed.as_ref().map_or("", |(_, why)| why.as_str());
        let why = why.trim_end_matches('.');
        let note =
            format!("Transcription failed: {why}. You can transcribe it again from the meeting.");
        self.store
            .inbox_settle(&job.hash, InboxImportState::Imported, Some(&note))?;
        let pause = format!("The last transcription failed: {why}. The next file waits a minute.");
        self.hold_for(HoldFor::Pause, pause, now);
        self.after_import(&job, Some(&note))
    }

    /// Moves an imported file, if Settings asked for that. The import counts either way.
    fn after_import(&self, job: &Job, note: Option<&str>) -> AppResult<()> {
        let (InboxAfterImport::MoveToImported, Some(stamp)) = (job.after, job.stamp) else {
            return Ok(());
        };
        let settings = self.store.settings()?;
        let vault = settings.vault_path.as_deref().map(Path::new);
        let Err(why) =
            files::move_to_imported(&job.folder, &job.name, stamp, vault, &self.audio_dir)
        else {
            return Ok(());
        };
        let moved = format!("Imported, but the file could not be moved to Imported/: {why}.");
        let error = note.map_or_else(|| moved.clone(), |note| format!("{note} {moved}"));
        self.store
            .inbox_settle(&job.hash, InboxImportState::Imported, Some(&error))
    }

    fn publish(
        &mut self,
        state: InboxState,
        waiting: usize,
        existing: usize,
        message: Option<String>,
    ) {
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let status = InboxStatus {
            state,
            waiting: count(waiting),
            existing: count(existing),
            message,
            recent: self.store.inbox_recent().unwrap_or_default(),
        };
        if self.published.as_ref() != Some(&status) {
            self.host.status_changed(&status);
            self.published = Some(status);
        }
    }
}

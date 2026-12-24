//! Spaces and a vault folder that goes away, with real FSEvents in temporary folders.

use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use tempfile::TempDir;

use crate::{
    contracts::{
        Meeting, MeetingStatus, NewMeeting, SPACE_MAX_DEPTH, Settings, VaultChange,
        VaultMeetingUpdated, VaultState,
    },
    storage::Store,
};

use super::{VaultSignal, VaultWatch, Worker, folder_at};

/// Short, so a folder that goes away is noticed within a test.
const CHECK_EVERY: Duration = Duration::from_millis(150);
/// Long enough for FSEvents, the debounce and a check.
const WAIT: Duration = Duration::from_secs(8);
/// Nothing that was going to happen takes longer than this.
const QUIET: Duration = Duration::from_millis(1_500);

#[derive(Debug)]
enum Seen {
    Update(Box<VaultMeetingUpdated>),
    Signal(VaultSignal),
}

struct Vault {
    root: TempDir,
    dir: PathBuf,
    store: Arc<Store>,
    watch: VaultWatch,
    seen: mpsc::Receiver<Seen>,
}

impl Vault {
    /// A vault folder, not watched yet.
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let dir = root.path().join("vault");
        let audio = root.path().join("audio");
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&audio).unwrap();
        let store = Arc::new(Store::open(&root.path().join("data/db.sqlite3"), &audio).unwrap());
        store
            .save_settings(&Settings {
                vault_path: Some(dir.to_string_lossy().into_owned()),
                ..Settings::default()
            })
            .unwrap();
        let (tx, seen) = mpsc::channel();
        let signals = tx.clone();
        let mut watch = VaultWatch::new(
            Arc::clone(&store),
            Arc::new(move |update| {
                let _ = tx.send(Seen::Update(Box::new(update)));
            }),
            Arc::new(move |signal| {
                let _ = signals.send(Seen::Signal(signal));
            }),
        );
        watch.check_every = CHECK_EVERY;
        Self {
            root,
            dir,
            store,
            watch,
            seen,
        }
    }

    fn watch(&self) {
        self.watch.retarget(Some(&self.dir)).unwrap();
        // The start reconcile runs first, and the stream reports only what follows its start.
        thread::sleep(Duration::from_millis(400));
    }

    fn meeting(&self, title: &str, space: &str) -> Meeting {
        fs::create_dir_all(self.dir.join(space)).unwrap();
        let options = NewMeeting {
            space: Some(space.into()),
            ..NewMeeting::default()
        };
        self.store
            .create_meeting_in(Some(title), MeetingStatus::Ready, &options)
            .unwrap()
    }

    /// The stored row, whether or not its file is there.
    fn row(&self, meeting: &Meeting) -> Meeting {
        self.store
            .list_meetings()
            .unwrap()
            .into_iter()
            .find(|row| row.id == meeting.id)
            .unwrap()
    }

    /// Everything until nothing has arrived for [`QUIET`].
    fn drain(&self) -> Vec<Seen> {
        std::iter::from_fn(|| self.seen.recv_timeout(QUIET).ok()).collect()
    }

    fn next_update(&self) -> VaultMeetingUpdated {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.seen.recv_timeout(left).expect("no update arrived") {
                Seen::Update(update) => return *update,
                Seen::Signal(_) => {}
            }
        }
    }

    fn next_status(&self, before: &mut Vec<VaultMeetingUpdated>) -> VaultState {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.seen.recv_timeout(left).expect("no status arrived") {
                Seen::Signal(VaultSignal::Status(status)) => return status.state,
                Seen::Signal(VaultSignal::FoldersChanged) => {}
                Seen::Update(update) => before.push(*update),
            }
        }
    }
}

fn updates(seen: &[Seen]) -> Vec<&VaultMeetingUpdated> {
    seen.iter()
        .filter_map(|seen| match seen {
            Seen::Update(update) => Some(&**update),
            Seen::Signal(_) => None,
        })
        .collect()
}

fn folder_signals(seen: &[Seen]) -> usize {
    seen.iter()
        .filter(|seen| matches!(seen, Seen::Signal(VaultSignal::FoldersChanged)))
        .count()
}

/// Writes `line` into a meeting file the way an editor does.
fn edit(path: &Path, line: &str) {
    let text = fs::read_to_string(path).unwrap().replace(
        "<!-- notetaker:raw:start -->\n",
        &format!("<!-- notetaker:raw:start -->\n{line}\n"),
    );
    let tmp = path.with_extension("md.editor-tmp");
    fs::write(&tmp, text).unwrap();
    fs::rename(&tmp, path).unwrap();
}

/// The one update per meeting, each `Moved` into `space`, its file at the stored path.
fn assert_all_moved(vault: &Vault, seen: &[Seen], meetings: &[&Meeting], space: &str) {
    let updates = updates(seen);
    assert_eq!(updates.len(), meetings.len(), "{updates:?}");
    for meeting in meetings {
        let update = updates
            .iter()
            .find(|update| update.meeting_id == meeting.id)
            .expect("an update for each meeting");
        assert_eq!(update.change, VaultChange::Moved);
        let row = vault.row(meeting);
        assert_eq!(row.space, space);
        assert_eq!(update.meeting.space, space);
        let name = Path::new(&meeting.vault_path).file_name().unwrap();
        assert_eq!(Path::new(&row.vault_path), vault.dir.join(space).join(name));
    }
}

#[test]
fn an_edit_in_a_subfolder_arrives() {
    let vault = Vault::new();
    let meeting = vault.meeting("Deep", "Clients/Acme");
    vault.watch();

    edit(Path::new(&meeting.vault_path), "- zephyr in a subfolder");
    let update = vault.next_update();
    assert_eq!(update.meeting_id, meeting.id);
    assert_eq!(update.change, VaultChange::Modified);
    assert!(update.raw_changed);
    assert_eq!(update.meeting.space, "Clients/Acme");
    assert_eq!(vault.store.search("zephyr", 10).unwrap().len(), 1);
}

#[test]
fn a_file_moved_between_folders_is_moved_with_its_new_space() {
    let vault = Vault::new();
    let meeting = vault.meeting("Wanderer", "Clients/Acme");
    fs::create_dir(vault.dir.join("Archive")).unwrap();
    vault.watch();

    let name = Path::new(&meeting.vault_path).file_name().unwrap();
    fs::rename(&meeting.vault_path, vault.dir.join("Archive").join(name)).unwrap();
    assert_all_moved(&vault, &vault.drain(), &[&meeting], "Archive");

    // And back to the vault folder itself.
    fs::rename(vault.dir.join("Archive").join(name), vault.dir.join(name)).unwrap();
    assert_all_moved(&vault, &vault.drain(), &[&meeting], "");
}

#[test]
fn a_renamed_folder_keeps_all_its_meetings() {
    let vault = Vault::new();
    let first = vault.meeting("First", "Clients");
    let second = vault.meeting("Second", "Clients");
    let third = vault.meeting("Third", "Clients/Acme");
    let elsewhere = vault.meeting("Elsewhere", "Internal");
    vault.watch();

    fs::rename(vault.dir.join("Clients"), vault.dir.join("Customers")).unwrap();
    let seen = vault.drain();

    let updates = updates(&seen);
    assert_eq!(updates.len(), 3, "{updates:?}");
    assert!(updates.iter().all(|u| u.change == VaultChange::Moved));
    assert_eq!(vault.row(&first).space, "Customers");
    assert_eq!(vault.row(&second).space, "Customers");
    assert_eq!(vault.row(&third).space, "Customers/Acme");
    assert_eq!(vault.row(&elsewhere), elsewhere);
    assert!(Path::new(&vault.row(&third).vault_path).is_file());
    assert!(folder_signals(&seen) >= 1);

    // And an edit under the new name still arrives.
    edit(
        Path::new(&vault.row(&third).vault_path),
        "- after the rename",
    );
    assert_eq!(vault.next_update().meeting_id, third.id);
}

#[test]
fn a_folder_renamed_only_in_its_spelling_corrects_the_space() {
    let vault = Vault::new();
    let meeting = vault.meeting("Case", "Clients");
    vault.watch();

    fs::rename(vault.dir.join("Clients"), vault.dir.join("clients")).unwrap();
    assert_all_moved(&vault, &vault.drain(), &[&meeting], "clients");
}

#[test]
fn a_folder_moved_out_of_the_vault_reports_its_meetings_missing() {
    let vault = Vault::new();
    let meeting = vault.meeting("Leaving", "Clients");
    fs::create_dir(vault.dir.join("Empty")).unwrap();
    vault.watch();

    fs::rename(vault.dir.join("Clients"), vault.root.path().join("taken")).unwrap();
    let seen = vault.drain();
    let gone = updates(&seen);
    assert_eq!(gone.len(), 1, "{gone:?}");
    assert_eq!(gone[0].change, VaultChange::Missing);
    assert_eq!(gone[0].meeting_id, meeting.id);
    assert_eq!(vault.row(&meeting), meeting);

    // An empty folder going is a change of folders too.
    fs::remove_dir(vault.dir.join("Empty")).unwrap();
    let seen = vault.drain();
    assert_eq!(folder_signals(&seen), 1, "{seen:?}");
    assert!(updates(&seen).is_empty());

    // Back again: found below the folder that appeared.
    fs::rename(vault.root.path().join("taken"), vault.dir.join("Returned")).unwrap();
    assert_all_moved(&vault, &vault.drain(), &[&meeting], "Returned");
}

#[test]
fn hidden_and_symlinked_folders_are_ignored() {
    let vault = Vault::new();
    let meeting = vault.meeting("Stays", "");
    let outside = vault.root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::create_dir(vault.dir.join(".trash")).unwrap();
    symlink(&outside, vault.dir.join("Linked")).unwrap();
    vault.watch();
    let name = Path::new(&meeting.vault_path).file_name().unwrap();
    let copy = fs::read_to_string(&meeting.vault_path).unwrap();

    // Moved into a hidden folder: gone, not followed.
    fs::rename(&meeting.vault_path, vault.dir.join(".trash").join(name)).unwrap();
    let seen = vault.drain();
    let gone = updates(&seen);
    assert_eq!(gone.len(), 1, "{gone:?}");
    assert_eq!(gone[0].change, VaultChange::Missing);

    // Behind a symlink: never read.
    fs::write(vault.dir.join("Linked").join(name), &copy).unwrap();
    assert!(updates(&vault.drain()).is_empty());
    assert_eq!(vault.row(&meeting), meeting);

    // Neither is found by the walk at start.
    vault.watch.retarget(None).unwrap();
    vault.watch();
    assert!(updates(&vault.drain()).is_empty());
    assert_eq!(vault.row(&meeting), meeting);
}

#[test]
fn the_walk_goes_as_deep_as_a_space_can_and_no_further() {
    let vault = Vault::new();
    let near = vault.meeting("Near", "");
    let far = vault.meeting("Far", "");
    let deepest = ["d"; SPACE_MAX_DEPTH].join("/");
    let too_deep = format!("{deepest}/d");
    fs::create_dir_all(vault.dir.join(&too_deep)).unwrap();
    let name =
        |meeting: &Meeting| PathBuf::from(Path::new(&meeting.vault_path).file_name().unwrap());
    fs::rename(&near.vault_path, vault.dir.join(&deepest).join(name(&near))).unwrap();
    fs::rename(&far.vault_path, vault.dir.join(&too_deep).join(name(&far))).unwrap();

    vault.watch();
    let mut seen = vault.drain();
    // FSEvents may still hand over the renames made just before the stream began, and then the
    // one that cannot be followed is truthfully reported gone.
    seen.retain(|seen| {
        !matches!(seen, Seen::Update(update)
            if update.meeting_id == far.id && update.change == VaultChange::Missing)
    });
    assert_all_moved(&vault, &seen, &[&near], &deepest);
    assert_eq!(vault.row(&far), far);
}

#[test]
fn one_batch_reports_folders_once_and_both_halves_of_a_rename_as_moved() {
    let vault = Vault::new();
    let first = vault.meeting("First", "Clients");
    let second = vault.meeting("Second", "Clients/Acme");
    let (tx, seen) = mpsc::channel();
    let signals = tx.clone();
    let (events, _keep) = mpsc::channel();
    let mut worker = Worker::new(
        &vault.dir,
        Arc::clone(&vault.store),
        Arc::new(move |update| {
            let _ = tx.send(Seen::Update(Box::new(update)));
        }),
        events,
    );
    worker.on_signal = Arc::new(move |signal| {
        let _ = signals.send(Seen::Signal(signal));
    });
    (worker.identity, worker.canon_vault) = folder_at(&vault.dir).unwrap();
    let canon = worker.canon_vault.clone();

    fs::rename(vault.dir.join("Clients"), vault.dir.join("Customers")).unwrap();
    // The half that went comes first.
    worker.process_batch(vec![canon.join("Clients"), canon.join("Customers")]);

    let seen: Vec<Seen> = seen.try_iter().collect();
    assert_eq!(folder_signals(&seen), 1, "{seen:?}");
    let updates = updates(&seen);
    assert_eq!(updates.len(), 2, "{updates:?}");
    assert!(updates.iter().all(|u| u.change == VaultChange::Moved));
    assert_eq!(vault.row(&first).space, "Customers");
    assert_eq!(vault.row(&second).space, "Customers/Acme");
}

#[test]
fn a_batch_of_ordinary_files_changes_nothing_and_a_removed_tree_reports_each_meeting_once() {
    let vault = Vault::new();
    let kept = vault.meeting("Kept", "");
    let deep = vault.meeting("Deep", "Clients/Acme");
    let (tx, seen) = mpsc::channel();
    let signals = tx.clone();
    let (events, _keep) = mpsc::channel();
    let mut worker = Worker::new(
        &vault.dir,
        Arc::clone(&vault.store),
        Arc::new(move |update| {
            let _ = tx.send(Seen::Update(Box::new(update)));
        }),
        events,
    );
    worker.on_signal = Arc::new(move |signal| {
        let _ = signals.send(Seen::Signal(signal));
    });
    (worker.identity, worker.canon_vault) = folder_at(&vault.dir).unwrap();
    let canon = worker.canon_vault.clone();
    fs::write(vault.dir.join("Shopping.md"), "- eggs\n").unwrap();

    // A note, a note that went, an editor's temporary file and a picture that went.
    worker.process_batch(vec![
        canon.join("Shopping.md"),
        canon.join("Deleted note.md"),
        canon.join("Clients/Acme/x.md.tmp"),
        canon.join("Clients/picture.png"),
    ]);
    let ordinary: Vec<Seen> = seen.try_iter().collect();
    assert!(ordinary.is_empty(), "{ordinary:?}");

    // `rm -r` names the files and the folders.
    let file = Path::new(&deep.vault_path)
        .strip_prefix(&vault.dir)
        .unwrap()
        .to_path_buf();
    fs::remove_dir_all(vault.dir.join("Clients")).unwrap();
    worker.process_batch(vec![
        canon.join(&file),
        canon.join("Clients"),
        canon.join("Clients/Acme"),
    ]);
    let removed: Vec<Seen> = seen.try_iter().collect();
    let gone = updates(&removed);
    assert_eq!(gone.len(), 1, "{gone:?}");
    assert_eq!(gone[0].change, VaultChange::Missing);
    assert_eq!(gone[0].meeting_id, deep.id);
    assert_eq!(folder_signals(&removed), 1);
    assert_eq!(vault.row(&kept), kept);
}

#[test]
fn a_vault_renamed_away_and_back_takes_in_what_was_edited_meanwhile() {
    let vault = Vault::new();
    let meeting = vault.meeting("Away", "Clients");
    vault.watch();
    assert_eq!(vault.watch.status().state, VaultState::Watching);

    let away = vault.root.path().join("unplugged");
    fs::rename(&vault.dir, &away).unwrap();
    let mut before = Vec::new();
    assert_eq!(vault.next_status(&mut before), VaultState::Missing);
    assert!(before.is_empty(), "{before:?}");
    assert_eq!(vault.watch.status().state, VaultState::Missing);

    let relative = Path::new(&meeting.vault_path)
        .strip_prefix(&vault.dir)
        .unwrap();
    edit(&away.join(relative), "- written while unplugged");
    // Looked for again and again, but said only once, and nothing is called missing.
    let meanwhile = vault.drain();
    assert!(meanwhile.is_empty(), "{meanwhile:?}");
    assert!(!vault.dir.exists(), "nothing is made at the old path");

    fs::rename(&away, &vault.dir).unwrap();
    let mut before = Vec::new();
    assert_eq!(vault.next_status(&mut before), VaultState::Watching);
    // Reconciled before it says it is watching.
    assert_eq!(before.len(), 1, "{before:?}");
    assert_eq!(before[0].change, VaultChange::Modified);
    assert_eq!(vault.watch.status().state, VaultState::Watching);
    assert_eq!(vault.store.search("unplugged", 10).unwrap().len(), 1);

    edit(Path::new(&meeting.vault_path), "- and after");
    assert_eq!(vault.next_update().meeting_id, meeting.id);
}

#[test]
fn a_folder_missing_at_start_is_waited_for() {
    let vault = Vault::new();
    let meeting = vault.meeting("Later", "");
    let away = vault.root.path().join("unplugged");
    fs::rename(&vault.dir, &away).unwrap();

    vault.watch.retarget(Some(&vault.dir)).unwrap();
    assert_eq!(vault.watch.status().state, VaultState::Missing);
    let mut before = Vec::new();
    assert_eq!(vault.next_status(&mut before), VaultState::Missing);
    assert!(vault.drain().is_empty());

    fs::rename(&away, &vault.dir).unwrap();
    assert_eq!(vault.next_status(&mut before), VaultState::Watching);
    assert!(before.is_empty(), "{before:?}");
    edit(Path::new(&meeting.vault_path), "- arrived");
    assert_eq!(vault.next_update().meeting_id, meeting.id);
}

#[test]
fn stopping_and_retargeting_stay_prompt_while_the_folder_is_missing() {
    let mut vault = Vault::new();
    // A long interval: stopping must not wait for the next check.
    vault.watch.check_every = Duration::from_secs(600);
    let gone = vault.root.path().join("never there");
    let other = vault.root.path().join("other");
    fs::create_dir(&other).unwrap();

    let started = Instant::now();
    vault.watch.retarget(Some(&gone)).unwrap();
    vault.watch.stop();
    vault.watch.retarget(Some(&gone)).unwrap();
    // From a missing folder to a present one, the window hears it.
    vault.watch.retarget(Some(&other)).unwrap();
    let mut before = Vec::new();
    while vault.next_status(&mut before) != VaultState::Watching {}
    vault.watch.retarget(Some(&gone)).unwrap();
    vault.watch.retarget(None).unwrap();
    while vault.next_status(&mut before) != VaultState::Unset {}
    assert_eq!(vault.watch.status().state, VaultState::Unset);
    vault.watch.retarget(Some(&gone)).unwrap();
    drop(vault.watch);
    assert!(started.elapsed() < Duration::from_secs(2));
}

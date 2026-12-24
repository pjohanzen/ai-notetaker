//! The file system side of the inbox: what in the folder counts, the hash of a file, where the
//! folder may be, and the one write the inbox ever makes there.

use std::{
    fs,
    io::{self, Read},
    os::{macos::fs::MetadataExt as _, unix::fs::MetadataExt as _},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use aws_lc_rs::digest::{Context, SHA256};

use super::records::Stamp;
use crate::{contracts::INBOX_IMPORTED_DIR, importer};

/// `st_flags` of a file whose bytes are only in the cloud. Opening it would download it.
const SF_DATALESS: u32 = 0x4000_0000;
/// Hidden by the Finder.
const UF_HIDDEN: u32 = 0x0000_8000;
const HASH_CHUNK: usize = 64 * 1024;
/// Far more files of one name than anyone keeps.
const MAX_SAME_NAME: u32 = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// The bytes are on this Mac.
    Local,
    /// Nothing in it yet.
    Empty,
    /// Only in the cloud: it waits until the system has it.
    Online,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub name: String,
    pub stamp: Stamp,
    pub kind: Kind,
}

/// `None` for a file that does not count at all.
fn kind_of(size: u64, flags: u32) -> Option<Kind> {
    if flags & UF_HIDDEN != 0 {
        None
    } else if flags & SF_DATALESS != 0 {
        Some(Kind::Online)
    } else if size == 0 {
        Some(Kind::Empty)
    } else {
        Some(Kind::Local)
    }
}

/// A regular file, never a symlink. Looks at it without opening it.
pub(crate) fn inspect(path: &Path) -> Option<(Stamp, Kind)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let stamp = Stamp {
        size: meta.len(),
        modified_ms: meta
            .mtime()
            .saturating_mul(1_000)
            .saturating_add(meta.mtime_nsec() / 1_000_000),
    };
    Some((stamp, kind_of(meta.len(), meta.st_flags())?))
}

/// The audio files directly in `folder`, oldest first.
pub(crate) fn list(folder: &Path) -> io::Result<Vec<Found>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        // A name that is not UTF-8 cannot be recorded. macOS volumes do not make them.
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') || !importer::is_importable(Path::new(&name)) {
            continue;
        }
        if let Some((stamp, kind)) = inspect(&entry.path()) {
            found.push(Found { name, stamp, kind });
        }
    }
    found.sort_by(|a, b| (a.stamp.modified_ms, &a.name).cmp(&(b.stamp.modified_ms, &b.name)));
    Ok(found)
}

/// SHA-256 as hex, in chunks. `None` when told to stop.
pub(crate) fn hash(path: &Path, stop: &AtomicBool) -> io::Result<Option<String>> {
    let mut file = fs::File::open(path)?;
    let mut context = Context::new(&SHA256);
    let mut chunk = vec![0; HASH_CHUNK];
    loop {
        if stop.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        context.update(&chunk[..read]);
    }
    let digest = context.finish();
    Ok(Some(
        digest
            .as_ref()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    ))
}

/// The device and inode of a folder, so that one that was replaced is noticed.
pub(crate) fn identity(folder: &Path) -> Option<(u64, u64)> {
    let meta = fs::metadata(folder).ok()?;
    meta.is_dir().then(|| (meta.dev(), meta.ino()))
}

/// Why the inbox must not work in `folder`, however it got there.
pub(crate) fn refusal(
    folder: &Path,
    vault: Option<&Path>,
    audio_dir: &Path,
) -> Option<&'static str> {
    let real = folder
        .canonicalize()
        .unwrap_or_else(|_| folder.to_path_buf());
    // By inode, because one folder has many spellings: case, Unicode form, firmlinks.
    let inside = |outer: &Path| {
        identity(outer).is_some_and(|outer| {
            real.ancestors()
                .any(|ancestor| identity(ancestor) == Some(outer))
        })
    };
    if vault.is_some_and(inside) {
        return Some("Choose a folder outside the vault for the Audio Inbox.");
    }
    if !audio_dir.as_os_str().is_empty() && inside(audio_dir) {
        return Some("Choose a folder other than the app's own recordings for the Audio Inbox.");
    }
    None
}

/// Renames `name` into `Imported/` under a free name. The message says why it could not.
pub(crate) fn move_to_imported(
    folder: &Path,
    name: &str,
    expected: Stamp,
    vault: Option<&Path>,
    audio_dir: &Path,
) -> Result<(), String> {
    let source = folder.join(name);
    let unchanged = || inspect(&source).is_some_and(|(stamp, _)| stamp == expected);
    if !unchanged() {
        return Err("it changed or went away after it was imported".into());
    }
    let imported = folder.join(INBOX_IMPORTED_DIR);
    match fs::create_dir(&imported) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.to_string()),
    }
    // A link would take the file somewhere else.
    if !fs::symlink_metadata(&imported).is_ok_and(|meta| meta.is_dir()) {
        return Err("it is not a folder".into());
    }
    if refusal(&imported, vault, audio_dir).is_some() {
        return Err("the app may not put files in that folder".into());
    }

    let stem = Path::new(name).file_stem().and_then(|stem| stem.to_str());
    let extension = Path::new(name).extension().and_then(|end| end.to_str());
    let (Some(stem), Some(extension)) = (stem, extension) else {
        return Err("its name has no extension".into());
    };
    for n in 1..MAX_SAME_NAME {
        let target = match n {
            1 => imported.join(name),
            n => imported.join(format!("{stem} {n}.{extension}")),
        };
        // Takes the name, so that the rename cannot land on somebody's file.
        match fs::File::options()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(placeholder) => drop(placeholder),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
        let moved = if unchanged() {
            fs::rename(&source, &target).map_err(|error| error.to_string())
        } else {
            Err("it changed or went away after it was imported".into())
        };
        // Ours, and still empty.
        if moved.is_err() && fs::symlink_metadata(&target).is_ok_and(|meta| meta.len() == 0) {
            let _ = fs::remove_file(&target);
        }
        return moved;
    }
    Err("there are too many files of that name".into())
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::symlink, process::Command};

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn only_local_files_with_bytes_are_ready_to_be_read() {
        assert_eq!(kind_of(5, 0), Some(Kind::Local));
        assert_eq!(kind_of(0, 0), Some(Kind::Empty));
        // An iCloud file that is listed with its full size and not downloaded.
        assert_eq!(kind_of(5, SF_DATALESS), Some(Kind::Online));
        assert_eq!(kind_of(5, UF_HIDDEN), None);
    }

    #[test]
    fn lists_visible_regular_audio_files_of_the_folder_itself() {
        let dir = TempDir::new().unwrap();
        let put = |name: &str, bytes: &[u8]| fs::write(dir.path().join(name), bytes).unwrap();
        put("a.m4a", b"a");
        put("b.MP3", b"b");
        put("empty.wav", b"");
        put("notes.md", b"n");
        put(".hidden.m4a", b"h");
        put(".a.m4a.icloud", b"i");
        put("c.m4a.download", b"d");
        put("finder-hidden.m4a", b"f");
        fs::create_dir(dir.path().join("folder.m4a")).unwrap();
        fs::create_dir(dir.path().join("sub")).unwrap();
        put("sub/deep.m4a", b"s");
        symlink(dir.path().join("a.m4a"), dir.path().join("link.m4a")).unwrap();
        let hidden = Command::new("/usr/bin/chflags")
            .arg("hidden")
            .arg(dir.path().join("finder-hidden.m4a"))
            .status()
            .unwrap();
        assert!(hidden.success());

        let mut found: Vec<(String, u64, Kind)> = list(dir.path())
            .unwrap()
            .into_iter()
            .map(|found| (found.name, found.stamp.size, found.kind))
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            found,
            [
                ("a.m4a".to_owned(), 1, Kind::Local),
                ("b.MP3".to_owned(), 1, Kind::Local),
                ("empty.wav".to_owned(), 0, Kind::Empty),
            ]
        );
        assert_eq!(inspect(&dir.path().join("link.m4a")), None);
    }

    #[test]
    fn hashes_in_chunks_and_stops_when_told() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("a.wav");
        fs::write(&path, b"abc").unwrap();
        let go = AtomicBool::new(false);
        assert_eq!(
            hash(&path, &go).unwrap().as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        // Longer than one chunk.
        fs::write(&path, vec![b'a'; 1_000_000]).unwrap();
        assert_eq!(
            hash(&path, &go).unwrap().as_deref(),
            Some("cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0")
        );
        assert_eq!(hash(&path, &AtomicBool::new(true)).unwrap(), None);
    }

    #[test]
    fn the_vault_and_our_recordings_are_refused_under_any_spelling() {
        let root = TempDir::new().unwrap();
        let (vault, audio, inbox) = (
            root.path().join("vault"),
            root.path().join("audio"),
            root.path().join("inbox"),
        );
        for dir in [&vault, &audio, &inbox] {
            fs::create_dir(dir).unwrap();
        }
        fs::create_dir(vault.join("Memos")).unwrap();
        symlink(&vault, root.path().join("shortcut")).unwrap();
        let refused = |folder: &Path| refusal(folder, Some(&vault), &audio).is_some();
        assert!(refused(&vault));
        assert!(refused(&vault.join("Memos")));
        assert!(refused(&root.path().join("shortcut/Memos")));
        // The usual Mac volume ignores case, and so must this.
        if root.path().join("VAULT").is_dir() {
            assert!(refused(&root.path().join("VAULT/memos")));
        }
        assert!(refused(&audio));
        assert!(!refused(&inbox));
        // The vault below the inbox is not the inbox being in the vault.
        assert!(!refused(root.path()));
        assert!(refusal(&inbox, None, Path::new("")).is_none());
    }

    fn stamp_of(path: &Path) -> Stamp {
        inspect(path).unwrap().0
    }

    #[test]
    fn a_move_takes_a_free_name_and_overwrites_nothing() {
        let dir = TempDir::new().unwrap();
        let folder = dir.path();
        let audio = folder.join("nowhere");
        fs::create_dir(folder.join("Imported")).unwrap();
        fs::write(folder.join("Imported/memo.m4a"), b"older").unwrap();
        fs::write(folder.join("Imported/memo 2.m4a"), b"old").unwrap();
        fs::write(folder.join("memo.m4a"), b"new").unwrap();
        let stamp = stamp_of(&folder.join("memo.m4a"));
        move_to_imported(folder, "memo.m4a", stamp, None, &audio).unwrap();
        assert!(!folder.join("memo.m4a").exists());
        let read = |name: &str| fs::read(folder.join(name)).unwrap();
        assert_eq!(read("Imported/memo.m4a"), b"older");
        assert_eq!(read("Imported/memo 2.m4a"), b"old");
        assert_eq!(read("Imported/memo 3.m4a"), b"new");
    }

    #[test]
    fn a_move_that_cannot_happen_leaves_everything_as_it_was() {
        let dir = TempDir::new().unwrap();
        let folder = dir.path().join("inbox");
        let elsewhere = dir.path().join("elsewhere");
        let vault = dir.path().join("vault");
        for dir in [&folder, &elsewhere, &vault] {
            fs::create_dir(dir).unwrap();
        }
        let audio = dir.path().join("audio");
        let file = folder.join("memo.m4a");
        fs::write(&file, b"new").unwrap();
        let stamp = stamp_of(&file);

        // The file is not the one that was imported.
        let other = Stamp { size: 99, ..stamp };
        assert!(move_to_imported(&folder, "memo.m4a", other, None, &audio).is_err());
        // `Imported` is a file.
        fs::write(folder.join("Imported"), b"mine").unwrap();
        assert!(move_to_imported(&folder, "memo.m4a", stamp, None, &audio).is_err());
        assert_eq!(fs::read(folder.join("Imported")).unwrap(), b"mine");
        fs::remove_file(folder.join("Imported")).unwrap();
        // `Imported` leads out of the folder.
        symlink(&elsewhere, folder.join("Imported")).unwrap();
        assert!(move_to_imported(&folder, "memo.m4a", stamp, None, &audio).is_err());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
        fs::remove_file(folder.join("Imported")).unwrap();
        // `Imported` is the vault.
        let inner = folder.join("Imported");
        fs::create_dir(&inner).unwrap();
        let refused = move_to_imported(&folder, "memo.m4a", stamp, Some(&inner), &audio);
        assert!(refused.is_err());
        assert_eq!(fs::read_dir(&inner).unwrap().count(), 0);
        assert_eq!(fs::read(&file).unwrap(), b"new");
    }
}

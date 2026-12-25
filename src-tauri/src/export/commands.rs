//! Copy and export commands. Owned by `export-clipboard`.

use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use objc2_foundation::{
    NSFileManager, NSSearchPathDirectory, NSSearchPathDomainMask, NSString, NSURL,
};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;
use uuid::Uuid;

use crate::{
    commands::{self, AppState},
    contracts::{AppError, AppResult, CopyFormat, NoteSource},
    storage::{MAX_FILE_STEM_BYTES, Store, safe_file_stem},
};

use super::{
    markdown::render_rich,
    pasteboard::{PasteboardPayload, write_general_pasteboard},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedNote {
    pub text: String,
    pub meeting_title: String,
    pub source_label: String,
}

/// Reads the saved note text from the Store, never from the UI.
pub(crate) fn resolve_note(
    store: &Store,
    meeting_id: &str,
    source: &NoteSource,
) -> AppResult<ResolvedNote> {
    let detail = store.meeting(meeting_id)?;
    let meeting_title = detail.meeting.title;

    match source {
        NoteSource::Enhanced => {
            let text = detail
                .enhanced_notes
                .filter(|notes| !notes.trim().is_empty())
                .ok_or_else(|| {
                    AppError::NotFound("This meeting has no enhanced notes yet.".into())
                })?;
            Ok(ResolvedNote {
                text,
                meeting_title,
                source_label: "Enhanced Notes".into(),
            })
        }
        NoteSource::Raw => {
            if detail.raw_notes.trim().is_empty() {
                return Err(AppError::InvalidInput("There are no notes to copy.".into()));
            }
            Ok(ResolvedNote {
                text: detail.raw_notes,
                meeting_title,
                source_label: "My Notes".into(),
            })
        }
        NoteSource::RecipeRun { run_id } => {
            let run = store.recipe_run(run_id)?;
            if run.meeting_id != meeting_id {
                return Err(AppError::NotFound(format!(
                    "Recipe run not found: {run_id}"
                )));
            }
            if run.output.trim().is_empty() {
                return Err(AppError::InvalidInput("There are no notes to copy.".into()));
            }
            Ok(ResolvedNote {
                text: run.output,
                meeting_title,
                source_label: run.recipe_name,
            })
        }
    }
}

/// Builds the suggested `.md` file name for `export_note`. A long title is shortened first, so
/// the label that tells one export of a meeting from another is not the part cut off.
pub(crate) fn export_file_name(meeting_title: &str, source_label: &str) -> String {
    let mut title_stem = safe_file_stem(meeting_title);
    let label_stem = safe_file_stem(source_label);
    let room = MAX_FILE_STEM_BYTES.saturating_sub(" - ".len() + label_stem.len());
    if room > 0 && title_stem.len() > room {
        let cut = (0..=room)
            .rev()
            .find(|&at| title_stem.is_char_boundary(at))
            .unwrap_or(0);
        title_stem.truncate(cut);
        title_stem.truncate(title_stem.trim_end().len());
    }
    if title_stem.is_empty() {
        return format!("{label_stem}.md");
    }
    let combined = format!("{title_stem} - {label_stem}");
    let stem = safe_file_stem(&combined);
    format!("{stem}.md")
}

/// Ensures exported Markdown ends with a trailing newline.
pub(crate) fn export_markdown_body(text: &str) -> String {
    if text.ends_with('\n') {
        text.to_owned()
    } else {
        format!("{text}\n")
    }
}

/// What each copy format puts on the pasteboard.
pub(crate) fn copy_payload(text: String, format: CopyFormat) -> PasteboardPayload {
    match format {
        CopyFormat::Rich => {
            let rich = render_rich(&text);
            PasteboardPayload::Rich {
                html: rich.html,
                plain: rich.plain,
            }
        }
        CopyFormat::Markdown => PasteboardPayload::Plain(text),
    }
}

/// The longest name APFS allows, in bytes.
const MAX_NAME_BYTES: usize = 255;

/// The steps of [`write_export`] that touch the disk, so tests can make each one fail.
trait ExportDisk {
    fn create_new(&self, path: &Path) -> io::Result<File> {
        open_new(path)
    }

    fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
        write_synced(file, bytes)
    }

    fn replacement_folder(&self, dest: &Path) -> io::Result<PathBuf> {
        replacement_folder(dest)
    }
}

struct Disk;
impl ExportDisk for Disk {}

fn open_new(path: &Path) -> io::Result<File> {
    OpenOptions::new().write(true).create_new(true).open(path)
}

fn write_synced(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    file.write_all(bytes)?;
    file.sync_all()
}

/// Saves to the path the Save panel returned. An existing file is never opened for writing: the
/// bytes go to a new file that is renamed over it, so any failure leaves it as it was.
///
/// The new file is a hidden sibling. A protected folder can refuse that, so next comes the folder
/// macOS offers for replacing a file, on the same volume, and last, only when nothing is at the
/// destination yet, the destination itself.
///
/// A symlink at the destination is replaced by the file: the Save panel named the link, and what it
/// points at, anywhere on the Mac, is not ours to change.
pub(crate) fn write_export(dest: &Path, bytes: &[u8]) -> AppResult<()> {
    write_export_on(&Disk, dest, bytes)
}

fn write_export_on(disk: &impl ExportDisk, dest: &Path, bytes: &[u8]) -> AppResult<()> {
    let failed =
        |err: io::Error| AppError::Storage(format!("Could not save the exported file: {err}"));
    let refused = || {
        AppError::Storage(
            "macOS did not allow replacing that file, so it is unchanged. Choose another folder."
                .into(),
        )
    };
    let name = dest
        .file_name()
        .ok_or_else(|| AppError::Storage("Could not use the chosen path.".into()))?;
    let temp = temp_name(&name.to_string_lossy());
    let existing = fs::symlink_metadata(dest).ok();
    // Only a file's mode is worth keeping; a symlink's says nothing.
    let mode = existing
        .as_ref()
        .filter(|meta| meta.is_file())
        .map(fs::Metadata::permissions);

    match replace_through(
        disk,
        &dest.with_file_name(&temp),
        dest,
        bytes,
        mode.as_ref(),
    ) {
        Ok(()) => return Ok(()),
        Err(err) if err.kind() != io::ErrorKind::PermissionDenied => return Err(failed(err)),
        Err(_) => {}
    }

    match disk.replacement_folder(dest) {
        Ok(folder) => {
            let replaced = replace_through(disk, &folder.join(&temp), dest, bytes, mode.as_ref());
            // Empty by now. Nothing else in it would be ours to delete.
            let _ = fs::remove_dir(&folder);
            match replaced {
                Ok(()) => return Ok(()),
                Err(err) if err.kind() != io::ErrorKind::PermissionDenied => {
                    return Err(failed(err));
                }
                Err(_) => {}
            }
        }
        Err(err) => eprintln!("export: macOS offers no folder to replace the file from: {err}"),
    }

    // `create_new` cannot touch anything that is there.
    let mut file = match disk.create_new(dest) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists || existing.is_some() => {
            return Err(refused());
        }
        Err(err) => return Err(failed(err)),
    };
    disk.write(&mut file, bytes).map_err(|err| {
        let _ = fs::remove_file(dest);
        failed(err)
    })
}

/// Writes `temp` and renames it over `dest`. On failure `temp` is gone and `dest` untouched.
fn replace_through(
    disk: &impl ExportDisk,
    temp: &Path,
    dest: &Path,
    bytes: &[u8],
    mode: Option<&Permissions>,
) -> io::Result<()> {
    let mut file = disk.create_new(temp)?;
    let replaced = disk
        .write(&mut file, bytes)
        .and_then(|()| mode.map_or(Ok(()), |mode| file.set_permissions(mode.clone())))
        .and_then(|()| fs::rename(temp, dest));
    if replaced.is_err() {
        let _ = fs::remove_file(temp);
    }
    replaced
}

/// `.<name>.<uuid>.tmp`, with the name shortened when the whole would be too long for a file.
fn temp_name(name: &str) -> String {
    let tail = format!(".{}.tmp", Uuid::new_v4());
    let mut room = (MAX_NAME_BYTES - 1 - tail.len()).min(name.len());
    while !name.is_char_boundary(room) {
        room -= 1;
    }
    format!(".{}{tail}", &name[..room])
}

/// A new, empty folder on `dest`'s volume, made by macOS for replacing that file.
fn replacement_folder(dest: &Path) -> io::Result<PathBuf> {
    let dest = dest
        .to_str()
        .ok_or_else(|| io::Error::other("the path is not text"))?;
    objc2::rc::autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(dest));
        let folder = NSFileManager::defaultManager()
            .URLForDirectory_inDomain_appropriateForURL_create_error(
                NSSearchPathDirectory::ItemReplacementDirectory,
                NSSearchPathDomainMask::UserDomainMask,
                Some(&url),
                true,
            )
            .map_err(|err| io::Error::other(err.localizedDescription().to_string()))?;
        folder
            .path()
            .map(|path| PathBuf::from(path.to_string()))
            .ok_or_else(|| io::Error::other("macOS named no folder"))
    })
}

/// Copies the saved text of a meeting: `Rich` puts HTML and plain text without citations on the
/// pasteboard, `Markdown` the Markdown as saved. `NotFound` for a missing note or a recipe run of
/// another meeting.
#[tauri::command]
pub async fn copy_note(
    app: AppHandle,
    state: State<'_, AppState>,
    meeting_id: String,
    source: NoteSource,
    format: CopyFormat,
) -> AppResult<()> {
    let store = Arc::clone(&state.store);
    let resolved = commands::blocking(move || resolve_note(&store, &meeting_id, &source)).await?;

    // Store lock is released before converting or touching the pasteboard.
    write_general_pasteboard(&app, copy_payload(resolved.text, format)).await
}

/// Saves the Markdown, citations included, where the user picks in the Save panel. `None` when
/// the panel was cancelled; otherwise the file name written.
#[tauri::command]
pub async fn export_note(
    app: AppHandle,
    state: State<'_, AppState>,
    meeting_id: String,
    source: NoteSource,
) -> AppResult<Option<String>> {
    let store = Arc::clone(&state.store);
    let resolved = commands::blocking(move || resolve_note(&store, &meeting_id, &source)).await?;

    let suggested_name = export_file_name(&resolved.meeting_title, &resolved.source_label);
    let content = export_markdown_body(&resolved.text);

    // Store lock is released; run the blocking Save panel and the write off the main thread.
    commands::blocking(move || {
        let picked = app
            .dialog()
            .file()
            .set_file_name(&suggested_name)
            .add_filter("Markdown", &["md"])
            .blocking_save_file();

        let Some(file_path) = picked else {
            return Ok(None);
        };
        let dest = file_path
            .into_path()
            .map_err(|err| AppError::Storage(format!("Could not use the chosen path: {err}")))?;
        write_export(&dest, content.as_bytes())?;
        let written_name = dest
            .file_name()
            .and_then(|name| name.to_str())
            .map(ToOwned::to_owned)
            .unwrap_or(suggested_name);
        Ok(Some(written_name))
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    };

    use tempfile::TempDir;

    use super::*;

    const OLD: &[u8] = b"the old export\n";
    const NEW: &[u8] = b"the new export\n";

    /// A disk that refuses or fails where a test says.
    #[derive(Default)]
    struct Faulty {
        /// No new file in this folder whose name ends in `.tmp`.
        no_sibling_in: Option<PathBuf>,
        /// No temporary file anywhere.
        no_temp_files: bool,
        /// Every write stops half way, as on a full disk.
        full: bool,
        folders: RefCell<Vec<PathBuf>>,
    }

    impl ExportDisk for Faulty {
        fn create_new(&self, path: &Path) -> io::Result<File> {
            let temp = path.extension().is_some_and(|ext| ext == "tmp");
            let sibling = temp && path.parent() == self.no_sibling_in.as_deref();
            if sibling || (temp && self.no_temp_files) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            open_new(path)
        }

        fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
            if self.full {
                file.write_all(&bytes[..bytes.len() / 2])?;
                return Err(io::ErrorKind::StorageFull.into());
            }
            write_synced(file, bytes)
        }

        fn replacement_folder(&self, dest: &Path) -> io::Result<PathBuf> {
            let folder = replacement_folder(dest)?;
            self.folders.borrow_mut().push(folder.clone());
            Ok(folder)
        }
    }

    impl Faulty {
        fn assert_folders_removed(&self) {
            for folder in self.folders.borrow().iter() {
                assert!(!folder.exists(), "left behind: {}", folder.display());
            }
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, Permissions::from_mode(mode)).unwrap();
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().mode() & 0o7777
    }

    /// A folder with an old export in it.
    fn old_export() -> (TempDir, PathBuf) {
        let dir = TempDir::new().unwrap();
        let dest = dir.path().join("notes.md");
        fs::write(&dest, OLD).unwrap();
        (dir, dest)
    }

    #[test]
    fn a_replaced_file_keeps_its_mode_and_is_never_written_into() {
        let (dir, dest) = old_export();
        set_mode(&dest, 0o640);
        // A second name for the old file shows whether anything wrote into it.
        let witness = dir.path().join("witness");
        fs::hard_link(&dest, &witness).unwrap();

        write_export(&dest, NEW).unwrap();

        assert_eq!(fs::read(&dest).unwrap(), NEW);
        assert_eq!(mode(&dest), 0o640);
        assert_eq!(fs::read(&witness).unwrap(), OLD);
        assert_eq!(names(dir.path()), ["notes.md", "witness"]);
    }

    #[test]
    fn a_full_disk_leaves_the_old_file_and_no_leftovers() {
        let (dir, dest) = old_export();
        let disk = Faulty {
            full: true,
            ..Faulty::default()
        };
        let err = write_export_on(&disk, &dest, NEW).unwrap_err();
        assert!(matches!(err, AppError::Storage(_)), "{err:?}");
        assert_eq!(fs::read(&dest).unwrap(), OLD);
        assert_eq!(names(dir.path()), ["notes.md"]);
        // It was not mistaken for a protected folder.
        assert!(disk.folders.borrow().is_empty());

        // The same from the replacement folder.
        let disk = Faulty {
            full: true,
            no_sibling_in: Some(dir.path().to_owned()),
            ..Faulty::default()
        };
        assert!(write_export_on(&disk, &dest, NEW).is_err());
        assert_eq!(fs::read(&dest).unwrap(), OLD);
        assert_eq!(names(dir.path()), ["notes.md"]);
        assert_eq!(disk.folders.borrow().len(), 1);
        disk.assert_folders_removed();
    }

    #[test]
    fn a_folder_that_refuses_a_sibling_is_written_from_the_replacement_folder() {
        let (dir, dest) = old_export();
        set_mode(&dest, 0o600);
        let disk = Faulty {
            no_sibling_in: Some(dir.path().to_owned()),
            ..Faulty::default()
        };
        write_export_on(&disk, &dest, NEW).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), NEW);
        assert_eq!(mode(&dest), 0o600);
        assert_eq!(names(dir.path()), ["notes.md"]);
        assert_eq!(disk.folders.borrow().len(), 1);
        disk.assert_folders_removed();
    }

    #[test]
    fn with_no_temporary_file_anywhere_only_a_new_destination_is_written() {
        let (dir, dest) = old_export();
        let disk = Faulty {
            no_temp_files: true,
            ..Faulty::default()
        };
        let err = write_export_on(&disk, &dest, NEW).unwrap_err();
        assert!(err.to_string().contains("did not allow replacing"), "{err}");
        assert_eq!(fs::read(&dest).unwrap(), OLD);
        assert_eq!(names(dir.path()), ["notes.md"]);
        disk.assert_folders_removed();

        let fresh = dir.path().join("fresh.md");
        write_export_on(&disk, &fresh, NEW).unwrap();
        assert_eq!(fs::read(&fresh).unwrap(), NEW);

        // A failure while writing it takes the half file away again.
        let disk = Faulty {
            no_temp_files: true,
            full: true,
            ..Faulty::default()
        };
        assert!(write_export_on(&disk, &dir.path().join("half.md"), NEW).is_err());
        assert_eq!(names(dir.path()), ["fresh.md", "notes.md"]);
    }

    /// The real refusal, not an injected one: the folder cannot be written to.
    #[test]
    fn a_read_only_folder_keeps_the_old_file() {
        let (dir, dest) = old_export();
        set_mode(dir.path(), 0o500);
        let disk = Faulty::default();
        let replaced = write_export_on(&disk, &dest, NEW);
        let created = write_export_on(&disk, &dir.path().join("fresh.md"), NEW);
        let kept = (fs::read(&dest).unwrap(), names(dir.path()));
        set_mode(dir.path(), 0o700);

        let err = replaced.unwrap_err();
        assert!(err.to_string().contains("did not allow replacing"), "{err}");
        assert!(matches!(created, Err(AppError::Storage(_))), "{created:?}");
        assert_eq!(kept, (OLD.to_vec(), vec!["notes.md".to_owned()]));
        disk.assert_folders_removed();
    }

    #[test]
    fn a_symlink_is_replaced_and_what_it_points_at_is_not() {
        let dir = TempDir::new().unwrap();
        let elsewhere = dir.path().join("elsewhere.md");
        fs::write(&elsewhere, OLD).unwrap();
        let dest = dir.path().join("notes.md");
        symlink(&elsewhere, &dest).unwrap();

        write_export(&dest, NEW).unwrap();

        assert!(fs::symlink_metadata(&dest).unwrap().is_file());
        assert_eq!(fs::read(&dest).unwrap(), NEW);
        assert_eq!(fs::read(&elsewhere).unwrap(), OLD);
        assert_eq!(names(dir.path()), ["elsewhere.md", "notes.md"]);
    }

    #[test]
    fn the_longest_names_still_save() {
        let dir = TempDir::new().unwrap();
        // 255 bytes, with a two-byte letter where a shortened name would be cut.
        let name = format!("{}é{}.md", "a".repeat(212), "b".repeat(38));
        assert_eq!(name.len(), 255);
        let dest = dir.path().join(&name);
        write_export(&dest, OLD).unwrap();
        write_export(&dest, NEW).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), NEW);
        assert_eq!(names(dir.path()), [name]);
    }

    #[test]
    fn the_replacement_folder_is_on_the_same_volume() {
        let (dir, dest) = old_export();
        let folder = replacement_folder(&dest).unwrap();
        let same = fs::metadata(&folder).unwrap().dev() == fs::metadata(dir.path()).unwrap().dev();
        fs::remove_dir(&folder).unwrap();
        assert!(same);
    }

    #[test]
    fn export_names_combine_title_and_label() {
        assert_eq!(
            export_file_name("Weekly Sync", "Enhanced Notes"),
            "Weekly Sync - Enhanced Notes.md"
        );
    }

    #[test]
    fn export_name_never_leads_with_a_dash_when_the_title_truncates_to_nothing() {
        // 95 bytes of label plus " - " leaves 2 bytes of room for the title.
        let label = "r".repeat(95);
        let name = export_file_name("🎧", &label);
        assert_eq!(name, format!("{label}.md"));
        assert!(!name.starts_with("- "), "{name}");
        assert!(name.starts_with("rr"), "{name}");
        assert!(name.len() <= MAX_FILE_STEM_BYTES + 3, "{name}");
    }

    #[test]
    fn export_name_sanitizes_a_recipe_label_before_measuring_room() {
        let name = export_file_name("Sync", "To: a/b");
        assert_eq!(name, "Sync - To- a-b.md");
        assert!(!name.contains('/') && !name.contains(':'), "{name}");

        let long_label = format!("{}: a/b", "x".repeat(90));
        let name = export_file_name("🎧", &long_label);
        assert_eq!(name, format!("{}- a-b.md", "x".repeat(90)), "{name}");
        assert!(name.len() <= MAX_FILE_STEM_BYTES + 3, "{name}");
        assert!(!name.starts_with('-'), "{name}");
    }

    #[test]
    fn export_name_keeps_the_title_visible_with_a_huge_label() {
        let name = export_file_name("Title", &"r".repeat(300));
        assert!(
            name.starts_with("Title - rr") && name.len() <= 103,
            "{name}"
        );
    }
}

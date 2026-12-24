//! Phase 4 QA-1 adversarial tests for atomic export writes and real OS failure modes.

use std::{
    fs::{self, Permissions},
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

use tempfile::TempDir;

use crate::contracts::AppError;

use super::commands::write_export;

const OLD: &[u8] = b"original export bytes\n";
const NEW: &[u8] = b"replacement export bytes\n";

fn entries(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

#[test]
fn qa4_export_dest_is_folder_dangling_symlink_or_symlink_to_folder() {
    // 1. Destination is an existing folder: rename fails, folder untouched, no temp left.
    let dir = TempDir::new().unwrap();
    let folder = dir.path().join("report.md");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("keep.txt"), b"keep").unwrap();
    assert!(write_export(&folder, NEW).is_err());
    assert!(folder.is_dir());
    assert_eq!(fs::read(folder.join("keep.txt")).unwrap(), b"keep");
    assert_eq!(entries(dir.path()), ["report.md"]);

    // 2. Destination is a dangling symlink: replaced cleanly with regular file.
    let dir2 = TempDir::new().unwrap();
    let dangling = dir2.path().join("dangling.md");
    symlink(dir2.path().join("missing-target.md"), &dangling).unwrap();
    write_export(&dangling, NEW).unwrap();
    assert!(fs::symlink_metadata(&dangling).unwrap().is_file());
    assert_eq!(fs::read(&dangling).unwrap(), NEW);
    assert!(!dir2.path().join("missing-target.md").exists());

    // 3. Destination is a symlink to a folder: symlink replaced, target folder untouched.
    let dir3 = TempDir::new().unwrap();
    let real_dir = dir3.path().join("real-dir");
    fs::create_dir(&real_dir).unwrap();
    fs::write(real_dir.join("inside.txt"), b"safe").unwrap();
    let link = dir3.path().join("link.md");
    symlink(&real_dir, &link).unwrap();
    write_export(&link, NEW).unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_file());
    assert_eq!(fs::read(&link).unwrap(), NEW);
    assert_eq!(fs::read(real_dir.join("inside.txt")).unwrap(), b"safe");
}

#[test]
fn qa4_export_replaces_readonly_file_and_keeps_readonly_mode() {
    let dir = TempDir::new().unwrap();
    let dest = dir.path().join("locked.md");
    fs::write(&dest, OLD).unwrap();
    fs::set_permissions(&dest, Permissions::from_mode(0o444)).unwrap();

    write_export(&dest, NEW).unwrap();
    assert_eq!(fs::read(&dest).unwrap(), NEW);
    let mode = fs::metadata(&dest).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode, 0o444);
    assert_eq!(entries(dir.path()), ["locked.md"]);

    fs::set_permissions(&dest, Permissions::from_mode(0o644)).unwrap();
}

#[test]
fn qa4_export_readonly_folder_preserves_old_file_and_leaves_no_temp() {
    let dir = TempDir::new().unwrap();
    let dest = dir.path().join("existing.md");
    fs::write(&dest, OLD).unwrap();
    fs::set_permissions(dir.path(), Permissions::from_mode(0o500)).unwrap();

    let res = write_export(&dest, NEW);
    let after_bytes = fs::read(&dest).unwrap();
    let after_entries = entries(dir.path());
    fs::set_permissions(dir.path(), Permissions::from_mode(0o700)).unwrap();

    assert!(matches!(res, Err(AppError::Storage(_))), "{res:?}");
    assert_eq!(after_bytes, OLD);
    assert_eq!(after_entries, ["existing.md"]);
}

#[test]
fn qa4_export_missing_parent_dir_returns_error_without_creating_anything() {
    let dir = TempDir::new().unwrap();
    let dest = dir.path().join("nonexistent/report.md");
    let err = write_export(&dest, NEW).unwrap_err();
    assert!(matches!(err, AppError::Storage(_)), "{err:?}");
    assert!(!dir.path().join("nonexistent").exists());
}

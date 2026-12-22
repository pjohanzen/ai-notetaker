//! Audio retention expiry calculation, confined audio deletion, and macOS Trash seam.

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path};

use chrono::{DateTime, Duration, SecondsFormat, Utc};

use crate::contracts::{AppError, AppResult, AudioRetention};

pub(crate) type TrashFn = Box<dyn Fn(&Path) -> AppResult<()> + Send + Sync>;

pub(crate) fn compute_expiry(
    finished_at: DateTime<Utc>,
    retention: AudioRetention,
) -> Option<String> {
    let days = match retention {
        AudioRetention::Days7 => 7,
        AudioRetention::Days14 => 14,
        AudioRetention::Days30 => 30,
        AudioRetention::AfterEnhancement => return None,
    };
    Some((finished_at + Duration::days(days)).to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// Returns `true` when `expires_at` parses as a valid RFC 3339 timestamp at or before `now`.
pub(crate) fn is_expired(expires_at: &str, now: DateTime<Utc>) -> AppResult<bool> {
    let parsed = DateTime::parse_from_rfc3339(expires_at).map_err(|e| {
        AppError::Storage(format!(
            "Invalid audio_expires_at timestamp '{expires_at}': {e}"
        ))
    })?;
    Ok(parsed.with_timezone(&Utc) <= now)
}

/// Deletes `candidate` only if it resolves to a regular file strictly inside `audio_dir`,
/// with no `..` components and no symlinks at the target or inside `audio_dir`.
/// A missing file counts as already purged and returns `Ok(())`.
pub(crate) fn delete_audio_file(audio_dir: &Path, candidate: &str) -> AppResult<()> {
    let path = Path::new(candidate);

    if !path.is_absolute() {
        return Err(AppError::InvalidInput(format!(
            "Refusing to delete relative audio path: {candidate}"
        )));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(AppError::InvalidInput(format!(
            "Refusing to delete audio path containing '..': {candidate}"
        )));
    }

    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if let Ok(canon_audio_dir) = fs::canonicalize(audio_dir) {
                let mut ancestor = path.parent();
                while let Some(dir) = ancestor {
                    if let Ok(canon_dir) = fs::canonicalize(dir) {
                        if !canon_dir.starts_with(&canon_audio_dir) {
                            return Err(AppError::InvalidInput(format!(
                                "Refusing to delete audio path outside audio directory: {candidate}"
                            )));
                        }
                        break;
                    }
                    ancestor = dir.parent();
                }
            }
            return Ok(());
        }
        Err(err) => {
            return Err(AppError::Storage(format!(
                "Could not inspect audio file {candidate}: {err}"
            )));
        }
    };

    if meta.file_type().is_symlink() {
        return Err(AppError::InvalidInput(format!(
            "Refusing to delete symlink audio path: {candidate}"
        )));
    }
    if !meta.is_file() {
        return Err(AppError::InvalidInput(format!(
            "Refusing to delete non-file audio path: {candidate}"
        )));
    }

    let canon_audio_dir = fs::canonicalize(audio_dir).map_err(|err| {
        AppError::Storage(format!(
            "Could not resolve audio directory {}: {err}",
            audio_dir.display()
        ))
    })?;

    let parent = path.parent().ok_or_else(|| {
        AppError::InvalidInput(format!(
            "Refusing to delete audio path without parent directory: {candidate}"
        ))
    })?;
    let canon_parent = fs::canonicalize(parent).map_err(|err| {
        AppError::Storage(format!(
            "Could not resolve audio file parent directory for {candidate}: {err}"
        ))
    })?;
    if !canon_parent.starts_with(&canon_audio_dir) {
        return Err(AppError::InvalidInput(format!(
            "Refusing to delete audio path outside audio directory: {candidate}"
        )));
    }

    // Walk every intermediate directory inside audio_dir on the unresolved path
    // so symlinks inside audio_dir pointing elsewhere inside audio_dir are also refused.
    let raw_rel_parent = parent
        .strip_prefix(audio_dir)
        .map(|rel| (audio_dir, rel))
        .or_else(|_| {
            parent
                .strip_prefix(&canon_audio_dir)
                .map(|rel| (&*canon_audio_dir, rel))
        });
    if let Ok((base, rel_parent)) = raw_rel_parent {
        let mut cursor = base.to_path_buf();
        for component in rel_parent.components() {
            cursor.push(component);
            let dir_meta = fs::symlink_metadata(&cursor).map_err(|err| {
                AppError::Storage(format!(
                    "Could not inspect audio subdirectory {}: {err}",
                    cursor.display()
                ))
            })?;
            if dir_meta.file_type().is_symlink() {
                return Err(AppError::InvalidInput(format!(
                    "Refusing to delete audio file inside symlinked directory: {candidate}"
                )));
            }
        }
    }

    let canon_file = fs::canonicalize(path).map_err(|err| {
        AppError::Storage(format!("Could not resolve audio file {candidate}: {err}"))
    })?;
    if !canon_file.starts_with(&canon_audio_dir) || canon_file == canon_audio_dir {
        return Err(AppError::InvalidInput(format!(
            "Refusing to delete audio path outside audio directory: {candidate}"
        )));
    }

    match fs::remove_file(&canon_file) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(AppError::Storage(format!(
            "Could not delete audio file {candidate}: {err}"
        ))),
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn trash_file(path: &Path) -> AppResult<()> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};

    let path_str = path
        .to_str()
        .ok_or_else(|| AppError::Storage(format!("Path is not valid UTF-8: {}", path.display())))?;
    let ns_path = NSString::from_str(path_str);
    let url = NSURL::fileURLWithPath(&ns_path);
    let manager = NSFileManager::defaultManager();
    manager
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|error| {
            AppError::Storage(format!(
                "Could not move {} to Trash: {}",
                path.display(),
                error.localizedDescription()
            ))
        })
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn trash_file(path: &Path) -> AppResult<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(AppError::Storage(format!(
            "Could not remove {}: {err}",
            path.display()
        ))),
    }
}

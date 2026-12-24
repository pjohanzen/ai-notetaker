//! Spaces: folders of the vault that hold meetings. The path rules below are the only ones, for
//! the vault, the watcher, the Audio Inbox and MCP. The `Store` methods are owned by
//! `spaces-join-calendar`.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, OpenOptions},
    io,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

use chrono::{SecondsFormat, Utc};
use objc2::rc::autoreleasepool;
use objc2_foundation::NSString;
use rusqlite::{Connection, params};

use crate::contracts::{AppError, AppResult, Meeting, SPACE_MAX_DEPTH, Space};

use super::{
    Store,
    db::{self, storage_err},
    vault,
};

/// The longest name APFS allows, in bytes.
const MAX_NAME_BYTES: usize = 255;

/// A folder below the vault, as `Clients/Acme`. Empty for the vault folder itself. Every part is a
/// visible name, so a parsed path can never point outside the vault by itself; symlinks are
/// checked by [`resolve_space`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct SpacePath(String);

impl SpacePath {
    /// Reads a relative path. `InvalidInput` for an absolute one, for `.` and `..`, for a hidden
    /// or unusable name, and for more than [`SPACE_MAX_DEPTH`] parts.
    pub(crate) fn parse(raw: &str) -> AppResult<Self> {
        if raw.is_empty() {
            return Ok(Self::default());
        }
        let parts: Vec<&str> = raw.split('/').collect();
        if parts.len() > SPACE_MAX_DEPTH {
            return Err(AppError::InvalidInput(format!(
                "A Space can be at most {SPACE_MAX_DEPTH} folders deep."
            )));
        }
        for part in &parts {
            let usable = !part.is_empty()
                && !part.starts_with('.')
                && part.len() <= MAX_NAME_BYTES
                && !part.contains('\\')
                && !part.chars().any(char::is_control)
                && !part.trim().is_empty();
            if !usable {
                return Err(AppError::InvalidInput(format!(
                    "\"{}\" is not a folder inside your vault.",
                    raw.escape_debug()
                )));
            }
        }
        Ok(Self(raw.to_owned()))
    }

    /// As `parse`, for a folder about to be created: every name must also be one that meeting
    /// files use, so it works on other systems and in other apps.
    pub(crate) fn parse_new(raw: &str) -> AppResult<Self> {
        let trimmed: Vec<&str> = raw.split('/').map(str::trim).collect();
        let space = Self::parse(&trimmed.join("/"))?;
        if space.is_root() {
            return Err(AppError::InvalidInput("Give the Space a name.".into()));
        }
        for part in space.parts() {
            if vault::sanitize_filename_title(part) != part {
                return Err(AppError::InvalidInput(format!(
                    "\"{part}\" cannot be a folder name. Leave out characters such as : * ? \" < > |."
                )));
            }
        }
        Ok(space)
    }

    pub(crate) fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    pub(crate) fn into_string(self) -> String {
        self.0
    }

    pub(crate) fn parts(&self) -> impl Iterator<Item = &str> {
        self.0.split('/').filter(|part| !part.is_empty())
    }

    /// The last part, or `None` for the vault folder itself.
    pub(crate) fn name(&self) -> Option<&str> {
        self.parts().last()
    }

    fn child(&self, name: &str) -> Self {
        if self.is_root() {
            Self(name.to_owned())
        } else {
            Self(format!("{}/{name}", self.0))
        }
    }

    fn parent(&self) -> Self {
        Self(
            self.0
                .rsplit_once('/')
                .map_or("", |(parent, _)| parent)
                .to_owned(),
        )
    }

    /// This path with its first `depth` parts replaced by `base`.
    fn rebased(&self, depth: usize, base: &Self) -> Self {
        let parts: Vec<&str> = base.parts().chain(self.parts().skip(depth)).collect();
        Self(parts.join("/"))
    }

    fn folded(&self) -> Vec<String> {
        self.parts().map(fold).collect()
    }

    /// Whether both name one folder.
    fn same_folder(&self, other: &Self) -> bool {
        self.folded() == other.folded()
    }

    /// Whether this is `ancestor` or a folder below it, by whole names: `Clients 2` is not in
    /// `Clients`.
    fn is_within(&self, ancestor: &Self) -> bool {
        self.folded().starts_with(&ancestor.folded())
    }

    fn from_relative(relative: &Path) -> Option<Self> {
        let mut parts = Vec::new();
        for component in relative.components() {
            match component {
                Component::Normal(part) => parts.push(part.to_str()?),
                _ => return None,
            }
        }
        Self::parse(&parts.join("/")).ok()
    }
}

/// How two spellings of one name compare. APFS ignores case and Unicode form, so `Café` typed as
/// one character or as two, or in capitals, is the same folder.
fn fold(part: &str) -> String {
    if part.is_ascii() {
        return part.to_ascii_lowercase();
    }
    autoreleasepool(|_| {
        NSString::from_str(part)
            .precomposedStringWithCanonicalMapping()
            .to_string()
    })
    .to_lowercase()
}

/// A Space that exists, spelled as it is on disk, and its folder. APFS finds `clients` when the
/// folder is `Clients`, but text in the database is compared as it is written. Every part below the
/// vault must be a real folder: a symlink is refused wherever it points. `NotFound` when it is
/// gone, `VaultMissing` when the vault is.
pub(crate) fn resolve_space(
    vault_dir: &Path,
    space: &SpacePath,
) -> AppResult<(SpacePath, PathBuf)> {
    let canon_vault = fs::canonicalize(vault_dir).map_err(|_| {
        AppError::VaultMissing(format!(
            "Vault folder does not exist: {}",
            vault_dir.display()
        ))
    })?;
    if space.is_root() {
        return Ok((SpacePath::default(), vault_dir.to_path_buf()));
    }
    let gone = || AppError::NotFound(format!("The Space \"{}\" is gone.", space.as_str()));
    let refused = || {
        AppError::InvalidInput(format!(
            "\"{}\" is not a folder inside your vault.",
            space.as_str()
        ))
    };
    let mut dir = canon_vault.clone();
    for part in space.parts() {
        dir.push(part);
        match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(refused()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(gone()),
            Err(error) => {
                return Err(AppError::Storage(format!(
                    "Could not open the Space \"{}\": {error}",
                    space.as_str()
                )));
            }
        }
    }
    let canon = fs::canonicalize(&dir).map_err(|_| gone())?;
    let relative = canon.strip_prefix(&canon_vault).map_err(|_| refused())?;
    let spelled = SpacePath::from_relative(relative).ok_or_else(refused)?;
    Ok((spelled, vault_dir.join(relative)))
}

/// The Space a file of the vault is in, from its path. The file, and even its folder, may be gone.
/// `None` when it is not in the vault, sits behind a hidden folder or a symlink, or is too deep.
/// `canon_vault` is the vault folder with symlinks resolved, as FSEvents reports it.
pub(crate) fn space_of_file(
    vault_dir: &Path,
    canon_vault: &Path,
    file: &Path,
) -> Option<SpacePath> {
    let parent = file.parent()?;
    let (base, relative) = [vault_dir, canon_vault]
        .into_iter()
        .find_map(|base| Some((base, parent.strip_prefix(base).ok()?)))?;
    let space = SpacePath::from_relative(relative)?;
    let mut dir = base.to_path_buf();
    for part in space.parts() {
        dir.push(part);
        match fs::symlink_metadata(&dir) {
            Ok(meta) if !meta.is_dir() => return None,
            _ => {}
        }
    }
    Some(space)
}

/// The stored spellings of the Spaces in `scope`, as a JSON array for SQLite's `json_each`, so
/// that SQL compares whole names and nothing in a name is a wildcard. `None` means every meeting.
/// The root is the vault folder itself only; any other Space includes the folders below it.
pub(crate) fn scope_json(
    conn: &Connection,
    scope: Option<&SpacePath>,
) -> AppResult<Option<String>> {
    let Some(scope) = scope else {
        return Ok(None);
    };
    let spellings: Vec<String> = if scope.is_root() {
        vec![String::new()]
    } else {
        meeting_counts(conn)?
            .into_iter()
            .map(|(space, _)| space)
            .filter(|space| SpacePath::parse(space).is_ok_and(|space| space.is_within(scope)))
            .collect()
    };
    serde_json::to_string(&spellings)
        .map(Some)
        .map_err(storage_err)
}

/// How many meetings each stored Space holds, without the vault folder itself.
fn meeting_counts(conn: &Connection) -> AppResult<Vec<(String, u32)>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT space, COUNT(*) FROM meetings WHERE space <> '' GROUP BY space ORDER BY space",
        )
        .map_err(storage_err)?;
    let rows = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .map_err(storage_err)?;
    rows.collect::<Result<_, _>>().map_err(storage_err)
}

fn configured_vault(conn: &Connection) -> AppResult<PathBuf> {
    db::read_settings(conn)?
        .vault_path
        .map(PathBuf::from)
        .ok_or_else(|| AppError::VaultMissing("Choose a vault folder in Settings first.".into()))
}

fn canonical_vault(vault_dir: &Path) -> AppResult<PathBuf> {
    fs::canonicalize(vault_dir).map_err(|_| {
        AppError::VaultMissing(format!(
            "Vault folder does not exist: {}",
            vault_dir.display()
        ))
    })
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// A row of `spaces`: what a person set, or made in the app.
struct Configured {
    path: String,
    default_recipe_id: Option<String>,
    created_at: String,
}

impl Configured {
    fn is_within(&self, space: &SpacePath) -> bool {
        SpacePath::parse(&self.path).is_ok_and(|path| path.is_within(space))
    }
}

fn configured_spaces(conn: &Connection) -> AppResult<Vec<Configured>> {
    let mut stmt = conn
        .prepare_cached("SELECT path, default_recipe_id, created_at FROM spaces ORDER BY path")
        .map_err(storage_err)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(Configured {
                path: row.get(0)?,
                default_recipe_id: row.get(1)?,
                created_at: row.get(2)?,
            })
        })
        .map_err(storage_err)?;
    rows.collect::<Result<_, _>>().map_err(storage_err)
}

fn configured_space(conn: &Connection, space: &SpacePath) -> AppResult<Option<Configured>> {
    Ok(configured_spaces(conn)?
        .into_iter()
        .find(|row| SpacePath::parse(&row.path).is_ok_and(|path| path.same_folder(space))))
}

fn delete_configured(conn: &Connection, path: &str) -> AppResult<()> {
    conn.prepare_cached("DELETE FROM spaces WHERE path = ?1")
        .map_err(storage_err)?
        .execute([path])
        .map_err(storage_err)?;
    Ok(())
}

fn insert_configured(conn: &Connection, row: &Configured) -> AppResult<()> {
    conn.prepare_cached(
        "INSERT OR REPLACE INTO spaces (path, default_recipe_id, created_at)
         VALUES (?1, ?2, ?3)",
    )
    .map_err(storage_err)?
    .execute(params![row.path, row.default_recipe_id, row.created_at])
    .map_err(storage_err)?;
    Ok(())
}

fn recipe_exists(conn: &Connection, id: &str) -> AppResult<bool> {
    if crate::recipes::built_in_recipes()
        .iter()
        .any(|recipe| recipe.id == id)
    {
        return Ok(true);
    }
    conn.prepare_cached("SELECT 1 FROM recipes WHERE id = ?1")
        .map_err(storage_err)?
        .exists([id])
        .map_err(storage_err)
}

/// One Space as the UI sees it.
fn space_info(conn: &Connection, space: &SpacePath) -> AppResult<Space> {
    let meetings = meeting_counts(conn)?
        .into_iter()
        .filter(|(stored, _)| {
            SpacePath::parse(stored).is_ok_and(|stored| stored.same_folder(space))
        })
        .map(|(_, count)| count)
        .sum();
    let default_recipe_id =
        match configured_space(conn, space)?.and_then(|row| row.default_recipe_id) {
            Some(id) if recipe_exists(conn, &id)? => Some(id),
            _ => None,
        };
    Ok(Space {
        path: space.as_str().to_owned(),
        name: space.name().unwrap_or_default().to_owned(),
        meetings,
        default_recipe_id,
    })
}

/// Spaces by their folded names, which is also the order they are listed in: by path without
/// case, each folder right before the ones inside it.
#[derive(Default)]
struct Listing(BTreeMap<Vec<String>, Space>);

impl Listing {
    /// Adds a folder and the ones above it. A spelling that is already there wins.
    fn add(&mut self, space: &SpacePath) -> Option<&mut Space> {
        let mut key = Vec::new();
        let mut above = SpacePath::default();
        for part in space.parts() {
            key.push(fold(part));
            let entry = self.0.entry(key.clone()).or_insert_with(|| Space {
                path: above.child(part).into_string(),
                name: part.to_owned(),
                meetings: 0,
                default_recipe_id: None,
            });
            above = SpacePath(entry.path.clone());
        }
        self.0.get_mut(&key)
    }
}

/// The visible folders directly in the vault. None when it cannot be read.
fn first_level(vault_dir: &Path) -> Vec<SpacePath> {
    let Ok(entries) = fs::read_dir(vault_dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        // Not following symlinks: one is never a Space.
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| SpacePath::parse(entry.file_name().to_str()?).ok())
        .collect()
}

/// A meeting whose file is in a folder of the vault, going by its path.
struct FiledMeeting {
    id: String,
    space: SpacePath,
    file_name: OsString,
}

fn meetings_within(
    conn: &Connection,
    vault_dir: &Path,
    canon_vault: &Path,
    folder: &SpacePath,
) -> AppResult<Vec<FiledMeeting>> {
    let mut stmt = conn
        .prepare_cached("SELECT id, vault_path FROM meetings")
        .map_err(storage_err)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage_err)?;
    let mut found = Vec::new();
    for row in rows {
        let (id, vault_path) = row.map_err(storage_err)?;
        let file = Path::new(&vault_path);
        let (Some(space), Some(file_name)) = (
            space_of_file(vault_dir, canon_vault, file),
            file.file_name(),
        ) else {
            continue;
        };
        if space.is_within(folder) {
            found.push(FiledMeeting {
                id,
                space,
                file_name: file_name.to_owned(),
            });
        }
    }
    Ok(found)
}

/// Brings the database in step with a folder that was just renamed from `from` to `to`.
fn follow_rename(
    conn: &mut Connection,
    vault_dir: &Path,
    from: &SpacePath,
    to: &SpacePath,
    meetings: &[FiledMeeting],
) -> AppResult<()> {
    let depth = from.parts().count();
    let tx = conn.transaction().map_err(storage_err)?;
    {
        let mut update = tx
            .prepare_cached("UPDATE meetings SET vault_path = ?2, space = ?3 WHERE id = ?1")
            .map_err(storage_err)?;
        for meeting in meetings {
            let space = meeting.space.rebased(depth, to);
            let path = vault_dir.join(space.as_str()).join(&meeting.file_name);
            update
                .execute(params![meeting.id, path.to_string_lossy(), space.as_str()])
                .map_err(storage_err)?;
        }
    }
    // Settings of the Spaces in it move along. Anything on record under the new name was for a
    // folder that is not there.
    let rows = configured_spaces(&tx)?;
    for row in rows.iter().filter(|r| r.is_within(from) || r.is_within(to)) {
        delete_configured(&tx, &row.path)?;
    }
    for row in rows.into_iter().filter(|row| row.is_within(from)) {
        let Ok(path) = SpacePath::parse(&row.path) else {
            continue;
        };
        insert_configured(
            &tx,
            &Configured {
                path: path.rebased(depth, to).into_string(),
                ..row
            },
        )?;
    }
    tx.commit().map_err(storage_err)
}

/// Takes a free name for `file` in `dir` by creating it empty: `name.md`, `name 2.md` and so on.
/// A name another meeting's row still points at is not free, even while its file is gone.
fn reserve_name(conn: &Connection, dir: &Path, file: &Path, id: &str) -> AppResult<PathBuf> {
    let unusable = || AppError::Storage("The meeting's file name cannot be used.".into());
    let stem = file
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(unusable)?;
    let extension = file
        .extension()
        .and_then(|e| e.to_str())
        .ok_or_else(unusable)?;
    let mut claimed = conn
        .prepare_cached("SELECT 1 FROM meetings WHERE vault_path = ?1 COLLATE NOCASE AND id <> ?2")
        .map_err(storage_err)?;
    for attempt in 1..=u32::MAX {
        let name = if attempt == 1 {
            format!("{stem}.{extension}")
        } else {
            format!("{stem} {attempt}.{extension}")
        };
        let path = dir.join(name);
        if claimed
            .exists(params![path.to_string_lossy(), id])
            .map_err(storage_err)?
        {
            continue;
        }
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(AppError::Storage(format!(
                    "Could not move the meeting's file: {error}"
                )));
            }
        }
    }
    Err(AppError::Storage(
        "Could not find a free file name in that Space.".into(),
    ))
}

/// Undoes a move, without replacing anything that has appeared under the old name since.
fn put_back(moved: &Path, original: &Path) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(original)?;
    fs::rename(moved, original).inspect_err(|_| {
        let _ = fs::remove_file(original);
    })
}

impl Store {
    /// Every first-level folder of the vault, every folder that holds a meeting, and every folder
    /// with settings of its own that still exists, with the folders above them. By path.
    pub fn list_spaces(&self) -> AppResult<Vec<Space>> {
        // Everything on record is read first: the vault may be a cloud folder that answers
        // slowly, and the lock must not wait for it.
        let (vault_dir, counts, configured) = self.with_conn(|conn| {
            let vault_dir = db::read_settings(conn)?.vault_path.map(PathBuf::from);
            let mut configured = configured_spaces(conn)?;
            for row in &mut configured {
                if let Some(id) = &row.default_recipe_id
                    && !recipe_exists(conn, id)?
                {
                    row.default_recipe_id = None;
                }
            }
            Ok((vault_dir, meeting_counts(conn)?, configured))
        })?;
        let vault_dir = vault_dir.filter(|dir| dir.is_dir());
        let on_disk = |space: &SpacePath| {
            let (found, _) = resolve_space(vault_dir.as_deref()?, space).ok()?;
            Some(found)
        };
        let held: Vec<(SpacePath, Option<SpacePath>, u32)> = counts
            .into_iter()
            .filter_map(|(stored, count)| {
                let stored = SpacePath::parse(&stored).ok()?;
                let found = on_disk(&stored);
                Some((stored, found, count))
            })
            .collect();
        let set: Vec<(SpacePath, Option<SpacePath>, Option<String>)> = configured
            .into_iter()
            .filter_map(|row| {
                let stored = SpacePath::parse(&row.path).ok()?;
                let found = on_disk(&stored);
                Some((stored, found, row.default_recipe_id))
            })
            .collect();

        // Folders seen on disk go in first, so that theirs is the spelling shown.
        let mut listing = Listing::default();
        if let Some(dir) = &vault_dir {
            for space in first_level(dir) {
                listing.add(&space);
            }
        }
        for space in held
            .iter()
            .filter_map(|(_, found, _)| found.as_ref())
            .chain(set.iter().filter_map(|(_, found, _)| found.as_ref()))
        {
            listing.add(space);
        }
        for (stored, found, count) in &held {
            if let Some(space) = listing.add(found.as_ref().unwrap_or(stored)) {
                space.meetings = space.meetings.saturating_add(*count);
            }
        }
        for (stored, found, recipe) in set {
            let space = match &found {
                Some(found) => listing.add(found),
                // Without the vault there is no telling what exists.
                None if vault_dir.is_none() => listing.add(&stored),
                // Gone, and listed only if meetings are still on record there.
                None => listing.0.get_mut(&stored.folded()),
            };
            if let Some(space) = space {
                space.default_recipe_id = recipe;
            }
        }
        Ok(listing.0.into_values().collect())
    }

    /// The Space a meeting is in, empty for the vault folder itself.
    pub fn meeting_space(&self, id: &str) -> AppResult<String> {
        self.with_conn(|conn| Ok(db::get_meeting(conn, id)?.space))
    }

    /// Creates the folder, and any above it. One that is already there is returned as it is: a
    /// folder made in Finder is a Space like any other. `InvalidInput` for a name it cannot have.
    pub fn create_space(&self, path: &str) -> AppResult<Space> {
        let wanted = SpacePath::parse_new(path)?;
        let conn = self.lock_conn();
        let vault_dir = configured_vault(&conn)?;
        let mut space = SpacePath::default();
        for part in wanted.parts() {
            let next = space.child(part);
            space = match resolve_space(&vault_dir, &next) {
                Ok((found, _)) => found,
                Err(AppError::NotFound(_)) => {
                    let (_, above) = resolve_space(&vault_dir, &space)?;
                    match fs::create_dir(above.join(part)) {
                        Ok(()) => {}
                        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(error) => {
                            return Err(AppError::Storage(format!(
                                "Could not create the Space \"{}\": {error}",
                                next.as_str()
                            )));
                        }
                    }
                    resolve_space(&vault_dir, &next)?.0
                }
                Err(error) => return Err(error),
            };
        }
        // On record, so that an empty one below the first level is listed too.
        if configured_space(&conn, &space)?.is_none() {
            insert_configured(
                &conn,
                &Configured {
                    path: space.as_str().to_owned(),
                    default_recipe_id: None,
                    created_at: now(),
                },
            )?;
        }
        space_info(&conn, &space)
    }

    /// Renames the folder's last part, and moves its meetings and Spaces below it along.
    ///
    /// The vault watcher finds nothing to report: every row already names the new path when it
    /// looks, because the lock is held from before the rename until the rows are written. The old
    /// paths then belong to no meeting, and a file at a new path differs from the index only if
    /// another app had changed it, which is reported as the edit it is.
    pub fn rename_space(&self, path: &str, name: &str) -> AppResult<Space> {
        let from = SpacePath::parse(path)?;
        if from.is_root() {
            return Err(AppError::InvalidInput(
                "The vault folder itself is not a Space.".into(),
            ));
        }
        let name = SpacePath::parse_new(name)?;
        if name.parts().count() != 1 {
            return Err(AppError::InvalidInput(
                "A Space's name cannot contain \"/\".".into(),
            ));
        }
        let mut conn = self.lock_conn();
        let vault_dir = configured_vault(&conn)?;
        let canon_vault = canonical_vault(&vault_dir)?;
        let (from, from_dir) = resolve_space(&vault_dir, &from)?;
        if from.name() == name.name() {
            return space_info(&conn, &from);
        }
        let to = from.parent().child(name.as_str());
        let to_dir = from_dir.with_file_name(name.as_str());
        let failed =
            |error: io::Error| AppError::Storage(format!("Could not rename the Space: {error}"));
        match fs::symlink_metadata(&to_dir) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(failed(error)),
            Ok(there) => {
                // APFS finds the folder itself under another case or Unicode form of its name.
                let here = fs::symlink_metadata(&from_dir).map_err(failed)?;
                if (there.dev(), there.ino()) != (here.dev(), here.ino()) {
                    return Err(AppError::InvalidInput(format!(
                        "\"{}\" already exists.",
                        to.as_str()
                    )));
                }
            }
        }
        // Worked out while the folder is still where the rows say it is.
        let meetings = meetings_within(&conn, &vault_dir, &canon_vault, &from)?;
        fs::rename(&from_dir, &to_dir).map_err(failed)?;
        let followed = resolve_space(&vault_dir, &to).and_then(|(to, _)| {
            follow_rename(&mut conn, &vault_dir, &from, &to, &meetings)?;
            Ok(to)
        });
        match followed {
            Ok(to) => space_info(&conn, &to),
            Err(error) => {
                if let Err(undo) = fs::rename(&to_dir, &from_dir) {
                    eprintln!("spaces: could not undo the rename of a Space: {undo}");
                }
                Err(error)
            }
        }
    }

    /// Removes an empty folder. `Busy` when anything but `.DS_Store` is in it: this never deletes
    /// a file someone made.
    pub fn delete_space(&self, path: &str) -> AppResult<()> {
        let space = SpacePath::parse(path)?;
        if space.is_root() {
            return Err(AppError::InvalidInput(
                "The vault folder itself cannot be deleted.".into(),
            ));
        }
        let conn = self.lock_conn();
        let vault_dir = configured_vault(&conn)?;
        let (space, dir) = resolve_space(&vault_dir, &space)?;
        let not_empty = || {
            AppError::Busy(format!(
                "\"{}\" is not empty. Move or delete what is in it first.",
                space.as_str()
            ))
        };
        let failed =
            |error: io::Error| AppError::Storage(format!("Could not delete the Space: {error}"));
        let mut finder_file = None;
        for entry in fs::read_dir(&dir).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            if entry.file_name() == ".DS_Store" && entry.file_type().map_err(failed)?.is_file() {
                finder_file = Some(entry.path());
            } else {
                return Err(not_empty());
            }
        }
        if let Some(file) = finder_file {
            fs::remove_file(file).map_err(failed)?;
        }
        // Never `remove_dir_all`: a file that arrived just now stops this.
        fs::remove_dir(&dir).map_err(|error| match error.kind() {
            io::ErrorKind::DirectoryNotEmpty => not_empty(),
            _ => failed(error),
        })?;
        for row in configured_spaces(&conn)? {
            if row.is_within(&space) {
                delete_configured(&conn, &row.path)?;
            }
        }
        Ok(())
    }

    pub fn set_space_default_recipe(
        &self,
        path: &str,
        recipe_id: Option<&str>,
    ) -> AppResult<Space> {
        let space = SpacePath::parse(path)?;
        if space.is_root() {
            return Err(AppError::InvalidInput(
                "The vault folder itself has no default recipe.".into(),
            ));
        }
        let conn = self.lock_conn();
        let vault_dir = configured_vault(&conn)?;
        let (space, _) = resolve_space(&vault_dir, &space)?;
        if let Some(id) = recipe_id
            && !recipe_exists(&conn, id)?
        {
            return Err(AppError::NotFound("That recipe no longer exists.".into()));
        }
        let existing = configured_space(&conn, &space)?;
        if let Some(row) = &existing {
            delete_configured(&conn, &row.path)?;
        }
        insert_configured(
            &conn,
            &Configured {
                path: space.as_str().to_owned(),
                default_recipe_id: recipe_id.map(str::to_owned),
                created_at: existing.map_or_else(now, |row| row.created_at),
            },
        )?;
        space_info(&conn, &space)
    }

    /// Moves the meeting's file to another Space, or to the vault folder itself for an empty
    /// `space`. Never overwrites a file. The caller checks that the meeting is not recording.
    ///
    /// The file is renamed, so its bytes, inode and modification time stay. The vault watcher
    /// finds nothing to report, for the reasons given on `rename_space`.
    pub fn move_meeting(&self, id: &str, space: &str) -> AppResult<Meeting> {
        let target = SpacePath::parse(space)?;
        let conn = self.lock_conn();
        let mut meeting = db::get_meeting(&conn, id)?;
        if SpacePath::parse(&meeting.space).is_ok_and(|current| current.same_folder(&target)) {
            return Ok(meeting);
        }
        let vault_dir = configured_vault(&conn)?;
        let canon_vault = canonical_vault(&vault_dir)?;
        let (target, target_dir) = resolve_space(&vault_dir, &target)?;

        let source = PathBuf::from(&meeting.vault_path);
        let found = fs::symlink_metadata(&source)
            .map_err(|_| AppError::NotFound("The meeting's file is not where it was.".into()))?;
        let outside = || {
            AppError::InvalidInput(
                "The meeting's file is not a file in your vault folder, so it cannot be moved."
                    .into(),
            )
        };
        if !found.is_file() {
            return Err(outside());
        }
        let current = space_of_file(&vault_dir, &canon_vault, &source).ok_or_else(outside)?;
        // Part by part, and then against the canonical vault.
        let (current, _) = resolve_space(&vault_dir, &current)?;

        let moved = if current.same_folder(&target) {
            // Only the row was behind.
            source.clone()
        } else {
            let reserved = reserve_name(&conn, &target_dir, &source, id)?;
            if let Err(error) = fs::rename(&source, &reserved) {
                let _ = fs::remove_file(&reserved);
                return Err(AppError::Storage(format!(
                    "Could not move the meeting's file: {error}"
                )));
            }
            reserved
        };
        meeting.vault_path = moved.to_string_lossy().into_owned();
        meeting.space = target.into_string();
        let written = conn
            .prepare_cached("UPDATE meetings SET vault_path = ?2, space = ?3 WHERE id = ?1")
            .and_then(|mut update| update.execute(params![id, meeting.vault_path, meeting.space]))
            .map_err(storage_err);
        if let Err(error) = written {
            if moved != source
                && let Err(undo) = put_back(&moved, &source)
            {
                eprintln!("spaces: could not undo a move: {undo}");
                return Err(AppError::Storage(format!(
                    "{error}. The meeting's file is now at {}.",
                    moved.display()
                )));
            }
            return Err(error);
        }
        Ok(meeting)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        os::unix::fs::symlink,
        sync::{Arc, mpsc},
        time::{Duration, Instant},
    };

    use tempfile::TempDir;

    use super::*;
    use crate::{
        contracts::{MeetingStatus, NewMeeting, Settings, VaultChange},
        watcher::VaultWatcher,
    };

    struct Env {
        root: TempDir,
        vault: PathBuf,
        store: Arc<Store>,
    }

    impl Env {
        fn new() -> Self {
            let root = TempDir::new().unwrap();
            let vault = root.path().join("vault");
            fs::create_dir_all(&vault).unwrap();
            fs::create_dir_all(root.path().join("audio")).unwrap();
            let store = Store::open_with_trasher(
                &root.path().join("data/db.sqlite3"),
                &root.path().join("audio"),
                Box::new(|_| Ok(())),
            )
            .unwrap();
            let env = Self {
                root,
                vault,
                store: Arc::new(store),
            };
            env.use_vault(&env.vault);
            env
        }

        fn use_vault(&self, vault: &Path) {
            self.store
                .save_settings(&Settings {
                    vault_path: Some(vault.to_string_lossy().into_owned()),
                    ..Settings::default()
                })
                .unwrap();
        }

        fn dir(&self, relative: &str) -> PathBuf {
            let dir = self.vault.join(relative);
            fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn meeting(&self, space: &str, title: &str) -> Meeting {
            if !space.is_empty() {
                self.dir(space);
            }
            let meeting = self
                .store
                .create_meeting_in(
                    Some(title),
                    MeetingStatus::Ready,
                    &NewMeeting {
                        space: Some(space.into()),
                        ..NewMeeting::default()
                    },
                )
                .unwrap();
            assert_eq!(meeting.space, space);
            meeting
        }

        fn row(&self, id: &str) -> Meeting {
            self.store.meeting(id).unwrap().meeting
        }

        fn listed(&self) -> Vec<(String, u32)> {
            self.store
                .list_spaces()
                .unwrap()
                .into_iter()
                .map(|space| (space.path, space.meetings))
                .collect()
        }

        /// Straight from the database, for a meeting whose file cannot be read.
        fn column(&self, id: &str) -> (String, String) {
            self.store
                .with_conn(|conn| {
                    let meeting = db::get_meeting(conn, id)?;
                    Ok((meeting.space, meeting.vault_path))
                })
                .unwrap()
        }

        fn row_space(&self, id: &str) -> String {
            self.column(id).0
        }

        fn row_path(&self, id: &str) -> String {
            self.column(id).1
        }

        fn sql(&self, sql: &str) {
            self.store
                .with_conn(|conn| conn.execute_batch(sql).map_err(storage_err))
                .unwrap();
        }
    }

    fn owned(list: &[(&str, u32)]) -> Vec<(String, u32)> {
        list.iter().map(|(p, n)| ((*p).to_owned(), *n)).collect()
    }

    fn identity(path: &Path) -> (u64, i64, i64, Vec<u8>) {
        let meta = fs::metadata(path).unwrap();
        (
            meta.ino(),
            meta.mtime(),
            meta.mtime_nsec(),
            fs::read(path).unwrap(),
        )
    }

    #[test]
    fn listing_covers_first_level_held_and_configured_folders_with_their_parents() {
        let env = Env::new();
        env.dir("beta/Never/Listed");
        env.dir("Alpha");
        env.dir(".obsidian");
        fs::write(env.vault.join("loose.md"), "x").unwrap();
        symlink(env.root.path(), env.vault.join("Link")).unwrap();
        env.meeting("Clients/Acme/2026", "deep");
        env.meeting("Clients", "shallow");
        env.meeting("Clients", "second");
        env.meeting("Clients 2", "neighbour");
        env.meeting("", "in the vault folder itself");
        env.dir("Zed/Set");
        env.store.set_space_default_recipe("Zed/Set", None).unwrap();
        env.sql("INSERT INTO spaces (path, created_at) VALUES ('Gone/Set', 'x')");

        assert_eq!(
            env.listed(),
            owned(&[
                ("Alpha", 0),
                ("beta", 0),
                ("Clients", 2),
                ("Clients/Acme", 0),
                ("Clients/Acme/2026", 1),
                ("Clients 2", 1),
                ("Zed", 0),
                ("Zed/Set", 0),
            ])
        );
        let spaces = env.store.list_spaces().unwrap();
        assert_eq!(spaces[4].name, "2026");

        // A folder that went away is still listed while a meeting is on record there.
        fs::remove_dir_all(env.vault.join("Clients 2")).unwrap();
        assert!(env.listed().contains(&("Clients 2".into(), 1)));

        // Without the vault: what the database knows, and no error.
        fs::rename(&env.vault, env.root.path().join("elsewhere")).unwrap();
        assert_eq!(
            env.listed(),
            owned(&[
                ("Clients", 2),
                ("Clients/Acme", 0),
                ("Clients/Acme/2026", 1),
                ("Clients 2", 1),
                ("Gone", 0),
                ("Gone/Set", 0),
                ("Zed", 0),
                ("Zed/Set", 0),
            ])
        );
    }

    #[test]
    fn one_folder_is_listed_once_whatever_case_or_unicode_form_is_on_record() {
        let env = Env::new();
        let first = env.meeting("Clients", "a");
        let second = env.meeting("Caf\u{e9}", "b");
        let third = env.meeting("", "c");
        env.sql(&format!(
            "UPDATE meetings SET space = 'CLIENTS' WHERE id = '{}';
             UPDATE meetings SET space = 'cafe\u{301}/Old' WHERE id = '{}';
             INSERT INTO spaces (path, created_at) VALUES ('clients', 'x');",
            first.id, third.id
        ));
        assert_eq!(second.space, "Caf\u{e9}");
        assert_eq!(
            env.listed(),
            owned(&[("Caf\u{e9}", 1), ("Caf\u{e9}/Old", 1), ("Clients", 1)])
        );
    }

    #[test]
    fn a_default_recipe_must_exist_and_is_dropped_when_it_no_longer_does() {
        let env = Env::new();
        env.dir("Clients");
        let store = &env.store;
        let built_in = crate::recipes::BUILT_IN_EXECUTIVE_SUMMARY_ID;
        let set = store
            .set_space_default_recipe("clients", Some(built_in))
            .unwrap();
        assert_eq!(set.path, "Clients");
        assert_eq!(set.default_recipe_id.as_deref(), Some(built_in));

        env.sql(
            "INSERT INTO recipes (id, name, instructions, output_format, created_at, updated_at)
             VALUES ('mine', 'Mine', 'Do it', 'markdown', 'x', 'x')",
        );
        store
            .set_space_default_recipe("Clients", Some("mine"))
            .unwrap();
        assert_eq!(
            store.list_spaces().unwrap()[0].default_recipe_id.as_deref(),
            Some("mine")
        );
        env.sql("DELETE FROM recipes WHERE id = 'mine'");
        assert_eq!(store.list_spaces().unwrap()[0].default_recipe_id, None);

        for gone in ["mine", "builtin:nothing", ""] {
            assert!(matches!(
                store.set_space_default_recipe("Clients", Some(gone)),
                Err(AppError::NotFound(_))
            ));
        }
        assert!(matches!(
            store.set_space_default_recipe("", Some(built_in)),
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            store.set_space_default_recipe("Nope", Some(built_in)),
            Err(AppError::NotFound(_))
        ));
        let cleared = store.set_space_default_recipe("Clients", None).unwrap();
        assert_eq!(cleared.default_recipe_id, None);
    }

    #[test]
    fn creating_makes_each_folder_and_takes_one_that_is_there() {
        let env = Env::new();
        let store = &env.store;
        let made = store.create_space(" Clients / Acme ").unwrap();
        assert_eq!(
            (made.path.as_str(), made.name.as_str()),
            ("Clients/Acme", "Acme")
        );
        assert!(env.vault.join("Clients/Acme").is_dir());
        // Empty and below the first level, and still listed.
        assert_eq!(env.listed(), owned(&[("Clients", 0), ("Clients/Acme", 0)]));

        env.meeting("Clients", "x");
        let again = store.create_space("CLIENTS").unwrap();
        assert_eq!((again.path.as_str(), again.meetings), ("Clients", 1));
        assert_eq!(
            store.create_space("clients/New").unwrap().path,
            "Clients/New"
        );

        fs::write(env.vault.join("Note"), "x").unwrap();
        let outside = env.root.path().join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, env.vault.join("Out")).unwrap();
        symlink(env.vault.join("Clients"), env.vault.join("Clients/Loop")).unwrap();
        for bad in [
            "Note",
            "Note/In",
            "Out",
            "Out/In",
            "Clients/Loop",
            "Clients/Loop/In",
            "..",
            "../x",
            "/tmp/x",
            "a/../../x",
            ".hidden",
            "",
        ] {
            assert!(
                matches!(store.create_space(bad), Err(AppError::InvalidInput(_))),
                "{bad:?}"
            );
        }
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);

        fs::rename(&env.vault, env.root.path().join("elsewhere")).unwrap();
        assert!(matches!(
            store.create_space("Later"),
            Err(AppError::VaultMissing(_))
        ));
        assert!(!env.vault.exists());
    }

    #[test]
    fn renaming_takes_meetings_and_settings_along_by_whole_names() {
        let env = Env::new();
        let store = &env.store;
        let direct = env.meeting("Work/a_%", "direct");
        let below = env.meeting("Work/a_%/Deep", "below");
        // Names that a prefix or a wildcard would catch.
        let longer = env.meeting("Work/a_% 2", "longer");
        let wild = env.meeting("Work/abc", "wild");
        let recipe = crate::recipes::BUILT_IN_CRM_CALL_LOG_ID;
        store
            .set_space_default_recipe("Work/a_%/Deep", Some(recipe))
            .unwrap();
        env.sql("INSERT INTO spaces (path, created_at) VALUES ('Work/Done/Stale', 'x')");

        let renamed = store.rename_space("work/A_%", "Done").unwrap();
        assert_eq!((renamed.path.as_str(), renamed.meetings), ("Work/Done", 1));
        assert!(!env.vault.join("Work/a_%").exists());
        for (before, space) in [(&direct, "Work/Done"), (&below, "Work/Done/Deep")] {
            let now = env.row(&before.id);
            assert_eq!(now.space, space);
            let name = Path::new(&before.vault_path).file_name().unwrap();
            assert_eq!(Path::new(&now.vault_path), env.vault.join(space).join(name));
            assert!(Path::new(&now.vault_path).is_file());
        }
        for untouched in [&longer, &wild] {
            assert_eq!(&env.row(&untouched.id), untouched);
        }
        let spaces = store.list_spaces().unwrap();
        let deep = spaces.iter().find(|s| s.path == "Work/Done/Deep").unwrap();
        assert_eq!(deep.default_recipe_id.as_deref(), Some(recipe));
        assert!(!spaces.iter().any(|s| s.path.ends_with("Stale")));

        // Only the case changes: the same folder, respelled.
        let respelled = store.rename_space("Work/Done", "DONE").unwrap();
        assert_eq!(respelled.path, "Work/DONE");
        assert_eq!(env.row(&below.id).space, "Work/DONE/Deep");
        assert_eq!(
            store.rename_space("Work/DONE", "DONE").unwrap().path,
            "Work/DONE"
        );
    }

    #[test]
    fn renaming_refuses_a_taken_name_a_symlink_and_the_vault_itself() {
        let env = Env::new();
        let store = &env.store;
        let meeting = env.meeting("One", "x");
        env.dir("Two");
        fs::write(env.vault.join("File"), "x").unwrap();
        symlink(env.vault.join("One"), env.vault.join("Link")).unwrap();
        for (path, name) in [
            ("One", "Two"),
            ("One", "two"),
            ("One", "File"),
            ("One", "Link"),
            ("One", "a/b"),
            ("One", ".."),
            ("One", ""),
            ("One", "a:b"),
            ("Link", "Other"),
            ("", "Other"),
            ("../vault", "Other"),
        ] {
            assert!(
                matches!(
                    store.rename_space(path, name),
                    Err(AppError::InvalidInput(_))
                ),
                "{path:?} {name:?}"
            );
        }
        assert!(matches!(
            store.rename_space("Nope", "Other"),
            Err(AppError::NotFound(_))
        ));
        assert_eq!(env.row(&meeting.id), meeting);
        assert!(Path::new(&meeting.vault_path).is_file());
    }

    #[test]
    fn a_rename_the_database_refuses_is_undone() {
        let env = Env::new();
        let meeting = env.meeting("Before", "x");
        let file = identity(Path::new(&meeting.vault_path));
        env.sql(
            "CREATE TEMP TRIGGER refuse BEFORE UPDATE ON meetings
             BEGIN SELECT RAISE(ABORT, 'injected'); END",
        );
        let error = env.store.rename_space("Before", "After").unwrap_err();
        assert!(matches!(error, AppError::Storage(_)), "{error}");
        assert!(!env.vault.join("After").exists());
        assert_eq!(env.row(&meeting.id), meeting);
        assert_eq!(identity(Path::new(&meeting.vault_path)), file);
    }

    #[test]
    fn only_an_empty_folder_is_deleted() {
        let env = Env::new();
        let store = &env.store;
        for (space, content) in [
            ("Full", "note.md"),
            ("Hidden", ".keep"),
            ("Nested", "Sub/.DS_Store"),
            ("Odd", ".DS_Store/inside"),
        ] {
            let file = env.dir(space).join(content);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, "x").unwrap();
            assert!(
                matches!(store.delete_space(space), Err(AppError::Busy(_))),
                "{space}"
            );
            assert!(file.is_file());
        }
        symlink(env.dir("Target"), env.vault.join("Link")).unwrap();
        assert!(matches!(
            store.delete_space("Link"),
            Err(AppError::InvalidInput(_))
        ));
        for bad in ["", "..", "Full/../.."] {
            assert!(matches!(
                store.delete_space(bad),
                Err(AppError::InvalidInput(_))
            ));
        }
        assert!(matches!(
            store.delete_space("Nope"),
            Err(AppError::NotFound(_))
        ));

        store.create_space("Empty/Deep").unwrap();
        fs::write(env.vault.join("Empty/Deep/.DS_Store"), "x").unwrap();
        store.delete_space("empty/DEEP").unwrap();
        assert!(!env.vault.join("Empty/Deep").exists());
        assert!(env.listed().iter().all(|(path, _)| path != "Empty/Deep"));
        assert!(env.vault.join("Empty").is_dir());
    }

    #[test]
    fn moving_renames_the_file_without_touching_it_or_another() {
        let env = Env::new();
        let store = &env.store;
        let meeting = env.meeting("", "Sync");
        let source = PathBuf::from(&meeting.vault_path);
        let name = source.file_name().unwrap().to_owned();
        let stem = source.file_stem().unwrap().to_str().unwrap().to_owned();
        let before = identity(&source);
        let target = env.dir("Clients/Acme");
        fs::write(target.join(&name), "someone else's").unwrap();
        fs::write(target.join(format!("{stem} 2.md")), "also taken").unwrap();

        let moved = store.move_meeting(&meeting.id, "clients/acme").unwrap();
        assert_eq!(moved.space, "Clients/Acme");
        let file = PathBuf::from(&moved.vault_path);
        assert_eq!(file, target.join(format!("{stem} 3.md")));
        assert_eq!(identity(&file), before);
        assert!(!source.exists());
        assert_eq!(fs::read(target.join(&name)).unwrap(), b"someone else's");
        assert_eq!(env.row(&meeting.id), moved);

        // The same Space again, however it is spelled: nothing happens.
        assert_eq!(
            store.move_meeting(&meeting.id, "CLIENTS/ACME").unwrap(),
            moved
        );
        let back = store.move_meeting(&meeting.id, "").unwrap();
        assert_eq!(back.space, "");
        assert_eq!(identity(Path::new(&back.vault_path)), before);
    }

    #[test]
    fn a_name_another_meeting_still_points_at_is_not_taken() {
        let env = Env::new();
        let first = env.meeting("Clients", "Sync");
        let second = env.meeting("", "Sync");
        let first_file = PathBuf::from(&first.vault_path);
        let name = Path::new(&second.vault_path).file_name().unwrap();
        assert_eq!(first_file.file_name().unwrap(), name);
        // The first meeting's file is away for the moment, and its row still names it.
        fs::remove_file(&first_file).unwrap();

        let moved = env.store.move_meeting(&second.id, "Clients").unwrap();
        assert_ne!(PathBuf::from(&moved.vault_path), first_file);
    }

    #[test]
    fn moving_refuses_symlinks_traversal_and_files_that_are_not_the_vaults() {
        let env = Env::new();
        let store = &env.store;
        let meeting = env.meeting("Home/Sub", "x");
        let file = PathBuf::from(&meeting.vault_path);
        let before = identity(&file);
        let outside = env.root.path().join("outside");
        fs::create_dir_all(outside.join("Sub")).unwrap();
        env.dir("Real/Inner");
        symlink(&outside, env.vault.join("Out")).unwrap();
        symlink(env.vault.join("Real"), env.vault.join("Alias")).unwrap();
        symlink(&outside, env.vault.join("Real/Away")).unwrap();
        for target in [
            "Out",
            "Out/Sub",
            "Alias",
            "Alias/Inner",
            "Real/Away",
            "..",
            "Real/../..",
            "/tmp",
            ".hidden",
        ] {
            assert!(
                matches!(
                    store.move_meeting(&meeting.id, target),
                    Err(AppError::InvalidInput(_))
                ),
                "{target:?}"
            );
        }
        assert!(matches!(
            store.move_meeting(&meeting.id, "Nope"),
            Err(AppError::NotFound(_))
        ));
        assert!(matches!(
            store.move_meeting("no such meeting", "Real"),
            Err(AppError::NotFound(_))
        ));
        assert_eq!(identity(&file), before);

        // The file itself replaced by a symlink.
        fs::rename(&file, outside.join("note.md")).unwrap();
        symlink(outside.join("note.md"), &file).unwrap();
        assert!(matches!(
            store.move_meeting(&meeting.id, "Real"),
            Err(AppError::InvalidInput(_))
        ));
        assert!(fs::symlink_metadata(&file).unwrap().is_symlink());
        fs::remove_file(&file).unwrap();
        assert!(matches!(
            store.move_meeting(&meeting.id, "Real"),
            Err(AppError::NotFound(_))
        ));

        // A folder above it replaced by a symlink, pointing outside and inside.
        let name = file.file_name().unwrap();
        for target in [outside.join("Sub"), env.vault.join("Real/Inner")] {
            fs::write(target.join(name), &before.3).unwrap();
            let folder = env.vault.join("Home/Sub");
            let _ = fs::remove_dir(&folder);
            let _ = fs::remove_file(&folder);
            symlink(&target, &folder).unwrap();
            assert!(matches!(
                store.move_meeting(&meeting.id, "Real"),
                Err(AppError::InvalidInput(_))
            ));
            assert!(target.join(name).is_file());
        }
        assert!(!env.vault.join("Real").join(name).exists());
        assert_eq!(env.row_space(&meeting.id), "Home/Sub");
    }

    #[test]
    fn a_meeting_from_another_vault_stays_where_it_is() {
        let env = Env::new();
        let meeting = env.meeting("", "x");
        let file = identity(Path::new(&meeting.vault_path));
        let other = env.root.path().join("other");
        fs::create_dir_all(other.join("Clients")).unwrap();
        env.use_vault(&other);

        assert!(matches!(
            env.store.move_meeting(&meeting.id, "Clients"),
            Err(AppError::InvalidInput(_))
        ));
        assert_eq!(identity(Path::new(&meeting.vault_path)), file);
        assert_eq!(fs::read_dir(other.join("Clients")).unwrap().count(), 0);

        // Renaming a Space of the new vault leaves the old vault's meetings alone too.
        env.sql(&format!(
            "UPDATE meetings SET space = 'Clients' WHERE id = '{}'",
            meeting.id
        ));
        env.store.rename_space("Clients", "Customers").unwrap();
        assert_eq!(env.row_space(&meeting.id), "Clients");
        assert_eq!(env.row_path(&meeting.id), meeting.vault_path);
    }

    #[test]
    fn a_move_the_database_refuses_puts_the_file_back() {
        let env = Env::new();
        let meeting = env.meeting("", "x");
        let file = identity(Path::new(&meeting.vault_path));
        let target = env.dir("Clients");
        env.sql(
            "CREATE TEMP TRIGGER refuse BEFORE UPDATE ON meetings
             BEGIN SELECT RAISE(ABORT, 'injected'); END",
        );
        let error = env.store.move_meeting(&meeting.id, "Clients").unwrap_err();
        assert!(matches!(error, AppError::Storage(_)), "{error}");
        assert_eq!(identity(Path::new(&meeting.vault_path)), file);
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
        assert_eq!(env.row(&meeting.id), meeting);
    }

    #[test]
    fn a_move_leaves_the_index_nothing_to_take_in_but_a_pending_outside_edit() {
        let env = Env::new();
        let store = &env.store;
        let quiet = env.meeting("Clients", "quiet");
        let edited = env.meeting("Clients", "edited");
        let text = fs::read_to_string(&edited.vault_path).unwrap().replace(
            "<!-- notetaker:raw:start -->\n",
            "<!-- notetaker:raw:start -->\n- typed elsewhere\n",
        );
        fs::write(&edited.vault_path, text).unwrap();

        for (meeting, expected) in [(&quiet, None), (&edited, Some(VaultChange::Modified))] {
            let moved = store.move_meeting(&meeting.id, "").unwrap();
            let gone = store
                .vault_file_missing(Path::new(&meeting.vault_path))
                .unwrap();
            assert_eq!(gone, None);
            let taken = store.sync_vault_file(Path::new(&moved.vault_path)).unwrap();
            assert_eq!(taken.map(|update| update.change), expected);
        }
        assert_eq!(store.search("elsewhere", 5).unwrap().len(), 1);
    }

    #[test]
    fn the_running_watcher_reports_nothing_for_our_own_moves_and_renames() {
        let env = Env::new();
        let meeting = env.meeting("", "x");
        env.meeting("Old", "y");
        env.dir("Clients");
        let (tx, rx) = mpsc::channel();
        let _watcher = VaultWatcher::start(
            &env.vault,
            Arc::clone(&env.store),
            Arc::new(move |update| {
                let _ = tx.send(update);
            }),
        )
        .unwrap();
        // The stream has to be up, or it would see nothing whatever we do.
        std::thread::sleep(Duration::from_millis(500));

        env.store.move_meeting(&meeting.id, "Clients").unwrap();
        env.store.move_meeting(&meeting.id, "").unwrap();
        env.store.move_meeting(&meeting.id, "Old").unwrap();
        env.store.rename_space("Old", "New").unwrap();
        env.store.move_meeting(&meeting.id, "").unwrap();

        let heard = rx.recv_timeout(Duration::from_millis(2_500));
        assert!(heard.is_err(), "{heard:?}");
    }

    #[test]
    fn a_folder_with_two_thousand_meetings_is_renamed_quickly() {
        let env = Env::new();
        let template = env.meeting("Big", "template");
        let dir = env.vault.join("Big");
        env.store
            .with_conn(|conn| {
                let tx = conn.transaction().map_err(storage_err)?;
                for i in 0..2_000 {
                    let file = dir.join(format!("meeting {i}.md"));
                    fs::write(&file, "x").unwrap();
                    db::insert_meeting(
                        &tx,
                        &Meeting {
                            id: format!("m{i}"),
                            vault_path: file.to_string_lossy().into_owned(),
                            ..template.clone()
                        },
                    )?;
                }
                tx.commit().map_err(storage_err)
            })
            .unwrap();

        let started = Instant::now();
        let renamed = env.store.rename_space("Big", "Bigger").unwrap();
        let took = started.elapsed();
        println!("renamed 2,001 meetings in {took:?}");
        assert_eq!(renamed.meetings, 2_001);
        assert!(took < Duration::from_secs(2), "{took:?}");
        assert_eq!(
            env.row_path("m1999"),
            env.vault.join("Bigger/meeting 1999.md").to_string_lossy()
        );
    }

    #[test]
    fn a_space_path_is_relative_visible_and_bounded() {
        for good in ["", "Clients", "Clients/Acme", "Über uns/2026", "a: b", " x"] {
            assert_eq!(SpacePath::parse(good).unwrap().as_str(), good);
        }
        let too_deep = ["a"; SPACE_MAX_DEPTH + 1].join("/");
        let too_long = "x".repeat(MAX_NAME_BYTES + 1);
        for bad in [
            "/etc", "..", "../x", "a/../b", "a/..", "./a", "a//b", "a/", "/", ".hidden", "a/.git",
            "a\0b", "a\nb", "  ", &too_deep, &too_long,
        ] {
            assert!(
                matches!(SpacePath::parse(bad), Err(AppError::InvalidInput(_))),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn a_new_space_needs_a_name_other_apps_can_use() {
        assert_eq!(
            SpacePath::parse_new(" Clients / Acme ").unwrap().as_str(),
            "Clients/Acme"
        );
        for bad in ["", " ", "a:b", "what?", "CON", "a\\b", "..", "/a"] {
            assert!(SpacePath::parse_new(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn resolving_refuses_symlinks_files_and_missing_folders() {
        let root = TempDir::new().unwrap();
        let vault_dir = root.path().join("vault");
        let outside = root.path().join("outside");
        fs::create_dir_all(vault_dir.join("Clients/Acme")).unwrap();
        fs::create_dir_all(outside.join("Deep")).unwrap();
        fs::write(vault_dir.join("Note"), "x").unwrap();
        symlink(&outside, vault_dir.join("Out")).unwrap();
        symlink(vault_dir.join("Clients"), vault_dir.join("Inside")).unwrap();

        let resolve = |path: &str| {
            resolve_space(&vault_dir, &SpacePath::parse(path).unwrap())
                .map(|(space, dir)| (space.into_string(), dir))
        };
        assert_eq!(resolve("").unwrap(), (String::new(), vault_dir.clone()));
        // Whatever the spelling asked for, the one on disk comes back.
        for asked in ["Clients/Acme", "clients/ACME"] {
            assert_eq!(
                resolve(asked).unwrap(),
                ("Clients/Acme".to_owned(), vault_dir.join("Clients/Acme"))
            );
        }
        // "é" as one character and as two are the same folder.
        fs::create_dir(vault_dir.join("Caf\u{e9}")).unwrap();
        assert_eq!(
            resolve("Cafe\u{301}").unwrap().0,
            resolve("Caf\u{e9}").unwrap().0
        );
        for refused in ["Out", "Out/Deep", "Inside", "Inside/Acme", "Note"] {
            assert!(
                matches!(resolve(refused), Err(AppError::InvalidInput(_))),
                "{refused}"
            );
        }
        assert!(matches!(resolve("Nope"), Err(AppError::NotFound(_))));
        assert!(matches!(
            resolve_space(&root.path().join("gone"), &SpacePath::default()),
            Err(AppError::VaultMissing(_))
        ));
    }

    #[test]
    fn the_space_of_a_file_comes_from_its_folder_even_when_it_is_gone() {
        let root = TempDir::new().unwrap();
        let vault_dir = root.path().join("vault");
        fs::create_dir_all(vault_dir.join("Clients")).unwrap();
        fs::create_dir_all(root.path().join("outside")).unwrap();
        symlink(root.path().join("outside"), vault_dir.join("Out")).unwrap();
        let canon = fs::canonicalize(&vault_dir).unwrap();

        let space =
            |path: PathBuf| space_of_file(&vault_dir, &canon, &path).map(SpacePath::into_string);
        assert_eq!(space(vault_dir.join("a.md")).as_deref(), Some(""));
        assert_eq!(space(canon.join("a.md")).as_deref(), Some(""));
        assert_eq!(
            space(canon.join("Clients/a.md")).as_deref(),
            Some("Clients")
        );
        assert_eq!(
            space(vault_dir.join("Gone/Deep/a.md")).as_deref(),
            Some("Gone/Deep")
        );
        for outside in [
            root.path().join("a.md"),
            vault_dir.join(".trash/a.md"),
            vault_dir.join("Out/a.md"),
            vault_dir.join("../a.md"),
        ] {
            assert_eq!(space(outside.clone()), None, "{}", outside.display());
        }
    }
}

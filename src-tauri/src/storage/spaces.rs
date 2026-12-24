//! Spaces: folders of the vault that hold meetings. The path rules below are the only ones, for
//! the vault, the watcher, the Audio Inbox and MCP. The `Store` methods are owned by
//! `spaces-join-calendar`.

use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use crate::contracts::{AppError, AppResult, Meeting, SPACE_MAX_DEPTH, Space};

use super::{Store, db, vault};

/// The longest name APFS allows, in bytes.
const MAX_NAME_BYTES: usize = 255;

/// A folder below the vault, as `Clients/Acme`. Empty for the vault folder itself. Every part is a
/// visible name, so a parsed path can never point outside the vault by itself; symlinks are
/// checked by [`resolve_space`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct SpacePath(String);

#[allow(dead_code)] // Remove with the first callers (W3).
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
#[allow(dead_code)] // Remove with the first caller (W1, W3).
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

impl Store {
    /// Every first-level folder of the vault, every folder that holds a meeting, and every folder
    /// with settings of its own that still exists. By path.
    pub fn list_spaces(&self) -> AppResult<Vec<Space>> {
        Err(AppError::NotImplemented("list_spaces".into()))
    }

    /// The Space a meeting is in, empty for the vault folder itself.
    pub fn meeting_space(&self, id: &str) -> AppResult<String> {
        self.with_conn(|conn| Ok(db::get_meeting(conn, id)?.space))
    }

    /// Creates the folder, and any above it. `InvalidInput` when it exists or cannot be a name.
    pub fn create_space(&self, _path: &str) -> AppResult<Space> {
        Err(AppError::NotImplemented("create_space".into()))
    }

    /// Renames the folder's last part, and moves its meetings and Spaces below it along.
    pub fn rename_space(&self, _path: &str, _name: &str) -> AppResult<Space> {
        Err(AppError::NotImplemented("rename_space".into()))
    }

    /// Removes an empty folder. `Busy` when anything but `.DS_Store` is in it: this never deletes
    /// a file someone made.
    pub fn delete_space(&self, _path: &str) -> AppResult<()> {
        Err(AppError::NotImplemented("delete_space".into()))
    }

    pub fn set_space_default_recipe(
        &self,
        _path: &str,
        _recipe_id: Option<&str>,
    ) -> AppResult<Space> {
        Err(AppError::NotImplemented("set_space_default_recipe".into()))
    }

    /// Moves the meeting's file to another Space, or to the vault folder itself for an empty
    /// `space`. Never overwrites a file. The caller checks that the meeting is not recording.
    pub fn move_meeting(&self, _id: &str, _space: &str) -> AppResult<Meeting> {
        Err(AppError::NotImplemented("move_meeting".into()))
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use tempfile::TempDir;

    use super::*;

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

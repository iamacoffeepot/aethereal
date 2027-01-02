//! Host filesystem snapshotting and materialization for [`TreeArchive`] (behind the `archive-fs` feature).

#![allow(clippy::disallowed_methods, reason = "host filesystem snapshot and materialization run outside actor turns")]

use super::{ArchiveEntry, ArchiveError, TreeArchive};
use crate::{Name, SymlinkTarget, TreePath};
use aethereal_data::text;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Default filter for snapshotting a Rust workspace: skips `.git`, `.DS_Store`, and Cargo `target` build directories
/// (at root or inside nested crates/guests), while preserving `target/` module directories beneath Rust source
/// directories (`src/`, `tests/`, `benches/`, `examples/`).
#[must_use]
pub fn default_workspace_filter(relative_path: &Path, is_directory: bool) -> bool {
    let Some(name) = relative_path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if name == ".git" {
        return false;
    }
    if is_directory {
        return name != "target" || is_inside_rust_source_dir(relative_path);
    }

    name != ".DS_Store"
}

/// Whether `relative_path` lies inside a standard Rust source directory (`src/`, `tests/`, `benches/`, or
/// `examples/`), where a `target/` subdirectory is a Rust module rather than a Cargo build directory.
fn is_inside_rust_source_dir(relative_path: &Path) -> bool {
    let Some(parent) = relative_path.parent() else {
        return false;
    };

    parent.components().any(|component| {
        matches!(
            component,
            Component::Normal(segment)
                if matches!(segment.to_str(), Some("src" | "tests" | "benches" | "examples"))
        )
    })
}

/// Snapshots the directory `root` into a [`TreeArchive`], visiting only entries for which `include(relative_path,
/// is_directory)` returns `true`.
///
/// Symbolic links are recorded as [`ArchiveEntry::Symlink`] without following them.
///
/// # Errors
///
/// [`ArchiveError::Io`], [`ArchiveError::InvalidPath`], or [`ArchiveError::PathConflict`].
pub fn snapshot_directory(root: &Path, include: impl Fn(&Path, bool) -> bool) -> Result<TreeArchive, ArchiveError> {
    fn walk(
        base: &Path,
        current: &Path,
        prefix: Option<&TreePath>,
        include: &dyn Fn(&Path, bool) -> bool,
        entries: &mut BTreeMap<TreePath, ArchiveEntry>,
    ) -> Result<(), ArchiveError> {
        let mut children: Vec<PathBuf> = fs::read_dir(current)
            .map_err(|error| ArchiveError::Io(text!("{}: {error}", current.display())))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| ArchiveError::Io(text!("{}: {error}", current.display())))?
            .into_iter()
            .map(|entry| entry.path())
            .collect();
        children.sort();

        for child in children {
            let relative =
                child.strip_prefix(base).map_err(|error| ArchiveError::Io(text!("{}: {error}", child.display())))?;
            let metadata = fs::symlink_metadata(&child)
                .map_err(|error| ArchiveError::Io(text!("{}: {error}", child.display())))?;
            let file_type = metadata.file_type();
            let is_dir = file_type.is_dir();
            if !include(relative, is_dir) {
                continue;
            }
            let Some(file_name) = child.file_name().and_then(|name| name.to_str()) else {
                return Err(ArchiveError::Io(text!("non-UTF-8 file name: {}", child.display())));
            };
            let name = Name::parse(file_name).map_err(|error| ArchiveError::Io(text!("{file_name}: {error}")))?;
            let tree_path = match prefix {
                None => TreePath::from_name(name),
                Some(parent) => parent.join(&name).map_err(ArchiveError::InvalidPath)?,
            };

            if file_type.is_symlink() {
                let target_path =
                    fs::read_link(&child).map_err(|error| ArchiveError::Io(text!("{}: {error}", child.display())))?;
                let Some(target_text) = target_path.to_str() else {
                    return Err(ArchiveError::Io(text!("non-UTF-8 symlink target at {}", child.display())));
                };
                let target = SymlinkTarget::parse(target_text)
                    .map_err(|error| ArchiveError::Io(text!("{}: {error}", child.display())))?;
                entries.insert(tree_path, ArchiveEntry::Symlink(target));
            } else if is_dir {
                walk(base, &child, Some(&tree_path), include, entries)?;
            } else if file_type.is_file() {
                let bytes =
                    fs::read(&child).map_err(|error| ArchiveError::Io(text!("{}: {error}", child.display())))?;
                let entry = if is_executable(&metadata) {
                    ArchiveEntry::Executable(bytes)
                } else {
                    ArchiveEntry::File(bytes)
                };
                entries.insert(tree_path, entry);
            }
        }

        Ok(())
    }

    let mut entries = BTreeMap::new();
    walk(root, root, None, &include, &mut entries)?;

    Ok(TreeArchive { entries })
}

/// Writes every entry in `archive` beneath `destination`, creating directories as needed.
///
/// # Errors
///
/// [`ArchiveError::Io`] when creating directories, writing files, setting permissions, or creating symlinks fails.
pub fn materialize_archive(archive: &TreeArchive, destination: &Path) -> Result<(), ArchiveError> {
    fs::create_dir_all(destination).map_err(|error| ArchiveError::Io(text!("{}: {error}", destination.display())))?;

    for (tree_path, entry) in &archive.entries {
        let mut target = destination.to_path_buf();
        for segment in tree_path.segments() {
            target.push(segment);
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| ArchiveError::Io(text!("{}: {error}", parent.display())))?;
        }
        match entry {
            ArchiveEntry::File(bytes) => {
                fs::write(&target, bytes).map_err(|error| ArchiveError::Io(text!("{}: {error}", target.display())))?;
            }
            ArchiveEntry::Executable(bytes) => {
                fs::write(&target, bytes).map_err(|error| ArchiveError::Io(text!("{}: {error}", target.display())))?;
                set_executable(&target)?;
            }
            ArchiveEntry::Symlink(link_target) => {
                create_symlink(link_target.as_str(), &target)?;
            }
            ArchiveEntry::Link(link) => {
                return Err(ArchiveError::Io(text!(
                    "cannot materialize unmaterialized cross-branch link `{tree_path}` from `{}`; export with                      ArchiveLinks::MaterializeLinks first",
                    link.head
                )));
            }
        }
    }

    Ok(())
}

/// Whether `metadata` marks the file executable on Unix platforms.
#[cfg(unix)]
fn is_executable(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;

    metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
const fn is_executable(_: &fs::Metadata) -> bool {
    false
}

/// Marks `path` executable (`0o755`) on Unix platforms.
#[cfg(unix)]
fn set_executable(path: &Path) -> Result<(), ArchiveError> {
    use std::os::unix::fs::PermissionsExt;

    let mut perms =
        fs::metadata(path).map_err(|error| ArchiveError::Io(text!("{}: {error}", path.display())))?.permissions();
    perms.set_mode(perms.mode() | 0o755);
    fs::set_permissions(path, perms).map_err(|error| ArchiveError::Io(text!("{}: {error}", path.display())))
}

#[cfg(not(unix))]
#[allow(clippy::unnecessary_wraps, reason = "matches the fallible unix signature")]
const fn set_executable(_: &Path) -> Result<(), ArchiveError> {
    Ok(())
}

/// Creates a relative symbolic link at `link_path` pointing to `target`.
#[cfg(unix)]
fn create_symlink(target: &str, link_path: &Path) -> Result<(), ArchiveError> {
    use std::os::unix::fs::symlink;

    symlink(target, link_path).map_err(|error| ArchiveError::Io(text!("{}: {error}", link_path.display())))
}

#[cfg(not(unix))]
fn create_symlink(_: &str, link_path: &Path) -> Result<(), ArchiveError> {
    Err(ArchiveError::Io(text!("symlinks unsupported on this platform: {}", link_path.display())))
}

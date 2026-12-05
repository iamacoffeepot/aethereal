//! Applying the changes between two trees to a checkout: [`export_diff`] (ADR-0068).

use super::StoreError;
use super::error::GitError;
use crate::{BlobRead, Node, Tree, TreeChange, TreePath, TreeRead, diff};
use aethereal_mobius_journal::Ref;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Component, Path, PathBuf};
use std::vec::Vec;

/// What happened at a path of a checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeStatus {
    /// Something was made where there was nothing: Git's `A`.
    Added,
    /// What was there was replaced: Git's `M`, or a change of kind, such as a file made a directory.
    Modified,
    /// What was there was taken away: Git's `D`.
    Removed,
}

/// One change [`export_diff`] applied to a checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedChange {
    /// What happened.
    pub status: ChangeStatus,
    /// Where, from the checkout's root.
    pub path: TreePath,
}

/// Whether a directory taken away may be left in place when it still holds something: what is not tracked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Untracked {
    /// The directory was removed: what Git does not track in it stays, and so does it.
    Kept,
    /// The directory is replaced by something else, which cannot be made while it holds anything.
    Refused,
}

/// Applies the changes from the tree `from` to the tree `to` of `store` to the checkout at `checkout`, which holds
/// `from`, and answers with each change, in the order of their paths.
///
/// Every removal is made first, the deepest first, then every addition, the shallowest first: so a directory that
/// becomes a file is emptied and taken away before the file is written, and a file that becomes a directory is taken
/// away before the directory is made. A file is written with mode `0o644` and an executable with `0o755` on Unix, and
/// a link is made with its relative target. A removed directory that still holds untracked files stays, as Git leaves
/// it.
///
/// Every path is joined beneath `checkout` one name at a time, each name a single plain component, and every directory
/// it passes through is checked to be a directory, not a link, before anything is written or removed: so nothing is
/// written or removed outside `checkout`, even through a link the checkout holds. Nothing is made over what is already
/// there.
///
/// # Errors
///
/// [`GitError::OutsideCheckout`] when a path passes through a link or a file of the checkout; [`GitError::Occupied`]
/// when something is where an entry is to be made, or a directory to be replaced still holds untracked files;
/// [`GitError::Checkout`] when the checkout cannot be read or written, an entry of `from` missing from it among
/// them; [`GitError::Unsupported`] when the host cannot make a link; and [`GitError::Tree`] and [`GitError::Store`]
/// when the store cannot read.
pub fn export_diff<S>(
    from: Ref<Tree>,
    to: Ref<Tree>,
    store: &S,
    checkout: &Path,
) -> Result<Vec<ExportedChange>, GitError<StoreError<S>>>
where
    S: TreeRead + BlobRead<Error = StoreError<S>>,
{
    let changes = diff(store, from, to).map_err(GitError::Tree)?;

    for change in changes.iter().rev() {
        match change {
            TreeChange::Removed { path, node } => remove(checkout, path, node, Untracked::Kept)?,
            TreeChange::Modified { path, from, .. } => remove(checkout, path, from, Untracked::Refused)?,
            TreeChange::Added { .. } => {}
        }
    }

    for change in &changes {
        match change {
            TreeChange::Added { path, node } | TreeChange::Modified { path, to: node, .. } => {
                create(store, checkout, path, node)?;
            }
            TreeChange::Removed { .. } => {}
        }
    }

    Ok(changes.into_iter().map(exported).collect())
}

/// What a change of a diff did to the checkout.
fn exported(change: TreeChange) -> ExportedChange {
    match change {
        TreeChange::Added { path, .. } => ExportedChange { status: ChangeStatus::Added, path },
        TreeChange::Modified { path, .. } => ExportedChange { status: ChangeStatus::Modified, path },
        TreeChange::Removed { path, .. } => ExportedChange { status: ChangeStatus::Removed, path },
    }
}

/// Takes away the `node` at `path`, a directory only when it is empty, or under [`Untracked::Kept`] left when it is
/// not.
fn remove<E>(checkout: &Path, path: &TreePath, node: &Node, untracked: Untracked) -> Result<(), GitError<E>> {
    let host = within(checkout, path)?;
    let removed = match node {
        Node::Directory(_) => fs::remove_dir(&host),
        Node::File(_) | Node::Executable(_) | Node::Symlink(_) => fs::remove_file(&host),
    };
    let Err(error) = removed else {
        return Ok(());
    };

    let is_not_empty = error.kind() == ErrorKind::DirectoryNotEmpty;
    if is_not_empty && untracked == Untracked::Kept {
        return Ok(());
    }

    if is_not_empty {
        return Err(GitError::Occupied { path: host });
    }

    Err(GitError::Checkout { path: host, error })
}

/// Makes the `node` at `path`, where nothing is.
fn create<S>(store: &S, checkout: &Path, path: &TreePath, node: &Node) -> Result<(), GitError<StoreError<S>>>
where
    S: TreeRead + BlobRead<Error = StoreError<S>>,
{
    let host = within(checkout, path)?;
    match node {
        Node::Directory(_) => make_directory(host),
        Node::File(blob) => write_file(host, &store.read_blob(*blob).map_err(GitError::Store)?.0, 0o644),
        Node::Executable(blob) => write_file(host, &store.read_blob(*blob).map_err(GitError::Store)?.0, 0o755),
        Node::Symlink(target) => make_link(host, target.as_str()),
    }
}

/// Makes the directory `host`, or keeps the one already there, which a removal left holding untracked files.
fn make_directory<E>(host: PathBuf) -> Result<(), GitError<E>> {
    let Err(error) = fs::create_dir(&host) else {
        return Ok(());
    };

    let is_directory = fs::symlink_metadata(&host).is_ok_and(|metadata| metadata.is_dir());
    if error.kind() == ErrorKind::AlreadyExists && is_directory {
        return Ok(());
    }

    if error.kind() == ErrorKind::AlreadyExists {
        return Err(GitError::Occupied { path: host });
    }

    Err(GitError::Checkout { path: host, error })
}

/// Writes `bytes` to a new file at `host`, with `mode` on Unix.
fn write_file<E>(host: PathBuf, bytes: &[u8], mode: u32) -> Result<(), GitError<E>> {
    let opened = OpenOptions::new().write(true).create_new(true).open(&host);
    let mut file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => return Err(GitError::Occupied { path: host }),
        Err(error) => return Err(GitError::Checkout { path: host, error }),
    };

    let written = file.write_all(bytes).and_then(|()| set_mode(&host, mode));
    written.map_err(|error| GitError::Checkout { path: host, error })
}

/// Sets the permissions of the file at `host` to `mode`, whatever the umask made of them.
#[cfg(unix)]
fn set_mode(host: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(host, fs::Permissions::from_mode(mode))
}

/// Keeps the permissions of the file at `host`: a host without Unix modes has no executable bit.
#[cfg(not(unix))]
fn set_mode(_host: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

/// Makes a symbolic link at `host` to `target`.
#[cfg(unix)]
fn make_link<E>(host: PathBuf, target: &str) -> Result<(), GitError<E>> {
    use std::os::unix::fs::symlink;

    match symlink(target, &host) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Err(GitError::Occupied { path: host }),
        Err(error) => Err(GitError::Checkout { path: host, error }),
    }
}

/// Refuses a symbolic link: this host has no portable one.
#[cfg(not(unix))]
fn make_link<E>(host: PathBuf, _target: &str) -> Result<(), GitError<E>> {
    Err(GitError::Unsupported { path: host })
}

/// The host path of `path` beneath `checkout`, each of its names one plain component, and each directory it passes
/// through checked to be a directory of the checkout, not a link or a file.
fn within<E>(checkout: &Path, path: &TreePath) -> Result<PathBuf, GitError<E>> {
    let mut host = checkout.to_path_buf();
    let mut names = path.segments().peekable();
    while let Some(name) = names.next() {
        let mut components = Path::new(name).components();
        let is_plain = components.next() == Some(Component::Normal(OsStr::new(name)));
        if !is_plain || components.next().is_some() {
            host.push(name);
            return Err(GitError::OutsideCheckout { path: host });
        }

        host.push(name);
        if names.peek().is_none() {
            break;
        }

        let metadata = fs::symlink_metadata(&host).map_err(|error| GitError::Checkout { path: host.clone(), error })?;
        if !metadata.is_dir() {
            return Err(GitError::OutsideCheckout { path: host });
        }
    }

    Ok(host)
}

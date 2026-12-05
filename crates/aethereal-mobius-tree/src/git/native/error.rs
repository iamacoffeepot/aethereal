//! Why the Git edge failed (ADR-0068).

use crate::git::LsTreeError;
use crate::{Commit, PathError, TreeError, TreePath};
use aethereal_data::Str;
use aethereal_mobius_journal::Ref;
use core::error::Error;
use core::fmt;
use std::io;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::string::String;

/// Why an import from or an export to Git failed: its store's error `E`, `git` itself, or what a repository or a
/// checkout holds (ADR-0068).
#[derive(Debug)]
pub enum GitError<E> {
    /// The store could not read or write.
    Store(E),
    /// A tree could not be walked.
    Tree(TreeError<E>),
    /// `git` could not be started or spoken to.
    Spawn {
        /// The `git` command.
        command: &'static str,
        /// What the host reported.
        error: io::Error,
    },
    /// `git` exited with a failure.
    Failed {
        /// The `git` command.
        command: &'static str,
        /// How it exited.
        status: ExitStatus,
        /// What it printed to its standard error.
        stderr: String,
    },
    /// `git` printed what the edge does not read.
    Output {
        /// The `git` command.
        command: &'static str,
        /// What was wrong with it.
        reason: &'static str,
    },
    /// An argument would be read by `git` as an option, or is empty.
    Argument {
        /// What the argument is.
        name: &'static str,
        /// The argument.
        text: String,
    },
    /// An entry of the imported tree is one a tree does not carry.
    Entry(LsTreeError),
    /// An imported symbolic link points where a [`SymlinkTarget`](crate::SymlinkTarget) cannot: at an absolute path,
    /// or through a name a tree refuses.
    Symlink {
        /// Where the link is.
        path: TreePath,
        /// Its target.
        target: Str,
        /// Why the target is refused.
        error: PathError,
    },
    /// An imported symbolic link's target is not UTF-8.
    SymlinkNotUtf8 {
        /// Where the link is.
        path: TreePath,
    },
    /// A range was given a base without the Git commit it was exported as, or that Git commit without a base.
    BaseMismatch,
    /// A commit to export names a parent no Git commit stands for: neither the range's base nor a commit of the range.
    Unexported {
        /// The parent.
        commit: Ref<Commit>,
    },
    /// A path of the checkout could not be read or written.
    Checkout {
        /// The path.
        path: PathBuf,
        /// What the host reported.
        error: io::Error,
    },
    /// A path of the checkout would pass through what is not one of its directories, a symbolic link or a file, so
    /// a write could land outside it.
    OutsideCheckout {
        /// The path, in the checkout.
        path: PathBuf,
    },
    /// Something the older tree does not hold is in the checkout where an entry is to be made.
    Occupied {
        /// The path, in the checkout.
        path: PathBuf,
    },
    /// The host cannot make a symbolic link.
    Unsupported {
        /// The path, in the checkout.
        path: PathBuf,
    },
}

impl<E: fmt::Display> fmt::Display for GitError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(error) => write!(f, "the store failed: {error}"),
            Self::Tree(error) => write!(f, "a tree could not be walked: {error}"),
            Self::Spawn { command, error } => write!(f, "git {command} could not be run: {error}"),
            Self::Failed { command, status, stderr } => write!(f, "git {command} failed ({status}): {}", stderr.trim()),
            Self::Output { command, reason } => write!(f, "git {command} {reason}"),
            Self::Argument { name, text } => write!(f, "the {name} {text:?} is empty or begins with `-`"),
            Self::Entry(error) => write!(f, "an entry is refused: {error}"),
            Self::Symlink { path, target, error } => write!(f, "the link {path} points at {target:?}: {error}"),
            Self::SymlinkNotUtf8 { path } => write!(f, "the target of the link {path} is not UTF-8"),
            Self::BaseMismatch => f.write_str("a range's base and the Git commit it was exported as go together"),
            Self::Unexported { commit } => write!(f, "no Git commit stands for the parent {}", commit.digest()),
            Self::Checkout { path, error } => write!(f, "{} could not be changed: {error}", path.display()),
            Self::OutsideCheckout { path } => {
                write!(f, "{} passes through what is not a directory of the checkout", path.display())
            }
            Self::Occupied { path } => write!(f, "something is already at {}", path.display()),
            Self::Unsupported { path } => write!(f, "{} cannot be made a symbolic link on this host", path.display()),
        }
    }
}

impl<E: Error + 'static> Error for GitError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(error) => Some(error),
            Self::Tree(error) => Some(error),
            Self::Spawn { error, .. } | Self::Checkout { error, .. } => Some(error),
            Self::Entry(error) => Some(error),
            Self::Symlink { error, .. } => Some(error),
            Self::Failed { .. }
            | Self::Output { .. }
            | Self::Argument { .. }
            | Self::SymlinkNotUtf8 { .. }
            | Self::BaseMismatch
            | Self::Unexported { .. }
            | Self::OutsideCheckout { .. }
            | Self::Occupied { .. }
            | Self::Unsupported { .. } => None,
        }
    }
}

//! Running `git` in one repository.

use super::error::GitError;
use crate::git::GitOid;
use std::ffi::OsStr;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::str;
use std::string::String;
use std::vec::Vec;

/// The variables that point `git` at a repository, a work tree, or an object store other than the one `-C` names.
const LOCATION_VARIABLES: [&str; 8] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
];

/// `git`, run in one repository.
#[derive(Debug, Clone, Copy)]
pub struct Git<'a> {
    repo: &'a Path,
}

impl<'a> Git<'a> {
    /// `git` in the repository, or a checkout of one, at `repo`.
    pub const fn new(repo: &'a Path) -> Self {
        Self { repo }
    }

    /// The command `git -C <repo> <args>`, with nothing ambient pointing it elsewhere.
    pub fn command<I: IntoIterator<Item = A>, A: AsRef<OsStr>>(self, args: I) -> Command {
        let mut command = Command::new("git");
        command.arg("-C").arg(self.repo).args(args);
        for variable in LOCATION_VARIABLES {
            command.env_remove(variable);
        }
        command
    }

    /// Runs `git <args>` as the command `name`, with `envs` set and `input` on its standard input, and answers with
    /// what it printed to its standard output.
    ///
    /// Each command run this way reads all of its input before it prints, so the input is written whole before the
    /// output is read.
    pub fn run<E>(
        self,
        name: &'static str,
        args: &[&str],
        envs: &[(&str, &str)],
        input: &[u8],
    ) -> Result<Vec<u8>, GitError<E>> {
        let spawn = |error| GitError::Spawn { command: name, error };
        let stdin = if input.is_empty() {
            Stdio::null()
        } else {
            Stdio::piped()
        };
        let mut child = self
            .command(args)
            .envs(envs.iter().copied())
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(spawn)?;

        if let Some(mut stdin) = child.stdin.take() {
            let written = stdin.write_all(input);
            // A `git` that fails before it has read everything closes its input: its exit and its standard error
            // say why, which the broken pipe does not.
            let is_broken_pipe = written.as_ref().is_err_and(|error| error.kind() == ErrorKind::BrokenPipe);
            if !is_broken_pipe {
                written.map_err(spawn)?;
            }
        }

        let output = child.wait_with_output().map_err(spawn)?;
        succeeded(name, output)
    }

    /// Runs `git <args>` as the command `name`, as [`Git::run`] does, and reads the one object name it prints.
    pub fn run_for_oid<E>(
        self,
        name: &'static str,
        args: &[&str],
        envs: &[(&str, &str)],
        input: &[u8],
    ) -> Result<GitOid, GitError<E>> {
        let printed = self.run(name, args, envs, input)?;
        let Some(line) = printed.strip_suffix(b"\n") else {
            return Err(GitError::Output { command: name, reason: "printed no line" });
        };

        let text = str::from_utf8(line).map_err(|_| GitError::Output { command: name, reason: "printed no UTF-8" })?;
        GitOid::parse(text).map_err(|_| GitError::Output { command: name, reason: "printed no full object name" })
    }
}

/// What the command `name` printed to its standard output, when it succeeded.
pub fn succeeded<E>(name: &'static str, output: Output) -> Result<Vec<u8>, GitError<E>> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        return Err(GitError::Failed { command: name, status: output.status, stderr });
    }

    Ok(output.stdout)
}

/// `text`, checked not to be read by `git` as an option: it is not empty and does not begin with `-`.
pub fn argument<'t, E>(name: &'static str, text: &'t str) -> Result<&'t str, GitError<E>> {
    if text.is_empty() || text.starts_with('-') {
        return Err(GitError::Argument { name, text: text.into() });
    }

    Ok(text)
}

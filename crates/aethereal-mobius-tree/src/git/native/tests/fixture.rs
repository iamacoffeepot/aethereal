//! Scratch repositories, `git` run in them as a fixed user that no ambient configuration reaches, and the files of a
//! checkout.

use crate::{BlobRead, BlobWrite, MemoryStore, Node};
use aethereal_mobius_journal::Blob;
use std::env;
use std::format;
use std::fs;
use std::io::Write;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{self, Command, Stdio};
use std::string::String;
use std::vec::Vec;

/// The variables that would point `git` at another repository, such as this one's while a hook runs the tests.
const LOCATION_VARIABLES: [&str; 5] =
    ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_COMMON_DIR"];

/// The user the fixture's own commits are made as.
pub const AUTHOR: &str = "fixture <fixture@example.invalid>";

/// A directory of its own under the host's temporary directory, removed with everything in it when dropped.
pub struct Scratch {
    root: PathBuf,
}

impl Scratch {
    /// The scratch directory of the test `test`, empty.
    pub fn new(test: &str) -> Self {
        let root = env::temp_dir().join(format!("aethereal-mobius-tree-git-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&root);
        assert!(fs::create_dir_all(&root).is_ok(), "{} is made", root.display());
        Self { root }
    }

    /// The path `name` in the scratch directory.
    pub fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// A new repository with a work tree at `name`, on `main`.
    pub fn repository(&self, name: &str) -> PathBuf {
        git(&self.root, &["init", "-q", "-b", "main", name]);
        self.path(name)
    }

    /// A new bare repository at `name`, on `main`.
    pub fn bare(&self, name: &str) -> PathBuf {
        git(&self.root, &["init", "-q", "--bare", "-b", "main", name]);
        self.path(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Runs `git -C <directory> <args>` as the fixture's user, and answers with what it printed, its last newline cut.
pub fn git(directory: &Path, args: &[&str]) -> String {
    git_with_input(directory, args, b"")
}

/// Runs `git -C <directory> <args>` as [`git`] does, with `input` on its standard input.
pub fn git_with_input(directory: &Path, args: &[&str], input: &[u8]) -> String {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(directory)
        .args(args)
        .envs([("GIT_CONFIG_NOSYSTEM", "1"), ("GIT_CONFIG_GLOBAL", "/dev/null")])
        .envs([("GIT_AUTHOR_NAME", "fixture"), ("GIT_COMMITTER_NAME", "fixture")])
        .envs([("GIT_AUTHOR_EMAIL", "fixture@example.invalid"), ("GIT_COMMITTER_EMAIL", "fixture@example.invalid")])
        .envs([("GIT_AUTHOR_DATE", "@1600000000 +0000"), ("GIT_COMMITTER_DATE", "@1600000000 +0000")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for variable in LOCATION_VARIABLES {
        command.env_remove(variable);
    }

    let Ok(mut child) = command.spawn() else {
        panic!("git runs");
    };
    if let Some(mut stdin) = child.stdin.take() {
        assert!(stdin.write_all(input).is_ok(), "git {args:?} takes its input");
    }
    let Ok(output) = child.wait_with_output() else {
        panic!("git {args:?} is waited for");
    };
    assert!(output.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));

    let mut printed = String::from_utf8_lossy(&output.stdout).into_owned();
    if printed.ends_with('\n') {
        printed.pop();
    }
    printed
}

/// Writes `bytes` to the file `path` beneath `root`, making its directory.
pub fn write_file(root: &Path, path: &str, bytes: &[u8]) {
    let file = root.join(path);
    if let Some(parent) = file.parent() {
        assert!(fs::create_dir_all(parent).is_ok(), "{} is made", parent.display());
    }
    assert!(fs::write(&file, bytes).is_ok(), "{} is written", file.display());
}

/// Writes `bytes` to the executable file `path` beneath `root`.
pub fn write_executable(root: &Path, path: &str, bytes: &[u8]) {
    write_file(root, path, bytes);
    let file = root.join(path);
    assert!(
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).is_ok(),
        "{} is made executable",
        file.display()
    );
}

/// Makes the link `path` beneath `root`, to `target`.
pub fn write_link(root: &Path, path: &str, target: &str) {
    let link = root.join(path);
    if let Some(parent) = link.parent() {
        assert!(fs::create_dir_all(parent).is_ok(), "{} is made", parent.display());
    }
    assert!(symlink(target, &link).is_ok(), "{} is linked", link.display());
}

/// The bytes of the file `path` beneath `root`.
pub fn read_file(root: &Path, path: &str) -> Vec<u8> {
    fs::read(root.join(path)).unwrap_or_else(|error| panic!("{path} is read: {error}"))
}

/// Whether the file `path` beneath `root` may be run.
pub fn is_executable(root: &Path, path: &str) -> bool {
    let Ok(metadata) = fs::symlink_metadata(root.join(path)) else {
        panic!("{path} is there");
    };
    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
}

/// Where the link `path` beneath `root` points.
pub fn read_link(root: &Path, path: &str) -> String {
    let Ok(target) = fs::read_link(root.join(path)) else {
        panic!("{path} is a link");
    };
    target.to_string_lossy().into_owned()
}

/// Whether anything, a dangling link included, is at `path` beneath `root`.
pub fn exists(root: &Path, path: &str) -> bool {
    fs::symlink_metadata(root.join(path)).is_ok()
}

/// A file of `bytes`, written to `store`.
pub fn stored_file(store: &mut MemoryStore, bytes: &[u8]) -> Node {
    let Ok(blob) = store.write_blob(&Blob(bytes.into())) else {
        panic!("a blob is written");
    };
    Node::File(blob)
}

/// The bytes of the file or executable `node` in `store`.
pub fn bytes_of(store: &MemoryStore, node: &Node) -> Vec<u8> {
    let (Node::File(blob) | Node::Executable(blob)) = node else {
        panic!("{node:?} is a file");
    };
    let Ok(Blob(bytes)) = store.read_blob(*blob) else {
        panic!("{node:?} is in the store");
    };
    bytes
}

/// The lines of `text`, sorted.
pub fn sorted_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    lines.sort();
    lines
}

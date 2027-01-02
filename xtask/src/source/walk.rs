//! The files a directory holds, at any depth.
//!
//! A symlink is never followed. `target/` and `.git/` are skipped: build output and object storage are not source.

use std::fs::{self, FileType};
use std::path::{Path, PathBuf};

/// Every `.rs` file under `root`, sorted.
pub fn rust_files(root: &Path) -> Vec<PathBuf> {
    walk(root, |kind, path| !kind.is_symlink() && path.extension().is_some_and(|extension| extension == "rs"))
}

/// Every `Cargo.toml` under `root`, sorted: a crate's each, whether the workspace holds it or leaves it out.
pub fn manifests(root: &Path) -> Vec<PathBuf> {
    walk(root, |kind, path| !kind.is_symlink() && path.ends_with("Cargo.toml"))
}

/// Every file under `root`, sorted.
#[cfg(test)]
pub fn files(root: &Path) -> Vec<PathBuf> {
    walk(root, |kind, _| !kind.is_symlink())
}

/// Every symlink under `root`, sorted.
#[cfg(test)]
pub fn symlinks(root: &Path) -> Vec<PathBuf> {
    walk(root, |kind, _| kind.is_symlink())
}

/// Each path under `root` that is no directory and `keeps` keeps, sorted. The walk is a stack of its own, never
/// recursion, so no depth of tree overflows.
fn walk(root: &Path, keeps: impl Fn(FileType, &Path) -> bool) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let skipped = path.ends_with("target") || path.ends_with(".git");
                if !skipped {
                    stack.push(path);
                }
            } else if keeps(kind, &path) {
                found.push(path);
            }
        }
    }
    found.sort();

    found
}

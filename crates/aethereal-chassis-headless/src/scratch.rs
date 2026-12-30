//! A directory of a test's own on the real disk: where a test that needs files keeps them, outside the engine.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{env, fs, process};

/// How many this process has made, which tells apart two of one name.
// An atomic, as the tests of one process run on threads of their own, with no actor between them.
static MADE: AtomicU64 = AtomicU64::new(0);

/// A directory of one test's, empty when it is made and removed when it is dropped, as a failing test's is too.
///
/// No other test has it, whether it runs in this process or in another. Bind it before what keeps files open in it, as
/// the last bound is the first dropped.
#[derive(Debug)]
pub struct Scratch {
    root: PathBuf,
}

impl Scratch {
    /// The directory of the test `test`, whose name is part of its own.
    ///
    /// # Panics
    ///
    /// Where the machine's directory for temporary files does not take it.
    #[must_use]
    #[allow(clippy::disallowed_methods, reason = "a test's own directory, outside the engine")]
    pub fn new(test: &str) -> Self {
        let made = MADE.fetch_add(1, Ordering::Relaxed);
        let root = env::temp_dir().join(format!("aethereal-{test}-{}-{made}", process::id()));
        // A process killed before its drop leaves its directory, and a later one may be given its number.
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap_or_else(|error| panic!("{} is made: {error}", root.display()));

        Self { root }
    }

    /// Where it is.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where it is, as a setting names it.
    #[must_use]
    pub fn setting(&self) -> String {
        self.root.display().to_string()
    }

    /// Where `name` is in it.
    #[must_use]
    pub fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    /// Where `name` is in it, as a setting names it.
    #[must_use]
    pub fn named(&self, name: &str) -> String {
        self.path(name).display().to_string()
    }
}

impl Drop for Scratch {
    #[allow(clippy::disallowed_methods, reason = "a test's own directory, outside the engine")]
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods, reason = "a test reads back its own directory, outside the engine")]
mod tests {
    use super::Scratch;
    use std::fs;
    use std::panic::{self, AssertUnwindSafe};
    use std::path::PathBuf;

    #[test]
    fn two_of_one_name_are_apart_and_each_is_removed_though_its_test_fails() {
        // Catches two tests that chose one name writing over each other's files, and a failed test's directory left on
        // the machine that ran it.
        let kept = Scratch::new("twice");
        assert!(fs::write(kept.path("file"), b"kept").is_ok());

        let mut lost = PathBuf::new();
        let failed = panic::catch_unwind(AssertUnwindSafe(|| {
            let scratch = Scratch::new("twice");
            lost = scratch.root().to_path_buf();
            assert!(fs::write(scratch.path("file"), b"lost").is_ok());
            assert!(!lost.is_dir(), "a test fails with its directory there");
        }));

        assert!(failed.is_err(), "the other test failed while it held {}", lost.display());
        assert_ne!(lost, kept.root());
        assert!(!lost.exists(), "{} is removed", lost.display());
        assert_eq!(fs::read(kept.path("file")).ok(), Some(b"kept".to_vec()));
    }
}

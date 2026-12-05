//! The vault itself, asked as the journal's jobs ask it, outside any engine (ADR-0063).
#![allow(clippy::disallowed_methods, reason = "a test makes and reads back its directory, outside the engine")]

use super::*;
use aethereal_mobius_journal::Unkept;
use std::{env, fs, process};

#[test]
fn a_read_before_the_vault_opens_is_refused_and_makes_nothing() {
    // Catches a read asked before the vault opens that makes the journal's directory, or is never answered, and a
    // reader that keeps the refusal it met before the writer opened, so it never reads once the journal is open.
    let root = env::temp_dir().join(format!("aethereal-mobius-journal-{}-unopened", process::id()));
    let _ = fs::remove_dir_all(&root);
    let settings = JournalSettings { root: root.display().to_string(), ..JournalSettings::default() };
    let vault = JournalDirectory::new(&settings);

    let early = pollster::block_on(vault.read_entries(Seq::ZERO, 8)).map(|page| page.head);
    let made_early = root.exists();
    let opened = pollster::block_on(vault.open());
    let read = pollster::block_on(vault.read_entries(Seq::ZERO, 8)).map(|page| (page.entries, page.head));
    drop(vault);
    let _ = fs::remove_dir_all(&root);

    assert_eq!(early, Err(Unkept));
    assert!(!made_early, "nothing is made before the vault opens");
    assert_eq!(opened, Ok(Seq::ZERO));
    assert_eq!(read, Ok((Vec::new(), Seq::ZERO)));
}

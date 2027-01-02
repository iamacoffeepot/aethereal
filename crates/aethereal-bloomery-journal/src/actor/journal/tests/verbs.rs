//! What the tests of other crates read and write the journal through, [`crate::harness`], over the root itself.

use super::{blobbed, counted, over, roomy};
use crate::actor::memory::Memory;
use crate::harness::{commit, log, log_after};
use crate::{Cause, JournalSettings, Seq};
use aethereal_substrate::harness::Unheard;
use std::vec::Vec;

#[test]
fn a_log_longer_than_a_page_is_read_to_its_head() -> Result<(), Unheard> {
    // Catches a log read as its first page alone, which answers a test that looks for a later entry as though it had
    // never been appended, whether the page is the reader's size or a journal's own smaller one.
    for most_read_entries in [64, 3] {
        let mut harness = over(Memory::default(), JournalSettings { most_read_entries, ..roomy() })?;
        for count in 1..=65 {
            let committed = commit(&mut harness, &counted(count, Cause::Seed))?;
            assert_eq!((committed.first, committed.head), (Seq::new(count.into()), Seq::new(count.into())));
        }

        let seqs: Vec<u64> = log(&mut harness)?.iter().map(|entry| entry.seq.value()).collect();
        assert!(seqs.iter().copied().eq(1..=65), "{seqs:?}");
        assert_eq!(log_after(&mut harness, Seq::new(64))?.len(), 1);
        assert_eq!(log_after(&mut harness, Seq::new(65))?, []);
    }

    Ok(())
}

#[test]
#[should_panic(expected = "the journal commits the batch, not TooLarge")]
fn a_refused_batch_fails_the_test_that_commits_it() {
    // Catches a commit that takes any answer as done: the batch a test seeds is refused, and the test goes on over a
    // journal that holds nothing.
    let small = JournalSettings { most_artifact_bytes: 8, ..roomy() };
    let Ok(mut harness) = over(Memory::default(), small) else {
        return;
    };

    let _ = commit(&mut harness, &blobbed(64));
}

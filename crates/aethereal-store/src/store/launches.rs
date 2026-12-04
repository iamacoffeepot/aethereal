//! The launches the store has handed out, and whose each is (ADR-0040).

use super::shelves::CopyName;
use crate::LaunchCopy;
use aethereal_actor::ErasedActorRef;
use aethereal_data::Bound;
use std::mem;

/// One launch: its copy and its `Code`, numbered as it is, and the actor it was made for.
#[derive(Bound)]
struct Handed {
    asker: ErasedActorRef,
    copy: LaunchCopy,
    launch: u64,
}

/// The launches the store has handed out and not yet removed, and the count the next takes. Never written: the store
/// removes every launch copy and `Code` as it begins, so its count starts again at nought.
#[derive(Bound, Default)]
pub struct Launches {
    /// Each launch each live actor asked for.
    handed: Vec<Handed>,
    /// The count the next launch takes.
    next: u64,
}

impl Launches {
    /// Numbers a launch of the binary `name` for `asker`, with `n` the next count, and keeps it as `asker`'s until it
    /// ends: its launch copy's name, `<name>-<n>`, and `n`, which names its `Code`.
    pub fn hand(&mut self, asker: ErasedActorRef, name: &CopyName) -> (LaunchCopy, u64) {
        let launch = self.next;
        let copy = name.copy(launch);
        self.next += 1;
        self.handed.push(Handed { asker, copy: copy.clone(), launch });

        (copy, launch)
    }

    /// Whether the launch numbered `launch` is `asker`'s, and not yet removed.
    pub fn is_of(&self, asker: ErasedActorRef, launch: u64) -> bool {
        self.handed.iter().any(|handed| handed.asker == asker && handed.launch == launch)
    }

    /// Lets go of every launch of `asker`, which has ended, and answers what they leave to remove: their launch copies,
    /// and the numbers that name their `Code`.
    pub fn ended(&mut self, asker: ErasedActorRef) -> (Vec<LaunchCopy>, Vec<u64>) {
        let (gone, kept): (Vec<Handed>, Vec<Handed>) =
            mem::take(&mut self.handed).into_iter().partition(|handed| handed.asker == asker);
        self.handed = kept;
        let codes = gone.iter().map(|handed| handed.launch).collect();
        let copies = gone.into_iter().map(|handed| handed.copy).collect();

        (copies, codes)
    }
}

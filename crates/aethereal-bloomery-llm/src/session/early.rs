//! Cancels recorded between a request and what the reaction to it records.

use crate::SessionId;
use crate::event::control::SessionCancelled;
use aethereal_bloomery_journal::{Cause, Seq};
use aethereal_data::Plain;
use alloc::collections::BTreeMap;

/// A cancel, and the entry that recorded it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct EarlyCancel {
    at: Seq,
    cancelled: SessionCancelled,
}

/// The cancels a fold of the log keeps until what they cancel is recorded (ADR-0069).
///
/// A session is opened and prompted by a reaction to the entry that asked for it, so a person who asks and then
/// cancels at once has both in the log ahead of the opening. The opening and the prompt name what they answer as their
/// cause: one that answers an entry from before the cancel is cancelled already, and one that answers a later entry
/// asks anew.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.llm.early_cancels")]
pub struct EarlyCancels {
    sessions: BTreeMap<SessionId, EarlyCancel>,
}

impl EarlyCancels {
    /// Keeps `cancelled`, recorded at `at`.
    pub fn keep(&mut self, at: Seq, cancelled: SessionCancelled) {
        self.sessions.insert(cancelled.session.clone(), EarlyCancel { at, cancelled });
    }

    /// The cancel that stands over what is recorded of `session` now for `cause`, if any. What was kept of the session
    /// is forgotten.
    pub fn standing_over(&mut self, session: &SessionId, cause: Cause) -> Option<SessionCancelled> {
        let EarlyCancel { at, cancelled } = self.sessions.remove(session)?;
        let Cause::Entry(asked) = cause else {
            return None;
        };

        (asked < at).then_some(cancelled)
    }
}

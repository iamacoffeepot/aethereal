//! An item: one thing an actor is handed to react to (ADR-0009).

use crate::{Asking, Ended, Mail};

/// One thing an actor is handed to react to, from the stream of them the engine keeps for it (ADR-0009).
///
/// An actor is run in a step when its stream has items, and each item is a
/// turn of its own. Each item has a source, the actor it comes from, which is
/// whom the answer to a request reaches.
#[derive(Clone)]
pub enum Item<'a> {
    /// A piece of mail. Its source is its sender.
    Mail(Mail<'a>),
    /// An actor this one watches has ended. Its source is that actor, so a send to it is not delivered.
    Ended(Ended),
    /// The answer to a request this actor asked, and what the engine kept of the request: the context it kept for it
    /// (ADR-0017). Its source is the actor asked.
    Answer { mail: Mail<'a>, asking: &'a Asking },
    /// What the engine says of a request this actor asked that was not answered, an
    /// [`Unanswered`](crate::Unanswered), and what the engine kept of the request: the kind it was to be answered
    /// with, whose handler it is handed to, and the context it kept for it (ADR-0017). Its source is the actor asked.
    Unanswered { mail: Mail<'a>, asking: &'a Asking },
}

#[cfg(feature = "std")]
impl<'a> Item<'a> {
    /// The pins the item's bytes hold, each at where its reference begins: none for an ending, whose bytes refer to no
    /// blob (ADR-0014).
    #[must_use]
    pub fn pinned(&self) -> crate::Pinned<'a> {
        match self {
            Self::Mail(mail) | Self::Answer { mail, .. } | Self::Unanswered { mail, .. } => mail.pinned(),
            Self::Ended(_) => crate::Pinned::nothing(),
        }
    }

    /// Visits every blob pin carried by the item: the mail's own pins and, for an answer or unanswered reply, the pins
    /// held by the request's context and lent blobs (ADR-0014, ADR-0072).
    pub fn each_pin(&self, mut visit: impl FnMut(&crate::Bytes)) {
        match self {
            Self::Mail(mail) => mail.pinned().each(|_, pin| visit(pin)),
            Self::Answer { mail, asking } | Self::Unanswered { mail, asking } => {
                mail.pinned().each(|_, pin| visit(pin));
                for pin in asking.context.pins() {
                    visit(pin);
                }
                for pin in &asking.lent {
                    visit(pin);
                }
            }
            Self::Ended(_) => {}
        }
    }
}

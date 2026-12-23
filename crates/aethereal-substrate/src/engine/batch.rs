//! The batches the engine prepares an actor for before their turns: its waiting items, as many as it takes turns of
//! between two looks at the clock, or one hop (ADR-0011, ADR-0013, ADR-0015).

use super::Lists;
use super::Reading;
use super::ask::{self, Answering};
use super::fuse::Hop;
use crate::stream::{self, Handed, Pieces};
use crate::{Context, Envelope};
use aethereal_actor::{Arena, Batch, Chain, Item, Mail, Peeked, PinSource, SenderType};
use std::iter;

/// A batch of one actor's waiting items: `first`, and after it as many of `rest` as make
/// [`SLICE_EVERY`](super::SLICE_EVERY), or as are left, each an answer when it answers a request of those the actor
/// `waits` on. An answer to none of them is left out, as it runs no turn (ADR-0017).
pub(super) struct Waiting<'w, 'r, 'p> {
    pub(super) reading: &'w Reading<'r>,
    pub(super) waits: &'w ask::Waiting,
    pub(super) first: Handed<'p>,
    pub(super) rest: &'w Pieces<'p>,
    /// The bytes of the mail its part carried over.
    pub(super) carried: &'p [u8],
    /// Where the pins of the mail are found: the step's arenas and the part's carried bytes.
    pub(super) pins: &'w PinSource<'p>,
}

/// A batch of one hop, a piece of mail handed straight to its receiver in the step (ADR-0013): an answer when it
/// answers a request of those the receiver `waits` on, and nothing when it answers none of them, as it runs no turn
/// (ADR-0017).
pub(super) struct OneHop<'w, 'r> {
    pub(super) reading: &'w Reading<'r>,
    pub(super) waits: &'w ask::Waiting,
    pub(super) hop: &'w Hop,
    pub(super) lists: &'w Lists,
    /// The arena the hop's bytes were written in, which holds the pins of the blobs they refer to.
    pub(super) arena: &'w Arena,
}

/// The item `handed` is, as a turn reads it, handed to an actor that is `answering` it, and the context of what its
/// turn asks for: bytes read from `reading`'s arenas, or from `carried`, whose pins `pins` finds.
#[allow(clippy::inline_always, reason = "once for every item, read inline in the loop that hands it")]
#[inline(always)]
pub(super) fn read<'a>(
    handed: Handed<'a>,
    reading: &Reading<'a>,
    carried: &'a [u8],
    pins: &'a PinSource<'a>,
    answering: Answering<'a>,
) -> (Item<'a>, Context) {
    let source = handed.source();
    match handed {
        Handed::Mail { envelope: Envelope { kind, sent_as, root, depth, .. }, bytes, .. } => {
            let bytes = stream::read(bytes, reading.mail, carried);
            let sender_type = SenderType::Stamped(sent_as);
            let mail = Mail::new(
                *kind,
                bytes,
                pins,
                source,
                sender_type,
                Chain { root: *root, depth: *depth },
                reading.read_limit,
            );

            (ask::item(mail, answering), Context { root: *root, depth: depth + 1 })
        }
        Handed::Ended { ended, context } => (Item::Ended(ended.clone()), *context),
    }
}

impl Batch for Waiting<'_, '_, '_> {
    fn each(&self, visit: &mut dyn FnMut(Peeked<'_>)) {
        let rest = self.rest.clone().take(super::SLICE_EVERY as usize - 1);
        for handed in iter::once(self.first).chain(rest) {
            let source = handed.source();
            let answering = self.waits.answering(handed.tie());
            if matches!(answering, Answering::Stray) {
                continue;
            }
            let (item, context) = read(handed, self.reading, self.carried, self.pins, answering);
            let chain = Chain { root: context.root, depth: context.depth - 1 };
            visit(Peeked { item, source, chain, tie: handed.tie(), due: handed.due() });
        }
    }
}

impl Batch for OneHop<'_, '_> {
    fn each(&self, visit: &mut dyn FnMut(Peeked<'_>)) {
        let hop = self.hop;
        let answering = self.waits.answering(hop.tie);
        if matches!(answering, Answering::Stray) {
            return;
        }
        let bytes = self.lists.fusing.bytes(hop);
        let pins = PinSource::copied(bytes, self.arena.pinned(hop.sent));
        let chain = Chain { root: hop.root, depth: hop.depth };
        let sender_type = SenderType::Stamped(&hop.sent_as);
        let mail = Mail::new(hop.kind, bytes, &pins, hop.from, sender_type, chain, self.reading.read_limit);
        visit(Peeked { item: ask::item(mail, answering), source: hop.from, chain, tie: hop.tie, due: hop.due });
    }
}

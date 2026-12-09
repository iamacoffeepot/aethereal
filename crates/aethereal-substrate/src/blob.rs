//! The blobs the engine holds, and the pins that keep each one (ADR-0014).

use aethereal_actor::pins::Change;
use aethereal_actor::{BlobId, Maker, Puts, Stored};
use aethereal_data::Digest;
use std::collections::HashMap;
use std::sync::Arc;

/// The blobs the engine holds, each with its pins, and the budget their bytes come out of (ADR-0014).
///
/// Turns read it and nothing writes it while they run. When a step's turns are
/// done, it takes in the blobs each writer put, sums the changes to their pins,
/// and frees each blob left with none.
pub struct Blobs {
    /// Which engine of the process holds them, in the id of each.
    engine: u32,
    held: HashMap<u64, Held>,
    /// The bytes the host lets all blobs hold.
    budget: usize,
    /// The bytes the blobs held hold: the capacity of each one's buffer, which is kept whole.
    in_use: usize,
    /// The blobs taken in, or whose pins changed, since the last sweep: the only ones a sweep can free.
    touched: Vec<u64>,
}

/// One blob, in the buffer it was put in, who put it, how many pins it has, and whether its hash is known.
struct Held {
    /// What it holds, bytes or text proven UTF-8 as it was put, in the buffer it was put in, kept whole to go back to
    /// `maker` once the blob is freed (ADR-0042, ADR-0062). Shared with each job that refers to it, which reads the
    /// buffer rather than a copy of it (ADR-0018).
    stored: Arc<Stored>,
    maker: Maker,
    pins: i64,
    content: Content,
}

/// What the store knows of a blob's content beyond its bytes: its hash, once something has asked for it (ADR-0014).
#[derive(Clone, Copy)]
enum Content {
    Unhashed,
    Hashed(Digest),
}

impl Blobs {
    /// No blobs, with `budget` bytes for them.
    #[must_use]
    pub fn new(engine: u32, budget: usize) -> Self {
        Self { engine, held: HashMap::new(), budget, in_use: 0, touched: Vec::new() }
    }

    /// The bytes of the blob `id` names, when it is held: of text as of bytes.
    #[must_use]
    pub fn read(&self, id: BlobId) -> Option<&[u8]> {
        self.stored(id).map(Stored::bytes)
    }

    /// What the blob `id` names holds, bytes or text, when it is held (ADR-0062).
    #[must_use]
    pub fn stored(&self, id: BlobId) -> Option<&Stored> {
        self.held.get(&id.bits()).map(|held| &*held.stored)
    }

    /// The hash kept for the blob `id` names, when it is held and something has asked for its hash.
    #[must_use]
    pub fn hash(&self, id: BlobId) -> Option<Digest> {
        self.held.get(&id.bits())?.content.hash()
    }

    /// What the blob `id` names holds, shared rather than copied, and its hash when one is kept, when it is held: for a
    /// job that refers to it (ADR-0018). The blob is still freed, and its bytes taken off the budget, at the step its
    /// last pin goes; its buffer goes back to its maker only once nothing shares it.
    #[must_use]
    pub fn shared(&self, id: BlobId) -> Option<(Arc<Stored>, Option<Digest>)> {
        let held = self.held.get(&id.bits())?;

        Some((Arc::clone(&held.stored), held.content.hash()))
    }

    /// The hash of the blob `id` names, when it is held: the one kept, or one computed now and kept.
    pub fn hash_now(&mut self, id: BlobId) -> Option<Digest> {
        let held = self.held.get_mut(&id.bits())?;
        let hash = match held.content {
            Content::Hashed(hash) => hash,
            Content::Unhashed => Digest::of(held.stored.bytes()),
        };
        held.content = Content::Hashed(hash);

        Some(hash)
    }

    /// Every hash kept, in no order.
    #[cfg(test)]
    pub(crate) fn kept_hashes(&self) -> Vec<Digest> {
        self.held.values().filter_map(|held| held.content.hash()).collect()
    }

    /// The bytes of the budget, held or not.
    #[must_use]
    pub const fn budget(&self) -> usize {
        self.budget
    }

    /// The bytes the budget has left.
    #[must_use]
    pub const fn room(&self) -> usize {
        self.budget.saturating_sub(self.in_use)
    }

    /// How many blobs are held, and their bytes.
    #[must_use]
    pub fn held(&self) -> (usize, usize) {
        (self.held.len(), self.in_use)
    }

    /// Takes in what one writer left: the blobs it put, with no pins yet, as the pins each was put with come with the
    /// changes; then the hashes its turns computed, of those blobs or of ones already held.
    ///
    /// # Panics
    ///
    /// Panics when a blob comes in under an id one held has, which the writers' counts rule out.
    pub fn take_in(&mut self, puts: &mut Puts) {
        for (id, stored, maker) in puts.take() {
            self.in_use += stored.capacity();
            let held = Held { stored: Arc::new(stored), maker, pins: 0, content: Content::Unhashed };
            let was_held = self.held.insert(id.bits(), held).is_some();
            assert!(!was_held, "blob store: a blob was put under the id {id:?}, which is already held");
            self.touched.push(id.bits());
        }
        // A blob freed since its hash was computed has nothing to keep it with.
        for (id, hash) in puts.take_hashed() {
            if let Some(held) = self.held.get_mut(&id.bits()) {
                held.content = Content::Hashed(hash);
            }
        }
    }

    /// Sums `changes` into the blobs' pins, and leaves the list empty, with its room.
    pub fn change(&mut self, changes: &mut Vec<Change>) {
        for (id, by) in changes.drain(..) {
            if let Some(held) = self.held.get_mut(&id.bits()) {
                held.pins += by;
                self.touched.push(id.bits());
            }
        }
    }

    /// Frees every blob taken in or changed since the last sweep that has no pin left, once every change to the
    /// pins of the step has been summed, and hands `freed` each one's id, its buffer, and who put it, for the buffer
    /// to go back to its maker or be dropped: a blob of text's as bytes, as a buffer is kept for either (ADR-0042,
    /// ADR-0062).
    ///
    /// A blob is freed, and its bytes taken off the budget, at the step its last pin goes, whatever else shares its
    /// buffer, so what the store holds is decided by the steps alone (ADR-0014). A job cancelled as it ran on another
    /// thread may still share the buffer as it finishes; its buffer is then handed as none, and is dropped by whoever
    /// lets go of it last, rather than handed back to be filled while it is read (ADR-0018, ADR-0042).
    pub fn sweep(&mut self, mut freed: impl FnMut(BlobId, Option<Vec<u8>>, Maker)) {
        for bits in self.touched.drain(..) {
            let is_unpinned = self.held.get(&bits).is_some_and(|held| held.pins <= 0);
            if is_unpinned && let Some(held) = self.held.remove(&bits) {
                debug_assert_eq!(held.pins, 0, "blob store: a blob lost more pins than it had");
                self.in_use -= held.stored.capacity();
                let buffer = Arc::try_unwrap(held.stored).ok().map(Stored::into_bytes);
                freed(BlobId::new(self.engine, bits), buffer, held.maker);
            }
        }
    }
}

impl Content {
    /// The hash, when it is known.
    const fn hash(self) -> Option<Digest> {
        match self {
            Self::Hashed(hash) => Some(hash),
            Self::Unhashed => None,
        }
    }
}

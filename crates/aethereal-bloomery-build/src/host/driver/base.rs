//! The base layer's artifacts the driver keeps read across builds: a base layer is frozen and shared by every build
//! over it, so what one build read of it from the journal the next is handed without a round trip, a copy, or a hash,
//! and what one put in the engine for its runs the next runs over as it is, with no put or hash of its own.

use crate::SabiBlob;
use crate::sabi::SabiStore;
use aethereal_actor::Bytes;
use aethereal_data::{Bound, Digest};
use std::boxed::Box;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// What the driver keeps of the base layer its builds run over: nothing until one is built over, and then that one
/// alone, let go of whole as a build names another, as the driver keeps only the active toolchain's programs.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub(super) enum BaseCache {
    /// No build has run over a base layer.
    Unkept,
    /// The base layer of the latest build.
    Kept(Box<KeptBase>),
}

/// One base layer's artifacts, as read, and as put in the engine for runs.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub(super) struct KeptBase {
    /// The journal's digest of the [`BaseLayer`](crate::BaseLayer).
    base: Digest,
    /// The Sabi digest of each artifact the base layer holds: only these are kept.
    artifacts: BTreeSet<Digest>,
    /// Each artifact of it read so far, framed, by its Sabi digest, shared with the store of each build over it.
    blobs: BTreeMap<Digest, Arc<[u8]>>,
    /// The engine's blob of each artifact of it a run has been laid out with, by its Sabi digest, put and hashed once
    /// (ADR-0018): every step of every build over the base layer refers to the same blob, and its hash is never
    /// computed again.
    handles: BTreeMap<Digest, Bytes>,
}

impl BaseCache {
    /// Keeps the base layer `base`, holding `artifacts`, for a build over it: what is kept of it already stays, and
    /// what is kept of any other is let go of.
    pub(super) fn keep(&mut self, base: Digest, artifacts: &[SabiBlob]) {
        if let Self::Kept(kept) = self
            && kept.base == base
        {
            return;
        }
        let artifacts = artifacts.iter().map(|artifact| artifact.sabi_digest).collect();

        let (blobs, handles) = (BTreeMap::new(), BTreeMap::new());

        *self = Self::Kept(Box::new(KeptBase { base, artifacts, blobs, handles }));
    }

    /// Hands `store` every artifact of the base layer kept, already digest-verified when read from the journal, so a
    /// build over it reads and hashes none of them again.
    pub(super) fn seed(&self, store: &mut SabiStore) {
        let Self::Kept(kept) = self else {
            return;
        };
        for (&digest, framed) in &kept.blobs {
            store.seed_verified(digest, Arc::clone(framed));
        }
    }

    /// Keeps `framed`, read from the journal and checked as the artifact `sabi_digest`, when it is one of the base
    /// layer's: shared, not copied.
    pub(super) fn remember(&mut self, sabi_digest: Digest, framed: &Arc<[u8]>) {
        if let Self::Kept(kept) = self
            && kept.artifacts.contains(&sabi_digest)
        {
            kept.blobs.entry(sabi_digest).or_insert_with(|| Arc::clone(framed));
        }
    }

    /// The engine's blob of the artifact `sabi_digest`, when it is the base layer's and a run was laid out with it.
    pub(super) fn handle(&self, sabi_digest: Digest) -> Option<&Bytes> {
        let Self::Kept(kept) = self else {
            return None;
        };

        kept.handles.get(&sabi_digest)
    }

    /// Keeps `handle`, the engine's blob of the artifact `sabi_digest`, put and hashed for a run, when it is one of the
    /// base layer's, for every later run over it; hands it back when it is not, for the build to keep as its own.
    pub(super) fn hold(&mut self, sabi_digest: Digest, handle: Bytes) -> Option<Bytes> {
        match self {
            Self::Kept(kept) if kept.artifacts.contains(&sabi_digest) => {
                kept.handles.entry(sabi_digest).or_insert(handle);
                None
            }
            Self::Kept(_) | Self::Unkept => Some(handle),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sabi::Unready;
    use crate::samples::kept;
    use std::vec;

    /// A store that knows of each of `artifacts`, as a build's plan over a base layer of them begins.
    fn knowing(artifacts: &[SabiBlob]) -> SabiStore {
        let mut store = SabiStore::default();
        for artifact in artifacts {
            store.know(*artifact);
        }
        store
    }

    #[test]
    fn a_second_build_over_a_base_layer_is_handed_what_the_first_read_and_another_base_layer_lets_it_go() {
        // Catches a cache that hands a build nothing it kept, so every build reads the base layer from the journal
        // again; one that keeps what is no artifact of the base layer, such as a build's own results; and one that
        // keeps an old base layer's artifacts past a build over another, holding both in memory.
        let (sysroot, prebuilt, other) = (b"sysroot set".as_slice(), b"prebuilt set".as_slice(), b"own".as_slice());
        let artifacts = [kept(sysroot), kept(prebuilt)];
        let (base, next) = (Digest::of(b"base layer"), Digest::of(b"next base layer"));
        let mut cache = BaseCache::Unkept;

        cache.keep(base, &artifacts);
        cache.remember(artifacts[0].sabi_digest, &Arc::from(sysroot));
        cache.remember(Digest::of(other), &Arc::from(other));
        cache.keep(base, &artifacts);
        let mut second = knowing(&artifacts);
        cache.seed(&mut second);
        assert_eq!(second.bytes(artifacts[0].sabi_digest), Ok(sysroot));
        assert_eq!(second.bytes(artifacts[1].sabi_digest), Err(Unready::Fetch(vec![artifacts[1]])));
        assert!(!second.knows(Digest::of(other)), "a build's own artifact is not the base layer's");

        cache.keep(next, &artifacts);
        let mut third = knowing(&artifacts);
        cache.seed(&mut third);
        assert_eq!(third.bytes(artifacts[0].sabi_digest), Err(Unready::Fetch(vec![artifacts[0]])));
    }
}

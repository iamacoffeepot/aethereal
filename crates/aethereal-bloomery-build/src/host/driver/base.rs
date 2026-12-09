//! The base layer's artifacts the driver keeps read across builds: a base layer is frozen and shared by every build
//! over it, so what one build read of it from the journal the next is handed without a round trip, a copy, or a hash.

use crate::SabiBlob;
use crate::sabi::SabiStore;
use aethereal_data::{Digest, Plain};
use std::boxed::Box;
use std::collections::{BTreeMap, BTreeSet};
use std::vec::Vec;

/// What the driver keeps of the base layer its builds run over: nothing until one is built over, and then that one
/// alone, let go of whole as a build names another, as the driver keeps only the active toolchain's programs.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub(super) enum BaseCache {
    /// No build has run over a base layer.
    Unkept,
    /// The base layer of the latest build.
    Kept(Box<KeptBase>),
}

/// One base layer's artifacts, as read.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub(super) struct KeptBase {
    /// The journal's digest of the [`BaseLayer`](crate::BaseLayer).
    base: Digest,
    /// The Sabi digest of each artifact the base layer holds: only these are kept.
    artifacts: BTreeSet<Digest>,
    /// Each artifact of it read so far, framed, by its Sabi digest.
    blobs: BTreeMap<Digest, Vec<u8>>,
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

        *self = Self::Kept(Box::new(KeptBase { base, artifacts, blobs: BTreeMap::new() }));
    }

    /// Hands `store` every artifact of the base layer kept, already digest-verified when read from the journal, so a
    /// build over it reads and hashes none of them again.
    pub(super) fn seed(&self, store: &mut SabiStore) {
        let Self::Kept(kept) = self else {
            return;
        };
        for (&digest, framed) in &kept.blobs {
            store.seed_verified(digest, framed.clone());
        }
    }

    /// Keeps `framed`, read from the journal as the artifact `sabi_digest`, when it is one of the base layer's.
    pub(super) fn remember(&mut self, sabi_digest: Digest, framed: &[u8]) {
        if let Self::Kept(kept) = self
            && kept.artifacts.contains(&sabi_digest)
        {
            kept.blobs.entry(sabi_digest).or_insert_with(|| framed.to_vec());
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
        cache.remember(artifacts[0].sabi_digest, sysroot);
        cache.remember(Digest::of(other), other);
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

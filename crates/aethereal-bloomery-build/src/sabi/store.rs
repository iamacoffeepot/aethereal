//! The framed Sabi artifacts one build knows of: held in memory, or kept in the journal and read when a step needs
//! them.

use super::{from_sabi, to_sabi};
use crate::SabiBlob;
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::{Digest, Plain, Str, text};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use sabi_contracts::{Kind, citations, frame, unframe};

/// What a framed artifact cites, read once as it enters a store: an artifact is named by its bytes' digest, so what it
/// cites never changes, and no closure walked through it reads its bytes again.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.cited")]
enum Cited {
    /// The Sabi digest of each artifact it references, in the order it cites them.
    Walked(Arc<[Digest]>),
    /// Why it cannot be walked: it breaks Sabi's contract, which a closure through it answers.
    Unwalkable(Str),
}

/// A framed artifact in memory, with what it cites.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.framed")]
pub struct Framed {
    bytes: Arc<[u8]>,
    cited: Cited,
}

impl Framed {
    /// `bytes`, with what they cite read from them.
    #[must_use]
    pub fn new(bytes: Arc<[u8]>) -> Self {
        let cited = match citations(&bytes) {
            Ok(cited) => Cited::Walked(cited.into_iter().map(|reference| from_sabi(reference.digest)).collect()),
            Err(error) => Cited::Unwalkable(text!("{error:?}")),
        };

        Self { bytes, cited }
    }

    /// Its framed bytes.
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Where an artifact's framed bytes are.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.held")]
pub enum Held {
    /// In memory: made by the build, staged by a run it saw, or read from the journal. Shared, so a base layer's
    /// artifacts, kept by its driver across builds, are handed to each build's store with no copy and no second read
    /// of what they cite.
    Bytes(Framed),
    /// In the journal, not yet read.
    Vault(Ref<Blob>),
}

/// Why what was asked of the store cannot be answered yet, or at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unready {
    /// These artifacts are kept in the journal and must be read first.
    Fetch(Vec<SabiBlob>),
    /// The artifacts break Sabi's contract, or cite one the build knows nothing of.
    Broken(Str),
}

/// Every framed Sabi artifact a build knows of, by its Sabi digest.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.sabi_store")]
pub struct SabiStore {
    entries: BTreeMap<Digest, Held>,
}

impl SabiStore {
    /// Holds `framed`, answering its digest.
    pub fn put(&mut self, framed: impl Into<Arc<[u8]>>) -> Digest {
        let framed = framed.into();
        let digest = Digest::of(&framed);
        self.entries.insert(digest, Held::Bytes(Framed::new(framed)));

        digest
    }

    /// Frames `value` and holds it, answering a reference to it.
    ///
    /// # Errors
    ///
    /// [`Unready::Broken`] when the value breaks a rule of its kind.
    pub fn put_kind<K: Kind>(&mut self, value: &K) -> Result<sabi_contracts::Ref<K>, Unready> {
        let framed = frame(value).map_err(|error| Unready::Broken(text!("a {} does not frame: {error:?}", K::NAME)))?;

        Ok(sabi_contracts::Ref::new(to_sabi(self.put(framed))))
    }

    /// Knows of `blob`, kept in the journal, unless its bytes are held already.
    pub fn know(&mut self, blob: SabiBlob) {
        self.entries.entry(blob.sabi_digest).or_insert(Held::Vault(blob.blob));
    }

    /// Holds `framed`, read from the journal as the artifact `digest`.
    ///
    /// # Errors
    ///
    /// Why it is not that artifact: its bytes hash to another digest.
    pub fn fill(&mut self, digest: Digest, framed: impl Into<Arc<[u8]>>) -> Result<(), Str> {
        let framed = framed.into();
        let found = Digest::of(&framed);
        if found != digest {
            return Err(text!("the journal's blob of {digest} holds the bytes of {found}"));
        }
        self.entries.insert(digest, Held::Bytes(Framed::new(framed)));

        Ok(())
    }

    /// Holds `framed` under `digest` when the caller already verified `Digest::of(framed.bytes()) == digest` (such as
    /// from the driver's active base-layer cache), sharing its bytes and what they cite rather than reading them again.
    pub fn seed_verified(&mut self, digest: Digest, framed: Framed) {
        self.entries.insert(digest, Held::Bytes(framed));
    }

    /// The artifact `digest` as held in memory, when it is.
    #[must_use]
    pub fn framed(&self, digest: Digest) -> Option<&Framed> {
        match self.entries.get(&digest) {
            Some(Held::Bytes(framed)) => Some(framed),
            Some(Held::Vault(_)) | None => None,
        }
    }

    /// Whether the store knows of `digest`, held or kept.
    #[must_use]
    pub fn knows(&self, digest: Digest) -> bool {
        self.entries.contains_key(&digest)
    }

    /// The artifact `digest`'s framed bytes.
    ///
    /// # Errors
    ///
    /// [`Unready::Fetch`] when they are in the journal, and [`Unready::Broken`] when the store knows nothing of it.
    pub fn bytes(&self, digest: Digest) -> Result<&[u8], Unready> {
        match self.entries.get(&digest) {
            Some(Held::Bytes(framed)) => Ok(framed.bytes()),
            Some(Held::Vault(blob)) => Err(Unready::Fetch(vec![SabiBlob { sabi_digest: digest, blob: *blob }])),
            None => Err(Unready::Broken(text!("no artifact {digest} is known to the build"))),
        }
    }

    /// The artifact `reference` names, read as its kind.
    ///
    /// # Errors
    ///
    /// As [`Self::bytes`], and [`Unready::Broken`] when the bytes are not a `K`.
    pub fn kind<K: Kind>(&self, reference: sabi_contracts::Ref<K>) -> Result<K, Unready> {
        let digest = from_sabi(reference.digest());
        let bytes = self.bytes(digest)?;

        unframe::<K>(bytes).map_err(|error| Unready::Broken(text!("{digest} is no {}: {error:?}", K::NAME)))
    }

    /// The closure of the artifact `root`: itself, and every artifact it reaches through its references, as Sabi lays
    /// a run's store out.
    ///
    /// # Errors
    ///
    /// [`Unready::Fetch`] naming every member reached so far whose bytes are in the journal, so all are read at once;
    /// [`Unready::Broken`] when a member breaks Sabi's contract or is unknown.
    pub fn closure(&self, root: Digest) -> Result<BTreeSet<Digest>, Unready> {
        let mut reached = BTreeSet::new();
        let mut fetch = Vec::new();
        let mut stack = vec![root];
        while let Some(digest) = stack.pop() {
            if !reached.insert(digest) {
                continue;
            }
            match self.entries.get(&digest) {
                Some(Held::Bytes(framed)) => match &framed.cited {
                    Cited::Walked(cited) => stack.extend(cited.iter().copied()),
                    Cited::Unwalkable(detail) => {
                        return Err(Unready::Broken(text!("{digest} cannot be walked: {detail}")));
                    }
                },
                Some(Held::Vault(blob)) => fetch.push(SabiBlob { sabi_digest: digest, blob: *blob }),
                None => return Err(Unready::Broken(text!("the build knows nothing of {digest}, which is cited"))),
            }
        }
        if !fetch.is_empty() {
            return Err(Unready::Fetch(fetch));
        }

        Ok(reached)
    }

    /// The journal's blob of the artifact `digest`, when it is kept there and not yet read.
    #[must_use]
    pub fn kept(&self, digest: Digest) -> Option<Ref<Blob>> {
        match self.entries.get(&digest) {
            Some(Held::Vault(blob)) => Some(*blob),
            Some(Held::Bytes(_)) | None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::kept;
    use sabi_contracts::{Blob as SabiBytes, SourceTree, reference};

    #[test]
    fn a_closure_is_the_root_and_all_it_reaches_and_names_every_member_still_in_the_journal() {
        // Catches a run laid out without an artifact its input reaches through another, the input itself left out of
        // its store, and members in the journal read one round trip at a time.
        let mut store = SabiStore::default();
        let near = frame(&SabiBytes(b"near".to_vec())).unwrap_or_default();
        let far = frame(&SabiBytes(b"far".to_vec())).unwrap_or_default();
        let mut tree = SourceTree::default();
        tree.files.insert("src/lib.rs".into(), reference::<SabiBytes>(&near));
        tree.files.insert("src/far.rs".into(), reference::<SabiBytes>(&far));
        let root = store.put_kind(&tree).unwrap_or_else(|_| panic!("the tree frames"));
        let near_digest = store.put(near);
        let far_digest = Digest::of(&far);
        let far_kept = kept(&far);
        store.know(far_kept);

        assert_eq!(store.closure(from_sabi(root.digest())), Err(Unready::Fetch(vec![far_kept])));
        assert!(store.fill(far_digest, b"forged".to_vec()).is_err());
        store.fill(far_digest, far.as_slice()).unwrap_or_else(|error| panic!("the blob fills: {error}"));

        let closure = store.closure(from_sabi(root.digest())).unwrap_or_else(|_| panic!("the closure is whole"));
        assert_eq!(closure, BTreeSet::from([from_sabi(root.digest()), near_digest, far_digest]));
    }

    #[test]
    fn a_cited_artifact_the_build_does_not_know_breaks_the_closure() {
        // Catches a run laid out with a reference that dangles, which Sabi's program would fail on far from its cause.
        let mut store = SabiStore::default();
        let mut tree = SourceTree::default();
        tree.files.insert("src/lib.rs".into(), reference::<SabiBytes>(b"nowhere"));
        let root = store.put_kind(&tree).unwrap_or_else(|_| panic!("the tree frames"));

        assert!(matches!(store.closure(from_sabi(root.digest())), Err(Unready::Broken(_))));
    }

    #[test]
    fn an_artifact_that_cannot_be_walked_breaks_every_closure_through_it() {
        // Catches citations read once as an artifact enters the store taking one that cannot be walked for a leaf,
        // which would lay a run out cut short, on the first closure through it or any after.
        let mut store = SabiStore::default();
        let unframed = b"no artifact of Sabi's".as_slice();
        let filled = Digest::of(unframed);
        store.know(kept(unframed));
        store.fill(filled, unframed).unwrap_or_else(|error| panic!("the bytes are the artifact's: {error}"));
        let mut tree = SourceTree::default();
        tree.files.insert("src/lib.rs".into(), reference::<SabiBytes>(unframed));
        let root = from_sabi(store.put_kind(&tree).unwrap_or_else(|_| panic!("the tree frames")).digest());
        let put = store.put(b"neither is this".as_slice());

        for _ in 0..2 {
            assert!(matches!(store.closure(root), Err(Unready::Broken(_))));
            assert!(matches!(store.closure(put), Err(Unready::Broken(_))));
        }
    }
}

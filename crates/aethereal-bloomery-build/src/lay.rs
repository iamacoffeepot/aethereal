//! A base layer laid out from the sysroot's `LibrarySet`, as the journal keeps one: each library packed as a set of its
//! own, as a [`BaseLayer`] names a prebuilt crate, and every framed artifact those sets reach. Pure: what it reads it
//! reads through a lookup it is handed, a seed's files or a test's toolchain alike.

use crate::sabi::{from_sabi, library_set};
use crate::{BaseLayer, PrebuiltLibrary, SabiBlob};
use aethereal_bloomery_journal::{Batch, Blob, Ref};
use aethereal_data::{Digest, Str, text};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use sabi_contracts::{LibrarySet, citations, frame, unframe};

/// A base layer, and the framed bytes of each artifact it names, to be kept in the journal as blobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaidBase {
    /// The base layer.
    pub base: BaseLayer,
    /// The framed bytes of every artifact of [`BaseLayer::artifacts`], in its order.
    pub artifacts: Vec<Vec<u8>>,
}

/// The base layer of every library of the sysroot's `LibrarySet` `set`, for `triple`: each library packed as a set of
/// its own, as a base layer names a prebuilt crate, and every artifact those sets reach, each read through `lookup`.
///
/// The layer is the same for the same set, whatever order `lookup` is asked in: its artifacts are ordered by their
/// digests, so laying it twice names one artifact.
///
/// # Errors
///
/// Why it cannot be laid: an artifact `lookup` does not find, the set that does not read as one, or a library or
/// artifact whose framing does not read.
pub fn lay_base(
    set: Digest,
    triple: Str,
    mut lookup: impl FnMut(Digest) -> Result<Vec<u8>, Str>,
) -> Result<LaidBase, Str> {
    let set_bytes = lookup(set)?;
    let LibrarySet { libraries } =
        unframe::<LibrarySet>(&set_bytes).map_err(|error| text!("the sysroot's set {set} does not read: {error}"))?;
    let mut sysroot_libraries = Vec::with_capacity(libraries.len());
    let mut framed: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    for library in libraries {
        let crate_name = Str::copy_str(&library.crate_name);
        let own = frame(&library_set(alloc::vec![library]))
            .map_err(|error| text!("the set of the prebuilt `{crate_name}` does not frame: {error:?}"))?;
        let digest = Digest::of(&own);
        sysroot_libraries.push(PrebuiltLibrary { crate_name, set: digest });
        framed.insert(digest, own);
    }

    // An explicit work stack, as the closure is as deep as the libraries' citations make it.
    let mut stack: Vec<Digest> = framed.keys().copied().collect();
    let mut seen: BTreeSet<Digest> = stack.iter().copied().collect();
    while let Some(digest) = stack.pop() {
        let Some(bytes) = framed.get(&digest) else {
            continue;
        };
        let cited = citations(bytes).map_err(|error| text!("the artifact {digest} does not read: {error}"))?;
        for cited in cited.into_iter().map(|cited| from_sabi(cited.digest)) {
            if seen.insert(cited) {
                framed.insert(cited, lookup(cited)?);
                stack.push(cited);
            }
        }
    }

    let mut artifacts = Vec::with_capacity(framed.len());
    let mut kept = Vec::with_capacity(framed.len());
    for (sabi_digest, bytes) in framed {
        kept.push(SabiBlob { sabi_digest, blob: blob_ref(&bytes)? });
        artifacts.push(bytes);
    }
    let base = BaseLayer { triple, sysroot_libraries, libraries: Vec::new(), artifacts: kept };

    Ok(LaidBase { base, artifacts })
}

/// The reference the journal names the blob of `bytes` by.
fn blob_ref(bytes: &[u8]) -> Result<Ref<Blob>, Str> {
    Batch::new().stage(&Blob(bytes.to_vec())).map_err(|error| text!("a blob does not stage: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::library;
    use alloc::vec;

    /// The sysroot of `core` and `alloc`: its set's digest, and every artifact of its closure, the set among them.
    fn sysroot() -> (Digest, BTreeMap<Digest, Vec<u8>>) {
        let (core, alloc) = (library("core", b"core"), library("alloc", b"alloc"));
        let metadata = [&core, &alloc].map(|library| {
            frame(&sabi_contracts::CrateMetadata(library.crate_name.as_bytes().to_vec())).unwrap_or_default()
        });
        let set = frame(&LibrarySet { libraries: vec![alloc, core] }).unwrap_or_default();
        let artifacts = [set.clone(), metadata[0].clone(), metadata[1].clone()]
            .into_iter()
            .map(|bytes| (Digest::of(&bytes), bytes))
            .collect();

        (Digest::of(&set), artifacts)
    }

    #[test]
    fn a_base_layer_packs_each_library_alone_and_holds_every_artifact_it_reaches() {
        // Catches a base layer naming the sysroot's whole set for one crate, which would bring every crate to a graph
        // that named one, an artifact a library cites left out, which a build could not lay out, and an artifact that
        // is missing taken as laid.
        let (set, artifacts) = sysroot();
        let lookup = |digest| artifacts.get(&digest).cloned().ok_or_else(|| text!("no {digest}"));

        let LaidBase { base, artifacts: framed } =
            lay_base(set, text!("wasm32-unknown-unknown"), lookup).unwrap_or_else(|error| panic!("it lays: {error}"));
        let names: Vec<&str> = base.sysroot_libraries.iter().map(|library| library.crate_name.as_str()).collect();
        assert_eq!(names, ["alloc", "core"]);
        let kept: Vec<Digest> = base.artifacts.iter().map(|artifact| artifact.sabi_digest).collect();
        let digests: Vec<Digest> = framed.iter().map(|bytes| Digest::of(bytes)).collect();
        assert_eq!(kept, digests, "each artifact is kept as the bytes the layer names it by");
        for library in &base.sysroot_libraries {
            let own = framed.iter().find(|bytes| Digest::of(bytes) == library.set);
            let own = own.unwrap_or_else(|| panic!("{} has its set", library.crate_name));
            let held = unframe::<LibrarySet>(own).unwrap_or_else(|error| panic!("a set: {error}"));
            assert_eq!(held.libraries.len(), 1);
            let metadata = from_sabi(held.libraries[0].metadata.digest());
            assert!(kept.contains(&metadata), "{}'s metadata is laid", library.crate_name);
        }
        assert!(!kept.contains(&set), "the sysroot's whole set is no prebuilt crate's");

        let missing = |digest| {
            if digest == set {
                Ok(artifacts[&set].clone())
            } else {
                Err(text!("no {digest}"))
            }
        };
        assert!(lay_base(set, text!("wasm32-unknown-unknown"), missing).is_err());
    }
}

//! A base layer laid out from Sabi's `LibrarySet`s, as the journal keeps one: the sysroot's set, and a set of prebuilt
//! third-party crates and procedural macros when one is given. Each library is packed as a set of its own, as a
//! [`BaseLayer`] names a prebuilt crate, beside every framed artifact those sets reach, each kept once however many
//! libraries cite it. Pure: what it reads it reads through a lookup it is handed, a seed's files or a test's toolchain
//! alike.

use crate::sabi::{from_sabi, library_set};
use crate::{BaseLayer, PrebuiltLibrary, SabiBlob, TEST_HARNESS_CRATE_NAME, TestHarness};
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

/// The base layer for `triple` of every library of the sysroot's `LibrarySet` `sysroot`, and of the set of prebuilt
/// libraries `libraries` when one is given: each library packed as a set of its own, as a base layer names a prebuilt
/// crate, and every artifact those sets reach, each read through `lookup`.
///
/// Two libraries of one crate name, two versions of one crate, are two prebuilt crates, told apart by their metadata as
/// rustc tells them apart. The layer is the same for the same sets, whatever order `lookup` is asked in: its artifacts
/// are ordered by their digests, so an artifact both sets reach is laid once.
///
/// # Errors
///
/// Why it cannot be laid: an artifact `lookup` does not find, a set that does not read as one, or a library or
/// artifact whose framing does not read.
pub fn lay_base(
    sysroot: Digest,
    libraries: Option<Digest>,
    triple: Str,
    mut lookup: impl FnMut(Digest) -> Result<Vec<u8>, Str>,
) -> Result<LaidBase, Str> {
    let mut framed: BTreeMap<Digest, Vec<u8>> = BTreeMap::new();
    let sysroot_libraries = pack_each(sysroot, "the sysroot's", &mut lookup, &mut framed)?;
    let mut libraries = match libraries {
        Some(set) => pack_each(set, "the prebuilt libraries'", &mut lookup, &mut framed)?,
        None => Vec::new(),
    };
    let mut test_harness = TestHarness::Absent;
    let mut regular_libraries = Vec::with_capacity(libraries.len());
    for library in libraries.drain(..) {
        if library.crate_name == TEST_HARNESS_CRATE_NAME {
            if test_harness != TestHarness::Absent {
                return Err(text!("the prebuilt libraries hold multiple `{TEST_HARNESS_CRATE_NAME}` crates"));
            }
            test_harness = TestHarness::Present(library);
        } else {
            regular_libraries.push(library);
        }
    }
    let libraries = regular_libraries;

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
    let base = BaseLayer { triple, sysroot_libraries, libraries, test_harness, artifacts: kept };

    Ok(LaidBase { base, artifacts })
}

/// Each library of the set `set`, read through `lookup`, packed as a set of its own into `framed`, named as a prebuilt
/// crate in the set's order; `whose` names the set in an error.
fn pack_each(
    set: Digest,
    whose: &str,
    lookup: &mut impl FnMut(Digest) -> Result<Vec<u8>, Str>,
    framed: &mut BTreeMap<Digest, Vec<u8>>,
) -> Result<Vec<PrebuiltLibrary>, Str> {
    let set_bytes = lookup(set)?;
    let LibrarySet { libraries } =
        unframe::<LibrarySet>(&set_bytes).map_err(|error| text!("{whose} set {set} does not read: {error}"))?;
    let mut packed = Vec::with_capacity(libraries.len());
    for mut library in libraries {
        let crate_name = Str::copy_str(&library.crate_name);
        // A prebuilt crate is named by the build that uses it, so the name a packer's set gave it is not kept.
        library.extern_name = None;
        let own = frame(&library_set(alloc::vec![library]))
            .map_err(|error| text!("the set of the prebuilt `{crate_name}` does not frame: {error:?}"))?;
        let digest = Digest::of(&own);
        packed.push(PrebuiltLibrary { crate_name, set: digest });
        framed.insert(digest, own);
    }

    Ok(packed)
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
    use sabi_contracts::{CrateMetadata, LibraryCode, Module, Object, reference};

    /// The framed `value`.
    fn framed<K: sabi_contracts::Kind>(value: &K) -> Vec<u8> {
        frame(value).unwrap_or_else(|error| panic!("a {} frames: {error:?}", K::NAME))
    }

    /// Keeps the framed `bytes` in `artifacts` by their digest, and answers the digest.
    fn keep(artifacts: &mut BTreeMap<Digest, Vec<u8>>, bytes: Vec<u8>) -> Digest {
        let digest = Digest::of(&bytes);
        artifacts.insert(digest, bytes);
        digest
    }

    /// The metadata of each library of `libraries`, framed into `artifacts`, as `library` cites it.
    fn keep_metadata(artifacts: &mut BTreeMap<Digest, Vec<u8>>, libraries: &[(&str, &[u8])]) {
        for (_, metadata) in libraries {
            keep(artifacts, framed(&CrateMetadata(metadata.to_vec())));
        }
    }

    /// The sysroot of `core` and `alloc`: its set's digest, and every artifact of its closure, the set among them.
    fn sysroot() -> (Digest, BTreeMap<Digest, Vec<u8>>) {
        let mut artifacts = BTreeMap::new();
        keep_metadata(&mut artifacts, &[("core", b"core"), ("alloc", b"alloc")]);
        let set = framed(&LibrarySet { libraries: vec![library("alloc", b"alloc"), library("core", b"core")] });

        (keep(&mut artifacts, set), artifacts)
    }

    /// A set of prebuilt libraries laid over [`sysroot`]'s artifacts: two versions of `miniz_oxide`, which cite one
    /// object `alloc` also cites, as a shared artifact, and the procedural macro `derive_it` with its program.
    fn prebuilt(artifacts: &mut BTreeMap<Digest, Vec<u8>>) -> Digest {
        keep_metadata(
            artifacts,
            &[("miniz_oxide", b"miniz 0.8.9"), ("miniz_oxide", b"miniz 0.9.1"), ("derive_it", b"d")],
        );
        let shared = framed(&Object(b"shared object".to_vec()));
        let program = framed(&Module(b"\0asm\x01\0\0\0".to_vec()));
        let objects = LibraryCode::Objects { objects: vec![reference::<Object>(&shared)] };
        let mut old = library("miniz_oxide", b"miniz 0.8.9");
        old.code = objects.clone();
        old.extern_name = Some("miniz_oxide".into());
        let mut new = library("miniz_oxide", b"miniz 0.9.1");
        new.code = objects;
        let mut derive = library("derive_it", b"d");
        derive.code = LibraryCode::ProcMacro { program: reference::<Module>(&program) };
        keep(artifacts, shared);
        keep(artifacts, program);

        keep(artifacts, framed(&library_set(vec![old, new, derive])))
    }

    /// The library alone in the set `set` of `framed`, which `kept` lays.
    fn own(framed: &[Vec<u8>], set: Digest) -> sabi_contracts::Library {
        let own = framed.iter().find(|bytes| Digest::of(bytes) == set);
        let own = own.unwrap_or_else(|| panic!("the set {set} is laid"));
        let held = unframe::<LibrarySet>(own).unwrap_or_else(|error| panic!("a set: {error}"));
        let [library] = <[sabi_contracts::Library; 1]>::try_from(held.libraries)
            .unwrap_or_else(|libraries| panic!("{} libraries, not one", libraries.len()));
        library
    }

    #[test]
    fn a_base_layer_packs_each_library_alone_and_holds_every_artifact_it_reaches() {
        // Catches a base layer naming the sysroot's whole set for one crate, which would bring every crate to a graph
        // that named one, an artifact a library cites left out, which a build could not lay out, and an artifact that
        // is missing taken as laid.
        let (set, artifacts) = sysroot();
        let lookup = |digest| artifacts.get(&digest).cloned().ok_or_else(|| text!("no {digest}"));

        let LaidBase { base, artifacts: framed } = lay_base(set, None, text!("wasm32-unknown-unknown"), lookup)
            .unwrap_or_else(|error| panic!("it lays: {error}"));
        assert_eq!(base.sysroot_crate_names(), [text!("alloc"), text!("core")]);
        assert!(base.libraries.is_empty());
        let kept: Vec<Digest> = base.artifacts.iter().map(|artifact| artifact.sabi_digest).collect();
        let digests: Vec<Digest> = framed.iter().map(|bytes| Digest::of(bytes)).collect();
        assert_eq!(kept, digests, "each artifact is kept as the bytes the layer names it by");
        for library in &base.sysroot_libraries {
            let metadata = from_sabi(own(&framed, library.set).metadata.digest());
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
        assert!(lay_base(set, None, text!("wasm32-unknown-unknown"), missing).is_err());
    }

    #[test]
    fn prebuilt_libraries_keep_two_versions_of_one_crate_and_a_procedural_macro_apart_and_share_what_they_cite() {
        // Catches two versions of one crate folded into one prebuilt crate by name, which would leave a crate that
        // reaches the other unbuildable, a procedural macro's program left out, an artifact both sets cite laid twice,
        // and an extern name a packer's set gave a library kept, which would name it for every crate of a build.
        let (_, mut artifacts) = sysroot();
        let mut cited_alloc = library("alloc", b"alloc");
        cited_alloc.code =
            LibraryCode::Objects { objects: vec![reference::<Object>(&framed(&Object(b"shared object".to_vec())))] };
        let sysroot_set =
            keep(&mut artifacts, framed(&LibrarySet { libraries: vec![cited_alloc, library("core", b"core")] }));
        let libraries_set = prebuilt(&mut artifacts);
        let lookup = |digest| artifacts.get(&digest).cloned().ok_or_else(|| text!("no {digest}"));

        let LaidBase { base, artifacts: framed_artifacts } =
            lay_base(sysroot_set, Some(libraries_set), text!("wasm32-unknown-unknown"), lookup)
                .unwrap_or_else(|error| panic!("it lays: {error}"));
        assert_eq!(base.sysroot_crate_names(), [text!("alloc"), text!("core")]);
        assert_eq!(base.prebuilt_crate_names(), [text!("derive_it"), text!("miniz_oxide"), text!("miniz_oxide")]);
        let [derive, first, second] = [0, 1, 2].map(|at| own(&framed_artifacts, base.libraries[at].set));
        assert_ne!(base.libraries[1].set, base.libraries[2].set, "two versions are two prebuilt crates");
        assert_ne!(first.metadata, second.metadata);
        let has_extern = first.extern_name.is_some() || second.extern_name.is_some();
        assert!(!has_extern, "a packer's extern name is not kept");
        let LibraryCode::ProcMacro { program } = derive.code else {
            panic!("the procedural macro is packed as one: {:?}", derive.code);
        };

        let kept: Vec<Digest> = base.artifacts.iter().map(|artifact| artifact.sabi_digest).collect();
        assert!(kept.contains(&from_sabi(program.digest())), "the macro's program is laid");
        let shared = Digest::of(&framed(&Object(b"shared object".to_vec())));
        assert_eq!(kept.iter().filter(|digest| **digest == shared).count(), 1, "a shared artifact is laid once");
        assert!(!kept.contains(&libraries_set), "the prebuilt libraries' whole set is no crate's");

        let again = lay_base(sysroot_set, Some(libraries_set), text!("wasm32-unknown-unknown"), |digest| {
            artifacts.get(&digest).cloned().ok_or_else(|| text!("no {digest}"))
        });
        assert_eq!(again.map(|laid| laid.base), Ok(base), "laying the same sets again names the same layer");
    }

    #[test]
    fn laying_a_libraries_set_with_test_harness_separates_it_from_prebuilt_libraries() {
        // Catches the drop-in `test` harness leaking into `BaseLayer::libraries` for non-test builds, or its cited
        // artifacts getting dropped from `BaseLayer::artifacts`.
        let (sysroot_set, mut artifacts) = sysroot();
        keep_metadata(&mut artifacts, &[("flate2", b"flate"), (TEST_HARNESS_CRATE_NAME, b"bloomery-test-harness")]);
        let harness_obj = framed(&Object(b"harness object".to_vec()));
        let mut harness = library(TEST_HARNESS_CRATE_NAME, b"bloomery-test-harness");
        harness.code = LibraryCode::Objects { objects: vec![reference::<Object>(&harness_obj)] };
        let harness_obj_digest = keep(&mut artifacts, harness_obj);
        let libs_set = keep(&mut artifacts, framed(&library_set(vec![library("flate2", b"flate"), harness])));

        let LaidBase { base, .. } = lay_base(sysroot_set, Some(libs_set), text!("wasm32-unknown-unknown"), |digest| {
            artifacts.get(&digest).cloned().ok_or_else(|| text!("no {digest}"))
        })
        .unwrap_or_else(|error| panic!("lays: {error}"));

        assert_eq!(base.prebuilt_crate_names(), [text!("flate2")], "`test` does not leak into prebuilt crates");
        let TestHarness::Present(packed_harness) = &base.test_harness else {
            panic!("expected TestHarness::Present");
        };
        assert_eq!(packed_harness.crate_name, TEST_HARNESS_CRATE_NAME);
        let kept: Vec<Digest> = base.artifacts.iter().map(|artifact| artifact.sabi_digest).collect();
        assert!(kept.contains(&packed_harness.set), "harness one-library set is laid");
        assert!(kept.contains(&harness_obj_digest), "harness object artifact is laid");
    }
}

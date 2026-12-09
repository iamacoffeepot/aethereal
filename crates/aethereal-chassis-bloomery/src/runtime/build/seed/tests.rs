//! What a seed reads from Sabi's layouts, and what it lays down.

use super::*;
use aethereal_bloomery_build::sabi::from_sabi;
use aethereal_data::Digest;
use sabi_contracts::{CrateMetadata, Library, LibraryCode, LibrarySet, frame, reference, unframe};
use std::collections::BTreeMap;

/// A library `name` whose metadata is `metadata`, with no objects, and the framed metadata it cites.
pub fn library(name: &str, metadata: &[u8]) -> (Library, Vec<u8>) {
    let framed = frame(&CrateMetadata(metadata.to_vec())).unwrap_or_else(|error| panic!("metadata frames: {error:?}"));
    let library = Library {
        crate_name: name.into(),
        extern_name: None,
        metadata: reference::<CrateMetadata>(&framed),
        code: LibraryCode::Objects { objects: Vec::new() },
        source: None,
    };

    (library, framed)
}

/// The sysroot of `core` and `alloc`: its set's digest, and every artifact of its closure, the set among them, by
/// digest.
pub fn sysroot() -> (Digest, BTreeMap<Digest, Vec<u8>>) {
    let (core, core_metadata) = library("core", b"core");
    let (alloc, alloc_metadata) = library("alloc", b"alloc");
    let set = frame(&LibrarySet { libraries: vec![alloc, core] }).unwrap_or_else(|error| panic!("frames: {error:?}"));
    let artifacts: BTreeMap<Digest, Vec<u8>> =
        [set.clone(), core_metadata, alloc_metadata].into_iter().map(|bytes| (Digest::of(&bytes), bytes)).collect();

    (Digest::of(&set), artifacts)
}

/// The bundle of the set `set` and `artifacts`, packed as Sabi packs one (a test oracle of its layout).
pub fn bundle(set: Digest, artifacts: &BTreeMap<Digest, Vec<u8>>) -> Vec<u8> {
    let mut bundle = b"WRB1".to_vec();
    bundle.extend_from_slice(&set.bytes());
    bundle.extend_from_slice(&u32::try_from(artifacts.len()).unwrap_or(u32::MAX).to_le_bytes());
    for (digest, framed) in artifacts {
        bundle.extend_from_slice(&digest.bytes());
        bundle.extend_from_slice(&u32::try_from(framed.len()).unwrap_or(u32::MAX).to_le_bytes());
        bundle.extend_from_slice(framed);
    }

    bundle
}

#[test]
fn a_programs_file_reads_each_digest_and_refuses_one_that_names_no_link() {
    // Catches a key read as another's, a comment or blank line read as a program, and a file missing a program taken
    // as a toolchain that would fail only when a build runs it.
    let [analyse, emit, link, libraries] = [b"a", b"e", b"l", b"s"].map(|bytes| Digest::of(bytes));
    let text = format!("# Sabi's programs\nanalyse={analyse}\n\nemit = {emit}\nlink={link}\nlibraries={libraries}\n");

    let file = ProgramsFile::parse(&text).unwrap_or_else(|error| panic!("the file reads: {error}"));
    assert_eq!(file, ProgramsFile { analyse, emit, link, libraries: Some(libraries) });

    let no_link = format!("analyse={analyse}\nemit={emit}\n");
    assert!(ProgramsFile::parse(&no_link).is_err());
    assert!(ProgramsFile::parse(&format!("{text}compile={link}\n")).is_err());
}

#[test]
fn a_bundle_reads_as_sabi_packs_it_and_refuses_one_cut_short_or_holding_other_bytes() {
    // Catches a length or count read at the wrong width or end, an artifact kept under a digest its bytes do not have,
    // which every build would lay out at the wrong path, and a gzipped bundle read as raw.
    let (set, artifacts) = sysroot();
    let packed = bundle(set, &artifacts);

    let read = SysrootBundle::read(&packed).unwrap_or_else(|error| panic!("the bundle reads: {error}"));
    assert_eq!(read, SysrootBundle { set, artifacts });

    assert!(SysrootBundle::read(&packed[..packed.len() - 1]).is_err(), "cut short");
    let mut corrupt = packed.clone();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 0xFF;
    assert!(SysrootBundle::read(&corrupt).is_err(), "an artifact's bytes are not its digest's");
    assert!(SysrootBundle::read(&[&[0x1F, 0x8B][..], &packed].concat()).is_err(), "gzipped");
}

#[test]
fn a_base_layer_packs_each_library_alone_and_holds_every_artifact_it_reaches() {
    // Catches a base layer naming the sysroot's whole set for one crate, which would bring every crate to a graph that
    // named one, an artifact a library cites left out, which a build could not lay out, and an artifact that is missing
    // taken as laid.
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

#[test]
fn seeding_the_same_files_again_names_the_same_toolchain_and_base_layer() {
    // Catches a seed whose references differ from one reading of the same files to the next, which a launch would take
    // for a new seed and move its heads again, a blob left unkept, and a seed of nothing appended as one.
    let programs = || Programs { analyse: b"analyse".to_vec(), emit: b"emit".to_vec(), link: b"link".to_vec() };
    let (set, artifacts) = sysroot();
    let lay = || {
        let lookup = |digest| artifacts.get(&digest).cloned().ok_or_else(|| text!("no {digest}"));
        lay_base(set, text!("wasm32-unknown-unknown"), lookup).unwrap_or_else(|error| panic!("it lays: {error}"))
    };

    let first = seeded(Some(programs()), Some(lay())).unwrap_or_else(|error| panic!("it seeds: {error}"));
    let again = seeded(Some(programs()), Some(lay())).unwrap_or_else(|error| panic!("it seeds: {error}"));
    assert_eq!((first.toolchain, first.base), (again.toolchain, again.base));
    assert!(first.toolchain.is_some() && first.base.is_some());
    assert_eq!(first.blobs.len(), 3 + lay().artifacts.len(), "the programs and every artifact are kept");

    assert!(seeded(None, None).is_err());
}

#[test]
fn settings_seed_from_the_toolchain_directory_unless_a_source_of_their_own_is_named() {
    // Catches a programs directory or sysroot bundle ignored beside a toolchain directory, and settings that name
    // nothing taken as a seed.
    assert_eq!(SabiSeedSettings::default().source(), None);
    let toolchain = SabiSeedSettings { toolchain_dir: String::from("sabi"), ..SabiSeedSettings::default() };
    let source = toolchain.source().unwrap_or_else(|| panic!("a toolchain directory seeds"));
    assert_eq!(source.toolchain, Some(ToolchainSource::Sabi(text!("sabi"))));
    assert_eq!(source.base, Some(BaseSource::Sabi(text!("sabi"))));

    let apart = SabiSeedSettings {
        programs_dir: String::from("programs"),
        sysroot_bundle: String::from("sysroot.bundle"),
        ..toolchain
    };
    let source = apart.source().unwrap_or_else(|| panic!("the sources seed"));
    assert_eq!(source.toolchain, Some(ToolchainSource::Programs(text!("programs"))));
    assert_eq!(source.base, Some(BaseSource::Bundle(text!("sysroot.bundle"))));
}

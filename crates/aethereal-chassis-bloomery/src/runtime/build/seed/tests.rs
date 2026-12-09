//! What a seed reads from Sabi's layouts, and what it lays down.

use super::*;
use aethereal_bloomery_build::lay_base;
use aethereal_data::Digest;
use flate2::Compression;
use flate2::write::GzEncoder;
use sabi_contracts::{CrateMetadata, Library, LibraryCode, LibrarySet, Module, frame, reference};
use std::collections::BTreeMap;
use std::io::Write as _;
use std::{env, fs, process};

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

/// A set of prebuilt libraries, as `cargo xtask pack-sabi-base` packs one: two versions of `miniz_oxide`, and the
/// procedural macro `derive_it` with its program. Its set's digest, and every artifact of its closure by digest.
pub fn prebuilt() -> (Digest, BTreeMap<Digest, Vec<u8>>) {
    let (old, old_metadata) = library("miniz_oxide", b"miniz 0.8.9");
    let (new, new_metadata) = library("miniz_oxide", b"miniz 0.9.1");
    let (mut derive, derive_metadata) = library("derive_it", b"derive_it");
    let program = frame(&Module(b"\0asm\x01\0\0\0".to_vec())).unwrap_or_else(|error| panic!("frames: {error:?}"));
    derive.code = LibraryCode::ProcMacro { program: reference::<Module>(&program) };
    let mut libraries = vec![old, new, derive];
    libraries.sort_by(|first, second| {
        let first_key = (first.crate_name.clone(), first.metadata.digest());
        first_key.cmp(&(second.crate_name.clone(), second.metadata.digest()))
    });
    let set = frame(&LibrarySet { libraries }).unwrap_or_else(|error| panic!("frames: {error:?}"));
    let artifacts: BTreeMap<Digest, Vec<u8>> = [set.clone(), old_metadata, new_metadata, derive_metadata, program]
        .into_iter()
        .map(|bytes| (Digest::of(&bytes), bytes))
        .collect();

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

/// `bytes`, gzipped as Sabi gzips its release artifacts.
pub fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(bytes).unwrap_or_else(|error| panic!("gzips: {error}"));
    encoder.finish().unwrap_or_else(|error| panic!("gzips: {error}"))
}

#[test]
fn gunzip_unpacks_within_its_bound_and_refuses_past_it_or_a_stream_cut_short() {
    // Catches a bound checked only once the whole stream is unpacked, or off by one, which would let a small file
    // that unpacks without end fill memory, a second gzip member dropped, and a stream cut short taken as whole.
    let bytes = vec![7_u8; 4096];
    let packed = gzip(&bytes);

    assert_eq!(gunzip(&packed, 4096), Ok(bytes.clone()));
    assert!(gunzip(&packed, 4095).is_err(), "one byte past the bound");
    let twice = [packed.clone(), gzip(b"tail")].concat();
    assert_eq!(gunzip(&twice, 1 << 20), Ok([bytes, b"tail".to_vec()].concat()), "every member");
    assert!(gunzip(&packed[..packed.len() - 4], 1 << 20).is_err(), "its length is cut off");
}

#[test]
fn a_programs_file_reads_each_digest_and_refuses_one_that_names_no_link() {
    // Catches a key read as another's, a comment or blank line read as a program, and a file missing a program taken
    // as a toolchain that would fail only when a build runs it.
    let [analyse, emit, link, libraries] = [b"a", b"e", b"l", b"s"].map(|bytes| Digest::of(bytes));
    let text = format!("# Sabi's programs\nanalyse={analyse}\n\nemit = {emit}\nlink={link}\nlibraries={libraries}\n");

    let file = ProgramsFile::parse(&text).unwrap_or_else(|error| panic!("the file reads: {error}"));
    assert_eq!(file, ProgramsFile { analyse, emit, link, libraries: Some(libraries), extra_libraries: None });
    let extra = Digest::of(b"x");
    let file = ProgramsFile::parse(&format!("{text}extra_libraries={extra}\n"));
    assert_eq!(file.map(|file| (file.libraries, file.extra_libraries)), Ok((Some(libraries), Some(extra))));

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

    let read = Bundle::read(&packed).unwrap_or_else(|error| panic!("the bundle reads: {error}"));
    assert_eq!(read, Bundle { set, artifacts });

    assert!(Bundle::read(&packed[..packed.len() - 1]).is_err(), "cut short");
    let mut corrupt = packed.clone();
    let last = corrupt.len() - 1;
    corrupt[last] ^= 0xFF;
    assert!(Bundle::read(&corrupt).is_err(), "an artifact's bytes are not its digest's");
    assert!(Bundle::read(&[&[0x1F, 0x8B][..], &packed].concat()).is_err(), "gzipped");
}

#[test]
fn seeding_the_same_files_again_names_the_same_toolchain_and_base_layer() {
    // Catches a seed whose references differ from one reading of the same files to the next, which a launch would take
    // for a new seed and move its heads again, a blob left unkept, and a seed of nothing appended as one.
    let programs = || Programs { analyse: b"analyse".to_vec(), emit: b"emit".to_vec(), link: b"link".to_vec() };
    let (set, artifacts) = sysroot();
    let lay = || {
        let lookup = |digest| artifacts.get(&digest).cloned().ok_or_else(|| text!("no {digest}"));
        lay_base(set, None, text!("wasm32-unknown-unknown"), lookup).unwrap_or_else(|error| panic!("it lays: {error}"))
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
    // Catches a programs directory or bundle ignored beside a toolchain directory, settings that name nothing taken as
    // a seed, and a bundle of prebuilt libraries named with no sysroot to lay it over dropped silently.
    assert_eq!(SabiSeedSettings::default().source(), Ok(None));
    let toolchain = SabiSeedSettings { toolchain_dir: String::from("sabi"), ..SabiSeedSettings::default() };
    let source = toolchain.source().ok().flatten().unwrap_or_else(|| panic!("a toolchain directory seeds"));
    assert_eq!(source.toolchain, Some(ToolchainSource::Sabi(text!("sabi"))));
    let sabi = Some(SetSource::Sabi(text!("sabi")));
    assert_eq!(source.base, Some(BaseSource { sysroot: SetSource::Sabi(text!("sabi")), libraries: sabi }));

    let apart = SabiSeedSettings {
        programs_dir: String::from("programs"),
        sysroot_bundle: String::from("sysroot.bundle"),
        libraries_bundle: String::from("libraries.bundle.gz"),
        ..toolchain
    };
    let source = apart.source().ok().flatten().unwrap_or_else(|| panic!("the sources seed"));
    assert_eq!(source.toolchain, Some(ToolchainSource::Programs(text!("programs"))));
    let libraries = Some(SetSource::Bundle(text!("libraries.bundle.gz")));
    assert_eq!(source.base, Some(BaseSource { sysroot: SetSource::Bundle(text!("sysroot.bundle")), libraries }));

    let alone = SabiSeedSettings { libraries_bundle: String::from("libraries.bundle"), ..SabiSeedSettings::default() };
    assert!(alone.source().is_err(), "prebuilt libraries need a sysroot");
}

#[test]
#[allow(clippy::disallowed_methods, reason = "the test writes a seed's bundles to the disk to load them")]
fn a_sysroot_and_a_libraries_bundle_lay_one_base_layer_the_same_on_every_load() {
    // Catches a libraries bundle not read, read as the sysroot, or read only raw, two versions of one crate folded into
    // one prebuilt crate, a procedural macro's program not kept, and a second load of the same files naming another
    // base layer, which a launch would take for a new seed.
    let dir = env::temp_dir().join(format!("aethereal-bloomery-seed-{}-libraries", process::id()));
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("the directory is made: {error}"));
    let (sysroot_set, sysroot_artifacts) = sysroot();
    let (libraries_set, libraries_artifacts) = prebuilt();
    let sysroot_path = dir.join("sysroot.bundle");
    let libraries_path = dir.join("libraries.bundle.gz");
    fs::write(&sysroot_path, bundle(sysroot_set, &sysroot_artifacts))
        .unwrap_or_else(|error| panic!("the sysroot bundle is written: {error}"));
    fs::write(&libraries_path, gzip(&bundle(libraries_set, &libraries_artifacts)))
        .unwrap_or_else(|error| panic!("the libraries bundle is written: {error}"));
    let settings = SabiSeedSettings {
        sysroot_bundle: sysroot_path.display().to_string(),
        libraries_bundle: libraries_path.display().to_string(),
        ..SabiSeedSettings::default()
    };
    let source = settings.source().ok().flatten().unwrap_or_else(|| panic!("the bundles seed"));

    let first = load(&source).unwrap_or_else(|error| panic!("it loads: {error}"));
    let again = load(&source).unwrap_or_else(|error| panic!("it loads: {error}"));
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(first.base, again.base, "the same files lay the same base layer");
    assert!(first.toolchain.is_none());
    let program = libraries_artifacts.keys().copied().filter(|digest| !sysroot_artifacts.contains_key(digest));
    let blobs: Vec<Digest> = first.blobs.iter().map(|blob| Digest::of(blob)).collect();
    // The set of each prebuilt crate is laid in place of the whole set the bundle names.
    assert!(program.filter(|digest| *digest != libraries_set).all(|digest| blobs.contains(&digest)));

    let lookup = |digest| {
        sysroot_artifacts
            .get(&digest)
            .or_else(|| libraries_artifacts.get(&digest))
            .cloned()
            .ok_or_else(|| text!("no {digest}"))
    };
    let laid = lay_base(sysroot_set, Some(libraries_set), text!("wasm32-unknown-unknown"), lookup)
        .unwrap_or_else(|error| panic!("it lays: {error}"));
    assert_eq!(laid.base.prebuilt_crate_names(), [text!("derive_it"), text!("miniz_oxide"), text!("miniz_oxide")]);
    assert_eq!(laid.base.sysroot_crate_names(), [text!("alloc"), text!("core")]);
    let seeded = seeded(None, Some(laid)).unwrap_or_else(|error| panic!("it seeds: {error}"));
    assert_eq!(seeded.base, first.base, "the bundles lay what the sets do");
}

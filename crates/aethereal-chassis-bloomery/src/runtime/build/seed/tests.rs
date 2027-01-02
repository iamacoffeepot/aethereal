//! What a seed reads from Sabi's layouts, and what it lays down.

#![allow(
    clippy::disallowed_methods,
    reason = "seed tests lay out synthetic workspaces, bundles, and sidecars on disk in scratch directories"
)]

use super::*;
use crate::host::NativeJournal;
use aethereal_actor::{Entry as LogEntry, Seated};
use aethereal_bloomery_build::lay_base;
use aethereal_bloomery_journal::JournalSettings;
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_data::Digest;
use aethereal_data::Kind as _;
use aethereal_substrate::InlineBlocking;
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use flate2::Compression;
use flate2::write::GzEncoder;
use sabi_contracts::{CrateMetadata, Library, LibraryCode, LibrarySet, Module, frame, reference};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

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
    let dir = Scratch::new("libraries");
    let (sysroot_set, sysroot_artifacts) = sysroot();
    let (libraries_set, libraries_artifacts) = prebuilt();
    let sysroot_path = dir.path("sysroot.bundle");
    let libraries_path = dir.path("libraries.bundle.gz");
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

/// A prebuilt libraries bundle on the disk for one test, in a directory named for it, removed when dropped.
struct PackedBase(Scratch);

#[allow(clippy::disallowed_methods, reason = "the tests lay a bundle, its sidecar, and workspace sources on the disk")]
impl PackedBase {
    fn new(test: &str) -> Self {
        let (set, artifacts) = prebuilt();
        let base = Self(Scratch::new(test));
        fs::write(base.bundle(), gzip(&bundle(set, &artifacts))).unwrap_or_else(|error| panic!("it writes: {error}"));

        base
    }

    fn bundle(&self) -> PathBuf {
        self.0.path("base.bundle.gz")
    }

    /// Lays `sidecar` beside the bundle, as `cargo xtask pack-sabi-base` does.
    fn with_sidecar(self, sidecar: &str) -> Self {
        fs::write(self.0.path("base.bundle.gz.sources.toml"), sidecar)
            .unwrap_or_else(|error| panic!("the sidecar is written: {error}"));

        self
    }

    /// The settings that seed the bundle over a sysroot.
    fn settings(&self) -> SabiSeedSettings {
        let (set, artifacts) = sysroot();
        let sysroot_path = self.0.path("sysroot.bundle");
        fs::write(&sysroot_path, bundle(set, &artifacts)).unwrap_or_else(|error| panic!("it writes: {error}"));

        SabiSeedSettings {
            sysroot_bundle: sysroot_path.display().to_string(),
            libraries_bundle: self.bundle().display().to_string(),
            ..SabiSeedSettings::default()
        }
    }
}

/// The `[abi]` table `cargo xtask pack-sabi-base` writes for `abi` (a test oracle of its text).
fn abi_table(abi: AbiStamp) -> String {
    format!("[abi]\nguest_abi_hash = \"0x{:016x}\"\n", abi.guest_abi_hash)
}

/// This host's ABI with the lowest bit of its hash changed, then the highest.
fn other_abis() -> [AbiStamp; 2] {
    let host = HOST_ABI.guest_abi_hash;

    [1, 1 << 63].map(|bit| AbiStamp { guest_abi_hash: host ^ bit })
}

#[test]
fn standalone_freshness_passes_a_bundle_of_this_abi_and_refuses_one_whose_hash_differs_in_any_bit() {
    // Catches a launch with no source directory checking nothing, a hash cut short at either end before it is compared,
    // and a report that gives the bundle's hash as the host's.
    let host = HOST_ABI;
    let mut base = PackedBase::new("standalone").with_sidecar(&abi_table(host));
    assert_eq!(check_base_freshness(&base.bundle(), None), Some(BaseFreshness::Fresh));

    for abi in other_abis() {
        base = base.with_sidecar(&abi_table(abi));
        let checked = check_base_freshness(&base.bundle(), None);
        assert_eq!(checked, Some(BaseFreshness::AbiMismatch { bundle: abi, host }));
    }

    let bundle = AbiStamp { guest_abi_hash: 0xAB };
    let host = AbiStamp { guest_abi_hash: 0xCD };
    let difference = AbiDifference { bundle: &bundle, host: &host }.to_string();
    assert_eq!(difference, "guest_abi_hash bundle=0x00000000000000ab host=0x00000000000000cd");
}

#[test]
fn standalone_freshness_reports_a_bundle_whose_sidecar_is_missing_or_records_no_whole_abi() {
    // Catches an older bundle passed in silence, or refused as another ABI, when it says nothing of its ABI, and a
    // sidecar that does not read, or whose hash is not `0x` and 16 hex digits, taken as one that records an ABI.
    let mut base = PackedBase::new("unrecorded");
    let missing = Some(BaseFreshness::MissingAbiMetadata);
    assert_eq!(check_base_freshness(&base.bundle(), None), missing, "no sidecar");

    let unread = [
        "[crates]\n\"crates/sample\" = \"00\"\n",
        "[abi",
        "[abi]\n",
        "[abi]\nguest_abi_hash = 171\n",
        "[abi]\nguest_abi_hash = \"00000000000000ab\"\n",
        "[abi]\nguest_abi_hash = \"0xab\"\n",
        "[abi]\nguest_abi_hash = \"0x+0000000000000ab\"\n",
    ];
    for sidecar in unread {
        base = base.with_sidecar(sidecar);
        assert_eq!(check_base_freshness(&base.bundle(), None), missing, "{sidecar}");
    }

    let absent = base.0.path("absent.bundle.gz");
    assert_eq!(check_base_freshness(&absent, None), None, "a bundle that is not there is the seed's to report");
}

#[test]
fn freshness_with_a_source_directory_checks_the_abi_before_the_crates() {
    // Catches the ABI skipped in dev mode or reported only once the crates are fresh, a matching ABI ending the check
    // before the crates are compared, and a source directory that is not there hiding a missing ABI.
    let crates = "\n[crates]\n\"crates/sample\" = \"00\"\n";
    let host = HOST_ABI;
    let stale = Some(BaseFreshness::Stale { crates: vec![String::from("crates/sample")], via_sidecar: true });
    let mut base = PackedBase::new("dev-mode").with_sidecar(&(abi_table(host) + crates));
    assert_eq!(check_base_freshness(&base.bundle(), Some(base.0.root())), stale);

    for abi in other_abis() {
        base = base.with_sidecar(&(abi_table(abi) + crates));
        let checked = check_base_freshness(&base.bundle(), Some(base.0.root()));
        assert_eq!(checked, Some(BaseFreshness::AbiMismatch { bundle: abi, host }));
    }

    base = base.with_sidecar(crates);
    assert_eq!(
        check_base_freshness(&base.bundle(), Some(base.0.root())),
        stale,
        "an older sidecar's crates still compare"
    );

    let absent = base.0.path("absent");
    let checked = check_base_freshness(&base.bundle(), Some(&absent));
    assert_eq!(checked, Some(BaseFreshness::MissingAbiMetadata), "no source directory to compare");
}

/// What the freshness checker logs of `base` when [`SabiSeed`] is asked to check it against `source`.
fn checker_log(base: &PackedBase, source: FreshnessSource) -> Result<Vec<(Level, String)>, Unheard> {
    let journal = JournalSettings { root: base.0.named("journal"), ..JournalSettings::default() };
    let program = Headless::program()
        .root_by::<NativeJournal>(journal)
        .root::<aethereal_wasi::Wasi>()
        .root_with::<SabiSeed>(base.settings());
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let seed = harness.root::<SabiSeed>();
    harness.tell(seed, &CheckBaseFreshness { source })?;

    let checker = harness.wait_until(|harness| {
        let turned = Steps::engine(harness.host()).take_turned();
        let ran = turned.into_iter().find(|turned| *turned.path.last().kind() == BaseFreshnessChecker::NAME);
        Ok(ran.map(|turned| turned.actor))
    })?;
    harness.settle_blocking();

    Ok(lines(&mut harness, checker))
}

/// The lines `actor` logged.
fn lines(harness: &mut Harness<Headless>, actor: Seated) -> Vec<(Level, String)> {
    let line = |entry: &LogEntry| match entry {
        LogEntry::Line { level, text } => Some((*level, text.clone())),
        _ => None,
    };

    Steps::engine(harness.host()).log(actor).filter_map(line).collect()
}

#[test]
fn sabi_seed_logs_another_abi_as_an_error_and_an_unrecorded_or_stale_base_as_a_warning() -> Result<(), Unheard> {
    // Catches a check whose finding is dropped before it is logged, an ABI mismatch logged as lightly as a stale crate,
    // and a message that leaves out the bundle or the command that mends it.
    let [other, _] = other_abis();
    let base = PackedBase::new("logged-mismatch").with_sidecar(&abi_table(other));
    let mismatch = checker_log(&base, FreshnessSource::Standalone)?;
    let [(Level::Error, text)] = mismatch.as_slice() else {
        panic!("one error is logged: {mismatch:?}");
    };
    for part in [base.bundle().display().to_string().as_str(), "guest_abi_hash", "cargo xtask pack-sabi-base"] {
        assert!(text.contains(part), "{part} in {text}");
    }

    let base = PackedBase::new("logged-unrecorded");
    let unrecorded = checker_log(&base, FreshnessSource::Standalone)?;
    assert!(matches!(unrecorded.as_slice(), [(Level::Warn, _)]), "{unrecorded:?}");

    let stale = abi_table(HOST_ABI) + "\n[crates]\n\"crates/sample\" = \"00\"\n";
    let base = PackedBase::new("logged-stale").with_sidecar(&stale);
    let directory = FreshnessSource::Directory(Str::copy_str(&base.0.setting()));
    let logged = checker_log(&base, directory)?;
    assert!(matches!(logged.as_slice(), [(Level::Warn, _)]), "{logged:?}");
    assert_eq!(checker_log(&base, FreshnessSource::Standalone)?, [], "its ABI matches, and no sources are compared");

    Ok(())
}

/// Runs [`SabiSeed`] to completion against `base` and returns its settled outcome and logged lines.
fn seed_with(base: &PackedBase) -> Result<(SeedOutcome, Vec<(Level, String)>), Unheard> {
    let journal = JournalSettings { root: base.0.named("journal"), ..JournalSettings::default() };
    let program = Headless::program()
        .root_by::<NativeJournal>(journal)
        .root::<aethereal_wasi::Wasi>()
        .root_with::<SabiSeed>(base.settings());
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let seed = harness.root::<SabiSeed>();
    let outcome = harness.wait_until(|harness| {
        let _ = harness.pump_one_blocking();
        match harness.state(seed)?.stage() {
            SeedStage::Done(outcome) => Ok(Some(outcome.clone())),
            _ => Ok(None),
        }
    })?;
    let asked = harness.ask(seed, &WaitSabiSeed)?;
    let Answered::Yes(ready) = harness.answer(asked)? else {
        panic!("SabiSeed must answer WaitSabiSeed once settled");
    };
    assert_eq!(ready.outcome, outcome);

    Ok((outcome, lines(&mut harness, seed.seated())))
}

#[test]
fn sabi_seed_refuses_libraries_bundle_with_mismatched_guest_abi_and_accepts_unrecorded_or_stale() -> Result<(), Unheard>
{
    // Catches `SabiSeed` silently seeding a libraries bundle whose `.sources.toml` records another guest ABI (which
    // would produce `.wasm` modules guaranteed to be rejected by `Library`), or accidentally rejecting older unrecorded
    // or stale-but-ABI-compatible bundles.
    let [other, _] = other_abis();
    let mismatched = PackedBase::new("seed-abi-mismatch").with_sidecar(&abi_table(other));
    let (outcome, logged) = seed_with(&mismatched)?;
    let SeedOutcome::Failed { detail } = outcome else {
        panic!("mismatched guest ABI must fail seeding, got {outcome:?}");
    };
    let difference = AbiDifference { bundle: &other, host: &HOST_ABI }.to_string();
    let bundle_path = mismatched.bundle().display().to_string();
    for part in [bundle_path.as_str(), difference.as_str(), "cargo xtask pack-sabi-base"] {
        assert!(detail.as_str().contains(part), "expected `{part}` in `{detail}`");
    }
    assert!(
        logged.iter().any(|(level, line)| *level == Level::Error && line.contains("guest_abi_hash")),
        "expected Level::Error log naming guest_abi_hash, got {logged:?}"
    );

    let unrecorded = PackedBase::new("seed-abi-unrecorded");
    let (unrecorded_outcome, _) = seed_with(&unrecorded)?;
    assert!(
        matches!(unrecorded_outcome, SeedOutcome::Seeded { .. }),
        "bundle without ABI sidecar must remain non-fatal, got {unrecorded_outcome:?}"
    );

    let stale_sidecar = abi_table(HOST_ABI) + "\n[crates]\n\"crates/sample\" = \"00\"\n";
    let stale = PackedBase::new("seed-abi-stale").with_sidecar(&stale_sidecar);
    let (stale_outcome, _) = seed_with(&stale)?;
    assert!(
        matches!(stale_outcome, SeedOutcome::Seeded { .. }),
        "stale workspace crates with matching ABI must remain non-fatal, got {stale_outcome:?}"
    );

    Ok(())
}

/// Stand-in WASI module that writes each `(path, bytes)` pair under `/` and exits 0.
fn wat_program(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    use std::fmt::Write as _;

    let mut data = String::new();
    let mut calls = String::new();
    let mut at = 64_usize;
    let mut place = |bytes: &[u8]| {
        let _ = write!(data, "  (data (i32.const {at}) \"");
        for byte in bytes {
            let _ = write!(data, "\\{byte:02x}");
        }
        data.push_str("\")\n");
        let placed = (at, bytes.len());
        at += bytes.len().next_multiple_of(8);
        placed
    };
    for (path, bytes) in files {
        let (path_off, path_len) = place(path.as_bytes());
        let (data_off, data_len) = place(bytes);
        let _ = writeln!(
            calls,
            "    (call $write (i32.const {path_off}) (i32.const {path_len}) (i32.const {data_off}) (i32.const {data_len}))"
        );
    }
    let pages = at.div_ceil(1 << 16) + 1;
    let text = format!(
        r#"(module
  (import "wasi_snapshot_preview1" "path_open"
    (func $path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") {pages})
{data}
  (func $write (param $path i32) (param $plen i32) (param $bytes i32) (param $blen i32)
    (local $fd i32)
    (if (call $path_open (i32.const 3) (i32.const 0) (local.get $path) (local.get $plen) (i32.const 1)
          (i64.const 64) (i64.const 0) (i32.const 0) (i32.const 16))
      (then unreachable))
    (local.set $fd (i32.load (i32.const 16)))
    (i32.store (i32.const 0) (local.get $bytes))
    (i32.store (i32.const 4) (local.get $blen))
    (if (call $fd_write (local.get $fd) (i32.const 0) (i32.const 1) (i32.const 8))
      (then unreachable)))
  (func (export "_start")
{calls}
  )
)"#
    );

    wat::parse_str(&text).unwrap_or_else(|error| panic!("stand-in wat parses: {error}"))
}

/// Fixture holding a synthetic workspace, stand-in Sabi `analyse.wasm`/`emit.wasm` programs, sysroot bundle, and a
/// gzipped `WRB1` libraries bundle with a full `[repack]` sidecar.
struct RepackFixture {
    scratch: Scratch,
    programs_dir: PathBuf,
    sysroot_path: PathBuf,
    bundle_path: PathBuf,
    blake3_meta: Digest,
    macro_meta: Digest,
    sibling_meta: Digest,
    leaf_old_meta: Digest,
    dep_old_meta: Digest,
    new_meta_digest: Digest,
    new_obj_digest: Digest,
}

impl RepackFixture {
    fn new(name: &str, abi: AbiStamp) -> Self {
        use aethereal_bloomery_build::repack::{
            BuildScriptOutputs, REPACK_RECIPE_VERSION, RepackCrate, RepackDep, RepackProcMacro, RepackRecipe,
        };
        use aethereal_bloomery_build::sabi::from_sabi;
        use aethereal_bloomery_build::sidecar::{BaseSidecar, SidecarAbi, SidecarRecipe, render_sidecar};
        use sabi_contracts::{
            AnalyseOutcome, AnalyseResult, Diagnostics, EmitOutcome, EmitResult, LinkDirectives, Object, UnitIr,
        };

        let scratch = Scratch::new(name);
        let root = scratch.root();

        let make_crate = |rel: &str, pkg: &str, body: &str| {
            let dir = root.join(rel);
            fs::create_dir_all(dir.join("src")).unwrap_or_else(|e| panic!("{e}"));
            fs::write(dir.join("Cargo.toml"), format!("[package]\nname = \"{pkg}\"\n"))
                .unwrap_or_else(|e| panic!("{e}"));
            fs::write(dir.join("src").join("lib.rs"), body).unwrap_or_else(|e| panic!("{e}"));
            dir
        };

        let leaf_dir = make_crate("crates/sample-leaf", "sample-leaf", "pub fn leaf() -> u32 { 1 }\n");
        let dep_dir = make_crate("crates/sample-dep", "sample-dep", "pub fn dep() -> u32 { 1 }\n");
        let sibling_dir = make_crate("crates/sample-sibling", "sample-sibling", "pub fn sibling() -> u32 { 1 }\n");
        let macro_dir = make_crate("crates/sample-macro", "sample-macro", "pub fn expand() {}\n");
        let base_manifest_dir = root.join("crates/sample-base");
        fs::create_dir_all(&base_manifest_dir).unwrap_or_else(|e| panic!("{e}"));
        let base_manifest_bytes = b"[package]\nname = \"sample-base\"\n";
        fs::write(base_manifest_dir.join("Cargo.toml"), base_manifest_bytes).unwrap_or_else(|e| panic!("{e}"));
        fs::write(
            root.join("Cargo.lock"),
            b"[[package]]\nname = \"blake3\"\nversion = \"1.8.2\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n",
        )
        .unwrap_or_else(|e| panic!("{e}"));

        // Stand-in analyse.wasm and emit.wasm producing valid framed Sabi artifacts.
        let new_meta = frame(&CrateMetadata(b"repacked-metadata".to_vec())).unwrap_or_default();
        let new_diag = frame(&Diagnostics { items: Vec::new() }).unwrap_or_default();
        let empty_io = frame(&sabi_contracts::Blob(Vec::new())).unwrap_or_default();
        let new_unit = frame(&UnitIr {
            name: String::from("unit0"),
            target: String::from("wasm32-unknown-unknown"),
            cranelift_version: String::new(),
            flags: BTreeMap::new(),
            symbols: Vec::new(),
            functions: Vec::new(),
            data: Vec::new(),
            source_files: Vec::new(),
            source_locations: Vec::new(),
            debug: None,
        })
        .unwrap_or_default();
        let analyse_res = frame(&AnalyseResult {
            diagnostics: reference::<Diagnostics>(&new_diag),
            outcome: AnalyseOutcome::Compiled {
                metadata: reference::<CrateMetadata>(&new_meta),
                units: vec![reference::<UnitIr>(&new_unit)],
                link: LinkDirectives {
                    exported_symbols: Vec::new(),
                    link_args: Vec::new(),
                    native_libraries: Vec::new(),
                    linker_lints: Vec::new(),
                },
                crate_types: vec![String::from("lib")],
                linked_libraries: Vec::new(),
            },
            standard_output: reference::<sabi_contracts::Blob>(&empty_io),
            standard_error: reference::<sabi_contracts::Blob>(&empty_io),
            outputs: Vec::new(),
        })
        .unwrap_or_default();
        let analyse_wasm = wat_program(&[
            (String::from("out/result"), analyse_res),
            (format!("out/staged/{}", Digest::of(&new_meta)), new_meta.clone()),
            (format!("out/staged/{}", Digest::of(&new_diag)), new_diag),
            (format!("out/staged/{}", Digest::of(&empty_io)), empty_io),
            (format!("out/staged/{}", Digest::of(&new_unit)), new_unit),
        ]);

        let new_obj = frame(&Object(b"repacked-object".to_vec())).unwrap_or_default();
        let emit_res = frame(&EmitResult { outcome: EmitOutcome::Emitted { object: reference::<Object>(&new_obj) } })
            .unwrap_or_default();
        let emit_wasm = wat_program(&[
            (String::from("out/result"), emit_res),
            (format!("out/staged/{}", Digest::of(&new_obj)), new_obj.clone()),
        ]);

        let programs_dir = root.join("programs");
        fs::create_dir_all(&programs_dir).unwrap_or_else(|e| panic!("{e}"));
        fs::write(programs_dir.join("analyse.wasm"), &analyse_wasm).unwrap_or_else(|e| panic!("{e}"));
        fs::write(programs_dir.join("emit.wasm"), &emit_wasm).unwrap_or_else(|e| panic!("{e}"));
        fs::write(programs_dir.join("link.wasm"), b"\0asm\x01\0\0\0").unwrap_or_else(|e| panic!("{e}"));

        // Sysroot bundle.
        let (sysroot_set, sysroot_artifacts) = sysroot();
        let sysroot_path = root.join("sysroot.bundle");
        fs::write(&sysroot_path, bundle(sysroot_set, &sysroot_artifacts)).unwrap_or_else(|e| panic!("{e}"));

        // Prebuilt libraries bundle containing third-party blake3, proc-macro sample_macro, and 3 workspace crates.
        let (blake3_lib, blake3_meta_bytes) = library("blake3", b"blake3-meta");
        let (mut macro_lib, macro_meta_bytes) = library("sample_macro", b"macro-meta");
        let macro_prog = frame(&Module(b"\0asm\x01\0\0\0".to_vec())).unwrap_or_default();
        macro_lib.code = LibraryCode::ProcMacro { program: reference::<Module>(&macro_prog) };
        let (leaf_lib, leaf_meta_bytes) = library("sample_leaf", b"leaf-meta-v1");
        let (dep_lib, dep_meta_bytes) = library("sample_dep", b"dep-meta-v1");
        let (sibling_lib, sibling_meta_bytes) = library("sample_sibling", b"sibling-meta-v1");

        let blake3_meta = from_sabi(blake3_lib.metadata.digest());
        let macro_meta = from_sabi(macro_lib.metadata.digest());
        let sibling_meta = from_sabi(sibling_lib.metadata.digest());
        let leaf_old_meta = from_sabi(leaf_lib.metadata.digest());
        let dep_old_meta = from_sabi(dep_lib.metadata.digest());

        let lib_set =
            aethereal_bloomery_build::sabi::library_set(vec![blake3_lib, macro_lib, leaf_lib, dep_lib, sibling_lib]);
        let set_bytes = frame(&lib_set).unwrap_or_default();
        let artifacts: BTreeMap<Digest, Vec<u8>> = [
            set_bytes.clone(),
            blake3_meta_bytes,
            macro_meta_bytes,
            macro_prog,
            leaf_meta_bytes,
            dep_meta_bytes,
            sibling_meta_bytes,
        ]
        .into_iter()
        .map(|bytes| (Digest::of(&bytes), bytes))
        .collect();
        let bundle_path = root.join("base.bundle.gz");
        fs::write(&bundle_path, gzip(&bundle(Digest::of(&set_bytes), &artifacts))).unwrap_or_else(|e| panic!("{e}"));

        let manifest_digest = |dir: &Path| {
            let bytes = fs::read(dir.join("Cargo.toml")).unwrap_or_else(|e| panic!("{e}"));
            Str::copy_str(&Digest::of(&bytes).to_string())
        };
        let dir_digest = |dir: &Path| Str::copy_str(&freshness::crate_digest(dir).expect("crate digest"));

        let recipe = RepackRecipe {
            version: REPACK_RECIPE_VERSION,
            target: Str::from_static("wasm32-unknown-unknown"),
            base_manifest: Str::from_static("crates/sample-base/Cargo.toml"),
            base_manifest_digest: Str::copy_str(&Digest::of(base_manifest_bytes).to_string()),
            third_party_lock: BTreeMap::from([(
                Str::from_static("blake3"),
                vec![Str::from_static("1.8.2|registry+https://github.com/rust-lang/crates.io-index")],
            )]),
            proc_macros: vec![RepackProcMacro {
                crate_name: Str::from_static("sample_macro"),
                workspace_dir: Str::from_static("crates/sample-macro"),
            }],
            crates: vec![
                RepackCrate {
                    crate_name: Str::from_static("sample_leaf"),
                    workspace_dir: Str::from_static("crates/sample-leaf"),
                    manifest_digest: manifest_digest(&leaf_dir),
                    root: Str::from_static("src/lib.rs"),
                    edition: Str::from_static("2024"),
                    crate_type: Str::from_static("lib"),
                    cfgs: Vec::new(),
                    extra_args: Vec::new(),
                    env: BTreeMap::new(),
                    build_script: BuildScriptOutputs::None,
                    deps: vec![
                        RepackDep::Prebuilt {
                            extern_name: Str::from_static("blake3"),
                            crate_name: Str::from_static("blake3"),
                            metadata: blake3_meta,
                        },
                        RepackDep::ProcMacro {
                            extern_name: Str::from_static("sample_macro"),
                            crate_name: Str::from_static("sample_macro"),
                            metadata: macro_meta,
                        },
                    ],
                },
                RepackCrate {
                    crate_name: Str::from_static("sample_dep"),
                    workspace_dir: Str::from_static("crates/sample-dep"),
                    manifest_digest: manifest_digest(&dep_dir),
                    root: Str::from_static("src/lib.rs"),
                    edition: Str::from_static("2024"),
                    crate_type: Str::from_static("lib"),
                    cfgs: Vec::new(),
                    extra_args: Vec::new(),
                    env: BTreeMap::new(),
                    build_script: BuildScriptOutputs::None,
                    deps: vec![RepackDep::Workspace {
                        extern_name: Str::from_static("sample_leaf"),
                        crate_name: Str::from_static("sample_leaf"),
                    }],
                },
                RepackCrate {
                    crate_name: Str::from_static("sample_sibling"),
                    workspace_dir: Str::from_static("crates/sample-sibling"),
                    manifest_digest: manifest_digest(&sibling_dir),
                    root: Str::from_static("src/lib.rs"),
                    edition: Str::from_static("2024"),
                    crate_type: Str::from_static("lib"),
                    cfgs: Vec::new(),
                    extra_args: Vec::new(),
                    env: BTreeMap::new(),
                    build_script: BuildScriptOutputs::None,
                    deps: Vec::new(),
                },
            ],
        };

        let sidecar = BaseSidecar {
            abi: SidecarAbi::Recorded(abi),
            crates: BTreeMap::from([
                (Str::from_static("crates/sample-leaf"), dir_digest(&leaf_dir)),
                (Str::from_static("crates/sample-dep"), dir_digest(&dep_dir)),
                (Str::from_static("crates/sample-sibling"), dir_digest(&sibling_dir)),
                (Str::from_static("crates/sample-macro"), dir_digest(&macro_dir)),
            ]),
            recipe: SidecarRecipe::Present(recipe),
        };
        let sidecar_text = render_sidecar(&sidecar).unwrap_or_else(|e| panic!("sidecar renders: {e}"));
        fs::write(freshness::sidecar_path(&bundle_path), sidecar_text).unwrap_or_else(|e| panic!("{e}"));

        Self {
            scratch,
            programs_dir,
            sysroot_path,
            bundle_path,
            blake3_meta,
            macro_meta,
            sibling_meta,
            leaf_old_meta,
            dep_old_meta,
            new_meta_digest: Digest::of(&new_meta),
            new_obj_digest: Digest::of(&new_obj),
        }
    }

    fn settings(&self, with_source_dir: bool) -> SabiSeedSettings {
        SabiSeedSettings {
            programs_dir: self.programs_dir.display().to_string(),
            sysroot_bundle: self.sysroot_path.display().to_string(),
            libraries_bundle: self.bundle_path.display().to_string(),
            source_dir: if with_source_dir {
                self.scratch.root().display().to_string()
            } else {
                String::new()
            },
            ..SabiSeedSettings::default()
        }
    }
}

/// Stands up `Headless` with `NativeJournal`, `Wasi`, and `SabiSeed` using `settings`.
fn start_repack_harness(scratch: &Scratch, settings: SabiSeedSettings) -> Result<Harness<Headless>, Unheard> {
    let journal = JournalSettings { root: scratch.named("journal"), ..JournalSettings::default() };
    let program = Headless::program()
        .root_by::<NativeJournal>(journal)
        .root::<aethereal_wasi::Wasi>()
        .root_with::<SabiSeed>(settings);
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    Ok(harness)
}

#[test]
fn self_repack_recompiles_dirty_closure_updates_bundle_and_sidecar_atomically_and_preserves_untouched_crates()
-> Result<(), Unheard> {
    // Catches incremental self-repack failing to run analyse+emit through Wasi, mutating untouched sibling/third-party/
    // proc-macro artifacts, leaking temporary files, or leaving check_base_freshness stale after repack.
    let fixture = RepackFixture::new("self-repack-e2e", HOST_ABI);
    let (original_bundle, _) = source::load_bundle_file(&fixture.bundle_path).expect("original bundle loads");

    // Edit only sample-leaf: dirty closure is [sample_leaf, sample_dep]; sample_sibling stays untouched.
    fs::write(fixture.scratch.root().join("crates/sample-leaf/src/lib.rs"), b"pub fn leaf() -> u32 { 2 }\n")
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(matches!(
        check_base_freshness(&fixture.bundle_path, Some(fixture.scratch.root())),
        Some(BaseFreshness::Stale { .. })
    ));

    let mut harness = start_repack_harness(&fixture.scratch, fixture.settings(true))?;
    let seed = harness.root::<SabiSeed>();
    let outcome = harness.wait_until(|harness| {
        let _ = harness.pump_one_blocking();
        match harness.state(seed)?.stage() {
            SeedStage::Done(outcome) => Ok(Some(outcome.clone())),
            _ => Ok(None),
        }
    })?;
    assert!(matches!(outcome, SeedOutcome::Seeded { .. }), "expected Seeded after self-repack, got {outcome:?}");
    assert_eq!(
        check_base_freshness(&fixture.bundle_path, Some(fixture.scratch.root())),
        Some(BaseFreshness::Fresh),
        "repacked bundle + sidecar must now report Fresh"
    );

    let (repacked_bundle, was_gzipped) = source::load_bundle_file(&fixture.bundle_path).expect("repacked bundle loads");
    assert!(was_gzipped, "repacked .bundle.gz must stay gzipped");
    assert_ne!(repacked_bundle.set, original_bundle.set);
    assert!(repacked_bundle.artifacts.contains_key(&fixture.new_meta_digest));
    assert!(repacked_bundle.artifacts.contains_key(&fixture.new_obj_digest));
    assert!(!repacked_bundle.artifacts.contains_key(&fixture.leaf_old_meta), "old leaf metadata GC'd");
    assert!(!repacked_bundle.artifacts.contains_key(&fixture.dep_old_meta), "old dep metadata GC'd");
    assert_eq!(
        repacked_bundle.artifacts.get(&fixture.blake3_meta),
        original_bundle.artifacts.get(&fixture.blake3_meta),
        "third-party crate preserved byte-for-byte"
    );
    assert_eq!(
        repacked_bundle.artifacts.get(&fixture.macro_meta),
        original_bundle.artifacts.get(&fixture.macro_meta),
        "proc-macro preserved byte-for-byte"
    );
    assert_eq!(
        repacked_bundle.artifacts.get(&fixture.sibling_meta),
        original_bundle.artifacts.get(&fixture.sibling_meta),
        "untouched workspace sibling preserved byte-for-byte"
    );

    // Ensure no leftover atomic-write temp files remain beside the bundle.
    for entry in fs::read_dir(fixture.scratch.root()).expect("read scratch dir").flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(!name.contains(".repack."), "leftover temp file found: {name}");
    }

    Ok(())
}

#[test]
fn self_repack_recovers_from_guest_abi_mismatch_when_boot_supplies_source_dir() -> Result<(), Unheard> {
    // Catches SabiSeed failing permanently on a guest ABI mismatch before Boot's CheckBaseFreshness { Directory }
    // triggers incremental self-repack, or failing to update `[abi]` to HOST_ABI afterward.
    let mismatched = AbiStamp { guest_abi_hash: HOST_ABI.guest_abi_hash ^ 1 };
    let fixture = RepackFixture::new("self-repack-abi-recovery", mismatched);
    assert!(matches!(
        check_base_freshness(&fixture.bundle_path, Some(fixture.scratch.root())),
        Some(BaseFreshness::AbiMismatch { .. })
    ));

    // Mirror Boot::begin: SabiSeed starts without --sabi.source-dir, then receives CheckBaseFreshness + WaitSabiSeed.
    let mut harness = start_repack_harness(&fixture.scratch, fixture.settings(false))?;
    let seed = harness.root::<SabiSeed>();
    harness.tell(
        seed,
        &CheckBaseFreshness {
            source: FreshnessSource::Directory(Str::copy_str(&fixture.scratch.root().display().to_string())),
        },
    )?;
    let asked = harness.ask(seed, &WaitSabiSeed)?;
    harness.wait_until(|harness| {
        let _ = harness.pump_one_blocking();
        Ok(matches!(harness.state(seed)?.stage(), SeedStage::Done(_)).then_some(()))
    })?;
    let Answered::Yes(ready) = harness.answer(asked)? else {
        panic!("WaitSabiSeed must answer once SabiSeed settles");
    };
    assert!(
        matches!(ready.outcome, SeedOutcome::Seeded { .. }),
        "expected Seeded after ABI self-repack, got {ready:?}"
    );
    assert_eq!(
        check_base_freshness(&fixture.bundle_path, Some(fixture.scratch.root())),
        Some(BaseFreshness::Fresh),
        "repacked sidecar must now carry HOST_ABI and match live workspace"
    );

    Ok(())
}

#[test]
fn self_repack_refuses_proc_macro_edits_with_actionable_diagnostic() -> Result<(), Unheard> {
    // Catches proc-macro changes silently corrupting the bundle instead of returning a typed ProcMacroChanged refusal
    // naming the crate and `cargo xtask pack-sabi-base`.
    use aethereal_bloomery_build::repack::RepackRefusal;

    let fixture = RepackFixture::new("self-repack-refuse-macro", HOST_ABI);
    fs::write(fixture.scratch.root().join("crates/sample-macro/src/lib.rs"), b"pub fn expand() { /* edited */ }\n")
        .unwrap_or_else(|e| panic!("{e}"));

    let mut harness = start_repack_harness(&fixture.scratch, fixture.settings(false))?;
    let seed = harness.root::<SabiSeed>();
    let asked = harness
        .ask(seed, &RepackSabiBase { source_dir: Str::copy_str(&fixture.scratch.root().display().to_string()) })?;
    harness.wait_until(|harness| {
        let _ = harness.pump_one_blocking();
        Ok(matches!(harness.state(seed)?.stage(), SeedStage::Done(_)).then_some(()))
    })?;
    let Answered::Yes(outcome) = harness.answer(asked)? else {
        panic!("RepackSabiBase must answer");
    };
    let BaseRepackOutcome::Refused { abi_mismatch: false, refusal, detail } = outcome else {
        panic!("expected Refused on proc-macro edit, got {outcome:?}");
    };
    assert_eq!(refusal, RepackRefusal::ProcMacroChanged { crates: vec![Str::from_static("crates/sample-macro")] });
    assert!(detail.as_str().contains("crates/sample-macro"), "detail names crate: {detail}");
    assert!(detail.as_str().contains("cargo xtask pack-sabi-base"), "detail names command: {detail}");

    // Matching-ABI refusal remains non-fatal for startup seeding, but records Degraded health on SabiSeed,
    // WaitSabiSeed, and BASE_SOURCES in the journal.
    let settled = harness.wait_until(|harness| {
        let _ = harness.pump_one_blocking();
        match harness.state(seed)?.stage() {
            SeedStage::Done(outcome) => Ok(Some(outcome.clone())),
            _ => Ok(None),
        }
    })?;
    assert!(matches!(settled, SeedOutcome::Seeded { .. }), "matching-ABI refusal should still seed existing bundle");
    let expected_refusal = RepackRefusal::ProcMacroChanged { crates: vec![Str::from_static("crates/sample-macro")] };
    assert!(
        matches!(
            harness.state(seed)?.base_health(),
            aethereal_bloomery_build::BaseHealth::Degraded { refusal, .. } if *refusal == expected_refusal
        ),
        "SabiSeed must retain structured Degraded base_health: {:?}",
        harness.state(seed)?.base_health()
    );
    let ready_asked = harness.ask(seed, &WaitSabiSeed)?;
    let Answered::Yes(ready) = harness.answer(ready_asked)? else {
        panic!("WaitSabiSeed must answer immediately after settling");
    };
    assert!(
        matches!(
            ready.base_health,
            aethereal_bloomery_build::BaseHealth::Degraded { refusal, .. } if refusal == expected_refusal
        ),
        "SabiSeedReady must expose Degraded base_health"
    );

    let journal = harness.root::<Journal>();
    let entries_asked = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 64 })?;
    let Answered::Yes(EntriesRead::Read { entries, .. }) = harness.answer(entries_asked)? else {
        panic!("journal reads entries");
    };
    let bytes = harness.read(&entries).expect("entries bytes").to_vec();
    let entries: Vec<Entry> =
        from_bytes(&bytes, &mut Budget::new(bytes.len().saturating_mul(4).max(65_536))).expect("entries decode");
    let empty = BTreeMap::new();
    let base_sources_ref = entries
        .iter()
        .filter_map(|entry| entry.dispatch(&empty).on(|moved: HeadMoved| moved).finish().into_handled())
        .filter(|moved| moved.symbol == aethereal_bloomery_views::BASE_SOURCES.symbol())
        .filter_map(|moved| moved.to.typed::<aethereal_bloomery_build::BaseSources>())
        .next_back()
        .expect("BASE_SOURCES head must be moved when seeding a bundle with sidecar/degraded health");
    let read_asked =
        harness.ask(journal, &aethereal_bloomery_journal::ReadArtifact { digest: base_sources_ref.digest() })?;
    let payload = match harness.answer(read_asked)? {
        Answered::Yes(aethereal_bloomery_journal::ArtifactRead::Found { payload, .. }) => payload,
        _ => panic!("BaseSources artifact must be staged in journal"),
    };
    let raw = harness.read(&payload).expect("BaseSources bytes").to_vec();
    let recorded: aethereal_bloomery_build::BaseSources =
        from_bytes(&raw, &mut Budget::new(raw.len().saturating_mul(4).max(65_536))).expect("BaseSources decodes");
    assert_eq!(Some(recorded.base), ready.base);
    assert!(
        recorded.crates.iter().any(|entry| entry.path.as_str() == "crates/sample-macro"),
        "BaseSources must carry sidecar per-crate digests: {:?}",
        recorded.crates
    );
    assert!(
        matches!(
            &recorded.health,
            aethereal_bloomery_build::BaseHealth::Degraded { refusal, .. } if *refusal == expected_refusal
        ),
        "BaseSources must persist Degraded base health: {:?}",
        recorded.health
    );

    Ok(())
}

#[test]
fn seed_with_sidecar_records_base_sources_and_stays_idempotent_across_restarts() -> Result<(), Unheard> {
    // Catches seeding a libraries bundle with a `.sources.toml` sidecar either dropping `BASE_SOURCES` or failing to
    // recognize `BASE_SOURCES` as already in place on a second launch.
    let fixture = RepackFixture::new("seed-sidecar-idempotent", HOST_ABI);
    let run_once = || -> Result<SeedOutcome, Unheard> {
        let mut harness = start_repack_harness(&fixture.scratch, fixture.settings(false))?;
        let seed = harness.root::<SabiSeed>();
        harness.wait_until(|harness| {
            let _ = harness.pump_one_blocking();
            match harness.state(seed)?.stage() {
                SeedStage::Done(outcome) => Ok(Some(outcome.clone())),
                _ => Ok(None),
            }
        })
    };

    let first = run_once()?;
    assert!(matches!(first, SeedOutcome::Seeded { .. }), "first boot seeds bundle + sidecar: {first:?}");
    let second = run_once()?;
    assert_eq!(second, SeedOutcome::InPlace, "second boot with unchanged bundle + sidecar must stay InPlace");

    Ok(())
}

//! Tests covering `.bloom` manifest validation, hybrid/play-only/source-only wire round-trips, static WASM capability
//! auditing, and `bloom.toml` directory packaging.

use crate::{
    BloomBundle, BloomEntry, BloomLayer, BloomManifest, BloomVersion, BundleError, BundleMode, CURRENT_FORMAT_VERSION,
    DEFAULT_MAX_BLOOM_BYTES, MAGIC, ManifestError, pack_bloom, unpack_bloom, validate_crate_dir, validate_slug,
};
use aethereal_bloomery_tree::TreePath;
use aethereal_bloomery_tree::archive::{ArchiveEntry, TreeArchive};
use aethereal_data::{Digest, KindName, text};
use alloc::vec;
use alloc::vec::Vec;

fn sample_manifest(mode: BundleMode) -> BloomManifest {
    BloomManifest {
        format_version: CURRENT_FORMAT_VERSION,
        id: text!("neon-pong"),
        title: text!("Neon Pong"),
        description: text!("Fast arcade paddle game built in Bloomery."),
        author: text!("iamacoffeepot"),
        version: BloomVersion::new(1, 2, 0),
        min_bloomery_version: BloomVersion::new(0, 1, 0),
        mode,
        entry: BloomEntry {
            pin_name: text!("neon-pong"),
            actor_kind: KindName::new("bloomery.neon_pong"),
            layer: BloomLayer::Board,
        },
        crate_dir: text!("."),
        thumbnail_svg: Some(text!("<svg viewBox=\"0 0 16 16\"><rect width=\"16\" height=\"16\"/></svg>")),
        viewers: Vec::new(),
    }
}

fn sample_source() -> TreeArchive {
    let mut tree = TreeArchive::new();
    tree.entries.insert(
        TreePath::parse("Cargo.toml").expect("valid path"),
        ArchiveEntry::File(b"[package]\nname = \"neon-pong\"\n".to_vec()),
    );
    tree.entries.insert(
        TreePath::parse("src/lib.rs").expect("valid path"),
        ArchiveEntry::File(b"pub fn hello() {}\n".to_vec()),
    );
    tree
}

#[test]
fn hybrid_play_only_and_source_only_bundles_round_trip() {
    let fake_wasm = b"\0asm\x01\0\0\0".to_vec();

    let hybrid = BloomBundle::hybrid(sample_manifest(BundleMode::Hybrid), fake_wasm.clone(), sample_source());
    let packed = pack_bloom(&hybrid).expect("pack hybrid");
    assert!(packed.starts_with(MAGIC));
    let unpacked = unpack_bloom(&packed, DEFAULT_MAX_BLOOM_BYTES).expect("unpack hybrid");
    assert_eq!(unpacked, hybrid);

    let play_only = BloomBundle::play_only(sample_manifest(BundleMode::PlayOnly), fake_wasm);
    let packed_play = pack_bloom(&play_only).expect("pack play-only");
    assert_eq!(unpack_bloom(&packed_play, DEFAULT_MAX_BLOOM_BYTES).expect("unpack play-only"), play_only);

    let source_only = BloomBundle::source_only(sample_manifest(BundleMode::SourceOnly), sample_source());
    let packed_source = pack_bloom(&source_only).expect("pack source-only");
    assert_eq!(unpack_bloom(&packed_source, DEFAULT_MAX_BLOOM_BYTES).expect("unpack source-only"), source_only);
}

#[test]
fn bad_magic_size_limit_and_tampered_digest_are_refused() {
    assert_eq!(unpack_bloom(b"NOTBLOOM", DEFAULT_MAX_BLOOM_BYTES), Err(BundleError::BadMagic));

    let hybrid = BloomBundle::hybrid(sample_manifest(BundleMode::Hybrid), vec![42; 4096], sample_source());
    let packed = pack_bloom(&hybrid).expect("pack");
    assert_eq!(unpack_bloom(&packed, 64), Err(BundleError::TooLarge { max_bytes: 64 }));

    let mut tampered = hybrid;
    let expected = tampered.wasm_digest.expect("digest set");
    tampered.wasm = Some(vec![7; 4096]);
    let actual = Digest::of(tampered.wasm.as_deref().expect("wasm set"));
    assert_eq!(pack_bloom(&tampered), Err(BundleError::DigestMismatch { expected, actual }));
}

#[test]
fn manifest_slug_version_and_crate_dir_validation_rejects_unsafe_values() {
    assert!(validate_slug("neon-pong_2").is_ok());
    assert_eq!(validate_slug(""), Err(ManifestError::InvalidSlug));
    assert_eq!(validate_slug("UpperCase"), Err(ManifestError::InvalidSlug));
    assert_eq!(validate_slug("../escape"), Err(ManifestError::InvalidSlug));
    assert_eq!(validate_slug("-leading-dash"), Err(ManifestError::InvalidSlug));

    assert!(validate_crate_dir(".").is_ok());
    assert!(validate_crate_dir("crates/my-game").is_ok());
    assert_eq!(validate_crate_dir(""), Err(ManifestError::InvalidCrateDir));
    assert_eq!(validate_crate_dir("/abs"), Err(ManifestError::InvalidCrateDir));
    assert_eq!(validate_crate_dir("a/../b"), Err(ManifestError::InvalidCrateDir));
    assert_eq!(validate_crate_dir("a\\b"), Err(ManifestError::InvalidCrateDir));

    assert_eq!(BloomVersion::parse("1.2.3"), Ok(BloomVersion::new(1, 2, 3)));
    assert_eq!(BloomVersion::parse("1.2"), Err(ManifestError::InvalidVersion));
    assert_eq!(BloomVersion::parse("1.2.3.4"), Err(ManifestError::InvalidVersion));
}

#[cfg(feature = "inspect")]
mod inspect_tests {
    use super::*;
    use crate::{CapabilityTier, InspectError, inspect_bloom, inspect_wasm};
    use aethereal_actor::section::{self, Depended, Key, Made, Segment, Spawned, Turns};
    use aethereal_actor::{ABI_SECTION, GUEST_ABI_HASH, GUEST_EXPORTS};
    use aethereal_data::{KindId, Schema, SchemaNodes, to_bytes};
    use alloc::vec::Vec;

    /// Appends an unsigned LEB128 integer to `out`.
    fn push_leb(out: &mut Vec<u8>, mut value: usize) {
        loop {
            let mut byte = u8::try_from(value & 0x7f).unwrap_or(0);
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if value == 0 {
                break;
            }
        }
    }

    /// Appends one WebAssembly section (`id` + byte length + payload) to `out`.
    fn push_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
        out.push(id);
        push_leb(out, payload.len());
        out.extend_from_slice(payload);
    }

    /// Appends the custom section (id=0) `name` holding `data` to `out`.
    fn push_custom(out: &mut Vec<u8>, name: &str, data: &[u8]) {
        let mut custom = Vec::new();
        push_leb(&mut custom, name.len());
        custom.extend_from_slice(name.as_bytes());
        custom.extend_from_slice(data);
        push_section(out, 0, &custom);
    }

    /// Builds a minimal valid WebAssembly binary of this build's guest ABI, exposing every required guest export and
    /// carrying `declared_section`.
    fn build_synthetic_guest_wasm(declared_section: Option<&[u8]>, omit_export: Option<&str>) -> Vec<u8> {
        build_guest_wasm_of_abi(Some(&GUEST_ABI_HASH.to_le_bytes()), declared_section, omit_export)
    }

    /// Builds what [`build_synthetic_guest_wasm`] does, carrying `abi_section` as its ABI's hash.
    fn build_guest_wasm_of_abi(
        abi_section: Option<&[u8]>,
        declared_section: Option<&[u8]>,
        omit_export: Option<&str>,
    ) -> Vec<u8> {
        let mut wasm = b"\0asm\x01\0\0\0".to_vec();

        // Type section (id=1): 1 func type `() -> ()`.
        push_section(&mut wasm, 1, &[1, 0x60, 0, 0]);
        // Function section (id=3): 1 function of type 0.
        push_section(&mut wasm, 3, &[1, 0]);
        // Memory section (id=5): 1 memory with min 1 page.
        push_section(&mut wasm, 5, &[1, 0x00, 1]);

        // Export section (id=7): memory + every required guest function export.
        let exports: Vec<&str> = GUEST_EXPORTS.iter().copied().filter(|&name| Some(name) != omit_export).collect();
        let mut export_payload = Vec::new();
        push_leb(&mut export_payload, exports.len());
        for name in exports {
            push_leb(&mut export_payload, name.len());
            export_payload.extend_from_slice(name.as_bytes());
            let kind_byte = if name == "memory" {
                0x02 // memory
            } else {
                0x00 // func
            };
            export_payload.push(kind_byte);
            export_payload.push(0x00);
        }
        push_section(&mut wasm, 7, &export_payload);

        // Code section (id=10): 1 empty function body (`0 locals, end`).
        push_section(&mut wasm, 10, &[1, 2, 0, 0x0b]);

        if let Some(data) = abi_section {
            push_custom(&mut wasm, ABI_SECTION, data);
        }
        if let Some(data) = declared_section {
            push_custom(&mut wasm, section::NAME, data);
        }

        wasm
    }

    fn declared_bytes(actor_name: &'static str, deps: &[&'static str]) -> Vec<u8> {
        let state = SchemaNodes::of(&<() as Schema>::SHAPE);
        let name = KindName::new(actor_name);
        let actor_id = KindId::from_description(&name, &state);
        let depends = deps
            .iter()
            .map(|&root| {
                let root_name = KindName::new(root);
                let root_key = aethereal_data::KindKey::name(&root_name);
                Depended {
                    last: Segment { name: root_name, key: root_key, keyed: Key::Singleton },
                    above: Vec::new(),
                    relying: Vec::new(),
                }
            })
            .collect();
        let key = aethereal_data::KindKey::name(&name);
        let made = vec![Made {
            name,
            id: actor_id,
            key,
            config: KindId::of::<BloomVersion>(),
            keyed: Key::Singleton,
            spawner: Spawned::Anyone,
            depends,
            spawns: Vec::new(),
            handlers: Vec::new(),
            turns: Turns::InSteps,
            state,
        }];
        to_bytes(&made).expect("encode declared section")
    }

    #[test]
    fn static_inspector_extracts_actors_and_classifies_standard_vs_elevated_capabilities() {
        let section = declared_bytes("bloomery.neon_pong", &["aether.render", "bloomery.stage.bus", "aether.http"]);
        let wasm = build_synthetic_guest_wasm(Some(&section), None);

        let (actors, caps) = inspect_wasm(&wasm).expect("valid synthetic guest");
        assert_eq!(actors.len(), 1);
        assert_eq!(actors[0].name, KindName::new("bloomery.neon_pong"));
        // Elevated capability is surfaced first.
        assert_eq!(caps.len(), 3);
        assert_eq!(caps[0].root_kind, KindName::new("aether.http"));
        assert_eq!(caps[0].tier, CapabilityTier::Elevated);
        assert_eq!(caps[1].tier, CapabilityTier::Standard);
        assert_eq!(caps[2].tier, CapabilityTier::Standard);

        let bundle = BloomBundle::hybrid(sample_manifest(BundleMode::Hybrid), wasm, sample_source());
        let report = inspect_bloom(&bundle).expect("inspect bundle");
        assert!(report.has_elevated_capabilities);
        assert_eq!(report.source_file_count, 2);
        assert!(report.wasm_bytes > 0);
    }

    #[test]
    fn static_inspector_keeps_stage_bus_tool_offering_guest_at_standard_tier() {
        // Catches a stage screen offering live stage tools through StageBus (without depending on `aether.tools` or
        // `aether.mcp`) being misclassified as Elevated instead of Standard.
        let stage_declared = declared_bytes(
            "bloomery.piano",
            &["aether.render", "aether.audio", "aether.window", "aether.pace", "bloomery.stage.bus"],
        );
        let stage_wasm = build_synthetic_guest_wasm(Some(&stage_declared), None);
        let mut stage_manifest = sample_manifest(BundleMode::PlayOnly);
        stage_manifest.entry.actor_kind = KindName::new("bloomery.piano");
        let stage_bundle = BloomBundle::play_only(stage_manifest, stage_wasm);

        let stage_report = inspect_bloom(&stage_bundle).expect("inspect stage bundle");
        assert!(
            !stage_report.has_elevated_capabilities,
            "stage depending on StageBus alone must remain CapabilityTier::Standard"
        );
        assert!(
            stage_report
                .capabilities
                .iter()
                .any(|cap| cap.root_kind.as_str() == "bloomery.stage.bus" && cap.tier == CapabilityTier::Standard)
        );

        let elevated_declared = declared_bytes("bloomery.piano", &["bloomery.stage.bus", "aether.tools"]);
        let elevated_wasm = build_synthetic_guest_wasm(Some(&elevated_declared), None);
        let mut elevated_manifest = sample_manifest(BundleMode::PlayOnly);
        elevated_manifest.entry.actor_kind = KindName::new("bloomery.piano");
        let elevated_bundle = BloomBundle::play_only(elevated_manifest, elevated_wasm);
        let elevated_report = inspect_bloom(&elevated_bundle).expect("inspect elevated bundle");
        assert!(elevated_report.has_elevated_capabilities, "aether.tools dependency must remain Elevated");
    }

    #[test]
    fn static_inspector_classifies_audio_root_as_standard_capability() {
        let section = declared_bytes("bloomery.neon_pong", &["aether.render", "aether.audio", "bloomery.stage.bus"]);
        let wasm = build_synthetic_guest_wasm(Some(&section), None);

        let (_, caps) = inspect_wasm(&wasm).expect("valid synthetic audio guest");
        let audio = caps.iter().find(|cap| cap.root_kind == KindName::new("aether.audio"));
        let audio = audio.expect("audio capability extracted from aethereal.declared");
        assert_eq!(audio.tier, CapabilityTier::Standard);
        assert_eq!(audio.label.as_str(), "Audio playback & synthesis");

        let bundle = BloomBundle::play_only(sample_manifest(BundleMode::PlayOnly), wasm);
        let report = inspect_bloom(&bundle).expect("inspect audio bundle");
        assert!(!report.has_elevated_capabilities);
    }

    #[test]
    fn static_inspector_keeps_audio_and_window_export_guest_strictly_standard() {
        // Catches regressions where an audio app using BounceAudio + SaveFile (no aether.files) is flagged Elevated.
        let section = declared_bytes("bloomery.neon_pong", &["aether.render", "aether.audio", "aether.window"]);
        let wasm = build_synthetic_guest_wasm(Some(&section), None);

        let bundle = BloomBundle::play_only(sample_manifest(BundleMode::PlayOnly), wasm);
        let report = inspect_bloom(&bundle).expect("inspect standard audio export bundle");
        assert!(!report.has_elevated_capabilities, "audio + window export guest must stay Standard tier");
        assert!(report.capabilities.iter().all(|cap| cap.tier == CapabilityTier::Standard));
    }

    #[test]
    fn static_inspector_refuses_missing_export_missing_section_and_wrong_entry_actor() {
        let section = declared_bytes("bloomery.other_actor", &["aether.render"]);
        let wrong_entry = build_synthetic_guest_wasm(Some(&section), None);
        let bundle = BloomBundle::play_only(sample_manifest(BundleMode::PlayOnly), wrong_entry);
        assert_eq!(
            inspect_bloom(&bundle),
            Err(InspectError::MissingEntryActor { expected: KindName::new("bloomery.neon_pong") })
        );

        let missing_export = build_synthetic_guest_wasm(Some(&section), Some("aethereal_begin"));
        assert_eq!(inspect_wasm(&missing_export), Err(InspectError::MissingExport("aethereal_begin")));

        let no_section = build_synthetic_guest_wasm(None, None);
        assert_eq!(inspect_wasm(&no_section), Err(InspectError::MissingDeclaredSection));
    }

    #[test]
    fn static_inspector_refuses_a_guest_of_another_abi() {
        // Catches a stale bundle passing review and failing only as its host runs it, and a module that also lacks an
        // export the ABI has since gained reported by that export and not by its age.
        let section = declared_bytes("bloomery.neon_pong", &["aether.render"]);
        let host = GUEST_ABI_HASH;
        let inspected = |abi: Option<&[u8]>, omit_export| {
            inspect_wasm(&build_guest_wasm_of_abi(abi, Some(&section), omit_export)).err()
        };

        let stale = (!host).to_le_bytes();
        assert_eq!(inspected(None, None), Some(InspectError::AbiMismatch { guest: None, host }));
        assert_eq!(inspected(Some(&stale), None), Some(InspectError::AbiMismatch { guest: Some(!host), host }));
        assert_eq!(inspected(Some(&stale[..7]), None), Some(InspectError::AbiMismatch { guest: None, host }));
        assert_eq!(
            inspected(Some(&stale), Some("aethereal_reread")),
            Some(InspectError::AbiMismatch { guest: Some(!host), host })
        );
    }
}

#[cfg(feature = "fs")]
#[allow(clippy::disallowed_methods, reason = "host filesystem round-trip test outside actor turns")]
mod fs_tests {
    use super::*;
    use crate::fs::{
        BLOOM_TOML_NAME, pack_directory, parse_bloom_toml, read_bloom_file, render_bloom_toml, unpack_to_directory,
        write_bloom_file,
    };
    use alloc::format;
    use std::env;
    use std::fs;
    use std::path::Path;
    use std::process;

    #[test]
    fn bloom_toml_and_directory_pack_unpack_round_trip() {
        let manifest = sample_manifest(BundleMode::Hybrid);
        let rendered = render_bloom_toml(&manifest);
        let parsed = parse_bloom_toml(&rendered).expect("parse rendered bloom.toml");
        assert_eq!(parsed, manifest);

        let root = env::temp_dir().join(format!("bloom-bundle-test-{}", process::id()));
        let src_dir = root.join("src_proj");
        let dst_dir = root.join("dst_proj");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(src_dir.join("src")).expect("create src");
        fs::create_dir_all(src_dir.join("target")).expect("create target");
        fs::write(src_dir.join(BLOOM_TOML_NAME), &rendered).expect("write bloom.toml");
        fs::write(src_dir.join("Cargo.toml"), "[package]\nname = \"neon-pong\"\n").expect("write Cargo.toml");
        fs::write(src_dir.join("src/lib.rs"), "pub fn main_game() {}\n").expect("write lib.rs");
        fs::write(src_dir.join("target/ignored.o"), b"skip me").expect("write ignored target");
        fs::write(src_dir.join("old.bloom"), b"skip previous bundle").expect("write ignored bloom");

        let fake_wasm = b"\0asm\x01\0\0\0".to_vec();
        let bundle = pack_directory(&src_dir, Some(fake_wasm), None).expect("pack directory");
        let source = bundle.source.as_ref().expect("hybrid carries source");
        assert!(source.entries.contains_key(&TreePath::parse("Cargo.toml").expect("path")));
        assert!(source.entries.contains_key(&TreePath::parse("src/lib.rs").expect("path")));
        assert!(!source.entries.keys().any(|path| path.as_str().contains("target")));
        assert!(
            !source
                .entries
                .keys()
                .any(|path| Path::new(path.as_str()).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("bloom")))
        );

        let out_file = root.join("neon-pong.bloom");
        let written_bytes = write_bloom_file(&bundle, &out_file).expect("write .bloom");
        assert!(written_bytes > MAGIC.len());
        let reread = read_bloom_file(&out_file).expect("read .bloom");
        assert_eq!(reread, bundle);

        unpack_to_directory(&reread, &dst_dir).expect("materialize .bloom");
        assert!(dst_dir.join("Cargo.toml").exists());
        assert!(dst_dir.join("src/lib.rs").exists());
        assert!(dst_dir.join(BLOOM_TOML_NAME).exists());

        let _ = fs::remove_dir_all(&root);
    }
}

#[test]
fn bloom_bundle_round_trips_trees_containing_branch_links_in_slim_and_materialized_modes() {
    // Catches .bloom packing, unpacking, or inspection breaking when a project source archive preserves Node::Link
    // metadata (slim mode) or materializes linked files (self-contained mode).
    use aethereal_bloomery_journal::{Blob, Symbol};
    use aethereal_bloomery_tree::archive::{ArchiveLinks, export_archive, export_archive_with_links, import_archive};
    use aethereal_bloomery_tree::{
        BlobWrite, BranchLink, LinkTarget, MemoryStore, Node, Tree, TreeWrite, put_link, write,
    };

    let mut store = MemoryStore::new();
    let empty = store.write_tree(&Tree::empty()).expect("empty tree");
    let head = Symbol::new("project/character-atelier");
    let mesh = store.write_blob(&Blob(vec![0xCD_u8; 2048])).expect("mesh blob");
    let world_rs = store
        .write_blob(&Blob(
            b"pub fn world() {}
"
            .to_vec(),
        ))
        .expect("world blob");

    let upstream_wren = write(&mut store, empty, &TreePath::parse("wren.sculpt").expect("path"), Node::File(mesh))
        .expect("write upstream");
    let link = BranchLink {
        target: LinkTarget::Tree(upstream_wren),
        head,
        source_path: Some(TreePath::parse("exports/wren").expect("path")),
        follow: true,
    };
    let root = write(&mut store, empty, &TreePath::parse("src/lib.rs").expect("path"), Node::File(world_rs))
        .expect("write local");
    let root = put_link(&mut store, root, &TreePath::parse("assets/wren").expect("path"), link).expect("link");

    let slim_archive = export_archive(&store, root).expect("slim export");
    let slim_bundle = BloomBundle {
        manifest: sample_manifest(BundleMode::SourceOnly),
        wasm: None,
        wasm_digest: None,
        source: Some(slim_archive),
    };
    let packed_slim = pack_bloom(&slim_bundle).expect("pack slim .bloom");
    let unpacked_slim = unpack_bloom(&packed_slim, DEFAULT_MAX_BLOOM_BYTES).expect("unpack slim .bloom");
    assert_eq!(unpacked_slim, slim_bundle);

    let mut fresh = MemoryStore::new();
    let reimported = import_archive(unpacked_slim.source.as_ref().expect("source"), &mut fresh).expect("import slim");
    assert_eq!(reimported, root);

    let materialized =
        export_archive_with_links(&store, root, ArchiveLinks::MaterializeLinks).expect("materialized export");
    assert!(materialized.entries.contains_key(&TreePath::parse("assets/wren/wren.sculpt").expect("path")));
    let standalone_bundle = BloomBundle {
        manifest: sample_manifest(BundleMode::SourceOnly),
        wasm: None,
        wasm_digest: None,
        source: Some(materialized),
    };
    let packed_standalone = pack_bloom(&standalone_bundle).expect("pack standalone .bloom");
    let unpacked_standalone =
        unpack_bloom(&packed_standalone, DEFAULT_MAX_BLOOM_BYTES).expect("unpack standalone .bloom");
    assert_eq!(unpacked_standalone, standalone_bundle);
}

#[test]
fn manifest_viewers_validate_and_collect_non_stage_kinds() {
    // Catches invalid viewer labels/matchers, duplicate viewer kinds, or missing helper_kinds in non_stage_kinds.
    use crate::{BloomViewerEntry, BloomViewerMatcher};

    let mut manifest = sample_manifest(BundleMode::Hybrid);
    manifest.viewers = vec![
        BloomViewerEntry {
            actor_kind: KindName::new("ichor.viewer.character"),
            label: text!("3D Character"),
            matchers: vec![BloomViewerMatcher::AssetBundle(text!("character"))],
            supports_probe_pin: true,
            helper_kinds: vec![KindName::new("ichor.render.stage"), KindName::new("ichor.performer")],
        },
        BloomViewerEntry {
            actor_kind: KindName::new("ichor.viewer.sculpt"),
            label: text!("3D Sculpt"),
            matchers: vec![
                BloomViewerMatcher::Kind(KindName::new("ichor.mesh.sculpt_contents")),
                BloomViewerMatcher::Extension(text!("sculpt")),
            ],
            supports_probe_pin: true,
            helper_kinds: vec![KindName::new("ichor.render.stage")],
        },
    ];
    assert!(manifest.validate().is_ok());

    let non_stage = manifest.non_stage_kinds();
    assert_eq!(
        non_stage,
        vec![
            KindName::new("ichor.performer"),
            KindName::new("ichor.render.stage"),
            KindName::new("ichor.viewer.character"),
            KindName::new("ichor.viewer.sculpt"),
        ]
    );

    let mut duplicate = manifest.clone();
    duplicate.viewers[1].actor_kind = KindName::new("ichor.viewer.character");
    assert_eq!(duplicate.validate(), Err(ManifestError::DuplicateViewerActorKind));

    let mut empty_matchers = manifest.clone();
    empty_matchers.viewers[0].matchers.clear();
    assert_eq!(empty_matchers.validate(), Err(ManifestError::EmptyViewerMatchers));

    let mut bad_ext = manifest;
    bad_ext.viewers[1].matchers = vec![BloomViewerMatcher::Extension(text!(".SCULPT"))];
    assert_eq!(bad_ext.validate(), Err(ManifestError::InvalidViewerMatcher));
}

#[cfg(feature = "fs")]
#[test]
fn bloom_toml_viewers_round_trip() {
    // Catches bloom.toml [[viewers]] parse/render drift for kind, asset_bundle, extension, and helper_kinds fields.
    use crate::fs::{parse_bloom_toml, render_bloom_toml};
    use crate::{BloomViewerEntry, BloomViewerMatcher};

    let mut manifest = sample_manifest(BundleMode::Hybrid);
    manifest.viewers = vec![BloomViewerEntry {
        actor_kind: KindName::new("ichor.viewer.character"),
        label: text!("3D Model"),
        matchers: vec![
            BloomViewerMatcher::AssetBundle(text!("character")),
            BloomViewerMatcher::Kind(KindName::new("ichor.mesh.sculpt_contents")),
            BloomViewerMatcher::Extension(text!("sculpt")),
        ],
        supports_probe_pin: true,
        helper_kinds: vec![KindName::new("ichor.render.stage"), KindName::new("ichor.performer")],
    }];

    let rendered = render_bloom_toml(&manifest);
    let parsed = parse_bloom_toml(&rendered).expect("rendered bloom.toml parses cleanly");
    assert_eq!(parsed, manifest);
}

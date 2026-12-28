//! Off-turn blocking actors for reading, validating, preparing journal batches, and exporting `.bloom` files
//! (ADR-0072).

#![allow(clippy::disallowed_methods, reason = "blocking bundle I/O actors run on host worker threads")]

use crate::runtime::Platform;
use crate::runtime::release::{
    bundled_backdrop_wasm, bundled_pong_wasm, bundled_sandbox_wasm, bundled_scratchpad_wasm, bundled_shell_wasm,
};
use aethereal_actor::{Anywhere, BlockingTurn, Bytes, Fault, actor};
use aethereal_bloomery_bundle::fs::{pack_directory, read_bloom_file, write_bloom_file};
use aethereal_bloomery_bundle::{
    BloomBundle, BloomEntry, BloomLayer, BloomManifest, BloomVersion, CURRENT_FORMAT_VERSION, ExportBloom,
    ExportBloomOutcome,
};
use aethereal_bloomery_bundle::{BloomInspection, BundleMode, inspect_bloom};
use aethereal_bloomery_journal::{Batch, Blob, Cause, Head, HeadRef, ProjectId};
use aethereal_bloomery_tree::MemoryStore;
use aethereal_bloomery_tree::archive::import_archive;
use aethereal_bloomery_tree::{Commit, CommitWrite, LandedBlob, LandedHistory, land_tree_and_commits};
use aethereal_bloomery_views::{StagePinLayer, StagePinned};
use aethereal_data::{Bound, KindName, Plain, Str, text, to_bytes};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

/// Configuration for [`BundleInspector`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.inspector_config")]
pub struct BundleInspectorConfig;

/// Request sent to [`BundleInspector`] to statically inspect a `.bloom` file.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.inspect_file")]
pub struct InspectFile {
    pub path: Str,
}

/// Answer returned by [`BundleInspector`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.inspected_file")]
#[allow(clippy::large_enum_variant, reason = "one-shot off-turn job reply carrying full inspection report")]
pub enum InspectedFile {
    Ok(BloomInspection),
    Failed(Str),
}

/// Keyed blocking child that reads and statically audits a `.bloom` file off the step thread.
#[derive(Debug, Default, Plain)]
#[kind(name = "bloomery.bundle.inspector")]
pub struct BundleInspector;

#[actor(blocking, parent = Anywhere, key = u64)]
impl BundleInspector {
    fn begin(_: BundleInspectorConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn inspect(&mut self, req: InspectFile, turn: &mut BlockingTurn<'_, Self>) -> Result<InspectedFile, Fault> {
        let outcome = match read_bloom_file(Path::new(req.path.as_str())) {
            Ok(bundle) => match inspect_bloom(&bundle) {
                Ok(report) => InspectedFile::Ok(report),
                Err(why) => InspectedFile::Failed(text!("{why}")),
            },
            Err(why) => InspectedFile::Failed(text!("{why}")),
        };
        turn.close();

        Ok(outcome)
    }
}

/// Configuration for [`BundleLoader`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.loader_config")]
pub struct BundleLoaderConfig;

/// Request sent to [`BundleLoader`] to unpack, validate, and stage a `.bloom` file's `.wasm` and source commit batch.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.load_file")]
pub struct LoadFile {
    pub path: Str,
    pub stage: ProjectId,
}

/// Prepared `.bloom` import payload produced off-turn by [`BundleLoader`].
#[derive(Debug, Bound)]
#[kind(name = "bloomery.bundle.loaded_file")]
#[allow(clippy::large_enum_variant, reason = "one-shot off-turn job reply carrying loaded bundle payload")]
pub enum LoadedFile {
    Ready {
        inspection: BloomInspection,
        wasm: Option<Bytes>,
        branch: Option<HeadRef>,
        blobs: Vec<Bytes>,
        batch: Option<Bytes>,
    },
    Failed(Str),
}

/// Keyed blocking child that unpacks, audits, and prepares journal commits for a `.bloom` bundle off-turn.
#[derive(Debug, Default, Plain)]
#[kind(name = "bloomery.bundle.loader")]
pub struct BundleLoader;

#[actor(blocking, parent = Anywhere, key = u64)]
impl BundleLoader {
    fn begin(_: BundleLoaderConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn load(&mut self, req: LoadFile, turn: &mut BlockingTurn<'_, Self>) -> Result<LoadedFile, Fault> {
        let result = prepare_import(Path::new(req.path.as_str()), req.stage, turn);
        turn.close();

        Ok(result)
    }
}

/// Reads, statically audits, and prepares engine blobs + journal branch batch for `path`.
fn prepare_import(path: &Path, stage: ProjectId, turn: &mut BlockingTurn<'_, BundleLoader>) -> LoadedFile {
    let bundle = match read_bloom_file(path) {
        Ok(bundle) => bundle,
        Err(why) => return LoadedFile::Failed(text!("{why}")),
    };
    let inspection = match inspect_bloom(&bundle) {
        Ok(report) => report,
        Err(why) => return LoadedFile::Failed(text!("{why}")),
    };

    let mut batch_value = Batch::new();
    let mut has_batch_events = false;

    let wasm = match bundle.wasm {
        Some(bytes) => {
            let wasm_ref = match batch_value.stage(&Blob(bytes.clone())) {
                Ok(reference) => reference,
                Err(why) => return LoadedFile::Failed(text!("failed to stage imported .wasm artifact: {why}")),
            };
            let persisted_pin = StagePinned {
                stage,
                kind: inspection.manifest.entry.actor_kind.clone(),
                layer: match inspection.manifest.entry.layer {
                    BloomLayer::Back => StagePinLayer::Back,
                    BloomLayer::Board => StagePinLayer::Board,
                    BloomLayer::Top => StagePinLayer::Top,
                },
                at: None,
                modules: vec![wasm_ref],
            };
            if let Err(why) = batch_value.event(&persisted_pin, Cause::Seed) {
                return LoadedFile::Failed(text!("failed to stage imported StagePinned event: {why}"));
            }
            has_batch_events = true;
            match turn.put(bytes) {
                Ok(blob) => Some(blob),
                Err(_) => return LoadedFile::Failed(text!("engine had no room to store bundle .wasm bytes")),
            }
        }
        None => None,
    };

    let (branch, blobs) = match &bundle.source {
        Some(tree) => {
            let head_ref = HeadRef::Project(stage);
            let symbol = match head_ref.to_symbol() {
                Ok(symbol) => symbol,
                Err(why) => return LoadedFile::Failed(text!("invalid project branch '{head_ref}': {why}")),
            };
            let mut store = MemoryStore::new();
            let root_tree = match import_archive(tree, &mut store) {
                Ok(root) => root,
                Err(why) => return LoadedFile::Failed(text!("failed to import bundle source tree: {why}")),
            };
            let commit_value = Commit {
                tree: root_tree,
                parents: Vec::new(),
                message: text!("import .bloom project {} v{}", bundle.manifest.id, bundle.manifest.version),
                author: (!bundle.manifest.author.is_empty()).then(|| bundle.manifest.author.clone()),
            };
            let commit = match store.write_commit(&commit_value) {
                Ok(commit) => commit,
                Err(why) => return LoadedFile::Failed(text!("failed to write import commit: {why}")),
            };
            let LandedHistory { blobs: landed, .. } = match land_tree_and_commits(&store, commit, &mut batch_value) {
                Ok(history) => history,
                Err(why) => return LoadedFile::Failed(text!("failed to land imported tree: {why}")),
            };
            let head = Head::<Commit>::new(symbol);
            if let Err(why) = batch_value.event(&head.move_to(commit).into_event(), Cause::Seed) {
                return LoadedFile::Failed(text!("failed to stage branch head move: {why}"));
            }
            has_batch_events = true;
            let mut staged = Vec::with_capacity(landed.len());
            for LandedBlob { bytes, .. } in landed {
                let Ok(payload) = turn.put(bytes) else {
                    return LoadedFile::Failed(text!("engine had no room to store imported source blob"));
                };
                staged.push(payload);
            }
            (Some(head_ref), staged)
        }
        None => (None, Vec::new()),
    };

    let batch = if has_batch_events {
        let encoded_batch = match to_bytes(&batch_value) {
            Ok(bytes) => bytes,
            Err(why) => return LoadedFile::Failed(text!("failed to encode journal batch: {why}")),
        };
        let Ok(batch_blob) = turn.put(encoded_batch) else {
            return LoadedFile::Failed(text!("engine had no room to store journal batch"));
        };
        Some(batch_blob)
    } else {
        None
    };

    LoadedFile::Ready { inspection, wasm, branch, blobs, batch }
}

/// Configuration for [`BundleExporter`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.exporter_config")]
pub struct BundleExporterConfig;

/// Answer returned by [`BundleExporter`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.bundle.exported_file")]
pub enum ExportedFile {
    Ok(ExportBloomOutcome),
    Failed(Str),
}

/// Keyed blocking child that packs and writes a `.bloom` file off the step thread.
#[derive(Debug, Default, Plain)]
#[kind(name = "bloomery.bundle.exporter")]
pub struct BundleExporter;

#[actor(blocking, parent = Anywhere, key = u64)]
impl BundleExporter {
    fn begin(_: BundleExporterConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn export(&mut self, req: ExportBloom, turn: &mut BlockingTurn<'_, Self>) -> Result<ExportedFile, Fault> {
        let outcome = run_export(&req);
        turn.close();

        Ok(outcome)
    }
}

/// Resolves a built-in screen's compiled `.wasm` bytes when compiled with `bundled`.
pub fn builtin_screen_wasm(name: &str) -> Option<&'static [u8]> {
    match name {
        "pong" => bundled_pong_wasm(),
        "sandbox" => bundled_sandbox_wasm(),
        "scratchpad" => bundled_scratchpad_wasm(),
        "void" | "backdrop" => bundled_backdrop_wasm(),
        "desk" => bundled_shell_wasm(),
        _ => None,
    }
}

/// Packs and writes a `.bloom` bundle from `req`, statically verifying any embedded `.wasm` before writing.
fn run_export(req: &ExportBloom) -> ExportedFile {
    let mode_override = match &req.mode {
        Some(raw) => match BundleMode::parse(raw.as_str()) {
            Ok(mode) => Some(mode),
            Err(why) => return ExportedFile::Failed(text!("{why}")),
        },
        None => None,
    };

    let wasm = if let Some(wasm_path) = &req.wasm_path {
        match fs::read(wasm_path.as_str()) {
            Ok(bytes) => Some(bytes),
            Err(why) => return ExportedFile::Failed(text!("could not read wasm '{}': {why}", wasm_path)),
        }
    } else if let Some(builtin) = &req.builtin_screen {
        match builtin_screen_wasm(builtin.as_str()) {
            Some(bytes) => Some(bytes.to_vec()),
            None => {
                return ExportedFile::Failed(text!(
                    "built-in screen '{}' is unknown or Bloomery was built without the 'bundled' feature",
                    builtin
                ));
            }
        }
    } else {
        None
    };

    let bundle = if req.project_dir.as_str().trim().is_empty() {
        let Some(builtin) = req.builtin_screen.as_ref() else {
            return ExportedFile::Failed(text!(
                "export requires either a project directory (with bloom.toml) or a built-in screen name"
            ));
        };
        let Some(manifest) = builtin_screen_manifest(builtin.as_str()) else {
            return ExportedFile::Failed(text!("unknown built-in screen '{}'", builtin));
        };
        if matches!(mode_override, Some(BundleMode::SourceOnly | BundleMode::Hybrid)) {
            return ExportedFile::Failed(text!(
                "hybrid/source-only export requires a project directory containing bloom.toml"
            ));
        }
        let Some(wasm_bytes) = wasm else {
            return ExportedFile::Failed(text!("play-only export requires a compiled .wasm module"));
        };
        BloomBundle::play_only(manifest, wasm_bytes)
    } else {
        match pack_directory(Path::new(req.project_dir.as_str()), wasm, mode_override) {
            Ok(bundle) => bundle,
            Err(why) => return ExportedFile::Failed(text!("{why}")),
        }
    };
    let report = match inspect_bloom(&bundle) {
        Ok(report) => report,
        Err(why) => return ExportedFile::Failed(text!("refused to export invalid bundle: {why}")),
    };
    let destination = resolve_export_path(req.output_path.as_str());
    if let Some(parent) = destination.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        if let Err(why) = fs::create_dir_all(parent) {
            return ExportedFile::Failed(text!("could not create export directory '{}': {why}", parent.display()));
        }
    }
    let written = match write_bloom_file(&bundle, &destination) {
        Ok(bytes) => bytes,
        Err(why) => return ExportedFile::Failed(text!("{why}")),
    };

    ExportedFile::Ok(ExportBloomOutcome {
        path: Str::copy_str(&destination.to_string_lossy()),
        compressed_bytes: u64::try_from(written).unwrap_or(u64::MAX),
        mode: report.manifest.mode,
        wasm_bytes: report.wasm_bytes,
        source_file_count: report.source_file_count,
    })
}

/// Synthesizes a valid Play-Only [`BloomManifest`] for one of Bloomery's built-in bundled screens.
pub fn builtin_screen_manifest(name: &str) -> Option<BloomManifest> {
    let (id, title, pin, kind, layer) = match name {
        "pong" => ("pong", "Pong", "pong", "bloomery.pong", BloomLayer::Board),
        "sandbox" => ("sandbox", "Particle Sandbox", "sandbox", "bloomery.sandbox", BloomLayer::Board),
        "scratchpad" => ("scratchpad", "Scratchpad", "scratchpad", "bloomery.scratchpad", BloomLayer::Board),
        "void" | "backdrop" => ("void", "Void Backdrop", "void", "bloomery.void_backdrop", BloomLayer::Back),
        "desk" => ("desk", "Studio Desk", "desk", "bloomery.desk", BloomLayer::Top),
        _ => return None,
    };
    Some(BloomManifest {
        format_version: CURRENT_FORMAT_VERSION,
        id: Str::copy_str(id),
        title: Str::copy_str(title),
        version: BloomVersion { major: 0, minor: 1, patch: 0 },
        author: text!("Bloomery"),
        description: text!("Exported from Bloomery built-in screen"),
        mode: BundleMode::PlayOnly,
        min_bloomery_version: BloomVersion { major: 0, minor: 1, patch: 0 },
        entry: BloomEntry { pin_name: Str::copy_str(pin), actor_kind: KindName::parse(kind)?, layer },
        crate_dir: text!("."),
        thumbnail_svg: None,
    })
}

/// Resolves an export destination path: bare filenames land inside Bloomery's `exports/` data directory.
fn resolve_export_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let candidate = PathBuf::from(trimmed);
    if candidate.is_absolute() || candidate.components().count() > 1 {
        return candidate;
    }
    let file_name = if trimmed.is_empty() {
        "project.bloom"
    } else {
        trimmed
    };
    Platform::CURRENT
        .data_directory(|var| env::var_os(var))
        .map_or_else(|| PathBuf::from(file_name), |base| base.join("exports").join(file_name))
}

/// Default output directory for standalone sample `.bloom` bundles (`bloomery pack-samples`).
pub fn default_samples_dir() -> PathBuf {
    Platform::CURRENT
        .data_directory(|var| env::var_os(var))
        .map_or_else(|| PathBuf::from("samples"), |base| base.join("samples"))
}

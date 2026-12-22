//! Off-turn blocking actors for reading, validating, preparing journal batches, and exporting `.bloom` files
//! (ADR-0072).

#![allow(clippy::disallowed_methods, reason = "blocking bundle I/O actors run on host worker threads")]

use super::types::{ExportBloom, ExportBloomOutcome};
use crate::runtime::release::{
    bundled_backdrop_wasm, bundled_pong_wasm, bundled_sandbox_wasm, bundled_scratchpad_wasm, bundled_shell_wasm,
};
use aethereal_actor::{Anywhere, BlockingTurn, Bytes, Fault, actor};
use aethereal_bloomery_bundle::fs::{pack_directory, read_bloom_file, write_bloom_file};
use aethereal_bloomery_bundle::{BloomInspection, BundleMode, inspect_bloom};
use aethereal_bloomery_journal::{Batch, Cause, Head, Symbol};
use aethereal_bloomery_tree::MemoryStore;
use aethereal_bloomery_tree::archive::import_archive;
use aethereal_bloomery_tree::{Commit, CommitWrite, LandedBlob, LandedHistory, land_tree_and_commits};
use aethereal_data::{Bound, Plain, Str, text, to_bytes};
use std::fs;
use std::path::Path;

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
}

/// Prepared `.bloom` import payload produced off-turn by [`BundleLoader`].
#[derive(Debug, Bound)]
#[kind(name = "bloomery.bundle.loaded_file")]
#[allow(clippy::large_enum_variant, reason = "one-shot off-turn job reply carrying loaded bundle payload")]
pub enum LoadedFile {
    Ready { inspection: BloomInspection, wasm: Option<Bytes>, branch: Str, blobs: Vec<Bytes>, batch: Option<Bytes> },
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
        let result = prepare_import(Path::new(req.path.as_str()), turn);
        turn.close();

        Ok(result)
    }
}

/// Reads, statically audits, and prepares engine blobs + journal branch batch for `path`.
fn prepare_import(path: &Path, turn: &mut BlockingTurn<'_, BundleLoader>) -> LoadedFile {
    let bundle = match read_bloom_file(path) {
        Ok(bundle) => bundle,
        Err(why) => return LoadedFile::Failed(text!("{why}")),
    };
    let inspection = match inspect_bloom(&bundle) {
        Ok(report) => report,
        Err(why) => return LoadedFile::Failed(text!("{why}")),
    };

    let wasm = match bundle.wasm {
        Some(bytes) => match turn.put(bytes) {
            Ok(blob) => Some(blob),
            Err(_) => return LoadedFile::Failed(text!("engine had no room to store bundle .wasm bytes")),
        },
        None => None,
    };

    let (branch, blobs, batch) = match &bundle.source {
        Some(tree) => {
            let branch_name = format!("project/{}", bundle.manifest.id);
            let symbol = match Symbol::parse(&branch_name) {
                Ok(symbol) => symbol,
                Err(why) => return LoadedFile::Failed(text!("invalid project branch '{branch_name}': {why}")),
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
            let mut batch_value = Batch::new();
            let LandedHistory { blobs: landed, .. } = match land_tree_and_commits(&store, commit, &mut batch_value) {
                Ok(history) => history,
                Err(why) => return LoadedFile::Failed(text!("failed to land imported tree: {why}")),
            };
            let head = Head::<Commit>::new(symbol);
            if let Err(why) = batch_value.event(&head.move_to(commit).into_event(), Cause::Seed) {
                return LoadedFile::Failed(text!("failed to stage branch head move: {why}"));
            }
            let mut staged = Vec::with_capacity(landed.len());
            for LandedBlob { bytes, .. } in landed {
                let Ok(payload) = turn.put(bytes) else {
                    return LoadedFile::Failed(text!("engine had no room to store imported source blob"));
                };
                staged.push(payload);
            }
            let encoded_batch = match to_bytes(&batch_value) {
                Ok(bytes) => bytes,
                Err(why) => return LoadedFile::Failed(text!("failed to encode journal batch: {why}")),
            };
            let Ok(batch_blob) = turn.put(encoded_batch) else {
                return LoadedFile::Failed(text!("engine had no room to store journal batch"));
            };
            (Str::copy_str(&branch_name), staged, Some(batch_blob))
        }
        None => (Str::empty(), Vec::new(), None),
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

    let bundle = match pack_directory(Path::new(req.project_dir.as_str()), wasm, mode_override) {
        Ok(bundle) => bundle,
        Err(why) => return ExportedFile::Failed(text!("{why}")),
    };
    let report = match inspect_bloom(&bundle) {
        Ok(report) => report,
        Err(why) => return ExportedFile::Failed(text!("refused to export invalid bundle: {why}")),
    };
    let written = match write_bloom_file(&bundle, Path::new(req.output_path.as_str())) {
        Ok(bytes) => bytes,
        Err(why) => return ExportedFile::Failed(text!("{why}")),
    };

    ExportedFile::Ok(ExportBloomOutcome {
        path: req.output_path.clone(),
        compressed_bytes: u64::try_from(written).unwrap_or(u64::MAX),
        mode: report.manifest.mode,
        wasm_bytes: report.wasm_bytes,
        source_file_count: report.source_file_count,
    })
}

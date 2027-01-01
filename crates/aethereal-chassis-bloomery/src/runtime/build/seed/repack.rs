//! Incremental self-repacking of stale Sabi base bundles (`bloomery-studio-base.bundle.gz`) using Bloomery's own
//! embedded `Wasi` root and Sabi `analyse.wasm` + `emit.wasm` toolchain (ADR-0071).
//!
//! [`BaseRepacker`] runs as a blocking child of [`SabiSeed`](super::SabiSeed) (ADR-0072): all disk reads, snapshot
//! hashing, `WRB1` bundle encoding/gzip, and atomic file renames run off the step thread, while each `analyse.wasm`
//! and `emit.wasm` invocation executes through [`Wasi`] (reusing Wasmtime's `.cwasm` cache and worker pool).

#![allow(
    clippy::disallowed_methods,
    reason = "BaseRepacker is a blocking actor whose turns run off the step thread and read/write local bundle files"
)]

use super::SabiSeed;
use super::abi::HOST_ABI;
use super::freshness::{BaseFreshness, check_base_freshness, crate_digest, load_sidecar, sidecar_path};
use super::source::{SeedSource, gzip_bytes, load_bundle_file, load_programs, load_sysroot_for_compile};
use aethereal_actor::{Answered, BlockingTurn, Bytes, Fault, Held, Level, Reply, actor, path};
use aethereal_bloomery_build::BuildDriverSettings;
use aethereal_bloomery_build::repack::{
    BuildScriptOutputs, RepackCrate, RepackDecision, RepackPlan, RepackRecipe, RepackRefusal, WorkspaceCheck,
    build_compile_library_set, crate_options, plan_repack,
};
use aethereal_bloomery_build::sabi::{
    Analysed, Emitted, SabiStore, accept, analyse_input, frame_sources, from_sabi, library_set, one_library,
    read_analysed, read_emitted, render as render_diagnostics, to_sabi,
};
use aethereal_bloomery_build::sidecar::{BaseSidecar, SidecarAbi, SidecarRecipe, parse_lock_packages, render_sidecar};
use aethereal_bloomery_tree::MemoryStore;
use aethereal_bloomery_tree::archive::{ArchiveEntry, default_workspace_filter, import_archive, snapshot_directory};
use aethereal_data::{Bound, Digest, Plain, Str, text};
use aethereal_wasi::{RunWasi, StoreEntry, Wasi, WasiRan};
use sabi_contracts::{
    AnalyseResult, Blob as SabiBlob, EmitResult, Kind as _, Library, LibraryCode, LibrarySet, Ref as SabiRef,
    SourceTree, unframe,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process;

/// Maximum concurrent `emit.wasm` codegen unit runs per crate during incremental self-repack.
const MAX_CONCURRENT_EMITS: usize = 4;

/// Configuration for [`BaseRepacker`]: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.repacker_config")]
pub struct BaseRepackerConfig;

/// Asks [`BaseRepacker`] to check freshness and incrementally self-repack `bundle_path` from `source_dir` when needed.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.run_repack")]
pub struct RunBaseRepack {
    /// Configured seed source (providing the Sabi toolchain and sysroot).
    pub source: SeedSource,
    /// Path to the on-disk `WRB1` libraries bundle (`bloomery-studio-base.bundle.gz`).
    pub bundle_path: Str,
    /// Local workspace root directory (`--boot.source-dir` or `--sabi.source-dir`).
    pub source_dir: Str,
}

/// Live crate-level progress sent from [`BaseRepacker`] to [`SabiSeed`] so `BootSplash` stays truthful.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.repack_progress")]
pub struct BaseRepackProgress {
    /// How many dirty crates have already finished compiling.
    pub completed: u32,
    /// Total dirty crates in the incremental repack plan.
    pub total: u32,
    /// Rustc crate name currently compiling.
    pub current_crate: Str,
}

/// Outcome of an incremental base-bundle self-repack attempt.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.repack_outcome")]
pub enum BaseRepackOutcome {
    /// The existing bundle and sidecar already match the host ABI and live workspace sources.
    UpToDate,
    /// Only the dirty workspace crates were recompiled and both the bundle and sidecar were replaced atomically.
    Repacked {
        /// Number of workspace crates recompiled.
        crates_rebuilt: u32,
    },
    /// Incremental self-repack cannot safely cover the change; a full `cargo xtask pack-sabi-base` is required.
    Refused {
        /// Whether the existing bundle also has a guest ABI mismatch with this binary.
        abi_mismatch: bool,
        /// Typed refusal cause.
        refusal: RepackRefusal,
        /// Actionable diagnostic naming the triggering crate(s) and `cargo xtask pack-sabi-base`.
        detail: Str,
    },
    /// Self-repack attempted compilation or I/O and encountered an error.
    Failed {
        /// Whether the existing bundle also has a guest ABI mismatch with this binary.
        abi_mismatch: bool,
        /// Error detail (including rendered rustc diagnostics when analysis failed).
        detail: Str,
    },
}

/// Ask context identifying an in-flight `RunWasi` call during self-repack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.repack_wasi")]
pub enum RepackWasiContext {
    Analyse { crate_index: u32 },
    Emit { crate_index: u32, unit_index: u32 },
}

/// Active compilation phase for the crate at `ActiveRepack::crate_index`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.sabi_seed.repack_crate_phase")]
enum CratePhase {
    #[default]
    Idle,
    Analysing {
        source_tree: Digest,
        input: Digest,
    },
    Emitting {
        source_tree: Digest,
        metadata: Digest,
        units: Vec<Digest>,
        waiting_units: VecDeque<u32>,
        running_units: BTreeSet<u32>,
        objects: BTreeMap<u32, Digest>,
    },
}

/// State held while [`BaseRepacker`] compiles the dirty closure through [`Wasi`].
#[derive(Bound)]
#[kind(name = "bloomery.sabi_seed.repack_active")]
struct ActiveRepack {
    waiter: Held<BaseRepackOutcome>,
    bundle_path: Str,
    source_dir: Str,
    was_gzipped: bool,
    abi_mismatch: bool,
    plan: RepackPlan,
    sidecar_crates: BTreeMap<Str, Str>,
    recipe: RepackRecipe,
    analyse_module: Bytes,
    emit_module: Bytes,
    sysroot_set: Digest,
    existing_set: Digest,
    store: SabiStore,
    handles: BTreeMap<Digest, Bytes>,
    existing_source_trees: BTreeMap<Str, Digest>,
    recompiled_sets: BTreeMap<Str, Digest>,
    new_artifacts: BTreeSet<Digest>,
    crate_index: u32,
    phase: CratePhase,
}

/// Lifecycle of [`BaseRepacker`].
#[derive(Default, Bound)]
#[kind(name = "bloomery.sabi_seed.repack_state")]
enum RepackState {
    #[default]
    Idle,
    Active(Box<ActiveRepack>),
}

/// Blocking child of [`SabiSeed`] that incrementally recompiles stale workspace `wasm32` libraries inside the
/// configured Sabi base bundle using Bloomery's embedded [`Wasi`] toolchain (ADR-0071, ADR-0072).
#[derive(Bound)]
#[kind(name = "bloomery.sabi_seed.repacker")]
pub struct BaseRepacker {
    state: RepackState,
}

#[actor(blocking, key = u64, parent = SabiSeed, depends(Wasi))]
impl BaseRepacker {
    fn begin(_: BaseRepackerConfig) -> Result<Self, Fault> {
        Ok(Self { state: RepackState::Idle })
    }

    #[request]
    fn run(
        &mut self,
        request: RunBaseRepack,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<Reply<BaseRepackOutcome>, Fault> {
        let bundle_path = Path::new(request.bundle_path.as_str());
        let source_dir = Path::new(request.source_dir.as_str());

        let prepared = match inspect_and_plan(bundle_path, source_dir) {
            Inspected::UpToDate => {
                turn.close();
                return Ok(Reply::Now(BaseRepackOutcome::UpToDate));
            }
            Inspected::Refused { abi_mismatch, refusal, detail } => {
                turn.close();
                return Ok(Reply::Now(BaseRepackOutcome::Refused { abi_mismatch, refusal, detail }));
            }
            Inspected::Ready(planned) => *planned,
        };

        let abi_mismatch = prepared.abi_mismatch;
        let (waiter, later) = turn.hold();
        let active = match load_active_repack(request, prepared, waiter, turn) {
            Ok(active) => active,
            Err((waiter, detail)) => {
                turn.answer(waiter, &BaseRepackOutcome::Failed { abi_mismatch, detail })?;
                turn.close();
                return Ok(Reply::Later(later));
            }
        };

        self.state = RepackState::Active(Box::new(active));
        self.start_current_crate(turn)?;

        Ok(Reply::Later(later))
    }

    #[answer]
    fn wasi_ran(
        &mut self,
        (answered, context): (Answered<WasiRan>, RepackWasiContext),
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        match context {
            RepackWasiContext::Analyse { crate_index } => self.handle_analysed(crate_index, answered, turn),
            RepackWasiContext::Emit { crate_index, unit_index } => {
                self.handle_emitted(crate_index, unit_index, answered, turn)
            }
        }
    }
}

/// Result of inspecting the on-disk bundle, sidecar, and live workspace before loading Sabi programs.
enum Inspected {
    UpToDate,
    Refused { abi_mismatch: bool, refusal: RepackRefusal, detail: Str },
    Ready(Box<PlannedRepack>),
}

/// Validated sidecar and incremental plan ready for compilation.
struct PlannedRepack {
    abi_mismatch: bool,
    plan: RepackPlan,
    sidecar_crates: BTreeMap<Str, Str>,
    recipe: RepackRecipe,
}

/// Inspects `<bundle_path>` + `<bundle_path>.sources.toml` against `source_dir` and computes [`RepackDecision`].
fn inspect_and_plan(bundle_path: &Path, source_dir: &Path) -> Inspected {
    if !bundle_path.is_file() || !source_dir.is_dir() {
        return Inspected::UpToDate;
    }

    let Some(sidecar) = load_sidecar(bundle_path) else {
        return match check_base_freshness(bundle_path, Some(source_dir)) {
            Some(BaseFreshness::AbiMismatch { .. }) => Inspected::Refused {
                abi_mismatch: true,
                refusal: RepackRefusal::MissingRecipe,
                detail: text!("{}", RepackRefusal::MissingRecipe),
            },
            Some(BaseFreshness::Stale { .. }) => Inspected::Refused {
                abi_mismatch: false,
                refusal: RepackRefusal::MissingRecipe,
                detail: text!("{}", RepackRefusal::MissingRecipe),
            },
            Some(BaseFreshness::Fresh | BaseFreshness::MissingAbiMetadata) | None => Inspected::UpToDate,
        };
    };

    let abi_mismatch = sidecar.abi.stamp().is_some_and(|recorded| recorded != HOST_ABI);
    let mut changed_dirs = BTreeSet::new();
    for (rel_dir, recorded) in &sidecar.crates {
        let live = crate_digest(&source_dir.join(rel_dir.as_str()));
        if live.as_deref() != Some(recorded.as_str()) {
            changed_dirs.insert(rel_dir.clone());
        }
    }
    if !abi_mismatch && changed_dirs.is_empty() {
        return Inspected::UpToDate;
    }

    let Some(recipe) = sidecar.recipe.recipe().cloned() else {
        let refusal = RepackRefusal::MissingRecipe;
        return Inspected::Refused { abi_mismatch, detail: text!("{refusal}"), refusal };
    };

    let live_base_manifest_digest = file_digest(&source_dir.join(recipe.base_manifest.as_str())).unwrap_or_default();
    let mut live_manifest_digests = BTreeMap::new();
    for dir in &changed_dirs {
        if let Some(digest) = file_digest(&source_dir.join(dir.as_str()).join("Cargo.toml")) {
            live_manifest_digests.insert(dir.clone(), digest);
        }
    }
    let live_third_party_lock =
        fs::read_to_string(source_dir.join("Cargo.lock")).map(|text| parse_lock_packages(&text)).unwrap_or_default();

    let check = WorkspaceCheck {
        abi_mismatch,
        changed_dirs,
        live_base_manifest_digest,
        live_manifest_digests,
        live_third_party_lock,
    };

    match plan_repack(Some(&recipe), &check) {
        RepackDecision::UpToDate => Inspected::UpToDate,
        RepackDecision::Refused(refusal) => Inspected::Refused { abi_mismatch, detail: text!("{refusal}"), refusal },
        RepackDecision::Repack(plan) => {
            Inspected::Ready(Box::new(PlannedRepack { abi_mismatch, plan, sidecar_crates: sidecar.crates, recipe }))
        }
    }
}

/// Loads Sabi `analyse.wasm` + `emit.wasm`, sysroot metadata, and existing bundle compile metadata into an
/// [`ActiveRepack`] without retaining hundreds of megabytes of untouched `.o` object files in memory.
fn load_active_repack(
    request: RunBaseRepack,
    planned: PlannedRepack,
    waiter: Held<BaseRepackOutcome>,
    turn: &mut BlockingTurn<'_, BaseRepacker>,
) -> Result<ActiveRepack, (Held<BaseRepackOutcome>, Str)> {
    let Some(toolchain_source) = request.source.toolchain.as_ref() else {
        return Err((waiter, text!("cannot self-repack Sabi base bundle: no Sabi toolchain is configured")));
    };
    let Some(base_source) = request.source.base.as_ref() else {
        return Err((waiter, text!("cannot self-repack Sabi base bundle: no Sabi sysroot is configured")));
    };

    let programs = match load_programs(toolchain_source) {
        Ok(programs) => programs,
        Err(detail) => return Err((waiter, detail)),
    };
    let analyse_module = match put_hashed(turn, programs.analyse) {
        Ok(bytes) => bytes,
        Err(detail) => return Err((waiter, detail)),
    };
    let emit_module = match put_hashed(turn, programs.emit) {
        Ok(bytes) => bytes,
        Err(detail) => return Err((waiter, detail)),
    };

    let (sysroot_lib_set, sysroot_meta) = match load_sysroot_for_compile(&base_source.sysroot) {
        Ok(loaded) => loaded,
        Err(detail) => return Err((waiter, detail)),
    };
    let (existing_bundle, was_gzipped) = match load_bundle_file(Path::new(request.bundle_path.as_str())) {
        Ok(loaded) => loaded,
        Err(detail) => return Err((waiter, detail)),
    };
    let existing_lib_set = match existing_bundle.library_set() {
        Ok(set) => set,
        Err(detail) => return Err((waiter, detail)),
    };

    let mut store = SabiStore::default();
    let sysroot_set = match store.put_kind(&sysroot_lib_set) {
        Ok(r) => from_sabi(r.digest()),
        Err(error) => return Err((waiter, text!("sysroot set frames: {error:?}"))),
    };
    for (_, bytes) in sysroot_meta {
        store.put(bytes);
    }

    let existing_set = match store.put_kind(&existing_lib_set) {
        Ok(r) => from_sabi(r.digest()),
        Err(error) => return Err((waiter, text!("existing set frames: {error:?}"))),
    };

    let out_dir_crates: BTreeMap<&str, &str> = planned
        .plan
        .ordered
        .iter()
        .filter_map(|krate| match &krate.build_script {
            BuildScriptOutputs::StagedOutDir(out_dir) => {
                Some((krate.crate_name.as_str(), out_dir.as_str().trim_start_matches('/')))
            }
            BuildScriptOutputs::None => None,
        })
        .collect();

    let mut existing_source_trees = BTreeMap::new();
    for library in &existing_lib_set.libraries {
        let is_proc_macro = matches!(library.code, LibraryCode::ProcMacro { .. });
        let is_dirty = !is_proc_macro && planned.plan.dirty_crate_names.contains(library.crate_name.as_str());

        if !is_dirty {
            let meta_digest = from_sabi(library.metadata.digest());
            if let Some(bytes) = existing_bundle.artifacts.get(&meta_digest) {
                store.put(bytes.clone());
            }
            if let LibraryCode::ProcMacro { program } = library.code {
                let prog_digest = from_sabi(program.digest());
                if let Some(bytes) = existing_bundle.artifacts.get(&prog_digest) {
                    store.put(bytes.clone());
                }
            }
        }

        if let Some(&prefix) = out_dir_crates.get(library.crate_name.as_str())
            && !is_proc_macro
            && let Some(src_ref) = library.source
        {
            let src_digest = from_sabi(src_ref.digest());
            if let Some(src_bytes) = existing_bundle.artifacts.get(&src_digest) {
                store.put(src_bytes.clone());
                existing_source_trees.insert(Str::copy_str(&library.crate_name), src_digest);
                if let Ok(tree) = unframe::<SourceTree>(src_bytes) {
                    let slash_prefix = format!("{prefix}/");
                    for (path, blob_ref) in &tree.files {
                        if path.starts_with(&slash_prefix) {
                            let blob_digest = from_sabi(blob_ref.digest());
                            if let Some(blob_bytes) = existing_bundle.artifacts.get(&blob_digest) {
                                store.put(blob_bytes.clone());
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(ActiveRepack {
        waiter,
        bundle_path: request.bundle_path,
        source_dir: request.source_dir,
        was_gzipped,
        abi_mismatch: planned.abi_mismatch,
        plan: planned.plan,
        sidecar_crates: planned.sidecar_crates,
        recipe: planned.recipe,
        analyse_module,
        emit_module,
        sysroot_set,
        existing_set,
        store,
        handles: BTreeMap::new(),
        existing_source_trees,
        recompiled_sets: BTreeMap::new(),
        new_artifacts: BTreeSet::new(),
        crate_index: 0,
        phase: CratePhase::Idle,
    })
}

impl BaseRepacker {
    /// Starts compiling `active.plan.ordered[active.crate_index]`, or finishes and atomically writes the repacked
    /// bundle once all dirty crates have been compiled.
    fn start_current_crate(&mut self, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        let RepackState::Active(active) = &mut self.state else {
            return Ok(());
        };
        let index = usize::try_from(active.crate_index).unwrap_or(usize::MAX);
        if index >= active.plan.ordered.len() {
            return self.finalize_bundle(turn);
        }

        let krate = active.plan.ordered[index].clone();
        let total = u32::try_from(active.plan.ordered.len()).unwrap_or(u32::MAX);
        let _ = turn.to(turn.parent()).send(&BaseRepackProgress {
            completed: active.crate_index,
            total,
            current_crate: krate.crate_name.clone(),
        });
        turn.log(
            Level::Info,
            format_args!("repacking Sabi base ({}/{total}): analysing `{}`", active.crate_index + 1, krate.crate_name),
        );

        let prepared = prepare_analyse_run(active, &krate, turn);
        let (source_tree, input, run) = match prepared {
            Ok(ready) => ready,
            Err(detail) => return self.fail_active(detail, turn),
        };
        active.phase = CratePhase::Analysing { source_tree, input };
        let crate_index = active.crate_index;
        turn.to(path::<Wasi>(())).ask(&run, &RepackWasiContext::Analyse { crate_index })?;

        Ok(())
    }

    /// Processes an `analyse.wasm` result and dispatches `emit.wasm` runs for its codegen units.
    fn handle_analysed(
        &mut self,
        crate_index: u32,
        answered: Answered<WasiRan>,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let RepackState::Active(active) = &mut self.state else {
            return Ok(());
        };
        if active.crate_index != crate_index {
            return Ok(());
        }
        let CratePhase::Analysing { source_tree, input } = active.phase else {
            return Ok(());
        };
        let krate_name = active
            .plan
            .ordered
            .get(usize::try_from(crate_index).unwrap_or(usize::MAX))
            .map_or_else(Str::empty, |krate| krate.crate_name.clone());

        let WasiOutputFiles { result: result_bytes, staged } =
            match unpack_wasi_answer(&krate_name, "analyse", answered, turn) {
                Ok(ok) => ok,
                Err(detail) => return self.fail_active(detail, turn),
            };
        let closure = match active.store.closure(input) {
            Ok(closure) => closure,
            Err(error) => return self.fail_active(text!("analyse `{krate_name}` closure broken: {error:?}"), turn),
        };
        let output = match accept(AnalyseResult::TAG, result_bytes, staged, &closure) {
            Ok(output) => output,
            Err(detail) => return self.fail_active(text!("analyse `{krate_name}` rejected: {detail}"), turn),
        };
        let (result_digest, result_framed) = output.result;
        active.store.put(result_framed);
        for (digest, bytes) in output.staged {
            active.store.put(bytes);
            active.new_artifacts.insert(digest);
        }

        let analysed = match active
            .store
            .kind::<AnalyseResult>(SabiRef::new(to_sabi(result_digest)))
            .and_then(|res| read_analysed(res, &active.store))
        {
            Ok(analysed) => analysed,
            Err(error) => {
                return self.fail_active(text!("analyse `{krate_name}` result unreadable: {error:?}"), turn);
            }
        };

        let (metadata, units) = match analysed {
            Analysed::Compiled { metadata, units, .. } => {
                let unit_digests: Vec<Digest> = units.into_iter().map(|u| from_sabi(u.digest())).collect();
                (from_sabi(metadata.digest()), unit_digests)
            }
            Analysed::Failed { diagnostics } | Analysed::Stopped { diagnostics } => {
                let rendered = render_diagnostics(&diagnostics);
                return self.fail_active(text!("repacking `{krate_name}` failed during analyse:\n{rendered}"), turn);
            }
        };

        if units.is_empty() {
            return self.finish_current_crate(source_tree, metadata, Vec::new(), turn);
        }

        let waiting_units: VecDeque<u32> = (0..u32::try_from(units.len()).unwrap_or(u32::MAX)).collect();
        active.phase = CratePhase::Emitting {
            source_tree,
            metadata,
            units,
            waiting_units,
            running_units: BTreeSet::new(),
            objects: BTreeMap::new(),
        };
        self.pump_emits(turn)
    }

    /// Launches waiting `emit.wasm` runs for the current crate up to [`MAX_CONCURRENT_EMITS`].
    fn pump_emits(&mut self, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        let RepackState::Active(active) = &mut self.state else {
            return Ok(());
        };
        let crate_index = active.crate_index;
        let limits = BuildDriverSettings::default().limits();

        loop {
            let next_unit = match &mut active.phase {
                CratePhase::Emitting { waiting_units, running_units, units, .. } => {
                    if running_units.len() >= MAX_CONCURRENT_EMITS {
                        None
                    } else if let Some(unit_index) = waiting_units.pop_front() {
                        running_units.insert(unit_index);
                        let unit_digest = units[usize::try_from(unit_index).unwrap_or(0)];
                        Some((unit_index, unit_digest))
                    } else {
                        None
                    }
                }
                _ => None,
            };
            let Some((unit_index, unit_digest)) = next_unit else {
                break;
            };

            let run = match build_wasi_run(active, active.emit_module.clone(), unit_digest, limits, turn) {
                Ok(run) => run,
                Err(detail) => return self.fail_active(detail, turn),
            };
            turn.to(path::<Wasi>(())).ask(&run, &RepackWasiContext::Emit { crate_index, unit_index })?;
        }

        Ok(())
    }

    /// Processes an `emit.wasm` result and finishes the crate once every unit has emitted.
    fn handle_emitted(
        &mut self,
        crate_index: u32,
        unit_index: u32,
        answered: Answered<WasiRan>,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let RepackState::Active(active) = &mut self.state else {
            return Ok(());
        };
        if active.crate_index != crate_index {
            return Ok(());
        }
        let krate_name = active
            .plan
            .ordered
            .get(usize::try_from(crate_index).unwrap_or(usize::MAX))
            .map_or_else(Str::empty, |krate| krate.crate_name.clone());

        let unit_digest = match &mut active.phase {
            CratePhase::Emitting { units, running_units, .. } => {
                if !running_units.remove(&unit_index) {
                    return Ok(());
                }
                units[usize::try_from(unit_index).unwrap_or(0)]
            }
            _ => return Ok(()),
        };

        let WasiOutputFiles { result: result_bytes, staged } =
            match unpack_wasi_answer(&krate_name, "emit", answered, turn) {
                Ok(ok) => ok,
                Err(detail) => return self.fail_active(detail, turn),
            };
        let closure = match active.store.closure(unit_digest) {
            Ok(closure) => closure,
            Err(error) => return self.fail_active(text!("emit `{krate_name}` closure broken: {error:?}"), turn),
        };
        let output = match accept(EmitResult::TAG, result_bytes, staged, &closure) {
            Ok(output) => output,
            Err(detail) => return self.fail_active(text!("emit `{krate_name}` rejected: {detail}"), turn),
        };
        let (result_digest, result_framed) = output.result;
        active.store.put(result_framed);
        for (digest, bytes) in output.staged {
            active.store.put(bytes);
            active.new_artifacts.insert(digest);
        }

        let emitted = match active.store.kind::<EmitResult>(SabiRef::new(to_sabi(result_digest))) {
            Ok(result) => read_emitted(result),
            Err(error) => return self.fail_active(text!("emit `{krate_name}` result unreadable: {error:?}"), turn),
        };
        let object_digest = match emitted {
            Emitted::Object(object) => from_sabi(object.digest()),
            Emitted::Refused(refusals) => {
                return self
                    .fail_active(text!("repacking `{krate_name}` refused during emit: {}", refusals.join("; ")), turn);
            }
        };

        let finished = match &mut active.phase {
            CratePhase::Emitting { source_tree, metadata, waiting_units, running_units, objects, units } => {
                objects.insert(unit_index, object_digest);
                if waiting_units.is_empty() && running_units.is_empty() {
                    let ordered_objects: Vec<Digest> = (0..u32::try_from(units.len()).unwrap_or(u32::MAX))
                        .filter_map(|idx| objects.get(&idx).copied())
                        .collect();
                    Some((*source_tree, *metadata, ordered_objects))
                } else {
                    None
                }
            }
            _ => None,
        };

        if let Some((source_tree, metadata, ordered_objects)) = finished {
            self.finish_current_crate(source_tree, metadata, ordered_objects, turn)
        } else {
            self.pump_emits(turn)
        }
    }

    /// Records the finished `Library` for the current crate and advances to the next dirty crate.
    fn finish_current_crate(
        &mut self,
        source_tree: Digest,
        metadata: Digest,
        objects: Vec<Digest>,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<(), Fault> {
        let RepackState::Active(active) = &mut self.state else {
            return Ok(());
        };
        let index = usize::try_from(active.crate_index).unwrap_or(0);
        let crate_name = active.plan.ordered[index].crate_name.clone();
        let lib = Library {
            crate_name: String::from(crate_name.as_str()),
            extern_name: None,
            metadata: SabiRef::new(to_sabi(metadata)),
            code: LibraryCode::Objects { objects: objects.into_iter().map(|d| SabiRef::new(to_sabi(d))).collect() },
            source: Some(SabiRef::new(to_sabi(source_tree))),
        };
        let single_set = library_set(vec![lib]);
        let set_digest = match active.store.put_kind(&single_set) {
            Ok(r) => from_sabi(r.digest()),
            Err(error) => return self.fail_active(text!("recompiled set frames: {error:?}"), turn),
        };
        active.recompiled_sets.insert(crate_name, set_digest);
        active.crate_index += 1;
        active.phase = CratePhase::Idle;

        self.start_current_crate(turn)
    }

    /// Surgically replaces all recompiled libraries into the existing on-disk `WRB1` bundle, writes both the bundle
    /// and `.sources.toml` sidecar atomically, and answers the held caller.
    fn finalize_bundle(&mut self, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        let RepackState::Active(active) = std::mem::take(&mut self.state) else {
            return Ok(());
        };
        let ActiveRepack {
            waiter,
            bundle_path: bundle_path_str,
            was_gzipped: initial_gzipped,
            abi_mismatch,
            sidecar_crates,
            recipe,
            store,
            recompiled_sets,
            new_artifacts,
            ..
        } = *active;
        let crates_rebuilt = u32::try_from(recompiled_sets.len()).unwrap_or(u32::MAX);

        let write_result = (|| -> Result<(), Str> {
            let mut replacements = BTreeMap::new();
            for (crate_name, set_digest) in &recompiled_sets {
                let set = store
                    .kind::<LibrarySet>(SabiRef::new(to_sabi(*set_digest)))
                    .map_err(|error| text!("recompiled set for `{crate_name}` unreadable: {error:?}"))?;
                let lib = one_library(set, crate_name.as_str())?;
                replacements.insert(crate_name.clone(), lib);
            }

            let mut extra_artifacts = BTreeMap::new();
            for digest in &new_artifacts {
                let bytes = store
                    .bytes(*digest)
                    .map_err(|error| text!("new artifact {digest} missing from store: {error:?}"))?;
                extra_artifacts.insert(*digest, bytes.to_vec());
            }

            let bundle_path = Path::new(bundle_path_str.as_str());
            let (existing_bundle, was_gzipped) = load_bundle_file(bundle_path)?;
            let refreshed = existing_bundle.replace_libraries(&replacements, &extra_artifacts)?;
            let raw = refreshed.write()?;
            let should_gzip = initial_gzipped || was_gzipped || bundle_path.extension().is_some_and(|ext| ext == "gz");
            let encoded = if should_gzip {
                gzip_bytes(&raw)?
            } else {
                raw
            };
            write_atomic(bundle_path, &encoded)?;

            let refreshed_sidecar = BaseSidecar {
                abi: SidecarAbi::Recorded(HOST_ABI),
                crates: sidecar_crates,
                recipe: SidecarRecipe::Present(recipe),
            };
            let sidecar_text = render_sidecar(&refreshed_sidecar)?;
            write_atomic(&sidecar_path(bundle_path), sidecar_text.as_bytes())?;

            Ok(())
        })();

        match write_result {
            Ok(()) => {
                turn.log(
                    Level::Info,
                    format_args!(
                        "self-repacked Sabi base bundle `{bundle_path_str}` ({crates_rebuilt} workspace crate(s))"
                    ),
                );
                turn.answer(waiter, &BaseRepackOutcome::Repacked { crates_rebuilt })?;
            }
            Err(detail) => {
                turn.answer(waiter, &BaseRepackOutcome::Failed { abi_mismatch, detail })?;
            }
        }
        turn.close();

        Ok(())
    }

    /// Fails an active repack cleanly, answering the held caller and closing the child actor.
    fn fail_active(&mut self, detail: Str, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        let RepackState::Active(active) = std::mem::take(&mut self.state) else {
            return Ok(());
        };
        turn.answer(active.waiter, &BaseRepackOutcome::Failed { abi_mismatch: active.abi_mismatch, detail })?;
        turn.close();

        Ok(())
    }
}

/// Snapshots `krate`'s workspace directory, carries forward any staged `OUT_DIR` files for unmodified transitive
/// build-script crates, frames `SourceTree` + `Options` + `LibrarySet` + `AnalyseInput`, and constructs `RunWasi`.
fn prepare_analyse_run(
    active: &mut ActiveRepack,
    krate: &RepackCrate,
    turn: &mut BlockingTurn<'_, BaseRepacker>,
) -> Result<(Digest, Digest, RunWasi), Str> {
    let crate_dir = Path::new(active.source_dir.as_str()).join(krate.workspace_dir.as_str());
    let archive = snapshot_directory(&crate_dir, default_workspace_filter)
        .map_err(|error| text!("failed to snapshot `{}`: {error}", crate_dir.display()))?;
    let mut mem_store = MemoryStore::new();
    let tree_ref = import_archive(&archive, &mut mem_store)
        .map_err(|error| text!("failed to hash `{}`: {error}", crate_dir.display()))?;
    active.sidecar_crates.insert(krate.workspace_dir.clone(), Str::copy_str(&tree_ref.digest().to_string()));

    let mut files: Vec<(Str, Vec<u8>)> = Vec::with_capacity(archive.entries.len());
    let mut present_paths: BTreeSet<String> = BTreeSet::new();
    for (tree_path, entry) in archive.entries {
        let path_str = tree_path.to_string();
        match entry {
            ArchiveEntry::File(bytes) | ArchiveEntry::Executable(bytes) => {
                present_paths.insert(path_str.clone());
                files.push((Str::from_owned(path_str), bytes));
            }
            ArchiveEntry::Symlink(_) | ArchiveEntry::Link(_) => {}
        }
    }

    if let BuildScriptOutputs::StagedOutDir(out_dir) = &krate.build_script {
        let prefix = format!("{}/", out_dir.as_str().trim_start_matches('/'));
        let Some(&prev_tree_digest) = active.existing_source_trees.get(&krate.crate_name) else {
            return Err(text!(
                "cannot carry forward `{out_dir}` for `{}`: existing bundle holds no SourceTree for it",
                krate.crate_name
            ));
        };
        let prev_tree = active
            .store
            .kind::<SourceTree>(SabiRef::new(to_sabi(prev_tree_digest)))
            .map_err(|error| text!("existing SourceTree for `{}` unreadable: {error:?}", krate.crate_name))?;
        for (path, blob_ref) in prev_tree.files {
            if path.starts_with(&prefix) && !present_paths.contains(&path) {
                let blob = active
                    .store
                    .kind::<SabiBlob>(blob_ref)
                    .map_err(|error| text!("staged OUT_DIR file `{path}` unreadable: {error:?}"))?;
                present_paths.insert(path.clone());
                files.push((Str::from_owned(path), blob.0));
            }
        }
    }

    let framed_sources = frame_sources(&files)?;
    let source_tree_digest = active.store.put(framed_sources.tree);
    active.new_artifacts.insert(source_tree_digest);
    for (blob_digest, blob_bytes) in framed_sources.blobs {
        active.store.put(blob_bytes);
        active.new_artifacts.insert(blob_digest);
    }

    let opts = crate_options(krate, active.plan.target.as_str())
        .map_err(|error| text!("repack `{}` options invalid: {error}", krate.crate_name))?;
    let opts_ref = active.store.put_kind(&opts).map_err(|error| text!("options frame: {error:?}"))?;

    let sysroot = active
        .store
        .kind::<LibrarySet>(SabiRef::new(to_sabi(active.sysroot_set)))
        .map_err(|error| text!("sysroot set unreadable: {error:?}"))?;
    let existing = active
        .store
        .kind::<LibrarySet>(SabiRef::new(to_sabi(active.existing_set)))
        .map_err(|error| text!("existing libraries set unreadable: {error:?}"))?;
    let mut recompiled = BTreeMap::new();
    for (name, set_digest) in &active.recompiled_sets {
        let single = active
            .store
            .kind::<LibrarySet>(SabiRef::new(to_sabi(*set_digest)))
            .map_err(|error| text!("recompiled `{name}` unreadable: {error:?}"))?;
        recompiled.insert(name.clone(), one_library(single, name.as_str())?);
    }

    let compile_set =
        build_compile_library_set(krate, &sysroot, &existing, &active.plan.dirty_crate_names, &recompiled)?;
    let compile_set_ref =
        active.store.put_kind(&compile_set).map_err(|error| text!("compile set frames: {error:?}"))?;
    let input_val =
        analyse_input(SabiRef::new(to_sabi(source_tree_digest)), krate.root.as_str(), opts_ref, compile_set_ref);
    let input_digest = from_sabi(
        active.store.put_kind(&input_val).map_err(|error| text!("analyse input frames: {error:?}"))?.digest(),
    );

    let limits = BuildDriverSettings::default().limits();
    let run = build_wasi_run(active, active.analyse_module.clone(), input_digest, limits, turn)?;

    Ok((source_tree_digest, input_digest, run))
}

/// Builds a [`RunWasi`] for `module` over `input`'s transitive Sabi store closure, caching engine `Bytes` handles in
/// `active.handles` so each artifact is put and hashed once.
fn build_wasi_run(
    active: &mut ActiveRepack,
    module: Bytes,
    input: Digest,
    limits: aethereal_wasi::WasiLimits,
    turn: &mut BlockingTurn<'_, BaseRepacker>,
) -> Result<RunWasi, Str> {
    let closure = active.store.closure(input).map_err(|error| text!("input closure {input} incomplete: {error:?}"))?;
    let input_bytes = blob_handle(active, input, turn)?;
    let mut entries = Vec::with_capacity(closure.len());
    for digest in closure {
        entries.push(StoreEntry { digest, bytes: blob_handle(active, digest, turn)? });
    }

    Ok(RunWasi { module, input: input_bytes, store: entries, args: Vec::new(), env: Vec::new(), limits: Some(limits) })
}

/// Returns the cached engine `Bytes` handle for `digest`, or puts and hashes it from `active.store` once.
fn blob_handle(
    active: &mut ActiveRepack,
    digest: Digest,
    turn: &mut BlockingTurn<'_, BaseRepacker>,
) -> Result<Bytes, Str> {
    if let Some(existing) = active.handles.get(&digest) {
        return Ok(existing.clone());
    }
    let bytes = active.store.bytes(digest).map_err(|_| text!("{digest} is not held in repack store"))?.to_vec();
    let handle = put_hashed(turn, bytes)?;
    active.handles.insert(digest, handle.clone());

    Ok(handle)
}

/// Puts `bytes` into the engine blob pool and hashes it once so WASI workers never re-hash.
fn put_hashed(turn: &mut BlockingTurn<'_, BaseRepacker>, bytes: Vec<u8>) -> Result<Bytes, Str> {
    let handle = turn.put(bytes).map_err(|refused| text!("engine blob pool refused repack artifact: {refused:?}"))?;
    turn.hash(&handle);

    Ok(handle)
}

/// Extracts `(result_bytes, staged_files)` from a `WasiRan` answer or formats a clear error.
/// Decoded `/out/result` and `/out/staged` files from a successful `WasiRan` answer.
struct WasiOutputFiles {
    result: Vec<u8>,
    staged: Vec<(Str, Vec<u8>)>,
}

fn unpack_wasi_answer(
    crate_name: &str,
    stage: &str,
    answered: Answered<WasiRan>,
    turn: &mut BlockingTurn<'_, BaseRepacker>,
) -> Result<WasiOutputFiles, Str> {
    match answered {
        Answered::Yes(WasiRan::Done { exit_code: 0, result: Some(result), staged, .. }) => {
            let staged = staged.iter().map(|file| (file.name.clone(), turn.read(&file.bytes).to_vec())).collect();
            Ok(WasiOutputFiles { result: turn.read(&result).to_vec(), staged })
        }
        Answered::Yes(WasiRan::Done { exit_code: 0, result: None, .. }) => {
            Err(text!("repack {stage} `{crate_name}` exited 0 with no /out/result"))
        }
        Answered::Yes(WasiRan::Done { exit_code, stderr, .. }) => {
            let stderr = String::from_utf8_lossy(turn.read(&stderr)).into_owned();
            Err(text!("repack {stage} `{crate_name}` exited {exit_code}: {}", stderr.trim_end()))
        }
        Answered::Yes(WasiRan::Fault { reason, detail }) => {
            Err(text!("repack {stage} `{crate_name}` faulted ({reason:?}): {detail}"))
        }
        Answered::No(why) => Err(text!("WASI root did not answer repack {stage} `{crate_name}`: {why:?}")),
    }
}

/// Computes the hex BLAKE3 digest of a single file on disk, returning `None` if unreadable.
fn file_digest(path: &Path) -> Option<Str> {
    let bytes = fs::read(path).ok()?;

    Some(Str::copy_str(&Digest::of(&bytes).to_string()))
}

/// Atomically writes `bytes` to `path` by writing to a sibling temporary file in the same directory, syncing, and
/// renaming over `path`.
///
/// # Errors
///
/// Creating the parent directory, writing/syncing the temporary file, or renaming fails.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), Str> {
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|error| text!("failed to create {}: {error}", parent.display()))?;
    }
    let tmp = temp_sibling_path(path);
    let write_step = (|| -> std::io::Result<()> {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_step {
        let _ = fs::remove_file(&tmp);
        return Err(text!("failed to write temporary file {}: {error}", tmp.display()));
    }
    if let Err(error) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(text!("failed to atomically replace {}: {error}", path.display()));
    }

    Ok(())
}

/// Constructs a sibling temporary path in the same directory as `path` for atomic rename.
fn temp_sibling_path(path: &Path) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(format!(".repack.{}.tmp", process::id()));

    PathBuf::from(name)
}

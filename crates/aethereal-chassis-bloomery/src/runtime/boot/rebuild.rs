//! Background Sabi auto-rebuild and redeploy of stale user stages whose persisted `.wasm` modules became incompatible
//! after a Bloomery Studio / `BASE_LAYER` upgrade.

use super::super::asked::Asked as _;
use super::super::build::{SabiSeed, SabiSeedReady, SeedOutcome, WaitSabiSeed};
use super::super::queue::resolve_stage_pin_layer;
use super::restore::group_label;
use super::scan::{RebuildSource, RestoredPin, RestoredStageGroup};
use super::{Appending, Boot, BootTimer, CallingTool, Listing, PinningStage, PublishingStage, ReadingArtifact, Stage};
use aethereal_actor::{Answered, Bytes, Fault, Level, Sleep, Slept, Turn, path};
use aethereal_bloomery_build::{BaseLayer, BuildGraph, BuildStatus, SabiToolchain};
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, HeadRef, Journal, ReadArtifact, Ref, Seq,
};
use aethereal_bloomery_programs::{BuildQueued, PlanCrateGraph, PlanMode, RequestBuild, WaitForBuild};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried, to_bare};
use aethereal_bloomery_stage::{BindStageActor, StageBus, StageUpgradeNotice, StageUpgradeState};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_views::{BuildQuery, BuildSnapshot, BuildView, StagePinLayer, StagePinned};
use aethereal_data::{Bound, Budget, KindName, Plain, Str, from_bytes, text, to_bytes};
use aethereal_library::BytesPublished;
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, ToolSpec, Tools};
use aethereal_ui::{BoardReply, DefaultPins, PinLayer, PinScreen, Screens};
use core::mem;
use core::time::Duration;
use std::collections::BTreeMap;

/// Maximum input/output bytes decoded from `BuildTools` tool calls during upgrade rebuilds.
const TOOL_OUTPUT_BYTES: usize = 4 << 20;

/// Maximum UTF-8 byte length carried in a [`StageUpgradeState::Failed`] diagnostics payload.
const MAX_UPGRADE_DIAGNOSTICS_BYTES: usize = 4_096;

/// Timeout in milliseconds for waiting on one Sabi auto-rebuild of a stale restored stage.
const REBUILD_WAIT_TIMEOUT_MILLIS: u32 = 180_000;

/// Short settle delay when `BuildView` has not yet folded `SabiSeed`'s freshly committed heads.
const BUILD_VIEW_SETTLE_MILLIS: u64 = 50;

/// Maximum `BuildView` settle rechecks while waiting for `SabiSeed`'s committed heads to fold (~10 seconds).
const MAX_BUILD_VIEW_RECHECKS: u32 = 200;

/// Context kept while waiting for [`SabiSeed`] to settle (at startup or before auto-rebuilding stale stages).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.waiting_sabi_seed")]
pub enum WaitingSabiSeed {
    /// Initial startup gate verifying [`SabiSeed`] settled without an ABI mismatch or fatal error.
    Startup,
    /// Waiting before querying `BuildView` to rebuild stale restored user stages.
    Rebuild,
}

/// Context kept while checking `BuildView` for the seeded Sabi toolchain and `BASE_LAYER`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.checking_build_view")]
pub struct CheckingBuildView {
    pub attempt: u32,
}

/// Which `BuildTools` call is in flight during one stage auto-rebuild.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.rebuild_tool_step")]
pub enum RebuildToolStep {
    Plan,
    Request,
    Wait,
}

/// One incompatible restored stage group queued for automatic Sabi rebuild against the current `BASE_LAYER`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot.pending_stage_rebuild")]
pub struct PendingStageRebuild {
    pub label: Str,
    pub branch: HeadRef,
    pub crate_dir: Str,
    pub sources: Vec<RebuildSource>,
    pub pins: Vec<RestoredPin>,
    pub screens: Vec<KindName>,
    pub failure_detail: Str,
}

/// Active in-flight stage auto-rebuild step owned by [`Boot`].
#[derive(Debug, Clone, Default, Bound)]
#[kind(name = "bloomery.boot.active_rebuild")]
pub enum ActiveRebuild {
    #[default]
    Idle,
    WaitingSabiSeed,
    WaitingBuildView {
        expected_toolchain: Option<Ref<SabiToolchain>>,
        expected_base: Option<Ref<BaseLayer>>,
        attempt: u32,
    },
    ListingTools,
    ReadingGraph {
        generation: u32,
        tools_revision: u64,
        rebuild: PendingStageRebuild,
        module_index: u32,
        rebuilt_modules: Vec<Ref<Blob>>,
    },
    Planning {
        generation: u32,
        tools_revision: u64,
        rebuild: PendingStageRebuild,
        module_index: u32,
        rebuilt_modules: Vec<Ref<Blob>>,
        tree: Ref<Tree>,
        fallback_graph: Option<BuildGraph>,
    },
    Requesting {
        generation: u32,
        tools_revision: u64,
        rebuild: PendingStageRebuild,
        module_index: u32,
        rebuilt_modules: Vec<Ref<Blob>>,
    },
    WaitingBuild {
        generation: u32,
        tools_revision: u64,
        rebuild: PendingStageRebuild,
        module_index: u32,
        rebuilt_modules: Vec<Ref<Blob>>,
        build: Seq,
    },
    ReadingModules {
        generation: u32,
        tools_revision: u64,
        rebuild: PendingStageRebuild,
        rebuilt_modules: Vec<Ref<Blob>>,
        fetched: BTreeMap<u32, Bytes>,
    },
    Publishing {
        generation: u32,
        tools_revision: u64,
        rebuild: PendingStageRebuild,
        rebuilt_modules: Vec<Ref<Blob>>,
    },
    Pinning {
        generation: u32,
        tools_revision: u64,
        rebuild: PendingStageRebuild,
        rebuilt_modules: Vec<Ref<Blob>>,
        current: RestoredPin,
        remaining: Vec<RestoredPin>,
    },
    PersistingPin {
        generation: u32,
        tools_revision: u64,
        rebuild: PendingStageRebuild,
        rebuilt_modules: Vec<Ref<Blob>>,
        batch: Bytes,
        remaining: Vec<RestoredPin>,
    },
}

/// Whether `sheets` exposes the Sabi build tools needed for automatic stage rebuilds (`plan_crate_graph`,
/// `request_build`, and `wait_for_build`).
#[must_use]
pub fn has_sabi_build_tools(sheets: &Sheets) -> bool {
    let has = |name: &str| sheets.tools.iter().any(|sheet| sheet.name.as_str() == name);
    has(PlanCrateGraph::NAME) && has(RequestBuild::NAME) && has(WaitForBuild::NAME)
}

impl<D: DefaultPins> Boot<D> {
    /// Whether `group` can be queued for automatic Sabi rebuild during this boot.
    #[must_use]
    pub fn can_queue_stage_rebuild(&self, group: &RestoredStageGroup) -> bool {
        if !self.sabi_tools_available || group.rebuild_sources.is_empty() {
            return false;
        }
        let key = group_label(group);
        !self.attempted_rebuilds.contains(&key)
    }

    /// Queues at most one automatic upgrade-rebuild per restored stage group per boot. Returns `true` when queued.
    pub fn try_queue_stage_rebuild(
        &mut self,
        group: &RestoredStageGroup,
        pins: Vec<RestoredPin>,
        failure_detail: Str,
        turn: &mut Turn<'_, Self>,
    ) -> bool {
        if !self.sabi_tools_available || group.rebuild_sources.is_empty() {
            return false;
        }
        let label = group_label(group);
        if !self.attempted_rebuilds.insert(label.clone()) {
            return false;
        }
        turn.log(Level::Info, format_args!("rebuilding stale deployed stage `{label}` for updated Bloomery Studio..."));
        let entry = PendingStageRebuild {
            label,
            branch: group.branch.clone(),
            crate_dir: group.crate_dir.clone(),
            sources: group.rebuild_sources.clone(),
            pins,
            screens: group.screens.clone(),
            failure_detail,
        };
        Self::emit_stage_upgrade_rebuilding(&entry, turn);
        self.pending_rebuilds.push(entry);

        true
    }

    /// Starts background Sabi rebuilds for any stale restored user stages, or finishes boot when none were queued.
    pub fn start_rebuilds_or_finish(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.pending_rebuilds.is_empty() {
            return self.restore_brought_back_or_finish(turn);
        }
        self.stage = Stage::RebuildingStages;
        self.active_rebuild = ActiveRebuild::WaitingSabiSeed;
        turn.to(path::<SabiSeed>(())).ask(&WaitSabiSeed, &WaitingSabiSeed::Rebuild)?;

        Ok(())
    }

    /// Handles [`SabiSeed`] settling at startup before querying `BuildView` for the active toolchain and `BASE_LAYER`.
    pub fn handle_sabi_seed_ready(
        &mut self,
        answered: Answered<SabiSeedReady>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(self.active_rebuild, ActiveRebuild::WaitingSabiSeed) {
            return Ok(());
        }
        let ready = match answered {
            Answered::Yes(ready) => ready,
            Answered::No(why) => {
                return self.abort_all_rebuilds(&text!("SabiSeed did not answer ({why:?})"), turn);
            }
        };
        if let SeedOutcome::Failed { detail } = ready.outcome {
            return self.abort_all_rebuilds(&text!("Sabi seed failed ({detail})"), turn);
        }

        self.query_build_view(ready.toolchain, ready.base, 0, turn)
    }

    /// Handles `BuildView` query results while verifying the seeded toolchain and `BASE_LAYER` are ready.
    pub fn handle_build_view_checked(
        &mut self,
        attempt: u32,
        answered: Answered<ViewQueried>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (expected_toolchain, expected_base, current_attempt) = match mem::take(&mut self.active_rebuild) {
            ActiveRebuild::WaitingBuildView { expected_toolchain, expected_base, attempt } => {
                (expected_toolchain, expected_base, attempt)
            }
            other => {
                self.active_rebuild = other;
                return Ok(());
            }
        };
        if current_attempt != attempt {
            self.active_rebuild =
                ActiveRebuild::WaitingBuildView { expected_toolchain, expected_base, attempt: current_attempt };
            return Ok(());
        }

        let snapshot = match turn.view_answer::<BuildView>(answered) {
            Ok(snapshot) => Some(snapshot),
            Err(why) => {
                if (expected_toolchain.is_some() || expected_base.is_some()) && attempt < MAX_BUILD_VIEW_RECHECKS {
                    return self.schedule_build_view_recheck(expected_toolchain, expected_base, attempt, turn);
                }
                return self.abort_all_rebuilds(&text!("BuildView unavailable ({why})"), turn);
            }
        };

        if let Some(snapshot) = snapshot {
            let has_both = snapshot.toolchain.is_some() && snapshot.base.is_some();
            let toolchain_matches = expected_toolchain.is_none_or(|expected| snapshot.toolchain == Some(expected));
            let base_matches = expected_base.is_none_or(|expected| snapshot.base == Some(expected));
            if has_both && toolchain_matches && base_matches {
                return self.request_tools_for_next_rebuild(turn);
            }
        }

        if (expected_toolchain.is_some() || expected_base.is_some()) && attempt < MAX_BUILD_VIEW_RECHECKS {
            return self.schedule_build_view_recheck(expected_toolchain, expected_base, attempt, turn);
        }

        self.abort_all_rebuilds(&Str::from_static("Sabi toolchain and BASE_LAYER are not seeded"), turn)
    }

    /// Re-queries `BuildView` once the short settle timer expires.
    pub fn handle_rebuild_timer(
        &mut self,
        attempt: u32,
        answered: &Answered<Slept>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(answered, Answered::Yes(_)) {
            return Ok(());
        }
        let (expected_toolchain, expected_base, current_attempt) = match mem::take(&mut self.active_rebuild) {
            ActiveRebuild::WaitingBuildView { expected_toolchain, expected_base, attempt } => {
                (expected_toolchain, expected_base, attempt)
            }
            other => {
                self.active_rebuild = other;
                return Ok(());
            }
        };
        if current_attempt != attempt {
            self.active_rebuild =
                ActiveRebuild::WaitingBuildView { expected_toolchain, expected_base, attempt: current_attempt };
            return Ok(());
        }

        self.query_build_view(expected_toolchain, expected_base, attempt, turn)
    }

    /// Handles `ListTools` once Sabi is ready and kicks off the next queued stage rebuild.
    pub fn handle_rebuild_tools_listed(
        &mut self,
        answered: Answered<Sheets>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !matches!(self.active_rebuild, ActiveRebuild::ListingTools) {
            return Ok(());
        }
        let Answered::Yes(sheets) = answered else {
            return self.abort_all_rebuilds(&Str::from_static("Tools did not list sheets"), turn);
        };
        if !has_sabi_build_tools(&sheets) {
            return self.abort_all_rebuilds(&Str::from_static("Sabi build tools are unavailable"), turn);
        }

        self.start_next_rebuild(sheets.revision, turn)
    }

    /// Handles reading the original `BuildGraph` artifact from `Journal` to recover `crate_dir` + fallback graph.
    pub fn handle_rebuild_graph_read(
        &mut self,
        generation: u32,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (current_gen, tools_revision, mut rebuild, module_index, rebuilt_modules) =
            match mem::take(&mut self.active_rebuild) {
                ActiveRebuild::ReadingGraph { generation, tools_revision, rebuild, module_index, rebuilt_modules } => {
                    (generation, tools_revision, rebuild, module_index, rebuilt_modules)
                }
                other => {
                    self.active_rebuild = other;
                    return Ok(());
                }
            };
        if current_gen != generation {
            self.active_rebuild = ActiveRebuild::ReadingGraph {
                generation: current_gen,
                tools_revision,
                rebuild,
                module_index,
                rebuilt_modules,
            };
            return Ok(());
        }

        let source = usize::try_from(module_index).ok().and_then(|idx| rebuild.sources.get(idx)).cloned();
        let Some(RebuildSource::Build(origin)) = source else {
            return self.fail_rebuild(&rebuild, &Str::from_static("missing rebuild source origin"), turn);
        };

        let graph = match turn.artifact::<BuildGraph>(origin.graph.digest(), answered) {
            Ok(graph) => graph,
            Err(why) => {
                return self.fail_rebuild(&rebuild, &text!("could not read original BuildGraph: {why}"), turn);
            }
        };
        let crate_dir = graph
            .node(origin.target.as_str())
            .and_then(|node| node.source_root.as_ref())
            .map_or_else(Str::empty, |dir| Str::copy_str(dir.as_str()));
        if !crate_dir.is_empty() && rebuild.crate_dir.is_empty() {
            rebuild.crate_dir = crate_dir.clone();
        }

        self.dispatch_plan_crate_graph(
            generation,
            tools_revision,
            rebuild,
            module_index,
            rebuilt_modules,
            origin.tree,
            crate_dir,
            Some(graph),
            turn,
        )
    }

    /// Handles `plan_crate_graph`, `request_build`, and `wait_for_build` answers during a stage auto-rebuild.
    pub fn handle_rebuild_tool_answered(
        &mut self,
        generation: u32,
        step: RebuildToolStep,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match step {
            RebuildToolStep::Plan => self.handle_rebuild_planned(generation, answered, turn),
            RebuildToolStep::Request => self.handle_rebuild_requested(generation, answered, turn),
            RebuildToolStep::Wait => self.handle_rebuild_waited(generation, answered, turn),
        }
    }

    /// Handles reading one freshly compiled `.wasm` blob from `Journal` before publishing into `Library`.
    pub fn handle_rebuild_module_read(
        &mut self,
        generation: u32,
        index: u32,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (current_gen, tools_revision, rebuild, rebuilt_modules, mut fetched) =
            match mem::take(&mut self.active_rebuild) {
                ActiveRebuild::ReadingModules { generation, tools_revision, rebuild, rebuilt_modules, fetched } => {
                    (generation, tools_revision, rebuild, rebuilt_modules, fetched)
                }
                other => {
                    self.active_rebuild = other;
                    return Ok(());
                }
            };
        if current_gen != generation {
            self.active_rebuild = ActiveRebuild::ReadingModules {
                generation: current_gen,
                tools_revision,
                rebuild,
                rebuilt_modules,
                fetched,
            };
            return Ok(());
        }
        let Some(module_ref) = usize::try_from(index).ok().and_then(|idx| rebuilt_modules.get(idx).copied()) else {
            self.active_rebuild = ActiveRebuild::ReadingModules {
                generation: current_gen,
                tools_revision,
                rebuild,
                rebuilt_modules,
                fetched,
            };
            return Ok(());
        };

        let wasm = match turn.artifact::<Blob>(module_ref.digest(), answered) {
            Ok(Blob(bytes)) => bytes,
            Err(why) => {
                return self.fail_rebuild(&rebuild, &text!("could not read rebuilt module: {why}"), turn);
            }
        };
        let Ok(handle) = turn.put(wasm) else {
            return self.fail_rebuild(&rebuild, &Str::from_static("engine blob store full for rebuilt module"), turn);
        };
        fetched.insert(index, handle);

        if fetched.len() == rebuilt_modules.len() {
            let modules: Vec<Bytes> = fetched.into_values().collect();
            self.publish_on_trial(modules, &rebuild.screens, PublishingStage::Rebuild { generation }, turn)?;
            self.active_rebuild = ActiveRebuild::Publishing { generation, tools_revision, rebuild, rebuilt_modules };
        } else {
            self.active_rebuild =
                ActiveRebuild::ReadingModules { generation, tools_revision, rebuild, rebuilt_modules, fetched };
        }

        Ok(())
    }

    /// Handles `Library::PublishBytes` for freshly rebuilt stage `.wasm` modules.
    pub fn handle_rebuild_published(
        &mut self,
        generation: u32,
        answered: Answered<BytesPublished>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (current_gen, tools_revision, rebuild, rebuilt_modules) = match mem::take(&mut self.active_rebuild) {
            ActiveRebuild::Publishing { generation, tools_revision, rebuild, rebuilt_modules } => {
                (generation, tools_revision, rebuild, rebuilt_modules)
            }
            other => {
                self.active_rebuild = other;
                return Ok(());
            }
        };
        if current_gen != generation {
            self.active_rebuild =
                ActiveRebuild::Publishing { generation: current_gen, tools_revision, rebuild, rebuilt_modules };
            return Ok(());
        }

        match answered {
            Answered::Yes(BytesPublished::Published { publish, made }) => {
                self.note_published_kinds(&made, turn);
                turn.log(
                    Level::Info,
                    format_args!(
                        "published rebuilt stage `{}` into Library (publish={publish}, pins={})",
                        rebuild.label,
                        rebuild.pins.len()
                    ),
                );
                let pins = rebuild.pins.clone();
                self.pump_rebuild_pins(generation, tools_revision, rebuild, rebuilt_modules, pins, turn)
            }
            other => self.fail_rebuild(&rebuild, &text!("Library refused rebuilt module ({other:?})"), turn),
        }
    }

    /// Tells the stage bus what the board answered for `pin`, and answers whether the pin stands on the rebuilt module.
    fn settle_rebuilt_pin(
        &self,
        pin: &RestoredPin,
        rebuild: &PendingStageRebuild,
        answered: Answered<BoardReply>,
        turn: &mut Turn<'_, Self>,
    ) -> bool {
        match answered {
            Answered::Yes(BoardReply::Pinned(pinned)) => {
                turn.log(
                    Level::Info,
                    format_args!(
                        "rebuilt and pinned stage `{}` (kind={}, layer={:?})",
                        pinned.name.key(),
                        pinned.kind,
                        pinned.layer
                    ),
                );
                if pinned.layer == PinLayer::Board {
                    let _ =
                        turn.to(path::<StageBus>(())).send(&BindStageActor { actor: pinned.actor, stage: pin.stage });
                }
                Self::register_restored_board_stage(pin.stage, pinned.layer, turn);
                true
            }
            Answered::Yes(BoardReply::Refused(why)) if why.as_str().contains("already pinned") => {
                turn.log(
                    Level::Info,
                    format_args!("rebuilt stage pin `{}` is already pinned; head updated live", pin.name.key()),
                );
                let layer = resolve_stage_pin_layer(&pin.name, Some(pin.layer)).unwrap_or(PinLayer::Board);
                Self::register_restored_board_stage(pin.stage, layer, turn);
                true
            }
            Answered::Yes(BoardReply::Refused(why)) if self.is_helper_refusal(&pin.kind, why.as_str()) => {
                turn.log(
                    Level::Info,
                    format_args!("`{}` is a helper actor of its bundle, not a stage: {why}", pin.kind),
                );
                Self::send_upgrade_notice(StageUpgradeState::Ready { stage: pin.stage }, turn);
                false
            }
            other => {
                let detail = text!("could not pin rebuilt stage `{}` ({}): {other:?}", pin.name.key(), pin.kind);
                turn.log(Level::Warn, format_args!("{detail}"));
                Self::send_upgrade_notice(
                    StageUpgradeState::Failed {
                        stage: pin.stage,
                        kind: Str::copy_str(pin.kind.as_str()),
                        branch: rebuild.branch.clone(),
                        crate_dir: rebuild.crate_dir.clone(),
                        diagnostics: detail,
                    },
                    turn,
                );
                false
            }
        }
    }

    /// Handles `Screens::PinScreen` for a freshly rebuilt stage pin and persists a refreshed [`StagePinned`] event.
    pub fn handle_rebuild_pinned(
        &mut self,
        generation: u32,
        answered: Answered<BoardReply>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (current_gen, tools_revision, rebuild, rebuilt_modules, current, remaining) =
            match mem::take(&mut self.active_rebuild) {
                ActiveRebuild::Pinning { generation, tools_revision, rebuild, rebuilt_modules, current, remaining } => {
                    (generation, tools_revision, rebuild, rebuilt_modules, current, remaining)
                }
                other => {
                    self.active_rebuild = other;
                    return Ok(());
                }
            };
        if current_gen != generation {
            self.active_rebuild = ActiveRebuild::Pinning {
                generation: current_gen,
                tools_revision,
                rebuild,
                rebuilt_modules,
                current,
                remaining,
            };
            return Ok(());
        }

        let pinned_ok = self.settle_rebuilt_pin(&current, &rebuild, answered, turn);
        if !pinned_ok {
            return self.pump_rebuild_pins(generation, tools_revision, rebuild, rebuilt_modules, remaining, turn);
        }
        Self::send_upgrade_notice(StageUpgradeState::Ready { stage: current.stage }, turn);

        let layer = resolve_stage_pin_layer(&current.name, Some(current.layer)).unwrap_or(PinLayer::Board);
        let persisted = StagePinned {
            stage: current.stage,
            kind: current.kind,
            layer: to_stage_pin_layer(layer),
            at: current.at,
            modules: rebuilt_modules.clone(),
        };
        let mut batch = Batch::new();
        batch.event(&persisted, Cause::Seed)?;
        let Ok(batch_bytes) = turn.put(to_bytes(&batch)?) else {
            turn.log(
                Level::Warn,
                format_args!("could not persist refreshed StagePinned for `{}`: blob store full", rebuild.label),
            );
            return self.pump_rebuild_pins(generation, tools_revision, rebuild, rebuilt_modules, remaining, turn);
        };
        turn.to(path::<Journal>(()))
            .ask(&Append { expect_head: Seq::ZERO, batch: batch_bytes.clone() }, &Appending::StagePin { generation })?;
        self.active_rebuild = ActiveRebuild::PersistingPin {
            generation,
            tools_revision,
            rebuild,
            rebuilt_modules,
            batch: batch_bytes,
            remaining,
        };

        Ok(())
    }

    /// Handles `Journal::Append` for a refreshed [`StagePinned`] event, retrying on `HeadMoved`.
    pub fn handle_stage_pin_persisted(
        &mut self,
        generation: u32,
        answered: Answered<Appended>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (current_gen, tools_revision, rebuild, rebuilt_modules, batch, remaining) =
            match mem::take(&mut self.active_rebuild) {
                ActiveRebuild::PersistingPin {
                    generation,
                    tools_revision,
                    rebuild,
                    rebuilt_modules,
                    batch,
                    remaining,
                } => (generation, tools_revision, rebuild, rebuilt_modules, batch, remaining),
                other => {
                    self.active_rebuild = other;
                    return Ok(());
                }
            };
        if current_gen != generation {
            self.active_rebuild = ActiveRebuild::PersistingPin {
                generation: current_gen,
                tools_revision,
                rebuild,
                rebuilt_modules,
                batch,
                remaining,
            };
            return Ok(());
        }

        match answered {
            Answered::Yes(Appended::Committed { first, .. }) => {
                turn.log(
                    Level::Info,
                    format_args!("persisted refreshed StagePinned for `{}` at seq={first:?}", rebuild.label),
                );
                self.pump_rebuild_pins(generation, tools_revision, rebuild, rebuilt_modules, remaining, turn)
            }
            Answered::Yes(Appended::HeadMoved { actual }) => {
                turn.to(path::<Journal>(()))
                    .ask(&Append { expect_head: actual, batch: batch.clone() }, &Appending::StagePin { generation })?;
                self.active_rebuild = ActiveRebuild::PersistingPin {
                    generation,
                    tools_revision,
                    rebuild,
                    rebuilt_modules,
                    batch,
                    remaining,
                };
                Ok(())
            }
            other => {
                turn.log(
                    Level::Warn,
                    format_args!("could not persist refreshed StagePinned for `{}`: {other:?}", rebuild.label),
                );
                self.pump_rebuild_pins(generation, tools_revision, rebuild, rebuilt_modules, remaining, turn)
            }
        }
    }

    fn query_build_view(
        &mut self,
        expected_toolchain: Option<Ref<SabiToolchain>>,
        expected_base: Option<Ref<BaseLayer>>,
        attempt: u32,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Ok(query) = turn.put(to_bare(&BuildQuery::Overview { recent: 0 })?) else {
            return self.abort_all_rebuilds(&Str::from_static("engine blob store full for BuildView query"), turn);
        };
        turn.to(path::<Reactors>(()))
            .ask(&QueryView { view: BuildView::NAME, query }, &CheckingBuildView { attempt })?;
        self.active_rebuild = ActiveRebuild::WaitingBuildView { expected_toolchain, expected_base, attempt };

        Ok(())
    }

    fn schedule_build_view_recheck(
        &mut self,
        expected_toolchain: Option<Ref<SabiToolchain>>,
        expected_base: Option<Ref<BaseLayer>>,
        attempt: u32,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let next_attempt = attempt.saturating_add(1);
        let until = turn.now() + Duration::from_millis(BUILD_VIEW_SETTLE_MILLIS);
        if turn.run(&Sleep { until }, &BootTimer::Rebuild { attempt: next_attempt }).is_err() {
            return self.abort_all_rebuilds(&Str::from_static("could not schedule BuildView settle timer"), turn);
        }
        self.active_rebuild =
            ActiveRebuild::WaitingBuildView { expected_toolchain, expected_base, attempt: next_attempt };

        Ok(())
    }

    fn request_tools_for_next_rebuild(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.pending_rebuilds.is_empty() {
            return self.restore_brought_back_or_finish(turn);
        }
        self.active_rebuild = ActiveRebuild::ListingTools;
        turn.to(path::<Tools>(())).ask(&ListTools, &Listing)?;

        Ok(())
    }

    fn start_next_rebuild(&mut self, tools_revision: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.pending_rebuilds.is_empty() {
            return self.restore_brought_back_or_finish(turn);
        }
        let rebuild = self.pending_rebuilds.remove(0);
        self.rebuild_generation = self.rebuild_generation.saturating_add(1);
        let generation = self.rebuild_generation;
        self.start_rebuild_module(generation, tools_revision, rebuild, 0, Vec::new(), turn)
    }

    fn start_rebuild_module(
        &mut self,
        generation: u32,
        tools_revision: u64,
        rebuild: PendingStageRebuild,
        module_index: u32,
        rebuilt_modules: Vec<Ref<Blob>>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(source) = usize::try_from(module_index).ok().and_then(|idx| rebuild.sources.get(idx)).cloned() else {
            return self.begin_reading_rebuilt_modules(generation, tools_revision, rebuild, rebuilt_modules, turn);
        };
        match source {
            RebuildSource::Build(origin) => {
                turn.to(path::<Journal>(())).ask(
                    &ReadArtifact { digest: origin.graph.digest() },
                    &ReadingArtifact::RebuildGraph { generation },
                )?;
                self.active_rebuild =
                    ActiveRebuild::ReadingGraph { generation, tools_revision, rebuild, module_index, rebuilt_modules };
                Ok(())
            }
            RebuildSource::CrateDir { tree, crate_dir } => self.dispatch_plan_crate_graph(
                generation,
                tools_revision,
                rebuild,
                module_index,
                rebuilt_modules,
                tree,
                crate_dir,
                None,
                turn,
            ),
        }
    }

    #[allow(clippy::too_many_arguments, reason = "explicit state-machine transition carrying rebuild context")]
    fn dispatch_plan_crate_graph(
        &mut self,
        generation: u32,
        tools_revision: u64,
        rebuild: PendingStageRebuild,
        module_index: u32,
        rebuilt_modules: Vec<Ref<Blob>>,
        tree: Ref<Tree>,
        crate_dir: Str,
        fallback_graph: Option<BuildGraph>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let req = PlanCrateGraph { tree, crate_dir, mode: PlanMode::Guest };
        if !Self::call_rebuild_tool(tools_revision, generation, RebuildToolStep::Plan, &req, turn)? {
            return self.fail_rebuild(&rebuild, &Str::from_static("engine blob store full for plan_crate_graph"), turn);
        }
        self.active_rebuild = ActiveRebuild::Planning {
            generation,
            tools_revision,
            rebuild,
            module_index,
            rebuilt_modules,
            tree,
            fallback_graph,
        };

        Ok(())
    }

    fn handle_rebuild_planned(
        &mut self,
        generation: u32,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (current_gen, tools_revision, rebuild, module_index, rebuilt_modules, tree, fallback_graph) =
            match mem::take(&mut self.active_rebuild) {
                ActiveRebuild::Planning {
                    generation,
                    tools_revision,
                    rebuild,
                    module_index,
                    rebuilt_modules,
                    tree,
                    fallback_graph,
                } => (generation, tools_revision, rebuild, module_index, rebuilt_modules, tree, fallback_graph),
                other => {
                    self.active_rebuild = other;
                    return Ok(());
                }
            };
        if current_gen != generation {
            self.active_rebuild = ActiveRebuild::Planning {
                generation: current_gen,
                tools_revision,
                rebuild,
                module_index,
                rebuilt_modules,
                tree,
                fallback_graph,
            };
            return Ok(());
        }

        let graph = match decode_tool_output::<BuildGraph, _>(answered, turn) {
            Ok(planned) => planned,
            Err(why) => match fallback_graph {
                Some(original) => {
                    turn.log(
                        Level::Info,
                        format_args!(
                            "plan_crate_graph for `{}` declined ({why}); rebuilding with recorded BuildGraph against current BASE_LAYER",
                            rebuild.label
                        ),
                    );
                    original
                }
                None => return self.fail_rebuild(&rebuild, &text!("plan_crate_graph failed: {why}"), turn),
            },
        };

        let req = RequestBuild { tree, graph };
        if !Self::call_rebuild_tool(tools_revision, generation, RebuildToolStep::Request, &req, turn)? {
            return self.fail_rebuild(&rebuild, &Str::from_static("engine blob store full for request_build"), turn);
        }
        self.active_rebuild =
            ActiveRebuild::Requesting { generation, tools_revision, rebuild, module_index, rebuilt_modules };

        Ok(())
    }

    fn handle_rebuild_requested(
        &mut self,
        generation: u32,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (current_gen, tools_revision, rebuild, module_index, rebuilt_modules) =
            match mem::take(&mut self.active_rebuild) {
                ActiveRebuild::Requesting { generation, tools_revision, rebuild, module_index, rebuilt_modules } => {
                    (generation, tools_revision, rebuild, module_index, rebuilt_modules)
                }
                other => {
                    self.active_rebuild = other;
                    return Ok(());
                }
            };
        if current_gen != generation {
            self.active_rebuild = ActiveRebuild::Requesting {
                generation: current_gen,
                tools_revision,
                rebuild,
                module_index,
                rebuilt_modules,
            };
            return Ok(());
        }

        let queued = match decode_tool_output::<BuildQueued, _>(answered, turn) {
            Ok(queued) => queued,
            Err(why) => return self.fail_rebuild(&rebuild, &text!("request_build failed: {why}"), turn),
        };
        let req = WaitForBuild { build: queued.build, timeout_millis: Some(REBUILD_WAIT_TIMEOUT_MILLIS) };
        if !Self::call_rebuild_tool(tools_revision, generation, RebuildToolStep::Wait, &req, turn)? {
            return self.fail_rebuild(&rebuild, &Str::from_static("engine blob store full for wait_for_build"), turn);
        }
        self.active_rebuild = ActiveRebuild::WaitingBuild {
            generation,
            tools_revision,
            rebuild,
            module_index,
            rebuilt_modules,
            build: queued.build,
        };

        Ok(())
    }

    fn handle_rebuild_waited(
        &mut self,
        generation: u32,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (current_gen, tools_revision, rebuild, module_index, mut rebuilt_modules, build) =
            match mem::take(&mut self.active_rebuild) {
                ActiveRebuild::WaitingBuild {
                    generation,
                    tools_revision,
                    rebuild,
                    module_index,
                    rebuilt_modules,
                    build,
                } => (generation, tools_revision, rebuild, module_index, rebuilt_modules, build),
                other => {
                    self.active_rebuild = other;
                    return Ok(());
                }
            };
        if current_gen != generation {
            self.active_rebuild = ActiveRebuild::WaitingBuild {
                generation: current_gen,
                tools_revision,
                rebuild,
                module_index,
                rebuilt_modules,
                build,
            };
            return Ok(());
        }

        let snapshot = match decode_tool_output::<BuildSnapshot, _>(answered, turn) {
            Ok(snapshot) => snapshot,
            Err(why) => return self.fail_rebuild(&rebuild, &text!("wait_for_build failed: {why}"), turn),
        };
        let Some(entry) = snapshot.ended.into_iter().find(|entry| entry.build == build) else {
            return self.fail_rebuild(&rebuild, &Str::from_static("Sabi rebuild did not finish before timeout"), turn);
        };
        let wasm = match entry.record.status {
            BuildStatus::Completed { wasm, .. } => wasm,
            BuildStatus::Failed { failed_crate, detail, diagnostics } => {
                let concise = format_rebuild_diagnostics(&failed_crate, &detail, &diagnostics);
                return self.fail_rebuild(&rebuild, &concise, turn);
            }
            BuildStatus::Running => {
                return self.fail_rebuild(&rebuild, &Str::from_static("Sabi rebuild is still running"), turn);
            }
        };

        rebuilt_modules.push(wasm);
        self.start_rebuild_module(
            generation,
            tools_revision,
            rebuild,
            module_index.saturating_add(1),
            rebuilt_modules,
            turn,
        )
    }

    fn begin_reading_rebuilt_modules(
        &mut self,
        generation: u32,
        tools_revision: u64,
        rebuild: PendingStageRebuild,
        rebuilt_modules: Vec<Ref<Blob>>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if rebuilt_modules.is_empty() {
            return self.fail_rebuild(&rebuild, &Str::from_static("Sabi rebuild produced no modules"), turn);
        }
        for (index, module) in (0_u32..).zip(&rebuilt_modules) {
            turn.to(path::<Journal>(())).ask(
                &ReadArtifact { digest: module.digest() },
                &ReadingArtifact::RebuildModule { generation, index },
            )?;
        }
        self.active_rebuild = ActiveRebuild::ReadingModules {
            generation,
            tools_revision,
            rebuild,
            rebuilt_modules,
            fetched: BTreeMap::new(),
        };

        Ok(())
    }

    fn pump_rebuild_pins(
        &mut self,
        generation: u32,
        tools_revision: u64,
        rebuild: PendingStageRebuild,
        rebuilt_modules: Vec<Ref<Blob>>,
        mut pins: Vec<RestoredPin>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if pins.is_empty() {
            return self.request_tools_for_next_rebuild(turn);
        }
        let current = pins.remove(0);
        let layer = resolve_stage_pin_layer(&current.name, Some(current.layer));
        let request = PinScreen { name: current.name.clone(), kind: current.kind.clone(), layer, at: current.at };
        turn.to(path::<Screens<D>>(())).ask(&request, &PinningStage::Rebuild { generation })?;
        self.active_rebuild =
            ActiveRebuild::Pinning { generation, tools_revision, rebuild, rebuilt_modules, current, remaining: pins };

        Ok(())
    }

    fn call_rebuild_tool<T: ToolSpec + Plain>(
        revision: u64,
        generation: u32,
        step: RebuildToolStep,
        payload: &T,
        turn: &mut Turn<'_, Self>,
    ) -> Result<bool, Fault> {
        let encoded = to_bytes(payload)?;
        let Ok(input) = turn.put(encoded) else {
            return Ok(false);
        };
        turn.to(path::<Tools>(())).ask(
            &CallTool { tool: Str::from_static(T::NAME), revision, input, caller: Caller::Owner },
            &CallingTool::Rebuilding { generation, step },
        )?;

        Ok(true)
    }

    fn fail_rebuild(
        &mut self,
        rebuild: &PendingStageRebuild,
        reason: &Str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.log(
            Level::Warn,
            format_args!(
                "automatic upgrade rebuild for stale stage `{}` failed ({reason}); original error: {}",
                rebuild.label, rebuild.failure_detail
            ),
        );
        Self::emit_stage_upgrade_failed(rebuild, reason, turn);
        self.request_tools_for_next_rebuild(turn)
    }

    fn abort_all_rebuilds(&mut self, reason: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let pending = mem::take(&mut self.pending_rebuilds);
        for rebuild in pending {
            turn.log(
                Level::Warn,
                format_args!(
                    "could not auto-rebuild stale stage `{}` ({reason}); original error: {}",
                    rebuild.label, rebuild.failure_detail
                ),
            );
            Self::emit_stage_upgrade_failed(&rebuild, reason, turn);
        }

        self.restore_brought_back_or_finish(turn)
    }

    fn emit_stage_upgrade_rebuilding(rebuild: &PendingStageRebuild, turn: &mut Turn<'_, Self>) {
        for pin in &rebuild.pins {
            Self::send_upgrade_notice(
                StageUpgradeState::Rebuilding {
                    stage: pin.stage,
                    kind: Str::copy_str(pin.kind.as_str()),
                    branch: rebuild.branch.clone(),
                    crate_dir: rebuild.crate_dir.clone(),
                },
                turn,
            );
        }
    }

    fn emit_stage_upgrade_failed(rebuild: &PendingStageRebuild, diagnostics: &Str, turn: &mut Turn<'_, Self>) {
        let capped = cap_diagnostics(diagnostics);
        if rebuild.pins.is_empty() {
            let name = rebuild.sources.iter().find_map(RebuildSource::target).unwrap_or(&rebuild.label);
            Self::report_restore_warning(
                text!("your `{name}` does not run on this version of Bloomery, and did not rebuild for it: {capped}"),
                turn,
            );
        }
        for pin in &rebuild.pins {
            Self::send_upgrade_notice(
                StageUpgradeState::Failed {
                    stage: pin.stage,
                    kind: Str::copy_str(pin.kind.as_str()),
                    branch: rebuild.branch.clone(),
                    crate_dir: rebuild.crate_dir.clone(),
                    diagnostics: capped.clone(),
                },
                turn,
            );
        }
    }

    fn send_upgrade_notice(state: StageUpgradeState, turn: &mut Turn<'_, Self>) {
        let _ = turn.to(path::<StageBus>(())).send(&StageUpgradeNotice { state });
    }
}

fn decode_tool_output<T: Plain, A>(answered: Answered<Called>, turn: &Turn<'_, A>) -> Result<T, Str> {
    let called = match answered {
        Answered::Yes(called) => called,
        Answered::No(why) => return Err(text!("Tools did not answer ({why:?})")),
    };
    match called {
        Called::Output(bytes) => {
            let raw = turn.read(&bytes);
            from_bytes::<T>(raw, &mut Budget::new(TOOL_OUTPUT_BYTES))
                .map_err(|error| text!("tool output did not decode: {error}"))
        }
        Called::Image { text: detail, .. } => Err(text!("unexpected image output ({detail})")),
        Called::Refused(why) => Err(why),
    }
}

const fn to_stage_pin_layer(layer: PinLayer) -> StagePinLayer {
    match layer {
        PinLayer::Back => StagePinLayer::Back,
        PinLayer::Board => StagePinLayer::Board,
        PinLayer::Top => StagePinLayer::Top,
    }
}

fn format_rebuild_diagnostics(failed_crate: &Str, detail: &Str, diagnostics: &Str) -> Str {
    let trimmed = diagnostics.as_str().trim();
    if trimmed.is_empty() {
        return text!("Sabi rebuild failed on `{failed_crate}`: {detail}");
    }
    cap_diagnostics(&text!("Sabi rebuild failed on `{failed_crate}`: {detail}\n{trimmed}"))
}

fn cap_diagnostics(raw: &Str) -> Str {
    let text_str = raw.as_str().trim();
    if text_str.len() <= MAX_UPGRADE_DIAGNOSTICS_BYTES {
        return Str::copy_str(text_str);
    }
    let mut end = MAX_UPGRADE_DIAGNOSTICS_BYTES;
    while end > 0 && !text_str.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &text_str[..end];
    text!("{prefix}\n… (diagnostics truncated)")
}

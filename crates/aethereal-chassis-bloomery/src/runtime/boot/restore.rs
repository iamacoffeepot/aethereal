//! Cold-restart restoration of deployed user stages onto `Library` and `Screens` with automatic upgrade-rebuild
//! queueing and graceful degradation.

use super::super::asked::Asked as _;
use super::super::queue::resolve_stage_pin_layer;
use super::scan::{RestoredPin, RestoredStageGroup};
use super::{Boot, PinningStage, PublishingStage, ReadingArtifact, Stage};
use aethereal_actor::{Answered, Bytes, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ProjectId, ReadArtifact};
use aethereal_bloomery_stage::{BindStageActor, StageBus, StageBusCommand, StageRuntimeFault};
use aethereal_data::{Bound, Str, text};
use aethereal_library::BytesPublished;
use aethereal_ui::{BoardReply, DefaultPins, PinLayer, PinScreen, Screens};
use core::mem;
use std::collections::BTreeMap;

/// Active in-flight stage-restoration step owned by [`Boot`].
#[derive(Debug, Clone, Default, Bound)]
#[kind(name = "bloomery.boot.active_restore")]
pub enum ActiveRestore {
    #[default]
    Idle,
    Reading {
        generation: u32,
        group: RestoredStageGroup,
        fetched: BTreeMap<u32, Bytes>,
    },
    Publishing {
        generation: u32,
        group: RestoredStageGroup,
    },
    Pinning {
        generation: u32,
        group: RestoredStageGroup,
        current: RestoredPin,
        remaining: Vec<RestoredPin>,
        failed_pins: Vec<(RestoredPin, Str)>,
    },
}

impl<D: DefaultPins> Boot<D> {
    /// Begins restoring the next deployed user stage group, or advances to background stage rebuilds when none remain.
    pub fn start_restore_or_finish(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(group) = self.take_next_restore_group() else {
            self.active_restore = ActiveRestore::Idle;
            return self.finish_foreground_boot(turn);
        };
        self.restore_generation = self.restore_generation.saturating_add(1);
        let generation = self.restore_generation;
        if group.modules.is_empty() {
            // What stands in for its modules is live, so its screens are pinned at once.
            self.stage = Stage::RestoringStages;
            let pins = group.pins.clone();
            return self.pump_restore_pins(generation, group, pins, Vec::new(), turn);
        }

        for (index, module) in (0_u32..).zip(&group.modules) {
            turn.to(path::<Journal>(())).ask(
                &ReadArtifact { digest: module.digest() },
                &ReadingArtifact::RestoreModule { generation, index },
            )?;
        }
        self.active_restore = ActiveRestore::Reading { generation, group, fetched: BTreeMap::new() };
        self.stage = Stage::RestoringStages;

        Ok(())
    }

    /// Handles one restored stage module `.wasm` blob read from `Journal`.
    pub fn handle_restore_module_read(
        &mut self,
        generation: u32,
        index: u32,
        answered: Answered<ArtifactRead>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let active = mem::take(&mut self.active_restore);
        let ActiveRestore::Reading { generation: current_gen, group, mut fetched } = active else {
            return Ok(());
        };
        if current_gen != generation {
            self.active_restore = ActiveRestore::Reading { generation: current_gen, group, fetched };
            return Ok(());
        }
        let Some(module_ref) = usize::try_from(index).ok().and_then(|i| group.modules.get(i).copied()) else {
            self.active_restore = ActiveRestore::Reading { generation: current_gen, group, fetched };
            return Ok(());
        };

        let wasm = match turn.artifact::<Blob>(module_ref.digest(), answered) {
            Ok(Blob(bytes)) => bytes,
            Err(why) => {
                let label = group_label(&group);
                Self::report_restore_warning(
                    text!("skipping restored stage `{label}`: could not read deployed module: {why}"),
                    turn,
                );
                return self.start_restore_or_finish(turn);
            }
        };
        let Ok(handle) = turn.put(wasm) else {
            let label = group_label(&group);
            Self::report_restore_warning(
                text!("skipping restored stage `{label}`: engine blob store had no room for deployed module"),
                turn,
            );
            return self.start_restore_or_finish(turn);
        };
        fetched.insert(index, handle);

        if fetched.len() == group.modules.len() {
            let modules: Vec<Bytes> = fetched.into_values().collect();
            self.publish_on_trial(modules, &group.screens, PublishingStage::Restore { generation }, turn)?;
            self.active_restore = ActiveRestore::Publishing { generation, group };
        } else {
            self.active_restore = ActiveRestore::Reading { generation, group, fetched };
        }

        Ok(())
    }

    /// Handles `Library::PublishBytes` for a restored deployed stage module group.
    pub fn handle_restore_published(
        &mut self,
        generation: u32,
        answered: Answered<BytesPublished>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let ActiveRestore::Publishing { generation: current_gen, group } = mem::take(&mut self.active_restore) else {
            return Ok(());
        };
        if current_gen != generation {
            self.active_restore = ActiveRestore::Publishing { generation: current_gen, group };
            return Ok(());
        }

        let label = group_label(&group);
        match answered {
            Answered::Yes(BytesPublished::Published { publish, made }) => {
                self.note_published_kinds(&made, turn);
                turn.log(
                    Level::Info,
                    format_args!(
                        "restored deployed stage `{label}` into Library (publish={publish}, pins={})",
                        group.pins.len()
                    ),
                );
                let pins = group.pins.clone();
                self.pump_restore_pins(generation, group, pins, Vec::new(), turn)
            }
            other => {
                let detail = text!("skipping restored stage `{label}`: Library refused deployed module ({other:?})");
                if is_rebuildable_publish_failure(&other)
                    && self.try_queue_stage_rebuild(&group, group.pins.clone(), detail.clone(), turn)
                {
                    return self.start_restore_or_finish(turn);
                }
                Self::report_restore_warning(detail, turn);
                self.start_restore_or_finish(turn)
            }
        }
    }

    /// Handles `Screens::PinScreen` for one restored user stage pin.
    pub fn handle_restore_pinned(
        &mut self,
        generation: u32,
        answered: Answered<BoardReply>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let (current_gen, group, current, remaining, mut failed_pins) = match mem::take(&mut self.active_restore) {
            ActiveRestore::Pinning { generation, group, current, remaining, failed_pins } => {
                (generation, group, current, remaining, failed_pins)
            }
            other => {
                self.active_restore = other;
                return Ok(());
            }
        };
        if current_gen != generation {
            self.active_restore =
                ActiveRestore::Pinning { generation: current_gen, group, current, remaining, failed_pins };
            return Ok(());
        }

        match answered {
            Answered::Yes(BoardReply::Pinned(pinned)) => {
                turn.log(
                    Level::Info,
                    format_args!(
                        "restored deployed stage pin `{}` (kind={}, layer={:?})",
                        pinned.name.key(),
                        pinned.kind,
                        pinned.layer
                    ),
                );
                if pinned.layer == PinLayer::Board {
                    let _ = turn
                        .to(path::<StageBus>(()))
                        .send(&BindStageActor { actor: pinned.actor, stage: current.stage });
                }
                Self::register_restored_board_stage(current.stage, pinned.layer, turn);
            }
            Answered::Yes(BoardReply::Refused(why)) if why.as_str().contains("already pinned") => {
                turn.log(
                    Level::Info,
                    format_args!("restored deployed stage pin `{}` is already pinned", current.name.key()),
                );
                let layer = resolve_stage_pin_layer(&current.name, Some(current.layer)).unwrap_or(PinLayer::Board);
                Self::register_restored_board_stage(current.stage, layer, turn);
            }
            Answered::Yes(BoardReply::Refused(why)) if self.is_helper_refusal(&current.kind, why.as_str()) => {
                turn.log(
                    Level::Info,
                    format_args!("`{}` is a helper actor of its bundle, not a stage: {why}", current.kind),
                );
            }
            Answered::Yes(BoardReply::Refused(why))
                if is_rebuildable_pin_refusal(why.as_str()) && self.can_queue_stage_rebuild(&group) =>
            {
                failed_pins.push((current, why));
            }
            other => {
                Self::report_restore_warning(
                    text!("could not pin restored stage `{}` ({}): {other:?}", current.name.key(), current.kind),
                    turn,
                );
            }
        }

        self.pump_restore_pins(generation, group, remaining, failed_pins, turn)
    }

    fn pump_restore_pins(
        &mut self,
        generation: u32,
        group: RestoredStageGroup,
        mut pins: Vec<RestoredPin>,
        failed_pins: Vec<(RestoredPin, Str)>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if pins.is_empty() {
            if !failed_pins.is_empty() {
                let first_detail = failed_pins.first().map_or_else(
                    || Str::from_static("stage pin refused"),
                    |(pin, why)| text!("could not pin restored stage `{}` ({}): {why}", pin.name.key(), pin.kind),
                );
                let retry_pins: Vec<RestoredPin> = failed_pins.iter().map(|(pin, _)| pin.clone()).collect();
                if !self.try_queue_stage_rebuild(&group, retry_pins, first_detail, turn) {
                    for (pin, why) in failed_pins {
                        Self::report_restore_warning(
                            text!("could not pin restored stage `{}` ({}): {why}", pin.name.key(), pin.kind),
                            turn,
                        );
                    }
                }
            }
            return self.start_restore_or_finish(turn);
        }
        let current = pins.remove(0);
        let layer = resolve_stage_pin_layer(&current.name, Some(current.layer));
        let request = PinScreen { name: current.name.clone(), kind: current.kind.clone(), layer, at: current.at };
        turn.to(path::<Screens<D>>(())).ask(&request, &PinningStage::Restore { generation })?;
        self.active_restore = ActiveRestore::Pinning { generation, group, current, remaining: pins, failed_pins };

        Ok(())
    }

    fn take_next_restore_group(&mut self) -> Option<RestoredStageGroup> {
        if self.pending_restores.is_empty() {
            None
        } else {
            Some(self.pending_restores.remove(0))
        }
    }

    /// Registers a restored `Board`-layer user stage pin with [`StageBus`] so it always appears in `ProjectsSidebar`
    /// after restart, even if the restored stage actor does not actively call `StageBus::report_state`.
    pub fn register_restored_board_stage(stage: ProjectId, layer: PinLayer, turn: &mut Turn<'_, Self>) {
        if layer != PinLayer::Board {
            return;
        }
        let _ = turn
            .to(path::<StageBus>(()))
            .send(&StageBusCommand::RegisterRestoredStage { id: stage, title: Str::empty() });
    }

    /// Logs a restore warning and notifies `StageBus` when a restored stage cannot be recovered automatically.
    pub fn report_restore_warning(detail: Str, turn: &mut Turn<'_, Self>) {
        turn.log(Level::Warn, format_args!("{detail}"));
        let _ =
            turn.to(path::<StageBus>(())).send(&StageRuntimeFault { seq: 0, source: Str::from_static("boot"), detail });
    }
}

/// Human-readable label identifying one restored stage group in logs and fault messages.
pub fn group_label(group: &RestoredStageGroup) -> Str {
    group.pins.first().map_or_else(
        || group.modules.first().map_or_else(|| Str::from_static("stage"), |first_mod| text!("{}", first_mod.digest())),
        |first| Str::copy_str(first.name.key().as_str()),
    )
}

/// Whether a `Library::PublishBytes` failure indicates an incompatible or stale `.wasm` module that can be rebuilt
/// against the current `BASE_LAYER`.
pub fn is_rebuildable_publish_failure(answered: &Answered<BytesPublished>) -> bool {
    matches!(
        answered,
        Answered::Yes(BytesPublished::Unfit { .. } | BytesPublished::MakesNothing { .. } | BytesPublished::Refused)
    )
}

/// Whether a `Screens::PinScreen` refusal message indicates an ABI, root-dependency, protocol, config, or missing
/// head incompatibility caused by a Studio / `BASE_LAYER` upgrade.
#[must_use]
pub fn is_rebuildable_pin_refusal(reason: &str) -> bool {
    reason.contains("depends on missing root")
        || reason.contains("relies on a protocol that live root")
        || reason.contains("does not handle the `Pinned` protocol")
        || reason.contains("is not configured by `PinConfig`")
        || reason.contains("no code is published for")
        || reason.contains("does not stand beneath `Screens`")
}

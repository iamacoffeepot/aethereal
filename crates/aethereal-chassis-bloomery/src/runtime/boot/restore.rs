//! Cold-restart restoration of deployed user stages onto `Library` and `CorkBoard` with graceful degradation.

use super::super::asked::Asked as _;
use super::super::queue::resolve_stage_pin_layer;
use super::scan::{RestoredPin, RestoredStageGroup};
use super::{Boot, ReadingArtifact, RestoringPin, RestoringPublish, Stage};
use aethereal_actor::{Answered, Bytes, Fault, Level, Turn, path};
use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ReadArtifact};
use aethereal_bloomery_stage::{StageBus, StageRuntimeFault};
use aethereal_data::{Bound, Str, text};
use aethereal_library::{BytesPublished, Library, PublishBytes};
use aethereal_ui::{BoardReply, CorkBoard, DefaultPins, PinScreen};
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
        current: RestoredPin,
        remaining: Vec<RestoredPin>,
    },
}

impl<D: DefaultPins> Boot<D> {
    /// Begins restoring the next deployed user stage group, or finishes boot (and any startup `.bloom` import) when
    /// none remain.
    pub fn start_restore_or_finish(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(group) = self.take_next_restore_group() else {
            self.active_restore = ActiveRestore::Idle;
            return self.finish_or_open_bloom(turn);
        };
        if group.modules.is_empty() {
            return self.start_restore_or_finish(turn);
        }

        self.restore_generation = self.restore_generation.saturating_add(1);
        let generation = self.restore_generation;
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
            turn.to(path::<Library>(())).ask(&PublishBytes { modules }, &RestoringPublish { generation })?;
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
            Answered::Yes(BytesPublished::Published { publish, .. }) => {
                turn.log(
                    Level::Info,
                    format_args!(
                        "restored deployed stage `{label}` into Library (publish={publish}, pins={})",
                        group.pins.len()
                    ),
                );
                self.pump_restore_pins(generation, group.pins, turn)
            }
            other => {
                Self::report_restore_warning(
                    text!("skipping restored stage `{label}`: Library refused deployed module ({other:?})"),
                    turn,
                );
                self.start_restore_or_finish(turn)
            }
        }
    }

    /// Handles `CorkBoard::PinScreen` for one restored user stage pin.
    pub fn handle_restore_pinned(
        &mut self,
        generation: u32,
        answered: Answered<BoardReply>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let active = mem::take(&mut self.active_restore);
        let ActiveRestore::Pinning { generation: current_gen, current, remaining } = active else {
            return Ok(());
        };
        if current_gen != generation {
            self.active_restore = ActiveRestore::Pinning { generation: current_gen, current, remaining };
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
            }
            other => {
                Self::report_restore_warning(
                    text!("could not pin restored stage `{}` ({}): {other:?}", current.name.key(), current.kind),
                    turn,
                );
            }
        }

        self.pump_restore_pins(generation, remaining, turn)
    }

    fn pump_restore_pins(
        &mut self,
        generation: u32,
        mut pins: Vec<RestoredPin>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if pins.is_empty() {
            return self.start_restore_or_finish(turn);
        }
        let current = pins.remove(0);
        let layer = resolve_stage_pin_layer(&current.name, Some(current.layer));
        let request = PinScreen { name: current.name.clone(), kind: current.kind.clone(), layer, at: current.at };
        turn.to(path::<CorkBoard<D>>(())).ask(&request, &RestoringPin { generation })?;
        self.active_restore = ActiveRestore::Pinning { generation, current, remaining: pins };

        Ok(())
    }

    fn take_next_restore_group(&mut self) -> Option<RestoredStageGroup> {
        if self.pending_restores.is_empty() {
            None
        } else {
            Some(self.pending_restores.remove(0))
        }
    }

    fn report_restore_warning(detail: Str, turn: &mut Turn<'_, Self>) {
        turn.log(Level::Warn, format_args!("{detail}"));
        let _ =
            turn.to(path::<StageBus>(())).send(&StageRuntimeFault { seq: 0, source: Str::from_static("boot"), detail });
    }
}

fn group_label(group: &RestoredStageGroup) -> Str {
    group.pins.first().map_or_else(
        || group.modules.first().map_or_else(|| Str::from_static("stage"), |first_mod| text!("{}", first_mod.digest())),
        |first| Str::copy_str(first.name.key().as_str()),
    )
}

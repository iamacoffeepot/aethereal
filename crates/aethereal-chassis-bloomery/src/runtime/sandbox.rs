//! Bloomery tool [`BuildSandboxTool`] serving `open_build_ui_sandbox` and `control_stage_actor`:
//! - `open_build_ui_sandbox` resolves a completed Sabi build's compiled `.wasm` artifact from `BuildView` and `Journal`,
//!   then opens it locked inside [`UiSandbox`] via [`OpenUiSandboxBlob`] without moving any live `Library` head.
//! - `control_stage_actor` dispatches `StageControl` commands (`StepFrames`, `TriggerAction`) through [`StageBus`]
//!   directly to a sandboxed or live `StageActor` by `ActorPath` for declarative `test_screen` runs.

use crate::runtime::source::linked_build;
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, ProtocolRef, Reply, Turn, actor, path};
use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ReadArtifact, Seq};
use aethereal_bloomery_program::unpack;
pub use aethereal_bloomery_programs::{ControlStageActorTool, OpenBuildUiSandbox, SandboxStageCommand};
use aethereal_bloomery_reactor::{QueryView, Reactors, View, ViewQueried, to_bare};
use aethereal_bloomery_stage::{ControlStageActor, ControlStageActorReply, StageBus, StageControl};
use aethereal_bloomery_views::{BuildQuery, BuildSnapshot, BuildView};
use aethereal_data::{Bound, Budget, Plain, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Done, Tool, ToolSheet, ToolSpec, Tooling};
use aethereal_ui::{OpenUiSandboxBlob, UiSandbox, UiSandboxReply};
use std::collections::BTreeMap;

/// Maximum input bytes decoded for sandbox bridge tool calls.
const INPUT_BYTES: usize = 4096;

/// Configuration for [`BuildSandboxTool`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_sandbox_tool_config")]
pub struct BuildSandboxToolConfig;

/// Context kept while querying `BuildView` for a build's linked `.wasm` artifact ref.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_sandbox_querying")]
pub struct BuildSandboxQuerying {
    call: u64,
}

/// Context kept while reading a build's `.wasm` blob from `Journal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_sandbox_reading")]
pub struct BuildSandboxReading {
    call: u64,
}

/// Context kept while waiting for [`UiSandbox`] to stage and spawn the locked `.wasm` module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_sandbox_opening")]
pub struct BuildSandboxOpening {
    call: u64,
}

/// Context kept while waiting for [`StageBus`] to deliver a [`ControlStageActor`] command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_sandbox_controlling_stage")]
pub struct ControllingStage {
    call: u64,
}

/// Pending `open_build_ui_sandbox` request state.
#[derive(Bound)]
struct PendingBuildSandbox {
    held: Held<Called>,
    request: OpenBuildUiSandbox,
}

/// Toolbox worker serving `open_build_ui_sandbox` and `control_stage_actor`.
#[derive(Bound)]
#[kind(name = "bloomery.build_sandbox_tool")]
pub struct BuildSandboxTool {
    pending: BTreeMap<u64, PendingBuildSandbox>,
    stage_controls: BTreeMap<u64, Held<Called>>,
    next: u64,
}

#[actor(parent = Anywhere, depends(Journal, Reactors, UiSandbox, StageBus))]
impl BuildSandboxTool {
    fn begin(_: BuildSandboxToolConfig) -> Result<Self, Fault> {
        Ok(Self { pending: BTreeMap::new(), stage_controls: BTreeMap::new(), next: 0 })
    }

    /// Dispatches `open_build_ui_sandbox` and `control_stage_actor`.
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        if call.tool.as_str() == <ControlStageActorTool as ToolSpec>::NAME {
            let input = turn.read(&call.input);
            let request = match from_bytes::<ControlStageActorTool>(input, &mut Budget::new(INPUT_BYTES)) {
                Ok(request) => request,
                Err(fault) => {
                    return Ok(Reply::Now(Called::Refused(text!("invalid `control_stage_actor` input: {fault}"))));
                }
            };
            let command = match request.command {
                SandboxStageCommand::StepFrames(count) => StageControl::StepFrames(count),
                SandboxStageCommand::TriggerAction(action) => StageControl::TriggerAction(action),
            };
            let id = self.next;
            self.next += 1;
            let (held, later) = turn.hold();
            let ask = ControlStageActor { actor: request.actor, command };
            turn.to(path::<StageBus>(())).ask(&ask, &ControllingStage { call: id })?;
            self.stage_controls.insert(id, held);

            return Ok(Reply::Later(later));
        }

        if call.tool.as_str() != <OpenBuildUiSandbox as ToolSpec>::NAME {
            return Ok(Reply::Now(Called::Refused(text!("unknown build sandbox tool `{}`", call.tool))));
        }

        let input = turn.read(&call.input);
        let request = match from_bytes::<OpenBuildUiSandbox>(input, &mut Budget::new(INPUT_BYTES)) {
            Ok(request) => request,
            Err(fault) => {
                return Ok(Reply::Now(Called::Refused(text!("invalid `open_build_ui_sandbox` input: {fault}"))));
            }
        };

        let Ok(query_bytes) = to_bare(&BuildQuery::Build(Seq::new(request.build))) else {
            return Ok(Reply::Now(Called::Refused(text!("could not encode BuildView query"))));
        };
        let Ok(query) = turn.put(query_bytes) else {
            return Ok(Reply::Now(Called::Refused(text!("could not store BuildView query blob"))));
        };

        let id = self.next;
        self.next += 1;
        let (held, later) = turn.hold();
        turn.to(path::<Reactors>(()))
            .ask(&QueryView { view: BuildView::NAME, query }, &BuildSandboxQuerying { call: id })?;
        self.pending.insert(id, PendingBuildSandbox { held, request });

        Ok(Reply::Later(later))
    }

    /// Reads the build's linked `.wasm` artifact from `Journal` once `BuildView` responds.
    #[answer]
    fn view_queried(
        &mut self,
        (answered, BuildSandboxQuerying { call }): (Answered<ViewQueried>, BuildSandboxQuerying),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(entry) = self.pending.remove(&call) else {
            return Ok(());
        };

        let payload = match answered {
            Answered::Yes(ViewQueried::Answer { payload, .. }) => payload,
            Answered::Yes(other) => {
                turn.answer(entry.held, &Called::Refused(text!("BuildView query refused: {other:?}")))?;

                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(entry.held, &Called::Refused(text!("Reactors did not answer BuildView: {why:?}")))?;

                return Ok(());
            }
        };

        let snapshot = match unpack::<BuildSnapshot>(turn.read(&payload)) {
            Ok(snapshot) => snapshot,
            Err(fault) => {
                turn.answer(entry.held, &Called::Refused(text!("could not decode BuildSnapshot: {fault}")))?;

                return Ok(());
            }
        };

        let (wasm_ref, _) = match linked_build(&snapshot, Seq::new(entry.request.build)) {
            Ok(linked) => linked,
            Err(why) => {
                turn.answer(entry.held, &Called::Refused(why))?;

                return Ok(());
            }
        };

        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: wasm_ref.digest() }, &BuildSandboxReading { call })?;
        self.pending.insert(call, entry);

        Ok(())
    }

    /// Forwards the compiled `.wasm` bytes to [`UiSandbox`] via [`OpenUiSandboxBlob`].
    #[answer]
    fn artifact_read(
        &mut self,
        (answered, BuildSandboxReading { call }): (Answered<ArtifactRead>, BuildSandboxReading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(entry) = self.pending.remove(&call) else {
            return Ok(());
        };

        let payload = match answered {
            Answered::Yes(ArtifactRead::Found { payload, .. }) => payload,
            Answered::Yes(_) => {
                turn.answer(entry.held, &Called::Refused(text!("build `.wasm` artifact unavailable in Journal")))?;

                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(entry.held, &Called::Refused(text!("Journal did not answer ReadArtifact: {why:?}")))?;

                return Ok(());
            }
        };

        let Blob(raw_wasm) = match unpack::<Blob>(turn.read(&payload)) {
            Ok(blob) => blob,
            Err(fault) => {
                turn.answer(entry.held, &Called::Refused(text!("could not decode build `.wasm` blob: {fault}")))?;

                return Ok(());
            }
        };
        let Ok(module) = turn.put(raw_wasm) else {
            turn.answer(entry.held, &Called::Refused(text!("engine had no room to store build `.wasm` blob")))?;

            return Ok(());
        };

        let open = OpenUiSandboxBlob {
            kind: entry.request.kind.clone(),
            module,
            width: entry.request.width,
            height: entry.request.height,
            scale: entry.request.scale,
            name: entry.request.name.clone(),
        };
        turn.to(path::<UiSandbox>(())).ask(&open, &BuildSandboxOpening { call })?;
        self.pending.insert(call, entry);

        Ok(())
    }

    /// Returns the opened `SandboxInfo` to the tool caller.
    #[answer]
    fn sandbox_opened(
        &mut self,
        (answered, BuildSandboxOpening { call }): (Answered<UiSandboxReply>, BuildSandboxOpening),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(entry) = self.pending.remove(&call) else {
            return Ok(());
        };

        let called = match answered {
            Answered::Yes(UiSandboxReply::Opened(info)) => Called::output(turn, to_bytes(&info)?),
            Answered::Yes(UiSandboxReply::Closed) => Called::Refused(text!("sandbox closed unexpectedly during open")),
            Answered::Yes(UiSandboxReply::Refused(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("UiSandbox did not answer OpenUiSandboxBlob: {why:?}")),
        };
        turn.answer(entry.held, &called)?;

        Ok(())
    }

    /// Answers a `control_stage_actor` tool call once [`StageBus`] replies.
    #[answer]
    fn stage_controlled(
        &mut self,
        (answered, ControllingStage { call }): (Answered<ControlStageActorReply>, ControllingStage),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.stage_controls.remove(&call) else {
            return Ok(());
        };

        let called = match answered {
            Answered::Yes(ControlStageActorReply::Delivered) => Called::output(turn, to_bytes(&Done {})?),
            Answered::Yes(ControlStageActorReply::NotSubscribed(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("StageBus did not answer ControlStageActor: {why:?}")),
        };
        turn.answer(held, &called)?;

        Ok(())
    }
}

impl Tool for BuildSandboxTool {
    fn sheets() -> Vec<ToolSheet> {
        vec![ToolSheet::of_spec::<OpenBuildUiSandbox>(), ToolSheet::json_spec::<ControlStageActorTool>()]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

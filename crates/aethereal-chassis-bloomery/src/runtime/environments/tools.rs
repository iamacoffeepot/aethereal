//! Bloomery [`EnvironmentTools`] and [`EnvironmentScreenTools`] (`Tools` providers) exposing live interactive
//! [`Environments`] sessions, offscreen screen/build inspection, semantic UI driving, PNG capture, stage control, and
//! actor logs to agents, Desk, and tests (ADR-0037, ADR-0059, ADR-0077 Phases C1 & C2).

use super::{
    BLOOMERY_JOURNAL_OVERLAY_KIND, BLOOMERY_SCREENS_CONTROL_STAGE_CMD, BLOOMERY_SCREENS_DRIVE_CMD,
    BLOOMERY_SCREENS_INSPECT_CMD, BLOOMERY_SCREENS_KIND, BLOOMERY_SCREENS_LOGS_CMD, BLOOMERY_SCREENS_PIN_CMD,
    BLOOMERY_TREE_OVERLAY_KIND, ControlStageCmd, DriveScreenCmd, InspectScreenCmd, JournalOverlayMode, PinScreenCmd,
    ReadLogsCmd, StageBusSeed, TreeOverlayParams,
};
use crate::runtime::source::linked_build;
use aethereal_actor::{Answered, Anywhere, Bytes, Fault, Held, Reply, Turn, actor, path};
use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ReadArtifact, Ref, Seq};
use aethereal_bloomery_programs::{
    CaptureEnvironmentImage, CaptureLongest, CloseEnvironmentInput, ClosedEnvironmentOutput, ControlEnvironmentStage,
    ControlStageActorTool, DEFAULT_ENVIRONMENT_HEIGHT_PIXELS, DEFAULT_ENVIRONMENT_SCALE,
    DEFAULT_ENVIRONMENT_WIDTH_PIXELS, DriveEnvironmentScreen, EnvironmentPinSelection, EnvironmentScreenInfo,
    EnvironmentStageCommand, InspectEnvironment, ListEnvironmentsInput, OpenBuildEnvironment, OpenScreenEnvironment,
    ReadEnvironmentLogs, ToolOverlayFile,
};
use aethereal_bloomery_reactor::{QueryView, Reactors, View as _, ViewQueried, to_bare};
use aethereal_bloomery_stage::{
    ControlStageActor, ControlStageActorReply, ReadStageSnapshot, StageActorCommand, StageBus, StageControl,
    StageHubSnapshot, StagePlayback,
};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_views::{BuildQuery, BuildSnapshot, BuildView};
use aethereal_data::{Bound, Budget, Digest, KeyName, KindName, Plain, Str, from_bytes, text, to_bytes};
use aethereal_environments::{
    CapabilitySpec, CaptureSessionFrame, ClockMode, CloseSession, CommandSession, DriveSessionInput, EnvironmentId,
    EnvironmentSpec, Environments, FilesAccess, FilesCapability, ListSessions, MAX_ENV_DIMENSION_PIXELS, ModuleSource,
    OpenSession, OverlayPersistence, RenderMode, ResetSession, ResizeSession, SessionClosed, SessionCommandReplied,
    SessionFrameCaptured, SessionInput, SessionInputApplied, SessionList, SessionOpened, SessionPlayback,
    SessionPlaybackSet, SessionReset, SessionResized, SessionStepped, SetSessionPlayback, StepSession,
};
use aethereal_library::{HeadBytes, Library, ReadHeadBytes};
use aethereal_render::{Crop, capture_image};
use aethereal_tools::{Called, Done, ToolSpec, tools};
use aethereal_ui::pixels::Pixels;
use aethereal_ui::{PinName, PinnedScreen};
use std::boxed::Box;
use std::collections::BTreeMap;
use std::vec::Vec;

/// Maximum input bytes decoded for an environment tool call (supports inline `.wasm` test modules up to 16 MiB).
const INPUT_BYTES: usize = 16 << 20;

/// Maximum bytes decoded from a `BuildView` snapshot or `Journal` artifact blob.
const ARTIFACT_BUDGET_BYTES: usize = 64 << 20;

/// Configuration for [`EnvironmentTools`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env_tools.config")]
pub struct EnvironmentToolsConfig;

/// Configuration for [`EnvironmentScreenTools`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env_screen_tools.config")]
pub struct EnvironmentScreenToolsConfig;

/// Module source accepted by `open_environment` (Rule 7: explicit enum, no `Option`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env_tools.module_source")]
pub enum ToolModuleSource {
    /// Content-addressed `.wasm` `Blob` artifact digest stored in Bloomery's `Journal`.
    Digest(Digest),
    /// Raw `.wasm` bytes supplied inline.
    InlineBytes(Vec<u8>),
}

/// File mount selection for `open_environment` (Rule 7: explicit enum, no `Option`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env_tools.tree_overlay")]
pub enum ToolTreeOverlay {
    /// No `Files` capability requested (unless `enable_library` requires an empty memory mount).
    #[default]
    None,
    /// Empty writable in-memory filesystem.
    EmptyMemory,
    /// Read-only view of a content-addressed `Ref<Tree>` from the parent `Journal`.
    ReadOnly(Ref<Tree>),
    /// Copy-on-write RAM overlay seeded from a content-addressed `Ref<Tree>` from the parent `Journal`.
    WritableOverlay(Ref<Tree>),
}

/// Child `Journal` isolation selection for `open_environment` (Rule 7: explicit enum, no `Option`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env_tools.journal_overlay")]
pub enum ToolJournalOverlay {
    /// Do not install a child `Journal` root.
    #[default]
    None,
    /// Install an empty RAM-only `OverlayVault` starting at `Seq::ZERO`.
    EmptyMemory,
    /// Install a read-only parent snapshot `OverlayVault` with private RAM writes.
    ParentSnapshotOverlay,
}

/// Open a live isolated child-`Engine` environment session.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env_tools.open_input")]
#[tool(name = "open_environment", output = SessionOpened)]
pub struct OpenEnvironmentInput {
    /// Guest scenario actor kind exported by one of `modules`.
    pub scenario_kind: KindName,
    /// Guest `.wasm` modules loaded into the child environment.
    pub modules: Vec<ToolModuleSource>,
    /// Offscreen width in pixels (`0` opens a CPU-only session without `Render`).
    pub width_pixels: u32,
    /// Offscreen height in pixels (`0` opens a CPU-only session without `Render`).
    pub height_pixels: u32,
    /// Install the in-memory `Library` root.
    pub enable_library: bool,
    /// Install the in-memory `Daemons` root (implies `Library`).
    pub enable_daemons: bool,
    /// Install Bloomery's dynamic `Screens` board root (requires `Render` and `Library`).
    pub enable_screens: bool,
    /// Optional-free file overlay configuration.
    pub tree_overlay: ToolTreeOverlay,
    /// Optional-free child journal isolation mode.
    pub journal_overlay: ToolJournalOverlay,
    /// Initial playback state (`Running` or `Paused`).
    pub playback: SessionPlayback,
    /// Target frame cadence in frames per second (`0` defaults to 60).
    pub target_fps: u32,
}

/// Step an interactive environment session forward by `frames` cycles (even while paused).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env_tools.step_input")]
#[tool(name = "step_environment", output = SessionStepped)]
pub struct StepEnvironmentInput {
    pub id: EnvironmentId,
    pub frames: u32,
}

/// Switch an interactive environment session between `Running` and `Paused`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env_tools.playback_input")]
#[tool(name = "set_environment_playback", output = SessionPlaybackSet)]
pub struct SetEnvironmentPlaybackInput {
    pub id: EnvironmentId,
    pub playback: SessionPlayback,
}

/// Drop the session child `Engine` and instantiate a fresh one from its original spec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env_tools.reset_input")]
#[tool(name = "reset_environment", output = SessionReset)]
pub struct ResetEnvironmentInput {
    pub id: EnvironmentId,
}

/// Resize an interactive GPU environment session offscreen viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env_tools.resize_input")]
#[tool(name = "resize_environment", output = SessionResized)]
pub struct ResizeEnvironmentInput {
    pub id: EnvironmentId,
    pub width_pixels: u32,
    pub height_pixels: u32,
}

/// Deliver pointer, keyboard, wheel, or focus-loss input events into a live environment.
#[derive(Debug, Clone, PartialEq, Plain, ToolSpec)]
#[kind(name = "bloomery.env_tools.drive_input")]
#[tool(name = "drive_environment", output = SessionInputApplied)]
pub struct DriveEnvironmentInput {
    pub id: EnvironmentId,
    pub events: Vec<SessionInput>,
}

/// Read back PNG bytes and BLAKE3 RGBA8 digest from a live environment session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env_tools.capture_input")]
#[tool(name = "capture_environment", output = CapturedEnvironmentOutput)]
pub struct CaptureEnvironmentInput {
    pub id: EnvironmentId,
}

/// Plain-data output returned by `capture_environment`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env_tools.captured_frame")]
pub struct CapturedEnvironmentOutput {
    pub id: EnvironmentId,
    pub label: Str,
    pub width_pixels: u32,
    pub height_pixels: u32,
    pub rgba_digest: Digest,
    pub png_bytes: Vec<u8>,
}

/// Ask correlation context for [`EnvironmentTools`] and [`EnvironmentScreenTools`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env_tools.call_ctx")]
pub struct EnvToolCallCtx {
    call: u64,
}

/// Toolbox worker serving general interactive [`Environments`] session tools (`open_environment`, `step_environment`,
/// `set_environment_playback`, `reset_environment`, `resize_environment`, `drive_environment`, `capture_environment`,
/// `close_environment`, `list_environments`).
///
/// Depends strictly on [`Environments`] so minimal programs and tests can mount it without Studio roots (ADR-0059).
#[derive(Bound)]
#[kind(name = "bloomery.env_tools")]
pub struct EnvironmentTools {
    pending: BTreeMap<u64, Held<Called>>,
    next: u64,
}

#[tools(host, async)]
#[actor(parent = Anywhere, depends(Environments))]
impl EnvironmentTools {
    fn begin(_: EnvironmentToolsConfig) -> Result<Self, Fault> {
        Ok(Self { pending: BTreeMap::new(), next: 1 })
    }

    /// Opens a live isolated child-`Engine` environment session.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn open_environment(
        &mut self,
        input: OpenEnvironmentInput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let mut spec =
            EnvironmentSpec::new(input.scenario_kind).with_clock(ClockMode::Realtime { target_fps: input.target_fps });

        for source in input.modules {
            let module = match source {
                ToolModuleSource::Digest(digest) => ModuleSource::Digest(digest),
                ToolModuleSource::InlineBytes(bytes) => {
                    let Ok(blob) = turn.put(bytes) else {
                        return Ok(Reply::Now(Called::Refused(Str::from_static(
                            "engine blob budget exhausted while staging module",
                        ))));
                    };
                    ModuleSource::Inline(blob)
                }
            };
            spec = spec.with_module(module);
        }

        if input.width_pixels > 0 || input.height_pixels > 0 {
            spec = spec.with_capability(CapabilitySpec::Render(RenderMode::Offscreen {
                width_pixels: input.width_pixels,
                height_pixels: input.height_pixels,
            }));
        }

        if input.enable_library || input.enable_daemons {
            spec = spec.with_capability(CapabilitySpec::Library);
        }
        if input.enable_daemons {
            spec = spec.with_capability(CapabilitySpec::Daemons);
        }

        match input.tree_overlay {
            ToolTreeOverlay::None => {}
            ToolTreeOverlay::EmptyMemory => {
                spec = spec.with_capability(CapabilitySpec::Files(FilesCapability::EmptyMemory));
            }
            ToolTreeOverlay::ReadOnly(tree) => {
                let encoded = to_bytes(&TreeOverlayParams { tree })?;
                let Ok(params) = turn.put(encoded) else {
                    return Ok(Reply::Now(Called::Refused(Str::from_static("blob budget exhausted"))));
                };
                spec = spec.with_capability(CapabilitySpec::Files(FilesCapability::HostMount {
                    kind: BLOOMERY_TREE_OVERLAY_KIND,
                    params,
                    access: FilesAccess::ReadOnly,
                }));
            }
            ToolTreeOverlay::WritableOverlay(tree) => {
                let encoded = to_bytes(&TreeOverlayParams { tree })?;
                let Ok(params) = turn.put(encoded) else {
                    return Ok(Reply::Now(Called::Refused(Str::from_static("blob budget exhausted"))));
                };
                spec = spec.with_capability(CapabilitySpec::Files(FilesCapability::HostMount {
                    kind: BLOOMERY_TREE_OVERLAY_KIND,
                    params,
                    access: FilesAccess::WritableOverlay,
                }));
            }
        }

        match input.journal_overlay {
            ToolJournalOverlay::None => {}
            ToolJournalOverlay::EmptyMemory => {
                let encoded = to_bytes(&JournalOverlayMode::EmptyMemory)?;
                let Ok(config) = turn.put(encoded) else {
                    return Ok(Reply::Now(Called::Refused(Str::from_static("blob budget exhausted"))));
                };
                spec = spec.with_capability(CapabilitySpec::Custom { kind: BLOOMERY_JOURNAL_OVERLAY_KIND, config });
            }
            ToolJournalOverlay::ParentSnapshotOverlay => {
                let encoded = to_bytes(&JournalOverlayMode::ParentSnapshotOverlay)?;
                let Ok(config) = turn.put(encoded) else {
                    return Ok(Reply::Now(Called::Refused(Str::from_static("blob budget exhausted"))));
                };
                spec = spec.with_capability(CapabilitySpec::Custom { kind: BLOOMERY_JOURNAL_OVERLAY_KIND, config });
            }
        }

        if input.enable_screens {
            let Ok(config) = turn.put(Vec::new()) else {
                return Ok(Reply::Now(Called::Refused(Str::from_static("blob budget exhausted"))));
            };
            spec = spec.with_capability(CapabilitySpec::Custom { kind: BLOOMERY_SCREENS_KIND, config });
        }

        let (call, later) = self.hold_call(turn);
        turn.to(path::<Environments>(()))
            .ask(&OpenSession { spec, playback: input.playback }, &EnvToolCallCtx { call })?;

        Ok(Reply::Later(later))
    }

    /// Steps an interactive environment session forward by `frames` deterministic cycles (even while `Paused`).
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn step_environment(
        &mut self,
        input: StepEnvironmentInput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let (call, later) = self.hold_call(turn);
        turn.to(path::<Environments>(()))
            .ask(&StepSession { id: input.id, frames: input.frames }, &EnvToolCallCtx { call })?;

        Ok(Reply::Later(later))
    }

    /// Switches an interactive environment session between `Running` and `Paused`.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn set_environment_playback(
        &mut self,
        input: SetEnvironmentPlaybackInput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let (call, later) = self.hold_call(turn);
        turn.to(path::<Environments>(()))
            .ask(&SetSessionPlayback { id: input.id, playback: input.playback }, &EnvToolCallCtx { call })?;

        Ok(Reply::Later(later))
    }

    /// Resets an interactive environment session by dropping its child `Engine` and booting fresh from its spec.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn reset_environment(
        &mut self,
        input: ResetEnvironmentInput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let (call, later) = self.hold_call(turn);
        turn.to(path::<Environments>(())).ask(&ResetSession { id: input.id }, &EnvToolCallCtx { call })?;

        Ok(Reply::Later(later))
    }

    /// Resizes an interactive GPU environment session's offscreen viewport.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn resize_environment(
        &mut self,
        input: ResizeEnvironmentInput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let (call, later) = self.hold_call(turn);
        turn.to(path::<Environments>(())).ask(
            &ResizeSession { id: input.id, width_pixels: input.width_pixels, height_pixels: input.height_pixels },
            &EnvToolCallCtx { call },
        )?;

        Ok(Reply::Later(later))
    }

    /// Delivers pointer, keyboard, wheel, or focus-loss input events into a live environment session.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn drive_environment(
        &mut self,
        input: DriveEnvironmentInput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let (call, later) = self.hold_call(turn);
        turn.to(path::<Environments>(()))
            .ask(&DriveSessionInput { id: input.id, events: input.events }, &EnvToolCallCtx { call })?;

        Ok(Reply::Later(later))
    }

    /// Captures the live offscreen framebuffer of an environment session as PNG bytes and BLAKE3 RGBA8 digest.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn capture_environment(
        &mut self,
        input: CaptureEnvironmentInput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let (call, later) = self.hold_call(turn);
        turn.to(path::<Environments>(())).ask(&CaptureSessionFrame { id: input.id }, &EnvToolCallCtx { call })?;

        Ok(Reply::Later(later))
    }

    /// Closes an interactive environment session, releases its GPU texture, and optionally returns its file diff.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn close_environment(
        &mut self,
        input: CloseEnvironmentInput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let (call, later) = self.hold_call(turn);
        turn.to(path::<Environments>(()))
            .ask(&CloseSession { id: input.id, persistence: input.persistence }, &EnvToolCallCtx { call })?;

        Ok(Reply::Later(later))
    }

    /// Lists all active interactive environment sessions.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn list_environments(
        &mut self,
        _: ListEnvironmentsInput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let (call, later) = self.hold_call(turn);
        turn.to(path::<Environments>(())).ask(&ListSessions, &EnvToolCallCtx { call })?;

        Ok(Reply::Later(later))
    }

    #[answer]
    fn on_opened(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<SessionOpened>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.finish_plain(call, answered, "open_environment", turn)
    }

    #[answer]
    fn on_stepped(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<SessionStepped>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.finish_plain(call, answered, "step_environment", turn)
    }

    #[answer]
    fn on_playback_set(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<SessionPlaybackSet>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.finish_plain(call, answered, "set_environment_playback", turn)
    }

    #[answer]
    fn on_reset(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<SessionReset>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.finish_plain(call, answered, "reset_environment", turn)
    }

    #[answer]
    fn on_resized(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<SessionResized>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.finish_plain(call, answered, "resize_environment", turn)
    }

    #[answer]
    fn on_driven(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<SessionInputApplied>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.finish_plain(call, answered, "drive_environment", turn)
    }

    #[answer]
    fn on_captured(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<SessionFrameCaptured>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.pending.remove(&call) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(SessionFrameCaptured::Captured { id, frame }) => {
                let output = CapturedEnvironmentOutput {
                    id,
                    label: frame.label,
                    width_pixels: frame.width_pixels,
                    height_pixels: frame.height_pixels,
                    rgba_digest: frame.rgba_digest,
                    png_bytes: turn.read(&frame.png).to_vec(),
                };
                Called::output(turn, to_bytes(&output)?)
            }
            Answered::Yes(SessionFrameCaptured::Error { reason }) => Called::Refused(reason),
            Answered::No(why) => Called::Refused(text!("capture_environment ask failed: {why:?}")),
        };
        turn.answer(held, &called)?;

        Ok(())
    }

    #[answer]
    fn on_closed(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<SessionClosed>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.pending.remove(&call) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(SessionClosed::Closed { id, diff }) => {
                let written = diff
                    .written
                    .into_iter()
                    .map(|file| ToolOverlayFile { path: file.path, bytes: turn.read(&file.bytes).to_vec() })
                    .collect();
                let output = ClosedEnvironmentOutput { id, written, removed: diff.removed };
                Called::output(turn, to_bytes(&output)?)
            }
            Answered::Yes(SessionClosed::Error { reason }) => Called::Refused(reason),
            Answered::No(why) => Called::Refused(text!("close_environment ask failed: {why:?}")),
        };
        turn.answer(held, &called)?;

        Ok(())
    }

    #[answer]
    fn on_listed(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<SessionList>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.finish_plain(call, answered, "list_environments", turn)
    }
}

impl EnvironmentTools {
    fn hold_call(&mut self, turn: &mut Turn<'_, Self>) -> (u64, aethereal_actor::Later<Called>) {
        let call = self.next;
        self.next = self.next.saturating_add(1);
        let (held, later) = turn.hold();
        self.pending.insert(call, held);

        (call, later)
    }

    fn finish_plain<T: Plain>(
        &mut self,
        call: u64,
        answered: Answered<T>,
        name: &str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.pending.remove(&call) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(value) => Called::output(turn, to_bytes(&value)?),
            Answered::No(why) => Called::Refused(text!("{name} ask failed: {why:?}")),
        };
        turn.answer(held, &called)?;

        Ok(())
    }
}

/// Normalized screen parameters carried across `open_screen_environment` / `open_build_environment`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.env_screen_tools.open_params")]
struct ScreenOpenParams {
    kind: KindName,
    width_pixels: u32,
    height_pixels: u32,
    scale: f32,
    name: EnvironmentPinSelection,
    locked_blob: bool,
}

/// Explicit state machine for in-flight Bloomery screen/build/stage environment calls (Rule 7).
#[derive(Bound)]
#[kind(name = "bloomery.env_screen_tools.pending_call")]
enum PendingScreenCall {
    /// `control_stage_actor` waiting on live `StageBus`.
    LiveStageControl(Held<Called>),
    /// `capture_environment_image` waiting on `CaptureSessionFrame` before optional crop/downscale -> `Called::Image`.
    CaptureImage { held: Held<Called>, crop: Crop, longest: CaptureLongest },
    /// `open_build_environment` waiting on parent `Reactors::QueryView(BuildView)`.
    QueryingBuild { held: Held<Called>, build: u64, params: ScreenOpenParams },
    /// `open_build_environment` waiting on parent `Journal::ReadArtifact` for the build's `.wasm` blob.
    ReadingBuildBlob { held: Held<Called>, params: ScreenOpenParams },
    /// `open_screen_environment` waiting on parent `Library::ReadHeadBytes`.
    ReadingHeadBytes { held: Held<Called>, params: ScreenOpenParams },
    /// Waiting on parent `StageBus::ReadStageSnapshot` before opening the child `Engine`.
    ReadingStageSnapshot { held: Held<Called>, module: Bytes, params: ScreenOpenParams },
    /// Waiting on `Environments::OpenSession` before pinning the screen onto child `Screens`.
    OpeningScreenSession { held: Held<Called>, stage_snapshot: StageBusSeed, params: ScreenOpenParams },
    /// Waiting on `Environments::CommandSession(BLOOMERY_SCREENS_PIN_CMD)` to finish pinning the screen.
    PinningScreen { held: Held<Called>, id: EnvironmentId, params: ScreenOpenParams },
    /// Waiting on `Environments::CommandSession` whose raw `Plain` reply bytes map directly to `Called::Output`.
    ForwardCommandOutput(Held<Called>),
}

/// Toolbox worker serving Bloomery's offscreen screen/build verification and stage control tools
/// (`open_screen_environment`, `open_build_environment`, `inspect_environment`, `drive_environment_screen`,
/// `capture_environment_image`, `control_environment_stage`, `read_environment_logs`, `control_stage_actor`).
#[derive(Bound)]
#[kind(name = "bloomery.env_screen_tools")]
pub struct EnvironmentScreenTools {
    pending: BTreeMap<u64, PendingScreenCall>,
    next: u64,
}

#[tools(host, async)]
#[actor(parent = Anywhere, depends(Environments, Journal, Reactors, Library, StageBus))]
impl EnvironmentScreenTools {
    fn begin(_: EnvironmentScreenToolsConfig) -> Result<Self, Fault> {
        Ok(Self { pending: BTreeMap::new(), next: 1 })
    }

    /// Opens an isolated child-`Engine` offscreen environment running a published screen kind from live `Library`.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn open_screen_environment(
        &mut self,
        input: OpenScreenEnvironment,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let params = match normalize_screen_open(
            input.kind.clone(),
            input.width_pixels,
            input.height_pixels,
            input.scale,
            input.name,
            false,
        ) {
            Ok(params) => params,
            Err(why) => return Ok(Reply::Now(Called::Refused(why))),
        };

        let (call, held, later) = self.allocate_call(turn);
        self.pending.insert(call, PendingScreenCall::ReadingHeadBytes { held, params });
        turn.to(path::<Library>(())).ask(&ReadHeadBytes { kind: input.kind }, &EnvToolCallCtx { call })?;

        Ok(Reply::Later(later))
    }

    /// Opens an isolated child-`Engine` offscreen environment locked to a completed Sabi build's `.wasm` artifact.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn open_build_environment(
        &mut self,
        input: OpenBuildEnvironment,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let params = match normalize_screen_open(
            input.kind,
            input.width_pixels,
            input.height_pixels,
            input.scale,
            input.name,
            true,
        ) {
            Ok(params) => params,
            Err(why) => return Ok(Reply::Now(Called::Refused(why))),
        };

        let Ok(query_bytes) = to_bare(&BuildQuery::Build(Seq::new(input.build))) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("could not encode BuildView query"))));
        };
        let Ok(query) = turn.put(query_bytes) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("could not store BuildView query blob"))));
        };

        let (call, held, later) = self.allocate_call(turn);
        self.pending.insert(call, PendingScreenCall::QueryingBuild { held, build: input.build, params });
        turn.to(path::<Reactors>(())).ask(&QueryView { view: BuildView::NAME, query }, &EnvToolCallCtx { call })?;

        Ok(Reply::Later(later))
    }

    /// Inspects the pinned UI screen inside an isolated child-`Engine` environment.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn inspect_environment(
        &mut self,
        input: InspectEnvironment,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let cmd = InspectScreenCmd {
            name: EnvironmentPinSelection::Default,
            focus: input.focus,
            include_non_interactive: input.include_non_interactive,
        };
        let encoded = to_bytes(&cmd)?;
        let Ok(payload) = turn.put(encoded) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("blob budget exhausted"))));
        };

        let (call, held, later) = self.allocate_call(turn);
        self.pending.insert(call, PendingScreenCall::ForwardCommandOutput(held));
        turn.to(path::<Environments>(())).ask(
            &CommandSession { id: input.id, command: BLOOMERY_SCREENS_INSPECT_CMD, payload },
            &EnvToolCallCtx { call },
        )?;

        Ok(Reply::Later(later))
    }

    /// Dispatches a semantic or synthetic `SandboxAction` onto the pinned screen inside an isolated environment.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn drive_environment_screen(
        &mut self,
        input: DriveEnvironmentScreen,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let cmd = DriveScreenCmd { name: EnvironmentPinSelection::Default, action: input.action };
        let encoded = to_bytes(&cmd)?;
        let Ok(payload) = turn.put(encoded) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("blob budget exhausted"))));
        };

        let (call, held, later) = self.allocate_call(turn);
        self.pending.insert(call, PendingScreenCall::ForwardCommandOutput(held));
        turn.to(path::<Environments>(())).ask(
            &CommandSession { id: input.id, command: BLOOMERY_SCREENS_DRIVE_CMD, payload },
            &EnvToolCallCtx { call },
        )?;

        Ok(Reply::Later(later))
    }

    /// Captures the live offscreen framebuffer of an environment as a PNG image attachment (`Called::Image`).
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn capture_environment_image(
        &mut self,
        input: CaptureEnvironmentImage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        if let CaptureLongest::MaxPixels(0) = input.longest {
            return Ok(Reply::Now(Called::Refused(Str::from_static("`longest` must be at least 1 pixel"))));
        }

        let (call, held, later) = self.allocate_call(turn);
        self.pending.insert(call, PendingScreenCall::CaptureImage { held, crop: input.crop, longest: input.longest });
        turn.to(path::<Environments>(())).ask(&CaptureSessionFrame { id: input.id }, &EnvToolCallCtx { call })?;

        Ok(Reply::Later(later))
    }

    /// Dispatches a `StagePlayback` or `StageControl` command to a stage actor inside an isolated environment.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn control_environment_stage(
        &mut self,
        input: ControlEnvironmentStage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let cmd = ControlStageCmd { actor: input.actor, command: input.command };
        let encoded = to_bytes(&cmd)?;
        let Ok(payload) = turn.put(encoded) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("blob budget exhausted"))));
        };

        let (call, held, later) = self.allocate_call(turn);
        self.pending.insert(call, PendingScreenCall::ForwardCommandOutput(held));
        turn.to(path::<Environments>(())).ask(
            &CommandSession { id: input.id, command: BLOOMERY_SCREENS_CONTROL_STAGE_CMD, payload },
            &EnvToolCallCtx { call },
        )?;

        Ok(Reply::Later(later))
    }

    /// Reads recent `Warn`/`Error`/fault log lines for an actor inside an isolated environment.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn read_environment_logs(
        &mut self,
        input: ReadEnvironmentLogs,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let cmd = ReadLogsCmd { actor: input.actor, most: input.most };
        let encoded = to_bytes(&cmd)?;
        let Ok(payload) = turn.put(encoded) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("blob budget exhausted"))));
        };

        let (call, held, later) = self.allocate_call(turn);
        self.pending.insert(call, PendingScreenCall::ForwardCommandOutput(held));
        turn.to(path::<Environments>(())).ask(
            &CommandSession { id: input.id, command: BLOOMERY_SCREENS_LOGS_CMD, payload },
            &EnvToolCallCtx { call },
        )?;

        Ok(Reply::Later(later))
    }

    /// Dispatches a `StagePlayback` or `StageControl` command directly to a subscribed live stage actor on `StageBus`.
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn control_stage_actor(
        &mut self,
        request: ControlStageActorTool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let command = match request.command {
            EnvironmentStageCommand::StepFrames(count) => StageActorCommand::Playback(StagePlayback::StepFrames(count)),
            EnvironmentStageCommand::TriggerAction(action) => {
                StageActorCommand::Control(StageControl::TriggerAction(action))
            }
        };
        let (call, held, later) = self.allocate_call(turn);
        self.pending.insert(call, PendingScreenCall::LiveStageControl(held));
        let ask = ControlStageActor { actor: request.actor, command };
        turn.to(path::<StageBus>(())).ask(&ask, &EnvToolCallCtx { call })?;

        Ok(Reply::Later(later))
    }

    #[answer]
    fn on_head_bytes(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<HeadBytes>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingScreenCall::ReadingHeadBytes { held, params }) = self.pending.remove(&call) else {
            return Ok(());
        };
        let module = match answered {
            Answered::Yes(HeadBytes::Found { module }) => module,
            Answered::Yes(HeadBytes::NotFound) => {
                turn.answer(
                    held,
                    &Called::Refused(text!("no published `.wasm` module in Library for `{}`", params.kind)),
                )?;
                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(held, &Called::Refused(text!("Library did not answer ReadHeadBytes: {why:?}")))?;
                return Ok(());
            }
        };

        self.request_stage_snapshot_or_open(call, held, module, params, turn)
    }

    #[answer]
    fn on_view_queried(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<ViewQueried>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingScreenCall::QueryingBuild { held, build, params }) = self.pending.remove(&call) else {
            return Ok(());
        };
        let payload = match answered {
            Answered::Yes(ViewQueried::Answer { payload, .. }) => payload,
            Answered::Yes(other) => {
                turn.answer(held, &Called::Refused(text!("BuildView query refused: {other:?}")))?;
                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(held, &Called::Refused(text!("Reactors did not answer BuildView: {why:?}")))?;
                return Ok(());
            }
        };

        let snapshot = match unpack_artifact::<BuildSnapshot>(turn.read(&payload)) {
            Ok(snapshot) => snapshot,
            Err(why) => {
                turn.answer(held, &Called::Refused(text!("could not decode BuildSnapshot: {why}")))?;
                return Ok(());
            }
        };

        let (wasm_ref, _) = match linked_build(&snapshot, Seq::new(build)) {
            Ok(linked) => linked,
            Err(why) => {
                turn.answer(held, &Called::Refused(why))?;
                return Ok(());
            }
        };

        self.pending.insert(call, PendingScreenCall::ReadingBuildBlob { held, params });
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: wasm_ref.digest() }, &EnvToolCallCtx { call })?;

        Ok(())
    }

    #[answer]
    fn on_artifact_read(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<ArtifactRead>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingScreenCall::ReadingBuildBlob { held, params }) = self.pending.remove(&call) else {
            return Ok(());
        };
        let payload = match answered {
            Answered::Yes(ArtifactRead::Found { payload, .. }) => payload,
            Answered::Yes(_) => {
                turn.answer(held, &Called::Refused(Str::from_static("build `.wasm` artifact unavailable in Journal")))?;
                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(held, &Called::Refused(text!("Journal did not answer ReadArtifact: {why:?}")))?;
                return Ok(());
            }
        };

        let Blob(raw_wasm) = match unpack_artifact::<Blob>(turn.read(&payload)) {
            Ok(blob) => blob,
            Err(why) => {
                turn.answer(held, &Called::Refused(text!("could not decode build `.wasm` blob: {why}")))?;
                return Ok(());
            }
        };
        let Ok(module) = turn.put(raw_wasm) else {
            turn.answer(held, &Called::Refused(Str::from_static("engine had no room to store build `.wasm` blob")))?;
            return Ok(());
        };

        self.request_stage_snapshot_or_open(call, held, module, params, turn)
    }

    #[answer]
    fn on_stage_snapshot(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<StageHubSnapshot>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingScreenCall::ReadingStageSnapshot { held, module, params }) = self.pending.remove(&call) else {
            return Ok(());
        };
        let stage_snapshot = match answered {
            Answered::Yes(snapshot) => StageBusSeed::Snapshot(Box::new(snapshot)),
            Answered::No(_) => StageBusSeed::Empty,
        };

        self.open_screen_child_session(call, held, module, stage_snapshot, params, turn)
    }

    #[answer]
    fn on_opened(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<SessionOpened>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingScreenCall::OpeningScreenSession { held, stage_snapshot, params }) = self.pending.remove(&call)
        else {
            return Ok(());
        };
        let info = match answered {
            Answered::Yes(SessionOpened::Opened { info }) => info,
            Answered::Yes(SessionOpened::Refused { reason }) => {
                turn.answer(held, &Called::Refused(reason))?;
                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(held, &Called::Refused(text!("Environments did not answer OpenSession: {why:?}")))?;
                return Ok(());
            }
        };

        let pin_name = match &params.name {
            EnvironmentPinSelection::Named(name) => name.clone(),
            EnvironmentPinSelection::Default => default_env_pin_name(info.id),
        };
        let pin_cmd = PinScreenCmd { kind: params.kind.clone(), name: pin_name, scale: params.scale, stage_snapshot };
        let encoded = to_bytes(&pin_cmd)?;
        let Ok(payload) = turn.put(encoded) else {
            turn.answer(held, &Called::Refused(Str::from_static("blob budget exhausted")))?;
            return Ok(());
        };

        self.pending.insert(call, PendingScreenCall::PinningScreen { held, id: info.id, params });
        turn.to(path::<Environments>(())).ask(
            &CommandSession { id: info.id, command: BLOOMERY_SCREENS_PIN_CMD, payload },
            &EnvToolCallCtx { call },
        )?;

        Ok(())
    }

    #[answer]
    fn on_command_replied(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<SessionCommandReplied>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.pending.remove(&call) else {
            return Ok(());
        };
        match pending {
            PendingScreenCall::PinningScreen { held, id, params } => {
                let payload = match answered {
                    Answered::Yes(SessionCommandReplied::Replied { payload, .. }) => payload,
                    Answered::Yes(SessionCommandReplied::Error { reason }) => {
                        turn.to(path::<Environments>(())).ask(
                            &CloseSession { id, persistence: OverlayPersistence::Discard },
                            &EnvToolCallCtx { call: 0 },
                        )?;
                        turn.answer(held, &Called::Refused(reason))?;
                        return Ok(());
                    }
                    Answered::No(why) => {
                        turn.answer(held, &Called::Refused(text!("Environments did not answer pin command: {why:?}")))?;
                        return Ok(());
                    }
                };
                let pinned: PinnedScreen = match from_bytes(turn.read(&payload), &mut Budget::new(INPUT_BYTES)) {
                    Ok(pinned) => pinned,
                    Err(err) => {
                        turn.answer(held, &Called::Refused(text!("invalid PinnedScreen reply: {err:?}")))?;
                        return Ok(());
                    }
                };
                let info = EnvironmentScreenInfo {
                    id,
                    name: pinned.name,
                    kind: pinned.kind,
                    width_pixels: params.width_pixels,
                    height_pixels: params.height_pixels,
                    scale: params.scale,
                    locked_blob: params.locked_blob,
                    actor: pinned.actor,
                };
                let called = Called::output(turn, to_bytes(&info)?);
                turn.answer(held, &called)?;
            }
            PendingScreenCall::ForwardCommandOutput(held) => {
                let called = match answered {
                    Answered::Yes(SessionCommandReplied::Replied { payload, .. }) => Called::Output(payload),
                    Answered::Yes(SessionCommandReplied::Error { reason }) => Called::Refused(reason),
                    Answered::No(why) => Called::Refused(text!("environment command ask failed: {why:?}")),
                };
                turn.answer(held, &called)?;
            }
            other => {
                refuse_screen_pending(other, Str::from_static("unexpected CommandSession reply"), turn)?;
            }
        }

        Ok(())
    }

    #[answer]
    fn on_captured(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<SessionFrameCaptured>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingScreenCall::CaptureImage { held, crop, longest }) = self.pending.remove(&call) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(SessionFrameCaptured::Captured { frame, .. }) => {
                encode_captured_image(frame.png, frame.width_pixels, frame.height_pixels, crop, longest, turn)
            }
            Answered::Yes(SessionFrameCaptured::Error { reason }) => Called::Refused(reason),
            Answered::No(why) => Called::Refused(text!("capture_environment_image ask failed: {why:?}")),
        };
        turn.answer(held, &called)?;

        Ok(())
    }

    #[answer]
    fn on_closed_cleanup(
        &mut self,
        (_answered, _ctx): (Answered<SessionClosed>, EnvToolCallCtx),
        _: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        Ok(())
    }

    #[answer]
    fn on_stage_controlled(
        &mut self,
        (answered, EnvToolCallCtx { call }): (Answered<ControlStageActorReply>, EnvToolCallCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingScreenCall::LiveStageControl(held)) = self.pending.remove(&call) else {
            return Ok(());
        };
        let called = match answered {
            Answered::Yes(ControlStageActorReply::Delivered) => Called::output(turn, to_bytes(&Done {})?),
            Answered::Yes(ControlStageActorReply::NotSubscribed(why) | ControlStageActorReply::Unsupported(why)) => {
                Called::Refused(why)
            }
            Answered::No(why) => Called::Refused(text!("StageBus did not answer ControlStageActor: {why:?}")),
        };
        turn.answer(held, &called)?;

        Ok(())
    }
}

impl EnvironmentScreenTools {
    fn allocate_call(&mut self, turn: &mut Turn<'_, Self>) -> (u64, Held<Called>, aethereal_actor::Later<Called>) {
        let call = self.next;
        self.next = self.next.saturating_add(1);
        let (held, later) = turn.hold();

        (call, held, later)
    }

    fn request_stage_snapshot_or_open(
        &mut self,
        call: u64,
        held: Held<Called>,
        module: Bytes,
        params: ScreenOpenParams,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let is_fixture = matches!(
            &params.name,
            EnvironmentPinSelection::Named(pin) if pin.key().as_str().starts_with("fixture-")
        );
        if is_fixture {
            return self.open_screen_child_session(call, held, module, StageBusSeed::Empty, params, turn);
        }

        self.pending.insert(call, PendingScreenCall::ReadingStageSnapshot { held, module, params });
        turn.to(path::<StageBus>(())).ask(&ReadStageSnapshot, &EnvToolCallCtx { call })?;

        Ok(())
    }

    fn open_screen_child_session(
        &mut self,
        call: u64,
        held: Held<Called>,
        module: Bytes,
        stage_snapshot: StageBusSeed,
        params: ScreenOpenParams,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Ok(screens_cfg) = turn.put(Vec::new()) else {
            turn.answer(held, &Called::Refused(Str::from_static("blob budget exhausted")))?;
            return Ok(());
        };
        let spec = EnvironmentSpec::host_driven()
            .with_clock(ClockMode::Realtime { target_fps: 60 })
            .with_module(ModuleSource::Inline(module))
            .with_capability(CapabilitySpec::Render(RenderMode::Offscreen {
                width_pixels: params.width_pixels,
                height_pixels: params.height_pixels,
            }))
            .with_capability(CapabilitySpec::Library)
            .with_capability(CapabilitySpec::Custom { kind: BLOOMERY_SCREENS_KIND, config: screens_cfg });

        self.pending.insert(call, PendingScreenCall::OpeningScreenSession { held, stage_snapshot, params });
        turn.to(path::<Environments>(()))
            .ask(&OpenSession { spec, playback: SessionPlayback::Paused }, &EnvToolCallCtx { call })?;

        Ok(())
    }
}

fn refuse_screen_pending(
    pending: PendingScreenCall,
    reason: Str,
    turn: &mut Turn<'_, EnvironmentScreenTools>,
) -> Result<(), Fault> {
    let held = match pending {
        PendingScreenCall::LiveStageControl(held)
        | PendingScreenCall::CaptureImage { held, .. }
        | PendingScreenCall::QueryingBuild { held, .. }
        | PendingScreenCall::ReadingBuildBlob { held, .. }
        | PendingScreenCall::ReadingHeadBytes { held, .. }
        | PendingScreenCall::ReadingStageSnapshot { held, .. }
        | PendingScreenCall::OpeningScreenSession { held, .. }
        | PendingScreenCall::PinningScreen { held, .. }
        | PendingScreenCall::ForwardCommandOutput(held) => held,
    };
    turn.answer(held, &Called::Refused(reason))?;

    Ok(())
}

fn normalize_screen_open(
    kind: KindName,
    width_pixels: u32,
    height_pixels: u32,
    scale: f32,
    name: EnvironmentPinSelection,
    locked_blob: bool,
) -> Result<ScreenOpenParams, Str> {
    let width_pixels = if width_pixels == 0 {
        DEFAULT_ENVIRONMENT_WIDTH_PIXELS
    } else {
        width_pixels
    };
    let height_pixels = if height_pixels == 0 {
        DEFAULT_ENVIRONMENT_HEIGHT_PIXELS
    } else {
        height_pixels
    };
    if width_pixels > MAX_ENV_DIMENSION_PIXELS || height_pixels > MAX_ENV_DIMENSION_PIXELS {
        return Err(text!(
            "offscreen environment dimensions {width_pixels}x{height_pixels} exceed max {MAX_ENV_DIMENSION_PIXELS}"
        ));
    }
    let scale = if scale == 0.0 {
        DEFAULT_ENVIRONMENT_SCALE
    } else {
        scale
    };
    if !scale.is_finite() || scale <= 0.0 {
        return Err(text!("UI scale must be finite and positive, got {scale}"));
    }

    Ok(ScreenOpenParams { kind, width_pixels, height_pixels, scale, name, locked_blob })
}

fn default_env_pin_name(id: EnvironmentId) -> PinName {
    let label = text!("env-{}", id.0);
    KeyName::parse(label.as_str()).map_or_else(|| PinName::new("env"), PinName::of)
}

fn unpack_artifact<T: Plain>(bytes: &[u8]) -> Result<T, Str> {
    from_bytes(bytes, &mut Budget::new(ARTIFACT_BUDGET_BYTES)).map_err(|err| text!("{err:?}"))
}

fn encode_captured_image(
    png: Bytes,
    width_pixels: u32,
    height_pixels: u32,
    crop: Crop,
    longest: CaptureLongest,
    turn: &mut Turn<'_, EnvironmentScreenTools>,
) -> Called {
    if crop == Crop::Whole && longest == CaptureLongest::Native {
        return Called::Image { png, text: text!("{width_pixels}x{height_pixels}") };
    }

    let decoded = match Pixels::decode(turn.read(&png)) {
        Ok(pixels) => pixels,
        Err(why) => return Called::Refused(text!("could not decode captured PNG: {why:?}")),
    };
    let (frame_w, frame_h) = decoded.size();
    let region = crop.region(frame_w, frame_h);
    if region.width == 0
        || region.height == 0
        || region.x.saturating_add(region.width) > frame_w
        || region.y.saturating_add(region.height) > frame_h
    {
        return Called::Refused(text!(
            "crop {}x{} at ({}, {}) exceeds frame {frame_w}x{frame_h}",
            region.width,
            region.height,
            region.x,
            region.y
        ));
    }

    let (out_w, out_h) = match longest {
        CaptureLongest::Native => (region.width, region.height),
        CaptureLongest::MaxPixels(limit) => capture_image::sent_size(region.width, region.height, limit),
    };
    let rgb = if (out_w, out_h) == (region.width, region.height) {
        capture_image::cut(decoded.rgba(), frame_w, region)
    } else {
        capture_image::shrunk(decoded.rgba(), frame_w, region, out_w, out_h)
    };
    let encoded = match capture_image::png(&rgb, out_w, out_h, Vec::new()) {
        Ok(bytes) => bytes,
        Err(why) => return Called::Refused(text!("could not encode PNG: {why:?}")),
    };
    let Ok(blob) = turn.put(encoded) else {
        return Called::Refused(Str::from_static("engine blob budget exhausted while storing PNG"));
    };

    Called::Image { png: blob, text: text!("{out_w}x{out_h}") }
}

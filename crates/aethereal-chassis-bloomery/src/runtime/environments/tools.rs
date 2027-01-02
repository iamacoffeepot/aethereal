//! Bloomery [`EnvironmentTools`] (`Tools` provider) exposing live interactive [`Environments`] sessions to agents,
//! Desk, and tests (ADR-0037, ADR-0077 Phase C1).

use super::{
    BLOOMERY_JOURNAL_OVERLAY_KIND, BLOOMERY_SCREENS_KIND, BLOOMERY_TREE_OVERLAY_KIND, JournalOverlayMode,
    TreeOverlayParams,
};
use aethereal_actor::{Answered, Anywhere, Fault, Held, Reply, Turn, actor, path};
use aethereal_bloomery_journal::Ref;
use aethereal_bloomery_tree::Tree;
use aethereal_data::{Bound, Digest, FilePath, KindName, Plain, Str, text, to_bytes};
use aethereal_environments::{
    CapabilitySpec, CaptureSessionFrame, ClockMode, CloseSession, DriveSessionInput, EnvironmentId, EnvironmentSpec,
    Environments, FilesAccess, FilesCapability, ListSessions, ModuleSource, OpenSession, OverlayPersistence,
    RenderMode, ResetSession, ResizeSession, SessionClosed, SessionFrameCaptured, SessionInput, SessionInputApplied,
    SessionList, SessionOpened, SessionPlayback, SessionPlaybackSet, SessionReset, SessionResized, SessionStepped,
    SetSessionPlayback, StepSession,
};
use aethereal_tools::{Called, ToolSpec, tools};
use std::collections::BTreeMap;
use std::vec::Vec;

/// Maximum input bytes decoded for an environment tool call (supports inline `.wasm` test modules up to 16 MiB).
const INPUT_BYTES: usize = 16 << 20;

/// Configuration for [`EnvironmentTools`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env_tools.config")]
pub struct EnvironmentToolsConfig;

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

/// Close an interactive environment session, release its GPU texture, and optionally return its overlay diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env_tools.close_input")]
#[tool(name = "close_environment", output = ClosedEnvironmentOutput)]
pub struct CloseEnvironmentInput {
    pub id: EnvironmentId,
    pub persistence: OverlayPersistence,
}

/// One written overlay file returned by `close_environment`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env_tools.overlay_file")]
pub struct ToolOverlayFile {
    pub path: FilePath,
    pub bytes: Vec<u8>,
}

/// Plain-data output returned by `close_environment`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env_tools.closed_output")]
pub struct ClosedEnvironmentOutput {
    pub id: EnvironmentId,
    pub written: Vec<ToolOverlayFile>,
    pub removed: Vec<FilePath>,
}

/// List all active interactive environment sessions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.env_tools.list_input")]
#[tool(name = "list_environments", output = SessionList)]
pub struct ListEnvironmentsInput;

/// Ask correlation context for [`EnvironmentTools`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env_tools.call_ctx")]
pub struct EnvToolCallCtx {
    call: u64,
}

/// Toolbox worker serving Bloomery's interactive [`Environments`] tools (`open_environment`, `step_environment`,
/// `set_environment_playback`, `reset_environment`, `resize_environment`, `drive_environment`, `capture_environment`,
/// `close_environment`, `list_environments`).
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

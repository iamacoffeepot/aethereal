//! The [`Environments`] host root actor declaration (ADR-0006, ADR-0072, ADR-0077).
//!
//! Every build sees [`Environments`] (erased in non-`host` builds via `erase(without = "host")`) so WASM guest actors
//! can declare `depends(Environments)` or `depends(Environments as EnvironmentsProtocol)` and speak one-shot or
//! interactive session commands at `path::<Environments>(())` without linking any host runtime.

use crate::{
    CapabilityList, CaptureSessionFrame, CloseSession, CommandSession, DriveSessionInput, EnvironmentResult,
    EnvironmentSpec, ListCapabilities, ListSessions, OpenSession, OverlayPersistence, ResetSession, ResizeSession,
    RunEnvironment, SessionClosed, SessionCommandReplied, SessionFrameCaptured, SessionInput, SessionInputApplied,
    SessionList, SessionOpened, SessionPlayback, SessionPlaybackSet, SessionReset, SessionResized, SessionStepped,
    SessionTexture, SetSessionPlayback, StepSession,
};
use aethereal_actor::{ActorRef, Bytes, Given, Handle, Held, Reply, actor};
use aethereal_data::{Bound, KindName, Plain};
use aethereal_render::Renderer;
use alloc::collections::{BTreeMap, VecDeque};
use alloc::vec::Vec;
#[cfg(feature = "host")]
use {
    crate::host::{
        EnvRunner, EnvSession, EnvironmentHost, RunCompleted, RunJobContext, SessionOpCompleted, SessionOpJobContext,
        SessionTickContext, TextureAdoptContext, TextureRebindContext,
    },
    crate::{EnvironmentId, SessionInfo},
    aethereal_actor::{Answered, Beginning, Fault, Slept, Turn},
    aethereal_render::{SharedTextureAdopted, SharedTextureRebound},
};

/// Concurrency lane governing which permit pool a child environment consumes (ADR-0077 Phase B).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.run_lane")]
pub enum RunLane {
    /// CPU-only universe (no `Render` capability): scheduled against `max_concurrent_cpu`.
    Cpu,
    /// Offscreen GPU universe (`CapabilitySpec::Render`): scheduled against `max_concurrent_gpu` (default `1`).
    Gpu,
}

/// Optional-free parent `Renderer` attachment for zero-copy `Given<SharedTexture>` adoption (ADR-0029, ADR-0059,
/// ADR-0077 Phase C; Rule 7: no `Option<ActorRef<Renderer>>`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.parent_renderer")]
pub enum ParentRenderer {
    /// No parent `Renderer` is wired (e.g. headless programs); sessions expose `SessionTexture::Unbound`.
    #[default]
    None,
    /// Parent `Renderer` actor; GPU sessions adopt, rebind, mark dirty, and release `Given<SharedTexture>` zero-copy.
    Present(ActorRef<Renderer>),
}

/// Per-caller round-robin fair queue state for one concurrency lane (CPU or GPU).
#[derive(Debug, Default, Bound)]
#[kind(name = "aether.env.fair_queue")]
pub(crate) struct FairQueue {
    pub(crate) caller_order: VecDeque<u64>,
    pub(crate) caller_queues: BTreeMap<u64, VecDeque<u64>>,
}

/// Explicit per-session busy/idle state (Rule 7: no `bool` + `Option` pairs).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_op_state")]
pub(crate) enum SessionOpState {
    #[default]
    Idle,
    QueuedForPermit,
    Busy,
}

/// Explicit per-session 60 Hz timer scheduling state (Rule 7).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_tick_state")]
pub(crate) enum SessionTickState {
    #[default]
    Unscheduled,
    Scheduled,
}

/// Pending interactive session command waiting in per-session FIFO order.
#[derive(Bound)]
#[kind(name = "aether.env.queued_session_op")]
pub(crate) enum QueuedSessionOp {
    Step { frames: u32, held: Held<SessionStepped> },
    AutoStep,
    Drive { events: Vec<SessionInput>, held: Held<SessionInputApplied> },
    Capture { held: Held<SessionFrameCaptured> },
    Command { command: KindName, payload: Bytes, held: Held<SessionCommandReplied> },
    Resize { width_pixels: u32, height_pixels: u32, held: Held<SessionResized> },
    Reset { held: Held<SessionReset> },
    Close { persistence: OverlayPersistence, held: Held<SessionClosed> },
}

/// Explicit in-flight caller reply awaiting a blocking worker or parent `Renderer` rebind answer (Rule 7).
#[derive(Bound)]
#[kind(name = "aether.env.in_flight_session_reply")]
pub(crate) enum InFlightSessionReply {
    None,
    Step(Held<SessionStepped>),
    AutoStep,
    Drive(Held<SessionInputApplied>),
    Capture(Held<SessionFrameCaptured>),
    Command(Held<SessionCommandReplied>),
    Resize(Held<SessionResized>),
    Reset(Held<SessionReset>),
    Close(Held<SessionClosed>),
}

/// Explicit lifecycle phase for an [`OpenSession`] request awaiting worker boot or texture adoption (Rule 7).
#[aethereal_data::kind(name = "aether.env.open_session_phase", erase(without = "host"))]
#[derive(Bound)]
pub(crate) enum OpenSessionPhase {
    Queued { spec: EnvironmentSpec },
    Booting { worker: ActorRef<EnvSession> },
    AdoptingTexture,
}

/// Pending [`OpenSession`] record stored on [`Environments`] until boot and optional parent texture adoption finish.
#[aethereal_data::kind(name = "aether.env.pending_session_open", erase(without = "host"))]
#[derive(Bound)]
pub(crate) struct PendingSessionOpen {
    pub(crate) session_id: u64,
    pub(crate) held: Held<SessionOpened>,
    pub(crate) playback: SessionPlayback,
    pub(crate) lane: RunLane,
    pub(crate) target_fps: u32,
    pub(crate) phase: OpenSessionPhase,
}

/// Live interactive session metadata and per-session operation queue kept on [`Environments`].
#[aethereal_data::kind(name = "aether.env.live_session_record", erase(without = "host"))]
#[derive(Bound)]
pub(crate) struct LiveSessionRecord {
    pub(crate) id: u64,
    pub(crate) worker: ActorRef<EnvSession>,
    pub(crate) playback: SessionPlayback,
    pub(crate) lane: RunLane,
    pub(crate) target_fps: u32,
    pub(crate) width_pixels: u32,
    pub(crate) height_pixels: u32,
    pub(crate) frames_run: u64,
    pub(crate) shared_texture: SessionTexture,
    pub(crate) op_state: SessionOpState,
    pub(crate) tick_state: SessionTickState,
    pub(crate) in_flight: InFlightSessionReply,
    pub(crate) queued_ops: VecDeque<QueuedSessionOp>,
}

#[cfg(feature = "host")]
impl LiveSessionRecord {
    /// Snapshot of this session's public [`SessionInfo`].
    pub(crate) const fn info(&self) -> SessionInfo {
        SessionInfo {
            id: EnvironmentId(self.id),
            playback: self.playback,
            width_pixels: self.width_pixels,
            height_pixels: self.height_pixels,
            frames_run: self.frames_run,
            shared_texture: self.shared_texture,
        }
    }
}

/// Startup configuration for [`Environments`].
#[aethereal_data::kind(name = "aether.env.environments_config", erase(without = "host"))]
#[derive(Bound)]
pub struct EnvironmentsConfig {
    /// Host capability registry, shared guest runtime, and clock.
    pub host: Given<EnvironmentHost>,
    /// Maximum number of CPU-only child environments executing concurrently (`0` falls back to
    /// [`DEFAULT_MAX_CONCURRENT_CPU`](crate::DEFAULT_MAX_CONCURRENT_CPU)).
    pub max_concurrent_cpu: u32,
    /// Maximum number of GPU-enabled child environments executing concurrently (`0` falls back to
    /// [`DEFAULT_MAX_CONCURRENT_GPU`](crate::DEFAULT_MAX_CONCURRENT_GPU), which is `1`).
    pub max_concurrent_gpu: u32,
    /// Maximum number of concurrent live interactive sessions (`0` falls back to
    /// [`DEFAULT_MAX_SESSIONS`](crate::DEFAULT_MAX_SESSIONS), which is `4`).
    pub max_sessions: u32,
    /// Parent `Renderer` attachment for zero-copy `Given<SharedTexture>` adoption (`ParentRenderer::None` in headless
    /// programs without a `Renderer` root).
    pub parent_renderer: ParentRenderer,
}

/// Host root managing isolated one-shot and interactive child `Engine` executions behind a capability gate, split CPU
/// and 1-slot GPU concurrency permits, per-caller round-robin fair scheduling, and zero-copy shared GPU textures
/// (ADR-0077).
#[aethereal_data::kind(name = "aether.env.environments", erase(without = "host"))]
#[derive(Bound)]
pub struct Environments {
    pub(crate) host: Handle<EnvironmentHost>,
    pub(crate) max_concurrent_cpu: u32,
    pub(crate) max_concurrent_gpu: u32,
    pub(crate) max_sessions: u32,
    pub(crate) parent_renderer: ParentRenderer,
    pub(crate) next_id: u64,
    pub(crate) cpu_in_flight: u32,
    pub(crate) gpu_in_flight: u32,
    pub(crate) held: BTreeMap<u64, Held<EnvironmentResult>>,
    pub(crate) pending_specs: BTreeMap<u64, EnvironmentSpec>,
    pub(crate) cpu_queue: FairQueue,
    pub(crate) gpu_queue: FairQueue,
    pub(crate) sessions: BTreeMap<u64, LiveSessionRecord>,
    pub(crate) pending_opens: BTreeMap<u64, PendingSessionOpen>,
    pub(crate) session_cpu_ready: VecDeque<u64>,
    pub(crate) session_gpu_ready: VecDeque<u64>,
}

#[actor(spawns(EnvRunner, EnvSession), run(with = "host"))]
impl Environments {
    fn begin(config: EnvironmentsConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(config, turn)
    }

    #[request]
    fn run_environment(
        &mut self,
        request: RunEnvironment,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<EnvironmentResult>, Fault> {
        self.handle_run_environment(request, turn)
    }

    #[request]
    fn list_capabilities(&mut self, _: ListCapabilities, turn: &mut Turn<'_, Self>) -> Result<CapabilityList, Fault> {
        self.handle_list_capabilities(turn)
    }

    #[request]
    fn open_session(&mut self, request: OpenSession, turn: &mut Turn<'_, Self>) -> Result<Reply<SessionOpened>, Fault> {
        self.handle_open_session(request, turn)
    }

    #[request]
    fn step_session(
        &mut self,
        request: StepSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionStepped>, Fault> {
        self.handle_step_session(request, turn)
    }

    #[request]
    fn set_session_playback(
        &mut self,
        request: SetSessionPlayback,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SessionPlaybackSet, Fault> {
        self.handle_set_session_playback(request, turn)
    }

    #[request]
    fn reset_session(
        &mut self,
        request: ResetSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionReset>, Fault> {
        self.handle_reset_session(request, turn)
    }

    #[request]
    fn resize_session(
        &mut self,
        request: ResizeSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionResized>, Fault> {
        self.handle_resize_session(request, turn)
    }

    #[request]
    fn drive_session_input(
        &mut self,
        request: DriveSessionInput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionInputApplied>, Fault> {
        self.handle_drive_session_input(request, turn)
    }

    #[request]
    fn capture_session_frame(
        &mut self,
        request: CaptureSessionFrame,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionFrameCaptured>, Fault> {
        self.handle_capture_session_frame(request, turn)
    }

    #[request]
    fn command_session(
        &mut self,
        request: CommandSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionCommandReplied>, Fault> {
        self.handle_command_session(request, turn)
    }

    #[request]
    fn close_session(
        &mut self,
        request: CloseSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionClosed>, Fault> {
        self.handle_close_session(request, turn)
    }

    #[request]
    fn list_sessions(&mut self, _: ListSessions, turn: &mut Turn<'_, Self>) -> Result<SessionList, Fault> {
        self.handle_list_sessions(turn)
    }

    #[answer]
    fn run_completed(
        &mut self,
        (answered, context): (Answered<RunCompleted>, RunJobContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_run_completed(answered, context, turn)
    }

    #[answer]
    fn session_op_completed(
        &mut self,
        (answered, context): (Answered<SessionOpCompleted>, SessionOpJobContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_session_op_completed(answered, context, turn)
    }

    #[answer]
    fn shared_texture_adopted(
        &mut self,
        (answered, context): (Answered<SharedTextureAdopted>, TextureAdoptContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_shared_texture_adopted(answered, context, turn)
    }

    #[answer]
    fn shared_texture_rebound(
        &mut self,
        (answered, context): (Answered<SharedTextureRebound>, TextureRebindContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_shared_texture_rebound(answered, context, turn)
    }

    #[answer]
    fn session_tick(
        &mut self,
        (answered, context): (Answered<Slept>, SessionTickContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_session_tick(answered, context, turn)
    }
}

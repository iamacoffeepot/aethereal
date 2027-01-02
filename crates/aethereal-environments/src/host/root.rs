//! Host implementation of the [`Environments`] root actor, its ADR-0072 one-shot [`EnvRunner`] worker, and its
//! persistent ADR-0072 [`EnvSession`] child actor for stateful interactive playtest sessions
//! (ADR-0042, ADR-0072, ADR-0077).

use super::EnvironmentHost;
use super::raw::{
    RawCapabilitySpec, RawCapturedFrame, RawEnvironmentOutcome, RawEnvironmentSpec, RawEvidenceItem,
    RawFilesCapability, RawModuleSource, RawOverlayDiff, RawSeededFile,
};
use super::scheduler::{enqueue_fair, pop_next_fair};
use super::session::{LiveSession, SessionSlot, SessionSurfaceTexture};
use crate::root::{
    FairQueue, InFlightSessionReply, LiveSessionRecord, OpenSessionPhase, PendingSessionOpen, QueuedSessionOp,
    SessionOpState, SessionTickState,
};
use crate::{
    CapabilityList, CapabilitySpec, CaptureSessionFrame, CapturedFrame, ClockMode, CloseSession, CommandSession,
    DEFAULT_MAX_CONCURRENT_CPU, DEFAULT_MAX_CONCURRENT_GPU, DEFAULT_MAX_SESSIONS, DEFAULT_SESSION_FPS,
    DriveSessionInput, EnvironmentId, EnvironmentOutcome, EnvironmentResult, EnvironmentSpec, Environments,
    EnvironmentsConfig, EvidenceItem, FilesCapability, ModuleSource, OpenSession, OverlayDiff, OverlayPersistence,
    ParentRenderer, ResetSession, ResizeSession, RunEnvironment, RunLane, ScenarioConfig, SeededFile, SessionClosed,
    SessionCommandReplied, SessionFrameCaptured, SessionInput, SessionInputApplied, SessionList, SessionOpened,
    SessionPlayback, SessionPlaybackSet, SessionReset, SessionResized, SessionStepped, SessionTexture,
    SetSessionPlayback, StepSession,
};
use aethereal_actor::{
    Answered, Beginning, BlockingTurn, Fault, Given, Handle, Reply, Resource, Sleep, Slept, Spawn, Turn, actor,
};
use aethereal_data::{Bound, KindName, Plain, Str, text};
use aethereal_render::{
    AdoptSharedTexture, MarkSharedTextureDirty, RebindSharedTexture, Release, SharedTexture, SharedTextureAdopted,
    SharedTextureRebound,
};
use core::time::Duration;
use std::boxed::Box;
use std::collections::{BTreeMap, VecDeque};
use std::vec::Vec;

/// Correlation context stored when [`Environments`] asks an [`EnvRunner`] blocking worker to execute one one-shot run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.run_job_context")]
pub struct RunJobContext {
    pub id: u64,
    pub lane: RunLane,
}

/// Correlation context stored when [`Environments`] asks an [`EnvSession`] blocking actor to execute one interactive
/// session turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_op_job_context")]
pub struct SessionOpJobContext {
    pub session_id: u64,
    pub lane: RunLane,
    pub kind: SessionJobKind,
}

/// Identifies which interactive session operation an [`EnvSession`] turn is executing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_job_kind")]
pub enum SessionJobKind {
    Open,
    Step,
    AutoStep,
    Drive,
    Capture,
    Command,
    Resize,
    Reset,
    Close,
}

/// Correlation context stored when [`Environments`] asks parent `Renderer` to adopt a newly opened session's shared
/// GPU texture zero-copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.texture_adopt_context")]
pub struct TextureAdoptContext {
    pub session_id: u64,
}

/// Correlation context stored when [`Environments`] asks parent `Renderer` to rebind an existing session's adopted
/// `TextureId` after a resize or reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.texture_rebind_context")]
pub struct TextureRebindContext {
    pub session_id: u64,
}

/// Correlation context stored for a periodic non-blocking 60 Hz `Sleep` wakeup on a `Running` interactive session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_tick_context")]
pub struct SessionTickContext {
    pub session_id: u64,
}

/// Startup configuration for [`EnvRunner`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.runner_config")]
pub struct EnvRunnerConfig;

/// Request sent to [`EnvRunner`] to execute one one-shot sandboxed child environment on its blocking turn.
#[derive(Bound)]
#[kind(name = "aether.env.execute_environment")]
pub struct ExecuteEnvironment {
    pub id: u64,
    pub spec: Given<RawEnvironmentSpec>,
    pub host: Given<EnvironmentHost>,
}

/// Reply returned by [`EnvRunner`] once the one-shot child `Engine` finishes.
#[derive(Bound)]
#[kind(name = "aether.env.run_completed")]
pub struct RunCompleted {
    pub id: u64,
    pub outcome: Given<RawEnvironmentOutcome>,
}

/// Startup configuration for a persistent [`EnvSession`] blocking child actor.
#[derive(Bound)]
#[kind(name = "aether.env.session_config")]
pub struct EnvSessionConfig {
    pub host: Given<EnvironmentHost>,
    pub slot: Given<SessionSlot>,
}

/// Operation dispatched onto a persistent [`EnvSession`] blocking actor for one interactive turn.
#[derive(Bound)]
#[kind(name = "aether.env.session_worker_op")]
pub(crate) enum SessionWorkerOp {
    Open { spec: Given<RawEnvironmentSpec> },
    Step { frames: u32 },
    Drive { events: Vec<SessionInput> },
    Capture { label: Str },
    Command { command: KindName, payload: Given<RawCommandPayload> },
    Resize { width_pixels: u32, height_pixels: u32 },
    Reset,
    Close { persistence: OverlayPersistence },
}

/// Request sent to [`EnvSession`] to execute a single short-lived interactive session operation.
#[derive(Bound)]
#[kind(name = "aether.env.execute_session_op")]
pub struct ExecuteSessionOp {
    pub session_id: u64,
    pub(crate) op: SessionWorkerOp,
}

/// Host-side result produced by [`EnvSession::execute_session_op`] and returned as a `Given` resource.
pub(crate) enum SessionWorkerResult {
    Opened { width_pixels: u32, height_pixels: u32, frames_run: u64 },
    Stepped { frames_run: u32, total_frames: u64 },
    Driven { applied: u32, total_frames: u64 },
    Captured { frame: RawCapturedFrame },
    CommandReplied { payload: Vec<u8>, total_frames: u64 },
    Resized { width_pixels: u32, height_pixels: u32, total_frames: u64 },
    Reset { width_pixels: u32, height_pixels: u32, total_frames: u64 },
    Closed { diff: RawOverlayDiff },
    Error { reason: Str },
}

impl Resource for SessionWorkerResult {}

/// Host-side raw command payload handed to [`EnvSession`] via `Given`, matching `SessionWorkerOp::Open`.
pub(crate) struct RawCommandPayload(pub(crate) Vec<u8>);

impl Resource for RawCommandPayload {}

/// Optional-free shared GPU texture handed directly from [`EnvSession`] to [`Environments`] via typed actor mail
/// (Rule 7: no `Option<Given<SharedTexture>>`, zero side-tables or mutexes).
#[derive(Bound)]
#[kind(name = "aether.env.session_texture_gift")]
pub(crate) enum SessionTextureGift {
    None,
    Texture(Given<SharedTexture>),
}

/// Reply returned by [`EnvSession`] once a single interactive session operation finishes.
#[derive(Bound)]
#[kind(name = "aether.env.session_op_completed")]
pub struct SessionOpCompleted {
    pub session_id: u64,
    pub(crate) result: Given<SessionWorkerResult>,
    pub(crate) texture: SessionTextureGift,
}

/// ADR-0072 blocking child actor spawned by [`Environments`] to run one one-shot child `Engine` off the parent step
/// thread.
#[derive(Debug, Plain)]
#[kind(name = "aether.env.runner")]
pub struct EnvRunner;

#[actor(blocking, key = u64, parent = Environments)]
impl EnvRunner {
    fn begin(_: EnvRunnerConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn execute(
        &mut self,
        request: ExecuteEnvironment,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<RunCompleted, Fault> {
        let mut host_handle = turn.take(request.host)?;
        let mut spec_handle = turn.take(request.spec)?;
        let host = turn.open(&mut host_handle)?.clone();
        let spec = turn.open(&mut spec_handle)?.clone();
        let outcome = host.run_sync_with_cancel(&spec, &|| turn.is_cancelled());
        let outcome_handle = turn.keep(outcome)?;
        let given_outcome = turn.give(outcome_handle)?;
        turn.close();

        Ok(RunCompleted { id: request.id, outcome: given_outcome })
    }
}

/// Persistent ADR-0072 blocking child actor spawned once per open interactive session under [`Environments`].
///
/// Owns its [`LiveSession`] exclusively through [`Handle<SessionSlot>`] with zero `Arc`/`Mutex` synchronization and
/// holds zero `BlockingCrew` threads between turns: each `Open`, `Step`, `Drive`, `Capture`, `Resize`, `Reset`, or
/// `Close` request runs on one short blocking turn gated by [`Environments`]'s 1-slot GPU scheduler.
#[derive(Bound)]
#[kind(name = "aether.env.session_worker")]
pub struct EnvSession {
    host: Handle<EnvironmentHost>,
    slot: Handle<SessionSlot>,
}

#[actor(blocking, key = u64, parent = Environments)]
impl EnvSession {
    fn begin(config: EnvSessionConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let host = turn.take(config.host)?;
        let slot = turn.take(config.slot)?;

        Ok(Self { host, slot })
    }

    #[request]
    fn execute_session_op(
        &mut self,
        request: ExecuteSessionOp,
        turn: &mut BlockingTurn<'_, Self>,
    ) -> Result<SessionOpCompleted, Fault> {
        let host = turn.open(&mut self.host)?.clone();
        let mut should_close = false;
        let mut surface_texture = SessionSurfaceTexture::None;

        let result = match request.op {
            SessionWorkerOp::Open { spec } => {
                let mut spec_handle = turn.take(spec)?;
                let spec = turn.open(&mut spec_handle)?.clone();
                let _ = turn.give(spec_handle)?;
                let slot = turn.open(&mut self.slot)?;
                match LiveSession::open(&host, spec) {
                    Ok((session, texture)) => {
                        let (width_pixels, height_pixels) = session.dimensions();
                        let frames_run = session.frames_run();
                        *slot = SessionSlot::Alive(Box::new(session));
                        surface_texture = texture;

                        SessionWorkerResult::Opened { width_pixels, height_pixels, frames_run }
                    }
                    Err(reason) => {
                        *slot = SessionSlot::Closed;
                        should_close = true;

                        SessionWorkerResult::Error { reason }
                    }
                }
            }
            SessionWorkerOp::Step { frames } => {
                let slot = turn.open(&mut self.slot)?;
                match slot {
                    SessionSlot::Alive(live) => {
                        let (frames_run, total_frames) = live.step_frames(&host, frames);

                        SessionWorkerResult::Stepped { frames_run, total_frames }
                    }
                    SessionSlot::Unopened | SessionSlot::Closed => {
                        SessionWorkerResult::Error { reason: Str::from_static("environment session is not open") }
                    }
                }
            }
            SessionWorkerOp::Drive { events } => {
                let slot = turn.open(&mut self.slot)?;
                match slot {
                    SessionSlot::Alive(live) => match live.drive_input(&host, &events) {
                        Ok((applied, total_frames)) => SessionWorkerResult::Driven { applied, total_frames },
                        Err(reason) => SessionWorkerResult::Error { reason },
                    },
                    SessionSlot::Unopened | SessionSlot::Closed => {
                        SessionWorkerResult::Error { reason: Str::from_static("environment session is not open") }
                    }
                }
            }
            SessionWorkerOp::Capture { label } => {
                let slot = turn.open(&mut self.slot)?;
                match slot {
                    SessionSlot::Alive(live) => match live.capture_frame(label) {
                        Ok(frame) => SessionWorkerResult::Captured { frame },
                        Err(reason) => SessionWorkerResult::Error { reason },
                    },
                    SessionSlot::Unopened | SessionSlot::Closed => {
                        SessionWorkerResult::Error { reason: Str::from_static("environment session is not open") }
                    }
                }
            }
            SessionWorkerOp::Command { command, payload } => {
                let mut payload_handle = turn.take(payload)?;
                let raw_payload = core::mem::take(&mut turn.open(&mut payload_handle)?.0);
                let _ = turn.give(payload_handle)?;
                let slot = turn.open(&mut self.slot)?;
                match slot {
                    SessionSlot::Alive(live) => match live.execute_command(&host, &command, &raw_payload) {
                        Ok((reply, total_frames)) => {
                            SessionWorkerResult::CommandReplied { payload: reply, total_frames }
                        }
                        Err(reason) => SessionWorkerResult::Error { reason },
                    },
                    SessionSlot::Unopened | SessionSlot::Closed => {
                        SessionWorkerResult::Error { reason: Str::from_static("environment session is not open") }
                    }
                }
            }
            SessionWorkerOp::Resize { width_pixels, height_pixels } => {
                let slot = turn.open(&mut self.slot)?;
                match slot {
                    SessionSlot::Alive(live) => match live.resize(&host, width_pixels, height_pixels) {
                        Ok((width_pixels, height_pixels, total_frames, new_texture)) => {
                            surface_texture = SessionSurfaceTexture::Texture(new_texture);

                            SessionWorkerResult::Resized { width_pixels, height_pixels, total_frames }
                        }
                        Err(reason) => SessionWorkerResult::Error { reason },
                    },
                    SessionSlot::Unopened | SessionSlot::Closed => {
                        SessionWorkerResult::Error { reason: Str::from_static("environment session is not open") }
                    }
                }
            }
            SessionWorkerOp::Reset => {
                let slot = turn.open(&mut self.slot)?;
                match slot {
                    SessionSlot::Alive(live) => match live.reset(&host) {
                        Ok((width_pixels, height_pixels, total_frames, texture)) => {
                            surface_texture = texture;

                            SessionWorkerResult::Reset { width_pixels, height_pixels, total_frames }
                        }
                        Err(reason) => SessionWorkerResult::Error { reason },
                    },
                    SessionSlot::Unopened | SessionSlot::Closed => {
                        SessionWorkerResult::Error { reason: Str::from_static("environment session is not open") }
                    }
                }
            }
            SessionWorkerOp::Close { persistence } => {
                should_close = true;
                let slot = turn.open(&mut self.slot)?;
                match core::mem::replace(slot, SessionSlot::Closed) {
                    SessionSlot::Alive(live) => SessionWorkerResult::Closed { diff: live.close(persistence) },
                    SessionSlot::Unopened | SessionSlot::Closed => {
                        SessionWorkerResult::Error { reason: Str::from_static("environment session is already closed") }
                    }
                }
            }
        };

        let texture = match surface_texture {
            SessionSurfaceTexture::Texture(raw) => {
                let handle = turn.keep(SharedTexture(raw))?;
                SessionTextureGift::Texture(turn.give(handle)?)
            }
            SessionSurfaceTexture::None => SessionTextureGift::None,
        };
        let result_handle = turn.keep(result)?;
        let given_result = turn.give(result_handle)?;
        if should_close {
            turn.close();
        }

        Ok(SessionOpCompleted { session_id: request.session_id, result: given_result, texture })
    }
}

impl Environments {
    /// Initializes [`Environments`] with its host registry, concurrency permit limits, session cap, and parent
    /// `Renderer` attachment.
    pub(crate) fn handle_begin(config: EnvironmentsConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let host = turn.take(config.host)?;
        let max_concurrent_cpu = if config.max_concurrent_cpu == 0 {
            DEFAULT_MAX_CONCURRENT_CPU
        } else {
            config.max_concurrent_cpu
        };
        let max_concurrent_gpu = if config.max_concurrent_gpu == 0 {
            DEFAULT_MAX_CONCURRENT_GPU
        } else {
            config.max_concurrent_gpu
        };
        let max_sessions = if config.max_sessions == 0 {
            DEFAULT_MAX_SESSIONS
        } else {
            config.max_sessions
        };

        Ok(Self {
            host,
            max_concurrent_cpu,
            max_concurrent_gpu,
            max_sessions,
            parent_renderer: config.parent_renderer,
            next_id: 1,
            cpu_in_flight: 0,
            gpu_in_flight: 0,
            held: BTreeMap::new(),
            pending_specs: BTreeMap::new(),
            cpu_queue: FairQueue::default(),
            gpu_queue: FairQueue::default(),
            sessions: BTreeMap::new(),
            pending_opens: BTreeMap::new(),
            session_cpu_ready: VecDeque::new(),
            session_gpu_ready: VecDeque::new(),
        })
    }

    /// Validates capabilities upfront, then enqueues the one-shot run on its lane's fair-scheduling queue.
    pub(crate) fn handle_run_environment(
        &mut self,
        RunEnvironment { spec }: RunEnvironment,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<EnvironmentResult>, Fault> {
        let id = self.allocate_id();
        let raw_check = materialize_spec(&spec, turn);
        if let Some(rejected) = turn.open(&mut self.host)?.check_capabilities(&raw_check) {
            let outcome = box_outcome(rejected, turn)?;
            return Ok(Reply::Now(EnvironmentResult { id: EnvironmentId(id), outcome }));
        }

        let lane = lane_for_spec(&spec);
        let caller = turn.from().id().bits();
        let (held, later) = turn.hold();
        self.held.insert(id, held);
        self.pending_specs.insert(id, spec);
        match lane {
            RunLane::Cpu => enqueue_fair(&mut self.cpu_queue, caller, id),
            RunLane::Gpu => enqueue_fair(&mut self.gpu_queue, caller, id),
        }
        self.dispatch_waiting(turn)?;

        Ok(Reply::Later(later))
    }

    /// Answers [`ListCapabilities`](crate::ListCapabilities) with all sorted host-vendored capability names.
    pub(crate) fn handle_list_capabilities(&mut self, turn: &mut Turn<'_, Self>) -> Result<CapabilityList, Fault> {
        let capabilities = turn.open(&mut self.host)?.list_capabilities();

        Ok(CapabilityList { capabilities })
    }

    /// Validates capabilities and session limits upfront, then queues an interactive session boot on its lane.
    pub(crate) fn handle_open_session(
        &mut self,
        OpenSession { spec, playback }: OpenSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionOpened>, Fault> {
        let active_count = self.sessions.len().saturating_add(self.pending_opens.len());
        if active_count >= self.max_sessions as usize {
            return Ok(Reply::Now(SessionOpened::Refused {
                reason: text!("maximum concurrent interactive sessions ({}) reached", self.max_sessions),
            }));
        }

        let raw_check = materialize_spec(&spec, turn);
        if let Some(rejected) = turn.open(&mut self.host)?.check_capabilities(&raw_check) {
            let reason = match rejected {
                RawEnvironmentOutcome::Failed { reason, .. } | RawEnvironmentOutcome::Skipped { reason } => reason,
                RawEnvironmentOutcome::DuplicateCapability { kind } => text!("duplicate capability `{kind}`"),
                other => text!("session refused: {other:?}"),
            };
            return Ok(Reply::Now(SessionOpened::Refused { reason }));
        }

        let session_id = self.allocate_id();
        let lane = lane_for_spec(&spec);
        let target_fps = match spec.clock {
            ClockMode::Realtime { target_fps } if target_fps > 0 => target_fps.clamp(1, 120),
            ClockMode::Realtime { .. } | ClockMode::Stepped(_) => DEFAULT_SESSION_FPS,
        };
        let (held, later) = turn.hold();
        self.pending_opens.insert(
            session_id,
            PendingSessionOpen {
                session_id,
                held,
                playback,
                lane,
                target_fps,
                phase: OpenSessionPhase::Queued { spec },
            },
        );
        self.enqueue_session_ready(session_id, lane);
        self.dispatch_waiting(turn)?;

        Ok(Reply::Later(later))
    }

    /// Queues an explicit frame step on a live interactive session (works while `Running` or `Paused`).
    pub(crate) fn handle_step_session(
        &mut self,
        StepSession { id, frames }: StepSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionStepped>, Fault> {
        if !self.sessions.contains_key(&id.0) {
            return Ok(Reply::Now(SessionStepped::Error { reason: unknown_session_reason(id) }));
        }
        let (held, later) = turn.hold();
        self.enqueue_session_op(id.0, QueuedSessionOp::Step { frames: frames.max(1), held }, turn)?;

        Ok(Reply::Later(later))
    }

    /// Updates a live session's playback mode (`Running` or `Paused`), arming periodic ticks when resumed.
    pub(crate) fn handle_set_session_playback(
        &mut self,
        SetSessionPlayback { id, playback }: SetSessionPlayback,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SessionPlaybackSet, Fault> {
        let Some(record) = self.sessions.get_mut(&id.0) else {
            return Ok(SessionPlaybackSet::Error { reason: unknown_session_reason(id) });
        };
        record.playback = playback;

        if playback == SessionPlayback::Running {
            self.arm_session_tick(id.0, turn);
        }

        Ok(SessionPlaybackSet::Set { id, playback })
    }

    /// Queues a full child-`Engine` reset on a live interactive session.
    pub(crate) fn handle_reset_session(
        &mut self,
        ResetSession { id }: ResetSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionReset>, Fault> {
        if !self.sessions.contains_key(&id.0) {
            return Ok(Reply::Now(SessionReset::Error { reason: unknown_session_reason(id) }));
        }
        let (held, later) = turn.hold();
        self.enqueue_session_op(id.0, QueuedSessionOp::Reset { held }, turn)?;

        Ok(Reply::Later(later))
    }

    /// Queues an offscreen viewport resize on a live interactive GPU session.
    pub(crate) fn handle_resize_session(
        &mut self,
        ResizeSession { id, width_pixels, height_pixels }: ResizeSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionResized>, Fault> {
        if !self.sessions.contains_key(&id.0) {
            return Ok(Reply::Now(SessionResized::Error { reason: unknown_session_reason(id) }));
        }
        let (held, later) = turn.hold();
        self.enqueue_session_op(id.0, QueuedSessionOp::Resize { width_pixels, height_pixels, held }, turn)?;

        Ok(Reply::Later(later))
    }

    /// Queues typed input and focus events for a live interactive session.
    pub(crate) fn handle_drive_session_input(
        &mut self,
        DriveSessionInput { id, events }: DriveSessionInput,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionInputApplied>, Fault> {
        if !self.sessions.contains_key(&id.0) {
            return Ok(Reply::Now(SessionInputApplied::Error { reason: unknown_session_reason(id) }));
        }
        let (held, later) = turn.hold();
        self.enqueue_session_op(id.0, QueuedSessionOp::Drive { events, held }, turn)?;

        Ok(Reply::Later(later))
    }

    /// Queues a synchronous PNG + RGBA8-digest readback on a live interactive session.
    pub(crate) fn handle_capture_session_frame(
        &mut self,
        CaptureSessionFrame { id }: CaptureSessionFrame,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionFrameCaptured>, Fault> {
        if !self.sessions.contains_key(&id.0) {
            return Ok(Reply::Now(SessionFrameCaptured::Error { reason: unknown_session_reason(id) }));
        }
        let (held, later) = turn.hold();
        self.enqueue_session_op(id.0, QueuedSessionOp::Capture { held }, turn)?;

        Ok(Reply::Later(later))
    }

    /// Queues a host-registered custom command against a live interactive session's child `Engine`.
    pub(crate) fn handle_command_session(
        &mut self,
        CommandSession { id, command, payload }: CommandSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionCommandReplied>, Fault> {
        if !self.sessions.contains_key(&id.0) {
            return Ok(Reply::Now(SessionCommandReplied::Error { reason: unknown_session_reason(id) }));
        }
        let (held, later) = turn.hold();
        self.enqueue_session_op(id.0, QueuedSessionOp::Command { command, payload, held }, turn)?;

        Ok(Reply::Later(later))
    }

    /// Queues teardown and optional overlay diff extraction for a live interactive session.
    pub(crate) fn handle_close_session(
        &mut self,
        CloseSession { id, persistence }: CloseSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionClosed>, Fault> {
        if !self.sessions.contains_key(&id.0) {
            return Ok(Reply::Now(SessionClosed::Error { reason: unknown_session_reason(id) }));
        }
        let (held, later) = turn.hold();
        self.enqueue_session_op(id.0, QueuedSessionOp::Close { persistence, held }, turn)?;

        Ok(Reply::Later(later))
    }

    /// Returns metadata snapshots for all currently open interactive sessions.
    pub(crate) fn handle_list_sessions(&mut self, _: &mut Turn<'_, Self>) -> Result<SessionList, Fault> {
        let sessions = self.sessions.values().map(LiveSessionRecord::info).collect();

        Ok(SessionList { sessions })
    }

    /// Delivers a completed one-shot child environment result to its caller and dispatches next waiting work.
    pub(crate) fn handle_run_completed(
        &mut self,
        answered: Answered<RunCompleted>,
        context: RunJobContext,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.release_permit(context.lane);
        let outcome = match answered {
            Answered::Yes(RunCompleted { outcome, .. }) => {
                let mut handle = turn.take(outcome)?;
                let raw = turn.open(&mut handle)?.clone();
                box_outcome(raw, turn)?
            }
            Answered::No(why) => EnvironmentOutcome::Failed {
                reason: text!("environment worker failed before returning outcome: {why:?}"),
                steps_run: 0,
                elapsed_millis: 0,
                evidence: Vec::new(),
                frames: Vec::new(),
            },
        };
        if let Some(held) = self.held.remove(&context.id) {
            turn.answer(held, &EnvironmentResult { id: EnvironmentId(context.id), outcome })?;
        }

        self.dispatch_waiting(turn)
    }

    /// Handles completion of one short-lived interactive session operation on [`EnvSession`].
    pub(crate) fn handle_session_op_completed(
        &mut self,
        answered: Answered<SessionOpCompleted>,
        context: SessionOpJobContext,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.release_permit(context.lane);

        let (worker_result, texture_handle) = match answered {
            Answered::Yes(SessionOpCompleted { result, texture, .. }) => {
                let mut handle = turn.take(result)?;
                let opened = turn.open(&mut handle)?;
                let taken_result = core::mem::replace(
                    opened,
                    SessionWorkerResult::Error { reason: Str::from_static("session result already consumed") },
                );
                let _ = turn.give(handle)?;
                let taken_texture = match texture {
                    SessionTextureGift::Texture(given) => Some(turn.take(given)?),
                    SessionTextureGift::None => None,
                };

                (taken_result, taken_texture)
            }
            Answered::No(why) => {
                (SessionWorkerResult::Error { reason: text!("environment session worker failed: {why:?}") }, None)
            }
        };

        if context.kind == SessionJobKind::Open {
            self.finish_session_open(context.session_id, worker_result, texture_handle, turn)?;
            return self.dispatch_waiting(turn);
        }

        self.finish_session_op(context.session_id, worker_result, texture_handle, turn)?;
        self.dispatch_waiting(turn)
    }

    /// Completes parent `Renderer` zero-copy texture adoption for a newly opened, resized, or reset interactive session.
    pub(crate) fn handle_shared_texture_adopted(
        &mut self,
        answered: Answered<SharedTextureAdopted>,
        context: TextureAdoptContext,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let bound_texture = match answered {
            Answered::Yes(SharedTextureAdopted::Adopted(texture)) => SessionTexture::Bound(texture),
            Answered::Yes(SharedTextureAdopted::Refused(_)) | Answered::No(_) => SessionTexture::Unbound,
        };

        if let Some(pending) = self.pending_opens.remove(&context.session_id) {
            let Some(record) = self.sessions.get_mut(&context.session_id) else {
                if let (SessionTexture::Bound(texture), ParentRenderer::Present(renderer)) =
                    (bound_texture, self.parent_renderer)
                {
                    turn.to(renderer).send(&Release::Texture(texture))?;
                }
                turn.answer(
                    pending.held,
                    &SessionOpened::Refused { reason: Str::from_static("session closed during texture adoption") },
                )?;
                return Ok(());
            };

            record.shared_texture = bound_texture;
            record.op_state = SessionOpState::Idle;
            let info = record.info();
            let is_running = record.playback == SessionPlayback::Running;
            let has_queued = !record.queued_ops.is_empty();
            let lane = record.lane;

            turn.answer(pending.held, &SessionOpened::Opened { info })?;
            if is_running {
                self.arm_session_tick(context.session_id, turn);
            }
            if has_queued {
                self.enqueue_session_ready(context.session_id, lane);
                self.dispatch_waiting(turn)?;
            }

            return Ok(());
        }

        let Some(record) = self.sessions.get_mut(&context.session_id) else {
            if let (SessionTexture::Bound(texture), ParentRenderer::Present(renderer)) =
                (bound_texture, self.parent_renderer)
            {
                turn.to(renderer).send(&Release::Texture(texture))?;
            }
            return Ok(());
        };
        record.shared_texture = bound_texture;
        let reply = core::mem::replace(&mut record.in_flight, InFlightSessionReply::None);
        record.op_state = SessionOpState::Idle;
        let info = record.info();
        let has_queued = !record.queued_ops.is_empty();
        let lane = record.lane;

        match reply {
            InFlightSessionReply::Resize(held) => turn.answer(held, &SessionResized::Resized { info })?,
            InFlightSessionReply::Reset(held) => turn.answer(held, &SessionReset::Reset { info })?,
            _ => {}
        }

        if has_queued {
            self.enqueue_session_ready(context.session_id, lane);
            self.dispatch_waiting(turn)?;
        }

        Ok(())
    }

    /// Completes parent `Renderer` in-place texture rebind after a session resize or reset.
    pub(crate) fn handle_shared_texture_rebound(
        &mut self,
        answered: Answered<SharedTextureRebound>,
        context: TextureRebindContext,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(record) = self.sessions.get_mut(&context.session_id) else {
            return Ok(());
        };
        let reply = core::mem::replace(&mut record.in_flight, InFlightSessionReply::None);
        record.op_state = SessionOpState::Idle;
        let info = record.info();
        let has_queued = !record.queued_ops.is_empty();
        let lane = record.lane;

        match reply {
            InFlightSessionReply::Resize(held) => match answered {
                Answered::Yes(SharedTextureRebound::Rebound) => {
                    turn.answer(held, &SessionResized::Resized { info })?;
                }
                other => {
                    turn.answer(
                        held,
                        &SessionResized::Error { reason: text!("parent renderer failed to rebind texture: {other:?}") },
                    )?;
                }
            },
            InFlightSessionReply::Reset(held) => match answered {
                Answered::Yes(SharedTextureRebound::Rebound) => {
                    turn.answer(held, &SessionReset::Reset { info })?;
                }
                other => {
                    turn.answer(
                        held,
                        &SessionReset::Error { reason: text!("parent renderer failed to rebind texture: {other:?}") },
                    )?;
                }
            },
            _ => {}
        }

        if has_queued {
            self.enqueue_session_ready(context.session_id, lane);
            self.dispatch_waiting(turn)?;
        }

        Ok(())
    }

    /// Fires on each periodic `Sleep` wakeup for a `Running` interactive session, dispatching one single-frame step
    /// onto the bounded worker lane if the session is idle (never piling up queued auto-steps or camping a thread).
    pub(crate) fn handle_session_tick(
        &mut self,
        _answered: Answered<Slept>,
        context: SessionTickContext,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(record) = self.sessions.get_mut(&context.session_id) else {
            return Ok(());
        };
        record.tick_state = SessionTickState::Unscheduled;
        if record.playback != SessionPlayback::Running {
            return Ok(());
        }

        if record.op_state == SessionOpState::Idle && record.queued_ops.is_empty() {
            let lane = record.lane;
            record.queued_ops.push_back(QueuedSessionOp::AutoStep);
            record.op_state = SessionOpState::QueuedForPermit;

            self.enqueue_session_ready(context.session_id, lane);
            self.dispatch_waiting(turn)?;
        } else {
            self.arm_session_tick(context.session_id, turn);
        }

        Ok(())
    }

    /// Completes the blocking boot stage of `OpenSession`, asking parent `Renderer` (when present) to adopt the
    /// session's shared GPU texture zero-copy via `Given<SharedTexture>`.
    fn finish_session_open(
        &mut self,
        session_id: u64,
        result: SessionWorkerResult,
        texture_handle: Option<Handle<SharedTexture>>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match result {
            SessionWorkerResult::Opened { width_pixels, height_pixels, frames_run } => {
                let Some(mut pending) = self.pending_opens.remove(&session_id) else {
                    if let Some(handle) = texture_handle {
                        let _ = turn.give(handle)?;
                    }
                    return Ok(());
                };
                let OpenSessionPhase::Booting { worker } = pending.phase else {
                    if let Some(handle) = texture_handle {
                        let _ = turn.give(handle)?;
                    }
                    turn.answer(
                        pending.held,
                        &SessionOpened::Refused { reason: Str::from_static("session open missing persistent worker") },
                    )?;
                    return Ok(());
                };
                let adopt_target = match (texture_handle, self.parent_renderer) {
                    (Some(handle), ParentRenderer::Present(renderer)) => Some((handle, renderer)),
                    (Some(handle), ParentRenderer::None) => {
                        let _ = turn.give(handle)?;
                        None
                    }
                    (None, _) => None,
                };
                let record = LiveSessionRecord {
                    id: session_id,
                    worker,
                    playback: pending.playback,
                    lane: pending.lane,
                    target_fps: pending.target_fps,
                    width_pixels,
                    height_pixels,
                    frames_run,
                    shared_texture: SessionTexture::Unbound,
                    op_state: if adopt_target.is_some() {
                        SessionOpState::Busy
                    } else {
                        SessionOpState::Idle
                    },
                    tick_state: SessionTickState::Unscheduled,
                    in_flight: InFlightSessionReply::None,
                    queued_ops: VecDeque::new(),
                };
                let info = record.info();
                let is_running = record.playback == SessionPlayback::Running;
                self.sessions.insert(session_id, record);

                if let Some((handle, renderer)) = adopt_target {
                    let texture = turn.give(handle)?;
                    pending.phase = OpenSessionPhase::AdoptingTexture;
                    self.pending_opens.insert(session_id, pending);
                    turn.to(renderer).ask(&AdoptSharedTexture { texture }, &TextureAdoptContext { session_id })?;
                } else {
                    turn.answer(pending.held, &SessionOpened::Opened { info })?;
                    if is_running {
                        self.arm_session_tick(session_id, turn);
                    }
                }
            }
            SessionWorkerResult::Error { reason } => {
                if let Some(handle) = texture_handle {
                    let _ = turn.give(handle)?;
                }
                if let Some(pending) = self.pending_opens.remove(&session_id) {
                    turn.answer(pending.held, &SessionOpened::Refused { reason })?;
                }
            }
            _ => {
                if let Some(handle) = texture_handle {
                    let _ = turn.give(handle)?;
                }
                if let Some(pending) = self.pending_opens.remove(&session_id) {
                    turn.answer(
                        pending.held,
                        &SessionOpened::Refused { reason: Str::from_static("unexpected session open worker response") },
                    )?;
                }
            }
        }

        Ok(())
    }

    /// Completes an in-flight interactive operation (`Step`, `AutoStep`, `Drive`, `Capture`, `Resize`, `Reset`, `Close`).
    fn finish_session_op(
        &mut self,
        session_id: u64,
        result: SessionWorkerResult,
        mut texture_handle: Option<Handle<SharedTexture>>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(record) = self.sessions.get_mut(&session_id) else {
            if let Some(handle) = texture_handle {
                let _ = turn.give(handle)?;
            }
            return Ok(());
        };
        let reply = core::mem::replace(&mut record.in_flight, InFlightSessionReply::None);

        match (reply, result) {
            (InFlightSessionReply::Step(held), SessionWorkerResult::Stepped { frames_run, total_frames }) => {
                record.frames_run = total_frames;
                record.op_state = SessionOpState::Idle;
                let texture = record.shared_texture.texture_id();

                turn.answer(
                    held,
                    &SessionStepped::Stepped { id: EnvironmentId(session_id), frames_run, total_frames },
                )?;
                self.mark_parent_texture_dirty(texture, turn)?;
                self.advance_session_queue(session_id);
            }
            (InFlightSessionReply::Step(held), SessionWorkerResult::Error { reason }) => {
                record.op_state = SessionOpState::Idle;
                turn.answer(held, &SessionStepped::Error { reason })?;
                self.advance_session_queue(session_id);
            }
            (InFlightSessionReply::AutoStep, SessionWorkerResult::Stepped { total_frames, .. }) => {
                record.frames_run = total_frames;
                record.op_state = SessionOpState::Idle;
                let texture = record.shared_texture.texture_id();
                let is_running = record.playback == SessionPlayback::Running;

                self.mark_parent_texture_dirty(texture, turn)?;
                self.advance_session_queue(session_id);
                if is_running {
                    self.arm_session_tick(session_id, turn);
                }
            }
            (InFlightSessionReply::AutoStep, _) => {
                record.op_state = SessionOpState::Idle;
                let is_running = record.playback == SessionPlayback::Running;
                self.advance_session_queue(session_id);
                if is_running {
                    self.arm_session_tick(session_id, turn);
                }
            }
            (InFlightSessionReply::Drive(held), SessionWorkerResult::Driven { applied, total_frames }) => {
                record.frames_run = total_frames;
                record.op_state = SessionOpState::Idle;
                let texture = record.shared_texture.texture_id();

                turn.answer(held, &SessionInputApplied::Applied { id: EnvironmentId(session_id), applied })?;
                self.mark_parent_texture_dirty(texture, turn)?;
                self.advance_session_queue(session_id);
            }
            (InFlightSessionReply::Drive(held), SessionWorkerResult::Error { reason }) => {
                record.op_state = SessionOpState::Idle;
                turn.answer(held, &SessionInputApplied::Error { reason })?;
                self.advance_session_queue(session_id);
            }
            (InFlightSessionReply::Capture(held), SessionWorkerResult::Captured { frame }) => {
                record.op_state = SessionOpState::Idle;
                let Ok(png) = turn.put(frame.png) else {
                    return Err(Fault::bare::<NoBlobRoom>());
                };
                let boxed = CapturedFrame {
                    label: frame.label,
                    width_pixels: frame.width_pixels,
                    height_pixels: frame.height_pixels,
                    png,
                    rgba_digest: frame.rgba_digest,
                };

                turn.answer(held, &SessionFrameCaptured::Captured { id: EnvironmentId(session_id), frame: boxed })?;
                self.advance_session_queue(session_id);
            }
            (InFlightSessionReply::Capture(held), SessionWorkerResult::Error { reason }) => {
                record.op_state = SessionOpState::Idle;
                turn.answer(held, &SessionFrameCaptured::Error { reason })?;
                self.advance_session_queue(session_id);
            }
            (InFlightSessionReply::Command(held), SessionWorkerResult::CommandReplied { payload, total_frames }) => {
                record.frames_run = total_frames;
                record.op_state = SessionOpState::Idle;
                let texture = record.shared_texture.texture_id();
                let Ok(blob) = turn.put(payload) else {
                    return Err(Fault::bare::<NoBlobRoom>());
                };

                turn.answer(held, &SessionCommandReplied::Replied { id: EnvironmentId(session_id), payload: blob })?;
                self.mark_parent_texture_dirty(texture, turn)?;

                self.advance_session_queue(session_id);
            }
            (InFlightSessionReply::Command(held), SessionWorkerResult::Error { reason }) => {
                record.op_state = SessionOpState::Idle;
                turn.answer(held, &SessionCommandReplied::Error { reason })?;
                self.advance_session_queue(session_id);
            }
            (
                InFlightSessionReply::Resize(held),
                SessionWorkerResult::Resized { width_pixels, height_pixels, total_frames },
            ) => {
                record.width_pixels = width_pixels;
                record.height_pixels = height_pixels;
                record.frames_run = total_frames;
                if let (Some(handle), ParentRenderer::Present(renderer)) = (texture_handle.take(), self.parent_renderer)
                {
                    let texture = turn.give(handle)?;
                    record.in_flight = InFlightSessionReply::Resize(held);
                    match record.shared_texture {
                        SessionTexture::Bound(id) => {
                            turn.to(renderer)
                                .ask(&RebindSharedTexture { id, texture }, &TextureRebindContext { session_id })?;
                        }
                        SessionTexture::Unbound => {
                            turn.to(renderer)
                                .ask(&AdoptSharedTexture { texture }, &TextureAdoptContext { session_id })?;
                        }
                    }
                } else {
                    record.op_state = SessionOpState::Idle;
                    let info = record.info();

                    turn.answer(held, &SessionResized::Resized { info })?;
                    self.advance_session_queue(session_id);
                }
            }
            (InFlightSessionReply::Resize(held), SessionWorkerResult::Error { reason }) => {
                record.op_state = SessionOpState::Idle;
                turn.answer(held, &SessionResized::Error { reason })?;
                self.advance_session_queue(session_id);
            }
            (
                InFlightSessionReply::Reset(held),
                SessionWorkerResult::Reset { width_pixels, height_pixels, total_frames },
            ) => {
                record.width_pixels = width_pixels;
                record.height_pixels = height_pixels;
                record.frames_run = total_frames;
                if let (Some(handle), ParentRenderer::Present(renderer)) = (texture_handle.take(), self.parent_renderer)
                {
                    let texture = turn.give(handle)?;
                    record.in_flight = InFlightSessionReply::Reset(held);
                    match record.shared_texture {
                        SessionTexture::Bound(id) => {
                            turn.to(renderer)
                                .ask(&RebindSharedTexture { id, texture }, &TextureRebindContext { session_id })?;
                        }
                        SessionTexture::Unbound => {
                            turn.to(renderer)
                                .ask(&AdoptSharedTexture { texture }, &TextureAdoptContext { session_id })?;
                        }
                    }
                } else {
                    record.op_state = SessionOpState::Idle;
                    let info = record.info();

                    turn.answer(held, &SessionReset::Reset { info })?;
                    self.advance_session_queue(session_id);
                }
            }
            (InFlightSessionReply::Reset(held), SessionWorkerResult::Error { reason }) => {
                record.op_state = SessionOpState::Idle;
                turn.answer(held, &SessionReset::Error { reason })?;
                self.advance_session_queue(session_id);
            }
            (InFlightSessionReply::Close(held), SessionWorkerResult::Closed { diff }) => {
                let removed = self.sessions.remove(&session_id);
                if let Some(removed) = removed {
                    if let (SessionTexture::Bound(texture), ParentRenderer::Present(renderer)) =
                        (removed.shared_texture, self.parent_renderer)
                    {
                        turn.to(renderer).send(&Release::Texture(texture))?;
                    }
                    fail_queued_ops(removed.queued_ops, Str::from_static("environment session was closed"), turn)?;
                }

                let boxed_diff = box_diff(diff, turn)?;
                turn.answer(held, &SessionClosed::Closed { id: EnvironmentId(session_id), diff: boxed_diff })?;
            }
            (InFlightSessionReply::Close(held), SessionWorkerResult::Error { reason }) => {
                if let Some(removed) = self.sessions.remove(&session_id) {
                    if let (SessionTexture::Bound(texture), ParentRenderer::Present(renderer)) =
                        (removed.shared_texture, self.parent_renderer)
                    {
                        turn.to(renderer).send(&Release::Texture(texture))?;
                    }
                    fail_queued_ops(removed.queued_ops, reason.clone(), turn)?;
                }
                turn.answer(held, &SessionClosed::Error { reason })?;
            }
            (reply, _) => {
                record.op_state = SessionOpState::Idle;
                fail_in_flight(reply, Str::from_static("unexpected session worker response"), turn)?;
                self.advance_session_queue(session_id);
            }
        }

        if let Some(handle) = texture_handle {
            let _ = turn.give(handle)?;
        }

        Ok(())
    }

    /// Launches waiting session operations and one-shot runs across the CPU and 1-slot GPU permit pools.
    fn dispatch_waiting(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        while self.cpu_in_flight < self.max_concurrent_cpu {
            if let Some(session_id) = self.session_cpu_ready.pop_front() {
                if self.dispatch_session_work(session_id, RunLane::Cpu, turn)? {
                    continue;
                }
            }
            let Some((_, run_id)) = pop_next_fair(&mut self.cpu_queue) else {
                break;
            };
            self.spawn_run(run_id, RunLane::Cpu, turn)?;
        }

        while self.gpu_in_flight < self.max_concurrent_gpu {
            if let Some(session_id) = self.session_gpu_ready.pop_front() {
                if self.dispatch_session_work(session_id, RunLane::Gpu, turn)? {
                    continue;
                }
            }
            let Some((_, run_id)) = pop_next_fair(&mut self.gpu_queue) else {
                break;
            };
            self.spawn_run(run_id, RunLane::Gpu, turn)?;
        }

        Ok(())
    }

    /// Spawns the persistent [`EnvSession`] on `OpenSession` or sends the next queued command to the session's existing
    /// [`EnvSession`] actor, returning `true` when a worker permit was consumed.
    fn dispatch_session_work(
        &mut self,
        session_id: u64,
        lane: RunLane,
        turn: &mut Turn<'_, Self>,
    ) -> Result<bool, Fault> {
        if let Some(pending) = self.pending_opens.get(&session_id) {
            if !matches!(pending.phase, OpenSessionPhase::Queued { .. }) {
                return Ok(false);
            }
            let host_clone = turn.open(&mut self.host)?.clone();
            let host_handle = turn.keep(host_clone)?;
            let given_host = turn.give(host_handle)?;
            let slot_handle = turn.keep(SessionSlot::Unopened)?;
            let given_slot = turn.give(slot_handle)?;
            match turn.spawn::<EnvSession>(&session_id, EnvSessionConfig { host: given_host, slot: given_slot }) {
                Ok(worker) => {
                    let Some(pending) = self.pending_opens.get_mut(&session_id) else {
                        return Ok(false);
                    };
                    let OpenSessionPhase::Queued { spec } =
                        core::mem::replace(&mut pending.phase, OpenSessionPhase::Booting { worker })
                    else {
                        return Ok(false);
                    };
                    let raw_spec = materialize_spec(&spec, turn);
                    let spec_handle = turn.keep(raw_spec)?;
                    let given_spec = turn.give(spec_handle)?;
                    self.acquire_permit(lane);
                    turn.to(worker).ask(
                        &ExecuteSessionOp { session_id, op: SessionWorkerOp::Open { spec: given_spec } },
                        &SessionOpJobContext { session_id, lane, kind: SessionJobKind::Open },
                    )?;
                    return Ok(true);
                }
                Err(refused) => {
                    if let Some(pending) = self.pending_opens.remove(&session_id) {
                        turn.answer(
                            pending.held,
                            &SessionOpened::Refused {
                                reason: text!("could not spawn environment session actor: {refused:?}"),
                            },
                        )?;
                    }
                    return Ok(false);
                }
            }
        }

        let Some(record) = self.sessions.get_mut(&session_id) else {
            return Ok(false);
        };
        if record.op_state == SessionOpState::Busy {
            return Ok(false);
        }
        let Some(next_op) = record.queued_ops.pop_front() else {
            record.op_state = SessionOpState::Idle;
            return Ok(false);
        };

        let worker = record.worker;
        let (kind, worker_op, in_flight) = match next_op {
            QueuedSessionOp::Step { frames, held } => {
                (SessionJobKind::Step, SessionWorkerOp::Step { frames }, InFlightSessionReply::Step(held))
            }
            QueuedSessionOp::AutoStep => {
                (SessionJobKind::AutoStep, SessionWorkerOp::Step { frames: 1 }, InFlightSessionReply::AutoStep)
            }
            QueuedSessionOp::Drive { events, held } => {
                (SessionJobKind::Drive, SessionWorkerOp::Drive { events }, InFlightSessionReply::Drive(held))
            }
            QueuedSessionOp::Capture { held } => (
                SessionJobKind::Capture,
                SessionWorkerOp::Capture { label: text!("session-{session_id}") },
                InFlightSessionReply::Capture(held),
            ),
            QueuedSessionOp::Command { command, payload, held } => {
                let raw_bytes = turn.read(&payload).to_vec();
                let payload_handle = turn.keep(RawCommandPayload(raw_bytes))?;
                let given_payload = turn.give(payload_handle)?;
                (
                    SessionJobKind::Command,
                    SessionWorkerOp::Command { command, payload: given_payload },
                    InFlightSessionReply::Command(held),
                )
            }
            QueuedSessionOp::Resize { width_pixels, height_pixels, held } => (
                SessionJobKind::Resize,
                SessionWorkerOp::Resize { width_pixels, height_pixels },
                InFlightSessionReply::Resize(held),
            ),
            QueuedSessionOp::Reset { held } => {
                (SessionJobKind::Reset, SessionWorkerOp::Reset, InFlightSessionReply::Reset(held))
            }
            QueuedSessionOp::Close { persistence, held } => {
                (SessionJobKind::Close, SessionWorkerOp::Close { persistence }, InFlightSessionReply::Close(held))
            }
        };

        record.op_state = SessionOpState::Busy;
        record.in_flight = in_flight;
        self.acquire_permit(lane);
        turn.to(worker)
            .ask(&ExecuteSessionOp { session_id, op: worker_op }, &SessionOpJobContext { session_id, lane, kind })?;

        Ok(true)
    }

    /// Enqueues a caller command onto `session_id` and marks the session ready if idle.
    fn enqueue_session_op(
        &mut self,
        session_id: u64,
        op: QueuedSessionOp,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(record) = self.sessions.get_mut(&session_id) else {
            return Ok(());
        };
        record.queued_ops.push_back(op);
        if record.op_state == SessionOpState::Idle {
            record.op_state = SessionOpState::QueuedForPermit;
            let lane = record.lane;

            self.enqueue_session_ready(session_id, lane);
            self.dispatch_waiting(turn)?;
        }

        Ok(())
    }

    /// Marks `session_id` ready on its lane when additional queued operations remain.
    fn advance_session_queue(&mut self, session_id: u64) {
        let Some(record) = self.sessions.get_mut(&session_id) else {
            return;
        };
        if record.op_state == SessionOpState::Idle && !record.queued_ops.is_empty() {
            record.op_state = SessionOpState::QueuedForPermit;
            let lane = record.lane;

            self.enqueue_session_ready(session_id, lane);
        }
    }

    /// Arms one periodic non-blocking `Sleep` wakeup for a `Running` session when none is currently scheduled.
    fn arm_session_tick(&mut self, session_id: u64, turn: &mut Turn<'_, Self>) {
        let Some(record) = self.sessions.get_mut(&session_id) else {
            return;
        };
        if record.playback != SessionPlayback::Running || record.tick_state == SessionTickState::Scheduled {
            return;
        }
        let fps = u64::from(record.target_fps.clamp(1, 120));
        let interval = Duration::from_nanos(1_000_000_000 / fps);
        let until = turn.now() + interval;
        if turn.run(&Sleep { until }, &SessionTickContext { session_id }).is_ok() {
            record.tick_state = SessionTickState::Scheduled;
        }
    }

    /// Notifies parent `Renderer` that an adopted shared texture was redrawn so idle parent windows repaint.
    fn mark_parent_texture_dirty(
        &self,
        texture: Option<aethereal_render::texture::TextureId>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let (Some(texture), ParentRenderer::Present(renderer)) = (texture, self.parent_renderer) {
            turn.to(renderer).send(&MarkSharedTextureDirty { texture })?;
        }

        Ok(())
    }

    /// Materializes `run_id`'s spec and spawns its ADR-0072 blocking [`EnvRunner`] worker on `lane`.
    fn spawn_run(&mut self, run_id: u64, lane: RunLane, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(spec) = self.pending_specs.remove(&run_id) else {
            return Ok(());
        };

        let raw_spec = materialize_spec(&spec, turn);
        let spec_handle = turn.keep(raw_spec)?;
        let given_spec = turn.give(spec_handle)?;
        let host_clone = turn.open(&mut self.host)?.clone();
        let host_handle = turn.keep(host_clone)?;
        let given_host = turn.give(host_handle)?;
        let worker_key = self.allocate_id();
        match turn.spawn::<EnvRunner>(&worker_key, EnvRunnerConfig) {
            Ok(worker) => {
                self.acquire_permit(lane);
                turn.to(worker).ask(
                    &ExecuteEnvironment { id: run_id, spec: given_spec, host: given_host },
                    &RunJobContext { id: run_id, lane },
                )?;
            }
            Err(refused) => {
                if let Some(held) = self.held.remove(&run_id) {
                    let outcome = EnvironmentOutcome::Failed {
                        reason: text!("could not spawn environment worker: {refused:?}"),
                        steps_run: 0,
                        elapsed_millis: 0,
                        evidence: Vec::new(),
                        frames: Vec::new(),
                    };
                    turn.answer(held, &EnvironmentResult { id: EnvironmentId(run_id), outcome })?;
                }
            }
        }

        Ok(())
    }

    fn enqueue_session_ready(&mut self, session_id: u64, lane: RunLane) {
        match lane {
            RunLane::Cpu => self.session_cpu_ready.push_back(session_id),
            RunLane::Gpu => self.session_gpu_ready.push_back(session_id),
        }
    }

    fn acquire_permit(&mut self, lane: RunLane) {
        match lane {
            RunLane::Cpu => self.cpu_in_flight = self.cpu_in_flight.saturating_add(1),
            RunLane::Gpu => self.gpu_in_flight = self.gpu_in_flight.saturating_add(1),
        }
    }

    fn release_permit(&mut self, lane: RunLane) {
        match lane {
            RunLane::Cpu => self.cpu_in_flight = self.cpu_in_flight.saturating_sub(1),
            RunLane::Gpu => self.gpu_in_flight = self.gpu_in_flight.saturating_sub(1),
        }
    }

    /// Allocates the next monotonic identifier for runs, sessions, and one-shot worker keys.
    fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);

        id
    }
}

fn lane_for_spec(spec: &EnvironmentSpec) -> RunLane {
    if spec.requires_gpu() {
        RunLane::Gpu
    } else {
        RunLane::Cpu
    }
}

fn unknown_session_reason(id: EnvironmentId) -> Str {
    text!("unknown environment session {}", id.0)
}

fn fail_in_flight(reply: InFlightSessionReply, reason: Str, turn: &mut Turn<'_, Environments>) -> Result<(), Fault> {
    match reply {
        InFlightSessionReply::None | InFlightSessionReply::AutoStep => {}
        InFlightSessionReply::Step(held) => turn.answer(held, &SessionStepped::Error { reason })?,
        InFlightSessionReply::Drive(held) => turn.answer(held, &SessionInputApplied::Error { reason })?,
        InFlightSessionReply::Capture(held) => turn.answer(held, &SessionFrameCaptured::Error { reason })?,
        InFlightSessionReply::Command(held) => turn.answer(held, &SessionCommandReplied::Error { reason })?,
        InFlightSessionReply::Resize(held) => turn.answer(held, &SessionResized::Error { reason })?,
        InFlightSessionReply::Reset(held) => turn.answer(held, &SessionReset::Error { reason })?,
        InFlightSessionReply::Close(held) => turn.answer(held, &SessionClosed::Error { reason })?,
    }

    Ok(())
}

fn fail_queued_ops(
    ops: VecDeque<QueuedSessionOp>,
    reason: Str,
    turn: &mut Turn<'_, Environments>,
) -> Result<(), Fault> {
    for op in ops {
        match op {
            QueuedSessionOp::AutoStep => {}
            QueuedSessionOp::Step { held, .. } => {
                turn.answer(held, &SessionStepped::Error { reason: reason.clone() })?;
            }
            QueuedSessionOp::Drive { held, .. } => {
                turn.answer(held, &SessionInputApplied::Error { reason: reason.clone() })?;
            }
            QueuedSessionOp::Capture { held } => {
                turn.answer(held, &SessionFrameCaptured::Error { reason: reason.clone() })?;
            }
            QueuedSessionOp::Command { held, .. } => {
                turn.answer(held, &SessionCommandReplied::Error { reason: reason.clone() })?;
            }
            QueuedSessionOp::Resize { held, .. } => {
                turn.answer(held, &SessionResized::Error { reason: reason.clone() })?;
            }
            QueuedSessionOp::Reset { held } => turn.answer(held, &SessionReset::Error { reason: reason.clone() })?,
            QueuedSessionOp::Close { held, .. } => {
                turn.answer(held, &SessionClosed::Error { reason: reason.clone() })?;
            }
        }
    }

    Ok(())
}

/// Materializes an actor-mail [`EnvironmentSpec`] (holding parent `Bytes` blobs) into an owned [`RawEnvironmentSpec`].
fn materialize_spec(spec: &EnvironmentSpec, turn: &Turn<'_, Environments>) -> RawEnvironmentSpec {
    let scenario_config = match &spec.scenario_config {
        ScenarioConfig::Empty => Vec::new(),
        ScenarioConfig::Bytes(blob) => turn.read(blob).to_vec(),
    };
    let modules = spec
        .modules
        .iter()
        .map(|source| match source {
            ModuleSource::Inline(blob) => RawModuleSource::Inline(turn.read(blob).to_vec()),
            ModuleSource::Digest(digest) => RawModuleSource::Digest(*digest),
        })
        .collect();
    let capabilities = spec
        .capabilities
        .iter()
        .map(|cap| match cap {
            CapabilitySpec::Library => RawCapabilitySpec::Library,
            CapabilitySpec::Daemons => RawCapabilitySpec::Daemons,
            CapabilitySpec::AudioSilent => RawCapabilitySpec::AudioSilent,
            CapabilitySpec::Render(mode) => RawCapabilitySpec::Render(*mode),
            CapabilitySpec::Files(FilesCapability::EmptyMemory) => {
                RawCapabilitySpec::Files(RawFilesCapability::EmptyMemory)
            }
            CapabilitySpec::Files(FilesCapability::SeededFiles { files, access }) => {
                let raw_files = files
                    .iter()
                    .map(|file| RawSeededFile { path: file.path.clone(), bytes: turn.read(&file.bytes).to_vec() })
                    .collect();
                RawCapabilitySpec::Files(RawFilesCapability::SeededFiles { files: raw_files, access: *access })
            }
            CapabilitySpec::Files(FilesCapability::HostMount { kind, params, access }) => {
                RawCapabilitySpec::Files(RawFilesCapability::HostMount {
                    kind: kind.clone(),
                    params: turn.read(params).to_vec(),
                    access: *access,
                })
            }
            CapabilitySpec::Custom { kind, config } => {
                RawCapabilitySpec::Custom { kind: kind.clone(), config: turn.read(config).to_vec() }
            }
        })
        .collect();

    RawEnvironmentSpec {
        entry: spec.entry.clone(),
        scenario_config,
        modules,
        capabilities,
        clock: spec.clock,
        missing_capability: spec.missing_capability,
        persistence: spec.persistence,
        timeout_millis: spec.timeout_millis,
    }
}

/// Converts a [`RawEnvironmentOutcome`] into an actor-mail [`EnvironmentOutcome`] by putting binary payloads as blobs.
fn box_outcome(raw: RawEnvironmentOutcome, turn: &mut Turn<'_, Environments>) -> Result<EnvironmentOutcome, Fault> {
    match raw {
        RawEnvironmentOutcome::Passed { summary, steps_run, elapsed_millis, evidence, frames, diff } => {
            let evidence = box_evidence(evidence, turn)?;
            let frames = box_frames(frames, turn)?;
            let diff = box_diff(diff, turn)?;

            Ok(EnvironmentOutcome::Passed { summary, steps_run, elapsed_millis, evidence, frames, diff })
        }
        RawEnvironmentOutcome::Failed { reason, steps_run, elapsed_millis, evidence, frames } => {
            let evidence = box_evidence(evidence, turn)?;
            let frames = box_frames(frames, turn)?;

            Ok(EnvironmentOutcome::Failed { reason, steps_run, elapsed_millis, evidence, frames })
        }
        RawEnvironmentOutcome::Skipped { reason } => Ok(EnvironmentOutcome::Skipped { reason }),
        RawEnvironmentOutcome::TimedOut { steps_run, elapsed_millis } => {
            Ok(EnvironmentOutcome::TimedOut { steps_run, elapsed_millis })
        }
        RawEnvironmentOutcome::StepBudgetExceeded { steps_run } => {
            Ok(EnvironmentOutcome::StepBudgetExceeded { steps_run })
        }
        RawEnvironmentOutcome::Stalled { steps_run } => Ok(EnvironmentOutcome::Stalled { steps_run }),
        RawEnvironmentOutcome::DuplicateCapability { kind } => Ok(EnvironmentOutcome::DuplicateCapability { kind }),
    }
}

/// Allocates parent `Bytes` blobs for each evidence payload.
fn box_evidence(items: Vec<RawEvidenceItem>, turn: &mut Turn<'_, Environments>) -> Result<Vec<EvidenceItem>, Fault> {
    let mut boxed = Vec::with_capacity(items.len());
    for item in items {
        let Ok(bytes) = turn.put(item.bytes) else {
            return Err(Fault::bare::<NoBlobRoom>());
        };
        boxed.push(EvidenceItem { label: item.label, bytes });
    }

    Ok(boxed)
}

/// Allocates parent `Bytes` blobs for each captured screenshot.
fn box_frames(items: Vec<RawCapturedFrame>, turn: &mut Turn<'_, Environments>) -> Result<Vec<CapturedFrame>, Fault> {
    let mut boxed = Vec::with_capacity(items.len());
    for item in items {
        let Ok(png) = turn.put(item.png) else {
            return Err(Fault::bare::<NoBlobRoom>());
        };
        boxed.push(CapturedFrame {
            label: item.label,
            width_pixels: item.width_pixels,
            height_pixels: item.height_pixels,
            png,
            rgba_digest: item.rgba_digest,
        });
    }

    Ok(boxed)
}

/// Allocates parent `Bytes` blobs for each overlay diff file.
fn box_diff(raw: RawOverlayDiff, turn: &mut Turn<'_, Environments>) -> Result<OverlayDiff, Fault> {
    let mut written = Vec::with_capacity(raw.written.len());
    for file in raw.written {
        let Ok(bytes) = turn.put(file.bytes) else {
            return Err(Fault::bare::<NoBlobRoom>());
        };
        written.push(SeededFile { path: file.path, bytes });
    }

    Ok(OverlayDiff { written, removed: raw.removed })
}

/// Fault emitted when the parent engine has no remaining blob budget to box environment outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.no_blob_room")]
struct NoBlobRoom;

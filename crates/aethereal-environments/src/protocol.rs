//! Typed protocols spoken between scenario guests, [`TestControl`](crate::TestControl), callers, and the host
//! [`Environments`](crate::Environments) root (ADR-0042, ADR-0077).

use crate::{
    CapturedFrame, EnvironmentId, EnvironmentOutcome, EnvironmentSpec, OverlayDiff, OverlayPersistence, SessionInfo,
    SessionInput, SessionPlayback,
};
use aethereal_actor::{Bytes, protocol};
use aethereal_data::{Bound, Digest, KindName, Plain, Str};
use alloc::vec::Vec;

/// Sent by [`TestControl`](crate::TestControl) to the spawned guest scenario actor immediately after spawn so the
/// scenario begins with a full [`Turn`](aethereal_actor::Turn).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.start_scenario")]
pub struct StartScenario;

/// Minimal 1-message entrypoint protocol implemented by every guest scenario actor (`#[actor(parent = TestControl)]`).
#[protocol(StartScenario)]
pub struct Scenario;

/// Sent by a scenario actor to [`TestControl`](crate::TestControl) to conclude the environment run with a pass verdict.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.report_pass")]
pub struct ReportPass {
    /// Short summary describing what the scenario verified.
    pub summary: Str,
}

/// Sent by a scenario actor to [`TestControl`](crate::TestControl) to conclude the environment run with a failure.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.report_fail")]
pub struct ReportFail {
    /// Diagnostic explanation of why the scenario failed.
    pub reason: Str,
}

/// Sent by a scenario actor to [`TestControl`](crate::TestControl) to attach labeled binary evidence to the run outcome.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.record_evidence")]
pub struct RecordEvidence {
    /// Label naming the evidence payload.
    pub label: Str,
    /// Opaque evidence payload held in an engine blob (ADR-0042).
    pub bytes: Bytes,
}

/// Request sent by a scenario actor to [`TestControl`](crate::TestControl) asking to render an offscreen frame, read
/// back its RGBA8 pixels from the GPU, encode PNG bytes, and return a deterministic RGBA digest (ADR-0077 Phase B).
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.read_frame")]
pub struct ReadFrame {
    /// Optional-free label naming this captured screenshot; when non-empty, the captured frame is also recorded onto
    /// [`EnvironmentOutcome`](crate::EnvironmentOutcome)'s `frames` list.
    pub label: Str,
}

impl ReadFrame {
    /// Creates a labeled [`ReadFrame`] request.
    #[must_use]
    pub const fn labeled(label: Str) -> Self {
        Self { label }
    }
}

/// Answer returned by [`TestControl`](crate::TestControl) for [`ReadFrame`] (ADR-0077 Phase B).
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.frame_capture")]
pub enum FrameCapture {
    /// Offscreen frame rendered, read back, and encoded cleanly.
    Captured {
        /// Captured framebuffer width in pixels.
        width_pixels: u32,
        /// Captured framebuffer height in pixels.
        height_pixels: u32,
        /// Encoded PNG image bytes stored in a zero-copy engine blob (ADR-0042).
        png: Bytes,
        /// Deterministic BLAKE3 digest of the raw tightly-packed RGBA8 pixel bytes.
        rgba_digest: Digest,
    },
    /// Frame capture failed (for example, `CapabilitySpec::Render` was not requested or readback was refused).
    Failed {
        /// Diagnostic failure reason.
        reason: Str,
    },
}

/// Request sent by a scenario actor to [`TestControl`](crate::TestControl) asking the child `Engine` to step `count`
/// deterministic `(Tick, Prepare, Render)` cycles (for example, to settle UI layout or GPU pipelines before inspection
/// or frame capture) (ADR-0077 Phase B).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.advance_frames")]
pub struct AdvanceFrames {
    /// Number of 60 Hz frame cycles to step (`0` is treated as `1`).
    pub count: u32,
}

/// Answer returned by [`TestControl`](crate::TestControl) for [`AdvanceFrames`] (ADR-0077 Phase B).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.frames_advanced")]
pub enum FramesAdvanced {
    /// Completed the requested cycles.
    Advanced {
        /// Total cycles executed for this request.
        frames_run: u32,
    },
    /// `CapabilitySpec::Render` was not enabled for this child environment.
    Unavailable {
        /// Diagnostic reason.
        reason: Str,
    },
}

/// Protocol spoken to [`TestControl`](crate::TestControl) inside every child environment (ADR-0077).
#[protocol(
    ReportPass,
    ReportFail,
    RecordEvidence,
    ReadFrame(answers = FrameCapture),
    AdvanceFrames(answers = FramesAdvanced),
)]
pub struct TestControlProtocol;

/// Request sent to [`Environments`](crate::Environments) asking it to execute one sandboxed child environment.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.run_environment")]
pub struct RunEnvironment {
    /// Declarative specification of the child environment.
    pub spec: EnvironmentSpec,
}

/// Reply to [`RunEnvironment`] carrying the assigned [`EnvironmentId`] and terminal [`EnvironmentOutcome`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.environment_result")]
pub struct EnvironmentResult {
    /// Monotonic identifier assigned to this run by [`Environments`](crate::Environments).
    pub id: EnvironmentId,
    /// Terminal outcome of the sandboxed run.
    pub outcome: EnvironmentOutcome,
}

/// Request sent to [`Environments`](crate::Environments) querying which capabilities this host vendors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.list_capabilities")]
pub struct ListCapabilities;

/// Reply to [`ListCapabilities`] listing sorted canonical names of all host-vendored capabilities.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.capability_list")]
pub struct CapabilityList {
    /// Sorted list of vendored capability names (built-in plus custom host capabilities and host mounts).
    pub capabilities: Vec<Str>,
}

/// Request sent to [`Environments`](crate::Environments) to open a live interactive child `Engine` session
/// (ADR-0077 Phase C).
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.open_session")]
pub struct OpenSession {
    /// Declarative specification of the child environment.
    pub spec: EnvironmentSpec,
    /// Initial playback mode (`Running` or `Paused`).
    pub playback: SessionPlayback,
}

/// Reply to [`OpenSession`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_opened")]
pub enum SessionOpened {
    /// Interactive session booted cleanly.
    Opened { info: SessionInfo },
    /// Session open was refused (capability gate, max sessions reached, or setup failure).
    Refused { reason: Str },
}

/// Request sent to [`Environments`](crate::Environments) to advance a live session by `frames` frames (`0` is treated
/// as `1`), even while `Paused`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.step_session")]
pub struct StepSession {
    pub id: EnvironmentId,
    pub frames: u32,
}

/// Reply to [`StepSession`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_stepped")]
pub enum SessionStepped {
    Stepped { id: EnvironmentId, frames_run: u32, total_frames: u64 },
    Error { reason: Str },
}

/// Request sent to [`Environments`](crate::Environments) to switch a live session between `Running` and `Paused`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.set_session_playback")]
pub struct SetSessionPlayback {
    pub id: EnvironmentId,
    pub playback: SessionPlayback,
}

/// Reply to [`SetSessionPlayback`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_playback_set")]
pub enum SessionPlaybackSet {
    Set { id: EnvironmentId, playback: SessionPlayback },
    Error { reason: Str },
}

/// Request sent to [`Environments`](crate::Environments) to drop the session's child `Engine` and instantiate a fresh
/// one from its original specification with zero state leaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.reset_session")]
pub struct ResetSession {
    pub id: EnvironmentId,
}

/// Reply to [`ResetSession`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_reset")]
pub enum SessionReset {
    Reset { info: SessionInfo },
    Error { reason: Str },
}

/// Request sent to [`Environments`](crate::Environments) to resize a live GPU session's offscreen viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.resize_session")]
pub struct ResizeSession {
    pub id: EnvironmentId,
    pub width_pixels: u32,
    pub height_pixels: u32,
}

/// Reply to [`ResizeSession`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_resized")]
pub enum SessionResized {
    Resized { info: SessionInfo },
    Error { reason: Str },
}

/// Request sent to [`Environments`](crate::Environments) to deliver typed pointer, keyboard, wheel, or focus events
/// into a live session's virtual window and step a frame.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.env.drive_session_input")]
pub struct DriveSessionInput {
    pub id: EnvironmentId,
    pub events: Vec<SessionInput>,
}

/// Reply to [`DriveSessionInput`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_input_applied")]
pub enum SessionInputApplied {
    Applied { id: EnvironmentId, applied: u32 },
    Error { reason: Str },
}

/// Request sent to [`Environments`](crate::Environments) to read back the current offscreen texture of a live session
/// as PNG bytes and a deterministic RGBA8 digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.capture_session_frame")]
pub struct CaptureSessionFrame {
    pub id: EnvironmentId,
}

/// Reply to [`CaptureSessionFrame`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.session_frame_captured")]
pub enum SessionFrameCaptured {
    Captured { id: EnvironmentId, frame: CapturedFrame },
    Error { reason: Str },
}

/// Request sent to [`Environments`](crate::Environments) to tear down a live session, release its GPU texture, and
/// optionally return its RAM file overlay diff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.close_session")]
pub struct CloseSession {
    pub id: EnvironmentId,
    pub persistence: OverlayPersistence,
}

/// Reply to [`CloseSession`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.env.session_closed")]
pub enum SessionClosed {
    Closed { id: EnvironmentId, diff: OverlayDiff },
    Error { reason: Str },
}

/// Request sent to [`Environments`](crate::Environments) to execute a host-registered custom command inside a live
/// interactive session's child `Engine` (ADR-0077).
#[derive(Debug, Bound)]
#[kind(name = "aether.env.command_session")]
pub struct CommandSession {
    /// Live interactive session identifier returned by [`OpenSession`].
    pub id: EnvironmentId,
    /// Host-registered [`SessionCommandProvider`](crate::SessionCommandProvider) kind name.
    pub command: KindName,
    /// Encoded `Plain` request bytes decoded by the registered provider.
    pub payload: Bytes,
}

/// Reply to [`CommandSession`].
#[derive(Debug, Bound)]
#[kind(name = "aether.env.session_command_replied")]
pub enum SessionCommandReplied {
    /// Command succeeded and returned encoded `Plain` reply bytes.
    Replied { id: EnvironmentId, payload: Bytes },
    /// Command failed or was not registered on the host.
    Error { reason: Str },
}

/// Request sent to [`Environments`](crate::Environments) listing all active interactive sessions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.list_sessions")]
pub struct ListSessions;

/// Reply to [`ListSessions`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.session_list")]
pub struct SessionList {
    pub sessions: Vec<SessionInfo>,
}

/// Protocol spoken to the host [`Environments`](crate::Environments) root (ADR-0077).
#[protocol(
    RunEnvironment(answers = EnvironmentResult),
    ListCapabilities(answers = CapabilityList),
    OpenSession(answers = SessionOpened),
    StepSession(answers = SessionStepped),
    SetSessionPlayback(answers = SessionPlaybackSet),
    ResetSession(answers = SessionReset),
    ResizeSession(answers = SessionResized),
    DriveSessionInput(answers = SessionInputApplied),
    CaptureSessionFrame(answers = SessionFrameCaptured),
    CommandSession(answers = SessionCommandReplied),
    CloseSession(answers = SessionClosed),
    ListSessions(answers = SessionList),
)]
pub struct EnvironmentsProtocol;

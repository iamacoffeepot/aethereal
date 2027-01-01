//! Host-side implementation of [`TestControl`] and the internal `Library` module publisher root (ADR-0077).

use super::{RawCapturedFrame, RawEvidenceItem};
use crate::control::PendingFrameRead;
use crate::{
    AdvanceFrames, FrameCapture, FramesAdvanced, ReadFrame, RecordEvidence, ReportFail, ReportPass, Scenario,
    ScenarioConfig, StartScenario, TestControl, TestControlConfig,
};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Ended, Fault, Given, Handle, How, Origin, Refused, Reply, Resource, Spawn,
    Turn, actor, path,
};
use aethereal_data::{Bound, Digest, Plain, Str, text};
use aethereal_library::{BytesPublished, Library, PublishBytes};
use aethereal_render::Renderer;
use aethereal_render::capture_image;
use aethereal_render::draw_list::{Area, DrawList, Entry};
use aethereal_render::readback::{Pixels, ReadBack, Readable, Region};
use aethereal_render::texture::TextureFormat;
use aethereal_window::WindowId;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::vec;
use std::vec::Vec;

/// Explicit offscreen render attachment recorded inside [`VerdictSink`] (Rule 7: no `Option<WindowId>`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RenderTarget {
    /// CPU-only child `Engine`; `ReadFrame` and `AdvanceFrames` report unavailable/failed immediately.
    #[default]
    Disabled,
    /// Offscreen GPU child `Engine` rendering onto `window`.
    Offscreen { window: WindowId, renderer: ActorRef<Renderer> },
}

/// Host-injected completion notification delivered to [`TestControl`] once an [`AdvanceFrames`] batch settles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.frames_stepped")]
pub struct FramesStepped {
    pub seq: u64,
    pub frames_run: u32,
}

/// Ask context tracking an in-flight `Renderer::ReadBack` initiated by [`TestControl::read_frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.read_back_ctx")]
pub struct ReadBackCtx {
    pub seq: u64,
}

/// Pending `AdvanceFrames` request queued by [`TestControl`] for the stepping loop to pump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AdvanceRequest {
    pub(crate) seq: u64,
    pub(crate) count: u32,
}

/// Terminal verdict state observed by the host stepping loop after each step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum VerdictState {
    /// Scenario is still running and has not reported pass or fail yet.
    #[default]
    Pending,
    /// Scenario reported [`ReportPass`].
    Passed { summary: Str },
    /// Scenario reported [`ReportFail`], trapped, or failed to spawn.
    Failed { reason: Str },
}

/// Verdict, recorded evidence/frames, and pending render-cycle requests shared with the child `Engine` stepping loop.
#[derive(Debug, Default)]
pub struct VerdictRecord {
    pub state: VerdictState,
    pub evidence: Vec<RawEvidenceItem>,
    pub frames: Vec<RawCapturedFrame>,
    pub render_target: RenderTarget,
    pub render_cycles_needed: u32,
    pub pending_advances: VecDeque<AdvanceRequest>,
}

/// Shared verdict and render-control channel handed into [`TestControl`] and inspected between child `Engine` steps.
///
/// Its lock is its own, as the runner reads verdict and frame-stepping requests outside the child `Engine` between
/// steps.
#[derive(Clone, Default)]
pub struct VerdictSink {
    record: Arc<Mutex<VerdictRecord>>,
}

impl Resource for VerdictSink {}

impl VerdictSink {
    /// Creates a fresh pending verdict sink configured for `render_target`.
    #[must_use]
    pub fn new(render_target: RenderTarget) -> Self {
        Self { record: Arc::new(Mutex::new(VerdictRecord { render_target, ..VerdictRecord::default() })) }
    }

    /// Returns this child `Engine`'s render target mode.
    #[must_use]
    pub fn render_target(&self) -> RenderTarget {
        self.locked().render_target
    }

    /// Records a pass verdict if no terminal verdict has been recorded yet.
    pub fn pass(&self, summary: Str) {
        let mut record = self.locked();
        if matches!(record.state, VerdictState::Pending) {
            record.state = VerdictState::Passed { summary };
        }
    }

    /// Records a fail verdict if no terminal verdict has been recorded yet.
    pub fn fail(&self, reason: Str) {
        let mut record = self.locked();
        if matches!(record.state, VerdictState::Pending) {
            record.state = VerdictState::Failed { reason };
        }
    }

    /// Appends one labeled evidence payload.
    pub fn push_evidence(&self, label: Str, bytes: Vec<u8>) {
        self.locked().evidence.push(RawEvidenceItem { label, bytes });
    }

    /// Appends one labeled captured offscreen frame.
    pub fn push_frame(&self, frame: RawCapturedFrame) {
        self.locked().frames.push(frame);
    }

    /// Signals that at least one offscreen render cycle is needed to fulfill a queued `ReadFrame`.
    pub fn request_render_cycle(&self) {
        let mut record = self.locked();
        record.render_cycles_needed = record.render_cycles_needed.saturating_add(1);
    }

    /// Consumes one pending `ReadFrame` render-cycle request if any are queued.
    pub(crate) fn take_render_cycle_request(&self) -> bool {
        let mut record = self.locked();
        if record.render_cycles_needed == 0 {
            return false;
        }
        record.render_cycles_needed -= 1;

        true
    }

    /// Enqueues an `AdvanceFrames` batch to be pumped once the child `Engine` becomes idle.
    pub(crate) fn request_advance_frames(&self, seq: u64, count: u32) {
        self.locked().pending_advances.push_back(AdvanceRequest { seq, count });
    }

    /// Pops the next queued `AdvanceFrames` batch, if any.
    pub(crate) fn pop_advance_request(&self) -> Option<AdvanceRequest> {
        self.locked().pending_advances.pop_front()
    }

    /// Returns whether a terminal verdict (`Passed` or `Failed`) has been recorded.
    #[must_use]
    pub fn is_decided(&self) -> bool {
        !matches!(self.locked().state, VerdictState::Pending)
    }

    /// Clones the current verdict state, evidence, and captured frames snapshot.
    #[must_use]
    pub fn snapshot(&self) -> (VerdictState, Vec<RawEvidenceItem>, Vec<RawCapturedFrame>) {
        let record = self.locked();

        (record.state.clone(), record.evidence.clone(), record.frames.clone())
    }

    /// Locks the verdict record, recovering cleanly if a prior holder panicked.
    fn locked(&self) -> MutexGuard<'_, VerdictRecord> {
        self.record.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl TestControl {
    /// Spawns the target scenario actor beneath `TestControl`, watches it, registers it on `TestControl`'s draw list
    /// when offscreen GPU rendering is enabled, and sends [`StartScenario`].
    pub(crate) fn handle_begin(config: TestControlConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mut sink = turn.take(config.sink)?;
        let frame_events = turn.take(config.frame_events)?;
        let render_target = turn.open(&mut sink)?.render_target();
        let config_bytes: Vec<u8> = match &config.scenario_config {
            ScenarioConfig::Empty => Vec::new(),
            ScenarioConfig::Bytes(blob) => turn.read(blob).to_vec(),
        };
        let spawned = if config.spawn_from_library {
            turn.spawn_named_raw::<Scenario>(&config.scenario_kind, None, &config_bytes)
        } else {
            spawn_from_loaded_modules(&config.modules, &config.scenario_kind, &config_bytes, turn)
        };

        match spawned {
            Ok(scenario) => {
                turn.watch(scenario);
                if let RenderTarget::Offscreen { renderer, .. } = render_target {
                    turn.to(renderer).send(&DrawList {
                        entries: vec![Entry::call_named(&config.scenario_kind, &(), Area::WINDOW)],
                    })?;
                }
                turn.to(scenario).send(&StartScenario)?;
            }
            Err(refused) => {
                let reason = text!("failed to spawn scenario `{}`: {refused:?}", config.scenario_kind);
                turn.open(&mut sink)?.fail(reason);
            }
        }

        Ok(Self { sink, frame_events, next_seq: 1, pending_reads: BTreeMap::new(), pending_advances: BTreeMap::new() })
    }

    /// Records [`ReportPass`].
    pub(crate) fn handle_report_pass(&mut self, report: ReportPass, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.open(&mut self.sink)?.pass(report.summary);

        Ok(())
    }

    /// Records [`ReportFail`].
    pub(crate) fn handle_report_fail(&mut self, report: ReportFail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.open(&mut self.sink)?.fail(report.reason);

        Ok(())
    }

    /// Records [`RecordEvidence`].
    pub(crate) fn handle_record_evidence(
        &mut self,
        item: RecordEvidence,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let bytes = turn.read(&item.bytes).to_vec();
        turn.open(&mut self.sink)?.push_evidence(item.label, bytes);

        Ok(())
    }

    /// Requests an offscreen rendered frame readback from `Renderer` and schedules a render cycle on the stepping loop.
    pub(crate) fn handle_read_frame(
        &mut self,
        request: ReadFrame,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<FrameCapture>, Fault> {
        let (window, renderer) = match turn.open(&mut self.sink)?.render_target() {
            RenderTarget::Disabled => {
                return Ok(Reply::Now(FrameCapture::Failed {
                    reason: Str::from_static("Render capability was not requested for this environment"),
                }));
            }
            RenderTarget::Offscreen { window, renderer } => (window, renderer),
        };

        let seq = self.allocate_seq();
        let (held, later) = turn.hold();
        self.pending_reads.insert(seq, PendingFrameRead { held, label: request.label });
        turn.to(renderer).ask(&ReadBack { of: Readable::NextFrame(window) }, &ReadBackCtx { seq })?;
        turn.open(&mut self.sink)?.request_render_cycle();

        Ok(Reply::Later(later))
    }

    /// Requests `request.count` deterministic `(Tick, Prepare, Render)` cycles from the host stepping loop.
    pub(crate) fn handle_advance_frames(
        &mut self,
        request: AdvanceFrames,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<FramesAdvanced>, Fault> {
        if matches!(turn.open(&mut self.sink)?.render_target(), RenderTarget::Disabled) {
            return Ok(Reply::Now(FramesAdvanced::Unavailable {
                reason: Str::from_static("Render capability was not requested for this environment"),
            }));
        }

        let count = request.count.max(1);
        let seq = self.allocate_seq();
        let (held, later) = turn.hold();
        self.pending_advances.insert(seq, held);
        turn.open(&mut self.sink)?.request_advance_frames(seq, count);

        Ok(Reply::Later(later))
    }

    /// Completes a pending [`AdvanceFrames`] ask once the host stepping loop finishes pumping the requested cycles.
    pub(crate) fn handle_frames_stepped(
        &mut self,
        stepped: FramesStepped,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(held) = self.pending_advances.remove(&stepped.seq) {
            turn.answer(held, &FramesAdvanced::Advanced { frames_run: stepped.frames_run })?;
        }

        Ok(())
    }

    /// Encodes `Renderer`'s RGBA8 pixel readback into PNG via `aethereal_render::capture_image`, hashes raw RGBA8
    /// pixels with BLAKE3, records labeled frames on [`VerdictSink`], and answers the caller's [`ReadFrame`].
    pub(crate) fn handle_pixels(
        &mut self,
        answered: Answered<Pixels>,
        ctx: ReadBackCtx,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingFrameRead { held, label }) = self.pending_reads.remove(&ctx.seq) else {
            return Ok(());
        };
        let (width_pixels, height_pixels, format, pixels) = match answered {
            Answered::Yes(Pixels::Read { width, height, format, pixels }) => (width, height, format, pixels),
            Answered::Yes(Pixels::Refused(why)) => {
                turn.answer(held, &FrameCapture::Failed { reason: text!("renderer refused frame readback: {why:?}") })?;
                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(
                    held,
                    &FrameCapture::Failed { reason: text!("renderer did not answer ReadBack: {why:?}") },
                )?;
                return Ok(());
            }
        };

        if !matches!(format, TextureFormat::Rgba8 | TextureFormat::Rgba8Srgb) {
            turn.answer(
                held,
                &FrameCapture::Failed {
                    reason: text!("unsupported offscreen frame format for PNG capture: {format:?}"),
                },
            )?;
            return Ok(());
        }

        let expected_bytes = usize::try_from(width_pixels)
            .ok()
            .and_then(|width| usize::try_from(height_pixels).ok().and_then(|height| width.checked_mul(height)))
            .and_then(|pixels_count| pixels_count.checked_mul(4));
        let rgba = turn.read(&pixels);
        if expected_bytes != Some(rgba.len()) {
            turn.answer(
                held,
                &FrameCapture::Failed {
                    reason: text!(
                        "captured pixel buffer length {} did not match {width_pixels}x{height_pixels} RGBA8",
                        rgba.len()
                    ),
                },
            )?;
            return Ok(());
        }

        let rgba_digest = Digest::of(rgba);
        let region = Region { x: 0, y: 0, width: width_pixels, height: height_pixels };
        let rgb = capture_image::cut(rgba, width_pixels, region);
        let png_bytes = match capture_image::png(&rgb, width_pixels, height_pixels, Vec::new()) {
            Ok(encoded) => encoded,
            Err(err) => {
                turn.answer(held, &FrameCapture::Failed { reason: text!("PNG encoding failed: {err}") })?;
                return Ok(());
            }
        };

        if !label.as_str().is_empty() {
            turn.open(&mut self.sink)?.push_frame(RawCapturedFrame {
                label,
                width_pixels,
                height_pixels,
                png: png_bytes.clone(),
                rgba_digest,
            });
        }

        let Ok(png_blob) = turn.put(png_bytes) else {
            turn.answer(
                held,
                &FrameCapture::Failed { reason: Str::from_static("child engine had no blob room for captured PNG") },
            )?;
            return Ok(());
        };

        turn.answer(held, &FrameCapture::Captured { width_pixels, height_pixels, png: png_blob, rgba_digest })?;

        Ok(())
    }

    /// Records failure if the watched scenario actor crashed or was terminated before reporting a verdict.
    pub(crate) fn handle_scenario_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match ended.how() {
            How::Closed => {}
            How::Failed(why) => {
                let reason = text!("scenario actor failed before reporting a verdict: {why:?}");
                turn.open(&mut self.sink)?.fail(reason);
            }
            How::Earlier => {
                turn.open(&mut self.sink)?.fail(text!("scenario actor ended before reporting a verdict"));
            }
        }

        Ok(())
    }

    /// Allocates the next monotonic request sequence number.
    fn allocate_seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);

        seq
    }
}

/// Attempts to spawn `scenario_kind` from each loaded guest module blob in order until one exports the kind.
fn spawn_from_loaded_modules(
    modules: &[Bytes],
    scenario_kind: &aethereal_data::KindName,
    scenario_config: &[u8],
    turn: &mut Beginning<'_, TestControl>,
) -> Result<aethereal_actor::ProtocolRef<Scenario>, Refused> {
    let mut last_error = Refused::NotMade;
    for module in modules {
        match turn.spawn_named_raw_from::<Scenario>(Origin::Blob(module), scenario_kind, None, scenario_config) {
            Ok(actor) => return Ok(actor),
            Err(Refused::NotMade | Refused::Missing(_)) => {
                last_error = Refused::NotMade;
            }
            Err(other) => return Err(other),
        }
    }

    Err(last_error)
}

/// State of publishing `spec.modules` into the child `Engine`'s `Library` before spawning the scenario.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PublishOutcome {
    /// Waiting for `Library::PublishBytes` to answer.
    #[default]
    Pending,
    /// All modules published cleanly into `Library`.
    Published,
    /// Publishing failed with a diagnostic reason.
    Failed(Str),
}

/// Shared publish-completion channel observed by the child runner while bootstrapping `Library`.
///
/// Its lock is its own, as the runner checks completion between steps outside the child `Engine`.
#[derive(Clone, Default)]
pub struct PublishSink {
    outcome: Arc<Mutex<PublishOutcome>>,
}

impl Resource for PublishSink {}

impl PublishSink {
    /// Creates a pending publish sink.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the publish outcome.
    pub fn set(&self, outcome: PublishOutcome) {
        *self.outcome.lock().unwrap_or_else(PoisonError::into_inner) = outcome;
    }

    /// Snapshots the current publish outcome.
    #[must_use]
    pub fn snapshot(&self) -> PublishOutcome {
        self.outcome.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// Ask context for [`ModulePublisher`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.env.publish_ctx")]
pub struct PublishCtx;

/// Config for [`ModulePublisher`].
#[derive(Bound)]
#[kind(name = "aether.env.module_publisher_config")]
pub struct ModulePublisherConfig {
    pub modules: Vec<Bytes>,
    pub sink: Given<PublishSink>,
}

/// Internal child-engine root that publishes `spec.modules` into `Library` before `TestControl` spawns the scenario.
#[derive(Bound)]
#[kind(name = "aether.env.module_publisher")]
pub struct ModulePublisher {
    sink: Handle<PublishSink>,
}

#[actor(depends(Library))]
impl ModulePublisher {
    fn begin(config: ModulePublisherConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let mut sink = turn.take(config.sink)?;
        if config.modules.is_empty() {
            turn.open(&mut sink)?.set(PublishOutcome::Published);
        } else {
            turn.to(path::<Library>(())).ask(&PublishBytes { modules: config.modules }, &PublishCtx)?;
        }

        Ok(Self { sink })
    }

    #[answer]
    fn published(
        &mut self,
        (answered, PublishCtx): (Answered<BytesPublished>, PublishCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let outcome = match answered {
            Answered::Yes(BytesPublished::Published { .. }) => PublishOutcome::Published,
            Answered::Yes(other) => PublishOutcome::Failed(text!("Library refused module publish: {other:?}")),
            Answered::No(why) => PublishOutcome::Failed(text!("Library did not answer PublishBytes: {why:?}")),
        };
        turn.open(&mut self.sink)?.set(outcome);

        Ok(())
    }
}

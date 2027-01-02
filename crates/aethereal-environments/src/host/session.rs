//! Stateful interactive child `Engine` session lifecycle (ADR-0077 Phase C).
//!
//! Each live session owns a persistent child `Engine`, tracks held keys and mouse buttons so `SessionInput::FocusLost`
//! releases them cleanly, and hands its offscreen `wgpu::Texture` directly to `Environments` via `Given<SharedTexture>`
//! actor mail so the parent `Renderer` can adopt and rebind it zero-copy with zero side-tables or locks.

use super::EnvironmentHost;
use super::raw::{RawCapturedFrame, RawEnvironmentOutcome, RawEnvironmentSpec, RawOverlayDiff};
use super::render::ActiveRenderRig;
use super::runner::{ChildUniverse, boot_child_universe, drain_quiescent, step_interactive_frame};
use crate::{OverlayPersistence, RenderMode, SessionInput};
use aethereal_actor::{Actors, Entry as LogEntry, Level, Logged, Resource, Root, Table, Tie, Unanswered};
use aethereal_data::{ActorPath, Decode, Encode, Kind, KindId, KindName, PathSegment, Str, text};
use aethereal_substrate::{Clock, Engine, Reached};
use aethereal_window::{Button, Event, Input};
use std::boxed::Box;
use std::collections::BTreeMap;
use std::vec::Vec;

/// Maximum child `Engine` steps run inside a single interactive frame cycle.
const MAX_INTERACTIVE_FRAME_STEPS: u32 = 128;

/// Optional-free offscreen GPU surface texture returned when opening or resetting a [`LiveSession`] (Rule 7).
pub enum SessionSurfaceTexture {
    /// Session has no offscreen GPU framebuffer (`CapabilitySpec::Render` not enabled).
    None,
    /// Live offscreen `wgpu::Texture` allocated on the host's shared `wgpu::Device`.
    Texture(wgpu::Texture),
}

/// Persistent interactive child `Engine` session owned exclusively by its ADR-0072 blocking [`EnvSession`](super::EnvSession)
/// actor.
pub struct LiveSession {
    spec: RawEnvironmentSpec,
    universe: ChildUniverse,
    frames_run: u64,
    held_keys: BTreeMap<Str, Str>,
    held_buttons: Vec<Button>,
    last_pointer_x: f32,
    last_pointer_y: f32,
}

impl LiveSession {
    /// Boots a persistent child `Engine` from `spec`, runs initial settling frames (when `CapabilitySpec::Render` is
    /// enabled), and returns the live session alongside its offscreen `wgpu::Texture` (if GPU-backed).
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message when capability validation or child `Engine` startup fails.
    pub fn open(host: &EnvironmentHost, spec: RawEnvironmentSpec) -> Result<(Self, SessionSurfaceTexture), Str> {
        let clock = host.inner.clock.as_ref();
        let start_nanos = clock.nanos();
        let mut universe = match boot_child_universe(host, &spec, clock, start_nanos) {
            Ok(universe) => universe,
            Err(outcome) => return Err(outcome_reason(*outcome)),
        };

        settle_initial_frames(&mut universe, clock);

        let texture = match universe.render_rig.texture() {
            Some(tex) => SessionSurfaceTexture::Texture(tex.clone()),
            None => SessionSurfaceTexture::None,
        };

        let session = Self {
            spec,
            universe,
            frames_run: 1,
            held_keys: BTreeMap::new(),
            held_buttons: Vec::new(),
            last_pointer_x: 0.0,
            last_pointer_y: 0.0,
        };

        Ok((session, texture))
    }

    /// Current framebuffer dimensions in pixels (`(0, 0)` for CPU-only sessions).
    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        match &self.universe.render_rig {
            ActiveRenderRig::Offscreen(rig) => rig.dimensions(),
            ActiveRenderRig::Disabled => (0, 0),
        }
    }

    /// Total frames stepped since opening or resetting this session.
    #[must_use]
    pub const fn frames_run(&self) -> u64 {
        self.frames_run
    }

    /// Advances the child `Engine` by `frames` deterministic 60 Hz frame cycles (`0` is treated as `1`).
    pub fn step_frames(&mut self, host: &EnvironmentHost, frames: u32) -> (u32, u64) {
        let count = frames.max(1);
        let clock = host.inner.clock.as_ref();
        for _ in 0..count {
            step_interactive_frame(&mut self.universe, MAX_INTERACTIVE_FRAME_STEPS, clock);
        }
        self.frames_run = self.frames_run.saturating_add(u64::from(count));

        (count, self.frames_run)
    }

    /// Delivers typed [`SessionInput`] events into the child `Engine`'s virtual window (synthesizing `KeyUp` and
    /// `PointerUp` releases for every held key/button before `FocusLost`), then steps frames so GPU picking and UI
    /// redraws take effect immediately.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message if the session cannot accept input.
    pub fn drive_input(&mut self, host: &EnvironmentHost, events: &[SessionInput]) -> Result<(u32, u64), Str> {
        let mut applied = 0_u32;
        let mut outbound = Vec::with_capacity(events.len());
        for event in events {
            match event {
                SessionInput::Window(input) => {
                    self.track_window_input(input);
                    outbound.push(Event::from(input.clone()));
                    applied = applied.saturating_add(1);
                }
                SessionInput::FocusGained => {
                    outbound.push(Event::FocusGained);
                    applied = applied.saturating_add(1);
                }
                SessionInput::FocusLost => {
                    let keys: Vec<(Str, Str)> = core::mem::take(&mut self.held_keys).into_iter().collect();
                    for (code, key) in keys {
                        outbound.push(Event::KeyUp { code, key });
                    }

                    let buttons: Vec<Button> = core::mem::take(&mut self.held_buttons);
                    for button in buttons {
                        outbound.push(Event::PointerUp { x: self.last_pointer_x, y: self.last_pointer_y, button });
                    }

                    outbound.push(Event::FocusLost);
                    applied = applied.saturating_add(1);
                }
            }
        }

        if let ActiveRenderRig::Offscreen(rig) = &self.universe.render_rig {
            for ev in outbound {
                rig.push_window_event(ev);
            }
        }

        let clock = host.inner.clock.as_ref();
        let _ = drain_quiescent(&mut self.universe, MAX_INTERACTIVE_FRAME_STEPS, clock);
        // Frame 1 resolves GPU pointer picking and delivers Pointed/Keyed; frame 2 redraws updated visuals.
        step_interactive_frame(&mut self.universe, MAX_INTERACTIVE_FRAME_STEPS, clock);
        step_interactive_frame(&mut self.universe, MAX_INTERACTIVE_FRAME_STEPS, clock);
        self.frames_run = self.frames_run.saturating_add(1);

        Ok((applied, self.frames_run))
    }

    /// Reads back the session's live offscreen texture as PNG bytes and a deterministic RGBA8 digest without stepping.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message when GPU rendering is disabled or GPU readback fails.
    pub fn capture_frame(&self, label: Str) -> Result<RawCapturedFrame, Str> {
        let ActiveRenderRig::Offscreen(rig) = &self.universe.render_rig else {
            return Err(Str::from_static("session has no offscreen framebuffer (CapabilitySpec::Render not enabled)"));
        };

        rig.capture_png(label)
    }

    /// Resizes the session's offscreen viewport texture, pumps redraws, and returns the new `wgpu::Texture` so the
    /// parent `Renderer` can rebind it in-place zero-copy.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message when dimensions are invalid or GPU rendering is disabled.
    pub fn resize(
        &mut self,
        host: &EnvironmentHost,
        width_pixels: u32,
        height_pixels: u32,
    ) -> Result<(u32, u32, u64, wgpu::Texture), Str> {
        let (width_pixels, height_pixels) = RenderMode::Offscreen { width_pixels, height_pixels }.validate()?;
        let new_texture = match &mut self.universe.render_rig {
            ActiveRenderRig::Offscreen(rig) => rig.resize(width_pixels, height_pixels),
            ActiveRenderRig::Disabled => {
                return Err(Str::from_static("session cannot resize without CapabilitySpec::Render"));
            }
        };

        let clock = host.inner.clock.as_ref();
        let _ = drain_quiescent(&mut self.universe, MAX_INTERACTIVE_FRAME_STEPS, clock);
        step_interactive_frame(&mut self.universe, MAX_INTERACTIVE_FRAME_STEPS, clock);
        step_interactive_frame(&mut self.universe, MAX_INTERACTIVE_FRAME_STEPS, clock);
        self.frames_run = self.frames_run.saturating_add(1);

        Ok((width_pixels, height_pixels, self.frames_run, new_texture))
    }

    /// Drops the current child `Engine` and instantiates a fresh one from the original specification with zero leaked
    /// state, returning the fresh offscreen `wgpu::Texture` (when GPU-backed) so parent viewports can rebind seamlessly.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message if rebooting the child `Engine` fails.
    pub fn reset(&mut self, host: &EnvironmentHost) -> Result<(u32, u32, u64, SessionSurfaceTexture), Str> {
        let clock = host.inner.clock.as_ref();
        let start_nanos = clock.nanos();
        let mut fresh = match boot_child_universe(host, &self.spec, clock, start_nanos) {
            Ok(universe) => universe,
            Err(outcome) => return Err(outcome_reason(*outcome)),
        };

        settle_initial_frames(&mut fresh, clock);

        let texture = match fresh.render_rig.texture() {
            Some(tex) => SessionSurfaceTexture::Texture(tex.clone()),
            None => SessionSurfaceTexture::None,
        };

        self.universe = fresh;
        self.held_keys.clear();
        self.held_buttons.clear();
        self.last_pointer_x = 0.0;
        self.last_pointer_y = 0.0;
        self.frames_run = 1;
        let (width_pixels, height_pixels) = self.dimensions();

        Ok((width_pixels, height_pixels, self.frames_run, texture))
    }

    /// Executes a host-registered [`SessionCommandProvider`](super::SessionCommandProvider) against this live session.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message if `command` is not registered or the provider returns an error.
    pub fn execute_command(
        &mut self,
        host: &EnvironmentHost,
        command: &KindName,
        payload: &[u8],
    ) -> Result<(Vec<u8>, u64), Str> {
        let Some(provider) = host.inner.session_commands.get(command) else {
            return Err(text!("host does not register session command `{command}`"));
        };
        let clock = host.inner.clock.as_ref();
        let mut cx = SessionCommandContext { session: self, clock };
        let reply = provider.execute(payload, &mut cx)?;

        Ok((reply, self.frames_run))
    }

    /// Extracts any requested overlay diff and drops the child `Engine`.
    #[must_use]
    pub fn close(self, persistence: OverlayPersistence) -> RawOverlayDiff {
        match persistence {
            OverlayPersistence::Discard => RawOverlayDiff::default(),
            OverlayPersistence::ReturnDiff => self.universe.tracker.snapshot_diff(),
        }
    }

    fn track_window_input(&mut self, input: &Input) {
        match input {
            Input::PointerMoved { x, y } => {
                self.last_pointer_x = *x;
                self.last_pointer_y = *y;
            }
            Input::PointerDown { x, y, button } => {
                self.last_pointer_x = *x;
                self.last_pointer_y = *y;
                if !self.held_buttons.contains(button) {
                    self.held_buttons.push(*button);
                }
            }
            Input::PointerUp { x, y, button } => {
                self.last_pointer_x = *x;
                self.last_pointer_y = *y;
                self.held_buttons.retain(|held| held != button);
            }
            Input::KeyDown { code, key, .. } => {
                self.held_keys.insert(code.clone(), key.clone());
            }
            Input::KeyUp { code, .. } => {
                self.held_keys.remove(code);
            }
            Input::Wheel { x, y, .. } => {
                self.last_pointer_x = *x;
                self.last_pointer_y = *y;
            }
            Input::Text { .. } => {}
        }
    }
}

/// Maximum stepping iterations allowed while awaiting a synchronous [`SessionCommandContext::ask_root`] or
/// [`SessionCommandContext::ask_path`] reply inside a child `Engine`.
const MAX_COMMAND_ASK_STEPS: u32 = 256;

/// Live child-`Engine` execution context handed to a host-supplied
/// [`SessionCommandProvider`](super::SessionCommandProvider) during [`CommandSession`](crate::CommandSession).
pub struct SessionCommandContext<'a> {
    session: &'a mut LiveSession,
    clock: &'a dyn Clock,
}

impl SessionCommandContext<'_> {
    /// Mutable access to the session's isolated child `Engine`.
    #[must_use]
    pub fn engine(&mut self) -> &mut Engine {
        &mut self.session.universe.engine
    }

    /// Current framebuffer dimensions in pixels (`(0, 0)` for CPU-only sessions).
    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        self.session.dimensions()
    }

    /// Drains pending mail, inline blocking actors, and GPU mappings until quiescent or `max_steps`.
    pub fn drain(&mut self, max_steps: u32) -> u32 {
        drain_quiescent(&mut self.session.universe, max_steps, self.clock)
    }

    /// Advances the child `Engine` by `frames` interactive 60 Hz frame cycles (`0` is treated as `1`).
    pub fn step_frames(&mut self, frames: u32) {
        let count = frames.max(1);
        for _ in 0..count {
            step_interactive_frame(&mut self.session.universe, MAX_INTERACTIVE_FRAME_STEPS, self.clock);
        }
        self.session.frames_run = self.session.frames_run.saturating_add(u64::from(count));
    }

    /// Updates the UI scale factor on the child virtual offscreen window and steps a settling frame.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message if the session has no offscreen GPU window or `scale` is non-positive/non-finite.
    pub fn set_scale(&mut self, scale: f64) -> Result<(), Str> {
        if !scale.is_finite() || scale <= 0.0 {
            return Err(text!("UI scale must be finite and positive, got {scale}"));
        }
        match &mut self.session.universe.render_rig {
            ActiveRenderRig::Offscreen(rig) => {
                rig.set_scale(scale);
                let _ = drain_quiescent(&mut self.session.universe, MAX_INTERACTIVE_FRAME_STEPS, self.clock);
                Ok(())
            }
            ActiveRenderRig::Disabled => Err(Str::from_static("session has no offscreen window to scale")),
        }
    }

    /// Sends a fire-and-forget message from the child `Engine`'s outside seat to root `R` (at unit key `()`).
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message if root `R` is absent or encoding fails.
    pub fn tell_root<R, K>(&mut self, mail: &K) -> Result<(), Str>
    where
        R: Root,
        K: Kind + Encode<Actors>,
    {
        let root_path = ActorPath::from_root(&PathSegment::new(R::NAME, &()));
        let Some(target) = Table::resolve(self.session.universe.engine.table(), &root_path) else {
            return Err(text!("child environment root `{}` is not installed", R::NAME));
        };
        let outside = self.session.universe.outside;
        self.session
            .universe
            .engine
            .send_outside(outside, target, mail, |_| Tie::TELL)
            .map_err(|err| text!("failed to send `{}` to `{}`: {err:?}", K::NAME, R::NAME))?;

        let _ = drain_quiescent(&mut self.session.universe, MAX_INTERACTIVE_FRAME_STEPS, self.clock);

        Ok(())
    }

    /// Sends a request from the child `Engine`'s outside seat to root `R` (at unit key `()`) and pumps until `A` arrives.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message if root `R` is absent, refuses/drops the request, or the reply fails to decode.
    pub fn ask_root<R, K, A>(&mut self, request: &K) -> Result<A, Str>
    where
        R: Root,
        K: Kind + Encode<Actors>,
        A: Kind + Decode<Actors>,
    {
        let root_path = ActorPath::from_root(&PathSegment::new(R::NAME, &()));
        self.ask_path(&root_path, request)
    }

    /// Sends a request from the child `Engine`'s outside seat to `target` and pumps until `A` arrives.
    ///
    /// # Errors
    ///
    /// Returns a diagnostic message if `target` is absent, refuses/drops the request, or the reply fails to decode.
    pub fn ask_path<K, A>(&mut self, target: &ActorPath, request: &K) -> Result<A, Str>
    where
        K: Kind + Encode<Actors>,
        A: Kind + Decode<Actors>,
    {
        let Some(seated) = Table::resolve(self.session.universe.engine.table(), target) else {
            return Err(text!("child environment actor `{target}` is not present"));
        };
        let outside = self.session.universe.outside;
        let count = self
            .session
            .universe
            .engine
            .ask_outside(outside, seated, request, KindId::of::<A>())
            .map_err(|err| text!("failed to ask `{}` of `{target}`: {err:?}", K::NAME))?;

        let mut drained = 0u32;
        loop {
            while let Some(arrival) = self.session.universe.outside_inbox.pop() {
                match arrival.reached() {
                    Reached::Answered(id) if id == count => {
                        return arrival
                            .read::<A>()
                            .map_err(|err| text!("failed to decode reply `{}` from `{target}`: {err:?}", A::NAME))?
                            .ok_or_else(|| text!("unexpected reply kind from `{target}` (expected `{}`)", A::NAME));
                    }
                    Reached::Unanswered(id) if id == count => {
                        let why = arrival.read::<Unanswered>().ok().flatten();
                        return Err(text!("`{target}` did not answer `{}`: {why:?}", K::NAME));
                    }
                    _ => {}
                }
            }
            if drained >= MAX_COMMAND_ASK_STEPS {
                return Err(text!("timed out waiting for `{target}` to answer `{}`", K::NAME));
            }
            let ran = drain_quiescent(&mut self.session.universe, 16, self.clock);
            if ran == 0 {
                if matches!(self.session.universe.render_rig, ActiveRenderRig::Offscreen(_)) {
                    step_interactive_frame(&mut self.session.universe, 32, self.clock);
                    drained = drained.saturating_add(16);
                } else {
                    drained = drained.saturating_add(1);
                }
            } else {
                drained = drained.saturating_add(ran);
            }
        }
    }

    /// Reads up to `most` recent `Warn` / `Error` / fault log lines recorded for `actor` inside the child `Engine`.
    #[must_use]
    pub fn actor_warn_error_logs(&self, actor: &ActorPath, most: usize) -> Vec<Str> {
        let Logged::Kept(kept) = self.session.universe.engine.logged(actor) else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        for entry in kept.entries() {
            let formatted = match entry {
                LogEntry::Line { level: level @ (Level::Warn | Level::Error), text } => {
                    Some(text!("[{level:?}] {text}"))
                }
                LogEntry::Line { .. } => None,
                LogEntry::Failed(message) => Some(text!("failed: {message}")),
                LogEntry::EndFailed(message) => Some(text!("end_failed: {message}")),
                LogEntry::Dropped(message) => Some(text!("dropped: {message}")),
                LogEntry::Unbrought(message) => Some(text!("unbrought: {message}")),
                LogEntry::JobFaulted(message) => Some(text!("job_faulted: {message}")),
                LogEntry::Unread(message) => Some(text!("unread: {message:?}")),
            };
            if let Some(line) = formatted {
                lines.push(line);
                if lines.len() >= most {
                    break;
                }
            }
        }

        lines
    }
}

/// Exclusive ownership slot held inside a persistent ADR-0072 [`EnvSession`](super::EnvSession) actor
/// (Rule 7: explicit enum, zero `Arc`/`Mutex`, zero `Option<LiveSession>`).
pub enum SessionSlot {
    /// Actor spawned and awaiting its initial `Open` turn.
    Unopened,
    /// Interactive child `Engine` is live and owned exclusively by its `EnvSession` actor.
    Alive(Box<LiveSession>),
    /// Session was closed and its child `Engine` has been dropped.
    Closed,
}

impl Resource for SessionSlot {}

/// Settles initial actor startup and renders initial frames so UI boards, fonts, and meshes populate the offscreen
/// texture immediately on `OpenSession` and `ResetSession`.
fn settle_initial_frames(universe: &mut ChildUniverse, clock: &dyn Clock) {
    let _ = drain_quiescent(universe, MAX_INTERACTIVE_FRAME_STEPS, clock);
    if matches!(universe.render_rig, ActiveRenderRig::Offscreen(_)) {
        step_interactive_frame(universe, MAX_INTERACTIVE_FRAME_STEPS, clock);
        step_interactive_frame(universe, MAX_INTERACTIVE_FRAME_STEPS, clock);
    }
}

/// Extracts a human-readable refusal message from a setup-time [`RawEnvironmentOutcome`].
fn outcome_reason(outcome: RawEnvironmentOutcome) -> Str {
    match outcome {
        RawEnvironmentOutcome::Failed { reason, .. } | RawEnvironmentOutcome::Skipped { reason } => reason,
        RawEnvironmentOutcome::DuplicateCapability { kind } => text!("duplicate capability `{kind}`"),
        RawEnvironmentOutcome::TimedOut { .. } => Str::from_static("session setup timed out"),
        RawEnvironmentOutcome::StepBudgetExceeded { .. } => Str::from_static("session setup exceeded step budget"),
        RawEnvironmentOutcome::Stalled { .. } => Str::from_static("session setup stalled"),
        RawEnvironmentOutcome::Passed { summary, .. } => summary,
    }
}

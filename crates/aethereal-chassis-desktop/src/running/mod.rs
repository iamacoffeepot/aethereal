//! The program run on winit's event loop through its lifecycle: started once its windows and GPU are open, cycled each
//! frame, as the display frees one, as fast as they are made, or at a rate, its windows opened and closed between
//! steps as the window root asks, and stopped when its last window has closed or it quits (ADR-0020, ADR-0021,
//! ADR-0024, ADR-0027).
//!
//! To keep Wayland, `AppKit`, and Win32 event queues draining continuously even during slow guest turns or heavy GPU
//! uploads, [`Headless`](aethereal_chassis_headless::Headless) and [`Clockwork`](aethereal_pace::Clockwork) run on a dedicated engine thread ([`engine::EngineRunner`]). `winit`'s main
//! thread owns the native windows and swapchain surfaces (`acquire` and `present`) and never blocks inside engine
//! steps, preserving exact lockstep frame ordering with at most one frame in flight at a time.

mod engine;
mod pacing;
mod window;
mod windowing;

use crate::audio::AudioOutput;
use crate::gpu::{Screen, ServedScreen};
use crate::redrawing::Hold;
use crate::serving::{Acquired, Drawing};
use aethereal_chassis_headless::{Exit, Monotonic, Timer};
use aethereal_substrate::{Clock, Lifecycle, ProgramError, Settled};
use aethereal_window::{Hosting, MadeCursors, WindowId as AetherealWindowId};
use core::error::Error;
use core::fmt;
use core::mem;
use core::time::Duration;
use engine::{Done, EngineRunner, EngineSnapshot, Order, ResolvedWindowing, WindowingAck};
use pacing::{Due, Pacing, Undrawing, Undrawn};
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::task::{Wake, Waker};
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::error::EventLoopError;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{CustomCursor, WindowId};

/// User event sent to `winit`'s event loop by background engine wakes or the dedicated engine thread.
enum Woken {
    /// A source, timer, or job pushed work into the engine while the loop waited.
    Engine,
    /// The engine thread paused between steps so `winit` can apply windowing requests and send [`WindowingAck`].
    Windowing { requests: Vec<ResolvedWindowing>, ack: mpsc::SyncSender<WindowingAck> },
    /// The engine thread completed its current [`Order`].
    Done(Done),
    /// The `cpal` audio stream reported a route change or device loss requiring off-thread recovery.
    AudioRecovery,
}

/// What the engine wakes the event loop by: its proxy, through which any thread sends it [`Woken::Engine`]. A proxy is
/// not `Sync`, so the mutex holds it for the threads that share the waker.
struct Proxy(Arc<Mutex<EventLoopProxy<Woken>>>);

impl Wake for Proxy {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        // Refused only once the loop has ended, when nothing waits to be woken.
        let _ = self.0.lock().unwrap_or_else(PoisonError::into_inner).send_event(Woken::Engine);
    }
}

/// The desktop host: runs a program on `winit`'s native event loop with GPU windows (ADR-0001, ADR-0024).
#[derive(Debug)]
pub enum Desktop {}

/// Why a program on the desktop did not run to its end: it did not start, or the desktop could not run it.
#[derive(Debug)]
pub enum Failed {
    /// The program did not start, as this says.
    Unstarted(ProgramError),
    /// winit's event loop did not run.
    EventLoop(EventLoopError),
    /// The program bootstrapped without serving the desktop an end it runs a program with, named here: it lists no
    /// renderer, or no window root.
    Unserved(&'static str),
    /// The event loop ended before the program did: before it was bootstrapped, or with it still running.
    Unended,
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unstarted(error) => write!(f, "{error}"),
            Self::EventLoop(error) => write!(f, "the event loop did not run: {error}"),
            Self::Unserved(end) => write!(f, "the program served the desktop no end of {end}"),
            Self::Unended => write!(f, "the event loop ended before the program did"),
        }
    }
}

impl Error for Failed {}

impl From<ProgramError> for Failed {
    fn from(error: ProgramError) -> Self {
        Self::Unstarted(error)
    }
}

impl Desktop {
    /// Runs the program `settled` on winit's event loop, as the desktop's [`run`](aethereal_substrate::Host::run) says.
    pub(crate) fn run_settled(settled: Settled<Self>) -> Result<Exit, Failed> {
        let workers = settled.engine().worker_threads();
        let blocking_workers = settled.running().blocking_worker_threads();
        let stop_within = Duration::from_millis(settled.running().stop_within_millis);
        let event_loop = EventLoop::<Woken>::with_user_event().build().map_err(Failed::EventLoop)?;
        let proxy = Arc::new(Mutex::new(event_loop.create_proxy()));
        let mut app = App {
            workers,
            blocking_workers,
            stop_within,
            clock: Monotonic::new(),
            proxy,
            stage: Stage::Settled(Box::new(settled)),
            finished_engine: FinishedEngine::None,
        };
        let run_result = event_loop.run_app(&mut app).map_err(Failed::EventLoop);
        // Drop the event loop first so any unconsumed Woken::Windowing ack senders disconnect immediately before we
        // join the engine thread.
        let ended = match app.stage {
            Stage::Ended(ended) => ended,
            Stage::Running(mut running) => {
                running.engine.shutdown();
                let should_join = run_result.is_ok();
                if should_join {
                    running.engine.join();
                }
                Err(Failed::Unended)
            }
            Stage::Settled(_) | Stage::Opening => Err(Failed::Unended),
        };
        match app.finished_engine {
            FinishedEngine::Join(engine) => engine.join(),
            FinishedEngine::Detach(mut engine) => engine.shutdown(),
            FinishedEngine::None => {}
        }
        run_result?;

        ended
    }
}

/// How the engine thread is finalized once `event_loop` has been dropped.
enum FinishedEngine {
    None,
    /// Clean exit: join the engine thread after `event_loop` drops.
    Join(EngineRunner),
    /// Timed-out stop: signal shutdown without blocking exit if a guest turn is wedged.
    Detach(EngineRunner),
}

/// The host, as winit's event loop calls it.
struct App {
    workers: NonZeroUsize,
    blocking_workers: Option<NonZeroUsize>,
    stop_within: Duration,
    clock: Monotonic,
    /// Shared winit event-loop proxy used by the engine waker and the engine thread (`EventLoopProxy` is `Send` but
    /// not `Sync`).
    proxy: Arc<Mutex<EventLoopProxy<Woken>>>,
    stage: Stage,
    finished_engine: FinishedEngine,
}

/// Where the program stands in the event loop.
enum Stage {
    /// The loop has not begun: this is the program, its settings read, to bootstrap.
    Settled(Box<Settled<Desktop>>),
    /// The program is being bootstrapped, within the loop's first callback.
    Opening,
    /// The program runs.
    Running(Box<Running>),
    /// The program ended, as this says, and the loop is ending: it ran to its end, or did not.
    Ended(Result<Exit, Failed>),
}

/// Whether the dedicated engine thread is currently idle or executing an [`Order`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flight {
    /// Ready to accept the next [`Order`].
    Idle,
    /// Running a frame cycle (or drawn held cycle) that holds acquired swapchain textures.
    Frame { started_nanos: u64 },
    /// Running a non-surface order (`Settle`, `UndrawnCycle`, or undrawn `Held`).
    Settling { started_nanos: u64 },
}

impl Flight {
    /// Whether an in-flight order currently owns acquired swapchain textures on `Drawing`.
    pub(super) const fn holds_surface(self) -> bool {
        matches!(self, Self::Frame { .. })
    }

    const fn is_idle(self) -> bool {
        matches!(self, Self::Idle)
    }
}

/// Surface-touching window events that arrived from the OS while [`Flight::Frame`] owned the swapchain textures, kept
/// in order and flushed the instant the frame finishes.
#[derive(Debug)]
struct DeferredEvents<K = AetherealWindowId> {
    resizes: Vec<(K, u32, u32)>,
    redraws: Vec<(K, u64)>,
    destroyed: Vec<K>,
}

impl<K> Default for DeferredEvents<K> {
    fn default() -> Self {
        Self { resizes: Vec::new(), redraws: Vec::new(), destroyed: Vec::new() }
    }
}

impl<K: Copy + PartialEq> DeferredEvents<K> {
    /// Records the latest resize for `window` while a frame is in flight, coalescing multiple resizes for the same
    /// window so only its newest size is applied once the frame finishes.
    pub(super) fn resize(&mut self, window: K, width: u32, height: u32) {
        if let Some(slot) = self.resizes.iter_mut().find(|(id, _, _)| *id == window) {
            slot.1 = width;
            slot.2 = height;
        } else {
            self.resizes.push((window, width, height));
        }
    }

    pub(super) fn redraw(&mut self, window: K, now: u64) {
        if let Some(slot) = self.redraws.iter_mut().find(|(id, _)| *id == window) {
            slot.1 = now;
        } else {
            self.redraws.push((window, now));
        }
    }

    pub(super) fn destroy(&mut self, window: K) {
        if !self.destroyed.contains(&window) {
            self.destroyed.push(window);
        }
    }

    fn is_empty(&self) -> bool {
        self.resizes.is_empty() && self.redraws.is_empty() && self.destroyed.is_empty()
    }
}

/// Whether the loop owes the engine thread a settle pass for recent input, wakes, or completed frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettleNeed {
    /// Up to date; nothing arrived since the last settled pass.
    Clean,
    /// Pending input, engine wake, or frame completion needs a settle pass once idle.
    Due,
}

/// A program running in its windows on `winit`'s thread while [`EngineRunner`] steps the engine off-thread.
struct Running {
    engine: EngineRunner,
    drawing: Box<Drawing>,
    windowing: Arc<Hosting>,
    /// Live native `cpal` audio output controller kept alive for the desktop event loop (ADR-0073 §6).
    audio: AudioOutput,
    /// The cursors made of the images the windows showed, each made once (ADR-0055).
    cursors: MadeCursors<CustomCursor>,
    clock: Monotonic,
    stopping: Stopping,
    pacing: Pacing,
    redraws: Redraws,
    undrawn: Undrawn,
    idle_pacing: Option<Timer>,
    flight: Flight,
    snapshot: EngineSnapshot,
    deferred: DeferredEvents,
    settle_need: SettleNeed,
    woken_while_busy: bool,
    last_settled: bool,
    lookahead_due: bool,
    acquire_retry: AcquireRetry,
    unpresented_dirty_streak: u8,
}

/// Backoff state after a drawable surface fails to hand a texture (`Outdated`, `Lost`, `Timeout`, `Occluded`),
/// preventing busy-spins while ensuring dirty frames recover without waiting on a silent compositor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AcquireRetry {
    /// Ready to attempt surface acquisition immediately when a redraw is due.
    Ready,
    /// Wait until this monotonic timestamp (nanoseconds) before retrying surface acquisition.
    WaitUntil { nanos: u64 },
}

/// Whether a window's redraw has come since the loop last settled: the redraws winit sends together, one for each
/// window the compositor asked a frame of, are drawn as one frame as the loop next settles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Redraws {
    /// None has come.
    Unheard,
    /// One has, and a frame is drawn as the loop settles.
    Come,
}

/// Whether the program has been asked to stop, as the host keeps it.
#[derive(Debug, Clone, Copy)]
enum Stopping {
    /// It has not.
    Not,
    /// It has, and `Stop` must finish by this time on the host's clock, in nanoseconds.
    By(u64),
}

/// What the loop does once it has evaluated the current state.
enum Next {
    /// Waits on the windows' events, engine wakes, and in-flight orders.
    Wait,
    /// Waits on the windows' events until this time on the host's clock, in nanoseconds, then looks again: when a
    /// capped frame is next due, or when the time a program asked to stop gives `Stop` has passed.
    LookAt(u64),
    /// Ends, the program having ended as this says: it ran to its end, or did not boot.
    End(Result<Exit, Failed>),
    /// Takes the windows' pending events at once, without waiting, then settles again: the engine still had work
    /// when its budget between events ran out.
    Continue,
}

/// What the loop does next once the engine stepped as far as its budget let it: `next` once it `settled`, idle, or
/// else takes the windows' events at once and settles again.
fn yielding(settled: bool, next: Next) -> Next {
    if settled {
        next
    } else {
        Next::Continue
    }
}

/// Whether a budget of `budget_nanos` begun at `start_nanos` is spent at `now_nanos`.
const fn budget_spent(start_nanos: u64, now_nanos: u64, budget_nanos: u64) -> bool {
    now_nanos.saturating_sub(start_nanos) >= budget_nanos
}

impl ApplicationHandler<Woken> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        let stage = mem::replace(&mut self.stage, Stage::Opening);
        self.stage = match stage {
            Stage::Settled(settled) => match self.open(event_loop, *settled) {
                Ok(running) => Stage::Running(Box::new(running)),
                Err(failed) => Stage::Ended(Err(failed)),
            },
            // The loop resumes again only where a platform suspends it, and the windows stay open through it.
            stage @ (Stage::Opening | Stage::Running(_) | Stage::Ended(_)) => stage,
        };
        if let Stage::Ended(_) = self.stage {
            event_loop.exit();
        }
    }

    /// Routes what winit says of a window to the window capability's window it is, by winit's id for it (ADR-0024).
    fn window_event(&mut self, _: &ActiveEventLoop, native: WindowId, event: WindowEvent) {
        let Stage::Running(running) = &mut self.stage else {
            return;
        };
        let Some(window) = running.drawing.routes.get(&native).copied() else {
            return;
        };
        match event {
            WindowEvent::RedrawRequested => running.redrawn(window),
            heard => running.heard(window, heard),
        }
    }

    /// Handles wakes from background sources, synchronous between-step windowing batches, and completed orders from
    /// the dedicated engine thread.
    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: Woken) {
        let Stage::Running(running) = &mut self.stage else {
            return;
        };
        match event {
            Woken::Engine => running.mark_needs_settle(),
            Woken::Windowing { requests, ack } => {
                let quit = running.apply_windowing(event_loop, requests);
                let _ = ack.send(WindowingAck { quit });
            }
            Woken::Done(done) => running.on_done(done),
            Woken::AudioRecovery => running.audio.recover_if_needed(),
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Stage::Running(running) = &mut self.stage else {
            return;
        };
        let now = self.clock.nanos();
        if running.audio.is_recovery_pending()
            || running.audio.next_retry_at_nanos().is_some_and(|retry_at| now >= retry_at)
        {
            running.audio.recover_if_needed();
        }
        let next = match (running.tick(now, self.stop_within), running.audio.next_retry_at_nanos()) {
            (Next::Wait, Some(retry_at)) => Next::LookAt(retry_at),
            (Next::LookAt(at), Some(retry_at)) => Next::LookAt(at.min(retry_at)),
            (other, _) => other,
        };
        match next {
            Next::Wait => event_loop.set_control_flow(ControlFlow::Wait),
            Next::Continue => event_loop.set_control_flow(ControlFlow::Poll),
            Next::LookAt(at) => {
                let rest = Duration::from_nanos(at.saturating_sub(now));
                #[allow(clippy::disallowed_methods)] // The native host owns the real clock (ADR-0001).
                let wake = Instant::now() + rest;
                event_loop.set_control_flow(ControlFlow::WaitUntil(wake));
            }
            Next::End(ended) => {
                let timed_out = matches!(ended, Ok(Exit::OutOfTime(_)));
                let prev = mem::replace(&mut self.stage, Stage::Ended(ended));
                if let Stage::Running(mut running) = prev {
                    running.engine.shutdown();
                    self.finished_engine = if timed_out {
                        FinishedEngine::Detach(running.engine)
                    } else {
                        FinishedEngine::Join(running.engine)
                    };
                }
                event_loop.exit();
            }
        }
    }
}

impl App {
    /// Bootstraps `settled` on the screen of `event_loop`, opens its windows and GPU, hands `Engine` and `Clockwork`
    /// to the dedicated engine thread, and asks for the first frame.
    fn open(&self, event_loop: &ActiveEventLoop, settled: Settled<Desktop>) -> Result<Running, Failed> {
        let (mut engine, screen) = pollster::block_on(settled.bootstrap(Screen::new(event_loop)))?;
        let ServedScreen { drawing, windowing, mut runners, clockwork, audio } =
            screen.into_served().map_err(Failed::Unserved)?;
        runners.serve_worker_stack(aethereal_chassis_headless::Headless::guest_worker_stack(&engine));
        let worker_stack = runners.worker_stack();
        runners.runners_with_blocking(self.workers, self.blocking_workers).run_for(&mut engine);
        engine.set_wake(Waker::from(Arc::new(Proxy(Arc::clone(&self.proxy)))));
        let windowing = Arc::new(windowing);
        let snapshot = EngineSnapshot {
            lifecycle: Lifecycle::Booting,
            clock_runs: clockwork.runs(),
            clock_owed: clockwork.is_owed(),
        };
        let engine_runner = EngineRunner::spawn(
            engine,
            self.workers,
            worker_stack,
            clockwork,
            Arc::clone(&windowing),
            self.clock,
            Arc::clone(&self.proxy),
        );
        let pacing = Pacing::new(drawing.presenting(), self.clock.nanos());
        drawing.ask_next();
        let wake_proxy = Arc::clone(&self.proxy);
        audio.set_recovery_waker(Arc::new(move || {
            let _ = wake_proxy.lock().unwrap_or_else(PoisonError::into_inner).send_event(Woken::AudioRecovery);
        }));

        Ok(Running {
            engine: engine_runner,
            drawing,
            windowing,
            audio,
            cursors: MadeCursors::default(),
            clock: self.clock,
            stopping: Stopping::Not,
            pacing,
            redraws: Redraws::Unheard,
            undrawn: Undrawn::Unplanned,
            idle_pacing: None,
            flight: Flight::Idle,
            snapshot,
            deferred: DeferredEvents::default(),
            settle_need: SettleNeed::Due,
            woken_while_busy: false,
            last_settled: true,
            lookahead_due: false,
            acquire_retry: AcquireRetry::Ready,
            unpresented_dirty_streak: 0,
        })
    }
}

impl Running {
    /// Marks that new input, a background wake, or a finished cycle needs a settle pass on the engine thread.
    pub(super) fn mark_needs_settle(&mut self) {
        if self.flight.is_idle() {
            self.settle_need = SettleNeed::Due;
        } else {
            self.woken_while_busy = true;
        }
    }

    /// Takes in winit's redraw of `window`, as the compositor asked for its next frame: deferred until `Done::Frame`
    /// if a frame currently owns the swapchain surfaces, otherwise applied at once.
    fn redrawn(&mut self, window: AetherealWindowId) {
        let now = self.clock.nanos();
        if self.flight.holds_surface() {
            self.deferred.redraw(window, now);
            return;
        }
        self.drawing.redrawn(window, now);
        self.redraws = Redraws::Come;
    }

    /// Flushes surface-touching OS events (`Resized`, `RedrawRequested`, `Destroyed`) that arrived while a frame was
    /// in flight. Returns whether any resize was flushed.
    fn flush_deferred(&mut self) -> bool {
        if self.deferred.is_empty() {
            return false;
        }
        let had_resize = !self.deferred.resizes.is_empty();
        let resizes = mem::take(&mut self.deferred.resizes);
        let redraws = mem::take(&mut self.deferred.redraws);
        let destroyed = mem::take(&mut self.deferred.destroyed);
        for (window, width, height) in resizes {
            self.drawing.resized(window, width, height);
        }
        for (window, now) in redraws {
            self.drawing.redrawn(window, now);
            self.redraws = Redraws::Come;
        }
        for window in destroyed {
            self.close(window);
        }
        if had_resize {
            self.acquire_retry = AcquireRetry::Ready;
        }
        had_resize
    }

    /// Completes a finished frame cycle: presents drawn frames, flushes deferred surface events, and updates idle
    /// pacing, lookahead, or retry backoff.
    fn on_frame_done(&mut self, acquired: Acquired, snapshot: EngineSnapshot) {
        self.snapshot = snapshot;
        let now = self.clock.nanos();
        let presented = self.drawing.serve(now);
        self.undrawn.drawn();
        let had_resize = self.flush_deferred();
        let dirty = self.drawing.is_dirty();
        let follows = self.pacing.follows();
        let awaits_undrawn = self.drawing.awaits_undrawn();
        let budget_nanos = self.drawing.budget.nanos();

        let display = if presented {
            FrameDisplay::Presented
        } else {
            FrameDisplay::Unpresented
        };
        let scene = if dirty {
            SceneDirty::Dirty
        } else {
            SceneDirty::Clean
        };
        let context = FrameDoneContext {
            display,
            acquired,
            scene,
            had_resize,
            can_lookahead: awaits_undrawn && follows,
            unpresented_dirty_streak: self.unpresented_dirty_streak,
        };
        match frame_done_outcome(context) {
            FrameDoneOutcome::EnterIdle => {
                self.unpresented_dirty_streak = 0;
                self.idle_pacing = Some(Timer::new(now.saturating_add(budget_nanos), budget_nanos));
            }
            FrameDoneOutcome::Continue { arm_lookahead } => {
                self.idle_pacing = None;
                self.unpresented_dirty_streak = 0;
                self.acquire_retry = AcquireRetry::Ready;
                if follows {
                    self.drawing.ask_next();
                }
                if arm_lookahead {
                    self.lookahead_due = true;
                }
            }
            FrameDoneOutcome::WakeDirtyNow => {
                self.idle_pacing = None;
                self.unpresented_dirty_streak = 1;
                self.acquire_retry = AcquireRetry::Ready;
                self.wake_drawing();
            }
            FrameDoneOutcome::RetryDirtyAfterBudget => {
                self.idle_pacing = None;
                self.acquire_retry = AcquireRetry::WaitUntil { nanos: now.saturating_add(budget_nanos) };
            }
        }
        self.settle_need = SettleNeed::Due;
        self.woken_while_busy = false;
    }

    /// Completes an in-flight [`Order`] reported by the engine thread: presents finished frames, flushes deferred
    /// surface events, and records whether lookahead or another settle pass is needed.
    fn on_done(&mut self, done: Done) {
        self.flight = Flight::Idle;
        if done.resumed() {
            self.wake_drawing();
        }
        match done {
            Done::Frame { acquired, snapshot, .. } => self.on_frame_done(acquired, snapshot),
            Done::Held { drawn, snapshot, .. } => {
                self.snapshot = snapshot;
                if drawn {
                    let _ = self.drawing.serve(self.clock.nanos());
                    self.drawing.finish();
                }
                let _ = self.flush_deferred();
                self.settle_need = SettleNeed::Due;
                self.woken_while_busy = false;
            }
            Done::UndrawnCycle { snapshot, .. } => {
                self.snapshot = snapshot;
                if self.drawing.map() {
                    self.drawing.finish();
                }
                let _ = self.flush_deferred();
                let wake_for_dirty =
                    self.drawing.is_dirty() && (self.idle_pacing.is_some() || self.drawing.has_due_redraw());
                if wake_for_dirty {
                    self.wake_drawing();
                }
                self.settle_need = SettleNeed::Due;
                self.woken_while_busy = false;
            }
            Done::Settle { settled, snapshot, .. } => {
                self.snapshot = snapshot;
                if self.snapshot.clock_runs && self.drawing.map() {
                    self.drawing.finish();
                }
                let _ = self.flush_deferred();
                let wake_for_dirty =
                    self.drawing.is_dirty() && (self.idle_pacing.is_some() || self.drawing.has_due_redraw());
                if wake_for_dirty {
                    self.wake_drawing();
                }
                self.last_settled = settled;
                let woke = mem::take(&mut self.woken_while_busy);
                self.settle_need = if !settled || woke {
                    SettleNeed::Due
                } else {
                    SettleNeed::Clean
                };
            }
        }
    }

    /// Runs on `about_to_wait` without ever blocking on actor turns: polls GPU callbacks, enforces stop deadlines,
    /// dispatches at most one [`Order`] when idle, and chooses the next `ControlFlow`.
    fn tick(&mut self, now: u64, stop_within: Duration) -> Next {
        self.drawing.poll();
        let within = u64::try_from(stop_within.as_nanos()).unwrap_or(u64::MAX);

        if !self.flight.is_idle() {
            return match (&self.snapshot.lifecycle, self.stopping) {
                (Lifecycle::Stopping(halted), Stopping::By(by)) if now >= by => {
                    Next::End(Ok(Exit::OutOfTime(halted.clone())))
                }
                (_, Stopping::By(by)) => Next::LookAt(by),
                _ => Next::Wait,
            };
        }

        // Terminal states or expired stop budgets end the loop immediately.
        match (&self.snapshot.lifecycle, self.stopping) {
            (Lifecycle::Stopped(halted), _) => return Next::End(Ok(Exit::Stopped(halted.clone()))),
            (Lifecycle::Unbooted(why), _) => {
                return Next::End(Err(Failed::Unstarted(ProgramError::Unbooted(why.clone()))));
            }
            (Lifecycle::Stopping(_), Stopping::Not) => {
                let by = now.saturating_add(within);
                self.stopping = Stopping::By(by);
            }
            (Lifecycle::Stopping(halted), Stopping::By(by)) if now >= by => {
                return Next::End(Ok(Exit::OutOfTime(halted.clone())));
            }
            _ => {}
        }

        // Prioritize lookahead or incoming compositor redraws when the real clock is running.
        if self.lookahead_due || self.redraws == Redraws::Come {
            let is_lookahead = mem::take(&mut self.lookahead_due);
            if !is_lookahead {
                self.redraws = Redraws::Unheard;
            }
            let skip_idle_redraw =
                should_skip_idle_redraw(is_lookahead, self.idle_pacing.is_some(), self.drawing.is_dirty());
            if !skip_idle_redraw {
                if self.drawing.is_dirty() {
                    self.idle_pacing = None;
                }
                if self.try_start_frame(now) {
                    return Next::Wait;
                }
            }
        }

        // Dispatch a budgeted settle pass when input, wakes, or prior work are pending.
        if self.settle_need == SettleNeed::Due {
            self.settle_need = SettleNeed::Clean;
            let budget_nanos = self.drawing.budget.nanos();
            if self.engine.send(Order::Settle { start_nanos: now, budget_nanos }) {
                self.flight = Flight::Settling { started_nanos: now };
                return match self.stopping {
                    Stopping::By(by) => Next::LookAt(by),
                    Stopping::Not => Next::Wait,
                };
            }
            return Next::End(Err(Failed::Unended));
        }

        // Idle and settled: follow lifecycle, held-clock advances, or real-clock pacing.
        match (&self.snapshot.lifecycle, self.stopping) {
            (Lifecycle::Stopping(_), Stopping::By(by)) => yielding(self.last_settled, Next::LookAt(by)),
            (Lifecycle::Running | Lifecycle::Waiting | Lifecycle::Booting, _) if !self.last_settled => {
                self.settle_need = SettleNeed::Due;
                Next::Continue
            }
            (Lifecycle::Running, _) if !self.snapshot.clock_runs => self.owed(now),
            (Lifecycle::Running, _) => self.paced(now),
            (
                Lifecycle::Waiting
                | Lifecycle::Booting
                | Lifecycle::Stopped(_)
                | Lifecycle::Unbooted(_)
                | Lifecycle::Stopping(_),
                _,
            ) => Next::Wait,
        }
    }

    /// Acquires surfaces and dispatches [`Order::Frame`] when the program is running on its real clock and a frame is
    /// due. Returns `true` if a frame order was dispatched to the engine thread.
    fn try_start_frame(&mut self, now: u64) -> bool {
        match &self.snapshot.lifecycle {
            Lifecycle::Running => {}
            Lifecycle::Booting => {
                self.drawing.ask_next();
                return false;
            }
            Lifecycle::Waiting | Lifecycle::Stopping(_) | Lifecycle::Stopped(_) | Lifecycle::Unbooted(_) => {
                return false;
            }
        }
        if !self.snapshot.clock_runs {
            return false;
        }
        if !self.pacing.draws(now) {
            return false;
        }
        let needs_surface = needs_surface_acquire(self.drawing.is_dirty(), self.drawing.any_resized());
        if !needs_surface {
            let budget_nanos = self.drawing.budget.nanos();
            self.idle_pacing = Some(Timer::new(now.saturating_add(budget_nanos), budget_nanos));
            if self.engine.send(Order::UndrawnCycle { now }) {
                self.flight = Flight::Settling { started_nanos: now };
                return true;
            }
            return false;
        }
        let acquired = self.drawing.acquire();
        if acquired == Acquired::None {
            self.acquire_retry = retry_after_acquire_miss(now, self.drawing.budget.nanos(), self.drawing.any_draws());
            return false;
        }
        self.acquire_retry = AcquireRetry::Ready;
        if self.engine.send(Order::Frame { now, acquired }) {
            self.flight = Flight::Frame { started_nanos: now };
            true
        } else {
            false
        }
    }

    /// What the loop does next at `now` while the pacer holds the clock.
    fn owed(&mut self, now: u64) -> Next {
        let owed = self.snapshot.clock_owed;
        if owed {
            match self.drawing.hold(now) {
                Hold::WaitUntil { nanos } => return Next::LookAt(nanos),
                Hold::RunNow => {
                    let drawn = self.drawing.acquire() != Acquired::None;
                    if self.engine.send(Order::Held { drawn }) {
                        self.flight = if drawn {
                            Flight::Frame { started_nanos: now }
                        } else {
                            Flight::Settling { started_nanos: now }
                        };
                        return Next::Wait;
                    }
                    return Next::End(Err(Failed::Unended));
                }
            }
        }
        if self.drawing.map() {
            self.drawing.finish();
        }
        Next::Wait
    }

    /// Leaves idle pacing and resumes frame scheduling. When a showing window already holds `Redraw::Due`
    /// (e.g. after an idle compositor redraw was skipped on Wayland without committing a buffer), promotes
    /// `self.redraws` directly to `Redraws::Come` so the next tick draws immediately instead of blocking on a
    /// duplicate compositor frame callback, and requests a redraw for any remaining undue windows.
    fn wake_drawing(&mut self) -> bool {
        self.idle_pacing = None;
        let has_due = wake_redraws(&mut self.redraws, self.drawing.has_due_redraw());
        if self.pacing.follows() {
            self.drawing.ask_next_undue();
        }
        has_due
    }

    /// What the loop does next while the program runs on its real clock.
    fn paced(&mut self, now: u64) -> Next {
        if let AcquireRetry::WaitUntil { nanos } = self.acquire_retry {
            if now < nanos {
                return Next::LookAt(nanos);
            }
            self.acquire_retry = AcquireRetry::Ready;
            if self.drawing.is_dirty() {
                if self.wake_drawing() {
                    return Next::Continue;
                }
                if self.pacing.follows() {
                    return Next::Wait;
                }
            }
        }
        if self.idle_pacing.is_some() {
            if self.drawing.is_dirty() {
                if self.wake_drawing() {
                    return Next::Continue;
                }
                if self.pacing.follows() {
                    return Next::Wait;
                }
            } else if let Some(timer) = &mut self.idle_pacing {
                if timer.fires(now) {
                    if self.engine.send(Order::UndrawnCycle { now }) {
                        self.flight = Flight::Settling { started_nanos: now };
                        return Next::Wait;
                    }
                    return Next::End(Err(Failed::Unended));
                }
                return Next::LookAt(timer.due());
            }
        } else if self.drawing.is_dirty() && self.drawing.has_due_redraw() {
            self.wake_drawing();
            return Next::Continue;
        }
        match self.pacing.due(now) {
            Due::Asked => self.unasked(now),
            Due::Now => {
                self.drawing.ask_next();
                Next::Wait
            }
            Due::At(at) => Next::LookAt(at),
        }
    }

    /// Runs undrawn cycles on the budget grid when every showing window has gone silent on the compositor.
    fn unasked(&mut self, now: u64) -> Next {
        let silence = self.drawing.silence();
        match self.undrawn.at(silence, self.drawing.budget.nanos(), now) {
            Undrawing::Heard => Next::Wait,
            Undrawing::WaitUntil { nanos } => Next::LookAt(nanos),
            Undrawing::CycleNow { .. } => {
                if self.engine.send(Order::UndrawnCycle { now }) {
                    self.flight = Flight::Settling { started_nanos: now };
                    Next::Wait
                } else {
                    Next::End(Err(Failed::Unended))
                }
            }
        }
    }
}

/// Whether an incoming compositor redraw should be skipped while idle pacing is active and the renderer is clean.
const fn should_skip_idle_redraw(is_lookahead: bool, idle_pacing_active: bool, is_dirty: bool) -> bool {
    !is_lookahead && idle_pacing_active && !is_dirty
}

/// Promotes `redraws` to [`Redraws::Come`] when waking with a showing window that already holds `Redraw::Due`.
const fn wake_redraws(redraws: &mut Redraws, has_due_redraw: bool) -> bool {
    if has_due_redraw {
        *redraws = Redraws::Come;
    }
    has_due_redraw
}

/// Scheduling decision after `Done::Frame` finishes presenting (or skipping) a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameDoneOutcome {
    /// Clean frame with nothing presented and no resize: enter idle pacing.
    EnterIdle,
    /// Active frame finished normally; request next frame and optionally arm lookahead when still dirty.
    Continue { arm_lookahead: bool },
    /// Frame was not presented while still dirty (for example after a stale-surface drop): wake immediately once.
    WakeDirtyNow,
    /// Repeated unpresented dirty frame: back off for one frame budget instead of busy-spinning.
    RetryDirtyAfterBudget,
}

/// Whether `Drawing::serve` presented or held a drawn frame at the end of a cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameDisplay {
    Presented,
    Unpresented,
}

/// Whether the renderer still has dirty visual state after a cycle completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SceneDirty {
    Clean,
    Dirty,
}

/// Inputs to [`frame_done_outcome`] describing a completed `Done::Frame` cycle.
#[derive(Debug, Clone, Copy)]
struct FrameDoneContext {
    display: FrameDisplay,
    acquired: Acquired,
    scene: SceneDirty,
    had_resize: bool,
    can_lookahead: bool,
    unpresented_dirty_streak: u8,
}

/// Computes the post-frame scheduling decision from presentation, resize, dirty, and pacing state.
const fn frame_done_outcome(context: FrameDoneContext) -> FrameDoneOutcome {
    let presented = matches!(context.display, FrameDisplay::Presented);
    let dirty = matches!(context.scene, SceneDirty::Dirty);
    if !presented && !context.had_resize && !dirty {
        return FrameDoneOutcome::EnterIdle;
    }
    if !presented && !context.had_resize && dirty {
        if context.unpresented_dirty_streak == 0 {
            return FrameDoneOutcome::WakeDirtyNow;
        }
        return FrameDoneOutcome::RetryDirtyAfterBudget;
    }
    let steady = presented && matches!(context.acquired, Acquired::Steady) && !context.had_resize;
    let arm_lookahead = steady && dirty && context.can_lookahead;
    FrameDoneOutcome::Continue { arm_lookahead }
}

/// Whether `try_start_frame` should acquire a swapchain texture before cycling the engine, or instead advance via
/// `Order::UndrawnCycle` and enter idle pacing without burning an unpresented Vulkan swapchain image.
const fn needs_surface_acquire(is_dirty: bool, any_resized: bool) -> bool {
    is_dirty || any_resized
}

/// Chooses the retry backoff when `Drawing::acquire` returns `Acquired::None`.
const fn retry_after_acquire_miss(now_nanos: u64, budget_nanos: u64, any_draws: bool) -> AcquireRetry {
    if any_draws {
        AcquireRetry::WaitUntil { nanos: now_nanos.saturating_add(budget_nanos) }
    } else {
        AcquireRetry::Ready
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AcquireRetry, Acquired, DeferredEvents, Flight, FrameDisplay, FrameDoneContext, FrameDoneOutcome, Next,
        Redraws, SceneDirty, budget_spent, frame_done_outcome, needs_surface_acquire, retry_after_acquire_miss,
        should_skip_idle_redraw, wake_redraws, yielding,
    };

    #[test]
    fn a_settle_that_ran_out_of_budget_takes_the_windows_events_at_once() {
        // Catches the flag read the wrong way round: a busy engine left to wait on events nothing will send, or an
        // idle one spinning the loop.
        let idle = yielding(true, Next::LookAt(5));
        let busy = yielding(false, Next::LookAt(5));

        assert!(matches!((idle, busy), (Next::LookAt(5), Next::Continue)));
    }

    #[test]
    fn a_budget_is_spent_once_its_time_has_passed_and_not_before() {
        // Catches a budget counted from zero rather than its start, or one that wraps when the clock reads before it.
        let spent: Vec<bool> =
            [(10, 25), (10, 26), (10, 5)].into_iter().map(|(start, now)| budget_spent(start, now, 16)).collect();

        assert_eq!(spent, [false, true, false]);
        assert!(!budget_spent(0, u64::MAX - 1, u64::MAX));
    }

    #[test]
    fn deferred_events_coalesce_resizes_and_redraws_per_window_while_frame_holds_surface() {
        // Catches duplicate surface reconfigures or lost latest sizes when multiple WindowEvent::Resized events arrive
        // during a slow in-flight frame.
        assert!(!Flight::Idle.holds_surface());
        assert!(!Flight::Settling { started_nanos: 1 }.holds_surface());
        assert!(Flight::Frame { started_nanos: 1 }.holds_surface());

        let (w0, w1) = (0_u32, 1_u32);
        let mut deferred = DeferredEvents::<u32>::default();
        deferred.resize(w0, 800, 600);
        deferred.resize(w1, 400, 300);
        deferred.resize(w0, 1440, 860);
        deferred.redraw(w0, 10);
        deferred.redraw(w0, 25);
        deferred.destroy(w1);
        deferred.destroy(w1);

        assert_eq!(deferred.resizes, vec![(w0, 1440, 860), (w1, 400, 300)]);
        assert_eq!(deferred.redraws, vec![(w0, 25)]);
        assert_eq!(deferred.destroyed, vec![w1]);
    }

    #[test]
    fn waking_after_skipped_idle_redraw_promotes_due_window_immediately() {
        // Catches Wayland idle-pacing redraw deadlocks where a skipped RedrawRequested leaves a window holding
        // Redraw::Due without committing a buffer, and waking on dirty fails to promote Redraws::Come immediately.
        let mut redraws = Redraws::Come;
        let window_holds_due = true;

        // Clean idle tick consumes Redraws::Come and skips drawing, leaving the window holding Redraw::Due.
        assert_eq!(redraws, Redraws::Come);
        assert!(should_skip_idle_redraw(false, true, false));
        redraws = Redraws::Unheard;

        // Once the renderer becomes dirty, waking with a due window immediately sets Redraws::Come.
        assert!(!should_skip_idle_redraw(false, true, true));
        assert!(wake_redraws(&mut redraws, window_holds_due));
        assert_eq!(redraws, Redraws::Come);

        // Waking when no window holds Redraw::Due leaves Redraws::Unheard so ask_next waits for the compositor.
        let mut no_due_redraws = Redraws::Unheard;
        assert!(!wake_redraws(&mut no_due_redraws, false));
        assert_eq!(no_due_redraws, Redraws::Unheard);
    }

    #[test]
    fn clean_presented_frame_never_arms_lookahead_and_dirty_presented_frame_does() {
        // Catches speculative lookahead acquiring and discarding clean Wayland Vulkan swapchain images until the
        // swapchain exhausts and every subsequent acquire returns Timeout.
        let base = FrameDoneContext {
            display: FrameDisplay::Presented,
            acquired: Acquired::Steady,
            scene: SceneDirty::Clean,
            had_resize: false,
            can_lookahead: true,
            unpresented_dirty_streak: 0,
        };
        assert_eq!(frame_done_outcome(base), FrameDoneOutcome::Continue { arm_lookahead: false });

        let dirty = FrameDoneContext { scene: SceneDirty::Dirty, ..base };
        assert_eq!(frame_done_outcome(dirty), FrameDoneOutcome::Continue { arm_lookahead: true });

        let resized = FrameDoneContext { acquired: Acquired::Resized, ..dirty };
        assert_eq!(frame_done_outcome(resized), FrameDoneOutcome::Continue { arm_lookahead: false });
    }

    #[test]
    fn unpresented_dirty_frame_does_not_enter_idle_and_backs_off_without_spinning() {
        // Catches an unpresented dirty frame falling into idle_pacing forever, or spinning at 100% CPU when a
        // drawable surface repeatedly fails acquire (for example Occluded or Timeout).
        let clean_unpresented = FrameDoneContext {
            display: FrameDisplay::Unpresented,
            acquired: Acquired::Steady,
            scene: SceneDirty::Clean,
            had_resize: false,
            can_lookahead: false,
            unpresented_dirty_streak: 0,
        };
        assert_eq!(frame_done_outcome(clean_unpresented), FrameDoneOutcome::EnterIdle);

        let first_dirty_miss = FrameDoneContext { scene: SceneDirty::Dirty, ..clean_unpresented };
        assert_eq!(frame_done_outcome(first_dirty_miss), FrameDoneOutcome::WakeDirtyNow);

        let repeated_dirty_miss = FrameDoneContext { unpresented_dirty_streak: 1, ..first_dirty_miss };
        assert_eq!(frame_done_outcome(repeated_dirty_miss), FrameDoneOutcome::RetryDirtyAfterBudget);

        assert_eq!(retry_after_acquire_miss(1_000, 16_666_666, true), AcquireRetry::WaitUntil { nanos: 16_667_666 });
        assert_eq!(retry_after_acquire_miss(1_000, 16_666_666, false), AcquireRetry::Ready);

        assert!(!needs_surface_acquire(false, false));
        assert!(needs_surface_acquire(true, false));
        assert!(needs_surface_acquire(false, true));
    }
}

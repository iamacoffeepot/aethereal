//! The desktop chassis's dedicated engine thread: owns [`Headless`] and [`Clockwork`] so `winit`'s OS event loop
//! never blocks inside actor turns or WASM execution (preventing Wayland socket disconnects and OS "Not Responding"
//! stalls), while preserving exact lockstep frame ordering (ADR-0020, ADR-0021, ADR-0045).

use super::{Woken, budget_spent};
use crate::serving::Acquired;
use aethereal_actor::Time;
use aethereal_chassis_headless::{Headless, Monotonic, WorkerStack};
use aethereal_data::{Digest, Str};
use aethereal_pace::Clockwork;
use aethereal_substrate::{Clock, Engine, Lifecycle};
use aethereal_window::{Cursor, CursorImage, Hosting, Logical, Mode, Place, ResizeDirection, WindowId, Windowing};
use core::sync::atomic::{AtomicBool, Ordering};
use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use winit::event_loop::EventLoopProxy;

/// Engine lifecycle and clock state reported back to `winit` after every completed [`Order`].
#[derive(Debug, Clone)]
pub(super) struct EngineSnapshot {
    pub lifecycle: Lifecycle,
    pub clock_runs: bool,
    pub clock_owed: bool,
}

/// One work order sent from `winit`'s event-loop thread to the dedicated engine thread.
pub(super) enum Order {
    /// Runs one real-clock frame cycle (`engine.cycle(now)` + `step_until_idle`).
    Frame { now: u64, acquired: Acquired },
    /// Runs one undrawn cycle while every window is occluded or covered (`engine.cycle(now)` + `step_until_idle`).
    UndrawnCycle { now: u64 },
    /// Runs one held cycle owed to the pacer (`clockwork.begin` + `step_until_idle`).
    Held { drawn: bool },
    /// Steps pending input, sources, and jobs for up to `budget_nanos` from `start_nanos`.
    Settle { start_nanos: u64, budget_nanos: u64 },
    /// Tells the engine to quit (`engine.quit()`), e.g. when the OS destroys the last window.
    Quit,
    /// Exits the engine thread loop cleanly as the desktop host shuts down.
    Shutdown,
}

/// Completion notice returned from the engine thread to `winit` via [`Woken::Done`].
#[derive(Debug)]
pub(super) enum Done {
    Frame { acquired: Acquired, resumed: bool, snapshot: EngineSnapshot },
    UndrawnCycle { resumed: bool, snapshot: EngineSnapshot },
    Held { drawn: bool, resumed: bool, snapshot: EngineSnapshot },
    Settle { settled: bool, resumed: bool, snapshot: EngineSnapshot },
}

impl Done {
    pub(super) const fn resumed(&self) -> bool {
        match self {
            Self::Frame { resumed, .. }
            | Self::UndrawnCycle { resumed, .. }
            | Self::Held { resumed, .. }
            | Self::Settle { resumed, .. } => *resumed,
        }
    }
}

/// A cursor request whose blob bytes (if any) were already resolved on the engine thread so `winit` never touches
/// [`Engine`].
#[derive(Debug)]
pub(super) enum ResolvedCursor {
    Standard(Cursor),
    /// Image already sent once to `winit` and cached in [`MadeCursors`](aethereal_window::MadeCursors).
    Cached {
        pixels: Digest,
        image: CursorImage,
    },
    /// First appearance of this `(pixels, size, hotspot)` cursor image, carrying its RGBA bytes.
    Image {
        pixels: Digest,
        image: CursorImage,
        bytes: Vec<u8>,
    },
    /// The engine did not hold the referenced blob; `winit` falls back to the default cursor.
    Unheld,
}

/// One [`Windowing`] request forwarded from the engine thread to `winit`, with any custom cursor image already
/// resolved from [`Engine`].
#[derive(Debug)]
pub(super) enum ResolvedWindowing {
    Open { window: WindowId, title: Str, size: Logical },
    Close { window: WindowId },
    SetMode { window: WindowId, mode: Mode },
    Resize { window: WindowId, size: Logical },
    Move { window: WindowId, at: Place },
    AllowIme { window: WindowId, allowed: bool },
    SetCursor { window: WindowId, cursor: ResolvedCursor },
    DragWindow { window: WindowId },
    DragResize { window: WindowId, direction: ResizeDirection },
    Minimize { window: WindowId },
}

/// Acknowledgement returned from `winit` after applying a [`Woken::Windowing`] batch between steps.
#[derive(Debug, Clone, Copy)]
pub(super) struct WindowingAck {
    /// Whether closing a window in this batch left zero open windows, requesting `engine.quit()`.
    pub quit: bool,
}

/// Handle kept by `winit` to dispatch [`Order`]s to the dedicated engine thread and join it cleanly after the event
/// loop exits.
pub(super) struct EngineRunner {
    orders: Option<mpsc::Sender<Order>>,
    /// Cross-thread quit flag set when the OS destroys the last window while the engine thread is mid-step, where
    /// normal actor mail cannot preempt an active `step_until_idle` loop.
    quit: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl EngineRunner {
    /// Spawns the dedicated engine thread owning `engine` (wrapped in [`Headless`] on that thread as Worker 0) and
    /// `clockwork`.
    pub(super) fn spawn(
        engine: Engine,
        workers: NonZeroUsize,
        worker_stack: WorkerStack,
        clockwork: Clockwork,
        windowing: Arc<Hosting>,
        clock: Monotonic,
        proxy: Arc<Mutex<EventLoopProxy<Woken>>>,
    ) -> Self {
        let (orders_tx, orders_rx) = mpsc::channel();
        let quit = Arc::new(AtomicBool::new(false));
        let thread_quit = Arc::clone(&quit);
        let mut builder = thread::Builder::new().name(String::from("aethereal-engine"));
        if let WorkerStack::Sized(bytes) = worker_stack {
            builder = builder.stack_size(bytes);
        }
        #[allow(clippy::disallowed_methods)] // The native desktop host owns the dedicated engine thread (ADR-0001).
        let handle = builder
            .spawn(move || {
                let mut headless = Headless::with_worker_stack(engine, workers, worker_stack);
                headless.engine_mut().start();
                let mut runner = EngineThread {
                    headless,
                    clockwork,
                    windowing,
                    clock,
                    quit: thread_quit,
                    proxy,
                    sent_cursors: HashSet::new(),
                };
                runner.run(&orders_rx);
            })
            .expect("desktop chassis spawns dedicated engine thread");

        Self { orders: Some(orders_tx), quit, thread: Some(handle) }
    }

    /// Sends `order` to the engine thread without blocking. Returns `false` if the engine thread has already exited.
    pub(super) fn send(&self, order: Order) -> bool {
        self.orders.as_ref().is_some_and(|tx| tx.send(order).is_ok())
    }

    /// Requests `engine.quit()` immediately (observed between steps even if an order is in flight) and wakes the
    /// engine thread if idle.
    pub(super) fn request_quit(&self) {
        self.quit.store(true, Ordering::Release);
        let _ = self.send(Order::Quit);
    }

    /// Tells the engine thread to exit its loop cleanly and drops the order channel. Does not join yet so `winit` can
    /// finish exiting and drop any queued [`Woken::Windowing`] acks first.
    pub(super) fn shutdown(&mut self) {
        if let Some(tx) = self.orders.take() {
            let _ = tx.send(Order::Shutdown);
        }
    }

    /// Joins the engine thread after `winit`'s event loop has been dropped (preventing any shutdown deadlock on
    /// unconsumed [`Woken::Windowing`] acks).
    pub(super) fn join(mut self) {
        self.shutdown();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Cursor cache key mirrored from [`MadeCursors`](aethereal_window::MadeCursors) so the engine thread only clones
/// custom cursor RGBA bytes once per distinct cursor image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct SentCursor {
    pixels: Digest,
    size: [u16; 2],
    hotspot: [u16; 2],
}

/// State owned exclusively by the dedicated `"aethereal-engine"` thread.
struct EngineThread {
    headless: Headless,
    clockwork: Clockwork,
    windowing: Arc<Hosting>,
    clock: Monotonic,
    /// Cross-thread quit flag set by `winit` when the last window is destroyed mid-step.
    quit: Arc<AtomicBool>,
    /// Shared winit event-loop proxy (`EventLoopProxy` is `Send` but not `Sync`, so the mutex guards cross-thread
    /// `send_event` calls from both the engine waker and this thread).
    proxy: Arc<Mutex<EventLoopProxy<Woken>>>,
    sent_cursors: HashSet<SentCursor>,
}

impl EngineThread {
    fn run(&mut self, orders: &mpsc::Receiver<Order>) {
        while let Ok(order) = orders.recv() {
            match order {
                Order::Frame { now, acquired } => {
                    let mut resumed = false;
                    if !self.between(&mut resumed) {
                        break;
                    }
                    self.headless.engine_mut().cycle(Time::from_nanos(now));
                    if !self.step_within(0, u64::MAX, &mut resumed).alive {
                        break;
                    }
                    let done = Done::Frame { acquired, resumed, snapshot: self.snapshot() };
                    if !self.notify(Woken::Done(done)) {
                        break;
                    }
                }
                Order::UndrawnCycle { now } => {
                    let mut resumed = false;
                    if !self.between(&mut resumed) {
                        break;
                    }
                    self.headless.engine_mut().cycle(Time::from_nanos(now));
                    if !self.step_within(0, u64::MAX, &mut resumed).alive {
                        break;
                    }
                    let done = Done::UndrawnCycle { resumed, snapshot: self.snapshot() };
                    if !self.notify(Woken::Done(done)) {
                        break;
                    }
                }
                Order::Held { drawn } => {
                    let mut resumed = false;
                    if !self.between(&mut resumed) {
                        break;
                    }
                    self.clockwork.begin(self.headless.engine_mut());
                    if !self.step_within(0, u64::MAX, &mut resumed).alive {
                        break;
                    }
                    let done = Done::Held { drawn, resumed, snapshot: self.snapshot() };
                    if !self.notify(Woken::Done(done)) {
                        break;
                    }
                }
                Order::Settle { start_nanos, budget_nanos } => {
                    let mut resumed = false;
                    let outcome = self.step_within(start_nanos, budget_nanos, &mut resumed);
                    if !outcome.alive {
                        break;
                    }
                    let done = Done::Settle { settled: outcome.settled, resumed, snapshot: self.snapshot() };
                    if !self.notify(Woken::Done(done)) {
                        break;
                    }
                }
                Order::Quit => {
                    self.headless.engine_mut().quit();
                }
                Order::Shutdown => break,
            }
        }
        self.headless.park();
    }

    fn snapshot(&self) -> EngineSnapshot {
        EngineSnapshot {
            lifecycle: self.headless.engine().lifecycle(),
            clock_runs: self.clockwork.runs(),
            clock_owed: self.clockwork.is_owed(),
        }
    }

    fn notify(&self, event: Woken) -> bool {
        self.proxy.lock().unwrap_or_else(PoisonError::into_inner).send_event(event).is_ok()
    }

    fn step_within(&mut self, start_nanos: u64, budget_nanos: u64, resumed: &mut bool) -> StepOutcome {
        if !self.between(resumed) {
            return StepOutcome { alive: false, settled: false };
        }
        while !self.headless.engine().is_idle() {
            self.headless.step();
            if !self.between(resumed) {
                return StepOutcome { alive: false, settled: false };
            }

            let spent = budget_spent(start_nanos, self.clock.nanos(), budget_nanos);
            let busy = !self.headless.engine().is_idle();
            if spent && busy {
                return StepOutcome { alive: true, settled: false };
            }
        }
        self.headless.park();
        // A held cycle that has finished is said to the pacer, whose push wakes the loop to step its turn.
        let _ = self.clockwork.settle(self.headless.engine());

        StepOutcome { alive: true, settled: true }
    }

    fn between(&mut self, resumed: &mut bool) -> bool {
        if self.quit.swap(false, Ordering::AcqRel) {
            self.headless.engine_mut().quit();
        }
        let raw = self.windowing.take();
        if !raw.is_empty() {
            let requests = self.resolve_windowing(raw);
            let (ack_tx, ack_rx) = mpsc::sync_channel(0);
            if !self.notify(Woken::Windowing { requests, ack: ack_tx }) {
                return false;
            }
            let Ok(ack) = ack_rx.recv() else {
                return false;
            };
            if ack.quit {
                self.headless.engine_mut().quit();
            }
        }
        let now = Time::from_nanos(self.clock.nanos());
        if self.clockwork.take(self.headless.engine_mut(), now) {
            *resumed = true;
        }
        self.headless.engine_mut().bring();

        true
    }

    fn resolve_windowing(&mut self, requests: Vec<Windowing>) -> Vec<ResolvedWindowing> {
        let mut resolved = Vec::with_capacity(requests.len());
        for request in requests {
            let mapped = match request {
                Windowing::Open { window, title, size } => ResolvedWindowing::Open { window, title, size },
                Windowing::Close { window } => ResolvedWindowing::Close { window },
                Windowing::SetMode { window, mode } => ResolvedWindowing::SetMode { window, mode },
                Windowing::Resize { window, size } => ResolvedWindowing::Resize { window, size },
                Windowing::Move { window, at } => ResolvedWindowing::Move { window, at },
                Windowing::AllowIme { window, allowed } => ResolvedWindowing::AllowIme { window, allowed },
                Windowing::SetCursor { window, cursor } => {
                    let resolved_cursor = self.resolve_cursor(cursor);
                    ResolvedWindowing::SetCursor { window, cursor: resolved_cursor }
                }
                Windowing::DragWindow { window } => ResolvedWindowing::DragWindow { window },
                Windowing::DragResize { window, direction } => ResolvedWindowing::DragResize { window, direction },
                Windowing::Minimize { window } => ResolvedWindowing::Minimize { window },
            };
            resolved.push(mapped);
        }
        resolved
    }

    fn resolve_cursor(&mut self, cursor: Cursor) -> ResolvedCursor {
        let Cursor::Image(image) = cursor else {
            return ResolvedCursor::Standard(cursor);
        };
        let Some(pixels) = self.headless.engine_mut().hash(&image.pixels) else {
            return ResolvedCursor::Unheld;
        };
        let key = SentCursor { pixels, size: [image.width, image.height], hotspot: [image.hotspot_x, image.hotspot_y] };
        if self.sent_cursors.contains(&key) {
            return ResolvedCursor::Cached { pixels, image };
        }
        let Some(bytes) = self.headless.engine_mut().blob(&image.pixels) else {
            return ResolvedCursor::Unheld;
        };
        let copied = bytes.to_vec();
        self.sent_cursors.insert(key);
        ResolvedCursor::Image { pixels, image, bytes: copied }
    }
}

struct StepOutcome {
    alive: bool,
    settled: bool,
}

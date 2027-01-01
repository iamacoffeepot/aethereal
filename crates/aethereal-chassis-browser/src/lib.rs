//! The browser chassis: the engine on a page's one thread, cycled by its animation frames (ADR-0001, ADR-0020).
//!
//! The page owns the thread, its canvases, and when a frame is drawn.
//! [`Browser`] is a program's host (ADR-0029), and its bootstrapping
//! awaits: the window root's opens each canvas its settings name as a
//! window, the renderer's opens WebGPU on them and hands it to the renderer
//! (ADR-0010, ADR-0021), and the controls root's listens to the controls the
//! page marks. The page awaits the program, `Starting`, and from each
//! `requestAnimationFrame` calls `Started::frame`, which runs one cycle
//! through to its end before the page gets its thread back, handing the
//! renderer each canvas's frame ahead of `Render` when it has something to
//! draw, presents what the renderer drew on each, then starts mapping what it
//! asked to read back, which the page's promises bring in later frames. A
//! page whose scene is idle takes no canvas's frame, and each goes on showing
//! what was last drawn on it.
//!
//! What the page hears, the listeners the browser keeps push onto a source as
//! they run, and the next frame brings in (ADR-0010): the pointer over a
//! canvas, the keys, the focus, and resizes onto the window capability's, each
//! canvas a window (ADR-0024), and the controls the page marks onto the
//! [`controls`] root's.
//!
//! A page owns its canvases, and the engine in it cannot make one: each window
//! an actor asks for while the program runs, each it asks to close, and each
//! it asks to show in another mode, is answered `NoHost`, between steps
//! ([`Hosted`], ADR-0027): a page enters fullscreen only while it handles a
//! person's click or key. A page that wants another window names another
//! canvas in the window root's settings. The cursor the window root asks a
//! canvas to show is set as the canvas's CSS `cursor` (ADR-0055).
//!
//! The jobs its turns run, it runs on the page's own event loop, each a task of
//! its own, with `EventLoop` handed to the program (ADR-0018): their answers are
//! brought in a later frame.
//!
//! A page exports an async `start` that awaits its program, and `#[wasm_bindgen]`
//! on an async function writes code that names `wasm_bindgen_futures`. The
//! chassis re-exports that crate, so a page points the macro at it through
//! the chassis rather than depending on it, as the `draw` example does:
//!
//! ```ignore
//! #[wasm_bindgen(wasm_bindgen_futures = aethereal_chassis_browser::wasm_bindgen_futures)]
//! pub async fn start() -> Result<Program, JsError> { /* ... */ }
//! ```
//!
//! The page still depends on `wasm-bindgen` itself, for the macro, at the
//! version the chassis pins: the `wasm-bindgen` tool's that writes its glue.

mod audio;
mod canvas;
pub mod controls;
mod hosted;
#[cfg(any(target_arch = "wasm32", test))]
mod jobs;
// A native build compiles the frame loop alone, whose renderer's end holds what measures the refresh; only the
// page's renderer bootstrap makes one.
#[cfg_attr(
    not(any(target_arch = "wasm32", test)),
    expect(dead_code, reason = "made only by the page's renderer bootstrap")
)]
mod refresh;
mod serving;
#[cfg(test)]
mod tests;
#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(target_arch = "wasm32")]
pub use audio::BrowserAudio;
pub use audio::{
    AUDIO_WORKLET_PROCESSOR_JS, AUDIO_WORKLET_PROCESSOR_NAME, DEFAULT_CHUNK_FRAMES, DEFAULT_TARGET_BUFFER_FRAMES,
    WORKLET_QUANTUM_FRAMES, WORKLET_RING_CAPACITY_FRAMES, WorkletFeeder,
};
pub use canvas::Cursors;
pub use hosted::Hosted;
pub use serving::{Drawing, Serving};
#[cfg(target_arch = "wasm32")]
pub use web::{
    BrowserMount, BrowserMountConfig, Density, EventLoop, FileUrls, Listening, Paging, Performance, RunningSettings,
    Started, Starting, WindowsSettings, wasm_bindgen_futures,
};

use aethereal_actor::{Time, WallTime};
use aethereal_pace::Clockwork;
use aethereal_substrate::{Clock, Engine, Lifecycle, Unbooted};

/// The page's clock, which also reads the wall clock: the browser hands each step the time on the one and the wall
/// time on the other, each read once as it begins the step (ADR-0001). The page's own is `Performance`, whose wall
/// clock is `Date.now()`.
pub trait WallClock: Clock {
    /// The wall clock as it reads now.
    fn wall_time(&self) -> WallTime;
}

/// An engine run on the page's thread, timed by the clock `C`: the page's own, `Performance`, in a browser, with
/// what it serves the renderer and what it answers the window root with.
pub struct Browser<C> {
    engine: Engine,
    clock: C,
    serving: Serving,
    hosted: Hosted,
    /// The pacer's, which holds the program's clock or lets it run: one that asks nothing unless the program lists a
    /// pacer (ADR-0045).
    clockwork: Clockwork,
}

impl<C: WallClock> Browser<C> {
    /// `engine`, with its roots made, started on `clock`, serving its renderer as `serving` says, and answering its
    /// window root through `hosted`: it boots, and its `Start` runs in the frame that finishes `Boot` (ADR-0020).
    #[must_use]
    pub fn new(mut engine: Engine, clock: C, serving: Serving, hosted: Hosted) -> Self {
        engine.start();

        Self { engine, clock, serving, hosted, clockwork: Clockwork::unlisted() }
    }

    /// The browser, its clock held and advanced as the pacer that asks through `clockwork` says (ADR-0045).
    #[must_use]
    pub fn with_clockwork(mut self, clockwork: Clockwork) -> Self {
        self.clockwork = clockwork;

        self
    }

    /// The engine, as of the last frame.
    #[must_use]
    pub const fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Runs one frame, for the page's `requestAnimationFrame`, whose callback is handed the frame's timestamp,
    /// `timestamp_millis`, in milliseconds since the page opened. First it measures the display's refresh from the
    /// frames' intervals, for the renderer's frame budget (ADR-0053). Then it says a cycle is due at that time,
    /// so `Tick`'s delta is the time between the display's frames however long each frame's work took, and brings in
    /// what its sources were pushed and its jobs finished and steps, until no actor has anything to run (ADR-0010,
    /// ADR-0018), answering what the window root asked between steps, `NoHost` (ADR-0027). Between the steps ahead of
    /// `Render` it hands the renderer each canvas's frame, its surface configured to the size its window was last
    /// resized to, once the renderer has something to draw, and none in a cycle that changes nothing (ADR-0021). The
    /// cycle's stages each run through to their end within the call, so what `Render` drew is presented before the page
    /// gets its thread back and shows it. Then it starts mapping what the renderer asked to
    /// read back, its turns' copies submitted, for the page's promises to bring in once the GPU has mapped it
    /// (ADR-0019).
    ///
    /// While the program's pacer holds its clock, a frame runs the one held cycle the pacer asked for, if any, in place
    /// of a cycle at the frame's time, and no canvas's frame is handed to the renderer when none runs. A held cycle
    /// that finished is said to the pacer within the frame, so it asks for the next by the frame after (ADR-0045).
    ///
    /// # Errors
    ///
    /// [`Unbooted`] once the program's boot has failed: an actor quit, or a turn failed, before `Start` (ADR-0020). The
    /// page calls no more frames, and reports it as a program that did not start (ADR-0029).
    ///
    /// # Panics
    ///
    /// Panics with a turn's panic, and when a turn makes an actor under an id the table already holds (ADR-0008).
    pub fn frame(&mut self, timestamp_millis: f64) -> Result<(), Unbooted> {
        let at = frame_time(timestamp_millis);
        self.serving.measure(at);
        // The page draws on and on, so a clock set running needs no frame asked for.
        let _ = self.clockwork.take(&mut self.engine, at);
        let runs = self.clockwork.runs();
        let cycles = runs || self.clockwork.is_owed();
        if cycles {
            self.serving.due();
        }
        if runs {
            self.engine.cycle(at);
        } else {
            self.clockwork.begin(&mut self.engine);
        }
        self.run_until_idle();
        let _ = self.clockwork.settle(&self.engine);
        self.run_until_idle();
        self.serving.serve();

        match self.engine.lifecycle() {
            Lifecycle::Unbooted(why) => Err(why),
            Lifecycle::Waiting
            | Lifecycle::Booting
            | Lifecycle::Running
            | Lifecycle::Stopping(_)
            | Lifecycle::Stopped(_) => Ok(()),
        }
    }

    /// Brings in what was pushed and finished and steps, until no actor has anything to run, answering what the window
    /// root asked between steps, and taking what the pacer asked.
    fn run_until_idle(&mut self) {
        self.between();
        while !self.engine.is_idle() {
            let now = Time::from_nanos(self.clock.nanos());
            self.engine.step(now, self.clock.wall_time(), &self.clock);
            self.between();
        }
    }

    /// Between steps: answers what the window root asked, takes what the pacer asked, brings in what was pushed, and
    /// acquires the canvases' frames when the cycle's `Render` will draw into them.
    fn between(&mut self) {
        self.hosted.answer(&mut self.engine);
        let now = Time::from_nanos(self.clock.nanos());
        let _ = self.clockwork.take(&mut self.engine, now);
        self.engine.bring();
        self.serving.acquire();
    }
}

/// The time of an animation frame whose timestamp is `millis`, in milliseconds since the page opened, as the page's
/// clock, `performance.now()`, counts it: none before the page opened.
#[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a page is not open for 584 years")]
fn frame_time(millis: f64) -> Time {
    Time::from_nanos((millis.max(0.0) * 1_000_000.0) as u64)
}

//! The desktop as a program's host: its own section, the screen its roots bootstrap on, the ends it serves, and the
//! window root and the renderer bootstrapped on it (ADR-0029).

mod acp;
mod driver;
mod files;
mod journal;
mod link;
mod processes;
mod reactors;
mod renderer;
mod secrets;
mod store;
mod tcp;
mod tls;
mod wasi;
mod windows;

#[cfg(test)]
mod tests;

pub use renderer::RendererSettings;
pub use windows::{WindowSettings, WindowsSettings};

use crate::gpu::Screen;
use crate::running::{Desktop, Failed};
use crate::serving::Drawing;
use aethereal_actor::Service;
use aethereal_audio::AudioSink;
use aethereal_chassis_headless::{Exit, WorkerStack};
use aethereal_data::Plain;
use aethereal_pace::Clockwork;
use aethereal_substrate::{Host, Serves, Settled};
use aethereal_window::Hosting;
use core::num::{NonZeroU32, NonZeroUsize};

/// How the desktop runs a program: its section, `running` (ADR-0028).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "aether.desktop.running")]
#[settings]
pub struct RunningSettings {
    /// The milliseconds `Stop` is given to finish once the program is asked to stop.
    #[flag]
    pub stop_within_millis: u64,
    /// The compute and blocking-actor crew threads to run beside the step workers (ADR-0072). When unset, takes the
    /// physical cores the step workers leave free across spare caches, up to
    /// [`aethereal_chassis_headless::MOST_BESIDE_THREADS`].
    #[flag]
    pub blocking_workers: Option<NonZeroU32>,
}

impl Default for RunningSettings {
    fn default() -> Self {
        Self { stop_within_millis: 1000, blocking_workers: None }
    }
}

impl RunningSettings {
    /// The configured blocking-worker count, as the host counts threads.
    #[must_use]
    pub fn blocking_worker_threads(&self) -> Option<NonZeroUsize> {
        self.blocking_workers.map(|count| NonZeroUsize::try_from(count).unwrap_or(NonZeroUsize::MAX))
    }
}

impl Host for Desktop {
    type Running = RunningSettings;
    type Hosting<'host> = Screen<'host>;
    type Exit = Exit;
    type Error = Failed;

    /// Runs the program on winit's event loop, on this thread, through its lifecycle, then drops it (ADR-0020). Once
    /// the loop begins it bootstraps the program on the [`Screen`], which opens each window the window root's settings
    /// list, and on which the renderer opens the GPU; this thread is then the first of the engine's workers, and
    /// `Start` is sent. Each frame, paced as the renderer's settings present the windows, it says a cycle is due, at
    /// the time the frames were acquired, and steps until no actor has anything to run: one cycle draws every window
    /// shown. Once the program is asked to stop, by its last window closing or an actor's
    /// [`quit`](aethereal_actor::Doing::quit), it waits at most `stop_within_millis` for `Stop` to finish.
    ///
    /// [`Failed`] when the program does not bootstrap, the event loop does not run, the program serves no drawing or
    /// no window root's end, or the loop ends before the program does.
    ///
    /// # Panics
    ///
    /// Panics with a turn's panic, and when a turn makes an actor under an id the table already holds (ADR-0008).
    fn run(settled: Settled<Self>) -> Result<Exit, Failed> {
        Self::run_settled(settled)
    }
}

impl Serves<Hosting> for Desktop {
    fn serve(screen: &mut Screen<'_>, hosting: Hosting) {
        screen.serve_windowing(hosting);
    }
}

impl Serves<Clockwork> for Desktop {
    fn serve(screen: &mut Screen<'_>, clockwork: Clockwork) {
        screen.serve_clockwork(clockwork);
    }
}

impl Serves<Drawing> for Desktop {
    fn serve(screen: &mut Screen<'_>, drawing: Drawing) {
        screen.serve_drawing(drawing);
    }
}

/// The audio root's real-time consumer sink, driven by `cpal` while the desktop runs (ADR-0073 §6).
impl Serves<AudioSink> for Desktop {
    fn serve(screen: &mut Screen<'_>, sink: AudioSink) {
        screen.serve_audio(sink);
    }
}

/// The stack a root running WebAssembly asks of the workers and the runners' jobs (ADR-0064).
impl Serves<WorkerStack> for Desktop {
    fn serve(screen: &mut Screen<'_>, worker_stack: WorkerStack) {
        screen.serve_worker_stack(worker_stack);
    }
}

/// Every service of every capability is kept the same way, so the host names none (ADR-0034).
impl<S: ?Sized + Send + Sync + 'static> Serves<Service<S>> for Desktop {
    fn serve(screen: &mut Screen<'_>, service: Service<S>) {
        screen.serve_service(service);
    }
}

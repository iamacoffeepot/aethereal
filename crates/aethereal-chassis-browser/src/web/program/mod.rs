//! The browser as a program's host: its own section, the page its roots bootstrap on, the ends it keeps, and the window
//! root, the renderer, and the controls root bootstrapped on it (ADR-0029).
//!
//! Its bootstrapping awaits: the renderer's opens WebGPU on the canvases the window root opened, which the browser
//! answers with promises. So its [`run`](aethereal_substrate::Program::run) answers a future, [`Starting`], which the
//! page awaits, and which comes to the program [`Started`] on the page.

mod controls;
mod files;
mod renderer;
mod windows;

pub use windows::WindowsSettings;

use super::memory;
use crate::audio::BrowserAudio;
use crate::canvas::Shown;
use crate::serving::{Drawing, Serving};
use crate::{Browser, Cursors, EventLoop, Hosted, Listening, Performance};
use aethereal_actor::{Service, Services};
use aethereal_audio::{AudioAssetStore, AudioSink, MemoryAudioAssetStore};
use aethereal_data::Plain;
use aethereal_pace::Clockwork;
use aethereal_substrate::{Engine, Host, InlineBlocking, ProgramError, Serves, Settled, Unbuilt};
use aethereal_window::Hosting;
use core::any::TypeId;
use core::pin::Pin;
use std::sync::Arc;
use wasm_bindgen::{JsCast, JsError, JsValue};
use web_sys::HtmlCanvasElement;

/// How the browser runs a program: its section, `running`, which holds nothing yet, as the page's animation frames
/// pace it (ADR-0028).
#[derive(Plain, Debug, Clone, Default, PartialEq, Eq)]
#[kind(name = "aether.browser.running")]
#[settings]
pub struct RunningSettings {}

/// The page, as the program is bootstrapped on it: the browser's hosting (ADR-0029). It keeps each canvas the window
/// root's bootstrap opened as a window, which the renderer's reaches through the host to open WebGPU on, and the ends
/// the roots give the browser: the window root's, the renderer's, the page's listeners, and what its runner is made
/// with, the services the roots serve its jobs (ADR-0034).
/// Whether the `Audio` root actor served its real-time [`AudioSink`] during bootstrap.
enum ServedAudio {
    Unserved,
    Served(Box<AudioSink>),
}

pub struct Paging {
    canvases: Vec<ShownCanvas>,
    serving: Serving,
    hosted: Hosted,
    listening: Vec<Listening>,
    /// The services the runner's jobs reach: none until a root serves one.
    services: Services,
    /// The pacer's clockwork: one that asks nothing until a root serves the pacer's.
    clockwork: Clockwork,
    /// The audio root's real-time sink, driven by Web Audio `AudioWorklet` while the page runs (ADR-0073 §6).
    audio: ServedAudio,
    /// Whether any root explicitly served a custom `Service<dyn AudioAssetStore>`.
    audio_asset_store_served: bool,
}

/// A canvas opened as a window, as the window root's bootstrap opened it.
pub struct ShownCanvas {
    pub canvas: HtmlCanvasElement,
    pub shown: Shown,
}

impl Paging {
    /// The page with no canvas opened and no end kept.
    fn new() -> Self {
        Self {
            canvases: Vec::new(),
            serving: Serving::Nothing,
            hosted: Hosted::Nothing,
            listening: Vec::new(),
            services: Services::none(),
            clockwork: Clockwork::unlisted(),
            audio: ServedAudio::Unserved,
            audio_asset_store_served: false,
        }
    }

    /// Registers an empty in-memory [`AudioAssetStore`] when `Audio` bootstrapped without an explicit asset store
    /// service so browser jobs never touch a host filesystem (ADR-0073 §5–6).
    fn install_default_audio_assets(&mut self) {
        if matches!(self.audio, ServedAudio::Served(_)) && !self.audio_asset_store_served {
            let default_store = Service::<dyn AudioAssetStore>::of(Arc::new(MemoryAudioAssetStore::new()));
            self.services = default_store.added_to(self.services.clone());
            self.audio_asset_store_served = true;
        }
    }

    /// The runner on the page's event loop, its jobs reaching the services served (ADR-0029).
    fn runner(&self) -> EventLoop {
        EventLoop::new(Arc::new(self.services.clone()))
    }

    /// Keeps `canvas`, opened as a window, `shown`, for the renderer to draw to.
    fn opened(&mut self, canvas: HtmlCanvasElement, shown: Shown) {
        self.canvases.push(ShownCanvas { canvas, shown });
    }

    /// The canvases opened as windows, in the order opened.
    fn canvases(&self) -> &[ShownCanvas] {
        &self.canvases
    }

    /// The program of `engine`, started, served as the roots asked, and listening as they did: the canvases are the
    /// page's, which its drawing draws to through their surfaces.
    fn start(self, engine: Engine) -> Started {
        let Self { serving, hosted, mut listening, clockwork, audio, .. } = self;
        let browser = Browser::new(engine, Performance, serving, hosted).with_clockwork(clockwork);
        let audio = match audio {
            ServedAudio::Served(sink) => {
                let driver = BrowserAudio::new(*sink);
                register_audio_gesture_listeners(&driver, &mut listening);
                driver
            }
            ServedAudio::Unserved => BrowserAudio::inactive(),
        };

        Started { browser, audio, _listening: listening }
    }
}

/// The program bootstrapped, as the page awaits it: a future, as the bootstrap of a program on the browser awaits.
pub type Starting = Pin<Box<dyn Future<Output = Result<Started, ProgramError>>>>;

/// A program running on the page: the browser, for the page's `requestAnimationFrame` to call, and the page's
/// listeners the roots gave it, kept for as long as it runs.
pub struct Started {
    browser: Browser<Performance>,
    audio: BrowserAudio,
    _listening: Vec<Listening>,
}

impl Started {
    /// Runs one frame, at the timestamp `requestAnimationFrame` handed its callback, in milliseconds, as
    /// [`Browser::frame`] does, then pumps rendered audio chunks to the `AudioWorklet` when audio is active.
    ///
    /// # Errors
    ///
    /// [`ProgramError::Unbooted`] once the program's boot has failed, reported as a failed bootstrap is (ADR-0029):
    /// the page calls no more frames.
    ///
    /// # Panics
    ///
    /// Panics with a turn's panic, and when a turn makes an actor under an id the table already holds (ADR-0008).
    pub fn frame(&mut self, timestamp_millis: f64) -> Result<(), ProgramError> {
        self.browser.frame(timestamp_millis).map_err(ProgramError::Unbooted)?;
        let _ = self.audio.pump();

        Ok(())
    }

    /// The engine, as of the last frame.
    #[must_use]
    pub const fn engine(&self) -> &Engine {
        self.browser.engine()
    }
}

impl Host for Browser<Performance> {
    type Running = RunningSettings;
    type Hosting<'host> = Paging;
    type Exit = Starting;
    type Error = ProgramError;

    /// Bootstraps the program on the page, each root's bootstrap awaited before the next begins, makes its runner on
    /// the page's event loop (ADR-0029), has its figures read the page's memory as the browser reports it (ADR-0053),
    /// then starts it: its `Start` runs in the first frame the page calls (ADR-0020).
    fn run(settled: Settled<Self>) -> Result<Starting, ProgramError> {
        Ok(Box::pin(async move {
            let (mut engine, mut paging) = settled.bootstrap(Paging::new()).await?;
            paging.install_default_audio_assets();
            engine.set_jobs(Arc::new(paging.runner()));
            // The page has one thread: a blocking actor's turn runs on it between steps (ADR-0072).
            engine.set_blocking(Arc::new(InlineBlocking));
            engine.set_process(memory::heap);

            Ok(paging.start(engine))
        }))
    }
}

/// The window root's end, with each canvas it opened, which the cursors it asks for are shown over: the canvases are
/// kept before the root's bootstrap serves its end.
impl Serves<Hosting> for Browser<Performance> {
    fn serve(paging: &mut Paging, hosting: Hosting) {
        let canvases = paging.canvases.iter().map(|opened| (opened.shown.window(), opened.canvas.clone())).collect();
        paging.hosted = Hosted::Windows(hosting, Cursors::over(canvases));
    }
}

impl Serves<Clockwork> for Browser<Performance> {
    fn serve(paging: &mut Paging, clockwork: Clockwork) {
        paging.clockwork = clockwork;
    }
}

impl Serves<Drawing> for Browser<Performance> {
    fn serve(paging: &mut Paging, drawing: Drawing) {
        paging.serving = Serving::Drawing(Box::new(drawing));
    }
}

/// The audio root's real-time consumer sink, driven by Web Audio `AudioWorklet` while the page runs (ADR-0073 §6).
impl Serves<AudioSink> for Browser<Performance> {
    fn serve(paging: &mut Paging, sink: AudioSink) {
        paging.audio = ServedAudio::Served(Box::new(sink));
    }
}

/// Every service of every capability is kept the same way, so the host names none (ADR-0034).
impl<S: ?Sized + Send + Sync + 'static> Serves<Service<S>> for Browser<Performance> {
    fn serve(paging: &mut Paging, service: Service<S>) {
        if TypeId::of::<S>() == TypeId::of::<dyn AudioAssetStore>() {
            paging.audio_asset_store_served = true;
        }
        paging.services = service.added_to(paging.services.clone());
    }
}

impl Serves<Listening> for Browser<Performance> {
    fn serve(paging: &mut Paging, listening: Listening) {
        paging.listening.push(listening);
    }
}

/// Registers page-level `pointerdown` and `keydown` listeners that unlock browser autoplay policy for `audio`.
fn register_audio_gesture_listeners(audio: &BrowserAudio, listening: &mut Vec<Listening>) {
    let Some(handle) = audio.gesture_handle() else {
        return;
    };
    let Some(window) = web_sys::window() else {
        return;
    };
    let mut gestures = Listening::new();
    let pointer_handle = handle.clone();
    let _ = gestures.on(&window, "pointerdown", move |_| {
        pointer_handle.resume_on_gesture();
    });
    let _ = gestures.on(&window, "keydown", move |_| {
        handle.resume_on_gesture();
    });
    listening.push(gestures);
}

/// What the page did not open, or would not listen to, as `error` says, as a bootstrap's failure.
fn unopened(error: JsError) -> Unbuilt {
    let message = JsValue::from(error).unchecked_into::<js_sys::Error>().message();

    Unbuilt::Unopened(String::from(message).into())
}

#[cfg(test)]
mod tests {
    use crate::{Browser, Performance};
    use aethereal_audio::Audio;
    use aethereal_render::Renderer;
    use aethereal_substrate::Host;
    use aethereal_window::Windows;

    #[test]
    fn a_browser_program_listing_audio_reads_its_flags() {
        // Catches missing `Serves<AudioSink>` / `Serves<Service<dyn AudioAssetStore>>` wiring on `Browser` or flag
        // collisions between `Audio` (`audio.*`), `Windows`, and `Renderer`.
        let program = Browser::<Performance>::program().root::<Windows>().root::<Renderer>().root::<Audio>();
        let flags = program.flag_table();

        assert!(flags.is_ok(), "the audio-enabled browser program's flags are read: {flags:?}");
    }
}

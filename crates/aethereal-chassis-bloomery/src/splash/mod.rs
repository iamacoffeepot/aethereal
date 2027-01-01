//! Native boot splash screen for Bloomery Studio: a Rust [`aethereal_ui`] root actor compiled directly into
//! `aethereal-chassis-bloomery` so cold launches and post-upgrade startups draw a calm `#0e0f12` Sumi ground on
//! frame zero and reveal live startup phase status (or a clear fatal boot error) without waiting for Wasmtime to
//! compile bundled `.wasm` guests.
//!
//! Listed after `StudioBoard` in `.draws::<(StudioBoard, BootSplash)>()`, [`BootSplash`] draws above the board while
//! bundled guests compile and Studio boots, then unsubscribes from `Tick`/`Prepare`, clears its draw list, and closes
//! itself once Desk is pinned so steady-state runtime overhead is zero and `Screens::list_screens` stays clean.

mod state;
mod styles;
#[cfg(test)]
mod tests;

pub use state::{
    ANIMATION_STEP_MILLIS, BLOSSOM_CYCLE_MILLIS, INITIAL_DETAIL, INITIAL_PHASE, PROGRESS_RUNNER_WIDTH_PIXELS,
    PROGRESS_TRACK_WIDTH_PIXELS, REVEAL_DELAY_MILLIS, REVEAL_FADE_MILLIS, RUNNER_CYCLE_MILLIS, SplashClock,
    SplashLifecycle, SplashProgress, SplashState, SplashVisibility, bundled_refresh_detail, clamp_progress,
};

use self::styles::{
    emblem_layer, splash_bar_determinate, splash_bar_runner, splash_bar_track, splash_brand, splash_copy,
    splash_detail_text, splash_emblem_box, splash_error_card, splash_error_detail, splash_error_dot,
    splash_error_heading, splash_error_recovery, splash_error_title, splash_ground, splash_lockup, splash_phase_text,
    splash_progress_slot, splash_wordmark,
};
use aethereal_actor::{Actor, Beginning, Fault, Guard, Prepare, Tick, Turn, actor, path, protocol};
use aethereal_bloomery_desk::marks;
use aethereal_bloomery_desk::styles::{WorkbenchTheme, chrome};
use aethereal_data::{ActorPath, Bound, Kind, PathSegment, Plain, Str, text};
use aethereal_render::Renderer;
use aethereal_render::draw_list::DrawList;
use aethereal_render::frame::Frame;
use aethereal_render::pass::Interface;
use aethereal_render::text::Colour;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::Fill;
use aethereal_window::{self as window, Event, InitialWindow, InitialWindows};

/// Live startup phase update delivered to [`BootSplash`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.boot_splash.update")]
pub struct UpdateBootSplash {
    /// Crisp plain-language phase headline (e.g., `"Starting Studio runtime…"`).
    pub phase: Str,
    /// Muted secondary detail line explaining the active work.
    pub detail: Str,
    /// Optional determinate progress in `[0.0, 1.0]`, or `None` for the calm indeterminate bar.
    pub progress: Option<f32>,
}

impl UpdateBootSplash {
    /// Status emitted while `Screens` and `Library` compile bundled Studio `.wasm` modules.
    #[must_use]
    pub fn compiling_runtime() -> Self {
        Self {
            phase: Str::from_static("Starting Studio runtime…"),
            detail: Str::from_static("Loading Studio workspace modules"),
            progress: None,
        }
    }

    /// Status emitted when an upgraded binary refreshes stale bundled Studio modules in the journal.
    #[must_use]
    pub fn refreshing_modules(blob_count: usize) -> Self {
        Self {
            phase: Str::from_static("Starting Studio runtime…"),
            detail: bundled_refresh_detail(blob_count),
            progress: Some(0.75),
        }
    }

    /// Status emitted while `SabiSeed` prepares or installs the compiler toolchain and base libraries.
    #[must_use]
    pub fn seeding_sabi(detail: Str, progress: Option<f32>) -> Self {
        Self { phase: Str::from_static("Preparing build environment…"), detail, progress }
    }

    /// Status emitted while `SabiSeed` incrementally repacks stale workspace libraries in the Sabi base bundle.
    #[must_use]
    pub fn repacking_sabi_base(completed: u32, total: u32, current_crate: &str) -> Self {
        let clamped_total = total.max(1);
        let shown_index = completed.saturating_add(1).min(clamped_total);
        // Crate counts in a base bundle are small integers (< 100), well within f32 exact precision.
        #[allow(clippy::cast_precision_loss)]
        let ratio = (completed as f32) / (clamped_total as f32);
        Self {
            phase: text!("Repacking Sabi base ({shown_index}/{clamped_total} crates)…"),
            detail: text!("Compiling {current_crate}"),
            progress: Some(ratio),
        }
    }

    /// Status emitted while `Boot` prepares a fresh workspace genesis release.
    #[must_use]
    pub fn preparing_workspace() -> Self {
        Self {
            phase: Str::from_static("Preparing Bloomery Studio…"),
            detail: Str::from_static("Setting up initial workspace"),
            progress: Some(0.72),
        }
    }

    /// Status emitted once Desk is pinned and `Boot` checks workspace state or restores open stages.
    #[must_use]
    pub fn opening_workspace(detail: Str, progress: f32) -> Self {
        Self { phase: Str::from_static("Opening workspace…"), detail, progress: Some(progress) }
    }
}

/// Fatal startup error delivered to [`BootSplash`], replacing the progress bar with a plain-language diagnostic view.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot_splash.error")]
pub struct BootError {
    /// Short plain-language error headline (e.g., `"Bloomery Studio couldn't start"`).
    pub title: Str,
    /// Concrete diagnostic summary naming the failed module or runtime mismatch.
    pub detail: Str,
    /// Actionable recovery guidance telling the user how to resolve the failure.
    pub recovery: Str,
}

impl BootError {
    /// Constructs a custom fatal boot error for [`BootSplash`].
    #[must_use]
    pub const fn new(title: Str, detail: Str, recovery: Str) -> Self {
        Self { title, detail, recovery }
    }

    /// Fatal error shown when `Screens` default UI modules are rejected by `Library` (for example, an ABI mismatch).
    #[must_use]
    pub fn defaults_rejected(detail: Str) -> Self {
        Self {
            title: Str::from_static("Bloomery Studio couldn't start"),
            detail,
            recovery: Str::from_static(
                "Rebuild Bloomery Studio or clear cached guest WebAssembly modules, then relaunch.",
            ),
        }
    }

    /// Fatal error shown when Sabi base bundle seeding fails at startup (for example, a guest ABI mismatch).
    #[must_use]
    pub fn sabi_seed_failed(detail: Str) -> Self {
        Self::startup_failed(
            detail,
            Str::from_static(
                "Rebuild the Sabi base bundle with `cargo xtask pack-sabi-base` from this commit, then relaunch.",
            ),
        )
    }

    /// Fatal error shown when another required startup step cannot complete.
    #[must_use]
    pub fn startup_failed(detail: Str, recovery: Str) -> Self {
        Self { title: Str::from_static("Bloomery Studio couldn't start"), detail, recovery }
    }
}

/// Dismisses [`BootSplash`], clearing its draw list, unsubscribing from cycle stages, and closing the actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.boot_splash.dismiss")]
pub struct DismissBootSplash;

/// Protocol spoken by [`BootSplash`] for live phase updates, fatal error display, and clean dismissal.
#[protocol(UpdateBootSplash, BootError, DismissBootSplash)]
pub struct BootSplashControl;

/// Configuration for [`BootSplash`]: the window it covers during startup.
#[derive(Bound)]
#[kind(name = "bloomery.boot_splash.config")]
pub struct BootSplashConfig {
    pub window: InitialWindow,
}

/// Native Rust `aethereal-ui` boot splash actor drawn above `StudioBoard` until Desk is ready.
#[derive(Bound)]
#[kind(name = "bloomery.boot_splash")]
pub struct BootSplash {
    ui: Screen,
    state: SplashState,
}

impl BootSplash {
    /// Current deterministic splash state.
    #[must_use]
    pub const fn state(&self) -> &SplashState {
        &self.state
    }
}

impl<H: Host> Bootstrap<H> for BootSplash {
    const SECTION: &'static str = "boot_splash";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), BootSplashConfig { window: windows.first() })?;

        Ok(())
    }
}

aethereal_ui::view! { BootSplash, ui,
    Column {
        name: boot_splash_ground,
        style: splash_ground,
        Column {
            show: self.is_revealed(),
            name: boot_splash_lockup,
            style: splash_lockup(self.reveal_opacity()),
            Column {
                name: boot_splash_brand,
                style: splash_brand,
                Stack {
                    name: boot_splash_emblem,
                    style: splash_emblem_box,
                    Svg {
                        ..,
                        style: emblem_layer(self.stamp_frame_colour()),
                        source: self.seal_source(),
                        fit: PictureFit::Contain,
                    }
                    Svg {
                        style: emblem_layer(self.stamp_blossom_colour()),
                        source: self.blossom_source(),
                        fit: PictureFit::Contain,
                        angle: self.blossom_angle(),
                    }
                    Svg {
                        ..,
                        style: emblem_layer(self.stamp_heart_colour()),
                        source: self.stamens_source(),
                        fit: PictureFit::Contain,
                    }
                }
                Text {
                    name: boot_splash_wordmark,
                    style: splash_wordmark,
                    "Bloomery Studio"
                }
            }
            Column {
                show: !self.has_error(),
                name: boot_splash_copy,
                style: splash_copy,
                Text {
                    name: boot_splash_phase,
                    style: splash_phase_text,
                    "{self.phase_text()}"
                }
                Text {
                    name: boot_splash_detail,
                    style: splash_detail_text,
                    "{self.detail_text()}"
                }
            }
            Stack {
                show: !self.has_error(),
                name: boot_splash_progress_slot,
                style: splash_progress_slot,
                Bar {
                    show: self.is_determinate(),
                    name: boot_splash_progress,
                    style: splash_bar_determinate,
                    fraction: self.determinate_fraction(),
                    fill: Fill::Right,
                }
                Row {
                    show: !self.is_determinate(),
                    name: boot_splash_indeterminate,
                    style: splash_bar_track,
                    Column {
                        style: splash_bar_runner(self.runner_offset_pixels()),
                    }
                }
            }
            Column {
                show: self.has_error(),
                name: boot_splash_error,
                style: splash_error_card,
                Row {
                    style: splash_error_heading,
                    Column { style: splash_error_dot }
                    Text {
                        name: boot_splash_error_title,
                        style: splash_error_title,
                        "{self.error_title()}"
                    }
                }
                Text {
                    name: boot_splash_error_detail,
                    style: splash_error_detail,
                    "{self.error_detail()}"
                }
                Text {
                    name: boot_splash_error_recovery,
                    style: splash_error_recovery,
                    "{self.error_recovery()}"
                }
            }
        }
    }
}

impl Controls for BootSplash {}

#[aethereal_ui::events]
impl BootSplash {
    fn is_revealed(&self) -> bool {
        self.state.is_revealed()
    }

    fn reveal_opacity(&self) -> f32 {
        self.state.reveal_opacity()
    }

    fn has_error(&self) -> bool {
        self.state.is_failed()
    }

    fn phase_text(&self) -> &str {
        self.state.phase().as_str()
    }

    fn detail_text(&self) -> &str {
        self.state.detail().as_str()
    }

    fn error_title(&self) -> &str {
        self.state.error().map_or("", |error| error.title.as_str())
    }

    fn error_detail(&self) -> &str {
        self.state.error().map_or("", |error| error.detail.as_str())
    }

    fn error_recovery(&self) -> &str {
        self.state.error().map_or("", |error| error.recovery.as_str())
    }

    fn is_determinate(&self) -> bool {
        matches!(self.state.progress(), SplashProgress::Determinate { .. })
    }

    fn determinate_fraction(&self) -> f32 {
        match self.state.progress() {
            SplashProgress::Determinate { fraction } => fraction,
            SplashProgress::Indeterminate { .. } => 0.0,
        }
    }

    fn runner_offset_pixels(&self) -> f32 {
        self.state.runner_offset_pixels()
    }

    #[allow(clippy::unused_self, reason = "view! reads emblem sources through &self methods")]
    fn seal_source(&self) -> SvgSource {
        marks::seal(true)
    }

    #[allow(clippy::unused_self, reason = "view! reads emblem sources through &self methods")]
    fn blossom_source(&self) -> SvgSource {
        marks::blossom()
    }

    #[allow(clippy::unused_self, reason = "view! reads emblem sources through &self methods")]
    fn stamens_source(&self) -> SvgSource {
        marks::stamens()
    }

    fn blossom_angle(&self) -> f32 {
        marks::bloom_turn(self.state.blossom_phase())
    }

    #[allow(clippy::unused_self, reason = "view! reads theme colours through &self methods")]
    fn stamp_frame_colour(&self) -> Colour {
        chrome(WorkbenchTheme::Sumi).stamp_frame
    }

    #[allow(clippy::unused_self, reason = "view! reads theme colours through &self methods")]
    fn stamp_blossom_colour(&self) -> Colour {
        chrome(WorkbenchTheme::Sumi).stamp_blossom
    }

    #[allow(clippy::unused_self, reason = "view! reads theme colours through &self methods")]
    fn stamp_heart_colour(&self) -> Colour {
        chrome(WorkbenchTheme::Sumi).stamp_heart
    }
}

#[actor(with(aethereal_ui::screen))]
impl BootSplash {
    /// Subscribes to window resize events and `Tick`, initializing the `#0e0f12` Sumi ground immediately on frame 0.
    fn begin(config: BootSplashConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(config.window.actor()).send(&window::Subscribe)?;
        turn.subscribe::<Tick>();
        let target = Target::of::<Interface>(Frame::Main(config.window.id()));
        let ui = Screen::begin(target, Viewport::window(1, 1, 1.0), turn)?;

        Ok(Self { ui, state: SplashState::initial() })
    }

    /// Tracks window resizes so the full-viewport Sumi backdrop and centered lockup stay aligned.
    #[tell]
    fn event(&mut self, event: Event, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.state.is_mounted() {
            return Ok(());
        }
        let Event::Resized(surface) = event else {
            return Ok(());
        };
        // A screen's scale is a small number that an f32 holds closely enough to lay out by.
        #[allow(clippy::cast_possible_truncation)]
        let viewport = Viewport::window(surface.width, surface.height, surface.scale as f32);

        self.ui.resize(viewport).send(turn)
    }

    /// Advances the anti-flicker reveal delay and gentle ~25 Hz animation state.
    #[on]
    #[allow(clippy::unnecessary_wraps, reason = "actor stage handler returns Result<(), Fault>")]
    fn tick(&mut self, tick: Tick, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.state.advance_tick(tick.elapsed_nanos);

        Ok(())
    }

    /// Applies one live phase status update from `Boot` or `SabiSeed`.
    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result<(), Fault>")]
    fn update(&mut self, update: UpdateBootSplash, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.state.apply_update(update);

        Ok(())
    }

    /// Surfaces a fatal startup error on the splash, halting animation and revealing diagnostic & recovery details.
    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result<(), Fault>")]
    fn error(&mut self, error: BootError, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.state.apply_error(error) {
            turn.unsubscribe::<Tick>();
        }

        Ok(())
    }

    /// Dismisses the splash cleanly once Desk is pinned: clears its draw list, unsubscribes, and closes itself.
    #[tell]
    fn dismiss(&mut self, _: DismissBootSplash, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.state.dismiss() {
            return Ok(());
        }
        turn.unsubscribe::<Tick>();
        turn.unsubscribe::<Prepare>();
        turn.to(path::<Renderer>(())).send(&DrawList { entries: Vec::new() })?;
        turn.close();

        Ok(())
    }
}

/// Sends a live startup status update to the root [`BootSplash`] if it is present and still active.
pub fn notify<A: Actor, G: Guard<A>>(turn: &mut Turn<'_, A, G>, update: &UpdateBootSplash) -> Result<(), Fault> {
    let splash_path = ActorPath::from_root(&PathSegment::new(BootSplash::NAME, &()));
    let Some(found) = turn.resolve(&splash_path) else {
        return Ok(());
    };
    let Some(splash) = turn.cast::<BootSplashControl>(found) else {
        return Ok(());
    };
    turn.to(splash).send(update)?;

    Ok(())
}

/// Sends a live startup status update during a root's `begin` turn if [`BootSplash`] is already running.
pub fn notify_beginning<A: Actor>(turn: &mut Beginning<'_, A>, update: &UpdateBootSplash) -> Result<(), Fault> {
    let splash_path = ActorPath::from_root(&PathSegment::new(BootSplash::NAME, &()));
    let Some(found) = turn.resolve(&splash_path) else {
        return Ok(());
    };
    let Some(splash) = turn.cast::<BootSplashControl>(found) else {
        return Ok(());
    };
    turn.to(splash).send(update)?;

    Ok(())
}

/// Reports a fatal startup failure to the root [`BootSplash`] so the user sees diagnostics and recovery steps instead
/// of an endless progress spinner.
pub fn fail<A: Actor, G: Guard<A>>(turn: &mut Turn<'_, A, G>, error: &BootError) -> Result<(), Fault> {
    let splash_path = ActorPath::from_root(&PathSegment::new(BootSplash::NAME, &()));
    let Some(found) = turn.resolve(&splash_path) else {
        return Ok(());
    };
    let Some(splash) = turn.cast::<BootSplashControl>(found) else {
        return Ok(());
    };
    turn.to(splash).send(error)?;

    Ok(())
}

/// Dismisses the root [`BootSplash`] if it is present and still active.
pub fn dismiss<A: Actor, G: Guard<A>>(turn: &mut Turn<'_, A, G>) -> Result<(), Fault> {
    let splash_path = ActorPath::from_root(&PathSegment::new(BootSplash::NAME, &()));
    let Some(found) = turn.resolve(&splash_path) else {
        return Ok(());
    };
    let Some(splash) = turn.cast::<BootSplashControl>(found) else {
        return Ok(());
    };
    turn.to(splash).send(&DismissBootSplash)?;

    Ok(())
}

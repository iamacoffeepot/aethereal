//! Pure, deterministic data model for [`LightboxLayer`](super::LightboxLayer): items, fit mode, zoom/pan/step state,
//! geometry bounds, and raised actions (ADR-0006, ADR-0056, ADR-0062).

use crate::input::Raised;
use crate::pixels::{PictureId, Pixels};
use crate::view::{EventData, Handed};
use crate::widgets::picture::{PictureFit, fitted};
use aethereal_data::{Plain, Str, text};
use aethereal_math::Vec2;

/// Minimum zoom multiplier supported by [`LightboxState`].
pub const LIGHTBOX_MIN_ZOOM: f32 = 0.25;

/// Maximum zoom multiplier supported by [`LightboxState`].
pub const LIGHTBOX_MAX_ZOOM: f32 = 8.0;

/// Multiplicative step applied by `+` / `-` zoom actions and single wheel notches.
pub const LIGHTBOX_ZOOM_STEP_FACTOR: f32 = 1.25;

/// Defensive absolute bound on stored pan offsets in logical pixels.
pub const LIGHTBOX_MAX_PAN_PIXELS: f32 = 4096.0;

/// Tolerance used when comparing zoom multipliers against bounds or prior values.
pub const LIGHTBOX_ZOOM_EPSILON: f32 = 1.0e-4;

/// Tolerance used when comparing pan offsets against prior values, in logical pixels.
pub const LIGHTBOX_PAN_EPSILON_PIXELS: f32 = 1.0e-3;

/// One image entry presented in a [`LightboxLayer`](super::LightboxLayer) deck (such as a single Swarm round or capture).
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.lightbox_item")]
pub struct LightboxItem {
    /// Decoded RGBA pixels rendered by the lightbox canvas and retained via `screen/pictures`.
    pub pixels: Pixels,
    /// Primary caption displayed in the lightbox top bar.
    pub caption: Str,
    /// Optional metadata badge displayed beside the caption (for example `"R2 · 274k tris · 0.58 ms"`).
    pub badge: Str,
}

impl LightboxItem {
    /// Creates an item showing `pixels` with `caption` and an empty badge.
    #[must_use]
    pub const fn new(pixels: Pixels, caption: Str) -> Self {
        Self { pixels, caption, badge: Str::empty() }
    }

    /// Attaches a metadata `badge` string to this item.
    #[must_use]
    pub fn with_badge(mut self, badge: Str) -> Self {
        self.badge = badge;
        self
    }

    /// The content-addressed [`PictureId`] identifying this item's pixels.
    #[must_use]
    pub const fn picture_id(&self) -> PictureId {
        self.pixels.id()
    }
}

/// How the active image is scaled inside the [`LightboxLayer`](super::LightboxLayer) stage before zoom is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.ui.lightbox_fit_mode")]
pub enum LightboxFitMode {
    /// Scales the image proportionally to fit inside the stage viewport.
    #[default]
    Fit,
    /// Renders the image at 1:1 native pixel scale.
    ActualPixels,
}

/// Typed action raised by [`LightboxLayer`](super::LightboxLayer) to its owning screen.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.ui.lightbox_action")]
pub enum LightboxAction {
    /// The lightbox was dismissed via `Escape`, the close button, or clicking the modal backdrop scrim.
    Closed,
    /// The active item index stepped to the given zero-based index.
    Stepped(u32),
    /// The zoom multiplier changed via wheel zoom, keyboard shortcuts, or toolbar buttons.
    ZoomChanged(f32),
    /// The canvas was dragged to a new pan offset in logical pixels.
    Panned(Vec2),
    /// The fit mode toggled between [`LightboxFitMode::Fit`] and [`LightboxFitMode::ActualPixels`].
    FitToggled(LightboxFitMode),
}

impl Handed for LightboxAction {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        EventData::<Self>::handed(raised).map(|EventData(action)| action)
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        Raised::data(event, &self)
    }
}

/// Screen-owned state for a [`LightboxLayer`](super::LightboxLayer): open flag, item deck, active index, zoom, pan, and fit mode.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.lightbox_state")]
pub struct LightboxState {
    /// Whether the modal lightbox is currently open.
    pub open: bool,
    /// Ordered deck of images available for round/item stepping.
    pub items: Vec<LightboxItem>,
    /// Zero-based index of the currently visible item in `items`.
    pub active_index: u32,
    /// Current zoom multiplier clamped to `[LIGHTBOX_MIN_ZOOM, LIGHTBOX_MAX_ZOOM]`.
    pub zoom: f32,
    /// Current pan offset from center in logical pixels.
    pub pan: Vec2,
    /// Active base scaling mode (`Fit` or `1:1`).
    pub fit_mode: LightboxFitMode,
}

impl Default for LightboxState {
    fn default() -> Self {
        Self {
            open: false,
            items: Vec::new(),
            active_index: 0,
            zoom: 1.0,
            pan: Vec2::ZERO,
            fit_mode: LightboxFitMode::Fit,
        }
    }
}

impl LightboxState {
    /// Opens the lightbox on a single image with `caption` and `pixels`, resetting zoom, pan, and fit mode.
    pub fn open_single(&mut self, caption: Str, pixels: Pixels) {
        self.open_at(vec![LightboxItem::new(pixels, caption)], 0);
    }

    /// Opens the lightbox on `items` starting at `index` (clamped to the last item), resetting zoom, pan, and fit mode.
    ///
    /// Passing an empty `items` list keeps the lightbox closed.
    pub fn open_at(&mut self, items: Vec<LightboxItem>, index: usize) {
        if items.is_empty() {
            self.items.clear();
            self.active_index = 0;
            self.open = false;
            self.reset_view();
            return;
        }
        let last = items.len() - 1;
        let clamped = index.min(last);
        self.items = items;
        self.active_index = u32::try_from(clamped).unwrap_or(u32::MAX);
        self.open = true;
        self.reset_view();
    }

    /// Closes the lightbox, releasing the retained image deck and resetting active index, zoom, pan, and fit mode.
    pub fn close(&mut self) {
        self.open = false;
        self.items.clear();
        self.items.shrink_to_fit();
        self.active_index = 0;
        self.reset_view();
    }

    /// Whether the lightbox is open and has a valid active item to display.
    #[must_use]
    pub fn is_open(&self) -> bool {
        let has_active = self.active_item().is_some();

        self.open && has_active
    }

    /// Number of items in the current deck.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the current deck holds zero items.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Currently active [`LightboxItem`], if the deck is non-empty and `active_index` is in range.
    #[must_use]
    pub fn active_item(&self) -> Option<&LightboxItem> {
        let index = usize::try_from(self.active_index).ok()?;

        self.items.get(index)
    }

    /// Whether stepping to a previous item is possible.
    #[must_use]
    pub const fn can_step_prev(&self) -> bool {
        self.items.len() > 1 && self.active_index > 0
    }

    /// Whether stepping to a next item is possible.
    #[must_use]
    pub fn can_step_next(&self) -> bool {
        let index = usize::try_from(self.active_index).unwrap_or(usize::MAX);
        let multiple = self.items.len() > 1;
        let before_end = index.saturating_add(1) < self.items.len();

        multiple && before_end
    }

    /// Steps one item backward (clamping at `0`), resetting `pan` when the index changes.
    pub fn step_prev(&mut self) -> Option<u32> {
        if !self.can_step_prev() {
            return None;
        }
        self.active_index -= 1;
        self.pan = Vec2::ZERO;

        Some(self.active_index)
    }

    /// Steps one item forward (clamping at `len - 1`), resetting `pan` when the index changes.
    pub fn step_next(&mut self) -> Option<u32> {
        if !self.can_step_next() {
            return None;
        }
        self.active_index += 1;
        self.pan = Vec2::ZERO;

        Some(self.active_index)
    }

    /// Jumps to `index` (clamped to `0..len`), resetting `pan` when the index changes.
    pub fn step_to(&mut self, index: u32) -> Option<u32> {
        if self.items.is_empty() {
            return None;
        }
        let max_index = u32::try_from(self.items.len() - 1).unwrap_or(u32::MAX);
        let target = index.min(max_index);
        if target == self.active_index {
            return None;
        }
        self.active_index = target;
        self.pan = Vec2::ZERO;

        Some(target)
    }

    /// Multiplies the zoom by `factor`, clamping to `[LIGHTBOX_MIN_ZOOM, LIGHTBOX_MAX_ZOOM]`.
    ///
    /// Non-finite or non-positive factors leave `zoom` unchanged.
    pub fn zoom_by(&mut self, factor: f32) -> f32 {
        let invalid = !factor.is_finite() || factor <= 0.0;
        if invalid {
            return self.zoom;
        }
        self.zoom = clamp_zoom(self.zoom * factor);
        let at_fit_base = self.fit_mode == LightboxFitMode::Fit && self.zoom <= 1.0;
        if at_fit_base {
            self.pan = Vec2::ZERO;
        }

        self.zoom
    }

    /// Zooms in by one [`LIGHTBOX_ZOOM_STEP_FACTOR`] increment.
    pub fn zoom_in(&mut self) -> f32 {
        self.zoom_by(LIGHTBOX_ZOOM_STEP_FACTOR)
    }

    /// Zooms out by one [`LIGHTBOX_ZOOM_STEP_FACTOR`] increment.
    pub fn zoom_out(&mut self) -> f32 {
        self.zoom_by(1.0 / LIGHTBOX_ZOOM_STEP_FACTOR)
    }

    /// Sets `zoom` directly, clamping to `[LIGHTBOX_MIN_ZOOM, LIGHTBOX_MAX_ZOOM]`.
    pub fn set_zoom(&mut self, zoom: f32) -> f32 {
        if !zoom.is_finite() {
            return self.zoom;
        }
        self.zoom = clamp_zoom(zoom);
        let at_fit_base = self.fit_mode == LightboxFitMode::Fit && self.zoom <= 1.0;
        if at_fit_base {
            self.pan = Vec2::ZERO;
        }

        self.zoom
    }

    /// Switches fit mode to `mode`, resetting `zoom` to `1.0` and `pan` to `Vec2::ZERO`.
    pub fn set_fit_mode(&mut self, mode: LightboxFitMode) {
        self.fit_mode = mode;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
    }

    /// Translates `pan` by `delta_pixels` (in logical pixels), clamping to safe finite bounds.
    pub fn pan_by(&mut self, delta_pixels: Vec2) -> Vec2 {
        let finite = delta_pixels.x.is_finite() && delta_pixels.y.is_finite();
        if !finite {
            return self.pan;
        }
        self.pan = sanitize_pan(self.pan + delta_pixels);

        self.pan
    }

    /// Resets `fit_mode` to [`LightboxFitMode::Fit`], `zoom` to `1.0`, and `pan` to `Vec2::ZERO`.
    pub fn reset_view(&mut self) {
        self.fit_mode = LightboxFitMode::Fit;
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
    }

    /// Applies a [`LightboxAction`] raised by [`LightboxLayer`](super::LightboxLayer) deterministically.
    pub fn apply(&mut self, action: LightboxAction) {
        match action {
            LightboxAction::Closed => self.close(),
            LightboxAction::Stepped(index) => {
                let _ = self.step_to(index);
            }
            LightboxAction::ZoomChanged(zoom) => {
                let _ = self.set_zoom(zoom);
            }
            LightboxAction::Panned(pan_pixels) => {
                self.pan = sanitize_pan(pan_pixels);
            }
            LightboxAction::FitToggled(mode) => self.set_fit_mode(mode),
        }
    }

    /// Current zoom formatted as a rounded integer percentage (for example `100` for `1.0`).
    #[must_use]
    pub fn zoom_percent(&self) -> u32 {
        let scaled = (clamp_zoom(self.zoom) * 100.0).round().max(0.0);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "zoom percentage is bounded in [25, 800]"
        )]
        let percent = scaled as u32;

        percent
    }

    /// Formatted zoom readout string (for example `"100%"`).
    #[must_use]
    pub fn zoom_label(&self) -> Str {
        let percent = self.zoom_percent();

        text!("{percent}%")
    }

    /// Formatted one-based item counter (for example `"2 / 3"` or `"0 / 0"` when empty).
    #[must_use]
    pub fn counter_label(&self) -> Str {
        let total = self.items.len();
        if total == 0 {
            return Str::from_static("0 / 0");
        }
        let current = usize::try_from(self.active_index).unwrap_or(0).min(total - 1) + 1;

        text!("{current} / {total}")
    }
}

/// Clamps `zoom` into `[LIGHTBOX_MIN_ZOOM, LIGHTBOX_MAX_ZOOM]`, defaulting non-finite values to `1.0`.
#[must_use]
pub fn clamp_zoom(zoom: f32) -> f32 {
    if !zoom.is_finite() {
        return 1.0;
    }

    zoom.clamp(LIGHTBOX_MIN_ZOOM, LIGHTBOX_MAX_ZOOM)
}

/// Clamps `pan_pixels` into finite safe bounds `[-LIGHTBOX_MAX_PAN_PIXELS, LIGHTBOX_MAX_PAN_PIXELS]`.
pub fn sanitize_pan(pan_pixels: Vec2) -> Vec2 {
    let x = if pan_pixels.x.is_finite() {
        pan_pixels.x.clamp(-LIGHTBOX_MAX_PAN_PIXELS, LIGHTBOX_MAX_PAN_PIXELS)
    } else {
        0.0
    };
    let y = if pan_pixels.y.is_finite() {
        pan_pixels.y.clamp(-LIGHTBOX_MAX_PAN_PIXELS, LIGHTBOX_MAX_PAN_PIXELS)
    } else {
        0.0
    };

    Vec2::new(x, y)
}

/// Displayed image size in pixels given its `natural_pixels`, available `stage_pixels`, `fit_mode`, and `zoom`.
pub fn displayed_size(natural_pixels: Vec2, stage_pixels: Vec2, fit_mode: LightboxFitMode, zoom: f32) -> Vec2 {
    let base = match fit_mode {
        LightboxFitMode::Fit => fitted(natural_pixels, stage_pixels, PictureFit::Contain),
        LightboxFitMode::ActualPixels => natural_pixels,
    };

    base * clamp_zoom(zoom)
}

/// Maximum pan magnitude from center in pixels along each axis so the displayed image stays cleanly framed.
pub fn max_pan_extent(displayed_pixels: Vec2, stage_pixels: Vec2) -> Vec2 {
    let half_overflow_x = ((displayed_pixels.x - stage_pixels.x) * 0.5).max(0.0);
    let half_overflow_y = ((displayed_pixels.y - stage_pixels.y) * 0.5).max(0.0);

    Vec2::new(half_overflow_x, half_overflow_y)
}

/// Clamps `pan_pixels` within the overflow range of `displayed_pixels` relative to `stage_pixels`.
pub fn clamp_pan_to_stage(pan_pixels: Vec2, displayed_pixels: Vec2, stage_pixels: Vec2) -> Vec2 {
    let clean = sanitize_pan(pan_pixels);
    let limit = max_pan_extent(displayed_pixels, stage_pixels);

    Vec2::new(clean.x.clamp(-limit.x, limit.x), clean.y.clamp(-limit.y, limit.y))
}

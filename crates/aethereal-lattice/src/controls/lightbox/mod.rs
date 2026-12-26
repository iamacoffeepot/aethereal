//! Unified [`Palette`]-themed modal image [`Lightbox`] control (ADR-0060), built over `aethereal-ui`'s theme-free
//! modal layer, canvas, and deck state primitives (`LightboxLayer`, `LightboxCanvas`, `LightboxState`, ADR-0056).
//!
//! Styled exclusively from [`Palette`] semantic tokens with WCAG AA text contrast across every [`Theme`], featuring:
//! - full-viewport theme-tuned modal scrim (`Palette::modal_scrim`) that blocks background clicks and traps `Tab` focus;
//! - centered pointer-opaque modal frame (`Surface::Popover`, `Ink::Faint` border, `Shadow::POPUP`);
//! - interactive zoom-and-pan stage (`LightboxCanvas`: wheel zoom, bounded drag-to-pan, `Fit` / `1:1`);
//! - restrained top and bottom chrome bars with stable-layout disabled `Prev`/`Next` controls, fixed-width item
//!   counter and zoom readout, optional metadata badge, and `Close` button;
//! - modal keyboard shortcuts (`Escape`, `ArrowLeft`/`ArrowRight`, `0`, `1`, `+`/`=`, `-`).

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub use aethereal_ui::widgets::{LightboxAction, LightboxFitMode, LightboxItem, LightboxState};

use crate::palette::{Ink, Palette, Surface};
use crate::styles::{DIVIDER_PIXELS, RADIUS_PANEL_PIXELS, gap, pad};
use aethereal_data::Str;
use aethereal_render::text::{Align, Colour};
use aethereal_ui::__private::{CarryTag, Erased, next_slot_token};
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::{
    Flow, LIGHTBOX_MAX_ZOOM, LIGHTBOX_MIN_ZOOM, LIGHTBOX_ZOOM_EPSILON, LIGHTBOX_ZOOM_STEP_FACTOR, LightboxButton,
    LightboxCanvas, LightboxFrame, LightboxLayer, Row, Stack, Text, clamp_zoom,
};
use aethereal_ui::{Element, Event, Raising};
use core::fmt;

/// Maximum logical width of the centered lightbox frame in logical pixels.
const FRAME_MAX_WIDTH_PIXELS: f32 = 1200.0;

/// Maximum logical height of the centered lightbox frame in logical pixels.
const FRAME_MAX_HEIGHT_PIXELS: f32 = 820.0;

/// Fraction of the viewport width occupied by the centered lightbox frame, leaving clickable scrim around it.
const FRAME_WIDTH_SHARE: f32 = 0.84;

/// Fraction of the viewport height occupied by the centered lightbox frame, leaving clickable scrim around it.
const FRAME_HEIGHT_SHARE: f32 = 0.84;

/// Corner radius of toolbar buttons and metadata chips in logical pixels.
const CONTROL_RADIUS_PIXELS: f32 = 4.0;

/// Minimum height of the image stage inside the lightbox frame in logical pixels.
const STAGE_MIN_HEIGHT_PIXELS: f32 = 120.0;

/// Fixed minimum width of the item counter label so stepping never shifts adjacent buttons, in logical pixels.
const COUNTER_MIN_WIDTH_PIXELS: f32 = 44.0;

/// Fixed minimum width of the zoom percentage readout so zooming never shifts adjacent buttons, in logical pixels.
const ZOOM_LABEL_MIN_WIDTH_PIXELS: f32 = 46.0;

/// Unified [`Palette`]-themed modal image lightbox widget backed by `aethereal-ui`'s `LightboxLayer` and
/// `LightboxCanvas`.
///
/// Screens hold [`LightboxState`] in their actor state, mount `Lightbox` in `view!` (either wrapping base content or
/// as a standalone sibling inside a root `Stack`/`Column`), and forward raised [`LightboxAction`]s to
/// [`LightboxState::apply`].
#[derive(Debug, Clone, PartialEq)]
pub struct Lightbox<E> {
    /// Active design-system palette driving scrim, elevated modal surface, stage, borders, and inks.
    pub palette: Palette,
    /// Current open flag, active item deck, zoom multiplier, pan offset, and fit mode.
    pub state: LightboxState,
    /// Optional event raised with [`LightboxAction`] when the user steps, zooms, pans, toggles fit, or closes.
    pub action: Raises<E>,
}

impl<E> Default for Lightbox<E> {
    fn default() -> Self {
        Self { palette: Palette::default(), state: LightboxState::default(), action: Raises::Nothing }
    }
}

impl<E> Lightbox<E> {
    /// Creates a lightbox styled with `palette`, presenting `state`, and raising `action`.
    #[must_use]
    pub const fn new(palette: Palette, state: LightboxState, action: E) -> Self {
        Self { palette, state, action: Raises::Event(action) }
    }

    fn build_node(self, segment: Segment, root_style: Option<Style>, children: Vec<Node>) -> Node
    where
        E: Event,
    {
        let open = self.state.is_open();
        let item_count = u32::try_from(self.state.len()).unwrap_or(u32::MAX);
        let scrim = self.palette.modal_scrim().unwrap_or(Colour::CLEAR);
        let layer_widget = LightboxLayer {
            open,
            scrim,
            item_count,
            active_index: self.state.active_index,
            zoom: self.state.zoom,
            action: self.action,
        };

        let has_anchor_children = !children.is_empty();
        let anchor_style = if has_anchor_children {
            Style { width: Length::Share(1.0), height: Length::Share(1.0), ..Style::default() }
        } else {
            Style::default()
        };
        let anchor_node = Node::new(Segment::Place(0), Stack, anchor_style, children);

        let mut layer_children = Vec::with_capacity(2);
        layer_children.push(anchor_node);
        if let Some(item) = self.state.active_item() {
            if self.state.open {
                let modal = build_modal_frame(&self.state, item, &self.palette, self.action);
                layer_children.push(modal);
            }
        }

        let style = root_style.unwrap_or_else(|| {
            if has_anchor_children {
                Style { width: Length::Share(1.0), height: Length::Share(1.0), ..Style::default() }
            } else {
                Style::default()
            }
        });

        Node::new(segment, layer_widget, style, layer_children)
    }
}

impl<E: Event> DefaultWith<E> for Lightbox<E> {
    fn default_with(_: E) -> Self {
        Self::default()
    }
}

impl<E: Event> Raising for Lightbox<E> {
    type Event = E;
}

impl<E: Event> Element for Lightbox<E> {
    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        self.build_node(segment, None, children)
    }

    fn styled(self, segment: Segment, style: Style, children: Vec<Node>) -> Node {
        self.build_node(segment, Some(style), children)
    }

    fn build_relayed<Out, Ev, V, F>(
        self,
        segment: Segment,
        style: Option<Style>,
        children: Vec<Node>,
        events: &Ev,
        values: &V,
        map: F,
    ) -> Node
    where
        Self: Sized,
        Out: 'static,
        Ev: fmt::Debug + PartialEq + Clone + Send + 'static,
        V: fmt::Debug + PartialEq + Clone + Send + 'static,
        F: Fn(&Ev, &V, Raised<CarryTag>) -> Raised<Erased> + Copy + Send + 'static,
    {
        let token = next_slot_token();
        let placeholder = vec![Node::slot_sentinel(token)];
        let built = self.build_node(segment, style, placeholder);
        let mut relayed = built.relay_carrying::<Out, Ev, V, F>(events, values, map);
        relayed.splice_slot(token, children);

        relayed
    }
}

/// Ensures internal modal surfaces stay fully opaque regardless of the screen's global `Opacity` preset.
const fn opaque(colour: Colour) -> Colour {
    Colour { alpha: 1.0, ..colour }
}

fn bar_surface(palette: &Palette) -> Colour {
    opaque(palette.surface(Surface::Sheet))
}

fn stage_surface(palette: &Palette) -> Colour {
    opaque(palette.surface(Surface::Deepest))
}

fn badge_surface(palette: &Palette) -> Colour {
    opaque(palette.surface(Surface::Inset))
}

fn active_control_surface(palette: &Palette) -> Colour {
    opaque(palette.surface(Surface::Raised))
}

fn hover_control_surface(palette: &Palette) -> Colour {
    opaque(palette.surface(Surface::Hover))
}

fn build_modal_frame<E: Event>(
    state: &LightboxState,
    item: &LightboxItem,
    palette: &Palette,
    action: Raises<E>,
) -> Node {
    let frame_style = Style {
        width: Length::Share(FRAME_WIDTH_SHARE),
        height: Length::Share(FRAME_HEIGHT_SHARE),
        max_width: Length::Pixels(FRAME_MAX_WIDTH_PIXELS),
        max_height: Length::Pixels(FRAME_MAX_HEIGHT_PIXELS),
        background: palette.surface(Surface::Popover),
        border: palette.border(Ink::Faint),
        radius: RADIUS_PANEL_PIXELS,
        shadow: Some(Shadow::POPUP),
        overflow: Overflow::Clip,
        ..Style::default()
    };

    let divider_colour = palette.ink(Ink::Divider);
    let top_bar = build_top_bar(item, palette, action);
    let top_divider = hairline_divider(Segment::Place(1), divider_colour);
    let viewport = build_stage(state, item, palette, action);
    let bottom_divider = hairline_divider(Segment::Place(3), divider_colour);
    let bottom_bar = build_bottom_bar(state, palette, action);

    Node::new(
        Segment::Place(1),
        LightboxFrame,
        frame_style,
        vec![top_bar, top_divider, viewport, bottom_divider, bottom_bar],
    )
    .with_name("lightbox-frame")
}

fn build_top_bar<E: Event>(item: &LightboxItem, palette: &Palette, action: Raises<E>) -> Node {
    let bar_style = Style {
        width: Length::Share(1.0),
        background: bar_surface(palette),
        padding: pad(14.0, 12.0, 8.0, 8.0),
        gap: gap(10.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::SpaceBetween,
        shrink: 0.0,
        ..Style::default()
    };

    let caption_style = Style {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        font_size: 13.0,
        colour: palette.ink(Ink::Text),
        text_flow: Flow::Ellipsis,
        ..Style::default()
    };
    let caption_node = Node::new(Segment::Place(0), Text::new(item.caption.clone()), caption_style, Vec::new())
        .with_name("lightbox-caption");

    let mut right_children = Vec::with_capacity(2);
    if !item.badge.is_empty() {
        let badge_chip_style = Style {
            background: badge_surface(palette),
            radius: CONTROL_RADIUS_PIXELS,
            padding: pad(8.0, 8.0, 3.0, 3.0),
            align_items: Alignment::Center,
            shrink: 0.0,
            ..Style::default()
        };
        let badge_text_style =
            Style { font_size: 11.0, colour: palette.ink(Ink::Dim), text_flow: Flow::Unbroken, ..Style::default() };
        let badge_text = Node::new(Segment::Place(0), Text::new(item.badge.clone()), badge_text_style, Vec::new());
        let badge_chip =
            Node::new(Segment::Place(0), Row, badge_chip_style, vec![badge_text]).with_name("lightbox-badge");
        right_children.push(badge_chip);
    }

    let close_button = control_button(
        Segment::Place(1),
        "lightbox-close",
        Str::from_static("Close"),
        LightboxAction::Closed,
        action,
        false,
        false,
        palette,
    );
    right_children.push(close_button);

    let right_style = Style { gap: gap(8.0, 0.0), align_items: Alignment::Center, shrink: 0.0, ..Style::default() };
    let right_group = Node::new(Segment::Place(1), Row, right_style, right_children);

    Node::new(Segment::Place(0), Row, bar_style, vec![caption_node, right_group]).with_name("lightbox-top-bar")
}

fn build_stage<E: Event>(state: &LightboxState, item: &LightboxItem, palette: &Palette, action: Raises<E>) -> Node {
    let stage_style = Style {
        width: Length::Share(1.0),
        grow: 1.0,
        shrink: 1.0,
        min_height: Length::Pixels(STAGE_MIN_HEIGHT_PIXELS),
        background: stage_surface(palette),
        overflow: Overflow::Clip,
        ..Style::default()
    };
    let canvas_style = Style { width: Length::Share(1.0), height: Length::Share(1.0), ..Style::default() };
    let canvas = LightboxCanvas {
        pixels: item.pixels.clone(),
        zoom: state.zoom,
        pan: state.pan,
        fit_mode: state.fit_mode,
        action,
    };
    let canvas_node = Node::new(Segment::Place(0), canvas, canvas_style, Vec::new()).with_name("lightbox-canvas");

    Node::new(Segment::Place(2), Stack, stage_style, vec![canvas_node]).with_name("lightbox-stage")
}

fn build_bottom_bar<E: Event>(state: &LightboxState, palette: &Palette, action: Raises<E>) -> Node {
    let bar_style = Style {
        width: Length::Share(1.0),
        background: bar_surface(palette),
        padding: pad(12.0, 12.0, 8.0, 8.0),
        gap: gap(12.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::SpaceBetween,
        shrink: 0.0,
        ..Style::default()
    };

    let nav_group = build_nav_group(state, palette, action);
    let view_group = build_view_group(state, palette, action);

    Node::new(Segment::Place(4), Row, bar_style, vec![nav_group, view_group]).with_name("lightbox-bottom-bar")
}

fn build_nav_group<E: Event>(state: &LightboxState, palette: &Palette, action: Raises<E>) -> Node {
    let prev_disabled = !state.can_step_prev();
    let next_disabled = !state.can_step_next();
    let prev_target = state.active_index.saturating_sub(1);
    let max_index = u32::try_from(state.len().saturating_sub(1)).unwrap_or(u32::MAX);
    let next_target = state.active_index.saturating_add(1).min(max_index);

    let prev_button = control_button(
        Segment::Place(0),
        "lightbox-prev",
        Str::from_static("Prev"),
        LightboxAction::Stepped(prev_target),
        action,
        prev_disabled,
        false,
        palette,
    );
    let counter_style = Style {
        min_width: Length::Pixels(COUNTER_MIN_WIDTH_PIXELS),
        font_size: 12.0,
        colour: palette.ink(Ink::Dim),
        text_align: Align::Centre,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
        ..Style::default()
    };
    let counter = Node::new(Segment::Place(1), Text::new(state.counter_label()), counter_style, Vec::new())
        .with_name("lightbox-counter");
    let next_button = control_button(
        Segment::Place(2),
        "lightbox-next",
        Str::from_static("Next"),
        LightboxAction::Stepped(next_target),
        action,
        next_disabled,
        false,
        palette,
    );

    let group_style = Style { gap: gap(6.0, 0.0), align_items: Alignment::Center, shrink: 0.0, ..Style::default() };

    Node::new(Segment::Place(0), Row, group_style, vec![prev_button, counter, next_button])
}

fn build_view_group<E: Event>(state: &LightboxState, palette: &Palette, action: Raises<E>) -> Node {
    let zoom_out_disabled = state.zoom <= LIGHTBOX_MIN_ZOOM + LIGHTBOX_ZOOM_EPSILON;
    let zoom_in_disabled = state.zoom >= LIGHTBOX_MAX_ZOOM - LIGHTBOX_ZOOM_EPSILON;
    let zoom_out_value = clamp_zoom(state.zoom / LIGHTBOX_ZOOM_STEP_FACTOR);
    let zoom_in_value = clamp_zoom(state.zoom * LIGHTBOX_ZOOM_STEP_FACTOR);
    let fit_active = state.fit_mode == LightboxFitMode::Fit;
    let actual_active = state.fit_mode == LightboxFitMode::ActualPixels;

    let zoom_out_button = control_button(
        Segment::Place(0),
        "lightbox-zoom-out",
        Str::from_static("-"),
        LightboxAction::ZoomChanged(zoom_out_value),
        action,
        zoom_out_disabled,
        false,
        palette,
    );
    let zoom_label_style = Style {
        min_width: Length::Pixels(ZOOM_LABEL_MIN_WIDTH_PIXELS),
        font_size: 12.0,
        colour: palette.ink(Ink::Dim),
        text_align: Align::Centre,
        text_flow: Flow::Unbroken,
        shrink: 0.0,
        ..Style::default()
    };
    let zoom_label = Node::new(Segment::Place(1), Text::new(state.zoom_label()), zoom_label_style, Vec::new())
        .with_name("lightbox-zoom");
    let zoom_in_button = control_button(
        Segment::Place(2),
        "lightbox-zoom-in",
        Str::from_static("+"),
        LightboxAction::ZoomChanged(zoom_in_value),
        action,
        zoom_in_disabled,
        false,
        palette,
    );
    let fit_button = control_button(
        Segment::Place(3),
        "lightbox-fit",
        Str::from_static("Fit"),
        LightboxAction::FitToggled(LightboxFitMode::Fit),
        action,
        false,
        fit_active,
        palette,
    );
    let actual_button = control_button(
        Segment::Place(4),
        "lightbox-actual",
        Str::from_static("1:1"),
        LightboxAction::FitToggled(LightboxFitMode::ActualPixels),
        action,
        false,
        actual_active,
        palette,
    );

    let group_style = Style { gap: gap(6.0, 0.0), align_items: Alignment::Center, shrink: 0.0, ..Style::default() };

    Node::new(
        Segment::Place(1),
        Row,
        group_style,
        vec![zoom_out_button, zoom_label, zoom_in_button, fit_button, actual_button],
    )
}

#[allow(clippy::too_many_arguments, reason = "internal helper constructing uniform lightbox toolbar buttons")]
fn control_button<E: Event>(
    segment: Segment,
    name: &'static str,
    label: Str,
    payload: LightboxAction,
    action: Raises<E>,
    disabled: bool,
    active: bool,
    palette: &Palette,
) -> Node {
    let (background, hover_background, press_background, transition, ink) = if disabled {
        (Colour::CLEAR, Some(Colour::CLEAR), Some(Colour::CLEAR), Motion::Instant, palette.ink(Ink::Dim))
    } else if active {
        (
            active_control_surface(palette),
            Some(active_control_surface(palette)),
            Some(hover_control_surface(palette)),
            Motion::Ease(Transition::fast()),
            palette.ink(Ink::Lichen),
        )
    } else {
        (
            Colour::CLEAR,
            Some(hover_control_surface(palette)),
            Some(active_control_surface(palette)),
            Motion::Ease(Transition::fast()),
            palette.ink(Ink::Text),
        )
    };
    let button_style = Style {
        background,
        hover_background,
        press_background,
        transition,
        radius: CONTROL_RADIUS_PIXELS,
        padding: pad(10.0, 10.0, 4.0, 4.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
        ..Style::default()
    };
    let label_style = Style { font_size: 12.0, colour: ink, text_flow: Flow::Unbroken, ..Style::default() };
    let label_node = Node::new(Segment::Place(0), Text::new(label), label_style, Vec::new());
    let widget = LightboxButton { action, payload, disabled };

    Node::new(segment, widget, button_style, vec![label_node]).with_name(name)
}

fn hairline_divider(segment: Segment, border: Colour) -> Node {
    let style = Style {
        width: Length::Share(1.0),
        height: Length::Pixels(DIVIDER_PIXELS),
        background: border,
        shrink: 0.0,
        ..Style::default()
    };

    Node::new(segment, Row, style, Vec::new())
}

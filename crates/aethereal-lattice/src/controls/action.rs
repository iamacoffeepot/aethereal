//! Semantic action controls ([`ActionButton`] and [`IconButton`]) built over [`ActionRole`] and [`ActionState`].
//!
//! Each control separates intent ([`ActionRole`]) from availability ([`ActionState`]), preserves identical layout bounds
//! across `Ready` and `Disabled` states (zero layout shift), blocks clicks/keys/focus/hover via `Button::disabled` when
//! `Busy` or `Disabled`, and attaches a high-contrast [`Tooltip`] whenever a hint, icon label, or disabled reason is set.

use super::Tone;
use super::icon::BusySpinner;
use crate::icons::Icon;
use crate::palette::{Ink, Palette, Surface};
use crate::styles::{RADIUS_CONTROL_PIXELS, Spacing, button, mono_small, mono_wrap_small, surfaced};
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::{DELAY, PictureFit};
use aethereal_ui::{Border, Composite, Element, Event, Node, Raising, Segment, Style};

/// Minimum height of an [`ActionButton`] in logical pixels, keeping every action well above the hit-target floor.
const ACTION_MIN_HEIGHT_PIXELS: f32 = 28.0;

/// Square side length of an [`IconButton`] in logical pixels, matching [`ActionButton`] height in toolbars and headers.
const ICON_BUTTON_PIXELS: f32 = 28.0;

/// Visual size of the icon rendered inside an [`IconButton`], in logical pixels.
const ICON_GLYPH_PIXELS: f32 = 14.0;

/// Visual size of the busy spinner icon inside [`ActionButton`], in logical pixels.
const BUSY_MARK_PIXELS: f32 = 12.0;

/// Restrained tactile press scale applied to interactive [`ActionButton`] controls.
const ACTION_PRESS_SCALE: f32 = 0.985;

/// Maximum width of action and icon hover tooltips, in logical pixels.
const TOOLTIP_MAX_WIDTH_PIXELS: f32 = 280.0;

/// Semantic role of an action control, mapped to its ready-state [`Tone`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ActionRole {
    /// Primary call to action ([`Tone::Active`]).
    Primary,
    /// Standard bordered secondary action ([`Tone::Neutral`]).
    Secondary,
    /// Quiet borderless action ([`Tone::Ghost`]).
    #[default]
    Ghost,
    /// Destructive or irreversible action ([`Tone::Danger`]).
    Destructive,
}

impl ActionRole {
    /// The ready-state [`Tone`] corresponding to this semantic role.
    #[must_use]
    pub const fn tone(self) -> Tone {
        match self {
            Self::Primary => Tone::Active,
            Self::Secondary => Tone::Neutral,
            Self::Ghost => Tone::Ghost,
            Self::Destructive => Tone::Danger,
        }
    }
}

/// Availability and in-flight state of an action control.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ActionState {
    /// Interactive and ready to invoke.
    #[default]
    Ready,
    /// In progress: interaction is blocked to prevent double-submit, displaying the override label when non-empty.
    Busy(Str),
    /// Unavailable: interaction is blocked while keeping the control's layout slot, explaining why on hover when non-empty.
    Disabled(Str),
}

impl ActionState {
    /// An enabled, ready action state.
    #[must_use]
    pub const fn ready() -> Self {
        Self::Ready
    }

    /// An in-flight busy state showing `label` (or the button's base label when empty).
    #[must_use]
    pub const fn busy(label: Str) -> Self {
        Self::Busy(label)
    }

    /// A disabled state explaining `reason` on hover when non-empty.
    #[must_use]
    pub const fn disabled(reason: Str) -> Self {
        Self::Disabled(reason)
    }

    /// [`ActionState::Ready`] when `enabled` is true, or [`ActionState::Disabled`] with `reason` otherwise.
    #[must_use]
    pub fn enabled(enabled: bool, reason: Str) -> Self {
        if enabled {
            Self::Ready
        } else {
            Self::Disabled(reason)
        }
    }

    /// Whether interaction is blocked (`Busy` or `Disabled`).
    #[must_use]
    pub const fn is_disabled(&self) -> bool {
        !matches!(self, Self::Ready)
    }

    /// Whether the action is currently in flight (`Busy`).
    #[must_use]
    pub const fn is_busy(&self) -> bool {
        matches!(self, Self::Busy(_))
    }
}

aethereal_ui::style! {
    wrapped { shrink: 0.0 }
    content_row {
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        gap: Spacing::Xs.gap_columns(),
        shrink: 0.0,
    }
    busy_slot(p: &Palette, ink: Ink) {
        width: Length::Pixels(BUSY_MARK_PIXELS),
        height: Length::Pixels(BUSY_MARK_PIXELS),
        colour: p.ink(ink),
        shrink: 0.0,
    }
    icon_glyph(p: &Palette, ink: Ink) {
        width: Length::Pixels(ICON_GLYPH_PIXELS),
        height: Length::Pixels(ICON_GLYPH_PIXELS),
        colour: p.ink(ink),
        shrink: 0.0,
    }
    tooltip_surface(p: &Palette): surfaced(p, Surface::Popover, Ink::Faint) {
        radius: RADIUS_CONTROL_PIXELS,
        shadow: Shadow::TOOLTIP,
        padding: Spacing::pad_xy(Spacing::Sm, Spacing::Xs),
        max_width: Length::Pixels(TOOLTIP_MAX_WIDTH_PIXELS),
    }
}

/// Resolves the button style for an [`ActionButton`], keeping border width and height identical between `Ready` and
/// `Disabled` so toggling availability never shifts surrounding layout.
fn action_button_style(palette: &Palette, role: ActionRole, state: &ActionState) -> Style {
    let tone = match state {
        ActionState::Ready | ActionState::Busy(_) => role.tone(),
        ActionState::Disabled(_) => Tone::Disabled,
    };
    let mut style = button(palette, tone);
    style.min_height = Length::Pixels(ACTION_MIN_HEIGHT_PIXELS);
    style.radius = RADIUS_CONTROL_PIXELS;
    style.padding = Spacing::pad_xy(Spacing::Md, Spacing::Xs);
    style.justify_content = Distribute::Center;
    if !state.is_disabled() {
        style.press_scale = Some(ACTION_PRESS_SCALE);
    }
    if matches!(state, ActionState::Disabled(_)) {
        style.border = Border { width: role.tone().border(palette).width, colour: Colour::CLEAR };
    }
    style
}

/// Resolves the square button style for an [`IconButton`], using inherited-backdrop hover for borderless `Ghost` icons.
fn icon_button_style(palette: &Palette, role: ActionRole, state: &ActionState) -> Style {
    let tone = match state {
        ActionState::Ready | ActionState::Busy(_) => role.tone(),
        ActionState::Disabled(_) => Tone::Disabled,
    };
    let mut style = button(palette, tone);
    style.width = Length::Pixels(ICON_BUTTON_PIXELS);
    style.height = Length::Pixels(ICON_BUTTON_PIXELS);
    style.radius = RADIUS_CONTROL_PIXELS;
    style.padding = Spacing::None.pad_all();
    style.justify_content = Distribute::Center;
    if role == ActionRole::Ghost {
        style.hover_background = None;
        style.press_background = None;
    }
    if matches!(state, ActionState::Disabled(_)) {
        style.border = Border { width: role.tone().border(palette).width, colour: Colour::CLEAR };
    }
    style
}

/// Builds the elevated opaque tooltip box for `tip`.
fn tooltip_box(palette: &Palette, tip: Str) -> Node {
    Element::styled(
        Column,
        Segment::Place(1),
        tooltip_surface(palette),
        vec![Element::styled(Text::new(tip), Segment::Place(0), mono_wrap_small(palette, Ink::Text), Vec::new())],
    )
}

/// Wraps `anchor` in a [`Tooltip`] when `tip` is non-empty, or a plain shrink-wrapped [`Row`] otherwise.
fn maybe_tooltip(palette: &Palette, segment: Segment, style: Style, anchor: Node, tip: Str) -> Node {
    if tip.is_empty() {
        Element::styled(Row, segment, style, vec![anchor])
    } else {
        let popup = tooltip_box(palette, tip);
        Element::styled(Tooltip::new().side(Side::Below).delay(DELAY), segment, style, vec![anchor, popup])
    }
}

/// Semantic labeled action button with built-in [`ActionRole`], [`ActionState`] (`Ready | Busy | Disabled`),
/// layout-stable disabled presentation, and hover tooltip support.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionButton<E> {
    pub palette: Palette,
    pub role: ActionRole,
    pub label: Str,
    pub state: ActionState,
    pub hint: Str,
    pub click: E,
}

impl<E: Event> Raising for ActionButton<E> {
    type Event = E;
}

impl<E: Event> Composite for ActionButton<E> {}

impl<E: Event> Element for ActionButton<E> {
    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        Element::styled(self, segment, wrapped(), children)
    }

    fn styled(self, segment: Segment, style: Style, _children: Vec<Node>) -> Node {
        let Self { palette, role, label, state, hint, click } = self;
        let disabled = state.is_disabled();
        let tone = match state {
            ActionState::Ready | ActionState::Busy(_) => role.tone(),
            ActionState::Disabled(_) => Tone::Disabled,
        };
        let label_ink = tone.label();
        let text = match &state {
            ActionState::Busy(busy_label) if !busy_label.is_empty() => busy_label.clone(),
            ActionState::Ready | ActionState::Busy(_) | ActionState::Disabled(_) => label,
        };
        let tip = match &state {
            ActionState::Ready => hint,
            ActionState::Busy(_) => Str::empty(),
            ActionState::Disabled(reason) => reason.clone(),
        };

        let mut row_children = Vec::with_capacity(2);
        if state.is_busy() {
            row_children.push(Element::styled(
                BusySpinner::new(Icon::Refresh.source()),
                Segment::Place(0),
                busy_slot(&palette, label_ink),
                Vec::new(),
            ));
        }
        row_children.push(Element::styled(
            Text::new(text),
            Segment::Place(1),
            mono_small(&palette, label_ink),
            Vec::new(),
        ));

        let inner = Element::styled(Row, Segment::Place(0), content_row(), row_children);
        let button_node = Element::styled(
            Button { click, disabled },
            Segment::Place(0),
            action_button_style(&palette, role, &state),
            vec![inner],
        );

        maybe_tooltip(&palette, segment, style, button_node, tip)
    }
}

/// Square icon-only action button that requires a hover tooltip `label` (or disabled `reason`) so no icon action is
/// left unlabeled.
#[derive(Debug, Clone, PartialEq)]
pub struct IconButton<E> {
    pub palette: Palette,
    pub role: ActionRole,
    pub icon: Icon,
    pub label: Str,
    pub state: ActionState,
    pub click: E,
}

impl<E: Event> Raising for IconButton<E> {
    type Event = E;
}

impl<E: Event> Composite for IconButton<E> {}

impl<E: Event> Element for IconButton<E> {
    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        Element::styled(self, segment, wrapped(), children)
    }

    fn styled(self, segment: Segment, style: Style, _children: Vec<Node>) -> Node {
        let Self { palette, role, icon, label, state, click } = self;
        let disabled = state.is_disabled();
        let tone = match state {
            ActionState::Ready | ActionState::Busy(_) => role.tone(),
            ActionState::Disabled(_) => Tone::Disabled,
        };
        let ink = tone.label();
        let tip = match &state {
            ActionState::Busy(busy_label) if !busy_label.is_empty() => busy_label.clone(),
            ActionState::Disabled(reason) if !reason.is_empty() => reason.clone(),
            ActionState::Ready | ActionState::Busy(_) | ActionState::Disabled(_) => label,
        };

        let glyph = if state.is_busy() {
            Element::styled(
                BusySpinner::new(Icon::Refresh.source()),
                Segment::Place(0),
                icon_glyph(&palette, ink),
                Vec::new(),
            )
        } else {
            Element::styled(
                icon.svg().fit(PictureFit::Contain),
                Segment::Place(0),
                icon_glyph(&palette, ink),
                Vec::new(),
            )
        };

        let button_node = Element::styled(
            Button { click, disabled },
            Segment::Place(0),
            icon_button_style(&palette, role, &state),
            vec![glyph],
        );

        maybe_tooltip(&palette, segment, style, button_node, tip)
    }
}

#[cfg(test)]
mod tests {
    use super::{ACTION_PRESS_SCALE, ActionRole, ActionState, action_button_style, icon_button_style};
    use crate::controls::Tone;
    use crate::palette::{Palette, Theme};
    use crate::styles::{button, chip, cta_button, menu_item, toned};
    use aethereal_data::text;
    use aethereal_ui::{Motion, Transition};

    #[test]
    fn action_role_and_state_map_to_expected_tones_and_availability() {
        // Catches drifted semantic role tones or inverted ready/busy/disabled predicates.
        assert_eq!(ActionRole::Primary.tone(), Tone::Active);
        assert_eq!(ActionRole::Secondary.tone(), Tone::Neutral);
        assert_eq!(ActionRole::Ghost.tone(), Tone::Ghost);
        assert_eq!(ActionRole::Destructive.tone(), Tone::Danger);
        assert_eq!(ActionRole::default(), ActionRole::Ghost);

        let ready = ActionState::ready();
        assert!(!ready.is_disabled());
        assert!(!ready.is_busy());

        let busy = ActionState::busy(text!("Saving"));
        assert!(busy.is_disabled());
        assert!(busy.is_busy());

        let disabled = ActionState::disabled(text!("Missing required field"));
        assert!(disabled.is_disabled());
        assert!(!disabled.is_busy());

        assert_eq!(ActionState::enabled(true, text!("Unused")), ActionState::Ready);
        assert_eq!(ActionState::enabled(false, text!("Locked")), ActionState::Disabled(text!("Locked")));
    }

    #[test]
    fn lattice_button_styles_bake_fast_transition_and_restrained_press_scale() {
        // Catches dropped hover/press transition curves on shared tones or missing/over-eager press_scale on primary
        // and action buttons (and ensures disabled actions stay static with press_scale = None).
        let palette = Palette::new(Theme::Lichen);
        let fast = Motion::Ease(Transition::fast());
        for tone in [Tone::Neutral, Tone::Active, Tone::Ghost, Tone::Danger, Tone::Chip] {
            assert_eq!(toned(&palette, tone).transition, fast);
            assert_eq!(button(&palette, tone).transition, fast);
            assert_eq!(cta_button(&palette, tone).transition, fast);
            assert_eq!(chip(&palette, tone).transition, fast);
            assert_eq!(menu_item(&palette, tone).transition, fast);
            assert_eq!(cta_button(&palette, tone).press_scale, Some(ACTION_PRESS_SCALE));
        }

        let ready_action = action_button_style(&palette, ActionRole::Primary, &ActionState::Ready);
        assert_eq!(ready_action.transition, fast);
        assert_eq!(ready_action.press_scale, Some(ACTION_PRESS_SCALE));

        let disabled_action =
            action_button_style(&palette, ActionRole::Primary, &ActionState::disabled(text!("Locked")));
        assert_eq!(disabled_action.press_scale, None);

        let ready_icon = icon_button_style(&palette, ActionRole::Ghost, &ActionState::Ready);
        assert_eq!(ready_icon.transition, fast);
        assert_eq!(ready_icon.press_scale, None);
    }
}

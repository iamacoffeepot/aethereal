//! Studio numeric inspector fields: [`NumberField`], [`Vec2Field`], and [`Vec3Field`] (ADR-0060).
//!
//! Each control wraps [`ScrubField`] in restrained Lattice studio chrome (recessed `Surface::Inset` well, hairline
//! `Ink::Divider` border lifting gently on hover, compact `26px` row height, and `Font::Mono` figures) and exposes
//! both live `change` and undo-boundary `commit` hooks. [`Vec2Field`] and [`Vec3Field`] pair each component with subtle
//! `X`/`Y`/`Z` axis accent pips drawn from contrast-checked palette inks (`Ink::Error`, `Ink::Lichen`, `Ink::Link`).

use crate::palette::{Ink, Palette, Surface};
use crate::styles::RADIUS_CONTROL_PIXELS;
use aethereal_math::{Vec2, Vec3};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::__private::{CarryTag, erase_raised};
use aethereal_ui::prelude::*;
use aethereal_ui::{Element, Event, Handed, Node, Raising, Segment, Style};

/// Compact studio inspector row height in logical pixels (well above the 16px hit-target floor).
const FIELD_HEIGHT_PIXELS: f32 = 26.0;

/// Minimum width of a standalone [`NumberField`] in logical pixels.
const NUMBER_MIN_WIDTH_PIXELS: f32 = 64.0;

/// Minimum width of each axis scrubber inside [`Vec2Field`] and [`Vec3Field`] in logical pixels.
const VECTOR_AXIS_MIN_WIDTH_PIXELS: f32 = 56.0;

aethereal_ui::style! {
    scrub_field(p: &Palette, disabled: bool) {
        let fg = if disabled { p.ink(Ink::Dim) } else { p.ink(Ink::Text) };
        let bg = if disabled { p.surface(Surface::Deepest) } else { p.surface(Surface::Inset) };
        let hover_bg = if disabled { None } else { Some(p.surface(Surface::Hover)) };
        let hover_edge = if disabled { None } else { Some(Border { width: 1.0, colour: p.ink(Ink::Faint) }) };
        font: Font::Mono,
        font_size: 12.0,
        colour: fg,
        background: bg,
        hover_background: hover_bg,
        border: border(1.0, p.ink(Ink::Divider)),
        hover_border: hover_edge,
        radius: RADIUS_CONTROL_PIXELS,
        padding: xy(6.0, 3.0),
        height: px(FIELD_HEIGHT_PIXELS),
        min_width: px(NUMBER_MIN_WIDTH_PIXELS),
        grow: 1.0,
        shrink: 1.0,
    }

    axis_scrub_field(p: &Palette, disabled: bool): scrub_field(p, disabled) {
        min_width: px(VECTOR_AXIS_MIN_WIDTH_PIXELS),
        basis: px(0.0),
    }

    vector_row {
        align_items: Alignment::Center,
        gap: xy(4.0, 0.0),
        grow: 1.0,
        shrink: 1.0,
    }
}

/// Themed single-value studio numeric scrubber with live `change(f32)` and optional undo-boundary `commit(f32)`.
#[derive(Debug, Clone, PartialEq)]
pub struct NumberField<E> {
    pub palette: Palette,
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub precision: u8,
    pub prefix: Str,
    pub prefix_colour: Option<Colour>,
    pub suffix: Str,
    pub reset_value: Option<f32>,
    pub disabled: bool,
    pub change: E,
    pub commit: Raises<E>,
}

impl<E: Event> DefaultWith<E> for NumberField<E> {
    fn default_with(event: E) -> Self {
        Self {
            palette: Palette::default(),
            value: 0.0,
            min: f32::NEG_INFINITY,
            max: f32::INFINITY,
            step: 0.1,
            precision: 2,
            prefix: Str::empty(),
            prefix_colour: None,
            suffix: Str::empty(),
            reset_value: None,
            disabled: false,
            change: event,
            commit: Raises::Nothing,
        }
    }
}

impl<E: Event> Raising for NumberField<E> {
    type Event = E;
}

impl<E: Event> Element for NumberField<E> {
    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        self.styled(segment, Style::default(), children)
    }

    fn styled(self, segment: Segment, style: Style, _: Vec<Node>) -> Node {
        let widget = ScrubField {
            value: self.value,
            min: self.min,
            max: self.max,
            step: self.step,
            precision: self.precision,
            prefix: self.prefix,
            prefix_colour: self.prefix_colour,
            suffix: self.suffix,
            reset_value: self.reset_value,
            change: self.change,
            commit: self.commit,
            disabled: self.disabled,
        };
        let resolved = merge_style(scrub_field(&self.palette, self.disabled), &style);
        Node::new(segment, widget, resolved, Vec::new())
    }
}

/// Themed 2-component (`X`, `Y`) studio vector scrubber raising [`Vec2`] on `change` and optional `commit`.
#[derive(Debug, Clone, PartialEq)]
pub struct Vec2Field<E> {
    pub palette: Palette,
    pub value: Vec2,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub precision: u8,
    pub suffix: Str,
    pub reset_value: Option<Vec2>,
    pub disabled: bool,
    pub change: E,
    pub commit: Raises<E>,
}

impl<E: Event> DefaultWith<E> for Vec2Field<E> {
    fn default_with(event: E) -> Self {
        Self {
            palette: Palette::default(),
            value: Vec2::ZERO,
            min: f32::NEG_INFINITY,
            max: f32::INFINITY,
            step: 0.1,
            precision: 2,
            suffix: Str::empty(),
            reset_value: None,
            disabled: false,
            change: event,
            commit: Raises::Nothing,
        }
    }
}

impl<E: Event> Raising for Vec2Field<E> {
    type Event = E;
}

impl<E: Event> Element for Vec2Field<E> {
    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        self.styled(segment, Style::default(), children)
    }

    fn styled(self, segment: Segment, style: Style, _: Vec<Node>) -> Node {
        let events = (self.change, self.commit);
        let x_node = build_axis_node(
            Segment::Place(0),
            AxisConfig {
                palette: &self.palette,
                label: Str::from_static("X"),
                colour: self.palette.ink(Ink::Error),
                value: self.value.x,
                min: self.min,
                max: self.max,
                step: self.step,
                precision: self.precision,
                suffix: self.suffix.clone(),
                reset_value: self.reset_value.map(|v| v.x),
                disabled: self.disabled,
                has_commit: matches!(self.commit, Raises::Event(_)),
                change_tag: CarryTag(0),
                commit_tag: CarryTag(1),
            },
        )
        .relay_self::<E, _, _, _>(&events, &self.value, relay_vec2::<E>);

        let y_node = build_axis_node(
            Segment::Place(1),
            AxisConfig {
                palette: &self.palette,
                label: Str::from_static("Y"),
                colour: self.palette.ink(Ink::Lichen),
                value: self.value.y,
                min: self.min,
                max: self.max,
                step: self.step,
                precision: self.precision,
                suffix: self.suffix,
                reset_value: self.reset_value.map(|v| v.y),
                disabled: self.disabled,
                has_commit: matches!(self.commit, Raises::Event(_)),
                change_tag: CarryTag(2),
                commit_tag: CarryTag(3),
            },
        )
        .relay_self::<E, _, _, _>(&events, &self.value, relay_vec2::<E>);

        let row_style = merge_style(vector_row(), &style);
        Node::new(segment, Row, row_style, vec![x_node, y_node])
    }
}

/// Themed 3-component (`X`, `Y`, `Z`) studio vector scrubber raising [`Vec3`] on `change` and optional `commit`.
#[derive(Debug, Clone, PartialEq)]
pub struct Vec3Field<E> {
    pub palette: Palette,
    pub value: Vec3,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub precision: u8,
    pub suffix: Str,
    pub reset_value: Option<Vec3>,
    pub disabled: bool,
    pub change: E,
    pub commit: Raises<E>,
}

impl<E: Event> DefaultWith<E> for Vec3Field<E> {
    fn default_with(event: E) -> Self {
        Self {
            palette: Palette::default(),
            value: Vec3::ZERO,
            min: f32::NEG_INFINITY,
            max: f32::INFINITY,
            step: 0.1,
            precision: 2,
            suffix: Str::empty(),
            reset_value: None,
            disabled: false,
            change: event,
            commit: Raises::Nothing,
        }
    }
}

impl<E: Event> Raising for Vec3Field<E> {
    type Event = E;
}

impl<E: Event> Element for Vec3Field<E> {
    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        self.styled(segment, Style::default(), children)
    }

    fn styled(self, segment: Segment, style: Style, _: Vec<Node>) -> Node {
        let events = (self.change, self.commit);
        let has_commit = matches!(self.commit, Raises::Event(_));
        let x_node = build_axis_node(
            Segment::Place(0),
            AxisConfig {
                palette: &self.palette,
                label: Str::from_static("X"),
                colour: self.palette.ink(Ink::Error),
                value: self.value.x,
                min: self.min,
                max: self.max,
                step: self.step,
                precision: self.precision,
                suffix: self.suffix.clone(),
                reset_value: self.reset_value.map(|v| v.x),
                disabled: self.disabled,
                has_commit,
                change_tag: CarryTag(0),
                commit_tag: CarryTag(1),
            },
        )
        .relay_self::<E, _, _, _>(&events, &self.value, relay_vec3::<E>);

        let y_node = build_axis_node(
            Segment::Place(1),
            AxisConfig {
                palette: &self.palette,
                label: Str::from_static("Y"),
                colour: self.palette.ink(Ink::Lichen),
                value: self.value.y,
                min: self.min,
                max: self.max,
                step: self.step,
                precision: self.precision,
                suffix: self.suffix.clone(),
                reset_value: self.reset_value.map(|v| v.y),
                disabled: self.disabled,
                has_commit,
                change_tag: CarryTag(2),
                commit_tag: CarryTag(3),
            },
        )
        .relay_self::<E, _, _, _>(&events, &self.value, relay_vec3::<E>);

        let z_node = build_axis_node(
            Segment::Place(2),
            AxisConfig {
                palette: &self.palette,
                label: Str::from_static("Z"),
                colour: self.palette.ink(Ink::Link),
                value: self.value.z,
                min: self.min,
                max: self.max,
                step: self.step,
                precision: self.precision,
                suffix: self.suffix,
                reset_value: self.reset_value.map(|v| v.z),
                disabled: self.disabled,
                has_commit,
                change_tag: CarryTag(4),
                commit_tag: CarryTag(5),
            },
        )
        .relay_self::<E, _, _, _>(&events, &self.value, relay_vec3::<E>);

        let row_style = merge_style(vector_row(), &style);
        Node::new(segment, Row, row_style, vec![x_node, y_node, z_node])
    }
}

struct AxisConfig<'a> {
    palette: &'a Palette,
    label: Str,
    colour: Colour,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    precision: u8,
    suffix: Str,
    reset_value: Option<f32>,
    disabled: bool,
    has_commit: bool,
    change_tag: CarryTag,
    commit_tag: CarryTag,
}

fn build_axis_node(segment: Segment, config: AxisConfig<'_>) -> Node {
    let prefix_colour = if config.disabled {
        config.palette.ink(Ink::Dim)
    } else {
        config.colour
    };
    let commit = if config.has_commit {
        Raises::Event(config.commit_tag)
    } else {
        Raises::Nothing
    };
    let widget = ScrubField {
        value: config.value,
        min: config.min,
        max: config.max,
        step: config.step,
        precision: config.precision,
        prefix: config.label,
        prefix_colour: Some(prefix_colour),
        suffix: config.suffix,
        reset_value: config.reset_value,
        change: config.change_tag,
        commit,
        disabled: config.disabled,
    };
    Node::new(segment, widget, axis_scrub_field(config.palette, config.disabled), Vec::new())
}

#[allow(clippy::trivially_copy_pass_by_ref, reason = "Node::relay_self callback requires &V")]
fn relay_vec2<E: Event>(
    events: &(E, Raises<E>),
    current: &Vec2,
    tagged: Raised<CarryTag>,
) -> Raised<aethereal_ui::Erased> {
    let Raised::Number(tag, component) = tagged else {
        return erase_raised(tagged);
    };
    let (next, is_commit) = match tag.0 {
        0 => (Vec2::new(component, current.y), false),
        1 => (Vec2::new(component, current.y), true),
        2 => (Vec2::new(current.x, component), false),
        3 => (Vec2::new(current.x, component), true),
        _ => return erase_raised(tagged),
    };
    let target = if is_commit {
        match events.1 {
            Raises::Event(commit) => commit,
            Raises::Nothing => return erase_raised(tagged),
        }
    } else {
        events.0
    };
    erase_raised(next.raise(target))
}

fn relay_vec3<E: Event>(
    events: &(E, Raises<E>),
    current: &Vec3,
    tagged: Raised<CarryTag>,
) -> Raised<aethereal_ui::Erased> {
    let Raised::Number(tag, component) = tagged else {
        return erase_raised(tagged);
    };
    let (next, is_commit) = match tag.0 {
        0 => (Vec3::new(component, current.y, current.z), false),
        1 => (Vec3::new(component, current.y, current.z), true),
        2 => (Vec3::new(current.x, component, current.z), false),
        3 => (Vec3::new(current.x, component, current.z), true),
        4 => (Vec3::new(current.x, current.y, component), false),
        5 => (Vec3::new(current.x, current.y, component), true),
        _ => return erase_raised(tagged),
    };
    let target = if is_commit {
        match events.1 {
            Raises::Event(commit) => commit,
            Raises::Nothing => return erase_raised(tagged),
        }
    } else {
        events.0
    };
    erase_raised(next.raise(target))
}

/// Applies caller-supplied layout overrides (`width`, `min_width`, `grow`, `shrink`, `margin`, `align_self`) on top
/// of a control's base style when the caller passes an explicit `style:`.
fn merge_style(base: Style, caller: &Style) -> Style {
    if *caller == Style::default() {
        return base;
    }
    Style {
        width: if caller.width == Length::Auto {
            base.width
        } else {
            caller.width
        },
        height: if caller.height == Length::Auto {
            base.height
        } else {
            caller.height
        },
        min_width: if caller.min_width == Length::Auto {
            base.min_width
        } else {
            caller.min_width
        },
        min_height: if caller.min_height == Length::Auto {
            base.min_height
        } else {
            caller.min_height
        },
        max_width: if caller.max_width == Length::Auto {
            base.max_width
        } else {
            caller.max_width
        },
        max_height: if caller.max_height == Length::Auto {
            base.max_height
        } else {
            caller.max_height
        },
        grow: if caller.grow == 0.0 {
            base.grow
        } else {
            caller.grow
        },
        margin: if caller.margin == Edges::all(Length::Pixels(0.0)) {
            base.margin
        } else {
            caller.margin
        },
        align_self: if caller.align_self == SelfAlign::Auto {
            base.align_self
        } else {
            caller.align_self
        },
        ..base
    }
}

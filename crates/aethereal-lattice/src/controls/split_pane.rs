//! [`SplitPane`]: resizable two-pane horizontal (`Axis::Row`) or vertical (`Axis::Column`) studio layout wrapper
//! (ADR-0060).
//!
//! Callers supply the two pane subtrees as direct children (`SplitPane { ..., first_pane, second_pane }`). Dragging
//! the resize handle adjusts `ratio` live via `change(f32)` (clamped to `[min_ratio, max_ratio]` and optional
//! `min_first_pixels` / `min_second_pixels`) and emits `commit(f32)` once on pointer release. Double-clicking the
//! splitter resets to `default_ratio`, and keyboard focus supports `ArrowLeft`/`ArrowRight` (or `ArrowUp`/`ArrowDown`),
//! `Home`, `End`, and `Enter`.

use super::{Fill, paint};
use crate::palette::{Ink, Palette};
use aethereal_data::Plain;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;
use aethereal_ui::__private::CarryTag;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::ring;
use aethereal_ui::{
    Arrange, Axis, Draws, Element, Event, Hears, Input, Key, KeyCode, Laid, Node, Pointing, Raised, Raises, Raising,
    Segment, Style, Used, Widget,
};
use aethereal_window::{Button, Cursor};
use core::any::TypeId;
use core::mem;

/// Interactive splitter handle thickness in logical pixels (matches `audit.rs` splitter handle criteria).
pub const SPLITTER_THICKNESS_PIXELS: f32 = 6.0;

/// Hairline seam width in logical pixels.
const SEAM_PIXELS: f32 = 1.0;

/// Center grip pill length along the splitter in logical pixels.
const HANDLE_LENGTH_PIXELS: f32 = 28.0;

/// Center grip pill thickness across the splitter in logical pixels.
const HANDLE_THICKNESS_PIXELS: f32 = 2.0;

/// Ratio step applied by arrow keys when the splitter handle has focus.
const KEY_STEP_RATIO: f32 = 0.02;

/// Fine ratio step applied by Shift + arrow keys.
const KEY_FINE_STEP_RATIO: f32 = 0.005;

/// Minimum delta required to emit a ratio change event.
const RATIO_EPSILON: f32 = 1.0e-5;

/// Which pane of a [`SplitPane`], if any, is currently collapsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.lattice.split_collapse")]
pub enum SplitCollapse {
    /// Both panes are shown according to `ratio`.
    #[default]
    None,
    /// The first (left or top) pane is collapsed and hidden; the second pane fills the available space.
    First,
    /// The second (right or bottom) pane is collapsed and hidden; the first pane fills the available space.
    Second,
}

/// Persistent interaction state of a [`SplitterHandle`].
#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
#[kind(name = "aether.lattice.splitter")]
pub struct Splitting {
    pub hovered: bool,
    pub drag: SplitDrag,
}

/// Drag state of a [`SplitterHandle`].
#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
#[kind(name = "aether.lattice.split_drag")]
pub enum SplitDrag {
    #[default]
    Idle,
    Dragging {
        start_pointer_pixels: f32,
        start_ratio: f32,
        usable_pixels: f32,
        last_emitted: f32,
    },
}

const ROW_KEYS: &[&str] = &[
    KeyCode::ArrowLeft.as_str(),
    KeyCode::ArrowRight.as_str(),
    KeyCode::Home.as_str(),
    KeyCode::End.as_str(),
    KeyCode::Enter.as_str(),
    KeyCode::NumpadEnter.as_str(),
];

const COLUMN_KEYS: &[&str] = &[
    KeyCode::ArrowUp.as_str(),
    KeyCode::ArrowDown.as_str(),
    KeyCode::Home.as_str(),
    KeyCode::End.as_str(),
    KeyCode::Enter.as_str(),
    KeyCode::NumpadEnter.as_str(),
];

/// Interactive resize handle placed between the two panes of a [`SplitPane`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitterHandle<E> {
    pub axis: Axis,
    pub ratio: f32,
    pub default_ratio: f32,
    pub min_ratio: f32,
    pub max_ratio: f32,
    pub min_first_pixels: f32,
    pub min_second_pixels: f32,
    pub seam_colour: Colour,
    pub handle_colour: Colour,
    pub hover_colour: Colour,
    pub active_colour: Colour,
    pub disabled: bool,
    pub change: E,
    pub commit: Raises<E>,
}

impl<E: Event> Raising for SplitterHandle<E> {
    type Event = E;
}

impl<E> SplitterHandle<E> {
    fn clamp_ratio(&self, candidate: f32, usable_logical_pixels: f32) -> f32 {
        clamp_split_ratio(
            candidate,
            usable_logical_pixels,
            self.min_ratio,
            self.max_ratio,
            self.min_first_pixels,
            self.min_second_pixels,
        )
    }
}

impl<E: Event> SplitterHandle<E> {
    fn emit_change(&self, ratio: f32, input: &mut Input<'_, '_>) {
        input.raise(Raised::Number(self.change, ratio));
    }

    fn emit_commit(&self, ratio: f32, input: &mut Input<'_, '_>) {
        if let Raises::Event(commit) = self.commit {
            input.raise(Raised::Number(commit, ratio));
        }
    }
}

impl<E: Event> Widget for SplitterHandle<E> {
    type State = Splitting;

    fn carries_tag(&self) -> bool {
        TypeId::of::<E>() == TypeId::of::<CarryTag>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, state: &Splitting, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let rect = laid.rect;
        let scale = laid.scale;
        let seam_thick = (SEAM_PIXELS * scale).max(1.0);
        let handle_len = (HANDLE_LENGTH_PIXELS * scale).round();
        let handle_thick = (HANDLE_THICKNESS_PIXELS * scale).max(1.0).round();

        let (seam_rect, handle_size) = match self.axis {
            Axis::Row => {
                let seam_x = (rect.width() - seam_thick).mul_add(0.5, rect.min.x).round();
                (
                    Rect2::from_origin_size(Vec2::new(seam_x, rect.min.y), Vec2::new(seam_thick, rect.height())),
                    Vec2::new(handle_thick, handle_len.min(rect.height())),
                )
            }
            Axis::Column => {
                let seam_y = (rect.height() - seam_thick).mul_add(0.5, rect.min.y).round();
                (
                    Rect2::from_origin_size(Vec2::new(rect.min.x, seam_y), Vec2::new(rect.width(), seam_thick)),
                    Vec2::new(handle_len.min(rect.width()), handle_thick),
                )
            }
        };

        let center = Vec2::new(
            (rect.width() - handle_size.x).mul_add(0.5, rect.min.x).round(),
            (rect.height() - handle_size.y).mul_add(0.5, rect.min.y).round(),
        );
        let handle_rect = Rect2::from_origin_size(center, handle_size);

        let grip_colour = if self.disabled {
            self.seam_colour
        } else if matches!(state.drag, SplitDrag::Dragging { .. }) {
            self.active_colour
        } else if state.hovered || draws.focus_visible() {
            self.hover_colour
        } else {
            self.handle_colour
        };

        paint(
            draws,
            [Fill { area: seam_rect, colour: self.seam_colour }, Fill { area: handle_rect, colour: grip_colour }],
            laid.clip,
        );
        ring(style, laid, draws);
    }

    fn pointer(&self, _: &Splitting) -> Pointer {
        if self.disabled {
            return Pointer::Blocks(Cursor::Default);
        }
        let cursor = match self.axis {
            Axis::Row => Cursor::EwResize,
            Axis::Column => Cursor::NsResize,
        };
        Pointer::Blocks(cursor)
    }

    fn focusable(&self) -> bool {
        !self.disabled
    }

    fn hears(&self) -> Hears {
        if self.disabled {
            return Hears::Keys(&[]);
        }
        match self.axis {
            Axis::Row => Hears::Keys(ROW_KEYS),
            Axis::Column => Hears::Keys(COLUMN_KEYS),
        }
    }

    fn disabled(&self) -> bool {
        self.disabled
    }

    fn pointed(&self, state: &mut Splitting, pointing: Pointing, input: &mut Input<'_, '_>) {
        if self.disabled {
            *state = Splitting::default();
            return;
        }
        let scale = input.laid().scale.max(0.001);
        let clip_span = self.axis.along(input.laid().clip.size());
        let handle_span = self.axis.along(input.laid().rect.size());
        let usable_logical = ((clip_span - handle_span) / scale).max(1.0);

        match pointing {
            Pointing::Entered => state.hovered = true,
            Pointing::Left => state.hovered = false,
            Pointing::Down { at, button: Button::Main, presses } => {
                if presses >= 2 {
                    state.drag = SplitDrag::Idle;
                    let reset = self.clamp_ratio(self.default_ratio, usable_logical);
                    if (reset - self.ratio).abs() > RATIO_EPSILON {
                        self.emit_change(reset, input);
                    }
                    self.emit_commit(reset, input);
                    return;
                }
                let pointer_logical = self.axis.along(input.screen_logical(at));
                let start_ratio = self.clamp_ratio(self.ratio, usable_logical);
                state.drag = SplitDrag::Dragging {
                    start_pointer_pixels: pointer_logical,
                    start_ratio,
                    usable_pixels: usable_logical,
                    last_emitted: start_ratio,
                };
            }
            Pointing::Moved { at } => {
                if let SplitDrag::Dragging { start_pointer_pixels, start_ratio, usable_pixels, last_emitted } =
                    &mut state.drag
                {
                    let pointer_logical = self.axis.along(input.screen_logical(at));
                    let delta = pointer_logical - *start_pointer_pixels;
                    let next = self.clamp_ratio(*start_ratio + delta / (*usable_pixels).max(1.0), *usable_pixels);
                    if (next - *last_emitted).abs() > RATIO_EPSILON {
                        *last_emitted = next;
                        self.emit_change(next, input);
                    }
                }
            }
            Pointing::Up { button: Button::Main, .. } => {
                if let SplitDrag::Dragging { last_emitted, .. } = mem::take(&mut state.drag) {
                    self.emit_commit(last_emitted, input);
                }
            }
            Pointing::Down { .. } | Pointing::Up { .. } => {}
        }
    }

    fn key(&self, _: &mut Splitting, key: &Key, input: &mut Input<'_, '_>) -> Used {
        if self.disabled {
            return Used::Passed;
        }
        let scale = input.laid().scale.max(0.001);
        let clip_span = self.axis.along(input.laid().clip.size());
        let handle_span = self.axis.along(input.laid().rect.size());
        let usable_logical = ((clip_span - handle_span) / scale).max(1.0);
        let step = if key.held.shift {
            KEY_FINE_STEP_RATIO
        } else {
            KEY_STEP_RATIO
        };
        let target = match (self.axis, key.key_code()) {
            (Axis::Row, Some(KeyCode::ArrowLeft)) | (Axis::Column, Some(KeyCode::ArrowUp)) => self.ratio - step,
            (Axis::Row, Some(KeyCode::ArrowRight)) | (Axis::Column, Some(KeyCode::ArrowDown)) => self.ratio + step,
            (_, Some(KeyCode::Home)) => self.min_ratio,
            (_, Some(KeyCode::End)) => self.max_ratio,
            (_, Some(KeyCode::Enter | KeyCode::NumpadEnter)) => self.default_ratio,
            _ => return Used::Passed,
        };
        let clamped = self.clamp_ratio(target, usable_logical);
        if (clamped - self.ratio).abs() > RATIO_EPSILON {
            self.emit_change(clamped, input);
            self.emit_commit(clamped, input);
        }
        Used::Used
    }
}

aethereal_ui::style! {
    split_container {
        width: fill,
        height: fill,
        grow: 1.0,
        shrink: 1.0,
        overflow: Clip,
    }

    pane_slot(axis: Axis, share: f32, min_pixels: f32) {
        let min_w = match axis { Axis::Row => Length::Pixels(min_pixels), Axis::Column => Length::Pixels(0.0) };
        let min_h = match axis { Axis::Row => Length::Pixels(0.0), Axis::Column => Length::Pixels(min_pixels) };
        let width_val = match axis { Axis::Row => Length::Auto, Axis::Column => Length::Share(1.0) };
        let height_val = match axis { Axis::Row => Length::Share(1.0), Axis::Column => Length::Auto };
        width: width_val,
        height: height_val,
        min_width: min_w,
        min_height: min_h,
        grow: share,
        shrink: 1.0,
        basis: px(0.0),
        overflow: Clip,
    }

    handle_slot(axis: Axis) {
        let width_val = match axis { Axis::Row => Length::Pixels(SPLITTER_THICKNESS_PIXELS), Axis::Column => Length::Share(1.0) };
        let height_val = match axis { Axis::Row => Length::Share(1.0), Axis::Column => Length::Pixels(SPLITTER_THICKNESS_PIXELS) };
        width: width_val,
        height: height_val,
        shrink: 0.0,
    }
}

/// Resizable two-pane layout wrapper accepting `[first_pane, second_pane]` as children.
#[derive(Debug, Clone, PartialEq)]
pub struct SplitPane<E> {
    pub palette: Palette,
    pub axis: Axis,
    pub ratio: f32,
    pub default_ratio: f32,
    pub min_ratio: f32,
    pub max_ratio: f32,
    pub min_first_pixels: f32,
    pub min_second_pixels: f32,
    pub collapsed: SplitCollapse,
    pub disabled: bool,
    pub change: E,
    pub commit: Raises<E>,
}

impl<E: Event> DefaultWith<E> for SplitPane<E> {
    fn default_with(event: E) -> Self {
        Self {
            palette: Palette::default(),
            axis: Axis::Row,
            ratio: 0.5,
            default_ratio: 0.5,
            min_ratio: 0.1,
            max_ratio: 0.9,
            min_first_pixels: 0.0,
            min_second_pixels: 0.0,
            collapsed: SplitCollapse::None,
            disabled: false,
            change: event,
            commit: Raises::Nothing,
        }
    }
}

impl<E: Event> Raising for SplitPane<E> {
    type Event = E;
}

impl<E: Event> Element for SplitPane<E> {
    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        self.styled(segment, Style::default(), children)
    }

    fn styled(self, segment: Segment, style: Style, children: Vec<Node>) -> Node {
        let mut iter = children.into_iter();
        let first_child = iter.next();
        let second_child = iter.next();

        let clamped = clamp_ratio_bounds(self.ratio, self.min_ratio, self.max_ratio);
        let handle = SplitterHandle {
            axis: self.axis,
            ratio: clamped,
            default_ratio: self.default_ratio,
            min_ratio: self.min_ratio,
            max_ratio: self.max_ratio,
            min_first_pixels: self.min_first_pixels,
            min_second_pixels: self.min_second_pixels,
            seam_colour: self.palette.ink(Ink::Divider),
            handle_colour: self.palette.ink(Ink::Faint),
            hover_colour: self.palette.ink(Ink::Dim),
            active_colour: self.palette.ink(Ink::Lichen),
            disabled: self.disabled,
            change: self.change,
            commit: self.commit,
        };

        let mut nodes = Vec::with_capacity(3);
        if self.collapsed != SplitCollapse::First {
            let share = if self.collapsed == SplitCollapse::Second {
                1.0
            } else {
                clamped.max(0.001)
            };
            let min_pixels = self.min_first_pixels.max(0.0);
            let axis = self.axis;
            let first_node = first_child.map_or_else(
                || Node::new(Segment::Place(0), Column, pane_slot(axis, share, min_pixels), Vec::new()),
                |child| child.map_style(|child_style| apply_pane_layout(child_style, axis, share, min_pixels)),
            );
            nodes.push(first_node);
        }

        nodes.push(Node::new(Segment::Place(2), handle, handle_slot(self.axis), Vec::new()));

        if self.collapsed != SplitCollapse::Second {
            let share = if self.collapsed == SplitCollapse::First {
                1.0
            } else {
                (1.0 - clamped).max(0.001)
            };
            let min_pixels = self.min_second_pixels.max(0.0);
            let axis = self.axis;
            let second_node = second_child.map_or_else(
                || Node::new(Segment::Place(1), Column, pane_slot(axis, share, min_pixels), Vec::new()),
                |child| child.map_style(|child_style| apply_pane_layout(child_style, axis, share, min_pixels)),
            );
            nodes.push(second_node);
        }

        let container_style = if style == Style::default() {
            split_container()
        } else {
            Style { overflow: Overflow::Clip, ..style }
        };

        match self.axis {
            Axis::Row => Node::new(segment, Row, container_style, nodes),
            Axis::Column => Node::new(segment, Column, container_style, nodes),
        }
    }
}

/// Applies flex-split pane sizing directly onto a caller-supplied pane node so its [`Segment`] key path stays exact.
fn apply_pane_layout(child_style: Style, axis: Axis, share: f32, min_pixels: f32) -> Style {
    let slot = pane_slot(axis, share, min_pixels);
    Style {
        width: slot.width,
        height: slot.height,
        min_width: if matches!(axis, Axis::Row) && min_pixels > 0.0 {
            slot.min_width
        } else {
            child_style.min_width
        },
        min_height: if matches!(axis, Axis::Column) && min_pixels > 0.0 {
            slot.min_height
        } else {
            child_style.min_height
        },
        grow: slot.grow,
        shrink: slot.shrink,
        basis: slot.basis,
        overflow: Overflow::Clip,
        ..child_style
    }
}

/// Clamps `candidate` to `[min_ratio, max_ratio]` (in `[0.01, 0.99]`).
fn clamp_ratio_bounds(candidate: f32, min_ratio: f32, max_ratio: f32) -> f32 {
    let low = min_ratio.clamp(0.01, 0.99);
    let high = max_ratio.clamp(low, 0.99);
    let clean = if candidate.is_finite() {
        candidate
    } else {
        0.5
    };
    clean.clamp(low, high)
}

/// Clamps `candidate` to both ratio limits and optional minimum pixel floors for each pane.
#[must_use]
pub fn clamp_split_ratio(
    candidate: f32,
    usable_logical_pixels: f32,
    min_ratio: f32,
    max_ratio: f32,
    min_first_pixels: f32,
    min_second_pixels: f32,
) -> f32 {
    let mut low = min_ratio.clamp(0.01, 0.99);
    let mut high = max_ratio.clamp(low, 0.99);
    if usable_logical_pixels.is_finite() && usable_logical_pixels > 0.0 {
        if min_first_pixels > 0.0 {
            low = low.max((min_first_pixels / usable_logical_pixels).clamp(0.01, 0.99));
        }
        if min_second_pixels > 0.0 {
            high = high.min((1.0 - min_second_pixels / usable_logical_pixels).clamp(0.01, 0.99));
        }
        if low > high {
            let mid = (low + high) * 0.5;
            low = mid;
            high = mid;
        }
    }
    let clean = if candidate.is_finite() {
        candidate
    } else {
        0.5
    };
    clean.clamp(low, high)
}

#[cfg(test)]
mod tests {
    use super::clamp_split_ratio;

    #[test]
    fn clamp_split_ratio_respects_both_ratio_bounds_and_pixel_floors() {
        // Catches minimum pixel floors being ignored or inverting when a viewport shrinks below the sum of minimums.
        let clamped_low = clamp_split_ratio(0.05, 1000.0, 0.1, 0.9, 200.0, 200.0);
        assert!((clamped_low - 0.2).abs() < 1e-5);

        let clamped_high = clamp_split_ratio(0.95, 1000.0, 0.1, 0.9, 200.0, 250.0);
        assert!((clamped_high - 0.75).abs() < 1e-5);

        // Tight viewport where min_first + min_second > usable settles deterministically without panicking.
        let tight = clamp_split_ratio(0.5, 300.0, 0.1, 0.9, 200.0, 200.0);
        assert!(tight.is_finite() && (0.01..=0.99).contains(&tight));
    }
}

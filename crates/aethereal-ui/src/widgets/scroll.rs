//! `Scroll`: a box that shows part of what it holds and slides through the rest (ADR-0056: Stock widgets). Its children
//! run one after another along its axis, never shrunk to fit, cut to its content box, and slid to where it stands,
//! which is its own state, kept by its key: an item, by its key, and how far into it its view starts, or its end
//! ([`Stand`]). The library settles it against what it holds as it lays the screen out.
//!
//! The wheel slides it while the pointer is over it or what it holds, unless a scroll within it can still move that
//! way; a pure vertical wheel turn (`delta_x == 0`) falls back to a horizontal scroll when no enclosing vertical
//! scroll takes it. It keeps room along its far side for its bar, where a thumb as long as the share of what it holds it shows
//! slides as it does: a press on the thumb drags it, wherever the pointer goes while the press is held, as the window
//! keeps sending moves to what a press reached (ADR-0055: capture), and a press elsewhere on the bar jumps the thumb's
//! middle there and drags it. With focus, or with a widget within it focused, Page Up and Page Down slide it a box's
//! length, and Home and End to its ends.
//!
//! Its reader selects across what it holds (ADR-0056: Copy and paste): the texts that are selectable wherever they
//! stand, or, as `selects` says, every text, a press on a panel within it starting the selection at the text under the
//! pointer. A drag past its view's edges slides it on, and Control or Command with A selects all it holds, with C
//! copies the selection, while it or a widget within it has focus.
//!
//! Given `items`, it builds only the items that can show, as it declares ([`Widget::WINDOWS`]): its lines are
//! [`Lines::Window`], made by [`Rows`](crate::Rows) as the view asks the screen which items to build, and its bar is
//! by pixel still, each item it does not build counted as long as it was when last laid out, or the mean of those that
//! were.

use super::press::ring;
use crate::fonts::Measuring;
use crate::input::{Hears, Input, Key, KeyCode, Pointing, Used};
use crate::style::{Edges, Style};
use crate::widget::{Arrange, Axis, Draws, Keeps, Laid, Lines, Quad, Sample, Selects, Stand, Widget};
use aethereal_data::Plain;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;
use aethereal_window::{Button, Cursor};

/// The keys that slide a scroll with focus, or around a focused widget, and those that select all it holds and copy the
/// selection.
const HEARS: &[&str] = &[
    KeyCode::PageUp.as_str(),
    KeyCode::PageDown.as_str(),
    KeyCode::Home.as_str(),
    KeyCode::End.as_str(),
    KeyCode::KeyA.as_str(),
    KeyCode::KeyC.as_str(),
];

/// How wide a scroll's painted bar and reserved layout gutter are, in logical pixels.
const BAR: f32 = 8.0;

/// How wide a scroll's clickable and hoverable scrollbar hit strip reaches inward from its far edge, in logical pixels.
const HIT_BAR: f32 = 14.0;

/// How short a scroll's thumb may get, in logical pixels.
const LEAST_THUMB: f32 = 28.0;

/// How strong a scroll's bar is, of its style's colour's alpha.
const TRACK_STRENGTH: f32 = 0.15;

/// How strong a scroll's thumb is, of its style's colour's alpha, at rest, hovered, and while dragged.
const THUMB_STRENGTH: f32 = 0.50;
const HOVER_STRENGTH: f32 = 0.72;
const DRAGGED_STRENGTH: f32 = 0.85;

/// How a [`Scroll`] allocates layout room for and paints its scrollbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scrollbar {
    /// Reserves a fixed gutter along the far edge for the scrollbar so content never sits beneath it.
    #[default]
    Reserve,
    /// Reserves no layout gutter; paints the scrollbar along the far edge only while content overflows.
    Overlay,
    /// Reserves no layout gutter and paints no scrollbar (wheel and keyboard scrolling remain active).
    Hidden,
}

/// What it holds, along `axis`, slid through: its children, or, as `lines` says, the items of a list it built; where it
/// keeps to as what it holds grows, as `keeps` says; and what its reader selects of what it holds, as `selects` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scroll {
    pub axis: Axis,
    pub lines: Lines,
    pub keeps: Keeps,
    pub selects: Selects,
    pub scrollbar: Scrollbar,
}

/// Where a scroll stands among what it holds, and whether a press on its bar drags its thumb.
#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
#[kind(name = "aether.ui.scroll")]
pub struct Scrolling {
    pub stand: Stand,
    pub drag: Drag,
}

/// Whether the pointer hovers or drags a scroll's bar.
#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
pub enum Drag {
    #[default]
    Idle,
    /// The pointer hovers over the scrollbar's widened hit strip.
    Hover,
    /// The thumb is dragged, held `grip` pixels along it from its start.
    Thumb { grip: f32 },
}

/// A scroll down through its children: what markup's `Scroll { .., … }` leaves the rest at, its lines set by `items`.
impl Default for Scroll {
    fn default() -> Self {
        Self::down()
    }
}

impl Scroll {
    /// A scroll down through its children.
    #[must_use]
    pub const fn down() -> Self {
        Self {
            axis: Axis::Column,
            lines: Lines::Whole,
            keeps: Keeps::Offset,
            selects: Selects::Selectables,
            scrollbar: Scrollbar::Reserve,
        }
    }

    /// A scroll across through its children.
    #[must_use]
    pub const fn across() -> Self {
        Self {
            axis: Axis::Row,
            lines: Lines::Whole,
            keeps: Keeps::Offset,
            selects: Selects::Selectables,
            scrollbar: Scrollbar::Reserve,
        }
    }

    /// It, allocating and drawing its scrollbar as `scrollbar` says.
    #[must_use]
    pub fn scrollbar(self, scrollbar: Scrollbar) -> Self {
        Self { scrollbar, ..self }
    }

    /// It, keeping to its end while it stands there.
    #[must_use]
    pub fn keeping_to_end(self) -> Self {
        Self { keeps: Keeps::End, ..self }
    }

    /// It, its children the items of a list its `lines` name.
    #[must_use]
    pub fn list(self, lines: Lines) -> Self {
        Self { lines, ..self }
    }

    /// Its bar, laid at `laid` and styled `style`, with its thumb where the view stands within what it holds.
    fn bar(&self, style: &Style, laid: &Laid) -> Bar {
        let axis = self.axis;
        let borders = style.border_edges();
        let edge = match axis {
            Axis::Column => borders.right.width * laid.scale,
            Axis::Row => borders.bottom.width * laid.scale,
        };
        let room = BAR * laid.scale;
        let hit_room = match axis {
            Axis::Column => (HIT_BAR * laid.scale).min((laid.rect.width() - edge).max(room)),
            Axis::Row => (HIT_BAR * laid.scale).min((laid.rect.height() - edge).max(room)),
        };
        let view = laid.content;
        let (track, hit_track) = match axis {
            Axis::Column => (
                Rect2 {
                    min: Vec2::new(laid.rect.max.x - edge - room, view.min.y),
                    max: Vec2::new(laid.rect.max.x - edge, view.max.y),
                },
                Rect2 {
                    min: Vec2::new(laid.rect.max.x - edge - hit_room, view.min.y),
                    max: Vec2::new(laid.rect.max.x - edge, view.max.y),
                },
            ),
            Axis::Row => (
                Rect2 {
                    min: Vec2::new(view.min.x, laid.rect.max.y - edge - room),
                    max: Vec2::new(view.max.x, laid.rect.max.y - edge),
                },
                Rect2 {
                    min: Vec2::new(view.min.x, laid.rect.max.y - edge - hit_room),
                    max: Vec2::new(view.max.x, laid.rect.max.y - edge),
                },
            ),
        };
        let long = axis.along(track.size());
        let shown = laid.bar.shown.clamp(0.0, 1.0);
        let thumb_length = (long * shown).max(LEAST_THUMB * laid.scale).min(long);
        let slack = long - thumb_length;
        let rest = 1.0 - shown;
        let along = if rest > 0.0 {
            (laid.bar.start / rest).clamp(0.0, 1.0) * slack
        } else {
            0.0
        };
        let start = track.min + axis.vector(along);
        let (thumb_size, hit_thumb) = match axis {
            Axis::Column => (
                Vec2::new(track.width(), thumb_length),
                Rect2 {
                    min: Vec2::new(hit_track.min.x, start.y),
                    max: Vec2::new(hit_track.max.x, start.y + thumb_length),
                },
            ),
            Axis::Row => (
                Vec2::new(thumb_length, track.height()),
                Rect2 {
                    min: Vec2::new(start.x, hit_track.min.y),
                    max: Vec2::new(start.x + thumb_length, hit_track.max.y),
                },
            ),
        };
        let thumb = Rect2::from_origin_size(start, thumb_size);

        Bar { axis, track, hit_track, thumb, hit_thumb, slack, rest }
    }
}

/// A scroll's bar: its painted track and widened hit strip along its far side, its painted and hit thumbs, how far the
/// thumb can move along the track, and the share of what the scroll holds that it does not show.
struct Bar {
    axis: Axis,
    track: Rect2,
    hit_track: Rect2,
    thumb: Rect2,
    hit_thumb: Rect2,
    slack: f32,
    rest: f32,
}

impl Bar {
    /// Where the scroll stands with the thumb's start `start` pixels along the axis, in the coordinates of its track:
    /// that share of what it holds before its view, or its end with the thumb at the track's end.
    fn stand_at(&self, start: f32, stand: Stand) -> Stand {
        let moves = self.slack > 0.0;
        if !moves {
            return stand;
        }
        let along = ((start - self.axis.along(self.track.min)) / self.slack).clamp(0.0, 1.0);
        let ends = along >= 1.0;
        if ends {
            return stand.ended();
        }

        Stand::Share(along * self.rest)
    }
}

impl Widget for Scroll {
    type State = Scrolling;

    const WINDOWS: bool = true;

    fn arrange(&self) -> Arrange {
        Arrange::Scroll(self.axis)
    }

    /// Its bar's width along its far side: the right of a scroll down, the bottom of one across.
    fn room(&self, _: &Style, measuring: &mut Measuring<'_>) -> Edges<f32> {
        if self.scrollbar != Scrollbar::Reserve {
            return Edges::all(0.0);
        }
        let room = BAR * measuring.scale();
        match self.axis {
            Axis::Column => Edges { right: room, ..Edges::all(0.0) },
            Axis::Row => Edges { bottom: room, ..Edges::all(0.0) },
        }
    }

    fn lines(&self) -> &Lines {
        &self.lines
    }

    fn window(self, lines: Lines) -> Self {
        self.list(lines)
    }

    fn keeps(&self) -> Keeps {
        self.keeps
    }

    fn stand(&self, scrolling: &Scrolling) -> Stand {
        scrolling.stand
    }

    fn stand_at(&self, scrolling: &mut Scrolling, stand: Stand) {
        scrolling.stand = stand;
    }

    fn selects(&self) -> Selects {
        self.selects
    }

    /// Its bar, faint, and its thumb over it, while it holds more than it shows; and its focus ring.
    fn draw(&self, scrolling: &Scrolling, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let bar = self.bar(style, laid);
        let shows_bar = self.scrollbar != Scrollbar::Hidden;
        let scrolls = shows_bar && bar.rest > 0.0;
        if scrolls {
            let strength = match scrolling.drag {
                Drag::Idle => THUMB_STRENGTH,
                Drag::Hover => HOVER_STRENGTH,
                Drag::Thumb { .. } => DRAGGED_STRENGTH,
            };
            let faint = Colour { alpha: style.colour.alpha * TRACK_STRENGTH, ..style.colour };
            let strong = Colour { alpha: style.colour.alpha * strength, ..style.colour };
            let round = BAR * laid.scale / 2.0;
            let quad = |rect: Rect2, colour: Colour| Quad {
                rect,
                clip: laid.clip,
                colour,
                border_width: 0.0,
                border_colour: colour,
                radius: round,
                sample: Sample::Solid,
            };
            draws.quad(quad(bar.track, faint));
            draws.quad(quad(bar.thumb, strong));
        }
        if style.background.alpha > 0.0 || style.has_border() {
            ring(style, laid, draws);
        }
    }

    fn pointer(&self, scrolling: &Scrolling) -> Pointer {
        let cursor = match scrolling.drag {
            Drag::Idle => Cursor::Default,
            Drag::Hover => Cursor::Grab,
            Drag::Thumb { .. } => Cursor::Grabbing,
        };

        Pointer::Blocks(cursor)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn hears(&self) -> Hears {
        Hears::Keys(HEARS)
    }

    fn pointed(&self, scrolling: &mut Scrolling, pointing: Pointing, input: &mut Input<'_, '_>) {
        if self.scrollbar == Scrollbar::Hidden {
            scrolling.drag = Drag::Idle;
            return;
        }
        let bar = self.bar(input.style(), input.laid());
        let axis = self.axis;
        let can_drag = bar.rest > 0.0;
        match (pointing, scrolling.drag) {
            (Pointing::Down { at, button: Button::Main, .. }, _) if can_drag && bar.hit_track.contains_point(at) => {
                let on_thumb = bar.hit_thumb.contains_point(at);
                let grip = if on_thumb {
                    axis.along(at - bar.thumb.min)
                } else {
                    axis.along(bar.thumb.size()) / 2.0
                };
                scrolling.drag = Drag::Thumb { grip };
                scrolling.stand = bar.stand_at(axis.along(at) - grip, scrolling.stand);
            }
            (Pointing::Moved { at }, Drag::Thumb { grip }) => {
                scrolling.stand = bar.stand_at(axis.along(at) - grip, scrolling.stand);
            }
            (Pointing::Moved { at }, Drag::Idle | Drag::Hover) => {
                let over_bar = can_drag && bar.hit_track.contains_point(at);
                scrolling.drag = if over_bar {
                    Drag::Hover
                } else {
                    Drag::Idle
                };
            }
            (Pointing::Up { at, button: Button::Main, over }, _) => {
                let over_bar = over && can_drag && bar.hit_track.contains_point(at);
                scrolling.drag = if over_bar {
                    Drag::Hover
                } else {
                    Drag::Idle
                };
            }
            (Pointing::Left, Drag::Hover) => scrolling.drag = Drag::Idle,
            (Pointing::Entered | Pointing::Left | Pointing::Down { .. } | Pointing::Up { .. }, _) => {}
        }
    }

    /// Page Up and Page Down slide it a content box's length back and on, from where its last layout settled it; Home
    /// to its first item and End to its end; and Control or Command with A selects all it holds, with C copies the
    /// selection.
    fn key(&self, scrolling: &mut Scrolling, key: &Key, input: &mut Input<'_, '_>) -> Used {
        let page = self.axis.along(input.laid().content.size());
        scrolling.stand = match key.key_code() {
            Some(KeyCode::PageDown) => scrolling.stand.slid(page),
            Some(KeyCode::PageUp) => scrolling.stand.slid(-page),
            Some(KeyCode::Home) => Stand::Item(0),
            Some(KeyCode::End) => scrolling.stand.ended(),
            _ => return input.selection_key(key),
        };

        Used::Used
    }
}

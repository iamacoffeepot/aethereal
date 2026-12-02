//! [`Paint`], a part (ADR-0056: Parts) that keeps the owner's annotation of the screen: the strokes drawn, those undone
//! and ready to redo, the stroke being drawn, and the tool, colour, and size it draws with; and its toolbar, the tools,
//! the swatches, the sizes, and undo, redo, and clear. Its holder draws the strokes with [`PaintCanvas`](super::PaintCanvas)
//! wherever they belong, and hands each of the canvas's drags to [`Paint::on_draw`].

use super::styles::{paint_strip, row_bar, swatch};
use super::{DrawTool, SIZES, SWATCHES, Stroke};
use crate::colour::{Ink, Palette, Surface};
use crate::widgets::{ChromeButton, RuleV, Tone};
use aethereal_data::Plain;
use aethereal_link::TicketMarkup;
use aethereal_math::Vec2;
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;

/// What a [`Paint`] hands up to its holder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintOut {
    /// The owner picked the navigate tool, so clicks pass through to what is beneath.
    Navigating,
}

/// A drag of [`PaintCanvas`](super::PaintCanvas), read from the command it raises: `d`, `m`, or `u`, then `x,y`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    Down(Vec2),
    Move(Vec2),
    Up(Vec2),
}

impl Drag {
    /// The drag `command` names, if it names one.
    fn parse(command: &str) -> Option<Self> {
        let (kind, coords) = command.split_once(':')?;
        let (x, y) = coords.split_once(',')?;
        let point = Vec2::new(x.parse().ok()?, y.parse().ok()?);
        match kind {
            "d" => Some(Self::Down(point)),
            "m" => Some(Self::Move(point)),
            "u" => Some(Self::Up(point)),
            _ => None,
        }
    }
}

/// One swatch of the toolbar: its index, its colour, and the ink and width of its ring, bolder while it is picked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SwatchItem {
    pub idx: u8,
    pub colour: Colour,
    pub ring: Ink,
    pub ring_width: f32,
}

/// The owner's annotation of the screen and the toolbar that draws it.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.overlay.ticket_paint")]
pub struct Paint {
    open: bool,
    paused: bool,
    colour: u8,
    size_idx: u8,
    tool: DrawTool,
    strokes: Vec<Stroke>,
    redo_stack: Vec<Stroke>,
    preview: Option<Stroke>,
}

impl Default for Paint {
    fn default() -> Self {
        Self {
            open: false,
            paused: false,
            colour: 0,
            size_idx: 1,
            tool: DrawTool::Navigate,
            strokes: Vec::new(),
            redo_stack: Vec::new(),
            preview: None,
        }
    }
}

aethereal_ui::part! { Paint, (palette: Palette) -> PaintOut,
    Row {
        style: paint_strip {
            background: palette.surface(Surface::Deepest),
            border: palette.border(Ink::Divider),
        },
        Row { style: row_bar,
            ChromeButton { palette: palette, tone: Tone::selected_if(self.tool == DrawTool::Navigate), click => self.pick_tool(DrawTool::Navigate), "Nav" }
            ChromeButton { palette: palette, tone: Tone::selected_if(self.tool == DrawTool::Brush), click => self.pick_tool(DrawTool::Brush), "Pen" }
            ChromeButton { palette: palette, tone: Tone::selected_if(self.tool == DrawTool::Box), click => self.pick_tool(DrawTool::Box), "Box" }
            ChromeButton { palette: palette, tone: Tone::selected_if(self.tool == DrawTool::Arrow), click => self.pick_tool(DrawTool::Arrow), "Arrow" }
            RuleV { palette: palette }
            Row { style: row_bar, items: self.swatches() as sw key sw.idx,
                Button { style: swatch { background: sw.colour, border: Border { width: sw.ring_width, colour: palette.ink(sw.ring) } }, click => self.pick_colour(sw.idx) }
            }
            RuleV { palette: palette }
            ChromeButton { palette: palette, tone: Tone::raised_if(self.size_idx == 0), click => || self.size_idx = 0, "S" }
            ChromeButton { palette: palette, tone: Tone::raised_if(self.size_idx == 1), click => || self.size_idx = 1, "M" }
            ChromeButton { palette: palette, tone: Tone::raised_if(self.size_idx == 2), click => || self.size_idx = 2, "L" }
        }
        Row { style: row_bar,
            ChromeButton { palette: palette, tone: Tone::Neutral, click => self.undo(), "Undo" }
            ChromeButton { palette: palette, tone: Tone::Neutral, click => self.redo(), "Redo" }
            ChromeButton { palette: palette, tone: Tone::Muted, click => self.clear(), "Clear" }
        }
    }
}

#[aethereal_ui::events]
impl Paint {
    /// Picks `tool`: what it hands up, when the tool lets clicks through.
    fn pick_tool(&mut self, tool: DrawTool) -> Option<PaintOut> {
        self.tool = tool;

        (tool == DrawTool::Navigate).then_some(PaintOut::Navigating)
    }

    /// Picks the swatch `idx`, taking up the pen if no drawing tool is held.
    fn pick_colour(&mut self, idx: u8) {
        self.colour = idx;
        if self.tool == DrawTool::Navigate {
            self.tool = DrawTool::Brush;
        }
    }

    /// Takes back the last stroke, ready to redo.
    pub fn undo(&mut self) {
        if let Some(stroke) = self.strokes.pop() {
            self.redo_stack.push(stroke);
        }
    }

    /// Draws again the last stroke taken back.
    pub fn redo(&mut self) {
        if let Some(stroke) = self.redo_stack.pop() {
            self.strokes.push(stroke);
        }
    }

    /// Wipes every stroke, those taken back and the one being drawn too.
    pub fn clear(&mut self) {
        self.strokes.clear();
        self.redo_stack.clear();
        self.preview = None;
    }
}

impl Paint {
    /// Follows a drag of the canvas, which `command` names: a press starts a stroke with the tool held, a move extends
    /// it, and a release keeps it, clearing what was taken back. Whether a stroke started.
    pub fn on_draw(&mut self, command: &str) -> bool {
        let width = SIZES[usize::from(self.size_idx).min(SIZES.len() - 1)];
        let colour = self.colour;
        match Drag::parse(command) {
            Some(Drag::Down(at)) => {
                self.preview = match self.tool {
                    DrawTool::Brush => Some(Stroke::Freehand { colour, width, points: vec![at] }),
                    DrawTool::Box => Some(Stroke::Rect { colour, width, start: at, end: at }),
                    DrawTool::Arrow => Some(Stroke::Arrow { colour, width, start: at, end: at }),
                    DrawTool::Navigate => None,
                };

                true
            }
            Some(Drag::Move(at)) => {
                if let Some(stroke) = &mut self.preview {
                    extend(stroke, at);
                }

                false
            }
            Some(Drag::Up(at)) => {
                if let Some(mut stroke) = self.preview.take() {
                    extend(&mut stroke, at);
                    self.strokes.push(stroke);
                    self.redo_stack.clear();
                }

                false
            }
            None => false,
        }
    }

    /// Opens or closes the toolbar, taking up the pen as it opens with no drawing tool held, and putting it down as it
    /// closes with nothing drawn and nothing frozen.
    pub fn toggle_open(&mut self) {
        self.open = !self.open;
        let idle = self.strokes.is_empty() && !self.paused;
        if self.open && self.tool == DrawTool::Navigate {
            self.tool = DrawTool::Brush;
        } else if !self.open && idle {
            self.tool = DrawTool::Navigate;
        }
    }

    /// Paints over a frozen frame: the toolbar open, the pen taken up if no drawing tool is held.
    pub fn freeze(&mut self) {
        self.paused = true;
        self.open = true;
        if self.tool == DrawTool::Navigate {
            self.tool = DrawTool::Brush;
        }
    }

    /// Lets go of the frozen frame, keeping the tool held: as a move does, which drops the frame.
    pub const fn thaw(&mut self) {
        self.paused = false;
    }

    /// Lets go of the frozen frame and puts the tool down.
    pub const fn unfreeze(&mut self) {
        self.paused = false;
        self.tool = DrawTool::Navigate;
    }

    /// Puts down the drawing tool held: whether one was.
    pub fn put_down(&mut self) -> bool {
        let held = self.tool.paints();
        self.tool = DrawTool::Navigate;

        held
    }

    /// Starts afresh, as a ticket is filed: nothing drawn, nothing frozen, the toolbar closed, and the tool down.
    pub fn reset(&mut self) {
        self.clear();
        self.paused = false;
        self.open = false;
        self.tool = DrawTool::Navigate;
    }

    /// Whether a drawing tool is held, so the canvas takes the pointer.
    #[must_use]
    pub const fn paints(&self) -> bool {
        self.tool.paints()
    }

    /// Whether it paints over a frozen frame.
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    /// Whether anything is drawn.
    #[must_use]
    pub const fn has_strokes(&self) -> bool {
        !self.strokes.is_empty()
    }

    /// The strokes drawn, for the canvas that draws them.
    #[must_use]
    pub fn strokes(&self) -> Vec<Stroke> {
        self.strokes.clone()
    }

    /// The stroke being drawn, if one is, for the canvas that draws it.
    #[must_use]
    pub fn preview(&self) -> Option<Stroke> {
        self.preview.clone()
    }

    /// Whether its toolbar shows: open, or holding a drawing or a frozen frame that the owner would lose sight of.
    #[must_use]
    pub const fn shows_strip(&self) -> bool {
        self.open || self.has_strokes() || self.paused
    }

    /// The label of the button that opens its toolbar, counting the strokes drawn.
    #[must_use]
    pub fn toggle_label(&self) -> String {
        match self.strokes.len() {
            0 => String::from("Paint"),
            count => format!("Paint ({count})"),
        }
    }

    /// The strokes as markup, normalized to a screen of `logical_width` by `logical_height`.
    #[must_use]
    pub fn markup(&self, logical_width: f32, logical_height: f32) -> Vec<TicketMarkup> {
        self.strokes.iter().filter_map(|stroke| stroke.to_markup(logical_width, logical_height)).collect()
    }

    /// The swatches the strokes use, each once, in the order first drawn.
    #[must_use]
    pub fn active_color_indices(&self) -> Vec<u8> {
        let mut found = Vec::new();
        for idx in self.strokes.iter().map(Stroke::colour_idx) {
            if usize::from(idx) < SWATCHES.len() && !found.contains(&idx) {
                found.push(idx);
            }
        }

        found
    }

    /// Whether the strokes use two swatches or more, so each wants a note of what it marks.
    #[must_use]
    pub fn has_multi_color_strokes(&self) -> bool {
        self.active_color_indices().len() >= 2
    }

    /// The swatches that want a note of what they mark, in the order first drawn: those the strokes use, when they
    /// use two or more, and none otherwise.
    #[must_use]
    pub fn noted_colours(&self) -> Vec<u8> {
        let active = self.active_color_indices();
        if active.len() < 2 {
            return Vec::new();
        }

        active
    }

    /// The swatches of its toolbar, the picked one ringed in the text ink.
    fn swatches(&self) -> Vec<SwatchItem> {
        (0..)
            .zip(SWATCHES)
            .map(|(idx, colour)| {
                let (ring, ring_width) = if self.colour == idx {
                    (Ink::Text, 2.0)
                } else {
                    (Ink::Divider, 1.0)
                };

                SwatchItem { idx, colour, ring, ring_width }
            })
            .collect()
    }
}

/// Moves `stroke`'s far end to `at`, or adds `at` to a freehand one.
fn extend(stroke: &mut Stroke, at: Vec2) {
    match stroke {
        Stroke::Freehand { points, .. } => points.push(at),
        Stroke::Rect { end, .. } | Stroke::Arrow { end, .. } => *end = at,
    }
}

#[cfg(test)]
mod tests {
    use super::{DrawTool, Paint, PaintOut};

    fn drawn(paint: &mut Paint, commands: &[&str]) {
        for command in commands {
            paint.on_draw(command);
        }
    }

    #[test]
    fn a_drag_keeps_one_stroke_and_drops_what_was_undone() {
        // Catches a release that keeps no stroke, keeps the preview, or leaves a redo that would replay a stale one.
        let mut paint = Paint::default();
        paint.toggle_open();
        drawn(&mut paint, &["d:1,1", "m:2,2", "u:3,3"]);
        drawn(&mut paint, &["d:5,5", "u:6,6"]);
        paint.undo();
        drawn(&mut paint, &["d:7,7", "u:8,8"]);
        paint.redo();

        assert_eq!(paint.strokes().len(), 2);
        assert!(paint.preview().is_none());
    }

    #[test]
    fn a_malformed_command_draws_nothing() {
        // Catches a parse that starts a stroke from a command with no point.
        let mut paint = Paint { tool: DrawTool::Brush, ..Paint::default() };

        assert!(!paint.on_draw("d:1"));
        assert!(!paint.on_draw("x:1,1"));
        assert!(paint.on_draw("d:1,1"));
    }

    #[test]
    fn colour_indices_are_listed_once_in_drawn_order() {
        // Catches a list that repeats a swatch or sorts it, which would reorder the owner's colour notes.
        let mut paint = Paint { tool: DrawTool::Box, ..Paint::default() };
        for colour in [3, 1, 3] {
            paint.pick_colour(colour);
            drawn(&mut paint, &["d:1,1", "u:2,2"]);
        }

        assert_eq!(paint.active_color_indices(), [3, 1]);
        assert!(paint.has_multi_color_strokes());
    }

    #[test]
    fn closing_the_toolbar_keeps_the_pen_while_something_is_drawn() {
        // Catches a close that drops the pen under a drawing the owner is still annotating.
        let mut paint = Paint::default();
        paint.toggle_open();
        drawn(&mut paint, &["d:1,1", "u:2,2"]);
        paint.toggle_open();

        assert!(paint.paints());
        assert_eq!(paint.pick_tool(DrawTool::Navigate), Some(PaintOut::Navigating));
        assert!(!paint.paints());
    }
}

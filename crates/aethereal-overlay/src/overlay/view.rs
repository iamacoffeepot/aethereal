//! The overlay's screen (ADR-0053: The three stops; ADR-0056): its view in markup, its styles, and what its view reads
//! of it. The band is a stack of a tint, which the pointer passes through to the program beneath, and two columns: on
//! the left, the frame chart, the GPU's graph, and the lines' rows, each the overlay's own primitive, each with its
//! gutter of text beside it and its figures beneath; a line between them; and on the right, the memory meters, a row
//! each of a graph and its gutter. The console, beneath the band, is a scroll of the scrollback's rows, which builds
//! only the rows it shows and keeps to its newest, and the prompt's strip: the prompt, the line's text input with the
//! completion of the word before its caret shown ahead of it, and what is running at its right end. Its panels fill
//! their boxes, so the console blocks the pointer from the program beneath, and the wheel over it scrolls it. The band
//! is a see-through HUD over the scene and the console a sheet laid over it: the console's panels are nearly opaque,
//! and the grip, a seam whose shadow the sheet casts on the band, parts the two, so the band's graphs never read as the
//! console's text. Every colour is a role of the overlay's palette, tinted by its theme (`colour`): each panel of the
//! console is a surface of the ladder, the sheet a step lighter than the band for the scrollback, raised again for the
//! owner's lines, and inset for the prompt and the grip; and every rule is the one divider ink.
//!
//! ```text
//! Column (the window)
//! ├─ Stack, at the band and the console's stops: Tint (the band's panel), Row:
//! │  ├─ Column (60%): Row (FrameChart, gutter), figures, rule, Row (GpuGraph, gutter), figures, rule, Row (LineRows, gutter)
//! │  ├─ Tint (the line between the columns)
//! │  └─ Column: a Row (MeterGraph, gutter) for each meter
//! └─ Column, at the console's stop (a third of the window): Grip (the seam), Scroll (the rows), rule, Row (! line…,
//!    running)
//! ```

use super::Overlay;
use crate::chart::{ChartShown, FrameChart};
use crate::console::{MARK, Piece, Row as PrintedRow, Shade};
use crate::gpu::{self, GpuGraph, GpuShown, GpuTiming, GraphTop};
use crate::layout::{
    DIVIDER_PIXELS, GAP_PIXELS, GRIP_PIXELS, LEFT_SHARE, Layout, METER_INSET_PIXELS, PADDING_PIXELS, SECTION_PIXELS,
    STRIP_PADDING_PIXELS, TEXT_PIXELS, WORD_GAP_PIXELS,
};
use crate::lines::{LineRows, LinesShown};
use crate::meters::{self, Meter, MeterDrawn, MeterGraph};
use crate::widgets::{Hint, runs_of};
use aethereal_lattice::controls::{Grip, Tint};
use aethereal_lattice::palette::{Ink, Palette, Surface};
use aethereal_render::text::{Colour, Font, Run};
use aethereal_ui::Axis;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::{Flow, Rich};

/// `left`, `right`, `top`, and `bottom` logical pixels of padding.
fn padded(left: f32, right: f32, top: f32, bottom: f32) -> Edges<Space> {
    Edges {
        left: Space::Pixels(left),
        right: Space::Pixels(right),
        top: Space::Pixels(top),
        bottom: Space::Pixels(bottom),
    }
}

/// `top` and `bottom` logical pixels of margin, and none either side.
fn spaced(top: f32, bottom: f32) -> Edges<Length> {
    Edges {
        left: Length::Pixels(0.0),
        right: Length::Pixels(0.0),
        top: Length::Pixels(top),
        bottom: Length::Pixels(bottom),
    }
}

/// The most lines the console's line grows to as it is typed, past which it slides through them: Enter runs it, and
/// Shift-Enter breaks it.
const PROMPT_LINES: u32 = 6;

/// How opaque the grip's handle is drawn, dim: a mark that says the seam is taken hold of, quieter than the text.
const HANDLE_OPACITY: f32 = 0.35;

/// The padding inside a scrollback's row: either side of one of the owner's lines, so its text stands clear of its
/// shade's edge, and none around any other. A line the owner entered is printed as one row for each of its lines, so
/// none is padded above or below, which would part its rows.
fn sides(row: &Shown<'_>) -> Edges<Space> {
    match row.shade() {
        Shade::Raised => padded(GAP_PIXELS, GAP_PIXELS, 0.0, 0.0),
        Shade::Sheet => padded(0.0, 0.0, 0.0, 0.0),
    }
}

aethereal_ui::style! {
    /// The window, which the overlay's root fills, drawing nothing, so the pointer passes through it.
    pub whole { width: Length::Share(1.0), height: Length::Share(1.0) }
    /// The overlay's text: IBM Plex Mono at the band's size. Its colour is the palette's, set where it is used.
    pub mono { font: Font::Mono, font_size: TEXT_PIXELS }
    /// The band's two columns, its padding above and below them.
    pub band { padding: padded(0.0, 0.0, PADDING_PIXELS, PADDING_PIXELS) }
    /// The left column: the window's share, inside its padding.
    pub left { width: Length::Share(LEFT_SHARE), padding: padded(PADDING_PIXELS, PADDING_PIXELS, 0.0, 0.0) }
    /// The right column: the rest of the window, inside its padding.
    pub right { grow: 1.0, padding: padded(PADDING_PIXELS, PADDING_PIXELS, 0.0, 0.0) }
    /// A graph of the left column: as wide as its row leaves it beside its gutter.
    pub graph { grow: 1.0 }
    /// The gutter beside a graph of the left column: as wide as its lines, each as many characters as every gutter's,
    /// a section's space after the graph.
    pub gutter { shrink: 0.0, padding: padded(SECTION_PIXELS, 0.0, 0.0, 0.0) }
    /// A line of figures beneath a graph, a gap beneath it.
    pub figures: mono { margin: spaced(GAP_PIXELS, 0.0) }
    /// The band's panel, so the program shows behind it.
    pub band_panel {}
    /// The line between two sections of the left column, centred in the section's space between them.
    pub rule_across {
        height: Length::Pixels(DIVIDER_PIXELS),
        margin: spaced(SECTION_PIXELS / 2.0, SECTION_PIXELS / 2.0 - DIVIDER_PIXELS),
    }
    /// The line between the band's two columns.
    pub rule_down { width: Length::Pixels(DIVIDER_PIXELS), shrink: 0.0 }
    /// A meter's row: a share of the right column's height, its line of text centred down it.
    pub meter_row { grow: 1.0, align_items: Alignment::Center }
    /// A meter's graph or bar: across the right column to its gutter, inset from its row's top and foot.
    pub meter_graph {
        grow: 1.0,
        align_self: SelfAlign::Own(Alignment::Stretch),
        margin: spaced(METER_INSET_PIXELS, METER_INSET_PIXELS),
    }
    /// A meter's gutter: as wide as its line, as many characters as every gutter's, a word's space after the graph.
    pub meter_gutter: mono { shrink: 0.0, padding: padded(WORD_GAP_PIXELS, 0.0, 0.0, 0.0) }
    /// The console's panel, beneath the band: its height is the overlay's, set by dragging its grip.
    pub console {}
    /// The seam between the band and the console, a grip a few pixels tall for dragging over its whole width: an inset
    /// well under the shadow the console's sheet casts on the band, with a short dim handle centred in it to say it is
    /// taken hold of.
    pub grip { height: Length::Pixels(GRIP_PIXELS) }
    /// The scrollback: the rest of the console above the prompt's strip, on the sheet, a step lighter than the band, its
    /// rows inside its padding and its bar, dim, at its right edge, as a selection across its rows is drawn.
    pub scrollback { grow: 1.0, padding: padded(PADDING_PIXELS, PADDING_PIXELS, PADDING_PIXELS, GAP_PIXELS) }
    /// One row of the scrollback, across it: on the sheet, or the raised band of a line the owner entered.
    pub printed_row { width: Length::Share(1.0) }
    /// A line of the scrollback, which its reader can select and copy: the mono face, as its runs carry their own
    /// colours, and its selection is drawn in its scroll's.
    pub said: mono {}
    /// The line between the scrollback and the prompt's strip.
    pub prompt_rule { height: Length::Pixels(DIVIDER_PIXELS) }
    /// The prompt's strip: a line of text tall inside its padding, an inset well a step darker than the band.
    pub prompt_strip {
        padding: padded(PADDING_PIXELS, PADDING_PIXELS, STRIP_PADDING_PIXELS, STRIP_PADDING_PIXELS),
        align_items: Alignment::Center,
    }
    /// The line typed.
    pub typed: mono {}
    /// The prompt before the line, a word's space after it, as a text measures no space at its end.
    pub sign: typed { padding: padded(0.0, WORD_GAP_PIXELS, 0.0, 0.0) }
    /// The line, as wide as the strip leaves it.
    pub line { grow: 1.0 }
}

aethereal_ui::view! { Overlay, ui,
    Column { style: whole,
        Stack { show: self.shows_band(),
            Tint { style: band_panel { colour: self.surface(Surface::Band) } }
            Row { style: band,
                Column { style: left,
                    Row {
                        FrameChart { name: chart, style: graph, shown: self.chart(), tall: self.chart_tall(), palette: self.colours() }
                        Column { style: gutter,
                            Rich { .., style: mono, runs: self.median_runs(), flow: Flow::Unbroken }
                            Rich { .., style: mono, runs: self.alerts_runs(), flow: Flow::Unbroken }
                        }
                    }
                    Rich { .., style: figures, runs: self.figures_runs(), flow: Flow::Unbroken }
                    Tint { style: rule_across { colour: self.ink(Ink::Divider) } }
                    Row { show: self.gpu_timed(),
                        GpuGraph { style: graph, shown: self.gpu_graph(), tall: self.gpu_tall(), palette: self.colours() }
                        Column { style: gutter,
                            Rich { .., style: mono, runs: self.gpu_top_runs(), flow: Flow::Unbroken }
                        }
                    }
                    Rich { .., style: figures, runs: self.gpu_figures_runs(), flow: Flow::Unbroken }
                    Tint { style: rule_across { colour: self.ink(Ink::Divider) } }
                    Row {
                        LineRows { style: graph, shown: self.line_rows(), palette: self.colours() }
                        Column { style: gutter,
                            Rich { .., style: mono, runs: self.lines_runs(), flow: Flow::Unbroken }
                        }
                    }
                }
                Tint { style: rule_down { colour: self.ink(Ink::Divider) } }
                Column { style: right, items: self.meters() as meter key meter.number,
                    Row { style: meter_row,
                        MeterGraph { name: meter_graph, style: meter_graph, drawn: meter.drawn, palette: self.colours() }
                        Rich { .., style: meter_gutter, runs: meter.runs, flow: Flow::Unbroken }
                    }
                }
            }
        }
        Column { style: console { height: Length::Share(self.console_share) }, show: self.shows_console(),
            Grip {
                style: grip { background: self.surface(Surface::Inset), colour: self.faded(Ink::Dim, HANDLE_OPACITY) },
                axis: Axis::Column,
                change => self.resize(),
            }
            Scroll { ..,
                name: scrollback,
                style: scrollback { background: self.surface(Surface::Sheet), colour: self.selection() },
                keeps: Keeps::End,
                items: self.rows() as row key row.number(),
                Column { style: printed_row { background: self.printed_shade(row), padding: sides(row) },
                    Selectable { name: printed, style: said, runs: self.printed_runs(row) }
                }
            }
            Tint { style: prompt_rule { colour: self.ink(Ink::Divider) } }
            Row { style: prompt_strip { background: self.surface(Surface::Inset) },
                Text { name: sign, style: sign { colour: self.ink(Ink::Input) }, "{MARK}" }
                Stack { style: line,
                    TextInput {
                        name: prompt,
                        style: typed { colour: self.ink(Ink::Input) },
                        text: self.line(),
                        most_lines: PROMPT_LINES,
                        enter: Enter::Submits,
                        change => self.edit(),
                        submit => self.enter(),
                        blur: Raises::Nothing,
                    }
                    Hint { style: mono, runs: self.hint_runs() }
                }
                Rich { .., style: mono, runs: self.running_runs(), flow: Flow::Unbroken }
            }
        }
    }
}

/// A row of the scrollback as its scroll shows it: one printed, or a blank one above the first while the rows printed
/// do not fill the view, so the newest stands just above the prompt.
pub enum Shown<'console> {
    Printed(&'console PrintedRow),
    Blank(u64),
}

impl Shown<'_> {
    /// What tells it from the other rows: a row's number, or, for a blank one, a number counted down from the most.
    pub const fn number(&self) -> u64 {
        match self {
            Self::Printed(row) => row.number,
            Self::Blank(number) => *number,
        }
    }

    /// Its runs, in `palette`.
    pub fn runs(&self, palette: &Palette) -> Vec<Run> {
        match self {
            Self::Printed(row) => runs_of(palette, row.pieces.iter().cloned()),
            Self::Blank(_) => runs_of(palette, Vec::new()),
        }
    }

    /// What it is drawn on: a blank one on the sheet.
    pub const fn shade(&self) -> Shade {
        match self {
            Self::Printed(row) => row.shade,
            Self::Blank(_) => Shade::Sheet,
        }
    }
}

/// A meter's row as the right column shows it: the meter, its graph or bar, and its line of text.
pub struct MeterRow {
    pub number: u8,
    pub drawn: MeterDrawn,
    pub runs: Vec<Run>,
}

impl Overlay {
    /// The overlay as the window is now.
    fn layout(&self) -> Layout {
        Layout::of(self.ui.viewport())
    }

    /// The colours the overlay draws in.
    const fn palette(&self) -> &Palette {
        &self.palette
    }

    /// The colours the overlay draws in, as a widget of the band is handed them.
    const fn colours(&self) -> Palette {
        self.palette
    }

    /// `surface` in the overlay's palette, at its opacity.
    pub(super) const fn surface(&self, surface: Surface) -> Colour {
        self.palette().surface(surface)
    }

    /// `ink` in the overlay's palette, opaque.
    pub(super) const fn ink(&self, ink: Ink) -> Colour {
        self.palette().ink(ink)
    }

    /// `ink` in the overlay's palette, at `alpha`.
    pub(super) const fn faded(&self, ink: Ink, alpha: f32) -> Colour {
        self.palette().faded(ink, alpha)
    }

    /// What a row drawn on `shade` is filled with: nothing on the sheet, which its panel draws, and the raised surface
    /// for the owner's lines.
    const fn shaded(&self, shade: Shade) -> Colour {
        match shade {
            Shade::Sheet => Colour::CLEAR,
            Shade::Raised => self.palette().surface(Surface::Raised),
        }
    }

    /// What the scrollback's row `row` is filled with.
    pub(super) const fn printed_shade(&self, row: &Shown<'_>) -> Colour {
        self.shaded(row.shade())
    }

    /// The scrollback's row `row`'s runs.
    pub(super) fn printed_runs(&self, row: &Shown<'_>) -> Vec<Run> {
        row.runs(self.palette())
    }

    /// The colour a selection in the console's text is drawn in, before the library fades it beneath the text.
    pub(super) const fn selection(&self) -> Colour {
        self.palette().selection()
    }

    /// `pieces` as a text's runs, each in its ink of the overlay's palette.
    fn painted(&self, pieces: impl IntoIterator<Item = Piece>) -> Vec<Run> {
        runs_of(self.palette(), pieces)
    }

    /// Whether the band shows: at the band's stop and the console's.
    pub(super) const fn shows_band(&self) -> bool {
        self.stop.draws()
    }

    /// Whether the console shows.
    pub(super) const fn shows_console(&self) -> bool {
        self.stop.console()
    }

    /// How tall the frame chart stands on the window now.
    pub(super) fn chart_tall(&self) -> f32 {
        self.layout().chart_pixels_tall()
    }

    /// How tall the GPU's graph stands on the window now.
    pub(super) fn gpu_tall(&self) -> f32 {
        self.layout().gpu_pixels_tall()
    }

    /// What the frame chart shows: its columns as last cut, where they stand, the budget, and the marks.
    pub(super) fn chart(&self) -> ChartShown {
        let count = self.columns.chart;

        ChartShown {
            columns: self.frames.columns().collect(),
            slide: self.frames.slide(count),
            budget: self.budget,
            marks: self.marks.times().collect(),
        }
    }

    /// The gutter's line beside the frame chart: its median.
    pub(super) fn median_runs(&self) -> Vec<Run> {
        self.painted(self.figures.gutter_pieces())
    }

    /// The gutter's line beneath the median: the warnings and errors since the console was last opened.
    pub(super) fn alerts_runs(&self) -> Vec<Run> {
        self.painted(self.alerts.pieces())
    }

    /// The figures beneath the frame chart.
    pub(super) fn figures_runs(&self) -> Vec<Run> {
        self.painted(self.figures.pieces())
    }

    /// Whether the device times the GPU's passes, so its graph and figures show.
    pub(super) const fn gpu_timed(&self) -> bool {
        matches!(self.gpu, GpuTiming::Timed(_))
    }

    /// What the GPU's graph shows: its columns as last cut, where they stand, and the budget.
    pub(super) fn gpu_graph(&self) -> GpuShown {
        let count = self.columns.chart;
        let columns = match &self.gpu {
            GpuTiming::Timed(times) => times.columns().collect(),
            GpuTiming::Unsupported => Vec::new(),
        };

        GpuShown { columns, slide: self.frames.slide(count), budget: self.budget }
    }

    /// The gutter's line beside the GPU's graph: the top it is drawn to.
    pub(super) fn gpu_top_runs(&self) -> Vec<Run> {
        self.painted(GraphTop::of(self.gpu_graph().columns).pieces())
    }

    /// The figures beneath the GPU's graph, or in its place that the device has no timestamps.
    pub(super) fn gpu_figures_runs(&self) -> Vec<Run> {
        let pieces = match self.gpu {
            GpuTiming::Timed(_) => self.gpu_figures.pieces(),
            GpuTiming::Unsupported => gpu::unsupported(),
        };

        self.painted(pieces)
    }

    /// What the lines' rows show: their columns as last cut, and where they stand.
    pub(super) fn line_rows(&self) -> LinesShown {
        let count = self.columns.chart;

        LinesShown { columns: self.lines.columns().collect(), slide: self.frames.slide(count) }
    }

    /// The gutter's lines beside the lines' rows: each label and its newest value.
    pub(super) fn lines_runs(&self) -> Vec<Run> {
        self.painted(self.lines.pieces())
    }

    /// Each meter's row: its graph or bar as last cut, and its line of text.
    pub(super) fn meters(&self) -> Vec<MeterRow> {
        let count = self.columns.meters;
        let slide = self.frames.slide(count);
        let gpu_bytes = self.histories.gpu_shown();

        Meter::ALL
            .into_iter()
            .map(|meter| MeterRow {
                number: meter.index(),
                drawn: meters::drawn(meter, &self.memory, &self.histories, slide, count),
                runs: self.painted(self.memory.row_pieces(meter, gpu_bytes)),
            })
            .collect()
    }

    /// The scrollback's rows, oldest first, after as many blank ones as the view has lines the printed rows do not
    /// fill: so few printed rows stand at the view's foot, just above the prompt, as the scroll keeps to its end.
    pub(super) fn rows(&self) -> Vec<Shown<'_>> {
        let printed = self.console.rows();
        let blank = self.scrollback_lines().saturating_sub(printed.len());
        let blanks = (0..blank).rev().map(|back| Shown::Blank(u64::MAX - u64::try_from(back).unwrap_or(u64::MAX)));

        blanks.chain(printed.map(Shown::Printed)).collect()
    }

    /// How many lines of the console's text the scrollback's view holds: its content box's height, as the screen last
    /// laid it out, over the height of the prompt's mark, one line of the same text, laid out with it. A row that wraps
    /// takes more than a line, so the blank rows then overfill the view by as much, which the scroll, kept to its end,
    /// shows nothing of. Before both are laid out, as the console first opens, as many as the window has pixels down,
    /// more than any view of it holds, so the newest row stands at the view's foot from the first frame; after a resize
    /// or a drag of the grip, the view's height before it, a frame behind.
    fn scrollback_lines(&self) -> usize {
        let view = self.ui.laid(&OverlayNode::Scrollback.path()).map(|laid| laid.content.height());
        let line = self.ui.laid(&OverlayNode::Sign.path()).map(|laid| laid.content.height());
        let fit = match (view, line) {
            (Some(view), Some(line)) if line > 0.0 => (view / line).floor(),
            _ => self.ui.viewport().size.y,
        };
        // A count of lines down a window is some thousands at most, which a usize holds; a negative room fits none.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let lines = fit.max(0.0) as usize;

        lines
    }

    /// The line as typed.
    pub(super) fn line(&self) -> String {
        String::from(self.console.line())
    }

    /// Where the line's caret stands, a byte offset into it: at its end while its text input has not edited the line
    /// as it stands, as a line recalled or completed puts it there.
    pub(super) fn caret(&self) -> usize {
        let editing = self.ui.table().state::<TextInput<OverlayEvent>>(&OverlayNode::Prompt.path());

        editing.unwrap_or_default().caret_in(self.console.line())
    }

    /// The completion of the word before the caret, faint, set after the line as typed, which is drawn clear, so the
    /// completion stands just ahead of the line in the mono face: none once the line is broken onto a second line; and
    /// the hint draws itself only where it fits its box on one line ([`Hint`]), so never where the text input wraps the
    /// line and the hint would not.
    pub(super) fn hint_runs(&self) -> Vec<Run> {
        let ahead = self.console.completion_ahead(self.caret());
        let broken = self.console.line().contains('\n');
        let hidden = ahead.is_empty() || broken;
        if hidden {
            return self.painted(Vec::new());
        }

        // The line is the console's editing buffer, so it is copied to be drawn; the completion is made for this draw.
        vec![
            Run::new(Str::copy_str(self.console.line()), Colour::CLEAR),
            self.palette().run(Str::from_owned(ahead), Ink::Faint),
        ]
    }

    /// What is running, at the prompt's right end.
    pub(super) fn running_runs(&self) -> Vec<Run> {
        self.painted(self.console.running())
    }
}

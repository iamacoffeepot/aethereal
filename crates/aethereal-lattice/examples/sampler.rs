//! Every control of the design system (ADR-0060) in a window of its own, to press, drag, and type into live, in an
//! engine linked to a hub. A bar along its top switches the palette's theme and opacity, which every page follows at
//! once, and three tabs choose a page:
//!
//! - **Controls**: the surfaces and inks of the palette, every tone, and every control: the buttons, a confirm, chips, a
//!   tag editor, an input whose change, submit, and blur are written to a log beside it, a toggle, a slider, a
//!   dropdown, a tooltip, the status shapes, and every icon, each over its name.
//! - **Workbench**: a list beside a sidebar's grip, dragged across, and a column of disclosures and readouts above a
//!   grip, dragged down, over a page of markdown in the palette's prose.
//! - **Instruments**: meters against budgets that sliders set, figures in rows, and status marks.
//!
//! The engine hands the hub `capture_frame`, which shows the agent what the window draws (ADR-0043), `send_input`,
//! which presses and types for it (ADR-0046), `render_stats`, which reads the renderer's frame statistics, the window's
//! tools, and `actor_logs`, which reads the log the sampler writes each event to.
//!
//! With a hub from the `aethereal-hub` crate running, ask its `mint_token` tool for a token, which answers the
//! arguments to start this engine with, then run `cargo run --release -p aethereal-lattice --example sampler -- <those
//! arguments> --name sampler`; or spawn it from the hub's store. `--size 1280x860` sizes its window and `--mode` shows
//! it so as it opens; `--help` lists every flag it reads, each also read from its `SAMPLER_` variable.

#![allow(clippy::print_stdout, clippy::print_stderr)] // An example prints how it ended.

use aethereal_actor::{Beginning, Fault, Level, Prepare, Render, Tick, Turn, actor};
use aethereal_chassis_desktop::{Desktop, WindowSettings, WindowsSettings};
use aethereal_chassis_headless::Exit;
use aethereal_chassis_headless::native::{Launched, NativeLayers};
use aethereal_data::{Bound, Plain};
use aethereal_files::Files;
use aethereal_lattice::controls::{
    Budget, ChipButton, Chosen, ChromeButton, ConfirmButton, ConfirmButtonProps, Confirmed, Disclosure, Dropdown,
    DropdownProps, GripBar, InputBox, KeyValueRow, LabeledSlider, LabeledToggle, MeterBar, Options, PrimaryButton,
    RuleH, RuleV, SectionHeader, Shape, StatusIcon, TabButton, TagBadge, TagEditor, TagEditorOut, TagEditorProps,
    TagSuggestion, Tone, TooltipBox,
};
use aethereal_lattice::icons::Icon;
use aethereal_lattice::palette::{Ink, Opacity, Palette, Surface, Theme};
use aethereal_lattice::styles::{
    body_small, caption, disclosed, figure, gap, heading, inset_panel, mono_small, pad, panel, prose, row_bar,
    row_between, row_wrap, surfaced, title,
};
use aethereal_link::{Link, LinkSettings};
use aethereal_pace::Pacer;
use aethereal_render::frame::Frame;
use aethereal_render::pass::Interface;
use aethereal_render::text::Colour;
use aethereal_render::{CaptureTool, Renderer, StatsTool};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Unbuilt};
use aethereal_tcp::Tcp;
use aethereal_tools::{LogsTool, Toolbox, Tools};
use aethereal_ui::Axis;
use aethereal_ui::markdown::{Document, Images, Markdown, Prose};
use aethereal_ui::prelude::*;
use aethereal_window::{self as window, InitialWindow, InitialWindows, InputTool, Mode, WindowTool, Windows};
use core::error::Error;
use core::mem;
use core::num::{NonZeroU32, NonZeroUsize};
use std::process::ExitCode;
use std::thread;

/// The window's title.
const TITLE: &str = "Aethereal lattice sampler";

/// The most workers the program runs on.
const MOST_WORKERS: NonZeroUsize = NonZeroUsize::new(4).expect("4 is not zero");

/// The most bytes of a frame on the link: room for an image of a large frame.
const MOST_LINK_BYTES: u32 = 16 << 20;

/// How many of the latest events the log beside the input shows.
const LOG_LINES: usize = 8;

/// The narrowest and the widest the workbench's sidebar is dragged, in logical pixels.
const SIDEBAR_PIXELS: (f32, f32) = (140.0, 520.0);

/// The shortest and the tallest the workbench's upper column is dragged, in logical pixels.
const UPPER_PIXELS: (f32, f32) = (80.0, 640.0);

/// The span the instruments' frame meters measure, in milliseconds: two frames at 60 Hz.
const SPAN_MILLIS: f32 = 33.3;

/// Every tone, with its name, as the controls page shows them.
const TONES: [(Tone, &str); 13] = [
    (Tone::Neutral, "Neutral"),
    (Tone::Muted, "Muted"),
    (Tone::Raised, "Raised"),
    (Tone::Selected, "Selected"),
    (Tone::Active, "Active"),
    (Tone::Accent, "Accent"),
    (Tone::Mark, "Mark"),
    (Tone::Warn, "Warn"),
    (Tone::ErrorText, "ErrorText"),
    (Tone::Danger, "Danger"),
    (Tone::Chip, "Chip"),
    (Tone::ChipAccent, "ChipAccent"),
    (Tone::Sheet, "Sheet"),
];

/// Every status shape, with what it marks here.
const SHAPES: [(Shape, Ink, &str); 6] = [
    (Shape::Dot, Ink::Lichen, "Dot: running"),
    (Shape::Ring, Ink::Dim, "Ring: idle"),
    (Shape::HalfRing, Ink::Mark, "HalfRing: waiting"),
    (Shape::Dash, Ink::Faint, "Dash: paused"),
    (Shape::Square, Ink::Error, "Square: stopped"),
    (Shape::Blank, Ink::Dim, "Blank: none"),
];

/// The densities the dropdown chooses among.
const DENSITIES: [&str; 3] = ["Compact", "Comfortable", "Spacious"];

/// The entries of the workbench's list.
const ENTRIES: [&str; 14] = [
    "frame.rs",
    "pass/shadow.rs",
    "pass/opaque.rs",
    "pass/transparent.rs",
    "pass/interface.rs",
    "text/shape.rs",
    "text/atlas.rs",
    "mesh.rs",
    "instances.rs",
    "uniforms.rs",
    "texture.rs",
    "program.rs",
    "placement.rs",
    "readback.rs",
];

/// The page of markdown the workbench shows, in the palette's prose.
const NOTES: &str = r"# Notes

The workbench's two grips set the **sidebar's width** and the **upper column's height**, each a `GripBar` along its
axis: `Axis::Row` between panels side by side, `Axis::Column` between panels stacked down.

## In the palette

- Text in the *text* ink, `code` in the median's
- [Links](https://example.com) in the link's
- Rules and quote bars in the divider ink

> A quote, set off by its bar.

| Role | Ink |
|---|---|
| Healthy | Lichen |
| Warning | Warn |
| Error | Error |

---

Switch the theme above: this page follows it.";

/// Which page the sampler shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.example.sampler_page")]
pub enum Page {
    #[default]
    Controls,
    Workbench,
    Instruments,
}

/// One colour of the palette a page shows as a swatch: its place, which keys it, its name, and its colour.
#[derive(Debug, Clone, PartialEq)]
pub struct Swatch {
    index: u32,
    name: String,
    colour: Colour,
}

/// One tone the controls page shows as a button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toned {
    index: u32,
    name: String,
    tone: Tone,
}

/// One status shape the controls page shows, in its ink, with what it marks.
#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    index: u32,
    shape: Shape,
    colour: Colour,
    label: String,
}

/// One icon the controls page shows, over its name.
#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    index: u32,
    name: &'static str,
    source: SvgSource,
}

/// One line of the event log, numbered from the first event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logged {
    number: u32,
    text: String,
}

/// One entry of the workbench's list, selected or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    index: u32,
    name: String,
    tone: Tone,
}

/// One theme or opacity the top bar switches to, chosen or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switch<T> {
    index: u32,
    name: String,
    choice: T,
    tone: Tone,
}

/// The sampler's screen: its library, the palette it draws in, the page it shows, and what each page's controls hold.
#[derive(Bound)]
#[kind(name = "aether.example.sampler")]
pub struct Sampler {
    ui: Screen,
    palette: Palette,
    page: Page,
    confirm: ConfirmButton,
    tags: TagEditor,
    dropdown: Dropdown,
    density: u32,
    draft: String,
    log: Vec<String>,
    logged: u32,
    vsync: bool,
    volume: f32,
    selected: u32,
    sidebar: f32,
    upper: f32,
    opened: [bool; 3],
    document: Document,
    images: Images,
    cpu_millis: f32,
    gpu_millis: f32,
    budget_millis: f32,
    memory: f32,
}

/// The sampler's config: the window it draws on.
#[derive(Bound)]
#[kind(name = "aether.example.sampler_config")]
pub struct SamplerConfig {
    window: InitialWindow,
}

impl<H: Host> Bootstrap<H> for Sampler {
    const SECTION: &'static str = "sampler";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), SamplerConfig { window: windows.first() })?;

        Ok(())
    }
}

/// A tab's face: the open tab's surface while it is open, the strip's own while it is shut.
fn tab_face(palette: &Palette, open: bool) -> Colour {
    let surface = if open {
        Surface::Inset
    } else {
        Surface::Deepest
    };

    palette.surface(surface)
}

aethereal_ui::style! {
    page(p: &Palette) {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        background: p.surface(Surface::Deepest),
        align_items: Alignment::Stretch,
    }
    top_bar(p: &Palette): surfaced(p, Surface::Band, Ink::Divider) {
        width: Length::Share(1.0),
        justify_content: Distribute::SpaceBetween,
        align_items: Alignment::Center,
        padding: pad(14.0, 14.0, 0.0, 0.0),
        gap: gap(16.0, 0.0),
        shrink: 0.0,
    }
    tabs { gap: gap(2.0, 0.0), align_items: Alignment::Stretch, height: Length::Pixels(40.0) }
    tab(p: &Palette, open: bool) {
        padding: pad(14.0, 14.0, 0.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        background: tab_face(p, open),
    }
    body_scroll { width: Length::Share(1.0), grow: 1.0, basis: Length::Pixels(0.0) }
    sheet { width: Length::Share(1.0), padding: pad(16.0, 16.0, 16.0, 16.0), gap: gap(14.0, 14.0), wrap: true }
    card(p: &Palette): panel(p) { width: Length::Pixels(380.0) }
    wide_card(p: &Palette): panel(p) { width: Length::Pixels(776.0) }
    swatch_row { gap: gap(8.0, 0.0), align_items: Alignment::Center }
    swatch(colour: Colour) { width: Length::Pixels(56.0), height: Length::Pixels(22.0), radius: 3.0, background: colour }
    icon_slot { width: Length::Pixels(12.0), height: Length::Pixels(12.0), shrink: 0.0 }
    icon_cell { width: Length::Pixels(104.0), gap: gap(0.0, 6.0), padding: pad(0.0, 0.0, 6.0, 6.0), align_items: Alignment::Center }
    icon_mark(p: &Palette) { width: Length::Pixels(24.0), height: Length::Pixels(24.0), colour: p.ink(Ink::Text), shrink: 0.0 }
    log_box(p: &Palette): inset_panel(p) { width: Length::Share(1.0), min_height: Length::Pixels(150.0) }
    workbench { width: Length::Share(1.0), grow: 1.0, basis: Length::Pixels(0.0), align_items: Alignment::Stretch }
    sidebar(p: &Palette, wide: f32) {
        width: Length::Pixels(wide),
        background: p.surface(Surface::Inset),
        padding: pad(6.0, 6.0, 6.0, 6.0),
        gap: gap(0.0, 1.0),
        shrink: 0.0,
    }
    entry_row(p: &Palette, tone: Tone): row_bar { padding: pad(8.0, 8.0, 4.0, 4.0), radius: 3.0, background: tone.background(p) }
    work_column { grow: 1.0, basis: Length::Pixels(0.0), align_items: Alignment::Stretch }
    upper(p: &Palette, tall: f32) {
        width: Length::Share(1.0),
        height: Length::Pixels(tall),
        background: p.surface(Surface::Sheet),
        shrink: 0.0,
    }
    upper_body { width: Length::Share(1.0), padding: pad(12.0, 12.0, 10.0, 10.0), gap: gap(0.0, 2.0) }
    lower(p: &Palette) {
        width: Length::Share(1.0),
        grow: 1.0,
        basis: Length::Pixels(0.0),
        background: p.surface(Surface::Sheet),
    }
    lower_body { width: Length::Share(1.0), padding: pad(16.0, 16.0, 12.0, 12.0) }
    meter_track(p: &Palette) {
        width: Length::Share(1.0),
        height: Length::Pixels(10.0),
        background: p.surface(Surface::Inset),
        border: p.border(Ink::Divider),
    }
}

aethereal_ui::view! { Sampler, ui,
    Column { style: page(&self.palette),
        Row { style: top_bar(&self.palette),
            Row { style: row_bar { gap: gap(18.0, 0.0) },
                Text { style: title(&self.palette, Ink::Text), "Lattice" }
                Row { style: tabs,
                    TabButton {
                        style: tab(&self.palette, self.showing(Page::Controls)),
                        open: self.showing(Page::Controls),
                        palette: self.palette,
                        click => self.show(Page::Controls),
                        Text { style: mono_small(&self.palette, Ink::Text), "Controls & Palette" }
                    }
                    TabButton {
                        style: tab(&self.palette, self.showing(Page::Workbench)),
                        open: self.showing(Page::Workbench),
                        palette: self.palette,
                        click => self.show(Page::Workbench),
                        Text { style: mono_small(&self.palette, Ink::Text), "Workbench" }
                    }
                    TabButton {
                        style: tab(&self.palette, self.showing(Page::Instruments)),
                        open: self.showing(Page::Instruments),
                        palette: self.palette,
                        click => self.show(Page::Instruments),
                        Text { style: mono_small(&self.palette, Ink::Text), "Instruments" }
                    }
                }
            }
            Row { style: row_bar,
                Text { style: caption(&self.palette, Ink::Dim), "Theme" }
                Row { style: row_bar, items: self.themes() as theme key theme.index,
                    ChromeButton { palette: self.palette, tone: theme.tone, click => self.set_theme(theme.choice), "{theme.name}" }
                }
                RuleV { palette: self.palette }
                Text { style: caption(&self.palette, Ink::Dim), "Opacity" }
                Row { style: row_bar, items: self.opacities() as opacity key opacity.index,
                    ChromeButton { palette: self.palette, tone: opacity.tone, click => self.set_opacity(opacity.choice), "{opacity.name}" }
                }
            }
        }

        Scroll { .., show: self.showing(Page::Controls), style: body_scroll,
            Row { style: sheet,
                Column { style: card(&self.palette),
                    SectionHeader { palette: self.palette, text: "Surfaces" }
                    Column { items: self.surfaces() as surface key surface.index,
                        Row { style: swatch_row,
                            Row { style: swatch(surface.colour) }
                            Text { style: mono_small(&self.palette, Ink::Text), "{surface.name}" }
                        }
                    }
                    SectionHeader { palette: self.palette, text: "Inks" }
                    Row { style: row_wrap, items: self.inks() as ink key ink.index,
                        Row { style: swatch_row { width: Length::Pixels(108.0) },
                            Row { style: swatch(ink.colour) { width: Length::Pixels(22.0) } }
                            Text { style: mono_small(&self.palette, Ink::Text), "{ink.name}" }
                        }
                    }
                }

                Column { style: card(&self.palette),
                    SectionHeader { palette: self.palette, text: "Tones" }
                    Row { style: row_wrap, items: self.tones() as toned key toned.index,
                        ChromeButton { palette: self.palette, tone: toned.tone, click => self.pressed_tone(toned.index), "{toned.name}" }
                    }
                    SectionHeader { palette: self.palette, text: "Buttons" }
                    Row { style: row_wrap,
                        PrimaryButton { palette: self.palette, tone: Tone::Active, click => self.note(Noted::Primary), "Primary" }
                        ChipButton { palette: self.palette, tone: Tone::Chip, click => self.note(Noted::Chip), "Chip" }
                        ChipButton { palette: self.palette, tone: Tone::ChipAccent, click => self.note(Noted::Chip), "+" }
                        TagBadge { palette: self.palette, text: "badge" }
                    }
                    self.confirm: ConfirmButton {
                        palette: self.palette,
                        label: "Clear the log",
                        confirm_label: "Clear it",
                        out => self.cleared(),
                    }
                    SectionHeader { palette: self.palette, text: "Tags" }
                    self.tags: TagEditor { palette: self.palette, out => self.tagged() }
                    SectionHeader { palette: self.palette, text: "Status" }
                    Column { items: self.statuses() as status key status.index,
                        Row { style: row_bar,
                            StatusIcon { style: icon_slot, shape: status.shape, colour: status.colour }
                            Text { style: mono_small(&self.palette, Ink::Text), "{status.label}" }
                        }
                    }
                }

                Column { style: card(&self.palette),
                    SectionHeader { palette: self.palette, text: "Input" }
                    InputBox {
                        style: full_width_box,
                        palette: self.palette,
                        text: self.draft,
                        most_lines: 1,
                        enter: Enter::Submits,
                        change => self.typed(),
                        submit => self.submitted(),
                        blur => self.blurred(),
                    }
                    Column { style: log_box(&self.palette), items: self.log_lines() as line key line.number,
                        Text { style: mono_small(&self.palette, Ink::Dim), "{line.number}  {line.text}" }
                    }
                    SectionHeader { palette: self.palette, text: "Settings" }
                    LabeledToggle { palette: self.palette, label: "Vertical sync", on: self.vsync, change => self.set_vsync() }
                    LabeledSlider {
                        palette: self.palette,
                        label: "Volume",
                        value: self.volume,
                        min: 0.0,
                        max: 1.0,
                        step: 0.05,
                        readout: self.volume_readout(),
                        change => self.set_volume(),
                    }
                    Row { style: row_between,
                        Text { style: mono_small(&self.palette, Ink::Text), "Density" }
                        self.dropdown: Dropdown {
                            palette: self.palette,
                            options: self.densities(),
                            chosen: self.density,
                            out => self.chose_density(),
                        }
                    }
                    Row { style: row_between,
                        Text { style: mono_small(&self.palette, Ink::Text), "Hover for a tip" }
                        TooltipBox {
                            palette: self.palette,
                            label: "What is a tone?",
                            tip: "A tone colours a control's face, edge, and label by its role, worked out from the palette's theme.",
                            side: Side::Below,
                        }
                    }
                }

                Column { style: wide_card(&self.palette),
                    SectionHeader { palette: self.palette, text: "Icons" }
                    Row { style: row_wrap, items: self.icons() as shown key shown.index,
                        Column { style: icon_cell,
                            Svg { .., style: icon_mark(&self.palette), source: shown.source, fit: PictureFit::Contain }
                            Text { style: mono_small(&self.palette, Ink::Dim), "{shown.name}" }
                        }
                    }
                }
            }
        }

        Row { show: self.showing(Page::Workbench), style: workbench,
            Scroll { .., style: sidebar(&self.palette, self.sidebar), items: self.entries() as entry key entry.index,
                Button { style: entry_row(&self.palette, entry.tone), click => self.select(entry.index),
                    Text { style: mono_small(&self.palette, entry.tone.label()), "{entry.name}" }
                }
            }
            GripBar { palette: self.palette, axis: Axis::Row, change => self.drag_sidebar() }
            Column { style: work_column,
                Scroll { .., style: upper(&self.palette, self.upper),
                    Column { style: upper_body,
                        Text { style: heading(&self.palette, Ink::Text), "{self.selected_name()}" }
                        Disclosure { palette: self.palette, label: "Frame", open: self.opened(Disclosed::Frame), toggle => self.flip(Disclosed::Frame),
                            Column { show: self.opened(Disclosed::Frame), style: disclosed,
                                KeyValueRow { palette: self.palette, label: "Size", value: "1280 × 860" }
                                KeyValueRow { palette: self.palette, label: "Scale", value: "1.25" }
                                KeyValueRow { palette: self.palette, label: "Format", value: "Bgra8UnormSrgb" }
                            }
                        }
                        Disclosure { palette: self.palette, label: "Passes", open: self.opened(Disclosed::Passes), toggle => self.flip(Disclosed::Passes),
                            Column { show: self.opened(Disclosed::Passes), style: disclosed,
                                KeyValueRow { palette: self.palette, label: "shadow", value: "0.42 ms" }
                                KeyValueRow { palette: self.palette, label: "opaque", value: "2.10 ms" }
                                KeyValueRow { palette: self.palette, label: "transparent", value: "0.37 ms" }
                                Disclosure { palette: self.palette, label: "interface", open: self.opened(Disclosed::Interface), toggle => self.flip(Disclosed::Interface),
                                    Column { show: self.opened(Disclosed::Interface), style: disclosed,
                                        KeyValueRow { palette: self.palette, label: "quads", value: "1 482" }
                                        KeyValueRow { palette: self.palette, label: "glyphs", value: "6 019" }
                                    }
                                }
                            }
                        }
                    }
                }
                GripBar { palette: self.palette, axis: Axis::Column, change => self.drag_upper() }
                Scroll { .., style: lower(&self.palette),
                    Column { style: lower_body,
                        Markdown { blocks: self.document.blocks(), prose: self.prose(), images: self.images, link => self.followed() }
                    }
                }
            }
        }

        Scroll { .., show: self.showing(Page::Instruments), style: body_scroll,
            Row { style: sheet,
                Column { style: wide_card(&self.palette),
                    SectionHeader { palette: self.palette, text: "Frame" }
                    LabeledSlider {
                        palette: self.palette,
                        label: "CPU",
                        value: self.cpu_millis,
                        min: 0.0,
                        max: SPAN_MILLIS,
                        step: 0.1,
                        readout: self.millis_readout(Measured::Cpu),
                        change => self.set_cpu(),
                    }
                    MeterBar { style: meter_track(&self.palette), palette: self.palette, fraction: self.fraction(Measured::Cpu), budget: self.budget() }
                    LabeledSlider {
                        palette: self.palette,
                        label: "GPU",
                        value: self.gpu_millis,
                        min: 0.0,
                        max: SPAN_MILLIS,
                        step: 0.1,
                        readout: self.millis_readout(Measured::Gpu),
                        change => self.set_gpu(),
                    }
                    MeterBar { style: meter_track(&self.palette), palette: self.palette, fraction: self.fraction(Measured::Gpu), budget: self.budget() }
                    LabeledSlider {
                        palette: self.palette,
                        label: "Budget",
                        value: self.budget_millis,
                        min: 4.0,
                        max: SPAN_MILLIS,
                        step: 0.1,
                        readout: self.millis_readout(Measured::Budget),
                        change => self.set_budget(),
                    }
                    SectionHeader { palette: self.palette, text: "Memory" }
                    LabeledSlider {
                        palette: self.palette,
                        label: "Resident",
                        value: self.memory,
                        min: 0.0,
                        max: 1.0,
                        step: 0.01,
                        readout: self.memory_readout(),
                        change => self.set_memory(),
                    }
                    MeterBar { style: meter_track(&self.palette), palette: self.palette, fraction: self.memory, budget: Budget::Unbounded }
                    Text { style: body_small(&self.palette, Ink::Dim), "A meter with no budget is never a warning: only one past its tick is." }
                }

                Column { style: card(&self.palette),
                    SectionHeader { palette: self.palette, text: "Readout" }
                    KeyValueRow { palette: self.palette, label: "cpu", value: self.millis_readout(Measured::Cpu) }
                    KeyValueRow { palette: self.palette, label: "gpu", value: self.millis_readout(Measured::Gpu) }
                    KeyValueRow { palette: self.palette, label: "budget", value: self.millis_readout(Measured::Budget) }
                    KeyValueRow { palette: self.palette, label: "headroom", value: self.headroom_readout() }
                    RuleH { palette: self.palette }
                    Row { style: row_between,
                        Text { style: mono_small(&self.palette, Ink::Text), "Frames per second" }
                        Text { style: figure(&self.palette, Ink::Lichen), text: self.rate_readout() }
                    }
                }

                Column { style: card(&self.palette),
                    SectionHeader { palette: self.palette, text: "Status" }
                    Row { style: row_bar,
                        StatusIcon { style: icon_slot, shape: self.status_shape(Measured::Cpu), colour: self.status_colour(Measured::Cpu) }
                        Text { style: mono_small(&self.palette, Ink::Text), "CPU {self.verdict(Measured::Cpu)}" }
                    }
                    Row { style: row_bar,
                        StatusIcon { style: icon_slot, shape: self.status_shape(Measured::Gpu), colour: self.status_colour(Measured::Gpu) }
                        Text { style: mono_small(&self.palette, Ink::Text), "GPU {self.verdict(Measured::Gpu)}" }
                    }
                }
            }
        }
    }
}

aethereal_ui::style! {
    full_width_box { width: Length::Share(1.0), align_items: Alignment::Stretch }
}

/// A button whose press is only written to the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Noted {
    Primary,
    Chip,
}

/// A disclosure of the workbench, by its place among them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disclosed {
    Frame,
    Passes,
    Interface,
}

/// What an instrument measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Measured {
    Cpu,
    Gpu,
    Budget,
}

impl Controls for Sampler {}

#[aethereal_ui::events]
impl Sampler {
    fn show(&mut self, page: Page) {
        self.page = page;
    }

    fn set_theme(&mut self, theme: Theme) {
        self.palette = self.palette.with_theme(theme);
    }

    fn set_opacity(&mut self, opacity: Opacity) {
        self.palette = self.palette.with_opacity(opacity);
    }

    fn pressed_tone(&mut self, turn: &mut Turn<'_, Self>, index: u32) -> Result<(), Fault> {
        let name = usize::try_from(index).ok().and_then(|at| TONES.get(at)).map_or("?", |(_, name)| *name);
        self.record(turn, format!("pressed the {name} button"));

        Ok(())
    }

    fn note(&mut self, turn: &mut Turn<'_, Self>, noted: Noted) -> Result<(), Fault> {
        self.record(turn, format!("pressed {noted:?}"));

        Ok(())
    }

    fn cleared(&mut self, turn: &mut Turn<'_, Self>, _: Confirmed) -> Result<(), Fault> {
        self.log.clear();
        self.record(turn, String::from("cleared the log"));

        Ok(())
    }

    /// Logs what the tag editor handed up, which its event hands by value.
    #[allow(clippy::needless_pass_by_value)]
    fn tagged(&mut self, turn: &mut Turn<'_, Self>, out: TagEditorOut) -> Result<(), Fault> {
        self.record(turn, format!("tags {out:?}, now {:?}", self.tags.tags()));

        Ok(())
    }

    fn typed(&mut self, turn: &mut Turn<'_, Self>, text: String) -> Result<(), Fault> {
        self.record(turn, format!("change {text:?}"));
        self.draft = text;

        Ok(())
    }

    fn submitted(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let draft = mem::take(&mut self.draft);
        self.record(turn, format!("submit {draft:?}"));

        Ok(())
    }

    fn blurred(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.record(turn, String::from("blur"));

        Ok(())
    }

    fn set_vsync(&mut self, turn: &mut Turn<'_, Self>, on: bool) -> Result<(), Fault> {
        self.vsync = on;
        self.record(turn, format!("vertical sync {on}"));

        Ok(())
    }

    fn set_volume(&mut self, value: f32) {
        self.volume = value;
    }

    fn chose_density(&mut self, turn: &mut Turn<'_, Self>, Chosen(index): Chosen) -> Result<(), Fault> {
        self.density = index;
        self.record(turn, format!("density {}", self.densities().label(index)));

        Ok(())
    }

    fn select(&mut self, index: u32) {
        self.selected = index;
    }

    fn drag_sidebar(&mut self, by: f32) {
        self.sidebar = (self.sidebar + by).clamp(SIDEBAR_PIXELS.0, SIDEBAR_PIXELS.1);
    }

    fn drag_upper(&mut self, by: f32) {
        self.upper = (self.upper + by).clamp(UPPER_PIXELS.0, UPPER_PIXELS.1);
    }

    fn flip(&mut self, disclosed: Disclosed) {
        let open = &mut self.opened[disclosed as usize];
        *open = !*open;
    }

    /// Logs the link pressed: an example opens nothing. The target is handed as the link's event hands it.
    #[allow(clippy::needless_pass_by_value)]
    fn followed(&mut self, turn: &mut Turn<'_, Self>, target: String) -> Result<(), Fault> {
        self.record(turn, format!("link {target}"));

        Ok(())
    }

    fn set_cpu(&mut self, value: f32) {
        self.cpu_millis = value;
    }

    fn set_gpu(&mut self, value: f32) {
        self.gpu_millis = value;
    }

    fn set_budget(&mut self, value: f32) {
        self.budget_millis = value;
    }

    fn set_memory(&mut self, value: f32) {
        self.memory = value;
    }
}

impl Sampler {
    /// Writes `text` to the log the page shows, the latest last, and to the engine's log.
    fn record(&mut self, turn: &mut Turn<'_, Self>, text: String) {
        turn.log(Level::Info, format_args!("{text}"));
        self.logged += 1;
        self.log.push(text);
        let over = self.log.len().saturating_sub(LOG_LINES);
        self.log.drain(..over);
    }

    fn opened(&self, disclosed: Disclosed) -> bool {
        self.opened[disclosed as usize]
    }

    fn showing(&self, page: Page) -> bool {
        self.page == page
    }

    fn themes(&self) -> Vec<Switch<Theme>> {
        (0..)
            .zip(Theme::ALL)
            .map(|(index, theme)| Switch {
                index,
                name: format!("{theme:?}"),
                choice: theme,
                tone: Tone::selected_if(self.palette.theme() == theme),
            })
            .collect()
    }

    fn opacities(&self) -> Vec<Switch<Opacity>> {
        (0..)
            .zip(Opacity::ALL)
            .map(|(index, opacity)| Switch {
                index,
                name: format!("{opacity:?}"),
                choice: opacity,
                tone: Tone::selected_if(self.palette.opacity() == opacity),
            })
            .collect()
    }

    fn surfaces(&self) -> Vec<Swatch> {
        (0..)
            .zip(Surface::ALL)
            .map(|(index, surface)| Swatch {
                index,
                name: format!("{surface:?}"),
                colour: self.palette.surface(surface),
            })
            .collect()
    }

    fn inks(&self) -> Vec<Swatch> {
        (0..)
            .zip(Ink::ALL)
            .map(|(index, ink)| Swatch { index, name: format!("{ink:?}"), colour: self.palette.ink(ink) })
            .collect()
    }

    #[allow(clippy::unused_self, reason = "markup reads a computed value through a `&self` method")]
    fn tones(&self) -> Vec<Toned> {
        (0..).zip(TONES).map(|(index, (tone, name))| Toned { index, name: String::from(name), tone }).collect()
    }

    fn statuses(&self) -> Vec<Status> {
        (0..)
            .zip(SHAPES)
            .map(|(index, (shape, ink, label))| Status {
                index,
                shape,
                colour: self.palette.ink(ink),
                label: String::from(label),
            })
            .collect()
    }

    #[allow(clippy::unused_self, reason = "markup reads a computed value through a `&self` method")]
    fn icons(&self) -> Vec<Shown> {
        (0..).zip(Icon::ALL).map(|(index, icon)| Shown { index, name: icon.name(), source: icon.source() }).collect()
    }

    fn log_lines(&self) -> Vec<Logged> {
        let first = self.logged - u32::try_from(self.log.len()).unwrap_or(self.logged) + 1;

        (first..).zip(&self.log).map(|(number, text)| Logged { number, text: text.clone() }).collect()
    }

    fn volume_readout(&self) -> Str {
        Str::from_args(format_args!("{:.0}%", self.volume * 100.0))
    }

    #[allow(clippy::unused_self, reason = "markup reads a computed value through a `&self` method")]
    fn densities(&self) -> Options {
        DENSITIES.into_iter().collect()
    }

    fn entries(&self) -> Vec<Entry> {
        (0..)
            .zip(ENTRIES)
            .map(|(index, name)| Entry {
                index,
                name: String::from(name),
                tone: Tone::selected_if(index == self.selected),
            })
            .collect()
    }

    fn selected_name(&self) -> &str {
        usize::try_from(self.selected).ok().and_then(|at| ENTRIES.get(at)).copied().unwrap_or("")
    }

    fn prose(&self) -> Prose {
        prose(&self.palette)
    }

    fn millis(&self, measured: Measured) -> f32 {
        match measured {
            Measured::Cpu => self.cpu_millis,
            Measured::Gpu => self.gpu_millis,
            Measured::Budget => self.budget_millis,
        }
    }

    fn millis_readout(&self, measured: Measured) -> Str {
        Str::from_args(format_args!("{:.1} ms", self.millis(measured)))
    }

    fn fraction(&self, measured: Measured) -> f32 {
        self.millis(measured) / SPAN_MILLIS
    }

    fn budget(&self) -> Budget {
        Budget::At(self.budget_millis / SPAN_MILLIS)
    }

    fn over(&self, measured: Measured) -> bool {
        self.millis(measured) > self.budget_millis
    }

    fn headroom_readout(&self) -> Str {
        Str::from_args(format_args!("{:+.1} ms", self.budget_millis - self.cpu_millis.max(self.gpu_millis)))
    }

    fn rate_readout(&self) -> Str {
        let slowest = self.cpu_millis.max(self.gpu_millis).max(1.0);

        Str::from_args(format_args!("{:.0}", 1000.0 / slowest))
    }

    fn memory_readout(&self) -> Str {
        Str::from_args(format_args!("{:.0}%", self.memory * 100.0))
    }

    fn status_shape(&self, measured: Measured) -> Shape {
        if self.over(measured) {
            Shape::HalfRing
        } else {
            Shape::Dot
        }
    }

    fn status_colour(&self, measured: Measured) -> Colour {
        let ink = if self.over(measured) {
            Ink::Warn
        } else {
            Ink::Lichen
        };

        self.palette.ink(ink)
    }

    fn verdict(&self, measured: Measured) -> &'static str {
        if self.over(measured) {
            "over budget"
        } else {
            "within budget"
        }
    }
}

#[actor(with(aethereal_ui::screen))]
impl Sampler {
    fn begin(config: SamplerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(config.window.actor()).send(&window::Subscribe)?;
        let target = Target::of::<Interface>(Frame::Main(config.window.id()));
        let ui = Screen::begin(target, Viewport::window(1, 1, 1.0), turn)?;
        let mut tags = TagEditor::default();
        tags.set_tags([String::from("ui"), String::from("lattice")]);
        let suggested = ["render", "input", "layout", "perf"]
            .map(|label| TagSuggestion { label: String::from(label), custom: false });
        tags.set_suggestions(
            suggested.into_iter().chain([TagSuggestion { label: String::from("mine"), custom: true }]),
        );

        Ok(Self {
            ui,
            palette: Palette::default(),
            page: Page::default(),
            confirm: ConfirmButton::default(),
            tags,
            dropdown: Dropdown,
            density: 1,
            draft: String::new(),
            log: Vec::new(),
            logged: 0,
            vsync: true,
            volume: 0.6,
            selected: 0,
            sidebar: 220.0,
            upper: 260.0,
            opened: [true, true, false],
            document: Document::new(NOTES),
            images: Images::default(),
            cpu_millis: 9.2,
            gpu_millis: 14.8,
            budget_millis: 16.6,
            memory: 0.42,
        })
    }

    #[tell]
    fn event(&mut self, event: window::Event, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let window::Event::Resized(surface) = event else {
            return Ok(());
        };
        // A screen's scale is a small number that an f32 holds closely enough to lay out by.
        #[allow(clippy::cast_possible_truncation)]
        let viewport = Viewport::window(surface.width, surface.height, surface.scale as f32);
        self.ui.resize(viewport).send(turn)
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(Launched::Ran(exit)) => {
            println!("exit={exit:?}");
            exit.status()
        }
        Ok(Launched::Printed) => ExitCode::SUCCESS,
        Err(failed) => {
            eprintln!("{failed}");
            ExitCode::FAILURE
        }
    }
}

/// Launches the sampler on a window of its own, the renderer drawing it as the pacer paces its frames, the link to the hub beside it, and a toolbox
/// of the renderer's, the window's, and the logs' tools offered to the tools the link hands the hub, on as many workers
/// as the machine has cores, at most four, with what its command line and environment set over that.
fn run() -> Result<Launched<Exit>, Box<dyn Error>> {
    let workers = NonZeroU32::try_from(
        thread::available_parallelism().map_or(NonZeroUsize::MIN, |cores| cores.min(MOST_WORKERS)),
    )?;
    let link = LinkSettings { most_bytes: MOST_LINK_BYTES, ..LinkSettings::default() };
    let engine = EngineSettings {
        workers,
        parts: workers,
        read_limit: MOST_LINK_BYTES,
        mail_bytes: 1 << 24,
        ..Default::default()
    };
    let window = WindowSettings { title: String::from(TITLE), size: [1280, 860], mode: Mode::Windowed };

    Ok(Desktop::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(engine)
        .root_with::<Windows>(WindowsSettings(vec![window]))
        .root::<Renderer>()
        .root::<Pacer>()
        .root::<Sampler>()
        .root::<Tools>()
        .root::<Files>()
        .root::<Tcp>()
        .root_with::<Link>(link)
        .root::<Toolbox<(CaptureTool, StatsTool, LogsTool, InputTool, WindowTool), Tools>>()
        .draws::<(Sampler,)>()
        .flags(|flags| {
            flags.flag("size", 's', WindowsSettings::FIRST_SIZE).flag("mode", 'm', WindowsSettings::FIRST_MODE)
        })
        .launch("sampler")?)
}

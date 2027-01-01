//! The overlay run as a program runs it, in an engine the test steps (ADR-0036): a window, the renderer on a device that
//! draws nothing, the tools root, and the overlay, each of its keys delivered through the keys its screen declared, as
//! the window delivers them. What it did is read from its state.

use super::stats::{Columns, MOST_COLUMNS};
use super::view::OverlayNode;
use super::{Overlay, OverlayHost};
use crate::console::Shade;
use crate::layout::Scale;
use crate::meters::{MOST_METER_COLUMNS, Meter};
use crate::stop::Stop;
use crate::tools::{ChooseOpacity, ChooseTheme};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Held, Prepare, Render, Reply, Tick, Turn, actor, path};
use aethereal_data::{Bound, Plain, Schema, SchemaNodes, Str, text, to_bytes};
use aethereal_lattice::palette::Opacity;
use aethereal_lattice::palette::{Palette, Theme};
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, WindowFormat};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::{Harness, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Unbuilt};
use aethereal_tools::{Call, CallTool, Called, Caller, Done, ListTools, Offer, Offered, Output, ToolSheet, Tools};
use aethereal_ui::widgets::Scroll;
use aethereal_ui::{ItemKey, Stand};
use aethereal_window::{InitialWindows, KeyEvent, Keyed, Mode, Opening, Surface, WindowFeed, WindowId, Windows};
use core::any::Any;
use core::time::Duration;

/// The window the overlay draws on, as big as one at 720.
const SURFACE: Surface = Surface { width: 1280, height: 720, scale: 1.0 };

/// A cycle of the program's time: a frame at 60 Hz.
const CYCLE: Duration = Duration::from_nanos(16_666_667);

desk!(
    /// A desk that keeps what the roots' bootstraps kept on it, while the test steps it.
    struct Desk(Kept);
);

/// What the roots' bootstraps kept on the desk, so the chassis's ends of the window and the renderer stay open while the
/// program runs: the window's feed, which names the window, and the rest, none of which is read.
#[derive(Default)]
struct Kept {
    windows: Vec<WindowFeed>,
    ends: Vec<Box<dyn Any>>,
}

/// Opens one window as big as [`SURFACE`], begins the root with it, and provides it with the actor the root made of it.
impl Bootstrap<Desk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let window = opening.open(text!("overlay"), SURFACE, Mode::Windowed, true);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;

        let windows = InitialWindows::found(cx, window.window(), &[])?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));

        Ok((windows,))
    }
}

/// The renderer on a device that draws nothing, drawing the window the window root opened.
impl Bootstrap<Desk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(), Unbuilt> {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let gpu = cx.hand(Gpu::new(device, queue));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let front = cx.hand(front);
        let (presenting, presents) = cx.controller();
        let (mapping, mapping_requests) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
        let drawn = vec![WindowFormat { window: windows.first().id(), format: ColourFormat::Bgra8 }];
        let renderer =
            RendererConfig { gpu, front, presenting, windows: drawn, mapping, mapped, surfaced, roots: Vec::new() };
        cx.begin(&(), renderer)?;

        let ends: [Box<dyn Any>; 5] = [
            Box::new(fronting),
            Box::new(presents),
            Box::new(mapping_requests),
            Box::new(mapped_feed),
            Box::new(surfaced_feed),
        ];
        cx.host().ends.extend(ends);

        Ok(())
    }
}

/// The program: a window as big as [`SURFACE`], the renderer on a device that draws nothing, drawing that window, the
/// tools root, and the overlay on the window, in a cycle of `Tick`, `Prepare`, and `Render`, bootstrapped as a host
/// bootstraps it, so the overlay is handed the window as a program hands it. Answers it on the desk, which keeps the
/// ends the roots' bootstraps kept while the test steps it, and the window.
fn program() -> Result<(Harness<Desk>, WindowId), Unheard> {
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let program = Desk::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Tools>()
        .root::<OverlayHost>();
    let mut harness = Harness::of(program)?;
    let Some(on) = harness.host().kept().windows.first().map(WindowFeed::window) else {
        return Err(Unheard::Program(String::from("the window root opened no window")));
    };

    Ok((harness, on))
}

/// Runs `cycles` cycles of the program, each settled before the next: what each `Prepare` laid out is made by the
/// renderer, and its list sent, before the next cycle.
fn run(harness: &mut Harness<Desk>, cycles: u32) {
    for _ in 0..cycles {
        harness.advance(CYCLE);
        harness.settle();
    }
}

/// Sends the overlay `event` on `window` through the first keys its screen declares, its own, as the window sends a key
/// that reaches them, and settles what it set going.
/// The live [`Overlay`] actor hosted by [`OverlayHost`] in `harness`.
fn overlay_of(harness: &mut Harness<Desk>) -> Result<ActorRef<Overlay>, Unheard> {
    let host = harness.root::<OverlayHost>();
    Ok(harness.state(host)?.overlay())
}

fn key(harness: &mut Harness<Desk>, window: WindowId, event: KeyEvent) -> Result<(), Unheard> {
    let overlay = overlay_of(harness)?;
    harness.tell(overlay, &Keyed { window, entry: 0, event })?;
    harness.settle();

    Ok(())
}

/// The key at `code`, meaning `key`, pressed.
fn down(code: &str, key: &str) -> KeyEvent {
    KeyEvent::KeyDown { code: Str::copy_str(code), key: Str::copy_str(key), repeat: false }
}

/// The text `text`, typed.
fn typed(text: &str) -> KeyEvent {
    KeyEvent::Text { text: Str::copy_str(text) }
}

#[test]
fn a_line_typed_at_the_console_and_entered_calls_its_tool_and_prints_the_answer() -> Result<(), Unheard> {
    // Catches a backtick typed into the line it opens, or one that types into the line rather than closing it; a
    // console whose line is not focused as it opens, so what is typed reaches the program beneath; a line whose text
    // input's edits are not kept, or whose Enter runs nothing; a call never asked of the tools root; and an answer
    // never printed into the scrollback.
    let (mut harness, on) = program()?;
    run(&mut harness, 3);
    key(&mut harness, on, down("Backquote", "`"))?;
    key(&mut harness, on, typed("`"))?;
    run(&mut harness, 3);
    key(&mut harness, on, down("Backquote", "`"))?;
    key(&mut harness, on, typed("`"))?;
    run(&mut harness, 3);

    key(&mut harness, on, down("KeyM", "m"))?;
    key(&mut harness, on, typed("memory"))?;
    let overlay = overlay_of(&mut harness)?;
    let typed_line = String::from(harness.state(overlay)?.console.line());
    key(&mut harness, on, down("Enter", "Enter"))?;
    run(&mut harness, 3);

    let state = harness.state(overlay)?;
    let rows: Vec<String> = state.console.rows().map(super::super::console::Row::text).collect();
    assert_eq!(state.stop, Stop::Console);
    assert_eq!(typed_line, "memory");
    assert_eq!(state.console.line(), "", "the line is left for the next");
    assert!(rows.iter().any(|row| row == "local ! memory"), "the line is echoed: {rows:?}");
    let answered = rows.iter().any(|row| row.starts_with("process: "));
    assert!(answered, "the answer is printed: {rows:?}");

    key(&mut harness, on, down("KeyM", "m"))?;
    key(&mut harness, on, typed("me"))?;
    key(&mut harness, on, down("Backquote", "`"))?;
    key(&mut harness, on, typed("`"))?;
    let closed = harness.state(overlay)?;
    assert_eq!(closed.stop, Stop::Hidden);
    assert_eq!(closed.console.line(), "me", "the backtick that closed the console was typed into its line");

    Ok(())
}

/// Where the console's scrollback stands, as its screen's table keeps it.
fn scrollback(harness: &mut Harness<Desk>) -> Result<Stand, Unheard> {
    let overlay = overlay_of(harness)?;
    let state = harness.state(overlay)?.ui.table().state::<Scroll>(&OverlayNode::Scrollback.path());

    Ok(state.unwrap_or_default().stand)
}

/// Enters `memory` at the open console `times` times, each answer printed before the next.
fn printed(harness: &mut Harness<Desk>, on: WindowId, times: u32) -> Result<(), Unheard> {
    for _ in 0..times {
        key(harness, on, down("KeyM", "m"))?;
        key(harness, on, typed("memory"))?;
        key(harness, on, down("Enter", "Enter"))?;
        run(harness, 2);
    }

    Ok(())
}

#[test]
fn the_scrollback_keeps_to_its_end_as_rows_are_printed_and_pages_back_and_down_to_it() -> Result<(), Unheard> {
    // Catches a scrollback, a scroll that builds only the rows that can show, that stays where it stood as answers are
    // printed beneath it, so the newest never shows; Page Up handed from the line to it that does not slide it back;
    // and one paged back down to its end that does not keep to it again.
    let (mut harness, on) = program()?;
    run(&mut harness, 3);
    for _ in 0..2 {
        key(&mut harness, on, down("Backquote", "`"))?;
        key(&mut harness, on, typed("`"))?;
        run(&mut harness, 3);
    }
    printed(&mut harness, on, 30)?;
    let kept_to_end = scrollback(&mut harness)?;

    key(&mut harness, on, down("PageUp", "PageUp"))?;
    run(&mut harness, 3);
    let paged = scrollback(&mut harness)?;
    for _ in 0..3 {
        key(&mut harness, on, down("PageDown", "PageDown"))?;
        run(&mut harness, 3);
    }
    let paged_down = scrollback(&mut harness)?;

    assert!(matches!(kept_to_end, Stand::End { .. }), "{kept_to_end:?}");
    assert!(matches!(paged, Stand::At(_)), "{paged:?}");
    assert!(matches!(paged_down, Stand::End { .. }), "paged down to its end, it keeps to it again: {paged_down:?}");

    Ok(())
}

/// Types `line` at the open console and enters it, its answer settled.
fn entered(harness: &mut Harness<Desk>, on: WindowId, line: &str) -> Result<(), Unheard> {
    key(harness, on, down("KeyN", "n"))?;
    key(harness, on, typed(line))?;
    key(harness, on, down("Enter", "Enter"))?;
    run(harness, 3);

    Ok(())
}

#[test]
fn a_long_line_wraps_at_the_scrollback_s_width_and_the_charts_fill_the_boxes_laid_out() -> Result<(), Unheard> {
    // Catches a scrollback row drawn on one line and cut at the console's edge, or laid out wider than the scrollback,
    // now that the library wraps it rather than the console cutting it into rows of so many characters; and charts cut
    // into another count of columns than the boxes the library last laid them out in hold, as a path that names
    // another node than the frame chart or a meter's graph, or counts never read from the layout, would cut them.
    let (mut harness, on) = program()?;
    run(&mut harness, 3);
    for _ in 0..2 {
        key(&mut harness, on, down("Backquote", "`"))?;
        key(&mut harness, on, typed("`"))?;
        run(&mut harness, 3);
    }
    let long = "a long line of words ".repeat(30);
    entered(&mut harness, on, long.trim_end())?;

    let overlay = overlay_of(&mut harness)?;
    let state = harness.state(overlay)?;
    let echo = state.console.rows().find(|row| row.shade == Shade::Raised).map(|row| row.number);
    let Some(echo) = echo else {
        panic!("the line entered is echoed");
    };
    let laid = |named: OverlayNode| state.ui.laid(&named.path()).expect("laid out");
    let row = laid(OverlayNode::Printed(ItemKey::from(echo)));
    let (view, line) = (laid(OverlayNode::Scrollback), laid(OverlayNode::Sign));
    let (chart, meter) =
        (laid(OverlayNode::Chart), laid(OverlayNode::MeterGraph(ItemKey::from(Meter::ALL[0].index()))));
    let across =
        |box_laid: aethereal_ui::Laid, most| Scale(box_laid.scale).columns_across(box_laid.content.width(), most);

    assert!(row.rect.height() >= 2.0 * line.content.height(), "the line wraps onto several: {row:?}");
    assert!(row.rect.width() <= view.content.width(), "the row stands within the scrollback: {row:?} {view:?}");
    let expected = Columns { chart: across(chart, MOST_COLUMNS), meters: across(meter, MOST_METER_COLUMNS) };
    assert_eq!(state.columns, expected);
    assert!(expected.chart > expected.meters, "the frame chart is the band's widest graph: {expected:?}");

    Ok(())
}

/// Calls the overlay's tool `tool` through the engine's tools root, with `input`, and answers whether it answered a
/// value or why it refused.
fn called<K: Plain>(harness: &mut Harness<Desk>, tool: &str, input: &K) -> Result<Result<(), Str>, Unheard> {
    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("`Tools` answers `ListTools`");
    };
    let input = harness.put(to_bytes(input)?)?;
    let call = CallTool { tool: Str::copy_str(tool), revision: sheets.revision, input, caller: Caller::Owner };
    let asked = harness.ask(tools, &call)?;
    let answered = match harness.answer(asked)? {
        Answered::Yes(Called::Output(_)) => Ok(()),
        Answered::Yes(Called::Refused(why)) => Err(why),
        Answered::Yes(Called::Image { .. }) | Answered::No(_) => Err(text!("not an answer the worker gives")),
    };

    Ok(answered)
}

#[test]
fn the_worker_asks_the_overlay_for_a_theme_and_an_opacity_and_the_palette_switches() -> Result<(), Unheard> {
    // Catches a theme or an opacity the worker asks of the overlay never answered to its caller, or never switching the
    // palette.
    let (mut harness, _) = program()?;
    run(&mut harness, 3);

    let themed = called(&mut harness, "set_theme", &ChooseTheme::naming(Theme::Stone))?;
    let opacitied = called(&mut harness, "set_opacity", &ChooseOpacity::naming(Opacity::Solid))?;
    let overlay = overlay_of(&mut harness)?;

    assert_eq!(themed, Ok(()));
    assert_eq!(opacitied, Ok(()));
    assert_eq!(harness.state(overlay)?.palette, Palette::of(Theme::Stone, Opacity::Solid));

    Ok(())
}

/// Config for [`SilentWorker`].
#[derive(Plain)]
#[kind(name = "aether.overlay.test.silent_config")]
struct SilentConfig;

/// Context for [`SilentWorker`]'s tool offer.
#[derive(Plain)]
#[kind(name = "aether.overlay.test.silent_offering")]
struct SilentOffering;

/// A tool worker that offers `stall` and holds every call without answering, so a missing console deadline leaves the
/// call running forever.
#[derive(Bound)]
#[kind(name = "aether.overlay.test.silent_worker")]
struct SilentWorker {
    held: Vec<Held<Called>>,
}

#[actor(depends(Tools))]
impl SilentWorker {
    fn begin(_: SilentConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let sheet = ToolSheet::json::<Done>(
            text!("stall"),
            text!("never answers"),
            Output::Value(SchemaNodes::of(&Done::SHAPE)),
        );
        let worker = turn.me().protocol();
        turn.to(path::<Tools>(())).ask(&Offer { tools: vec![sheet], worker }, &SilentOffering)?;

        Ok(Self { held: Vec::new() })
    }

    #[request]
    fn call(&mut self, _: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let (held, later) = turn.hold();
        self.held.push(held);

        Ok(Reply::Later(later))
    }

    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    #[allow(clippy::unused_self, reason = "handler takes &mut self")]
    fn offered(&mut self, _: (Answered<Offered>, SilentOffering)) -> Result<(), Fault> {
        Ok(())
    }
}

impl Bootstrap<Desk> for SilentWorker {
    const SECTION: &'static str = "silent_worker";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), SilentConfig)?;

        Ok(())
    }
}

#[test]
fn a_console_tool_call_whose_worker_never_answers_expires_at_its_deadline() -> Result<(), Unheard> {
    // Catches a console tool call asked with no deadline, leaving "running stall" at the prompt for the life of the
    // program when its worker never answers.
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let built = Desk::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Tools>()
        .root::<SilentWorker>()
        .root::<OverlayHost>();
    let mut harness = Harness::of(built)?;
    let Some(on) = harness.host().kept().windows.first().map(WindowFeed::window) else {
        return Err(Unheard::Program(String::from("the window root opened no window")));
    };
    run(&mut harness, 3);
    for _ in 0..2 {
        key(&mut harness, on, down("Backquote", "`"))?;
        key(&mut harness, on, typed("`"))?;
        run(&mut harness, 3);
    }

    key(&mut harness, on, down("KeyS", "s"))?;
    key(&mut harness, on, typed("stall"))?;
    key(&mut harness, on, down("Enter", "Enter"))?;
    run(&mut harness, 2);

    let overlay = overlay_of(&mut harness)?;
    let running: String = harness.state(overlay)?.console.running().iter().map(|piece| piece.text.as_str()).collect();
    assert!(running.contains("stall"), "call should show as running before deadline: {running:?}");

    harness.advance(super::console::CALL_DEADLINE + CYCLE);
    harness.settle();
    run(&mut harness, 2);

    let state = harness.state(overlay)?;
    let settled: String = state.console.running().iter().map(|piece| piece.text.as_str()).collect();
    let rows: Vec<String> = state.console.rows().map(super::super::console::Row::text).collect();
    assert_eq!(settled, "", "expired call should be cleared from running: {settled:?}");
    assert!(
        rows.iter().any(|row| row.contains("did not answer in time")),
        "timeout refusal should be printed in scrollback: {rows:?}"
    );

    Ok(())
}

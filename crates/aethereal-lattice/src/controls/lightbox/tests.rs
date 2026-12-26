//! End-to-end `Screen::inspect`, `SandboxInput`, WCAG AA contrast, focus-trap, layout-stability, wheel-zoom,
//! drag-to-pan, and stepping contract tests for the unified `Palette`-themed [`Lightbox`] across every [`Theme`].

use super::{
    Lightbox, LightboxAction, LightboxFitMode, LightboxItem, LightboxState, active_control_surface, badge_surface,
    bar_surface, hover_control_surface,
};
use crate::palette::{Ink, Opacity, Palette, Surface, Theme};
use crate::styles::{mono_small, pad, surfaced};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Prepare, Render, Services, Tick, actor};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::frame::Frame;
use aethereal_render::pass::Interface;
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, WindowFormat};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, InlineBlocking, Unbuilt};
use aethereal_ui::pixels::Pixels;
use aethereal_ui::prelude::*;
use aethereal_ui::{
    InspectScreen, LayoutFindingKind, LayoutSeverity, MotionPolicy, SandboxAction, SandboxInput, ScreenInspected,
    Target, Viewport, assert_no_layout_shift, contrast_ratio,
};
use aethereal_window::{
    Button as MouseButton, InitialWindows, Mode, Opening, Over, Pointed, PointerEvent, Surface as WinSurface,
    WindowFeed, Windows,
};
use core::any::Any;
use core::time::Duration;
use std::sync::Arc;

const WIDTH: u32 = 960;
const HEIGHT: u32 = 640;

desk!(
    struct Bench(Kept);
);

#[derive(Default)]
struct Kept {
    windows: Vec<WindowFeed>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<Bench> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Bench, Self>) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let surface = WinSurface { width: WIDTH, height: HEIGHT, scale: 1.0 };
        let window = opening.open(text!("lattice-lightbox"), surface, Mode::Windowed, true);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        let windows = InitialWindows::found(cx, window.window(), &[])?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));
        Ok((windows,))
    }
}

impl Bootstrap<Bench> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Bench, Self>,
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

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "lattice.test.lightbox_config")]
struct LightboxTestConfig {
    window: aethereal_window::WindowId,
}

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "lattice.test.lightbox_set_standalone")]
struct SetStandalone(bool);

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "lattice.test.lightbox_set_theme")]
struct SetTheme(Theme, Opacity);

#[derive(Debug, Clone, Plain)]
#[kind(name = "lattice.test.lightbox_open_deck")]
struct OpenDeck {
    count: u32,
    index: u32,
}

#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "lattice.test.lightbox_close")]
struct CloseDeck;

#[derive(Debug, Clone, Copy, PartialEq, Default, Plain)]
#[kind(name = "lattice.test.lightbox_last_action")]
enum LastAction {
    #[default]
    None,
    Seen(LightboxAction),
}

#[derive(Bound)]
#[kind(name = "lattice.test.lightbox_screen")]
struct LightboxTestScreen {
    palette: Palette,
    standalone: bool,
    lightbox: LightboxState,
    background_clicks: u32,
    actions_count: u32,
    last_action: LastAction,
    ui: Screen,
}

aethereal_ui::style! {
    whole {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
    }
    base_root(p: &Palette): surfaced(p, Surface::Sheet, Ink::Divider) {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        padding: pad(16.0, 16.0, 16.0, 16.0),
    }
    open_btn(p: &Palette): surfaced(p, Surface::Inset, Ink::Divider) {
        width: Length::Pixels(140.0),
        height: Length::Pixels(32.0),
        radius: 4.0,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
    }
}

aethereal_ui::view! { LightboxTestScreen, ui,
    Stack { style: whole,
        Lightbox {
            show: !self.standalone,
            palette: self.palette,
            state: self.lightbox_state(),
            action => self.on_lightbox(),
            Column { style: base_root(&self.palette),
                Button { name: bg_open_btn, style: open_btn(&self.palette), click => self.on_bg_click(),
                    Text { style: mono_small(&self.palette, Ink::Text), "Open Preview" }
                }
            }
        }
        Column { show: self.standalone, style: base_root(&self.palette),
            Button { style: open_btn(&self.palette), click => self.on_bg_click(),
                Text { style: mono_small(&self.palette, Ink::Text), "Open Preview" }
            }
        }
        Lightbox {
            show: self.standalone,
            palette: self.palette,
            state: self.lightbox_state(),
            action => self.on_lightbox(),
        }
    }
}

#[aethereal_ui::events]
impl LightboxTestScreen {
    fn on_bg_click(&mut self) {
        self.background_clicks += 1;
    }

    fn on_lightbox(&mut self, action: LightboxAction) {
        self.actions_count += 1;
        self.last_action = LastAction::Seen(action);
        self.lightbox.apply(action);
    }
}

impl LightboxTestScreen {
    fn lightbox_state(&self) -> LightboxState {
        self.lightbox.clone()
    }
}

fn solid_pixels(width: u32, height: u32, red: u8, green: u8, blue: u8) -> Pixels {
    let pixel_count = (width as usize) * (height as usize);
    let mut bytes = Vec::with_capacity(pixel_count * 4);
    for _ in 0..pixel_count {
        bytes.extend_from_slice(&[red, green, blue, 255]);
    }
    let Ok(pixels) = Pixels::new(width, height, bytes) else {
        panic!("valid RGBA test pixels");
    };

    pixels
}

struct DeckSpec {
    width: u32,
    height: u32,
    rgb: [u8; 3],
    caption: &'static str,
    badge: &'static str,
}

fn deck_items(count: u32) -> Vec<LightboxItem> {
    let specs = [
        DeckSpec {
            width: 640,
            height: 480,
            rgb: [180, 90, 60],
            caption: "Portrait Turnaround — R1",
            badge: "R1 · 290k tris · 0.64 ms",
        },
        DeckSpec {
            width: 800,
            height: 600,
            rgb: [60, 160, 140],
            caption: "Portrait Turnaround — R2",
            badge: "R2 · 274k tris · 0.58 ms",
        },
        DeckSpec {
            width: 1024,
            height: 768,
            rgb: [90, 120, 200],
            caption: "Portrait Turnaround — R3",
            badge: "R3 · 248k tris · 0.51 ms",
        },
    ];
    let mut items = Vec::new();
    for spec in specs.into_iter().take(count as usize) {
        let pixels = solid_pixels(spec.width, spec.height, spec.rgb[0], spec.rgb[1], spec.rgb[2]);
        items.push(LightboxItem::new(pixels, Str::from_static(spec.caption)).with_badge(Str::from_static(spec.badge)));
    }

    items
}

#[actor(with(aethereal_ui::screen))]
impl LightboxTestScreen {
    fn begin(config: LightboxTestConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(Frame::Main(config.window));
        let viewport = Viewport::window(WIDTH, HEIGHT, 1.0);
        let mut ui = Screen::begin(target, viewport, turn)?;
        ui.set_motion_policy(MotionPolicy::Instant);
        Ok(Self {
            palette: Palette::of(Theme::Lichen, Opacity::Solid),
            standalone: false,
            lightbox: LightboxState::default(),
            background_clicks: 0,
            actions_count: 0,
            last_action: LastAction::None,
            ui,
        })
    }

    #[tell]
    fn set_theme(&mut self, msg: SetTheme) -> Result<(), Fault> {
        self.palette = Palette::of(msg.0, msg.1);
        Ok(())
    }

    #[tell]
    fn set_standalone(&mut self, msg: SetStandalone) -> Result<(), Fault> {
        self.standalone = msg.0;
        Ok(())
    }

    #[tell]
    fn open_deck(&mut self, msg: OpenDeck) -> Result<(), Fault> {
        self.lightbox.open_at(deck_items(msg.count), msg.index as usize);
        Ok(())
    }

    #[tell]
    fn close_deck(&mut self, _: CloseDeck) -> Result<(), Fault> {
        self.lightbox.close();
        Ok(())
    }
}

impl Controls for LightboxTestScreen {}

impl Bootstrap<Bench> for LightboxTestScreen {
    const SECTION: &'static str = "lightbox_test";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), LightboxTestConfig { window: windows.first().id() })?;
        Ok(())
    }
}

fn boot(standalone: bool) -> Result<(Harness<Bench>, ActorRef<LightboxTestScreen>), Unheard> {
    let settings = EngineSettings { blob_bytes: 1 << 24, ..Default::default() };
    let program = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<LightboxTestScreen>();
    let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let actor = harness.root::<LightboxTestScreen>();
    if standalone {
        harness.tell(actor, &SetStandalone(true))?;
    }
    run_frames(&mut harness, 4);

    Ok((harness, actor))
}

fn run_frames(harness: &mut Harness<Bench>, frames: usize) {
    harness.settle();
    for _ in 0..frames {
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }
}

fn inspect(harness: &mut Harness<Bench>, actor: ActorRef<LightboxTestScreen>) -> Result<ScreenInspected, Unheard> {
    let asked = harness.ask(actor, &InspectScreen { focus_path: None, include_non_interactive: true })?;
    let Answered::Yes(report) = harness.answer(asked)? else {
        return Err(Unheard::Program(String::from("InspectScreen unanswered")));
    };

    Ok(report)
}

fn send_action(
    harness: &mut Harness<Bench>,
    actor: ActorRef<LightboxTestScreen>,
    action: SandboxAction,
) -> Result<(), Unheard> {
    let asked = harness.ask(actor, &SandboxInput { action })?;
    let _ = harness.answer(asked)?;
    run_frames(harness, 3);

    Ok(())
}

fn canvas_entry_of(screen: &Screen, report: &ScreenInspected) -> u32 {
    let Some(node) = report.nodes.iter().find(|n| n.name.as_deref() == Some("lightbox-canvas")) else {
        panic!("expected named node `lightbox-canvas`");
    };
    let mut segments = Vec::new();
    for part in node.path.as_str().split('/') {
        let Ok(place) = part.parse::<u32>() else {
            panic!("numeric place segment in `{}`", node.path.as_str());
        };
        segments.push(Segment::Place(place));
    }
    let canvas_path = KeyPath::of(&segments);
    let Some(entry) = screen.hit_entry(&canvas_path) else {
        panic!("expected hit entry for `lightbox-canvas`");
    };

    entry
}

fn node_rect(report: &ScreenInspected, name: &str) -> Rect2 {
    let Some(node) = report.nodes.iter().find(|node| node.name.as_deref() == Some(name)) else {
        panic!("expected named node `{name}` in inspect report");
    };

    node.rect
}

fn assert_clean_lightbox_audit(report: &ScreenInspected, context: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|f| f.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{context}: expected zero Screen::inspect errors, got: {errors:?}");
    let blends: Vec<_> = report.findings.iter().filter(|f| f.kind == LayoutFindingKind::PopupSurfaceBlend).collect();
    assert!(blends.is_empty(), "{context}: expected zero PopupSurfaceBlend findings, got: {blends:?}");
    let low_contrast: Vec<_> =
        report.findings.iter().filter(|f| f.kind == LayoutFindingKind::LowContrastText).collect();
    assert!(low_contrast.is_empty(), "{context}: expected zero LowContrastText findings, got: {low_contrast:?}");
}

#[test]
fn palette_lightbox_tokens_meet_wcag_aa_contrast_across_every_theme_and_opacity() {
    // Catches any Lightbox text/surface role pair dropping below WCAG AA 4.5:1 on any Theme or Opacity preset.
    for theme in Theme::ALL {
        for opacity in Opacity::ALL {
            let palette = Palette::of(theme, opacity);
            let bar = bar_surface(&palette);
            let badge = badge_surface(&palette);
            let active = active_control_surface(&palette);
            let hover = hover_control_surface(&palette);
            let text_ink = palette.ink(Ink::Text);
            let dim_ink = palette.ink(Ink::Dim);
            let lichen_ink = palette.ink(Ink::Lichen);

            assert_eq!(bar.alpha, 1.0, "{theme:?}/{opacity:?}: bar surface must be opaque");
            assert!(contrast_ratio(text_ink, bar) >= 4.5, "{theme:?}/{opacity:?}: Ink::Text on bar contrast < 4.5");
            assert!(contrast_ratio(dim_ink, bar) >= 4.5, "{theme:?}/{opacity:?}: Ink::Dim on bar contrast < 4.5");
            assert!(contrast_ratio(dim_ink, badge) >= 4.5, "{theme:?}/{opacity:?}: Ink::Dim on badge contrast < 4.5");
            assert!(
                contrast_ratio(lichen_ink, active) >= 4.5,
                "{theme:?}/{opacity:?}: Ink::Lichen on active toggle contrast < 4.5",
            );
            assert!(
                contrast_ratio(text_ink, hover) >= 4.5,
                "{theme:?}/{opacity:?}: Ink::Text on hover button contrast < 4.5",
            );
        }
    }
}

#[test]
fn modal_blocking_focus_trap_dismissal_and_stepping_hold_in_lattice_lightbox() -> Result<(), Unheard> {
    // Catches background clicks leaking through open modal, stale background focus surviving open, Tab escaping
    // modal, frame bar clicks dismissing modal, Escape/Close/scrim failing to close, or Prev/Next layout shift.
    let (mut harness, actor) = boot(false)?;

    let closed_report = inspect(&mut harness, actor)?;
    let bg_rect = node_rect(&closed_report, "bg_open_btn");
    let bg_center = (bg_rect.min + bg_rect.max) * 0.5;
    send_action(&mut harness, actor, SandboxAction::ClickAt { at: bg_center })?;
    assert_eq!(harness.state(actor)?.background_clicks, 1);

    harness.tell(actor, &OpenDeck { count: 1, index: 0 })?;
    run_frames(&mut harness, 4);

    let single_snapshot = inspect(&mut harness, actor)?;
    assert!(single_snapshot.focused_path.is_none(), "opening modal Lightbox must clear stale background focus");
    assert!(
        single_snapshot.nodes.iter().any(|n| n.name.as_deref() == Some("lightbox-prev")),
        "Prev button must stay mounted (disabled) when len == 1",
    );
    assert!(
        single_snapshot.nodes.iter().any(|n| n.name.as_deref() == Some("lightbox-next")),
        "Next button must stay mounted (disabled) when len == 1",
    );

    // Tab must stay trapped inside modal controls and never return to bg-open-btn.
    for _ in 0..8 {
        send_action(&mut harness, actor, SandboxAction::Key { code: text!("Tab"), key: text!("Tab") })?;
        let report = inspect(&mut harness, actor)?;
        let focused = report.focused_path.as_deref();
        assert!(focused.is_some(), "Tab inside open Lightbox must focus a modal control");
        let focused_node = report.nodes.iter().find(|n| Some(n.path.as_str()) == focused);
        assert_ne!(
            focused_node.and_then(|n| n.name.as_deref()),
            Some("bg_open_btn"),
            "Tab must never escape modal onto background widgets",
        );
    }

    // Disabled Prev / Next on single-item deck raise nothing.
    let before_disabled_clicks = harness.state(actor)?.actions_count;
    send_action(&mut harness, actor, SandboxAction::ClickLabel { text: text!("Next") })?;
    send_action(&mut harness, actor, SandboxAction::ClickLabel { text: text!("Prev") })?;
    assert_eq!(harness.state(actor)?.actions_count, before_disabled_clicks);

    // Switch to 3-item deck: zero layout shift on tracked controls.
    harness.tell(actor, &OpenDeck { count: 3, index: 0 })?;
    run_frames(&mut harness, 4);
    let multi_snapshot = inspect(&mut harness, actor)?;
    let tracked: Vec<Str> = ["lightbox-prev", "lightbox-counter", "lightbox-next", "lightbox-fit", "lightbox-actual"]
        .into_iter()
        .filter_map(|name| {
            single_snapshot.nodes.iter().find(|n| n.name.as_deref() == Some(name)).map(|n| n.path.clone())
        })
        .collect();
    let tracked_refs: Vec<&str> = tracked.iter().map(Str::as_str).collect();
    assert_no_layout_shift(&single_snapshot, &multi_snapshot, &tracked_refs);

    // Clicking empty top-bar chrome stays open.
    let top_bar = node_rect(&multi_snapshot, "lightbox-top-bar");
    let top_bar_center = (top_bar.min + top_bar.max) * 0.5;
    send_action(&mut harness, actor, SandboxAction::ClickAt { at: top_bar_center })?;
    assert!(harness.state(actor)?.lightbox.is_open(), "clicking modal chrome bar must stay open");

    // Keyboard ArrowRight / ArrowLeft, Prev / Next buttons, and +, -, 1, 0 shortcuts.
    send_action(&mut harness, actor, SandboxAction::Key { code: text!("ArrowRight"), key: text!("ArrowRight") })?;
    assert_eq!(harness.state(actor)?.lightbox.active_index, 1);
    send_action(&mut harness, actor, SandboxAction::Key { code: text!("ArrowRight"), key: text!("ArrowRight") })?;
    assert_eq!(harness.state(actor)?.lightbox.active_index, 2);
    send_action(&mut harness, actor, SandboxAction::Key { code: text!("ArrowLeft"), key: text!("ArrowLeft") })?;
    assert_eq!(harness.state(actor)?.lightbox.active_index, 1);

    send_action(&mut harness, actor, SandboxAction::ClickLabel { text: text!("Prev") })?;
    assert_eq!(harness.state(actor)?.lightbox.active_index, 0);
    send_action(&mut harness, actor, SandboxAction::ClickLabel { text: text!("Next") })?;
    assert_eq!(harness.state(actor)?.lightbox.active_index, 1);

    send_action(&mut harness, actor, SandboxAction::Key { code: text!("Equal"), key: text!("+") })?;
    assert!((harness.state(actor)?.lightbox.zoom - 1.25).abs() < 1.0e-4);
    send_action(&mut harness, actor, SandboxAction::Key { code: text!("Minus"), key: text!("-") })?;
    assert!((harness.state(actor)?.lightbox.zoom - 1.0).abs() < 1.0e-4);
    send_action(&mut harness, actor, SandboxAction::Key { code: text!("Digit1"), key: text!("1") })?;
    assert_eq!(harness.state(actor)?.lightbox.fit_mode, LightboxFitMode::ActualPixels);
    send_action(&mut harness, actor, SandboxAction::Key { code: text!("Digit0"), key: text!("0") })?;
    assert_eq!(harness.state(actor)?.lightbox.fit_mode, LightboxFitMode::Fit);

    // Clicking background button while open hits the backdrop scrim (closes Lightbox) without clicking bg.
    send_action(&mut harness, actor, SandboxAction::ClickAt { at: bg_center })?;
    assert_eq!(harness.state(actor)?.background_clicks, 1, "background button must stay inert while modal is open");
    assert!(!harness.state(actor)?.lightbox.is_open(), "outside scrim click must close Lightbox");
    assert_eq!(harness.state(actor)?.last_action, LastAction::Seen(LightboxAction::Closed));

    // Reopen and dismiss via Close button.
    harness.tell(actor, &OpenDeck { count: 3, index: 0 })?;
    run_frames(&mut harness, 4);
    send_action(&mut harness, actor, SandboxAction::ClickLabel { text: text!("Close") })?;
    assert!(!harness.state(actor)?.lightbox.is_open());
    assert_eq!(harness.state(actor)?.last_action, LastAction::Seen(LightboxAction::Closed));

    // Reopen and dismiss via Escape.
    harness.tell(actor, &OpenDeck { count: 3, index: 0 })?;
    run_frames(&mut harness, 4);
    send_action(&mut harness, actor, SandboxAction::Key { code: text!("Escape"), key: text!("Escape") })?;
    assert!(!harness.state(actor)?.lightbox.is_open());
    assert_eq!(harness.state(actor)?.last_action, LastAction::Seen(LightboxAction::Closed));

    Ok(())
}

#[test]
fn wheel_zoom_drag_pan_and_strict_audit_pass_across_all_four_themes() -> Result<(), Unheard> {
    // Catches visual blend, low contrast, wheel zoom, or drag-pan regressions on Lichen, Slate, Stone, or Bloom.
    let (mut harness, actor) = boot(false)?;

    for theme in Theme::ALL {
        harness.tell(actor, &SetTheme(theme, Opacity::Translucent))?;
        harness.tell(actor, &OpenDeck { count: 3, index: 1 })?;
        run_frames(&mut harness, 4);

        let open_report = inspect(&mut harness, actor)?;
        assert_clean_lightbox_audit(&open_report, &format!("{theme:?} Lightbox open"));

        let canvas_rect = node_rect(&open_report, "lightbox-canvas");
        let canvas_center = (canvas_rect.min + canvas_rect.max) * 0.5;
        send_action(&mut harness, actor, SandboxAction::WheelAt { at: canvas_center, delta: Vec2::new(0.0, -80.0) })?;
        let expected_zoom = 1.25_f32 * 1.25_f32;
        assert!(
            (harness.state(actor)?.lightbox.zoom - expected_zoom).abs() < 1.0e-3,
            "{theme:?}: wheel up must zoom canvas in",
        );

        let moved = canvas_center + Vec2::new(45.0, -30.0);
        let entry = canvas_entry_of(&harness.state(actor)?.ui, &open_report);
        let window = harness.host().kept().windows[0].window();
        for event in [
            PointerEvent::PointerDown { x: canvas_center.x, y: canvas_center.y, button: MouseButton::Main },
            PointerEvent::PointerMoved { x: moved.x, y: moved.y },
            PointerEvent::PointerUp { x: moved.x, y: moved.y, button: MouseButton::Main, over: Over::Nothing },
        ] {
            harness.tell(actor, &Pointed { window, entry, event })?;
            run_frames(&mut harness, 1);
        }
        run_frames(&mut harness, 2);
        assert!(harness.state(actor)?.lightbox.pan.x > 0.0, "{theme:?}: drag right must pan right");
        assert!(harness.state(actor)?.lightbox.pan.y < 0.0, "{theme:?}: drag up must pan up");

        let panned_report = inspect(&mut harness, actor)?;
        assert_clean_lightbox_audit(&panned_report, &format!("{theme:?} Lightbox zoomed and panned"));

        harness.tell(actor, &CloseDeck)?;
        run_frames(&mut harness, 3);
    }

    Ok(())
}

#[test]
fn standalone_sibling_mounting_audits_cleanly_and_dismisses_on_escape() -> Result<(), Unheard> {
    // Catches Lightbox mounted as a childless sibling inside a root Stack (as in Desk and TicketBar) failing to open,
    // failing strict audit, or failing to dismiss on Escape.
    let (mut harness, actor) = boot(true)?;

    harness.tell(actor, &OpenDeck { count: 3, index: 0 })?;
    run_frames(&mut harness, 4);

    let report = inspect(&mut harness, actor)?;
    assert!(
        report.nodes.iter().any(|n| n.name.as_deref() == Some("lightbox-frame")),
        "standalone sibling Lightbox must mount modal frame without anchor children",
    );
    assert_clean_lightbox_audit(&report, "Standalone sibling Lightbox open");

    send_action(&mut harness, actor, SandboxAction::Key { code: text!("Escape"), key: text!("Escape") })?;
    assert!(!harness.state(actor)?.lightbox.is_open(), "Escape must close standalone sibling Lightbox");

    Ok(())
}

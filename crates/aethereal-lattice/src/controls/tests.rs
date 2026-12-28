//! Universal UI/UX behavioral and `Screen::inspect` contract tests for `aethereal-lattice` controls across all themes.
//!
//! Runs a real `#[actor(with(aethereal_ui::screen))]` actor on `wgpu::Device::noop` via
//! `aethereal_substrate::harness::Harness` and verifies that `Dropdown`, `ActionMenu`, `ContextMenu`, `ModalDialog`,
//! and `Ghost`/`Disabled` tones enforce consistent open/close/dismiss/blocking/contrast/elevation behavior on every
//! [`Theme`].

use super::{
    ActionButton, ActionMenu, ActionRole, ActionState, Chosen, ChromeButton, ContextMenu, Disclosure, Dropdown,
    IconButton, MenuChosen, MenuItemSpec, MenuItems, ModalAction, ModalDialog, Options, SPINNER_PERIOD_MILLIS, Spinner,
    SpinnerSize, Tone,
};
use crate::icons::Icon;
use crate::palette::{Ink, Opacity, Palette, Surface, Theme};
use crate::styles::{gap, mono_small, pad, surfaced};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Prepare, Render, Services, Tick, actor};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_math::Vec2;
use aethereal_render::frame::Frame;
use aethereal_render::pass::Interface;
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, WindowFormat};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, InlineBlocking, Unbuilt};
use aethereal_ui::prelude::*;
use aethereal_ui::{
    InspectScreen, LayoutFindingKind, LayoutSeverity, SandboxAction, SandboxInput, ScreenInspected, Target, Viewport,
};
use aethereal_window::{
    Button as MouseButton, InitialWindows, Mode, Opening, Over, Pointed, PointerEvent, Surface as WinSurface,
    WindowFeed, WindowId, Windows,
};
use core::any::Any;
use core::time::Duration;
use std::sync::Arc;

const WIDTH: u32 = 800;
const HEIGHT: u32 = 600;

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
        let window = opening.open(text!("lattice-contract"), surface, Mode::Windowed, true);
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

#[derive(Debug, Clone, Plain)]
#[kind(name = "lattice.test.set_theme")]
struct SetTheme(Theme);

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "lattice.test.wake_tooltip")]
struct WakeTooltip {
    path: KeyPath,
    hover: u64,
}

#[derive(Debug, Clone, Plain)]
#[kind(name = "lattice.test.contract_config")]
struct ContractConfig {
    window: WindowId,
}

#[derive(Debug, Bound)]
#[kind(name = "lattice.test.contract_screen")]
struct ContractScreen {
    palette: Palette,
    chosen_dropdown: u32,
    chosen_action: u32,
    chosen_context: u32,
    modal_action: u32,
    behind_clicks: u32,
    ui: Screen,
}

aethereal_ui::style! {
    sheet_root(p: &Palette): surfaced(p, Surface::Sheet, Ink::Divider) {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        padding: pad(24.0, 24.0, 24.0, 24.0),
        gap: gap(0.0, 14.0),
        align_items: Alignment::Start,
    }
    controls_row {
        gap: gap(12.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
}

aethereal_ui::view! { ContractScreen, ui,
    Column { style: sheet_root(&self.palette),
        Row { style: controls_row,
            ChromeButton {
                palette: self.palette,
                tone: Tone::Neutral,
                tooltip: "Trigger behind target",
                click => self.on_behind_click(),
                "Behind Target"
            }
            ChromeButton {
                palette: self.palette,
                tone: Tone::Ghost,
                click => self.on_behind_click(),
                "Quiet Ghost"
            }
            Dropdown {
                palette: self.palette,
                options: self.dropdown_options(),
                chosen: self.chosen_dropdown,
                choose => self.on_dropdown(),
            }
            ActionMenu {
                palette: self.palette,
                label: "Actions",
                tone: Tone::Ghost,
                side: Side::Below,
                entries: self.menu_items(),
                choose => self.on_action_menu(),
            }
            ContextMenu {
                palette: self.palette,
                label: "Right Click Target",
                tone: Tone::Raised,
                entries: self.menu_items(),
                choose => self.on_context_menu(),
            }
            ModalDialog {
                palette: self.palette,
                trigger_label: "Open Modal",
                trigger_tone: Tone::Danger,
                title: "Confirm Action",
                body: "This modal blocks background clicks and closes on Escape.",
                confirm_label: "Confirm",
                confirm_tone: Tone::Danger,
                action => self.on_modal(),
            }
        }
    }
}

impl Controls for ContractScreen {}

#[aethereal_ui::events]
impl ContractScreen {
    const fn on_dropdown(&mut self, chosen: Chosen) {
        self.chosen_dropdown = chosen.0;
    }

    const fn on_action_menu(&mut self, chosen: MenuChosen) {
        self.chosen_action = chosen.0;
    }

    const fn on_context_menu(&mut self, chosen: MenuChosen) {
        self.chosen_context = chosen.0;
    }

    const fn on_modal(&mut self, action: ModalAction) {
        self.modal_action = match action {
            ModalAction::Confirmed => 1,
            ModalAction::Cancelled => 2,
        };
    }

    const fn on_behind_click(&mut self) {
        self.behind_clicks += 1;
    }
}

impl ContractScreen {
    #[allow(clippy::unused_self, reason = "called via self.method() in view! markup")]
    fn dropdown_options(&self) -> Options {
        ["Alpha", "Beta", "Gamma"].into_iter().collect()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() in view! markup")]
    fn menu_items(&self) -> MenuItems {
        [
            MenuItemSpec::action(10, "Rename"),
            MenuItemSpec::action(11, "Unavailable").enabled(false),
            MenuItemSpec::danger(12, "Delete"),
        ]
        .into_iter()
        .collect()
    }
}

#[actor(with(aethereal_ui::screen))]
impl ContractScreen {
    fn begin(config: ContractConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(Frame::Main(config.window));
        let viewport = Viewport::window(WIDTH, HEIGHT, 1.0);
        let ui = Screen::begin(target, viewport, turn)?;
        Ok(Self {
            palette: Palette::of(Theme::Lichen, Opacity::Solid),
            chosen_dropdown: 0,
            chosen_action: 0,
            chosen_context: 0,
            modal_action: 0,
            behind_clicks: 0,
            ui,
        })
    }

    #[tell]
    fn set_theme(&mut self, msg: SetTheme) -> Result<(), Fault> {
        self.palette = Palette::of(msg.0, Opacity::Solid);
        Ok(())
    }

    #[tell]
    fn wake_tooltip(&mut self, msg: WakeTooltip) -> Result<(), Fault> {
        let _ = self.ui.slept(
            Answered::Yes(aethereal_actor::Slept),
            aethereal_ui::Tipping::Tooltip { path: msg.path, hover: msg.hover },
        );
        Ok(())
    }
}

impl Bootstrap<Bench> for ContractScreen {
    const SECTION: &'static str = "contract";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), ContractConfig { window: windows.first().id() })?;
        Ok(())
    }
}

fn boot_contract() -> Result<(Harness<Bench>, ActorRef<ContractScreen>, WindowId), Unheard> {
    let settings = EngineSettings { blob_bytes: 1 << 24, ..Default::default() };
    let program = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<ContractScreen>();
    let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let window = harness.host().kept().windows[0].window();
    let actor = harness.root::<ContractScreen>();
    run_frames(&mut harness, 4);
    Ok((harness, actor, window))
}

fn run_frames(harness: &mut Harness<Bench>, frames: usize) {
    harness.settle();
    for _ in 0..frames {
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }
}

fn inspect(harness: &mut Harness<Bench>, actor: ActorRef<ContractScreen>) -> Result<ScreenInspected, Unheard> {
    let asked = harness.ask(actor, &InspectScreen::default())?;
    let Answered::Yes(report) = harness.answer(asked)? else {
        return Err(Unheard::Program(String::from("InspectScreen unanswered")));
    };
    Ok(report)
}

fn send_action(
    harness: &mut Harness<Bench>,
    actor: ActorRef<ContractScreen>,
    action: SandboxAction,
) -> Result<(), Unheard> {
    let asked = harness.ask(actor, &SandboxInput { action })?;
    let _ = harness.answer(asked)?;
    run_frames(harness, 3);
    Ok(())
}

fn assert_no_audit_errors(report: &ScreenInspected, context: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|f| f.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{context}: expected zero Screen::inspect errors, got: {errors:?}");
    let blends: Vec<_> = report.findings.iter().filter(|f| f.kind == LayoutFindingKind::PopupSurfaceBlend).collect();
    assert!(blends.is_empty(), "{context}: expected zero PopupSurfaceBlend findings, got: {blends:?}");
}

fn find_path_by_text(report: &ScreenInspected, needle: &str) -> Str {
    report
        .nodes
        .iter()
        .filter(|node| node.text.as_str().contains(needle) && node.interactive)
        .max_by_key(|node| (node.text.as_str() == needle, node.path.len()))
        .unwrap_or_else(|| panic!("expected interactive node containing `{needle}` in {:?}", report.nodes))
        .path
        .clone()
}

fn find_node_center(report: &ScreenInspected, needle: &str) -> Vec2 {
    let node = report
        .nodes
        .iter()
        .filter(|node| node.text.as_str().contains(needle))
        .max_by_key(|node| (node.text.as_str() == needle, node.path.len()))
        .unwrap_or_else(|| panic!("expected node containing `{needle}` in {:?}", report.nodes));
    Vec2::new((node.rect.min.x + node.rect.max.x) * 0.5, (node.rect.min.y + node.rect.max.y) * 0.5)
}

fn verify_dropdown_contract(
    harness: &mut Harness<Bench>,
    actor: ActorRef<ContractScreen>,
    theme: Theme,
) -> Result<(), Unheard> {
    let base = inspect(harness, actor)?;
    let drop_trigger = find_path_by_text(&base, "Alpha");
    send_action(harness, actor, SandboxAction::ClickPath { path: drop_trigger.clone() })?;
    let drop_open = inspect(harness, actor)?;
    assert_no_audit_errors(&drop_open, &format!("{theme:?} dropdown open"));
    assert!(drop_open.nodes.iter().any(|n| n.text.as_str() == "Beta"), "{theme:?}: dropdown must open");

    send_action(harness, actor, SandboxAction::ClickAt { at: Vec2::new(760.0, 560.0) })?;
    assert!(!inspect(harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Beta"));

    send_action(harness, actor, SandboxAction::ClickPath { path: drop_trigger.clone() })?;
    send_action(
        harness,
        actor,
        SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
    )?;
    assert!(!inspect(harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Beta"));

    send_action(harness, actor, SandboxAction::ClickPath { path: drop_trigger })?;
    let reopen = inspect(harness, actor)?;
    let beta = find_path_by_text(&reopen, "Beta");
    send_action(harness, actor, SandboxAction::ClickPath { path: beta })?;
    assert_eq!(harness.state(actor)?.chosen_dropdown, 1);
    let after_beta = inspect(harness, actor)?;
    assert!(!after_beta.nodes.iter().any(|n| n.text.as_str() == "Gamma"));

    // Reset choice to 0 for next theme.
    let beta_trigger = find_path_by_text(&after_beta, "Beta");
    send_action(harness, actor, SandboxAction::ClickPath { path: beta_trigger })?;
    let reset = inspect(harness, actor)?;
    let alpha = find_path_by_text(&reset, "Alpha");
    send_action(harness, actor, SandboxAction::ClickPath { path: alpha })
}

fn verify_menus_and_modal_contract(
    harness: &mut Harness<Bench>,
    actor: ActorRef<ContractScreen>,
    window: WindowId,
    theme: Theme,
) -> Result<(), Unheard> {
    let base = inspect(harness, actor)?;
    let action_trigger = find_path_by_text(&base, "Actions");
    send_action(harness, actor, SandboxAction::ClickPath { path: action_trigger })?;
    let menu_open = inspect(harness, actor)?;
    assert_no_audit_errors(&menu_open, &format!("{theme:?} action menu open"));
    assert!(menu_open.nodes.iter().any(|n| n.text.as_str() == "Unavailable"));

    let disabled_pt = find_node_center(&menu_open, "Unavailable");
    send_action(harness, actor, SandboxAction::ClickAt { at: disabled_pt })?;
    let after_disabled = inspect(harness, actor)?;
    assert!(
        after_disabled.nodes.iter().any(|n| n.text.as_str() == "Rename"),
        "{theme:?}: clicking disabled menu row must keep menu open",
    );

    let rename = find_path_by_text(&after_disabled, "Rename");
    send_action(harness, actor, SandboxAction::ClickPath { path: rename })?;
    assert_eq!(harness.state(actor)?.chosen_action, 10);
    assert!(!inspect(harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Delete"));

    // Right-click ContextMenu opens at cursor with zero audit errors and closes on Escape.
    let current = inspect(harness, actor)?;
    let ctx_path = current
        .nodes
        .iter()
        .find(|n| n.text.as_str().contains("Right Click Target"))
        .expect("context menu target")
        .path
        .clone();
    let ctx_pt = find_node_center(&current, "Right Click Target");
    let parsed_path = parse_key_path(&ctx_path);
    let entry = harness.state(actor)?.ui.hit_entry(&parsed_path).expect("context menu hit entry");
    harness.tell(
        actor,
        &Pointed {
            window,
            entry,
            event: PointerEvent::PointerDown { x: ctx_pt.x, y: ctx_pt.y, button: MouseButton::Secondary },
        },
    )?;
    harness.tell(
        actor,
        &Pointed {
            window,
            entry,
            event: PointerEvent::PointerUp {
                x: ctx_pt.x,
                y: ctx_pt.y,
                button: MouseButton::Secondary,
                over: Over::Nothing,
            },
        },
    )?;
    run_frames(harness, 3);
    let ctx_open = inspect(harness, actor)?;
    assert_no_audit_errors(&ctx_open, &format!("{theme:?} context menu open"));
    assert!(ctx_open.nodes.iter().any(|n| n.text.as_str() == "Delete"));
    send_action(
        harness,
        actor,
        SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
    )?;
    assert!(!inspect(harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Delete"));

    // ModalDialog blocks behind clicks, passes audit across all themes, confirms & closes.
    let before_behind = harness.state(actor)?.behind_clicks;
    let modal_trigger = find_path_by_text(&inspect(harness, actor)?, "Open Modal");
    send_action(harness, actor, SandboxAction::ClickPath { path: modal_trigger })?;
    let modal_open = inspect(harness, actor)?;
    assert_no_audit_errors(&modal_open, &format!("{theme:?} modal open"));
    let modal_title =
        modal_open.nodes.iter().find(|n| n.text.as_str() == "Confirm Action").expect("modal dialog title visible");
    let modal_center_x = (modal_title.rect.min.x + modal_title.rect.max.x) * 0.5;
    let modal_center_y = (modal_title.rect.min.y + modal_title.rect.max.y) * 0.5;
    assert!(
        (modal_center_x - 450.0).abs() < 120.0 && (modal_center_y - 350.0).abs() < 120.0,
        "{theme:?}: ModalDialog should open centered in viewport, got ({modal_center_x}, {modal_center_y})"
    );

    let behind_pt = find_node_center(&base, "Behind Target");
    send_action(harness, actor, SandboxAction::ClickAt { at: behind_pt })?;
    assert_eq!(harness.state(actor)?.behind_clicks, before_behind, "{theme:?}: modal must block behind clicks");

    let cur = inspect(harness, actor)?;
    if !cur.nodes.iter().any(|n| n.text.as_str() == "Confirm Action") {
        let modal_trigger = find_path_by_text(&cur, "Open Modal");
        send_action(harness, actor, SandboxAction::ClickPath { path: modal_trigger })?;
    }
    let modal_ready = inspect(harness, actor)?;
    let confirm_btn = find_path_by_text(&modal_ready, "Confirm");
    send_action(harness, actor, SandboxAction::ClickPath { path: confirm_btn })?;
    assert_eq!(harness.state(actor)?.modal_action, 1);
    assert!(!inspect(harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Confirm Action"));
    Ok(())
}

#[test]
fn lattice_overlay_controls_obey_universal_behavior_and_audit_across_all_themes() -> Result<(), Unheard> {
    let (mut harness, actor, window) = boot_contract()?;

    for theme in Theme::ALL {
        harness.tell(actor, &SetTheme(theme))?;
        run_frames(&mut harness, 3);
        let base = inspect(&mut harness, actor)?;
        assert_no_audit_errors(&base, &format!("{theme:?} base"));
        verify_dropdown_contract(&mut harness, actor, theme)?;
        verify_menus_and_modal_contract(&mut harness, actor, window, theme)?;
    }

    Ok(())
}

fn parse_key_path(formatted: &str) -> KeyPath {
    let segments: Vec<Segment> = formatted
        .split('/')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let index = part.parse::<u32>().unwrap_or_else(|_| panic!("expected numeric segment in {formatted}"));
            Segment::Place(index)
        })
        .collect();
    KeyPath::of(&segments)
}

#[test]
fn lattice_menus_and_dropdown_support_arrow_home_end_and_enter_keyboard_selection() -> Result<(), Unheard> {
    let (mut harness, actor, window) = boot_contract()?;

    // 1. Dropdown ("Alpha", "Beta", "Gamma"): open -> ArrowDown x3 -> Enter selects "Gamma" (index 2) and closes.
    let base = inspect(&mut harness, actor)?;
    let trigger = find_path_by_text(&base, "Alpha ↓");
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: trigger })?;
    assert!(inspect(&mut harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Gamma"));

    for key in ["ArrowDown", "ArrowDown", "ArrowDown", "Enter"] {
        send_action(
            &mut harness,
            actor,
            SandboxAction::Key { code: Str::from_static(key), key: Str::from_static(key) },
        )?;
    }
    assert_eq!(harness.state(actor)?.chosen_dropdown, 2, "ArrowDown x3 + Enter selects index 2 (Gamma)");
    assert!(
        !inspect(&mut harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Beta"),
        "Enter closes Dropdown menu after selection"
    );

    // 2. ActionMenu: disabled item ("Unavailable", id=11) is skipped by ArrowDown -> lands on "Delete" (id=12).
    let actions_trigger = find_path_by_text(&inspect(&mut harness, actor)?, "Actions");
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: actions_trigger })?;
    assert!(inspect(&mut harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Delete"));

    for key in ["ArrowDown", "ArrowDown", "Enter"] {
        send_action(
            &mut harness,
            actor,
            SandboxAction::Key { code: Str::from_static(key), key: Str::from_static(key) },
        )?;
    }
    assert_eq!(
        harness.state(actor)?.chosen_action,
        12,
        "ArrowDown skips disabled middle item and selects Delete (id=12)"
    );
    assert!(
        !inspect(&mut harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Rename"),
        "Enter closes ActionMenu after selection"
    );

    // 3. ContextMenu: right-click -> Home -> Enter selects first enabled item ("Rename", id=10) and closes.
    let current = inspect(&mut harness, actor)?;
    let ctx_path = current
        .nodes
        .iter()
        .find(|n| n.text.as_str().contains("Right Click Target"))
        .expect("context menu target")
        .path
        .clone();
    let ctx_pt = find_node_center(&current, "Right Click Target");
    let parsed_path = parse_key_path(&ctx_path);
    let entry = harness.state(actor)?.ui.hit_entry(&parsed_path).expect("context menu hit entry");
    harness.tell(
        actor,
        &Pointed {
            window,
            entry,
            event: PointerEvent::PointerDown { x: ctx_pt.x, y: ctx_pt.y, button: MouseButton::Secondary },
        },
    )?;
    harness.tell(
        actor,
        &Pointed {
            window,
            entry,
            event: PointerEvent::PointerUp {
                x: ctx_pt.x,
                y: ctx_pt.y,
                button: MouseButton::Secondary,
                over: Over::Nothing,
            },
        },
    )?;
    run_frames(&mut harness, 3);
    assert!(inspect(&mut harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Delete"));

    for key in ["Home", "Enter"] {
        send_action(
            &mut harness,
            actor,
            SandboxAction::Key { code: Str::from_static(key), key: Str::from_static(key) },
        )?;
    }
    assert_eq!(harness.state(actor)?.chosen_context, 10, "Home + Enter selects Rename (id=10)");
    assert!(
        !inspect(&mut harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Delete"),
        "Enter closes ContextMenu after selection"
    );
    Ok(())
}

#[test]
fn tooltip_shorthand_reveals_on_hover_with_zero_contrast_or_layout_findings() -> Result<(), Unheard> {
    // Catches default `tooltip:` shorthand failing to enter Tip::Waiting on hover, failing to reveal its popup box
    // when the hover sleep completes, or emitting PopupSurfaceBlend/LowContrastText audit findings across themes.
    let (mut harness, actor, _window) = boot_contract()?;

    for (index, theme) in Theme::ALL.into_iter().enumerate() {
        harness.tell(actor, &SetTheme(theme))?;
        run_frames(&mut harness, 3);

        // Move pointer away first so each theme starts a fresh hover sequence.
        send_action(&mut harness, actor, SandboxAction::HoverAt { at: Vec2::new(1.0, 1.0) })?;
        let baseline = inspect(&mut harness, actor)?;
        let target = baseline
            .nodes
            .iter()
            .find(|node| node.text.as_str() == "Behind Target")
            .expect("Behind Target button in contract screen");
        let center =
            Vec2::new((target.rect.min.x + target.rect.max.x) * 0.5, (target.rect.min.y + target.rect.max.y) * 0.5);

        send_action(&mut harness, actor, SandboxAction::HoverAt { at: center })?;
        let tooltip_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Place(0)]);
        let hover = u64::try_from(index + 1).expect("hover counter fits in u64");
        harness.tell(actor, &WakeTooltip { path: tooltip_path, hover })?;
        run_frames(&mut harness, 3);

        let report = inspect(&mut harness, actor)?;
        assert!(
            report.nodes.iter().any(|node| node.text.as_str() == "Trigger behind target"),
            "{theme:?}: expected tooltip: shorthand text to reveal on hover, got texts: {:?}",
            report.nodes.iter().map(|node| node.text.as_str()).collect::<Vec<_>>()
        );
        let errors: Vec<_> = report.findings.iter().filter(|f| f.severity == LayoutSeverity::Error).collect();
        assert!(errors.is_empty(), "{theme:?}: tooltip: shorthand must have zero audit errors, got: {errors:?}");
        let contrast_or_blend: Vec<_> = report
            .findings
            .iter()
            .filter(|f| matches!(f.kind, LayoutFindingKind::LowContrastText | LayoutFindingKind::PopupSurfaceBlend))
            .collect();
        assert!(
            contrast_or_blend.is_empty(),
            "{theme:?}: tooltip: shorthand must have zero contrast or blend warnings, got: {contrast_or_blend:?}"
        );
    }

    Ok(())
}

#[test]
fn context_menu_children_slot_1000_nodes_allocates_only_o_menu_items_relays() {
    // Catches `Node::relay` walking caller `children` or wrapping passive/tooltip/button descendants when a 1,000+ node
    // subtree is wrapped in `ContextMenu` (both directly and inside an outer parameterized `widget!`).
    use aethereal_ui::widgets::{Button, Column, Text};
    use aethereal_ui::{DefaultWith, Element, Node, Segment};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Ev {
        Menu,
        Pane,
        Row,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct CtxRow {
        id: u32,
        label: Str,
    }

    aethereal_ui::widget! {
        struct StudioOutlinerRows {
            rows: Vec<CtxRow>,
        }
        raises select_row;

        Column { items: rows as row key row.id,
            Button { tooltip: "Inspect node", click => select_row,
                Text { text: row.label }
            }
        }
    }

    aethereal_ui::widget! {
        struct StudioContextPane {
            palette: Palette,
            entries: MenuItems,
        }
        raises pane_action(u32);

        ContextMenu { .., palette: palette, entries: entries, choose => pane_action(7),
            children
        }
    }

    fn count_nodes(root: &Node) -> usize {
        root.node_count()
    }

    let palette = Palette::of(Theme::Lichen, Opacity::Solid);
    // 5 menu entries: 4 enabled (each builds 1 raising Button) + 1 disabled (Row, 0 relays).
    let entries = MenuItems::from_iter([
        MenuItemSpec::action(1, "Rename"),
        MenuItemSpec::action(2, "Duplicate"),
        MenuItemSpec::action(3, "Archive"),
        MenuItemSpec { enabled: false, ..MenuItemSpec::action(4, "Locked") },
        MenuItemSpec::danger(5, "Delete"),
    ]);
    // 250 rows * 4+ nodes/row (Tooltip + Button + Text + tip Text) = 1,000+ caller child nodes.
    let rows: Vec<CtxRow> =
        (0..250_u32).map(|id| CtxRow { id, label: Str::copy_str(&format!("Node {id:04}")) }).collect();

    let outliner_a = StudioOutlinerRows { rows: rows.clone(), select_row: Ev::Row }.node(Segment::Place(0), Vec::new());
    let direct_ctx =
        ContextMenu { palette, entries: entries.clone(), choose: Ev::Menu, ..DefaultWith::default_with(Ev::Menu) }
            .node(Segment::Place(0), vec![outliner_a]);
    assert!(count_nodes(&direct_ctx) >= 1_000, "direct ContextMenu subtree must contain >= 1,000 nodes");
    assert_eq!(
        direct_ctx.relay_count(),
        4,
        "direct ContextMenu with 1,000+ caller children must allocate ONLY O(enabled_menu_items) Relays"
    );

    let outliner_b = StudioOutlinerRows { rows, select_row: Ev::Row }.node(Segment::Place(0), Vec::new());
    let nested_pane =
        StudioContextPane { palette, entries, pane_action: Ev::Pane }.node(Segment::Place(0), vec![outliner_b]);
    assert!(count_nodes(&nested_pane) >= 1_000, "nested ContextMenu subtree must contain >= 1,000 nodes");
    assert_eq!(
        nested_pane.relay_count(),
        4,
        "nested parameterized widget! wrapping ContextMenu + 1,000+ caller children must allocate ONLY O(enabled_menu_items) Relays"
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.lattice.test.set_busy")]
struct SetBusy(bool);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.lattice.test.set_disclosure")]
struct SetDisclosure(bool);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.lattice.test.set_policy")]
struct SetPolicy(u8);

#[derive(Bound)]
#[kind(name = "aether.lattice.test.motion_screen")]
struct MotionScreen {
    palette: Palette,
    busy: bool,
    disclosure_open: bool,
    ui: Screen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.lattice.test.motion_config")]
struct MotionConfig {
    window: WindowId,
}

aethereal_ui::view! { MotionScreen, ui,
Column { style: surfaced(&self.palette, Surface::Sheet, Ink::Divider) { padding: pad(12.0, 12.0, 12.0, 12.0), gap: gap(0.0, 10.0) },
        ActionButton {
            palette: self.palette,
            role: ActionRole::Primary,
            label: "Deploy",
            state: self.action_state(),
            hint: "Deploy release",
            click => self.noop(),
        }
        IconButton {
            palette: self.palette,
            role: ActionRole::Secondary,
            icon: Icon::Refresh,
            label: "Sync",
            state: self.icon_state(),
            click => self.noop(),
        }
        Disclosure {
            palette: self.palette,
            label: "Details",
            open: self.disclosure_open,
            toggle => self.flip_disclosure(),
            Text { style: mono_small(&self.palette, Ink::Dim), "Expanded body" }
        }
    }
}

impl Controls for MotionScreen {}

#[aethereal_ui::events]
impl MotionScreen {
    #[allow(clippy::unused_self, reason = "called via self.noop() in view! event handler")]
    const fn noop(&mut self) {}

    const fn flip_disclosure(&mut self) {
        self.disclosure_open = !self.disclosure_open;
    }
}

impl MotionScreen {
    fn action_state(&self) -> ActionState {
        if self.busy {
            ActionState::Busy(text!("Deploying"))
        } else {
            ActionState::Ready
        }
    }

    fn icon_state(&self) -> ActionState {
        if self.busy {
            ActionState::Busy(text!("Syncing"))
        } else {
            ActionState::Ready
        }
    }
}

#[actor(with(aethereal_ui::screen))]
impl MotionScreen {
    fn begin(config: MotionConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let ui = Screen::begin(
            Target::of::<Interface>(Frame::Main(config.window)),
            Viewport::window(WIDTH, HEIGHT, 1.0),
            turn,
        )?;
        Ok(Self { palette: Palette::of(Theme::Lichen, Opacity::Solid), busy: false, disclosure_open: false, ui })
    }

    #[tell]
    fn set_busy(&mut self, msg: SetBusy) -> Result<(), Fault> {
        self.busy = msg.0;
        Ok(())
    }

    #[tell]
    fn set_disclosure(&mut self, msg: SetDisclosure) -> Result<(), Fault> {
        self.disclosure_open = msg.0;
        Ok(())
    }

    #[tell]
    fn set_policy(&mut self, msg: SetPolicy) -> Result<(), Fault> {
        let policy = match msg.0 {
            1 => MotionPolicy::Reduced,
            2 => MotionPolicy::Instant,
            _ => MotionPolicy::Full,
        };
        self.ui.set_motion_policy(policy);
        Ok(())
    }
}

impl Bootstrap<Bench> for MotionScreen {
    const SECTION: &'static str = "motion";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), MotionConfig { window: windows.first().id() })?;
        Ok(())
    }
}

#[test]
fn busy_spinner_cycle_and_disclosure_chevron_rotate_smoothly_under_full_and_stop_under_reduced_and_instant()
-> Result<(), Unheard> {
    // Catches ActionButton/IconButton busy spinners needing an actor Tick subscription, failing to rotate on the
    // targeted fast path under Full, leaking ticks under Reduced/Instant or Ready, or Disclosure chevron failing to
    // animate smoothly over 120 ms EaseOutCubic under Full and snapping under Instant.
    let settings = EngineSettings { blob_bytes: 1 << 24, ..Default::default() };
    let program = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<MotionScreen>();
    let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let actor = harness.root::<MotionScreen>();
    run_frames(&mut harness, 4);

    assert!(!harness.state(actor)?.ui.has_active_animations(), "idle Ready screen must have zero active animations");

    // 1. Busy ActionButton and IconButton spin via Cycle under Full on the targeted fast path with zero actor Tick.
    harness.tell(actor, &SetBusy(true))?;
    run_frames(&mut harness, 3);
    assert!(harness.state(actor)?.ui.has_active_animations(), "Busy spinner must animate continuously under Full");
    let targeted_before = harness.state(actor)?.ui.targeted_animation_repaints();
    let layouts_before = harness.state(actor)?.ui.layout_runs();
    run_frames(&mut harness, 4);
    assert!(
        harness.state(actor)?.ui.targeted_animation_repaints() >= targeted_before + 4,
        "Busy spinner Cycle ticks must hit targeted fast path"
    );
    assert_eq!(harness.state(actor)?.ui.layout_runs(), layouts_before, "Busy spinner must trigger zero Taffy reflows");

    // 2. Reduced and Instant keep busy spinner static at angle 0.0 with zero ticks.
    harness.tell(actor, &SetPolicy(1))?;
    run_frames(&mut harness, 2);
    assert!(!harness.state(actor)?.ui.has_active_animations(), "Reduced policy must stop busy spinner Cycle ticks");

    harness.tell(actor, &SetPolicy(2))?;
    run_frames(&mut harness, 2);
    assert!(!harness.state(actor)?.ui.has_active_animations(), "Instant policy must stop busy spinner Cycle ticks");

    // 3. Returning to Full + Ready leaves zero active animations.
    harness.tell(actor, &SetPolicy(0))?;
    harness.tell(actor, &SetBusy(false))?;
    run_frames(&mut harness, 2);
    assert!(!harness.state(actor)?.ui.has_active_animations(), "leaving Busy must stop spinner Cycle immediately");

    // 4. Disclosure toggles smoothly over 120 ms EaseOutCubic under Full on targeted fast path, then settles.
    harness.tell(actor, &SetDisclosure(true))?;
    run_frames(&mut harness, 2);
    assert!(harness.state(actor)?.ui.has_active_animations(), "Disclosure toggle must animate chevron rotation");
    let chevron_targeted_before = harness.state(actor)?.ui.targeted_animation_repaints();
    let chevron_layouts_before = harness.state(actor)?.ui.layout_runs();
    run_frames(&mut harness, 10);
    assert!(
        harness.state(actor)?.ui.targeted_animation_repaints() > chevron_targeted_before,
        "Disclosure chevron rotation must hit targeted fast path"
    );
    assert_eq!(
        harness.state(actor)?.ui.layout_runs(),
        chevron_layouts_before,
        "Disclosure chevron rotation must trigger zero Taffy reflows"
    );
    assert!(!harness.state(actor)?.ui.has_active_animations(), "Disclosure chevron must settle cleanly after 120 ms");

    // 5. Under Instant, Disclosure snaps immediately with zero in-flight frames.
    harness.tell(actor, &SetPolicy(2))?;
    harness.tell(actor, &SetDisclosure(false))?;
    run_frames(&mut harness, 2);
    assert!(!harness.state(actor)?.ui.has_active_animations(), "Instant Disclosure must snap immediately");

    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.lattice.test.spinner_config")]
struct SpinnerConfig {
    window: WindowId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.lattice.test.set_spinner")]
struct SetSpinner {
    shown: bool,
    period_millis: u32,
}

#[derive(Bound)]
#[kind(name = "aether.lattice.test.spinner_screen")]
struct SpinnerScreen {
    palette: Palette,
    shown: bool,
    period_millis: u32,
    ui: Screen,
}

aethereal_ui::view! { SpinnerScreen, ui,
    Row { style: surfaced(&self.palette, Surface::Sheet, Ink::Divider) { padding: pad(12.0, 12.0, 12.0, 12.0), gap: gap(8.0, 0.0), align_items: Alignment::Center },
        Spinner {
            name: xs,
            show: self.shown,
            size: SpinnerSize::Xs,
            colour: self.palette.ink(Ink::Dim),
            period_millis: self.period_millis,
        }
        Spinner {
            name: sm,
            show: self.shown,
            size: SpinnerSize::Sm,
            colour: self.palette.ink(Ink::Text),
            period_millis: self.period_millis,
        }
        Spinner {
            name: md,
            show: self.shown,
            size: SpinnerSize::Md,
            colour: self.palette.ink(Ink::Lichen),
            period_millis: self.period_millis,
        }
    }
}

impl Controls for SpinnerScreen {}

#[actor(with(aethereal_ui::screen))]
impl SpinnerScreen {
    fn begin(config: SpinnerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let ui = Screen::begin(
            Target::of::<Interface>(Frame::Main(config.window)),
            Viewport::window(WIDTH, HEIGHT, 1.0),
            turn,
        )?;

        Ok(Self {
            palette: Palette::of(Theme::Slate, Opacity::Solid),
            shown: true,
            period_millis: SPINNER_PERIOD_MILLIS,
            ui,
        })
    }

    #[tell]
    fn set_spinner(&mut self, msg: SetSpinner) -> Result<(), Fault> {
        self.shown = msg.shown;
        self.period_millis = msg.period_millis;

        Ok(())
    }

    #[tell]
    fn set_policy(&mut self, msg: SetPolicy) -> Result<(), Fault> {
        let policy = match msg.0 {
            0 => MotionPolicy::Full,
            1 => MotionPolicy::Reduced,
            _ => MotionPolicy::Instant,
        };
        self.ui.set_motion_policy(policy);

        Ok(())
    }
}

impl Bootstrap<Bench> for SpinnerScreen {
    const SECTION: &'static str = "spinner";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), SpinnerConfig { window: windows.first().id() })?;

        Ok(())
    }
}

#[test]
fn standalone_spinner_lays_out_square_slots_and_animates_only_when_visible_and_full_motion() -> Result<(), Unheard> {
    // Catches standalone Spinner collapsing or drifting from its SpinnerSize square bounds, triggering Taffy reflows
    // while rotating, leaking animation ticks under Reduced/Instant/static period/hidden states, or failing inspect.
    let settings = EngineSettings { blob_bytes: 1 << 24, ..Default::default() };
    let program = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<SpinnerScreen>();
    let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let actor = harness.root::<SpinnerScreen>();
    run_frames(&mut harness, 4);

    let asked = harness.ask(actor, &InspectScreen::default())?;
    let Answered::Yes(report) = harness.answer(asked)? else {
        return Err(Unheard::Program(String::from("InspectScreen unanswered")));
    };
    assert_no_audit_errors(&report, "SpinnerScreen");

    for (name, expected) in [("xs", 11.0), ("sm", 12.0), ("md", 16.0)] {
        let node = report
            .nodes
            .iter()
            .find(|node| node.name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("expected spinner node named `{name}` in {:?}", report.nodes));
        assert!((node.rect.width() - expected).abs() < 0.5, "{name} width: {}", node.rect.width());
        assert!((node.rect.height() - expected).abs() < 0.5, "{name} height: {}", node.rect.height());
    }

    assert!(harness.state(actor)?.ui.has_active_animations(), "visible Spinner must animate continuously under Full");
    let targeted_before = harness.state(actor)?.ui.targeted_animation_repaints();
    let layouts_before = harness.state(actor)?.ui.layout_runs();
    run_frames(&mut harness, 4);
    assert!(
        harness.state(actor)?.ui.targeted_animation_repaints() >= targeted_before + 4,
        "Spinner Cycle ticks must hit targeted animation fast path"
    );
    assert_eq!(harness.state(actor)?.ui.layout_runs(), layouts_before, "Spinner rotation must trigger zero reflows");

    harness.tell(actor, &SetPolicy(1))?;
    run_frames(&mut harness, 2);
    assert!(!harness.state(actor)?.ui.has_active_animations(), "Reduced policy must stop Spinner animation ticks");

    harness.tell(actor, &SetPolicy(2))?;
    run_frames(&mut harness, 2);
    assert!(!harness.state(actor)?.ui.has_active_animations(), "Instant policy must stop Spinner animation ticks");

    harness.tell(actor, &SetPolicy(0))?;
    harness.tell(actor, &SetSpinner { shown: true, period_millis: 0 })?;
    run_frames(&mut harness, 2);
    assert!(!harness.state(actor)?.ui.has_active_animations(), "static period_millis=0 must schedule zero ticks");

    harness.tell(actor, &SetSpinner { shown: true, period_millis: SPINNER_PERIOD_MILLIS })?;
    run_frames(&mut harness, 2);
    assert!(harness.state(actor)?.ui.has_active_animations(), "restoring period must resume Spinner animation");

    harness.tell(actor, &SetSpinner { shown: false, period_millis: SPINNER_PERIOD_MILLIS })?;
    run_frames(&mut harness, 2);
    assert!(!harness.state(actor)?.ui.has_active_animations(), "hiding Spinner must stop animation immediately");

    Ok(())
}

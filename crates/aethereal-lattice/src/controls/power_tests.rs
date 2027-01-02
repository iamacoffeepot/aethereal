//! End-to-end `UiSandbox` tests across `Theme::ALL` and 500-entry stress benchmarks for Track D2 studio power
//! controls (`ColorPicker`, `ColorSwatchPicker`, `ToastStack`, `ToastQueue`, `Combobox`, `CommandPalette`, rich
//! `ActionMenu`/`ContextMenu`, and declarative `ShortcutMap`).

use super::driving::{Driver, Screened, inspect, run_frames, send_action};
use crate::controls::{
    ActionMenu, ColorPicker, ColorPickerState, ColorPresets, Combobox, ComboboxEntries, ComboboxEntry, ComboboxState,
    CommandEntries, CommandEntry, CommandPalette, CommandPaletteState, ContextMenu, MenuChosen, MenuItemSpec,
    MenuItems, ToastItem, ToastQueue, ToastStack, ToastTone, colour_to_srgb_bytes, filter_commands, filter_entries,
};
use crate::icons::Icon;
use crate::palette::{Ink, Opacity, Palette, Surface, Theme};
use crate::styles::{Spacing, mono_small, surfaced};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Prepare, Render, Services, Tick, Turn, actor};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_math::Vec2;
use aethereal_render::frame::Frame;
use aethereal_render::pass::Interface;
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, WindowFormat};
use aethereal_render::text::Colour;
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, InlineBlocking, Unbuilt};
use aethereal_ui::prelude::*;
use aethereal_ui::{
    InspectedNode, LayoutFindingKind, LayoutSeverity, Outcome, SandboxAction, ScreenInspected, Shortcut, ShortcutMap,
    ShortcutStyle, Target, Viewport, assert_focus_shown, rgba,
};
use aethereal_window::{
    Button as MouseButton, InitialWindows, Mode, Opening, Over, Pointed, PointerEvent, Surface as WinSurface,
    WindowFeed, WindowId, Windows,
};
use core::any::Any;
use core::hint::black_box;
use std::sync::Arc;
use std::time::Instant;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 900;
const BENCH_ENTRIES: u32 = 500;

desk!(
    struct PowerBench(Kept);
);

#[derive(Default)]
struct Kept {
    windows: Vec<WindowFeed>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<PowerBench> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, PowerBench, Self>,
    ) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let surface = WinSurface { width: WIDTH, height: HEIGHT, scale: 1.0 };
        let window = opening.open(text!("lattice-power"), surface, Mode::Windowed, true);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        let windows = InitialWindows::found(cx, window.window(), &[])?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));

        Ok((windows,))
    }
}

impl Bootstrap<PowerBench> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, PowerBench, Self>,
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
#[kind(name = "lattice.power_test.set_theme")]
struct SetTheme(Theme);

#[derive(Debug, Clone, Plain)]
#[kind(name = "lattice.power_test.set_stress_mode")]
struct SetStressMode(bool);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "lattice.power_test.bench_target")]
enum BenchTarget {
    Combobox,
    CommandPalette,
}

#[derive(Debug, Clone, Plain)]
#[kind(name = "lattice.power_test.run_stress_bench")]
struct RunStressBench(BenchTarget);

#[derive(Debug, Clone, Copy, Default, Plain)]
#[kind(name = "lattice.power_test.stress_report")]
struct StressReport {
    filter_nanos: u64,
    keystroke_prepare_nanos: u64,
    order_chunks: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PowerShortcutAction {
    CommandPalette,
    Undo,
    Redo,
}

#[derive(Debug, Clone, Plain)]
#[kind(name = "lattice.power_test.config")]
struct PowerConfig {
    window: WindowId,
    stress_mode: bool,
}

#[derive(Debug, Bound)]
#[kind(name = "lattice.power_test.screen")]
struct PowerScreen {
    palette: Palette,
    stress_mode: bool,
    picker: ColorPickerState,
    live_colour_events: u32,
    commit_colour_events: u32,
    toasts: ToastQueue,
    toast_actions: Vec<u64>,
    toast_dismisses: Vec<u64>,
    combobox: ComboboxState,
    palette_state: CommandPaletteState,
    ran_command: u32,
    palette_closes: u32,
    chosen_action: u32,
    chosen_context: u32,
    shortcut_hits: u32,
    ui: Screen,
}

impl Screened for PowerScreen {
    fn screen(&self) -> &Screen {
        &self.ui
    }
}

aethereal_ui::style! {
    power_root(p: &Palette): surfaced(p, Surface::Sheet, Ink::Divider) {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        padding: Spacing::Lg.pad_all(),
        gap: Spacing::Md.gap_rows(),
        align_items: Alignment::Stretch,
    }
    power_bar {
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    power_columns {
        width: Length::Share(1.0),
        gap: Spacing::Lg.gap_columns(),
        align_items: Alignment::Start,
        shrink: 0.0,
    }
    context_target_box(p: &Palette): surfaced(p, Surface::Raised, Ink::Divider) {
        width: Length::Pixels(220.0),
        height: Length::Pixels(48.0),
        radius: 6.0,
        padding: Spacing::Sm.pad_all(),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
        shrink: 0.0,
    }
}

aethereal_ui::view! { PowerScreen, ui,
    Column { style: power_root(&self.palette),
        Row { style: power_bar,
            Combobox { ..,
                palette: self.palette,
                entries: self.combobox_entries(),
                chosen: self.combobox.chosen,
                query: self.combobox.query.clone(),
                active: self.combobox.active,
                choose => self.on_combobox_choose(),
                query_change => self.on_combobox_query(),
                active_change => self.on_combobox_active(),
            }
            CommandPalette { ..,
                palette: self.palette,
                entries: self.command_entries(),
                query: self.palette_state.query.clone(),
                active: self.palette_state.active,
                trigger_label: self.palette_trigger_label(),
                run => self.on_command_run(),
                close => self.on_palette_close(),
                query_change => self.on_palette_query(),
                active_change => self.on_palette_active(),
            }
            ActionMenu { ..,
                palette: self.palette,
                label: self.studio_menu_label(),
                entries: self.menu_entries(),
                choose => self.on_action_choose(),
            }
            ContextMenu { ..,
                palette: self.palette,
                entries: self.menu_entries(),
                choose => self.on_context_choose(),
                Row { style: context_target_box(&self.palette),
                    Text { style: mono_small(&self.palette, Ink::Text), "Viewport Canvas" }
                }
            }
        }
        Row { style: power_columns,
            ColorPicker {
                palette: self.palette,
                colour: self.picker.colour,
                hex_draft: self.picker.hex_draft.clone(),
                show_alpha: true,
                presets: self.color_presets(),
                change => self.on_color_change(),
                commit => self.on_color_commit(),
                hex_change => self.on_hex_change(),
            }
            ToastStack {
                palette: self.palette,
                toasts: self.toasts.visible(),
                action => self.on_toast_action(),
                dismiss => self.on_toast_dismiss(),
            }
        }
    }
}

#[aethereal_ui::events]
impl PowerScreen {
    fn on_color_change(&mut self, colour: Colour) {
        self.live_colour_events += 1;
        self.picker.set_colour(colour);
    }

    fn on_color_commit(&mut self, colour: Colour) {
        self.commit_colour_events += 1;
        self.picker.set_colour(colour);
    }

    fn on_hex_change(&mut self, draft: String) {
        let _ = self.picker.apply_hex(draft, true);
    }

    fn on_toast_action(&mut self, id: u64) {
        self.toast_actions.push(id);
    }

    fn on_toast_dismiss(&mut self, id: u64) {
        self.toast_dismisses.push(id);
        self.toasts.dismiss(id);
    }

    fn on_combobox_choose(&mut self, id: u32) {
        self.combobox.choose(id);
    }

    fn on_combobox_query(&mut self, query: String) {
        self.combobox.set_query(query);
    }

    fn on_combobox_active(&mut self, active: u32) {
        self.combobox.set_active(active);
    }

    fn on_command_run(&mut self, id: u32) {
        self.ran_command = id;
        self.palette_state.reset();
    }

    fn on_palette_close(&mut self) {
        self.palette_closes += 1;
        self.palette_state.reset();
    }

    fn on_palette_query(&mut self, query: String) {
        self.palette_state.set_query(query);
    }

    fn on_palette_active(&mut self, active: u32) {
        self.palette_state.set_active(active);
    }

    fn on_action_choose(&mut self, chosen: MenuChosen) {
        self.chosen_action = chosen.0;
    }

    fn on_context_choose(&mut self, chosen: MenuChosen) {
        self.chosen_context = chosen.0;
    }
}

impl PowerScreen {
    #[allow(clippy::unused_self, reason = "called via self.method() in view! markup")]
    fn palette_trigger_label(&self) -> Str {
        Str::from_static("Command Palette")
    }

    #[allow(clippy::unused_self, reason = "called via self.method() in view! markup")]
    fn studio_menu_label(&self) -> Str {
        Str::from_static("Studio Menu")
    }

    fn shortcuts() -> ShortcutMap<PowerShortcutAction> {
        let mut map = ShortcutMap::new();
        map.bind(Shortcut::primary("KeyK"), PowerShortcutAction::CommandPalette, text!("Command Palette"))
            .bind(Shortcut::primary("KeyZ"), PowerShortcutAction::Undo, text!("Undo"))
            .bind(Shortcut::primary_shift("KeyZ"), PowerShortcutAction::Redo, text!("Redo"));

        map
    }

    #[allow(clippy::unused_self, reason = "called via self.method() in view! markup")]
    fn color_presets(&self) -> ColorPresets {
        ColorPresets::from_iter([
            rgba(0x2A, 0xD4, 0xC2, 0xFF),
            rgba(0xE0, 0x6C, 0x75, 0xFF),
            rgba(0xE5, 0xC0, 0x7B, 0xFF),
            rgba(0x61, 0xAF, 0xEF, 0x80),
        ])
    }

    fn combobox_entries(&self) -> ComboboxEntries {
        if self.stress_mode {
            return (0..BENCH_ENTRIES)
                .map(|index| {
                    ComboboxEntry::new(index, text!("Shader Pipeline #{index:03}"))
                        .with_detail(text!("Pass {}", index % 8))
                })
                .collect();
        }

        ComboboxEntries::from_iter([
            ComboboxEntry::new(0, text!("PBR Metallic")).with_detail(text!("Lit")),
            ComboboxEntry::new(1, text!("Unlit Wireframe")).with_detail(text!("Debug")),
            ComboboxEntry::new(2, text!("Volumetric Fog")).with_detail(text!("Post")),
            ComboboxEntry::new(3, text!("Shadow Cascade")).with_detail(text!("Depth")),
        ])
    }

    fn command_entries(&self) -> CommandEntries {
        if self.stress_mode {
            return (0..BENCH_ENTRIES)
                .map(|index| {
                    let shortcut = if index % 10 == 0 {
                        Shortcut::primary("KeyK").label(ShortcutStyle::Mac)
                    } else {
                        Str::from_static("")
                    };
                    CommandEntry::new(index, text!("Studio Command #{index:03}"))
                        .category(text!("Pipeline"))
                        .shortcut(shortcut)
                        .icon(Icon::Inspect)
                })
                .collect();
        }

        CommandEntries::from_iter([
            CommandEntry::new(100, text!("Undo Edit"))
                .category(text!("Edit"))
                .shortcut_for(Shortcut::primary("KeyZ"), ShortcutStyle::Mac)
                .icon(Icon::Refresh),
            CommandEntry::new(101, text!("Reload Shaders"))
                .category(text!("Render"))
                .shortcut_for(Shortcut::alt("KeyR"), ShortcutStyle::Mac)
                .icon(Icon::Settings)
                .keywords(text!("wgsl compile")),
            CommandEntry::new(102, text!("Toggle Grid"))
                .category(text!("View"))
                .shortcut_for(Shortcut::primary("KeyG"), ShortcutStyle::Mac)
                .icon(Icon::Box),
            CommandEntry::new(103, text!("Locked Action")).category(text!("Admin")).enabled(false),
        ])
    }

    #[allow(clippy::unused_self, reason = "called via self.method() in view! markup")]
    fn menu_entries(&self) -> MenuItems {
        MenuItems::from_iter([
            MenuItemSpec::new(10, "Copy").icon(Icon::Copy).shortcut_for(Shortcut::primary("KeyC"), ShortcutStyle::Mac),
            MenuItemSpec::action(11, "Snap to Grid").checked(true),
            MenuItemSpec::separator(),
            MenuItemSpec::action(12, "Export").icon(Icon::ExternalLink).submenu([
                MenuItemSpec::action(20, "Export PNG").shortcut_for(Shortcut::primary("KeyE"), ShortcutStyle::Mac),
                MenuItemSpec::separator(),
                MenuItemSpec::action(21, "Export glTF").enabled(false),
            ]),
            MenuItemSpec::action(13, "Unavailable").enabled(false),
            MenuItemSpec::separator(),
            MenuItemSpec::danger(14, "Delete").icon(Icon::Trash),
        ])
    }
}

impl Controls for PowerScreen {
    const HOTKEYS: &'static [&'static str] = &["KeyK", "KeyZ"];

    fn key(&mut self, _: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
        let map = Self::shortcuts();
        if map.resolve_once(&key).is_some() {
            self.shortcut_hits += 1;
        }

        Ok(())
    }
}

#[actor(with(aethereal_ui::screen))]
impl PowerScreen {
    fn begin(config: PowerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(Frame::Main(config.window));
        let viewport = Viewport::window(WIDTH, HEIGHT, 1.0);
        let ui = Screen::begin(target, viewport, turn)?;
        let mut toasts = ToastQueue::new();
        toasts.push(
            ToastItem::new(1, ToastTone::Success, text!("Saved scene"), 0)
                .with_detail(text!("42 actors written cleanly."))
                .with_action(text!("Undo")),
        );
        toasts.push(
            ToastItem::new(2, ToastTone::Warning, text!("Shader fallback active"), 0)
                .with_detail(text!("Using standard PBR pass.")),
        );
        toasts.push(ToastItem::new(3, ToastTone::Info, text!("Hot reload connected"), 0));
        toasts.push(ToastItem::new(4, ToastTone::Danger, text!("Texture missing"), 0));

        Ok(Self {
            palette: Palette::of(Theme::Lichen, Opacity::Solid),
            stress_mode: config.stress_mode,
            picker: ColorPickerState::new(rgba(0x2A, 0xD4, 0xC2, 0xD8)),
            live_colour_events: 0,
            commit_colour_events: 0,
            toasts,
            toast_actions: Vec::new(),
            toast_dismisses: Vec::new(),
            combobox: ComboboxState::new(0),
            palette_state: CommandPaletteState::default(),
            ran_command: 0,
            palette_closes: 0,
            chosen_action: 0,
            chosen_context: 0,
            shortcut_hits: 0,
            ui,
        })
    }

    #[tell]
    fn set_theme(&mut self, msg: SetTheme) -> Result<(), Fault> {
        self.palette = Palette::of(msg.0, Opacity::Solid);
        Ok(())
    }

    #[tell]
    fn set_stress_mode(&mut self, msg: SetStressMode) -> Result<(), Fault> {
        self.stress_mode = msg.0;
        if self.stress_mode {
            self.toasts = ToastQueue::new();
        }
        Ok(())
    }

    #[request]
    #[allow(clippy::disallowed_methods, reason = "native-only test benchmark measuring wall-clock latency")]
    fn run_stress_bench(&mut self, msg: RunStressBench, turn: &mut Turn<'_, Self>) -> Result<StressReport, Fault> {
        let now = turn.now();
        let queries = ["", "p", "pi", "pip", "250", "pipeline #420"];
        let filter_rounds = 50_u32;
        let filter_nanos = match msg.0 {
            BenchTarget::Combobox => {
                let entries = self.combobox_entries();
                let start = Instant::now();
                for _ in 0..filter_rounds {
                    for query in queries {
                        let _ = black_box(filter_entries(query, &entries.0));
                    }
                }
                u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX) / u64::from(filter_rounds * 6)
            }
            BenchTarget::CommandPalette => {
                let entries = self.command_entries();
                let start = Instant::now();
                for _ in 0..filter_rounds {
                    for query in queries {
                        let _ = black_box(filter_commands(query, &entries.0));
                    }
                }
                u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX) / u64::from(filter_rounds * 6)
            }
        };

        let keystroke_queries = ["p", "pi", "pip", "pipe", "25", "250"];
        let mut total_nanos = 0_u64;
        let mut max_chunks = 0_u32;
        for query in keystroke_queries {
            match msg.0 {
                BenchTarget::Combobox => self.combobox.set_query(String::from(query)),
                BenchTarget::CommandPalette => self.palette_state.set_query(String::from(query)),
            }
            let start = Instant::now();
            let tree = View::view(self);
            let prepared = self.ui.prepare_at(tree, Self::HOTKEYS, now);
            total_nanos += u64::try_from(start.elapsed().as_nanos()).unwrap_or(0);
            assert_eq!(prepared.outcome, Outcome::Laid);
            let debug = format!("{:?}", prepared.orders);
            max_chunks = max_chunks.max(count_order_chunks(&debug));
            prepared.orders.send(turn)?;
        }
        let step_count = u64::try_from(keystroke_queries.len()).unwrap_or(1);

        Ok(StressReport { filter_nanos, keystroke_prepare_nanos: total_nanos / step_count, order_chunks: max_chunks })
    }
}

/// Counts emitted GPU draw/text orders in an `Orders` debug snapshot (excluding `KeyPath` `Segment::Place(...)`).
fn count_order_chunks(debug: &str) -> u32 {
    let instance_writes = debug.matches("WriteInstances").count();
    let instance_creates = debug.matches("CreateInstances").count();
    let text_creates = debug.matches("CreateText").count();
    let text_updates = debug.matches("UpdateText").count();
    let text_moves = debug.matches("MoveText").count();
    let text_places = debug.matches("PlaceText").count();
    let mesh_places = debug.matches("Place {").count();

    u32::try_from(
        instance_writes + instance_creates + text_creates + text_updates + text_moves + text_places + mesh_places,
    )
    .unwrap_or(u32::MAX)
}

impl Bootstrap<PowerBench> for PowerScreen {
    const SECTION: &'static str = "power";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, PowerBench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), PowerConfig { window: windows.first().id(), stress_mode: false })?;

        Ok(())
    }
}

fn boot_power(stress_mode: bool) -> Result<(Harness<PowerBench>, ActorRef<PowerScreen>, WindowId), Unheard> {
    let settings = EngineSettings { blob_bytes: 1 << 24, ..Default::default() };
    let program = PowerBench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<PowerScreen>();
    let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let window = harness.host().kept().windows[0].window();
    let actor = harness.root::<PowerScreen>();
    if stress_mode {
        harness.tell(actor, &SetStressMode(true))?;
    }
    run_frames(&mut harness, 4);

    Ok((harness, actor, window))
}

fn parse_key_path(path: &str) -> KeyPath {
    let segments: Vec<Segment> = path
        .split('/')
        .map(|part| {
            part.strip_prefix('#').map_or_else(
                || Segment::Place(part.parse().expect("numeric place segment")),
                |id| Segment::Item(ItemKey::new(id.parse().expect("numeric item key"))),
            )
        })
        .collect();

    KeyPath::of(&segments)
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

fn find_node_rect(report: &ScreenInspected, needle: &str) -> aethereal_math::Rect2 {
    report
        .nodes
        .iter()
        .filter(|node| node.text.as_str().contains(needle))
        .max_by_key(|node| (node.text.as_str() == needle, node.path.len()))
        .unwrap_or_else(|| panic!("expected node containing `{needle}` in {:?}", report.nodes))
        .rect
}

/// The `ColorPlane`: the tallest interactive node inside the `ColorPicker`, ~224x144px.
fn find_color_plane(report: &ScreenInspected) -> &InspectedNode {
    let plane = report.nodes.iter().find(|n| n.interactive && n.rect.width() > 180.0 && n.rect.height() > 100.0);

    plane.expect("ColorPlane interactive node")
}

fn rect_center(rect: aethereal_math::Rect2) -> Vec2 {
    Vec2::new((rect.min.x + rect.max.x) * 0.5, (rect.min.y + rect.max.y) * 0.5)
}

fn assert_clean_strict(report: &ScreenInspected, context: &str) {
    assert!(
        report.findings.is_empty(),
        "{context}: expected zero Screen::inspect findings (errors + warnings), got: {:?}",
        report.findings
    );
    let blends: Vec<_> = report.findings.iter().filter(|f| f.kind == LayoutFindingKind::PopupSurfaceBlend).collect();
    assert!(blends.is_empty(), "{context}: unexpected PopupSurfaceBlend: {blends:?}");
    let errors: Vec<_> = report.findings.iter().filter(|f| f.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{context}: unexpected audit errors: {errors:?}");
}

#[test]
fn power_widgets_pass_ui_sandbox_audit_across_all_themes() -> Result<(), Unheard> {
    // Catches contrast, hit-target, overflow, or popup surface blend regressions across every Lattice theme.
    let (mut harness, actor, window) = boot_power(false)?;
    for theme in Theme::ALL {
        harness.tell(actor, &SetTheme(theme))?;
        run_frames(&mut harness, 3);

        let base = inspect(&mut harness, actor)?;
        assert_clean_strict(&base, &format!("{theme:?} resting screen"));

        // Open Combobox and audit.
        let combo_trigger = find_path_by_text(&base, "PBR Metallic");
        send_action(&mut harness, actor, SandboxAction::ClickPath { path: combo_trigger });
        let combo_open = inspect(&mut harness, actor)?;
        assert_clean_strict(&combo_open, &format!("{theme:?} combobox open"));
        assert!(combo_open.nodes.iter().any(|n| n.text.as_str() == "Volumetric Fog"));
        send_action(
            &mut harness,
            actor,
            SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
        );

        // Open CommandPalette (centered modal + scrim) and audit.
        let current = inspect(&mut harness, actor)?;
        let palette_trigger = find_path_by_text(&current, "Command Palette");
        send_action(&mut harness, actor, SandboxAction::ClickPath { path: palette_trigger });
        let palette_open = inspect(&mut harness, actor)?;
        assert_clean_strict(&palette_open, &format!("{theme:?} command palette open"));
        assert!(palette_open.nodes.iter().any(|n| n.text.as_str() == "Reload Shaders"));
        send_action(
            &mut harness,
            actor,
            SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
        );

        // Right-click rich ContextMenu and audit (icons, checkmarks, separators, shortcut hints, submenu row).
        let current = inspect(&mut harness, actor)?;
        let ctx_rect = find_node_rect(&current, "Viewport Canvas");
        let ctx_pt = rect_center(ctx_rect);
        let ctx_node = current
            .nodes
            .iter()
            .find(|n| n.text.as_str().contains("Viewport Canvas"))
            .expect("context menu target")
            .path
            .clone();
        let entry = harness.state(actor)?.ui.hit_entry(&parse_key_path(&ctx_node)).expect("context menu hit entry");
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
        let ctx_open = inspect(&mut harness, actor)?;
        assert_clean_strict(&ctx_open, &format!("{theme:?} rich context menu open"));
        assert!(ctx_open.nodes.iter().any(|n| n.text.as_str() == "⌘C"));
        assert!(ctx_open.nodes.iter().any(|n| n.text.as_str() == "Export"));
        send_action(
            &mut harness,
            actor,
            SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
        );
    }

    Ok(())
}

#[test]
fn every_power_control_tab_reaches_shows_its_focus() -> Result<(), Unheard> {
    // Catches a colour plane, or a hue or alpha bar, whose colour the arrows change with nothing showing they will.
    let (mut harness, actor, _) = boot_power(false)?;

    let report = inspect(&mut harness, actor)?;
    let plane = find_color_plane(&report).path.clone();
    let Some((picker, _)) = plane.as_str().rsplit_once('/') else {
        panic!("the plane stands in its picker: {plane}");
    };

    let start = SandboxAction::ClickPath { path: plane.clone() };
    let stops = assert_focus_shown(&mut Driver { harness: &mut harness, actor }, start);
    assert!(stops.contains(&plane), "Tab comes back to the plane: {stops:?}");
    assert!(stops[..2].iter().all(|bar| bar.as_str().starts_with(picker)), "from the plane to its bars: {stops:?}");

    Ok(())
}

#[test]
fn color_picker_drag_commit_preset_and_toast_actions_work_end_to_end() -> Result<(), Unheard> {
    // Catches broken pointer drag/release change+commit lifecycle on ColorPlane/HueBar/AlphaBar, preset clicks,
    // or ToastStack inline action and dismiss u64 event payloads.
    let (mut harness, actor, window) = boot_power(false)?;
    let report = inspect(&mut harness, actor)?;

    let plane_node = find_color_plane(&report).clone();
    let plane_entry =
        harness.state(actor)?.ui.hit_entry(&parse_key_path(&plane_node.path)).expect("ColorPlane hit entry");
    let start_pt = Vec2::new(plane_node.rect.min.x + 20.0, plane_node.rect.min.y + 20.0);
    let end_pt = Vec2::new(plane_node.rect.max.x - 10.0, plane_node.rect.min.y + 10.0);

    harness.tell(
        actor,
        &Pointed {
            window,
            entry: plane_entry,
            event: PointerEvent::PointerDown { x: start_pt.x, y: start_pt.y, button: MouseButton::Main },
        },
    )?;
    harness.tell(
        actor,
        &Pointed { window, entry: plane_entry, event: PointerEvent::PointerMoved { x: end_pt.x, y: end_pt.y } },
    )?;
    harness.tell(
        actor,
        &Pointed {
            window,
            entry: plane_entry,
            event: PointerEvent::PointerUp { x: end_pt.x, y: end_pt.y, button: MouseButton::Main, over: Over::Nothing },
        },
    )?;
    run_frames(&mut harness, 3);
    assert!(harness.state(actor)?.live_colour_events >= 2, "drag must raise live change events");
    assert_eq!(harness.state(actor)?.commit_colour_events, 1, "pointer release must raise commit once");

    // Click a preset swatch button (24x24 interactive button in the presets row).
    let after_drag = inspect(&mut harness, actor)?;
    let preset_button = after_drag
        .nodes
        .iter()
        .find(|n| {
            n.interactive
                && (n.rect.width() - 24.0).abs() < 2.0
                && (n.rect.height() - 24.0).abs() < 2.0
                && n.text.is_empty()
        })
        .expect("preset swatch button")
        .path
        .clone();
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: preset_button });
    assert_eq!(harness.state(actor)?.commit_colour_events, 2);
    assert_eq!(colour_to_srgb_bytes(harness.state(actor)?.picker.colour), [0x2A, 0xD4, 0xC2, 0xFF]);

    // Click ToastStack inline "Undo" button -> raises action(1).
    let with_toasts = inspect(&mut harness, actor)?;
    let undo_btn = find_path_by_text(&with_toasts, "Undo");
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: undo_btn });
    assert_eq!(harness.state(actor)?.toast_actions, vec![1]);

    // Click ToastStack dismiss "×" button on the topmost toast (id=1) -> raises dismiss(1) and removes that toast.
    let dismiss_btn = with_toasts
        .nodes
        .iter()
        .filter(|node| node.text.as_str() == "×" && node.interactive)
        .min_by(|left, right| left.rect.min.y.total_cmp(&right.rect.min.y))
        .expect("topmost toast dismiss button")
        .path
        .clone();
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: dismiss_btn });
    assert_eq!(harness.state(actor)?.toast_dismisses, vec![1]);
    assert_eq!(harness.state(actor)?.toasts.len(), 3);

    Ok(())
}

#[test]
fn combobox_and_command_palette_keyboard_filter_and_escape_work() -> Result<(), Unheard> {
    // Catches broken search filtering or Up/Down/Enter/Escape keyboard nav in Combobox and CommandPalette.
    let (mut harness, actor, _) = boot_power(false)?;

    // 1. Combobox: open -> click search input -> type "vol" -> Enter -> selects Volumetric Fog (id=2) and closes.
    let base = inspect(&mut harness, actor)?;
    let combo_trigger = find_path_by_text(&base, "PBR Metallic");
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: combo_trigger });
    let combo_open = inspect(&mut harness, actor)?;
    let search_input = combo_open
        .nodes
        .iter()
        .find(|n| n.interactive && n.rect.width() > 200.0 && n.rect.height() < 40.0 && n.text.is_empty())
        .expect("combobox SearchInput")
        .path
        .clone();
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: search_input });
    send_action(&mut harness, actor, SandboxAction::TypeText { text: text!("vol") });
    send_action(
        &mut harness,
        actor,
        SandboxAction::Key { code: Str::from_static("Enter"), key: Str::from_static("Enter") },
    );
    assert_eq!(harness.state(actor)?.combobox.chosen, 2);
    assert!(!inspect(&mut harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Shadow Cascade"));

    // 2. CommandPalette: open -> focus search -> ArrowDown -> Enter runs Reload Shaders (id=101) and closes.
    let after_combo = inspect(&mut harness, actor)?;
    let palette_trigger = find_path_by_text(&after_combo, "Command Palette");
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: palette_trigger.clone() });
    let palette_open = inspect(&mut harness, actor)?;
    let palette_input = palette_open
        .nodes
        .iter()
        .find(|n| n.interactive && n.rect.width() > 300.0 && n.rect.height() < 42.0 && n.text.is_empty())
        .expect("CommandPalette SearchInput")
        .path
        .clone();
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: palette_input });
    send_action(
        &mut harness,
        actor,
        SandboxAction::Key { code: Str::from_static("ArrowDown"), key: Str::from_static("ArrowDown") },
    );
    send_action(
        &mut harness,
        actor,
        SandboxAction::Key { code: Str::from_static("Enter"), key: Str::from_static("Enter") },
    );
    assert_eq!(harness.state(actor)?.ran_command, 101);
    assert!(!inspect(&mut harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Toggle Grid"));

    // Reopen CommandPalette -> focus search -> Escape raises `close` and dismisses modal cleanly.
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: palette_trigger });
    let reopened = inspect(&mut harness, actor)?;
    let reopened_input = reopened
        .nodes
        .iter()
        .find(|n| n.interactive && n.rect.width() > 300.0 && n.rect.height() < 42.0 && n.text.is_empty())
        .expect("CommandPalette SearchInput reopened")
        .path
        .clone();
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: reopened_input });
    send_action(
        &mut harness,
        actor,
        SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
    );
    assert_eq!(harness.state(actor)?.palette_closes, 1);
    assert!(!inspect(&mut harness, actor)?.nodes.iter().any(|n| n.text.as_str() == "Toggle Grid"));

    Ok(())
}

#[test]
fn rich_context_menu_icons_separators_shortcuts_and_hover_submenu_work() -> Result<(), Unheard> {
    // Catches broken hover submenu opening, audit regressions, or submenu item selection in rich ContextMenu.
    let (mut harness, actor, window) = boot_power(false)?;
    let before_ctx = inspect(&mut harness, actor)?;
    let ctx_pt = rect_center(find_node_rect(&before_ctx, "Viewport Canvas"));
    let ctx_path = before_ctx
        .nodes
        .iter()
        .find(|n| n.text.as_str().contains("Viewport Canvas"))
        .expect("context menu target")
        .path
        .clone();
    let ctx_entry = harness.state(actor)?.ui.hit_entry(&parse_key_path(&ctx_path)).expect("context menu hit entry");
    harness.tell(
        actor,
        &Pointed {
            window,
            entry: ctx_entry,
            event: PointerEvent::PointerDown { x: ctx_pt.x, y: ctx_pt.y, button: MouseButton::Secondary },
        },
    )?;
    harness.tell(
        actor,
        &Pointed {
            window,
            entry: ctx_entry,
            event: PointerEvent::PointerUp {
                x: ctx_pt.x,
                y: ctx_pt.y,
                button: MouseButton::Secondary,
                over: Over::Nothing,
            },
        },
    )?;
    run_frames(&mut harness, 3);
    let ctx_open = inspect(&mut harness, actor)?;
    let export_pt = rect_center(find_node_rect(&ctx_open, "Export"));
    send_action(&mut harness, actor, SandboxAction::HoverAt { at: export_pt });
    let sub_open = inspect(&mut harness, actor)?;
    assert!(sub_open.nodes.iter().any(|n| n.text.as_str() == "Export PNG"), "hovering Export must open submenu");
    assert_clean_strict(&sub_open, "rich context menu with open hover submenu");

    let export_png = find_path_by_text(&sub_open, "Export PNG");
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: export_png });
    assert_eq!(harness.state(actor)?.chosen_context, 20);

    Ok(())
}

#[test]
#[allow(clippy::print_stdout, reason = "benchmark test outputs timing metrics for PR verification")]
fn bench_500_entry_combobox_and_command_palette_stress() -> Result<(), Unheard> {
    // Measures 500-entry filtering and keystroke `prepare_at` update cost + verifies windowed GPU order counts.
    let (mut harness, actor, _) = boot_power(true)?;

    // 1. Benchmark open 500-entry Combobox.
    let base = inspect(&mut harness, actor)?;
    let combo_trigger = find_path_by_text(&base, "Shader Pipeline #000");
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: combo_trigger });
    let combo_open = inspect(&mut harness, actor)?;
    assert_clean_strict(&combo_open, "500-entry Combobox open");
    assert!(
        combo_open.nodes.len() < 400,
        "windowed 500-entry Combobox must keep rendered node count bounded, got {}",
        combo_open.nodes.len()
    );
    let asked_combo = harness.ask(actor, &RunStressBench(BenchTarget::Combobox))?;
    let Answered::Yes(combo_report) = harness.answer(asked_combo)? else {
        return Err(Unheard::Program(String::from("Combobox stress bench unanswered")));
    };
    send_action(
        &mut harness,
        actor,
        SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
    );

    // 2. Benchmark open 500-entry CommandPalette.
    let after_combo = inspect(&mut harness, actor)?;
    let palette_trigger = find_path_by_text(&after_combo, "Command Palette");
    send_action(&mut harness, actor, SandboxAction::ClickPath { path: palette_trigger });
    let palette_open = inspect(&mut harness, actor)?;
    assert_clean_strict(&palette_open, "500-entry CommandPalette open");
    assert!(
        palette_open.nodes.len() < 400,
        "windowed 500-entry CommandPalette must keep rendered node count bounded, got {}",
        palette_open.nodes.len()
    );
    let asked_palette = harness.ask(actor, &RunStressBench(BenchTarget::CommandPalette))?;
    let Answered::Yes(palette_report) = harness.answer(asked_palette)? else {
        return Err(Unheard::Program(String::from("CommandPalette stress bench unanswered")));
    };

    println!(
        "BENCH_500 combobox_filter_nanos={} combobox_prepare_nanos={} combobox_orders={} combobox_nodes={} palette_filter_nanos={} palette_prepare_nanos={} palette_orders={} palette_nodes={}",
        combo_report.filter_nanos,
        combo_report.keystroke_prepare_nanos,
        combo_report.order_chunks,
        combo_open.nodes.len(),
        palette_report.filter_nanos,
        palette_report.keystroke_prepare_nanos,
        palette_report.order_chunks,
        palette_open.nodes.len(),
    );
    assert!(combo_report.order_chunks > 0, "open 500-entry combobox must emit draw orders");
    assert!(palette_report.order_chunks > 0, "open 500-entry palette must emit draw orders");
    assert!(
        combo_report.order_chunks < 350 && palette_report.order_chunks < 350,
        "windowed 500-entry lists must keep GPU order chunks bounded: combobox={} palette={}",
        combo_report.order_chunks,
        palette_report.order_chunks,
    );

    Ok(())
}

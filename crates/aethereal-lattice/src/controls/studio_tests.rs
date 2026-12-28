//! Headless `UiSandbox` (`Screen::inspect` + `SandboxInput`), interactive contracts, and a 1,000-row windowed
//! `TreeView` stress benchmark across every [`Theme`] for the Track D1 studio core widgets: [`NumberField`],
//! [`Vec2Field`], [`Vec3Field`], [`SegmentedControl`], [`Checkbox`], [`SplitPane`], and [`TreeView`] / [`TreeRow`].

use super::{
    Checkbox, NumberField, SegmentItem, SegmentItems, SegmentedControl, SplitCollapse, SplitPane, TreeItem, TreeRow,
    TreeSelect, TreeView, Vec2Field, Vec3Field, tree_scroll_style,
};
use crate::icons::Icon;
use crate::palette::{Ink, Opacity, Palette, Surface, Theme};
use crate::styles::{Spacing, mono_small, surfaced};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, Prepare, Render, Services, Tick, Time, actor};
use aethereal_data::{Bound, Plain, text};
use aethereal_math::{Rect2, Vec2, Vec3};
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
    Axis, SandboxAction, SandboxInput, SandboxInputApplied, ScreenDriver, ScreenInspected, Target, Viewport,
    assert_disabled_inert, assert_no_layout_shift, assert_screen_clean,
};
use aethereal_window::{InitialWindows, Mode, Opening, Surface as WinSurface, WindowFeed, WindowId, Windows};
use core::any::Any;
use core::time::Duration;
use std::sync::Arc;

const WIDTH: u32 = 1040;
const HEIGHT: u32 = 720;

desk!(
    struct StudioBench(Kept);
);

#[derive(Default)]
struct Kept {
    windows: Vec<WindowFeed>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<StudioBench> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, StudioBench, Self>,
    ) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let surface = WinSurface { width: WIDTH, height: HEIGHT, scale: 1.0 };
        let window = opening.open(text!("lattice-studio"), surface, Mode::Windowed, true);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        let windows = InitialWindows::found(cx, window.window(), &[])?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));
        Ok((windows,))
    }
}

impl Bootstrap<StudioBench> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, StudioBench, Self>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "lattice.studio_test.row_id")]
struct RowId {
    id: u32,
}

#[derive(Debug, Clone, Plain)]
#[kind(name = "lattice.studio_test.set_theme")]
struct SetTheme(Theme);

#[derive(Debug, Clone, Plain)]
#[kind(name = "lattice.studio_test.set_collapse")]
struct SetCollapse(SplitCollapse);

#[derive(Debug, Clone, Plain)]
#[kind(name = "lattice.studio_test.set_large_tree")]
struct SetLargeTree(bool);

#[derive(Debug, Clone, Plain)]
#[kind(name = "lattice.studio_test.run_bench")]
struct RunBench;

#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "lattice.studio_test.bench_report")]
struct BenchReport {
    avg_build_us: f64,
    avg_unchanged_us: f64,
    unchanged_orders: u32,
    avg_toggle_us: f64,
    avg_toggle_orders: f64,
}

#[derive(Debug, Clone, Plain)]
#[kind(name = "lattice.studio_test.config")]
struct StudioConfig {
    window: WindowId,
}

#[derive(Debug, Bound)]
#[kind(name = "lattice.studio_test.screen")]
struct StudioScreen {
    palette: Palette,
    radius: f32,
    radius_commits: u32,
    uv: Vec2,
    position: Vec3,
    position_commits: u32,
    csg_mode: u32,
    wireframe: bool,
    disabled_checkbox_toggles: u32,
    split_ratio: f32,
    split_commits: u32,
    collapsed: SplitCollapse,
    selected_node: u32,
    root_expanded: bool,
    visible_toggles: u32,
    lock_toggles: u32,
    large_tree: bool,
    visible_ids: Vec<RowId>,
    large_labels: Vec<Str>,
    ui: Screen,
}

aethereal_ui::style! {
    studio_root(p: &Palette): surfaced(p, Surface::Deepest, Ink::Divider) {
        width: fill,
        height: fill,
        padding: xy(12.0, 12.0),
    }
    pane_column(p: &Palette): surfaced(p, Surface::Sheet, Ink::Divider) {
        width: fill,
        height: fill,
        padding: xy(12.0, 12.0),
        gap: Spacing::Sm.gap_rows(),
        radius: 4.0,
    }
    inspector_row {
        width: fill,
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    inspector_label(p: &Palette): mono_small(p, Ink::Dim) {
        width: px(84.0),
        shrink: 0.0,
    }
}

aethereal_ui::view! { StudioScreen, ui,
    Column { style: studio_root(&self.palette),
        SplitPane {
            ..,
            palette: self.palette,
            axis: Axis::Row,
            ratio: self.split_ratio,
            default_ratio: 0.34,
            min_ratio: 0.2,
            max_ratio: 0.8,
            min_first_pixels: 220.0,
            min_second_pixels: 360.0,
            collapsed: self.collapsed,
            change => self.set_split(),
            commit => self.commit_split(),
            Column { style: pane_column(&self.palette),
                Text { style: mono_small(&self.palette, Ink::Text), "Scene Outliner" }
                Scroll { .., name: outliner_scroll, style: tree_scroll_style(&self.palette), items: self.visible_ids as row_id key row_id.id,
                    TreeRow {
                        palette: self.palette,
                        item: self.tree_item(row_id),
                        select => self.on_tree_select(),
                        toggle_expand => self.on_tree_expand(),
                        toggle_visible => self.on_tree_visible(),
                        toggle_lock => self.on_tree_lock(),
                    }
                }
            }
            Column { style: pane_column(&self.palette),
                Text { style: mono_small(&self.palette, Ink::Text), "Inspector" }
                Row { style: inspector_row,
                    Text { style: inspector_label(&self.palette), "Radius" }
                    NumberField {
                        ..,
                        name: radius_field,
                        palette: self.palette,
                        value: self.radius,
                        min: 0.0,
                        max: 100.0,
                        step: 0.5,
                        precision: 2,
                        suffix: "m",
                        reset_value: self.radius_reset(),
                        change => self.set_radius(),
                        commit => self.commit_radius(),
                    }
                }
                Row { style: inspector_row,
                    Text { style: inspector_label(&self.palette), "UV Scale" }
                    Vec2Field {
                        ..,
                        palette: self.palette,
                        value: self.uv,
                        min: -50.0,
                        max: 50.0,
                        step: 0.1,
                        change => self.set_uv(),
                    }
                }
                Row { style: inspector_row,
                    Text { style: inspector_label(&self.palette), "Position" }
                    Vec3Field {
                        ..,
                        name: position_field,
                        palette: self.palette,
                        value: self.position,
                        min: -100.0,
                        max: 100.0,
                        step: 0.25,
                        suffix: "m",
                        reset_value: self.origin_reset(),
                        change => self.set_position(),
                        commit => self.commit_position(),
                    }
                }
                Row { style: inspector_row,
                    Text { style: inspector_label(&self.palette), "CSG Op" }
                    SegmentedControl {
                        ..,
                        palette: self.palette,
                        options: self.csg_items(),
                        selected: self.csg_mode,
                        choose => self.set_csg_mode(),
                    }
                }
                Row { style: inspector_row,
                    Checkbox {
                        ..,
                        name: wireframe_checkbox,
                        palette: self.palette,
                        checked: self.wireframe,
                        label: "Wireframe",
                        toggle => self.toggle_wireframe(),
                    }
                    Checkbox {
                        name: disabled_checkbox,
                        palette: self.palette,
                        checked: false,
                        label: "Locked Grid",
                        disabled: true,
                        toggle => self.toggle_disabled_checkbox(),
                    }
                }
            }
        }
    }
}

impl Controls for StudioScreen {}

#[aethereal_ui::events]
impl StudioScreen {
    const fn set_radius(&mut self, value: f32) {
        self.radius = value;
    }

    const fn commit_radius(&mut self, value: f32) {
        self.radius = value;
        self.radius_commits += 1;
    }

    const fn set_uv(&mut self, value: Vec2) {
        self.uv = value;
    }

    const fn set_position(&mut self, value: Vec3) {
        self.position = value;
    }

    const fn commit_position(&mut self, value: Vec3) {
        self.position = value;
        self.position_commits += 1;
    }

    const fn set_csg_mode(&mut self, mode: u32) {
        self.csg_mode = mode;
    }

    const fn toggle_wireframe(&mut self) {
        self.wireframe = !self.wireframe;
    }

    const fn toggle_disabled_checkbox(&mut self) {
        self.disabled_checkbox_toggles += 1;
    }

    const fn set_split(&mut self, ratio: f32) {
        self.split_ratio = ratio;
    }

    const fn commit_split(&mut self, ratio: f32) {
        self.split_ratio = ratio;
        self.split_commits += 1;
    }

    const fn on_tree_select(&mut self, selection: TreeSelect) {
        self.selected_node = selection.id;
    }

    fn on_tree_expand(&mut self, id: u32) {
        if id == 1 {
            self.root_expanded = !self.root_expanded;
            self.sync_visible_ids();
        }
    }

    const fn on_tree_visible(&mut self, _: u32) {
        self.visible_toggles += 1;
    }

    const fn on_tree_lock(&mut self, _: u32) {
        self.lock_toggles += 1;
    }
}

impl StudioScreen {
    #[allow(clippy::unused_self, clippy::unnecessary_wraps, reason = "called via self.radius_reset() in view! markup")]
    const fn radius_reset(&self) -> Option<f32> {
        Some(1.0)
    }

    #[allow(clippy::unused_self, clippy::unnecessary_wraps, reason = "called via self.origin_reset() in view! markup")]
    const fn origin_reset(&self) -> Option<Vec3> {
        Some(Vec3::ZERO)
    }

    #[allow(clippy::unused_self, reason = "called via self.csg_items() in view! markup")]
    fn csg_items(&self) -> SegmentItems {
        [
            SegmentItem::new(0, text!("Union")).icon(Icon::Plus),
            SegmentItem::new(1, text!("Subtract")).icon(Icon::Minus),
            SegmentItem::new(2, text!("Intersect")).disabled(true),
            SegmentItem::new(3, text!("Smooth")),
        ]
        .into_iter()
        .collect()
    }

    fn sync_visible_ids(&mut self) {
        self.visible_ids = if self.large_tree {
            (0..1000_u32).map(|id| RowId { id }).collect()
        } else if self.root_expanded {
            vec![RowId { id: 1 }, RowId { id: 2 }, RowId { id: 3 }, RowId { id: 4 }]
        } else {
            vec![RowId { id: 1 }]
        };
    }

    #[allow(clippy::trivially_copy_pass_by_ref, reason = "view! items loop passes &RowId")]
    fn tree_item(&self, row: &RowId) -> TreeItem {
        let id = row.id;
        if self.large_tree {
            let index = usize::try_from(id).unwrap_or(0);
            let label = self.large_labels.get(index).cloned().unwrap_or_else(Str::empty);
            let depth = u16::try_from(id % 4).unwrap_or(0);
            let mut item = TreeItem::new(id, depth, label).selected(id == self.selected_node);
            if id.is_multiple_of(5) {
                item = item.branch(true).icon(Icon::Box);
            }
            return item;
        }
        match id {
            1 => TreeItem::new(1, 0, text!("CSG Root"))
                .branch(self.root_expanded)
                .selected(self.selected_node == 1)
                .icon(Icon::Box)
                .with_visible(true)
                .with_locked(false),
            2 => TreeItem::new(2, 1, text!("Primary Sphere"))
                .selected(self.selected_node == 2)
                .icon(Icon::Inspect)
                .with_visible(true),
            3 => TreeItem::new(3, 1, text!("Cutout Group"))
                .branch(true)
                .selected(self.selected_node == 3)
                .icon(Icon::Box),
            _ => TreeItem::new(4, 2, text!("Inner Torus"))
                .selected(self.selected_node == 4)
                .muted(true)
                .with_visible(false)
                .with_locked(true),
        }
    }
}

#[actor(with(aethereal_ui::screen))]
impl StudioScreen {
    fn begin(config: StudioConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(Frame::Main(config.window));
        let viewport = Viewport::window(WIDTH, HEIGHT, 1.0);
        let ui = Screen::begin(target, viewport, turn)?;
        Ok(Self {
            palette: Palette::of(Theme::Lichen, Opacity::Solid),
            radius: 2.5,
            radius_commits: 0,
            uv: Vec2::new(1.0, 2.0),
            position: Vec3::new(1.0, 2.0, 3.0),
            position_commits: 0,
            csg_mode: 0,
            wireframe: true,
            disabled_checkbox_toggles: 0,
            split_ratio: 0.34,
            split_commits: 0,
            collapsed: SplitCollapse::None,
            selected_node: 2,
            root_expanded: true,
            visible_toggles: 0,
            lock_toggles: 0,
            large_tree: false,
            visible_ids: vec![RowId { id: 1 }, RowId { id: 2 }, RowId { id: 3 }, RowId { id: 4 }],
            large_labels: (0..1000_u32).map(|index| text!("Node {index:04}")).collect(),
            ui,
        })
    }

    #[tell]
    fn set_theme(&mut self, msg: SetTheme) -> Result<(), Fault> {
        self.palette = Palette::of(msg.0, Opacity::Solid);
        Ok(())
    }

    #[tell]
    fn set_collapse(&mut self, msg: SetCollapse) -> Result<(), Fault> {
        self.collapsed = msg.0;
        Ok(())
    }

    #[tell]
    fn set_large_tree(&mut self, msg: SetLargeTree) -> Result<(), Fault> {
        self.large_tree = msg.0;
        self.sync_visible_ids();
        Ok(())
    }

    #[request]
    #[allow(clippy::disallowed_methods, clippy::cast_precision_loss)]
    fn run_bench(&mut self, _: RunBench) -> Result<BenchReport, Fault> {
        use aethereal_ui::View;
        use std::time::Instant;

        let frames = 100_u64;
        let _ = self.ui.prepare_at(self.view(), &[], Time::from_nanos(1_000_000_000));

        let build_start = Instant::now();
        let mut built_trees = Vec::with_capacity(usize::try_from(frames).unwrap_or(100));
        for _ in 0..frames {
            built_trees.push(self.view());
        }
        let avg_build_us = build_start.elapsed().as_secs_f64() * 1e6 / (frames as f64);

        let mut unchanged_orders = 0_u32;
        let unchanged_start = Instant::now();
        for (frame, tree) in built_trees.into_iter().enumerate() {
            let now = Time::from_nanos((frame as u64 + 100) * 16_000_000);
            let prepared = self.ui.prepare_at(tree, &[], now);
            unchanged_orders =
                unchanged_orders.saturating_add(u32::try_from(prepared.orders.len()).unwrap_or(u32::MAX));
        }
        let avg_unchanged_us = unchanged_start.elapsed().as_secs_f64() * 1e6 / (frames as f64);

        let mut toggle_orders = 0_usize;
        let toggle_start = Instant::now();
        for step in 0..frames {
            self.selected_node = u32::try_from(step % 2).unwrap_or(0);
            let tree = self.view();
            let prepared = self.ui.prepare_at(tree, &[], Time::from_nanos((step + 400) * 16_000_000));
            toggle_orders += prepared.orders.len();
        }
        let avg_toggle_us = toggle_start.elapsed().as_secs_f64() * 1e6 / (frames as f64);
        let avg_toggle_orders = (toggle_orders as f64) / (frames as f64);

        Ok(BenchReport { avg_build_us, avg_unchanged_us, unchanged_orders, avg_toggle_us, avg_toggle_orders })
    }
}

impl Bootstrap<StudioBench> for StudioScreen {
    const SECTION: &'static str = "studio";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, StudioBench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), StudioConfig { window: windows.first().id() })?;
        Ok(())
    }
}

fn boot_studio() -> Result<(Harness<StudioBench>, ActorRef<StudioScreen>), Unheard> {
    let settings = EngineSettings { blob_bytes: 1 << 24, ..Default::default() };
    let program = StudioBench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<StudioScreen>();
    let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let actor = harness.root::<StudioScreen>();
    run_frames(&mut harness, 4);
    Ok((harness, actor))
}

fn run_frames(harness: &mut Harness<StudioBench>, frames: usize) {
    harness.settle();
    for _ in 0..frames {
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }
}

struct StudioDriver<'a> {
    harness: &'a mut Harness<StudioBench>,
    actor: ActorRef<StudioScreen>,
}

impl ScreenDriver for StudioDriver<'_> {
    fn screen(&mut self) -> &Screen {
        &self.harness.state(self.actor).expect("studio screen state").ui
    }

    fn drive(&mut self, action: SandboxAction) -> SandboxInputApplied {
        let asked = self.harness.ask(self.actor, &SandboxInput { action }).expect("ask SandboxInput");
        let Answered::Yes(applied) = self.harness.answer(asked).expect("answer SandboxInput") else {
            panic!("SandboxInput unanswered");
        };
        run_frames(self.harness, 3);
        applied
    }
}

fn center_of(rect: Rect2) -> Vec2 {
    Vec2::new((rect.min.x + rect.max.x) * 0.5, (rect.min.y + rect.max.y) * 0.5)
}

fn find_named_path(report: &ScreenInspected, name: &str) -> Str {
    report
        .nodes
        .iter()
        .find(|node| node.name.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("expected named node `{name}`"))
        .path
        .clone()
}

#[test]
fn all_studio_controls_pass_strict_audit_across_every_theme_and_collapse_mode() -> Result<(), Unheard> {
    // Catches low-contrast text, small hit targets (<16px), overlapping interactive bounds, clipped labels, or
    // viewport overflow across Lichen, Slate, Stone, and light Bloom themes as well as SplitPane collapse transitions.
    let (mut harness, actor) = boot_studio()?;

    for theme in Theme::ALL {
        harness.tell(actor, &SetTheme(theme))?;
        run_frames(&mut harness, 3);
        let mut driver = StudioDriver { harness: &mut harness, actor };
        let _ = assert_screen_clean(driver.screen());
    }

    for collapse in [SplitCollapse::First, SplitCollapse::Second, SplitCollapse::None] {
        harness.tell(actor, &SetCollapse(collapse))?;
        run_frames(&mut harness, 3);
        let mut driver = StudioDriver { harness: &mut harness, actor };
        let _ = assert_screen_clean(driver.screen());
    }

    Ok(())
}

#[test]
fn studio_controls_interactive_contracts_via_sandbox_input() -> Result<(), Unheard> {
    // Catches broken click-to-type + Enter commit on NumberField/Vec3Field, SegmentedControl click + ArrowRight
    // skipping disabled items, Checkbox toggle + disabled inertness + zero layout shift, and TreeRow selection.
    let (mut harness, actor) = boot_studio()?;

    let (base_report, radius_path, disabled_cb_path, wireframe_cb_path, pos_x_rect) = {
        let mut driver = StudioDriver { harness: &mut harness, actor };
        let report = assert_screen_clean(driver.screen());
        let radius_path = find_named_path(&report, "radius_field");
        let disabled_cb_path = find_named_path(&report, "disabled_checkbox");
        let wireframe_cb_path = find_named_path(&report, "wireframe_checkbox");
        let pos_path = find_named_path(&report, "position_field");
        let x_prefix = format!("{pos_path}/0");
        let pos_x_rect =
            report.nodes.iter().find(|node| node.path.as_str() == x_prefix).expect("Vec3Field X axis scrubber").rect;
        (report, radius_path, disabled_cb_path, wireframe_cb_path, pos_x_rect)
    };

    // 1. Checkbox toggles on click with zero layout shift; disabled checkbox stays inert.
    {
        let mut driver = StudioDriver { harness: &mut harness, actor };
        let clicked = driver.drive(SandboxAction::ClickPath { path: wireframe_cb_path.clone() });
        assert!(clicked.applied);
        let after_toggle = assert_screen_clean(driver.screen());
        assert_no_layout_shift(&base_report, &after_toggle, &[wireframe_cb_path.as_str()]);
        assert_disabled_inert(&mut driver, disabled_cb_path.as_str());
    }
    assert!(!harness.state(actor)?.wireframe, "Wireframe checkbox must toggle off");
    assert_eq!(harness.state(actor)?.disabled_checkbox_toggles, 0);

    // 2. SegmentedControl selects enabled option on click and ArrowRight skips disabled Intersect.
    {
        let mut driver = StudioDriver { harness: &mut harness, actor };
        let clicked = driver.drive(SandboxAction::ClickLabel { text: text!("Subtract") });
        assert!(clicked.applied);
    }
    assert_eq!(harness.state(actor)?.csg_mode, 1);

    {
        let mut driver = StudioDriver { harness: &mut harness, actor };
        let _ = driver.drive(SandboxAction::Key { code: text!("ArrowRight"), key: text!("ArrowRight") });
    }
    assert_eq!(harness.state(actor)?.csg_mode, 3, "ArrowRight must skip disabled segment item");

    // 3. NumberField click-to-type + Enter commits change + commit; ArrowRight steps by 0.5.
    {
        let mut driver = StudioDriver { harness: &mut harness, actor };
        let clicked = driver.drive(SandboxAction::ClickPath { path: radius_path });
        assert!(clicked.applied);
        let _ = driver.drive(SandboxAction::TypeText { text: text!("12.75") });
        let _ = driver.drive(SandboxAction::Key { code: text!("Enter"), key: text!("Enter") });
        let _ = driver.drive(SandboxAction::Key { code: text!("ArrowRight"), key: text!("ArrowRight") });
    }
    let state = harness.state(actor)?;
    assert!((state.radius - 13.25).abs() < 1e-4, "expected 13.25 after type+step, got {}", state.radius);
    assert_eq!(state.radius_commits, 2);

    // 4. Vec3Field X scrubber click-to-type + Enter updates Vec3.x while preserving y and z.
    {
        let mut driver = StudioDriver { harness: &mut harness, actor };
        let clicked = driver.drive(SandboxAction::ClickAt { at: center_of(pos_x_rect) });
        assert!(clicked.applied);
        let _ = driver.drive(SandboxAction::TypeText { text: text!("7.5") });
        let _ = driver.drive(SandboxAction::Key { code: text!("Enter"), key: text!("Enter") });
    }
    let state = harness.state(actor)?;
    assert_eq!(state.position, Vec3::new(7.5, 2.0, 3.0));
    assert_eq!(state.position_commits, 1);

    // 5. TreeRow click selects node 3 ("Cutout Group"), and clicking root chevron collapses its children.
    let root_chevron_path = {
        let mut driver = StudioDriver { harness: &mut harness, actor };
        let clicked = driver.drive(SandboxAction::ClickLabel { text: text!("Cutout Group") });
        assert!(clicked.applied);
        let report = assert_screen_clean(driver.screen());
        let scroll_path = find_named_path(&report, "outliner_scroll");
        format!("{scroll_path}/#1/1")
    };
    assert_eq!(harness.state(actor)?.selected_node, 3);

    {
        let mut driver = StudioDriver { harness: &mut harness, actor };
        let collapsed = driver.drive(SandboxAction::ClickPath { path: Str::copy_str(&root_chevron_path) });
        assert!(collapsed.applied);
        let after_collapse = assert_screen_clean(driver.screen());
        assert!(
            !after_collapse.nodes.iter().any(|node| node.text.as_str() == "Cutout Group"),
            "collapsing CSG Root must hide its descendant rows"
        );
    }
    assert!(!harness.state(actor)?.root_expanded);

    Ok(())
}

#[test]
fn split_pane_handle_keyboard_step_and_reset_keep_layout_clean() -> Result<(), Unheard> {
    // Catches splitter handle keyboard step (ArrowRight) or Enter reset failing to update ratio or introducing audit findings.
    let (mut harness, actor) = boot_studio()?;
    let splitter_path = {
        let mut driver = StudioDriver { harness: &mut harness, actor };
        let report = assert_screen_clean(driver.screen());
        report
            .nodes
            .iter()
            .find(|node| node.path.as_str() == "0/0/2")
            .expect("SplitPane splitter handle at 0/0/2")
            .path
            .clone()
    };
    {
        let mut driver = StudioDriver { harness: &mut harness, actor };
        let _ = driver.drive(SandboxAction::ClickPath { path: splitter_path });
        let _ = driver.drive(SandboxAction::Key { code: text!("ArrowRight"), key: text!("ArrowRight") });
        let _ = assert_screen_clean(driver.screen());
    }
    let ratio_after_step = harness.state(actor)?.split_ratio;
    assert!((ratio_after_step - 0.36).abs() < 1e-4, "expected ratio 0.36 after ArrowRight, got {ratio_after_step}");

    {
        let mut driver = StudioDriver { harness: &mut harness, actor };
        let _ = driver.drive(SandboxAction::Key { code: text!("Enter"), key: text!("Enter") });
        let _ = assert_screen_clean(driver.screen());
    }
    assert!((harness.state(actor)?.split_ratio - 0.34).abs() < 1e-4, "Enter on splitter must reset to default_ratio");

    Ok(())
}

#[test]
#[allow(clippy::print_stdout)]
fn bench_1000_row_windowed_tree_view() -> Result<(), Unheard> {
    // Verifies O(viewport) windowed virtualization and Listings caching on a 1,000-row TreeView inside Scroll:
    // only visible rows are built, unchanged prepare_at emits 0 GPU orders, and 1-row selection toggle stays fast.
    let (mut harness, actor) = boot_studio()?;
    harness.tell(actor, &SetLargeTree(true))?;
    run_frames(&mut harness, 4);

    let inspected = {
        let mut driver = StudioDriver { harness: &mut harness, actor };
        assert_screen_clean(driver.screen())
    };
    let scroll_path = find_named_path(&inspected, "outliner_scroll");
    let row_prefix = format!("{scroll_path}/#");
    let visible_tree_rows = inspected
        .nodes
        .iter()
        .filter(|node| node.path.as_str().strip_prefix(row_prefix.as_str()).is_some_and(|rest| !rest.contains('/')))
        .count();
    assert!(
        visible_tree_rows > 15 && visible_tree_rows < 60,
        "expected windowed slice of 1,000 rows (~25-35 rows), saw {visible_tree_rows} built TreeRow items"
    );

    let asked = harness.ask(actor, &RunBench)?;
    let Answered::Yes(report) = harness.answer(asked)? else {
        panic!("RunBench unanswered");
    };
    assert_eq!(report.unchanged_orders, 0, "unchanged prepare_at must emit 0 GPU orders");

    println!(
        "1000-row Windowed TreeView: built_rows={visible_tree_rows}/1000 | build={:.1} us | unchanged_prepare={:.1} us (orders={}) | 1-row_toggle={:.1} us (avg_orders={:.1})",
        report.avg_build_us,
        report.avg_unchanged_us,
        report.unchanged_orders,
        report.avg_toggle_us,
        report.avg_toggle_orders,
    );
    Ok(())
}

desk!(
    struct TreeWindowDesk(Kept);
);

impl Bootstrap<TreeWindowDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, TreeWindowDesk, Self>,
    ) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let surface = WinSurface { width: WIDTH, height: HEIGHT, scale: 1.0 };
        let window = opening.open(text!("lattice-tree-window"), surface, Mode::Windowed, true);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        let windows = InitialWindows::found(cx, window.window(), &[])?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));
        Ok((windows,))
    }
}

impl Bootstrap<TreeWindowDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, TreeWindowDesk, Self>,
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
#[kind(name = "lattice.studio_test.set_tree_count")]
struct SetTreeCount(u32);

#[derive(Debug, Bound)]
#[kind(name = "lattice.studio_test.tree_window_screen")]
struct TreeWindowScreen {
    palette: Palette,
    labels: Vec<Str>,
    selected_id: u32,
    ui: Screen,
}

aethereal_ui::view! { TreeWindowScreen, ui,
    Column { style: studio_root(&self.palette),
        TreeView {
            ..,
            name: direct_tree_view,
            palette: self.palette,
            rows: self.items(),
            empty_label: "No hierarchy items",
            select => self.on_select(),
        }
    }
}

impl Controls for TreeWindowScreen {}

#[aethereal_ui::events]
impl TreeWindowScreen {
    const fn on_select(&mut self, sel: TreeSelect) {
        self.selected_id = sel.id;
    }
}

impl TreeWindowScreen {
    fn items(&self) -> Vec<TreeItem> {
        self.labels
            .iter()
            .enumerate()
            .map(|(index, label)| {
                let id = u32::try_from(index).unwrap_or(0);
                let depth = u16::try_from(id % 4).unwrap_or(0);
                TreeItem::new(id, depth, label.clone()).selected(id == self.selected_id)
            })
            .collect()
    }
}

#[actor(with(aethereal_ui::screen))]
impl TreeWindowScreen {
    fn begin(config: StudioConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(Frame::Main(config.window));
        let viewport = Viewport::window(WIDTH, HEIGHT, 1.0);
        let ui = Screen::begin(target, viewport, turn)?;
        let labels = (0..500_u32).map(|index| text!("Item {index:04}")).collect();
        Ok(Self { palette: Palette::of(Theme::Lichen, Opacity::Solid), labels, selected_id: 0, ui })
    }

    #[tell]
    fn set_count(&mut self, msg: SetTreeCount) -> Result<(), Fault> {
        self.labels = (0..msg.0).map(|index| text!("Item {index:04}")).collect();
        Ok(())
    }
}

impl Bootstrap<TreeWindowDesk> for TreeWindowScreen {
    const SECTION: &'static str = "tree_window";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, TreeWindowDesk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), StudioConfig { window: windows.first().id() })?;
        Ok(())
    }
}

#[test]
fn tree_view_in_view_macro_windows_500_rows_automatically() -> Result<(), Unheard> {
    // Catches TreeView eagerly building all 500 TreeRow subtrees in view! instead of windowing through Screen::rows.
    let settings = EngineSettings { blob_bytes: 1 << 24, ..Default::default() };
    let program = TreeWindowDesk::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<TreeWindowScreen>();
    let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let actor = harness.root::<TreeWindowScreen>();
    harness.settle();
    for _ in 0..4 {
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }

    let inspected = assert_screen_clean(&harness.state(actor)?.ui);
    let tree_path = find_named_path(&inspected, "direct_tree_view");
    let row_prefix = format!("{tree_path}/#");
    let initial_rows = inspected
        .nodes
        .iter()
        .filter(|node| node.path.as_str().strip_prefix(row_prefix.as_str()).is_some_and(|rest| !rest.contains('/')))
        .count();
    assert!(initial_rows > 15 && initial_rows < 60, "expected windowed slice of 500 TreeView rows, saw {initial_rows}");
    assert!(
        inspected.nodes.iter().any(|node| node.text.as_str() == ("Item 0000")),
        "top visible row must be present before scrolling"
    );
    assert!(
        !inspected.nodes.iter().any(|node| node.text.as_str() == ("Item 0200")),
        "offscreen row 200 must not be built before scrolling"
    );

    // Wheel down past row 0 and confirm the window slides to mount later items.
    for _ in 0..10 {
        let asked = harness.ask(
            actor,
            &SandboxInput {
                action: SandboxAction::WheelAt { at: Vec2::new(200.0, 200.0), delta: Vec2::new(0.0, 240.0) },
            },
        )?;
        let _ = harness.answer(asked)?;
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }
    let scrolled = assert_screen_clean(&harness.state(actor)?.ui);
    assert!(
        !scrolled.nodes.iter().any(|node| node.text.as_str() == ("Item 0000")),
        "row 0 must leave the windowed tree after scrolling down"
    );
    let scrolled_rows = scrolled
        .nodes
        .iter()
        .filter(|node| node.path.as_str().strip_prefix(row_prefix.as_str()).is_some_and(|rest| !rest.contains('/')))
        .count();
    assert!(
        scrolled_rows > 15 && scrolled_rows < 60,
        "windowed slice must remain bounded after scrolling, saw {scrolled_rows}"
    );
    let max_visible_id = scrolled
        .nodes
        .iter()
        .filter_map(|node| node.text.as_str().strip_prefix("Item ").and_then(|num| num.parse::<u32>().ok()))
        .max()
        .unwrap_or(0);
    assert!(
        max_visible_id >= 60,
        "later rows must enter the windowed tree after scrolling down, max visible id was {max_visible_id}"
    );

    // Clearing rows renders the empty_label fallback cleanly.
    harness.tell(actor, &SetTreeCount(0))?;
    for _ in 0..3 {
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }
    let empty = assert_screen_clean(&harness.state(actor)?.ui);
    assert!(
        empty.nodes.iter().any(|node| node.text.as_str() == ("No hierarchy items")),
        "empty TreeView must render its empty_label"
    );

    Ok(())
}

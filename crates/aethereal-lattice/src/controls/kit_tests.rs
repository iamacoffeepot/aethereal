//! Headless `Screen::inspect` and interaction contract tests for the structural, action-state, alert, and hover-card
//! controls across every [`Theme`] (dark and light).

use super::{
    ActionButton, ActionRole, ActionState, AlertTone, ChromeButton, HeaderBar, HoverCard, IconButton, InlineAlert,
    ListRow, TagBadge, Tone,
};
use crate::icons::Icon;
use crate::palette::{Ink, Opacity, Palette, Surface, Theme};
use crate::styles::{Spacing, mono_small, surfaced};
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
use aethereal_ui::prelude::*;
use aethereal_ui::{
    PopupDismiss, SandboxAction, SandboxInput, SandboxInputApplied, ScreenDriver, ScreenInspected, Target, Viewport,
    assert_disabled_inert, assert_interactive_hover, assert_no_layout_shift, assert_popup_dismisses,
    assert_screen_clean,
};
use aethereal_window::{InitialWindows, Mode, Opening, Surface as WinSurface, WindowFeed, WindowId, Windows};
use core::any::Any;
use core::time::Duration;
use std::sync::Arc;

const WIDTH: u32 = 960;
const HEIGHT: u32 = 820;

desk!(
    struct KitBench(Kept);
);

#[derive(Default)]
struct Kept {
    windows: Vec<WindowFeed>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<KitBench> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut Bootstrapping<'_, KitBench, Self>,
    ) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let surface = WinSurface { width: WIDTH, height: HEIGHT, scale: 1.0 };
        let window = opening.open(text!("lattice-kit"), surface, Mode::Windowed, true);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        let windows = InitialWindows::found(cx, window.window(), &[])?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));
        Ok((windows,))
    }
}

impl Bootstrap<KitBench> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, KitBench, Self>,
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
#[kind(name = "lattice.kit_test.set_theme")]
struct SetTheme(Theme);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "lattice.kit_test.action_mode")]
enum ActionMode {
    Ready,
    Busy,
    DisabledWithReason,
    DisabledQuiet,
}

#[derive(Debug, Clone, Plain)]
#[kind(name = "lattice.kit_test.set_mode")]
struct SetActionMode(ActionMode);

#[derive(Debug, Clone, Plain)]
#[kind(name = "lattice.kit_test.config")]
struct KitConfig {
    window: WindowId,
}

#[derive(Debug, Bound)]
#[kind(name = "lattice.kit_test.screen")]
struct KitScreen {
    palette: Palette,
    action_mode: ActionMode,
    action_clicks: u32,
    header_clicks: u32,
    icon_clicks: u32,
    disabled_icon_clicks: u32,
    disabled_chrome_clicks: u32,
    row_clicks: u32,
    disabled_row_clicks: u32,
    alert_dismisses: u32,
    row_selected: bool,
    ui: Screen,
}

aethereal_ui::style! {
    kit_root(p: &Palette): surfaced(p, Surface::Sheet, Ink::Divider) {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        padding: Spacing::Lg.pad_all(),
        gap: Spacing::Md.gap_rows(),
        align_items: Alignment::Stretch,
    }
    kit_row {
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    kit_list {
        width: Length::Share(1.0),
        gap: Spacing::Xs.gap_rows(),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
}

aethereal_ui::view! { KitScreen, ui,
    Column { style: kit_root(&self.palette),
        HeaderBar {
            palette: self.palette,
            title: "Workspace Overview",
            subtitle: "Shared structural header with trailing actions",
            ActionButton {
                palette: self.palette,
                role: ActionRole::Secondary,
                label: "Refresh",
                state: ActionState::Ready,
                hint: "Reload status",
                click => self.header_clicked(),
            }
            IconButton {
                palette: self.palette,
                role: ActionRole::Ghost,
                icon: Icon::Settings,
                label: "Settings",
                state: ActionState::Ready,
                click => self.icon_clicked(),
            }
        }
        Row { style: kit_row,
            ActionButton {
                palette: self.palette,
                role: ActionRole::Primary,
                label: "Deploy",
                state: self.primary_state(),
                hint: "Deploy release build",
                click => self.action_clicked(),
            }
            ActionButton {
                palette: self.palette,
                role: ActionRole::Destructive,
                label: "Reset",
                state: self.busy_reset_state(),
                hint: "",
                click => self.action_clicked(),
            }
            IconButton {
                palette: self.palette,
                role: ActionRole::Secondary,
                icon: Icon::Trash,
                label: "Delete",
                state: self.disabled_delete_state(),
                click => self.disabled_icon_clicked(),
            }
            ChromeButton {
                palette: self.palette,
                tone: Tone::Disabled,
                click => self.disabled_chrome_clicked(),
                "Disabled Chrome"
            }
            HoverCard {
                palette: self.palette,
                side: Side::Below,
                title: "Build Cache",
                detail: "Shared artifacts stay warm across fixed worktrees.",
                Text { style: mono_small(&self.palette, Ink::Text), "Cache Details" }
            }
        }
        Column { style: kit_list,
            ListRow {
                palette: self.palette,
                title: "Active Workspace",
                subtitle: "Ready for interactive selection",
                selected: self.row_selected,
                disabled: false,
                click => self.row_clicked(),
                TagBadge { palette: self.palette, "Ready" }
            }
            ListRow {
                palette: self.palette,
                title: "Locked Workspace",
                subtitle: "Unavailable during maintenance",
                selected: false,
                disabled: true,
                click => self.disabled_row_clicked(),
                TagBadge { palette: self.palette, "Locked" }
            }
        }
        Column { style: kit_list,
            InlineAlert {
                palette: self.palette,
                tone: AlertTone::Info,
                title: "Sync scheduled",
                detail: "Background indexing runs automatically every hour.",
                dismissible: true,
                dismiss => self.alert_dismissed(),
            }
            InlineAlert {
                palette: self.palette,
                tone: AlertTone::Success,
                title: "Checks passed",
                detail: "All verification gates completed cleanly.",
                dismissible: false,
                dismiss => self.alert_dismissed(),
            }
            InlineAlert {
                palette: self.palette,
                tone: AlertTone::Warn,
                title: "Disk usage rising",
                detail: "Consider pruning older snapshots soon.",
                dismissible: false,
                dismiss => self.alert_dismissed(),
            }
            InlineAlert {
                palette: self.palette,
                tone: AlertTone::Error,
                title: "Connection lost",
                detail: "Retry once the remote endpoint comes back online.",
                dismissible: false,
                dismiss => self.alert_dismissed(),
            }
        }
    }
}

impl Controls for KitScreen {}

#[aethereal_ui::events]
impl KitScreen {
    const fn action_clicked(&mut self) {
        self.action_clicks += 1;
    }

    const fn header_clicked(&mut self) {
        self.header_clicks += 1;
    }

    const fn icon_clicked(&mut self) {
        self.icon_clicks += 1;
    }

    const fn disabled_icon_clicked(&mut self) {
        self.disabled_icon_clicks += 1;
    }

    const fn disabled_chrome_clicked(&mut self) {
        self.disabled_chrome_clicks += 1;
    }

    const fn row_clicked(&mut self) {
        self.row_clicks += 1;
        self.row_selected = !self.row_selected;
    }

    const fn disabled_row_clicked(&mut self) {
        self.disabled_row_clicks += 1;
    }

    const fn alert_dismissed(&mut self) {
        self.alert_dismisses += 1;
    }
}

impl KitScreen {
    fn primary_state(&self) -> ActionState {
        match self.action_mode {
            ActionMode::Ready => ActionState::Ready,
            ActionMode::Busy => ActionState::Busy(text!("Deploying")),
            ActionMode::DisabledWithReason => ActionState::Disabled(text!("Select a target first")),
            ActionMode::DisabledQuiet => ActionState::Disabled(Str::empty()),
        }
    }

    #[allow(clippy::unused_self, reason = "called via self.method() in view! markup")]
    fn busy_reset_state(&self) -> ActionState {
        ActionState::busy(text!("Resetting"))
    }

    #[allow(clippy::unused_self, reason = "called via self.method() in view! markup")]
    fn disabled_delete_state(&self) -> ActionState {
        ActionState::disabled(text!("Protected item"))
    }
}

#[actor(with(aethereal_ui::screen))]
impl KitScreen {
    fn begin(config: KitConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(Frame::Main(config.window));
        let viewport = Viewport::window(WIDTH, HEIGHT, 1.0);
        let ui = Screen::begin(target, viewport, turn)?;
        Ok(Self {
            palette: Palette::of(Theme::Lichen, Opacity::Solid),
            action_mode: ActionMode::Ready,
            action_clicks: 0,
            header_clicks: 0,
            icon_clicks: 0,
            disabled_icon_clicks: 0,
            disabled_chrome_clicks: 0,
            row_clicks: 0,
            disabled_row_clicks: 0,
            alert_dismisses: 0,
            row_selected: false,
            ui,
        })
    }

    #[tell]
    fn set_theme(&mut self, msg: SetTheme) -> Result<(), Fault> {
        self.palette = Palette::of(msg.0, Opacity::Solid);
        Ok(())
    }

    #[tell]
    fn set_mode(&mut self, msg: SetActionMode) -> Result<(), Fault> {
        self.action_mode = msg.0;
        Ok(())
    }
}

impl Bootstrap<KitBench> for KitScreen {
    const SECTION: &'static str = "kit";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, KitBench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), KitConfig { window: windows.first().id() })?;
        Ok(())
    }
}

fn boot_kit() -> Result<(Harness<KitBench>, ActorRef<KitScreen>), Unheard> {
    let settings = EngineSettings { blob_bytes: 1 << 24, ..Default::default() };
    let program = KitBench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<KitScreen>();
    let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let actor = harness.root::<KitScreen>();
    run_frames(&mut harness, 4);
    Ok((harness, actor))
}

fn run_frames(harness: &mut Harness<KitBench>, frames: usize) {
    harness.settle();
    for _ in 0..frames {
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }
}

struct KitDriver<'a> {
    harness: &'a mut Harness<KitBench>,
    actor: ActorRef<KitScreen>,
}

impl ScreenDriver for KitDriver<'_> {
    fn screen(&mut self) -> &Screen {
        &self.harness.state(self.actor).expect("kit screen state").ui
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

fn node_rect(report: &ScreenInspected, exact_text: &str) -> Rect2 {
    report
        .nodes
        .iter()
        .filter(|node| node.text.as_str() == exact_text)
        .max_by_key(|node| node.path.len())
        .unwrap_or_else(|| panic!("expected node with text `{exact_text}` in {:?}", report.nodes))
        .rect
}

fn center_of(rect: Rect2) -> Vec2 {
    Vec2::new((rect.min.x + rect.max.x) * 0.5, (rect.min.y + rect.max.y) * 0.5)
}

fn find_button_path_and_rect(report: &ScreenInspected, exact_text: &str) -> (Str, Rect2) {
    let leaf = report
        .nodes
        .iter()
        .filter(|node| node.text.as_str() == exact_text)
        .max_by_key(|node| node.path.len())
        .unwrap_or_else(|| panic!("expected leaf node `{exact_text}`"));
    let parent_path = leaf.path.as_str().rsplit_once('/').map_or(leaf.path.as_str(), |(parent, _)| parent);
    let candidate = report
        .nodes
        .iter()
        .find(|node| node.text.as_str() == exact_text && node.path.as_str() == parent_path)
        .unwrap_or(leaf);
    let maybe_button_path =
        candidate.path.as_str().rsplit_once('/').map_or(candidate.path.as_str(), |(parent, _)| parent);
    let button = report
        .nodes
        .iter()
        .find(|node| {
            node.text.as_str() == exact_text
                && node.path.as_str() == maybe_button_path
                && node.rect.width() > leaf.rect.width()
        })
        .unwrap_or(candidate);
    (button.path.clone(), button.rect)
}

#[test]
fn kit_controls_pass_screen_inspect_with_zero_findings_across_dark_and_light_themes() -> Result<(), Unheard> {
    let (mut harness, actor) = boot_kit()?;

    for theme in Theme::ALL {
        harness.tell(actor, &SetTheme(theme))?;
        run_frames(&mut harness, 3);

        let mut driver = KitDriver { harness: &mut harness, actor };
        let base = assert_screen_clean(driver.screen());
        let open_card = SandboxAction::HoverAt { at: center_of(node_rect(&base, "Cache Details")) };

        assert_popup_dismisses(&mut driver, open_card.clone(), "Build Cache", PopupDismiss::PointerLeave);
        assert_popup_dismisses(&mut driver, open_card, "Build Cache", PopupDismiss::Escape);
    }

    Ok(())
}

#[test]
fn action_button_and_chrome_button_enforce_disabled_busy_and_layout_stability() -> Result<(), Unheard> {
    let (mut harness, actor) = boot_kit()?;

    // 1. ActionButton Ready exposes hover feedback, fires click, and records baseline layout.
    let (ready_report, deploy_path, ready_rect) = {
        let mut driver = KitDriver { harness: &mut harness, actor };
        let ready_report = assert_screen_clean(driver.screen());
        let (deploy_path, ready_rect) = find_button_path_and_rect(&ready_report, "Deploy");
        assert!(ready_rect.height() >= 24.0, "ActionButton height must be >= 24px, got {}", ready_rect.height());
        assert_interactive_hover(&mut driver, deploy_path.as_str());
        let _ = driver.drive(SandboxAction::ClickAt { at: center_of(ready_rect) });
        (ready_report, deploy_path, ready_rect)
    };
    let _ = ready_rect;
    assert_eq!(harness.state(actor)?.action_clicks, 1);

    // 2. ActionButton Disabled (with reason tooltip) keeps zero layout shift and stays inert.
    harness.tell(actor, &SetActionMode(ActionMode::DisabledWithReason))?;
    run_frames(&mut harness, 3);
    {
        let mut driver = KitDriver { harness: &mut harness, actor };
        let disabled_reason_report = assert_screen_clean(driver.screen());
        assert_no_layout_shift(&ready_report, &disabled_reason_report, &[deploy_path.as_str()]);
        assert_disabled_inert(&mut driver, deploy_path.as_str());
    }
    assert_eq!(harness.state(actor)?.action_clicks, 1, "Disabled ActionButton must refuse clicks");

    // 3. ActionButton Disabled (without reason tooltip) also keeps zero layout shift and stays inert.
    harness.tell(actor, &SetActionMode(ActionMode::DisabledQuiet))?;
    run_frames(&mut harness, 3);
    {
        let mut driver = KitDriver { harness: &mut harness, actor };
        let disabled_quiet_report = assert_screen_clean(driver.screen());
        assert_no_layout_shift(&ready_report, &disabled_quiet_report, &[deploy_path.as_str()]);
        assert_disabled_inert(&mut driver, deploy_path.as_str());
    }

    // 4. ActionButton Busy and ChromeButton(Tone::Disabled) both remain inert with zero audit findings.
    harness.tell(actor, &SetActionMode(ActionMode::Busy))?;
    run_frames(&mut harness, 3);
    {
        let mut driver = KitDriver { harness: &mut harness, actor };
        let busy_report = assert_screen_clean(driver.screen());
        let (busy_path, _) = find_button_path_and_rect(&busy_report, "Deploying");
        assert_disabled_inert(&mut driver, busy_path.as_str());

        let (chrome_path, _) = find_button_path_and_rect(&busy_report, "Disabled Chrome");
        assert_disabled_inert(&mut driver, chrome_path.as_str());
    }
    assert_eq!(harness.state(actor)?.action_clicks, 1, "Busy ActionButton must refuse clicks");
    assert_eq!(harness.state(actor)?.disabled_chrome_clicks, 0);

    Ok(())
}

#[test]
fn header_bar_icon_button_list_row_and_inline_alert_enforce_interaction_contracts() -> Result<(), Unheard> {
    let (mut harness, actor) = boot_kit()?;

    // 1. HeaderBar trailing ActionButton and IconButton provide hover feedback and fire click; disabled IconButton is inert.
    let base_report = {
        let mut driver = KitDriver { harness: &mut harness, actor };
        let base_report = assert_screen_clean(driver.screen());

        let (refresh_path, refresh_rect) = find_button_path_and_rect(&base_report, "Refresh");
        assert_interactive_hover(&mut driver, refresh_path.as_str());
        let _ = driver.drive(SandboxAction::ClickAt { at: center_of(refresh_rect) });

        let settings_icon = base_report
            .nodes
            .iter()
            .find(|node| node.text.as_str() == "Settings" && node.interactive)
            .expect("ready Settings IconButton");
        assert!(
            settings_icon.rect.width() >= 24.0 && settings_icon.rect.height() >= 24.0,
            "ready IconButton must be >= 24x24, got {:?}",
            settings_icon.rect
        );
        assert_interactive_hover(&mut driver, settings_icon.path.as_str());
        let _ = driver.drive(SandboxAction::ClickAt { at: center_of(settings_icon.rect) });

        let disabled_icon = base_report
            .nodes
            .iter()
            .find(|node| node.text.as_str() == "Protected item")
            .expect("disabled Delete IconButton tooltip wrapper");
        let disabled_icon_path = format!("{}/0", disabled_icon.path.as_str());
        assert_disabled_inert(&mut driver, &disabled_icon_path);

        base_report
    };
    assert_eq!(harness.state(actor)?.header_clicks, 1);
    assert_eq!(harness.state(actor)?.icon_clicks, 1);
    assert_eq!(harness.state(actor)?.disabled_icon_clicks, 0, "Disabled IconButton must refuse clicks");

    // 2. ListRow enabled provides hover feedback and toggles selection with zero layout shift; disabled ListRow is inert.
    let (active_row_path, active_row_rect) = {
        let row = base_report
            .nodes
            .iter()
            .find(|node| node.text.as_str().contains("Active Workspace") && node.interactive)
            .expect("enabled ListRow button node");
        (row.path.clone(), row.rect)
    };
    let selected_report = {
        let mut driver = KitDriver { harness: &mut harness, actor };
        assert_interactive_hover(&mut driver, active_row_path.as_str());
        let _ = driver.drive(SandboxAction::ClickAt { at: center_of(active_row_rect) });
        let selected_report = assert_screen_clean(driver.screen());
        assert_no_layout_shift(&base_report, &selected_report, &[active_row_path.as_str()]);

        let disabled_row_node = selected_report
            .nodes
            .iter()
            .filter(|node| node.text.as_str().contains("Locked Workspace") && node.text.as_str().contains("Locked"))
            .max_by_key(|node| node.path.len())
            .expect("disabled ListRow button node");
        assert_disabled_inert(&mut driver, disabled_row_node.path.as_str());

        selected_report
    };
    assert_eq!(harness.state(actor)?.row_clicks, 1);
    assert!(harness.state(actor)?.row_selected);
    assert_eq!(harness.state(actor)?.disabled_row_clicks, 0, "Disabled ListRow must refuse clicks");

    // 3. InlineAlert dismissible button provides hover feedback and fires dismiss.
    let dismiss_node = selected_report
        .nodes
        .iter()
        .filter(|node| node.text.as_str() == "Dismiss" && node.interactive)
        .max_by_key(|node| node.path.len())
        .expect("dismiss IconButton inside dismissible InlineAlert");
    assert!(
        dismiss_node.rect.width() >= 24.0 && dismiss_node.rect.height() >= 24.0,
        "IconButton target must be >= 24x24, got {:?}",
        dismiss_node.rect
    );
    {
        let mut driver = KitDriver { harness: &mut harness, actor };
        assert_interactive_hover(&mut driver, dismiss_node.path.as_str());
        let _ = driver.drive(SandboxAction::ClickAt { at: center_of(dismiss_node.rect) });
    }
    assert_eq!(harness.state(actor)?.alert_dismisses, 1, "Dismissible InlineAlert must raise dismiss");

    Ok(())
}

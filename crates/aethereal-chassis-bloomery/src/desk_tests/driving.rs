//! How the desk tests drive a desk as a person does: what is clicked, pressed, and typed, and what its screen then
//! reports. Every driver here fails when what it aimed at was not there to take it, so a test never goes on to check a
//! screen its click did not reach.

use crate::tests::{Bench, desk_of, run, settings_of, window_of};
use crate::{Desk, Settings};
use aethereal_actor::{ActorRef, Answered};
use aethereal_bloomery_desk::styles::WorkbenchTheme;
use aethereal_bloomery_desk::{DeskNode, TitlebarNode};
use aethereal_bloomery_settings::SettingsNode;
use aethereal_data::{Str, text};
use aethereal_math::Vec2;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{
    InspectScreen, KeyPath, LayoutFindingKind, LayoutSeverity, SandboxAction, SandboxInput, SandboxInputApplied,
    Screen, ScreenDriver, ScreenInspected, check_lands,
};
use aethereal_window::{Button, Hearer, KeyEvent, Keyed, Over, Pointed, PointerEvent};

/// Every theme the desk wears, in the order its settings list them.
pub const THEMES: [WorkbenchTheme; 4] =
    [WorkbenchTheme::Sumi, WorkbenchTheme::Obsidian, WorkbenchTheme::Kuro, WorkbenchTheme::Washi];

/// What `desk`'s screen reports of itself as last laid out.
pub fn inspect(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<ScreenInspected, Unheard> {
    Ok(harness.state(desk)?.ui.inspect(&InspectScreen::default()))
}

/// A desk driven through mail, whose cycles that follow each action are run.
struct DeskDriver<'a> {
    harness: &'a mut Harness<Bench>,
    desk: ActorRef<Desk>,
}

impl ScreenDriver for DeskDriver<'_> {
    fn screen(&mut self) -> &Screen {
        &self.harness.state(self.desk).expect("the desk is up").ui
    }

    fn drive(&mut self, action: SandboxAction) -> SandboxInputApplied {
        let asked = self.harness.ask(self.desk, &SandboxInput { action }).expect("the desk takes input");
        let Answered::Yes(applied) = self.harness.answer(asked).expect("the desk answers input") else {
            panic!("the desk answered no input");
        };
        run(self.harness, 2);

        applied
    }
}

/// Does `action` to `desk`'s screen, and runs the cycles that lay out what it changed, failing when the action did not
/// land ([`check_lands`]).
pub fn send_sandbox(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    action: SandboxAction,
) -> Result<SandboxInputApplied, Unheard> {
    check_lands(&mut DeskDriver { harness, desk }, action).map_err(|missed| Unheard::Program(missed.to_string()))
}

/// Clicks the widget at `path`.
pub fn click_path(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, path: &KeyPath) -> Result<(), Unheard> {
    send_sandbox(harness, desk, SandboxAction::ClickPath { path: path.format_str() })?;

    Ok(())
}

/// Clicks the desk's own `node`.
pub fn click_desk_node(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, node: DeskNode) -> Result<(), Unheard> {
    click_path(harness, desk, &node.path())
}

/// Clicks the deepest button under `prefix` whose text holds `label`, and returns its path.
pub fn click_button_containing(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    prefix: &str,
    label: &str,
) -> Result<Str, Unheard> {
    let report = inspect(harness, desk)?;
    let under: Vec<_> = report.nodes.iter().filter(|node| node.path.starts_with(prefix)).collect();
    let matched = under
        .iter()
        .filter(|node| node.interactive && !node.is_scroll && node.text.contains(label))
        .max_by_key(|node| node.path.len())
        .map(|node| node.path.clone());
    let Some(path) = matched else {
        let texts: Vec<_> = under
            .iter()
            .filter(|node| !node.text.is_empty())
            .map(|node| format!("{}={:?}", node.path, node.text))
            .collect();
        return Err(Unheard::Program(format!("no button under `{prefix}` holds `{label}`, only {texts:?}")));
    };
    send_sandbox(harness, desk, SandboxAction::ClickPath { path: path.clone() })?;

    Ok(path)
}

/// Clicks the desk's own `node` and types `text` into it, failing when the click left the focus elsewhere.
pub fn type_into_node(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    node: DeskNode,
    text: &str,
) -> Result<(), Unheard> {
    click_desk_node(harness, desk, node)?;
    let typed = send_sandbox(harness, desk, SandboxAction::TypeText { text: Str::copy_str(text) })?;
    if typed.focused_path != Some(node.path().format_str()) {
        return Err(Unheard::Program(format!("`{text}` was typed into {:?}, not {node:?}", typed.focused_path)));
    }

    Ok(())
}

/// What the open [`Settings`] child panel reports of itself as last laid out.
pub fn inspect_settings(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<ScreenInspected, Unheard> {
    let settings = settings_of(harness, desk)?;
    Ok(harness.state(settings)?.ui.inspect(&InspectScreen::default()))
}

/// The open [`Settings`] child panel driven through mail, whose cycles that follow each action are run.
struct SettingsDriver<'a> {
    harness: &'a mut Harness<Bench>,
    settings: ActorRef<Settings>,
}

impl ScreenDriver for SettingsDriver<'_> {
    fn screen(&mut self) -> &Screen {
        &self.harness.state(self.settings).expect("the settings child is up").ui
    }

    fn drive(&mut self, action: SandboxAction) -> SandboxInputApplied {
        let asked = self.harness.ask(self.settings, &SandboxInput { action }).expect("settings takes input");
        let Answered::Yes(applied) = self.harness.answer(asked).expect("settings answers input") else {
            panic!("settings answered no input");
        };
        run(self.harness, 2);

        applied
    }
}

/// Does `action` to the open [`Settings`] child panel beneath `desk`, failing when the action did not land.
pub fn send_sandbox_settings(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    action: SandboxAction,
) -> Result<SandboxInputApplied, Unheard> {
    let settings = settings_of(harness, desk)?;
    check_lands(&mut SettingsDriver { harness, settings }, action)
        .map_err(|missed| Unheard::Program(missed.to_string()))
}

/// Clicks the widget at `path` inside the open [`Settings`] child panel.
pub fn click_settings_path(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, path: &KeyPath) -> Result<(), Unheard> {
    send_sandbox_settings(harness, desk, SandboxAction::ClickPath { path: path.format_str() })?;

    Ok(())
}

/// Clicks `node` inside the open [`Settings`] child panel.
pub fn click_settings_node(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    node: SettingsNode,
) -> Result<(), Unheard> {
    click_settings_path(harness, desk, &node.path())
}

/// Clicks the close button inside the open [`Settings`] child panel, terminating the child actor.
pub fn close_settings(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<(), Unheard> {
    click_settings_node(harness, desk, SettingsNode::SettingsCloseBtn)
}

/// Clicks the deepest button under `prefix` inside the open [`Settings`] child panel whose text holds `label`.
pub fn click_settings_button_containing(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    prefix: &str,
    label: &str,
) -> Result<Str, Unheard> {
    let report = inspect_settings(harness, desk)?;
    let under: Vec<_> = report.nodes.iter().filter(|node| node.path.starts_with(prefix)).collect();
    let matched = under
        .iter()
        .filter(|node| node.interactive && !node.is_scroll && node.text.contains(label))
        .max_by_key(|node| node.path.len())
        .map(|node| node.path.clone());
    let Some(path) = matched else {
        let texts: Vec<_> = under
            .iter()
            .filter(|node| !node.text.is_empty())
            .map(|node| format!("{}={:?}", node.path, node.text))
            .collect();
        return Err(Unheard::Program(format!("no settings button under `{prefix}` holds `{label}`, only {texts:?}")));
    };
    send_sandbox_settings(harness, desk, SandboxAction::ClickPath { path: path.clone() })?;

    Ok(path)
}

/// Clicks `node` inside the open [`Settings`] child panel and types `text` into it.
pub fn type_into_settings_node(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    node: SettingsNode,
    text: &str,
) -> Result<(), Unheard> {
    click_settings_node(harness, desk, node)?;
    let typed = send_sandbox_settings(harness, desk, SandboxAction::TypeText { text: Str::copy_str(text) })?;
    if typed.focused_path != Some(node.path().format_str()) {
        return Err(Unheard::Program(format!("`{text}` was typed into {:?}, not {node:?}", typed.focused_path)));
    }

    Ok(())
}

/// Opens the settings and picks `theme`, leaving the settings open.
pub fn wear(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, theme: WorkbenchTheme) -> Result<(), Unheard> {
    click_desk_node(harness, desk, DeskNode::Titlebar(TitlebarNode::PrefsBtn))?;
    pick_theme(harness, desk, theme)
}

/// Picks `theme` in the open settings, and checks that the desk then wears it.
pub fn pick_theme(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, theme: WorkbenchTheme) -> Result<(), Unheard> {
    let button = match theme {
        WorkbenchTheme::Sumi => SettingsNode::ThemeSumiBtn,
        WorkbenchTheme::Obsidian => SettingsNode::ThemeObsidianBtn,
        WorkbenchTheme::Kuro => SettingsNode::ThemeKuroBtn,
        WorkbenchTheme::Washi => SettingsNode::ThemeWashiBtn,
    };
    click_settings_node(harness, desk, button)?;
    run(harness, 2);
    assert_eq!(harness.state(desk)?.theme(), theme);

    Ok(())
}

/// Checks that `report` holds no error, and no popup that blends into what it lies over.
#[track_caller]
pub fn assert_clean_audit(report: &ScreenInspected, label: &str) {
    let errors: Vec<_> = report.findings.iter().filter(|finding| finding.severity == LayoutSeverity::Error).collect();
    assert!(errors.is_empty(), "{label}: expected zero Screen::inspect errors, got: {errors:?}");
    let blends: Vec<_> =
        report.findings.iter().filter(|finding| finding.kind == LayoutFindingKind::PopupSurfaceBlend).collect();
    assert!(blends.is_empty(), "{label}: expected zero PopupSurfaceBlend findings, got: {blends:?}");
}

/// Sends the desk `event` through the first keys its screen declares, and settles what it set going.
pub fn key(harness: &mut Harness<Bench>, event: KeyEvent) -> Result<(), Unheard> {
    let desk = desk_of(harness)?;
    key_on(harness, desk, event)
}

/// Sends `desk` `event` through the first keys its screen declares, and settles what it set going.
pub fn key_on(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, event: KeyEvent) -> Result<(), Unheard> {
    let window = window_of(harness)?;
    harness.tell(desk, &Keyed { window, entry: 0, event })?;
    harness.settle();

    Ok(())
}

/// Types `text` into what has the desk's focus, as the window sends the key that types it and then its text, and runs
/// the cycles that lay out what it changed.
pub fn type_text(harness: &mut Harness<Bench>, text: &str) -> Result<(), Unheard> {
    key(harness, KeyEvent::KeyDown { code: text!("KeyA"), key: text!("a"), repeat: false })?;
    key(harness, KeyEvent::Text { text: Str::copy_str(text) })?;
    run(harness, 3);

    Ok(())
}

/// Presses Enter, and runs the cycles that lay out what it changed.
pub fn enter(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    key(harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
    run(harness, 3);

    Ok(())
}

/// Presses Escape, and runs the cycles that lay out what it changed.
pub fn press_escape(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    key(harness, KeyEvent::KeyDown { code: text!("Escape"), key: text!("Escape"), repeat: false })?;
    run(harness, 2);

    Ok(())
}

/// The hit entry of the desk's widget at `path`, and the middle of where it was laid.
fn middle_of(harness: &mut Harness<Bench>, path: &KeyPath) -> Result<(u32, Vec2), Unheard> {
    let desk = desk_of(harness)?;
    let screen = &harness.state(desk)?.ui;
    let Some(laid) = screen.laid(path) else {
        return Err(Unheard::Program(format!("{path:?} was not laid out")));
    };
    let Some(entry) = screen.hit_entry(path) else {
        return Err(Unheard::Program(format!("no hit entry for {path:?}")));
    };

    Ok((entry, (laid.rect.min + laid.rect.max) * 0.5))
}

/// Brings the pointer over the middle of `path`, as the window delivers it, and runs the cycles that follow.
pub fn hover(harness: &mut Harness<Bench>, path: &KeyPath) -> Result<(), Unheard> {
    let (entry, Vec2 { x, y }) = middle_of(harness, path)?;
    let window = window_of(harness)?;
    let desk = desk_of(harness)?;
    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerEntered })?;
    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerMoved { x, y } })?;
    run(harness, 2);

    Ok(())
}

/// Clicks the middle of `path`, as the window delivers a press and release over it, and runs the cycles that follow.
pub fn click(harness: &mut Harness<Bench>, path: &KeyPath) -> Result<(), Unheard> {
    let (entry, at) = middle_of(harness, path)?;
    click_at(harness, entry, at.x, at.y)
}

/// Clicks the middle of the desk's own `node`, as the window delivers a press and release over it.
pub fn click_node(harness: &mut Harness<Bench>, node: DeskNode) -> Result<(), Unheard> {
    click(harness, &node.path())
}

/// Clicks the middle of `path` with the secondary button, and runs the cycles that follow.
pub fn right_click(harness: &mut Harness<Bench>, path: &KeyPath) -> Result<(), Unheard> {
    let (entry, at) = middle_of(harness, path)?;
    press(harness, (entry, at), Button::Secondary)
}

/// Presses and releases the pointer at `x`, `y` over the desk's hit entry `entry`, and runs the cycles that follow.
pub fn click_at(harness: &mut Harness<Bench>, entry: u32, x: f32, y: f32) -> Result<(), Unheard> {
    press(harness, (entry, Vec2::new(x, y)), Button::Main)
}

/// Presses and releases `button` at `at` over the desk's hit entry `entry`, and runs the cycles that follow.
fn press(harness: &mut Harness<Bench>, (entry, at): (u32, Vec2), button: Button) -> Result<(), Unheard> {
    let window = window_of(harness)?;
    let desk = desk_of(harness)?;
    let Vec2 { x, y } = at;
    let over = Over::Entry { actor: desk.protocol::<Hearer>(), entry, x, y };
    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerMoved { x, y } })?;
    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerDown { x, y, button } })?;
    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerUp { x, y, button, over } })?;
    run(harness, 2);

    Ok(())
}

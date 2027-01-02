//! Tests for [`Screen::inspect`] layout auditing and [`Screen::sandbox_input`] synthetic hit dispatch.

use super::*;
use crate::input::{Input, Pointing, Raised};
use crate::screen::input::tests::{Ev, child, column, laid, mine, raised, screen_with_fonts, sized};
use crate::screen::tests::screen;
use crate::style::Style;
use crate::tree::{Node, Segment, Tree};
use crate::widget::{Arrange, Draws, Laid, Stateless, Widget};
use crate::widgets::{Button, Column, Popup, Scroll, Stack, Text, TextInput, Trigger};
use aethereal_actor::Time;
use aethereal_data::{Str, text};
use aethereal_math::Vec2;
use aethereal_render::draw_list::Pointer;
use aethereal_window::Cursor;

fn raised_events(steps: Vec<Heard>) -> Vec<Ev> {
    steps.into_iter().flat_map(raised).map(|entry| entry.event()).collect()
}

#[test]
fn clean_layout_produces_zero_audit_findings() {
    let mut screen = screen();
    let tree = column(vec![
        Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(80.0, 24.0), vec![]),
        Node::new(Segment::Place(1), Button::new(Ev::Click(2)), sized(80.0, 24.0), vec![]),
    ]);
    let _ = laid(&mut screen, tree, &[]);

    let report = screen.inspect(&InspectScreen::default());
    assert_eq!(report.viewport_width, 200.0);
    assert_eq!(report.viewport_height, 100.0);
    assert!(report.findings.is_empty(), "expected zero findings, got: {:?}", report.findings);
    assert!(report.nodes.iter().any(|node| node.path.as_str() == "0/0" && node.interactive));
    assert!(report.nodes.iter().any(|node| node.path.as_str() == "0/1" && node.interactive));
}

#[test]
fn audit_catches_viewport_overflow_zero_size_and_small_hit_target() {
    let mut screen = screen();
    let tree = column(vec![
        Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(240.0, 24.0), vec![]),
        Node::new(Segment::Place(1), Button::new(Ev::Click(2)), sized(0.0, 24.0), vec![]),
        Node::new(Segment::Place(2), Button::new(Ev::Click(3)), sized(10.0, 10.0), vec![]),
    ]);
    let _ = laid(&mut screen, tree, &[]);

    let report = screen.inspect(&InspectScreen::default());
    assert!(
        report.findings.iter().any(|f| f.kind == LayoutFindingKind::ViewportOverflow && f.path.as_str() == "0/0"),
        "expected ViewportOverflow on 0/0, got: {:?}",
        report.findings,
    );
    assert!(
        report.findings.iter().any(|f| f.kind == LayoutFindingKind::ZeroSizeInteractive && f.path.as_str() == "0/1"),
        "expected ZeroSizeInteractive on 0/1, got: {:?}",
        report.findings,
    );
    assert!(
        report.findings.iter().any(|f| f.kind == LayoutFindingKind::SmallHitTarget && f.path.as_str() == "0/2"),
        "expected SmallHitTarget on 0/2, got: {:?}",
        report.findings,
    );
}

#[test]
fn audit_catches_overlapping_interactive_siblings_in_stack() {
    let mut screen = screen();
    let tree = Tree::new(Node::new(
        Segment::Place(0),
        Stack,
        Style::default(),
        vec![
            Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(80.0, 30.0), vec![]),
            Node::new(Segment::Place(1), Button::new(Ev::Click(2)), sized(80.0, 30.0), vec![]),
        ],
    ));
    let _ = laid(&mut screen, tree, &[]);

    let report = screen.inspect(&InspectScreen::default());
    let overlap = report.findings.iter().find(|f| f.kind == LayoutFindingKind::OverlappingInteractive);
    let Some(finding) = overlap else {
        panic!("expected OverlappingInteractive finding, got: {:?}", report.findings);
    };
    assert_eq!(finding.severity, LayoutSeverity::Error);
    assert_eq!(finding.path.as_str(), "0/1");
    assert_eq!(finding.other_path.as_deref(), Some("0/0"));
}

#[test]
fn scroll_content_extending_past_viewport_does_not_false_positive() {
    let mut screen = screen();
    let items: Vec<Node> = (0..10_u32)
        .map(|idx| Node::new(Segment::Place(idx), Button::new(Ev::Click(idx)), sized(100.0, 24.0), vec![]))
        .collect();
    let scroll = Node::new(Segment::Place(0), Scroll::down(), sized(120.0, 60.0), items);
    let _ = laid(&mut screen, column(vec![scroll]), &[]);

    let report = screen.inspect(&InspectScreen::default());
    let bad: Vec<&LayoutFinding> = report
        .findings
        .iter()
        .filter(|f| matches!(f.kind, LayoutFindingKind::ViewportOverflow | LayoutFindingKind::ClippedContent))
        .collect();
    assert!(bad.is_empty(), "expected zero overflow/clip false positives inside Scroll, got: {bad:?}");
}

#[test]
fn focus_path_scopes_nodes_and_findings_to_xray_subtree() {
    let mut screen = screen();
    let left_group = Node::new(
        Segment::Place(0),
        Column,
        Style::default(),
        vec![Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(10.0, 10.0), vec![])],
    );
    let right_group = Node::new(
        Segment::Place(1),
        Column,
        Style::default(),
        vec![Node::new(Segment::Place(0), Button::new(Ev::Click(2)), sized(240.0, 24.0), vec![])],
    );
    let _ = laid(&mut screen, column(vec![left_group, right_group]), &[]);

    let scoped =
        screen.inspect(&InspectScreen { focus_path: Some(Str::from_static("0/1")), include_non_interactive: false });
    assert_eq!(scoped.nodes.len(), 1);
    assert_eq!(scoped.nodes[0].path.as_str(), "0/1/0");
    assert!(scoped.findings.iter().all(|f| f.path.as_str().starts_with("0/1")));
    assert!(scoped.findings.iter().any(|f| f.kind == LayoutFindingKind::ViewportOverflow));
}

#[test]
fn sandbox_click_path_fires_button_and_type_text_edits_focused_input() {
    let mut screen = screen_with_fonts();
    let build = || {
        column(vec![
            Node::new(Segment::Place(0), Button::new(Ev::Click(42)), sized(80.0, 24.0), vec![]),
            Node::new(Segment::Place(1), TextInput::new("", Ev::Changed), sized(120.0, 24.0), vec![]),
        ])
    };
    let _ = laid(&mut screen, build(), &[]);
    let _ = laid(&mut screen, build(), &[]);

    let (applied, steps) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::ClickPath { path: Str::from_static("0/0") } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(applied.applied);
    assert_eq!(applied.hit_path.as_deref(), Some("0/0"));
    assert_eq!(raised_events(steps), vec![Ev::Click(42)]);

    let (focus_applied, _) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::ClickPath { path: Str::from_static("0/1") } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(focus_applied.applied);
    assert_eq!(focus_applied.focused_path.as_deref(), Some("0/1"));

    let _ = laid(&mut screen, build(), &[]);
    let _ = screen.sandbox_input(
        SandboxInput { action: SandboxAction::Key { code: Str::from_static("KeyH"), key: Str::from_static("h") } },
        &[],
        mine(),
        Time::ZERO,
    );
    let (typed, typed_steps) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::TypeText { text: Str::from_static("hi") } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(typed.applied);
    assert!(raised_events(typed_steps).contains(&Ev::Changed));
}

#[test]
fn sandbox_wheel_bubbles_through_child_into_scroll_and_modal_backdrop_blocks_click() {
    let mut screen = screen();
    let items: Vec<Node> = (0..10_u32)
        .map(|idx| Node::new(Segment::Place(idx), Button::new(Ev::Click(idx)), sized(100.0, 24.0), vec![]))
        .collect();
    let scroll = Node::new(Segment::Place(0), Scroll::down(), sized(120.0, 48.0), items);
    let _ = laid(&mut screen, column(vec![scroll]), &[]);

    let before_rect = screen
        .inspect(&InspectScreen::default())
        .nodes
        .into_iter()
        .find(|n| n.path.as_str() == "0/0/1")
        .expect("second scroll item")
        .rect;

    let (wheeled, _) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::WheelAt { at: Vec2::new(20.0, 12.0), delta: Vec2::new(0.0, 30.0) } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(wheeled.applied);
    let items_after: Vec<Node> = (0..10_u32)
        .map(|idx| Node::new(Segment::Place(idx), Button::new(Ev::Click(idx)), sized(100.0, 24.0), vec![]))
        .collect();
    let _ = laid(
        &mut screen,
        column(vec![Node::new(Segment::Place(0), Scroll::down(), sized(120.0, 48.0), items_after)]),
        &[],
    );
    let hit_after = dispatch::collect_hit_targets(&screen)
        .into_iter()
        .find(|t| t.path_str.as_str() == "0/0/1")
        .expect("second scroll item hit");
    assert!(hit_after.moved.y < 0.0 || hit_after.screen_rect.min.y < before_rect.min.y);

    // Modal popup backdrop blocks clicks aimed at a button behind it.
    let mut popup_screen = screen_with_fonts();
    let popup_tree = || {
        let behind = Node::new(Segment::Place(0), Button::new(Ev::Click(99)), sized(80.0, 24.0), vec![]);
        let anchor = Node::new(Segment::Place(0), Text::new(Str::from_static("a")), sized(40.0, 20.0), vec![]);
        let content = Node::new(Segment::Place(1), Text::new(Str::from_static("modal")), sized(60.0, 30.0), vec![]);
        let popup = Node::new(Segment::Place(1), Popup::new().modal(), Style::default(), vec![anchor, content]);
        column(vec![behind, popup])
    };
    let _ = laid(&mut popup_screen, popup_tree(), &[]);
    let _ = laid(&mut popup_screen, popup_tree(), &[]);
    let _ = popup_screen.sandbox_input(
        SandboxInput { action: SandboxAction::ClickPath { path: child(1).format_str() } },
        &[],
        mine(),
        Time::ZERO,
    );
    let _ = laid(&mut popup_screen, popup_tree(), &[]);

    let (blocked, steps) = popup_screen.sandbox_input(
        SandboxInput { action: SandboxAction::ClickPath { path: child(0).format_str() } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(blocked.applied);
    assert_eq!(blocked.hit_path.as_deref(), Some("0/1"));
    assert!(!raised_events(steps).contains(&Ev::Click(99)));
}

#[test]
fn audit_catches_popup_surface_blending_into_background() {
    use crate::style::{Border, rgb};

    let base_bg = rgb(18, 21, 29);
    let elevated_bg = rgb(36, 42, 58);
    let border_colour = rgb(110, 124, 160);

    let run_case = |popup_style: Style| {
        let mut s = screen_with_fonts();
        let build = || {
            let anchor = Node::new(Segment::Place(0), Text::new(Str::from_static("open")), sized(40.0, 20.0), vec![]);
            let content = Node::new(Segment::Place(1), Column, popup_style.clone(), vec![]);
            let popup = Node::new(Segment::Place(0), Popup::new(), Style::default(), vec![anchor, content]);
            let root_style = Style { background: base_bg, ..sized(200.0, 100.0) };
            Tree::new(Node::new(Segment::Place(0), Column, root_style, vec![popup]))
        };
        let _ = laid(&mut s, build(), &[]);
        let _ = laid(&mut s, build(), &[]);
        let _ = s.sandbox_input(
            SandboxInput { action: SandboxAction::ClickPath { path: child(0).format_str() } },
            &[],
            mine(),
            Time::ZERO,
        );
        let _ = laid(&mut s, build(), &[]);
        s.inspect(&InspectScreen::default())
    };

    // 1. Same fill as base and no border -> Error.
    let blended = run_case(Style { background: base_bg, ..sized(80.0, 36.0) });
    assert!(
        blended
            .findings
            .iter()
            .any(|f| f.kind == LayoutFindingKind::PopupSurfaceBlend && f.severity == LayoutSeverity::Error),
        "expected Error PopupSurfaceBlend when popup matches base without border, got: {:?}",
        blended.findings,
    );

    // 2. Same fill as base with contrasting border -> Warning.
    let bordered_only = run_case(Style {
        background: base_bg,
        border: Border { width: 1.0, colour: border_colour },
        ..sized(80.0, 36.0)
    });
    assert!(
        bordered_only
            .findings
            .iter()
            .any(|f| f.kind == LayoutFindingKind::PopupSurfaceBlend && f.severity == LayoutSeverity::Warning),
        "expected Warning PopupSurfaceBlend when popup relies only on border, got: {:?}",
        bordered_only.findings,
    );

    // 3. Elevated fill + contrasting border -> zero PopupSurfaceBlend findings.
    let elevated = run_case(Style {
        background: elevated_bg,
        border: Border { width: 1.0, colour: border_colour },
        ..sized(80.0, 36.0)
    });
    assert!(
        !elevated.findings.iter().any(|f| f.kind == LayoutFindingKind::PopupSurfaceBlend),
        "elevated popup with border must pass without PopupSurfaceBlend, got: {:?}",
        elevated.findings,
    );
}

#[test]
fn audit_catches_low_contrast_text_on_opaque_surface() {
    use crate::style::rgb;

    let mut s = screen_with_fonts();
    let dark_bg = rgb(20, 24, 32);
    let tree = Tree::new(Node::new(
        Segment::Place(0),
        Column,
        Style { background: dark_bg, ..sized(200.0, 100.0) },
        vec![
            Node::new(
                Segment::Place(0),
                Text::new(Str::from_static("unreadable")),
                Style { colour: rgb(32, 36, 46), ..sized(120.0, 20.0) },
                vec![],
            ),
            Node::new(
                Segment::Place(1),
                Text::new(Str::from_static("crisp")),
                Style { colour: rgb(245, 247, 252), ..sized(120.0, 20.0) },
                vec![],
            ),
        ],
    ));
    let _ = laid(&mut s, tree, &[]);

    let report = s.inspect(&InspectScreen::default());
    assert!(
        report.findings.iter().any(|f| {
            f.kind == LayoutFindingKind::LowContrastText
                && f.severity == LayoutSeverity::Error
                && f.path.as_str() == "0/0"
        }),
        "expected LowContrastText Error on dark-on-dark 0/0, got: {:?}",
        report.findings,
    );
    assert!(
        !report.findings.iter().any(|f| f.kind == LayoutFindingKind::LowContrastText && f.path.as_str() == "0/1"),
        "high-contrast text on 0/1 must not be flagged, got: {:?}",
        report.findings,
    );
}

#[test]
fn outside_click_on_transparent_dismiss_slot_and_escape_close_open_popups() {
    let mut s = screen_with_fonts();
    let build = || {
        let anchor = Node::new(Segment::Place(0), Text::new(Str::from_static("menu")), sized(40.0, 20.0), vec![]);
        let item = Node::new(Segment::Place(1), Button::new(Ev::Click(7)), sized(60.0, 24.0), vec![]);
        let popup = Node::new(Segment::Place(0), Popup::new().closing(), Style::default(), vec![anchor, item]);
        column(vec![popup])
    };
    let _ = laid(&mut s, build(), &[]);
    let _ = laid(&mut s, build(), &[]);

    // Open popup via anchor click.
    let _ = s.sandbox_input(
        SandboxInput { action: SandboxAction::ClickPath { path: child(0).format_str() } },
        &[],
        mine(),
        Time::ZERO,
    );
    let _ = laid(&mut s, build(), &[]);
    assert!(
        s.inspect(&InspectScreen::default()).nodes.iter().any(|n| n.path.as_str() == "0/0/1"),
        "popup content item must be laid out while open",
    );

    // Clicking empty transparent space outside the popup (handled by Slot::Dismiss) closes it.
    let _ = s.sandbox_input(
        SandboxInput { action: SandboxAction::ClickAt { at: Vec2::new(190.0, 90.0) } },
        &[],
        mine(),
        Time::ZERO,
    );
    let _ = laid(&mut s, build(), &[]);
    assert!(
        !s.inspect(&InspectScreen::default()).nodes.iter().any(|n| n.path.as_str() == "0/0/1"),
        "clicking transparent outside space must dismiss open popup",
    );

    // Re-open, then press Escape -> closes popup cleanly.
    let _ = s.sandbox_input(
        SandboxInput { action: SandboxAction::ClickPath { path: child(0).format_str() } },
        &[],
        mine(),
        Time::ZERO,
    );
    let _ = laid(&mut s, build(), &[]);
    assert!(s.inspect(&InspectScreen::default()).nodes.iter().any(|n| n.path.as_str() == "0/0/1"));

    let _ = s.sandbox_input(
        SandboxInput {
            action: SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
        },
        &[],
        mine(),
        Time::ZERO,
    );
    let _ = laid(&mut s, build(), &[]);
    assert!(
        !s.inspect(&InspectScreen::default()).nodes.iter().any(|n| n.path.as_str() == "0/0/1"),
        "pressing Escape must dismiss open popup",
    );
}

#[test]
fn described_element_propagates_style_corner_radius() {
    use aethereal_render::inspect::EntryDescribed;

    let mut s = screen();
    let style = Style { radius: 9.0, ..sized(80.0, 28.0) };
    let tree = column(vec![Node::new(Segment::Place(0), Button::new(Ev::Click(1)), style, vec![])]);
    let _ = laid(&mut s, tree, &[]);

    let hit = dispatch::collect_hit_targets(&s)
        .into_iter()
        .find(|target| target.path_str.as_str() == "0/0")
        .expect("button hit target");
    match s.describe_entry(hit.entry) {
        EntryDescribed::Element(described) => {
            assert!((described.radius - 9.0).abs() < 0.01, "expected radius 9.0, got {}", described.radius);
        }
        other => panic!("expected EntryDescribed::Element, got {other:?}"),
    }
}

#[test]
fn disabled_button_is_non_interactive_in_inspect_and_blocks_clicks_silently() {
    // Catches disabled widgets being reported as interactive audit targets (or tripping SmallHitTarget) while still
    // needing their hit entry to block click-through.
    let mut s = screen();
    let tree = column(vec![
        Node::new(Segment::Place(0), Button::new(Ev::Click(1)).with_disabled(true), sized(12.0, 12.0), vec![]),
        Node::new(Segment::Place(1), Button::new(Ev::Click(2)), sized(80.0, 24.0), vec![]),
    ]);
    let _ = laid(&mut s, tree, &[]);

    let interactive_only = s.inspect(&InspectScreen { include_non_interactive: false, ..InspectScreen::default() });
    assert!(
        !interactive_only.nodes.iter().any(|node| node.path.as_str() == "0/0"),
        "disabled button must not appear as an interactive inspect target",
    );
    assert!(
        interactive_only.findings.is_empty(),
        "disabled small button must not trigger SmallHitTarget findings: {:?}",
        interactive_only.findings,
    );

    let all_nodes = s.inspect(&InspectScreen { include_non_interactive: true, ..InspectScreen::default() });
    let disabled_node = all_nodes
        .nodes
        .iter()
        .find(|node| node.path.as_str() == "0/0")
        .expect("disabled node listed when include_non_interactive is true");
    assert!(!disabled_node.interactive);

    let (_, steps) = s.sandbox_input(
        SandboxInput { action: SandboxAction::ClickAt { at: Vec2::new(6.0, 6.0) } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(raised_events(steps).is_empty(), "clicking a disabled button must raise zero events");
}

/// Interactive widget that claims pointer hits with `Cursor::Default` and zero hover/draw/state feedback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SilentHitWidget;

impl Widget for SilentHitWidget {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Stateless, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}

    fn pointer(&self, _: &Stateless) -> Pointer {
        Pointer::Blocks(Cursor::Default)
    }
}

/// Fault-injected disabled widget that leaks either a hand cursor or click events despite `disabled() == true`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LeakyDisabledWidget {
    leak_cursor: bool,
    leak_click: bool,
}

impl Widget for LeakyDisabledWidget {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Stateless, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}

    fn disabled(&self) -> bool {
        true
    }

    fn pointer(&self, _: &Stateless) -> Pointer {
        if self.leak_cursor {
            Pointer::Blocks(Cursor::Hand)
        } else {
            Pointer::Blocks(Cursor::Default)
        }
    }

    fn pointed(&self, _: &mut Stateless, pointing: Pointing, input: &mut Input<'_, '_>) {
        if self.leak_click && matches!(pointing, Pointing::Up { .. }) {
            input.raise(Raised::Event(Ev::Click(77)));
        }
    }
}

#[test]
fn verify_screen_clean_passes_on_clean_screen_and_reports_findings_on_defects() {
    use crate::style::rgb;

    let mut clean = screen();
    let clean_tree = column(vec![
        Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(80.0, 24.0), vec![]),
        Node::new(Segment::Place(1), Button::new(Ev::Click(2)), sized(80.0, 24.0), vec![]),
    ]);
    let _ = laid(&mut clean, clean_tree, &[]);
    let snapshot = assert_screen_clean(&clean);
    assert!(snapshot.findings.is_empty());

    // Warning-only screen (SmallHitTarget) fails Strict but passes ErrorsOnly.
    let mut warn_only = screen();
    let warn_tree = column(vec![Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(10.0, 10.0), vec![])]);
    let _ = laid(&mut warn_only, warn_tree, &[]);
    let strict_err = check_screen_clean(&warn_only, AuditLevel::Strict).expect_err("Strict must fail on warning");
    assert_eq!(strict_err.len(), 1);
    assert_eq!(strict_err[0].kind, LayoutFindingKind::SmallHitTarget);
    assert!(check_screen_clean(&warn_only, AuditLevel::ErrorsOnly).is_ok());

    // Defective screen with overflow, overlap, and low-contrast text returns all error findings.
    let mut broken = screen_with_fonts();
    let dark_bg = rgb(20, 24, 32);
    let broken_tree = Tree::new(Node::new(
        Segment::Place(0),
        Stack,
        Style { background: dark_bg, ..sized(200.0, 100.0) },
        vec![
            Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(240.0, 24.0), vec![]),
            Node::new(Segment::Place(1), Button::new(Ev::Click(2)), sized(80.0, 24.0), vec![]),
            Node::new(
                Segment::Place(2),
                Text::new(Str::from_static("dim")),
                Style { colour: rgb(30, 34, 44), ..sized(60.0, 20.0) },
                vec![],
            ),
        ],
    ));
    let _ = laid(&mut broken, broken_tree, &[]);
    let errors = check_screen_clean(&broken, AuditLevel::ErrorsOnly).expect_err("broken screen must fail audit");
    assert!(errors.iter().any(|f| f.kind == LayoutFindingKind::ViewportOverflow));
    assert!(errors.iter().any(|f| f.kind == LayoutFindingKind::OverlappingInteractive));
    assert!(errors.iter().any(|f| f.kind == LayoutFindingKind::LowContrastText));
}

#[test]
fn verify_no_layout_shift_passes_when_stable_and_reports_exact_deltas_on_shift_or_removal() {
    let mut s = screen();
    let initial = column(vec![
        Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(80.0, 24.0), vec![]),
        Node::new(Segment::Place(1), Button::new(Ev::Click(2)), sized(80.0, 24.0), vec![]),
    ]);
    let _ = laid(&mut s, initial, &[]);
    let before = assert_screen_clean(&s);

    // Sub-tolerance 0.4px width nudge passes default 0.5px threshold.
    let sub_tol = column(vec![
        Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(80.4, 24.0), vec![]),
        Node::new(Segment::Place(1), Button::new(Ev::Click(2)), sized(80.0, 24.0), vec![]),
    ]);
    let _ = laid(&mut s, sub_tol, &[]);
    let within_tolerance = assert_screen_clean(&s);
    assert_no_layout_shift(&before, &within_tolerance, &["0/0", "0/1"]);

    // 4px height growth on 0/0 shifts 0/1 down by +4px; removing 0/2 is caught as MissingAfter.
    let shifted_tree = column(vec![
        Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(80.0, 28.0), vec![]),
        Node::new(Segment::Place(1), Button::new(Ev::Click(2)), sized(80.0, 24.0), vec![]),
    ]);
    let _ = laid(&mut s, shifted_tree, &[]);
    let after = assert_screen_clean(&s);

    let shifts = check_no_layout_shift(&before, &after, &["0/0", "0/1"], DEFAULT_LAYOUT_SHIFT_TOLERANCE_PIXELS)
        .expect_err("4px resize and vertical shift must fail");
    assert_eq!(shifts.len(), 2);
    match &shifts[0].kind {
        LayoutShiftKind::Moved { delta_height_pixels, .. } => {
            assert!((*delta_height_pixels - 4.0).abs() < 0.01, "expected +4px dh, got {delta_height_pixels}");
        }
        other => panic!("expected Moved on 0/0, got {other:?}"),
    }
    match &shifts[1].kind {
        LayoutShiftKind::Moved { delta_y_pixels, .. } => {
            assert!((*delta_y_pixels - 4.0).abs() < 0.01, "expected +4px dy, got {delta_y_pixels}");
        }
        other => panic!("expected Moved on 0/1, got {other:?}"),
    }

    let removed_tree = column(vec![Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(80.0, 24.0), vec![])]);
    let _ = laid(&mut s, removed_tree, &[]);
    let removed_after = assert_screen_clean(&s);
    let missing = check_no_layout_shift(&before, &removed_after, &["0/1"], DEFAULT_LAYOUT_SHIFT_TOLERANCE_PIXELS)
        .expect_err("removed node must fail");
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].kind, LayoutShiftKind::MissingAfter);
}

#[test]
fn verify_interactive_hover_passes_on_button_and_catches_silent_hit_widget() {
    let mut s = screen();
    let tree = column(vec![
        Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(80.0, 24.0), vec![]),
        Node::new(Segment::Place(1), SilentHitWidget, sized(80.0, 24.0), vec![]),
    ]);
    let _ = laid(&mut s, tree, &[]);

    assert_interactive_hover(&mut s, "0/0");

    let err = check_interactive_hover(&mut s, "0/1").expect_err("silent hit widget must fail hover check");
    assert!(
        matches!(err, UiInvariantError::MissingHoverFeedback { ref path, .. } if path.as_str() == "0/1"),
        "expected MissingHoverFeedback on 0/1, got: {err:?}",
    );
}

/// A widget that takes the focus and draws nothing, with it or without.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SilentFocusWidget;

impl Widget for SilentFocusWidget {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Stateless, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}

    fn focusable(&self) -> bool {
        true
    }
}

#[test]
fn verify_focus_shown_stops_at_each_widget_once_and_catches_one_that_shows_nothing() {
    // Catches a check that stops short of the last widget Tab reaches, or that passes one drawing no ring.
    let mut s = screen();
    let button = |place| Node::new(Segment::Place(place), Button::new(Ev::Click(place)), sized(80.0, 24.0), vec![]);
    let _ = laid(&mut s, column(vec![button(0), button(1)]), &[]);

    let first = || SandboxAction::ClickPath { path: text!("0/0") };
    assert_eq!(assert_focus_shown(&mut s, first()), ["0/1", "0/0"]);

    let silent = Node::new(Segment::Place(1), SilentFocusWidget, sized(80.0, 24.0), vec![]);
    let _ = laid(&mut s, column(vec![button(0), silent]), &[]);
    let err = check_focus_shown(&mut s, first()).expect_err("a widget that hides its focus must fail");
    assert_eq!(err, UiInvariantError::FocusNotShown { path: text!("0/1") });
}

#[test]
fn verify_disabled_inert_passes_on_disabled_button_and_fails_on_enabled_or_leaky_widgets() {
    let mut s = screen();
    let tree = column(vec![
        Node::new(Segment::Place(0), Button::new(Ev::Click(1)).with_disabled(true), sized(80.0, 24.0), vec![]),
        Node::new(Segment::Place(1), Button::new(Ev::Click(2)), sized(80.0, 24.0), vec![]),
        Node::new(
            Segment::Place(2),
            LeakyDisabledWidget { leak_cursor: true, leak_click: false },
            sized(80.0, 24.0),
            vec![],
        ),
        Node::new(
            Segment::Place(3),
            LeakyDisabledWidget { leak_cursor: false, leak_click: true },
            sized(80.0, 24.0),
            vec![],
        ),
    ]);
    let _ = laid(&mut s, tree, &[]);

    assert_disabled_inert(&mut s, "0/0");

    let enabled_err = check_disabled_inert(&mut s, "0/1").expect_err("enabled button must fail disabled check");
    assert!(
        matches!(enabled_err, UiInvariantError::DisabledReportedInteractive { ref path } if path.as_str() == "0/1"),
        "expected DisabledReportedInteractive, got: {enabled_err:?}",
    );

    let cursor_err = check_disabled_inert(&mut s, "0/2").expect_err("leaky cursor widget must fail disabled check");
    assert!(
        matches!(cursor_err, UiInvariantError::DisabledNonDefaultCursor { ref path, .. } if path.as_str() == "0/2"),
        "expected DisabledNonDefaultCursor, got: {cursor_err:?}",
    );

    let click_err = check_disabled_inert(&mut s, "0/3").expect_err("leaky click widget must fail disabled check");
    assert!(
        matches!(click_err, UiInvariantError::DisabledRaisedEvents { ref path, event_count: 1 } if path.as_str() == "0/3"),
        "expected DisabledRaisedEvents(1), got: {click_err:?}",
    );
}

#[test]
fn verify_popup_dismisses_covers_escape_outside_click_pointer_leave_and_refusing_popup() {
    use crate::style::{Border, rgb};
    use crate::widgets::Trigger;

    let base_bg = rgb(18, 21, 29);
    let elevated_bg = rgb(40, 46, 64);
    let border_colour = rgb(120, 134, 170);
    let ink = rgb(240, 244, 250);

    let build_popup_screen = |trigger: Trigger, content_bg| {
        let mut s = screen_with_fonts();
        let anchor = Node::new(
            Segment::Place(0),
            Text::new(Str::from_static("open")),
            Style { colour: ink, ..sized(48.0, 20.0) },
            vec![],
        );
        let content = Node::new(
            Segment::Place(1),
            Column,
            Style { background: content_bg, border: Border { width: 1.0, colour: border_colour }, ..sized(80.0, 32.0) },
            vec![],
        );
        let popup =
            Node::new(Segment::Place(0), Popup { trigger, ..Popup::new() }, Style::default(), vec![anchor, content]);
        let tree = Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style { background: base_bg, ..sized(200.0, 100.0) },
            vec![popup],
        ));
        let _ = laid(&mut s, tree, &[]);
        s
    };

    // 1. Click-triggered popup with elevated surface + border dismisses via Escape and OutsideClick.
    let mut click_screen = build_popup_screen(Trigger::Primary, elevated_bg);
    let click_open = SandboxAction::ClickPath { path: Str::from_static("0/0") };
    assert_popup_dismisses(&mut click_screen, click_open.clone(), "0/0/1", PopupDismiss::Escape);
    assert_popup_dismisses(&mut click_screen, click_open, "0/0/1", PopupDismiss::OutsideClick);

    // 2. Hover-triggered popup dismisses via PointerLeave and Escape.
    let mut hover_screen = build_popup_screen(Trigger::Hover, elevated_bg);
    let hover_open = SandboxAction::HoverAt { at: Vec2::new(20.0, 10.0) };
    assert_popup_dismisses(&mut hover_screen, hover_open.clone(), "0/0/1", PopupDismiss::PointerLeave);
    assert_popup_dismisses(&mut hover_screen, hover_open, "0/0/1", PopupDismiss::Escape);

    // 2b. Blended popup fails open-state audit with PopupSurfaceBlend.
    let mut blended = build_popup_screen(Trigger::Primary, base_bg);
    let blend_err = check_popup_dismisses(
        &mut blended,
        SandboxAction::ClickPath { path: Str::from_static("0/0") },
        "0/0/1",
        PopupDismiss::Escape,
    )
    .expect_err("blended popup must fail open-state audit");
    assert!(
        matches!(
            blend_err,
            UiInvariantError::AuditFindings { ref findings }
                if findings.iter().any(|f| f.kind == LayoutFindingKind::PopupSurfaceBlend)
        ),
        "expected PopupSurfaceBlend audit failure, got: {blend_err:?}",
    );

    // 3. Fault injection: an overlay that refuses to close on Escape fails with PopupDidNotDismiss.
    let mut sticky = screen();
    let sticky_tree = column(vec![
        Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(60.0, 24.0), vec![]),
        Node::new(Segment::Place(1), Column, Style { background: elevated_bg, ..sized(80.0, 24.0) }, vec![]),
    ]);
    let _ = laid(&mut sticky, sticky_tree, &[]);
    let err = check_popup_dismisses(
        &mut sticky,
        SandboxAction::ClickPath { path: Str::from_static("0/0") },
        "0/1",
        PopupDismiss::Escape,
    )
    .expect_err("always-visible overlay must fail dismissal check");
    assert!(
        matches!(
            err,
            UiInvariantError::PopupDidNotDismiss { ref path, dismiss: PopupDismiss::Escape } if path.as_str() == "0/1"
        ),
        "expected PopupDidNotDismiss, got: {err:?}",
    );
}

#[test]
fn verify_lands_refuses_a_missing_path_a_covered_widget_and_text_with_no_focus() {
    // Catches a click that reached nothing, or the modal over what it was aimed at, passing for one that landed, and
    // text typed at no widget passing for text typed into one.
    let build = || {
        let behind = Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(80.0, 24.0), vec![]);
        let anchor = Node::new(Segment::Place(0), Text::new(Str::from_static("a")), sized(40.0, 20.0), vec![]);
        let content = Node::new(Segment::Place(1), Text::new(Str::from_static("modal")), sized(60.0, 30.0), vec![]);
        let popup = Node::new(Segment::Place(1), Popup::new().modal(), Style::default(), vec![anchor, content]);
        column(vec![behind, popup])
    };
    let click = |path: &'static str| SandboxAction::ClickPath { path: Str::from_static(path) };
    let mut screen = screen_with_fonts();
    let _ = laid(&mut screen, build(), &[]);
    let _ = laid(&mut screen, build(), &[]);

    assert_eq!(check_lands(&mut screen, click("0/9")), Err(UiInvariantError::NothingHit { action: click("0/9") }));

    let typed = SandboxAction::TypeText { text: Str::from_static("hi") };
    assert_eq!(check_lands(&mut screen, typed.clone()), Err(UiInvariantError::NothingHit { action: typed }));

    assert_eq!(check_lands(&mut screen, click("0/0")).expect("nothing covers it").hit_path.as_deref(), Some("0/0"));
    let _ = check_lands(&mut screen, click("0/1")).expect("the popup's anchor opens it");
    let _ = laid(&mut screen, build(), &[]);
    assert_eq!(
        check_lands(&mut screen, click("0/0")),
        Err(UiInvariantError::ClickObstructed {
            path: Str::from_static("0/0"),
            hit_path: Some(Str::from_static("0/1"))
        })
    );
}

#[test]
fn hover_path_and_click_label_dispatch_semantically() {
    let mut screen = screen_with_fonts();
    let build = || {
        let disabled_btn = Node::new(
            Segment::Place(0),
            Button::new(Ev::Click(1)).with_disabled(true),
            sized(90.0, 28.0),
            vec![Node::new(Segment::Place(0), Text::new(Str::from_static("Merge")), sized(60.0, 18.0), vec![])],
        );
        let live_btn = Node::new(
            Segment::Place(1),
            Button::new(Ev::Click(2)),
            sized(90.0, 28.0),
            vec![Node::new(Segment::Place(0), Text::new(Str::from_static("Merge")), sized(60.0, 18.0), vec![])],
        );
        let named_btn = Node::new(
            Segment::Place(2),
            Button::new(Ev::Click(3)),
            sized(110.0, 28.0),
            vec![Node::new(Segment::Place(0), Text::new(Str::from_static("Projects")), sized(80.0, 18.0), vec![])],
        )
        .with_name("projects-nav");
        let anchor =
            Node::new(Segment::Place(0), Text::new(Str::from_static("Hover card")), sized(100.0, 24.0), vec![]);
        let content =
            Node::new(Segment::Place(1), Text::new(Str::from_static("Card body")), sized(100.0, 24.0), vec![]);
        let hover_popup =
            Node::new(Segment::Place(3), Popup::new().trigger(Trigger::Hover), Style::default(), vec![anchor, content]);
        column(vec![disabled_btn, live_btn, named_btn, hover_popup])
    };
    let _ = laid(&mut screen, build(), &[]);
    let _ = laid(&mut screen, build(), &[]);

    // ClickLabel skips the disabled button and clicks the enabled "Merge" button.
    let (merged, merge_steps) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::ClickLabel { text: Str::from_static("Merge") } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(merged.applied);
    assert_eq!(merged.hit_path.as_deref(), Some("0/1"));
    assert_eq!(raised_events(merge_steps), vec![Ev::Click(2)]);

    // ClickLabel also matches explicit node names.
    let (named, named_steps) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::ClickLabel { text: Str::from_static("projects-nav") } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(named.applied);
    assert_eq!(named.hit_path.as_deref(), Some("0/2"));
    assert_eq!(raised_events(named_steps), vec![Ev::Click(3)]);

    // Unknown or empty labels return applied = false without raising events.
    let (missing_label, missing_steps) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::ClickLabel { text: Str::from_static("Does Not Exist") } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(!missing_label.applied);
    assert!(missing_label.hit_path.is_none());
    assert!(missing_steps.is_empty());

    let (empty_label, _) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::ClickLabel { text: Str::from_static("   ") } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(!empty_label.applied);

    // HoverPath opens a hover-triggered popup by canonical path without pixel coordinates.
    let (hovered, _) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::HoverPath { path: Str::from_static("0/3") } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(hovered.applied);
    assert_eq!(hovered.hit_path.as_deref(), Some("0/3"));
    let _ = laid(&mut screen, build(), &[]);
    assert!(screen.inspect(&InspectScreen::default()).nodes.iter().any(|node| node.path.as_str() == "0/3/1"));

    // HoverPath on a nonexistent path returns applied = false.
    let (missing_hover, _) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::HoverPath { path: Str::from_static("0/99") } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(!missing_hover.applied);
    assert!(missing_hover.hit_path.is_none());
}

#[test]
fn click_label_prefers_visible_modal_button_over_covered_base_button() {
    let mut screen = screen_with_fonts();
    let build = || {
        let base_confirm = Node::new(
            Segment::Place(0),
            Button::new(Ev::Click(10)),
            sized(90.0, 28.0),
            vec![Node::new(Segment::Place(0), Text::new(Str::from_static("Confirm")), sized(70.0, 18.0), vec![])],
        );
        let anchor = Node::new(Segment::Place(0), Text::new(Str::from_static("Open")), sized(60.0, 24.0), vec![]);
        let modal_confirm = Node::new(
            Segment::Place(1),
            Button::new(Ev::Click(20)),
            sized(90.0, 28.0),
            vec![Node::new(Segment::Place(0), Text::new(Str::from_static("Confirm")), sized(70.0, 18.0), vec![])],
        );
        let popup = Node::new(Segment::Place(1), Popup::new().modal(), Style::default(), vec![anchor, modal_confirm]);
        column(vec![base_confirm, popup])
    };
    let _ = laid(&mut screen, build(), &[]);
    let _ = laid(&mut screen, build(), &[]);

    let _ = screen.sandbox_input(
        SandboxInput { action: SandboxAction::ClickPath { path: Str::from_static("0/1") } },
        &[],
        mine(),
        Time::ZERO,
    );
    let _ = laid(&mut screen, build(), &[]);

    let (clicked, steps) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::ClickLabel { text: Str::from_static("Confirm") } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(clicked.applied);
    assert_eq!(clicked.hit_path.as_deref(), Some("0/1/1"));
    assert_eq!(raised_events(steps), vec![Ev::Click(20)]);
}

#[test]
fn hover_label_and_drag_dispatch_against_visible_hit_targets() {
    let mut screen = screen_with_fonts();
    let build = || {
        let button = Node::new(
            Segment::Place(0),
            Button::new(Ev::Click(7)),
            sized(120.0, 32.0),
            vec![Node::new(Segment::Place(0), Text::new(Str::from_static("Launch")), sized(80.0, 18.0), vec![])],
        );
        column(vec![button])
    };
    let _ = laid(&mut screen, build(), &[]);
    let _ = laid(&mut screen, build(), &[]);

    let (hovered, _) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::HoverLabel { text: Str::from_static("Launch") } },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(hovered.applied);
    assert_eq!(hovered.hit_path.as_deref(), Some("0/0"));

    let (dragged, steps) = screen.sandbox_input(
        SandboxInput {
            action: SandboxAction::Drag { from: Vec2::new(20.0, 16.0), to: Vec2::new(90.0, 16.0), steps: Some(3) },
        },
        &[],
        mine(),
        Time::ZERO,
    );
    assert!(dragged.applied);
    assert_eq!(dragged.hit_path.as_deref(), Some("0/0"));
    assert_eq!(dragged.hit_point, Some(Vec2::new(90.0, 16.0)));
    assert_eq!(raised_events(steps), vec![Ev::Click(7)]);
}

#[test]
fn audit_catches_collapsed_non_empty_text_without_flagging_hidden_or_empty_text() {
    // Catches visible non-empty text labels squeezed to 0px width or height passing `inspect_screen` silently.
    let mut screen = screen_with_fonts();
    let tree = column(vec![
        Node::new(Segment::Place(0), Text::new(Str::from_static("README.md")), sized(0.0, 18.0), vec![]),
        Node::new(Segment::Place(1), Text::new(Str::from_static("Visible label")), sized(120.0, 0.0), vec![]),
        Node::new(Segment::Place(2), Text::new(Str::from_static("Healthy label")), sized(120.0, 18.0), vec![]),
        Node::new(Segment::Place(3), Text::new(Str::from_static("   ")), sized(0.0, 18.0), vec![]),
        Node::new(
            Segment::Place(4),
            Text::new(Str::from_static("Faded out")),
            Style { opacity: 0.0, ..sized(0.0, 18.0) },
            vec![],
        ),
    ]);
    let _ = laid(&mut screen, tree, &[]);

    let report = screen.inspect(&InspectScreen::default());
    let collapsed: Vec<&LayoutFinding> =
        report.findings.iter().filter(|f| f.kind == LayoutFindingKind::CollapsedText).collect();
    let paths: Vec<&str> = collapsed.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, vec!["0/0", "0/1"], "expected CollapsedText strictly on 0/0 and 0/1, got: {collapsed:?}");
    assert!(collapsed.iter().all(|f| f.severity == LayoutSeverity::Warning));
    assert!(collapsed[0].detail.as_str().contains("README.md"));
    assert!(
        check_screen_clean(&screen, AuditLevel::Strict).is_err(),
        "strict audit must reject CollapsedText findings",
    );
}

#[test]
fn audit_catches_non_interactive_parent_overflow_while_allowing_scroll_and_popups() {
    // Catches non-interactive containers or leaves overflowing their parent's bounds within the viewport without
    // triggering false positives inside `Scroll` viewports or on open `Popup` roots.
    let mut screen = screen_with_fonts();
    let overflowing_container = Node::new(
        Segment::Place(0),
        Column,
        sized(80.0, 40.0),
        vec![Node::new(
            Segment::Place(0),
            Column,
            sized(140.0, 24.0),
            vec![Node::new(Segment::Place(0), Text::new(Str::from_static("Wide child")), sized(140.0, 20.0), vec![])],
        )],
    );
    let scroll_items = vec![Node::new(Segment::Place(0), Column, sized(160.0, 90.0), vec![])];
    let scroll = Node::new(Segment::Place(1), Scroll::down(), sized(80.0, 30.0), scroll_items);
    let _ = laid(&mut screen, column(vec![overflowing_container, scroll]), &[]);

    let report = screen.inspect(&InspectScreen::default());
    let parent_overflows: Vec<&LayoutFinding> =
        report.findings.iter().filter(|f| f.kind == LayoutFindingKind::ParentOverflow).collect();
    assert!(
        parent_overflows.iter().any(|f| f.path.as_str() == "0/0/0" && f.other_path.as_deref() == Some("0/0")),
        "expected ParentOverflow on non-interactive child 0/0/0 overflowing 0/0, got: {:?}",
        report.findings,
    );
    assert!(
        !parent_overflows.iter().any(|f| f.path.as_str().starts_with("0/1/")),
        "scroll children must not trigger ParentOverflow: {parent_overflows:?}",
    );
}

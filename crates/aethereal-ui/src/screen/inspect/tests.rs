//! Tests for [`Screen::inspect`] layout auditing and [`Screen::sandbox_input`] synthetic hit dispatch.

use super::*;
use crate::screen::input::tests::{Ev, child, column, laid, mine, raised, screen_with_fonts, sized};
use crate::screen::tests::screen;
use crate::style::Style;
use crate::tree::{Node, Segment, Tree};
use crate::widgets::{Button, Column, Popup, Scroll, Stack, Text, TextInput};
use aethereal_actor::Time;
use aethereal_data::Str;
use aethereal_math::Vec2;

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

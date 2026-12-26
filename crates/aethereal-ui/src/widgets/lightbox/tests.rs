//! Deterministic unit, interaction, focus-trap, layout-stability, and strict audit tests for [`Lightbox`].

use super::state::{clamp_pan_to_stage, displayed_size};
use super::{
    LIGHTBOX_MAX_ZOOM, LIGHTBOX_MIN_ZOOM, Lightbox, LightboxAction, LightboxFitMode, LightboxItem, LightboxState,
    LightboxTheme,
};
use crate::input::Raised;
use crate::pixels::Pixels;
use crate::screen::{Heard, SandboxInputApplied, Screen, ScreenInspected, assert_no_layout_shift, assert_screen_clean};
use crate::style::{Edges, Length, MotionPolicy, Space, Style, contrast_ratio, rgb};
use crate::table::Focus;
use crate::tree::{Element, KeyPath, Node, Segment, Tree};
use crate::view::Handed;
use crate::widgets::{Button, Column, Stack, Text};
use crate::{InspectScreen, SandboxAction, SandboxInput};
use aethereal_actor::{ProtocolRef, SeatNumber, Seated, Time};
use aethereal_data::{ActorId, Str, text};
use aethereal_math::Vec2;
use aethereal_render::font::Font as FontFile;
use aethereal_render::text::{Face, Font};
use aethereal_render::texture::TextureId;

const MONO_FONT_BYTES: &[u8] = include_bytes!("../../../../aethereal-render/fonts/IBMPlexMono-Regular.ttf");
use aethereal_window::{Button as MouseButton, Hearer, Over, PointerEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TestEvent {
    BackgroundClicked,
    Lightbox,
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

fn multi_round_items() -> Vec<LightboxItem> {
    vec![
        LightboxItem::new(solid_pixels(640, 480, 180, 90, 60), text!("Portrait Turnaround — R1"))
            .with_badge(text!("R1 · 290k tris · 0.64 ms")),
        LightboxItem::new(solid_pixels(800, 600, 60, 160, 140), text!("Portrait Turnaround — R2"))
            .with_badge(text!("R2 · 274k tris · 0.58 ms")),
        LightboxItem::new(solid_pixels(1024, 768, 90, 120, 200), text!("Portrait Turnaround — R3"))
            .with_badge(text!("R3 · 248k tris · 0.51 ms")),
    ]
}

fn make_screen(width: u32, height: u32) -> Screen {
    let mut screen = Screen::new_for_test(width, height);
    screen.set_motion_policy(MotionPolicy::Instant);
    let Ok(font) = FontFile::read(MONO_FONT_BYTES) else {
        panic!("bundled monospace font reads");
    };
    let metrics = font.metrics().clone();
    screen.metrics_read(Face::regular(Font::Sans), metrics.clone(), Vec::new());
    screen.metrics_read(Face::regular(Font::Mono), metrics, Vec::new());

    screen
}

fn synthetic_hearer() -> ProtocolRef<Hearer> {
    ProtocolRef::found(Seated { id: ActorId::new(1), seat: SeatNumber::new(1) })
}

struct LightboxHarness {
    screen: Screen,
    state: LightboxState,
    theme: LightboxTheme,
    background_clicks: u32,
    actions: Vec<LightboxAction>,
    next_texture_id: u64,
    released_textures: Vec<TextureId>,
}

impl LightboxHarness {
    fn new(width: u32, height: u32, theme: LightboxTheme) -> Self {
        Self {
            screen: make_screen(width, height),
            state: LightboxState::default(),
            theme,
            background_clicks: 0,
            actions: Vec::new(),
            next_texture_id: 100,
            released_textures: Vec::new(),
        }
    }

    fn tree(&self) -> Tree {
        let root_bg = if self.theme == LightboxTheme::light() {
            rgb(236, 233, 228)
        } else {
            rgb(14, 16, 19)
        };
        let button_style = Style {
            width: Length::Pixels(140.0),
            height: Length::Pixels(32.0),
            background: self.theme.badge_surface,
            radius: 4.0,
            ..Style::default()
        };
        let label_style = Style { font_size: 13.0, colour: self.theme.ink_primary, ..Style::default() };
        let bg_label = Node::new(Segment::Place(0), Text::new(Str::from_static("Open Preview")), label_style, vec![]);
        let bg_button =
            Node::new(Segment::Place(0), Button::new(TestEvent::BackgroundClicked), button_style, vec![bg_label])
                .with_name("bg-open-btn");
        let base_style = Style {
            width: Length::Share(1.0),
            height: Length::Share(1.0),
            background: root_bg,
            padding: Edges {
                top: Space::Pixels(16.0),
                right: Space::Pixels(16.0),
                bottom: Space::Pixels(16.0),
                left: Space::Pixels(16.0),
            },
            ..Style::default()
        };
        let base_column = Node::new(Segment::Place(0), Column, base_style, vec![bg_button]);
        let lightbox = Lightbox::new(self.state.clone(), TestEvent::Lightbox)
            .with_theme(self.theme)
            .node(Segment::Place(0), vec![base_column]);

        Tree::new(lightbox)
    }

    fn prepare(&mut self) -> usize {
        let mut total_pictures_requested = 0;
        for _ in 0..4 {
            let tree = self.tree();
            let prepared = self.screen.prepare(tree, &[]);
            let (requested, released) = self.screen.answer_test_orders(&prepared.orders, &mut self.next_texture_id);
            total_pictures_requested += requested;
            self.released_textures.extend(released);
            if requested == 0 {
                break;
            }
        }

        total_pictures_requested
    }

    fn drain_heard(&mut self, steps: Vec<Heard>) {
        for heard in steps {
            for erased in heard.raised {
                let Ok(raised) = erased.typed::<TestEvent>() else {
                    continue;
                };
                match raised {
                    Raised::Event(TestEvent::BackgroundClicked) => {
                        self.background_clicks += 1;
                    }
                    other => {
                        if let Ok(action) = LightboxAction::handed(other) {
                            self.actions.push(action);
                            self.state.apply(action);
                        }
                    }
                }
            }
        }
        self.prepare();
    }

    fn drive(&mut self, action: SandboxAction) -> SandboxInputApplied {
        let input = SandboxInput { action };
        let (applied, steps) = self.screen.sandbox_input(input, &[], synthetic_hearer(), Time::ZERO);
        self.drain_heard(steps);

        applied
    }

    fn inspect(&self) -> ScreenInspected {
        self.screen.inspect(&InspectScreen { focus_path: None, include_non_interactive: true })
    }

    fn has_scrim_draw(&self) -> bool {
        let popup_path = KeyPath::of(&[Segment::Place(0)]);

        self.screen.has_modal_scrim(&popup_path)
    }

    fn has_backdrop(&self) -> bool {
        let popup_path = KeyPath::of(&[Segment::Place(0)]);

        self.screen.has_modal_backdrop(&popup_path)
    }

    fn node_rect(&self, name: &str) -> aethereal_math::Rect2 {
        let report = self.inspect();
        let Some(node) = report.nodes.iter().find(|node| node.name.as_deref() == Some(name)) else {
            panic!("expected named node `{name}` in inspect report");
        };

        node.rect
    }

    fn canvas_entry(&self) -> u32 {
        let canvas_path = KeyPath::of(&[Segment::Place(0), Segment::Place(1), Segment::Place(2), Segment::Place(0)]);
        let Some(entry) = self.screen.hit_entry(&canvas_path) else {
            panic!("expected hit entry for `lightbox-canvas` at {canvas_path:?}");
        };

        entry
    }
}

#[test]
fn state_open_close_step_zoom_pan_and_fit_lifecycle() {
    // Catches broken index clamping, zoom bounds, pan reset on step/fit toggle, or non-finite inputs poisoning state.
    let mut state = LightboxState::default();
    assert!(!state.is_open());
    assert_eq!(state.counter_label().as_str(), "0 / 0");
    assert_eq!(state.zoom_label().as_str(), "100%");

    state.open_at(Vec::new(), 0);
    assert!(!state.is_open());

    state.open_at(multi_round_items(), 99);
    assert!(state.is_open());
    assert_eq!(state.active_index, 2);
    assert_eq!(state.counter_label().as_str(), "3 / 3");
    assert!(state.can_step_prev());
    assert!(!state.can_step_next());
    assert_eq!(state.step_next(), None);

    let _ = state.zoom_by(2.0);
    assert!((state.zoom - 2.0).abs() < 1.0e-5);
    let _ = state.pan_by(Vec2::new(40.0, -25.0));
    assert_eq!(state.pan, Vec2::new(40.0, -25.0));

    assert_eq!(state.step_prev(), Some(1));
    assert_eq!(state.pan, Vec2::ZERO, "stepping must reset pan");
    assert_eq!(state.counter_label().as_str(), "2 / 3");

    let _ = state.zoom_by(100.0);
    assert_eq!(state.zoom, LIGHTBOX_MAX_ZOOM);
    let _ = state.zoom_by(0.0001);
    assert_eq!(state.zoom, LIGHTBOX_MIN_ZOOM);
    let _ = state.zoom_by(f32::NAN);
    assert_eq!(state.zoom, LIGHTBOX_MIN_ZOOM);
    let _ = state.zoom_by(-2.0);
    assert_eq!(state.zoom, LIGHTBOX_MIN_ZOOM);

    let _ = state.pan_by(Vec2::new(30.0, 20.0));
    state.set_fit_mode(LightboxFitMode::ActualPixels);
    assert_eq!(state.fit_mode, LightboxFitMode::ActualPixels);
    assert_eq!(state.zoom, 1.0);
    assert_eq!(state.pan, Vec2::ZERO, "fit toggle must reset pan and zoom");

    let viewport = Vec2::new(400.0, 300.0);
    let fitted_shown = displayed_size(Vec2::new(400.0, 300.0), viewport, LightboxFitMode::Fit, 1.0);
    assert_eq!(clamp_pan_to_stage(Vec2::new(50.0, 50.0), fitted_shown, viewport), Vec2::ZERO);
    let zoomed_shown = displayed_size(Vec2::new(400.0, 300.0), viewport, LightboxFitMode::Fit, 2.0);
    assert_eq!(clamp_pan_to_stage(Vec2::new(999.0, -999.0), zoomed_shown, viewport), Vec2::new(200.0, -150.0));

    state.apply(LightboxAction::ZoomChanged(2.5));
    assert!((state.zoom - 2.5).abs() < 1.0e-5);
    state.apply(LightboxAction::Panned(Vec2::new(12.0, -8.0)));
    assert_eq!(state.pan, Vec2::new(12.0, -8.0));
    state.apply(LightboxAction::Stepped(0));
    assert_eq!(state.active_index, 0);
    assert_eq!(state.pan, Vec2::ZERO);
    state.apply(LightboxAction::Closed);
    assert!(!state.is_open());
    assert_eq!(state.zoom, 1.0);
    assert_eq!(state.fit_mode, LightboxFitMode::Fit);
}

#[test]
fn dark_and_light_themes_meet_wcag_aa_contrast() {
    // Catches theme tokens whose label ink drops below WCAG AA 4.5:1 contrast against their backing surfaces.
    for theme in [LightboxTheme::dark(), LightboxTheme::light()] {
        assert!(contrast_ratio(theme.ink_primary, theme.surface) >= 4.5);
        assert!(contrast_ratio(theme.ink_muted, theme.surface) >= 4.5);
        assert!(contrast_ratio(theme.ink_muted, theme.badge_surface) >= 4.5);
        assert!(contrast_ratio(theme.active_ink, theme.active_surface) >= 4.5);
    }
}

#[test]
fn opening_lightbox_lifts_scrim_and_makes_background_inert() {
    // Catches modal scrim missing from top popup layer, background clicks leaking through while open, stale
    // background focus surviving modal open, or Tab escaping out of the lightbox modal onto background widgets.
    let mut harness = LightboxHarness::new(960, 640, LightboxTheme::dark());
    harness.prepare();

    assert!(!harness.has_scrim_draw());
    assert!(!harness.has_backdrop());

    let bg_rect = harness.node_rect("bg-open-btn");
    let bg_center = (bg_rect.min + bg_rect.max) * 0.5;
    harness.drive(SandboxAction::ClickAt { at: bg_center });
    assert_eq!(harness.background_clicks, 1);
    assert!(matches!(harness.screen.table().focus(), Focus::On(_)));

    harness.state.open_at(multi_round_items(), 0);
    harness.prepare();

    assert!(harness.has_scrim_draw(), "open lightbox must draw modal scrim in top layer");
    assert!(harness.has_backdrop(), "open lightbox must mount blocking modal backdrop");
    assert_eq!(
        harness.screen.table().focus(),
        &Focus::Nowhere,
        "opening modal lightbox must clear focus from background widgets behind it",
    );

    // Tab must stay trapped inside the modal lightbox controls and never land on bg-open-btn.
    for _ in 0..10 {
        harness.drive(SandboxAction::Key { code: text!("Tab"), key: text!("Tab") });
        let Focus::On(path) = harness.screen.table().focus() else {
            panic!("Tab inside open lightbox must focus a modal control");
        };
        let report = harness.inspect();
        let focused = report.nodes.iter().find(|node| node.path == path.format_str());
        assert_ne!(
            focused.and_then(|node| node.name.as_deref()),
            Some("bg-open-btn"),
            "Tab must never escape lightbox onto background widgets",
        );
    }

    // Clicking the background button while open hits the backdrop scrim (closing the lightbox) without clicking bg.
    harness.drive(SandboxAction::ClickAt { at: bg_center });
    assert_eq!(harness.background_clicks, 1, "background button must stay inert while lightbox is open");
    assert!(!harness.state.is_open(), "clicking outside modal frame on scrim must close lightbox");
    assert!(!harness.has_scrim_draw(), "scrim must clear once lightbox closes");
}

#[test]
fn escape_close_button_and_outside_click_dismiss_while_frame_click_stays_open() {
    // Catches Escape failing to raise Closed, clicks on modal bar background falling through to backdrop scrim,
    // or Close button failing to dismiss.
    let mut harness = LightboxHarness::new(960, 640, LightboxTheme::dark());
    harness.state.open_at(multi_round_items(), 1);
    harness.prepare();

    // Click empty center space of the top bar (not a button) — must NOT dismiss.
    let top_bar = harness.node_rect("lightbox-top-bar");
    let top_bar_center = (top_bar.min + top_bar.max) * 0.5;
    harness.drive(SandboxAction::ClickAt { at: top_bar_center });
    assert!(harness.state.is_open(), "clicking modal chrome bar must not dismiss lightbox");

    // Escape dismisses cleanly and raises LightboxAction::Closed.
    harness.drive(SandboxAction::Key { code: text!("Escape"), key: text!("Escape") });
    assert!(!harness.state.is_open());
    assert_eq!(harness.actions.last().copied(), Some(LightboxAction::Closed));
    assert!(!harness.has_scrim_draw());

    // Reopen and dismiss via Close button.
    harness.state.open_at(multi_round_items(), 0);
    harness.prepare();
    harness.drive(SandboxAction::ClickLabel { text: text!("Close") });
    assert!(!harness.state.is_open());
    assert_eq!(harness.actions.last().copied(), Some(LightboxAction::Closed));

    // Reopen and dismiss via clicking dimmed scrim corner outside the modal frame.
    harness.state.open_at(multi_round_items(), 0);
    harness.prepare();
    harness.drive(SandboxAction::ClickAt { at: Vec2::new(8.0, 8.0) });
    assert!(!harness.state.is_open());
    assert_eq!(harness.actions.last().copied(), Some(LightboxAction::Closed));
}

#[test]
fn keyboard_and_button_stepping_preserves_stable_layout_and_resets_pan() {
    // Catches ArrowLeft/ArrowRight or Prev/Next failing to step multi-round decks, Prev/Next hiding and shifting
    // layout when len <= 1, or 0/1/+/- shortcuts failing to update fit mode and zoom.
    let mut harness = LightboxHarness::new(960, 640, LightboxTheme::dark());
    harness.state.open_at(vec![multi_round_items().remove(0)], 0);
    harness.prepare();

    let single_snapshot = harness.inspect();
    let prev_node = single_snapshot.nodes.iter().find(|n| n.name.as_deref() == Some("lightbox-prev"));
    let next_node = single_snapshot.nodes.iter().find(|n| n.name.as_deref() == Some("lightbox-next"));
    assert!(prev_node.is_some(), "Prev button must stay mounted (disabled) when len == 1");
    assert!(next_node.is_some(), "Next button must stay mounted (disabled) when len == 1");

    // Clicking disabled Prev / Next on single-item deck raises nothing.
    let actions_before = harness.actions.len();
    harness.drive(SandboxAction::ClickLabel { text: text!("Next") });
    harness.drive(SandboxAction::ClickLabel { text: text!("Prev") });
    assert_eq!(harness.actions.len(), actions_before);

    // Switch to 3-round deck and verify stable control positions with zero layout shift.
    harness.state.open_at(multi_round_items(), 0);
    harness.prepare();
    let multi_snapshot = harness.inspect();
    let tracked: Vec<Str> = ["lightbox-prev", "lightbox-counter", "lightbox-next", "lightbox-fit", "lightbox-actual"]
        .into_iter()
        .filter_map(|name| {
            single_snapshot.nodes.iter().find(|n| n.name.as_deref() == Some(name)).map(|n| n.path.clone())
        })
        .collect();
    let tracked_refs: Vec<&str> = tracked.iter().map(Str::as_str).collect();
    assert_no_layout_shift(&single_snapshot, &multi_snapshot, &tracked_refs);

    // Keyboard ArrowRight / ArrowLeft steps across rounds R1 -> R2 -> R3 -> R2.
    harness.drive(SandboxAction::Key { code: text!("ArrowRight"), key: text!("ArrowRight") });
    assert_eq!(harness.state.active_index, 1);
    harness.drive(SandboxAction::Key { code: text!("ArrowRight"), key: text!("ArrowRight") });
    assert_eq!(harness.state.active_index, 2);
    harness.drive(SandboxAction::Key { code: text!("ArrowRight"), key: text!("ArrowRight") });
    assert_eq!(harness.state.active_index, 2, "ArrowRight clamps at final round");
    harness.drive(SandboxAction::Key { code: text!("ArrowLeft"), key: text!("ArrowLeft") });
    assert_eq!(harness.state.active_index, 1);

    // Button Prev steps back to R1, Next steps forward to R2.
    harness.drive(SandboxAction::ClickLabel { text: text!("Prev") });
    assert_eq!(harness.state.active_index, 0);
    harness.drive(SandboxAction::ClickLabel { text: text!("Next") });
    assert_eq!(harness.state.active_index, 1);

    // Keyboard +, -, 1 (1:1), 0 (Fit) shortcuts.
    harness.drive(SandboxAction::Key { code: text!("Equal"), key: text!("+") });
    assert!((harness.state.zoom - 1.25).abs() < 1.0e-4);
    harness.drive(SandboxAction::Key { code: text!("Minus"), key: text!("-") });
    assert!((harness.state.zoom - 1.0).abs() < 1.0e-4);
    harness.drive(SandboxAction::Key { code: text!("Digit1"), key: text!("1") });
    assert_eq!(harness.state.fit_mode, LightboxFitMode::ActualPixels);
    harness.drive(SandboxAction::Key { code: text!("Digit0"), key: text!("0") });
    assert_eq!(harness.state.fit_mode, LightboxFitMode::Fit);
}

#[test]
fn wheel_zoom_and_drag_pan_update_state_deterministically_and_pass_strict_audit() {
    // Catches wheel zoom ignoring canvas hits, drag-to-pan failing to clamp or emit Panned, or layout/contrast
    // audit defects across dark and light themes.
    for theme in [LightboxTheme::dark(), LightboxTheme::light()] {
        let mut harness = LightboxHarness::new(960, 640, theme);
        harness.state.open_at(multi_round_items(), 1);
        harness.prepare();

        let _ = assert_screen_clean(&harness.screen);

        let canvas_rect = harness.node_rect("lightbox-canvas");
        let canvas_center = (canvas_rect.min + canvas_rect.max) * 0.5;

        // Wheel up zooms in smoothly; wheel down zooms back out.
        harness.drive(SandboxAction::WheelAt { at: canvas_center, delta: Vec2::new(0.0, -40.0) });
        assert!((harness.state.zoom - 1.25).abs() < 1.0e-4);
        harness.drive(SandboxAction::WheelAt { at: canvas_center, delta: Vec2::new(0.0, -80.0) });
        let expected_three_steps = 1.25_f32 * 1.25_f32 * 1.25_f32;
        assert!((harness.state.zoom - expected_three_steps).abs() < 1.0e-3);
        harness.drive(SandboxAction::WheelAt { at: canvas_center, delta: Vec2::new(0.0, 40.0) });
        let expected_two_steps = 1.25_f32 * 1.25_f32;
        assert!((harness.state.zoom - expected_two_steps).abs() < 1.0e-3);

        // Drag canvas while zoomed in: updates pan deterministically within stage overflow bounds.
        let entry = harness.canvas_entry();
        let me_id = synthetic_hearer().id();
        let start = canvas_center;
        let moved = canvas_center + Vec2::new(45.0, -30.0);
        let down = harness.screen.pointed_entry(
            entry,
            PointerEvent::PointerDown { x: start.x, y: start.y, button: MouseButton::Main },
            me_id,
            Time::ZERO,
        );
        let drag = harness.screen.pointed_entry(
            entry,
            PointerEvent::PointerMoved { x: moved.x, y: moved.y },
            me_id,
            Time::ZERO,
        );
        let up = harness.screen.pointed_entry(
            entry,
            PointerEvent::PointerUp { x: moved.x, y: moved.y, button: MouseButton::Main, over: Over::Nothing },
            me_id,
            Time::ZERO,
        );
        harness.drain_heard(vec![down, drag, up]);

        assert!(harness.state.pan.x > 0.0, "dragging right while zoomed must pan right");
        assert!(harness.state.pan.y < 0.0, "dragging up while zoomed must pan up");
        let _ = assert_screen_clean(&harness.screen);
    }
}

#[test]
fn lightbox_texture_upload_and_release_follows_open_lifecycle() {
    // Catches LightboxCanvas failing to register its Pixels through Widget::picture or leaking GPU textures on close.
    let mut harness = LightboxHarness::new(960, 640, LightboxTheme::dark());
    let asked_while_closed = harness.prepare();
    assert_eq!(asked_while_closed, 0, "closed lightbox must not upload picture textures");

    harness.state.open_at(multi_round_items(), 0);
    let asked_while_open = harness.prepare();
    assert_eq!(asked_while_open, 1, "open lightbox must upload active item texture once");

    harness.state.close();
    harness.prepare();
    assert!(
        !harness.released_textures.is_empty(),
        "closing lightbox must release GPU texture once no longer displayed",
    );
}

#[test]
fn standalone_sibling_mounting_and_modal_dismiss_work_without_anchor_children() {
    // Catches Lightbox mounted as a childless sibling inside a root Stack getting concealed by a 0x0 anchor rect
    // or failing to pass strict layout audit when open.
    let mut screen = make_screen(960, 640);
    let mut state = LightboxState::default();
    state.open_at(multi_round_items(), 0);
    let mut next_texture_id = 500;

    let build = |current: &LightboxState| {
        let base_bg = Node::new(
            Segment::Place(0),
            Column,
            Style {
                width: Length::Share(1.0),
                height: Length::Share(1.0),
                background: rgb(14, 16, 19),
                ..Style::default()
            },
            Vec::new(),
        );
        let standalone_lightbox =
            Lightbox::new(current.clone(), TestEvent::Lightbox).node(Segment::Place(1), Vec::new());

        Tree::new(Node::new(
            Segment::Place(0),
            Stack,
            Style { width: Length::Share(1.0), height: Length::Share(1.0), ..Style::default() },
            vec![base_bg, standalone_lightbox],
        ))
    };

    for _ in 0..4 {
        let prepared = screen.prepare(build(&state), &[]);
        let (requested, _) = screen.answer_test_orders(&prepared.orders, &mut next_texture_id);
        if requested == 0 {
            break;
        }
    }

    let popup_path = KeyPath::of(&[Segment::Place(0), Segment::Place(1)]);
    assert!(screen.popup_open(&popup_path), "standalone Lightbox must open without anchor children");
    assert!(screen.has_modal_scrim(&popup_path), "standalone Lightbox must draw modal scrim");
    let _ = assert_screen_clean(&screen);

    let (_, steps) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::Key { code: text!("Escape"), key: text!("Escape") } },
        &[],
        synthetic_hearer(),
        Time::ZERO,
    );
    for heard in steps {
        for erased in heard.raised {
            if let Ok(raised) = erased.typed::<TestEvent>() {
                if let Ok(action) = LightboxAction::handed(raised) {
                    state.apply(action);
                }
            }
        }
    }
    assert!(!state.is_open(), "Escape must close standalone Lightbox");
}

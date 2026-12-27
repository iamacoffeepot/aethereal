//! Deterministic unit and seam regression tests for the theme-free lightbox primitives (`LightboxState`,
//! `LightboxCanvas`, `LightboxLayer`, `LightboxFrame`, `LightboxButton`) and their `Screen` input/popup/picture seams.

use super::{
    LIGHTBOX_MAX_ZOOM, LIGHTBOX_MIN_ZOOM, LightboxAction, LightboxButton, LightboxCanvas, LightboxFitMode,
    LightboxFrame, LightboxItem, LightboxLayer, LightboxState, clamp_pan_to_stage, displayed_size,
};
use crate::input::{Raised, Raises};
use crate::pixels::Pixels;
use crate::screen::{Heard, Screen};
use crate::style::{Length, MotionPolicy, Style, rgb, rgba};
use crate::table::Focus;
use crate::tree::{KeyPath, Node, Segment, Tree};
use crate::view::Handed;
use crate::widget::Stand;
use crate::widgets::{Column, Enter, Scroll, Scrolling, Stack, Text, TextInput};
use crate::{InspectScreen, SandboxAction, SandboxInput};
use aethereal_actor::{ProtocolRef, SeatNumber, Seated, Time};
use aethereal_data::{ActorId, Budget, KindId, Str, from_bytes, text};
use aethereal_math::Vec2;
use aethereal_render::font::Font as FontFile;
use aethereal_render::text::{Face, Font};
use aethereal_window::{Button as MouseButton, Hearer, Over, PointerEvent};

const MONO_FONT_BYTES: &[u8] = include_bytes!("../../../../aethereal-render/fonts/IBMPlexMono-Regular.ttf");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TestEvent {
    Lightbox,
    InputChanged,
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

fn settle(screen: &mut Screen, next_texture_id: &mut u64, build: impl Fn() -> Tree) -> (usize, usize) {
    let mut requested_total = 0;
    let mut released_total = 0;
    for _ in 0..4 {
        let prepared = screen.prepare(build(), &[]);
        let (requested, released) = screen.answer_test_orders(&prepared.orders, next_texture_id);
        requested_total += requested;
        released_total += released.len();
        if requested == 0 {
            break;
        }
    }

    (requested_total, released_total)
}

fn scroll_offset_pixels(screen: &Screen, path: &KeyPath) -> f32 {
    let Some(bytes) = screen.table().held(path, KindId::of::<Scrolling>()) else {
        return 0.0;
    };
    let Ok(scrolling) = from_bytes::<Scrolling>(bytes, &mut Budget::new(1024)) else {
        return 0.0;
    };
    let row_y = |item: u32, into: f32| f32::from(u16::try_from(item).unwrap_or(u16::MAX)).mul_add(60.0, into);
    match scrolling.stand {
        Stand::At(anchor) => row_y(anchor.item, anchor.into),
        Stand::Unplaced | Stand::Item(0) => 0.0,
        Stand::Item(item) => row_y(item, 0.0),
        Stand::Share(share) => share * 1000.0,
        Stand::End { start } => row_y(start.item, start.into),
    }
}

#[test]
fn state_open_close_step_zoom_pan_and_fit_lifecycle() {
    // Catches broken index clamping, single-item helper, zoom bounds, pan reset on step/fit toggle, or non-finite inputs.
    let mut state = LightboxState::default();
    assert!(!state.is_open());
    assert_eq!(state.counter_label().as_str(), "0 / 0");
    assert_eq!(state.zoom_label().as_str(), "100%");

    state.open_single(text!("Single Capture"), solid_pixels(320, 240, 80, 120, 160));
    assert!(state.is_open());
    assert_eq!(state.len(), 1);
    assert_eq!(state.counter_label().as_str(), "1 / 1");
    assert!(!state.can_step_prev());
    assert!(!state.can_step_next());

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
fn canvas_picture_texture_lifecycle_wheel_zoom_and_drag_pan() {
    // Catches LightboxCanvas failing to register Pixels through Widget::picture, leaking GPU textures when hidden,
    // or failing to emit deterministic ZoomChanged and Panned actions.
    let mut screen = make_screen(800, 600);
    let mut state = LightboxState::default();
    let mut next_texture_id = 100;

    let build = |current: &LightboxState| {
        let mut children = Vec::new();
        if let Some(item) = current.active_item() {
            if current.open {
                let canvas = LightboxCanvas {
                    pixels: item.pixels.clone(),
                    zoom: current.zoom,
                    pan: current.pan,
                    fit_mode: current.fit_mode,
                    action: Raises::Event(TestEvent::Lightbox),
                };
                let style = Style { width: Length::Pixels(640.0), height: Length::Pixels(480.0), ..Style::default() };
                children.push(Node::new(Segment::Place(0), canvas, style, Vec::new()).with_name("canvas"));
            }
        }

        Tree::new(Node::new(
            Segment::Place(0),
            Stack,
            Style { width: Length::Share(1.0), height: Length::Share(1.0), ..Style::default() },
            children,
        ))
    };

    let (asked_closed, _) = settle(&mut screen, &mut next_texture_id, || build(&state));
    assert_eq!(asked_closed, 0, "hidden canvas must not upload picture textures");

    state.open_at(multi_round_items(), 1);
    let (asked_open, _) = settle(&mut screen, &mut next_texture_id, || build(&state));
    assert_eq!(asked_open, 1, "mounted canvas must upload active item texture once");

    let center = Vec2::new(320.0, 240.0);
    let (_, steps) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::WheelAt { at: center, delta: Vec2::new(0.0, -80.0) } },
        &[],
        synthetic_hearer(),
        Time::ZERO,
    );
    for heard in steps {
        for erased in heard.raised {
            let Ok(raised) = erased.typed::<TestEvent>() else {
                continue;
            };
            if let Ok(action) = LightboxAction::handed(raised) {
                state.apply(action);
            }
        }
    }
    let expected_zoom = 1.25_f32 * 1.25_f32;
    assert!((state.zoom - expected_zoom).abs() < 1.0e-3);
    let _ = settle(&mut screen, &mut next_texture_id, || build(&state));

    let canvas_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let Some(entry) = screen.hit_entry(&canvas_path) else {
        panic!("expected hit entry for mounted canvas");
    };
    let me_id = synthetic_hearer().id();
    let moved = center + Vec2::new(40.0, -24.0);
    let down = screen.pointed_entry(
        entry,
        PointerEvent::PointerDown { x: center.x, y: center.y, button: MouseButton::Main },
        me_id,
        Time::ZERO,
    );
    let drag = screen.pointed_entry(entry, PointerEvent::PointerMoved { x: moved.x, y: moved.y }, me_id, Time::ZERO);
    let up = screen.pointed_entry(
        entry,
        PointerEvent::PointerUp { x: moved.x, y: moved.y, button: MouseButton::Main, over: Over::Nothing },
        me_id,
        Time::ZERO,
    );
    for heard in [down, drag, up] {
        for erased in heard.raised {
            let Ok(raised) = erased.typed::<TestEvent>() else {
                continue;
            };
            if let Ok(action) = LightboxAction::handed(raised) {
                state.apply(action);
            }
        }
    }
    assert!(state.pan.x > 0.0, "dragging right while zoomed must pan right");
    assert!(state.pan.y < 0.0, "dragging up while zoomed must pan up");

    state.close();
    let (_, released) = settle(&mut screen, &mut next_texture_id, || build(&state));
    assert!(released >= 1, "unmounting canvas must release GPU texture");
}

#[test]
fn anchorless_modal_layer_and_buttons_raise_shortcuts_and_dismiss() {
    // Catches anchorless Side::Center LightboxLayer getting concealed by an empty anchor or failing to raise modal
    // keyboard shortcuts, button actions, and Escape dismissal.
    let mut screen = make_screen(800, 600);
    let mut state = LightboxState::default();
    state.open_at(multi_round_items(), 0);
    let mut next_texture_id = 200;

    let build = |current: &LightboxState| {
        let base_bg = Node::new(
            Segment::Place(0),
            Column,
            Style {
                width: Length::Share(1.0),
                height: Length::Share(1.0),
                background: rgb(20, 22, 26),
                ..Style::default()
            },
            Vec::new(),
        );
        let layer = LightboxLayer {
            open: current.is_open(),
            scrim: rgba(0, 0, 0, 140),
            item_count: u32::try_from(current.len()).unwrap_or(u32::MAX),
            active_index: current.active_index,
            zoom: current.zoom,
            action: Raises::Event(TestEvent::Lightbox),
        };
        let mut layer_children = vec![Node::new(Segment::Place(0), Stack, Style::default(), Vec::new())];
        if current.is_open() {
            let close_label = Node::new(
                Segment::Place(0),
                Text::new(Str::from_static("Close")),
                Style { font_size: 12.0, colour: rgb(235, 240, 245), ..Style::default() },
                Vec::new(),
            );
            let close_btn = Node::new(
                Segment::Place(0),
                LightboxButton {
                    action: Raises::Event(TestEvent::Lightbox),
                    payload: LightboxAction::Closed,
                    disabled: false,
                },
                Style { width: Length::Pixels(64.0), height: Length::Pixels(28.0), ..Style::default() },
                vec![close_label],
            );
            let frame = Node::new(
                Segment::Place(1),
                LightboxFrame,
                Style {
                    width: Length::Pixels(480.0),
                    height: Length::Pixels(320.0),
                    background: rgb(32, 36, 42),
                    ..Style::default()
                },
                vec![close_btn],
            );
            layer_children.push(frame);
        }
        let modal_node = Node::new(Segment::Place(1), layer, Style::default(), layer_children);

        Tree::new(Node::new(
            Segment::Place(0),
            Stack,
            Style { width: Length::Share(1.0), height: Length::Share(1.0), ..Style::default() },
            vec![base_bg, modal_node],
        ))
    };

    let _ = settle(&mut screen, &mut next_texture_id, || build(&state));
    let popup_path = KeyPath::of(&[Segment::Place(0), Segment::Place(1)]);
    assert!(screen.popup_open(&popup_path));
    assert!(screen.has_modal_scrim(&popup_path));
    assert!(screen.has_modal_backdrop(&popup_path));

    let drive_key = |screen: &mut Screen, state: &mut LightboxState, code: &'static str, key: &'static str| {
        let (_, steps) = screen.sandbox_input(
            SandboxInput { action: SandboxAction::Key { code: Str::from_static(code), key: Str::from_static(key) } },
            &[],
            synthetic_hearer(),
            Time::ZERO,
        );
        for heard in steps {
            for erased in heard.raised {
                let Ok(raised) = erased.typed::<TestEvent>() else {
                    continue;
                };
                if let Ok(action) = LightboxAction::handed(raised) {
                    state.apply(action);
                }
            }
        }
    };

    drive_key(&mut screen, &mut state, "ArrowRight", "ArrowRight");
    assert_eq!(state.active_index, 1);
    let _ = settle(&mut screen, &mut next_texture_id, || build(&state));

    drive_key(&mut screen, &mut state, "Equal", "+");
    assert!((state.zoom - 1.25).abs() < 1.0e-4);
    let _ = settle(&mut screen, &mut next_texture_id, || build(&state));

    drive_key(&mut screen, &mut state, "Escape", "Escape");
    assert!(!state.is_open(), "Escape must dismiss anchorless LightboxLayer");
}

fn build_modal_with_text_input(current: &LightboxState, value: &str) -> Tree {
    let base_bg = Node::new(
        Segment::Place(0),
        Column,
        Style {
            width: Length::Share(1.0),
            height: Length::Share(1.0),
            background: rgb(20, 22, 26),
            ..Style::default()
        },
        Vec::new(),
    );
    let layer = LightboxLayer {
        open: current.is_open(),
        scrim: rgba(0, 0, 0, 140),
        item_count: u32::try_from(current.len()).unwrap_or(u32::MAX),
        active_index: current.active_index,
        zoom: current.zoom,
        action: Raises::Event(TestEvent::Lightbox),
    };
    let mut layer_children = vec![Node::new(Segment::Place(0), Stack, Style::default(), Vec::new())];
    if current.is_open() {
        let input_widget = TextInput {
            text: String::from(value),
            placeholder: Str::empty(),
            change: TestEvent::InputChanged,
            submit: Raises::Nothing,
            blur: Raises::Nothing,
            most_lines: 1,
            enter: Enter::Submits,
            read_only: false,
            disabled: false,
        };
        let input_node = Node::new(
            Segment::Place(0),
            input_widget,
            Style {
                width: Length::Pixels(260.0),
                height: Length::Pixels(30.0),
                font_size: 13.0,
                colour: rgb(236, 240, 243),
                background: rgb(16, 18, 22),
                ..Style::default()
            },
            Vec::new(),
        )
        .with_name("modal-text-input");
        let frame = Node::new(
            Segment::Place(1),
            LightboxFrame,
            Style {
                width: Length::Pixels(400.0),
                height: Length::Pixels(180.0),
                background: rgb(32, 36, 42),
                ..Style::default()
            },
            vec![input_node],
        );
        layer_children.push(frame);
    }
    let modal_node = Node::new(Segment::Place(1), layer, Style::default(), layer_children);

    Tree::new(Node::new(
        Segment::Place(0),
        Stack,
        Style { width: Length::Share(1.0), height: Length::Share(1.0), ..Style::default() },
        vec![base_bg, modal_node],
    ))
}

#[test]
fn focused_text_input_inside_modal_keeps_typing_and_navigation_keys_while_escape_still_dismisses() {
    // Catches modal_key stealing 0/1/+/-/ArrowLeft/ArrowRight from a focused Hears::Typing widget inside an open
    // modal, or Escape failing to dismiss the modal while that TextInput has focus.
    let mut screen = make_screen(800, 600);
    let mut state = LightboxState::default();
    state.open_at(multi_round_items(), 1);
    let mut text_value = String::from("ab");
    let mut lightbox_actions = Vec::new();
    let mut next_texture_id = 300;

    let _ = settle(&mut screen, &mut next_texture_id, || build_modal_with_text_input(&state, &text_value));

    let input_path = KeyPath::of(&[Segment::Place(0), Segment::Place(1), Segment::Place(1), Segment::Place(0)]);
    screen.focus(&input_path);
    let _ = settle(&mut screen, &mut next_texture_id, || build_modal_with_text_input(&state, &text_value));
    assert_eq!(screen.table().focus(), &Focus::On(input_path));

    let keys_entry = screen.inspect(&InspectScreen { focus_path: None, include_non_interactive: true }).node_count;
    assert!(keys_entry > 0);

    let send_key_and_text = |screen: &mut Screen,
                             code: &'static str,
                             key: &'static str,
                             typed: Option<&'static str>,
                             text_value: &mut String,
                             actions: &mut Vec<LightboxAction>,
                             state: &mut LightboxState| {
        let (_, key_steps) = screen.sandbox_input(
            SandboxInput { action: SandboxAction::Key { code: Str::from_static(code), key: Str::from_static(key) } },
            &[],
            synthetic_hearer(),
            Time::ZERO,
        );
        let mut all_steps = key_steps;
        if let Some(chars) = typed {
            let (_, text_steps) = screen.sandbox_input(
                SandboxInput { action: SandboxAction::TypeText { text: Str::from_static(chars) } },
                &[],
                synthetic_hearer(),
                Time::ZERO,
            );
            all_steps.extend(text_steps);
        }
        for heard in all_steps {
            for erased in heard.raised {
                let Ok(raised) = erased.typed::<TestEvent>() else {
                    continue;
                };
                match raised {
                    Raised::Text(TestEvent::InputChanged, updated) => {
                        *text_value = updated;
                    }
                    other => {
                        if let Ok(action) = LightboxAction::handed(other) {
                            actions.push(action);
                            state.apply(action);
                        }
                    }
                }
            }
        }
    };

    // Press ArrowLeft, ArrowRight, and type 0, 1, +, - while TextInput inside the modal holds focus.
    for (code, key, typed) in [
        ("ArrowLeft", "ArrowLeft", None),
        ("ArrowRight", "ArrowRight", None),
        ("Digit0", "0", Some("0")),
        ("Digit1", "1", Some("1")),
        ("Equal", "+", Some("+")),
        ("Minus", "-", Some("-")),
    ] {
        send_key_and_text(&mut screen, code, key, typed, &mut text_value, &mut lightbox_actions, &mut state);
        let _ = settle(&mut screen, &mut next_texture_id, || build_modal_with_text_input(&state, &text_value));
    }

    assert!(
        lightbox_actions.is_empty(),
        "focused TextInput must keep 0/1/+/-/ArrowLeft/ArrowRight without firing LightboxLayer shortcuts: {lightbox_actions:?}",
    );
    assert_eq!(state.active_index, 1, "active_index must remain unchanged while typing");
    assert!((state.zoom - 1.0).abs() < 1.0e-5, "zoom must remain unchanged while typing");
    assert_eq!(state.fit_mode, LightboxFitMode::Fit, "fit_mode must remain unchanged while typing");
    assert!(
        text_value.contains("01+-"),
        "focused TextInput must receive typed 0, 1, +, - characters, got `{text_value}`",
    );

    // Also verify a non-typing KeyDown on a modal shortcut key (empty key string) still yields to typing focus.
    let (raw_applied, _) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::Key { code: Str::from_static("NumpadAdd"), key: Str::empty() } },
        &[],
        synthetic_hearer(),
        Time::ZERO,
    );
    assert_eq!(
        raw_applied.raised_events, 0,
        "modal_key must not fire shortcuts while a Hears::Typing widget holds focus even on non-printable KeyDown",
    );

    // Escape must still dismiss the open modal via focus_key.
    send_key_and_text(&mut screen, "Escape", "Escape", None, &mut text_value, &mut lightbox_actions, &mut state);
    assert!(!state.is_open(), "Escape must still dismiss modal while TextInput is focused");
    assert_eq!(lightbox_actions.last().copied(), Some(LightboxAction::Closed));
}

#[test]
fn wheel_at_zoom_limit_does_not_fall_through_to_stacked_scroll_in_sandbox() {
    // Catches UiSandbox apply_wheel_at falling through to a stacked Scroll behind LightboxCanvas when the canvas is
    // already at LIGHTBOX_MAX_ZOOM or LIGHTBOX_MIN_ZOOM and consumes the wheel without raising ZoomChanged.
    let mut screen = make_screen(800, 600);
    let mut next_texture_id = 400;
    let pixels = solid_pixels(640, 480, 120, 140, 180);

    // Build a tall Scroll stacked directly underneath a LightboxCanvas already at LIGHTBOX_MAX_ZOOM (no modal backdrop
    // between them, isolating apply_wheel_at's consumption check).
    let build_stacked = |zoom: f32| {
        let tall_rows: Vec<Node> = (0..24)
            .map(|row| {
                Node::new(
                    Segment::Place(row),
                    Column,
                    Style { width: Length::Share(1.0), height: Length::Pixels(60.0), ..Style::default() },
                    Vec::new(),
                )
            })
            .collect();
        let scroll = Node::new(
            Segment::Place(0),
            Scroll::down(),
            Style { width: Length::Share(1.0), height: Length::Share(1.0), ..Style::default() },
            tall_rows,
        );
        let canvas = Node::new(
            Segment::Place(1),
            LightboxCanvas {
                pixels: pixels.clone(),
                zoom,
                pan: Vec2::ZERO,
                fit_mode: LightboxFitMode::Fit,
                action: Raises::Event(TestEvent::Lightbox),
            },
            Style { width: Length::Share(1.0), height: Length::Share(1.0), ..Style::default() },
            Vec::new(),
        );

        Tree::new(Node::new(
            Segment::Place(0),
            Stack,
            Style { width: Length::Share(1.0), height: Length::Share(1.0), ..Style::default() },
            vec![scroll, canvas],
        ))
    };

    let scroll_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let _ = settle(&mut screen, &mut next_texture_id, || build_stacked(LIGHTBOX_MAX_ZOOM));
    assert_eq!(scroll_offset_pixels(&screen, &scroll_path), 0.0);

    // Wheel up (zoom in) while already at LIGHTBOX_MAX_ZOOM: canvas consumes without raising, Scroll must stay at 0.
    let (applied_max, steps_max) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::WheelAt { at: Vec2::new(400.0, 300.0), delta: Vec2::new(0.0, -80.0) } },
        &[],
        synthetic_hearer(),
        Time::ZERO,
    );
    assert_eq!(applied_max.raised_events, 0, "at max zoom, zooming in raises no ZoomChanged");
    assert!(steps_max.iter().any(Heard::wheel_consumed), "canvas must mark wheel as consumed");
    assert_eq!(
        scroll_offset_pixels(&screen, &scroll_path),
        0.0,
        "wheeling at max zoom over LightboxCanvas must NOT fall through to Scroll behind it",
    );

    // Wheel down (zoom out) while already at LIGHTBOX_MIN_ZOOM: canvas consumes without raising, Scroll must stay at 0.
    let _ = settle(&mut screen, &mut next_texture_id, || build_stacked(LIGHTBOX_MIN_ZOOM));
    let (applied_min, steps_min) = screen.sandbox_input(
        SandboxInput { action: SandboxAction::WheelAt { at: Vec2::new(400.0, 300.0), delta: Vec2::new(0.0, 120.0) } },
        &[],
        synthetic_hearer(),
        Time::ZERO,
    );
    assert_eq!(applied_min.raised_events, 0, "at min zoom, zooming out raises no ZoomChanged");
    assert!(steps_min.iter().any(Heard::wheel_consumed), "canvas must mark wheel as consumed at min zoom");
    assert_eq!(
        scroll_offset_pixels(&screen, &scroll_path),
        0.0,
        "wheeling down at min zoom over LightboxCanvas must NOT scroll Scroll behind it",
    );
}

#[test]
fn close_releases_retained_pixels_deck_and_resets_active_index() {
    // Catches `LightboxState::close()` pinning decoded RGBA `Pixels` decks in actor state after closing.
    let mut state = LightboxState::default();
    state.open_at(multi_round_items(), 2);
    assert!(state.is_open());
    assert_eq!(state.len(), 3);
    assert_eq!(state.active_index, 2);

    state.close();
    assert!(!state.is_open());
    assert!(state.is_empty(), "closing lightbox must drop retained items");
    assert_eq!(state.items.capacity(), 0, "closing lightbox must release backing vector capacity");
    assert_eq!(state.active_index, 0);
    assert!(state.active_item().is_none());
    assert_eq!(state.counter_label().as_str(), "0 / 0");

    state.open_at(multi_round_items(), 1);
    state.apply(LightboxAction::Closed);
    assert!(state.is_empty(), "LightboxAction::Closed must also drop retained items");
    assert_eq!(state.active_index, 0);
}

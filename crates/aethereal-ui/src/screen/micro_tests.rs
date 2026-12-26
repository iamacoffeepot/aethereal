//! Deterministic unit tests and `--profile fast` stress benchmarks for built-in UI micro-interactions (ADR-0074):
//! `Toggle` spring thumb/track interpolation, `Slider` hover/drag knob & halo growth, `Tabs` active indicator glide,
//! `TextInput` hold-gated `Cycle` caret blink, `Popup` & `Tooltip` enter/exit motion (instant hit & focus drop with
//! ephemeral 90 ms visual fade), and `Svg` angle transitions.

use super::input::tests::{Ev, key_down, keys, over, point, press, release};
use super::keys::Role;
use super::orders::Order;
use super::program::{Made, Program};
use super::tests::{answered, id, mono, screen};
use super::*;
use crate::draw::{Content, FILL_BYTES, MARK_BYTES, RECORD_BYTES};
use crate::style::{Border, Easing, Length, MotionPolicy, Style, Transition, rgb};
use crate::svg::SvgSource;
use crate::table::Focus;
use crate::tree::{KeyPath, Node, Segment, Tree};
use crate::widget::Side;
use crate::widgets::{Button, Column, Popup, Row, Slider, Stack, Svg, Tab, Tabs, Text, TextInput, Toggle, Tooltip};
use aethereal_actor::{Answered, Time};
use aethereal_data::Str;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Entry;
use aethereal_render::frame::Frame;
use aethereal_render::mark::{MarkMade, Marked};
use aethereal_render::pass::Interface;
use aethereal_render::text::{Colour, Face, Font};
use aethereal_window::{KeyEvent, PointerEvent};
use core::f32::consts::FRAC_PI_2;

fn millis(duration_millis: u64) -> Time {
    Time::from_nanos(duration_millis * 1_000_000)
}

fn screen_with_mono() -> Screen {
    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Mono), mono(), Vec::new());

    screen
}

fn read_quad_record(screen: &Screen, path: &KeyPath, record_index: usize) -> Option<(Rect2, Colour)> {
    let layer = screen.layers.iter().find(|layer| layer.key().path == *path)?;
    let Content::Quads { binding, records } = layer.content() else {
        return None;
    };
    let stride = binding.record_bytes() as usize;
    let base = record_index * stride;
    if records.len() < base + stride {
        return None;
    }
    let read_f32 = |offset: usize| -> f32 {
        let bytes: [u8; 4] = records[base + offset..base + offset + 4].try_into().unwrap_or([0; 4]);
        f32::from_le_bytes(bytes)
    };
    let rect = Rect2 { min: Vec2::new(read_f32(0), read_f32(4)), max: Vec2::new(read_f32(8), read_f32(12)) };
    let colour_offset = if stride == FILL_BYTES as usize {
        16
    } else if stride == RECORD_BYTES as usize {
        32
    } else {
        return None;
    };
    let colour = Colour {
        red: read_f32(colour_offset),
        green: read_f32(colour_offset + 4),
        blue: read_f32(colour_offset + 8),
        alpha: read_f32(colour_offset + 12),
    };

    Some((rect, colour))
}

fn quad_record_count(screen: &Screen, path: &KeyPath) -> usize {
    let Some(layer) = screen.layers.iter().find(|layer| layer.key().path == *path) else {
        return 0;
    };
    let Content::Quads { binding, records } = layer.content() else {
        return 0;
    };
    let stride = binding.record_bytes() as usize;
    if stride == 0 {
        return 0;
    }

    records.len() / stride
}

fn read_mark_angle(screen: &Screen, path: &KeyPath) -> Option<f32> {
    let layer = screen.layers.iter().find(|layer| layer.key().path == *path)?;
    let Content::Quads { binding, records } = layer.content() else {
        return None;
    };
    if binding.record_bytes() != MARK_BYTES || records.len() < MARK_BYTES as usize {
        return None;
    }
    let bytes: [u8; 4] = records[64..68].try_into().ok()?;

    Some(f32::from_le_bytes(bytes))
}

fn last_quad_colour(screen: &Screen, path: &KeyPath) -> Option<Colour> {
    let layer = screen
        .layers
        .iter()
        .rev()
        .find(|layer| layer.key().path == *path && matches!(layer.content(), Content::Quads { .. }))?;
    let Content::Quads { binding, records } = layer.content() else {
        return None;
    };
    let stride = binding.record_bytes() as usize;
    if stride == 0 || records.len() < stride {
        return None;
    }
    let base = records.len() - stride;
    let read_f32 = |offset: usize| -> f32 {
        let bytes: [u8; 4] = records[base + offset..base + offset + 4].try_into().unwrap_or([0; 4]);
        f32::from_le_bytes(bytes)
    };
    let colour_offset = if stride == FILL_BYTES as usize {
        16
    } else {
        32
    };

    Some(Colour {
        red: read_f32(colour_offset),
        green: read_f32(colour_offset + 4),
        blue: read_f32(colour_offset + 8),
        alpha: read_f32(colour_offset + 12),
    })
}

#[test]
fn toggle_springs_thumb_and_track_colour_on_targeted_fast_path() {
    // Catches Toggle snapping instantaneously on flip, flashing on mount, overshooting its track bounds, failing to
    // settle to exact endpoints, or falling off the targeted O(dirty) repaint fast path.
    let mut screen = screen_with_mono();
    let toggle_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let style = Style { font_size: 16.0, colour: rgb(80, 200, 140), ..Style::default() };
    let build = |on: bool| {
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style::default(),
            vec![Node::new(Segment::Place(0), Toggle::new(on, Ev::Flipped), style.clone(), Vec::new())],
        ))
    };

    let mount = screen.prepare_at(build(false), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);
    assert!(!screen.has_active_animations(), "initial Toggle mount must seed at target with zero flash");

    let (track_off, track_off_colour) = read_quad_record(&screen, &toggle_path, 0).expect("toggle track off");
    let (knob_off, _) = read_quad_record(&screen, &toggle_path, 1).expect("toggle knob off");
    let initial_layouts = screen.layout_runs();

    let flip = screen.prepare_at(build(true), &[], millis(10));
    let _ = answered(&mut screen, &flip.orders, false);
    assert!(screen.has_active_animations(), "flipping Toggle must start snappy spring track");

    let targeted_before = screen.targeted_animation_repaints();
    let mid = screen.advance_time_millis(48);
    assert_eq!(mid.outcome, Outcome::Laid);
    assert_eq!(screen.layout_runs(), initial_layouts, "Toggle animation must never run Taffy");
    assert_eq!(screen.targeted_animation_repaints(), targeted_before + 1, "Toggle tick must hit targeted fast path");

    let (_, track_mid_colour) = read_quad_record(&screen, &toggle_path, 0).expect("toggle track mid");
    let (knob_mid, _) = read_quad_record(&screen, &toggle_path, 1).expect("toggle knob mid");
    let expected_on_x = track_off.max.x - 2.0 - knob_off.width();
    assert!(
        knob_mid.min.x > knob_off.min.x + 0.5 && knob_mid.min.x < expected_on_x - 0.5,
        "mid-flight knob X must interpolate smoothly between off ({}) and on ({}), got {}",
        knob_off.min.x,
        expected_on_x,
        knob_mid.min.x
    );
    assert!(
        track_mid_colour.alpha > track_off_colour.alpha + 0.05 && track_mid_colour.alpha < style.colour.alpha - 0.05,
        "mid-flight track alpha must crossfade smoothly, got {}",
        track_mid_colour.alpha
    );

    for _ in 0..24 {
        let step = screen.advance_time_millis(16);
        if step.outcome == Outcome::Unchanged {
            break;
        }
    }
    assert!(!screen.has_active_animations(), "Toggle spring must settle completely");
    let (_, track_on_colour) = read_quad_record(&screen, &toggle_path, 0).expect("toggle track on");
    let (knob_on, _) = read_quad_record(&screen, &toggle_path, 1).expect("toggle knob on");
    assert!((knob_on.min.x - expected_on_x).abs() < 1e-3, "settled knob X must match exact on coordinate");
    assert!((track_on_colour.alpha - style.colour.alpha).abs() < 1e-3, "settled track alpha must match style colour");
    assert_eq!(screen.advance_time_millis(16).outcome, Outcome::Unchanged, "settled Toggle must idle at zero cost");
}

#[test]
fn slider_hover_and_drag_smoothly_grow_knob_and_halo_on_targeted_fast_path() {
    // Catches Slider snapping knob radius on hover/leave, failing to emit a smooth hover halo, running Taffy during
    // hover growth, or falling off the targeted O(dirty) repaint fast path.
    let mut screen = screen_with_mono();
    let slider_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let style = Style { width: Length::Pixels(120.0), font_size: 12.0, colour: rgb(100, 180, 220), ..Style::default() };
    let build = || {
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style::default(),
            vec![Node::new(Segment::Place(0), Slider::new(0.5, 0.0, 1.0, 0.1, Ev::Slid), style.clone(), Vec::new())],
        ))
    };

    let mount = screen.prepare_at(build(), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);
    assert!(!screen.has_active_animations());
    let (rest_knob, _) = read_quad_record(&screen, &slider_path, 2).expect("slider rest knob");
    assert_eq!(quad_record_count(&screen, &slider_path), 3, "rest slider emits track + filled + knob");

    let hit_entry = screen.hit_entry(&slider_path).expect("slider hit entry");
    let _ = point(&mut screen, hit_entry, PointerEvent::PointerEntered);
    let hover_start = screen.prepare_at(build(), &[], millis(20));
    let _ = answered(&mut screen, &hover_start.orders, false);
    assert!(screen.has_active_animations(), "hovering Slider must animate knob growth");

    let layouts_before = screen.layout_runs();
    let targeted_before = screen.targeted_animation_repaints();
    let mid = screen.advance_time_millis(48);
    assert_eq!(mid.outcome, Outcome::Laid);
    assert_eq!(screen.layout_runs(), layouts_before, "Slider knob growth must not trigger Taffy reflow");
    assert_eq!(screen.targeted_animation_repaints(), targeted_before + 1, "Slider growth must hit targeted fast path");
    assert_eq!(quad_record_count(&screen, &slider_path), 4, "hovered slider emits halo quad behind knob");

    let (mid_halo, mid_halo_colour) = read_quad_record(&screen, &slider_path, 2).expect("slider mid halo");
    let (mid_knob, _) = read_quad_record(&screen, &slider_path, 3).expect("slider mid knob");
    let expected_hovered_side = rest_knob.width() + 4.0;
    assert!(
        mid_knob.width() > rest_knob.width() + 0.5 && mid_knob.width() < expected_hovered_side - 0.1,
        "mid-flight slider knob width must interpolate smoothly, got {}",
        mid_knob.width()
    );
    assert!(mid_halo.width() > mid_knob.width() && mid_halo_colour.alpha > 0.0);

    for _ in 0..10 {
        if screen.advance_time_millis(16).outcome == Outcome::Unchanged {
            break;
        }
    }
    assert!(!screen.has_active_animations(), "Slider hover growth must settle after 110 ms");
    let (settled_knob, _) = read_quad_record(&screen, &slider_path, 3).expect("slider settled knob");
    assert!((settled_knob.width() - expected_hovered_side).abs() < 1e-3);

    // Leaving shrinks smoothly back to rest on the targeted fast path and drops the halo on settle.
    let _ = point(&mut screen, hit_entry, PointerEvent::PointerLeft);
    let leave_start = screen.prepare_at(build(), &[], millis(250));
    let _ = answered(&mut screen, &leave_start.orders, false);
    assert!(screen.has_active_animations());
    let targeted_leave_before = screen.targeted_animation_repaints();
    for _ in 0..10 {
        if screen.advance_time_millis(16).outcome == Outcome::Unchanged {
            break;
        }
    }
    assert!(screen.targeted_animation_repaints() > targeted_leave_before, "Slider shrink must hit targeted fast path");
    assert!(!screen.has_active_animations());
    assert_eq!(quad_record_count(&screen, &slider_path), 3, "settled rest slider drops halo quad");
    let (back_knob, _) = read_quad_record(&screen, &slider_path, 2).expect("slider back at rest");
    assert!((back_knob.width() - rest_knob.width()).abs() < 1e-3);
}

#[test]
fn tabs_spring_glides_indicator_x_and_width_without_mount_flash_on_targeted_fast_path() {
    // Catches Tabs flashing its indicator from 0 on mount, snapping abruptly on tab switch, failing to interpolate
    // unequal tab widths, or shifting draw layer order off the targeted O(dirty) fast path.
    let mut screen = screen_with_mono();
    let tabs_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let style = Style { font: Font::Mono, font_size: 12.0, colour: rgb(110, 210, 170), ..Style::default() };
    let titles = vec![Str::from_static("One"), Str::from_static("Second Tab")];
    let build = |selected: u32| {
        let panel = Node::new(
            Segment::Place(selected),
            Tab { title: titles[selected as usize].clone() },
            Style::default(),
            Vec::new(),
        );
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style::default(),
            vec![Node::new(
                Segment::Place(0),
                Tabs::new(titles.clone(), selected, Ev::Opened),
                style.clone(),
                vec![panel],
            )],
        ))
    };

    let mount = screen.prepare_at(build(0), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);
    assert!(!screen.has_active_animations(), "Tabs initial mount must seed indicator at tab 0 with zero flash");

    let (tab0_box, _) = read_quad_record(&screen, &tabs_path, 0).expect("tab 0 fill");
    let (tab0_underline, _) = read_quad_record(&screen, &tabs_path, 1).expect("tab 0 underline");
    assert!((tab0_box.min.x - tab0_underline.min.x).abs() < 1e-3);
    assert!((tab0_box.width() - tab0_underline.width()).abs() < 1e-3);

    let switch = screen.prepare_at(build(1), &[], millis(10));
    let _ = answered(&mut screen, &switch.orders, false);
    assert!(screen.has_active_animations(), "switching tab must start spring glide on indicator X and width");

    let layouts_before = screen.layout_runs();
    let targeted_before = screen.targeted_animation_repaints();
    let mid = screen.advance_time_millis(48);
    assert_eq!(mid.outcome, Outcome::Laid);
    assert_eq!(screen.layout_runs(), layouts_before, "Tabs indicator glide must not run Taffy");
    assert_eq!(
        screen.targeted_animation_repaints(),
        targeted_before + 1,
        "Tabs indicator glide must hit targeted path"
    );

    let (mid_underline, _) = read_quad_record(&screen, &tabs_path, 1).expect("tab mid underline");
    assert!(
        mid_underline.min.x > tab0_underline.min.x + 1.0 && mid_underline.width() > tab0_underline.width() + 1.0,
        "mid-flight indicator must glide both X ({} -> {}) and width ({} -> {})",
        tab0_underline.min.x,
        mid_underline.min.x,
        tab0_underline.width(),
        mid_underline.width()
    );

    for _ in 0..24 {
        if screen.advance_time_millis(16).outcome == Outcome::Unchanged {
            break;
        }
    }
    assert!(!screen.has_active_animations(), "Tabs spring indicator must settle cleanly");
    let (tab1_underline, _) = read_quad_record(&screen, &tabs_path, 1).expect("tab 1 settled underline");
    assert!(tab1_underline.min.x > mid_underline.min.x, "settled tab 1 X must sit past mid-flight X");
    assert!(tab1_underline.width() > mid_underline.width(), "settled tab 1 width must exceed mid-flight width");
    assert_eq!(screen.advance_time_millis(16).outcome, Outcome::Unchanged);
}

#[test]
fn text_input_blinks_caret_after_hold_resets_on_input_and_emits_zero_unfocused_ticks() {
    // Catches unfocused TextInput leaking idle animation ticks, focused caret blinking immediately during typing
    // (skipping the 450 ms solid hold), failing to blink off/on on its 1060 ms Cycle on the targeted fast path, or
    // blinking under MotionPolicy::Instant / Reduced.
    let mut screen = screen_with_mono();
    let input_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let style = Style {
        width: Length::Pixels(160.0),
        font: Font::Mono,
        font_size: 13.0,
        colour: Colour::WHITE,
        ..Style::default()
    };
    let build = |text: &str| {
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style::default(),
            vec![Node::new(Segment::Place(0), TextInput::new(text, Ev::Changed), style.clone(), Vec::new())],
        ))
    };

    // Unfocused: zero active animations and zero idle work.
    let mount = screen.prepare_at(build("hello"), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);
    assert!(!screen.has_active_animations(), "unfocused TextInput must register zero active animations");
    assert_eq!(screen.advance_time_millis(500).outcome, Outcome::Unchanged, "unfocused TextInput must emit 0 ticks");

    // Focus: solid for first 450 ms, then blinks off [450..980ms) and back on [980..1510ms) on targeted fast path.
    screen.focus(&input_path);
    let focused = screen.prepare_at(build("hello"), &[], millis(1000));
    let _ = answered(&mut screen, &focused.orders, false);
    assert!(screen.has_active_animations(), "focused TextInput under Full must run caret blink cycle");
    assert!((last_quad_colour(&screen, &input_path).expect("caret at focus").alpha - 1.0).abs() < 1e-4);

    let targeted_before = screen.targeted_animation_repaints();
    let layouts_before = screen.layout_runs();

    let hold = screen.advance_time_millis(300);
    assert_eq!(hold.outcome, Outcome::Laid);
    assert_eq!(screen.layout_runs(), layouts_before);
    assert_eq!(screen.targeted_animation_repaints(), targeted_before + 1, "caret blink tick must hit targeted path");
    assert!(
        (last_quad_colour(&screen, &input_path).expect("caret during hold").alpha - 1.0).abs() < 1e-4,
        "caret must remain solid during 450 ms hold window"
    );

    let blink_off = screen.advance_time_millis(200);
    assert_eq!(blink_off.outcome, Outcome::Laid);
    assert_eq!(screen.targeted_animation_repaints(), targeted_before + 2);
    assert!(
        last_quad_colour(&screen, &input_path).expect("caret off").alpha < 1e-4,
        "caret must blink off after 450 ms idle (at +500 ms)"
    );

    let blink_on = screen.advance_time_millis(530);
    assert_eq!(blink_on.outcome, Outcome::Laid);
    assert_eq!(screen.targeted_animation_repaints(), targeted_before + 3);
    assert!(
        (last_quad_colour(&screen, &input_path).expect("caret back on").alpha - 1.0).abs() < 1e-4,
        "caret must blink back on in second half of 1060 ms cycle"
    );

    // Advance into off phase again, then type a character: caret must immediately reset to solid for another 450 ms.
    let _ = screen.advance_time_millis(530);
    assert!(last_quad_colour(&screen, &input_path).expect("caret off again").alpha < 1e-4);
    let typing_entry = keys(&screen, Role::Screen);
    let _ = screen.keyed(
        aethereal_window::Keyed {
            window: id(0),
            entry: typing_entry,
            event: KeyEvent::Text { text: Str::from_static("!") },
        },
        &[],
    );
    let after_type = screen.prepare_at(build("hello!"), &[], millis(2600));
    let _ = answered(&mut screen, &after_type.orders, false);
    assert!(
        (last_quad_colour(&screen, &input_path).expect("caret solid on keystroke").alpha - 1.0).abs() < 1e-4,
        "typing must immediately reset caret to solid"
    );
    let _ = screen.advance_time_millis(300);
    assert!(
        (last_quad_colour(&screen, &input_path).expect("caret still solid within 450 ms of keystroke").alpha - 1.0)
            .abs()
            < 1e-4
    );

    // MotionPolicy::Reduced and Instant keep caret static solid with zero active animations.
    screen.set_motion_policy(MotionPolicy::Reduced);
    let reduced = screen.prepare_at(build("hello!"), &[], millis(3500));
    let _ = answered(&mut screen, &reduced.orders, false);
    assert!(!screen.has_active_animations(), "Reduced policy must disable caret blink ticks");
    assert!((last_quad_colour(&screen, &input_path).expect("caret solid under Reduced").alpha - 1.0).abs() < 1e-4);
    assert_eq!(screen.advance_time_millis(600).outcome, Outcome::Unchanged);

    screen.set_motion_policy(MotionPolicy::Instant);
    let instant = screen.prepare_at(build("hello!"), &[], millis(4200));
    let _ = answered(&mut screen, &instant.orders, false);
    assert!(!screen.has_active_animations(), "Instant policy must disable caret blink ticks");
    assert!((last_quad_colour(&screen, &input_path).expect("caret solid under Instant").alpha - 1.0).abs() < 1e-4);

    // Blur under Full stops cycling completely.
    screen.set_motion_policy(MotionPolicy::Full);
    let resumed = screen.prepare_at(build("hello!"), &[], millis(4300));
    let _ = answered(&mut screen, &resumed.orders, false);
    assert!(screen.has_active_animations());

    let focus_keys = keys(&screen, Role::Screen);
    let _ = key_down(&mut screen, focus_keys, "Escape", "Escape");
    let blurred = screen.prepare_at(build("hello!"), &[], millis(4320));
    let _ = answered(&mut screen, &blurred.orders, false);
    assert_eq!(*screen.table().focus(), Focus::Nowhere);
    assert!(!screen.has_active_animations(), "blurring TextInput must stop caret blink cycle immediately");
    assert_eq!(screen.advance_time_millis(500).outcome, Outcome::Unchanged);
}

#[test]
fn popup_enter_fades_and_slides_under_full_fades_only_under_reduced_and_snaps_under_instant() {
    // Catches Popup enter missing its 110 ms EaseOutCubic opacity fade or 4 px directional Entry::Shift slide under
    // Full, failing to collapse spatial slide under Reduced, or animating under Instant.
    let popup_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let content_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Place(1)]);
    let box_style = |width: f32, height: f32, colour: Colour| Style {
        width: Length::Pixels(width),
        height: Length::Pixels(height),
        background: colour,
        ..Style::default()
    };
    let build = || {
        let anchor = Node::new(Segment::Place(0), Stack, box_style(50.0, 20.0, rgb(60, 70, 90)), Vec::new());
        let content = Node::new(Segment::Place(1), Stack, box_style(80.0, 30.0, rgb(200, 140, 80)), Vec::new());
        let popup =
            Node::new(Segment::Place(0), Popup::new().side(Side::Below), Style::default(), vec![anchor, content]);
        Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![popup]))
    };

    // 1. MotionPolicy::Full: opacity 0 -> 1 AND 4 px directional slide (below -> starts at y = -4 px).
    let mut full = screen_with_mono();
    let mount = full.prepare_at(build(), &[], millis(0));
    let _ = answered(&mut full, &mount.orders, false);
    let anchor_hit = full.hit_entry(&popup_path).expect("popup anchor hit");
    let _ = press(&mut full, anchor_hit, 10.0, 10.0);
    let _ = release(&mut full, anchor_hit, 10.0, 10.0, over(anchor_hit, 10.0, 10.0));

    let opened = full.prepare_at(build(), &[], millis(10));
    let _ = answered(&mut full, &opened.orders, false);
    assert!(full.popup_open(&popup_path));
    assert!(full.has_active_animations(), "opening Popup under Full must start enter animation");
    let (_, initial_colour) = read_quad_record(&full, &content_path, 1).expect("popup content at open");
    assert!(
        initial_colour.alpha < 0.05,
        "frame 0 of popup enter must start near opacity 0, got {}",
        initial_colour.alpha
    );
    let initial_shift = full.listed.iter().find_map(|entry| match entry {
        Entry::Shift { origin, .. } => Some(*origin),
        _ => None,
    });
    assert_eq!(initial_shift, Some(Vec2::new(0.0, -4.0)), "Side::Below popup must start 4 px above resting position");

    let mid = full.advance_time_millis(55);
    let _ = answered(&mut full, &mid.orders, false);
    let (_, mid_colour) = read_quad_record(&full, &content_path, 1).expect("popup content mid-enter");
    assert!(
        mid_colour.alpha > 0.5 && mid_colour.alpha < 0.99,
        "mid-enter popup alpha must ease between 0 and 1, got {}",
        mid_colour.alpha
    );

    let done = full.advance_time_millis(60);
    let _ = answered(&mut full, &done.orders, false);
    let (_, settled_colour) = read_quad_record(&full, &content_path, 1).expect("popup content settled");
    assert!((settled_colour.alpha - 1.0).abs() < 1e-3, "settled popup alpha must be 1.0");
    assert!(!full.has_active_animations(), "settled popup enter must stop animating");
    assert!(
        !full.listed.iter().any(|entry| matches!(entry, Entry::Shift { .. })),
        "settled popup must drop temporary enter Shift"
    );

    // 2. MotionPolicy::Reduced: opacity fade only (zero Entry::Shift spatial slide).
    let mut reduced = screen_with_mono();
    reduced.set_motion_policy(MotionPolicy::Reduced);
    let mount_r = reduced.prepare_at(build(), &[], millis(0));
    let _ = answered(&mut reduced, &mount_r.orders, false);
    let anchor_hit_r = reduced.hit_entry(&popup_path).expect("reduced popup hit");
    let _ = press(&mut reduced, anchor_hit_r, 10.0, 10.0);
    let _ = release(&mut reduced, anchor_hit_r, 10.0, 10.0, over(anchor_hit_r, 10.0, 10.0));
    let opened_r = reduced.prepare_at(build(), &[], millis(10));
    let _ = answered(&mut reduced, &opened_r.orders, false);
    assert!(reduced.has_active_animations(), "Reduced policy keeps opacity enter fade");
    let (_, initial_r) = read_quad_record(&reduced, &content_path, 1).expect("reduced popup at open");
    assert!(initial_r.alpha < 0.05);
    assert!(
        !reduced.listed.iter().any(|entry| matches!(entry, Entry::Shift { .. })),
        "Reduced policy must suppress 4 px spatial slide"
    );

    // 3. MotionPolicy::Instant: immediate opacity 1.0, zero shift, zero active tracks.
    let mut instant = screen_with_mono();
    instant.set_motion_policy(MotionPolicy::Instant);
    let mount_i = instant.prepare_at(build(), &[], millis(0));
    let _ = answered(&mut instant, &mount_i.orders, false);
    let anchor_hit_i = instant.hit_entry(&popup_path).expect("instant popup hit");
    let _ = press(&mut instant, anchor_hit_i, 10.0, 10.0);
    let _ = release(&mut instant, anchor_hit_i, 10.0, 10.0, over(anchor_hit_i, 10.0, 10.0));
    let opened_i = instant.prepare_at(build(), &[], millis(10));
    let _ = answered(&mut instant, &opened_i.orders, false);
    assert!(!instant.has_active_animations(), "Instant policy must mount popup with zero animation");
    let (_, initial_i) = read_quad_record(&instant, &content_path, 1).expect("instant popup at open");
    assert!((initial_i.alpha - 1.0).abs() < 1e-4);
    assert!(!instant.listed.iter().any(|entry| matches!(entry, Entry::Shift { .. })));
}

fn build_exit_fixture_tree() -> Tree {
    let scrim = Colour { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.5 };
    let anchor = Node::new(
        Segment::Place(0),
        Stack,
        Style {
            width: Length::Pixels(40.0),
            height: Length::Pixels(20.0),
            background: rgb(50, 60, 80),
            ..Style::default()
        },
        Vec::new(),
    );
    let modal_btn = Node::new(
        Segment::Place(0),
        Button::new(Ev::Click(1)),
        Style {
            width: Length::Pixels(60.0),
            height: Length::Pixels(24.0),
            background: rgb(180, 90, 70),
            ..Style::default()
        },
        Vec::new(),
    );
    let modal_panel = Node::new(
        Segment::Place(1),
        Column,
        Style {
            width: Length::Pixels(100.0),
            height: Length::Pixels(50.0),
            background: rgb(40, 45, 55),
            ..Style::default()
        },
        vec![modal_btn],
    );
    let modal = Node::new(
        Segment::Place(0),
        Popup::new().side(Side::Center).modal().scrim(scrim),
        Style::default(),
        vec![anchor, modal_panel],
    );
    let beneath = Node::new(
        Segment::Place(1),
        Button::new(Ev::Click(2)),
        Style {
            width: Length::Pixels(80.0),
            height: Length::Pixels(24.0),
            background: rgb(60, 120, 80),
            ..Style::default()
        },
        Vec::new(),
    );
    let tip_anchor = Node::new(
        Segment::Place(0),
        Button::new(Ev::Click(3)),
        Style {
            width: Length::Pixels(40.0),
            height: Length::Pixels(20.0),
            background: rgb(70, 70, 90),
            ..Style::default()
        },
        Vec::new(),
    );
    let tip_box = Node::new(
        Segment::Place(1),
        Stack,
        Style {
            width: Length::Pixels(70.0),
            height: Length::Pixels(20.0),
            background: rgb(220, 200, 100),
            ..Style::default()
        },
        Vec::new(),
    );
    let tooltip =
        Node::new(Segment::Place(2), Tooltip::new().side(Side::Below), Style::default(), vec![tip_anchor, tip_box]);

    Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![modal, beneath, tooltip]))
}

#[test]
fn popup_exit_drops_hits_and_focus_immediately_while_fading_visually_over_90_millis() {
    // Catches closing a modal Popup leaving stale pointer hits / backdrop / focus trap blocking clicks during its
    // 90 ms exit fade, failing to fade visually from 1 -> 0, or leaking exit layers after 90 ms.
    let popup_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let popup_btn_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Place(1), Segment::Place(0)]);
    let beneath_btn_path = KeyPath::of(&[Segment::Place(0), Segment::Place(1)]);

    let mut screen = screen_with_mono();
    let mount = screen.prepare_at(build_exit_fixture_tree(), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);

    let anchor_hit = screen.hit_entry(&popup_path).expect("modal anchor hit");
    let _ = press(&mut screen, anchor_hit, 10.0, 10.0);
    let _ = release(&mut screen, anchor_hit, 10.0, 10.0, over(anchor_hit, 10.0, 10.0));
    let open_modal = screen.prepare_at(build_exit_fixture_tree(), &[], millis(10));
    let _ = answered(&mut screen, &open_modal.orders, false);
    for _ in 0..10 {
        let step = screen.advance_time_millis(16);
        let _ = answered(&mut screen, &step.orders, false);
        if !screen.has_active_animations() {
            break;
        }
    }
    assert!(screen.popup_open(&popup_path));
    assert!(screen.hit_entry(&popup_btn_path).is_some(), "open modal button must have hit entry");
    assert!(screen.listing.iter().any(|item| matches!(item, Listed::Backdrop(_))));

    let screen_keys = keys(&screen, Role::Screen);
    let _ = key_down(&mut screen, screen_keys, "Escape", "Escape");
    let close_modal = screen.prepare_at(build_exit_fixture_tree(), &[], millis(200));
    let _ = answered(&mut screen, &close_modal.orders, false);

    assert!(!screen.popup_open(&popup_path), "popup_open must flip false immediately on close");
    assert!(screen.hit_entry(&popup_btn_path).is_none(), "closing modal button hit must drop on frame 0");
    assert!(!screen.listing.iter().any(|item| matches!(item, Listed::Backdrop(_) | Listed::Dismiss)));
    assert!(screen.has_active_animations(), "closing modal under Full must run 90 ms visual exit fade");

    let beneath_hit = screen.hit_entry(&beneath_btn_path).expect("underlying button must be immediately clickable");
    let _ = press(&mut screen, beneath_hit, 10.0, 30.0);
    let clicked = release(&mut screen, beneath_hit, 10.0, 30.0, over(beneath_hit, 10.0, 30.0));
    assert!(!clicked.raised.is_empty(), "clicking underlying button on frame 0 of exit must immediately fire");

    let mid_exit = screen.advance_time_millis(45);
    let _ = answered(&mut screen, &mid_exit.orders, false);
    let (_, mid_btn_colour) = read_quad_record(&screen, &popup_btn_path, 0).expect("fading modal button layer");
    assert!(mid_btn_colour.alpha > 0.05 && mid_btn_colour.alpha < 0.85);

    let done_exit = screen.advance_time_millis(50);
    let _ = answered(&mut screen, &done_exit.orders, false);
    assert!(!screen.has_active_animations(), "popup exit fade must auto-drop at 90 ms");
    assert!(!screen.listing.iter().any(|item| matches!(item, Listed::Draw(key) if key.path == popup_btn_path)));
    assert_eq!(screen.advance_time_millis(16).outcome, Outcome::Unchanged);
}

#[test]
fn tooltip_exit_fades_under_reduced_and_instant_policy_drops_exit_snapshot() {
    // Catches Tooltip failing to capture fresh opacity after Reduced targeted enter fade, or Instant policy leaving an
    // exit snapshot behind on dismiss.
    let popup_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let popup_btn_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Place(1), Segment::Place(0)]);
    let tip_path = KeyPath::of(&[Segment::Place(0), Segment::Place(2)]);
    let tip_anchor_path = KeyPath::of(&[Segment::Place(0), Segment::Place(2), Segment::Place(0)]);
    let tip_box_path = KeyPath::of(&[Segment::Place(0), Segment::Place(2), Segment::Place(1)]);

    let mut screen = screen_with_mono();
    screen.set_motion_policy(MotionPolicy::Reduced);
    let mount = screen.prepare_at(build_exit_fixture_tree(), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);

    let tip_anchor_hit = screen.hit_entry(&tip_anchor_path).expect("tip anchor hit");
    let _ = point(&mut screen, tip_anchor_hit, PointerEvent::PointerEntered);
    let arm = screen.prepare_at(build_exit_fixture_tree(), &[], millis(400));
    let _ = answered(&mut screen, &arm.orders, false);
    let sleep_ctx = arm
        .orders
        .orders()
        .iter()
        .find_map(|order| match order {
            Order::Sleep { context, .. } => Some(context.clone()),
            _ => None,
        })
        .expect("tooltip sleep armed");
    let _ = screen.slept(Answered::Yes(aethereal_actor::Slept), sleep_ctx);
    let tip_open = screen.prepare_at(build_exit_fixture_tree(), &[], millis(900));
    let _ = answered(&mut screen, &tip_open.orders, false);
    for _ in 0..10 {
        let step = screen.advance_time_millis(16);
        let _ = answered(&mut screen, &step.orders, false);
        if !screen.has_active_animations() {
            break;
        }
    }
    assert!(screen.popup_open(&tip_path));

    let tip_anchor_hit = screen.hit_entry(&tip_anchor_path).expect("tip anchor hit 2");
    let _ = point(&mut screen, tip_anchor_hit, PointerEvent::PointerLeft);
    let tip_close = screen.prepare_at(build_exit_fixture_tree(), &[], millis(1200));
    let _ = answered(&mut screen, &tip_close.orders, false);
    assert!(!screen.popup_open(&tip_path));
    assert!(screen.has_active_animations(), "closing Tooltip under Reduced must fade visually over 90 ms");

    let tip_mid = screen.advance_time_millis(45);
    let _ = answered(&mut screen, &tip_mid.orders, false);
    let (_, tip_mid_colour) = read_quad_record(&screen, &tip_box_path, 1).expect("fading tooltip quad");
    assert!(tip_mid_colour.alpha > 0.05 && tip_mid_colour.alpha < 0.85);

    let tip_done = screen.advance_time_millis(50);
    let _ = answered(&mut screen, &tip_done.orders, false);
    assert!(!screen.has_active_animations());
    assert!(!screen.listing.iter().any(|item| matches!(item, Listed::Draw(key) if key.path == tip_box_path)));

    screen.set_motion_policy(MotionPolicy::Instant);
    let anchor_hit_i = screen.hit_entry(&popup_path).expect("modal hit instant");
    let _ = press(&mut screen, anchor_hit_i, 10.0, 10.0);
    let _ = release(&mut screen, anchor_hit_i, 10.0, 10.0, over(anchor_hit_i, 10.0, 10.0));
    let open_i = screen.prepare_at(build_exit_fixture_tree(), &[], millis(1400));
    let _ = answered(&mut screen, &open_i.orders, false);
    let screen_keys_i = keys(&screen, Role::Screen);
    let _ = key_down(&mut screen, screen_keys_i, "Escape", "Escape");
    let close_i = screen.prepare_at(build_exit_fixture_tree(), &[], millis(1450));
    let _ = answered(&mut screen, &close_i.orders, false);
    assert!(!screen.has_active_animations(), "Instant policy must leave zero exit snapshot");
    assert!(!screen.listing.iter().any(|item| matches!(item, Listed::Draw(key) if key.path == popup_btn_path)));
}

#[test]
fn popup_reopen_mid_exit_cancels_fading_snapshot_cleanly() {
    // Catches re-opening a popup during its 90 ms exit fade colliding on DrawKeys or leaving stale exit layers behind.
    let popup_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let content_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Place(1)]);
    let build = || {
        let anchor = Node::new(
            Segment::Place(0),
            Stack,
            Style {
                width: Length::Pixels(40.0),
                height: Length::Pixels(20.0),
                background: rgb(40, 50, 70),
                ..Style::default()
            },
            Vec::new(),
        );
        let content = Node::new(
            Segment::Place(1),
            Stack,
            Style {
                width: Length::Pixels(80.0),
                height: Length::Pixels(30.0),
                background: rgb(140, 180, 90),
                ..Style::default()
            },
            Vec::new(),
        );
        let popup =
            Node::new(Segment::Place(0), Popup::new().side(Side::Below), Style::default(), vec![anchor, content]);
        Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![popup]))
    };

    let mut screen = screen_with_mono();
    let mount = screen.prepare_at(build(), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);

    // Open -> settle -> close -> mid-exit reopen.
    let anchor_hit = screen.hit_entry(&popup_path).expect("anchor hit");
    let _ = press(&mut screen, anchor_hit, 10.0, 10.0);
    let _ = release(&mut screen, anchor_hit, 10.0, 10.0, over(anchor_hit, 10.0, 10.0));
    let open = screen.prepare_at(build(), &[], millis(10));
    let _ = answered(&mut screen, &open.orders, false);
    for _ in 0..10 {
        let step = screen.advance_time_millis(16);
        let _ = answered(&mut screen, &step.orders, false);
    }

    let screen_keys = keys(&screen, Role::Screen);
    let _ = key_down(&mut screen, screen_keys, "Escape", "Escape");
    let close = screen.prepare_at(build(), &[], millis(200));
    let _ = answered(&mut screen, &close.orders, false);
    assert!(screen.has_active_animations(), "exit fade active");

    let _ = screen.advance_time_millis(32);
    let reopen_hit = screen.hit_entry(&popup_path).expect("anchor hit for reopen");
    let _ = press(&mut screen, reopen_hit, 10.0, 10.0);
    let _ = release(&mut screen, reopen_hit, 10.0, 10.0, over(reopen_hit, 10.0, 10.0));
    let reopened = screen.prepare_at(build(), &[], millis(240));
    let _ = answered(&mut screen, &reopened.orders, false);
    assert!(screen.popup_open(&popup_path));
    let draw_count =
        screen.listing.iter().filter(|item| matches!(item, Listed::Draw(key) if key.path == content_path)).count();
    assert_eq!(draw_count, 1, "re-opening mid-exit must never duplicate popup content DrawKeys");
}

#[test]
fn svg_animates_angle_via_style_transition_on_targeted_fast_path() {
    // Catches Svg ignoring style.transition on angle changes or failing to update its MSDF mark angle in place on the
    // targeted fast path.
    let mut screen = screen_with_mono();
    let svg_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let source = SvgSource::new(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect width="24" height="24"/></svg>"#,
    );
    let style = Style {
        width: Length::Pixels(16.0),
        height: Length::Pixels(16.0),
        colour: Colour::WHITE,
        transition: Transition::ease(120, Easing::EaseOutCubic).into(),
        ..Style::default()
    };
    let build = |angle: f32| {
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style::default(),
            vec![Node::new(Segment::Place(0), Svg::new(source.clone()).turned(angle), style.clone(), Vec::new())],
        ))
    };

    let ask = screen.prepare_at(build(0.0), &[], millis(0));
    let mark_ctx = ask
        .orders
        .orders()
        .iter()
        .find_map(|order| match order {
            Order::Mark(context, _) => Some(*context),
            _ => None,
        })
        .expect("Svg mark requested");
    let _ = screen.marked(
        Answered::Yes(Marked::Made(MarkMade {
            texture: id(77),
            view_box: Vec2::new(24.0, 24.0),
            size: Vec2::new(24.0, 24.0),
            width: 32,
            height: 32,
            field_size: 32,
            range: 4.0,
        })),
        mark_ctx,
    );
    let mount = screen.prepare_at(build(0.0), &[], millis(10));
    let _ = answered(&mut screen, &mount.orders, false);
    assert!(!screen.has_active_animations());
    assert!((read_mark_angle(&screen, &svg_path).expect("svg angle 0") - 0.0).abs() < 1e-4);

    let rotate = screen.prepare_at(build(FRAC_PI_2), &[], millis(20));
    let _ = answered(&mut screen, &rotate.orders, false);
    assert!(screen.has_active_animations());

    let targeted_before = screen.targeted_animation_repaints();
    let mid = screen.advance_time_millis(48);
    assert_eq!(mid.outcome, Outcome::Laid);
    assert_eq!(screen.targeted_animation_repaints(), targeted_before + 1, "Svg angle tick must hit targeted path");
    let mid_angle = read_mark_angle(&screen, &svg_path).expect("svg mid angle");
    assert!(mid_angle > 0.1 && mid_angle < FRAC_PI_2 - 0.05, "expected intermediate angle, got {mid_angle}");

    for _ in 0..10 {
        if screen.advance_time_millis(16).outcome == Outcome::Unchanged {
            break;
        }
    }
    assert!(!screen.has_active_animations());
    assert!((read_mark_angle(&screen, &svg_path).expect("svg settled angle") - FRAC_PI_2).abs() < 1e-3);
}

#[cfg(not(target_arch = "wasm32"))]
fn micro_bench_screen() -> Screen {
    let mut screen = Screen::new(Target::of::<Interface>(Frame::Main(id(0))), Viewport::window(1600, 1200, 1.0));
    let made = Made { mesh: id(1), program: id(2), fills: id(5), marks: id(6), uniforms: id(3), white: id(4) };
    screen.program = Program::Made(made);
    screen.metrics_read(Face::regular(Font::Mono), mono(), Vec::new());

    screen
}

#[cfg(not(target_arch = "wasm32"))]
fn build_2000_node_micro_tree(toggle_on: bool, tab_selected: u32) -> Tree {
    let static_cell = Style {
        width: Length::Pixels(18.0),
        height: Length::Pixels(8.0),
        background: Colour::opaque(0.12, 0.14, 0.18),
        ..Style::default()
    };
    let toggle_node = Node::new(
        Segment::Place(0),
        Toggle::new(toggle_on, Ev::Flipped),
        Style { font_size: 16.0, colour: rgb(80, 200, 140), ..Style::default() },
        Vec::new(),
    );
    let slider_node = Node::new(
        Segment::Place(1),
        Slider::new(0.5, 0.0, 1.0, 0.1, Ev::Slid),
        Style { width: Length::Pixels(120.0), font_size: 12.0, colour: rgb(100, 180, 220), ..Style::default() },
        Vec::new(),
    );
    let titles = vec![Str::from_static("Overview"), Str::from_static("Inspector Details")];
    let tabs_panel = Node::new(
        Segment::Place(tab_selected),
        Tab { title: titles[tab_selected as usize].clone() },
        Style::default(),
        Vec::new(),
    );
    let tabs_node = Node::new(
        Segment::Place(2),
        Tabs::new(titles, tab_selected, Ev::Opened),
        Style { font: Font::Mono, font_size: 12.0, colour: rgb(110, 210, 170), ..Style::default() },
        vec![tabs_panel],
    );
    let button_node = Node::new(
        Segment::Place(3),
        Button::new(Ev::Click(1)),
        Style {
            width: Length::Pixels(90.0),
            height: Length::Pixels(28.0),
            background: rgb(40, 48, 64),
            border: Border { width: 1.0, colour: rgb(90, 100, 120) },
            radius: 4.0,
            transition: Transition::fast().into(),
            ..Style::default()
        },
        vec![Node::new(
            Segment::Place(0),
            Text::new(Str::from_static("Deploy")),
            Style { font: Font::Mono, font_size: 12.0, colour: Colour::WHITE, ..Style::default() },
            Vec::new(),
        )],
    );
    let input_node = Node::new(
        Segment::Place(4),
        TextInput::new("search", Ev::Changed),
        Style {
            width: Length::Pixels(120.0),
            font: Font::Mono,
            font_size: 12.0,
            colour: Colour::WHITE,
            ..Style::default()
        },
        Vec::new(),
    );
    let header_row = Node::new(
        Segment::Place(0),
        Row,
        Style::default(),
        vec![toggle_node, slider_node, tabs_node, button_node, input_node],
    );

    let mut rows = Vec::with_capacity(101);
    rows.push(header_row);
    for row_index in 0..100_u32 {
        let mut cells = Vec::with_capacity(20);
        for col_index in 0..20_u32 {
            cells.push(Node::new(Segment::Place(col_index), Stack, static_cell.clone(), Vec::new()));
        }
        rows.push(Node::new(Segment::Place(row_index + 1), Row, Style::default(), cells));
    }

    Tree::new(Node::new(Segment::Place(0), Column, Style::default(), rows))
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::print_stdout, clippy::disallowed_methods, clippy::cast_precision_loss)]
fn bench_toggle_flip(screen: &mut Screen, clock_millis: &mut u64) -> bool {
    use std::time::Instant;

    let mut toggle_on = false;
    let mut ticks = 0_u64;
    let mut elapsed_nanos = 0_u128;
    let taffy_before = screen.layout_runs();
    let targeted_before = screen.targeted_animation_repaints();
    for _ in 0..40 {
        toggle_on = !toggle_on;
        let trigger = screen.prepare_at(build_2000_node_micro_tree(toggle_on, 0), &[], millis(*clock_millis));
        let _ = answered(screen, &trigger.orders, false);
        let started = Instant::now();
        for _ in 0..8 {
            *clock_millis += 16;
            if screen.advance_time_millis(16).outcome == Outcome::Laid {
                ticks += 1;
            }
        }
        elapsed_nanos += started.elapsed().as_nanos();
        *clock_millis += 100;
    }
    println!(
        "Toggle flip (2000+ nodes, Spring::snappy): avg={:.2} us/frame | ticks={} | targeted={} | taffy_delta={}",
        (elapsed_nanos as f64) / 1_000.0 / (ticks.max(1) as f64),
        ticks,
        screen.targeted_animation_repaints() - targeted_before,
        screen.layout_runs() - taffy_before,
    );

    toggle_on
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::print_stdout, clippy::disallowed_methods, clippy::cast_precision_loss)]
fn bench_slider_hover(screen: &mut Screen, toggle_on: bool, clock_millis: &mut u64) {
    use std::time::Instant;

    let slider_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Place(1)]);
    let slider_hit = screen.hit_entry(&slider_path).expect("slider hit");
    let mut ticks = 0_u64;
    let mut elapsed_nanos = 0_u128;
    let taffy_before = screen.layout_runs();
    let targeted_before = screen.targeted_animation_repaints();
    for cycle in 0..40 {
        let ev = if cycle % 2 == 0 {
            PointerEvent::PointerEntered
        } else {
            PointerEvent::PointerLeft
        };
        let _ = point(screen, slider_hit, ev);
        let trigger = screen.prepare_at(build_2000_node_micro_tree(toggle_on, 0), &[], millis(*clock_millis));
        let _ = answered(screen, &trigger.orders, false);
        let started = Instant::now();
        for _ in 0..7 {
            *clock_millis += 16;
            if screen.advance_time_millis(16).outcome == Outcome::Laid {
                ticks += 1;
            }
        }
        elapsed_nanos += started.elapsed().as_nanos();
        *clock_millis += 100;
    }
    println!(
        "Slider hover (2000+ nodes, 110ms EaseOutCubic): avg={:.2} us/frame | ticks={} | targeted={} | taffy_delta={}",
        (elapsed_nanos as f64) / 1_000.0 / (ticks.max(1) as f64),
        ticks,
        screen.targeted_animation_repaints() - targeted_before,
        screen.layout_runs() - taffy_before,
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::print_stdout, clippy::disallowed_methods, clippy::cast_precision_loss)]
fn bench_tabs_switch(screen: &mut Screen, toggle_on: bool, clock_millis: &mut u64) -> u32 {
    use std::time::Instant;

    let mut tab = 0_u32;
    let mut ticks = 0_u64;
    let mut elapsed_nanos = 0_u128;
    let mut tick_taffy_delta = 0_u64;
    let targeted_before = screen.targeted_animation_repaints();
    for _ in 0..40 {
        tab = 1 - tab;
        let trigger = screen.prepare_at(build_2000_node_micro_tree(toggle_on, tab), &[], millis(*clock_millis));
        let _ = answered(screen, &trigger.orders, false);
        let taffy_before_ticks = screen.layout_runs();
        let started = Instant::now();
        for _ in 0..8 {
            *clock_millis += 16;
            if screen.advance_time_millis(16).outcome == Outcome::Laid {
                ticks += 1;
            }
        }
        elapsed_nanos += started.elapsed().as_nanos();
        tick_taffy_delta += screen.layout_runs() - taffy_before_ticks;
        *clock_millis += 100;
    }
    println!(
        "Tabs switch (2000+ nodes, Spring::snappy): avg={:.2} us/frame | ticks={} | targeted={} | tick_taffy_delta={}",
        (elapsed_nanos as f64) / 1_000.0 / (ticks.max(1) as f64),
        ticks,
        screen.targeted_animation_repaints() - targeted_before,
        tick_taffy_delta,
    );

    tab
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::print_stdout, clippy::disallowed_methods, clippy::cast_precision_loss)]
fn bench_button_hover(screen: &mut Screen, toggle_on: bool, tab: u32, clock_millis: &mut u64) {
    use std::time::Instant;

    let btn_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Place(3)]);
    let btn_hit = screen.hit_entry(&btn_path).expect("button hit");
    let mut ticks = 0_u64;
    let mut elapsed_nanos = 0_u128;
    let taffy_before = screen.layout_runs();
    let targeted_before = screen.targeted_animation_repaints();
    for cycle in 0..40 {
        let ev = if cycle % 2 == 0 {
            PointerEvent::PointerEntered
        } else {
            PointerEvent::PointerLeft
        };
        let _ = point(screen, btn_hit, ev);
        let trigger = screen.prepare_at(build_2000_node_micro_tree(toggle_on, tab), &[], millis(*clock_millis));
        let _ = answered(screen, &trigger.orders, false);
        let started = Instant::now();
        for _ in 0..6 {
            *clock_millis += 16;
            if screen.advance_time_millis(16).outcome == Outcome::Laid {
                ticks += 1;
            }
        }
        elapsed_nanos += started.elapsed().as_nanos();
        *clock_millis += 100;
    }
    println!(
        "Button hover (2000+ nodes, Transition::fast): avg={:.2} us/frame | ticks={} | targeted={} | taffy_delta={}",
        (elapsed_nanos as f64) / 1_000.0 / (ticks.max(1) as f64),
        ticks,
        screen.targeted_animation_repaints() - targeted_before,
        screen.layout_runs() - taffy_before,
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::print_stdout, clippy::disallowed_methods, clippy::cast_precision_loss)]
fn bench_text_input_caret(screen: &mut Screen, toggle_on: bool, tab: u32, clock_millis: u64) {
    use std::time::Instant;

    let input_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Place(4)]);
    screen.focus(&input_path);
    let focus_prep = screen.prepare_at(build_2000_node_micro_tree(toggle_on, tab), &[], millis(clock_millis));
    let _ = answered(screen, &focus_prep.orders, false);
    let taffy_before = screen.layout_runs();
    let targeted_before = screen.targeted_animation_repaints();
    let frames = 300_u64;
    let started = Instant::now();
    for _ in 0..frames {
        let _ = screen.advance_time_millis(16);
    }
    let elapsed_nanos = started.elapsed().as_nanos();
    println!(
        "TextInput caret blink (2000+ nodes, Cycle 1060ms): avg={:.2} us/frame | ticks={} | targeted={} | taffy_delta={}",
        (elapsed_nanos as f64) / 1_000.0 / (frames as f64),
        frames,
        screen.targeted_animation_repaints() - targeted_before,
        screen.layout_runs() - taffy_before,
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "a performance measurement, run by hand with --profile fast"]
fn microinteractions_stress_bench() {
    let mut screen = micro_bench_screen();
    let mount = screen.prepare_at(build_2000_node_micro_tree(false, 0), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);
    let mut clock_millis = 100_u64;
    let toggle_on = bench_toggle_flip(&mut screen, &mut clock_millis);
    bench_slider_hover(&mut screen, toggle_on, &mut clock_millis);
    let tab = bench_tabs_switch(&mut screen, toggle_on, &mut clock_millis);
    bench_button_hover(&mut screen, toggle_on, tab, &mut clock_millis);
    bench_text_input_caret(&mut screen, toggle_on, tab, clock_millis);
}

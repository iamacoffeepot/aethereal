//! Deterministic unit and screen-level tests for the declarative `Animator` (ADR-0074): pure motion curves,
//! velocity-preserving springs, alpha-safe colour interpolation, opacity cascade including `MoveText { opacity }`,
//! subtree `translate` via `Entry::Shift`, visual `scale` around `transform_origin`, zero-reflow invariant, zero-idle
//! cost, unmount pruning, custom widget scalar channels, and `MotionPolicy` modes.

use super::input::tests::{Ev, point, press};
use super::orders::Order;
use super::program::{Made, Program};
use super::tests::{answered, id, last_list, mono, screen};
use super::*;
use crate::draw::{Content, FILL_BYTES, RECORD_BYTES};
use crate::style::{
    Border, Cycle, Easing, Length, Motion, MotionPolicy, Shadow, Spring, Style, Transition, lerp_colour, rgb, rgba,
};
use crate::tree::{KeyPath, Node, Segment, Tree};
use crate::widget::{Arrange, Draws, Laid, Quad, Sample, Stateless, Widget};
use crate::widgets::{Button, Column, Stack, Text};
use aethereal_actor::Time;
use aethereal_data::Str;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Entry;
use aethereal_render::frame::Frame;
use aethereal_render::pass::Interface;
use aethereal_render::text::{Colour, Face, Font};
use core::f32::consts::PI;

fn millis(ms: u64) -> Time {
    Time::from_nanos(ms * 1_000_000)
}

fn offscreen_screen() -> Screen {
    let mut screen = Screen::new(Target::of::<Interface>(Frame::Texture(id(9))), Viewport::window(200, 100, 1.0));
    let made = Made { mesh: id(1), program: id(2), fills: id(5), marks: id(6), uniforms: id(3), white: id(4) };
    screen.program = Program::Made(made);

    screen
}

fn screen_with_mono() -> Screen {
    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Mono), mono(), Vec::new());

    screen
}

fn quad_record_at(screen: &Screen, path: &KeyPath, record_index: usize) -> Option<(Rect2, Colour, Option<Colour>)> {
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
    let (colour_offset, border_offset) = if stride == FILL_BYTES as usize {
        (16, None)
    } else if stride == RECORD_BYTES as usize {
        (32, Some(48))
    } else {
        return None;
    };
    let colour = Colour {
        red: read_f32(colour_offset),
        green: read_f32(colour_offset + 4),
        blue: read_f32(colour_offset + 8),
        alpha: read_f32(colour_offset + 12),
    };
    let border_colour = border_offset.map(|offset| Colour {
        red: read_f32(offset),
        green: read_f32(offset + 4),
        blue: read_f32(offset + 8),
        alpha: read_f32(offset + 12),
    });

    Some((rect, colour, border_colour))
}

fn quad_rect_and_colour_from_layer(screen: &Screen, path: &KeyPath) -> Option<(Rect2, Colour)> {
    let (rect, colour, _) = quad_record_at(screen, path, 0)?;

    Some((rect, colour))
}

#[derive(Debug, PartialEq)]
struct CustomAnimBox {
    target_ratio: f32,
    motion: Motion,
}

impl Widget for CustomAnimBox {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn same_layout(&self, _: &Self) -> bool {
        true
    }

    fn draw(&self, _: &Stateless, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let ratio = draws.animate_scalar(0, self.target_ratio, self.motion).clamp(0.0, 1.0);
        draws.quad(Quad {
            rect: laid.rect,
            clip: laid.clip,
            colour: Colour::opaque(ratio, 0.25, 0.5),
            border_width: 0.0,
            border_colour: Colour::CLEAR,
            radius: 0.0,
            sample: Sample::Solid,
        });
    }
}

#[test]
fn easing_curves_hit_exact_endpoints_and_are_strictly_monotonic() {
    // Catches polynomial approximation bugs, endpoint jumps, or non-monotonic segments in pure-core easing math.
    let curves = [Easing::Linear, Easing::EaseOutCubic, Easing::EaseInOutCubic, Easing::EaseOutExpo];
    for easing in curves {
        assert_eq!(easing.sample(-0.5), 0.0);
        assert_eq!(easing.sample(0.0), 0.0);
        assert_eq!(easing.sample(1.0), 1.0);
        assert_eq!(easing.sample(1.5), 1.0);
        assert_eq!(easing.sample(f32::NAN), 1.0);

        let mut previous = 0.0_f32;
        for step in 1..=100 {
            #[allow(clippy::cast_precision_loss)]
            let t = (step as f32) / 100.0;
            let value = easing.sample(t);
            assert!(
                value >= previous && value <= 1.0,
                "{easing:?} not monotonic at t={t}: prev={previous}, cur={value}",
            );
            previous = value;
        }
    }

    assert!((Easing::EaseOutCubic.sample(0.5) - 0.875).abs() < 1e-5);
    assert!((Easing::EaseInOutCubic.sample(0.5) - 0.5).abs() < 1e-5);
    assert!(Easing::EaseOutExpo.sample(0.5) > 0.95);
}

#[test]
fn transition_delay_and_presets_sample_deterministically() {
    // Catches wrong delay gating or off-by-one duration normalization in Transition::sample.
    assert!(Transition::none().is_instant());
    assert_eq!(Transition::fast().duration_millis, 100);
    assert_eq!(Transition::normal().duration_millis, 160);

    let delayed = Transition::ease(100, Easing::Linear).with_delay_millis(40);
    assert_eq!(delayed.sample(0.0), 0.0);
    assert_eq!(delayed.sample(39.0), 0.0);
    assert!((delayed.sample(90.0) - 0.5).abs() < 1e-5);
    assert_eq!(delayed.sample(140.0), 1.0);
}

#[test]
fn spring_is_critically_damped_preserves_velocity_on_retarget_and_survives_large_dt() {
    // Catches spring overshoot on critically damped presets, velocity drops on mid-flight retarget, and divergence on
    // large frame hitches (dt = 500 ms).
    for (name, spring, expected_settle_millis) in
        [("snappy", Spring::snappy(), 250_u32), ("gentle", Spring::gentle(), 400_u32)]
    {
        let mut value = 0.0_f32;
        let mut velocity = 0.0_f32;
        for _ in 0..expected_settle_millis {
            let (next_position, next_speed) = spring.step(value, velocity, 1.0, 0.001);
            assert!(next_position <= 1.001, "{name} spring overshot: {next_position}");
            assert!(next_position >= value - 1e-5, "{name} spring regressed: {value} -> {next_position}");
            value = next_position;
            velocity = next_speed;
        }
        assert!((value - 1.0).abs() < 0.01, "{name} spring did not settle within {expected_settle_millis}ms: {value}");
    }

    // Large dt stability: dt = 500 ms must stay finite, bounded in (0, 1), and never explode or oscillate.
    let (hitch_position, hitch_speed) = Spring::snappy().step(0.0, 0.0, 1.0, 0.5);
    assert!(hitch_position.is_finite() && hitch_speed.is_finite());
    assert!(hitch_position > 0.0 && hitch_position <= 1.0, "unexpected large-dt value: {hitch_position}");
    assert!(hitch_speed > 0.0, "expected positive velocity after large-dt step: {hitch_speed}");

    // Velocity-preserving mid-flight retargeting inside Animator.
    let path = KeyPath::of(&[Segment::Place(0)]);
    let mut animator = Animator::with_policy(MotionPolicy::Full);
    let _ = animator.sample_scalar(&path, AnimChannel::Opacity, 0.0, Spring::snappy().into(), millis(0));
    let _ = animator.sample_scalar(&path, AnimChannel::Opacity, 1.0, Spring::snappy().into(), millis(0));
    assert!(animator.advance(millis(20)));
    let mid_up = animator.sample_scalar(&path, AnimChannel::Opacity, 1.0, Spring::snappy().into(), millis(20));
    assert!(mid_up > 0.1 && mid_up < 0.9, "expected mid-flight spring at 20ms, got {mid_up}");

    // Reverse target mid-flight: with positive upward velocity preserved, first tiny step still carries momentum
    // before decelerating smoothly back toward 0.0 (no instantaneous snap).
    let at_retarget = animator.sample_scalar(&path, AnimChannel::Opacity, 0.0, Spring::snappy().into(), millis(20));
    assert!((at_retarget - mid_up).abs() < 1e-5, "retargeting must not snap value");
    assert!(animator.advance(millis(22)));
    let after_2ms = animator.sample_scalar(&path, AnimChannel::Opacity, 0.0, Spring::snappy().into(), millis(22));
    assert!(after_2ms > mid_up, "preserved positive velocity should carry slightly past {mid_up}, got {after_2ms}");

    // Settles cleanly back to 0.0.
    for step in 1..=20 {
        let t = millis(22 + step * 20);
        let _ = animator.advance(t);
        let _ = animator.sample_scalar(&path, AnimChannel::Opacity, 0.0, Spring::snappy().into(), t);
    }
    assert!(!animator.has_active(), "spring should settle and remove track");
}

#[test]
fn cycle_phase_radians_and_pulse_are_stateless_and_bounded() {
    // Catches wraparound bugs, out-of-range phase >= 1.0, or broken cosine symmetry in Cycle.
    let zero = Cycle::new(0);
    assert_eq!(zero.phase(123_456), 0.0);
    assert_eq!(zero.pulse(123_456), 0.0);

    let cycle = Cycle::new(1000);
    assert_eq!(cycle.phase(0), 0.0);
    assert!((cycle.phase(250_000_000) - 0.25).abs() < 1e-5);
    assert!((cycle.phase(500_000_000) - 0.5).abs() < 1e-5);
    assert!((cycle.phase(1_250_000_000) - 0.25).abs() < 1e-5);
    assert!((cycle.radians(500_000_000) - PI).abs() < 1e-4);

    assert!(cycle.pulse(0).abs() < 1e-5);
    assert!((cycle.pulse(250_000_000) - 0.5).abs() < 1e-4);
    assert!((cycle.pulse(500_000_000) - 1.0).abs() < 1e-4);
    assert!((cycle.pulse(750_000_000) - 0.5).abs() < 1e-4);
    assert!(cycle.pulse(1_000_000_000).abs() < 1e-5);
}

#[test]
fn lerp_colour_is_alpha_safe_across_transparent_endpoints() {
    // Catches straight-alpha dark fringing when fading from or to Colour::CLEAR.
    let bright = rgb(120, 200, 255);
    let mid_in = lerp_colour(Colour::CLEAR, bright, 0.5);
    assert!((mid_in.alpha - 0.5).abs() < 1e-4);
    assert!((mid_in.red - bright.red).abs() < 1e-4, "fade-in must preserve pure RGB without dark fringe");
    assert!((mid_in.green - bright.green).abs() < 1e-4);
    assert!((mid_in.blue - bright.blue).abs() < 1e-4);

    let mid_out = lerp_colour(bright, Colour::CLEAR, 0.5);
    assert!((mid_out.alpha - 0.5).abs() < 1e-4);
    assert!((mid_out.red - bright.red).abs() < 1e-4, "fade-out must preserve pure RGB without dark fringe");

    assert_eq!(lerp_colour(Colour::CLEAR, bright, 0.0), Colour::CLEAR);
    assert_eq!(lerp_colour(Colour::CLEAR, bright, 1.0), bright);
}

#[test]
fn opacity_cascades_to_quads_and_move_text_orders_without_taffy_reflow() {
    // Catches broken opacity cascading onto child quads or missing MoveText { opacity } wiring, and ensures animating
    // opacity runs zero Taffy layout passes and returns to 0 idle cost once settled.
    let mut screen = screen_with_mono();
    let make_tree = |parent_opacity: f32| {
        let parent_style = Style {
            width: Length::Pixels(120.0),
            height: Length::Pixels(60.0),
            background: Colour::opaque(0.8, 0.2, 0.2),
            opacity: parent_opacity,
            transition: Transition::ease(100, Easing::Linear).into(),
            ..Style::default()
        };
        let child_box_style = Style {
            width: Length::Pixels(40.0),
            height: Length::Pixels(20.0),
            background: Colour::opaque(0.2, 0.8, 0.2),
            border: Border::new(1.0, Colour::opaque(1.0, 1.0, 1.0)),
            shadow: Some(Shadow::POPUP),
            opacity: 0.5,
            ..Style::default()
        };
        let text_style = Style { font: Font::Mono, colour: Colour::WHITE, ..Style::default() };
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            parent_style,
            vec![
                Node::new(Segment::Place(0), Stack, child_box_style, Vec::new()),
                Node::new(Segment::Place(1), Text::new(Str::from_static("Fade")), text_style, Vec::new()),
            ],
        ))
    };

    // Initial mount at t=0ms: seeds at 1.0 with zero spurious animations.
    let first = screen.prepare_at(make_tree(1.0), &[], millis(0));
    let _ = answered(&mut screen, &first.orders, false);
    assert!(!screen.has_active_animations(), "initial mount must not start spurious animations");
    let runs_after_mount = screen.layout_runs();
    assert_eq!(runs_after_mount, 1);

    // Trigger opacity fade 1.0 -> 0.0 over 100 ms linear at t=0ms.
    let start = screen.prepare_at(make_tree(0.0), &[], millis(0));
    let _ = answered(&mut screen, &start.orders, false);
    assert!(screen.has_active_animations());
    assert_eq!(screen.layout_runs(), runs_after_mount, "opacity change must not trigger Taffy layout");

    // Mid-flight at t=50ms: parent opacity = 0.5, child box effective opacity = 0.5 * 0.5 = 0.25, text MoveText opacity = 0.5.
    let mid = screen.prepare_at(make_tree(0.0), &[], millis(50));
    assert!(screen.has_active_animations());
    assert_eq!(screen.layout_runs(), runs_after_mount, "mid-flight animation tick must run zero Taffy layout");

    let child_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    // Record 0 is the child's Shadow::POPUP (alpha 0.44 * 0.5 * 0.5 = 0.11); record 1 is the child's filled+bordered box (1.0 * 0.25 = 0.25).
    let (_, shadow_colour, _) = quad_record_at(&screen, &child_path, 0).expect("child shadow record present");
    assert!(
        (shadow_colour.alpha - 0.11).abs() < 0.01,
        "expected cascaded shadow alpha ~0.11, got {}",
        shadow_colour.alpha,
    );
    let (_, child_colour, child_border) = quad_record_at(&screen, &child_path, 1).expect("child box record present");
    assert!(
        (child_colour.alpha - 0.25).abs() < 0.02,
        "expected cascaded child alpha ~0.25, got {}",
        child_colour.alpha
    );
    let border_alpha = child_border.expect("child border colour").alpha;
    assert!((border_alpha - 0.25).abs() < 0.02, "expected cascaded border alpha ~0.25, got {border_alpha}");

    let move_text_opacity = mid.orders.orders().iter().find_map(|order| match order {
        Order::MoveText(moved) => Some(moved.opacity),
        _ => None,
    });
    let Some(text_alpha) = move_text_opacity else {
        panic!("expected MoveText order updating text opacity at t=50ms, got: {:?}", mid.orders.orders());
    };
    assert!((text_alpha - 0.5).abs() < 0.02, "expected MoveText opacity ~0.5, got {text_alpha}");

    // Settled at t=100ms: emits final MoveText { opacity: 0.0 } and removes track.
    let end = screen.prepare_at(make_tree(0.0), &[], millis(100));
    assert!(!screen.has_active_animations(), "track must be removed upon settling at 100ms");
    assert_eq!(screen.layout_runs(), runs_after_mount, "settling frame must run zero Taffy layout");
    let final_text_alpha = end.orders.orders().iter().find_map(|order| match order {
        Order::MoveText(moved) => Some(moved.opacity),
        _ => None,
    });
    assert_eq!(final_text_alpha, Some(0.0));

    // Next frame at t=200ms: 0 idle work, 0 emitted GPU orders!
    let idle = screen.prepare_at(make_tree(0.0), &[], millis(200));
    assert_eq!(idle.outcome, Outcome::Unchanged);
    assert!(idle.orders.orders().is_empty(), "settled screen must emit zero orders when idle");
    assert_eq!(screen.layout_runs(), runs_after_mount);
}

#[test]
fn translate_emits_gpu_shift_and_scale_transforms_around_origin_without_moving_hits() {
    // Catches broken Entry::Shift emission for translate, wrong transform_origin math for visual scale, or accidental
    // layout/hit-box mutation during visual transforms.
    let mut screen = screen();
    let style = Style {
        width: Length::Pixels(80.0),
        height: Length::Pixels(40.0),
        background: Colour::opaque(0.3, 0.5, 0.9),
        translate: Vec2::new(12.0, -6.0),
        scale: 0.5,
        transform_origin: Vec2::new(0.5, 0.5),
        ..Style::default()
    };
    let tree = Tree::new(Node::new(
        Segment::Place(0),
        Column,
        Style::default(),
        vec![Node::new(Segment::Place(0), Stack, style, Vec::new())],
    ));
    let prepared = screen.prepare_at(tree, &[], millis(0));
    let orders = answered(&mut screen, &prepared.orders, false);

    let list = last_list(&orders).expect("draw list emitted");
    let has_shift =
        list.iter().any(|entry| matches!(entry, Entry::Shift { origin, .. } if *origin == Vec2::new(12.0, -6.0)));
    let has_unshift = list.iter().any(|entry| matches!(entry, Entry::Unshift));
    assert!(has_shift && has_unshift, "expected Entry::Shift(12, -6) + Unshift in draw list: {list:?}");

    // Layout rect stays full 80x40 at (0, 0), and Hit rect stays full 80x40; visual quad scales to 40x20 centered at (40, 20) => (20, 10)..(60, 30).
    let box_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let laid = screen.laid(&box_path).expect("box laid");
    assert_eq!(laid.rect, Rect2 { min: Vec2::ZERO, max: Vec2::new(80.0, 40.0) });

    let hit_rect = list.iter().find_map(|entry| match entry {
        Entry::Hit { rect, .. } => Some(*rect),
        _ => None,
    });
    assert_eq!(hit_rect, Some(Rect2 { min: Vec2::ZERO, max: Vec2::new(80.0, 40.0) }));

    let (drawn_rect, _) = quad_rect_and_colour_from_layer(&screen, &box_path).expect("box quad drawn");
    assert!((drawn_rect.min.x - 20.0).abs() < 1e-3);
    assert!((drawn_rect.min.y - 10.0).abs() < 1e-3);
    assert!((drawn_rect.max.x - 60.0).abs() < 1e-3);
    assert!((drawn_rect.max.y - 30.0).abs() < 1e-3);
}

#[test]
fn motion_policy_modes_instant_reduced_and_full_behave_as_specified() {
    // Catches offscreen Frame::Texture screens not defaulting to MotionPolicy::Instant, MotionPolicy::Reduced failing
    // to snap translate/scale while keeping opacity/colour fade, or MotionPolicy::Instant leaving tracks active.
    let offscreen = offscreen_screen();
    assert_eq!(offscreen.motion_policy(), MotionPolicy::Instant);

    let make_tree = |opacity: f32, translate_x: f32, scale: f32| {
        let style = Style {
            width: Length::Pixels(60.0),
            height: Length::Pixels(40.0),
            background: Colour::opaque(0.2, 0.4, 0.8),
            opacity,
            translate: Vec2::new(translate_x, 0.0),
            scale,
            transition: Transition::ease(100, Easing::Linear).into(),
            ..Style::default()
        };
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style::default(),
            vec![Node::new(Segment::Place(0), Stack, style, Vec::new())],
        ))
    };

    // MotionPolicy::Instant snaps everything at t=0ms with zero active tracks.
    let mut instant = offscreen_screen();
    let p0 = instant.prepare_at(make_tree(1.0, 0.0, 1.0), &[], millis(0));
    let _ = answered(&mut instant, &p0.orders, false);
    let p1 = instant.prepare_at(make_tree(0.2, 24.0, 0.5), &[], millis(0));
    let _ = answered(&mut instant, &p1.orders, false);
    assert!(!instant.has_active_animations(), "Instant policy must create zero active tracks");
    let root = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let (rect, colour) = quad_rect_and_colour_from_layer(&instant, &root).expect("quad layer");
    assert!((colour.alpha - 0.2).abs() < 1e-3);
    assert!((rect.width() - 30.0).abs() < 1e-3);

    // MotionPolicy::Reduced snaps translate and scale immediately while animating opacity over 100ms.
    let mut reduced = screen();
    reduced.set_motion_policy(MotionPolicy::Reduced);
    let r0 = reduced.prepare_at(make_tree(1.0, 0.0, 1.0), &[], millis(0));
    let _ = answered(&mut reduced, &r0.orders, false);
    let r1 = reduced.prepare_at(make_tree(0.0, 24.0, 0.5), &[], millis(0));
    let orders_r1 = answered(&mut reduced, &r1.orders, false);
    assert!(reduced.has_active_animations(), "Reduced policy must still animate opacity");
    let list = last_list(&orders_r1).expect("draw list");
    let shifted_immediately =
        list.iter().any(|entry| matches!(entry, Entry::Shift { origin, .. } if (origin.x - 24.0).abs() < 1e-3));
    assert!(shifted_immediately, "Reduced policy must snap translate immediately");
    let (rect_r1, colour_r1) = quad_rect_and_colour_from_layer(&reduced, &root).expect("quad layer");
    assert!((rect_r1.width() - 30.0).abs() < 1e-3, "Reduced policy must snap scale immediately");
    assert!((colour_r1.alpha - 1.0).abs() < 1e-3, "Opacity must still start smoothly at 1.0");

    // Advance 50 ms via advance_time_millis: opacity is mid-flight ~0.5.
    let _ = reduced.advance_time_millis(50);
    let (_, colour_mid) = quad_rect_and_colour_from_layer(&reduced, &root).expect("quad layer");
    assert!((colour_mid.alpha - 0.5).abs() < 0.02, "expected opacity ~0.5 at 50ms, got {}", colour_mid.alpha);

    // Advance another 50 ms: opacity settles to 0.0 and active tracks clear.
    let _ = reduced.advance_time_millis(50);
    assert!(!reduced.has_active_animations());
}

#[test]
fn unmounting_a_keyed_node_prunes_its_tracks_and_baselines() {
    // Catches unbounded memory growth when animated keyed rows/modals unmount mid-flight.
    let mut screen = screen();
    let animated_child = |alpha: f32| {
        let style = Style {
            width: Length::Pixels(20.0),
            height: Length::Pixels(20.0),
            background: rgba(80, 160, 240, 255),
            opacity: alpha,
            transition: Transition::fast().into(),
            ..Style::default()
        };
        Node::new(Segment::Place(1), Stack, style, Vec::new())
    };
    let with_child =
        |alpha: f32| Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![animated_child(alpha)]));
    let without_child = || Tree::new(Node::new(Segment::Place(0), Column, Style::default(), Vec::new()));

    let p0 = screen.prepare_at(with_child(1.0), &[], millis(0));
    let _ = answered(&mut screen, &p0.orders, false);
    let p1 = screen.prepare_at(with_child(0.0), &[], millis(0));
    let _ = answered(&mut screen, &p1.orders, false);
    assert!(screen.has_active_animations());
    assert!(screen.unkept.animator.baseline_count() > 0);

    // Unmount mid-flight at t=30ms: both active tracks and baselines must be pruned completely.
    let p2 = screen.prepare_at(without_child(), &[], millis(30));
    let _ = answered(&mut screen, &p2.orders, false);
    assert!(!screen.has_active_animations());
    assert_eq!(screen.unkept.animator.active_track_count(), 0);
    assert_eq!(screen.unkept.animator.baseline_count(), 0);
}

#[test]
fn custom_widget_channel_and_explicit_enter_seed_animate_and_settle_cleanly() {
    // Catches broken Draws::animate_scalar(Custom(slot)) redraw invalidation or skipped final settled frame, and
    // verifies explicit enter seeding animates on initial mount.
    let mut screen = screen();
    let child_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    screen.seed_animation_scalar(child_path.clone(), AnimChannel::Opacity, 0.0);

    let make_tree = |ratio: f32| {
        let style = Style {
            width: Length::Pixels(40.0),
            height: Length::Pixels(20.0),
            opacity: 1.0,
            transition: Transition::ease(100, Easing::Linear).into(),
            ..Style::default()
        };
        let widget = CustomAnimBox { target_ratio: ratio, motion: Transition::ease(100, Easing::Linear).into() };
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style::default(),
            vec![Node::new(Segment::Place(0), widget, style, Vec::new())],
        ))
    };

    // Initial mount with seeded opacity=0.0 starts enter fade immediately.
    let p0 = screen.prepare_at(make_tree(0.0), &[], millis(0));
    let _ = answered(&mut screen, &p0.orders, false);
    assert!(screen.has_active_animations(), "explicit enter seed must launch fade-in on mount");
    let (_, c0) = quad_rect_and_colour_from_layer(&screen, &child_path).expect("custom box layer");
    assert!(c0.alpha < 0.05);

    // At 100ms, enter fade settles to alpha=1.0.
    let _ = screen.prepare_at(make_tree(0.0), &[], millis(100));
    assert!(!screen.has_active_animations());
    let (_, c100) = quad_rect_and_colour_from_layer(&screen, &child_path).expect("custom box layer");
    assert!((c100.alpha - 1.0).abs() < 1e-3);

    // Flip Custom(0) target 0.0 -> 1.0 at t=100ms, check mid-flight at 150ms and exact settled 1.0 at 200ms.
    let runs_before = screen.layout_runs();
    let _ = screen.prepare_at(make_tree(1.0), &[], millis(100));
    assert!(screen.has_active_animations());
    let _ = screen.prepare_at(make_tree(1.0), &[], millis(150));
    let (_, c_mid) = quad_rect_and_colour_from_layer(&screen, &child_path).expect("custom box layer");
    assert!((c_mid.red - 0.5).abs() < 0.05, "expected custom scalar red ~0.5 at 150ms, got {}", c_mid.red);

    let _ = screen.prepare_at(make_tree(1.0), &[], millis(200));
    assert!(!screen.has_active_animations());
    let (_, c_end) = quad_rect_and_colour_from_layer(&screen, &child_path).expect("custom box layer");
    assert!((c_end.red - 1.0).abs() < 1e-3, "final settled custom scalar frame must draw exact target 1.0");
    assert_eq!(screen.layout_runs(), runs_before, "custom scalar animation must run zero Taffy layout");

    let idle = screen.prepare_at(make_tree(1.0), &[], millis(250));
    assert_eq!(idle.outcome, Outcome::Unchanged);
    assert!(idle.orders.orders().is_empty());
}

fn assert_screens_equivalent(fast: &Screen, full: &Screen, fast_orders: &[Order], full_orders: &[Order], label: &str) {
    assert_eq!(fast_orders, full_orders, "{label}: emitted GPU orders diverged from full lay_out");
    assert_eq!(
        fast.has_active_animations(),
        full.has_active_animations(),
        "{label}: active animation state diverged from full lay_out"
    );
    assert_eq!(fast.layers.len(), full.layers.len(), "{label}: layer count diverged from full lay_out");
    for (fast_layer, full_layer) in fast.layers.iter().zip(&full.layers) {
        assert_eq!(fast_layer.key(), full_layer.key(), "{label}: layer key diverged");
        assert_eq!(fast_layer.content(), full_layer.content(), "{label}: layer content diverged");
    }
}

fn step_pair_advance(fast: &mut Screen, full: &mut Screen, delta_millis: u64, label: &str) -> Prepared {
    let fast_step = fast.advance_time_millis(delta_millis);
    if full.has_active_animations() {
        full.fresh = Fresh::Stale;
    }
    let full_step = full.advance_time_millis(delta_millis);
    assert_eq!(fast_step.outcome, full_step.outcome, "{label}: outcome diverged");
    assert_screens_equivalent(fast, full, fast_step.orders.orders(), full_step.orders.orders(), label);

    fast_step
}

fn step_pair_prepare(
    fast: &mut Screen,
    full: &mut Screen,
    build: impl Fn() -> Tree,
    now: Time,
    label: &str,
) -> Prepared {
    let fast_step = fast.prepare_at(build(), &[], now);
    if full.has_active_animations() {
        full.fresh = Fresh::Stale;
    }
    let full_step = full.prepare_at(build(), &[], now);
    assert_eq!(fast_step.outcome, full_step.outcome, "{label}: outcome diverged");
    assert_screens_equivalent(fast, full, fast_step.orders.orders(), full_step.orders.orders(), label);

    fast_step
}

fn mount_pair(build: impl Fn() -> Tree) -> (Screen, Screen) {
    let mut fast = screen_with_mono();
    let mut full = screen_with_mono();
    let m_fast = fast.prepare_at(build(), &[], millis(0));
    let _ = answered(&mut fast, &m_fast.orders, false);
    let m_full = full.prepare_at(build(), &[], millis(0));
    let _ = answered(&mut full, &m_full.orders, false);

    (fast, full)
}

#[test]
fn targeted_repaint_matches_full_layout_for_leaf_and_button_text_hover() {
    use aethereal_window::PointerEvent;

    let build_tree = || {
        let leaf_style = Style {
            width: Length::Pixels(80.0),
            height: Length::Pixels(28.0),
            background: rgb(20, 30, 50),
            hover_background: Some(rgb(40, 90, 180)),
            border: Border::new(1.0, rgb(60, 70, 90)),
            hover_border: Some(Border::new(1.0, rgb(120, 180, 240))),
            transition: Transition::fast().into(),
            ..Style::default()
        };
        let btn_style = Style {
            width: Length::Pixels(120.0),
            height: Length::Pixels(32.0),
            background: rgb(24, 28, 40),
            hover_background: Some(rgb(50, 90, 160)),
            transition: Transition::fast().into(),
            ..Style::default()
        };
        let label_style = Style {
            font: Font::Mono,
            font_size: 12.0,
            colour: rgb(180, 190, 210),
            hover_colour: Some(rgb(255, 255, 255)),
            transition: Transition::fast().into(),
            ..Style::default()
        };
        let leaf_btn = Node::new(Segment::Place(0), Button::new(Ev::Click(1)), leaf_style, Vec::new());
        let label = Node::new(Segment::Place(0), Text::new(Str::from_static("Save")), label_style, Vec::new());
        let text_btn = Node::new(Segment::Place(1), Button::new(Ev::Click(2)), btn_style, vec![label]);
        Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![leaf_btn, text_btn]))
    };

    let (mut fast, mut full) = mount_pair(build_tree);
    let leaf_hit = fast.hit_entry(&KeyPath::of(&[Segment::Place(0), Segment::Place(0)])).expect("leaf hit");
    let text_btn_hit = fast.hit_entry(&KeyPath::of(&[Segment::Place(0), Segment::Place(1)])).expect("button hit");

    // Hover leaf button and step via advance_time_millis through settle and idle.
    let _ = point(&mut fast, leaf_hit, PointerEvent::PointerEntered);
    let _ = point(&mut full, leaf_hit, PointerEvent::PointerEntered);
    let _ = step_pair_prepare(&mut fast, &mut full, build_tree, millis(10), "leaf hover enter");
    let runs_before = fast.layout_runs();
    let repaints_before = fast.targeted_animation_repaints();
    for step_index in 0..7 {
        let label = format!("leaf hover tick {step_index}");
        let _ = step_pair_advance(&mut fast, &mut full, 16, &label);
    }
    assert_eq!(fast.layout_runs(), runs_before, "targeted hover ticks must run zero Taffy layout");
    assert_eq!(
        fast.targeted_animation_repaints(),
        repaints_before + 6,
        "all 6 mid-flight ticks plus settle frame must hit targeted repaint fast path"
    );
    assert!(!fast.has_active_animations(), "leaf hover animation must settle cleanly");
    let idle = fast.advance_time_millis(16);
    assert_eq!(idle.outcome, Outcome::Unchanged);
    assert!(idle.orders.orders().is_empty());

    // Hover Button { Text } (background + hover_colour) and step via live prepare_at(same_tree).
    let _ = point(&mut fast, leaf_hit, PointerEvent::PointerLeft);
    let _ = point(&mut full, leaf_hit, PointerEvent::PointerLeft);
    let _ = point(&mut fast, text_btn_hit, PointerEvent::PointerEntered);
    let _ = point(&mut full, text_btn_hit, PointerEvent::PointerEntered);
    let _ = step_pair_prepare(&mut fast, &mut full, build_tree, millis(200), "button text hover enter");
    let live_repaints_before = fast.targeted_animation_repaints();
    for tick in 1..=7_u64 {
        let label = format!("button text live prepare_at tick {tick}");
        let _ = step_pair_prepare(&mut fast, &mut full, build_tree, millis(200 + tick * 16), &label);
    }
    assert_eq!(
        fast.targeted_animation_repaints(),
        live_repaints_before + 6,
        "live prepare_at with identical tree must also hit targeted repaint fast path"
    );
    assert!(!fast.has_active_animations());
}

#[test]
fn targeted_repaint_matches_full_layout_for_container_opacity_and_press_scale() {
    use aethereal_window::PointerEvent;

    let build_tree = |opacity: f32| {
        let card_style = Style {
            width: Length::Pixels(120.0),
            height: Length::Pixels(40.0),
            background: rgb(30, 40, 60),
            opacity,
            press_scale: Some(0.95),
            transform_origin: Vec2::new(0.5, 0.5),
            transition: Transition::fast().into(),
            ..Style::default()
        };
        let quad_btn_style = Style {
            width: Length::Pixels(120.0),
            height: Length::Pixels(40.0),
            background: rgb(40, 60, 90),
            press_scale: Some(0.95),
            transform_origin: Vec2::new(0.5, 0.5),
            transition: Transition::fast().into(),
            ..Style::default()
        };
        let badge_style = Style {
            width: Length::Pixels(24.0),
            height: Length::Pixels(12.0),
            background: rgb(220, 140, 60),
            ..Style::default()
        };
        let text_style = Style { font: Font::Mono, font_size: 12.0, colour: Colour::WHITE, ..Style::default() };
        let label = Node::new(Segment::Place(0), Text::new(Str::from_static("Fade")), text_style, Vec::new());
        let text_btn = Node::new(Segment::Place(0), Button::new(Ev::Click(1)), card_style, vec![label]);
        let badge = Node::new(Segment::Place(0), Stack, badge_style, Vec::new());
        let quad_btn = Node::new(Segment::Place(1), Button::new(Ev::Click(2)), quad_btn_style, vec![badge]);
        Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![text_btn, quad_btn]))
    };

    let (mut fast, mut full) = mount_pair(|| build_tree(1.0));

    // Container opacity fade cascading to child MoveText { opacity }.
    let _ = step_pair_prepare(&mut fast, &mut full, || build_tree(0.25), millis(10), "opacity start");
    let before = fast.targeted_animation_repaints();
    let mut saw_move_text = false;
    for tick in 0..7 {
        let label = format!("opacity cascade tick {tick}");
        let step = step_pair_advance(&mut fast, &mut full, 16, &label);
        if step.orders.orders().iter().any(|order| matches!(order, Order::MoveText { .. })) {
            saw_move_text = true;
        }
    }
    assert!(saw_move_text, "container opacity cascade must emit MoveText orders on targeted path");
    assert_eq!(fast.targeted_animation_repaints(), before + 6);
    assert!(!fast.has_active_animations());

    // Press quad-child button: press_scale cascades in place through WriteInstances on the targeted fast path.
    let quad_hit = fast.hit_entry(&KeyPath::of(&[Segment::Place(0), Segment::Place(1)])).expect("quad btn hit");
    let _ = point(&mut fast, quad_hit, PointerEvent::PointerEntered);
    let _ = point(&mut full, quad_hit, PointerEvent::PointerEntered);
    let _ = press(&mut fast, quad_hit, 20.0, 60.0);
    let _ = press(&mut full, quad_hit, 20.0, 60.0);
    let quad_start =
        step_pair_prepare(&mut fast, &mut full, || build_tree(0.25), millis(200), "quad press_scale start");
    let _ = answered(&mut fast, &quad_start.orders, false);
    let _ = answered(&mut full, &quad_start.orders, false);
    assert!(fast.has_active_animations(), "pressing hovered button must start press_scale animation");
    let quad_scale_before = fast.targeted_animation_repaints();
    for tick in 0..7 {
        let label = format!("quad press_scale tick {tick}");
        let _ = step_pair_advance(&mut fast, &mut full, 16, &label);
    }
    assert_eq!(fast.targeted_animation_repaints(), quad_scale_before + 6);
    assert!(!fast.has_active_animations());

    // Press text-child button: press_scale cascades to child Text cleanly with bit-identical output.
    let text_hit = fast.hit_entry(&KeyPath::of(&[Segment::Place(0), Segment::Place(0)])).expect("text btn hit");
    let _ = point(&mut fast, text_hit, PointerEvent::PointerEntered);
    let _ = point(&mut full, text_hit, PointerEvent::PointerEntered);
    let _ = press(&mut fast, text_hit, 20.0, 20.0);
    let _ = press(&mut full, text_hit, 20.0, 20.0);
    let text_start =
        step_pair_prepare(&mut fast, &mut full, || build_tree(0.25), millis(400), "text press_scale start");
    let _ = answered(&mut fast, &text_start.orders, false);
    let _ = answered(&mut full, &text_start.orders, false);
    assert!(fast.has_active_animations(), "pressing text button must start press_scale animation");
    let text_scale_before = fast.targeted_animation_repaints();
    for tick in 0..7 {
        let label = format!("text press_scale tick {tick}");
        let step = step_pair_advance(&mut fast, &mut full, 16, &label);
        let _ = answered(&mut fast, &step.orders, false);
        let _ = answered(&mut full, &step.orders, false);
    }
    assert_eq!(fast.targeted_animation_repaints(), text_scale_before + 6);
    assert!(!fast.has_active_animations());
}

#[test]
fn targeted_repaint_matches_full_layout_for_custom_widget_scalar() {
    let build_tree = |ratio: f32| {
        let style = Style { width: Length::Pixels(80.0), height: Length::Pixels(20.0), ..Style::default() };
        let gauge = Node::new(
            Segment::Place(0),
            CustomAnimBox { target_ratio: ratio, motion: Transition::fast().into() },
            style,
            Vec::new(),
        );
        Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![gauge]))
    };

    let (mut fast, mut full) = mount_pair(|| build_tree(0.0));
    let _ = step_pair_prepare(&mut fast, &mut full, || build_tree(1.0), millis(10), "custom start");
    let before = fast.targeted_animation_repaints();
    for tick in 0..7 {
        let label = format!("custom scalar tick {tick}");
        let _ = step_pair_advance(&mut fast, &mut full, 16, &label);
    }
    assert_eq!(fast.targeted_animation_repaints(), before + 6);
    assert!(!fast.has_active_animations());
    let idle = fast.advance_time_millis(16);
    assert_eq!(idle.outcome, Outcome::Unchanged);
    assert!(idle.orders.orders().is_empty());
}

#[test]
fn reused_static_path_sweeps_untouched_custom_slots_while_cached_widgets_keep_baselines() {
    // Catches `NodeAnim.custom` leaking forever when a custom-animated widget's path is reused by a static
    // `Motion::Instant` widget, while ensuring `Listings`-cached custom widgets preserve their settled baselines.
    let style = Style { width: Length::Pixels(80.0), height: Length::Pixels(20.0), ..Style::default() };
    let build_with_custom = |ratio: f32, sibling_colour: Colour| {
        let gauge = Node::new(
            Segment::Place(0),
            CustomAnimBox { target_ratio: ratio, motion: Transition::fast().into() },
            style.clone(),
            Vec::new(),
        );
        let sibling =
            Node::new(Segment::Place(1), Column, Style { background: sibling_colour, ..style.clone() }, Vec::new());
        Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![gauge, sibling]))
    };

    let mut screen = screen();
    let mount = screen.prepare_at(build_with_custom(0.0, Colour::opaque(0.1, 0.1, 0.1)), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);
    assert_eq!(screen.unkept.animator.baseline_count(), 1, "custom widget must seed one custom baseline");

    // Mutate only the sibling so `Place(0)` hits the Listings cache without running `widget.draw`: its baseline must stay.
    let sibling_only = screen.prepare_at(build_with_custom(0.0, Colour::opaque(0.2, 0.2, 0.2)), &[], millis(20));
    let _ = answered(&mut screen, &sibling_only.orders, false);
    assert_eq!(
        screen.unkept.animator.baseline_count(),
        1,
        "Listings-cached custom widget must preserve its settled custom baseline",
    );

    // Changing the custom widget's target must still animate smoothly from the preserved baseline.
    let animate = screen.prepare_at(build_with_custom(1.0, Colour::opaque(0.2, 0.2, 0.2)), &[], millis(40));
    let _ = answered(&mut screen, &animate.orders, false);
    assert!(screen.has_active_animations(), "preserved baseline must start a smooth custom transition");

    // Now replace the entire tree with a single static `Column` at the same root `Place(0)` and no custom widgets.
    let static_tree = Tree::new(Node::new(Segment::Place(0), Column, style, Vec::new()));
    let replaced = screen.prepare_at(static_tree, &[], millis(500));
    let _ = answered(&mut screen, &replaced.orders, false);
    assert_eq!(
        screen.unkept.animator.baseline_count(),
        0,
        "reused static path must sweep untouched custom animation slots and drop its NodeAnim",
    );
    assert!(!screen.has_active_animations());
}

#[test]
fn targeted_repaint_falls_back_cleanly_on_translate_and_layer_count() {
    // 1. Translate emits Entry::Shift -> must fall back cleanly to full lay_out both while shifting and when returning to 0.
    let build_translate = |dx: f32| {
        let style = Style {
            width: Length::Pixels(60.0),
            height: Length::Pixels(20.0),
            background: rgb(80, 120, 200),
            translate: Vec2::new(dx, 0.0),
            transition: Transition::fast().into(),
            ..Style::default()
        };
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style::default(),
            vec![Node::new(Segment::Place(0), Stack, style, Vec::new())],
        ))
    };
    let (mut fast, mut full) = mount_pair(|| build_translate(0.0));
    let _ = step_pair_prepare(&mut fast, &mut full, || build_translate(24.0), millis(10), "translate start");
    let before = fast.targeted_animation_repaints();
    for tick in 0..7 {
        let label = format!("translate shift tick {tick}");
        let _ = step_pair_advance(&mut fast, &mut full, 16, &label);
    }
    assert_eq!(fast.targeted_animation_repaints(), before, "translate must fall back to full lay_out");
    let _ = step_pair_prepare(&mut fast, &mut full, || build_translate(0.0), millis(200), "translate back start");
    for tick in 0..7 {
        let label = format!("translate return tick {tick}");
        let _ = step_pair_advance(&mut fast, &mut full, 16, &label);
    }
    assert_eq!(fast.targeted_animation_repaints(), before, "translate return must fall back cleanly");
    assert!(!fast.has_active_animations());

    // 2. Background Colour::CLEAR -> opaque changes layer count (0 -> 1) -> must fall back cleanly.
    let build_appear = |bg: Colour| {
        let style = Style {
            width: Length::Pixels(60.0),
            height: Length::Pixels(20.0),
            background: bg,
            transition: Transition::fast().into(),
            ..Style::default()
        };
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style::default(),
            vec![Node::new(Segment::Place(0), Stack, style, Vec::new())],
        ))
    };
    let (mut fast_a, mut full_a) = mount_pair(|| build_appear(Colour::CLEAR));
    let _ = step_pair_prepare(&mut fast_a, &mut full_a, || build_appear(rgb(200, 80, 60)), millis(10), "appear start");
    let before_a = fast_a.targeted_animation_repaints();
    let step_0 = step_pair_advance(&mut fast_a, &mut full_a, 16, "appear tick 0 (0->1 layer)");
    let _ = answered(&mut fast_a, &step_0.orders, false);
    let _ = answered(&mut full_a, &step_0.orders, false);
    assert_eq!(fast_a.targeted_animation_repaints(), before_a, "0->1 layer count change must fall back");
    for tick in 1..7 {
        let label = format!("appear tick {tick}");
        let _ = step_pair_advance(&mut fast_a, &mut full_a, 16, &label);
    }
    assert!(fast_a.targeted_animation_repaints() > before_a, "subsequent frames after layer exists hit fast path");
}

#[test]
fn targeted_repaint_falls_back_cleanly_on_policy_switch() {
    // Policy switch Full -> Reduced mid-flight while node A animates scale and node B animates background.
    let build_policy = |active: bool| {
        let scale_style = Style {
            width: Length::Pixels(50.0),
            height: Length::Pixels(20.0),
            background: rgb(40, 80, 120),
            scale: if active {
                1.15
            } else {
                1.0
            },
            transition: Transition::fast().into(),
            ..Style::default()
        };
        let bg_style = Style {
            width: Length::Pixels(50.0),
            height: Length::Pixels(20.0),
            background: if active {
                rgb(200, 100, 50)
            } else {
                rgb(40, 80, 120)
            },
            transition: Transition::fast().into(),
            ..Style::default()
        };
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style::default(),
            vec![
                Node::new(Segment::Place(0), Stack, scale_style, Vec::new()),
                Node::new(Segment::Place(1), Stack, bg_style, Vec::new()),
            ],
        ))
    };
    let (mut fast_p, mut full_p) = mount_pair(|| build_policy(false));
    let _ = step_pair_prepare(&mut fast_p, &mut full_p, || build_policy(true), millis(10), "policy start");
    let _ = step_pair_advance(&mut fast_p, &mut full_p, 16, "policy tick 0");
    fast_p.set_motion_policy(MotionPolicy::Reduced);
    full_p.set_motion_policy(MotionPolicy::Reduced);
    let before_p = fast_p.targeted_animation_repaints();
    let _ = step_pair_advance(&mut fast_p, &mut full_p, 16, "policy tick after Reduced switch");
    assert_eq!(fast_p.targeted_animation_repaints(), before_p, "external settle from policy switch must fall back");
    let _ = step_pair_advance(&mut fast_p, &mut full_p, 16, "policy tick after Reduced settled");
    assert_eq!(fast_p.targeted_animation_repaints(), before_p + 1, "remaining colour track resumes targeted path");
}

#[cfg(not(target_arch = "wasm32"))]
fn bench_screen() -> Screen {
    let mut screen = Screen::new(Target::of::<Interface>(Frame::Main(id(0))), Viewport::window(1600, 1200, 1.0));
    let made = Made { mesh: id(1), program: id(2), fills: id(5), marks: id(6), uniforms: id(3), white: id(4) };
    screen.program = Program::Made(made);
    screen.metrics_read(Face::regular(Font::Mono), mono(), Vec::new());

    screen
}

#[cfg(not(target_arch = "wasm32"))]
fn build_2000_node_tree(label_text: &'static str, hovered_button_zero: bool) -> Tree {
    use crate::widgets::Row;

    let animated_style = Style {
        width: Length::Pixels(20.0),
        height: Length::Pixels(8.0),
        background: Colour::opaque(0.15, 0.2, 0.3),
        hover_background: Some(Colour::opaque(0.3, 0.5, 0.85)),
        transition: Transition::fast().into(),
        ..Style::default()
    };
    let hovered_style = Style { background: Colour::opaque(0.3, 0.5, 0.85), ..animated_style.clone() };
    let static_style = Style {
        width: Length::Pixels(20.0),
        height: Length::Pixels(8.0),
        background: Colour::opaque(0.12, 0.14, 0.18),
        ..Style::default()
    };
    let label_style = Style { font: Font::Mono, font_size: 12.0, colour: Colour::WHITE, ..Style::default() };

    let mut rows = Vec::with_capacity(101);
    rows.push(Node::new(Segment::Place(0), Text::new(Str::from_static(label_text)), label_style, Vec::new()));
    let mut leaf_index = 0_usize;
    for row_index in 0..100_u32 {
        let mut cells = Vec::with_capacity(20);
        for col_index in 0..20_u32 {
            let style = if leaf_index == 0 && hovered_button_zero {
                hovered_style.clone()
            } else if leaf_index < 200 {
                animated_style.clone()
            } else {
                static_style.clone()
            };
            cells.push(Node::new(Segment::Place(col_index), Stack, style, Vec::new()));
            leaf_index += 1;
        }
        rows.push(Node::new(Segment::Place(row_index + 1), Row, Style::default(), cells));
    }

    Tree::new(Node::new(Segment::Place(0), Column, Style::default(), rows))
}

#[cfg(not(target_arch = "wasm32"))]
fn build_1000_animating_tree(phase_a: bool, motion: Motion) -> Tree {
    use crate::widgets::Row;

    let style = if phase_a {
        Style {
            width: Length::Pixels(18.0),
            height: Length::Pixels(10.0),
            background: Colour::opaque(0.18, 0.28, 0.48),
            opacity: 1.0,
            translate: Vec2::new(0.0, 0.0),
            scale: 1.0,
            transition: motion,
            ..Style::default()
        }
    } else {
        Style {
            width: Length::Pixels(18.0),
            height: Length::Pixels(10.0),
            background: Colour::opaque(0.72, 0.35, 0.22),
            opacity: 0.45,
            translate: Vec2::new(6.0, -4.0),
            scale: 0.92,
            transition: motion,
            ..Style::default()
        }
    };

    let mut rows = Vec::with_capacity(50);
    for row_index in 0..50_u32 {
        let mut cells = Vec::with_capacity(20);
        for col_index in 0..20_u32 {
            cells.push(Node::new(Segment::Place(col_index), Stack, style.clone(), Vec::new()));
        }
        rows.push(Node::new(Segment::Place(row_index), Row, Style::default(), cells));
    }

    Tree::new(Node::new(Segment::Place(0), Column, Style::default(), rows))
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::print_stdout, clippy::disallowed_methods, clippy::cast_precision_loss)]
fn bench_idle_at_rest() {
    use std::time::Instant;

    let mut screen = bench_screen();
    let mount = screen.prepare_at(build_2000_node_tree("A000", false), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);
    assert!(!screen.has_active_animations());
    let initial_runs = screen.layout_runs();
    let mut total_orders = 0_usize;
    let frames = 200_u64;
    let started = Instant::now();
    for frame in 1..=frames {
        let prepared = screen.prepare_at(build_2000_node_tree("A000", false), &[], millis(frame * 16));
        total_orders += prepared.orders.orders().len();
    }
    let avg_us = started.elapsed().as_secs_f64() * 1e6 / (frames as f64);
    println!(
        "Scenario A (Idle at rest, 2000+ nodes, 200 transition-capable): avg={avg_us:.1} us/frame | active_tracks={} | taffy_delta={} | total_orders={total_orders}",
        screen.unkept.animator.active_track_count(),
        screen.layout_runs() - initial_runs,
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::print_stdout, clippy::disallowed_methods, clippy::cast_precision_loss)]
fn bench_static_paint_pass() {
    use std::time::Instant;

    let mut screen = bench_screen();
    let mount = screen.prepare_at(build_2000_node_tree("A000", false), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);
    let initial_runs = screen.layout_runs();
    let mut total_orders = 0_usize;
    let frames = 100_u64;
    let started = Instant::now();
    for frame in 1..=frames {
        let label = if frame % 2 == 0 {
            "A000"
        } else {
            "B000"
        };
        let prepared = screen.prepare_at(build_2000_node_tree(label, false), &[], millis(frame * 16));
        total_orders += prepared.orders.orders().len();
    }
    let avg_us = started.elapsed().as_secs_f64() * 1e6 / (frames as f64);
    println!(
        "Scenario B (Static paint pass, 2000+ nodes + 200 settled buttons + 1 text changing): avg={avg_us:.1} us/frame | taffy_delta={} | avg_orders={:.1}",
        screen.layout_runs() - initial_runs,
        (total_orders as f64) / (frames as f64),
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::print_stdout, clippy::disallowed_methods, clippy::cast_precision_loss)]
fn bench_single_hover_anim() {
    use std::time::{Duration, Instant};

    let mut screen = bench_screen();
    let mount = screen.prepare_at(build_2000_node_tree("A000", false), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);
    let initial_runs = screen.layout_runs();
    let initial_targeted = screen.targeted_animation_repaints();
    let mut total_orders = 0_usize;
    let mut active_frames = 0_u64;
    let mut max_tracks = 0_usize;
    let mut tick_elapsed = Duration::ZERO;
    let started = Instant::now();
    for cycle in 0..20_u64 {
        let hovered = cycle % 2 == 0;
        let trigger = screen.prepare_at(build_2000_node_tree("A000", hovered), &[], millis(cycle * 200));
        total_orders += trigger.orders.orders().len();
        for _ in 0..6 {
            let tick_start = Instant::now();
            let step = screen.advance_time_millis(16);
            tick_elapsed += tick_start.elapsed();
            total_orders += step.orders.orders().len();
            max_tracks = max_tracks.max(screen.unkept.animator.active_track_count());
            active_frames += 1;
        }
    }
    let total_frames = active_frames + 20;
    let avg_us = started.elapsed().as_secs_f64() * 1e6 / (total_frames as f64);
    let tick_us = tick_elapsed.as_secs_f64() * 1e6 / (active_frames as f64);
    println!(
        "Scenario C (1 active hover anim in 2000+ node tree): avg={avg_us:.1} us/frame | tick_avg={tick_us:.1} us/frame | targeted={} | max_tracks={max_tracks} | taffy_delta={} | avg_orders={:.2}",
        screen.targeted_animation_repaints() - initial_targeted,
        screen.layout_runs() - initial_runs,
        (total_orders as f64) / (total_frames as f64),
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::print_stdout, clippy::disallowed_methods, clippy::cast_precision_loss)]
fn bench_button_text_hover_anim() {
    use crate::widgets::Row;
    use aethereal_window::PointerEvent;
    use std::time::{Duration, Instant};

    let build_tree = || {
        let btn_style = Style {
            width: Length::Pixels(48.0),
            height: Length::Pixels(18.0),
            background: Colour::opaque(0.15, 0.2, 0.3),
            hover_background: Some(Colour::opaque(0.3, 0.5, 0.85)),
            transition: Transition::fast().into(),
            ..Style::default()
        };
        let label_style = Style {
            font: Font::Mono,
            font_size: 10.0,
            colour: Colour::opaque(0.75, 0.8, 0.88),
            hover_colour: Some(Colour::WHITE),
            transition: Transition::fast().into(),
            ..Style::default()
        };
        let static_style = Style {
            width: Length::Pixels(20.0),
            height: Length::Pixels(8.0),
            background: Colour::opaque(0.12, 0.14, 0.18),
            ..Style::default()
        };
        let mut rows = Vec::with_capacity(101);
        let btn_label = Node::new(Segment::Place(0), Text::new(Str::from_static("OK")), label_style, Vec::new());
        let btn = Node::new(Segment::Place(0), Button::new(Ev::Click(0)), btn_style, vec![btn_label]);
        rows.push(btn);
        for row_index in 0..100_u32 {
            let mut cells = Vec::with_capacity(20);
            for col_index in 0..20_u32 {
                cells.push(Node::new(Segment::Place(col_index), Stack, static_style.clone(), Vec::new()));
            }
            rows.push(Node::new(Segment::Place(row_index + 1), Row, Style::default(), cells));
        }

        Tree::new(Node::new(Segment::Place(0), Column, Style::default(), rows))
    };

    let mut screen = bench_screen();
    let mount = screen.prepare_at(build_tree(), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);
    let btn_hit = screen.hit_entry(&KeyPath::of(&[Segment::Place(0), Segment::Place(0)])).expect("btn hit");
    let initial_runs = screen.layout_runs();
    let initial_targeted = screen.targeted_animation_repaints();
    let mut total_orders = 0_usize;
    let mut tick_frames = 0_u64;
    let mut tick_elapsed = Duration::ZERO;
    for cycle in 0..20_u64 {
        let ev = if cycle % 2 == 0 {
            PointerEvent::PointerEntered
        } else {
            PointerEvent::PointerLeft
        };
        let _ = point(&mut screen, btn_hit, ev);
        let trigger = screen.prepare_last_at(&[], millis(cycle * 200));
        total_orders += trigger.orders.orders().len();
        for _ in 0..6 {
            let tick_start = Instant::now();
            let step = screen.advance_time_millis(16);
            tick_elapsed += tick_start.elapsed();
            total_orders += step.orders.orders().len();
            tick_frames += 1;
        }
    }
    let tick_us = tick_elapsed.as_secs_f64() * 1e6 / (tick_frames as f64);
    println!(
        "Scenario C-btn (Button {{ Text }} hover in 2000+ node tree): tick_avg={tick_us:.1} us/frame | targeted={} | taffy_delta={} | avg_orders={:.2}",
        screen.targeted_animation_repaints() - initial_targeted,
        screen.layout_runs() - initial_runs,
        (total_orders as f64) / ((tick_frames + 20) as f64),
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::print_stdout, clippy::disallowed_methods, clippy::cast_precision_loss)]
fn bench_1000_animating_ease() {
    use std::time::Instant;

    let mut screen = bench_screen();
    let mount = screen.prepare_at(build_1000_animating_tree(true, Transition::fast().into()), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);
    let initial_runs = screen.layout_runs();
    let mut total_orders = 0_usize;
    let mut max_tracks = 0_usize;
    let mut total_frames = 0_u64;
    let started = Instant::now();
    for cycle in 0..10_u64 {
        let phase_a = cycle % 2 == 1;
        let trigger =
            screen.prepare_at(build_1000_animating_tree(phase_a, Transition::fast().into()), &[], millis(cycle * 200));
        total_orders += trigger.orders.orders().len();
        max_tracks = max_tracks.max(screen.unkept.animator.active_track_count());
        total_frames += 1;
        for _ in 0..6 {
            let step = screen.advance_time_millis(16);
            total_orders += step.orders.orders().len();
            max_tracks = max_tracks.max(screen.unkept.animator.active_track_count());
            total_frames += 1;
        }
    }
    let avg_us = started.elapsed().as_secs_f64() * 1e6 / (total_frames as f64);
    println!(
        "Scenario D1 (1000 animating nodes, Transition::fast): avg={avg_us:.1} us/frame | max_tracks={max_tracks} | taffy_delta={} | avg_orders={:.1}",
        screen.layout_runs() - initial_runs,
        (total_orders as f64) / (total_frames as f64),
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::print_stdout, clippy::disallowed_methods, clippy::cast_precision_loss)]
fn bench_1000_animating_spring() {
    use std::time::Instant;

    let mut screen = bench_screen();
    let mount = screen.prepare_at(build_1000_animating_tree(true, Spring::snappy().into()), &[], millis(0));
    let _ = answered(&mut screen, &mount.orders, false);
    let initial_runs = screen.layout_runs();
    let mut total_orders = 0_usize;
    let mut max_tracks = 0_usize;
    let frames = 60_u64;
    let mut phase_a = true;
    let started = Instant::now();
    for frame in 0..frames {
        let now = millis((frame + 1) * 16);
        let prepared = if frame % 3 == 0 {
            phase_a = !phase_a;
            screen.prepare_at(build_1000_animating_tree(phase_a, Spring::snappy().into()), &[], now)
        } else {
            screen.advance_time_millis(16)
        };
        total_orders += prepared.orders.orders().len();
        max_tracks = max_tracks.max(screen.unkept.animator.active_track_count());
    }
    let avg_us = started.elapsed().as_secs_f64() * 1e6 / (frames as f64);
    println!(
        "Scenario D2 (1000 animating nodes, Spring::snappy retarget/3f): avg={avg_us:.1} us/frame | max_tracks={max_tracks} | taffy_delta={} | avg_orders={:.1}",
        screen.layout_runs() - initial_runs,
        (total_orders as f64) / (frames as f64),
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "a performance measurement, run by hand with --profile fast"]
fn animate_stress_bench() {
    bench_idle_at_rest();
    bench_static_paint_pass();
    bench_single_hover_anim();
    bench_button_text_hover_anim();
    bench_1000_animating_ease();
    bench_1000_animating_spring();
}

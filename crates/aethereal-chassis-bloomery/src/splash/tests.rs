use super::{
    ANIMATION_STEP_MILLIS, BootSplash, DismissBootSplash, INITIAL_DETAIL, INITIAL_PHASE, PROGRESS_RUNNER_WIDTH_PIXELS,
    PROGRESS_TRACK_WIDTH_PIXELS, REVEAL_DELAY_MILLIS, REVEAL_FADE_MILLIS, SplashLifecycle, SplashProgress, SplashState,
    SplashVisibility, UpdateBootSplash, clamp_progress,
};
use crate::tests::{Bench, pump_step};
use aethereal_actor::{Answered, Prepare, Render, Tick};
use aethereal_data::Str;
use aethereal_render::Renderer;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Host};
use aethereal_ui::InspectScreen;
use aethereal_window::Windows;
use core::time::Duration;

const MILLIS_TO_NANOS: u64 = 1_000_000;

fn splash_harness() -> Result<Harness<Bench>, Unheard> {
    let engine = EngineSettings { mail_bytes: 1 << 24, read_limit: 1 << 24, ..Default::default() };
    let program = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(engine)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<BootSplash>()
        .draws::<(BootSplash,)>();
    let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;

    Harness::over(built)
}

#[test]
fn initial_state_shows_ground_only_until_reveal_threshold_millis() {
    // Catches warm-start visual flicker (revealing before 200 millis) or failing to reveal and reach full opacity
    // once startup crosses the anti-flicker delay.
    let mut state = SplashState::initial();
    assert_eq!(state.lifecycle(), SplashLifecycle::Active);
    assert_eq!(state.visibility(), SplashVisibility::GroundOnly);
    assert_eq!(state.phase().as_str(), INITIAL_PHASE);
    assert_eq!(state.detail().as_str(), INITIAL_DETAIL);
    assert!(!state.is_revealed());

    assert!(!state.advance_tick(10 * MILLIS_TO_NANOS));
    assert!(!state.advance_tick((10 + REVEAL_DELAY_MILLIS - 1) * MILLIS_TO_NANOS));
    assert_eq!(state.visibility(), SplashVisibility::GroundOnly);

    assert!(state.advance_tick((10 + REVEAL_DELAY_MILLIS) * MILLIS_TO_NANOS));
    assert!(state.is_revealed());
    let first_opacity = state.reveal_opacity();
    assert!(first_opacity > 0.0 && first_opacity < 1.0, "expected partial fade-in opacity, got {first_opacity}");

    let full_nanos = (10 + REVEAL_DELAY_MILLIS + REVEAL_FADE_MILLIS) * MILLIS_TO_NANOS;
    assert!(state.advance_tick(full_nanos));
    assert_eq!(state.visibility(), SplashVisibility::Revealed { opacity: 1.0 });
}

#[test]
fn progress_clamps_out_of_bounds_and_nan_values() {
    // Catches negative, NaN, or >1.0 progress fractions overflowing the bar track or poisoning state.
    assert_eq!(clamp_progress(-0.5), 0.0);
    assert_eq!(clamp_progress(f32::NEG_INFINITY), 0.0);
    assert_eq!(clamp_progress(f32::NAN), 0.0);
    assert_eq!(clamp_progress(0.42), 0.42);
    assert_eq!(clamp_progress(1.75), 1.0);
    assert_eq!(clamp_progress(f32::INFINITY), 1.0);

    let mut state = SplashState::initial();
    assert!(state.apply_update(UpdateBootSplash {
        phase: Str::from_static("Compiling Studio runtime…"),
        detail: Str::from_static("Building modules"),
        progress: Some(1.4),
    }));
    assert_eq!(state.progress(), SplashProgress::Determinate { fraction: 1.0 });

    assert!(state.apply_update(UpdateBootSplash {
        phase: Str::from_static("Compiling Studio runtime…"),
        detail: Str::from_static("Building modules"),
        progress: Some(f32::NAN),
    }));
    assert_eq!(state.progress(), SplashProgress::Determinate { fraction: 0.0 });

    assert!(state.apply_update(UpdateBootSplash::compiling_runtime()));
    assert!(matches!(state.progress(), SplashProgress::Indeterminate { .. }));
    let runner_x = state.runner_offset_pixels();
    assert!(
        (-PROGRESS_RUNNER_WIDTH_PIXELS..=PROGRESS_TRACK_WIDTH_PIXELS).contains(&runner_x),
        "indeterminate runner offset out of track bounds: {runner_x}"
    );
}

#[test]
fn tick_animation_paces_updates_to_animation_step_millis() {
    // Catches busy 120 Hz redraws during splash animations by confirming intermediate ticks shorter than
    // `ANIMATION_STEP_MILLIS` report no visual change while full step intervals advance smoothly.
    let mut state = SplashState::initial();
    assert!(!state.advance_tick(0));
    assert!(state.advance_tick(REVEAL_DELAY_MILLIS * MILLIS_TO_NANOS));
    let phase_at_reveal = state.blossom_phase();

    let too_soon = (REVEAL_DELAY_MILLIS + ANIMATION_STEP_MILLIS - 1) * MILLIS_TO_NANOS;
    assert!(!state.advance_tick(too_soon));
    assert_eq!(state.blossom_phase(), phase_at_reveal);

    let next_step = (REVEAL_DELAY_MILLIS + ANIMATION_STEP_MILLIS) * MILLIS_TO_NANOS;
    assert!(state.advance_tick(next_step));
    assert!(state.blossom_phase() > phase_at_reveal);
}

#[test]
fn dismiss_transitions_to_dismissed_and_ignores_subsequent_updates_and_ticks() {
    // Catches late status updates or stray ticks reviving a dismissed boot splash.
    let mut state = SplashState::initial();
    assert!(!state.advance_tick(0));
    assert!(state.advance_tick(REVEAL_DELAY_MILLIS * MILLIS_TO_NANOS));
    assert!(state.is_revealed());

    assert!(state.dismiss());
    assert_eq!(state.lifecycle(), SplashLifecycle::Dismissed);
    assert!(!state.is_active());
    assert!(!state.is_revealed());
    assert!(!state.dismiss(), "second dismiss is a no-op");

    assert!(!state.apply_update(UpdateBootSplash::compiling_runtime()));
    assert!(!state.advance_tick((REVEAL_DELAY_MILLIS + 500) * MILLIS_TO_NANOS));
    assert!(!state.is_revealed());
}

#[test]
fn boot_splash_actor_reveals_updates_without_layout_shift_and_closes_cleanly_on_dismiss() -> Result<(), Unheard> {
    // Catches native BootSplash failing to draw `#0e0f12` ground immediately, flickering before 200 millis, shifting
    // layout across phase copy updates, tripping UI audit checks, or staying alive after DismissBootSplash.
    let mut harness = splash_harness()?;
    let splash = harness.root::<BootSplash>();

    pump_step(&mut harness, Duration::from_millis(16));
    pump_step(&mut harness, Duration::from_millis(16));
    let asked = harness.ask(splash, &InspectScreen::default())?;
    let Answered::Yes(initial_report) = harness.answer(asked)? else {
        panic!("BootSplash did not answer initial InspectScreen");
    };
    assert!(initial_report.findings.is_empty(), "initial ground had layout findings: {:?}", initial_report.findings);
    assert!(initial_report.nodes.iter().any(|node| node.name.as_deref() == Some("boot_splash_ground")));
    assert!(
        !initial_report.nodes.iter().any(|node| node.name.as_deref() == Some("boot_splash_lockup")),
        "lockup must stay hidden before anti-flicker reveal delay"
    );

    for _ in 0..10 {
        pump_step(&mut harness, Duration::from_millis(40));
    }
    let asked = harness.ask(splash, &InspectScreen::default())?;
    let Answered::Yes(revealed_report) = harness.answer(asked)? else {
        panic!("BootSplash did not answer revealed InspectScreen");
    };
    assert!(revealed_report.findings.is_empty(), "revealed splash had layout findings: {:?}", revealed_report.findings);
    let initial_lockup = revealed_report
        .nodes
        .iter()
        .find(|node| node.name.as_deref() == Some("boot_splash_lockup"))
        .expect("lockup revealed after 200 millis");
    let phase_node = revealed_report
        .nodes
        .iter()
        .find(|node| node.name.as_deref() == Some("boot_splash_phase"))
        .expect("phase headline present");
    assert_eq!(phase_node.text.as_str(), INITIAL_PHASE);
    assert!(revealed_report.nodes.iter().any(|node| node.name.as_deref() == Some("boot_splash_indeterminate")));

    harness.tell(splash, &UpdateBootSplash::compiling_runtime())?;
    pump_step(&mut harness, Duration::from_millis(40));
    let asked = harness.ask(splash, &InspectScreen::default())?;
    let Answered::Yes(compiling_report) = harness.answer(asked)? else {
        panic!("BootSplash did not answer compiling InspectScreen");
    };
    assert!(
        compiling_report.findings.is_empty(),
        "compiling splash had layout findings: {:?}",
        compiling_report.findings
    );
    let compiling_lockup = compiling_report
        .nodes
        .iter()
        .find(|node| node.name.as_deref() == Some("boot_splash_lockup"))
        .expect("lockup stays present");
    assert_eq!(compiling_lockup.rect.min.x, initial_lockup.rect.min.x, "lockup shifted horizontally on text change");
    assert_eq!(
        compiling_lockup.rect.width(),
        initial_lockup.rect.width(),
        "lockup changed width on status text change"
    );

    let opening = UpdateBootSplash::opening_workspace(Str::from_static("Restoring pinned Studio stages"), 0.9);
    harness.tell(splash, &opening)?;
    pump_step(&mut harness, Duration::from_millis(40));
    let asked = harness.ask(splash, &InspectScreen::default())?;
    let Answered::Yes(opening_report) = harness.answer(asked)? else {
        panic!("BootSplash did not answer opening InspectScreen");
    };
    assert!(opening_report.findings.is_empty(), "opening splash had layout findings: {:?}", opening_report.findings);
    assert!(opening_report.nodes.iter().any(|node| node.name.as_deref() == Some("boot_splash_progress")));

    harness.tell(splash, &DismissBootSplash)?;
    pump_step(&mut harness, Duration::from_millis(16));
    pump_step(&mut harness, Duration::from_millis(16));

    assert!(
        matches!(harness.state(splash), Err(Unheard::NoState)),
        "BootSplash should close itself cleanly on DismissBootSplash"
    );

    Ok(())
}

//! What moves by itself ticks only while it moves: a stage hidden or paused, and the void behind a window the person has
//! left, handle no `Tick`, as each one costs a turn, and a screen's whole view built again (ADR-0056).

use crate::tests::{Bench, program, run, ticks_of, void_of, window_hears, window_of};
use aethereal_actor::ActorRef;
use aethereal_bloomery_backdrop::{AMBIENT_STEP_NANOS, Attention};
use aethereal_bloomery_pong::Pong;
use aethereal_bloomery_sandbox::Sandbox;
use aethereal_bloomery_stage::{BackdropControl, StageControl, StagePlayback};
use aethereal_data::{ActorId, text};
use aethereal_render::frame::Frame;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{PinConfig, PinMode, PinName, Viewport};
use aethereal_window::Event;

/// Frames enough to tell a stage that ticks from one that does not.
const FRAMES: u32 = 5;

/// The config of a stage pinned on the bench's window as `name`.
fn pinned(harness: &mut Harness<Bench>, name: &'static str) -> Result<PinConfig, Unheard> {
    let frame = Frame::Main(window_of(harness)?);

    Ok(PinConfig { frame, viewport: Viewport::window(960, 640, 1.0), name: PinName::new(name), mode: PinMode::Live })
}

/// Asserts that the actor `actor` ticks every frame when `is_ticking`, and in none otherwise, once what it was last
/// told is taken in.
fn assert_ticks(harness: &mut Harness<Bench>, actor: ActorId, is_ticking: bool, when: &str) {
    run(harness, 2);
    let expected = if is_ticking {
        FRAMES as usize
    } else {
        0
    };

    assert_eq!(ticks_of(harness, actor, FRAMES), expected, "{when}");
}

#[test]
fn pong_ticks_only_while_a_match_is_played_before_the_person() -> Result<(), Unheard> {
    // Catches Pong ticking behind another tab, on its title, or while paused, each of which builds its whole view every
    // frame; and one that is not woken by each way a match goes on, so the ball hangs still.
    let mut harness = program()?;
    let config = pinned(&mut harness, "pong")?;
    harness.add_root::<Pong>(&1, config)?;
    let pong: ActorRef<Pong> = harness.keyed(&1);
    let id = pong.id();
    assert_ticks(&mut harness, id, false, "hidden, on its title");

    harness.tell(pong, &StageControl::SetActive(true))?;
    assert_ticks(&mut harness, id, false, "shown, on its title");
    harness.tell(pong, &StageControl::TriggerAction(text!("playing")))?;
    assert_ticks(&mut harness, id, true, "shown, in a match");

    harness.tell(pong, &StagePlayback::SetPaused(true))?;
    assert_ticks(&mut harness, id, false, "held by the studio's playback");
    harness.tell(pong, &StagePlayback::SetPaused(false))?;
    assert_ticks(&mut harness, id, true, "let go on by the studio's playback");

    harness.tell(pong, &StageControl::SetActive(false))?;
    assert_ticks(&mut harness, id, false, "hidden in the middle of a match");
    harness.tell(pong, &StageControl::SetActive(true))?;
    assert_ticks(&mut harness, id, true, "shown again in the middle of a match");

    harness.tell(pong, &StageControl::TriggerAction(text!("game_over")))?;
    assert_ticks(&mut harness, id, false, "after the match");

    Ok(())
}

#[test]
fn the_particle_sandbox_ticks_only_while_shown_and_not_paused() -> Result<(), Unheard> {
    // Catches the sandbox ticking behind another tab or while paused, and one that stays still once shown or let go on.
    let mut harness = program()?;
    let config = pinned(&mut harness, "sandbox")?;
    harness.add_root::<Sandbox>(&1, config)?;
    let sandbox: ActorRef<Sandbox> = harness.keyed(&1);
    let id = sandbox.id();
    assert_ticks(&mut harness, id, false, "hidden");

    harness.tell(sandbox, &StageControl::SetActive(true))?;
    assert_ticks(&mut harness, id, true, "shown");
    harness.tell(sandbox, &StagePlayback::SetPaused(true))?;
    assert_ticks(&mut harness, id, false, "paused");
    harness.tell(sandbox, &StagePlayback::SetPaused(false))?;
    assert_ticks(&mut harness, id, true, "let go on");
    harness.tell(sandbox, &StageControl::SetActive(false))?;
    assert_ticks(&mut harness, id, false, "hidden again");

    Ok(())
}

#[test]
fn the_void_stands_still_while_the_window_has_no_keyboard_and_goes_on_from_there() -> Result<(), Unheard> {
    // Catches an ocean that keeps drawing thirty frames a second behind the window the person went to, one that never
    // moves again once they are back, and one that leaps ahead by all the time they were away.
    let mut harness = program()?;
    let void = void_of(&mut harness)?;
    let id = void.id();
    assert_ticks(&mut harness, id, true, "the window has the keyboard as it opens");

    window_hears(&mut harness, Event::FocusLost)?;
    assert_ticks(&mut harness, id, false, "the person is at another window");
    assert_eq!(harness.state(void)?.attention(), Attention::Away);
    let left_at = harness.state(void)?.last_uniform_nanos();
    run(&mut harness, 600);

    window_hears(&mut harness, Event::FocusGained)?;
    assert_ticks(&mut harness, id, true, "the person is back");
    let moved = harness.state(void)?.last_uniform_nanos() - left_at;
    assert!(moved > 0, "the ocean moves again");
    assert!(moved < 10 * AMBIENT_STEP_NANOS, "it went on from where it stood, not {moved} nanoseconds ahead");

    Ok(())
}

#[test]
fn a_void_covered_while_the_person_is_away_waits_for_both_to_end() -> Result<(), Unheard> {
    // Catches either reason to stand still forgotten as the other ends: a covered ocean drawing because the window got
    // the keyboard back, or one moving behind another window because what covered it went.
    let mut harness = program()?;
    let void = void_of(&mut harness)?;
    let id = void.id();
    run(&mut harness, 2);

    window_hears(&mut harness, Event::FocusLost)?;
    run(&mut harness, 1);
    harness.tell(void, &BackdropControl::SetVisible(false))?;
    window_hears(&mut harness, Event::FocusGained)?;
    assert_ticks(&mut harness, id, false, "covered, and the person is back");

    window_hears(&mut harness, Event::FocusLost)?;
    run(&mut harness, 1);
    harness.tell(void, &BackdropControl::SetVisible(true))?;
    assert_ticks(&mut harness, id, false, "uncovered, and the person is away");

    window_hears(&mut harness, Event::FocusGained)?;
    assert_ticks(&mut harness, id, true, "uncovered, and the person is back");

    Ok(())
}

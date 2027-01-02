//! What stops a session's turns: a provider's passing refusal, the most turns a prompt may take, and a cancellation.

use crate::harness::{Engine, NOW};
use crate::programs::{FanOut, Looper, OPEN_AT_MILLIS, Throttled};
use crate::{Opening, completions, open, prompt, session_id, state, turn_inputs};
use aethereal_actor::WallTime;
use aethereal_bloomery_journal::{Batch, Cause, Seq};
use aethereal_bloomery_llm::{
    ContentBlock, LlmTurnDispatched, LlmTurnReceived, PauseReason, SessionCancelled, SessionPaused,
    SessionRetryRequested, SessionStatus, ToolWaveDispatched, TurnStopReason,
};
use aethereal_bloomery_program::{Memoized, Program, Transition};
use aethereal_data::text;
use aethereal_substrate::harness::Unheard;
use std::slice;

/// The provider turns the log holds of the session `name`.
fn dispatched(engine: &mut Engine, name: &str) -> Result<Vec<LlmTurnDispatched>, Unheard> {
    Ok(engine
        .events::<LlmTurnDispatched>()?
        .into_iter()
        .filter(|(_, dispatched)| *dispatched.session == *name)
        .map(|(_, dispatched)| dispatched)
        .collect())
}

#[test]
fn a_rate_limit_pauses_the_session_and_a_retry_once_it_lifts_completes_it() -> Result<(), Unheard> {
    // Catches a rate limit that faults the session, a pause that a prompt or an early retry slips past, a retry that
    // asks for another turn than the one refused, a retried turn reused rather than run again, and a retry of a session
    // not paused that asks for a turn.
    let mut engine = Engine::new()?;
    open::<Throttled>(&mut engine, "throttled", &Opening::of(&[]))?;
    engine.seed(&[prompt("throttled", "Hello.")])?;

    let paused = engine.events::<SessionPaused>()?;
    let [(_, SessionPaused { reason: PauseReason::RateLimited { retry_after_millis, .. }, .. })] = paused.as_slice()
    else {
        panic!("the session pauses on the rate limit, not {paused:?}");
    };
    let wait = OPEN_AT_MILLIS - NOW.millis();
    assert_eq!(*retry_after_millis, Some(wait));
    assert!(matches!(state(&mut engine, "throttled")?.status(), SessionStatus::Paused(_)));
    engine.seed(&[prompt("throttled", "Are you there?")])?;
    assert_eq!(dispatched(&mut engine, "throttled")?.len(), 1, "a paused session takes no prompt");

    let retry = SessionRetryRequested { session: session_id("throttled") };
    engine.seed(slice::from_ref(&retry))?;
    assert_eq!(engine.events::<SessionPaused>()?.len(), 2, "a retry before the limit lifts pauses again");
    engine.set_wall_time(WallTime::from_millis(OPEN_AT_MILLIS));
    engine.seed(slice::from_ref(&retry))?;

    let completed = completions(&mut engine, "throttled")?;
    let [completed] = completed.as_slice() else {
        panic!("the prompt's turns end once, not {completed:?}");
    };
    assert_eq!(completed.stop_reason, TurnStopReason::EndTurn);
    assert_eq!(completed.assistant_text.as_str(), "made it");
    let turns = dispatched(&mut engine, "throttled")?;
    assert_eq!(turns.len(), 3);
    assert!(turns.iter().all(|turn| turn.turn_index == 0), "every retry asks for the turn refused");
    assert!(turns.windows(2).all(|pair| pair[0].input == pair[1].input), "with the same prompt");
    assert!(engine.events::<Memoized>()?.is_empty(), "a sampled provider runs again on each retry");

    engine.seed(&[retry])?;
    assert_eq!(dispatched(&mut engine, "throttled")?.len(), 3, "a retry of an idle session asks for nothing");

    Ok(())
}

#[test]
fn a_prompt_stops_at_its_most_turns_and_the_next_answers_the_calls_left() -> Result<(), Unheard> {
    // Catches a turn limit that is not kept, so a model that always calls a tool runs forever; a limit counted across
    // prompts rather than within one; and the calls of the last turn left unanswered, which a provider refuses on the
    // next prompt.
    let mut engine = Engine::new()?;
    open::<Looper>(&mut engine, "looper", &Opening::of(&[("a.txt", "alpha")]).turns(3))?;
    engine.seed(&[prompt("looper", "Go on.")])?;

    let completed = completions(&mut engine, "looper")?;
    let [completed] = completed.as_slice() else {
        panic!("the prompt's turns end once, not {completed:?}");
    };
    assert_eq!(completed.stop_reason, TurnStopReason::MaxTurns);
    assert_eq!(dispatched(&mut engine, "looper")?.len(), 3);
    assert_eq!(engine.events::<ToolWaveDispatched>()?.len(), 2, "the last turn's call is not run");

    engine.seed(&[prompt("looper", "Again.")])?;
    assert_eq!(dispatched(&mut engine, "looper")?.len(), 6, "the next prompt has turns of its own");
    let inputs = turn_inputs(&mut engine, "looper")?;
    let Some(opening) = inputs.get(3).and_then(|input| input.messages.last()) else {
        panic!("the next prompt is sent");
    };
    let [ContentBlock::ToolResult { tool_use_id, is_error: true, .. }, ContentBlock::Text(text)] =
        opening.content.as_slice()
    else {
        panic!("the next prompt answers the call left first: {opening:?}");
    };
    assert_eq!(tool_use_id.as_str(), "list-2");
    assert_eq!(text.as_str(), "Again.");

    Ok(())
}

#[test]
fn a_cancelled_session_runs_nothing_after_its_cancellation() -> Result<(), Unheard> {
    // Catches a cancellation that the turn already asked for slips past, so its answer is recorded and its tools run,
    // and a cancelled session that takes a later prompt.
    let mut engine = Engine::new()?;
    let mut batch = Batch::new();
    let files = [("a.txt", "alpha"), ("b.txt", "beta"), ("c.txt", "gamma")];
    let (opened, _) = Opening::of(&files).stage::<FanOut>("cancelled", &mut batch);
    let cancelled = SessionCancelled { session: session_id("cancelled"), reason: text!("changed my mind") };
    assert_eq!(batch.event(&opened, Cause::Seed), Ok(()));
    assert_eq!(batch.event(&prompt("cancelled", "Read the files."), Cause::Seed), Ok(()));
    assert_eq!(batch.event(&cancelled, Cause::Seed), Ok(()));
    engine.commit(&batch)?;

    // The prompt was taken before the cancellation, so its turn was asked for and ran; nothing followed it.
    assert_eq!(dispatched(&mut engine, "cancelled")?.len(), 1);
    let provider_runs = engine.events::<Transition>()?;
    assert_eq!(provider_runs.iter().filter(|(_, run)| run.program.name == FanOut::NAME).count(), 1);
    assert!(engine.events::<LlmTurnReceived>()?.is_empty());
    assert!(engine.events::<ToolWaveDispatched>()?.is_empty());
    assert!(matches!(state(&mut engine, "cancelled")?.status(), SessionStatus::Cancelled { .. }));

    engine.seed(&[prompt("cancelled", "Read them now.")])?;
    assert_eq!(dispatched(&mut engine, "cancelled")?.len(), 1);

    Ok(())
}

#[test]
fn a_session_cancelled_between_its_request_and_its_opening_opens_cancelled() -> Result<(), Unheard> {
    // Catches a cancel recorded ahead of the opening it is for passed over, so the session opens idle and its provider
    // is asked for a turn.
    let mut engine = Engine::new()?;
    let asked = Cause::Entry(Seq::new(1));
    let cancelled = SessionCancelled { session: session_id("late"), reason: text!("changed my mind") };
    engine.seed(&[prompt("another", "The request the opening answers.")])?;
    engine.seed(&[cancelled])?;
    let mut batch = Batch::new();
    let (opened, _) = Opening::of(&[("a.txt", "alpha")]).stage::<FanOut>("late", &mut batch);
    assert_eq!(batch.event(&opened, asked), Ok(()));
    assert_eq!(batch.event(&prompt("late", "Read the file."), asked), Ok(()));
    engine.commit(&batch)?;

    let status = state(&mut engine, "late")?.status();
    assert_eq!(status, SessionStatus::Cancelled { reason: text!("changed my mind") });
    assert!(dispatched(&mut engine, "late")?.is_empty());

    Ok(())
}

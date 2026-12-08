//! Tool calls that fail, told to the model as errors it can correct rather than ending the session.

use crate::harness::Engine;
use crate::programs::{Clumsy, results};
use crate::{Opening, completions, open, prompt, state, turn_inputs};
use aethereal_bloomery_llm::{SessionFaulted, SessionStatus, ToolWaveDispatched, TurnStopReason};
use aethereal_substrate::harness::Unheard;

#[test]
fn an_unknown_tool_bad_arguments_and_a_failed_run_are_told_and_the_model_recovers() -> Result<(), Unheard> {
    // Catches a call of an unknown tool, or with arguments its program does not take, that faults the session or is
    // never answered, a run's fault that ends the session rather than being told to the model, and results of a wave
    // with refused calls told out of the order the model called.
    let mut engine = Engine::new()?;
    open::<Clumsy>(&mut engine, "clumsy", &Opening::of(&[("a.txt", "alpha")]))?;
    engine.seed(&[prompt("clumsy", "Read a file.")])?;

    let waves = engine.events::<ToolWaveDispatched>()?;
    let Some((_, first)) = waves.first() else {
        panic!("the first turn's calls are dispatched");
    };
    assert_eq!(first.calls.len(), 1, "only the call of an offered tool on good arguments runs");
    assert_eq!(first.immediate_errors.len(), 2, "the other two are answered at once");

    let inputs = turn_inputs(&mut engine, "clumsy")?;
    let Some(second) = inputs.get(1) else {
        panic!("the model is asked again");
    };
    let told = results(second);
    let [(unknown, true), (malformed, true), (missing, true)] = told.as_slice() else {
        panic!("every call is told it failed, in the order called: {told:?}");
    };
    assert_eq!(unknown, "the session offers no tool frobnicate");
    assert!(malformed.starts_with("the arguments do not fit tool read_file"), "{malformed}");
    assert_eq!(missing, "no file at missing.txt");

    let completed = completions(&mut engine, "clumsy")?;
    let [completed] = completed.as_slice() else {
        panic!("the prompt's turns end once, not {completed:?}");
    };
    assert_eq!(completed.stop_reason, TurnStopReason::EndTurn);
    assert_eq!(completed.assistant_text.as_str(), r#"{"path":"a.txt","text":"alpha"}"#);
    assert!(engine.events::<SessionFaulted>()?.is_empty());
    assert_eq!(state(&mut engine, "clumsy")?.status(), SessionStatus::Idle);

    Ok(())
}

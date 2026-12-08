//! What is not an answer, through the API: a rate limit paused and retried, an overlong prompt paused for compaction,
//! a bad key and a malformed answer ending the session.

use super::{UNCACHED, engine, message, open, response};
use crate::{completions, prompt, session_id, state};
use aethereal_bloomery_llm::{
    PauseReason, SessionFaulted, SessionPaused, SessionRetryRequested, SessionStatus, TurnStopReason,
};
use aethereal_substrate::harness::Unheard;

/// The API's error body of `kind` saying `message`.
fn error(kind: &str, message: &str) -> String {
    format!(r#"{{"type":"error","error":{{"type":"{kind}","message":"{message}"}}}}"#)
}

#[test]
fn a_rate_limit_pauses_with_its_wait_and_a_retry_completes() -> Result<(), Unheard> {
    // Catches a rate limit that ends the session, its `retry-after` lost or read in the wrong unit, and a retry that
    // does not ask the API again.
    let mut engine = engine()?;
    open(&mut engine, "limited", &[], |_| {})?;
    engine.seed(&[prompt("limited", "Hello.")])?;
    engine.serve(&response(429, &[("retry-after", "7")], &error("rate_limit_error", "Slow down.")))?;

    let paused = engine.events::<SessionPaused>()?;
    let [(_, SessionPaused { reason: PauseReason::RateLimited { retry_after_millis, detail }, .. })] =
        paused.as_slice()
    else {
        panic!("the session pauses for the rate limit: {paused:?}");
    };
    assert_eq!(*retry_after_millis, Some(7000));
    assert_eq!(detail.as_str(), "429 rate_limit_error: Slow down.");

    engine.seed(&[SessionRetryRequested { session: session_id("limited") }])?;
    engine.serve(&message(r#"{"type":"text","text":"Hello again."}"#, "end_turn", UNCACHED))?;
    let completed = completions(&mut engine, "limited")?;
    let [completed] = completed.as_slice() else {
        panic!("the retried prompt ends once: {completed:?}");
    };
    assert_eq!(completed.stop_reason, TurnStopReason::EndTurn);
    assert_eq!(completed.assistant_text.as_str(), "Hello again.");
    assert_eq!(state(&mut engine, "limited")?.status(), SessionStatus::Idle);

    Ok(())
}

#[test]
fn an_overlong_prompt_pauses_and_a_bad_key_or_a_malformed_answer_faults() -> Result<(), Unheard> {
    // Catches an overlong prompt ending the session rather than pausing it for compaction, a bad key paused as if it
    // would pass, and a malformed answer taken as an empty one.
    let mut engine = engine()?;
    for name in ["overlong", "unauthorized", "malformed"] {
        open(&mut engine, name, &[], |_| {})?;
    }

    engine.seed(&[prompt("overlong", "Hello.")])?;
    let too_long = error("invalid_request_error", "prompt is too long: 210000 tokens > 200000 maximum");
    engine.serve(&response(400, &[], &too_long))?;
    let paused = engine.events::<SessionPaused>()?;
    let [(_, SessionPaused { reason: PauseReason::ContextLengthExceeded { detail }, .. })] = paused.as_slice() else {
        panic!("the session pauses for compaction: {paused:?}");
    };
    assert!(detail.starts_with("400 invalid_request_error: prompt is too long"), "{detail}");

    engine.seed(&[prompt("unauthorized", "Hello.")])?;
    engine.serve(&response(401, &[], &error("authentication_error", "invalid x-api-key")))?;
    engine.seed(&[prompt("malformed", "Hello.")])?;
    engine.serve(&response(200, &[], r#"{"content":"not blocks","stop_reason":"end_turn"}"#))?;

    let faulted = engine.events::<SessionFaulted>()?;
    let details: Vec<(&str, &str)> =
        faulted.iter().map(|(_, faulted)| (&*faulted.session, faulted.detail.as_str())).collect();
    let [("unauthorized", unauthorized), ("malformed", malformed)] = details.as_slice() else {
        panic!("the bad key and the malformed answer fault their sessions: {details:?}");
    };
    assert!(unauthorized.contains("401 authentication_error: invalid x-api-key"), "{unauthorized}");
    assert!(malformed.contains("not a message"), "{malformed}");
    for name in ["unauthorized", "malformed"] {
        assert!(matches!(state(&mut engine, name)?.status(), SessionStatus::Faulted { .. }), "{name}");
    }

    Ok(())
}

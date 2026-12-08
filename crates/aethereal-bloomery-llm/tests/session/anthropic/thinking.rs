//! Reasoning through the API: signed reasoning and redacted reasoning echoed back across a tool's call, and sampling
//! left off beside it.

use super::{UNCACHED, body, engine, message, open};
use crate::{completions, prompt};
use aethereal_bloomery_llm::{
    ContentBlock, LlmTurnReceived, ReasoningEffort, SamplingConfig, ThinkingConfig, TurnStopReason,
};
use aethereal_substrate::harness::Unheard;

#[test]
fn reasoning_is_echoed_back_across_a_tool_call_without_sampling() -> Result<(), Unheard> {
    // Catches a signature lost between turns, which the API refuses; redacted reasoning dropped or rewritten rather
    // than kept as an opaque block of the API's; and temperature sent beside reasoning, which the API refuses.
    let mut engine = engine()?;
    open(&mut engine, "think", &[("a.txt", "alpha")], |builder| {
        builder.thinking(ThinkingConfig::Effort(ReasoningEffort::High)).sampling(SamplingConfig {
            temperature_millis: Some(700),
            top_p_millis: Some(900),
            stop_sequences: vec![],
        });
    })?;
    engine.seed(&[prompt("think", "What is in the workspace?")])?;

    let reasoned = concat!(
        r#"{"type":"thinking","thinking":"I should list it.","signature":"c2lnbmVk"},"#,
        r#"{"type":"redacted_thinking","data":"ZW5jcnlwdGVk"},"#,
        r#"{"type":"tool_use","id":"toolu_list","name":"list_tree","input":{}}"#
    );
    let (_, first) = engine.serve(&message(reasoned, "tool_use", UNCACHED))?;
    let first_body = body(&first);
    assert!(first_body.contains(r#""thinking":{"type":"adaptive"},"output_config":{"effort":"high"}"#), "{first_body}");
    assert!(!first_body.contains("temperature") && !first_body.contains("top_p"), "{first_body}");

    let received = engine.events::<LlmTurnReceived>()?;
    let Some((_, received)) = received.first() else {
        panic!("the first turn is received");
    };
    let [ContentBlock::Thinking { signature: Some(signature), .. }, ContentBlock::Opaque { tag, .. }, _] =
        received.assistant_message.content.as_slice()
    else {
        panic!("the reasoning is read into its blocks: {:?}", received.assistant_message.content);
    };
    assert_eq!((signature.as_str(), tag.as_str()), ("c2lnbmVk", "anthropic"));

    let (_, second) = engine.serve(&message(r#"{"type":"text","text":"a.txt"}"#, "end_turn", UNCACHED))?;
    let echoed = concat!(
        r#"{"role":"assistant","content":[{"type":"thinking","thinking":"I should list it.","signature":"c2lnbmVk"},"#,
        r#"{"data":"ZW5jcnlwdGVk","type":"redacted_thinking"},"#,
        r#"{"type":"tool_use","id":"toolu_list","name":"list_tree","input":{}}]}"#
    );
    assert!(body(&second).contains(echoed), "{second}");
    assert!(!body(&second).contains("temperature"), "{second}");

    let completed = completions(&mut engine, "think")?;
    assert_eq!(completed.iter().map(|completed| completed.stop_reason).collect::<Vec<_>>(), [TurnStopReason::EndTurn]);

    Ok(())
}

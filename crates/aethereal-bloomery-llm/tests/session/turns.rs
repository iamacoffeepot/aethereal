//! A session over turns and prompts: its transcript kept and its workspace carried on, the prompt's prefix the same
//! from turn to turn, and the tokens counted.

use crate::harness::Engine;
use crate::programs::{FanOut, Scribe, usage_of};
use crate::{Opening, completions, file_text, final_workspace, open, prompt, session_id, turn_inputs};
use aethereal_bloomery_llm::{SessionAnswer, SessionQuery, TokenUsage};
use aethereal_data::to_bytes;
use aethereal_substrate::harness::Unheard;

#[test]
fn a_second_prompt_continues_the_transcript_and_the_workspace() -> Result<(), Unheard> {
    // Catches a prompt that starts the transcript afresh, one that drops the model's last answer, and a workspace reset
    // to the session's opening rather than carried from the prompt before.
    let mut engine = Engine::new()?;
    open::<Scribe>(&mut engine, "scribe", &Opening::of(&[]))?;
    engine.seed(&[prompt("scribe", "first")])?;
    engine.seed(&[prompt("scribe", "second")])?;

    let completed = completions(&mut engine, "scribe")?;
    let [first, second] = completed.as_slice() else {
        panic!("each prompt's turns end, not {completed:?}");
    };
    assert_eq!(first.assistant_text.as_str(), "3 messages");
    assert_eq!(second.assistant_text.as_str(), "7 messages");
    let workspace = final_workspace(second);
    assert_eq!(file_text(&mut engine, workspace, "note-1.txt")?, "first");
    assert_eq!(file_text(&mut engine, workspace, "note-2.txt")?, "second");

    let inputs = turn_inputs(&mut engine, "scribe")?;
    let [_, last_of_first, first_of_second, _] = inputs.as_slice() else {
        panic!("each prompt takes two turns, not {}", inputs.len());
    };
    let kept = last_of_first.messages.len();
    assert_eq!(first_of_second.messages.get(..kept), Some(last_of_first.messages.as_slice()));
    assert_eq!(first_of_second.messages.len(), kept + 2, "the model's answer and the new prompt follow");

    Ok(())
}

#[test]
fn every_turn_extends_the_same_prompt_and_the_view_counts_its_tokens() -> Result<(), Unheard> {
    // Catches a system prompt or tool list that changes between turns, tools declared out of name order, an earlier
    // message rewritten as the prompt grows, so no turn's prefix is cached; and token counts summed wrong, a cache hit
    // ratio over the wrong total, or the last turn's usage taken from another turn.
    let mut engine = Engine::new()?;
    let files = [("a.txt", "alpha"), ("b.txt", "beta"), ("c.txt", "gamma")];
    open::<FanOut>(&mut engine, "cache", &Opening::of(&files))?;
    engine.seed(&[prompt("cache", "Read the files.")])?;

    let inputs = turn_inputs(&mut engine, "cache")?;
    assert_eq!(inputs.len(), 3);
    let Some(first) = inputs.first() else {
        panic!("a turn was asked for");
    };
    let names: Vec<&str> = first.tools.iter().map(|tool| tool.name.as_str()).collect();
    assert_eq!(names, ["edit_file", "list_tree", "read_file"]);
    assert!(
        first.tools.iter().all(|tool| !tool.input_schema.as_str().contains("workspace")),
        "bound fields are hidden"
    );
    for pair in inputs.windows(2) {
        let [earlier, later] = pair else {
            continue;
        };
        assert_eq!(later.system, earlier.system);
        assert_eq!(to_bytes(&later.tools), to_bytes(&earlier.tools));
        let earlier_bytes: Vec<_> = earlier.messages.iter().map(to_bytes).collect();
        let later_bytes: Vec<_> = later.messages.iter().take(earlier.messages.len()).map(to_bytes).collect();
        assert_eq!(later_bytes, earlier_bytes, "a later turn's prompt opens with the earlier one's, byte for byte");
    }

    let reported: Vec<TokenUsage> = inputs.iter().map(usage_of).collect();
    let total = reported.iter().fold(TokenUsage::default(), |total, usage| total.saturating_add(*usage));
    let SessionAnswer::Metrics(metrics) = engine.ask(&SessionQuery::Metrics(session_id("cache")))? else {
        panic!("the session's metrics are answered");
    };
    assert_eq!(metrics.usage, total);
    assert_eq!(metrics.last_turn_usage, reported.last().copied());
    assert_eq!(metrics.turns_completed, 3);
    assert_eq!(metrics.cache_hit_ratio_millis, total.cache_hit_ratio_millis());
    // Tripwire: the provider reports 100 uncached, 50 written, and 300 read for each earlier message, over prompts of
    // 1, 3, and 5 messages: 1800 of 2250 tokens read, and 1200 of the last turn's 1350.
    assert_eq!(metrics.cache_hit_ratio_millis, Some(800));
    assert_eq!(metrics.last_turn_cache_hit_ratio_millis, Some(888));

    Ok(())
}

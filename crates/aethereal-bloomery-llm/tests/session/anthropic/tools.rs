//! A tool loop through the API: the model's calls run as the programs they are, their results told back, the key
//! sent on the wire and nowhere else.

use super::{SECRET, UNCACHED, body, engine, message, open};
use crate::{completions, file_text, final_workspace, turn_inputs};
use aethereal_bloomery_llm::TurnStopReason;
use aethereal_data::to_bytes;
use aethereal_substrate::harness::Unheard;

/// Whether `haystack` holds `needle`.
fn holds(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

#[test]
fn a_tool_loop_runs_through_the_api_with_the_key_on_the_wire_alone() -> Result<(), Unheard> {
    // Catches the request sent anywhere but the API's endpoint, or without its version or key; the key written into a
    // turn's input or the journal; a tool's call read from the response wrongly, so the program never runs; and a
    // tool's result not told back under the call's id on the next turn.
    let mut engine = engine()?;
    open(&mut engine, "loop", &[("notes.txt", "draft")], |_| {})?;
    engine.seed(&[crate::prompt("loop", "Rewrite the notes, then read them.")])?;

    let edit = r#"{"type":"text","text":"Writing."},{"type":"tool_use","id":"toolu_edit","name":"edit_file","input":{"path":"notes.txt","text":"final"}}"#;
    let (dialed, first) = engine.serve(&message(edit, "tool_use", UNCACHED))?;
    assert_eq!(dialed, (String::from("api.anthropic.com"), 443));
    assert!(first.starts_with("POST /v1/messages HTTP/1.1\r\nhost: api.anthropic.com\r\n"), "{first}");
    for header in
        ["content-type: application/json\r\n", "anthropic-version: 2023-06-01\r\n", "x-api-key: sk-ant/test+key=42\r\n"]
    {
        assert!(first.contains(header), "{header}: {first}");
    }
    let first_body = body(&first);
    assert!(first_body.starts_with(r#"{"model":"claude-opus-5-5","max_tokens":"#), "{first_body}");
    assert!(first_body.contains(r#""tools":[{"name":"edit_file","#), "{first_body}");
    assert!(first_body.contains(r#""content":[{"type":"text","text":"Rewrite the notes, then read them.""#));

    let read = r#"{"type":"tool_use","id":"toolu_read","name":"read_file","input":{"path":"notes.txt"}}"#;
    let (_, second) = engine.serve(&message(read, "tool_use", UNCACHED))?;
    let second_body = body(&second);
    assert!(
        second_body.contains(
            r#"{"type":"tool_use","id":"toolu_edit","name":"edit_file","input":{"path":"notes.txt","text":"final"}}"#
        ),
        "{second_body}"
    );
    assert!(
        second_body.contains(r#"{"type":"tool_result","tool_use_id":"toolu_edit","content":"{\"bytes\":\"5\"}""#),
        "{second_body}"
    );

    let (_, third) = engine.serve(&message(r#"{"type":"text","text":"It says final."}"#, "end_turn", UNCACHED))?;
    assert!(
        body(&third).contains(r#""tool_use_id":"toolu_read","content":"{\"path\":\"notes.txt\",\"text\":\"final\"}""#),
        "{third}"
    );

    let completed = completions(&mut engine, "loop")?;
    let [completed] = completed.as_slice() else {
        panic!("the prompt ends once, not {completed:?}");
    };
    assert_eq!(completed.stop_reason, TurnStopReason::EndTurn);
    assert_eq!(completed.assistant_text.as_str(), "It says final.");
    assert_eq!(file_text(&mut engine, final_workspace(completed), "notes.txt")?, "final");

    for input in turn_inputs(&mut engine, "loop")? {
        assert!(!holds(&to_bytes(&input)?, SECRET), "a turn's input holds the key");
    }
    for entry in engine.log()? {
        assert!(!holds(&entry.payload, SECRET), "the journal's entry {:?} holds the key", entry.seq);
    }

    Ok(())
}

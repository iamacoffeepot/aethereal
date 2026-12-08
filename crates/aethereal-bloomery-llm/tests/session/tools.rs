//! A turn's tool calls, run in waves: reads of a slot together, a write of it between the reads it orders.

use crate::harness::{Engine, events_in};
use crate::programs::{Editor, FanOut};
use crate::{Opening, completions, file_text, final_workspace, open, prompt, turn_inputs};
use aethereal_bloomery_journal::{Cause, Entry, Seq};
use aethereal_bloomery_llm::{ContentBlock, ToolWaveDispatched, TurnStopReason};
use aethereal_bloomery_program::{Memoized, Requested, Transition};
use aethereal_data::Kind;
use aethereal_substrate::harness::Unheard;

/// The model's identifiers of the calls `wave` requested.
fn requested_ids(wave: &ToolWaveDispatched) -> Vec<&str> {
    wave.calls.iter().map(|call| call.tool_use_id.as_str()).collect()
}

/// The requests of the batch whose dispatch is `dispatch`: the entries that follow it with its cause.
fn requests_after<'log>(log: &'log [Entry], dispatch: &Entry) -> Vec<&'log Entry> {
    log.iter()
        .skip_while(|entry| entry.seq <= dispatch.seq)
        .take_while(|entry| entry.cause == dispatch.cause && entry.kind_key == Requested::KEY)
        .collect()
}

#[test]
fn reads_of_one_slot_run_in_one_wave_and_answer_in_call_order() -> Result<(), Unheard> {
    // Catches reads of one slot cut into waves, their requests split across batches, and results answered in the order
    // the runs ended rather than the order the model called: the third read is of what the first turn read, so it is
    // reused and ends first.
    let mut engine = Engine::new()?;
    let files = [("a.txt", "alpha"), ("b.txt", "beta"), ("c.txt", "gamma")];
    open::<FanOut>(&mut engine, "fan", &Opening::of(&files))?;
    engine.seed(&[prompt("fan", "Read the files.")])?;

    let log = engine.log()?;
    let waves = events_in::<ToolWaveDispatched>(&log);
    let fanned: Vec<_> = waves.iter().filter(|(_, wave)| wave.turn_index == 1).collect();
    let [(dispatch, wave)] = fanned.as_slice() else {
        panic!("the second turn's calls run in one wave, not {fanned:?}");
    };
    assert_eq!(requested_ids(wave), ["read_a", "read_b", "read_c_again"]);
    let requests = requests_after(&log, dispatch);
    assert_eq!(requests.len(), 3, "the wave's three requests are in its batch");

    let ends: Vec<(Seq, Cause)> = log
        .iter()
        .filter(|entry| [Transition::KEY, Memoized::KEY].contains(&entry.kind_key))
        .map(|entry| (entry.seq, entry.cause))
        .collect();
    let end_of =
        |request: &Entry| ends.iter().find(|(_, cause)| *cause == Cause::Entry(request.seq)).map(|(at, _)| *at);
    let Some(a) = end_of(requests[0]) else {
        panic!("the first read ends");
    };
    let Some(c) = end_of(requests[2]) else {
        panic!("the third read ends");
    };
    assert!(c < a, "the reused read ends before the first read run afresh");
    let reused = events_in::<Memoized>(&log);
    assert!(reused.iter().any(|(entry, _)| entry.cause == Cause::Entry(requests[2].seq)), "the third read is reused");

    let inputs = turn_inputs(&mut engine, "fan")?;
    let Some(results) = inputs.last().and_then(|input| input.messages.last()) else {
        panic!("the last turn is sent the reads' results");
    };
    let answered: Vec<&str> = results
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolResult { tool_use_id, .. } => Some(tool_use_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(answered, ["read_a", "read_b", "read_c_again"]);
    let completed = completions(&mut engine, "fan")?;
    let Some(last) = completed.last() else {
        panic!("the prompt's turns end");
    };
    assert_eq!(last.stop_reason, TurnStopReason::EndTurn);
    assert_eq!(
        last.assistant_text.as_str(),
        r#"{"path":"a.txt","text":"alpha"}|{"path":"b.txt","text":"beta"}|{"path":"c.txt","text":"gamma"}"#
    );

    Ok(())
}

#[test]
fn a_write_between_reads_runs_alone_and_the_read_after_it_sees_it() -> Result<(), Unheard> {
    // Catches a writer joined to the reads around it, a read after a write handed the slot as it stood before, the
    // slot's update lost between waves, and an edit that changes the workspace the session began with.
    let mut engine = Engine::new()?;
    let began = open::<Editor>(&mut engine, "edit", &Opening::of(&[("notes.txt", "draft")]))?;
    engine.seed(&[prompt("edit", "Rewrite the notes.")])?;

    let waves = engine.events::<ToolWaveDispatched>()?;
    let planned: Vec<(u32, Vec<&str>)> = waves.iter().map(|(_, wave)| (wave.wave_index, requested_ids(wave))).collect();
    assert_eq!(planned, [(0, vec!["before"]), (1, vec!["rewrite"]), (2, vec!["after"])]);

    let completed = completions(&mut engine, "edit")?;
    let [completed] = completed.as_slice() else {
        panic!("the prompt's turns end once, not {completed:?}");
    };
    assert_eq!(
        completed.assistant_text.as_str(),
        r#"{"path":"notes.txt","text":"draft"}|{"bytes":"9"}|{"path":"notes.txt","text":"rewritten"}"#
    );
    assert_eq!(file_text(&mut engine, final_workspace(completed), "notes.txt")?, "rewritten");
    assert_eq!(file_text(&mut engine, began, "notes.txt")?, "draft");

    Ok(())
}

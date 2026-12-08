use super::{ChatMessage, ChatRole, Moment, Thread};
use crate::desk::tool_group::{Reported, ToolGroup, ToolStatus};
use aethereal_data::{Str, text};

/// The wall-clock second every message in these tests is recorded at.
const NOW_SECONDS: u64 = 1_700_000_000;

/// Nanoseconds in a second, on the desk's clock.
const SECOND_NANOS: u64 = 1_000_000_000;

/// The moment `seconds` into the desk's clock, on the tests' wall-clock second.
const fn at(seconds: u64) -> Moment {
    Moment { wall_seconds: NOW_SECONDS, nanos: seconds * SECOND_NANOS }
}

/// The moment every call in a test that does not time its groups is taken in at.
const NOW: Moment = at(0);

/// A report naming the tool `name` and nothing else.
fn named(name: &Str) -> Reported {
    Reported { name: Some(name.clone()), ..Reported::default() }
}

/// A report that carries nothing new.
fn nothing() -> Reported {
    Reported::default()
}

/// A thread with the person's turn `said` just asked.
fn asked(said: &'static str) -> Thread {
    let mut thread = Thread::default();
    thread.asked(Str::from_static(said), Str::empty(), NOW_SECONDS);

    thread
}

/// What a message is, as a test names it: a person's turn, prose, a group's calls, or a note.
#[derive(Debug, PartialEq, Eq)]
enum Shape {
    User(String),
    Partner(String),
    Tools(Vec<(String, ToolStatus)>),
    Note(String),
}

/// The shape of each of `thread`'s messages, in order.
fn shapes(thread: &Thread) -> Vec<Shape> {
    thread
        .messages()
        .iter()
        .map(|message| {
            let said: String = message.text.source().chunks().collect();
            match &message.role {
                ChatRole::User => Shape::User(said),
                ChatRole::Partner => Shape::Partner(said),
                ChatRole::Note => Shape::Note(said),
                ChatRole::Tools(group) => Shape::Tools(
                    group.calls().iter().map(|call| (String::from(call.raw().as_str()), call.status())).collect(),
                ),
            }
        })
        .collect()
}

/// The tool group of `message`.
fn group(message: &ChatMessage) -> &ToolGroup {
    let ChatRole::Tools(group) = &message.role else {
        panic!("message {} is no tool group: {:?}", message.id, message.role);
    };

    group
}

#[test]
fn asking_opens_no_reply_bubble_until_the_agent_says_or_calls_something() {
    // Catches the empty placeholder bubble opened at submit, which a turn that ends with nothing to show leaves blank.
    let thread = asked("lay out a reading room");

    assert_eq!(shapes(&thread), [Shape::User(String::from("lay out a reading room"))]);
    assert!(thread.awaits_reply(), "the thinking row shows while nothing has come back");
    assert!(thread.reply().is_none());
}

#[test]
fn calls_between_stretches_of_prose_are_grouped_in_order_apart_from_the_prose() {
    // Catches calls written into the reply bubbles, every call grouped into one group across the prose between them,
    // and prose after a group appended to the prose before it, which would read out of order.
    let mut thread = asked("tidy the room");
    thread.tool_began(text!("call-1"), &named(&text!("list_tree")), ToolStatus::Running, NOW);
    thread.tool_began(text!("call-2"), &named(&text!("read_file")), ToolStatus::Running, NOW);
    thread.stream(text!("I looked "), NOW_SECONDS);
    thread.stream(text!("around."), NOW_SECONDS);
    thread.tool_began(text!("call-3"), &named(&text!("edit_file")), ToolStatus::Running, NOW);
    thread.stream(text!("Done."), NOW_SECONDS);
    thread.end_turn(text!("I looked around.Done."), NOW);

    let done = |tool: &str| (String::from(tool), ToolStatus::Done);
    assert_eq!(
        shapes(&thread),
        [
            Shape::User(String::from("tidy the room")),
            Shape::Tools(vec![done("list_tree"), done("read_file")]),
            Shape::Partner(String::from("I looked around.")),
            Shape::Tools(vec![done("edit_file")]),
            Shape::Partner(String::from("Done.")),
        ]
    );
}

#[test]
fn a_group_is_open_while_it_runs_and_folds_closed_once_the_prose_after_it_or_its_turn_ends() {
    // Catches a group shown closed while its calls run, one left open once the reply is done, and a group settled only
    // at the turn's end though the prose after it ended when the next group began.
    let mut thread = asked("tidy the room");
    thread.tool_began(text!("call-1"), &named(&text!("list_tree")), ToolStatus::Running, NOW);
    let first = thread.messages()[1].id;
    assert!(group(&thread.messages()[1]).is_expanded());
    assert_eq!(group(&thread.messages()[1]).title(0), text!("Working for <1s · 1 tool call"));

    thread.stream(text!("Looking."), NOW_SECONDS);
    assert!(group(&thread.messages()[1]).is_expanded(), "open while the prose after it streams");

    thread.tool_began(text!("call-2"), &named(&text!("edit_file")), ToolStatus::Running, NOW);
    assert!(!group(&thread.messages()[1]).is_expanded(), "closed once the prose after it ended");
    assert!(group(&thread.messages()[3]).is_expanded());

    thread.end_turn(Str::empty(), NOW);
    assert!(thread.messages().iter().all(|message| match &message.role {
        ChatRole::Tools(group) => !group.is_expanded() && !group.is_running(),
        _ => true,
    }));
    assert_eq!(thread.messages()[1].id, first);
    assert_eq!(group(&thread.messages()[1]).title(0), text!("Worked for <1s · 1 tool call"));
}

#[test]
fn the_person_can_fold_a_group_while_it_runs_and_open_it_after_its_turn() {
    // Catches a toggle ignored while the group runs, a running group's toggle undone by its next call, a settled
    // group that cannot be opened again, and a toggle that reaches another group.
    let mut thread = asked("tidy the room");
    thread.tool_began(text!("call-1"), &named(&text!("list_tree")), ToolStatus::Running, NOW);
    let id = thread.messages()[1].id;

    thread.toggle_tools(id);
    assert!(!group(&thread.messages()[1]).is_expanded(), "folded closed while it runs");
    thread.tool_began(text!("call-2"), &named(&text!("read_file")), ToolStatus::Running, NOW);
    assert!(!group(&thread.messages()[1]).is_expanded(), "a new call keeps the person's fold");

    thread.toggle_tools(id);
    assert!(group(&thread.messages()[1]).is_expanded(), "opened again while it runs");

    thread.end_turn(Str::empty(), NOW);
    assert!(!group(&thread.messages()[1]).is_expanded(), "the turn's end folds it closed");

    thread.toggle_tools(id);
    assert!(group(&thread.messages()[1]).is_expanded(), "opened after its turn");
    thread.toggle_tools(id);
    assert!(!group(&thread.messages()[1]).is_expanded(), "closed again after its turn");

    thread.toggle_tools(thread.messages()[0].id);
    assert!(!group(&thread.messages()[1]).is_expanded(), "pressing another message changes nothing");
}

#[test]
fn an_update_moves_the_call_its_group_holds_and_a_failed_call_shows_failed() {
    // Catches each `tool_call_update` added as a call of its own, a `failed` status read as anything but failed, and
    // an agent that opens a call with a named update losing it.
    let mut thread = asked("list it");
    thread.tool_began(text!("call-1"), &named(&text!("list_tree")), ToolStatus::of_acp("pending"), NOW);
    thread.tool_moved(text!("call-1"), &nothing(), Some(ToolStatus::of_acp("completed")), NOW);
    thread.tool_moved(text!("call-2"), &named(&text!("ls -la")), Some(ToolStatus::of_acp("failed")), NOW);
    thread.tool_moved(text!("call-3"), &nothing(), Some(ToolStatus::Done), NOW);

    assert_eq!(
        shapes(&thread)[1..],
        [Shape::Tools(vec![
            (String::from("list_tree"), ToolStatus::Done),
            (String::from("ls -la"), ToolStatus::Failed)
        ])]
    );
    assert_eq!(group(&thread.messages()[1]).title(0), text!("Working for <1s · 2 tool calls, 1 failed"));
}

#[test]
fn a_turn_that_ends_with_nothing_said_or_called_leaves_a_muted_note() {
    // Catches a silent turn dropped without a trace, a note added under a turn that did reply or call a tool, and the
    // committed reply ignored when no prose streamed.
    let mut silent = asked("are you there?");
    silent.end_turn(Str::empty(), NOW);
    assert_eq!(shapes(&silent)[1..], [Shape::Note(String::from("Turn ended without a reply."))]);
    assert!(!silent.awaits_reply());

    let mut called = asked("list it");
    called.tool_began(text!("call-1"), &named(&text!("ls -la")), ToolStatus::Failed, NOW);
    called.end_turn(Str::empty(), NOW);
    assert_eq!(shapes(&called)[1..], [Shape::Tools(vec![(String::from("ls -la"), ToolStatus::Failed)])]);

    let mut committed = asked("hello");
    committed.end_turn(text!("Hi there."), NOW);
    assert_eq!(shapes(&committed)[1..], [Shape::Partner(String::from("Hi there."))]);
}

#[test]
fn a_streamed_reply_is_kept_as_streamed_and_the_next_turn_opens_its_own() {
    // Catches the committed text of a whole turn written over its last stretch of prose, which repeats the prose
    // before a group, and the next turn's prose appended to the last turn's bubble.
    let mut thread = asked("first");
    thread.stream(text!("One."), NOW_SECONDS);
    thread.end_turn(text!("One."), NOW);
    thread.asked(text!("second"), Str::empty(), NOW_SECONDS);
    thread.stream(text!("Two."), NOW_SECONDS);

    assert_eq!(
        shapes(&thread),
        [
            Shape::User(String::from("first")),
            Shape::Partner(String::from("One.")),
            Shape::User(String::from("second")),
            Shape::Partner(String::from("Two.")),
        ]
    );
}

#[test]
fn a_long_or_multi_line_tool_name_keeps_its_row_to_one_bounded_line() {
    // Catches a multi-line command or a long title stretching a call's row across several lines of its group.
    let mut thread = asked("build");
    thread.tool_began(text!("call-1"), &named(&text!("{}", "x".repeat(60))), ToolStatus::Running, NOW);
    thread.tool_began(text!("call-2"), &named(&text!("  cargo build\n--release")), ToolStatus::Running, NOW);

    let calls = group(&thread.messages()[1]).calls();
    assert_eq!(calls[0].raw().as_str(), format!("{}…", "x".repeat(48)));
    assert_eq!(calls[1].raw().as_str(), "cargo build");
}

#[test]
fn a_group_is_timed_from_its_first_call_until_the_prose_after_it_or_its_turn_ends() {
    // Catches a group timed from the person's turn rather than its first call, a settled group whose time keeps
    // running with the desk's clock, and a group settled by the next group's first call timed to the turn's end.
    let mut thread = asked("tidy the room");
    thread.tool_began(text!("call-1"), &named(&text!("list_tree")), ToolStatus::Running, at(2));
    thread.tool_began(text!("call-2"), &named(&text!("read_file")), ToolStatus::Running, at(3));
    assert_eq!(group(&thread.messages()[1]).title(5 * SECOND_NANOS), text!("Working for 3s · 2 tool calls"));

    thread.stream(text!("Looking."), NOW_SECONDS);
    thread.tool_began(text!("call-3"), &named(&text!("edit_file")), ToolStatus::Running, at(9));
    thread.end_turn(Str::empty(), at(81));

    let later = 600 * SECOND_NANOS;
    assert_eq!(group(&thread.messages()[1]).title(later), text!("Worked for 7s · 2 tool calls"));
    assert_eq!(group(&thread.messages()[3]).title(later), text!("Worked for 1m 12s · 1 tool call"));
}

#[test]
fn a_turn_that_stops_silent_at_a_denied_call_says_permission_was_denied_for_each_tool() {
    // Catches a denied call left reading as running or failed, a call denied before the agent reported it dropped, a
    // turn that stops silent at a denial left with no word of why, a tool named twice, and the notice added under a
    // turn whose agent did reply, which says itself what it made of the refusal.
    let mut silent = asked("list the files");
    silent.tool_began(text!("call-1"), &named(&text!("run_command")), ToolStatus::Running, at(0));
    silent.tool_denied(Some(text!("call-1")), &text!("run_command"), at(0));
    silent.tool_denied(Some(text!("call-2")), &text!("write_file"), at(0));
    silent.tool_denied(Some(text!("call-3")), &text!("run_command"), at(0));
    silent.tool_moved(text!("call-1"), &Reported::default(), Some(ToolStatus::of_acp("failed")), at(0));
    silent.end_turn(Str::empty(), at(0));
    let denied = |tool: &str| (String::from(tool), ToolStatus::Denied);
    assert_eq!(
        shapes(&silent)[1..],
        [
            Shape::Tools(vec![denied("run_command"), denied("write_file"), denied("run_command")]),
            Shape::Note(String::from("Turn stopped — permission was denied for run_command, write_file.")),
        ]
    );
    assert_eq!(group(&silent.messages()[1]).title(0), text!("Worked for <1s · 3 tool calls, 3 denied"));

    let mut answered = asked("list the files");
    answered.tool_denied(Some(text!("call-1")), &text!("run_command"), at(0));
    answered.stream(text!("I may not run commands here."), NOW_SECONDS);
    answered.end_turn(text!("I may not run commands here."), at(0));
    assert_eq!(
        shapes(&answered)[1..],
        [Shape::Tools(vec![denied("run_command")]), Shape::Partner(String::from("I may not run commands here.")),]
    );
}

use super::{Burst, Fold, Reported, SECOND_NANOS, ToolGroup, ToolStatus, worked};
use aethereal_data::{Budget, Json, Str, text};

/// A report naming the tool `name` and nothing else.
fn named(name: &'static str) -> Reported {
    Reported { name: Some(Str::from_static(name)), ..Reported::default() }
}

/// A group begun at the desk clock's start by one running call of `list_tree`.
fn running() -> ToolGroup {
    ToolGroup::begun(text!("call-1"), &named("list_tree"), ToolStatus::Running, 0)
}

/// `text` read as JSON, as an agent sends a call's input.
fn json(text: &str) -> Json {
    let Ok(json) = Json::parse(text, &mut Budget::new(1 << 16)) else {
        panic!("the tests' input is JSON: {text}");
    };

    json
}

#[test]
fn a_group_follows_its_burst_open_then_closed_until_the_person_folds_it() {
    // Catches a running group shown closed, a settled one left open, and a fold the person set that the group's own
    // burst then overrides while it runs.
    let mut group = running();
    assert_eq!((group.burst(), group.fold()), (Burst::Running, Fold::Following));
    assert!(group.is_expanded());

    group.toggle();
    assert_eq!(group.fold(), Fold::Closed);
    group.began(text!("call-2"), &named("read_file"), ToolStatus::Running);
    assert!(!group.is_expanded(), "a new call keeps the person's fold");

    group.toggle();
    assert_eq!(group.fold(), Fold::Opened);
    assert!(group.is_expanded());
}

#[test]
fn settling_folds_the_group_closed_whatever_the_person_set_and_it_opens_again_on_a_press() {
    // Catches a group the person opened while it ran left open after its reply is done, and a settled group whose
    // press does nothing.
    let mut group = running();
    group.toggle();
    group.toggle();
    assert_eq!(group.fold(), Fold::Opened);

    group.settle(4 * SECOND_NANOS);
    assert_eq!((group.burst(), group.fold()), (Burst::Settled { ended_nanos: 4 * SECOND_NANOS }, Fold::Following));
    assert!(!group.is_expanded());

    group.toggle();
    assert!(group.is_expanded());
    group.toggle();
    assert!(!group.is_expanded());
}

#[test]
fn the_header_says_how_long_it_works_then_worked_and_counts_its_calls_and_failures() {
    // Catches a settled group still saying it works, a time that keeps running once the group settled, a call counted
    // twice when it is updated, a singular call spoken of in the plural, and a refused call hidden from the count.
    let mut group = running();
    assert_eq!(group.title(3 * SECOND_NANOS), text!("Working for 3s · 1 tool call"));

    group.began(text!("call-2"), &named("ls -la"), ToolStatus::of_acp("in_progress"));
    group.moved(&text!("call-2"), &Reported::default(), Some(ToolStatus::of_acp("failed")));
    assert_eq!(group.calls().len(), 2);
    assert_eq!(group.title(3 * SECOND_NANOS), text!("Working for 3s · 2 tool calls, 1 failed"));

    group.settle(4 * SECOND_NANOS);
    assert_eq!(group.title(90 * SECOND_NANOS), text!("Worked for 4s · 2 tool calls, 1 failed"));
    assert_eq!(group.calls()[0].status(), ToolStatus::Done, "a call still running when its group settles is done");
}

#[test]
fn a_duration_reads_under_a_second_then_in_seconds_minutes_and_hours() {
    // Catches a sub-second burst said as `0s`, seconds rounded up rather than counted whole, a minute's seconds that
    // spill past 59, and an hour said in thousands of seconds.
    let millis = |millis: u64| millis * 1_000_000;
    let said: Vec<Str> =
        [0, millis(999), millis(1_000), millis(59_999), millis(60_000), millis(72_500), millis(3_725_000)]
            .into_iter()
            .map(worked)
            .collect();

    assert_eq!(
        said,
        [text!("<1s"), text!("<1s"), text!("1s"), text!("59s"), text!("1m 0s"), text!("1m 12s"), text!("1h 2m")]
    );
}

#[test]
fn a_known_tool_is_said_in_words_by_what_it_ran_on_and_its_tooltip_keeps_the_raw_name_and_input() {
    // Catches a row that shows the raw `mcp_<server>_<tool>` name, a known tool said in the past while it still runs,
    // a path its input names left out of its row, and a tooltip that loses the raw name or the input the agent sent.
    let reading = Reported {
        name: Some(text!("mcp_bloomery_read_file")),
        title: Some(text!("mcp_bloomery_read_file")),
        input: Some(json(r#"{"path":"crates/desk/view.rs","limit":40}"#)),
    };
    let mut group = ToolGroup::begun(text!("call-1"), &reading, ToolStatus::Running, 0);
    group.began(text!("call-2"), &named("mcp_bloomery_list_tree"), ToolStatus::Done);
    group.began(text!("call-3"), &named("mcp_bloomery_diff_trees"), ToolStatus::Done);
    group.began(text!("call-4"), &named("list_resources"), ToolStatus::Done);
    let listing = Reported { input: Some(json(r#"{"prefix":"docs"}"#)), ..named("mcp__bloomery__list_tree") };
    group.began(text!("call-5"), &listing, ToolStatus::Done);
    let running: Vec<Str> = group.calls().iter().map(super::ToolCall::label).collect();
    group.moved(&text!("call-1"), &Reported::default(), Some(ToolStatus::Done));

    assert_eq!(
        running,
        [
            text!("Reading crates/desk/view.rs"),
            text!("Listed workspace files"),
            text!("Diffed workspace trees"),
            text!("Listed resources"),
            text!("Listed files in docs"),
        ]
    );
    let read = &group.calls()[0];
    assert_eq!(read.label(), text!("Read crates/desk/view.rs"));
    assert_eq!(read.raw(), text!("mcp_bloomery_read_file"));
    assert_eq!(read.input(), &Str::from_static(r#"{"path":"crates/desk/view.rs","limit":40}"#));
    assert!(group.calls()[1].input().is_empty(), "a call sent with no input shows none");
}

#[test]
fn an_unknown_tool_is_said_by_an_informative_title_or_its_name_made_readable() {
    // Catches a title that only repeats the tool's name preferred over its readable name, an informative title passed
    // over, a server prefix or underscores left in a row's words, and a call the agent named only by its title shown
    // blank, with no raw name in its tooltip.
    let titled = Reported { title: Some(text!("Search the web for washi paper")), ..named("mcp_web_search") };
    let mut group = ToolGroup::begun(text!("call-1"), &titled, ToolStatus::Running, 0);
    let echoed = Reported { title: Some(text!("mcp_web_fetch_page")), ..named("mcp_web_fetch_page") };
    group.began(text!("call-2"), &echoed, ToolStatus::Running);
    group.began(text!("call-3"), &named("run-shell_command"), ToolStatus::Running);
    let untitled = Reported { title: Some(text!("cargo build --release")), ..Reported::default() };
    group.began(text!("call-4"), &untitled, ToolStatus::Running);

    let labels: Vec<Str> = group.calls().iter().map(super::ToolCall::label).collect();
    assert_eq!(
        labels,
        [
            text!("Search the web for washi paper"),
            text!("Fetch page"),
            text!("Run shell command"),
            text!("cargo build --release"),
        ]
    );
    assert_eq!(group.calls()[3].raw(), text!("cargo build --release"));
}

#[test]
fn a_long_or_multi_line_input_keeps_its_tooltip_to_one_bounded_line() {
    // Catches a large edit's whole input copied into its row's tooltip, stretching it across the screen.
    let long = format!(r#"{{"path":"a.rs","text":"{}"}}"#, "y".repeat(400));
    let editing = Reported { input: Some(json(&long)), ..named("edit_file") };
    let group = ToolGroup::begun(text!("call-1"), &editing, ToolStatus::Running, 0);

    let input = group.calls()[0].input();
    assert_eq!(input.chars().count(), 161, "cut to 160 characters and an ellipsis");
    assert!(input.ends_with('…'));
    assert_eq!(group.calls()[0].label(), text!("Editing a.rs"));
}

#[test]
fn a_denied_call_stays_denied_whatever_the_agent_reports_after_and_the_header_counts_it_apart() {
    // Catches a denial overwritten by the failure most agents then report, so it reads as the tool's own fault; one
    // settled to done; and a header that counts it as failed, or not at all.
    let mut group = running();
    group.began(text!("call-2"), &named("run_command"), ToolStatus::Denied);
    group.moved(&text!("call-2"), &Reported::default(), Some(ToolStatus::of_acp("failed")));
    group.began(text!("call-3"), &named("ls -la"), ToolStatus::of_acp("failed"));
    assert_eq!(group.title(0), text!("Working for <1s · 3 tool calls, 1 failed, 1 denied"));

    group.settle(0);
    assert_eq!(group.calls()[1].status(), ToolStatus::Denied);
    assert_eq!(group.title(0), text!("Worked for <1s · 3 tool calls, 1 failed, 1 denied"));
    assert_eq!(group.denied().collect::<Vec<_>>(), [text!("run_command")]);
}

use super::{Burst, Fold, ToolGroup, ToolStatus};
use aethereal_data::text;

/// A group begun by one running call of `list_tree`.
fn running() -> ToolGroup {
    ToolGroup::begun(text!("call-1"), &text!("list_tree"), ToolStatus::Running)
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
    group.began(text!("call-2"), &text!("read_file"), ToolStatus::Running);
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

    group.settle();
    assert_eq!((group.burst(), group.fold()), (Burst::Settled, Fold::Following));
    assert!(!group.is_expanded());

    group.toggle();
    assert!(group.is_expanded());
    group.toggle();
    assert!(!group.is_expanded());
}

#[test]
fn the_header_says_it_works_while_it_runs_and_counts_its_calls_and_failures() {
    // Catches a settled group still saying it works, a call counted twice when it is updated, a singular call spoken of
    // in the plural, and a refused call hidden from the count.
    let mut group = running();
    assert_eq!(group.title(), text!("Working… (1 tool call)"));

    group.began(text!("call-2"), &text!("ls -la"), ToolStatus::of_acp("in_progress"));
    group.moved(&text!("call-2"), None, Some(ToolStatus::of_acp("failed")));
    assert_eq!(group.calls().len(), 2);
    assert_eq!(group.title(), text!("Working… (2 tool calls, 1 failed)"));

    group.settle();
    assert_eq!(group.title(), text!("2 tool calls, 1 failed"));
    assert_eq!(group.calls()[0].status(), ToolStatus::Done, "a call still running when its group settles is done");
}

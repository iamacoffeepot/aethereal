use super::*;
use crate::tool_group::{Reported, SECOND_NANOS, ToolGroup, ToolStatus};
use aethereal_data::{Budget, Json, Str, text};

fn reported(name: &str, title: Option<&str>, input: Option<&str>) -> Reported {
    Reported {
        name: Some(Str::copy_str(name)),
        title: title.map(Str::copy_str),
        input: input.map(|raw| Json::parse(raw, &mut Budget::for_json(raw)).expect("valid test JSON")),
    }
}

#[test]
fn full_edit_build_retry_sandbox_patch_cycle_summarizes_into_five_scannable_pills() {
    // Catches verbose 11-step edit -> failed build -> fix -> passing build -> sandbox -> patch bursts failing to
    // coalesce into a concise 2-line scannable summary with retry collapse and semantic tones.
    let mut group = ToolGroup::begun(
        text!("c1"),
        &reported("read_file", None, Some(r#"{"path":"src/audio.rs"}"#)),
        ToolStatus::Done,
        0,
    );
    group.began(text!("c2"), &reported("read_file", None, Some(r#"{"path":"src/toolbar.rs"}"#)), ToolStatus::Done);
    group.began(text!("c3"), &reported("read_file", None, Some(r#"{"path":"src/lib.rs"}"#)), ToolStatus::Done);
    group.began(text!("c4"), &reported("edit_file", None, Some(r#"{"path":"src/audio.rs"}"#)), ToolStatus::Done);
    group.began(text!("c5"), &reported("edit_file", None, Some(r#"{"path":"src/toolbar.rs"}"#)), ToolStatus::Done);
    group.began(
        text!("c6"),
        &reported("request_build", Some("Build #13"), Some(r#"{"build":13}"#)),
        ToolStatus::Failed,
    );
    group.began(text!("c7"), &reported("edit_file", None, Some(r#"{"path":"src/audio.rs"}"#)), ToolStatus::Done);
    group.began(text!("c8"), &reported("wait_for_build", Some("Build #14"), Some(r#"{"build":14}"#)), ToolStatus::Done);
    group.began(text!("c9"), &reported("open_screen_environment", None, None), ToolStatus::Done);
    group.began(text!("c10"), &reported("inspect_environment", Some("Environment 0 findings"), None), ToolStatus::Done);
    group.began(text!("c11"), &reported("submit_patch", None, Some(r#"{"intent":"audio"}"#)), ToolStatus::Done);
    group.settle(4 * SECOND_NANOS);

    let summary = group.activity_summary(10 * SECOND_NANOS);
    let labels: Vec<&str> = summary.pills.iter().map(|pill| pill.label.as_str()).collect();

    assert_eq!(summary.headline, text!("Built & queued patch · 11 steps"));
    assert_eq!(summary.tone, PillTone::Success);
    assert_eq!(summary.outcome, text!("Queued · 4s"));
    assert_eq!(summary.outcome_tone, PillTone::Success);
    assert_eq!(
        labels,
        vec![
            "Read 3 files",
            "Edited audio.rs, toolbar.rs",
            "Build #13 err → fixed",
            "Environment 0 findings",
            "Queued patch",
        ]
    );
    assert!(!summary.pills[0].has_arrow);
    assert!(summary.pills[1..].iter().all(|pill| pill.has_arrow));
    assert_eq!(summary.pills[2].tone, PillTone::Warning);
    assert_eq!(summary.pills[3].tone, PillTone::Success);
    assert_eq!(summary.pills[4].tone, PillTone::Success);
}

#[test]
fn editing_more_than_two_files_truncates_with_plus_n_count() {
    // Catches edited file pills overflowing horizontally when an agent edits 4+ files in one turn.
    let mut group = ToolGroup::begun(
        text!("e1"),
        &reported("edit_file", None, Some(r#"{"path":"src/a.rs"}"#)),
        ToolStatus::Done,
        0,
    );
    group.began(text!("e2"), &reported("edit_file", None, Some(r#"{"path":"src/b.rs"}"#)), ToolStatus::Done);
    group.began(text!("e3"), &reported("edit_file", None, Some(r#"{"path":"src/c.rs"}"#)), ToolStatus::Done);
    group.began(text!("e4"), &reported("edit_file", None, Some(r#"{"path":"src/d.rs"}"#)), ToolStatus::Done);
    group.settle(SECOND_NANOS);

    let summary = group.activity_summary(SECOND_NANOS);

    assert_eq!(summary.pills.len(), 1);
    assert_eq!(summary.pills[0].label, text!("Edited a.rs, b.rs +2"));
    assert_eq!(summary.headline, text!("Edited files · 4 steps"));
}

#[test]
fn running_turn_shows_active_step_hint_and_active_tone() {
    // Catches live in-progress tool bursts failing to surface the active tool in the header while running.
    let mut group = ToolGroup::begun(
        text!("r1"),
        &reported("read_file", None, Some(r#"{"path":"src/mix.rs"}"#)),
        ToolStatus::Done,
        0,
    );
    group.began(text!("r2"), &reported("bounce_audio", None, None), ToolStatus::Running);

    let summary = group.activity_summary(3 * SECOND_NANOS);

    assert_eq!(summary.tone, PillTone::Active);
    assert_eq!(summary.outcome, text!("3s"));
    assert_eq!(summary.headline, text!("Working · 2 steps · Bounce audio"));
    assert_eq!(summary.pills.len(), 2);
    assert_eq!(summary.pills[1].label, text!("Bounced audio"));
    assert_eq!(summary.pills[1].tone, PillTone::Active);
}

#[test]
fn single_step_and_unresolved_failure_preserve_clear_outcome() {
    // Catches single-step turns mispluralizing "step" or unresolved failures losing Danger/Warning status.
    let mut single = ToolGroup::begun(
        text!("s1"),
        &reported("read_file", None, Some(r#"{"path":"src/main.rs"}"#)),
        ToolStatus::Done,
        0,
    );
    single.settle(0);
    let single_summary = single.activity_summary(0);
    assert_eq!(single_summary.headline, text!("Read src/main.rs · 1 step"));
    assert_eq!(single_summary.pills[0].label, text!("Read main.rs"));

    let mut failed =
        ToolGroup::begun(text!("f1"), &reported("wait_for_build", Some("Build #9"), None), ToolStatus::Failed, 0);
    failed.settle(2 * SECOND_NANOS);
    let failed_summary = failed.activity_summary(2 * SECOND_NANOS);
    assert_eq!(failed_summary.tone, PillTone::Danger);
    assert_eq!(failed_summary.outcome, text!("1 failed"));
    assert_eq!(failed_summary.pills[0].label, text!("Build #9 err"));
    assert_eq!(failed_summary.pills[0].tone, PillTone::Danger);
}

#[test]
fn long_phase_trails_cap_at_six_pills_preserving_head_and_tail() {
    // Catches long alternating turns emitting dozens of pills instead of folding middle steps cleanly.
    let mut group =
        ToolGroup::begun(text!("p0"), &reported("read_file", None, Some(r#"{"path":"a.rs"}"#)), ToolStatus::Done, 0);
    group.began(text!("p1"), &reported("search_tree", None, Some(r#"{"query":"foo"}"#)), ToolStatus::Done);
    group.began(text!("p2"), &reported("edit_file", None, Some(r#"{"path":"a.rs"}"#)), ToolStatus::Done);
    group.began(text!("p3"), &reported("git_pull", None, None), ToolStatus::Done);
    group.began(text!("p4"), &reported("capture_frame", None, None), ToolStatus::Done);
    group.began(text!("p5"), &reported("bounce_audio", None, None), ToolStatus::Done);
    group.began(text!("p6"), &reported("commit_workspace", None, None), ToolStatus::Done);
    group.began(text!("p7"), &reported("submit_patch", None, None), ToolStatus::Done);
    group.settle(5 * SECOND_NANOS);

    let summary = group.activity_summary(5 * SECOND_NANOS);
    let labels: Vec<&str> = summary.pills.iter().map(|pill| pill.label.as_str()).collect();

    assert_eq!(summary.pills.len(), MAX_PILLS);
    assert_eq!(labels[0], "Read a.rs");
    assert_eq!(labels[1], "Searched workspace");
    assert!(labels[2].starts_with('+'), "middle fold pill must summarize skipped steps: {labels:?}");
    assert_eq!(labels[5], "Queued patch");
}

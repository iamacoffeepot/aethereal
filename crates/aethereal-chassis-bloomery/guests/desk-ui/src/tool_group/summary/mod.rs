//! Deterministic scannable 2-line activity summary for a [`ToolGroup`].
//!
//! Coalesces consecutive tool calls of the same phase (`Read`, `Search`, `Edit`, `Build`, `Environment`, `Patch`,
//! `Commit`, `Git`, `Audio`, `Capture`, `Worker`, or custom domain tools) into a concise wrapping pill trail and
//! Line-1 headline so collapsed activity bubbles explain what happened in between without expanding or calling an LLM.

use super::{Burst, ToolCall, ToolGroup, ToolStatus, label, worked};
use aethereal_data::{Str, text};

#[cfg(test)]
mod tests;

/// Maximum number of phase pills displayed in the collapsed inline trail before middle phases fold into `+N steps`.
const MAX_PILLS: usize = 6;

/// Maximum edited filenames shown verbatim inside a single `Edited …` pill before appending `+N`.
const MAX_EDITED_NAMES: usize = 2;

/// Maximum characters kept for the active call hint on a running burst's Line-1 headline.
const ACTIVE_HINT_CHARS: usize = 24;

/// Semantic tone driving pill and header indicator styling across all workbench themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillTone {
    Neutral,
    Active,
    Success,
    Warning,
    Danger,
}

/// One phase pill inside a collapsed or expanded activity trail (`Read 3 files` → `Edited audio.rs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityPill {
    pub index: u32,
    pub label: Str,
    pub tone: PillTone,
    /// True for every pill after the first so markup renders a quiet `→` separator ahead of it.
    pub has_arrow: bool,
}

/// Deterministic 2-line scannable summary of a [`ToolGroup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivitySummary {
    pub tone: PillTone,
    pub headline: Str,
    pub outcome: Str,
    pub outcome_tone: PillTone,
    pub pills: Vec<ActivityPill>,
}

/// Coarse phase bucket used to coalesce consecutive tool calls into readable trail pills.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PhaseKind {
    Read,
    Search,
    Edit,
    Build,
    Sandbox,
    Patch,
    Commit,
    Git,
    Audio,
    Capture,
    Worker,
    Other(Str),
}

/// Narrow read sub-category for a coalesced [`PhaseKind::Read`] segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadKind {
    Files,
    List,
    Logs,
}

/// Mutable accumulator for one coalesced phase segment in the trail.
#[derive(Debug, Clone)]
struct PhaseSegment {
    kind: PhaseKind,
    count: usize,
    files: Vec<Str>,
    build_number: Option<u64>,
    recovered_from_build: Option<u64>,
    recovered_error: bool,
    sandbox_findings: Option<u32>,
    git_action: GitAction,
    audio_bounced: bool,
    read_kind: ReadKind,
    status: PhaseStatus,
}

/// Summarized Git verb for a coalesced Git phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GitAction {
    Sync,
    Pull,
    Push,
    Branch,
}

/// Aggregate execution outcome for one coalesced phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PhaseStatus {
    Running,
    Done,
    Failed,
    Denied,
}

impl PhaseStatus {
    fn of_call(status: ToolStatus) -> Self {
        match status {
            ToolStatus::Running => Self::Running,
            ToolStatus::Done => Self::Done,
            ToolStatus::Failed => Self::Failed,
            ToolStatus::Denied => Self::Denied,
        }
    }

    fn merge(self, next: Self) -> Self {
        match (self, next) {
            (_, Self::Running) | (Self::Running, _) => Self::Running,
            (_, Self::Denied) | (Self::Denied, _) => Self::Denied,
            (_, Self::Failed) | (Self::Failed, _) => Self::Failed,
            (Self::Done, Self::Done) => Self::Done,
        }
    }
}

/// Builds a deterministic 2-line [`ActivitySummary`] for `group` at `now_nanos`.
#[must_use]
pub fn summarize(group: &ToolGroup, now_nanos: u64) -> ActivitySummary {
    let raw_phases = coalesce_phases(group.calls());
    let collapsed = collapse_build_retries(&raw_phases);
    let pills = render_pills(&collapsed);

    let step_count = group.calls().len();
    let duration = worked(group.worked_nanos(now_nanos));

    if group.burst() == Burst::Running {
        let headline = running_headline(group.calls(), step_count);
        return ActivitySummary {
            tone: PillTone::Active,
            headline,
            outcome: duration,
            outcome_tone: PillTone::Active,
            pills,
        };
    }

    let (tone, outcome, outcome_tone) = settled_outcome(group, &collapsed, duration);
    let phrase = settled_phrase(&collapsed, group.calls());
    let steps_word = if step_count == 1 {
        "step"
    } else {
        "steps"
    };
    let headline = text!("{phrase} · {step_count} {steps_word}");

    ActivitySummary { tone, headline, outcome, outcome_tone, pills }
}

/// Coalesces consecutive calls sharing the same [`PhaseKind`] into phase segments.
fn coalesce_phases(calls: &[ToolCall]) -> Vec<PhaseSegment> {
    let mut phases: Vec<PhaseSegment> = Vec::new();
    for call in calls {
        let bare = label::bare_name(call.name.as_str());
        let kind = classify_phase(bare);
        let can_merge = phases.last().is_some_and(|last| can_merge_into(last, &kind, call.status));
        if can_merge {
            if let Some(last) = phases.last_mut() {
                fold_call_into(last, bare, call);
            }
        } else {
            let mut seg = PhaseSegment::new(kind, bare, call);
            fold_call_into(&mut seg, bare, call);
            phases.push(seg);
        }
    }

    phases
}

/// Returns whether a new call of `kind` and `status` coalesces cleanly into `last`.
fn can_merge_into(last: &PhaseSegment, kind: &PhaseKind, status: ToolStatus) -> bool {
    if last.kind != *kind {
        return false;
    }
    if *kind == PhaseKind::Build {
        let last_failed = matches!(last.status, PhaseStatus::Failed | PhaseStatus::Denied);
        let next_passed = status == ToolStatus::Done;
        if last_failed && next_passed {
            return false;
        }
    }

    true
}

impl PhaseSegment {
    fn new(kind: PhaseKind, bare: &str, call: &ToolCall) -> Self {
        let read_kind = if matches!(bare, "list_tree" | "list_resources") {
            ReadKind::List
        } else if matches!(bare, "read_recent" | "actor_logs" | "engine_stats" | "render_stats" | "recent_stalls") {
            ReadKind::Logs
        } else {
            ReadKind::Files
        };

        Self {
            kind,
            count: 0,
            files: Vec::new(),
            build_number: None,
            recovered_from_build: None,
            recovered_error: false,
            sandbox_findings: None,
            git_action: git_action_of(bare),
            audio_bounced: bare.contains("bounce"),
            read_kind,
            status: PhaseStatus::of_call(call.status),
        }
    }
}

/// Folds one `ToolCall` into its owning `PhaseSegment`.
fn fold_call_into(seg: &mut PhaseSegment, bare: &str, call: &ToolCall) {
    seg.count += 1;
    seg.status = seg.status.merge(PhaseStatus::of_call(call.status));

    if seg.kind == PhaseKind::Read {
        let is_list = matches!(bare, "list_tree" | "list_resources");
        let is_logs = matches!(bare, "read_recent" | "actor_logs" | "engine_stats" | "render_stats" | "recent_stalls");
        let mismatch_list = seg.read_kind == ReadKind::List && !is_list;
        let mismatch_logs = seg.read_kind == ReadKind::Logs && !is_logs;
        if mismatch_list || mismatch_logs {
            seg.read_kind = ReadKind::Files;
        }
    }

    if matches!(seg.kind, PhaseKind::Read | PhaseKind::Edit) {
        if let Some(name) = basename_of(call.target.as_str()) {
            push_unique(&mut seg.files, name);
        }
    }

    if seg.kind == PhaseKind::Build {
        if let Some(number) = extract_build_number(call) {
            seg.build_number = Some(number);
        }
    }

    if seg.kind == PhaseKind::Sandbox {
        if let Some(findings) = extract_findings_count(call) {
            seg.sandbox_findings = Some(findings);
        }
    }

    if seg.kind == PhaseKind::Git {
        let next = git_action_of(bare);
        if seg.count > 1 && seg.git_action != next {
            seg.git_action = GitAction::Sync;
        }
    }

    if seg.kind == PhaseKind::Audio && bare.contains("bounce") {
        seg.audio_bounced = true;
    }
}

/// Collapses retry cycles like `Build(err) → Edit → Build(ok)` or `Build(err) → Build(ok)` into a single
/// `Build #N err → fixed` pill while merging any fix-up edits into the preceding edit pill when adjacent.
fn collapse_build_retries(phases: &[PhaseSegment]) -> Vec<PhaseSegment> {
    let mut out: Vec<PhaseSegment> = Vec::with_capacity(phases.len());
    let mut idx = 0;

    while idx < phases.len() {
        let current_failed_build = phases[idx].kind == PhaseKind::Build && phases[idx].status == PhaseStatus::Failed;

        // Pattern A: Build(err) -> Build(ok)
        if current_failed_build && idx + 1 < phases.len() {
            let next_ok_build = phases[idx + 1].kind == PhaseKind::Build && phases[idx + 1].status == PhaseStatus::Done;
            if next_ok_build {
                let mut fixed = phases[idx + 1].clone();
                fixed.count += phases[idx].count;
                fixed.recovered_error = true;
                fixed.recovered_from_build = phases[idx].build_number.or(fixed.build_number);
                out.push(fixed);
                idx += 2;
                continue;
            }
        }

        // Pattern B: Build(err) -> Edit -> Build(ok)
        if current_failed_build && idx + 2 < phases.len() {
            let mid_edit = phases[idx + 1].kind == PhaseKind::Edit;
            let next_ok_build = phases[idx + 2].kind == PhaseKind::Build && phases[idx + 2].status == PhaseStatus::Done;
            if mid_edit && next_ok_build {
                if let Some(prev) = out.last_mut() {
                    if prev.kind == PhaseKind::Edit {
                        prev.count += phases[idx + 1].count;
                        for file in &phases[idx + 1].files {
                            push_unique(&mut prev.files, file.clone());
                        }
                    } else {
                        out.push(phases[idx + 1].clone());
                    }
                } else {
                    out.push(phases[idx + 1].clone());
                }

                let mut fixed = phases[idx + 2].clone();
                fixed.count += phases[idx].count;
                fixed.recovered_error = true;
                fixed.recovered_from_build = phases[idx].build_number.or(fixed.build_number);
                out.push(fixed);
                idx += 3;
                continue;
            }
        }

        out.push(phases[idx].clone());
        idx += 1;
    }

    out
}

/// Converts coalesced phase segments into at most [`MAX_PILLS`] display pills.
fn render_pills(phases: &[PhaseSegment]) -> Vec<ActivityPill> {
    if phases.len() <= MAX_PILLS {
        return phases
            .iter()
            .enumerate()
            .map(|(at, phase)| make_pill(at, phase_label(phase), phase_tone(phase)))
            .collect();
    }

    let head = 2;
    let tail = MAX_PILLS - head - 1;
    let skipped = phases.len().saturating_sub(head + tail);
    let skipped_steps: usize = phases[head..phases.len() - tail].iter().map(|phase| phase.count).sum();
    let ellipsis_label = if skipped_steps > skipped {
        text!("+{skipped_steps} steps")
    } else {
        text!("+{skipped} more")
    };

    let mut pills = Vec::with_capacity(MAX_PILLS);
    for (at, phase) in phases[..head].iter().enumerate() {
        pills.push(make_pill(at, phase_label(phase), phase_tone(phase)));
    }
    pills.push(make_pill(head, ellipsis_label, PillTone::Neutral));
    for (offset, phase) in phases[phases.len() - tail..].iter().enumerate() {
        pills.push(make_pill(head + 1 + offset, phase_label(phase), phase_tone(phase)));
    }

    pills
}

fn make_pill(at: usize, label: Str, tone: PillTone) -> ActivityPill {
    ActivityPill { index: u32::try_from(at).unwrap_or(u32::MAX), label, tone, has_arrow: at > 0 }
}

/// Renders one phase segment's compact pill label.
fn phase_label(phase: &PhaseSegment) -> Str {
    match &phase.kind {
        PhaseKind::Read => read_pill_label(phase),
        PhaseKind::Search => search_pill_label(phase),
        PhaseKind::Edit => edit_pill_label(phase),
        PhaseKind::Build => build_pill_label(phase),
        PhaseKind::Sandbox => sandbox_pill_label(phase),
        PhaseKind::Patch => match phase.status {
            PhaseStatus::Running => text!("Queuing patch…"),
            PhaseStatus::Done => text!("Queued patch"),
            PhaseStatus::Failed => text!("Patch err"),
            PhaseStatus::Denied => text!("Patch denied"),
        },
        PhaseKind::Commit => match phase.status {
            PhaseStatus::Running => text!("Committing…"),
            PhaseStatus::Done => text!("Committed"),
            PhaseStatus::Failed => text!("Commit err"),
            PhaseStatus::Denied => text!("Commit denied"),
        },
        PhaseKind::Git => match phase.git_action {
            GitAction::Pull => text!("Pulled git"),
            GitAction::Push => text!("Pushed git"),
            GitAction::Branch => text!("Branches"),
            GitAction::Sync => text!("Synced git"),
        },
        PhaseKind::Audio => {
            if phase.audio_bounced {
                text!("Bounced audio")
            } else {
                text!("Audio")
            }
        }
        PhaseKind::Capture => {
            if phase.count == 1 {
                text!("Captured frame")
            } else {
                text!("Captured {} frames", phase.count)
            }
        }
        PhaseKind::Worker => {
            if phase.count == 1 {
                text!("Worker")
            } else {
                text!("{} workers", phase.count)
            }
        }
        PhaseKind::Other(name) => {
            if phase.count == 1 {
                name.clone()
            } else {
                text!("{name} ×{}", phase.count)
            }
        }
    }
}

fn read_pill_label(phase: &PhaseSegment) -> Str {
    if phase.read_kind == ReadKind::List {
        return text!("Listed files");
    }
    if phase.read_kind == ReadKind::Logs {
        return if phase.count == 1 {
            text!("Read logs")
        } else {
            text!("Read {} logs", phase.count)
        };
    }
    if phase.files.len() == 1 && phase.count == 1 {
        return text!("Read {}", phase.files[0]);
    }
    let count = phase.files.len().max(phase.count);
    if count == 1 {
        text!("Read 1 file")
    } else {
        text!("Read {count} files")
    }
}

fn search_pill_label(phase: &PhaseSegment) -> Str {
    if phase.count == 1 {
        text!("Searched workspace")
    } else {
        text!("Searched {} queries", phase.count)
    }
}

fn edit_pill_label(phase: &PhaseSegment) -> Str {
    match phase.files.as_slice() {
        [] => {
            if phase.count == 1 {
                text!("Edited 1 file")
            } else {
                text!("Edited {} files", phase.count)
            }
        }
        [only] => text!("Edited {only}"),
        [first, second] => text!("Edited {first}, {second}"),
        many => {
            let extra = many.len().saturating_sub(MAX_EDITED_NAMES);
            text!("Edited {}, {} +{extra}", many[0], many[1])
        }
    }
}

fn build_pill_label(phase: &PhaseSegment) -> Str {
    if phase.recovered_error {
        return phase
            .recovered_from_build
            .map_or_else(|| text!("Build err → fixed"), |num| text!("Build #{num} err → fixed"));
    }
    match (phase.build_number, phase.status) {
        (Some(num), PhaseStatus::Running) => text!("Build #{num}…"),
        (Some(num), PhaseStatus::Done) => text!("Build #{num}"),
        (Some(num), PhaseStatus::Failed) => text!("Build #{num} err"),
        (Some(num), PhaseStatus::Denied) => text!("Build #{num} denied"),
        (None, PhaseStatus::Running) => text!("Building…"),
        (None, PhaseStatus::Done) => text!("Build ok"),
        (None, PhaseStatus::Failed) => text!("Build err"),
        (None, PhaseStatus::Denied) => text!("Build denied"),
    }
}

fn sandbox_pill_label(phase: &PhaseSegment) -> Str {
    if let Some(findings) = phase.sandbox_findings {
        let word = if findings == 1 {
            "finding"
        } else {
            "findings"
        };
        return text!("Environment {findings} {word}");
    }
    match phase.status {
        PhaseStatus::Running => text!("Environment…"),
        PhaseStatus::Done => text!("Environment ok"),
        PhaseStatus::Failed => text!("Environment err"),
        PhaseStatus::Denied => text!("Environment denied"),
    }
}

/// Picks the semantic tone for one coalesced phase pill.
fn phase_tone(phase: &PhaseSegment) -> PillTone {
    match phase.status {
        PhaseStatus::Running => return PillTone::Active,
        PhaseStatus::Failed | PhaseStatus::Denied => return PillTone::Danger,
        PhaseStatus::Done => {}
    }

    match phase.kind {
        PhaseKind::Build => {
            if phase.recovered_error {
                PillTone::Warning
            } else {
                PillTone::Success
            }
        }
        PhaseKind::Sandbox => match phase.sandbox_findings {
            Some(0) | None => PillTone::Success,
            Some(_) => PillTone::Warning,
        },
        PhaseKind::Patch | PhaseKind::Commit => PillTone::Success,
        PhaseKind::Read
        | PhaseKind::Search
        | PhaseKind::Edit
        | PhaseKind::Git
        | PhaseKind::Audio
        | PhaseKind::Capture
        | PhaseKind::Worker
        | PhaseKind::Other(_) => PillTone::Neutral,
    }
}

/// Builds Line-1 headline for a still-running burst.
fn running_headline(calls: &[ToolCall], step_count: usize) -> Str {
    let steps_word = if step_count == 1 {
        "step"
    } else {
        "steps"
    };
    let active = calls.iter().rev().find(|call| call.status == ToolStatus::Running).or_else(|| calls.last());
    let Some(call) = active else {
        return text!("Working · {step_count} {steps_word}");
    };
    let hint = label::fit_label(&call.label(), ACTIVE_HINT_CHARS);

    text!("Working · {step_count} {steps_word} · {hint}")
}

/// Determines header tone, trailing outcome badge, and outcome tone for a settled burst.
fn settled_outcome(group: &ToolGroup, phases: &[PhaseSegment], duration: Str) -> (PillTone, Str, PillTone) {
    let unresolved_failed = phases.iter().filter(|phase| phase.status == PhaseStatus::Failed).count();
    let denied = group.denied().count();
    if denied > 0 {
        return (PillTone::Danger, text!("{denied} denied"), PillTone::Danger);
    }
    if unresolved_failed > 0 {
        let any_succeeded = phases.iter().any(|phase| phase.status == PhaseStatus::Done);
        let header_tone = if any_succeeded {
            PillTone::Warning
        } else {
            PillTone::Danger
        };
        let label = if unresolved_failed == 1 {
            text!("1 failed")
        } else {
            text!("{unresolved_failed} failed")
        };
        return (header_tone, label, PillTone::Danger);
    }

    let queued_patch = phases.iter().any(|phase| phase.kind == PhaseKind::Patch && phase.status == PhaseStatus::Done);
    if queued_patch {
        return (PillTone::Success, text!("Queued · {duration}"), PillTone::Success);
    }

    let sandbox_warn =
        phases.iter().any(|phase| phase.kind == PhaseKind::Sandbox && phase.sandbox_findings.is_some_and(|n| n > 0));
    if sandbox_warn {
        return (PillTone::Warning, duration, PillTone::Warning);
    }

    (PillTone::Success, duration, PillTone::Neutral)
}

/// Picks a concise human headline phrase for a settled burst from its coalesced phases.
fn settled_phrase(phases: &[PhaseSegment], calls: &[ToolCall]) -> Str {
    let has = |target: PhaseKind| phases.iter().any(|phase| phase.kind == target);
    let has_patch = has(PhaseKind::Patch);
    let has_build = has(PhaseKind::Build);
    let has_commit = has(PhaseKind::Commit);
    let has_edit = has(PhaseKind::Edit);
    let has_sandbox = has(PhaseKind::Sandbox);
    let has_read = has(PhaseKind::Read) || has(PhaseKind::Search);

    if has_patch && has_build {
        return text!("Built & queued patch");
    }
    if has_patch {
        return text!("Queued patch");
    }
    if has_commit && has_edit {
        return text!("Edited & committed");
    }
    if has_commit {
        return text!("Committed changes");
    }
    if has_build && has_edit {
        return text!("Edited & built");
    }
    if has_build {
        return text!("Built project");
    }
    if has_sandbox && has_edit {
        return text!("Edited & verified UI");
    }
    if has_sandbox {
        return text!("Verified in Environment");
    }
    if has_edit && has_read {
        return text!("Inspected & edited");
    }
    if has_edit {
        return text!("Edited files");
    }
    if has(PhaseKind::Git) {
        return text!("Synced git");
    }
    if has(PhaseKind::Audio) {
        return text!("Processed audio");
    }
    if has_read {
        if calls.len() == 1 {
            return label::fit_label(&calls[0].label(), 28);
        }
        return text!("Explored workspace");
    }
    if calls.len() == 1 {
        return label::fit_label(&calls[0].label(), 28);
    }

    text!("Completed activity")
}

/// Classifies a bare (MCP-prefix-stripped) tool name into a [`PhaseKind`].
fn classify_phase(bare: &str) -> PhaseKind {
    match bare {
        "read_file" | "read_file_at" | "list_tree" | "list_resources" | "read_diagnostics" | "read_history"
        | "read_recent" | "actor_logs" | "engine_stats" | "render_stats" | "recent_stalls" | "commit_log"
        | "show_commit" | "diff_trees" | "view_file" => PhaseKind::Read,
        "search_tree" | "grep" | "grep_search" | "find_by_name" | "search_files" | "search" => PhaseKind::Search,
        "edit_file"
        | "write_file"
        | "replace_file_content"
        | "multi_replace_file_content"
        | "write_to_file"
        | "patch_file"
        | "delete_file" => PhaseKind::Edit,
        "build" | "request_build" | "wait_for_build" | "publish_build" | "plan_crate_graph" | "deploy_crate"
        | "build_crate" | "cargo_build" | "cargo_test" | "run_tests" | "list_tests" | "run_test_batch" => {
            PhaseKind::Build
        }
        "test_screen"
        | "open_environment"
        | "open_screen_environment"
        | "open_build_environment"
        | "inspect_environment"
        | "drive_environment"
        | "drive_environment_screen"
        | "step_environment"
        | "set_environment_playback"
        | "reset_environment"
        | "resize_environment"
        | "capture_environment"
        | "capture_environment_image"
        | "control_environment_stage"
        | "read_environment_logs"
        | "close_environment"
        | "list_environments" => PhaseKind::Sandbox,
        "send_patch" | "submit_patch" => PhaseKind::Patch,
        "commit_workspace" => PhaseKind::Commit,
        "manage_git_links" | "git_pull" | "pull_git" | "git_push" | "push_git" | "git_fetch" | "git_status"
        | "add_git_remote" | "remove_git_remote" | "list_branches" | "create_branch" => PhaseKind::Git,
        "inspect_screen" | "capture_frame" | "capture_stage" => PhaseKind::Capture,
        "manage_agents" | "spawn_worker" | "list_workers" => PhaseKind::Worker,
        _ => classify_domain_fallback(bare),
    }
}

fn classify_domain_fallback(bare: &str) -> PhaseKind {
    if bare.contains("audio") || bare.contains("bounce") || bare.contains("synth") || bare.contains("piano") {
        return PhaseKind::Audio;
    }
    if bare.contains("environment") || bare.contains("sandbox") {
        return PhaseKind::Sandbox;
    }
    if bare.contains("build") {
        return PhaseKind::Build;
    }
    if bare.contains("git") {
        return PhaseKind::Git;
    }

    PhaseKind::Other(label::readable_name(bare))
}

fn git_action_of(bare: &str) -> GitAction {
    if bare.contains("pull") || bare.contains("fetch") {
        GitAction::Pull
    } else if bare.contains("push") {
        GitAction::Push
    } else if bare.contains("branch") {
        GitAction::Branch
    } else {
        GitAction::Sync
    }
}

/// Extracts a compact filename basename (`src/audio/mod.rs` → `mod.rs`, `src/audio.rs` → `audio.rs`).
fn basename_of(target: &str) -> Option<Str> {
    let trimmed = target.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let leaf = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if leaf.is_empty() {
        return None;
    }

    Some(Str::copy_str(leaf))
}

fn push_unique(list: &mut Vec<Str>, item: Str) {
    if !list.iter().any(|existing| existing == &item) {
        list.push(item);
    }
}

/// Extracts an optional build sequence number (`#14`, `"build":14`, `"build_seq":14`) from a tool call.
fn extract_build_number(call: &ToolCall) -> Option<u64> {
    if let Some(num) = parse_hash_number(call.title.as_str()) {
        return Some(num);
    }
    if let Some(num) = parse_json_u64(call.input.as_str(), "build") {
        return Some(num);
    }

    parse_json_u64(call.input.as_str(), "build_seq")
}

/// Extracts an `Environment` findings count (e.g. `"0 findings"`, `"3 findings"`, `"findings":0`) when reported.
fn extract_findings_count(call: &ToolCall) -> Option<u32> {
    if let Some(num) = parse_preceding_u32(call.title.as_str(), "finding") {
        return Some(num);
    }
    if let Some(num) = parse_json_u64(call.input.as_str(), "findings") {
        return u32::try_from(num).ok();
    }

    None
}

fn parse_hash_number(haystack: &str) -> Option<u64> {
    let (_, rest) = haystack.split_once('#')?;
    let digits_len = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return None;
    }

    rest[..digits_len].parse::<u64>().ok()
}

fn parse_json_u64(json: &str, key: &str) -> Option<u64> {
    let needle = text!("\"{key}\"");
    let (_, after_key) = json.split_once(needle.as_str())?;
    let after_colon = after_key.trim_start().strip_prefix(':')?.trim_start();
    let digits_len = after_colon.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return None;
    }

    after_colon[..digits_len].parse::<u64>().ok()
}

fn parse_preceding_u32(haystack: &str, keyword: &str) -> Option<u32> {
    let (before, _) = haystack.split_once(keyword)?;
    let trimmed = before.trim_end();
    let token = trimmed.rsplit(|ch: char| !ch.is_ascii_digit()).next()?;
    if token.is_empty() {
        return None;
    }

    token.parse::<u32>().ok()
}

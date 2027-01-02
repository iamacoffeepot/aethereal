//! What a call's row says of it: a person's words for what the call does or did (`Read crates/desk.rs`, `Listed
//! workspace files`) in place of the tool's programmatic name (`mcp_bloomery_read_file`), which its tooltip keeps for a
//! person who wants to see what ran. A tool the desk knows is said in its own words, in the present while it runs and
//! the past once it ended; any other by the agent's title when that says more than the name does, or by its name made
//! readable, its server's `mcp_` prefix cut and its underscores spaced.

use super::ToolStatus;
use aethereal_data::{Budget, Json, JsonView, Str, read_json, text};
use std::path::Path;

#[cfg(test)]
mod tests;

/// The members of a call's input that name the file or folder it works on, in the order they are looked for.
const TARGET_FIELDS: &[&str] = &[
    "intent",
    "path",
    "Path",
    "file_path",
    "filePath",
    "AbsolutePath",
    "TargetFile",
    "relative_path",
    "DirectoryPath",
    "SearchDirectory",
    "crate_dir",
    "prefix",
    "root",
    "query",
    "Query",
    "revision",
    "actor",
    "stage",
];

/// A tool the desk says in its own words, by its name once its server's prefix is cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Known {
    ListTree,
    SearchTree,
    ReadFile,
    ReadFileAt,
    EditFile,
    WriteFile,
    DiffTrees,
    CommitLog,
    ShowCommit,
    ReadRecent,
    ActorLogs,
    CaptureFrame,
    EngineStats,
    RenderStats,
    RecentStalls,
    ListResources,
    WaitForBuild,
    DeployCrate,
    Build,
    SendPatch,
    SubmitPatch,
    OpenEnvironment,
    OpenScreenEnvironment,
    OpenBuildEnvironment,
    InspectEnvironment,
    DriveEnvironment,
    StepEnvironment,
    SetEnvironmentPlayback,
    ResetEnvironment,
    ResizeEnvironment,
    CaptureEnvironment,
    CloseEnvironment,
    ListEnvironments,
    InspectScreen,
    TestScreen,
    ReadDiagnostics,
    ReadHistory,
    ManageBoard,
    ManageAgents,
    ManageGitLinks,
    SpawnWorker,
    ListWorkers,
}

impl Known {
    /// The tool named `bare`, its server's prefix cut, if the desk knows it.
    fn named(bare: &str) -> Option<Self> {
        match bare {
            "list_tree" => Some(Self::ListTree),
            "search_tree" => Some(Self::SearchTree),
            "read_file" => Some(Self::ReadFile),
            "read_file_at" => Some(Self::ReadFileAt),
            "edit_file" => Some(Self::EditFile),
            "write_file" => Some(Self::WriteFile),
            "diff_trees" => Some(Self::DiffTrees),
            "commit_log" => Some(Self::CommitLog),
            "show_commit" => Some(Self::ShowCommit),
            "read_recent" => Some(Self::ReadRecent),
            "actor_logs" => Some(Self::ActorLogs),
            "capture_frame" => Some(Self::CaptureFrame),
            "engine_stats" => Some(Self::EngineStats),
            "render_stats" => Some(Self::RenderStats),
            "recent_stalls" => Some(Self::RecentStalls),
            "list_resources" => Some(Self::ListResources),
            "wait_for_build" => Some(Self::WaitForBuild),
            "deploy_crate" => Some(Self::DeployCrate),
            "build" => Some(Self::Build),
            "send_patch" => Some(Self::SendPatch),
            "submit_patch" => Some(Self::SubmitPatch),
            "open_environment" => Some(Self::OpenEnvironment),
            "open_screen_environment" => Some(Self::OpenScreenEnvironment),
            "open_build_environment" => Some(Self::OpenBuildEnvironment),
            "inspect_environment" => Some(Self::InspectEnvironment),
            "drive_environment" | "drive_environment_screen" => Some(Self::DriveEnvironment),
            "step_environment" => Some(Self::StepEnvironment),
            "set_environment_playback" => Some(Self::SetEnvironmentPlayback),
            "reset_environment" => Some(Self::ResetEnvironment),
            "resize_environment" => Some(Self::ResizeEnvironment),
            "capture_environment" | "capture_environment_image" => Some(Self::CaptureEnvironment),
            "close_environment" => Some(Self::CloseEnvironment),
            "list_environments" => Some(Self::ListEnvironments),
            "inspect_screen" => Some(Self::InspectScreen),
            "test_screen" => Some(Self::TestScreen),
            "read_diagnostics" => Some(Self::ReadDiagnostics),
            "read_history" => Some(Self::ReadHistory),
            "manage_board" => Some(Self::ManageBoard),
            "manage_agents" => Some(Self::ManageAgents),
            "manage_git_links" => Some(Self::ManageGitLinks),
            "spawn_worker" => Some(Self::SpawnWorker),
            "list_workers" => Some(Self::ListWorkers),
            _ => None,
        }
    }

    /// Its verb while it runs and once it ended.
    const fn verbs(self) -> (&'static str, &'static str) {
        match self {
            Self::ListTree | Self::ListResources | Self::ListEnvironments => ("Listing", "Listed"),
            Self::SearchTree => ("Searching", "Searched"),
            Self::ReadFile
            | Self::ReadFileAt
            | Self::CommitLog
            | Self::ReadHistory
            | Self::ReadDiagnostics
            | Self::ReadRecent
            | Self::ActorLogs
            | Self::EngineStats
            | Self::RenderStats
            | Self::RecentStalls => ("Reading", "Read"),
            Self::EditFile => ("Editing", "Edited"),
            Self::WriteFile => ("Writing", "Wrote"),
            Self::DiffTrees => ("Diffing", "Diffed"),
            Self::ShowCommit | Self::InspectEnvironment | Self::InspectScreen => ("Inspecting", "Inspected"),
            Self::TestScreen => ("Testing", "Tested"),
            Self::ManageBoard | Self::ManageAgents | Self::ManageGitLinks => ("Managing", "Managed"),
            Self::WaitForBuild => ("Waiting for", "Waited for"),
            Self::CaptureFrame | Self::CaptureEnvironment => ("Capturing", "Captured"),
            Self::DeployCrate => ("Deploying", "Deployed"),
            Self::Build => ("Building", "Built"),
            Self::SendPatch => ("Sending", "Sent"),
            Self::SubmitPatch => ("Queuing", "Queued"),
            Self::OpenEnvironment | Self::OpenScreenEnvironment | Self::OpenBuildEnvironment => ("Opening", "Opened"),
            Self::DriveEnvironment => ("Driving", "Drove"),
            Self::StepEnvironment => ("Stepping", "Stepped"),
            Self::SetEnvironmentPlayback => ("Updating", "Updated"),
            Self::ResetEnvironment => ("Resetting", "Reset"),
            Self::ResizeEnvironment => ("Resizing", "Resized"),
            Self::CloseEnvironment => ("Closing", "Closed"),
            Self::SpawnWorker => ("Dispatching", "Dispatched"),
            Self::ListWorkers => ("Checking", "Checked"),
        }
    }

    /// What it does, or did, standing at `status`, on `target`, the file or folder its input names, or the empty text
    /// when it names none.
    fn says(self, target: &Str, status: ToolStatus) -> Str {
        let (running, ended) = self.verbs();
        let verb = match status {
            ToolStatus::Running => running,
            ToolStatus::Done | ToolStatus::Failed | ToolStatus::Denied => ended,
        };
        let target = (!target.is_empty()).then_some(target.as_str());
        match self {
            Self::ListTree => target.map_or_else(|| text!("{verb} workspace files"), |t| text!("{verb} files in {t}")),
            Self::SearchTree => target.map_or_else(|| text!("{verb} workspace"), |t| text!("{verb} {t}")),
            Self::ReadFile | Self::ReadFileAt | Self::EditFile | Self::WriteFile => target.map_or_else(
                || text!("{verb} a file"),
                |t| {
                    internal_harness_summary(t).map_or_else(|| text!("{verb} {t}"), |summary| text!("{verb} {summary}"))
                },
            ),
            Self::DiffTrees => target.map_or_else(|| text!("{verb} workspace trees"), |t| text!("{verb} {t}")),
            Self::CommitLog => {
                target.map_or_else(|| text!("{verb} commit history"), |t| text!("{verb} history of {t}"))
            }
            Self::ShowCommit => target.map_or_else(|| text!("{verb} commit"), |t| text!("{verb} commit {t}")),
            Self::ReadRecent => text!("{verb} recent logs"),
            Self::ActorLogs => target.map_or_else(|| text!("{verb} actor logs"), |t| text!("{verb} logs for {t}")),
            Self::CaptureFrame => text!("{verb} frame"),
            Self::EngineStats => text!("{verb} engine stats"),
            Self::RenderStats => text!("{verb} render stats"),
            Self::RecentStalls => text!("{verb} recent stalls"),
            Self::ListResources => text!("{verb} resources"),
            Self::WaitForBuild => text!("{verb} build"),
            Self::DeployCrate => target.map_or_else(|| text!("{verb} crate"), |t| text!("{verb} {t}")),
            Self::Build => target.map_or_else(|| text!("{verb} crate"), |t| text!("{verb} {t}")),
            Self::SendPatch => target.map_or_else(|| text!("{verb} patch"), |t| text!("{verb} patch for {t}")),
            Self::SubmitPatch => target.map_or_else(|| text!("{verb} patch"), |t| text!("{verb} patch for {t}")),
            Self::OpenEnvironment
            | Self::OpenScreenEnvironment
            | Self::InspectEnvironment
            | Self::DriveEnvironment
            | Self::StepEnvironment
            | Self::SetEnvironmentPlayback
            | Self::ResetEnvironment
            | Self::ResizeEnvironment
            | Self::CaptureEnvironment
            | Self::CloseEnvironment => text!("{verb} environment"),
            Self::OpenBuildEnvironment => text!("{verb} build environment"),
            Self::ListEnvironments => text!("{verb} environments"),
            Self::InspectScreen => target.map_or_else(|| text!("{verb} screen"), |t| text!("{verb} screen {t}")),
            Self::TestScreen => target.map_or_else(|| text!("{verb} screen"), |t| text!("{verb} screen {t}")),
            Self::ReadDiagnostics => text!("{verb} diagnostics"),
            Self::ReadHistory => target.map_or_else(|| text!("{verb} history"), |t| text!("{verb} history of {t}")),
            Self::ManageBoard => text!("{verb} board"),
            Self::ManageAgents => text!("{verb} agents"),
            Self::ManageGitLinks => text!("{verb} branches and links"),
            Self::SpawnWorker => {
                target.map_or_else(|| text!("{verb} background worker"), |t| text!("{verb} worker · {t}"))
            }
            Self::ListWorkers => text!("{verb} workers"),
        }
    }
}

/// What a call's row says of it: the tool `name` the agent named (the empty text when it named none), its `title`,
/// the file or folder its input names `target`, standing at `status`.
#[must_use]
pub fn describe(name: &Str, title: &Str, target: &Str, status: ToolStatus) -> Str {
    let bare = bare(name);
    if let Some(known) = Known::named(bare) {
        return known.says(target, status);
    }

    // A title that only repeats the name says nothing more, as agents often send the tool's name as its title.
    let repeats = title.as_str() == name.as_str() || title.as_str() == bare;
    let informative = !title.is_empty() && !repeats;
    if informative || name.is_empty() {
        return sanitize_title(title);
    }
    readable(bare)
}

/// Classifies noisy internal agent-harness paths (MCP tool schemas, system-generated step outputs, host agent state)
/// into a concise, safe human phrase so raw host temp paths never pollute the user activity log.
fn internal_harness_summary(target: &str) -> Option<&'static str> {
    let normalized = target.replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    let has_ext = |ext: &str| Path::new(&lower).extension().is_some_and(|found| found.eq_ignore_ascii_case(ext));
    let is_step_output = lower.contains("/.system_generated/steps/")
        || (lower.contains("/steps/") && (lower.ends_with("/output.txt") || has_ext("log")));
    if is_step_output || lower.ends_with("/transcript.jsonl") || lower.ends_with("/transcript_full.jsonl") {
        return Some("tool output");
    }
    let is_harness_root = lower
        .split('/')
        .any(|segment| segment.strip_prefix('.').is_some_and(|name| matches!(name, "gemini" | "claude" | "codex")));
    if (is_harness_root || lower.contains("/antigravity/mcp/")) && lower.contains("/mcp/") && has_ext("json") {
        return Some("tool schema");
    }
    if is_harness_root {
        return Some("agent metadata");
    }
    None
}

/// Strips raw internal harness paths embedded inside an unrecognised tool's free-form title.
fn sanitize_title(title: &Str) -> Str {
    if let Some(split_at) = title.rfind(' ') {
        let prefix = &title[..=split_at];
        let tail = &title[split_at + 1..];
        if let Some(summary) = internal_harness_summary(tail) {
            return text!("{prefix}{summary}");
        }
    }
    if let Some(summary) = internal_harness_summary(title.as_str()) {
        return text!("Read {summary}");
    }
    title.clone()
}

/// `name` with its MCP server's prefix cut: `mcp__<server>__<tool>` and `mcp_<server>_<tool>` are both `<tool>`, and
/// any other name is itself.
#[must_use]
pub fn bare_name(name: &str) -> &str {
    bare(name)
}

/// `bare` as human-readable words with underscores/hyphens spaced and leading capital.
#[must_use]
pub fn readable_name(bare: &str) -> Str {
    readable(bare)
}

/// `name` with its MCP server's prefix cut: `mcp__<server>__<tool>` and `mcp_<server>_<tool>` are both `<tool>`, and
/// any other name is itself.
fn bare(name: &str) -> &str {
    if let Some(rest) = name.strip_prefix("mcp__") {
        return rest.rsplit_once("__").map_or(rest, |(_, tool)| tool);
    }
    let Some(rest) = name.strip_prefix("mcp_") else {
        return name;
    };
    rest.split_once('_').map_or(rest, |(_, tool)| tool)
}

/// `bare` as words: its underscores and hyphens spaced, and its first letter a capital.
fn readable(bare: &str) -> Str {
    let mut words = String::with_capacity(bare.len());
    for (at, character) in bare.char_indices() {
        let spaced = match character {
            '_' | '-' => ' ',
            _ => character,
        };
        if at == 0 {
            words.extend(spaced.to_uppercase());
        } else {
            words.push(spaced);
        }
    }

    Str::from_owned(words)
}

/// The file or folder `input`, a call's input as the agent sent it, names: the first of [`TARGET_FIELDS`] it holds as
/// text, or the empty text when it holds none or is no JSON object.
#[must_use]
pub fn target_of(input: &Json) -> Str {
    let text = input.as_str();
    let Ok(tree) = read_json(text, &mut Budget::for_json(text)) else {
        return Str::empty();
    };
    let root = JsonView::root(&tree);

    TARGET_FIELDS.iter().find_map(|field| root.field(field).and_then(|value| value.str())).unwrap_or_default()
}

/// Shortens a path by dropping leading segments (`…/tail/file.rs`) when it contains `/`, or cuts the end with `…`
/// for non-path targets, so the result stays within `max_chars` characters.
fn shorten_target(target: &str, max_chars: usize) -> Str {
    if target.chars().count() <= max_chars {
        return Str::copy_str(target);
    }
    if max_chars <= 1 {
        return Str::from_static("…");
    }
    if target.contains('/') {
        let segments: Vec<&str> = target.split('/').filter(|seg| !seg.is_empty()).collect();
        if !segments.is_empty() {
            let mut count = 0usize;
            let mut chars = 1usize; // leading `…`
            for &seg in segments.iter().rev() {
                let needed = 1 + seg.chars().count(); // `/` + segment
                if chars + needed <= max_chars {
                    chars += needed;
                    count += 1;
                } else {
                    break;
                }
            }
            if count > 0 {
                let tail = segments[segments.len() - count..].join("/");
                return text!("…/{tail}");
            }
            let last = segments[segments.len() - 1];
            let keep = max_chars - 1;
            let total = last.chars().count();
            if let Some((start, _)) = last.char_indices().nth(total.saturating_sub(keep)) {
                return text!("…{}", &last[start..]);
            }
        }
    }
    let keep = max_chars - 1;
    match target.char_indices().nth(keep) {
        Some((cut, _)) => text!("{}…", target[..cut].trim_end()),
        None => Str::copy_str(target),
    }
}

/// Fits a single-line tool label into `max_chars` characters, preserving leading verbs and shortening trailing paths
/// from the start (`Read …/desk/styles.rs`) so the filename stays visible.
#[must_use]
pub fn fit_label(label: &Str, max_chars: usize) -> Str {
    if label.chars().count() <= max_chars {
        return label.clone();
    }
    if max_chars <= 1 {
        return Str::from_static("…");
    }
    if let Some(split_at) = label.rfind(' ') {
        let prefix = &label[..=split_at];
        let tail = &label[split_at + 1..];
        let prefix_chars = prefix.chars().count();
        if tail.contains('/') && prefix_chars + 6 <= max_chars {
            let shortened = shorten_target(tail, max_chars - prefix_chars);
            return text!("{prefix}{shortened}");
        }
    }
    shorten_target(label.as_str(), max_chars)
}

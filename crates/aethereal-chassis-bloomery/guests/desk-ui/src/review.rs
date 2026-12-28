//! Structured Code Review view models for `Desk`: GitHub-PR-style multi-file collapsible unified diffs
//! with exact line numbers for Alt-click `:review/<file>:L<num>:` references, plus authentic Sabi Cost (`sabi-cost`)
//! asymptotic complexity & proof summaries and Sabi Attention (`sabi-attention`) salience-ranked reviewer triage frames.

use aethereal_bloomery_stage::{MergeStatus, QueuedPatch};
use aethereal_data::{Str, text};
use std::collections::BTreeMap;
use std::path::Path;

/// Semantic kind of one unified diff line inside the full-width Stage Well Code Review surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
    Hunk,
}

/// Classifies one unified diff line for restrained syntax tinting.
#[must_use]
pub fn classify_diff_line(line: &str) -> DiffLineKind {
    if line.starts_with("@@") || line.starts_with("--- ") || line.starts_with("+++ ") {
        DiffLineKind::Hunk
    } else if line.starts_with('+') {
        DiffLineKind::Added
    } else if line.starts_with('-') {
        DiffLineKind::Removed
    } else {
        DiffLineKind::Context
    }
}

/// Whether a parsed file section in `QueuedPatch.diff_lines` is complete or missing lines due to size/line caps.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DiffCompleteness {
    #[default]
    Complete,
    Binary,
    Omitted,
    Truncated,
}

impl DiffCompleteness {
    /// Whether loading the full single-file diff on demand from `Journal` can expand this file.
    #[must_use]
    pub const fn needs_full_diff(self) -> bool {
        matches!(self, Self::Omitted | Self::Truncated)
    }
}

/// On-demand full-diff loading state for one omitted or truncated file inside the active Review patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileDiffLoadState {
    /// Request is currently in flight to `StageBus` -> `QueueBridge`.
    Loading,
    /// Full unified diff lines loaded from `Journal` and ready to splice into the file section.
    Loaded { added: u32, removed: u32, lines: Vec<ParsedDiffLine> },
    /// File cannot be diffed inline as text (binary, non-UTF-8, non-file, or exceeds single-file byte limit).
    Notice(Str),
    /// On-demand load failed and may be retried by the user.
    Failed(Str),
}

/// Inline action or status row rendered inside an omitted or truncated diff file section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ReviewLoadRow {
    /// Regular file header or source diff line.
    #[default]
    None,
    /// Clickable `Load full diff` button for an omitted or truncated file not yet loaded.
    Load { status: Str, button_label: Str },
    /// Disabled `Loading full diff…` button while the host reads blobs and computes the unified diff.
    Loading { status: Str, button_label: Str },
    /// Clickable `Retry full diff` button beside a load error reason.
    Retry { status: Str, button_label: Str },
    /// Non-actionable informational notice (for example, binary or oversized file).
    Notice { status: Str },
}

impl ReviewLoadRow {
    /// Whether this row is a normal file header or diff line rather than a loader row.
    #[must_use]
    pub const fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    /// Whether this row renders the inline loader/status bar.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        !self.is_none()
    }

    /// Whether the inline loader row shows an action button (`Load`, `Loading…`, or `Retry`).
    #[must_use]
    pub const fn has_button(&self) -> bool {
        matches!(self, Self::Load { .. } | Self::Loading { .. } | Self::Retry { .. })
    }

    /// Whether the inline loader button is currently disabled while a load is in flight.
    #[must_use]
    pub const fn is_disabled(&self) -> bool {
        matches!(self, Self::Loading { .. })
    }

    /// Status caption shown on the left of the inline loader row.
    #[must_use]
    pub fn status_text(&self) -> Str {
        match self {
            Self::None => Str::empty(),
            Self::Load { status, .. }
            | Self::Loading { status, .. }
            | Self::Retry { status, .. }
            | Self::Notice { status } => status.clone(),
        }
    }

    /// Label shown inside the quiet hairline outline button when `has_button()` is true.
    #[must_use]
    pub fn button_label(&self) -> Str {
        match self {
            Self::Load { button_label, .. } | Self::Loading { button_label, .. } | Self::Retry { button_label, .. } => {
                button_label.clone()
            }
            Self::None | Self::Notice { .. } => Str::empty(),
        }
    }
}

/// One flattened row rendered in the collapsible per-file unified diff list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDiffRow {
    /// Stable item key for `aethereal-ui` list reconciliation and X-ray picking.
    pub id: u64,
    /// Zero-based file index inside the patch for fold/unfold toggling.
    pub file_index: usize,
    /// True when this row is a clickable file section header (`▾ guests/pong/src/lib.rs  +12 -3`).
    pub is_file_header: bool,
    /// True when this file section is currently collapsed.
    pub collapsed: bool,
    /// File path this row belongs to (without `a/` or `b/` prefix).
    pub file_path: Str,
    /// Added line count for file header badges.
    pub added_count: u32,
    /// Removed line count for file header badges.
    pub removed_count: u32,
    /// Formatted `+N` badge label for file headers.
    pub added_label: Str,
    /// Formatted `-N` badge label for file headers.
    pub removed_label: Str,
    /// True when this diff row targets a pin-able source line (`:review/<file>:L<num>:`).
    pub can_pin: bool,
    /// Target line number in the post-patch (or pre-patch for deletions) file, used for `:review/<file>:L<num>:`.
    pub line_number: Option<u32>,
    /// Left-hand line number / hunk gutter string.
    pub gutter: Str,
    /// Source text (or file header display text).
    pub text: Str,
    /// Diff styling classification (`Add`, `Remove`, `Hunk`, `Context`).
    pub kind: DiffLineKind,
    /// Inline on-demand full-diff action/status payload when this row is a loader bar.
    pub load_row: ReviewLoadRow,
}

/// One parsed file inside a unified patch diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDiffFile {
    pub path: Str,
    pub added: u32,
    pub removed: u32,
    pub completeness: DiffCompleteness,
    pub lines: Vec<ParsedDiffLine>,
}

/// One parsed line inside a [`ParsedDiffFile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDiffLine {
    pub kind: DiffLineKind,
    pub line_number: Option<u32>,
    pub gutter: Str,
    pub text: Str,
}

/// Asymptotic complexity bucket counts matching `sabi-cost` / `sabi-attention::cost_bridge::AsymptoticClass`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SabiCostDistribution {
    pub constant: u32,
    pub logarithmic: u32,
    pub linear: u32,
    pub super_linear: u32,
    pub unproved: u32,
}

/// One per-function cost verification row mirroring `sabi_cost_ir::ledger::VerifiedSummary`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SabiCostFnRow {
    pub index: u64,
    pub fn_name: Str,
    pub complexity_delta: Str,
    pub alloc_summary: Str,
    pub proof_method: Str,
    pub regressed: bool,
}

/// Structured Sabi Cost summary for the active review patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SabiCostReport {
    pub headline: Str,
    pub distribution: SabiCostDistribution,
    pub functions: Vec<SabiCostFnRow>,
}

/// Salience-ranked reviewer frame mirroring `sabi_attention::model::AttentionFrame`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SabiAttentionFrameRow {
    pub index: u64,
    pub salience: u8,
    pub is_defect: bool,
    pub role_label: Str,
    pub obligation_label: Str,
    pub title: Str,
    pub region: Str,
    pub detail: Str,
}

/// Structured Sabi Attention triage report for the active review patch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SabiAttentionReport {
    pub headline: Str,
    pub defects: u32,
    pub hotspots: u32,
    pub discharged_by_cost: u32,
    pub impact_cone_callers: u32,
    pub frames: Vec<SabiAttentionFrameRow>,
}

/// Splits unified diff lines into per-file sections with real line numbers parsed from `@@ -old,n +new,m @@` hunks.
#[must_use]
/// # Panics
///
/// Panics only if an internal invariant on the non-empty parsed file list is broken.
pub fn parse_patch_files(patch: &QueuedPatch) -> Vec<ParsedDiffFile> {
    let mut files: Vec<ParsedDiffFile> = Vec::new();
    let mut current_path: Option<Str> = None;
    let mut old_line: u32 = 1;
    let mut new_line: u32 = 1;

    for raw in &patch.diff_lines {
        let s = raw.as_str();
        if let Some(rest) = s.strip_prefix("diff --git ") {
            let target = rest.rsplit_once(' ').map_or(rest, |(_, right)| right);
            if let Some(clean) = clean_diff_path(target) {
                current_path = Some(clean.clone());
                if files.last().is_none_or(|f| f.path != clean) {
                    files.push(ParsedDiffFile {
                        path: clean,
                        added: 0,
                        removed: 0,
                        completeness: DiffCompleteness::Complete,
                        lines: Vec::new(),
                    });
                }
            }
            continue;
        }
        if s.starts_with("index ") || s.starts_with("new file mode ") || s.starts_with("deleted file mode ") {
            continue;
        }
        if let Some(rest) = s.strip_prefix("--- ") {
            if let Some(clean) = clean_diff_path(rest) {
                current_path = Some(clean);
            }
            continue;
        }
        if let Some(rest) = s.strip_prefix("+++ ") {
            let file_path =
                clean_diff_path(rest).or_else(|| current_path.clone()).unwrap_or_else(|| Str::from_static("patch.rs"));
            current_path = Some(file_path.clone());
            if files.last().is_none_or(|f| f.path != file_path) {
                files.push(ParsedDiffFile {
                    path: file_path,
                    added: 0,
                    removed: 0,
                    completeness: DiffCompleteness::Complete,
                    lines: Vec::new(),
                });
            }
            continue;
        }
        if files.is_empty() {
            let fallback = fallback_file_path(patch);
            files.push(ParsedDiffFile {
                path: fallback,
                added: 0,
                removed: 0,
                completeness: DiffCompleteness::Complete,
                lines: Vec::new(),
            });
        }
        let file = files.last_mut().expect("files non-empty");
        if let Some(placeholder) = classify_placeholder_hunk(s) {
            file.completeness = placeholder;
        }
        let parsed = parse_diff_body_line(raw, &mut old_line, &mut new_line, &mut file.added, &mut file.removed);
        file.lines.push(parsed);
    }

    if files.len() > 1 {
        files.retain(|file| !(file.lines.is_empty() && file.added == 0 && file.removed == 0));
    }

    files
}

/// Parses raw unified diff hunks (`@@ -old,n +new,m @@` and `+`/`-`/` ` lines) for one file into [`ParsedDiffLine`]s.
#[must_use]
pub fn parse_single_file_hunks(patch_text: &str) -> Vec<ParsedDiffLine> {
    let mut lines = Vec::new();
    let mut old_line: u32 = 1;
    let mut new_line: u32 = 1;
    let mut added: u32 = 0;
    let mut removed: u32 = 0;

    for raw in patch_text.lines() {
        if raw.starts_with("diff --git ")
            || raw.starts_with("index ")
            || raw.starts_with("new file mode ")
            || raw.starts_with("deleted file mode ")
            || raw.starts_with("--- ")
            || raw.starts_with("+++ ")
        {
            continue;
        }
        let owned = Str::copy_str(raw);
        lines.push(parse_diff_body_line(&owned, &mut old_line, &mut new_line, &mut added, &mut removed));
    }

    lines
}

/// Flattens parsed files into renderable rows, hiding line rows for any file path present in `collapsed_files`.
#[must_use]
pub fn build_collapsible_diff_rows(patch: &QueuedPatch, collapsed_files: &[Str]) -> Vec<ReviewDiffRow> {
    build_collapsible_diff_rows_with_loaded(patch, collapsed_files, &BTreeMap::new())
}

/// Flattens parsed files into renderable rows, splicing any on-demand loaded per-file diffs from `loaded_files`
/// and emitting inline loader/retry rows for omitted or truncated files not yet loaded.
#[must_use]
pub fn build_collapsible_diff_rows_with_loaded(
    patch: &QueuedPatch,
    collapsed_files: &[Str],
    loaded_files: &BTreeMap<Str, FileDiffLoadState>,
) -> Vec<ReviewDiffRow> {
    let files = parse_patch_files(patch);
    let mut rows = Vec::new();
    let mut next_id: u64 = 1;
    for (file_index, file) in files.into_iter().enumerate() {
        let collapsed = collapsed_files.iter().any(|p| p == &file.path);
        let override_state = loaded_files.get(&file.path);
        let (added_count, removed_count) = match override_state {
            Some(FileDiffLoadState::Loaded { added, removed, .. }) if *added > 0 || *removed > 0 => (*added, *removed),
            _ => (file.added, file.removed),
        };
        let chevron = if collapsed {
            ">"
        } else {
            "v"
        };
        let header_id = next_id;
        next_id += 1;
        rows.push(ReviewDiffRow {
            id: header_id,
            file_index,
            is_file_header: true,
            collapsed,
            file_path: file.path.clone(),
            added_count,
            removed_count,
            added_label: text!("+{added_count}"),
            removed_label: text!("-{removed_count}"),
            can_pin: false,
            line_number: None,
            gutter: Str::from_static(chevron),
            text: text!("{}  (+{added_count} -{removed_count})", file.path),
            kind: DiffLineKind::Hunk,
            load_row: ReviewLoadRow::None,
        });
        if collapsed {
            continue;
        }
        if let Some(FileDiffLoadState::Loaded { lines, .. }) = override_state {
            for line in lines {
                push_diff_line_row(&mut rows, &mut next_id, file_index, &file.path, line.clone());
            }
            continue;
        }
        if file.completeness.needs_full_diff() {
            if file.completeness == DiffCompleteness::Truncated {
                for line in file.lines {
                    if classify_placeholder_hunk(line.text.as_str()).is_none() {
                        push_diff_line_row(&mut rows, &mut next_id, file_index, &file.path, line);
                    }
                }
            }
            let load_row = build_load_row(file.completeness, added_count, removed_count, override_state);
            let row_id = next_id;
            next_id += 1;
            rows.push(ReviewDiffRow {
                id: row_id,
                file_index,
                is_file_header: false,
                collapsed: false,
                file_path: file.path.clone(),
                added_count,
                removed_count,
                added_label: Str::empty(),
                removed_label: Str::empty(),
                can_pin: false,
                line_number: None,
                gutter: Str::empty(),
                text: Str::empty(),
                kind: DiffLineKind::Hunk,
                load_row,
            });
            continue;
        }
        for line in file.lines {
            push_diff_line_row(&mut rows, &mut next_id, file_index, &file.path, line);
        }
    }
    rows
}

fn push_diff_line_row(
    rows: &mut Vec<ReviewDiffRow>,
    next_id: &mut u64,
    file_index: usize,
    file_path: &Str,
    line: ParsedDiffLine,
) {
    let row_id = *next_id;
    *next_id += 1;
    rows.push(ReviewDiffRow {
        id: row_id,
        file_index,
        is_file_header: false,
        collapsed: false,
        file_path: file_path.clone(),
        added_count: 0,
        removed_count: 0,
        added_label: Str::empty(),
        removed_label: Str::empty(),
        can_pin: line.line_number.is_some(),
        line_number: line.line_number,
        gutter: line.gutter,
        text: line.text,
        kind: line.kind,
        load_row: ReviewLoadRow::None,
    });
}

fn build_load_row(
    completeness: DiffCompleteness,
    added: u32,
    removed: u32,
    state: Option<&FileDiffLoadState>,
) -> ReviewLoadRow {
    match state {
        Some(FileDiffLoadState::Loading) => ReviewLoadRow::Loading {
            status: Str::from_static("Loading full diff from journal…"),
            button_label: Str::from_static("Loading full diff…"),
        },
        Some(FileDiffLoadState::Failed(reason)) => {
            ReviewLoadRow::Retry { status: reason.clone(), button_label: Str::from_static("Retry full diff") }
        }
        Some(FileDiffLoadState::Notice(reason)) => ReviewLoadRow::Notice { status: reason.clone() },
        Some(FileDiffLoadState::Loaded { .. }) | None => {
            let status = match completeness {
                DiffCompleteness::Omitted => text!("Diff omitted for size (+{added} -{removed} lines)"),
                DiffCompleteness::Truncated => text!("Diff truncated for display (+{added} -{removed} total lines)"),
                DiffCompleteness::Complete | DiffCompleteness::Binary => Str::empty(),
            };
            ReviewLoadRow::Load { status, button_label: text!("Load full diff (+{added} -{removed})") }
        }
    }
}

fn parse_diff_body_line(
    raw: &Str,
    old_line: &mut u32,
    new_line: &mut u32,
    added: &mut u32,
    removed: &mut u32,
) -> ParsedDiffLine {
    let s = raw.as_str();
    if s.starts_with("@@") {
        if let Some((old_start, new_start)) = parse_hunk_starts(s) {
            *old_line = old_start;
            *new_line = new_start;
        }
        if let Some((summary_added, summary_removed)) = parse_truncated_summary_counts(s) {
            *added = (*added).max(summary_added);
            *removed = (*removed).max(summary_removed);
        }
        ParsedDiffLine {
            kind: DiffLineKind::Hunk,
            line_number: None,
            gutter: Str::from_static("@@"),
            text: raw.clone(),
        }
    } else if let Some(body) = s.strip_prefix('+') {
        let ln = *new_line;
        *new_line = new_line.saturating_add(1);
        *added = added.saturating_add(1);
        ParsedDiffLine {
            kind: DiffLineKind::Added,
            line_number: Some(ln),
            gutter: text!("{ln:>4} +"),
            text: Str::copy_str(body),
        }
    } else if let Some(body) = s.strip_prefix('-') {
        let ln = *old_line;
        *old_line = old_line.saturating_add(1);
        *removed = removed.saturating_add(1);
        ParsedDiffLine {
            kind: DiffLineKind::Removed,
            line_number: Some(ln),
            gutter: text!("{ln:>4} -"),
            text: Str::copy_str(body),
        }
    } else {
        let ln = *new_line;
        *old_line = old_line.saturating_add(1);
        *new_line = new_line.saturating_add(1);
        let body = s.strip_prefix(' ').unwrap_or(s);
        ParsedDiffLine {
            kind: DiffLineKind::Context,
            line_number: Some(ln),
            gutter: text!("{ln:>4}  "),
            text: Str::copy_str(body),
        }
    }
}

fn classify_placeholder_hunk(line: &str) -> Option<DiffCompleteness> {
    if !line.starts_with("@@") {
        return None;
    }
    if line.contains("binary file changed") {
        Some(DiffCompleteness::Binary)
    } else if line.contains("diff omitted for size") {
        Some(DiffCompleteness::Omitted)
    } else if line.contains("diff truncated for display") {
        Some(DiffCompleteness::Truncated)
    } else {
        None
    }
}

/// Returns exact `(files_touched, added_lines, removed_lines)` for `patch`, preferring pre-truncation
/// `patch.diff_stats` and falling back to parsed `patch.diff_lines` for synthetic fixtures without explicit stats.
#[must_use]
pub fn patch_diff_totals(patch: &QueuedPatch) -> (u32, u32, u32) {
    if patch.diff_stats.is_populated() {
        return (patch.diff_stats.files, patch.diff_stats.added, patch.diff_stats.removed);
    }
    let files = parse_patch_files(patch);
    let file_count = u32::try_from(files.len()).unwrap_or(u32::MAX);
    let total_add = files.iter().fold(0u32, |total, file| total.saturating_add(file.added));
    let total_del = files.iter().fold(0u32, |total, file| total.saturating_add(file.removed));
    (file_count, total_add, total_del)
}

/// Builds a concise Markdown executive summary for the PR-style Review header.
#[must_use]
pub fn build_review_markdown_summary(patch: &QueuedPatch) -> Str {
    let (file_count, total_add, total_del) = patch_diff_totals(patch);
    let merge_note = match patch.merge_status {
        MergeStatus::Clean => "Clean merge against active branch",
        MergeStatus::Overlaps => "**Overlaps** another queued patch — Main will reconcile before merge",
    };
    text!(
        "{}

- **Files:** {} touched (`+{}` / `-{}`)
- **Merge:** {}",
        patch.summary,
        file_count,
        total_add,
        total_del,
        merge_note
    )
}

fn clean_diff_path(raw: &str) -> Option<Str> {
    let trimmed = raw.trim().split('\t').next().unwrap_or("").trim();
    if trimmed.is_empty() || trimmed == "/dev/null" {
        return None;
    }
    let clean = trimmed.strip_prefix("a/").or_else(|| trimmed.strip_prefix("b/")).unwrap_or(trimmed);
    Some(Str::copy_str(clean))
}

fn fallback_file_path(patch: &QueuedPatch) -> Str {
    let first_token = patch.files_touched.as_str().split_whitespace().next().unwrap_or("patch.rs");
    if first_token.contains('/') || Path::new(first_token).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("rs"))
    {
        Str::copy_str(first_token)
    } else {
        Str::from_static("patch.rs")
    }
}

fn parse_hunk_starts(hunk: &str) -> Option<(u32, u32)> {
    let rest = hunk.strip_prefix("@@ ")?;
    let range_part = rest.split(" @@").next()?;
    let mut parts = range_part.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;
    let old_start = old_part.split(',').next()?.parse::<u32>().ok()?;
    let new_start = new_part.split(',').next()?.parse::<u32>().ok()?;
    Some((old_start, new_start))
}

fn parse_truncated_summary_counts(hunk: &str) -> Option<(u32, u32)> {
    let (_, after_open) = hunk.split_once("@@ (+")?;
    let (added_str, after_added) = after_open.split_once(" -")?;
    let removed_str = after_added.split_whitespace().next()?;
    let added = added_str.parse::<u32>().ok()?;
    let removed = removed_str.parse::<u32>().ok()?;
    Some((added, removed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_stage::{AttentionSummary, CostSummary, MergeStatus, PatchDiffStats};
    use aethereal_bloomery_stage::{HeadRef, ProjectId, StageId};
    use core::fmt::Write as _;

    #[test]
    fn parse_patch_files_drops_empty_directory_entry_when_files_exist() {
        let patch = QueuedPatch {
            id: 1,
            stage: StageId::Project(ProjectId::new(1)),
            title: Str::from_static("Add game"),
            summary: Str::empty(),
            branch: HeadRef::Branch(Str::from_static("test")),
            files_touched: Str::empty(),
            merge_status: MergeStatus::Clean,
            merge_error: Str::empty(),
            previewing: false,
            diff_stats: PatchDiffStats::default(),
            diff_lines: vec![
                Str::from_static("diff --git a/crates/guests/brick_breaker b/crates/guests/brick_breaker"),
                Str::from_static(
                    "diff --git a/crates/guests/brick_breaker/src/lib.rs b/crates/guests/brick_breaker/src/lib.rs",
                ),
                Str::from_static("@@ -0,0 +1,2 @@"),
                Str::from_static("+fn a() {}"),
                Str::from_static("+fn b() {}"),
            ],
            cost: CostSummary::default(),
            attention: AttentionSummary::default(),
            review_cards: Vec::new(),
        };
        let files = parse_patch_files(&patch);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path.as_str(), "crates/guests/brick_breaker/src/lib.rs");
        assert_eq!(files[0].added, 2);
    }

    #[test]
    fn review_summary_and_parsed_files_preserve_all_seven_files_when_diff_is_truncated() {
        // Catches large multi-file patches reporting `Files: 1 touched (+19 / -0)` when files 2..7 had their unified
        // hunks omitted for size.
        let mut diff_lines =
            vec![Str::from_static("diff --git a/Cargo.toml b/Cargo.toml"), Str::from_static("@@ -0,0 +1,19 @@")];
        for idx in 0..19 {
            diff_lines.push(text!("+line_{idx} = true"));
        }
        let omitted_files = [
            ("piano/app.rs", 1200_u32, 0_u32),
            ("piano/audio.rs", 840, 0),
            ("piano/score.rs", 950, 0),
            ("piano/render.rs", 710, 0),
            ("piano/midi.rs", 500, 0),
            ("piano/theme.rs", 281, 0),
        ];
        for (path, added, removed) in omitted_files {
            diff_lines.push(text!("diff --git a/{path} b/{path}"));
            diff_lines.push(text!("@@ -0,0 +0,0 @@ (+{added} -{removed} lines — diff omitted for size)"));
        }

        let patch = QueuedPatch {
            id: 2,
            stage: StageId::Project(ProjectId::new(1)),
            title: Str::from_static("Add Piano Score Inspector"),
            summary: Str::from_static("New 7-file piano inspector crate."),
            branch: HeadRef::Branch(Str::from_static("piano")),
            files_touched: Str::from_static("7 files"),
            merge_status: MergeStatus::Clean,
            merge_error: Str::empty(),
            previewing: false,
            diff_stats: PatchDiffStats { files: 7, added: 4500, removed: 0 },
            diff_lines,
            cost: CostSummary::default(),
            attention: AttentionSummary::default(),
            review_cards: Vec::new(),
        };

        assert_eq!(patch_diff_totals(&patch), (7, 4500, 0));
        let summary = build_review_markdown_summary(&patch);
        assert!(
            summary.as_str().contains("- **Files:** 7 touched (`+4500` / `-0`)"),
            "got:
{summary}"
        );
        let parsed = parse_patch_files(&patch);
        assert_eq!(parsed.len(), 7, "all 7 files stay listed in Review");
        assert_eq!(parsed[0].added, 19);
        assert_eq!(parsed[1].added, 1200);
        assert_eq!(parsed.iter().map(|file| file.added).sum::<u32>(), 4500);
        assert_eq!(parsed[0].completeness, DiffCompleteness::Complete);
        assert_eq!(parsed[1].completeness, DiffCompleteness::Omitted);
        assert!(parsed[1].completeness.needs_full_diff());
    }

    #[test]
    fn on_demand_loaded_diff_replaces_omitted_and_truncated_rows_preserving_lines_and_collapse() {
        // Catches omitted/truncated placeholders failing to splice full diff lines with real line numbers, pin flags,
        // loading/retry states, or file fold/unfold toggling.
        let patch = QueuedPatch {
            id: 3,
            stage: StageId::Project(ProjectId::new(1)),
            title: Str::from_static("Large module"),
            summary: Str::from_static("Adds large lib.rs and edits main.rs."),
            branch: HeadRef::Branch(Str::from_static("large")),
            files_touched: Str::from_static("2 files"),
            merge_status: MergeStatus::Clean,
            merge_error: Str::empty(),
            previewing: false,
            diff_stats: PatchDiffStats { files: 2, added: 1105, removed: 1 },
            diff_lines: vec![
                Str::from_static("diff --git a/demo/main.rs b/demo/main.rs"),
                Str::from_static("@@ -1,2 +1,5 @@"),
                Str::from_static(" fn main() {}"),
                Str::from_static("+fn helper_1() {}"),
                Str::from_static("@@ -0,0 +0,0 @@ (+5 -1 total lines — diff truncated for display)"),
                Str::from_static("diff --git a/demo/engine.rs b/demo/engine.rs"),
                Str::from_static("@@ -0,0 +0,0 @@ (+1100 -0 lines — diff omitted for size)"),
            ],
            cost: CostSummary::default(),
            attention: AttentionSummary::default(),
            review_cards: Vec::new(),
        };

        let parsed = parse_patch_files(&patch);
        assert_eq!(parsed[0].completeness, DiffCompleteness::Truncated);
        assert_eq!(parsed[1].completeness, DiffCompleteness::Omitted);

        // Unloaded state renders inline Load buttons for both truncated and omitted files.
        let unloaded_rows = build_collapsible_diff_rows(&patch, &[]);
        let load_rows: Vec<&ReviewDiffRow> = unloaded_rows.iter().filter(|r| r.load_row.is_active()).collect();
        assert_eq!(load_rows.len(), 2);
        assert_eq!(load_rows[0].file_path.as_str(), "demo/main.rs");
        assert_eq!(load_rows[0].load_row.button_label().as_str(), "Load full diff (+5 -1)");
        assert_eq!(load_rows[1].file_path.as_str(), "demo/engine.rs");
        assert_eq!(load_rows[1].load_row.button_label().as_str(), "Load full diff (+1100 -0)");

        // Loading + Failed states show disabled Loading button and clickable Retry button.
        let mut states = BTreeMap::new();
        states.insert(Str::from_static("demo/main.rs"), FileDiffLoadState::Failed(Str::from_static("Journal timeout")));
        states.insert(Str::from_static("demo/engine.rs"), FileDiffLoadState::Loading);
        let pending_rows = build_collapsible_diff_rows_with_loaded(&patch, &[], &states);
        let pending_loaders: Vec<&ReviewDiffRow> = pending_rows.iter().filter(|r| r.load_row.is_active()).collect();
        assert_eq!(pending_loaders[0].load_row.button_label().as_str(), "Retry full diff");
        assert!(!pending_loaders[0].load_row.is_disabled());
        assert_eq!(pending_loaders[1].load_row.button_label().as_str(), "Loading full diff…");
        assert!(pending_loaders[1].load_row.is_disabled());

        // Splicing full 1,100-line unified hunks into demo/engine.rs restores exact line numbers and pinning.
        let mut full_patch_text = String::from("@@ -0,0 +1,1100 @@\n");
        for idx in 1..=1100 {
            let _ = writeln!(full_patch_text, "+pub const LINE_{idx}: u32 = {idx};");
        }
        let full_lines = parse_single_file_hunks(&full_patch_text);
        assert_eq!(full_lines.len(), 1101);
        states.insert(
            Str::from_static("demo/engine.rs"),
            FileDiffLoadState::Loaded { added: 1100, removed: 0, lines: full_lines },
        );

        let loaded_rows = build_collapsible_diff_rows_with_loaded(&patch, &[], &states);
        let lib_rows: Vec<&ReviewDiffRow> =
            loaded_rows.iter().filter(|r| r.file_path.as_str() == "demo/engine.rs" && !r.is_file_header).collect();
        assert_eq!(lib_rows.len(), 1101, "header hunk + all 1100 added lines spliced");
        assert!(lib_rows.iter().all(|r| r.load_row.is_none()));
        let line_900 = lib_rows.iter().find(|r| r.line_number == Some(900)).expect("line 900 present");
        assert!(line_900.can_pin);
        assert_eq!(line_900.text.as_str(), "pub const LINE_900: u32 = 900;");
        assert_eq!(line_900.kind, DiffLineKind::Added);

        // Collapsing demo/engine.rs hides all 1,101 spliced rows cleanly while leaving its header row.
        let collapsed_rows =
            build_collapsible_diff_rows_with_loaded(&patch, &[Str::from_static("demo/engine.rs")], &states);
        let lib_collapsed: Vec<&ReviewDiffRow> =
            collapsed_rows.iter().filter(|r| r.file_path.as_str() == "demo/engine.rs").collect();
        assert_eq!(lib_collapsed.len(), 1);
        assert!(lib_collapsed[0].is_file_header);
        assert!(lib_collapsed[0].collapsed);
    }
}

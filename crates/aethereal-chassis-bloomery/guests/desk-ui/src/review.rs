//! Structured Code Review view models for `Desk`: GitHub-PR-style multi-file collapsible unified diffs
//! with exact line numbers for Alt-click `:review/<file>:L<num>:` references, plus authentic Sabi Cost (`sabi-cost`)
//! asymptotic complexity & proof summaries and Sabi Attention (`sabi-attention`) salience-ranked reviewer triage frames.

use aethereal_bloomery_stage::{MergeStatus, QueuedPatch};
use aethereal_data::{Str, text};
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
}

/// One parsed file inside a unified patch diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDiffFile {
    pub path: Str,
    pub added: u32,
    pub removed: u32,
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
                    files.push(ParsedDiffFile { path: clean, added: 0, removed: 0, lines: Vec::new() });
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
                files.push(ParsedDiffFile { path: file_path, added: 0, removed: 0, lines: Vec::new() });
            }
            continue;
        }
        if files.is_empty() {
            let fallback = fallback_file_path(patch);
            files.push(ParsedDiffFile { path: fallback, added: 0, removed: 0, lines: Vec::new() });
        }
        let file = files.last_mut().expect("files non-empty");
        if s.starts_with("@@") {
            if let Some((old_start, new_start)) = parse_hunk_starts(s) {
                old_line = old_start;
                new_line = new_start;
            }
            if let Some((summary_added, summary_removed)) = parse_truncated_summary_counts(s) {
                file.added = file.added.max(summary_added);
                file.removed = file.removed.max(summary_removed);
            }
            file.lines.push(ParsedDiffLine {
                kind: DiffLineKind::Hunk,
                line_number: None,
                gutter: Str::from_static("@@"),
                text: raw.clone(),
            });
        } else if let Some(body) = s.strip_prefix('+') {
            let ln = new_line;
            new_line = new_line.saturating_add(1);
            file.added = file.added.saturating_add(1);
            file.lines.push(ParsedDiffLine {
                kind: DiffLineKind::Added,
                line_number: Some(ln),
                gutter: text!("{ln:>4} +"),
                text: Str::copy_str(body),
            });
        } else if let Some(body) = s.strip_prefix('-') {
            let ln = old_line;
            old_line = old_line.saturating_add(1);
            file.removed = file.removed.saturating_add(1);
            file.lines.push(ParsedDiffLine {
                kind: DiffLineKind::Removed,
                line_number: Some(ln),
                gutter: text!("{ln:>4} -"),
                text: Str::copy_str(body),
            });
        } else {
            let ln = new_line;
            old_line = old_line.saturating_add(1);
            new_line = new_line.saturating_add(1);
            let body = s.strip_prefix(' ').unwrap_or(s);
            file.lines.push(ParsedDiffLine {
                kind: DiffLineKind::Context,
                line_number: Some(ln),
                gutter: text!("{ln:>4}  "),
                text: Str::copy_str(body),
            });
        }
    }

    if files.len() > 1 {
        files.retain(|file| !(file.lines.is_empty() && file.added == 0 && file.removed == 0));
    }

    files
}

/// Flattens parsed files into renderable rows, hiding line rows for any file path present in `collapsed_files`.
#[must_use]
pub fn build_collapsible_diff_rows(patch: &QueuedPatch, collapsed_files: &[Str]) -> Vec<ReviewDiffRow> {
    let files = parse_patch_files(patch);
    let mut rows = Vec::new();
    let mut next_id: u64 = 1;
    for (file_index, file) in files.into_iter().enumerate() {
        let collapsed = collapsed_files.iter().any(|p| p == &file.path);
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
            added_count: file.added,
            removed_count: file.removed,
            added_label: text!("+{}", file.added),
            removed_label: text!("-{}", file.removed),
            can_pin: false,
            line_number: None,
            gutter: Str::from_static(chevron),
            text: text!("{}  (+{} -{})", file.path, file.added, file.removed),
            kind: DiffLineKind::Hunk,
        });
        if !collapsed {
            for line in file.lines {
                let row_id = next_id;
                next_id += 1;
                rows.push(ReviewDiffRow {
                    id: row_id,
                    file_index,
                    is_file_header: false,
                    collapsed: false,
                    file_path: file.path.clone(),
                    added_count: 0,
                    removed_count: 0,
                    added_label: Str::empty(),
                    removed_label: Str::empty(),
                    can_pin: line.line_number.is_some(),
                    line_number: line.line_number,
                    gutter: line.gutter,
                    text: line.text,
                    kind: line.kind,
                });
            }
        }
    }
    rows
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

    #[test]
    fn parse_patch_files_drops_empty_directory_entry_when_files_exist() {
        let patch = QueuedPatch {
            id: 1,
            stage: Str::from_static("stage-1"),
            title: Str::from_static("Add game"),
            summary: Str::empty(),
            branch: Str::from_static("branch/test"),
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
            stage: Str::from_static("stage-1"),
            title: Str::from_static("Add Piano Score Inspector"),
            summary: Str::from_static("New 7-file piano inspector crate."),
            branch: Str::from_static("branch/piano"),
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
    }
}

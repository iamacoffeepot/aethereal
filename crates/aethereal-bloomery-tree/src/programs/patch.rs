//! Compact `no_std` unified line diff (Myers with bounded edit-distance fallback).

use super::lines::line_spans;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;

/// Maximum Myers edit distance before falling back to a single replacement hunk, bounding CPU and memory inside WASM.
const MAX_DIFF_DISTANCE: usize = 1024;

/// Line counts and unified diff text between two UTF-8 files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UnifiedPatch {
    /// Total inserted lines.
    pub added_lines: u32,
    /// Total deleted lines.
    pub removed_lines: u32,
    /// Unified hunks (`@@ -old,count +new,count @@`), empty when identical.
    pub patch: String,
}

/// One edit operation in a line diff script.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    /// Line kept from both sides (`old_index`, `new_index`).
    Equal(usize, usize),
    /// Line removed from `old` (`old_index`).
    Delete(usize),
    /// Line inserted from `new` (`new_index`).
    Insert(usize),
}

/// Computes unified diff hunks and line counts from `old_text` to `new_text` with `context_lines` of context.
#[must_use]
pub(super) fn unified_diff(old_text: &str, new_text: &str, context_lines: u32) -> UnifiedPatch {
    let old_spans = line_spans(old_text);
    let new_spans = line_spans(new_text);
    let old_lines: Vec<&str> = old_spans.iter().map(|span| span.text(old_text)).collect();
    let new_lines: Vec<&str> = new_spans.iter().map(|span| span.text(new_text)).collect();

    let ops = diff_lines(&old_lines, &new_lines);
    let mut added_lines = 0u32;
    let mut removed_lines = 0u32;
    for op in &ops {
        match op {
            Op::Insert(_) => added_lines = added_lines.saturating_add(1),
            Op::Delete(_) => removed_lines = removed_lines.saturating_add(1),
            Op::Equal(_, _) => {}
        }
    }

    let patch = format_hunks(&ops, &old_lines, &new_lines, usize::try_from(context_lines).unwrap_or(3));

    UnifiedPatch { added_lines, removed_lines, patch }
}

/// Counts inserted and deleted lines between `old_text` and `new_text` without formatting unified hunk text.
#[must_use]
pub fn count_diff_lines(old_text: &str, new_text: &str) -> (u32, u32) {
    let old_spans = line_spans(old_text);
    let new_spans = line_spans(new_text);
    if old_spans.is_empty() {
        return (u32::try_from(new_spans.len()).unwrap_or(u32::MAX), 0);
    }
    if new_spans.is_empty() {
        return (0, u32::try_from(old_spans.len()).unwrap_or(u32::MAX));
    }

    let old_lines: Vec<&str> = old_spans.iter().map(|span| span.text(old_text)).collect();
    let new_lines: Vec<&str> = new_spans.iter().map(|span| span.text(new_text)).collect();
    let ops = diff_lines(&old_lines, &new_lines);
    let mut added_lines = 0u32;
    let mut removed_lines = 0u32;
    for op in &ops {
        match op {
            Op::Insert(_) => added_lines = added_lines.saturating_add(1),
            Op::Delete(_) => removed_lines = removed_lines.saturating_add(1),
            Op::Equal(_, _) => {}
        }
    }

    (added_lines, removed_lines)
}

/// Computes an edit script from `old` to `new`, trimming common prefix and suffix before running bounded Myers.
fn diff_lines(old: &[&str], new: &[&str]) -> Vec<Op> {
    let prefix = old.iter().zip(new.iter()).take_while(|(left, right)| left == right).count();
    let old_rem = old.len() - prefix;
    let new_rem = new.len() - prefix;
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take(old_rem.min(new_rem))
        .take_while(|(left, right)| left == right)
        .count();

    let mid_old = &old[prefix..old.len() - suffix];
    let mid_new = &new[prefix..new.len() - suffix];

    let mut ops = Vec::with_capacity(old.len() + new.len());
    for index in 0..prefix {
        ops.push(Op::Equal(index, index));
    }

    if !mid_old.is_empty() || !mid_new.is_empty() {
        let mid_ops = myers_bounded(mid_old, mid_new);
        for op in mid_ops {
            match op {
                Op::Equal(x, y) => ops.push(Op::Equal(prefix + x, prefix + y)),
                Op::Delete(x) => ops.push(Op::Delete(prefix + x)),
                Op::Insert(y) => ops.push(Op::Insert(prefix + y)),
            }
        }
    }

    let old_suffix_start = old.len() - suffix;
    let new_suffix_start = new.len() - suffix;
    for offset in 0..suffix {
        ops.push(Op::Equal(old_suffix_start + offset, new_suffix_start + offset));
    }

    ops
}

/// Classic Myers shortest edit script bounded by [`MAX_DIFF_DISTANCE`], using shifted unsigned diagonal indices
/// (`idx = offset + x - y`).
fn myers_bounded(old: &[&str], new: &[&str]) -> Vec<Op> {
    let n = old.len();
    let m = new.len();
    if n == 0 {
        return (0..m).map(Op::Insert).collect();
    }
    if m == 0 {
        return (0..n).map(Op::Delete).collect();
    }

    let max_d = (n + m).min(MAX_DIFF_DISTANCE);
    let offset = max_d;
    let width = 2 * max_d + 1;
    let mut frontier = vec![0usize; width];
    let mut trace: Vec<Vec<usize>> = Vec::new();

    for d in 0..=max_d {
        trace.push(frontier.clone());
        let lo = offset - d;
        let hi = offset + d;
        let mut idx = lo;
        while idx <= hi {
            let mut x = if idx == lo || (idx != hi && frontier[idx - 1] < frontier[idx + 1]) {
                frontier[idx + 1]
            } else {
                frontier[idx - 1] + 1
            };
            // Since `idx = offset + x - y`, `y = x + offset - idx`.
            let mut y = x + offset - idx;
            while let (Some(&left), Some(&right)) = (old.get(x), new.get(y)) {
                if left != right {
                    break;
                }
                x += 1;
                y += 1;
            }
            frontier[idx] = x;
            if x >= n && y >= m {
                return backtrack(&trace, n, m, offset);
            }
            idx += 2;
        }
    }

    // Files diverged beyond MAX_DIFF_DISTANCE: emit a single bounded replacement block.
    let mut fallback = Vec::with_capacity(n + m);
    fallback.extend((0..n).map(Op::Delete));
    fallback.extend((0..m).map(Op::Insert));
    fallback
}

/// Reconstructs the edit script from Myers trace snapshots.
fn backtrack(trace: &[Vec<usize>], mut x: usize, mut y: usize, offset: usize) -> Vec<Op> {
    let mut reversed = Vec::new();

    for (d, prev_v) in trace.iter().enumerate().rev() {
        let idx = offset + x - y;
        let lo = offset - d;
        let hi = offset + d;
        let prev_idx = if d == 0 {
            offset
        } else if idx == lo || (idx != hi && prev_v[idx - 1] < prev_v[idx + 1]) {
            idx + 1
        } else {
            idx - 1
        };
        let prev_x = prev_v[prev_idx];
        let prev_y = prev_x + offset - prev_idx;

        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            reversed.push(Op::Equal(x, y));
        }
        if d > 0 {
            if x == prev_x {
                y -= 1;
                reversed.push(Op::Insert(y));
            } else {
                x -= 1;
                reversed.push(Op::Delete(x));
            }
        }
    }

    reversed.reverse();
    reversed
}

/// Formats changed regions of `ops` into unified diff hunks with `context` surrounding lines.
fn format_hunks(ops: &[Op], old: &[&str], new: &[&str], context: usize) -> String {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut index = 0;

    while index < ops.len() {
        if matches!(ops[index], Op::Equal(_, _)) {
            index += 1;
            continue;
        }
        let change_start = index;
        while index < ops.len() && !matches!(ops[index], Op::Equal(_, _)) {
            index += 1;
        }
        let hunk_start = change_start.saturating_sub(context);
        let hunk_end = (index + context).min(ops.len());
        if let Some((_, prev_end)) = ranges.last_mut()
            && hunk_start <= *prev_end
        {
            *prev_end = (*prev_end).max(hunk_end);
        } else {
            ranges.push((hunk_start, hunk_end));
        }
    }

    let mut out = String::new();
    for (start, end) in ranges {
        let slice = &ops[start..end];
        let old_count = slice.iter().filter(|op| !matches!(op, Op::Insert(_))).count();
        let new_count = slice.iter().filter(|op| !matches!(op, Op::Delete(_))).count();
        let old_start = first_old_line(&ops[..start], slice, old_count);
        let new_start = first_new_line(&ops[..start], slice, new_count);

        let _ = writeln!(out, "@@ -{old_start},{old_count} +{new_start},{new_count} @@");
        for op in slice {
            match *op {
                Op::Equal(x, _) => {
                    let _ = writeln!(out, " {}", old[x]);
                }
                Op::Delete(x) => {
                    let _ = writeln!(out, "-{}", old[x]);
                }
                Op::Insert(y) => {
                    let _ = writeln!(out, "+{}", new[y]);
                }
            }
        }
    }

    out
}

/// 1-indexed starting line on the old side of a hunk (`0` when `count == 0` at start of file).
fn first_old_line(before: &[Op], slice: &[Op], count: usize) -> usize {
    if count == 0 {
        return before.iter().filter(|op| !matches!(op, Op::Insert(_))).count();
    }
    slice
        .iter()
        .find_map(|op| match *op {
            Op::Equal(x, _) | Op::Delete(x) => Some(x + 1),
            Op::Insert(_) => None,
        })
        .unwrap_or(1)
}

/// 1-indexed starting line on the new side of a hunk (`0` when `count == 0` at start of file).
fn first_new_line(before: &[Op], slice: &[Op], count: usize) -> usize {
    if count == 0 {
        return before.iter().filter(|op| !matches!(op, Op::Delete(_))).count();
    }
    slice
        .iter()
        .find_map(|op| match *op {
            Op::Equal(_, y) | Op::Insert(y) => Some(y + 1),
            Op::Delete(_) => None,
        })
        .unwrap_or(1)
}

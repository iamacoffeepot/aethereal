//! `Rope`-backed unified diff parser grouping contiguous additions, deletions, hunks, and context lines into frozen
//! [`Rope`] blocks for O(1) `RopeText` rendering (ADR-0062).

use aethereal_bloomery_desk_ui::DiffLineKind;
use aethereal_bloomery_desk_ui::review::{DiffLine, DiffReader};
use aethereal_data::{Plain, Rope, Str, text};

/// Aggregate file and line-change counts computed from a unified diff.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.patch_stage.diff_stats")]
pub struct DiffStats {
    /// Number of files represented in the diff.
    pub files: u32,
    /// Total added lines across all files.
    pub added: u32,
    /// Total removed lines across all files.
    pub removed: u32,
}

impl DiffStats {
    /// Compact human-readable diff stat caption (`"2 files · +18 -4"`).
    #[must_use]
    pub fn summary_label(self) -> Str {
        let noun = if self.files == 1 {
            "file"
        } else {
            "files"
        };
        text!("{} {noun} · +{} -{}", self.files, self.added, self.removed)
    }
}

/// One contiguous run of same-kind unified diff lines stored as a frozen [`Rope`] for `RopeText`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffChunk {
    /// Stable key within its parent [`DiffSection`].
    pub id: u64,
    /// Semantic line classification driving muted diff background and ink tones.
    pub kind: DiffLineKind,
    /// Compact line-number range caption shown in the left gutter (`"L12"`, `"L12-18"`, or `"@@"`).
    pub line_range: Str,
    /// Frozen multi-line chunk text rendered directly by `RopeText`.
    pub text: Rope,
}

/// One file's parsed diff header and contiguous [`DiffChunk`] blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffSection {
    /// Stable section key within [`ParsedDiff`].
    pub id: u64,
    /// Repository-relative file path shown on the section header.
    pub file_path: Str,
    /// Added line count in this file.
    pub added: u32,
    /// Removed line count in this file.
    pub removed: u32,
    /// Contiguous semantic diff chunks in source order.
    pub chunks: Vec<DiffChunk>,
}

/// Parsed unified diff ready for lazy scrollable rendering without flattening the source [`Rope`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedDiff {
    /// Aggregate file/add/remove statistics.
    pub stats: DiffStats,
    /// Per-file diff sections in order.
    pub sections: Vec<DiffSection>,
}

struct ChunkBuilder {
    id: u64,
    kind: DiffLineKind,
    start_line: Option<u32>,
    end_line: Option<u32>,
    rope: Rope,
}

impl ChunkBuilder {
    fn new(id: u64, kind: DiffLineKind, line_number: Option<u32>, line: &str) -> Self {
        let mut rope = Rope::new();
        rope.push_str(line);
        Self { id, kind, start_line: line_number, end_line: line_number, rope }
    }

    fn push_line(&mut self, line_number: Option<u32>, line: &str) {
        self.rope.push_str("\n");
        self.rope.push_str(line);
        if self.start_line.is_none() {
            self.start_line = line_number;
        }
        if line_number.is_some() {
            self.end_line = line_number;
        }
    }

    fn finish(mut self) -> DiffChunk {
        self.rope.freeze();
        let line_range = match (self.kind, self.start_line, self.end_line) {
            (DiffLineKind::Hunk, _, _) => Str::from_static("@@"),
            (_, Some(start), Some(end)) if start == end => text!("{start}"),
            (_, Some(start), Some(end)) => text!("{start}-{end}"),
            (_, Some(start), None) => text!("{start}"),
            _ => Str::from_static("·"),
        };
        DiffChunk { id: self.id, kind: self.kind, line_range, text: self.rope }
    }
}

/// Parses a unified diff stored in `source` into per-file sections and frozen [`Rope`] chunks.
#[must_use]
pub fn parse_unified_diff(source: &Rope) -> ParsedDiff {
    if source.is_empty() {
        return ParsedDiff::default();
    }

    let mut sections: Vec<DiffSection> = Vec::new();
    let mut current_path = Str::empty();
    let mut current_added = 0_u32;
    let mut current_removed = 0_u32;
    let mut current_chunks: Vec<DiffChunk> = Vec::new();
    let mut active_chunk: Option<ChunkBuilder> = None;
    let mut next_section_id = 1_u64;
    let mut next_chunk_id = 1_u64;
    let mut old_line = 0_u32;
    let mut new_line = 0_u32;
    let mut reader = DiffReader::default();
    let mut total_added = 0_u32;
    let mut total_removed = 0_u32;

    let total_lines = source.line_count();
    for index in 0..total_lines {
        let Some(line_rope) = source.line(index) else {
            continue;
        };
        let owned = line_rope.to_str();
        let raw = owned.as_str().trim_end_matches(['\r', '\n']);
        let read = reader.read(raw);

        if let Some(file_path) = parse_git_diff_header(raw) {
            flush_chunk(&mut active_chunk, &mut current_chunks);
            flush_section(
                &mut sections,
                &mut next_section_id,
                &mut current_path,
                &mut current_added,
                &mut current_removed,
                &mut current_chunks,
            );
            current_path = file_path;
            old_line = 0;
            new_line = 0;
            continue;
        }

        if read == DiffLine::Header {
            if current_path.is_empty() {
                if let Some(path) = parse_plus_file_header(raw) {
                    current_path = path;
                }
            }
            continue;
        }

        if current_path.is_empty() {
            current_path = Str::from_static("Patch diff");
        }

        let (kind, line_number) = match read {
            DiffLine::Hunk { old_start, new_start } => {
                old_line = old_start;
                new_line = new_start;
                (DiffLineKind::Hunk, None)
            }
            DiffLine::Added => {
                current_added = current_added.saturating_add(1);
                total_added = total_added.saturating_add(1);
                let num = (new_line > 0).then_some(new_line);
                new_line = new_line.saturating_add(1);
                (DiffLineKind::Added, num)
            }
            DiffLine::Removed => {
                current_removed = current_removed.saturating_add(1);
                total_removed = total_removed.saturating_add(1);
                let num = (old_line > 0).then_some(old_line);
                old_line = old_line.saturating_add(1);
                (DiffLineKind::Removed, num)
            }
            DiffLine::Header | DiffLine::Context => {
                let num = (new_line > 0).then_some(new_line);
                if old_line > 0 {
                    old_line = old_line.saturating_add(1);
                }
                if new_line > 0 {
                    new_line = new_line.saturating_add(1);
                }
                (DiffLineKind::Context, num)
            }
        };

        let can_append = match &active_chunk {
            Some(builder) => builder.kind == kind && kind != DiffLineKind::Hunk,
            None => false,
        };
        if can_append {
            if let Some(builder) = active_chunk.as_mut() {
                builder.push_line(line_number, raw);
            }
        } else {
            flush_chunk(&mut active_chunk, &mut current_chunks);
            let chunk_id = next_chunk_id;
            next_chunk_id = next_chunk_id.saturating_add(1);
            active_chunk = Some(ChunkBuilder::new(chunk_id, kind, line_number, raw));
        }
    }

    flush_chunk(&mut active_chunk, &mut current_chunks);
    flush_section(
        &mut sections,
        &mut next_section_id,
        &mut current_path,
        &mut current_added,
        &mut current_removed,
        &mut current_chunks,
    );

    let files = u32::try_from(sections.len()).unwrap_or(u32::MAX);
    ParsedDiff { stats: DiffStats { files, added: total_added, removed: total_removed }, sections }
}

fn flush_chunk(active: &mut Option<ChunkBuilder>, chunks: &mut Vec<DiffChunk>) {
    if let Some(builder) = active.take() {
        chunks.push(builder.finish());
    }
}

fn flush_section(
    sections: &mut Vec<DiffSection>,
    next_id: &mut u64,
    path: &mut Str,
    added: &mut u32,
    removed: &mut u32,
    chunks: &mut Vec<DiffChunk>,
) {
    if path.is_empty() && chunks.is_empty() {
        return;
    }
    let id = *next_id;
    *next_id = next_id.saturating_add(1);
    let file_path = if path.is_empty() {
        Str::from_static("Patch diff")
    } else {
        core::mem::replace(path, Str::empty())
    };
    sections.push(DiffSection {
        id,
        file_path,
        added: core::mem::take(added),
        removed: core::mem::take(removed),
        chunks: core::mem::take(chunks),
    });
}

fn parse_git_diff_header(line: &str) -> Option<Str> {
    let rest = line.strip_prefix("diff --git ")?;
    let (_, b_side) = rest.split_once(" b/")?;
    Some(Str::copy_str(b_side.trim()))
}

fn parse_plus_file_header(line: &str) -> Option<Str> {
    let rest = line.strip_prefix("+++ ")?;
    let trimmed = rest.trim().strip_prefix("b/").unwrap_or_else(|| rest.trim());
    if trimmed.is_empty() || trimmed == "/dev/null" {
        return None;
    }
    Some(Str::copy_str(trimmed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_diff_groups_contiguous_hunks_and_counts_stats() {
        // Catches broken file splitting, hunk line-number tracking, or stats aggregation on multi-file diffs.
        let mut rope = Rope::new();
        rope.push_str(
            "diff --git a/src/lib.rs b/src/lib.rs\n\
             --- a/src/lib.rs\n\
             +++ b/src/lib.rs\n\
             @@ -10,3 +10,4 @@\n\
              pub fn tick() {\n\
             -    old_step();\n\
             +    new_step();\n\
             +    log_step();\n\
              }\n\
             diff --git a/src/ui.rs b/src/ui.rs\n\
             @@ -1,1 +1,2 @@\n\
              const A: u32 = 1;\n\
             +const B: u32 = 2;\n",
        );
        rope.freeze();

        let parsed = parse_unified_diff(&rope);
        assert_eq!(parsed.stats, DiffStats { files: 2, added: 3, removed: 1 });
        assert_eq!(parsed.stats.summary_label().as_str(), "2 files · +3 -1");
        assert_eq!(parsed.sections.len(), 2);
        assert_eq!(parsed.sections[0].file_path.as_str(), "src/lib.rs");
        assert_eq!(parsed.sections[0].chunks.len(), 5);
        assert_eq!(parsed.sections[0].chunks[0].kind, DiffLineKind::Hunk);
        assert_eq!(parsed.sections[0].chunks[0].line_range.as_str(), "@@");
        assert_eq!(parsed.sections[0].chunks[2].kind, DiffLineKind::Removed);
        assert_eq!(parsed.sections[0].chunks[2].line_range.as_str(), "11");
        assert_eq!(parsed.sections[0].chunks[3].kind, DiffLineKind::Added);
        assert_eq!(parsed.sections[0].chunks[3].line_range.as_str(), "11-12");
        assert_eq!(parsed.sections[0].chunks[3].text.line_count(), 2);
        assert_eq!(parsed.sections[1].file_path.as_str(), "src/ui.rs");
        assert_eq!(parsed.sections[1].added, 1);
    }

    #[test]
    fn a_removed_line_that_looks_like_a_header_is_shown_counted_and_numbered() {
        // Catches a removed SQL, Lua, or Haskell comment taken for a file's header: left out of what is approved, off
        // the counts, and every removed line after it numbered one short.
        let mut rope = Rope::new();
        rope.push_str(
            "diff --git a/q.sql b/q.sql\n\
             @@ -1,4 +1,2 @@\n\
             \x20select 1;\n\
             --- only admins\n\
             \x20select 2;\n\
             -select 3;\n",
        );
        rope.freeze();

        let parsed = parse_unified_diff(&rope);
        let removed: Vec<(Str, Str)> = parsed.sections[0]
            .chunks
            .iter()
            .filter(|chunk| chunk.kind == DiffLineKind::Removed)
            .map(|chunk| (chunk.line_range.clone(), chunk.text.to_str()))
            .collect();

        assert_eq!(removed, [(text!("2"), text!("--- only admins")), (text!("4"), text!("-select 3;"))]);
        assert_eq!(parsed.stats, DiffStats { files: 1, added: 0, removed: 2 });
    }
}

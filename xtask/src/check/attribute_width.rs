//! No line of an attribute is wider than rustfmt's `max_width`, part of the format job.
//!
//! rustfmt formats no custom attribute's tokens it cannot lay out, so a long `#[protocol(…)]` or `#[actor(…)]` passes
//! `cargo fmt --check` on one line of any width. This reads every `.rs` file under `crates/` and `xtask/` and names each
//! line holding part of an attribute (`#[…]` or `#![…]`, outside comments and string literals) wider than the
//! `max_width` of `rustfmt.toml`. A long string in an attribute (`reason = "…"`, `#[ignore = "…"]`) is wrapped with a
//! `\` line continuation, which leaves its text as it was.

use crate::check::PathFilter;
use crate::failure::Failure;
use crate::source::literals::skipped_end;
use crate::source::walk;
use std::fs;
use std::iter;
use std::path::Path;

/// The directories scanned, relative to the workspace's root.
const SCANNED: [&str; 2] = ["crates", "xtask"];

/// rustfmt's width when `rustfmt.toml` sets none.
const RUSTFMT_DEFAULT_WIDTH: usize = 100;

/// One line of an attribute wider than the limit: its 1-based number and its width in characters.
#[derive(Debug, PartialEq, Eq)]
struct Overlong {
    line: usize,
    width: usize,
}

/// Fails naming each attribute line under `root`'s scanned directories wider than `rustfmt.toml`'s `max_width`, one
/// `path:line:width` each, filtered by `filter`.
pub fn check(root: &Path, filter: &PathFilter) -> Result<(), Failure> {
    let max_width = max_width(root)?;
    let mut found = Vec::new();
    for path in SCANNED.iter().flat_map(|directory| walk::rust_files(&root.join(directory))) {
        let relative = path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
        if !filter.includes(&relative) {
            continue;
        }

        let text = fs::read_to_string(&path)?;
        found.extend(overlong(&text, max_width).into_iter().map(|Overlong { line, width }| {
            format!("{relative}:{line}:{width}: attribute line wider than max_width={max_width}")
        }));
    }

    if found.is_empty() {
        return Ok(());
    }
    Err(Failure::new(found.join("\n")))
}

/// The `max_width` `root`'s `rustfmt.toml` sets, or rustfmt's default where it sets none.
fn max_width(root: &Path) -> Result<usize, Failure> {
    let text = fs::read_to_string(root.join("rustfmt.toml"))?;
    let table: toml::Table = text.parse().map_err(|error| Failure::new(format_args!("rustfmt.toml: {error}")))?;
    let Some(value) = table.get("max_width") else {
        return Ok(RUSTFMT_DEFAULT_WIDTH);
    };
    value
        .as_integer()
        .and_then(|width| usize::try_from(width).ok())
        .ok_or_else(|| Failure::new(format_args!("rustfmt.toml: max_width={value} is no width")))
}

/// Each line of `text` holding part of an attribute and wider than `max_width` characters, in order.
fn overlong(text: &str, max_width: usize) -> Vec<Overlong> {
    let bytes = text.as_bytes();
    let line_starts: Vec<usize> = iter::once(0).chain(text.match_indices('\n').map(|(offset, _)| offset + 1)).collect();
    let line_of = |offset: usize| line_starts.partition_point(|start| *start <= offset);

    let mut lines = Vec::new();
    let mut cursor = 0;
    while cursor < bytes.len() {
        if let Some(end) = skipped_end(bytes, cursor) {
            cursor = end;
        } else if let Some(open) = attribute_open(bytes, cursor) {
            let end = bracket_end(bytes, open);
            lines.extend(line_of(cursor)..=line_of(end.saturating_sub(1)));
            cursor = end;
        } else {
            cursor += 1;
        }
    }
    lines.dedup();

    let contents: Vec<&str> = text.lines().collect();
    lines
        .into_iter()
        .filter_map(|line| {
            let width = contents.get(line - 1).map_or(0, |content| content.chars().count());
            (width > max_width).then_some(Overlong { line, width })
        })
        .collect()
}

/// The offset of the `[` of an attribute whose `#` is at `cursor` (`#[` or `#![`), or `None` where none starts.
fn attribute_open(bytes: &[u8], cursor: usize) -> Option<usize> {
    let rest = &bytes[cursor..];
    if rest.starts_with(b"#[") {
        Some(cursor + 1)
    } else if rest.starts_with(b"#![") {
        Some(cursor + 2)
    } else {
        None
    }
}

/// The offset just past the `]` closing the `[` at `open`, brackets in literals and comments not counted.
fn bracket_end(bytes: &[u8], open: usize) -> usize {
    let mut depth = 0_usize;
    let mut cursor = open;
    while cursor < bytes.len() {
        if let Some(end) = skipped_end(bytes, cursor) {
            cursor = end;
            continue;
        }
        match bytes[cursor] {
            b'[' => depth += 1,
            b']' => depth -= 1,
            _ => {}
        }
        cursor += 1;
        if depth == 0 {
            return cursor;
        }
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::{Overlong, overlong};

    const WIDTH: usize = 120;

    /// A `#[protocol(…)]` listing `count` kinds, on one line.
    fn one_line_protocol(count: usize) -> String {
        let kinds: Vec<String> = (0..count).map(|index| format!("Kind{index}(answers = Answer{index})")).collect();
        format!("#[protocol({})]", kinds.join(", "))
    }

    #[test]
    fn a_one_line_protocol_wider_than_the_limit_is_named_with_its_line_and_width() {
        // Catches the bug this check exists for: a protocol rustfmt leaves on one line of any width, passing the format
        // job unseen.
        let attribute = one_line_protocol(8);
        let text = format!("use x;\n\n/// The protocol.\n{attribute}\npub struct Wide;\n");

        assert_eq!(overlong(&text, WIDTH), [Overlong { line: 4, width: attribute.chars().count() }]);
    }

    #[test]
    fn a_wrapped_protocol_and_ordinary_code_pass() {
        // Catches a check that counts a wrapped attribute's lines together, or reads past its closing bracket into
        // the code after it, failing the layout it asks for.
        let kinds: Vec<String> = (0..40).map(|index| format!("    Kind{index}(answers = Answer{index}),")).collect();
        let long_code = format!("    let total = {};\n", vec!["value"; 30].join(" + "));
        let text =
            format!("#[protocol(\n{}\n)]\npub struct Wrapped;\n\nfn sum() {{\n{long_code}}}\n", kinds.join("\n"));

        assert_eq!(overlong(&text, WIDTH), []);
    }

    #[test]
    fn attributes_in_comments_and_strings_are_not_read_and_a_continued_string_is() {
        // Catches a check that fails on a fixture or a doc example naming a long attribute, which is not one, and one
        // that loses its bracket count in a string continued over lines, reading the code after as the attribute.
        let wide = one_line_protocol(8);
        let fixture = format!(
            "// {wide}\n/* {wide} */\nconst FIXTURE: &str = \"\n{wide}\n\";\nconst RAW: &str = r#\"\n{wide}\n\"#;\n"
        );
        let continued = "#[ignore = \"a reason that runs on [ \\\n            and on ]\"]\nfn ignored() {}\n";
        let after = format!("fn after() {{\n    let wide = {};\n}}\n", vec!["value"; 30].join(" + "));
        let text = format!("{fixture}{continued}{after}");

        assert_eq!(overlong(&text, WIDTH), []);
    }
}

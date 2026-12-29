//! Source snippet resolution for X-ray element pins inside `DeskReactor`.
//!
//! Resolves a pin's compile-time [`ElementSource`] (`file`, `line`, optional `style` symbol) against the session's
//! workspace Merkle [`Tree`], returning a compact ~15-line numbered Rust window around `line` plus (when present) the
//! style definition snippet from the same file or its imported style module so the LLM can edit directly on Turn 1.

use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_reactor::{EmissionSet, ReactorEnv, ViewSet};
use aethereal_bloomery_tree::{LinkTarget, Node, Tree, TreePath};
use aethereal_bloomery_views::ElementSource;
use aethereal_data::Str;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;
use core::str;

/// Number of context lines included before and after the pinned source line (yields ~15 lines total).
const SNIPPET_RADIUS_LINES: usize = 7;
/// Maximum lines included for an auxiliary style definition block.
const STYLE_SNIPPET_LINES: usize = 15;
/// Hard cap on blob size read for X-ray snippet resolution.
const MAX_SNIPPET_BLOB_BYTES: usize = 512 * 1024;

/// Resolves `source` inside `workspace_tree`, returning a formatted code-block snippet when the file is readable UTF-8.
pub async fn resolve_source_snippet<R: ViewSet, E: EmissionSet>(
    env: &mut ReactorEnv<R, E>,
    workspace_tree: Ref<Tree>,
    source: &ElementSource,
    screen_hint: Option<&str>,
) -> Option<Str> {
    let (resolved_path, text) = read_source_file(env, workspace_tree, source.file.as_str(), screen_hint).await?;
    let mut out = String::new();
    let target_line = usize::try_from(source.line).unwrap_or(1).max(1);
    append_numbered_window(&mut out, resolved_path.as_str(), &text, target_line, SNIPPET_RADIUS_LINES);

    if let Some(style_sym) = source.style.as_deref() {
        append_style_snippet(env, workspace_tree, resolved_path.as_str(), &text, target_line, style_sym, &mut out)
            .await;
    }

    Some(Str::from_owned(out))
}

/// Reads `raw_file` (or a guest-relative fallback using `screen_hint`) from `workspace_tree`.
async fn read_source_file<R: ViewSet, E: EmissionSet>(
    env: &mut ReactorEnv<R, E>,
    workspace_tree: Ref<Tree>,
    raw_file: &str,
    screen_hint: Option<&str>,
) -> Option<(String, String)> {
    let normalized = raw_file.trim().trim_start_matches("./");
    if let Some(text) = read_tree_text(env, workspace_tree, normalized).await {
        return Some((String::from(normalized), text));
    }

    if let Some(screen) = screen_hint {
        let candidate = alloc::format!("crates/aethereal-chassis-bloomery/guests/{screen}/{normalized}");
        if let Some(text) = read_tree_text(env, workspace_tree, &candidate).await {
            return Some((candidate, text));
        }
    }

    None
}

/// Walks `path` in `root` through `env.read(...)` and returns UTF-8 text when `path` is a small text file.
async fn read_tree_text<R: ViewSet, E: EmissionSet>(
    env: &mut ReactorEnv<R, E>,
    root: Ref<Tree>,
    path: &str,
) -> Option<String> {
    let parsed = TreePath::parse(path).ok()?;
    let mut segments = parsed.names().peekable();
    let mut current_tree = root;
    let mut blob_ref: Option<Ref<Blob>> = None;

    while let Some(name) = segments.next() {
        let dir = env.read(current_tree).await.ok()?;
        let node = dir.get(&name)?;
        let is_last = segments.peek().is_none();
        if is_last {
            blob_ref = match node {
                Node::File(blob) | Node::Executable(blob) => Some(*blob),
                Node::Link(link) => match link.target {
                    LinkTarget::Blob(blob) => Some(blob),
                    LinkTarget::Tree(_) => None,
                },
                Node::Directory(_) | Node::Symlink(_) => None,
            };
            break;
        }
        current_tree = match node {
            Node::Directory(sub) => *sub,
            Node::Link(link) => match link.target {
                LinkTarget::Tree(sub) => sub,
                LinkTarget::Blob(_) => return None,
            },
            Node::File(_) | Node::Executable(_) | Node::Symlink(_) => return None,
        };
    }

    let blob = env.read(blob_ref?).await.ok()?;
    if blob.0.len() > MAX_SNIPPET_BLOB_BYTES {
        return None;
    }
    let text = str::from_utf8(&blob.0).ok()?;

    Some(String::from(text))
}

/// Appends a ~15-line fenced Rust snippet centered around 1-indexed `target_line`.
fn append_numbered_window(out: &mut String, file_path: &str, text: &str, target_line: usize, radius: usize) {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return;
    }

    let clamped = target_line.min(lines.len()).max(1);
    let start = clamped.saturating_sub(radius).max(1);
    let end = (clamped + radius).min(lines.len());
    let _ = writeln!(out, "  ```rust // {file_path}:{start}-{end}");
    for line_no in start..=end {
        let marker = if line_no == clamped {
            ">"
        } else {
            " "
        };
        let content = lines[line_no - 1];
        let _ = writeln!(out, "  {marker}{line_no:>4} | {content}");
    }
    let _ = write!(out, "  ```");
}

/// Locates `style_sym` in the same file (outside the primary window) or in an imported module and appends its snippet.
async fn append_style_snippet<R: ViewSet, E: EmissionSet>(
    env: &mut ReactorEnv<R, E>,
    workspace_tree: Ref<Tree>,
    current_path: &str,
    current_text: &str,
    view_line: usize,
    style_sym: &str,
    out: &mut String,
) {
    if let Some(def_line) = find_style_definition_line(current_text, style_sym) {
        let already_shown = def_line >= view_line.saturating_sub(SNIPPET_RADIUS_LINES)
            && def_line <= view_line.saturating_add(SNIPPET_RADIUS_LINES);
        if !already_shown {
            out.push('\n');
            append_definition_window(out, current_path, current_text, def_line, STYLE_SNIPPET_LINES);
        }
        return;
    }

    for candidate_path in infer_style_import_paths(current_path, current_text, style_sym) {
        let Some(style_text) = read_tree_text(env, workspace_tree, &candidate_path).await else {
            continue;
        };
        let Some(def_line) = find_style_definition_line(&style_text, style_sym) else {
            continue;
        };
        out.push('\n');
        append_definition_window(out, &candidate_path, &style_text, def_line, STYLE_SNIPPET_LINES);
        return;
    }
}

/// Appends up to `max_lines` starting at 1-indexed `start_line` (covering a style block definition).
fn append_definition_window(out: &mut String, file_path: &str, text: &str, start_line: usize, max_lines: usize) {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return;
    }

    let start = start_line.min(lines.len()).max(1);
    let end = (start + max_lines.saturating_sub(1)).min(lines.len());
    let _ = writeln!(out, "  ```rust // style `{file_path}:{start}-{end}`");
    for line_no in start..=end {
        let content = lines[line_no - 1];
        let _ = writeln!(out, "  {line_no:>4} | {content}");
    }
    let _ = write!(out, "  ```");
}

/// Finds the 1-indexed line where `style_sym` is defined as a `style!` entry or `fn style_sym(...)`.
fn find_style_definition_line(text: &str, style_sym: &str) -> Option<usize> {
    let fn_sig = alloc::format!("fn {style_sym}(");
    let pub_entry = alloc::format!("pub {style_sym}");
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.contains(&fn_sig) {
            return Some(idx + 1);
        }
        if let Some(rest) = trimmed.strip_prefix(&pub_entry) {
            let boundary =
                rest.starts_with('(') || rest.starts_with(" {") || rest.starts_with('{') || rest.starts_with(':');
            if boundary {
                return Some(idx + 1);
            }
        }
        if let Some(rest) = trimmed.strip_prefix(style_sym) {
            let boundary = rest.starts_with('(') || rest.starts_with(" {") || rest.starts_with('{');
            if boundary {
                return Some(idx + 1);
            }
        }
    }

    None
}

/// Scans `use` statements mentioning `style_sym` and produces likely workspace `.rs` file paths.
fn infer_style_import_paths(current_path: &str, text: &str, style_sym: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let path_parts: Vec<&str> = current_path.split('/').collect();
    let src_index = path_parts.iter().position(|segment| *segment == "src");
    let crate_root_parts = src_index.map(|idx| &path_parts[..idx]);

    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("use ") else {
            continue;
        };
        if !rest.contains(style_sym) {
            continue;
        }

        let module_part = rest.split('{').next().unwrap_or(rest).trim_end_matches(';').trim_end_matches("::");
        let segments: Vec<&str> = module_part.split("::").filter(|seg| !seg.is_empty()).collect();
        if segments.is_empty() {
            continue;
        }

        let (crate_root, rel_segments) = match segments[0] {
            "crate" => match crate_root_parts {
                Some(parts) => (parts.join("/"), &segments[1..]),
                None => continue,
            },
            other => match resolve_imported_crate_root(other, crate_root_parts) {
                Some(root) => (root, &segments[1..]),
                None => continue,
            },
        };

        let effective = if rel_segments.last().copied() == Some(style_sym) {
            &rel_segments[..rel_segments.len().saturating_sub(1)]
        } else {
            rel_segments
        };
        if effective.is_empty() {
            continue;
        }

        let joined = effective.join("/");
        let direct = alloc::format!("{crate_root}/src/{joined}.rs");
        let mod_file = alloc::format!("{crate_root}/src/{joined}/mod.rs");
        if !paths.contains(&direct) {
            paths.push(direct);
        }
        if !paths.contains(&mod_file) {
            paths.push(mod_file);
        }
    }

    paths
}

/// Resolves an imported Rust crate identifier (e.g. `aethereal_bloomery_desk_ui` or `aethereal_lattice`) to its
/// workspace crate directory relative to the current file's crate root.
fn resolve_imported_crate_root(ident: &str, current_crate_root: Option<&[&str]>) -> Option<String> {
    if let Some((parent, suffix)) = sibling_guest_parent(ident, current_crate_root) {
        let mut sibling: Vec<String> = parent.iter().map(|s| String::from(*s)).collect();
        sibling.push(suffix.replace('_', "-"));
        return Some(sibling.join("/"));
    }
    if ident.starts_with("aethereal_") {
        let crate_name = ident.replace('_', "-");
        return Some(alloc::format!("crates/{crate_name}"));
    }

    None
}

fn sibling_guest_parent<'a>(
    ident: &'a str,
    current_crate_root: Option<&'a [&'a str]>,
) -> Option<(&'a [&'a str], &'a str)> {
    let suffix = ident.strip_prefix("aethereal_bloomery_")?;
    let parts = current_crate_root?;
    let parent = parts.get(..parts.len().checked_sub(1)?)?;
    if parent.last().copied() != Some("guests") {
        return None;
    }

    Some((parent, suffix))
}

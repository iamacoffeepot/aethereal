//! Source snippet resolution for X-ray element pins inside `DeskReactor`.
//!
//! Resolves a pin's compile-time [`ElementSource`] (`file`, `line`, optional `style` symbol) against the session's
//! workspace Merkle [`Tree`], returning a compact ~15-line numbered Rust window around `line` plus (when present) the
//! style definition snippet from the same file or its imported/re-exported style module so the LLM can edit directly on
//! Turn 1.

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

/// Extracts `(ElementSource, Option<String> screen_hint)` pairs from a formatted `[Viewport markup]` prompt block.
///
/// Used when an agent prompt (such as a newly created Draft agent's `initial_prompt` or `AgentPrompted`) carries
/// formatted `[Viewport markup]` element entries without an accompanying `DeskRequested::pins` list.
pub fn extract_markup_screen_hints(prompt: &str) -> Vec<(ElementSource, Option<String>)> {
    let mut results = Vec::new();
    let mut current_hint: Option<String> = None;

    for line in prompt.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("- Element ") {
            current_hint = None;
            continue;
        }
        if let Some(screen_rest) = trimmed.strip_prefix("screen:") {
            current_hint = parse_screen_hint_line(screen_rest.trim());
            continue;
        }
        if let Some(source) = trimmed.strip_prefix("source:").and_then(|rest| parse_source_line(rest.trim())) {
            results.push((source, current_hint.clone()));
        }
    }

    results
}

/// Parses a `screen: <name> (<kind>)` or `screen: (<kind>)` markup line into a guest crate hint (e.g. `pong`, `desk`).
fn parse_screen_hint_line(rest: &str) -> Option<String> {
    let from_kind = rest
        .rfind('(')
        .and_then(|open| rest[open + 1..].strip_suffix(')'))
        .and_then(|kind_raw| kind_raw.trim().rsplit('.').next())
        .map(str::trim)
        .filter(|clean| !clean.is_empty());
    if let Some(clean) = from_kind {
        return Some(String::from(clean));
    }

    let name = rest.split_whitespace().next().unwrap_or("");
    let base = name.split(':').next().unwrap_or("");
    if base.is_empty() {
        None
    } else {
        Some(String::from(base))
    }
}

/// Parses a `source: <file>:<line>` or `source: <file>:<line> (style: <sym>)` markup line.
fn parse_source_line(rest: &str) -> Option<ElementSource> {
    let (file_line, style) = match rest.split_once(" (style:") {
        Some((head, tail)) => {
            let sym = tail.trim().strip_suffix(')').unwrap_or(tail.trim()).trim();
            let style = (!sym.is_empty()).then(|| Str::copy_str(sym));
            (head.trim(), style)
        }
        None => (rest.trim(), None),
    };
    let (file, line_str) = file_line.rsplit_once(':')?;
    let line = line_str.trim().parse::<u32>().ok()?;
    let file = file.trim();
    if file.is_empty() {
        return None;
    }

    Some(ElementSource { file: Str::copy_str(file), line, style })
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
        let mut hints = Vec::new();
        let trimmed = screen.trim();
        if !trimmed.is_empty() {
            hints.push(String::from(trimmed));
            let kebab = trimmed.replace('_', "-");
            if kebab != trimmed {
                hints.push(kebab);
            }
            if let Some(kind_leaf) = trimmed.rsplit('.').next() {
                let leaf_str = String::from(kind_leaf);
                if !hints.contains(&leaf_str) {
                    hints.push(leaf_str);
                }
            }
        }
        for hint in hints {
            let candidate = alloc::format!("crates/aethereal-chassis-bloomery/guests/{hint}/{normalized}");
            if let Some(text) = read_tree_text(env, workspace_tree, &candidate).await {
                return Some((candidate, text));
            }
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

/// Locates `style_sym` in the same file (outside the primary window), in an imported module, or via crate `lib.rs` /
/// `mod.rs` re-exports (such as `crate::styles` -> `guests/desk-ui/src/styles/chrome.rs`) and appends its snippet.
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

    let mut candidates = infer_style_import_paths(current_path, current_text, style_sym);
    expand_crate_reexport_candidates(env, workspace_tree, current_path, current_text, style_sym, &mut candidates).await;

    let mut checked = Vec::new();
    let mut index = 0usize;
    while index < candidates.len() {
        let candidate_path = candidates[index].clone();
        index += 1;
        if checked.contains(&candidate_path) {
            continue;
        }
        checked.push(candidate_path.clone());

        let Some(style_text) = read_tree_text(env, workspace_tree, &candidate_path).await else {
            continue;
        };
        if let Some(def_line) = find_style_definition_line(&style_text, style_sym) {
            out.push('\n');
            append_definition_window(out, &candidate_path, &style_text, def_line, STYLE_SNIPPET_LINES);
            return;
        }

        // If this is a module barrel (`mod.rs`), follow its `pub use <submod>::` / `mod <submod>;` declarations.
        if let Some(dir) = candidate_path.strip_suffix("/mod.rs") {
            for submod in extract_reexported_submodules(&style_text) {
                let sub_file = alloc::format!("{dir}/{submod}.rs");
                if !candidates.contains(&sub_file) {
                    candidates.push(sub_file);
                }
            }
        }
    }
}

/// Checks `{crate_root}/src/lib.rs` for `pub use <other_crate>::{..., <mod_name>, ...}` when `current_text` imports
/// `crate::<mod_name>::...` (e.g. `guests/desk/src/lib.rs` re-exporting `aethereal_bloomery_desk_ui::styles`).
async fn expand_crate_reexport_candidates<R: ViewSet, E: EmissionSet>(
    env: &mut ReactorEnv<R, E>,
    workspace_tree: Ref<Tree>,
    current_path: &str,
    current_text: &str,
    style_sym: &str,
    candidates: &mut Vec<String>,
) {
    let path_parts: Vec<&str> = current_path.split('/').collect();
    let Some(src_index) = path_parts.iter().position(|segment| *segment == "src") else {
        return;
    };
    let crate_root_parts = &path_parts[..src_index];
    let lib_path = alloc::format!("{}/src/lib.rs", crate_root_parts.join("/"));
    let Some(lib_text) = read_tree_text(env, workspace_tree, &lib_path).await else {
        return;
    };

    for stmt in collect_use_statements(current_text) {
        let Some(rest) = stmt.strip_prefix("use ") else {
            continue;
        };
        if !stmt_mentions_symbol_or_glob(rest, style_sym) {
            continue;
        }
        let Some(after_crate) = rest.strip_prefix("crate::") else {
            continue;
        };
        let top_mod = after_crate.split("::").next().unwrap_or("").split('{').next().unwrap_or("").trim();
        if top_mod.is_empty() {
            continue;
        }
        for reexport in infer_style_import_paths(&lib_path, &lib_text, top_mod) {
            if !candidates.contains(&reexport) {
                candidates.push(reexport);
            }
        }
        for reexport in infer_direct_reexport_module_paths(crate_root_parts, &lib_text, top_mod) {
            if !candidates.contains(&reexport) {
                candidates.push(reexport);
            }
        }
    }
}

/// Resolves `pub use <other_crate>::{..., <mod_name>, ...};` or `pub use <other_crate>::<mod_name>;` inside `lib.rs`.
fn infer_direct_reexport_module_paths(crate_root_parts: &[&str], lib_text: &str, mod_name: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for stmt in collect_use_statements(lib_text) {
        let rest = stmt.strip_prefix("pub use ").or_else(|| stmt.strip_prefix("use ")).unwrap_or("");
        if !stmt_mentions_symbol_or_glob(rest, mod_name) {
            continue;
        }
        let prefix = rest.split('{').next().unwrap_or(rest).trim_end_matches(';').trim_end_matches("::");
        let segments: Vec<&str> = prefix.split("::").filter(|s| !s.is_empty()).collect();
        let Some(&crate_ident) = segments.first() else {
            continue;
        };
        let Some(other_root) = resolve_imported_crate_root(crate_ident, Some(crate_root_parts)) else {
            continue;
        };
        let direct = alloc::format!("{other_root}/src/{mod_name}.rs");
        let mod_file = alloc::format!("{other_root}/src/{mod_name}/mod.rs");
        if !paths.contains(&direct) {
            paths.push(direct);
        }
        if !paths.contains(&mod_file) {
            paths.push(mod_file);
        }
    }

    paths
}

/// Extracts submodule names from `pub use <submod>::` or `mod <submod>;` declarations inside a `mod.rs` barrel file.
fn extract_reexported_submodules(mod_text: &str) -> Vec<String> {
    let mut subs = Vec::new();
    for line in mod_text.lines() {
        let trimmed = line.trim();
        let candidate = if let Some(rest) = trimmed.strip_prefix("pub use ") {
            rest.split("::").next().map(str::trim)
        } else if let Some(rest) = trimmed.strip_prefix("mod ") {
            rest.strip_suffix(';').map(str::trim)
        } else {
            None
        };
        let Some(name) = candidate else {
            continue;
        };
        let valid = !name.is_empty()
            && name != "self"
            && name != "super"
            && name != "crate"
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if valid {
            let owned = String::from(name);
            if !subs.contains(&owned) {
                subs.push(owned);
            }
        }
    }

    subs
}

/// Collects full `;`-terminated `use ...;` and `pub use ...;` statements (joining multi-line brace groups).
fn collect_use_statements(text: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let mut current: Option<String> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(buf) = &mut current {
            buf.push(' ');
            buf.push_str(trimmed);
            if trimmed.ends_with(';') {
                statements.push(core::mem::take(buf));
                current = None;
            }
            continue;
        }
        if trimmed.starts_with("use ") || trimmed.starts_with("pub use ") {
            if trimmed.ends_with(';') {
                statements.push(String::from(trimmed));
            } else {
                current = Some(String::from(trimmed));
            }
        }
    }

    statements
}

/// Returns true when a `use` statement body mentions `symbol` or ends with a glob import (`*`).
fn stmt_mentions_symbol_or_glob(rest: &str, symbol: &str) -> bool {
    rest.contains(symbol) || rest.contains("::*")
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

/// Scans `use` statements (including multi-line and glob `::*` imports) and produces likely workspace `.rs` file paths.
fn infer_style_import_paths(current_path: &str, text: &str, style_sym: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let path_parts: Vec<&str> = current_path.split('/').collect();
    let src_index = path_parts.iter().position(|segment| *segment == "src");
    let crate_root_parts = src_index.map(|idx| &path_parts[..idx]);

    for stmt in collect_use_statements(text) {
        let rest = stmt.strip_prefix("pub use ").or_else(|| stmt.strip_prefix("use ")).unwrap_or("");
        if !stmt_mentions_symbol_or_glob(rest, style_sym) {
            continue;
        }

        let module_part =
            rest.split('{').next().unwrap_or(rest).trim_end_matches(';').trim_end_matches("::*").trim_end_matches("::");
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

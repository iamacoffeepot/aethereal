//! Pure `#![no_std]` subset parser for `Cargo.toml` manifests used by guest target resolution.
//!
//! Extracts only what resolving edited library crates to downstream `cdylib` guests needs: `[package]` presence,
//! `[lib].crate-type`, `[workspace]` `members` / `exclude` / `dependencies`, `[dependencies]`, `wasm32`-applicable
//! `[target.<spec>.dependencies]`, and `[features]`. Keeping this parser dependency-free avoids pulling `toml` into
//! `no_std` program guests or adding an external crate to the Sabi base layer.

use super::cfg::guest_target_spec_holds;
use aethereal_data::Str;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// Maximum nesting depth permitted when parsing inline TOML arrays and tables.
const MAX_VALUE_DEPTH: usize = 16;

/// Where a crate dependency resolves its manifest directory from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DepSource {
    /// Registry, git, or unresolvable dependency outside the workspace tree.
    #[default]
    External,
    /// Local path dependency relative to the declaring crate's directory.
    Path(Str),
    /// Inherited from `[workspace.dependencies]` under the given key.
    Workspace(Str),
}

/// Whether a dependency renames the target package via `package = "..."`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum DepPackage {
    /// Uses the dependency table key as the package name.
    #[default]
    Inherited,
    /// Overrides the package name explicitly.
    Renamed(Str),
}

/// One path-bearing entry in `[workspace.dependencies]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceDep {
    /// Relative path declared in `[workspace.dependencies]`, or empty when none was given.
    pub path: Str,
    /// Whether the workspace dependency leaves default features enabled.
    pub default_features: bool,
}

impl WorkspaceDep {
    fn new() -> Self {
        Self { path: Str::empty(), default_features: true }
    }
}

/// One dependency entry declared in `[dependencies]` or a `wasm32`-applicable `[target.<spec>.dependencies]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrateDepSpec {
    /// Where the dependency lives.
    pub source: DepSource,
    /// Explicit `package = "..."` rename when set.
    pub package: DepPackage,
    /// Whether the dependency is `optional = true` (off unless activated by a feature).
    pub optional: bool,
    /// Whether the dependency enables its target's `default` feature.
    pub default_features: bool,
    /// Features explicitly requested on the dependency.
    pub features: Vec<Str>,
}

impl CrateDepSpec {
    fn new() -> Self {
        Self {
            source: DepSource::External,
            package: DepPackage::Inherited,
            optional: false,
            default_features: true,
            features: Vec::new(),
        }
    }
}

/// Subset of a `Cargo.toml` manifest needed to resolve guest `cdylib` targets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedManifest {
    /// Whether the manifest declares a `[package]` section (false for virtual workspace roots).
    pub has_package: bool,
    /// Whether `[lib].crate-type` includes `"cdylib"`.
    pub is_cdylib: bool,
    /// Entries of `[workspace].members`.
    pub workspace_members: Vec<Str>,
    /// Entries of `[workspace].exclude`.
    pub workspace_exclude: Vec<Str>,
    /// Entries of `[workspace.dependencies]` that declare a local `path`.
    pub workspace_deps: BTreeMap<Str, WorkspaceDep>,
    /// Dependencies declared in `[dependencies]` and `wasm32`-applicable `[target.<spec>.dependencies]`.
    pub deps: BTreeMap<Str, CrateDepSpec>,
    /// Feature activation lists from `[features]`.
    pub features: BTreeMap<Str, Vec<Str>>,
}

/// Outcome of joining a relative manifest path onto a directory inside the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelativePath {
    /// Normalized tree-relative directory path (empty string for tree root).
    Resolved(Str),
    /// The relative path traversed above the tree root.
    EscapesRoot,
}

/// Joins `relative` onto `base_dir` (empty for tree root) and normalizes `.` and `..` segments.
pub fn resolve_relative_path(base_dir: &str, relative: &str) -> RelativePath {
    let mut parts: Vec<&str> = Vec::new();
    for segment in base_dir.split('/') {
        if !segment.is_empty() && segment != "." {
            parts.push(segment);
        }
    }

    for segment in relative.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return RelativePath::EscapesRoot;
                }
            }
            other => parts.push(other),
        }
    }

    if parts.is_empty() {
        RelativePath::Resolved(Str::empty())
    } else {
        RelativePath::Resolved(Str::from_owned(parts.join("/")))
    }
}

/// Active TOML table section while scanning statements.
enum Section {
    Ignored,
    Package,
    Lib,
    Workspace,
    WorkspaceDeps,
    WorkspaceDep(Str),
    Dependencies,
    Dependency(Str),
    TargetDeps { applies: bool },
    TargetDep { applies: bool, name: Str },
    Features,
}

/// String quoting state while flattening TOML statements.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StringState {
    Outside,
    Basic,
    Literal,
    MultilineBasic,
    MultilineLiteral,
}

/// Minimal parsed TOML value subset.
enum TomlValue {
    Str(Str),
    Bool(bool),
    Array(Vec<TomlValue>),
    Table(BTreeMap<Str, TomlValue>),
    Other,
}

/// Parses the relevant fields of a `Cargo.toml` document.
pub fn parse_manifest(input: &str) -> ParsedManifest {
    let mut manifest = ParsedManifest::default();
    let mut section = Section::Ignored;

    for statement in collect_statements(input) {
        let trimmed = statement.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = parse_section(trimmed);
            if matches!(section, Section::Package) {
                manifest.has_package = true;
            }
            continue;
        }

        let Some((lhs, rhs)) = split_key_value(trimmed) else {
            continue;
        };
        let keys = parse_dotted_key(lhs);
        if keys.is_empty() {
            continue;
        }
        let value = parse_value(rhs.trim(), 0);
        apply_entry(&mut manifest, &section, &keys, value);
    }

    manifest
}

/// Applies one parsed key/value assignment into `manifest` under the active `section`.
fn apply_entry(manifest: &mut ParsedManifest, section: &Section, keys: &[Str], value: TomlValue) {
    match section {
        Section::Ignored
        | Section::Package
        | Section::TargetDeps { applies: false }
        | Section::TargetDep { applies: false, .. } => {}
        Section::Lib => apply_lib_entry(manifest, keys, value),
        Section::Workspace => apply_workspace_entry(manifest, keys, value),
        Section::WorkspaceDeps => apply_workspace_dep_entry(&mut manifest.workspace_deps, keys, value),
        Section::WorkspaceDep(dep_name) => {
            let entry = manifest.workspace_deps.entry(dep_name.clone()).or_insert_with(WorkspaceDep::new);
            apply_workspace_dep_field(entry, keys, value);
        }
        Section::Dependencies | Section::TargetDeps { applies: true } => {
            apply_crate_dep_entry(&mut manifest.deps, keys, value);
        }
        Section::Dependency(dep_name) | Section::TargetDep { applies: true, name: dep_name } => {
            let entry = manifest.deps.entry(dep_name.clone()).or_insert_with(CrateDepSpec::new);
            apply_crate_dep_field(dep_name, entry, keys, value);
        }
        Section::Features => {
            if let ([feature_name], TomlValue::Array(items)) = (keys, value) {
                manifest.features.insert(feature_name.clone(), extract_strings(items));
            }
        }
    }
}

/// Handles keys inside `[lib]`.
fn apply_lib_entry(manifest: &mut ParsedManifest, keys: &[Str], value: TomlValue) {
    let [key] = keys else {
        return;
    };
    let is_crate_type = key.as_str() == "crate-type" || key.as_str() == "crate_type";
    if !is_crate_type {
        return;
    }

    if let TomlValue::Array(items) = value {
        let has_cdylib = extract_strings(items).iter().any(|kind| kind.as_str() == "cdylib");
        if has_cdylib {
            manifest.is_cdylib = true;
        }
    }
}

/// Handles keys inside `[workspace]`.
fn apply_workspace_entry(manifest: &mut ParsedManifest, keys: &[Str], value: TomlValue) {
    let [key] = keys else {
        return;
    };
    let TomlValue::Array(items) = value else {
        return;
    };

    match key.as_str() {
        "members" => manifest.workspace_members = extract_strings(items),
        "exclude" => manifest.workspace_exclude = extract_strings(items),
        _ => {}
    }
}

/// Handles entries inside `[workspace.dependencies]`.
fn apply_workspace_dep_entry(deps: &mut BTreeMap<Str, WorkspaceDep>, keys: &[Str], value: TomlValue) {
    let Some((first, rest)) = keys.split_first() else {
        return;
    };
    let entry = deps.entry(first.clone()).or_insert_with(WorkspaceDep::new);

    if rest.is_empty() {
        if let TomlValue::Table(fields) = value {
            for (field, field_val) in fields {
                apply_workspace_dep_field(entry, &[field], field_val);
            }
        }
    } else {
        apply_workspace_dep_field(entry, rest, value);
    }
}

/// Applies one field onto a [`WorkspaceDep`].
fn apply_workspace_dep_field(entry: &mut WorkspaceDep, keys: &[Str], value: TomlValue) {
    let [key] = keys else {
        return;
    };
    match (key.as_str(), value) {
        ("path", TomlValue::Str(path)) => entry.path = path,
        ("default-features" | "default_features", TomlValue::Bool(enabled)) => entry.default_features = enabled,
        _ => {}
    }
}

/// Handles entries inside `[dependencies]` or a `wasm32`-applicable `[target.<spec>.dependencies]`.
fn apply_crate_dep_entry(deps: &mut BTreeMap<Str, CrateDepSpec>, keys: &[Str], value: TomlValue) {
    let Some((first, rest)) = keys.split_first() else {
        return;
    };
    let is_existing = deps.contains_key(first);
    let entry = deps.entry(first.clone()).or_insert_with(CrateDepSpec::new);

    if rest.is_empty() {
        if let TomlValue::Table(fields) = value {
            let mut incoming = CrateDepSpec::new();
            for (field, field_val) in fields {
                apply_crate_dep_field(first, &mut incoming, &[field], field_val);
            }
            if is_existing {
                merge_crate_dep(entry, incoming);
            } else {
                *entry = incoming;
            }
        }
    } else {
        apply_crate_dep_field(first, entry, rest, value);
    }
}

/// Merges a second declaration of the same dependency (for example from a `wasm32` target table) into `existing`.
fn merge_crate_dep(existing: &mut CrateDepSpec, incoming: CrateDepSpec) {
    if matches!(existing.source, DepSource::External) {
        existing.source = incoming.source;
    }
    if matches!(existing.package, DepPackage::Inherited) {
        existing.package = incoming.package;
    }
    if !incoming.optional {
        existing.optional = false;
    }
    if incoming.default_features {
        existing.default_features = true;
    }
    for feat in incoming.features {
        if !existing.features.contains(&feat) {
            existing.features.push(feat);
        }
    }
}

/// Applies one field onto a [`CrateDepSpec`].
fn apply_crate_dep_field(dep_name: &Str, entry: &mut CrateDepSpec, keys: &[Str], value: TomlValue) {
    let [key] = keys else {
        return;
    };
    match (key.as_str(), value) {
        ("path", TomlValue::Str(path)) => entry.source = DepSource::Path(path),
        ("workspace", TomlValue::Bool(true)) => entry.source = DepSource::Workspace(dep_name.clone()),
        ("package", TomlValue::Str(pkg)) => entry.package = DepPackage::Renamed(pkg),
        ("optional", TomlValue::Bool(optional)) => entry.optional = optional,
        ("default-features" | "default_features", TomlValue::Bool(enabled)) => entry.default_features = enabled,
        ("features", TomlValue::Array(items)) => {
            for feat in extract_strings(items) {
                if !entry.features.contains(&feat) {
                    entry.features.push(feat);
                }
            }
        }
        _ => {}
    }
}

/// Extracts string items from a parsed TOML array.
fn extract_strings(items: Vec<TomlValue>) -> Vec<Str> {
    let mut out = Vec::new();
    for item in items {
        if let TomlValue::Str(text) = item {
            out.push(text);
        }
    }

    out
}

/// Parses a `[section.header]` line into a [`Section`].
fn parse_section(header: &str) -> Section {
    if header.starts_with("[[") {
        return Section::Ignored;
    }
    let Some(inner) = header.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) else {
        return Section::Ignored;
    };
    let parts = parse_dotted_key(inner.trim());

    match parts.as_slice() {
        [first] if first.as_str() == "package" => Section::Package,
        [first] if first.as_str() == "lib" => Section::Lib,
        [first] if first.as_str() == "workspace" => Section::Workspace,
        [first, second] if first.as_str() == "workspace" && second.as_str() == "dependencies" => Section::WorkspaceDeps,
        [first, second, name] if first.as_str() == "workspace" && second.as_str() == "dependencies" => {
            Section::WorkspaceDep(name.clone())
        }
        [first] if first.as_str() == "dependencies" => Section::Dependencies,
        [first, name] if first.as_str() == "dependencies" => Section::Dependency(name.clone()),
        [first, spec, third] if first.as_str() == "target" && third.as_str() == "dependencies" => {
            let applies = guest_target_spec_holds(spec.as_str()).unwrap_or(false);
            Section::TargetDeps { applies }
        }
        [first, spec, third, name] if first.as_str() == "target" && third.as_str() == "dependencies" => {
            let applies = guest_target_spec_holds(spec.as_str()).unwrap_or(false);
            Section::TargetDep { applies, name: name.clone() }
        }
        [first] if first.as_str() == "features" => Section::Features,
        _ => Section::Ignored,
    }
}

/// Flattens TOML input into complete logical statements, stripping comments and keeping multiline arrays, inline
/// tables, and multiline strings intact.
fn collect_statements(input: &str) -> Vec<String> {
    let bytes = input.as_bytes();
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut state = StringState::Outside;
    let mut bracket_depth: usize = 0;
    let mut brace_depth: usize = 0;
    let mut index = 0;

    while index < bytes.len() {
        if state != StringState::Outside {
            index = step_inside_string(input, index, &mut state, &mut current);
            continue;
        }
        if bytes[index] == b'#' {
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            continue;
        }
        if bytes[index] == b'\n' {
            if bracket_depth == 0 && brace_depth == 0 {
                if current.trim().is_empty() {
                    current.clear();
                } else {
                    statements.push(core::mem::take(&mut current));
                }
            } else {
                current.push(' ');
            }
            index += 1;
            continue;
        }
        if let Some((next_state, token)) = opening_quote(&bytes[index..]) {
            current.push_str(token);
            index += token.len();
            state = next_state;
            continue;
        }
        match bytes[index] {
            b'[' => bracket_depth = bracket_depth.saturating_add(1),
            b']' => bracket_depth = bracket_depth.saturating_sub(1),
            b'{' => brace_depth = brace_depth.saturating_add(1),
            b'}' => brace_depth = brace_depth.saturating_sub(1),
            _ => {}
        }
        let Some(ch) = input[index..].chars().next() else {
            break;
        };
        current.push(ch);
        index += ch.len_utf8();
    }

    if !current.trim().is_empty() {
        statements.push(current);
    }

    statements
}

/// Detects a TOML string opening delimiter at the start of `bytes`.
fn opening_quote(bytes: &[u8]) -> Option<(StringState, &'static str)> {
    if bytes.starts_with(b"\"\"\"") {
        return Some((StringState::MultilineBasic, "\"\"\""));
    }
    if bytes.starts_with(b"'''") {
        return Some((StringState::MultilineLiteral, "'''"));
    }
    match bytes.first().copied() {
        Some(b'"') => Some((StringState::Basic, "\"")),
        Some(b'\'') => Some((StringState::Literal, "'")),
        _ => None,
    }
}

/// Consumes one token while inside a TOML string literal and returns the advanced byte index.
fn step_inside_string(input: &str, index: usize, state: &mut StringState, current: &mut String) -> usize {
    let bytes = input.as_bytes();
    let is_basic = matches!(*state, StringState::Basic | StringState::MultilineBasic);
    if is_basic && bytes[index] == b'\\' && index + 1 < bytes.len() {
        if let Some(next_ch) = input[index + 1..].chars().next() {
            current.push('\\');
            current.push(next_ch);
            return index + 1 + next_ch.len_utf8();
        }
    }

    match *state {
        StringState::Basic if bytes[index] == b'"' => {
            current.push('"');
            *state = StringState::Outside;
            return index + 1;
        }
        StringState::Literal if bytes[index] == b'\'' => {
            current.push('\'');
            *state = StringState::Outside;
            return index + 1;
        }
        StringState::MultilineBasic if bytes[index..].starts_with(b"\"\"\"") => {
            current.push_str("\"\"\"");
            *state = StringState::Outside;
            return index + 3;
        }
        StringState::MultilineLiteral if bytes[index..].starts_with(b"'''") => {
            current.push_str("'''");
            *state = StringState::Outside;
            return index + 3;
        }
        _ => {}
    }

    let Some(ch) = input[index..].chars().next() else {
        return bytes.len();
    };
    current.push(ch);

    index + ch.len_utf8()
}

/// Splits a statement on the first `=` outside quotes.
fn split_key_value(statement: &str) -> Option<(&str, &str)> {
    let bytes = statement.as_bytes();
    let mut state = StringState::Outside;
    let mut index = 0;

    while index < bytes.len() {
        match state {
            StringState::Outside => match bytes[index] {
                b'=' => return Some((&statement[..index], &statement[index + 1..])),
                b'"' => state = StringState::Basic,
                b'\'' => state = StringState::Literal,
                _ => {}
            },
            StringState::Basic => {
                if bytes[index] == b'\\' {
                    index += 1;
                } else if bytes[index] == b'"' {
                    state = StringState::Outside;
                }
            }
            StringState::Literal => {
                if bytes[index] == b'\'' {
                    state = StringState::Outside;
                }
            }
            StringState::MultilineBasic | StringState::MultilineLiteral => {}
        }
        index += 1;
    }

    None
}

/// Splits a dotted TOML key (such as `target.'cfg(target_arch = "wasm32")'.dependencies`) into unquoted segments.
fn parse_dotted_key(input: &str) -> Vec<Str> {
    let mut parts = Vec::new();
    let mut rest = input.trim();

    while !rest.is_empty() {
        let (segment, after) = if rest.starts_with('"') {
            parse_quoted_prefix(rest, '"')
        } else if rest.starts_with('\'') {
            parse_quoted_prefix(rest, '\'')
        } else {
            let end = rest.find('.').unwrap_or(rest.len());
            let raw = rest[..end].trim();
            (Str::copy_str(raw), &rest[end..])
        };

        if !segment.is_empty() {
            parts.push(segment);
        }

        let next = after.trim_start();
        if let Some(stripped) = next.strip_prefix('.') {
            rest = stripped.trim_start();
        } else {
            break;
        }
    }

    parts
}

/// Parses a single-quoted or double-quoted prefix from `input`, returning `(decoded, remainder)`.
fn parse_quoted_prefix(input: &str, quote: char) -> (Str, &str) {
    let Some(after_open) = input.strip_prefix(quote) else {
        return (Str::empty(), input);
    };
    let mut out = String::new();
    let mut chars = after_open.char_indices();

    while let Some((idx, ch)) = chars.next() {
        if quote == '"' && ch == '\\' {
            if let Some((_, escaped)) = chars.next() {
                push_escaped(&mut out, escaped);
            }
            continue;
        }
        if ch == quote {
            return (Str::from_owned(out), &after_open[idx + ch.len_utf8()..]);
        }
        out.push(ch);
    }

    (Str::from_owned(out), "")
}

/// Appends one TOML basic-string escape character into `out`.
fn push_escaped(out: &mut String, escaped: char) {
    match escaped {
        'n' => out.push('\n'),
        'r' => out.push('\r'),
        't' => out.push('\t'),
        '\\' => out.push('\\'),
        '"' => out.push('"'),
        other => out.push(other),
    }
}

/// Parses a TOML value expression up to [`MAX_VALUE_DEPTH`].
fn parse_value(raw: &str, depth: usize) -> TomlValue {
    if depth > MAX_VALUE_DEPTH {
        return TomlValue::Other;
    }

    if raw == "true" {
        return TomlValue::Bool(true);
    }
    if raw == "false" {
        return TomlValue::Bool(false);
    }
    if let Some(text) = parse_string_literal(raw) {
        return TomlValue::Str(text);
    }
    if let Some(inner) = raw.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
        let mut items = Vec::new();
        for element in split_top_level_commas(inner) {
            let trimmed = element.trim();
            if !trimmed.is_empty() {
                items.push(parse_value(trimmed, depth + 1));
            }
        }
        return TomlValue::Array(items);
    }
    if let Some(inner) = raw.strip_prefix('{').and_then(|rest| rest.strip_suffix('}')) {
        let mut table = BTreeMap::new();
        for entry in split_top_level_commas(inner) {
            let trimmed = entry.trim();
            if let Some((lhs, rhs)) = split_key_value(trimmed) {
                let keys = parse_dotted_key(lhs);
                if let [key] = keys.as_slice() {
                    table.insert(key.clone(), parse_value(rhs.trim(), depth + 1));
                }
            }
        }
        return TomlValue::Table(table);
    }

    TomlValue::Other
}

/// Parses a TOML string literal (`"..."`, `'...'`, `"""..."""`, or `'''...'''`).
fn parse_string_literal(raw: &str) -> Option<Str> {
    if let Some(inner) = raw.strip_prefix("\"\"\"").and_then(|rest| rest.strip_suffix("\"\"\"")) {
        let trimmed = inner.strip_prefix('\n').or_else(|| inner.strip_prefix("\r\n")).unwrap_or(inner);
        return Some(unescape_basic(trimmed));
    }
    if let Some(inner) = raw.strip_prefix("'''").and_then(|rest| rest.strip_suffix("'''")) {
        let trimmed = inner.strip_prefix('\n').or_else(|| inner.strip_prefix("\r\n")).unwrap_or(inner);
        return Some(Str::copy_str(trimmed));
    }
    if let Some(inner) = raw.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) {
        return Some(unescape_basic(inner));
    }
    if let Some(inner) = raw.strip_prefix('\'').and_then(|rest| rest.strip_suffix('\'')) {
        return Some(Str::copy_str(inner));
    }

    None
}

/// Decodes basic TOML string escape sequences.
fn unescape_basic(inner: &str) -> Str {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(escaped) = chars.next() {
                push_escaped(&mut out, escaped);
            }
        } else {
            out.push(ch);
        }
    }

    Str::from_owned(out)
}

/// Splits `input` by top-level `,` delimiters outside strings, arrays, and inline tables.
fn split_top_level_commas(input: &str) -> Vec<&str> {
    let bytes = input.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    let mut state = StringState::Outside;
    let mut bracket_depth: usize = 0;
    let mut brace_depth: usize = 0;
    let mut index = 0;

    while index < bytes.len() {
        match state {
            StringState::Outside => match bytes[index] {
                b',' if bracket_depth == 0 && brace_depth == 0 => {
                    parts.push(&input[start..index]);
                    start = index + 1;
                }
                b'[' => bracket_depth = bracket_depth.saturating_add(1),
                b']' => bracket_depth = bracket_depth.saturating_sub(1),
                b'{' => brace_depth = brace_depth.saturating_add(1),
                b'}' => brace_depth = brace_depth.saturating_sub(1),
                b'"' if bytes[index..].starts_with(b"\"\"\"") => {
                    index += 2;
                    state = StringState::MultilineBasic;
                }
                b'\'' if bytes[index..].starts_with(b"'''") => {
                    index += 2;
                    state = StringState::MultilineLiteral;
                }
                b'"' => state = StringState::Basic,
                b'\'' => state = StringState::Literal,
                _ => {}
            },
            StringState::Basic => {
                if bytes[index] == b'\\' {
                    index += 1;
                } else if bytes[index] == b'"' {
                    state = StringState::Outside;
                }
            }
            StringState::Literal => {
                if bytes[index] == b'\'' {
                    state = StringState::Outside;
                }
            }
            StringState::MultilineBasic => {
                if bytes[index] == b'\\' {
                    index += 1;
                } else if bytes[index..].starts_with(b"\"\"\"") {
                    index += 2;
                    state = StringState::Outside;
                }
            }
            StringState::MultilineLiteral => {
                if bytes[index..].starts_with(b"'''") {
                    index += 2;
                    state = StringState::Outside;
                }
            }
        }
        index += 1;
    }

    if start <= input.len() {
        parts.push(&input[start..]);
    }

    parts
}

//! Transitive local path-dependency discovery from `Cargo.toml` manifests for bundled `wasm32` build scripts.
//!
//! Parses manifests directly with pure `std` and an explicit work stack (never invoking `cargo metadata` recursively
//! inside a build script, which can contend on Cargo's locks), respects feature flags and `default-features = false`
//! so host-only optional dependencies are not watched by guest bundles, and resolves `workspace = true` path
//! dependencies against the nearest enclosing `[workspace]` manifest.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::str;

/// Discovers every local file and source directory that affects the `wasm32` build of the crate at `manifest_dir`:
/// each reachable crate's `Cargo.toml`, `build.rs` (when present), and `src/` directory (when present), plus any
/// enclosing workspace `Cargo.toml` consulted via `workspace = true`.
///
/// Returned paths are canonicalized (or normalized if absent), deduplicated, and sorted deterministically.
#[must_use]
pub fn collect_transitive_watch_paths(manifest_dir: &Path) -> Vec<PathBuf> {
    let root_dir = canonicalize_or_normalize(manifest_dir);
    let mut manifests: BTreeMap<PathBuf, ParsedManifest> = BTreeMap::new();
    let mut workspaces: BTreeMap<PathBuf, Option<WorkspaceDeps>> = BTreeMap::new();
    let mut states: BTreeMap<PathBuf, CrateState> = BTreeMap::new();
    let mut watched_workspaces: BTreeSet<PathBuf> = BTreeSet::new();
    let mut work: Vec<WorkItem> = vec![WorkItem { dir: root_dir, default_features: true, features: Vec::new() }];

    while let Some(item) = work.pop() {
        let dir = canonicalize_or_normalize(&item.dir);
        let Some(manifest) = load_manifest(&dir, &mut manifests).cloned() else {
            continue;
        };

        let mut newly_active_deps: Vec<String> = Vec::new();
        {
            let state = states.entry(dir.clone()).or_default();
            if !state.entered {
                state.entered = true;
                for dep in &manifest.deps {
                    if !dep.optional {
                        newly_active_deps.push(dep.key.clone());
                    }
                }
            }
        }

        let state = states.entry(dir.clone()).or_default();
        let dep_feature_requests =
            expand_features(&manifest, state, item.default_features, item.features, &mut newly_active_deps);

        for dep_key in newly_active_deps {
            let weak =
                states.get_mut(&dir).and_then(|state| state.weak_dep_features.remove(&dep_key)).unwrap_or_default();
            for dep in manifest.deps.iter().filter(|dep| dep.key == dep_key) {
                let resolved = resolve_dep(dep, &dir, &mut workspaces, &mut watched_workspaces);
                if let Some(target) = resolved {
                    let mut features = target.features;
                    features.extend(weak.iter().cloned());
                    work.push(WorkItem { dir: target.dir, default_features: target.default_features, features });
                }
            }
        }

        for (dep_key, sub_feature) in dep_feature_requests {
            for dep in manifest.deps.iter().filter(|dep| dep.key == dep_key) {
                let resolved = resolve_dep(dep, &dir, &mut workspaces, &mut watched_workspaces);
                if let Some(target) = resolved {
                    work.push(WorkItem {
                        dir: target.dir,
                        default_features: false,
                        features: vec![sub_feature.clone()],
                    });
                }
            }
        }
    }

    let mut watched: BTreeSet<PathBuf> = BTreeSet::new();
    for dir in states.keys() {
        watched.insert(dir.join("Cargo.toml"));
        let build_script = dir.join("build.rs");
        if build_script.is_file() {
            watched.insert(build_script);
        }

        let src = dir.join("src");
        if src.exists() {
            collect_source_tree(&src, &mut watched);
        }
    }
    watched.extend(watched_workspaces);

    watched.into_iter().collect()
}

/// Emits `cargo::rerun-if-changed=` directives for `manifest_dir`, every transitive local path dependency of its
/// `wasm32` build, and any `extra_watch_dirs` (such as shader or asset directories).
pub fn watch_transitive_path_deps(manifest_dir: &Path, extra_watch_dirs: &[&str]) {
    watch_transitive_path_deps_from(manifest_dir, manifest_dir, extra_watch_dirs);
}

/// Like [`watch_transitive_path_deps`], emitting paths relative to `base_dir` (the running build script's
/// `CARGO_MANIFEST_DIR`) while walking the manifest rooted at `target_manifest_dir`.
pub fn watch_transitive_path_deps_from(base_dir: &Path, target_manifest_dir: &Path, extra_watch_dirs: &[&str]) {
    let base = canonicalize_or_normalize(base_dir);
    let mut emitted: BTreeSet<String> = BTreeSet::new();

    for path in collect_transitive_watch_paths(target_manifest_dir) {
        let display_path = relative_path(&base, &path).unwrap_or(path);
        emitted.insert(display_path.display().to_string());
    }
    for extra in extra_watch_dirs {
        let extra_path = canonicalize_or_normalize(&base.join(extra));
        let display_path = relative_path(&base, &extra_path).unwrap_or_else(|| PathBuf::from(extra));
        emitted.insert(display_path.display().to_string());
    }

    for path in emitted {
        println!("cargo::rerun-if-changed={path}");
    }
}

fn expand_features(
    manifest: &ParsedManifest,
    state: &mut CrateState,
    default_features: bool,
    requested_features: Vec<String>,
    newly_active_deps: &mut Vec<String>,
) -> Vec<(String, String)> {
    let mut feature_stack: Vec<String> = Vec::new();
    if default_features && manifest.features.contains_key("default") {
        feature_stack.push(String::from("default"));
    }
    feature_stack.extend(requested_features);

    let mut dep_feature_requests: Vec<(String, String)> = Vec::new();
    while let Some(feature) = feature_stack.pop() {
        if !state.active_features.insert(feature.clone()) {
            continue;
        }

        if let Some(entries) = manifest.features.get(&feature) {
            for entry in entries {
                if let Some(dep_key) = entry.strip_prefix("dep:") {
                    if state.active_optional_deps.insert(dep_key.to_owned()) {
                        newly_active_deps.push(dep_key.to_owned());
                    }
                } else if let Some((lhs, sub_feature)) = entry.split_once('/') {
                    if let Some(dep_key) = lhs.strip_suffix('?') {
                        let is_already_active = manifest.deps.iter().any(|dep| {
                            dep.key == dep_key && (!dep.optional || state.active_optional_deps.contains(dep_key))
                        });
                        if is_already_active {
                            dep_feature_requests.push((dep_key.to_owned(), sub_feature.to_owned()));
                        } else {
                            state.weak_dep_features.entry(dep_key.to_owned()).or_default().push(sub_feature.to_owned());
                        }
                    } else {
                        if manifest.is_optional_dep(lhs) && state.active_optional_deps.insert(lhs.to_owned()) {
                            newly_active_deps.push(lhs.to_owned());
                        }
                        dep_feature_requests.push((lhs.to_owned(), sub_feature.to_owned()));
                    }
                } else if manifest.features.contains_key(entry) {
                    feature_stack.push(entry.clone());
                } else if manifest.is_optional_dep(entry) && state.active_optional_deps.insert(entry.clone()) {
                    newly_active_deps.push(entry.clone());
                }
            }
        } else if manifest.is_optional_dep(&feature) && state.active_optional_deps.insert(feature.clone()) {
            newly_active_deps.push(feature);
        }
    }

    dep_feature_requests
}

struct WorkItem {
    dir: PathBuf,
    default_features: bool,
    features: Vec<String>,
}

#[derive(Default)]
struct CrateState {
    entered: bool,
    active_features: BTreeSet<String>,
    active_optional_deps: BTreeSet<String>,
    weak_dep_features: BTreeMap<String, Vec<String>>,
}

struct ResolvedDep {
    dir: PathBuf,
    default_features: bool,
    features: Vec<String>,
}

#[derive(Clone)]
struct WorkspaceDeps {
    root: PathBuf,
    deps: BTreeMap<String, RawDep>,
}

#[derive(Debug, Clone, Default)]
struct ParsedManifest {
    is_workspace: bool,
    features: BTreeMap<String, Vec<String>>,
    deps: Vec<RawDep>,
    workspace_deps: BTreeMap<String, RawDep>,
}

impl ParsedManifest {
    fn is_optional_dep(&self, key: &str) -> bool {
        self.deps.iter().any(|dep| dep.key == key && dep.optional)
    }
}

#[derive(Debug, Clone, Default)]
struct RawDep {
    key: String,
    package: Option<String>,
    path: Option<String>,
    workspace: bool,
    optional: bool,
    default_features: Option<bool>,
    features: Vec<String>,
}

impl RawDep {
    fn new(key: String) -> Self {
        Self { key, ..Self::default() }
    }
}

#[allow(clippy::disallowed_methods, reason = "build script helper reads Cargo.toml manifests directly")]
fn load_manifest<'a>(dir: &Path, cache: &'a mut BTreeMap<PathBuf, ParsedManifest>) -> Option<&'a ParsedManifest> {
    if !cache.contains_key(dir) {
        let text = fs::read_to_string(dir.join("Cargo.toml")).ok()?;
        let parsed = parse_manifest(&text);
        cache.insert(dir.to_path_buf(), parsed);
    }

    cache.get(dir)
}

#[allow(clippy::disallowed_methods, reason = "build script helper locates enclosing workspace Cargo.toml")]
fn find_workspace_deps(dir: &Path, cache: &mut BTreeMap<PathBuf, Option<WorkspaceDeps>>) -> Option<WorkspaceDeps> {
    if let Some(cached) = cache.get(dir) {
        return cached.clone();
    }

    let mut found: Option<WorkspaceDeps> = None;
    let mut cursor = dir.to_path_buf();
    while cursor.pop() {
        let candidate = cursor.join("Cargo.toml");
        if let Ok(text) = fs::read_to_string(&candidate) {
            let parsed = parse_manifest(&text);
            if parsed.is_workspace {
                found = Some(WorkspaceDeps { root: canonicalize_or_normalize(&cursor), deps: parsed.workspace_deps });
                break;
            }
        }
    }

    cache.insert(dir.to_path_buf(), found.clone());

    found
}

fn resolve_dep(
    dep: &RawDep,
    crate_dir: &Path,
    workspaces: &mut BTreeMap<PathBuf, Option<WorkspaceDeps>>,
    watched_workspaces: &mut BTreeSet<PathBuf>,
) -> Option<ResolvedDep> {
    if dep.workspace {
        let ws = find_workspace_deps(crate_dir, workspaces)?;
        watched_workspaces.insert(ws.root.join("Cargo.toml"));
        let lookup = dep.package.as_deref().unwrap_or(&dep.key);
        let inherited = ws.deps.get(lookup);
        let dir = if let Some(rel) = dep.path.as_deref() {
            crate_dir.join(rel)
        } else {
            let ws_rel = inherited.and_then(|entry| entry.path.as_deref())?;
            ws.root.join(ws_rel)
        };
        let ws_default = inherited.and_then(|entry| entry.default_features);
        let default_features = dep.default_features.or(ws_default).unwrap_or(true);
        let mut features = inherited.map(|entry| entry.features.clone()).unwrap_or_default();
        features.extend(dep.features.iter().cloned());

        return Some(ResolvedDep { dir, default_features, features });
    }

    let rel = dep.path.as_deref()?;

    Some(ResolvedDep {
        dir: crate_dir.join(rel),
        default_features: dep.default_features.unwrap_or(true),
        features: dep.features.clone(),
    })
}

#[allow(clippy::disallowed_methods, reason = "build script helper canonicalizes local dependency paths")]
pub fn canonicalize_or_normalize(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| normalize_path(path))
}

#[allow(clippy::disallowed_methods, reason = "build script walks watched crate src/ directories for source files")]
fn collect_source_tree(root: &Path, watched: &mut BTreeSet<PathBuf>) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        watched.insert(dir.clone());
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                watched.insert(path);
            }
        }
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            other => normalized.push(other),
        }
    }

    normalized
}

pub fn relative_path(base: &Path, target: &Path) -> Option<PathBuf> {
    let base_parts: Vec<Component<'_>> = base.components().collect();
    let target_parts: Vec<Component<'_>> = target.components().collect();
    if base_parts.first() != target_parts.first() {
        return None;
    }

    let mut common = 0_usize;
    while common < base_parts.len() && common < target_parts.len() && base_parts[common] == target_parts[common] {
        common += 1;
    }

    let mut rel = PathBuf::new();
    for _ in common..base_parts.len() {
        rel.push("..");
    }
    for part in &target_parts[common..] {
        rel.push(part.as_os_str());
    }
    if rel.as_os_str().is_empty() {
        rel.push(".");
    }

    Some(rel)
}

fn holds_for_wasm32(condition: &str) -> bool {
    let compact: String = condition.chars().filter(|ch| !ch.is_whitespace()).collect();

    !compact.contains("not(target_arch=\"wasm32\")")
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Section {
    Other,
    Features,
    Deps,
    DepSubtable(String),
    WorkspaceDeps,
    WorkspaceDepSubtable(String),
}

enum TomlValue {
    Str(String),
    Bool(bool),
    Array(Vec<Self>),
    InlineTable(Vec<(String, Self)>),
    Other,
}

struct Scanner<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Scanner<'a> {
    const fn new(source: &'a str) -> Self {
        Self { bytes: source.as_bytes(), pos: 0 }
    }

    const fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<u8> {
        self.bytes.get(self.pos + 1).copied()
    }

    fn skip_horizontal_ws(&mut self) {
        while let Some(byte) = self.peek() {
            if byte == b' ' || byte == b'\t' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn skip_ws_and_comments(&mut self) {
        while let Some(byte) = self.peek() {
            if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else if byte == b'#' {
                self.skip_to_eol();
            } else {
                break;
            }
        }
    }

    fn skip_to_eol(&mut self) {
        while let Some(byte) = self.peek() {
            self.pos += 1;
            if byte == b'\n' {
                break;
            }
        }
    }

    fn parse_key_segment(&mut self) -> Option<String> {
        self.skip_horizontal_ws();
        match self.peek()? {
            b'"' => self.parse_basic_string(),
            b'\'' => self.parse_literal_string(),
            _ => {
                let start = self.pos;
                while let Some(byte) = self.peek() {
                    if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                if self.pos == start {
                    return None;
                }
                str::from_utf8(&self.bytes[start..self.pos]).ok().map(str::to_owned)
            }
        }
    }

    fn parse_dotted_key(&mut self) -> Option<Vec<String>> {
        let first = self.parse_key_segment()?;
        let mut parts = vec![first];
        loop {
            self.skip_horizontal_ws();
            if self.peek() == Some(b'.') {
                self.pos += 1;
                let next = self.parse_key_segment()?;
                parts.push(next);
            } else {
                break;
            }
        }

        Some(parts)
    }

    fn parse_basic_string(&mut self) -> Option<String> {
        if self.bytes[self.pos..].starts_with(b"\"\"\"") {
            self.pos += 3;
            let start = self.pos;
            while self.pos < self.bytes.len() {
                if self.bytes[self.pos..].starts_with(b"\"\"\"") {
                    let out = String::from_utf8_lossy(&self.bytes[start..self.pos]).into_owned();
                    self.pos += 3;
                    return Some(out);
                }
                if self.bytes[self.pos] == b'\\' && self.pos + 1 < self.bytes.len() {
                    self.pos += 2;
                } else {
                    self.pos += 1;
                }
            }
            return None;
        }

        if self.peek() != Some(b'"') {
            return None;
        }
        self.pos += 1;
        let mut out = String::new();
        while let Some(byte) = self.peek() {
            self.pos += 1;
            match byte {
                b'"' => return Some(out),
                b'\\' => {
                    let escaped = self.peek()?;
                    self.pos += 1;
                    match escaped {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        other => out.push(char::from(other)),
                    }
                }
                other => out.push(char::from(other)),
            }
        }

        None
    }

    fn parse_literal_string(&mut self) -> Option<String> {
        if self.bytes[self.pos..].starts_with(b"'''") {
            self.pos += 3;
            let start = self.pos;
            while self.pos < self.bytes.len() {
                if self.bytes[self.pos..].starts_with(b"'''") {
                    let out = String::from_utf8_lossy(&self.bytes[start..self.pos]).into_owned();
                    self.pos += 3;
                    return Some(out);
                }
                self.pos += 1;
            }
            return None;
        }

        if self.peek() != Some(b'\'') {
            return None;
        }
        self.pos += 1;
        let start = self.pos;
        while let Some(byte) = self.peek() {
            if byte == b'\'' {
                let out = String::from_utf8_lossy(&self.bytes[start..self.pos]).into_owned();
                self.pos += 1;
                return Some(out);
            }
            self.pos += 1;
        }

        None
    }

    fn parse_value(&mut self) -> TomlValue {
        self.skip_horizontal_ws();
        let Some(byte) = self.peek() else {
            return TomlValue::Other;
        };
        match byte {
            b'"' => self.parse_basic_string().map_or(TomlValue::Other, TomlValue::Str),
            b'\'' => self.parse_literal_string().map_or(TomlValue::Other, TomlValue::Str),
            b'[' => self.parse_array(),
            b'{' => self.parse_inline_table(),
            _ => {
                let start = self.pos;
                while let Some(ch) = self.peek() {
                    if matches!(ch, b'\n' | b'\r' | b'#' | b',' | b'}' | b']' | b' ' | b'\t') {
                        break;
                    }
                    self.pos += 1;
                }
                match &self.bytes[start..self.pos] {
                    b"true" => TomlValue::Bool(true),
                    b"false" => TomlValue::Bool(false),
                    _ => TomlValue::Other,
                }
            }
        }
    }

    fn parse_array(&mut self) -> TomlValue {
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws_and_comments();
            match self.peek() {
                None => break,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                Some(b',') => {
                    self.pos += 1;
                }
                Some(_) => {
                    items.push(self.parse_value());
                    self.skip_ws_and_comments();
                    if self.peek() == Some(b',') {
                        self.pos += 1;
                    }
                }
            }
        }

        TomlValue::Array(items)
    }

    fn parse_inline_table(&mut self) -> TomlValue {
        self.pos += 1;
        let mut entries = Vec::new();
        loop {
            self.skip_ws_and_comments();
            match self.peek() {
                None => break,
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                Some(b',') => {
                    self.pos += 1;
                }
                Some(_) => {
                    let Some(keys) = self.parse_dotted_key() else {
                        self.skip_to_eol();
                        break;
                    };
                    self.skip_horizontal_ws();
                    if self.peek() != Some(b'=') {
                        self.skip_to_eol();
                        break;
                    }
                    self.pos += 1;
                    let value = self.parse_value();
                    if let Some(last) = keys.last() {
                        entries.push((last.clone(), value));
                    }
                    self.skip_ws_and_comments();
                    if self.peek() == Some(b',') {
                        self.pos += 1;
                    }
                }
            }
        }

        TomlValue::InlineTable(entries)
    }
}

fn classify_section(header: &[String], is_workspace: &mut bool) -> Section {
    if header.first().map(String::as_str) == Some("workspace") {
        *is_workspace = true;
    }

    match header.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["features"] => Section::Features,
        ["dependencies"] => Section::Deps,
        ["dependencies", dep] => Section::DepSubtable((*dep).to_owned()),
        ["workspace", "dependencies"] => Section::WorkspaceDeps,
        ["workspace", "dependencies", dep] => Section::WorkspaceDepSubtable((*dep).to_owned()),
        ["target", cfg, "dependencies"] if holds_for_wasm32(cfg) => Section::Deps,
        ["target", cfg, "dependencies", dep] if holds_for_wasm32(cfg) => Section::DepSubtable((*dep).to_owned()),
        _ => Section::Other,
    }
}

fn apply_dep_field(dep: &mut RawDep, field: &str, value: TomlValue) {
    match (field, value) {
        ("path", TomlValue::Str(path)) => dep.path = Some(path),
        ("package", TomlValue::Str(package)) => dep.package = Some(package),
        ("workspace", TomlValue::Bool(workspace)) => dep.workspace = workspace,
        ("optional", TomlValue::Bool(optional)) => dep.optional = optional,
        ("default-features" | "default_features", TomlValue::Bool(flag)) => dep.default_features = Some(flag),
        ("features", TomlValue::Array(items)) => {
            for item in items {
                if let TomlValue::Str(feature) = item {
                    dep.features.push(feature);
                }
            }
        }
        _ => {}
    }
}

fn apply_dep_value(dep: &mut RawDep, value: TomlValue) {
    if let TomlValue::InlineTable(entries) = value {
        for (field, field_value) in entries {
            apply_dep_field(dep, &field, field_value);
        }
    }
}

fn parse_manifest(source: &str) -> ParsedManifest {
    let mut manifest = ParsedManifest::default();
    let mut scanner = Scanner::new(source);
    let mut section = Section::Other;

    while !scanner.is_eof() {
        scanner.skip_ws_and_comments();
        let Some(byte) = scanner.peek() else {
            break;
        };

        if byte == b'[' {
            if scanner.peek_next() == Some(b'[') {
                scanner.pos += 2;
                let _ = scanner.parse_dotted_key();
                scanner.skip_to_eol();
                section = Section::Other;
                continue;
            }
            scanner.pos += 1;
            if let Some(header) = scanner.parse_dotted_key() {
                section = classify_section(&header, &mut manifest.is_workspace);
                if let Section::DepSubtable(ref key) = section {
                    manifest.deps.push(RawDep::new(key.clone()));
                } else if let Section::WorkspaceDepSubtable(ref key) = section {
                    manifest.workspace_deps.entry(key.clone()).or_insert_with(|| RawDep::new(key.clone()));
                }
            } else {
                section = Section::Other;
            }
            scanner.skip_to_eol();
            continue;
        }

        let Some(keys) = scanner.parse_dotted_key() else {
            scanner.skip_to_eol();
            continue;
        };
        scanner.skip_horizontal_ws();
        if scanner.peek() != Some(b'=') {
            scanner.skip_to_eol();
            continue;
        }
        scanner.pos += 1;
        let value = scanner.parse_value();

        match &section {
            Section::Features => {
                if keys.len() == 1 {
                    if let TomlValue::Array(items) = value {
                        let list = items
                            .into_iter()
                            .filter_map(|item| match item {
                                TomlValue::Str(text) => Some(text),
                                _ => None,
                            })
                            .collect();
                        manifest.features.insert(keys[0].clone(), list);
                    }
                }
            }
            Section::Deps => {
                if keys.len() == 1 {
                    let mut dep = RawDep::new(keys[0].clone());
                    apply_dep_value(&mut dep, value);
                    manifest.deps.push(dep);
                } else if keys.len() == 2 {
                    if let Some(existing) = manifest.deps.iter_mut().find(|dep| dep.key == keys[0]) {
                        apply_dep_field(existing, &keys[1], value);
                    } else {
                        let mut dep = RawDep::new(keys[0].clone());
                        apply_dep_field(&mut dep, &keys[1], value);
                        manifest.deps.push(dep);
                    }
                }
            }
            Section::DepSubtable(key) => {
                if keys.len() == 1 {
                    if let Some(dep) = manifest.deps.iter_mut().rev().find(|dep| dep.key == *key) {
                        apply_dep_field(dep, &keys[0], value);
                    }
                }
            }
            Section::WorkspaceDeps => {
                if keys.len() == 1 {
                    let entry =
                        manifest.workspace_deps.entry(keys[0].clone()).or_insert_with(|| RawDep::new(keys[0].clone()));
                    apply_dep_value(entry, value);
                } else if keys.len() == 2 {
                    let entry =
                        manifest.workspace_deps.entry(keys[0].clone()).or_insert_with(|| RawDep::new(keys[0].clone()));
                    apply_dep_field(entry, &keys[1], value);
                }
            }
            Section::WorkspaceDepSubtable(key) => {
                if keys.len() == 1 {
                    let entry = manifest.workspace_deps.entry(key.clone()).or_insert_with(|| RawDep::new(key.clone()));
                    apply_dep_field(entry, &keys[0], value);
                }
            }
            Section::Other => {}
        }
    }

    manifest
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;
    use std::process;
    use std::sync::atomic::{AtomicU64, Ordering};

    static FIXTURE_COUNTER: AtomicU64 = AtomicU64::new(1);

    struct TempWorkspace(PathBuf);

    impl TempWorkspace {
        #[allow(clippy::disallowed_methods, reason = "unit test fixture creates an isolated temp directory")]
        fn new(label: &str) -> Self {
            let id = FIXTURE_COUNTER.fetch_add(1, Ordering::Relaxed);
            let dir = env::temp_dir().join(format!("aethereal-guest-build-{label}-{}-{id}", process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp workspace dir");

            Self(dir)
        }

        #[allow(clippy::disallowed_methods, reason = "unit test fixture writes synthetic Cargo.toml and src files")]
        fn write(&self, rel: &str, contents: &str) {
            let path = self.0.join(rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create fixture parent dir");
            }
            fs::write(path, contents).expect("write fixture file");
        }

        fn path(&self, rel: &str) -> PathBuf {
            canonicalize_or_normalize(&self.0.join(rel))
        }
    }

    impl Drop for TempWorkspace {
        #[allow(clippy::disallowed_methods, reason = "unit test fixture removes its isolated temp directory")]
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn walks_transitive_path_deps_workspace_inheritance_and_skips_inactive_host_deps() {
        // Catches missed transitive deps, ignored workspace = true path entries, leaking disabled host-only optional
        // deps into guest watch sets, or broken wasm32 target filtering.
        let ws = TempWorkspace::new("transitive");
        ws.write(
            "Cargo.toml",
            r#"
[workspace]
members = ["crates/guest", "crates/mid", "crates/leaf", "crates/ws_dep", "crates/host_only", "crates/wasm_dep"]

[workspace.dependencies]
ws_dep = { path = "crates/ws_dep" }
"#,
        );
        ws.write(
            "crates/guest/Cargo.toml",
            r#"
[package]
name = "guest"
version = "0.1.0"

[dependencies]
mid = { path = "../mid", default-features = false, features = ["lite"] }
ws_dep = { workspace = true }

[dev-dependencies]
host_only = { path = "../host_only" }
"#,
        );
        ws.write("crates/guest/src/lib.rs", "");

        ws.write(
            "crates/mid/Cargo.toml",
            r#"
[package]
name = "mid"
version = "0.1.0"

[features]
default = ["host"]
host = [
    "dep:host_only",
]
lite = ["dep:leaf"]

[dependencies]
leaf = { path = "../leaf", optional = true }
host_only = { path = "../host_only", optional = true }

[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
host_only = { path = "../host_only" }

[target.'cfg(target_arch = "wasm32")'.dependencies]
wasm_dep = { path = "../wasm_dep" }
"#,
        );
        ws.write("crates/mid/src/lib.rs", "");
        ws.write("crates/leaf/Cargo.toml", "[package]\nname = \"leaf\"\nversion = \"0.1.0\"\n");
        ws.write("crates/leaf/src/lib.rs", "");
        ws.write("crates/ws_dep/Cargo.toml", "[package]\nname = \"ws_dep\"\nversion = \"0.1.0\"\n");
        ws.write("crates/ws_dep/src/lib.rs", "");
        ws.write("crates/host_only/Cargo.toml", "[package]\nname = \"host_only\"\nversion = \"0.1.0\"\n");
        ws.write("crates/host_only/src/lib.rs", "");
        ws.write("crates/wasm_dep/Cargo.toml", "[package]\nname = \"wasm_dep\"\nversion = \"0.1.0\"\n");
        ws.write("crates/wasm_dep/src/lib.rs", "");

        let watched = collect_transitive_watch_paths(&ws.0.join("crates/guest"));

        assert!(watched.contains(&ws.path("Cargo.toml")), "workspace manifest must be watched: {watched:?}");
        assert!(watched.contains(&ws.path("crates/guest/Cargo.toml")));
        assert!(watched.contains(&ws.path("crates/guest/src")));
        assert!(watched.contains(&ws.path("crates/mid/Cargo.toml")));
        assert!(watched.contains(&ws.path("crates/mid/src")));
        assert!(watched.contains(&ws.path("crates/leaf/Cargo.toml")));
        assert!(watched.contains(&ws.path("crates/leaf/src")));
        assert!(watched.contains(&ws.path("crates/ws_dep/Cargo.toml")));
        assert!(watched.contains(&ws.path("crates/ws_dep/src")));
        assert!(watched.contains(&ws.path("crates/wasm_dep/Cargo.toml")));
        assert!(watched.contains(&ws.path("crates/wasm_dep/src")));
        assert!(
            !watched.contains(&ws.path("crates/host_only/src")),
            "disabled host-only dep must not be watched: {watched:?}"
        );
    }

    #[test]
    fn handles_subtables_weak_dep_features_and_cycles_without_looping() {
        // Catches infinite loops on cyclic manifests or missed weak `dep?/feat` activation when a dep is later enabled.
        let ws = TempWorkspace::new("cycles");
        ws.write(
            "a/Cargo.toml",
            r#"
[package]
name = "a"
version = "0.1.0"

[features]
default = ["weak_pass", "enable_b"]
weak_pass = ["b?/extra"]
enable_b = ["dep:b"]

[dependencies.b]
path = "../b"
optional = true
default-features = false
"#,
        );
        ws.write("a/src/lib.rs", "");
        ws.write(
            "b/Cargo.toml",
            r#"
[package]
name = "b"
version = "0.1.0"

[features]
extra = ["dep:c"]

[dependencies]
a = { path = "../a", default-features = false }
c = { path = "../c", optional = true }
"#,
        );
        ws.write("b/src/lib.rs", "");
        ws.write("c/Cargo.toml", "[package]\nname = \"c\"\nversion = \"0.1.0\"\n");
        ws.write("c/src/lib.rs", "");

        let watched = collect_transitive_watch_paths(&ws.0.join("a"));

        assert!(watched.contains(&ws.path("a/src")));
        assert!(watched.contains(&ws.path("b/src")));
        assert!(watched.contains(&ws.path("c/src")), "weak feature b?/extra must enable c: {watched:?}");
    }

    #[test]
    fn watches_individual_nested_source_files_so_in_place_abi_edits_trigger_rebuild() {
        // Catches directory-only rerun-if-changed directives missing in-place edits to nested ABI files like records.rs.
        let ws = TempWorkspace::new("nested-files");
        ws.write(
            "crates/guest/Cargo.toml",
            r#"
[package]
name = "guest"
version = "0.1.0"

[dependencies]
aethereal-actor = { path = "../aethereal-actor", features = ["guest"] }
"#,
        );
        ws.write("crates/guest/src/lib.rs", "");
        ws.write(
            "crates/aethereal-actor/Cargo.toml",
            r#"
[package]
name = "aethereal-actor"
version = "0.1.0"

[features]
guest = []
"#,
        );
        ws.write("crates/aethereal-actor/src/lib.rs", "");
        ws.write("crates/aethereal-actor/src/records.rs", "");
        ws.write("crates/aethereal-actor/src/turn/mod.rs", "");

        let watched = collect_transitive_watch_paths(&ws.0.join("crates/guest"));

        assert!(watched.contains(&ws.path("crates/aethereal-actor/src")));
        assert!(watched.contains(&ws.path("crates/aethereal-actor/src/records.rs")));
        assert!(watched.contains(&ws.path("crates/aethereal-actor/src/turn/mod.rs")));
    }

    #[test]
    fn watches_transitive_build_rs_files_when_present() {
        // Catches edits to a transitive local dependency's `build.rs` failing to invalidate Cargo or the wasm cache.
        let ws = TempWorkspace::new("transitive-build-rs");
        ws.write(
            "crates/guest/Cargo.toml",
            r#"
[package]
name = "guest"
version = "0.1.0"

[dependencies]
with_build = { path = "../with_build" }
without_build = { path = "../without_build" }
"#,
        );
        ws.write("crates/guest/build.rs", "fn main() {}\n");
        ws.write("crates/guest/src/lib.rs", "");
        ws.write("crates/with_build/Cargo.toml", "[package]\nname = \"with_build\"\nversion = \"0.1.0\"\n");
        ws.write("crates/with_build/build.rs", "fn main() {}\n");
        ws.write("crates/with_build/src/lib.rs", "");
        ws.write("crates/without_build/Cargo.toml", "[package]\nname = \"without_build\"\nversion = \"0.1.0\"\n");
        ws.write("crates/without_build/src/lib.rs", "");

        let watched = collect_transitive_watch_paths(&ws.0.join("crates/guest"));

        assert!(watched.contains(&ws.path("crates/guest/build.rs")));
        assert!(watched.contains(&ws.path("crates/with_build/build.rs")));
        assert!(!watched.contains(&ws.path("crates/without_build/build.rs")));
    }
}

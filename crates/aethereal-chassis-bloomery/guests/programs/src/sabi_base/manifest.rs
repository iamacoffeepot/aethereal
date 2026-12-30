//! The few fields of a `Cargo.toml` that say what a crate is and which crates of the repository its guest build takes.
//!
//! It reads the TOML this workspace's manifests are written in, an entry to a line or a bracketed value over several,
//! rather than all of TOML: the bundle links no TOML parser, and `cargo` has already refused a manifest that is none.
//! A dependency written as a `[dependencies.<name>]` table of its own is not read.

use aethereal_data::Str;
use alloc::string::String;
use alloc::vec::Vec;

/// What a crate's manifest says of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    /// The package's name.
    pub name: Str,
    /// The package's description, empty when it has none.
    pub description: Str,
    /// Whether the crate is a procedural macro, which is built for the host and never linked into a guest.
    pub is_proc_macro: bool,
    /// Each path dependency its wasm32 build always takes, in the manifest's order.
    pub dependencies: Vec<PathDependency>,
}

/// A dependency on a crate of the repository, as a manifest declares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathDependency {
    /// The name the crate is depended on by.
    pub name: Str,
    /// The crate's directory, relative to the manifest's own.
    pub path: Str,
    /// Whether the crate's default features are on.
    pub default_features: bool,
    /// The features turned on besides.
    pub features: Vec<Str>,
}

/// The table of a manifest an entry stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Package,
    Library,
    Dependencies,
    Other,
}

/// Where a scan of TOML text stands: outside a string, in one, or just past a basic string's backslash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quoting {
    Bare,
    Basic,
    Escaped,
    Literal,
}

impl Manifest {
    /// Reads `text`, passing over every entry it has no use for.
    pub fn parse(text: &str) -> Self {
        let mut manifest = Self::default();
        let mut section = Section::Other;
        let mut entry = String::new();
        for line in text.lines() {
            let line = without_comment(line).trim();

            if entry.is_empty() && line.starts_with('[') {
                section = Section::of(line);
                continue;
            }

            entry.push_str(line);
            if is_closed(&entry) {
                manifest.keep(section, &entry);
                entry.clear();
            }
        }

        manifest
    }

    /// Keeps what the `key = value` entry `entry` of `section` says, when it is one of the fields read.
    fn keep(&mut self, section: Section, entry: &str) {
        let Some((key, value)) = key_value(entry) else {
            return;
        };

        match (section, key) {
            (Section::Package, "name") => self.name = Str::copy_str(unquoted(value)),
            (Section::Package, "description") => self.description = Str::copy_str(unquoted(value)),
            (Section::Library, "proc-macro") => self.is_proc_macro = value == "true",
            (Section::Dependencies, name) => self.dependencies.extend(PathDependency::parse(name, value)),
            _ => {}
        }
    }
}

impl PathDependency {
    /// The dependency `name` declared as `value`: none when it is optional, or names no path.
    fn parse(name: &str, value: &str) -> Option<Self> {
        if !value.starts_with('{') {
            return None;
        }

        let mut path = None;
        let mut default_features = true;
        let mut features = Vec::new();
        for (key, value) in items(value).into_iter().filter_map(key_value) {
            match key {
                "path" => path = Some(Str::copy_str(unquoted(value))),
                "default-features" => default_features = value == "true",
                "features" => features = items(value).into_iter().map(unquoted).map(Str::copy_str).collect(),
                "optional" if value == "true" => return None,
                _ => {}
            }
        }

        path.map(|path| Self { name: Str::copy_str(name), path, default_features, features })
    }
}

impl Section {
    /// The table the header line `header` opens. Of the `[target.…]` tables, only wasm32's own is a guest's.
    fn of(header: &str) -> Self {
        match header {
            "[package]" => Self::Package,
            "[lib]" => Self::Library,
            "[dependencies]" | "[target.'cfg(target_arch = \"wasm32\")'.dependencies]" => Self::Dependencies,
            _ => Self::Other,
        }
    }
}

/// The characters of `text` that stand outside its quoted strings, each with its byte index.
fn bare_chars(text: &str) -> impl Iterator<Item = (usize, char)> {
    let mut quoting = Quoting::Bare;
    text.char_indices().filter(move |(_, character)| {
        let was = quoting;
        quoting = match (was, character) {
            (Quoting::Bare, '"') | (Quoting::Escaped, _) => Quoting::Basic,
            (Quoting::Bare, '\'') => Quoting::Literal,
            (Quoting::Basic, '\\') => Quoting::Escaped,
            (Quoting::Basic, '"') | (Quoting::Literal, '\'') => Quoting::Bare,
            _ => was,
        };

        was == Quoting::Bare && quoting == Quoting::Bare
    })
}

/// `line` up to its comment.
fn without_comment(line: &str) -> &str {
    let comment = bare_chars(line).find(|(_, character)| *character == '#');

    comment.map_or(line, |(at, _)| &line[..at])
}

/// Whether every bracket `entry` opens is closed, so its value goes on no further.
fn is_closed(entry: &str) -> bool {
    let opened = bare_chars(entry).filter(|(_, character)| matches!(character, '[' | '{')).count();
    let closed = bare_chars(entry).filter(|(_, character)| matches!(character, ']' | '}')).count();

    opened <= closed
}

/// The key and the value of the entry `entry`.
fn key_value(entry: &str) -> Option<(&str, &str)> {
    entry.split_once('=').map(|(key, value)| (key.trim(), value.trim()))
}

/// The items of the array or inline table `value`, split at the commas that stand in no bracket within it.
fn items(value: &str) -> Vec<&str> {
    let mut within = value.chars();
    within.next();
    within.next_back();
    let inner = within.as_str();

    let mut found = Vec::new();
    let mut depth = 0_usize;
    let mut start = 0;
    for (at, character) in bare_chars(inner) {
        match character {
            '[' | '{' => depth += 1,
            ']' | '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                found.push(inner[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
    }
    found.push(inner[start..].trim());
    found.retain(|item| !item.is_empty());

    found
}

/// The text of the string `value`, without its quotes, any escape in it as written.
fn unquoted(value: &str) -> &str {
    value.trim_matches(['"', '\''])
}

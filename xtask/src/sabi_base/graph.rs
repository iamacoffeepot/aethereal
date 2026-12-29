//! Sabi's `sabi.build_graph.v1`, as `cargo xtask graph` writes it: patched to build the libraries of a base layer, and
//! read for what packing them needs.

use crate::failure::Failure;
use sabi_contracts::Digest;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// A graph patched to build a base layer, and what the patch changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patched {
    /// The graph.
    pub graph: Value,
    /// The id of each crate dropped as a root: one no other crate depends on.
    pub dropped: Vec<String>,
    /// The id of each crate that was a `cdylib` as well as a library, built now as the library alone.
    pub stripped: Vec<String>,
}

/// `graph` patched to build only the libraries its roots depend on: each root, a crate no other crate depends on such as
/// the module the graph was made for, is dropped, and a library a dependency declares as a `cdylib` too has that type
/// stripped, so Sabi packs it as a library rather than linking it as a module.
///
/// # Errors
///
/// Why the graph cannot be patched: it holds no `crates` array, a crate has no `id`, a dependency is only a `cdylib`,
/// or nothing is left once the roots are dropped.
pub fn patch(mut graph: Value) -> Result<Patched, Failure> {
    let crates = graph
        .get_mut("crates")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| Failure::new("the build graph holds no `crates` array"))?;
    let mut used = BTreeSet::new();
    for krate in crates.iter() {
        for dep in krate.get("deps").and_then(Value::as_array).into_iter().flatten() {
            used.insert(text(dep, "id")?.to_owned());
        }
    }

    let mut dropped = Vec::new();
    let mut kept = Vec::with_capacity(crates.len());
    for krate in crates.drain(..) {
        let id = text(&krate, "id")?.to_owned();
        if used.contains(&id) {
            kept.push(krate);
        } else {
            dropped.push(id);
        }
    }
    if kept.is_empty() {
        return Err(Failure::new("the build graph holds no library once its roots are dropped"));
    }

    let mut stripped = Vec::new();
    for krate in &mut kept {
        let id = text(krate, "id")?.to_owned();
        let Some(flags) = krate.get_mut("flags").and_then(Value::as_array_mut) else {
            continue;
        };
        let types: Vec<usize> = (0..flags.len().saturating_sub(1)).filter(|&at| flags[at] == "--crate-type").collect();
        let cdylib = types.iter().copied().find(|&at| flags[at + 1] == "cdylib");
        let Some(at) = cdylib else {
            continue;
        };

        if types.len() == 1 {
            return Err(Failure::new(format_args!("refused crate={id}: a dependency built only as a cdylib")));
        }
        flags.drain(at..at + 2);
        stripped.push(id);
    }
    *crates = kept;

    Ok(Patched { graph, dropped, stripped })
}

/// One crate of a graph, as packing reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphCrate {
    /// Its id in the graph.
    pub id: String,
    /// The name rustc gives it.
    pub crate_name: String,
    /// The directory holding the crate's sources, when the graph records one.
    pub source_dir: Option<PathBuf>,
    /// The id of each crate of the graph it depends on directly.
    pub deps: Vec<String>,
}

/// One procedural macro of a graph, as Sabi's `graph` built it: its metadata, written by the host's rustc, and its
/// program, in the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphMacro {
    /// The name rustc gives it.
    pub crate_name: String,
    /// The file of its metadata.
    pub metadata_path: PathBuf,
    /// The framed `Module` of its program.
    pub program: Digest,
}

/// What packing reads of a graph: the sysroot's set when it names one, its crates, and its procedural macros.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Described {
    /// The `LibrarySet` of the sysroot it was built against, when it names one.
    pub sysroot: Option<Digest>,
    /// Each crate.
    pub crates: Vec<GraphCrate>,
    /// Each procedural macro.
    pub proc_macros: Vec<GraphMacro>,
}

/// What packing reads of `graph`, its relative paths read from `base_dir`, as Sabi's pipe reads them.
///
/// # Errors
///
/// A field it needs missing or of another type, or a digest that is not 64 hexadecimal digits.
pub fn describe(graph: &Value, base_dir: &Path) -> Result<Described, Failure> {
    let sysroot = match graph.get("sysroot_libraries").and_then(Value::as_str) {
        Some(hex) => Some(digest(hex)?),
        None => None,
    };
    let mut crates = Vec::new();
    for krate in list(graph, "crates")? {
        let deps = krate.get("deps").and_then(Value::as_array).into_iter().flatten();
        let deps = deps.map(|dep| text(dep, "id").map(str::to_owned)).collect::<Result<_, _>>()?;
        let source_dir = krate.get("source_dir").and_then(Value::as_str).map(|dir| base_dir.join(Path::new(dir)));
        crates.push(GraphCrate {
            id: text(krate, "id")?.to_owned(),
            crate_name: text(krate, "crate_name")?.to_owned(),
            source_dir,
            deps,
        });
    }
    let mut proc_macros = Vec::new();
    for found in graph.get("proc_macros").and_then(Value::as_array).into_iter().flatten() {
        let metadata_path = Path::new(text(found, "metadata_path")?);
        proc_macros.push(GraphMacro {
            crate_name: text(found, "crate_name")?.to_owned(),
            metadata_path: base_dir.join(metadata_path),
            program: digest(text(found, "program_digest")?)?,
        });
    }

    Ok(Described { sysroot, crates, proc_macros })
}

/// The digest the 64 hexadecimal digits `hex` write.
pub fn digest(hex: &str) -> Result<Digest, Failure> {
    Digest::from_hex(hex).ok_or_else(|| Failure::new(format_args!("refused digest={hex}: not 64 hexadecimal digits")))
}

/// The array field `field` of `value`.
fn list<'a>(value: &'a Value, field: &str) -> Result<&'a Vec<Value>, Failure> {
    value
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| Failure::new(format_args!("the build graph holds no `{field}` array")))
}

/// The text field `field` of `value`.
fn text<'a>(value: &'a Value, field: &str) -> Result<&'a str, Failure> {
    value
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| Failure::new(format_args!("the build graph holds an entry of no `{field}`")))
}

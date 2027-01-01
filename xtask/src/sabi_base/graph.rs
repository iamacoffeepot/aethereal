//! Sabi's `sabi.build_graph.v1`, as `cargo xtask graph` writes it: patched to build the libraries of a base layer, and
//! read for what packing them and building their incremental self-repack recipe needs.

use crate::failure::Failure;
use sabi_contracts::Digest;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::mem;
use std::path::{Path, PathBuf};

/// A graph patched to build a base layer, and what the patch changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Patched {
    /// The graph.
    pub graph: Value,
    /// The id of each crate dropped: the roots, which no other crate depends on, then the crate left out.
    pub dropped: Vec<String>,
    /// The id of each crate that was a `cdylib` as well as a library, built now as the library alone.
    pub stripped: Vec<String>,
}

/// `graph` patched to build only the libraries its roots depend on: each root, a crate no other crate depends on such as
/// the seed the graph was made for, is dropped, then the crate rustc names `left_out`, which only a root may depend on.
/// A library a dependency declares as a `cdylib` too has that type stripped, so Sabi packs it as a library rather than
/// linking it as a module.
///
/// # Errors
///
/// Why the graph cannot be patched: it holds no `crates` array, a crate has no `id`, a dependency is only a `cdylib`,
/// `left_out` is not in it or a library of it depends on that, or nothing is left once those are dropped.
pub fn patch(mut graph: Value, left_out: &str) -> Result<Patched, Failure> {
    let crates = graph
        .get_mut("crates")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| Failure::new("the build graph holds no `crates` array"))?;
    let (mut kept, mut dropped) = without_roots(mem::take(crates))?;
    let left = kept.iter().position(|krate| krate.get("crate_name").and_then(Value::as_str) == Some(left_out));
    let Some(left) = left else {
        return Err(Failure::new(format_args!("refused crate={left_out}: the build graph holds no such library")));
    };
    let id = text(&kept.remove(left), "id")?.to_owned();
    if depended_on(&kept)?.contains(&id) {
        return Err(Failure::new(format_args!("refused crate={left_out}: a packed library depends on it")));
    }
    dropped.push(id);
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

/// `crates` with those no other depends on taken out, and the id of each taken.
fn without_roots(crates: Vec<Value>) -> Result<(Vec<Value>, Vec<String>), Failure> {
    let used = depended_on(&crates)?;
    let mut dropped = Vec::new();
    let mut kept = Vec::with_capacity(crates.len());
    for krate in crates {
        let id = text(&krate, "id")?.to_owned();
        if used.contains(&id) {
            kept.push(krate);
        } else {
            dropped.push(id);
        }
    }

    Ok((kept, dropped))
}

/// The id of each crate that one of `crates` depends on.
fn depended_on(crates: &[Value]) -> Result<BTreeSet<String>, Failure> {
    let deps = crates.iter().filter_map(|krate| krate.get("deps").and_then(Value::as_array)).flatten();

    deps.map(|dep| text(dep, "id").map(str::to_owned)).collect()
}

/// One direct library dependency edge in a Sabi build graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphDep {
    /// The extern name rustc binds the dependency under.
    pub extern_name: String,
    /// The dependency crate's graph id.
    pub id: String,
}

/// One direct procedural-macro dependency edge in a Sabi build graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphProcMacroDep {
    /// The extern name rustc binds the procedural macro under.
    pub extern_name: String,
    /// The procedural macro's id in `proc_macros`.
    pub proc_macro_id: String,
}

/// One crate of a graph, as packing and repack-recipe generation read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphCrate {
    /// Its id in the graph.
    pub id: String,
    /// The name rustc gives it.
    pub crate_name: String,
    /// Crate root relative to the crate directory (defaults to `"src/lib.rs"`).
    pub root: String,
    /// The directory holding the crate's sources, when the graph records one.
    pub source_dir: Option<PathBuf>,
    /// Rustc flags recorded by the build graph.
    pub flags: Vec<String>,
    /// Environment variables recorded by the build graph.
    pub env: BTreeMap<String, String>,
    /// Direct library dependencies in the graph.
    pub deps: Vec<GraphDep>,
    /// Direct procedural-macro dependencies in the graph.
    pub proc_macro_deps: Vec<GraphProcMacroDep>,
}

/// One procedural macro of a graph, as Sabi's `graph` built it: its metadata, written by the host's rustc, and its
/// program, in the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphMacro {
    /// Its id in the graph (defaults to `crate_name` when absent).
    pub id: String,
    /// The name rustc gives it.
    pub crate_name: String,
    /// The file of its metadata.
    pub metadata_path: PathBuf,
    /// The framed `Module` of its program.
    pub program: Digest,
}

/// What packing reads of a graph: its target triple, sysroot set, crates, and procedural macros.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Described {
    /// Target triple recorded in the graph, when present.
    pub target: Option<String>,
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
    let target = graph.get("target").and_then(Value::as_str).map(str::to_owned);
    let sysroot = match graph.get("sysroot_libraries").and_then(Value::as_str) {
        Some(hex) => Some(digest(hex)?),
        None => None,
    };
    let mut crates = Vec::new();
    for krate in list(graph, "crates")? {
        let mut deps = Vec::new();
        for dep in krate.get("deps").and_then(Value::as_array).into_iter().flatten() {
            let id = text(dep, "id")?.to_owned();
            let extern_name = dep.get("extern_name").and_then(Value::as_str).map_or_else(|| id.clone(), str::to_owned);
            deps.push(GraphDep { extern_name, id });
        }
        let mut proc_macro_deps = Vec::new();
        for dep in krate.get("proc_macro_deps").and_then(Value::as_array).into_iter().flatten() {
            let proc_macro_id = text(dep, "proc_macro_id")?.to_owned();
            let extern_name =
                dep.get("extern_name").and_then(Value::as_str).map_or_else(|| proc_macro_id.clone(), str::to_owned);
            proc_macro_deps.push(GraphProcMacroDep { extern_name, proc_macro_id });
        }
        let flags = krate
            .get("flags")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let mut env = BTreeMap::new();
        if let Some(env_map) = krate.get("env").and_then(Value::as_object) {
            for (key, value) in env_map {
                if let Some(val) = value.as_str() {
                    env.insert(key.clone(), val.to_owned());
                }
            }
        }
        let root = krate.get("root").and_then(Value::as_str).unwrap_or("src/lib.rs").to_owned();
        let source_dir = krate.get("source_dir").and_then(Value::as_str).map(|dir| base_dir.join(Path::new(dir)));
        crates.push(GraphCrate {
            id: text(krate, "id")?.to_owned(),
            crate_name: text(krate, "crate_name")?.to_owned(),
            root,
            source_dir,
            flags,
            env,
            deps,
            proc_macro_deps,
        });
    }
    let mut proc_macros = Vec::new();
    for found in graph.get("proc_macros").and_then(Value::as_array).into_iter().flatten() {
        let crate_name = text(found, "crate_name")?.to_owned();
        let id = found.get("id").and_then(Value::as_str).map_or_else(|| crate_name.clone(), str::to_owned);
        let metadata_path = Path::new(text(found, "metadata_path")?);
        proc_macros.push(GraphMacro {
            id,
            crate_name,
            metadata_path: base_dir.join(metadata_path),
            program: digest(text(found, "program_digest")?)?,
        });
    }

    Ok(Described { target, sysroot, crates, proc_macros })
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

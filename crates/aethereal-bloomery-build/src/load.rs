//! What a build request names, gathered from the journal's artifacts: its toolchain, base layer, and graph, and each
//! crate's source files from its tree. Pure: it reads only what it is handed, and names what it still needs.

use crate::plan::{Inputs, Programs};
use crate::{BaseLayer, BuildGraph, BuildRequested, SabiToolchain, unpack};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_tree::{Node, Tree, TreePath};
use aethereal_data::{Digest, Kind, KindId, Plain, Str, text};
use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// An artifact as the journal answered it: its kind, and its plain bytes.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.artifact")]
pub struct Artifact {
    /// The id of its kind, the layout its payload is written in.
    pub kind_id: KindId,
    /// Its plain bytes.
    pub payload: Vec<u8>,
}

/// A request's inputs, every one read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    /// The plan's inputs.
    pub inputs: Inputs,
    /// The raw `.wasm` of `analyse`, `emit`, and `link`.
    pub modules: [Vec<u8>; 3],
}

/// Each file of a crate's sources, by its path beneath the crate's root, with its bytes.
type Files = Vec<(Str, Vec<u8>)>;

/// What a request comes to with what has been read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gathered {
    /// These artifacts must be read first, by their journal digests.
    Need(BTreeSet<Digest>),
    /// Everything is read.
    Ready(Box<Ready>),
}

/// Gathers what `request` names from `read`, every artifact read so far by its journal digest.
///
/// # Errors
///
/// Why the request cannot be built: an artifact of another kind than it names or that does not read, a graph that
/// cannot be built, or a crate's source root that is not a directory, or holds a symbolic link.
pub fn gather(request: &BuildRequested, read: &BTreeMap<Digest, Artifact>) -> Result<Gathered, Str> {
    let mut need = BTreeSet::new();
    let toolchain = artifact::<SabiToolchain>(request.toolchain.digest(), read, &mut need)?;
    let base = artifact::<BaseLayer>(request.base.digest(), read, &mut need)?;
    let graph = artifact::<BuildGraph>(request.graph.digest(), read, &mut need)?;
    let (Some(toolchain), Some(base), Some(graph)) = (toolchain, base, graph) else {
        return Ok(Gathered::Need(need));
    };
    if graph.target != request.target {
        return Err(text!("the request builds `{}`, and its graph `{}`", request.target, graph.target));
    }
    let order = graph.validate().map_err(|error| error.detail())?;

    let mut modules = Vec::new();
    for module in [toolchain.analyse, toolchain.emit, toolchain.link] {
        modules.push(artifact::<Blob>(module.digest(), read, &mut need)?.map(|Blob(wasm)| wasm));
    }
    let mut sources = Vec::new();
    for &index in order.indexes() {
        let node = &graph.crates[index];
        let files = files_under(request.tree, node.source_root.as_ref(), read, &mut need)
            .map_err(|detail| text!("the sources of `{}`: {detail}", node.name))?;
        sources.push(files);
    }
    if !need.is_empty() {
        return Ok(Gathered::Need(need));
    }

    let modules: Vec<Vec<u8>> = modules.into_iter().flatten().collect();
    let Ok([analyse, emit, link]) = <[Vec<u8>; 3]>::try_from(modules) else {
        return Ok(Gathered::Need(need));
    };
    let programs = Programs { analyse: Digest::of(&analyse), emit: Digest::of(&emit), link: Digest::of(&link) };
    let sources = sources.into_iter().flatten().collect();
    let inputs = Inputs { graph, order, base, sources, programs };

    Ok(Gathered::Ready(Box::new(Ready { inputs, modules: [analyse, emit, link] })))
}

/// The artifact `digest` as a `K`, when it is read: none, and its digest added to `need`, when it is not.
fn artifact<K: Kind + Plain>(
    digest: Digest,
    read: &BTreeMap<Digest, Artifact>,
    need: &mut BTreeSet<Digest>,
) -> Result<Option<K>, Str> {
    let Some(artifact) = read.get(&digest) else {
        need.insert(digest);
        return Ok(None);
    };
    if artifact.kind_id != KindId::of::<K>() {
        return Err(text!("the artifact {digest} is no {}", K::NAME));
    }

    unpack::<K>(&artifact.payload).map(Some).map_err(|error| text!("the {} {digest} does not read: {error}", K::NAME))
}

/// Every file beneath `root` in `tree`, by its path from there, with its bytes, in the order of their paths: none,
/// with what must be read added to `need`, while any tree or file on the way is not read.
fn files_under(
    tree: Ref<Tree>,
    root: Option<&TreePath>,
    read: &BTreeMap<Digest, Artifact>,
    need: &mut BTreeSet<Digest>,
) -> Result<Option<Files>, Str> {
    let mut at = tree;
    for name in root.into_iter().flat_map(TreePath::segments) {
        let Some(directory) = artifact::<Tree>(at.digest(), read, need)? else {
            return Ok(None);
        };
        let Some(Node::Directory(below)) = directory.get(name) else {
            return Err(text!("`{name}` is no directory of the tree"));
        };
        at = *below;
    }

    let mut files: Vec<(String, Ref<Blob>)> = Vec::new();
    let mut stack = vec![(String::new(), at)];
    let mut whole = true;
    while let Some((prefix, tree)) = stack.pop() {
        let Some(directory) = artifact::<Tree>(tree.digest(), read, need)? else {
            whole = false;
            continue;
        };
        for (name, node) in &directory.entries {
            let path = if prefix.is_empty() {
                String::from(name.as_str())
            } else {
                alloc::format!("{prefix}/{name}")
            };
            match node {
                Node::File(blob) | Node::Executable(blob) => files.push((path, *blob)),
                Node::Directory(below) => stack.push((path, *below)),
                Node::Symlink(_) => return Err(text!("`{path}` is a symbolic link, which a build does not follow")),
            }
        }
    }
    if !whole {
        return Ok(None);
    }

    files.sort_by(|first, second| first.0.cmp(&second.0));
    let count = files.len();
    let mut read_files = Vec::with_capacity(count);
    for (path, blob) in files {
        if let Some(Blob(bytes)) = artifact::<Blob>(blob.digest(), read, need)? {
            read_files.push((Str::from_owned(path), bytes));
        }
    }
    if read_files.len() < count {
        return Ok(None);
    }

    Ok(Some(read_files))
}

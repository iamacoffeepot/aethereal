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
    /// The toolchain's programs, as read or as the driver keeps them.
    pub modules: Modules,
}

/// The `.wasm` of a request's toolchain's programs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Modules {
    /// Kept by the driver from an earlier build over the same toolchain, so none was read.
    Kept,
    /// Read from the journal: the raw `.wasm` of `analyse`, `emit`, and `link`, whose digests are the inputs'
    /// programs.
    Read([Vec<u8>; 3]),
}

/// The toolchain a request names: its programs as the driver keeps them, or as the journal names them.
enum Toolchain {
    Kept(Programs),
    Named(SabiToolchain),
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

/// Gathers what `request` names from `read`, every artifact read so far by its journal digest, and `kept`, the
/// programs of its toolchain when the driver keeps them from an earlier build over it: then neither the toolchain nor
/// its programs are read.
///
/// The programs' `.wasm` are large, so each is only looked for until everything else is read too, and then read once.
///
/// # Errors
///
/// Why the request cannot be built: an artifact of another kind than it names or that does not read, a graph that
/// cannot be built, or a crate's source root that is not a directory, or holds a symbolic link.
pub fn gather(
    request: &BuildRequested,
    read: &BTreeMap<Digest, Artifact>,
    kept: Option<Programs>,
) -> Result<Gathered, Str> {
    let mut need = BTreeSet::new();
    let toolchain = match kept {
        Some(programs) => Some(Toolchain::Kept(programs)),
        None => artifact::<SabiToolchain>(request.toolchain.digest(), read, &mut need)?.map(Toolchain::Named),
    };
    let base = artifact::<BaseLayer>(request.base.digest(), read, &mut need)?;
    let graph = artifact::<BuildGraph>(request.graph.digest(), read, &mut need)?;
    let (Some(toolchain), Some(base), Some(graph)) = (toolchain, base, graph) else {
        return Ok(Gathered::Need(need));
    };
    if graph.target != request.target {
        return Err(text!("the request builds `{}`, and its graph `{}`", request.target, graph.target));
    }
    let order = graph.validate().map_err(|error| error.detail())?;

    if let Toolchain::Named(named) = &toolchain {
        for module in [named.analyse, named.emit, named.link] {
            present::<Blob>(module.digest(), read, &mut need)?;
        }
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

    let (programs, modules) = match toolchain {
        Toolchain::Kept(programs) => (programs, Modules::Kept),
        Toolchain::Named(named) => {
            let analyse = program(named.analyse, read)?;
            let emit = program(named.emit, read)?;
            let link = program(named.link, read)?;
            let programs = Programs { analyse: Digest::of(&analyse), emit: Digest::of(&emit), link: Digest::of(&link) };
            (programs, Modules::Read([analyse, emit, link]))
        }
    };
    let sources = sources.into_iter().flatten().collect();
    let inputs = Inputs { graph, order, base, sources, programs };

    Ok(Gathered::Ready(Box::new(Ready { inputs, modules })))
}

/// The artifact `digest` as read, when it is and is a `K`: none, and its digest added to `need`, when it is not read.
fn present<'read, K: Kind>(
    digest: Digest,
    read: &'read BTreeMap<Digest, Artifact>,
    need: &mut BTreeSet<Digest>,
) -> Result<Option<&'read Artifact>, Str> {
    let Some(artifact) = read.get(&digest) else {
        need.insert(digest);
        return Ok(None);
    };
    if artifact.kind_id != KindId::of::<K>() {
        return Err(text!("the artifact {digest} is no {}", K::NAME));
    }

    Ok(Some(artifact))
}

/// The artifact `digest` as a `K`, when it is read: none, and its digest added to `need`, when it is not.
fn artifact<K: Kind + Plain>(
    digest: Digest,
    read: &BTreeMap<Digest, Artifact>,
    need: &mut BTreeSet<Digest>,
) -> Result<Option<K>, Str> {
    let Some(artifact) = present::<K>(digest, read, need)? else {
        return Ok(None);
    };

    unpack::<K>(&artifact.payload).map(Some).map_err(|error| text!("the {} {digest} does not read: {error}", K::NAME))
}

/// The `.wasm` of the program `module`, which is read.
fn program(module: Ref<Blob>, read: &BTreeMap<Digest, Artifact>) -> Result<Vec<u8>, Str> {
    let digest = module.digest();
    let Some(Blob(wasm)) = artifact::<Blob>(digest, read, &mut BTreeSet::new())? else {
        return Err(text!("the program {digest} is not read"));
    };

    Ok(wasm)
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
        let Some(below) = directory.get(name).and_then(Node::readable_tree) else {
            return Err(text!("`{name}` is no directory of the tree"));
        };
        at = below;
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
                Node::Link(link) => match link.target {
                    aethereal_bloomery_tree::LinkTarget::Tree(below) => stack.push((path, below)),
                    aethereal_bloomery_tree::LinkTarget::Blob(blob) => files.push((path, blob)),
                },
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::node;
    use crate::{CrateNode, CrateType};
    use aethereal_bloomery_journal::{Batch, Journaled};
    use aethereal_bloomery_tree::Name;
    use aethereal_data::{Encode, to_bytes};

    /// Reads `value` into `read`, as the journal answers it, answering a reference to it.
    fn read_in<K: Kind + Plain + Encode<Journaled>>(read: &mut BTreeMap<Digest, Artifact>, value: &K) -> Ref<K> {
        let staged = Batch::new().stage(value).unwrap_or_else(|error| panic!("a {} stages: {error}", K::NAME));
        let payload = to_bytes(value).unwrap_or_else(|error| panic!("a {} encodes: {error}", K::NAME));
        read.insert(staged.digest(), Artifact { kind_id: KindId::of::<K>(), payload });
        staged
    }

    #[test]
    fn a_build_over_the_toolchain_the_driver_keeps_reads_neither_it_nor_its_programs() {
        // Catches a second build over the same toolchain that reads its hundreds of megabytes of programs from the
        // journal again, and programs named by digests other than their `.wasm`'s, which no memoized step would match.
        let mut read = BTreeMap::new();
        let (analyse, emit, link) = (b"analyse".as_slice(), b"emit".as_slice(), b"link".as_slice());
        let modules = [analyse, emit, link].map(|wasm| read_in(&mut read, &Blob(wasm.to_vec())));
        let toolchain = SabiToolchain { analyse: modules[0], emit: modules[1], link: modules[2] };
        let source = read_in(&mut read, &Blob(b"pub fn app() {}".to_vec()));
        let name = Name::parse("lib.rs").unwrap_or_else(|error| panic!("a name: {error}"));
        let tree = Tree::new(BTreeMap::from([(name, Node::File(source))]));
        let crate_node = CrateNode { source_root: None, ..node("app", CrateType::Cdylib, &[]) };
        let request = BuildRequested {
            target: Str::from_static("app"),
            tree: read_in(&mut read, &tree),
            toolchain: read_in(&mut read, &toolchain),
            base: read_in(
                &mut read,
                &BaseLayer {
                    triple: Str::from_static("wasm32-unknown-unknown"),
                    sysroot_libraries: Vec::new(),
                    libraries: Vec::new(),
                    test_harness: crate::TestHarness::Absent,
                    artifacts: Vec::new(),
                },
            ),
            graph: read_in(&mut read, &BuildGraph { target: Str::from_static("app"), crates: vec![crate_node] }),
        };
        let programs = Programs { analyse: Digest::of(analyse), emit: Digest::of(emit), link: Digest::of(link) };

        let gathered = gather(&request, &read, None);
        let Ok(Gathered::Ready(first)) = gathered else {
            panic!("a request whose every artifact is read is ready: {gathered:?}");
        };
        assert_eq!(first.inputs.programs, programs);
        assert_eq!(first.modules, Modules::Read([analyse.to_vec(), emit.to_vec(), link.to_vec()]));

        // The programs are named in the same round as the sources, so reading the tree is not held up behind them.
        for digest in modules.map(|module| module.digest()).into_iter().chain([source.digest()]) {
            read.remove(&digest);
        }
        let needed = BTreeSet::from([modules[0].digest(), modules[1].digest(), modules[2].digest(), source.digest()]);
        assert_eq!(gather(&request, &read, None), Ok(Gathered::Need(needed)));

        read_in(&mut read, &Blob(b"pub fn app() {}".to_vec()));
        read.remove(&request.toolchain.digest());
        let Ok(Gathered::Ready(second)) = gather(&request, &read, Some(programs)) else {
            panic!("a request over the kept toolchain is ready with neither it nor its programs read");
        };
        assert_eq!(second.inputs.programs, programs);
        assert_eq!(second.modules, Modules::Kept);
    }
}

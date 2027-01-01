//! Values the crate's tests build from.

use crate::{
    BaseLayer, BuildGraph, BuildRequested, BuildStage, CrateDep, CrateNode, CrateType, DepTarget, SabiBlob,
    SabiToolchain, StepCompleted,
};
use aethereal_bloomery_journal::{Batch, Blob, Cause, Entry, Journaled, Ref, Seq};
use aethereal_bloomery_tree::{Tree, TreePath};
use aethereal_data::{Digest, Encode, Kind, Str};
use alloc::vec::Vec;
use sabi_contracts::{CrateMetadata, Library, LibraryCode, frame};

/// A crate `name` of `crate_type`, rooted at `src/lib.rs` beneath a directory of its name, depending on each crate of
/// the graph `deps` names under its own name.
pub fn node(name: &'static str, crate_type: CrateType, deps: &[&'static str]) -> CrateNode {
    let path = |text: &str| TreePath::parse(text).unwrap_or_else(|error| panic!("{text} is a path: {error}"));
    CrateNode {
        name: Str::from_static(name),
        crate_type,
        edition: Str::from_static("2024"),
        source_root: Some(path(name)),
        root_file: path("src/lib.rs"),
        cfgs: Vec::new(),
        env: Vec::new(),
        deps: deps
            .iter()
            .map(|dep| CrateDep {
                extern_name: Str::copy_str(&dep.replace('-', "_")),
                target: DepTarget::Workspace(Str::from_static(dep)),
            })
            .collect(),
        extra_args: Vec::new(),
    }
}

/// A reference to the journal's blob of `bytes`.
pub fn blob(bytes: &[u8]) -> Ref<Blob> {
    Batch::new().stage(&Blob(bytes.to_vec())).unwrap_or_else(|error| panic!("a blob stages: {error}"))
}

/// The framed Sabi artifact `framed`, as the journal keeps it.
pub fn kept(framed: &[u8]) -> SabiBlob {
    SabiBlob { sabi_digest: Digest::of(framed), blob: blob(framed) }
}

/// A request of build `app` of an empty tree, an empty graph, and an empty base layer.
pub fn requested() -> BuildRequested {
    let mut batch = Batch::new();
    let toolchain = SabiToolchain { analyse: blob(b"analyse"), emit: blob(b"emit"), link: blob(b"link") };
    let base = BaseLayer {
        triple: Str::from_static("wasm32-unknown-unknown"),
        sysroot_libraries: Vec::new(),
        libraries: Vec::new(),
        test_harness: crate::TestHarness::Absent,
        artifacts: Vec::new(),
    };
    let graph = BuildGraph { target: Str::from_static("app"), crates: Vec::new() };
    let staged = (batch.stage(&Tree::empty()), batch.stage(&toolchain), batch.stage(&base), batch.stage(&graph));
    let (Ok(tree), Ok(toolchain), Ok(base), Ok(graph)) = staged else {
        panic!("the request's artifacts stage");
    };

    BuildRequested { target: Str::from_static("app"), tree, toolchain, base, graph }
}

/// The step of build 1 at `stage` that ran `module` on `input` to `result`, staging nothing.
pub fn completed(stage: BuildStage, module: &[u8], input: &[u8], result: &[u8]) -> StepCompleted {
    StepCompleted {
        build: Seq::new(1),
        stage,
        crate_name: Str::from_static("app"),
        unit_name: Str::from_static("app"),
        module_digest: Digest::of(module),
        input_digest: Digest::of(input),
        result: blob(result),
        staged: Vec::new(),
    }
}

/// The entry at `seq` recording `event`.
pub fn entry<K: Kind + Encode<Journaled>>(seq: u64, event: &K) -> Entry {
    let mut batch = Batch::new();
    batch.event(event, Cause::Seed).unwrap_or_else(|error| panic!("the event encodes: {error}"));
    let (_, events, _) = batch.into_parts();
    let Some(event) = events.into_iter().next() else {
        panic!("the batch holds the event");
    };

    event.into_entry(Seq::new(seq), 0)
}

/// A library `name` whose metadata is `metadata`, with no objects.
pub fn library(name: &str, metadata: &[u8]) -> Library {
    let metadata = frame(&CrateMetadata(metadata.to_vec())).unwrap_or_default();
    Library {
        crate_name: name.into(),
        extern_name: None,
        metadata: sabi_contracts::reference::<CrateMetadata>(&metadata),
        code: LibraryCode::Objects { objects: Vec::new() },
        source: None,
    }
}

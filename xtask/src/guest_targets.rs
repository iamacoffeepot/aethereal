//! Verifies that `aethereal-bloomery-tree`'s `no_std` guest target resolver stays in sync with the repository's real
//! workspace `Cargo.toml` graph.
//!
//! Checked in `xtask`'s suite, which every selection runs ([`crate::affected::select::WORKSPACE_SCANNERS`]), because
//! the test reads every workspace member's `Cargo.toml`.

use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Batch, Blob, Ref, Seq, Vault};
use aethereal_bloomery_tree::programs::{GuestTargetResolution, resolve_guest_crate_dir_in_vault};
use aethereal_bloomery_tree::{Name, Node, Tree, TreePath};
use aethereal_data::text;
use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

enum RawEntry {
    File(Ref<Blob>),
    Dir(BTreeMap<String, RawEntry>),
}

fn insert_node(dir: &mut BTreeMap<String, RawEntry>, segments: &[&str], blob: Ref<Blob>) {
    if segments.len() == 1 {
        dir.insert(segments[0].to_owned(), RawEntry::File(blob));
        return;
    }
    let entry = dir.entry(segments[0].to_owned()).or_insert_with(|| RawEntry::Dir(BTreeMap::new()));
    if let RawEntry::Dir(sub) = entry {
        insert_node(sub, &segments[1..], blob);
    }
}

fn stage_dir(batch: &mut Batch, dir: BTreeMap<String, RawEntry>) -> Ref<Tree> {
    let mut entries = BTreeMap::new();
    for (segment, node) in dir {
        let name = Name::parse(&segment).expect("valid tree segment");
        match node {
            RawEntry::File(blob) => {
                entries.insert(name, Node::File(blob));
            }
            RawEntry::Dir(sub) => {
                let sub_ref = stage_dir(batch, sub);
                entries.insert(name, Node::Directory(sub_ref));
            }
        }
    }

    batch.stage(&Tree::new(entries)).expect("stage tree")
}

fn build_tree(files: &[(&str, &[u8])]) -> (Batch, Ref<Tree>) {
    let mut batch = Batch::new();
    let mut root = BTreeMap::new();
    for (file_path, bytes) in files {
        let blob = batch.stage(&Blob((*bytes).to_vec())).expect("stage blob");
        let segments: Vec<&str> = file_path.split('/').collect();
        insert_node(&mut root, &segments, blob);
    }
    let root_ref = stage_dir(&mut batch, root);

    (batch, root_ref)
}

fn block_ready<F: Future>(future: F) -> F::Output {
    let mut context = Context::from_waker(Waker::noop());
    match pin!(future).poll(&mut context) {
        Poll::Ready(out) => out,
        Poll::Pending => panic!("Memory vault future unexpectedly yielded Pending"),
    }
}

#[test]
#[allow(clippy::disallowed_methods, reason = "reads real workspace manifests from disk to verify target resolution")]
fn real_workspace_manifests_resolve_downstream_guests_in_vault() {
    // Catches drift between the no_std manifest parser and the repository's actual `Cargo.toml` workspace graph.
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir.parent().unwrap_or_else(|| Path::new("."));
    let root_text = fs::read_to_string(repo_root.join("Cargo.toml")).expect("read root Cargo.toml");

    let mut owned_files: Vec<(String, Vec<u8>)> = vec![("Cargo.toml".to_owned(), root_text.as_bytes().to_vec())];
    let mut in_members = false;
    for line in root_text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("members = [") {
            in_members = true;
            continue;
        }
        if in_members {
            if trimmed.starts_with(']') {
                break;
            }
            if let Some(member) = trimmed.strip_prefix('"').and_then(|rest| rest.strip_suffix("\",")) {
                let manifest_rel = format!("{member}/Cargo.toml");
                let bytes = fs::read(repo_root.join(&manifest_rel)).expect("read member Cargo.toml");
                owned_files.push((manifest_rel, bytes));
            }
        }
    }

    for src in [
        "crates/aethereal-ichor-mesh/src/lib.rs",
        "crates/aethereal-bloomery-acp/src/lib.rs",
        "crates/aethereal-chassis-bloomery/guests/desk-ui/src/lib.rs",
        "crates/aethereal-chassis-bloomery/guests/desk/src/lib.rs",
        "crates/aethereal-chassis-bloomery/src/lib.rs",
    ] {
        owned_files.push((src.to_owned(), b"// test\n".to_vec()));
    }

    let file_refs: Vec<(&str, &[u8])> = owned_files.iter().map(|(k, v)| (k.as_str(), v.as_slice())).collect();
    let (batch, root) = build_tree(&file_refs);

    let vault = Memory::default();
    let _ = block_ready(vault.open()).expect("vault opens");
    let (artifacts, events, schemas) = batch.into_parts();
    let _ = block_ready(vault.append(Seq::ZERO, 1, events, artifacts, schemas)).expect("seed appends");

    let parse = |s: &str| TreePath::parse(s).expect("valid tree path");

    let ichor =
        block_ready(resolve_guest_crate_dir_in_vault(&vault, root, &[parse("crates/aethereal-ichor-mesh/src/lib.rs")]))
            .expect("resolve ichor-mesh");
    assert_eq!(
        ichor,
        GuestTargetResolution::ResolvedDownstream {
            edited: text!("crates/aethereal-ichor-mesh"),
            target: text!("crates/aethereal-chassis-bloomery/guests/ichor"),
        }
    );

    let acp = block_ready(resolve_guest_crate_dir_in_vault(
        &vault,
        root,
        &[parse("crates/aethereal-bloomery-acp/src/lib.rs")],
    ))
    .expect("resolve bloomery-acp");
    assert_eq!(
        acp,
        GuestTargetResolution::ResolvedDownstream {
            edited: text!("crates/aethereal-bloomery-acp"),
            target: text!("crates/aethereal-chassis-bloomery/guests/desk"),
        }
    );

    let desk_ui = block_ready(resolve_guest_crate_dir_in_vault(
        &vault,
        root,
        &[parse("crates/aethereal-chassis-bloomery/guests/desk-ui/src/lib.rs")],
    ))
    .expect("resolve desk-ui");
    assert_eq!(
        desk_ui,
        GuestTargetResolution::Ambiguous {
            edited: text!("crates/aethereal-chassis-bloomery/guests/desk-ui"),
            candidates: vec![
                text!("crates/aethereal-bloomery-patch"),
                text!("crates/aethereal-chassis-bloomery/guests/colony"),
                text!("crates/aethereal-chassis-bloomery/guests/desk"),
                text!("crates/aethereal-chassis-bloomery/guests/history"),
                text!("crates/aethereal-chassis-bloomery/guests/settings"),
            ],
        }
    );

    let desk_and_ui = block_ready(resolve_guest_crate_dir_in_vault(
        &vault,
        root,
        &[
            parse("crates/aethereal-chassis-bloomery/guests/desk-ui/src/lib.rs"),
            parse("crates/aethereal-chassis-bloomery/guests/desk/src/lib.rs"),
        ],
    ))
    .expect("resolve desk + desk-ui");
    assert_eq!(desk_and_ui, GuestTargetResolution::Direct(text!("crates/aethereal-chassis-bloomery/guests/desk")));

    let host_only = block_ready(resolve_guest_crate_dir_in_vault(
        &vault,
        root,
        &[parse("crates/aethereal-chassis-bloomery/src/lib.rs")],
    ))
    .expect("resolve host-only chassis");
    assert_eq!(
        host_only,
        GuestTargetResolution::NoDownstreamGuest { edited: text!("crates/aethereal-chassis-bloomery") }
    );
}

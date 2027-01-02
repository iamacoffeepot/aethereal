#![allow(clippy::disallowed_methods, reason = "unit tests create temporary directories to verify fs round-trips")]

use super::{
    ArchiveEntry, ArchiveError, ArchiveLinks, DEFAULT_MAX_ARCHIVE_BYTES, TreeArchive, export_archive,
    export_archive_with_links, import_archive, pack_archive, unpack_archive,
};
use crate::{BlobWrite, BranchLink, LinkTarget, MemoryStore, Node, SymlinkTarget, Tree, TreePath, TreeWrite, put_link};
use aethereal_bloomery_journal::{Blob, Symbol};
use alloc::vec;

fn path(text: &str) -> TreePath {
    let Ok(parsed) = TreePath::parse(text) else {
        panic!("valid test path: {text}");
    };
    parsed
}

fn symlink(text: &str) -> SymlinkTarget {
    let Ok(parsed) = SymlinkTarget::parse(text) else {
        panic!("valid test symlink: {text}");
    };
    parsed
}

fn sample_archive() -> TreeArchive {
    let mut archive = TreeArchive::new();
    archive.entries.insert(path("Cargo.toml"), ArchiveEntry::File(b"[package]\nname = \"demo\"\n".to_vec()));
    archive.entries.insert(path("scripts/run.sh"), ArchiveEntry::Executable(b"#!/bin/sh\necho ok\n".to_vec()));
    archive.entries.insert(path("src/lib.rs"), ArchiveEntry::File(b"pub fn answer() -> u32 { 42 }\n".to_vec()));
    archive.entries.insert(path("src/latest.rs"), ArchiveEntry::Symlink(symlink("lib.rs")));
    archive
}

#[test]
fn pack_and_unpack_round_trip_preserves_all_entries_and_is_deterministic() {
    let archive = sample_archive();
    let packed_a = pack_archive(&archive).expect("pack succeeds");
    let packed_b = pack_archive(&archive).expect("second pack succeeds");
    assert_eq!(packed_a, packed_b, "identical archives pack to identical bytes");

    let unpacked = unpack_archive(&packed_a, DEFAULT_MAX_ARCHIVE_BYTES).expect("unpack succeeds");
    assert_eq!(unpacked, archive);
}

#[test]
fn unpack_rejects_bad_magic_and_enforces_uncompressed_byte_ceiling() {
    assert_eq!(unpack_archive(b"NOTARCH!", 1024), Err(ArchiveError::BadMagic));

    let mut huge = TreeArchive::new();
    huge.entries.insert(path("big.bin"), ArchiveEntry::File(vec![b'A'; 16_384]));
    let packed = pack_archive(&huge).expect("pack succeeds");
    assert_eq!(unpack_archive(&packed, 1024), Err(ArchiveError::TooLarge { max_bytes: 1024 }));
}

#[test]
fn pack_and_import_reject_file_directory_path_conflict() {
    let mut conflicting = TreeArchive::new();
    conflicting.entries.insert(path("src"), ArchiveEntry::File(b"file".to_vec()));
    conflicting.entries.insert(path("src/lib.rs"), ArchiveEntry::File(b"nested".to_vec()));

    assert_eq!(pack_archive(&conflicting), Err(ArchiveError::PathConflict(path("src/lib.rs"))));

    let mut store = MemoryStore::new();
    assert_eq!(import_archive(&conflicting, &mut store), Err(ArchiveError::PathConflict(path("src/lib.rs"))));
}

#[test]
fn import_and_export_archive_round_trip_through_merkle_tree() {
    let archive = sample_archive();
    let mut store = MemoryStore::new();
    let root = import_archive(&archive, &mut store).expect("import succeeds");
    let exported = export_archive(&store, root).expect("export succeeds");
    assert_eq!(exported, archive);
}

#[cfg(feature = "archive-fs")]
#[test]
fn snapshot_and_materialize_round_trip_skipping_target_and_git() {
    use super::{default_workspace_filter, materialize_archive, snapshot_directory};
    use alloc::format;
    use std::{env, fs, process};

    let base = env::temp_dir().join(format!("aethereal-archive-test-{}", process::id()));
    let _ = fs::remove_dir_all(&base);
    let src = base.join("src_ws");
    let dst = base.join("dst_ws");

    let sample = sample_archive();
    materialize_archive(&sample, &src).expect("materialize seed");
    fs::create_dir_all(src.join(".git")).expect("create .git");
    fs::write(src.join(".git/HEAD"), b"ref: refs/heads/main\n").expect("write .git/HEAD");
    fs::create_dir_all(src.join("worktree_sub")).expect("create worktree_sub");
    fs::write(src.join("worktree_sub/.git"), b"gitdir: /elsewhere\n").expect("write worktree .git file");
    fs::create_dir_all(src.join("target/debug")).expect("create target");
    fs::write(src.join("target/debug/bin"), b"junk").expect("write target");
    fs::create_dir_all(src.join("guests/demo/target")).expect("create nested target");
    fs::write(src.join("guests/demo/target/out.wasm"), b"junk").expect("write nested target");
    fs::write(src.join(".DS_Store"), b"mac").expect("write .DS_Store");

    let snapped = snapshot_directory(&src, default_workspace_filter).expect("snapshot");
    assert_eq!(snapped, sample);

    let packed = pack_archive(&snapped).expect("pack");
    let unpacked = unpack_archive(&packed, DEFAULT_MAX_ARCHIVE_BYTES).expect("unpack");
    let mut store = MemoryStore::new();
    let root = import_archive(&unpacked, &mut store).expect("import");
    let exported = export_archive(&store, root).expect("export");
    materialize_archive(&exported, &dst).expect("materialize");

    let re_snapped = snapshot_directory(&dst, default_workspace_filter).expect("re-snapshot");
    assert_eq!(re_snapped, sample);

    let _ = fs::remove_dir_all(&base);
}

#[cfg(feature = "archive-fs")]
#[test]
fn snapshot_preserves_rust_source_target_modules_while_skipping_build_targets() {
    // Catches `default_workspace_filter` stripping Rust module directories named `target/` beneath `src/`, `tests/`,
    // `benches/`, or `examples/` while still excluding root and nested Cargo build `target/` directories.
    use super::{default_workspace_filter, snapshot_directory};
    use alloc::format;
    use std::{env, fs, process};

    let base = env::temp_dir().join(format!("aethereal-archive-src-target-test-{}", process::id()));
    let _ = fs::remove_dir_all(&base);

    let kept = [
        ("crates/demo/src/programs/target/mod.rs", b"pub mod cfg;\n".as_slice()),
        ("crates/demo/tests/target/helper.rs", b"pub fn check() {}\n".as_slice()),
        ("crates/demo/benches/target/bench.rs", b"pub fn run() {}\n".as_slice()),
        ("crates/demo/examples/target/demo.rs", b"fn main() {}\n".as_slice()),
    ];
    for (relative, contents) in kept {
        let full = base.join(relative);
        fs::create_dir_all(full.parent().expect("parent dir")).expect("create kept parent");
        fs::write(&full, contents).expect("write kept source file");
    }

    let skipped = [
        ("target/debug/bin", b"root build".as_slice()),
        ("guests/demo/target/out.wasm", b"guest build".as_slice()),
        ("crates/foo/target/debug/libfoo.rlib", b"crate build".as_slice()),
    ];
    for (relative, contents) in skipped {
        let full = base.join(relative);
        fs::create_dir_all(full.parent().expect("parent dir")).expect("create skipped parent");
        fs::write(&full, contents).expect("write skipped build output");
    }

    let snapped = snapshot_directory(&base, default_workspace_filter).expect("snapshot");
    for (relative, contents) in kept {
        assert_eq!(snapped.entries.get(&path(relative)), Some(&ArchiveEntry::File(contents.to_vec())));
    }
    for (relative, _) in skipped {
        assert!(!snapped.entries.contains_key(&path(relative)), "expected `{relative}` to be skipped");
    }
    assert_eq!(snapped.entries.len(), kept.len());

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn slim_and_materialized_archives_handle_branch_links_distinctly() {
    // Catches slim export duplicating linked blobs or losing link metadata on round-trip, and catches materialized
    // export failing to inline linked subtrees and leaf blobs as standalone files.
    let mut store = MemoryStore::new();
    let head = Symbol::new("project/character-atelier");
    let big_mesh = vec![0xAB_u8; 4096];
    let mesh_blob = store.write_blob(&Blob(big_mesh.clone())).expect("write mesh blob");
    let shader_blob = store.write_blob(&Blob(b"fn fs_main() {}".to_vec())).expect("write shader blob");
    let local_blob = store.write_blob(&Blob(b"fn main() {}".to_vec())).expect("write local blob");

    let empty = store.write_tree(&Tree::empty()).expect("empty tree");
    let upstream_wren = crate::write(&mut store, empty, &path("wren.sculpt"), Node::File(mesh_blob)).expect("write");
    let upstream_wren =
        crate::write(&mut store, upstream_wren, &path("shader.wgsl"), Node::File(shader_blob)).expect("write");

    let dir_link = BranchLink {
        target: LinkTarget::Tree(upstream_wren),
        head,
        source_path: Some(path("exports/wren")),
        follow: true,
    };
    let file_link = BranchLink {
        target: LinkTarget::Blob(mesh_blob),
        head,
        source_path: Some(path("exports/wren/wren.sculpt")),
        follow: false,
    };

    let root = crate::write(&mut store, empty, &path("src/main.rs"), Node::File(local_blob)).expect("write local");
    let root = put_link(&mut store, root, &path("assets/wren"), dir_link.clone()).expect("put dir link");
    let root = put_link(&mut store, root, &path("assets/hero.sculpt"), file_link.clone()).expect("put file link");

    // Slim default preserves link metadata without embedding the 4 KiB mesh twice.
    let slim = export_archive(&store, root).expect("slim export");
    assert_eq!(slim.entries.get(&path("assets/wren")), Some(&ArchiveEntry::Link(dir_link)));
    assert_eq!(slim.entries.get(&path("assets/hero.sculpt")), Some(&ArchiveEntry::Link(file_link)));
    assert!(!slim.entries.contains_key(&path("assets/wren/wren.sculpt")));

    let slim_packed = pack_archive(&slim).expect("pack slim");
    let slim_unpacked = unpack_archive(&slim_packed, DEFAULT_MAX_ARCHIVE_BYTES).expect("unpack slim");
    let mut fresh = MemoryStore::new();
    let reimported_root = import_archive(&slim_unpacked, &mut fresh).expect("import slim");
    assert_eq!(reimported_root, root);

    // Self-contained mode materializes linked files directly and removes link metadata.
    let self_contained =
        export_archive_with_links(&store, root, ArchiveLinks::MaterializeLinks).expect("materialized export");
    assert_eq!(
        self_contained.entries.get(&path("assets/wren/wren.sculpt")),
        Some(&ArchiveEntry::File(big_mesh.clone()))
    );
    assert_eq!(
        self_contained.entries.get(&path("assets/wren/shader.wgsl")),
        Some(&ArchiveEntry::File(b"fn fs_main() {}".to_vec()))
    );
    assert_eq!(self_contained.entries.get(&path("assets/hero.sculpt")), Some(&ArchiveEntry::File(big_mesh)));
    assert!(!self_contained.entries.contains_key(&path("assets/wren")));
}

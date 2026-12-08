#![allow(clippy::disallowed_methods, reason = "unit tests create temporary directories to verify fs round-trips")]

use super::{
    ArchiveEntry, ArchiveError, DEFAULT_MAX_ARCHIVE_BYTES, TreeArchive, export_archive, import_archive, pack_archive,
    unpack_archive,
};
use crate::{MemoryStore, SymlinkTarget, TreePath};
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

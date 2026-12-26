//! `cargo xtask pack-release`: packs the buildable Aethereal workspace into a deterministic pure-Bloomery
//! [`TreeArchive`](aethereal_bloomery_tree::archive::TreeArchive) file (`target/bloomery-source.pack` by default).

use crate::cargo::root;
use crate::failure::Failure;
use aethereal_bloomery_tree::MemoryStore;
use aethereal_bloomery_tree::archive::{
    ArchiveEntry, DEFAULT_MAX_ARCHIVE_BYTES, default_workspace_filter, import_archive, pack_archive,
    snapshot_directory, unpack_archive,
};
use std::fs;
use std::path::PathBuf;

/// Default output path beneath the workspace root when `--output` is omitted.
const DEFAULT_OUTPUT: &str = "target/bloomery-source.pack";

/// Parameters parsed from `cargo xtask pack-release`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// Destination file path for the packed `TreeArchive`.
    pub output: Option<PathBuf>,
    /// When true, unpacks the written file and verifies a full Merkle `Tree` import round-trip.
    pub check: bool,
}

/// Snapshots the workspace source tree, packs it as a deterministic `TreeArchive`, and writes it to disk.
pub fn run(request: &Request) -> Result<(), Failure> {
    let root = root();
    let output = request.output.clone().unwrap_or_else(|| root.join(DEFAULT_OUTPUT));

    let archive = snapshot_directory(root, default_workspace_filter)
        .map_err(|error| Failure::new(format!("failed to snapshot workspace: {error}")))?;
    let entry_count = archive.len();
    let raw_bytes: usize = archive
        .entries
        .values()
        .map(|entry| match entry {
            ArchiveEntry::File(bytes) | ArchiveEntry::Executable(bytes) => bytes.len(),
            ArchiveEntry::Symlink(target) => target.as_str().len(),
            ArchiveEntry::Link(link) => {
                link.head.as_str().len() + link.source_path.as_ref().map_or(0, |path| path.len())
            }
        })
        .sum();
    let packed =
        pack_archive(&archive).map_err(|error| Failure::new(format!("failed to pack workspace archive: {error}")))?;

    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| Failure::new(format!("failed to create {}: {error}", parent.display())))?;
    }
    fs::write(&output, &packed)
        .map_err(|error| Failure::new(format!("failed to write {}: {error}", output.display())))?;

    println!(
        "packed {entry_count} files ({raw_bytes} raw bytes -> {} packed bytes) into {}",
        packed.len(),
        output.display()
    );

    if request.check {
        let on_disk = fs::read(&output)
            .map_err(|error| Failure::new(format!("failed to read back {}: {error}", output.display())))?;
        let unpacked = unpack_archive(&on_disk, DEFAULT_MAX_ARCHIVE_BYTES)
            .map_err(|error| Failure::new(format!("round-trip unpack failed: {error}")))?;
        let mut store = MemoryStore::new();
        let tree_ref = import_archive(&unpacked, &mut store)
            .map_err(|error| Failure::new(format!("round-trip tree import failed: {error}")))?;
        println!("verified round-trip: {} entries -> root tree {tree_ref:?}", unpacked.len());
    }

    Ok(())
}

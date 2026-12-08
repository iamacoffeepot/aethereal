//! Writing a pack: its header, each object headed and deflated whole, and its trailing checksum (ADR-0068).

use super::decode::{HEADER_BYTES, MAGIC, VERSION};
use super::entry::write_header;
use super::{PackFormatError, PackObject};
use crate::git::Sha1;
use alloc::vec::Vec;
use miniz_oxide::deflate::compress_to_vec_zlib;

/// The zlib level objects are deflated at: Git's default.
const COMPRESSION_LEVEL: u8 = 6;

/// The pack of `objects`, in their order: the `PACK` version 2 header and count, each object as a whole entry, its body
/// deflated, and the SHA-1 checksum of every byte before it.
///
/// No object is written as a delta, so the pack is read by any Git, and an object given twice is written twice.
/// Refused only for more objects than a pack's count holds.
pub fn encode_pack(objects: &[PackObject]) -> Result<Vec<u8>, PackFormatError> {
    let count = u32::try_from(objects.len()).map_err(|_| PackFormatError::TooManyObjects {
        count: objects.len(),
        max_objects: usize::try_from(u32::MAX).unwrap_or(usize::MAX),
    })?;
    let mut pack = Vec::with_capacity(HEADER_BYTES);
    pack.extend_from_slice(MAGIC);
    pack.extend_from_slice(&VERSION.to_be_bytes());
    pack.extend_from_slice(&count.to_be_bytes());
    for object in objects {
        write_header(&mut pack, object.kind, object.body.len());
        pack.extend_from_slice(&compress_to_vec_zlib(&object.body, COMPRESSION_LEVEL));
    }
    let checksum = Sha1::digest(&pack);
    pack.extend_from_slice(&checksum);
    Ok(pack)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::pack::{PackLimits, decode_pack};
    use crate::git::{GitCommit, GitMode, GitOid, GitSignature, GitTreeEntry, ObjectKind, encode_commit, encode_tree};
    use crate::samples::name;
    use aethereal_data::Str;
    use alloc::vec;

    fn round_trip(objects: &[PackObject]) {
        let Ok(pack) = encode_pack(objects) else {
            panic!("the objects are a pack");
        };
        let Ok(decoded) = decode_pack(&pack, &PackLimits::default()) else {
            panic!("the pack is read");
        };
        assert_eq!(decoded.len(), objects.len());
        for object in objects {
            assert_eq!(decoded.get(object.oid()), Some(object));
        }
    }

    #[test]
    fn the_empty_pack_has_the_bytes_git_writes() {
        // Tripwire: `git pack-objects --stdout </dev/null`. Catches a count or version written little-endian and a
        // checksum taken over anything but the header.
        let Ok(pack) = encode_pack(&[]) else {
            panic!("no objects are a pack");
        };
        let expected = [
            0x50, 0x41, 0x43, 0x4B, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x02, 0x9D, 0x08, 0x82, 0x3B, 0xD8,
            0xA8, 0xEA, 0xB5, 0x10, 0xAD, 0x6A, 0xC7, 0x5C, 0x82, 0x3C, 0xFD, 0x3E, 0xD3, 0x1E,
        ];
        assert_eq!(pack, expected);
        round_trip(&[]);
    }

    #[test]
    fn blobs_trees_and_commits_round_trip() {
        // Catches a body deflated without its zlib wrapper, a header whose size counts the compressed bytes, and a
        // kind written with another's code, so an object reads back under another name or not at all.
        let readme = PackObject { kind: ObjectKind::Blob, body: b"hello world\n".to_vec() };
        let empty = PackObject { kind: ObjectKind::Blob, body: vec![] };
        let large = PackObject { kind: ObjectKind::Blob, body: (0..=255).cycle().take(100_000).collect() };
        let entries = [GitTreeEntry { mode: GitMode::File, name: name("README.md"), oid: readme.oid() }];
        let Ok(tree_body) = encode_tree(&entries) else {
            panic!("the entries are a tree");
        };
        let tree = PackObject { kind: ObjectKind::Tree, body: tree_body };
        let Ok(signature) = GitSignature::parse("Ada <ada@example.com> 1700000000 +0000") else {
            panic!("the signature is well formed");
        };
        let commit = GitCommit {
            tree: tree.oid(),
            parents: vec![GitOid::ZERO],
            author: signature.clone(),
            committer: signature,
            message: Str::from_static("First\n"),
        };
        let commit = PackObject { kind: ObjectKind::Commit, body: encode_commit(&commit) };
        round_trip(&[readme, empty, large, tree, commit]);
    }
}

//! Git's packfile version 2 (ADR-0068): how Git sends objects over the wire, read and written in pure Rust, and the
//! bridge between packs and Bloomery stores.
//!
//! [`decode_pack`] reads a pack within [`PackLimits`]: its header and SHA-1 checksum, each entry's zlib stream, and
//! every `OFS_DELTA` and `REF_DELTA` resolved against its base, into a [`DecodedPack`] of [`PackObject`]s by
//! [`GitOid`](crate::git::GitOid). [`encode_pack`] writes objects as a pack, each whole. What cannot be read or
//! written is a [`PackFormatError`].
//!
//! [`import_pack_tree`], [`import_pack_commit`], and [`import_pack_history`] write a decoded pack's trees and commits
//! into a store; [`export_pack_tree`] and [`export_pack_range`] write a store's tree or range of commits as a pack.
//! What cannot be imported or exported is a [`PackError`].

mod bridge;
mod decode;
mod delta;
mod encode;
mod entry;
mod error;
#[cfg(test)]
pub(crate) mod fixture;
mod inflate;
mod limits;

pub use bridge::{
    ExportedPack, GitExportOptions, GitLinkPolicy, ImportedPackCommit, ImportedPackHistory, export_pack_range,
    export_pack_range_with_options, export_pack_range_with_policy, export_pack_tree, export_pack_tree_with_policy,
    import_pack_commit, import_pack_history, import_pack_tree,
};
pub use decode::{DecodedPack, decode_pack};
pub use encode::encode_pack;
pub use entry::PackObject;
pub use error::{DeltaError, PackError, PackFormatError};
pub use limits::PackLimits;

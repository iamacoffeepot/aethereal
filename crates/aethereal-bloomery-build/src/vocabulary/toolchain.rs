//! Sabi's three programs, and a framed Sabi artifact as the journal keeps it.

use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_data::{Digest, Plain};

/// A framed Sabi artifact kept in the journal: the digest Sabi names it by, the BLAKE3 hash of its framed bytes, and
/// the journal's [`Blob`] holding those bytes.
///
/// The two digests differ, as the journal frames a blob behind its own kind's id: the pair is what lets a build lay the
/// artifact out at `/store/<ab>/<sabi_digest>` from what the journal keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Plain)]
#[kind(name = "bloomery.build.sabi_blob")]
pub struct SabiBlob {
    /// The BLAKE3 hash of the artifact's framed bytes, which Sabi names it by.
    pub sabi_digest: Digest,
    /// The journal's blob of those framed bytes.
    pub blob: Ref<Blob>,
}

/// Sabi's three programs, each the raw `.wasm` of a `wasm32-wasip1` module the WASI root runs (ADR-0071).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.toolchain")]
pub struct SabiToolchain {
    /// `analyse.wasm`: compiles one crate to its metadata and its codegen units.
    pub analyse: Ref<Blob>,
    /// `emit.wasm`: lowers one codegen unit to an object.
    pub emit: Ref<Blob>,
    /// `link.wasm`: links objects and libraries into a module.
    pub link: Ref<Blob>,
}

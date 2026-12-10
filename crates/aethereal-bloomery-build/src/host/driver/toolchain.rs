//! The toolchain the driver keeps across builds: its programs, put in the engine and hashed once, and their digests,
//! by the journal's digest of the [`SabiToolchain`](crate::SabiToolchain), so a build over the same toolchain reads
//! neither it nor its programs from the journal again.

use crate::Programs;
use aethereal_actor::Bytes;
use aethereal_data::{Bound, Digest};
use std::boxed::Box;

/// What the driver keeps of the toolchain its builds run: nothing until one is built with, and then that one alone,
/// let go of whole as a build names another.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub(super) enum ToolchainCache {
    /// No build has run with a toolchain.
    Unkept,
    /// The toolchain of the latest build.
    Kept(Box<KeptToolchain>),
}

/// One toolchain's programs, as put in the engine for runs.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub(super) struct KeptToolchain {
    /// The journal's digest of the toolchain.
    toolchain: Digest,
    /// The BLAKE3 hash of each program's `.wasm`.
    programs: Programs,
    /// The engine's blob of `analyse.wasm`, put and hashed once (ADR-0018).
    analyse: Bytes,
    /// The engine's blob of `emit.wasm`.
    emit: Bytes,
    /// The engine's blob of `link.wasm`.
    link: Bytes,
}

impl ToolchainCache {
    /// The programs of the toolchain `toolchain`, the journal's digest of it, when it is the one kept.
    pub(super) fn programs(&self, toolchain: Digest) -> Option<Programs> {
        match self {
            Self::Kept(kept) if kept.toolchain == toolchain => Some(kept.programs),
            Self::Kept(_) | Self::Unkept => None,
        }
    }

    /// The engine's blob of the program whose `.wasm` hashes to `digest`, when it is one of the toolchain kept.
    pub(super) fn module(&self, digest: Digest) -> Option<&Bytes> {
        let Self::Kept(kept) = self else {
            return None;
        };
        let programs = kept.programs;

        [(programs.analyse, &kept.analyse), (programs.emit, &kept.emit), (programs.link, &kept.link)]
            .into_iter()
            .find_map(|(program, bytes)| (program == digest).then_some(bytes))
    }

    /// Keeps the toolchain `toolchain`, the journal's digest of it, whose programs hash to `programs` and are put in
    /// the engine as `[analyse, emit, link]`, letting go of any other.
    pub(super) fn keep(&mut self, toolchain: Digest, programs: Programs, [analyse, emit, link]: [Bytes; 3]) {
        *self = Self::Kept(Box::new(KeptToolchain { toolchain, programs, analyse, emit, link }));
    }
}

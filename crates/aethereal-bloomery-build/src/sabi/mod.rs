//! Sabi's contract, as a build speaks it (ADR-0071): the artifacts a build frames as each step's input, what it reads
//! of each step's result, and the store of framed artifacts every run is laid out from.
//!
//! Every artifact is framed by `sabi_contracts` itself, its kind's tag then its payload, and named by the BLAKE3 hash
//! of those bytes, so what a build hands `analyse.wasm`, `emit.wasm`, and `link.wasm` is byte for byte what Sabi's own
//! tools hand them.

mod analyse;
mod artifacts;
mod diagnostics;
mod emit;
mod library;
mod link;
mod options;
mod output;
mod source;
mod store;

pub use analyse::{
    Analysed, SABI_EMIT_ATTENTION_ENV, SABI_EMIT_COST_ENV, SabiOutputRefs, analyse_input, classify_sabi_outputs,
    read_analysed,
};
pub use artifacts::{
    BuildAnalyseStep, BuildSabiArtifacts, PendingOutputReads, SabiOutputSlot, decode_sabi_blob_text, plan_output_reads,
};
pub use diagnostics::render;
pub use emit::{Emitted, read_emitted};
pub use library::{library_set, one_library};
pub use link::{Linked, link_input, read_linked};
pub use options::{FlagError, options, test_options};
pub use output::{Output, accept};
pub use source::{FramedSources, frame_sources};
pub use store::{Framed, Held, SabiStore, Unready};

use aethereal_data::Digest;

/// The journal's name for a Sabi digest: both are the 32 bytes of one BLAKE3 hash.
#[must_use]
pub fn from_sabi(digest: sabi_digest::Digest) -> Digest {
    Digest::from_bytes(*digest.bytes())
}

/// Sabi's name for a digest the journal holds.
#[must_use]
pub fn to_sabi(digest: Digest) -> sabi_digest::Digest {
    sabi_digest::Digest::from_bytes(digest.bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_journal_s_digest_and_sabi_s_are_one_hash() {
        // Catches a build naming a framed artifact by a hash other than the one Sabi's programs name it by: every
        // store path a run reads, and every reference a result holds, would miss.
        // Tripwire: BLAKE3 of the empty input and of a framed blob, the same 32 bytes from both crates.
        for bytes in [&b""[..], b"sabi.blob.v1 framed bytes", &[7; 4096][..]] {
            let ours = Digest::of(bytes);
            let theirs = sabi_digest::Digest::of(bytes);
            assert_eq!(ours.bytes(), *theirs.bytes());
            assert_eq!(to_sabi(ours), theirs);
            assert_eq!(from_sabi(theirs), ours);
        }
        let empty = Digest::from_hex("af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262");
        assert_eq!(Some(Digest::of(b"")), empty);
    }
}

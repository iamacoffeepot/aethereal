//! `Sha1`: the SHA-1 digest of FIPS 180-4, as Git names its objects (ADR-0068).
//!
//! SHA-1 is no longer collision resistant, and is here only because Git's object names are SHA-1 digests: nothing in
//! the journal is named by it.

/// The bytes of one block the compression function takes.
const BLOCK_BYTES: usize = 64;
/// The bytes of a digest.
pub const DIGEST_BYTES: usize = 20;
/// The hash value every digest starts from (FIPS 180-4, 5.3.1).
const INITIAL_STATE: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];

/// A streaming SHA-1 digest (FIPS 180-4): bytes are handed in by [`update`](Self::update) in pieces of any size, and
/// [`finalize`](Self::finalize) pads them and gives the 20-byte digest.
///
/// ```
/// use aethereal_bloomery_tree::git::Sha1;
///
/// let mut sha1 = Sha1::new();
/// sha1.update(b"a");
/// sha1.update(b"bc");
/// assert_eq!(sha1.finalize(), Sha1::digest(b"abc"));
/// ```
#[derive(Debug, Clone)]
pub struct Sha1 {
    state: [u32; 5],
    /// The bytes handed in that do not yet fill a block.
    pending: [u8; BLOCK_BYTES],
    /// How many leading bytes of `pending` are held.
    pending_bytes: usize,
    /// Every byte handed in so far.
    total_bytes: u64,
}

impl Sha1 {
    /// A digest of no bytes yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { state: INITIAL_STATE, pending: [0; BLOCK_BYTES], pending_bytes: 0, total_bytes: 0 }
    }

    /// The digest of `bytes`, in one call.
    #[must_use]
    pub fn digest(bytes: &[u8]) -> [u8; DIGEST_BYTES] {
        let mut sha1 = Self::new();
        sha1.update(bytes);
        sha1.finalize()
    }

    /// Hands in `bytes`, after every byte handed in before.
    pub fn update(&mut self, mut bytes: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(bytes.len() as u64);

        if self.pending_bytes > 0 {
            let taken = bytes.len().min(BLOCK_BYTES - self.pending_bytes);
            let (head, rest) = bytes.split_at(taken);
            self.pending[self.pending_bytes..self.pending_bytes + taken].copy_from_slice(head);
            self.pending_bytes += taken;
            bytes = rest;

            if self.pending_bytes < BLOCK_BYTES {
                return;
            }

            let block = self.pending;
            compress(&mut self.state, &block);
            self.pending_bytes = 0;
        }

        let mut blocks = bytes.chunks_exact(BLOCK_BYTES);
        for block in &mut blocks {
            compress(&mut self.state, block);
        }
        let rest = blocks.remainder();
        self.pending[..rest.len()].copy_from_slice(rest);
        self.pending_bytes = rest.len();
    }

    /// The digest of every byte handed in: the message padded with `0x80`, zeros, and its length in bits, big-endian
    /// (FIPS 180-4, 5.1.1).
    #[must_use]
    pub fn finalize(mut self) -> [u8; DIGEST_BYTES] {
        let length_bits = self.total_bytes.wrapping_mul(8).to_be_bytes();
        let mut block = [0; BLOCK_BYTES];
        block[..self.pending_bytes].copy_from_slice(&self.pending[..self.pending_bytes]);
        block[self.pending_bytes] = 0x80;

        // The length takes the last 8 bytes of a block: when the `0x80` left no room for it, the block is
        // compressed as it is and the length goes in a block of zeros after it.
        if self.pending_bytes + 1 > BLOCK_BYTES - length_bits.len() {
            compress(&mut self.state, &block);
            block = [0; BLOCK_BYTES];
        }

        block[BLOCK_BYTES - length_bits.len()..].copy_from_slice(&length_bits);
        compress(&mut self.state, &block);
        let mut digest = [0; DIGEST_BYTES];
        for (out, word) in digest.chunks_exact_mut(4).zip(self.state) {
            out.copy_from_slice(&word.to_be_bytes());
        }
        digest
    }
}

impl Default for Sha1 {
    fn default() -> Self {
        Self::new()
    }
}

/// Folds one 64-byte `block` into `state` (FIPS 180-4, 6.1.2).
#[expect(clippy::many_single_char_names, reason = "the working variables are named as FIPS 180-4 names them")]
fn compress(state: &mut [u32; 5], block: &[u8]) {
    let mut schedule = [0_u32; 80];
    for (word, bytes) in schedule.iter_mut().zip(block.chunks_exact(4)) {
        *word = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    }
    for t in 16..80 {
        schedule[t] = (schedule[t - 3] ^ schedule[t - 8] ^ schedule[t - 14] ^ schedule[t - 16]).rotate_left(1);
    }

    let [mut a, mut b, mut c, mut d, mut e] = *state;
    for (t, word) in schedule.into_iter().enumerate() {
        let (f, k) = round_function(t, b, c, d);
        let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(word);
        e = d;
        d = c;
        c = b.rotate_left(30);
        b = a;
        a = temp;
    }

    for (word, add) in state.iter_mut().zip([a, b, c, d, e]) {
        *word = word.wrapping_add(add);
    }
}

/// The logical function and constant of round `t` (FIPS 180-4, 4.1.1 and 4.2.1).
const fn round_function(t: usize, b: u32, c: u32, d: u32) -> (u32, u32) {
    match t {
        0..20 => ((b & c) | (!b & d), 0x5A82_7999),
        20..40 => (b ^ c ^ d, 0x6ED9_EBA1),
        40..60 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
        _ => (b ^ c ^ d, 0xCA62_C1D6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::GitOid;
    use alloc::format;
    use alloc::string::String;
    use alloc::vec;
    use alloc::vec::Vec;

    /// `digest` as lowercase hex, through the object name's own formatting.
    fn hex(digest: [u8; DIGEST_BYTES]) -> String {
        format!("{}", GitOid::from_bytes(digest))
    }

    #[test]
    fn the_fips_180_4_vectors_hash_as_published() {
        // Tripwire: the NIST example vectors for SHA-1. Catches a wrong constant, rotation, or round function, a
        // length written in bytes rather than bits, and padding that misplaces the length when the message leaves
        // fewer than 9 bytes of its last block (the 448-bit vector, 56 bytes, needs a second padding block).
        assert_eq!(hex(Sha1::digest(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(hex(Sha1::digest(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(
            hex(Sha1::digest(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
        );
        assert_eq!(
            hex(Sha1::digest(
                b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmn\
                  hijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu"
            )),
            "a49b2446a02c645bf419f995b67091253a04a259"
        );
    }

    #[test]
    fn a_million_as_streamed_in_uneven_pieces_hash_as_published() {
        // Tripwire: the NIST million-`a` vector. Catches a streaming update that drops or repeats bytes when a piece
        // ends inside a block, fills the pending block past its end, or counts the length of only the last piece.
        let million = vec![b'a'; 1_000_000];
        let mut sha1 = Sha1::new();
        let mut rest = &million[..];
        for size in [1, 63, 64, 65, 127, 1000, 7].into_iter().cycle() {
            if rest.is_empty() {
                break;
            }
            let (piece, after) = rest.split_at(size.min(rest.len()));
            sha1.update(piece);
            rest = after;
        }
        assert_eq!(hex(sha1.finalize()), "34aa973cd4c4daa4f61eeb2bdbad27316534016f");
    }

    #[test]
    fn every_split_of_a_message_gives_the_digest_of_the_whole() {
        // Catches a pending block mishandled at one particular fill (empty, full, one short of the length's room).
        let message: Vec<u8> = (0..=255).cycle().take(200).collect();
        let whole = Sha1::digest(&message);
        for at in 0..=message.len() {
            let mut sha1 = Sha1::new();
            let (head, tail) = message.split_at(at);
            sha1.update(head);
            sha1.update(tail);
            assert_eq!(sha1.finalize(), whole, "split at {at}");
        }
    }
}

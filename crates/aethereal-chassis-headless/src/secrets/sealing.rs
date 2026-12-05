//! AES-256-GCM, as the vault seals its data key and each entry with it (ADR-0067, §4): a fresh random 96-bit nonce for
//! each seal, and authenticated data binding what the sealed bytes belong to.

use aethereal_data::Plain;
use aws_lc_rs::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::rand;
use zeroize::Zeroizing;

/// The bytes AES-256-GCM's tag adds to what it seals.
const TAG_BYTES: usize = 16;

/// Bytes sealed under a key: the nonce they were sealed with, and their ciphertext with its tag after it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.headless.secrets.sealed")]
pub struct Sealed {
    pub nonce: [u8; NONCE_LEN],
    pub ciphertext: Vec<u8>,
}

/// Why bytes were not sealed or opened: the system's randomness failed, or what was opened did not authenticate under
/// its key and authenticated data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unsealed;

/// `key`, as AES-256-GCM takes it.
fn keyed(key: &[u8; 32]) -> Result<LessSafeKey, Unsealed> {
    Ok(LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).map_err(|_| Unsealed)?))
}

/// `plain` sealed under `key`, binding `aad`, with a fresh random nonce. The plain bytes are copied once into a buffer
/// with room for the tag, and sealed there in place, so no copy of them is left behind.
pub fn seal(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> Result<Sealed, Unsealed> {
    let mut nonce = [0; NONCE_LEN];
    rand::fill(&mut nonce).map_err(|_| Unsealed)?;
    let mut ciphertext = Vec::with_capacity(plain.len() + TAG_BYTES);
    ciphertext.extend_from_slice(plain);
    let tag = keyed(key)?
        .seal_in_place_separate_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad), &mut ciphertext)
        .map_err(|_| Unsealed)?;
    ciphertext.extend_from_slice(tag.as_ref());

    Ok(Sealed { nonce, ciphertext })
}

/// The bytes `sealed` holds, opened under `key` and authenticated with `aad`, in a buffer wiped as it is dropped.
pub fn open(key: &[u8; 32], aad: &[u8], sealed: &Sealed) -> Result<Zeroizing<Vec<u8>>, Unsealed> {
    let mut opened = Zeroizing::new(sealed.ciphertext.clone());
    let plain = keyed(key)?
        .open_in_place(Nonce::assume_unique_for_key(sealed.nonce), Aad::from(aad), &mut opened)
        .map_err(|_| Unsealed)?
        .len();
    opened.truncate(plain);

    Ok(opened)
}

/// 32 bytes of the system's randomness, wiped as they are dropped: a fresh data key.
pub fn fresh_key() -> Result<Zeroizing<[u8; 32]>, Unsealed> {
    let mut key = Zeroizing::new([0; 32]);
    rand::fill(key.as_mut_slice()).map_err(|_| Unsealed)?;

    Ok(key)
}

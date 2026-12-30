//! The guest ABI a prebuilt libraries bundle was built with, read from its sidecar and compared with this host's
//! (ADR-0071).

use aethereal_actor::GUEST_ABI_HASH;
use std::fmt;

/// What a guest and its host must agree on, as `cargo xtask pack-sabi-base` records it in the sidecar's `[abi]` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiStamp {
    /// The [`GUEST_ABI_HASH`] of the guest SDK in the bundle.
    pub guest_abi_hash: u64,
}

impl AbiStamp {
    /// The ABI this binary runs guests with.
    pub const HOST: Self = Self { guest_abi_hash: GUEST_ABI_HASH };

    /// The stamp a sidecar's `[abi]` table holds: none when the table or its hash is missing or does not read.
    #[must_use]
    pub fn read(sidecar: &toml::Table) -> Option<Self> {
        let abi = sidecar.get("abi")?.as_table()?;
        let guest_abi_hash = hash(abi.get("guest_abi_hash")?.as_str()?)?;

        Some(Self { guest_abi_hash })
    }
}

/// The hash `text` writes as `0x` and 16 hex digits: none for text of any other form.
fn hash(text: &str) -> Option<u64> {
    let digits = text.strip_prefix("0x")?;

    // `from_str_radix` alone also reads a sign, and a hash cut short.
    let is_whole = digits.len() == 16;
    let is_hex = digits.bytes().all(|digit| digit.is_ascii_hexdigit());
    if !is_whole || !is_hex {
        return None;
    }

    u64::from_str_radix(digits, 16).ok()
}

/// Displays the hash of a bundle's stamp beside the host's.
#[derive(Debug, Clone, Copy)]
pub struct AbiDifference<'a> {
    pub bundle: &'a AbiStamp,
    pub host: &'a AbiStamp,
}

impl fmt::Display for AbiDifference<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (bundle, host) = (self.bundle.guest_abi_hash, self.host.guest_abi_hash);

        write!(f, "guest_abi_hash bundle={bundle:#018x} host={host:#018x}")
    }
}

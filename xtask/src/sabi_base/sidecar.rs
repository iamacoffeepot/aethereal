//! What `<bundle>.sources.toml` says of the bundle it lies beside: the guest ABI its libraries were built with, and the
//! digest of each workspace crate packed (ADR-0071).

use crate::failure::Failure;
use aethereal_actor::GUEST_ABI_HASH;
use std::collections::BTreeMap;

/// The guest ABI a bundle's libraries were built with, as the sidecar's `[abi]` table records it.
///
/// Bloomery reads the same names in its seed, and compares them with its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiStamp {
    /// The [`GUEST_ABI_HASH`] of the guest SDK packed.
    pub guest_abi_hash: u64,
}

impl AbiStamp {
    /// The ABI of the workspace this tool was built from.
    pub const WORKSPACE: Self = Self { guest_abi_hash: GUEST_ABI_HASH };

    /// Its table: the hash in hex, as its 64 bits do not fit a TOML integer.
    fn table(&self) -> toml::Table {
        let hash = self.guest_abi_hash;
        let mut table = toml::Table::new();
        table.insert(String::from("guest_abi_hash"), toml::Value::String(format!("{hash:#018x}")));

        table
    }
}

/// The sidecar's text: `[abi]`, then `[crates]` when any workspace crate was packed.
pub fn render(abi: &AbiStamp, crate_digests: &BTreeMap<String, String>) -> Result<String, Failure> {
    let mut root = toml::Table::new();
    root.insert(String::from("abi"), toml::Value::Table(abi.table()));
    if !crate_digests.is_empty() {
        let digests = crate_digests.iter().map(|(path, digest)| (path.clone(), toml::Value::String(digest.clone())));
        root.insert(String::from("crates"), toml::Value::Table(digests.collect()));
    }

    toml::to_string_pretty(&root).map_err(|error| Failure::new(format_args!("sidecar: {error}")))
}

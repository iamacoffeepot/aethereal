//! What `<bundle>.sources.toml` says of the bundle it lies beside: the guest ABI its libraries were built with, and the
//! digest of each workspace crate packed (ADR-0071).

use crate::failure::Failure;
use aethereal_actor::Fault;
use aethereal_actor::records::{ItemHead, OutHead};
use aethereal_data::KindId;
use std::collections::BTreeMap;

/// The guest ABI a bundle's libraries were built with, as the sidecar's `[abi]` table records it.
///
/// Bloomery reads the same names in its seed, and compares them with its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiStamp {
    /// How many bytes the head of a guest's out buffer is.
    pub out_head_bytes: usize,
    /// How many bytes the head of an inbox item is.
    pub item_head_bytes: usize,
    /// The kind id of a turn's fault.
    pub fault_kind_id: KindId,
}

impl AbiStamp {
    /// The ABI of the workspace this tool was built from.
    pub const WORKSPACE: Self =
        Self { out_head_bytes: OutHead::BYTES, item_head_bytes: ItemHead::BYTES, fault_kind_id: KindId::of::<Fault>() };

    /// Its table: counts as integers, and the id in hex, as its 64 bits do not fit a TOML integer.
    fn table(&self) -> Result<toml::Table, Failure> {
        let fault_kind_id = u64::from_le_bytes(self.fault_kind_id.plain_bytes());
        let mut table = toml::Table::new();
        table.insert(String::from("out_head_bytes"), integer(self.out_head_bytes)?);
        table.insert(String::from("item_head_bytes"), integer(self.item_head_bytes)?);
        table.insert(String::from("fault_kind_id"), toml::Value::String(format!("{fault_kind_id:#018x}")));

        Ok(table)
    }
}

/// `count` as a TOML integer.
fn integer(count: usize) -> Result<toml::Value, Failure> {
    let count = i64::try_from(count).map_err(|error| Failure::new(format_args!("sidecar: {error}")))?;

    Ok(toml::Value::Integer(count))
}

/// The sidecar's text: `[abi]`, then `[crates]` when any workspace crate was packed.
pub fn render(abi: &AbiStamp, crate_digests: &BTreeMap<String, String>) -> Result<String, Failure> {
    let mut root = toml::Table::new();
    root.insert(String::from("abi"), toml::Value::Table(abi.table()?));
    if !crate_digests.is_empty() {
        let digests = crate_digests.iter().map(|(path, digest)| (path.clone(), toml::Value::String(digest.clone())));
        root.insert(String::from("crates"), toml::Value::Table(digests.collect()));
    }

    toml::to_string_pretty(&root).map_err(|error| Failure::new(format_args!("sidecar: {error}")))
}

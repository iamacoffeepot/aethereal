//! The guest ABI a prebuilt libraries bundle was built with, read from its sidecar and compared with this host's
//! (ADR-0071).

use aethereal_actor::Fault;
use aethereal_actor::records::{ItemHead, OutHead};
use aethereal_data::KindId;
use std::fmt;

/// What a guest and its host must agree on, as `cargo xtask pack-sabi-base` records it in the sidecar's `[abi]` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AbiStamp {
    /// How many bytes the head of a guest's out buffer is.
    pub out_head_bytes: u64,
    /// How many bytes the head of an inbox item is.
    pub item_head_bytes: u64,
    /// The 64 bits of the kind id of a turn's fault.
    pub fault_kind_id: u64,
}

impl AbiStamp {
    /// The ABI this binary runs guests with.
    pub const HOST: Self = Self {
        out_head_bytes: OutHead::BYTES as u64,
        item_head_bytes: ItemHead::BYTES as u64,
        fault_kind_id: u64::from_le_bytes(KindId::of::<Fault>().plain_bytes()),
    };

    /// The stamp a sidecar's `[abi]` table holds: none when the table or any of its fields is missing or does not read.
    #[must_use]
    pub fn read(sidecar: &toml::Table) -> Option<Self> {
        let abi = sidecar.get("abi")?.as_table()?;
        let fault_kind_id = abi.get("fault_kind_id")?.as_str()?.strip_prefix("0x")?;

        Some(Self {
            out_head_bytes: count(abi, "out_head_bytes")?,
            item_head_bytes: count(abi, "item_head_bytes")?,
            fault_kind_id: u64::from_str_radix(fault_kind_id, 16).ok()?,
        })
    }
}

/// The count `abi` holds under `field`.
fn count(abi: &toml::Table, field: &str) -> Option<u64> {
    u64::try_from(abi.get(field)?.as_integer()?).ok()
}

/// Displays each field a bundle's stamp and the host's differ in, with both values.
#[derive(Debug, Clone, Copy)]
pub struct AbiDifference<'a> {
    pub bundle: &'a AbiStamp,
    pub host: &'a AbiStamp,
}

impl fmt::Display for AbiDifference<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { bundle, host } = self;
        let counts = [
            ("out_head_bytes", bundle.out_head_bytes, host.out_head_bytes),
            ("item_head_bytes", bundle.item_head_bytes, host.item_head_bytes),
        ];
        let mut separator = "";
        for (field, bundle, host) in counts {
            if bundle != host {
                write!(f, "{separator}{field} bundle={bundle} host={host}")?;
                separator = ", ";
            }
        }
        if bundle.fault_kind_id != host.fault_kind_id {
            let (bundle, host) = (bundle.fault_kind_id, host.fault_kind_id);
            write!(f, "{separator}fault_kind_id bundle={bundle:#018x} host={host:#018x}")?;
        }

        Ok(())
    }
}

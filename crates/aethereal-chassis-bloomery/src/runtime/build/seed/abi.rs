//! The guest ABI a prebuilt libraries bundle was built with, delegating parsing and formatting to the shared
//! `aethereal_bloomery_build::sidecar` seam (ADR-0071).

use aethereal_actor::GUEST_ABI_HASH;
pub use aethereal_bloomery_build::sidecar::{AbiDifference, AbiStamp};

/// The guest ABI stamp this Bloomery host binary runs guests with.
pub const HOST_ABI: AbiStamp = AbiStamp { guest_abi_hash: GUEST_ABI_HASH };

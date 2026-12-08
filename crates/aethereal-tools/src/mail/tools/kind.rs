//! The root's kind, the same in every build of the crate (ADR-0006).

use super::Tools;
use aethereal_data::KindId;

#[test]
fn the_root_s_kind_is_the_same_with_and_without_host() {
    // Catches a field of the root's state gated on a feature, or a second struct named for it in a build without
    // `host`: a guest that lists the root in its `depends` would then name a kind its host has none of, and be refused.
    // Tripwire: the id of the root's name and its state's layout, the same under `--features mail` and `host`.
    assert_eq!(u64::from_le_bytes(KindId::of::<Tools>().plain_bytes()), 0xcaf7_22f0_ac74_4b63);
}

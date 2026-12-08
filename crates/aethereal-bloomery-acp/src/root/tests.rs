use super::AcpSessions;
use aethereal_data::KindId;

#[test]
fn the_root_s_kind_is_the_same_with_and_without_host() {
    // Catches a field of the root's state gated on a feature, or a second struct named for it in a build without
    // `host`: a guest that lists `AcpSessions` in its `depends` would name a kind its host has none of, and be refused.
    // Tripwire: the id of the root's name and its state's layout, the same with and without `host`.
    assert_eq!(u64::from_le_bytes(KindId::of::<AcpSessions>().plain_bytes()), 0x9183_b4b2_ab76_5685);
}

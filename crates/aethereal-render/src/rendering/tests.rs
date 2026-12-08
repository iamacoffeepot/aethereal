use crate::Renderer;
use aethereal_data::KindId;

#[test]
fn the_renderer_s_kind_is_the_same_with_and_without_host() {
    // Catches a field of the renderer's state gated on a feature, a resource it holds laid out by what it is, or an
    // erased copy of its state laid out apart from the written one: a guest built without `host` that lists `Renderer`
    // in its `depends` would name a kind its host has none of, and every actor of it be refused where it is made.
    // Tripwire: the id of the renderer's name and its state's layout, the same with and without `host`, which
    // `cargo xtask check` builds and tests both ways.
    assert_eq!(u64::from_le_bytes(KindId::of::<Renderer>().plain_bytes()), 0x3261_0c4d_853d_c345);
}

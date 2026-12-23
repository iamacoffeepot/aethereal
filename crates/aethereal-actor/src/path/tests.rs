use super::*;
use crate::{Declared, Fault};
use crate::{actor, section};
use aethereal_data::Plain;
use alloc::vec::Vec;

/// A tell, sent at a typed path.
#[derive(Plain)]
#[kind(name = "aether.test.order")]
struct Order;

/// An actor named `name`, keyed by `key`, standing beneath `parent`, that handles orders and depends on `depends`.
macro_rules! actor {
    ($name:ident, $named:literal, $key:ty, $parent:ty, $depends:ty) => {
        #[derive(Plain)]
        #[kind(name = $named)]
        struct $name;

        #[actor(key = $key, parent = $parent, depends($depends))]
        impl $name {
            fn begin(config: $name) -> Result<Self, Fault> {
                Ok(config)
            }

            #[tell]
            fn order(&mut self, _: Order) -> Result<(), Fault> {
                Ok(())
            }
        }
    };
}

actor!(World, "aether.test.world", (), Top, ());
actor!(Army, "aether.test.army", u64, World, ());
actor!(Hud, "aether.test.hud", (), Army, ());
actor!(Squad, "aether.test.squad", u64, Hud, ());
actor!(Teller, "aether.test.teller", (), Top, (Squad,));

#[test]
fn a_path_names_its_segments_from_the_root_each_key_at_its_segment() {
    // Catches segments filled in leaf first, a key put at a segment other than its own, and a singleton given one.
    let squad = path::<Squad>((3, 7));
    let world = path::<World>(());

    let expected = ActorPath::new("aether.test.world/aether.test.army:3/aether.test.hud/aether.test.squad:7");
    assert_eq!(squad.names(), &expected);
    assert_eq!(world.names(), &ActorPath::new("aether.test.world"));
}

#[test]
fn a_dependency_at_a_typed_path_reads_back_from_a_guests_section() {
    // Catches the writer of a guest's section and the types a host reads it as drifting apart for a type depended on at a
    // typed path: a segment dropped or read in another order, or a keyed one read as a singleton (ADR-0015, ADR-0022).
    const TYPES: &[&Declared] = &[Declared::of::<Teller>()];
    const ROOM: usize = section::room(TYPES);
    const LEN: usize = section::len::<ROOM>(TYPES);
    const BYTES: [u8; LEN] = section::bytes::<LEN, ROOM>(TYPES);

    let mut budget = aethereal_data::Budget::new(1 << 16);
    let Ok(made) = aethereal_data::from_bytes::<Vec<section::Made>>(&BYTES, &mut budget) else {
        panic!("a section reads back");
    };

    let built: Vec<crate::DeclaredRef> = made.iter().map(section::Made::to_declared).collect();
    let borrowed: Vec<&Declared> = built.iter().map(crate::DeclaredRef::as_declared).collect();
    assert_eq!(borrowed, TYPES);
}

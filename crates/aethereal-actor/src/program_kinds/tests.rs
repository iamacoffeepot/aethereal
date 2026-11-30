//! The program's kinds' tests: which types' kinds a program holds, and which modules it refuses for them.

use super::*;
use crate::section::kinds;
use crate::{Anywhere, Fault, actor};
use aethereal_data::{Kind, Plain};
use alloc::vec::Vec;

/// A peep, which a brood answers with a chirp.
#[derive(Plain)]
#[kind(name = "aether.test.peep")]
struct Peep;

/// What a brood answers a peep with.
#[derive(Plain)]
#[kind(name = "aether.test.chirp")]
struct Chirp;

/// A kind no type here handles or answers, whose id stands for another layout of the kinds that are.
#[derive(Plain)]
#[kind(name = "aether.test.stray")]
struct Stray;

/// A root that handles nothing, and spawns a brood.
#[derive(Plain)]
#[kind(name = "aether.test.nest")]
struct Nest;

#[actor(spawns(Brood))]
impl Nest {
    fn begin(nest: Nest) -> Result<Self, Fault> {
        Ok(nest)
    }
}

/// A type only a nest, or a brood, spawns, which answers a peep with a chirp.
#[derive(Plain)]
#[kind(name = "aether.test.brood")]
struct Brood;

#[actor(key = u64, parent = Anywhere, spawns(Brood))]
impl Brood {
    fn begin(brood: Brood) -> Result<Self, Fault> {
        Ok(brood)
    }

    #[request]
    fn peep(&mut self, _: Peep) -> Result<Chirp, Fault> {
        Ok(Chirp)
    }
}

/// What a module whose section lists `pairs`, each a key and an id, was built with.
fn built_with(pairs: &[(KindKey, KindId)]) -> BuiltWith {
    let section: Vec<u8> =
        pairs.iter().flat_map(|(key, id)| key.plain_bytes().into_iter().chain(id.plain_bytes())).collect();
    let Ok(built) = kinds::read(&section, &[]) else {
        panic!("a section of whole pairs reads");
    };

    built
}

#[test]
fn a_type_a_root_only_spawns_gives_the_program_the_kinds_it_handles_and_answers() {
    // Catches a walk that stops at the root, leaves out the kind a handler answers with, or never ends on a type that
    // spawns its own type; and a check that refuses a module built with the program's own layout.
    let mut program = ProgramKinds::default();
    program.hold(Declared::of::<Nest>());

    let other = KindId::of::<Stray>();
    let peep = program.admit(&built_with(&[(Peep::KEY, other)]));
    let chirp = program.admit(&built_with(&[(Chirp::KEY, other)]));
    let same = program.admit(&built_with(&[(Peep::KEY, KindId::of::<Peep>()), (Chirp::KEY, KindId::of::<Chirp>())]));

    let refused = (Err(Unfit::OtherLayout(Peep::NAME)), Err(Unfit::OtherLayout(Chirp::NAME)), Ok(()));
    assert_eq!((peep, chirp, same), refused);
}

//! The layout of a state `#[kind(erase(without = "…"))]` writes, in either build (ADR-0006, ADR-0010).
//!
//! `written::State` keeps what it holds as written, as the builds with its feature do; `stand_in::State` is the same
//! state with each wrapper wrapping what erasing writes, spelled out by hand; and `erased::State` is the same state as
//! the attribute erases it wherever `guest` is off, so its id is the one a build without the feature computes. What
//! only the written copy names is imported for the builds that hold it, as the erased copy leaves it unused.

use crate::{Resource, StateSchema};
use aethereal_data::{KindId, Plain};

/// A resource the erased build lacks.
pub struct Gpu;

impl Resource for Gpu {}

/// An actor type the erased build lacks.
pub struct Worker;

/// What the states are told, and answer, through the references they hold.
#[derive(Plain)]
#[kind(name = "aether.test.erased.told")]
pub struct Told;

mod written {
    use super::Told;
    use crate::{ActorRef, Given, Handle, Held, ProtocolRef, Subscribers};
    use aethereal_data::Bound;
    use alloc::collections::BTreeMap;
    use alloc::vec::Vec;
    // What only the state as written names, as erasing rewrites what each wrapper wraps.
    #[cfg(feature = "std")]
    use {
        super::{Gpu, Worker},
        crate::Controller,
    };

    #[aethereal_data::kind(name = "aether.test.erased.state", erase(without = "std"))]
    #[derive(Bound)]
    pub struct State {
        pub gpu: Handle<Gpu>,
        pub given: Option<Given<Gpu>>,
        pub held: Vec<(u64, Held<Told>)>,
        pub workers: BTreeMap<u64, Vec<ActorRef<Worker>>>,
        pub controllers: BTreeMap<u64, Vec<Handle<Controller<Gpu>>>>,
        pub listener: ProtocolRef<(Told,)>,
        pub subscribers: Subscribers<(Told,)>,
    }
}

mod erased {
    use super::Told;
    use crate::{ActorRef, Given, Handle, Held, ProtocolRef, Subscribers};
    use aethereal_data::Bound;
    use alloc::collections::BTreeMap;
    use alloc::vec::Vec;
    // What only the state as written names, as erasing rewrites what each wrapper wraps.
    #[cfg(feature = "guest")]
    use {
        super::{Gpu, Worker},
        crate::Controller,
    };

    #[aethereal_data::kind(name = "aether.test.erased.state", erase(without = "guest"))]
    #[derive(Bound)]
    pub struct State {
        pub gpu: Handle<Gpu>,
        pub given: Option<Given<Gpu>>,
        pub held: Vec<(u64, Held<Told>)>,
        pub workers: BTreeMap<u64, Vec<ActorRef<Worker>>>,
        pub controllers: BTreeMap<u64, Vec<Handle<Controller<Gpu>>>>,
        pub listener: ProtocolRef<(Told,)>,
        pub subscribers: Subscribers<(Told,)>,
    }
}

mod stand_in {
    use super::Told;
    use crate::{ActorRef, Erased, Given, Handle, Held, ProtocolRef, Subscribers};
    use aethereal_data::Bound;
    use alloc::collections::BTreeMap;
    use alloc::vec::Vec;

    #[derive(Bound)]
    #[kind(name = "aether.test.erased.state")]
    pub struct State {
        pub gpu: Handle<Erased>,
        pub given: Option<Given<Erased>>,
        pub held: Vec<(u64, Held<()>)>,
        pub workers: BTreeMap<u64, Vec<ActorRef<()>>>,
        pub controllers: BTreeMap<u64, Vec<Handle<Erased>>>,
        pub listener: ProtocolRef<(Told,)>,
        pub subscribers: Subscribers<(Told,)>,
    }
}

#[test]
fn an_erased_state_has_the_kind_of_the_state_as_written() {
    // Catches a wrapper erasing rewrites whose layout follows what it wraps, and a reference to a protocol rewritten,
    // either of which would give a guest built without the feature a kind its host has none of.
    let written = KindId::of::<written::State>();

    assert!(written.same(KindId::of::<stand_in::State>()));
    assert!(written.same(KindId::of::<erased::State>()));
}

#[test]
fn an_erased_state_is_read_by_the_schema_of_the_state_as_written() {
    // Catches an erased state whose field names or shapes differ from the written one's: a state taken out of the
    // host's actor is read field by field by its schema (ADR-0054).
    let written_schema = StateSchema::of::<written::State>();
    let stand_in_schema = StateSchema::of::<stand_in::State>();
    let erased_schema = StateSchema::of::<erased::State>();

    assert_eq!(written_schema.nodes(), stand_in_schema.nodes());
    assert_eq!(written_schema.nodes(), erased_schema.nodes());
}

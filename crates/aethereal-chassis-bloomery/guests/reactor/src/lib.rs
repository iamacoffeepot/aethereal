//! A bundle of reactors the headless chassis's tests run under its reactor executor: one that requests a program on
//! what a view answers, one that answers pings from a view, one that loops, one that greets each time its host boots,
//! and one for each way a reaction fails,
//! burning its fuel, outgrowing its memory, trapping, staging what it emits nothing to cite, and querying a view it
//! does not declare (ADR-0065).
//!
//! Built with the cfg `reactor_v2`, it is the reactors' second version, built against the views' second: each queries
//! the ledger's second query, and says it is the second.

#![no_std]

extern crate alloc;

use aethereal_bloomery_effects::lifecycle::Booted;
use aethereal_bloomery_journal::{Blob, Entry, Ref};
use aethereal_bloomery_program::FaultError;
use aethereal_bloomery_reactor::{
    Artifact, ConfigSpec, EmissionSet, Event, ListsView, OnReaction, Queries, Reactor, ReactorEnv, ReactorName,
    Request, Requests, dispatch_reaction,
};
use aethereal_data::{Migrate, Plain, text};
use aethereal_guest_program::{Double, Doubled, Number};
use aethereal_guest_view::{HOARD_BYTES, Ledger, Poke};
use alloc::vec;
use core::hint::black_box;

/// An order to request the program `double` of the bundle `programs` on the ledger's total.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "test.reactor_guest.order")]
pub struct Order {
    pub programs: Ref<Blob>,
}

/// A number the echo answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "test.reactor_guest.ping")]
pub struct Ping {
    pub value: u32,
}

/// The echo's answer to a [`Ping`]: its number, the ledger's total it saw, and the version of the echo that saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_guest.pong")]
pub struct Pong {
    pub value: u32,
    pub seen: u64,
    pub version: u32,
}

/// An event the looper answers with another, one greater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "test.reactor_guest.loop")]
pub struct Loop {
    pub value: u32,
}

/// What the orphan emits beside the number it stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_guest.ack")]
pub struct Ack;

/// This version of the reactors.
#[cfg(not(reactor_v2))]
pub const VERSION: u32 = 1;
/// This version of the reactors.
#[cfg(reactor_v2)]
pub const VERSION: u32 = 2;

/// The ledger's total, as this version asks it.
#[cfg(not(reactor_v2))]
async fn total<R: ListsView<Ledger, I>, E: EmissionSet, C: ConfigSpec, I>(
    env: &mut ReactorEnv<R, E, C>,
) -> Result<u64, FaultError> {
    let aethereal_guest_view::Totalled { total, .. } = env.query::<Ledger>(&aethereal_guest_view::Total).await?;
    Ok(total)
}

/// The ledger's total, as this version asks it.
#[cfg(reactor_v2)]
async fn total<R: ListsView<Ledger, I>, E: EmissionSet, C: ConfigSpec, I>(
    env: &mut ReactorEnv<R, E, C>,
) -> Result<u64, FaultError> {
    let aethereal_guest_view::Summarized { total, .. } = env.query::<Ledger>(&aethereal_guest_view::Summary).await?;
    Ok(total)
}

/// Static configuration artifact for [`BonusEcho`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_guest.bonus")]
pub struct Bonus {
    pub extra: u64,
}

/// On each order, stages the ledger's total as a number and requests the program `double` on it.
#[derive(Default)]
pub struct Doubler;

impl Reactor for Doubler {
    const NAME: ReactorName = ReactorName::new("doubler");
    const DOC: &'static str = if VERSION == 1 {
        "Doubles the total."
    } else {
        "Doubles the total, asked again."
    };

    type Subscribes = (Event<Order>,);
    type Reads = (Ledger,);
    type Emits = (Request<Double>,);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        dispatch_reaction(self, entry, env).await
    }
}

impl OnReaction<Event<Order>> for Doubler {
    async fn on(
        &self,
        _: &Entry,
        Order { programs }: Order,
        env: &mut ReactorEnv<Self::Reads, Self::Emits>,
    ) -> Result<(), FaultError> {
        let value = u32::try_from(total(env).await?).unwrap_or(u32::MAX);
        let number = env.stage(&Number { value })?;
        Ok(env.request::<Double>(programs, number)?)
    }
}

/// Answers each ping with the ledger's total, in its version.
#[derive(Default)]
pub struct Echo;

impl Reactor for Echo {
    const NAME: ReactorName = ReactorName::new("echo");
    const DOC: &'static str = if VERSION == 1 {
        "Echoes pings."
    } else {
        "Echoes pings, asked again."
    };

    type Subscribes = (Event<Ping>,);
    type Reads = (Ledger,);
    type Emits = (Event<Pong>,);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        dispatch_reaction(self, entry, env).await
    }
}

impl OnReaction<Event<Ping>> for Echo {
    async fn on(
        &self,
        _: &Entry,
        Ping { value }: Ping,
        env: &mut ReactorEnv<Self::Reads, Self::Emits>,
    ) -> Result<(), FaultError> {
        let seen = total(env).await?;
        Ok(env.emit(&Pong { value, seen, version: VERSION })?)
    }
}

/// Subscribes to produced [`Doubled`] artifacts (both `Transition` and `Memoized`) and emits a [`Pong`] adding its
/// static [`Bonus::extra`] config.
#[derive(Default)]
pub struct BonusEcho;

impl Reactor for BonusEcho {
    const NAME: ReactorName = ReactorName::new("bonus-echo");

    type Subscribes = (Artifact<Doubled>,);
    type Reads = ();
    type Emits = (Event<Pong>,);
    type Config = Bonus;

    async fn react(
        &self,
        entry: &Entry,
        env: &mut ReactorEnv<Self::Reads, Self::Emits, Self::Config>,
    ) -> Result<(), FaultError> {
        dispatch_reaction(self, entry, env).await
    }
}

impl OnReaction<Artifact<Doubled>> for BonusEcho {
    async fn on(
        &self,
        _: &Entry,
        doubled: Ref<Doubled>,
        env: &mut ReactorEnv<Self::Reads, Self::Emits, Self::Config>,
    ) -> Result<(), FaultError> {
        let Doubled { value } = env.read(doubled).await.map_err(|error| FaultError::new(text!("{error}")))?;
        Ok(env.emit(&Pong { value, seen: u64::from(value) + env.config().extra, version: VERSION })?)
    }
}

/// Answers each loop with another, one greater, which it answers again.
#[derive(Default)]
pub struct Looper;

impl Reactor for Looper {
    const NAME: ReactorName = ReactorName::new("looper");

    type Subscribes = (Event<Loop>,);
    type Reads = ();
    type Emits = (Event<Loop>,);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        dispatch_reaction(self, entry, env).await
    }
}

impl OnReaction<Event<Loop>> for Looper {
    async fn on(
        &self,
        _: &Entry,
        Loop { value }: Loop,
        env: &mut ReactorEnv<Self::Reads, Self::Emits>,
    ) -> Result<(), FaultError> {
        Ok(env.emit(&Loop { value: value + 1 })?)
    }
}

/// The greeter's answer to a [`Booted`]: the moment its host booted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_guest.greeted")]
pub struct Greeted {
    pub started_millis: u64,
}

/// Greets each time its host boots.
#[derive(Default)]
pub struct Greeter;

impl Reactor for Greeter {
    const NAME: ReactorName = ReactorName::new("greeter");

    type Subscribes = (Event<Booted>,);
    type Reads = ();
    type Emits = (Event<Greeted>,);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        dispatch_reaction(self, entry, env).await
    }
}

impl OnReaction<Event<Booted>> for Greeter {
    async fn on(
        &self,
        _: &Entry,
        Booted { started_millis }: Booted,
        env: &mut ReactorEnv<Self::Reads, Self::Emits>,
    ) -> Result<(), FaultError> {
        Ok(env.emit(&Greeted { started_millis })?)
    }
}

/// Loops for ever on each poke.
#[derive(Default)]
pub struct Spinner;

impl Reactor for Spinner {
    const NAME: ReactorName = ReactorName::new("spinner");

    type Subscribes = (Event<Poke>,);
    type Reads = ();
    type Emits = ();
    type Config = ();

    async fn react(&self, _: &Entry, _: &mut ReactorEnv) -> Result<(), FaultError> {
        loop {
            black_box(());
        }
    }
}

/// Allocates [`HOARD_BYTES`] on each poke.
#[derive(Default)]
pub struct Hog;

impl Reactor for Hog {
    const NAME: ReactorName = ReactorName::new("hog");

    type Subscribes = (Event<Poke>,);
    type Reads = ();
    type Emits = (Event<Loop>,);
    type Config = ();

    async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        let held = black_box(vec![1_u8; HOARD_BYTES]).len();
        Ok(env.emit(&Loop { value: u32::try_from(held).unwrap_or(u32::MAX) })?)
    }
}

/// Panics on each poke.
#[derive(Default)]
pub struct Panicker;

impl Reactor for Panicker {
    const NAME: ReactorName = ReactorName::new("panicker");

    type Subscribes = (Event<Poke>,);
    type Reads = ();
    type Emits = ();
    type Config = ();

    async fn react(&self, _: &Entry, _: &mut ReactorEnv) -> Result<(), FaultError> {
        panic!("boom")
    }
}

/// Stages a number on each poke that nothing it emits cites.
#[derive(Default)]
pub struct Orphan;

impl Reactor for Orphan {
    const NAME: ReactorName = ReactorName::new("orphan");

    type Subscribes = (Event<Poke>,);
    type Reads = ();
    type Emits = (Event<Ack>,);
    type Config = ();

    async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        env.stage(&Number { value: 1 })?;
        Ok(env.emit(&Ack)?)
    }
}

/// Queries the ledger on each poke: tests replace its manifest's `reads` with `[]` to verify host enforcement of
/// `UndeclaredView` on real compiled `.wasm` modules.
#[derive(Default)]
pub struct Nosy;

impl Reactor for Nosy {
    const NAME: ReactorName = ReactorName::new("nosy");

    type Subscribes = (Event<Poke>,);
    type Reads = (Ledger,);
    type Emits = ();
    type Config = ();

    async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        total(env).await?;
        Ok(())
    }
}

/// Emits an [`Ack`] on each poke: tests replace its manifest's `emits` with `[]` to verify host enforcement of
/// `UndeclaredEmission` on real compiled `.wasm` modules.
#[derive(Default)]
pub struct Smuggler;

impl Reactor for Smuggler {
    const NAME: ReactorName = ReactorName::new("smuggler");

    type Subscribes = (Event<Poke>,);
    type Reads = ();
    type Emits = (Event<Ack>,);
    type Config = ();

    async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        Ok(env.emit(&Ack)?)
    }
}

#[cfg(feature = "bundle")]
aethereal_bloomery_reactor::reactors!(
    Doubler, Echo, BonusEcho, Looper, Greeter, Spinner, Hog, Panicker, Orphan, Nosy, Smuggler
);

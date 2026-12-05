//! A bundle of reactors the headless chassis's tests run under its reactor executor: one that requests a program on
//! what a view answers, one that answers pings from a view, one that loops, and one for each way a reaction fails,
//! burning its fuel, outgrowing its memory, trapping, staging what it emits nothing to cite, and querying a view it
//! does not declare (ADR-0065).
//!
//! Built with the cfg `reactor_v2`, it is the reactors' second version, built against the views' second: each queries
//! the ledger's second query, and says it is the second.

#![no_std]

extern crate alloc;

use aethereal_data::{Kind, KindKey, Plain};
use aethereal_guest_program::{Double, Number};
use aethereal_guest_view::{HOARD_BYTES, LEDGER, Ledger, Poke, decoded};
use aethereal_mobius_journal::{Blob, Entry, Ref};
use aethereal_mobius_program::FaultError;
use aethereal_mobius_reactor::{Reactor, ReactorEnv, ReactorName, ViewName};
use alloc::vec;
use core::hint::black_box;

/// An order to request the program `double` of the bundle `programs` on the ledger's total.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_guest.order")]
pub struct Order {
    pub programs: Ref<Blob>,
}

/// A number the echo answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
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
async fn total(env: &mut ReactorEnv) -> Result<u64, FaultError> {
    let aethereal_guest_view::Totalled { total, .. } = env.query::<Ledger>(&aethereal_guest_view::Total).await?;
    Ok(total)
}

/// The ledger's total, as this version asks it.
#[cfg(reactor_v2)]
async fn total(env: &mut ReactorEnv) -> Result<u64, FaultError> {
    let aethereal_guest_view::Summarized { total, .. } = env.query::<Ledger>(&aethereal_guest_view::Summary).await?;
    Ok(total)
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
    const SUBSCRIBES: &'static [KindKey] = &[Order::KEY];
    const READS: &'static [ViewName] = &[LEDGER];

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv) -> Result<(), FaultError> {
        let Order { programs } = decoded::<Order>(entry)?;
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
    const SUBSCRIBES: &'static [KindKey] = &[Ping::KEY];
    const READS: &'static [ViewName] = &[LEDGER];

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv) -> Result<(), FaultError> {
        let Ping { value } = decoded::<Ping>(entry)?;
        let seen = total(env).await?;
        Ok(env.emit(&Pong { value, seen, version: VERSION })?)
    }
}

/// Answers each loop with another, one greater, which it answers again.
#[derive(Default)]
pub struct Looper;

impl Reactor for Looper {
    const NAME: ReactorName = ReactorName::new("looper");
    const SUBSCRIBES: &'static [KindKey] = &[Loop::KEY];
    const READS: &'static [ViewName] = &[];

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv) -> Result<(), FaultError> {
        let Loop { value } = decoded::<Loop>(entry)?;
        Ok(env.emit(&Loop { value: value + 1 })?)
    }
}

/// Loops for ever on each poke.
#[derive(Default)]
pub struct Spinner;

impl Reactor for Spinner {
    const NAME: ReactorName = ReactorName::new("spinner");
    const SUBSCRIBES: &'static [KindKey] = &[Poke::KEY];
    const READS: &'static [ViewName] = &[];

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
    const SUBSCRIBES: &'static [KindKey] = &[Poke::KEY];
    const READS: &'static [ViewName] = &[];

    async fn react(&self, _: &Entry, env: &mut ReactorEnv) -> Result<(), FaultError> {
        let held = black_box(vec![1_u8; HOARD_BYTES]).len();
        Ok(env.emit(&Loop { value: u32::try_from(held).unwrap_or(u32::MAX) })?)
    }
}

/// Panics on each poke.
#[derive(Default)]
pub struct Panicker;

impl Reactor for Panicker {
    const NAME: ReactorName = ReactorName::new("panicker");
    const SUBSCRIBES: &'static [KindKey] = &[Poke::KEY];
    const READS: &'static [ViewName] = &[];

    async fn react(&self, _: &Entry, _: &mut ReactorEnv) -> Result<(), FaultError> {
        panic!("boom")
    }
}

/// Stages a number on each poke that nothing it emits cites.
#[derive(Default)]
pub struct Orphan;

impl Reactor for Orphan {
    const NAME: ReactorName = ReactorName::new("orphan");
    const SUBSCRIBES: &'static [KindKey] = &[Poke::KEY];
    const READS: &'static [ViewName] = &[];

    async fn react(&self, _: &Entry, env: &mut ReactorEnv) -> Result<(), FaultError> {
        env.stage(&Number { value: 1 })?;
        Ok(env.emit(&Ack)?)
    }
}

/// Queries the ledger on each poke, which it does not declare it reads.
#[derive(Default)]
pub struct Nosy;

impl Reactor for Nosy {
    const NAME: ReactorName = ReactorName::new("nosy");
    const SUBSCRIBES: &'static [KindKey] = &[Poke::KEY];
    const READS: &'static [ViewName] = &[];

    async fn react(&self, _: &Entry, env: &mut ReactorEnv) -> Result<(), FaultError> {
        total(env).await?;
        Ok(())
    }
}

#[cfg(feature = "bundle")]
aethereal_mobius_reactor::reactors!(Doubler, Echo, Looper, Spinner, Hog, Panicker, Orphan, Nosy);

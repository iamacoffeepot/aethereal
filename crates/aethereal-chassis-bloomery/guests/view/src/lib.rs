//! A bundle of views the headless chassis's tests run under its view executor: a ledger that folds bumps and the
//! results of the program a reactor requests, a sum that changes with its version, and one view for each way a view
//! fails, burning its fuel, outgrowing its memory, and trapping as it folds or as it answers (ADR-0065).
//!
//! Built with the cfg `reactor_v2`, it is the views' second version: the ledger answers another query, of other kinds,
//! and the sum is scaled by ten.

#![no_std]

extern crate alloc;

use aethereal_bloomery_journal::{Entry, Ref};
use aethereal_bloomery_program::{FaultError, decode};
use aethereal_bloomery_reactor::{Artifact, Event, OnFold, View, ViewEnv, ViewName, dispatch_fold};
use aethereal_data::{Migrate, Plain, text, to_bytes};
use aethereal_guest_program::Doubled;
use alloc::vec;
use alloc::vec::Vec;
use core::hint::black_box;

/// A number added to the ledger and the sum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "test.reactor_guest.bump")]
pub struct Bump {
    pub by: u32,
}

/// An event every failing view folds, and every failing reactor reacts to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "test.reactor_guest.poke")]
pub struct Poke;

/// The ledger's query, in its first version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_guest.total")]
pub struct Total;

/// The ledger's answer, in its first version: the sum of its bumps, and the last number the program doubled to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_guest.totalled")]
pub struct Totalled {
    pub total: u64,
    pub doubled: u32,
}

/// The ledger's query, in its second version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_guest.summary")]
pub struct Summary;

/// The ledger's answer, in its second version: what the first answers, and how many bumps it folded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_guest.summarized")]
pub struct Summarized {
    pub total: u64,
    pub doubled: u32,
    pub bumps: u32,
}

/// The sum's query.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_guest.scale")]
pub struct Scale;

/// The sum's answer: its bumps, each scaled by its version's factor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_guest.scaled")]
pub struct Scaled {
    pub total: u64,
}

/// Serialized snapshot payload for [`Ledger`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor_guest.ledger_snapshot")]
struct LedgerSnapshot {
    total: u64,
    doubled: u32,
    bumps: u32,
}

/// Folds each bump into its total, and each run of the program `double` into the number it doubled to, which it reads
/// from the journal.
#[derive(Default)]
pub struct Ledger {
    total: u64,
    doubled: u32,
    bumps: u32,
}

impl Ledger {
    fn encode_snapshot(&self) -> Option<Vec<u8>> {
        to_bytes(&LedgerSnapshot { total: self.total, doubled: self.doubled, bumps: self.bumps }).ok()
    }

    fn decode_snapshot(&mut self, bytes: &[u8]) -> Result<(), FaultError> {
        let state: LedgerSnapshot =
            decode(bytes).map_err(|error| FaultError::new(text!("corrupt ledger snapshot: {error}")))?;
        self.total = state.total;
        self.doubled = state.doubled;
        self.bumps = state.bumps;
        Ok(())
    }
}

/// The ledger's name, in both versions.
pub const LEDGER: ViewName = ViewName::new("ledger");

impl OnFold<Event<Bump>> for Ledger {
    async fn on(&mut self, _: &Entry, Bump { by }: Bump, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.total += u64::from(by);
        self.bumps += 1;
        Ok(())
    }
}

/// Reads the result of a run of `double`, run now or reused.
impl OnFold<Artifact<Doubled>> for Ledger {
    async fn on(&mut self, _: &Entry, result: Ref<Doubled>, env: &mut ViewEnv) -> Result<(), FaultError> {
        let Doubled { value } = env.read(result).await.map_err(|error| FaultError::new(text!("{error}")))?;
        self.doubled = value;
        Ok(())
    }
}

#[cfg(not(reactor_v2))]
impl View for Ledger {
    const NAME: ViewName = LEDGER;
    const DOC: &'static str = "Sums bumps, and keeps what the program last doubled to.";

    type Subscribes = (Event<Bump>, Artifact<Doubled>);
    type Query = Total;
    type Answer = Totalled;

    async fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
        dispatch_fold(self, entry, env).await
    }

    fn query(&self, _: &Total) -> Result<Totalled, FaultError> {
        Ok(Totalled { total: self.total, doubled: self.doubled })
    }

    fn snapshot(&self) -> Option<Vec<u8>> {
        self.encode_snapshot()
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<(), FaultError> {
        self.decode_snapshot(bytes)
    }
}

#[cfg(reactor_v2)]
impl View for Ledger {
    const NAME: ViewName = LEDGER;
    const DOC: &'static str = "Sums bumps, counts them, and keeps what the program last doubled to.";

    type Subscribes = (Event<Bump>, Artifact<Doubled>);
    type Query = Summary;
    type Answer = Summarized;

    async fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
        dispatch_fold(self, entry, env).await
    }

    fn query(&self, _: &Summary) -> Result<Summarized, FaultError> {
        Ok(Summarized { total: self.total, doubled: self.doubled, bumps: self.bumps })
    }

    fn snapshot(&self) -> Option<Vec<u8>> {
        self.encode_snapshot()
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<(), FaultError> {
        self.decode_snapshot(bytes)
    }
}

/// What each bump is multiplied by in this version of the sum.
#[cfg(not(reactor_v2))]
pub const SCALE: u64 = 1;
/// What each bump is multiplied by in this version of the sum.
#[cfg(reactor_v2)]
pub const SCALE: u64 = 10;

/// Sums each bump, times [`SCALE`]: an answer says which version gave it.
#[derive(Default)]
pub struct ScaledSum {
    total: u64,
}

impl View for ScaledSum {
    const NAME: ViewName = ViewName::new("scaled");
    const DOC: &'static str = if SCALE == 1 {
        "Sums bumps."
    } else {
        "Sums bumps, times ten."
    };
    type Subscribes = (Event<Bump>,);
    type Query = Scale;
    type Answer = Scaled;

    async fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
        dispatch_fold(self, entry, env).await
    }

    fn query(&self, _: &Scale) -> Result<Scaled, FaultError> {
        Ok(Scaled { total: self.total })
    }
}

impl OnFold<Event<Bump>> for ScaledSum {
    async fn on(&mut self, _: &Entry, Bump { by }: Bump, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.total += u64::from(by) * SCALE;
        Ok(())
    }
}

/// Loops for ever on each poke.
#[derive(Default)]
pub struct Spinning;

impl View for Spinning {
    const NAME: ViewName = ViewName::new("spinning");

    type Subscribes = (Event<Poke>,);
    type Query = Scale;
    type Answer = Scaled;

    async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        loop {
            black_box(());
        }
    }

    fn query(&self, _: &Scale) -> Result<Scaled, FaultError> {
        Ok(Scaled { total: 0 })
    }
}

/// The bytes a hoarding view or reactor allocates: more than any test lets a module's memory grow to.
pub const HOARD_BYTES: usize = 64 << 20;

/// Allocates [`HOARD_BYTES`] on each poke.
#[derive(Default)]
pub struct Hoarding {
    held: usize,
}

impl View for Hoarding {
    const NAME: ViewName = ViewName::new("hoarding");

    type Subscribes = (Event<Poke>,);
    type Query = Scale;
    type Answer = Scaled;

    async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.held += black_box(vec![1_u8; HOARD_BYTES]).len();
        Ok(())
    }

    fn query(&self, _: &Scale) -> Result<Scaled, FaultError> {
        Ok(Scaled { total: self.held as u64 })
    }
}

/// Panics on each poke.
#[derive(Default)]
pub struct Panicking;

impl View for Panicking {
    const NAME: ViewName = ViewName::new("panicking");

    type Subscribes = (Event<Poke>,);
    type Query = Scale;
    type Answer = Scaled;

    async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        panic!("boom")
    }

    fn query(&self, _: &Scale) -> Result<Scaled, FaultError> {
        Ok(Scaled { total: 0 })
    }
}

/// Folds nothing, and panics on each query.
#[derive(Default)]
pub struct Shattering;

impl View for Shattering {
    const NAME: ViewName = ViewName::new("shattering");

    type Subscribes = (Event<Poke>,);
    type Query = Scale;
    type Answer = Scaled;

    async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        Ok(())
    }

    fn query(&self, _: &Scale) -> Result<Scaled, FaultError> {
        panic!("shattered")
    }
}

#[cfg(feature = "bundle")]
aethereal_bloomery_reactor::views!(Ledger, ScaledSum, Spinning, Hoarding, Panicking, Shattering);

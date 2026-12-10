//! Cancelling a store's WebAssembly from another thread without a ticker: every engine the host makes checks its epoch
//! (`epoch_interruption`), which nothing moves but a cancel, so a healthy run pays one load and compare at each loop
//! head and function entry and never wakes (ADR-0071).
//!
//! A cancel sets its run's flag and moves its engine's epoch on by one, a single atomic add. Every store of the engine
//! then reaches its deadline at its next check and asks its callback: the cancelled store's finds its flag set and
//! unwinds with [`Cancelled`], and every other store's finds its own clear and runs on to the next tick, so a cancel
//! interrupts its sibling stores for one callback alone.
//!
//! A store made on an engine that checks its epoch starts with a deadline that has already passed, and traps at its
//! first check unless armed: so every store the host makes is armed as it is made, by [`arm_epoch`] when something may
//! cancel it, else by [`ride_epochs`].

use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{self, AtomicBool, Ordering};
use wasmtime::{Engine, Store, UpdateDeadline};

/// What cancels one store's WebAssembly: its flag, which the store's epoch callback reads, and the engine whose epoch a
/// cancel moves. Cloning it shares the flag.
#[derive(Clone)]
pub struct EpochCanceller {
    /// Whether the store was cancelled. An atomic, as the store's WebAssembly reads it on the thread it runs on while
    /// whatever cancels it, a dropped job's future, sets it on another, apart from any mail.
    cancelled: Arc<AtomicBool>,
    engine: Engine,
}

impl EpochCanceller {
    /// A canceller of a store of `engine`, not yet cancelled.
    #[must_use]
    pub fn new(engine: &Engine) -> Self {
        Self { cancelled: Arc::new(AtomicBool::new(false)), engine: engine.clone() }
    }

    /// Cancels the store this arms: it unwinds with [`Cancelled`] at its next epoch check, or as it is armed when it
    /// has not been yet. Cancelling again moves the epoch again, and changes nothing else.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        // The flag is set before the epoch moves, so a callback the move wakes reads it set.
        atomic::fence(Ordering::SeqCst);
        self.engine.increment_epoch();
    }

    /// Whether it was cancelled.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Why a store's WebAssembly unwound when its [`EpochCanceller`] cancelled it: its call's error, told apart from a
/// trap, a lack of fuel, or of memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("it was cancelled")
    }
}

impl Error for Cancelled {}

/// Arms `store` to unwind with [`Cancelled`] once `canceller` cancels it, and to run on through any other tick of its
/// engine's epoch. Answers [`Cancelled`] when it was cancelled before it was armed, which moved the epoch before the
/// store's deadline was set past it.
///
/// # Errors
///
/// [`Cancelled`] when `canceller` has already cancelled.
pub fn arm_epoch<T>(store: &mut Store<T>, canceller: &EpochCanceller) -> Result<(), Cancelled> {
    let flag = Arc::clone(&canceller.cancelled);
    store.set_epoch_deadline(1);
    store.epoch_deadline_callback(move |_| {
        if flag.load(Ordering::SeqCst) {
            return Err(Cancelled.into());
        }

        Ok(UpdateDeadline::Continue(1))
    });

    if canceller.is_cancelled() {
        return Err(Cancelled);
    }

    Ok(())
}

/// Arms `store`, which nothing cancels, to run on through every tick of its engine's epoch: each tick costs it one
/// callback, which sets its next deadline.
pub fn ride_epochs<T>(store: &mut Store<T>) {
    store.set_epoch_deadline(1);
    store.epoch_deadline_callback(|_| Ok(UpdateDeadline::Continue(1)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasm::{Epochs, throughput_engine};
    use wasmtime::{Instance, Module};

    /// A module whose `count` loops `n` times and answers `n`.
    const COUNTING: &str = r#"(module
      (func (export "count") (param $n i32) (result i32) (local $i i32)
        (block $done
          (loop $again
            (br_if $done (i32.ge_u (local.get $i) (local.get $n)))
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $again)))
        (local.get $i)))"#;

    /// An unmetered engine that checks its epoch, with a pooled slot for each store a test holds at once.
    fn engine() -> Engine {
        throughput_engine("test", Epochs::Interrupt, false, 1 << 20, 512 << 10, 2)
            .unwrap_or_else(|unstarted| panic!("{unstarted}"))
    }

    /// What `count(n)` comes to in `store`.
    fn counted<T>(store: &mut Store<T>, engine: &Engine, n: i32) -> wasmtime::Result<i32> {
        let module = Module::new(engine, wat::parse_str(COUNTING)?)?;
        let instance = Instance::new(&mut *store, &module, &[])?;

        instance.get_typed_func::<i32, i32>(&mut *store, "count")?.call(store, n)
    }

    #[test]
    fn a_store_cancelled_before_its_call_unwinds_cancelled_and_a_sibling_runs_on() {
        // Catches a callback that ignores its flag, so a cancelled run runs on, one that cancels every store of the
        // engine, so a cancel kills its siblings, and a cancel that is not told apart from a trap.
        let engine = engine();
        let canceller = EpochCanceller::new(&engine);
        let mut doomed = Store::new(&engine, ());
        let mut sibling = Store::new(&engine, ());
        assert_eq!(arm_epoch(&mut doomed, &canceller), Ok(()));
        ride_epochs(&mut sibling);

        canceller.cancel();

        let unwound = counted(&mut doomed, &engine, 1_000);
        assert_eq!(unwound.err().and_then(|error| error.downcast_ref::<Cancelled>().copied()), Some(Cancelled));
        assert_eq!(counted(&mut sibling, &engine, 1_000).ok(), Some(1_000));
    }

    #[test]
    fn a_store_armed_after_its_cancel_is_refused() {
        // Catches a cancel that lands before its store is armed and is lost, as arming sets the deadline past the
        // epoch the cancel moved, so the run it meant to stop runs to its end.
        let engine = engine();
        let canceller = EpochCanceller::new(&engine);
        canceller.cancel();
        let mut store = Store::new(&engine, ());

        assert_eq!(arm_epoch(&mut store, &canceller), Err(Cancelled));
    }

    #[test]
    fn stores_armed_after_many_cancels_run_to_their_end() {
        // Catches a store armed with a deadline fixed at an epoch rather than beyond the current one, which traps once
        // any cancel of the engine has moved the epoch past it.
        let engine = engine();
        for _ in 0..3 {
            EpochCanceller::new(&engine).cancel();
        }
        let mut armed = Store::new(&engine, ());
        assert_eq!(arm_epoch(&mut armed, &EpochCanceller::new(&engine)), Ok(()));
        let mut riding = Store::new(&engine, ());
        ride_epochs(&mut riding);

        assert_eq!(counted(&mut armed, &engine, 1_000).ok(), Some(1_000));
        assert_eq!(counted(&mut riding, &engine, 1_000).ok(), Some(1_000));
    }
}

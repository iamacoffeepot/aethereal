//! One instance of a module in a store of its own, and the boundary its calls cross: what the host hands in written
//! into the module's inbox, and what the module answers read back from where it says it lies, within its memory and
//! its fuel, its failures told apart (ADR-0064, §5, ADR-0065, §5).

use super::epoch::{Cancelled, EpochCanceller, arm_epoch, ride_epochs};
use super::module::{ALLOC, MEMORY};
use aethereal_actor::Cancels;
use aethereal_data::{Budget, Plain, Str, from_bytes, text, to_bytes};
use wasmtime::{Engine, Instance, Memory, Module, ResourceLimiter, Store, Trap, TypedFunc, WasmResults};

/// Maximum decode budget multiplier per written byte across the module boundary.
const BYTES_PER_WRITTEN: usize = 16;

/// An instance's store's own state: the bound its memory grows to, and whether a growth past it was refused.
pub struct Limiter {
    most_memory_bytes: usize,
    hit_memory_limit: bool,
}

impl Limiter {
    /// A limiter that lets a memory grow to `most_memory_bytes`, and no table past what the engine bounds.
    #[must_use]
    pub const fn new(most_memory_bytes: usize) -> Self {
        Self { most_memory_bytes, hit_memory_limit: false }
    }
}

impl ResourceLimiter for Limiter {
    fn memory_growing(&mut self, _: usize, desired: usize, _: Option<usize>) -> wasmtime::Result<bool> {
        // Refused, not failed: the module's `memory.grow` answers -1 and its allocator fails, trapping as a panic
        // does, so the failure is told apart by this mark.
        if desired > self.most_memory_bytes {
            self.hit_memory_limit = true;
            return Ok(false);
        }

        Ok(true)
    }

    fn table_growing(&mut self, _: usize, _: usize, _: Option<usize>) -> wasmtime::Result<bool> {
        // The engine bounds a table's elements, as it is configured.
        Ok(true)
    }
}

/// Why an instance's call ended without an answer, as every executor tells it apart: each maps it to its own reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HaltReason {
    /// The module does not follow the boundary, whatever it declared.
    BundleInvalid,
    /// It burned its fuel.
    OutOfFuel,
    /// Its memory would have grown past its bound.
    OutOfMemory,
    /// It trapped.
    Trapped,
    /// What it ran in was cancelled from another thread ([`EpochCanceller`](super::EpochCanceller)).
    Cancelled,
    /// Anything else.
    Failed,
}

/// Why an instance's call ended without an answer, and what failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Halt {
    pub reason: HaltReason,
    pub detail: Str,
}

impl Halt {
    /// A halt for `reason`, saying `detail`.
    #[must_use]
    pub const fn new(reason: HaltReason, detail: Str) -> Self {
        Self { reason, detail }
    }
}

/// One instance of a `what` module (a program, a view, a reactor), in a store of its own, which is `Send`: owned by
/// whatever keeps it between its calls, and dropped with it.
pub struct Boundary {
    what: &'static str,
    store: Store<Limiter>,
    instance: Instance,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    /// The most bytes a reply the module answers may hold.
    most_output_bytes: usize,
}

impl Boundary {
    /// An instance of the `what` module `module`, compiled by `engine` and checked to export its memory and
    /// `aethereal_alloc`, in a store of its own given `fuel`, its memory at most `most_memory_bytes`, which runs on
    /// through every tick of its engine's epoch, as nothing cancels it.
    pub fn new(
        engine: &Engine,
        module: &Module,
        what: &'static str,
        most_memory_bytes: usize,
        fuel: u64,
    ) -> Result<Self, Halt> {
        let mut store = Store::new(engine, Limiter::new(most_memory_bytes));
        ride_epochs(&mut store);
        store.limiter(|limiter| limiter);
        store.set_fuel(fuel).map_err(|error| Halt::new(HaltReason::Failed, text!("{error}")))?;
        let instance = match Instance::new(&mut store, module, &[]) {
            Ok(instance) => instance,
            Err(error) => return Err(halted(&store, &error, HaltReason::Failed, "the module did not instantiate")),
        };
        // The module was checked to export each, of its shape, as it was compiled.
        let Some(memory) = instance.get_memory(&mut store, MEMORY) else {
            return Err(Halt::new(HaltReason::BundleInvalid, text!("the module exports no `{MEMORY}`")));
        };
        let alloc = typed(&instance, &mut store, ALLOC)?;

        Ok(Self { what, store, instance, memory, alloc, most_output_bytes: most_memory_bytes })
    }

    /// Arms this boundary's store so `canceller` unwinds an active call with [`HaltReason::Cancelled`].
    pub fn arm_cancel(&mut self, canceller: &EpochCanceller) -> Result<(), Halt> {
        arm_epoch(&mut self.store, canceller)
            .map_err(|_| Halt::new(HaltReason::Cancelled, text!("the run was cancelled")))
    }

    /// Resets this boundary's store to ride unrelated engine epoch ticks while suspended between steps.
    pub fn ride_epochs(&mut self) {
        ride_epochs(&mut self.store);
    }

    /// Runs `call` with `cancel` wired to Wasmtime's epoch interruption, disarming epochs once the call returns.
    pub fn with_cancel<T>(
        &mut self,
        cancel: &dyn Cancels,
        call: impl FnOnce(&mut Self) -> Result<T, Halt>,
    ) -> Result<T, Halt> {
        let canceller = EpochCanceller::new(self.store.engine());
        let stopping = canceller.clone();
        cancel.on_cancel(Box::new(move || stopping.cancel()));
        self.arm_cancel(&canceller)?;
        let out = call(self);
        self.ride_epochs();

        out
    }

    /// The export `name`, which answers where its reply lies: the module was checked to export it of its shape as it
    /// was compiled.
    pub fn export(&mut self, name: &str) -> Result<TypedFunc<u32, u64>, Halt> {
        typed(&self.instance, &mut self.store, name)
    }

    /// Optional `(u32) -> u64` export `name`: none when the module does not export it.
    pub fn optional_export(&mut self, name: &str) -> Option<TypedFunc<u32, u64>> {
        self.instance.get_typed_func(&mut self.store, name).ok()
    }

    /// Optional `() -> u64` export `name`: none when the module does not export it.
    pub fn optional_export_unit(&mut self, name: &str) -> Option<TypedFunc<(), u64>> {
        self.instance.get_typed_func(&mut self.store, name).ok()
    }

    /// Gives the instance `fuel`, in place of what it has left.
    pub fn refuel(&mut self, fuel: u64) -> Result<(), Halt> {
        self.store.set_fuel(fuel).map_err(|error| Halt::new(HaltReason::Failed, text!("{error}")))
    }

    /// Hands the module `input`'s plain bytes through `export`, and answers with the `S` it replies.
    pub fn exchange<T: Plain, S: Plain>(&mut self, export: &TypedFunc<u32, u64>, input: &T) -> Result<S, Halt> {
        let bytes = to_bytes(input)
            .map_err(|error| Halt::new(HaltReason::Failed, text!("what is handed in does not encode: {error}")))?;

        self.exchange_bytes(export, &bytes)
    }

    /// Hands the module `bytes` as they are through `export`, and answers with the `S` it replies.
    pub fn exchange_bytes<S: Plain>(&mut self, export: &TypedFunc<u32, u64>, bytes: &[u8]) -> Result<S, Halt> {
        // A mark left by a call before, whose module met its refusal and carried on, is not this call's.
        self.store.data_mut().hit_memory_limit = false;
        let len = u32::try_from(bytes.len())
            .map_err(|_| Halt::new(HaltReason::Failed, text!("what is handed in is larger than a module's memory")))?;
        let at = call(&mut self.store, &self.alloc, len)?;
        let at = usize::try_from(at).unwrap_or(usize::MAX);
        let written = self.memory.write(&mut self.store, at, bytes);
        written.map_err(|_| self.unfollowed("its inbox lies outside its memory"))?;
        let packed = call(&mut self.store, export, len)?;

        self.reply(packed)
    }

    /// Calls a zero-argument `export` that answers with a packed `S` reply.
    pub fn call_unit<S: Plain>(&mut self, export: &TypedFunc<(), u64>) -> Result<S, Halt> {
        self.store.data_mut().hit_memory_limit = false;
        let packed = export
            .call(&mut self.store, ())
            .map_err(|error| halted(&self.store, &error, HaltReason::Trapped, "the module trapped"))?;

        self.reply(packed)
    }

    /// The reply the bytes `packed` locates hold: its address in the high 32 bits, its length in the low. Refused when
    /// they lie outside the module's memory, are more than a reply may hold, or do not read as an `S`, so a module that
    /// answers anything never makes its host read past its memory or allocate past its bound.
    fn reply<S: Plain>(&self, packed: u64) -> Result<S, Halt> {
        let at = usize::try_from(packed >> 32).unwrap_or(usize::MAX);
        let len = usize::try_from(packed & u64::from(u32::MAX)).unwrap_or(usize::MAX);
        if len > self.most_output_bytes {
            return Err(self.unfollowed("its reply is larger than its memory may grow to"));
        }
        let bytes = self
            .memory
            .data(&self.store)
            .get(at..at.saturating_add(len))
            .ok_or_else(|| self.unfollowed("its reply lies outside its memory"))?;

        from_bytes::<S>(bytes, &mut Budget::new(len.saturating_mul(BYTES_PER_WRITTEN)))
            .map_err(|error| self.unfollowed(&text!("its reply does not read: {error}")))
    }

    /// The halt of a module that does not follow the boundary: it is not a module of its kind, whatever it declared.
    fn unfollowed(&self, why: &str) -> Halt {
        Halt::new(HaltReason::BundleInvalid, text!("the module does not follow the {} boundary: {why}", self.what))
    }
}

/// Calls `export` in `store` on `len`, its trap read as the instance's halt.
fn call<R: WasmResults>(store: &mut Store<Limiter>, export: &TypedFunc<u32, R>, len: u32) -> Result<R, Halt> {
    export.call(&mut *store, len).map_err(|error| halted(store, &error, HaltReason::Trapped, "the module trapped"))
}

/// The export `name` of `instance`, typed: the module was checked to export it of its shape as it was compiled.
fn typed<R: WasmResults>(
    instance: &Instance,
    store: &mut Store<Limiter>,
    name: &str,
) -> Result<TypedFunc<u32, R>, Halt> {
    instance
        .get_typed_func(store, name)
        .map_err(|error| Halt::new(HaltReason::BundleInvalid, text!("the module's `{name}` does not type: {error}")))
}

/// The halt of an instance whose store `store` failed with `error` as it `what`, as [`halt`] reads it.
fn halted(store: &Store<Limiter>, error: &wasmtime::Error, otherwise: HaltReason, what: &str) -> Halt {
    halt(store.data(), error, otherwise, what)
}

/// The halt of an instance whose store, limited by `limiter`, failed with `error` as it `what`: cancelled when its
/// epoch callback unwound it with [`Cancelled`]; out of memory when `limiter` refused a growth, which a module's
/// allocator turns into a trap of its own; out of fuel when it ran out; `otherwise` else.
#[must_use]
pub fn halt(limiter: &Limiter, error: &wasmtime::Error, otherwise: HaltReason, what: &str) -> Halt {
    // With no wasm backtrace kept, a trap's error is its message alone.
    let reason = match error.downcast_ref::<Trap>() {
        _ if error.downcast_ref::<Cancelled>().is_some() => HaltReason::Cancelled,
        _ if limiter.hit_memory_limit => HaltReason::OutOfMemory,
        Some(Trap::OutOfFuel) => HaltReason::OutOfFuel,
        Some(_) => HaltReason::Trapped,
        None => otherwise,
    };

    Halt::new(reason, text!("{what}: {error}"))
}

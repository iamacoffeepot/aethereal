//! One run of a program: its own store, its instance of the module, and the boundary its steps cross, its inputs
//! written into the module's inbox and its steps read back from where the module answers they lie (ADR-0064, §5).

use super::bundle::{ALLOC, MEMORY, RESUME, START};
use aethereal_data::{Budget, Plain, from_bytes, to_bytes};
use aethereal_journal::framing::BYTES_PER_WRITTEN;
use aethereal_program::{ExecutionLimits, ExecutionStep, FaultReason, ResumeInput, Step, Suspended, SuspendedRun};
use wasmtime::{Engine, Instance, Memory, Module, ResourceLimiter, Store, Trap, TypedFunc, WasmResults};

/// A run's store's own state: the bound its memory grows to, and whether a growth past it was refused.
pub struct RunLimiter {
    most_memory_bytes: usize,
    hit_memory_limit: bool,
}

impl ResourceLimiter for RunLimiter {
    fn memory_growing(&mut self, _: usize, desired: usize, _: Option<usize>) -> wasmtime::Result<bool> {
        // Refused, not failed: the module's `memory.grow` answers -1 and its allocator fails, trapping as a panic
        // does, so the run's fault is told apart by this mark.
        if desired > self.most_memory_bytes {
            self.hit_memory_limit = true;
            return Ok(false);
        }

        Ok(true)
    }

    fn table_growing(&mut self, _: usize, _: usize, _: Option<usize>) -> wasmtime::Result<bool> {
        // The pool bounds a table's elements, as the engine is configured.
        Ok(true)
    }
}

/// Which export a step calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// `aethereal_start`, with a `StartRequest`.
    Start,
    /// `aethereal_resume`, with a `ResumeInput`.
    Resume,
}

/// Why a run ended without a step: its fault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Halt {
    pub reason: FaultReason,
    pub detail: String,
}

impl Halt {
    /// A halt for `reason`, saying `detail`.
    pub fn new(reason: FaultReason, detail: impl Into<String>) -> Self {
        Self { reason, detail: detail.into() }
    }
}

/// A run, suspended between its steps or about to take one: its store, which is `Send`, owned while it waits by the
/// driver, as a [`SuspendedRun`] holding no thread, and dropped with it when the driver lets it go.
pub struct WasmRun {
    store: Store<RunLimiter>,
    memory: Memory,
    alloc: TypedFunc<u32, u32>,
    start: TypedFunc<u32, u64>,
    resume: TypedFunc<u32, u64>,
    /// The most bytes a step the module answers may hold.
    most_output_bytes: usize,
}

impl WasmRun {
    /// A run of `module`, compiled by `engine`, in a store of its own within `limits`, its memory at most
    /// `most_memory_bytes` whatever `limits` allows, as the pool holds none larger.
    pub fn new(
        engine: &Engine,
        module: &Module,
        limits: ExecutionLimits,
        most_memory_bytes: usize,
    ) -> Result<Self, Halt> {
        let most_memory_bytes = limits.memory_limit_bytes.min(most_memory_bytes);
        let mut store = Store::new(engine, RunLimiter { most_memory_bytes, hit_memory_limit: false });
        store.limiter(|limiter| limiter);
        store.set_fuel(limits.fuel_per_run).map_err(|error| Halt::new(FaultReason::Failed, format!("{error}")))?;
        let instance = match Instance::new(&mut store, module, &[]) {
            Ok(instance) => instance,
            Err(error) => {
                let halt = halted(&store, &error, FaultReason::Failed, "the module did not instantiate");
                return Err(halt);
            }
        };
        // The module was checked to export each, of its shape, as it was compiled.
        let Some(memory) = instance.get_memory(&mut store, MEMORY) else {
            return Err(Halt::new(FaultReason::BundleInvalid, format!("the module exports no `{MEMORY}`")));
        };
        let alloc = typed(&instance, &mut store, ALLOC)?;
        let start = typed(&instance, &mut store, START)?;
        let resume = typed(&instance, &mut store, RESUME)?;

        Ok(Self { store, memory, alloc, start, resume, most_output_bytes: most_memory_bytes })
    }

    /// Takes the run's step through `entry` on `input`, and answers with what it came to: suspended again when it waits,
    /// and dropped when it ended.
    pub fn advance<T: Plain>(mut self, entry: Entry, input: &T) -> ExecutionStep {
        match self.step(entry, input) {
            Ok(Step::Read(targets)) => ExecutionStep::NeedRead { run: SuspendedRun::new(self), targets },
            Ok(Step::Effect(call)) => ExecutionStep::NeedEffect { run: SuspendedRun::new(self), call },
            Ok(Step::Done { result, batch }) => ExecutionStep::Done { result, batch },
            // The program's own failure, as its `FaultError` says it.
            Ok(Step::Fault(detail)) => ExecutionStep::Fault { reason: FaultReason::Failed, detail },
            Err(Halt { reason, detail }) => ExecutionStep::Fault { reason, detail },
        }
    }

    /// Hands the module `input`'s plain bytes through `entry`, and answers with the step it yields.
    fn step<T: Plain>(&mut self, entry: Entry, input: &T) -> Result<Step, Halt> {
        let bytes = to_bytes(input)
            .map_err(|error| Halt::new(FaultReason::Failed, format!("what is handed in does not encode: {error}")))?;
        let len = u32::try_from(bytes.len())
            .map_err(|_| Halt::new(FaultReason::Failed, "what is handed in is larger than a module's memory"))?;
        let at = call(&mut self.store, &self.alloc, len)?;
        let at = usize::try_from(at).unwrap_or(usize::MAX);
        self.memory.write(&mut self.store, at, &bytes).map_err(|_| unfollowed("its inbox lies outside its memory"))?;
        let export = match entry {
            Entry::Start => &self.start,
            Entry::Resume => &self.resume,
        };
        let packed = call(&mut self.store, export, len)?;

        self.answer(packed)
    }

    /// The step the bytes `packed` locates hold: its address in the high 32 bits, its length in the low. Refused when
    /// they lie outside the module's memory, are more than a step may hold, or do not read as a step, so a module that
    /// answers anything never makes its host read past its memory or allocate past its bound.
    fn answer(&self, packed: u64) -> Result<Step, Halt> {
        let at = usize::try_from(packed >> 32).unwrap_or(usize::MAX);
        let len = usize::try_from(packed & u64::from(u32::MAX)).unwrap_or(usize::MAX);
        if len > self.most_output_bytes {
            return Err(unfollowed("its step is larger than its memory may grow to"));
        }
        let bytes = self
            .memory
            .data(&self.store)
            .get(at..at.saturating_add(len))
            .ok_or_else(|| unfollowed("its step lies outside its memory"))?;

        from_bytes::<Step>(bytes, &mut Budget::new(len.saturating_mul(BYTES_PER_WRITTEN)))
            .map_err(|error| unfollowed(&format!("its step does not read: {error}")))
    }
}

impl Suspended for WasmRun {
    fn resume(self: Box<Self>, input: ResumeInput) -> ExecutionStep {
        self.advance(Entry::Resume, &input)
    }
}

/// Calls `export` in `store` on `len`, its trap read as the run's fault.
fn call<R: WasmResults>(store: &mut Store<RunLimiter>, export: &TypedFunc<u32, R>, len: u32) -> Result<R, Halt> {
    export.call(&mut *store, len).map_err(|error| halted(store, &error, FaultReason::Trapped, "the run trapped"))
}

/// The export `name` of `instance`, typed: the module was checked to export it of its shape as it was compiled.
fn typed<R: WasmResults>(
    instance: &Instance,
    store: &mut Store<RunLimiter>,
    name: &str,
) -> Result<TypedFunc<u32, R>, Halt> {
    instance
        .get_typed_func(store, name)
        .map_err(|error| Halt::new(FaultReason::BundleInvalid, format!("the module's `{name}` does not type: {error}")))
}

/// The fault of a run whose store `store` failed with `error` as it `what`: out of memory when its limiter refused a
/// growth, which a module's allocator turns into a trap of its own; out of fuel when it ran out; `otherwise` else.
fn halted(store: &Store<RunLimiter>, error: &wasmtime::Error, otherwise: FaultReason, what: &str) -> Halt {
    // With no wasm backtrace kept, a trap's error is its message alone.
    let reason = match error.downcast_ref::<Trap>() {
        _ if store.data().hit_memory_limit => FaultReason::OutOfMemory,
        Some(Trap::OutOfFuel) => FaultReason::OutOfFuel,
        Some(_) => FaultReason::Trapped,
        None => otherwise,
    };

    Halt::new(reason, format!("{what}: {error}"))
}

/// The fault of a module that does not follow the boundary: it is not a program module, whatever it declared.
fn unfollowed(why: &str) -> Halt {
    Halt::new(FaultReason::BundleInvalid, format!("the module does not follow the program boundary: {why}"))
}

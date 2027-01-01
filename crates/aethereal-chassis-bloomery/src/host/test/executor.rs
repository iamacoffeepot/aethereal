//! Pooled Wasmtime [`TestExecutor`] implementation (`WasmTestExecutor`).
//!
//! Compiles each test `.wasm` module once per content digest into a linked [`InstancePre<TestState>`] cached in memory
//! (and optionally in [`DiskCache`]). Each test runs inside a fresh pooled [`Store<TestState>`] bounded by [`Limiter`]
//! and cancelled via [`EpochCanceller`], capturing formatted Rust panic payloads through the host import
//! `"env"::__aethereal_test_panic`.

use aethereal_actor::Cancels;
use aethereal_bloomery_test::{TestCaseOutcome, TestExecutor, TestListRequest, TestRunRequest, TestRunnerSettings};
use aethereal_bloomery_test_harness::wire::{ShouldPanicSpec, TestManifest, TestRunResult, unpack_ptr_len};
use aethereal_chassis_headless::wasm::{
    DiskCache, EpochCanceller, Epochs, HaltReason, Limiter, Modules, Unstarted, arm_epoch, compile as compile_wasm,
    halt, memory_bound, throughput_engine, wasm_stack_bound,
};
use aethereal_data::{Str, text};
use std::num::NonZeroUsize;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::Arc;
use wasmtime::{Caller, Engine, Extern, ExternType, InstancePre, Linker, Memory, Store, ValType};

/// Executor label used in engine startup diagnostics.
const WHAT: &str = "test_runner";

/// Host import module and function name used by `aethereal-bloomery-test-harness` to report panic payloads.
const PANIC_IMPORT_MODULE: &str = "env";
const PANIC_IMPORT_NAME: &str = "__aethereal_test_panic";

/// Required WASM exports of a compiled Bloomery test module.
const MEMORY_EXPORT: &str = "memory";
const LIST_EXPORT: &str = "aethereal_test_list";
const RUN_EXPORT: &str = "aethereal_test_run";

/// Maximum captured panic message bytes kept per test store (16 KiB).
const MAX_PANIC_BYTES: usize = 16 * 1024;

/// Maximum encoded wire payload read back from guest linear memory (16 MiB).
const MAX_WIRE_BYTES: usize = 16 << 20;

/// Extra pooled instance slots reserved above `most_concurrent_tests` so concurrent `list_tests` calls never starve.
const EXTRA_LIST_SLOTS: u32 = 4;

/// Per-instance store state holding linear-memory limiter and bounded captured panic text.
struct TestState {
    limiter: Limiter,
    panic_message: String,
}

impl TestState {
    const fn new(memory_limit_bytes: usize) -> Self {
        Self { limiter: Limiter::new(memory_limit_bytes), panic_message: String::new() }
    }

    fn append_panic_bytes(&mut self, bytes: &[u8]) {
        if self.panic_message.len() >= MAX_PANIC_BYTES {
            return;
        }
        let text = String::from_utf8_lossy(bytes);
        let remaining = MAX_PANIC_BYTES.saturating_sub(self.panic_message.len());
        if text.len() <= remaining {
            self.panic_message.push_str(&text);
            return;
        }
        let mut cutoff = remaining;
        while cutoff > 0 && !text.is_char_boundary(cutoff) {
            cutoff -= 1;
        }
        self.panic_message.push_str(&text[..cutoff]);
    }
}

/// Shared compiled-module cache and pooled Wasmtime engine used by every blocking test worker.
struct Shared {
    engine: Engine,
    linker: Linker<TestState>,
    modules: Modules<InstancePre<TestState>>,
    disk: Option<DiskCache>,
    most_memory_bytes: usize,
}

/// Native pooled Wasmtime [`TestExecutor`] for Bloomery WASM test modules.
pub struct WasmTestExecutor {
    shared: Arc<Shared>,
}

impl WasmTestExecutor {
    /// Creates a pooled [`WasmTestExecutor`] sized from `settings` without a disk cache.
    ///
    /// # Errors
    ///
    /// Returns [`Unstarted`] when Wasmtime cannot construct the pooled engine or link the panic hook.
    pub fn new(settings: &TestRunnerSettings) -> Result<Self, Unstarted> {
        Self::with_disk_cache(settings, None)
    }

    /// Creates a pooled [`WasmTestExecutor`] sized from `settings`, persisting compiled modules in `dir`.
    ///
    /// # Errors
    ///
    /// Returns [`Unstarted`] when Wasmtime cannot construct the pooled engine or link the panic hook.
    pub fn with_cache_dir(settings: &TestRunnerSettings, dir: PathBuf) -> Result<Self, Unstarted> {
        Self::with_disk_cache(settings, Some(DiskCache::new(dir)))
    }

    /// Creates a pooled [`WasmTestExecutor`] with an optional [`DiskCache`].
    pub fn with_disk_cache(settings: &TestRunnerSettings, disk: Option<DiskCache>) -> Result<Self, Unstarted> {
        let most_memory_bytes = memory_bound(u64::from(settings.max_memory_limit_bytes));
        let max_wasm_stack_bytes = wasm_stack_bound(settings.max_wasm_stack_bytes);
        let slots = settings.most_concurrent_tests.max(1).saturating_add(EXTRA_LIST_SLOTS);
        let engine = throughput_engine(WHAT, Epochs::Interrupt, false, most_memory_bytes, max_wasm_stack_bytes, slots)?;

        let mut linker = Linker::new(&engine);
        linker
            .func_wrap(
                PANIC_IMPORT_MODULE,
                PANIC_IMPORT_NAME,
                |mut caller: Caller<'_, TestState>, ptr: u32, len: u32| {
                    let Some(Extern::Memory(memory)) = caller.get_export(MEMORY_EXPORT) else {
                        return;
                    };
                    let start = ptr as usize;
                    let end = start.saturating_add(len as usize);
                    let captured = memory.data(&caller).get(start..end).map(<[u8]>::to_vec);
                    if let Some(bytes) = captured {
                        caller.data_mut().append_panic_bytes(&bytes);
                    }
                },
            )
            .map_err(|error| Unstarted::new(WHAT, format!("{error:#}")))?;

        let most_modules = usize::try_from(settings.most_compiled_modules)
            .ok()
            .and_then(NonZeroUsize::new)
            .unwrap_or(NonZeroUsize::MIN);

        let shared = Arc::new(Shared { engine, linker, modules: Modules::new(most_modules), disk, most_memory_bytes });

        Ok(Self { shared })
    }
}

impl TestExecutor for WasmTestExecutor {
    fn list_tests(&self, request: TestListRequest, cancel: &dyn Cancels) -> Result<TestManifest, Str> {
        let canceller = EpochCanceller::new(&self.shared.engine);
        let stopping = canceller.clone();
        cancel.on_cancel(Box::new(move || stopping.cancel()));
        if canceller.is_cancelled() {
            return Err(Str::from_static("listing tests was cancelled"));
        }

        let listed = panic::catch_unwind(AssertUnwindSafe(|| self.shared.list_tests(&request, &canceller)));
        listed.unwrap_or_else(|_| Err(Str::from_static("listing tests panicked in host executor")))
    }

    fn run_test(&self, request: TestRunRequest, cancel: &dyn Cancels) -> TestCaseOutcome {
        let canceller = EpochCanceller::new(&self.shared.engine);
        let stopping = canceller.clone();
        cancel.on_cancel(Box::new(move || stopping.cancel()));
        if canceller.is_cancelled() {
            return TestCaseOutcome::TimedOut;
        }

        let outcome = panic::catch_unwind(AssertUnwindSafe(|| self.shared.run_test(&request, &canceller)));
        outcome.unwrap_or_else(|_| TestCaseOutcome::Failed {
            message: Str::from_static("test execution panicked in host executor"),
        })
    }
}

impl Shared {
    fn precompiled(&self, digest: aethereal_data::Digest, wasm: &[u8]) -> Result<InstancePre<TestState>, Str> {
        self.modules
            .compiled(digest, wasm, |bytes| compile_and_link(&self.engine, &self.linker, self.disk.as_ref(), bytes))
    }

    fn make_store(
        &self,
        memory_limit_bytes: u32,
        canceller: &EpochCanceller,
    ) -> Result<Store<TestState>, TestCaseOutcome> {
        let capped = memory_bound(u64::from(memory_limit_bytes)).min(self.most_memory_bytes);
        let mut store = Store::new(&self.engine, TestState::new(capped));
        store.limiter(|state| &mut state.limiter);
        if arm_epoch(&mut store, canceller).is_err() {
            return Err(TestCaseOutcome::TimedOut);
        }

        Ok(store)
    }

    fn list_tests(&self, request: &TestListRequest, canceller: &EpochCanceller) -> Result<TestManifest, Str> {
        let pre = self.precompiled(request.module_digest, &request.module)?;
        let mut store = self
            .make_store(request.limits.memory_limit_bytes, canceller)
            .map_err(|_| Str::from_static("listing tests was cancelled"))?;
        let instance = pre.instantiate(&mut store).map_err(|error| {
            let halted = halt(&store.data().limiter, &error, HaltReason::Failed, "test module instantiation failed");
            halted.detail
        })?;
        let memory = instance
            .get_memory(&mut store, MEMORY_EXPORT)
            .ok_or_else(|| Str::from_static("test module does not export linear memory"))?;
        let list_fn = instance
            .get_typed_func::<(), u64>(&mut store, LIST_EXPORT)
            .map_err(|error| text!("test module `{LIST_EXPORT}` does not type: {error}"))?;
        let packed = list_fn.call(&mut store, ()).map_err(|error| {
            let halted = halt(&store.data().limiter, &error, HaltReason::Trapped, "aethereal_test_list trapped");
            if !store.data().panic_message.is_empty() {
                text!("aethereal_test_list panicked: {}", store.data().panic_message)
            } else {
                halted.detail
            }
        })?;
        let slice = read_packed_slice(&store, &memory, packed)?;

        TestManifest::decode(slice).map_err(|error| text!("failed to decode TestManifest wire bytes: {error}"))
    }

    fn run_test(&self, request: &TestRunRequest, canceller: &EpochCanceller) -> TestCaseOutcome {
        let pre = match self.precompiled(request.module_digest, &request.module) {
            Ok(pre) => pre,
            Err(message) => return TestCaseOutcome::Failed { message },
        };
        let mut store = match self.make_store(request.limits.memory_limit_bytes, canceller) {
            Ok(store) => store,
            Err(outcome) => return outcome,
        };
        let instance = match pre.instantiate(&mut store) {
            Ok(instance) => instance,
            Err(error) => return classify_trap(&store, &error, &request.descriptor.should_panic),
        };
        let Some(memory) = instance.get_memory(&mut store, MEMORY_EXPORT) else {
            return TestCaseOutcome::Failed { message: Str::from_static("test module does not export linear memory") };
        };
        let run_fn = match instance.get_typed_func::<u32, u64>(&mut store, RUN_EXPORT) {
            Ok(func) => func,
            Err(error) => {
                return TestCaseOutcome::Failed { message: text!("test module `{RUN_EXPORT}` does not type: {error}") };
            }
        };

        match run_fn.call(&mut store, request.index) {
            Ok(packed) => {
                let slice = match read_packed_slice(&store, &memory, packed) {
                    Ok(slice) => slice,
                    Err(message) => return TestCaseOutcome::Failed { message },
                };
                let result = match TestRunResult::decode(slice) {
                    Ok(result) => result,
                    Err(error) => {
                        return TestCaseOutcome::Failed {
                            message: text!("failed to decode TestRunResult wire bytes: {error}"),
                        };
                    }
                };
                evaluate_normal_return(result, request.index, &request.descriptor.should_panic)
            }
            Err(error) => classify_trap(&store, &error, &request.descriptor.should_panic),
        }
    }
}

/// Compiles (or loads from disk cache), validates the sandbox import/export contract, and pre-links a test `.wasm`.
fn compile_and_link(
    engine: &Engine,
    linker: &Linker<TestState>,
    disk: Option<&DiskCache>,
    wasm: &[u8],
) -> Result<InstancePre<TestState>, Str> {
    let (module, _) =
        compile_wasm(engine, disk, wasm).map_err(|error| text!("test module failed to compile: {error}"))?;

    for import in module.imports() {
        let allowed_panic_hook = import.module() == PANIC_IMPORT_MODULE
            && import.name() == PANIC_IMPORT_NAME
            && matches!(
                import.ty(),
                ExternType::Func(func)
                    if matches!(func.params().collect::<Vec<_>>().as_slice(), [ValType::I32, ValType::I32])
                        && func.results().next().is_none()
            );
        if !allowed_panic_hook {
            return Err(text!("test module imports disallowed host symbol `{}::{}`", import.module(), import.name()));
        }
    }

    let has_memory = matches!(
        module.get_export(MEMORY_EXPORT),
        Some(ExternType::Memory(mem)) if !mem.is_64() && !mem.is_shared()
    );
    if !has_memory {
        return Err(text!("test module exports no 32-bit unshared `{MEMORY_EXPORT}`"));
    }

    let has_list = matches!(
        module.get_export(LIST_EXPORT),
        Some(ExternType::Func(func))
            if func.params().next().is_none() && matches!(func.results().collect::<Vec<_>>().as_slice(), [ValType::I64])
    );
    if !has_list {
        return Err(text!("test module exports no `{LIST_EXPORT}: () -> i64`"));
    }

    let has_run = matches!(
        module.get_export(RUN_EXPORT),
        Some(ExternType::Func(func))
            if matches!(func.params().collect::<Vec<_>>().as_slice(), [ValType::I32])
                && matches!(func.results().collect::<Vec<_>>().as_slice(), [ValType::I64])
    );
    if !has_run {
        return Err(text!("test module exports no `{RUN_EXPORT}: (i32) -> i64`"));
    }

    linker.instantiate_pre(&module).map_err(|error| text!("test module imports failed to link: {error}"))
}

fn read_packed_slice<'a>(store: &'a Store<TestState>, memory: &Memory, packed: u64) -> Result<&'a [u8], Str> {
    let (ptr, len) = unpack_ptr_len(packed);
    let len_usize = len as usize;
    if len_usize > MAX_WIRE_BYTES {
        return Err(text!("test harness wire reply of {len_usize} bytes exceeds limit of {MAX_WIRE_BYTES} bytes"));
    }
    let start = ptr as usize;
    let end = start.saturating_add(len_usize);

    memory
        .data(store)
        .get(start..end)
        .ok_or_else(|| text!("test harness reply range {start}..{end} lies outside linear memory"))
}

fn evaluate_normal_return(result: TestRunResult, index: u32, should_panic: &ShouldPanicSpec) -> TestCaseOutcome {
    match (result, should_panic) {
        (TestRunResult::Passed, ShouldPanicSpec::No) => TestCaseOutcome::Passed,
        (TestRunResult::ReturnedErr(message), ShouldPanicSpec::No) => {
            TestCaseOutcome::Failed { message: Str::from_owned(message) }
        }
        (
            TestRunResult::Passed | TestRunResult::ReturnedErr(_),
            ShouldPanicSpec::Yes | ShouldPanicSpec::YesWithMessage(_),
        ) => TestCaseOutcome::Failed { message: Str::from_static("test did not panic as expected") },
        (TestRunResult::OutOfBounds, _) => {
            TestCaseOutcome::Failed { message: text!("test index {index} out of bounds in test module") }
        }
    }
}

fn classify_trap(store: &Store<TestState>, error: &wasmtime::Error, should_panic: &ShouldPanicSpec) -> TestCaseOutcome {
    let halted = halt(&store.data().limiter, error, HaltReason::Failed, "test trapped");
    match halted.reason {
        HaltReason::Cancelled => return TestCaseOutcome::TimedOut,
        HaltReason::OutOfMemory => return TestCaseOutcome::OutOfMemory,
        HaltReason::BundleInvalid | HaltReason::OutOfFuel | HaltReason::Trapped | HaltReason::Failed => {}
    }

    let captured = store.data().panic_message.as_str();
    match should_panic {
        ShouldPanicSpec::No => {
            if captured.is_empty() {
                TestCaseOutcome::Trapped { message: halted.detail }
            } else {
                TestCaseOutcome::Failed { message: Str::copy_str(captured) }
            }
        }
        ShouldPanicSpec::Yes => {
            if captured.is_empty() {
                TestCaseOutcome::Trapped { message: halted.detail }
            } else {
                TestCaseOutcome::Passed
            }
        }
        ShouldPanicSpec::YesWithMessage(expected) => {
            if captured.is_empty() {
                TestCaseOutcome::Trapped { message: halted.detail }
            } else if captured.contains(expected.as_str()) {
                TestCaseOutcome::Passed
            } else {
                TestCaseOutcome::Failed {
                    message: text!("panic message `{captured}` did not contain expected substring `{expected}`"),
                }
            }
        }
    }
}

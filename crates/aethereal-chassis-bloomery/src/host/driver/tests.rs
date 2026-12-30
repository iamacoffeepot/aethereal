//! The executor driven directly, as the driver's jobs drive it, on the bundle the build script built and on modules
//! built by hand that break the boundary (ADR-0064).

use super::WasmExecutor;
use super::bundle::compile;
use aethereal_actor::Uncancellable;
use aethereal_bloomery_journal::{Batch, ErasedRef, Journaled, Ref};
use aethereal_bloomery_program::section::{self, Declared};
use aethereal_bloomery_program::{
    DriverSettings, ExecutionLimits, ExecutionStep, Executor, FaultReason, Program, ResumeInput, SECTION_NAME,
    StartRequest,
};
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_chassis_headless::wasm::handmade::{self, Function};
use aethereal_chassis_headless::wasm::{Origin, cached};
use aethereal_data::{Budget, Digest, Encode, Kind, Plain, from_bytes, to_bytes};
use aethereal_guest_program::{Double, Doubled, Number, Numbers, Report, Sum, SumRefs};
use std::fs;

/// The bundle the build script built.
#[allow(clippy::disallowed_methods, reason = "a test reads the bundle it runs")]
fn wasm() -> Vec<u8> {
    let Ok(wasm) = fs::read(env!("AETHEREAL_GUEST_PROGRAM")) else {
        panic!("the build script built the bundle");
    };
    wasm
}

/// An executor sized as a driver's by default.
fn executor() -> WasmExecutor {
    let Ok(executor) = WasmExecutor::new(&DriverSettings::default()) else {
        panic!("the executor starts");
    };
    executor
}

/// Limits no run here reaches but those that test them.
const LIMITS: ExecutionLimits = ExecutionLimits { fuel_per_run: 100_000_000, memory_limit_bytes: 16 << 20 };

/// `value` staged, and its plain bytes.
fn staged<K: Kind + Plain + Encode<Journaled>>(value: &K) -> (Ref<K>, Vec<u8>) {
    let Ok(reference) = Batch::new().stage(value) else {
        panic!("a sample stages");
    };
    let Ok(bytes) = to_bytes(value) else {
        panic!("a sample encodes");
    };
    (reference, bytes)
}

/// The request starting `P` on `input`.
fn request<P: Program>(input: &P::Input) -> StartRequest
where
    P::Input: Plain + Encode<Journaled>,
{
    let (input_ref, input_bytes) = staged(input);
    StartRequest { name: P::NAME, input_ref: input_ref.erase(), input_bytes }
}

/// The value of the result a finished run staged, read as a `K`.
fn result<K: Kind + Plain>(step: &ExecutionStep) -> K {
    let ExecutionStep::Done { result, batch } = step else {
        panic!("the run finishes, not {step:?}");
    };
    let Some(artifact) = batch.artifacts().iter().find(|artifact| artifact.reference() == *result) else {
        panic!("the batch stages the result");
    };
    let Ok(value) = from_bytes(artifact.payload(), &mut Budget::new(1 << 16)) else {
        panic!("the result reads");
    };
    value
}

/// Why the run that came to `step` failed, which it did.
fn reason(step: &ExecutionStep) -> FaultReason {
    let ExecutionStep::Fault { reason, .. } = step else {
        panic!("the run fails, not {step:?}");
    };
    *reason
}

#[test]
fn a_bundle_is_compiled_once_and_reused_across_runs() {
    // Catches an executor whose compiled bundle handle cannot be shared and instantiated across repeated runs.
    let executor = executor();
    let wasm = wasm();
    let digest = Digest::of(&wasm);
    let input = Number { value: 4 };
    let Ok(bundle) = executor.compile(digest, &wasm) else {
        panic!("the guest bundle compiles");
    };
    let first = bundle.start(request::<Double>(&input), LIMITS, &Uncancellable);
    assert_eq!(result::<Doubled>(&first), Doubled { value: 8 });
    let shared = bundle.clone();
    let second = shared.start(request::<Double>(&input), LIMITS, &Uncancellable);
    assert_eq!(result::<Doubled>(&second), Doubled { value: 8 });
    drop(bundle);
}

#[test]
fn a_bundle_kept_compiled_by_one_executor_loads_in_a_fresh_one_and_runs_after_its_epoch_moved() {
    // Catches an executor whose `cache_dir` setting is ignored, or whose engine keys its modules apart from a fresh
    // executor's of the same settings, so every launch compiles its bundles again; and a run's store left unarmed on
    // its engine, which checks its epoch, so the run traps at its first check once anything has moved the epoch.
    let scratch = Scratch::new("programs");
    let settings = DriverSettings { cache_dir: scratch.setting(), ..DriverSettings::default() };
    let made = || WasmExecutor::new(&settings).unwrap_or_else(|unstarted| panic!("{unstarted}"));
    let wasm = wasm();
    let digest = Digest::of(&wasm);
    assert!(made().compile(digest, &wasm).is_ok(), "the guest bundle compiles");
    assert_eq!(cached(scratch.root()), 1);
    let fresh = made();
    let (engine, disk) = fresh.compiler();
    let loaded = compile(engine, disk, &wasm).map(|(_, origin)| origin);
    assert_eq!(loaded, Ok(Origin::Loaded));
    engine.increment_epoch();

    let Ok(bundle) = fresh.compile(digest, &wasm) else {
        panic!("the guest bundle loads");
    };
    let ran = bundle.start(request::<Double>(&Number { value: 4 }), LIMITS, &Uncancellable);

    assert_eq!(result::<Doubled>(&ran), Doubled { value: 8 });
    assert_eq!(cached(scratch.root()), 1);
}

#[test]
fn a_suspended_run_resumes_to_its_result_and_one_let_go_frees_its_instance() {
    // Catches a store not carried in the suspended run across its read, a resume through another export than the
    // module's own, and a run let go whose instance stays taken from the pool, so a burst of cancelled runs leaves no
    // room for the next; and a pool not sized for the runs held suspended on an effect as well as those in flight.
    let settings = DriverSettings { most_concurrent_runs: 1, most_suspended_runs: 1, ..DriverSettings::default() };
    let Ok(executor) = WasmExecutor::new(&settings) else {
        panic!("the executor starts");
    };
    let wasm = wasm();
    let digest = Digest::of(&wasm);
    let Ok(bundle) = executor.compile(digest, &wasm) else {
        panic!("the guest bundle compiles");
    };
    let numbers: Vec<(Ref<Number>, Vec<u8>)> = [1, 2].iter().map(|&value| staged(&Number { value })).collect();
    let input = Numbers { numbers: numbers.iter().map(|(reference, _)| *reference).collect() };

    // The pool holds two instances for a driver of one run in flight, and one for the one it holds suspended: all
    // three are taken by these runs, suspended.
    let first = bundle.start(request::<SumRefs>(&input), LIMITS, &Uncancellable);
    let second = bundle.start(request::<SumRefs>(&input), LIMITS, &Uncancellable);
    let suspended = bundle.start(request::<SumRefs>(&input), LIMITS, &Uncancellable);
    let (
        ExecutionStep::NeedRead { run: first, targets },
        ExecutionStep::NeedRead { run: second, .. },
        ExecutionStep::NeedRead { run: _suspended, .. },
    ) = (first, second, suspended)
    else {
        panic!("each run reads its numbers");
    };
    let erased: Vec<ErasedRef> = input.numbers.iter().map(|reference| reference.erase()).collect();
    assert_eq!(targets, erased);
    let full = bundle.start(request::<SumRefs>(&input), LIMITS, &Uncancellable);
    assert_eq!(reason(&full), FaultReason::Failed);

    drop(second);
    let third = bundle.start(request::<SumRefs>(&input), LIMITS, &Uncancellable);
    assert!(matches!(third, ExecutionStep::NeedRead { .. }), "{third:?}");
    let artifacts = ResumeInput::Artifacts(numbers.into_iter().map(|(_, bytes)| Some(bytes)).collect());
    let report = result::<Report>(&first.resume(artifacts, &Uncancellable));
    let (sum, _) = staged(&Sum { total: 3, parts: input.numbers });
    assert_eq!(report, Report { sum });
}

#[test]
fn a_run_whose_module_starts_larger_than_its_limit_is_out_of_memory() {
    // Catches an instance refused its first memory read as any failure, rather than as the run's memory bound.
    let executor = executor();
    let wasm = wasm();
    let Ok(bundle) = executor.compile(Digest::of(&wasm), &wasm) else {
        panic!("the guest bundle compiles");
    };
    let limits = ExecutionLimits { memory_limit_bytes: 1 << 16, ..LIMITS };
    let step = bundle.start(request::<Double>(&Number { value: 1 }), limits, &Uncancellable);
    assert_eq!(reason(&step), FaultReason::OutOfMemory);
}

/// The programs a hand-built module declares: what lets its manifest read, so the module is judged for itself.
const DECLARED: &[&Declared] = &[&Declared::of::<Double>()];
const ROOM: usize = section::room(DECLARED);
const LEN: usize = section::len::<ROOM>(DECLARED);
const MANIFEST: [u8; LEN] = section::bytes::<LEN, ROOM>(DECLARED);

/// A module of one page of memory, exported, and `functions`, beside the programs' manifest when `manifest` is set.
fn module(functions: &[Function], manifest: bool) -> Vec<u8> {
    let custom = manifest.then_some((SECTION_NAME, MANIFEST.as_slice()));

    handmade::module(functions, custom)
}

#[test]
fn a_module_that_breaks_the_boundary_is_invalid_and_the_host_reads_nothing_past_it() {
    // Catches a module run that lacks an export or has one of another type, which traps or misreads, one run without
    // a manifest, and a step read from where the module says it lies without checking that it lies in its memory.
    let executor = executor();
    // The step the module answers is 128 KiB long, at 0: past its one page.
    let outside = 1 << 17;
    let broken = [
        module(&[Function::zero("aethereal_alloc"), Function::constant("aethereal_start", outside)], true),
        module(
            &[
                Function::constant("aethereal_alloc", 0),
                Function::constant("aethereal_start", outside),
                Function::constant("aethereal_resume", outside),
            ],
            true,
        ),
        module(
            &[
                Function::zero("aethereal_alloc"),
                Function::constant("aethereal_start", outside),
                Function::constant("aethereal_resume", outside),
            ],
            false,
        ),
        module(
            &[
                Function::zero("aethereal_alloc"),
                Function::constant("aethereal_start", outside),
                Function::constant("aethereal_resume", outside),
            ],
            true,
        ),
    ];
    for wasm in broken {
        let outcome = match executor.compile(Digest::of(&wasm), &wasm) {
            Ok(bundle) => bundle.start(request::<Double>(&Number { value: 1 }), LIMITS, &Uncancellable),
            Err(detail) => ExecutionStep::Fault { reason: FaultReason::BundleInvalid, detail },
        };
        assert_eq!(reason(&outcome), FaultReason::BundleInvalid, "{outcome:?}");
    }
}

/// A cancel hook that fires immediately when registered, verifying `EpochCanceller` stops a program before execution.
struct AlreadyCancelled;

impl aethereal_actor::Cancels for AlreadyCancelled {
    fn is_cancelled(&self) -> bool {
        true
    }

    fn on_cancel(&self, hook: Box<dyn FnOnce() + Send>) {
        hook();
    }
}

#[test]
fn a_cancelled_program_run_unwinds_before_executing() {
    // Catches a `ProgramBundleCode::start` that ignores `cancel` or forgets to arm its store's epoch before running.
    let executor = executor();
    let wasm = wasm();
    let Ok(bundle) = executor.compile(Digest::of(&wasm), &wasm) else {
        panic!("the program bundle compiles");
    };
    let step = bundle.start(request::<Double>(&Number { value: 4 }), LIMITS, &AlreadyCancelled);
    assert!(
        matches!(step, ExecutionStep::Fault { reason: FaultReason::Failed, .. }),
        "expected cancelled fault, got {step:?}"
    );
}

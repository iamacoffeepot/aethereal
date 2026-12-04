//! The executor driven directly, as the driver's jobs drive it, on the bundle the build script built and on modules
//! built by hand that break the boundary (ADR-0064).

use super::WasmExecutor;
use aethereal_data::{Budget, Digest, Encode, Kind, Plain, from_bytes, to_bytes};
use aethereal_guest_program::{Double, Doubled, Number, Numbers, Report, Sum, SumRefs};
use aethereal_journal::{Batch, ErasedRef, Journaled, Ref};
use aethereal_program::section::{self, Declared};
use aethereal_program::{
    DriverSettings, ExecutionLimits, ExecutionStep, Executor, FaultReason, Program, ResumeInput, SECTION_NAME,
    StartRequest,
};
use std::{fs, iter};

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
fn a_bundle_not_kept_is_asked_for_once_and_kept_for_the_runs_after() {
    // Catches an executor that runs nothing until handed bytes every time, which reads the bundle from the journal on
    // every run, or one that claims a module it never compiled.
    let executor = executor();
    let wasm = wasm();
    let digest = Digest::of(&wasm);
    let input = Number { value: 4 };
    let unkept = executor.start(digest, None, request::<Double>(&input), LIMITS);
    assert!(matches!(unkept, ExecutionStep::NeedBundle), "{unkept:?}");
    let handed = executor.start(digest, Some(&wasm), request::<Double>(&input), LIMITS);
    assert_eq!(result::<Doubled>(&handed), Doubled { value: 8 });
    let kept = executor.start(digest, None, request::<Double>(&input), LIMITS);
    assert_eq!(result::<Doubled>(&kept), Doubled { value: 8 });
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
    let numbers: Vec<(Ref<Number>, Vec<u8>)> = [1, 2].iter().map(|&value| staged(&Number { value })).collect();
    let input = Numbers { numbers: numbers.iter().map(|(reference, _)| *reference).collect() };

    // The pool holds two instances for a driver of one run in flight, and one for the one it holds suspended: all
    // three are taken by these runs, suspended.
    let first = executor.start(digest, Some(&wasm), request::<SumRefs>(&input), LIMITS);
    let second = executor.start(digest, None, request::<SumRefs>(&input), LIMITS);
    let suspended = executor.start(digest, None, request::<SumRefs>(&input), LIMITS);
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
    let full = executor.start(digest, None, request::<SumRefs>(&input), LIMITS);
    assert_eq!(reason(&full), FaultReason::Failed);

    drop(second);
    let third = executor.start(digest, None, request::<SumRefs>(&input), LIMITS);
    assert!(matches!(third, ExecutionStep::NeedRead { .. }), "{third:?}");
    let artifacts = ResumeInput::Artifacts(numbers.into_iter().map(|(_, bytes)| Some(bytes)).collect());
    let report = result::<Report>(&first.resume(artifacts));
    let (sum, _) = staged(&Sum { total: 3, parts: input.numbers });
    assert_eq!(report, Report { sum });
}

#[test]
fn a_run_whose_module_starts_larger_than_its_limit_is_out_of_memory() {
    // Catches an instance refused its first memory read as any failure, rather than as the run's memory bound.
    let executor = executor();
    let wasm = wasm();
    let limits = ExecutionLimits { memory_limit_bytes: 1 << 16, ..LIMITS };
    let step = executor.start(Digest::of(&wasm), Some(&wasm), request::<Double>(&Number { value: 1 }), limits);
    assert_eq!(reason(&step), FaultReason::OutOfMemory);
}

/// The programs a hand-built module declares: what lets its manifest read, so the module is judged for itself.
const DECLARED: &[&Declared] = &[&Declared::of::<Double>()];
const ROOM: usize = section::room(DECLARED);
const LEN: usize = section::len::<ROOM>(DECLARED);
const MANIFEST: [u8; LEN] = section::bytes::<LEN, ROOM>(DECLARED);

/// The type of a function a hand-built module defines.
#[derive(Clone, Copy)]
enum Signature {
    /// `(i32) -> i32`.
    Narrow,
    /// `(i32) -> i64`.
    Wide,
}

/// A function a hand-built module defines and exports: its name, type, and the instruction its body is.
struct Function {
    export: &'static str,
    signature: Signature,
    body: Vec<u8>,
}

impl Function {
    /// `name`, answering the 32-bit `0`.
    fn zero(name: &'static str) -> Self {
        Self { export: name, signature: Signature::Narrow, body: vec![0x41, 0] }
    }

    /// `name`, answering the 64-bit `value`, which is below 2^20.
    fn constant(name: &'static str, value: usize) -> Self {
        Self { export: name, signature: Signature::Wide, body: [vec![0x42], leb(value)].concat() }
    }
}

/// `value` in unsigned LEB128, which is its signed LEB128 too while its last group's top bit is clear.
fn leb(mut value: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let low = u8::try_from(value & 0x7f).unwrap_or(0);
        value >>= 7;
        if value == 0 && low & 0x40 == 0 {
            bytes.push(low);
            return bytes;
        }
        bytes.push(low | 0x80);
    }
}

/// A section of id `id` holding `contents`.
fn wasm_section(id: u8, contents: &[u8]) -> Vec<u8> {
    [vec![id], leb(contents.len()), contents.to_vec()].concat()
}

/// `items` as a vector: its length, then each.
fn vector(items: &[Vec<u8>]) -> Vec<u8> {
    [leb(items.len()), items.concat()].concat()
}

/// A module of one page of memory, exported, and `functions`, beside the manifest when `manifest` is set.
fn module(functions: &[Function], manifest: bool) -> Vec<u8> {
    let types = vector(&[vec![0x60, 1, 0x7f, 1, 0x7f], vec![0x60, 1, 0x7f, 1, 0x7e]]);
    let indices: Vec<Vec<u8>> = functions
        .iter()
        .map(|function| match function.signature {
            Signature::Narrow => vec![0],
            Signature::Wide => vec![1],
        })
        .collect();
    let name = |name: &str| [leb(name.len()), name.as_bytes().to_vec()].concat();
    let exports: Vec<Vec<u8>> = iter::once([name("memory"), vec![2, 0]].concat())
        .chain(functions.iter().enumerate().map(|(at, function)| [name(function.export), vec![0], leb(at)].concat()))
        .collect();
    let bodies: Vec<Vec<u8>> = functions
        .iter()
        .map(|function| {
            let code = [vec![0], function.body.clone(), vec![0x0b]].concat();
            [leb(code.len()), code].concat()
        })
        .collect();
    let custom = [name(SECTION_NAME), MANIFEST.to_vec()].concat();
    let sections = [
        wasm_section(1, &types),
        wasm_section(3, &vector(&indices)),
        wasm_section(5, &[1, 0, 1]),
        wasm_section(7, &vector(&exports)),
        wasm_section(10, &vector(&bodies)),
    ];
    let declared = if manifest {
        wasm_section(0, &custom)
    } else {
        Vec::new()
    };

    [b"\0asm\x01\0\0\0".to_vec(), sections.concat(), declared].concat()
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
        let step = executor.start(Digest::of(&wasm), Some(&wasm), request::<Double>(&Number { value: 1 }), LIMITS);
        assert_eq!(reason(&step), FaultReason::BundleInvalid, "{step:?}");
    }
}

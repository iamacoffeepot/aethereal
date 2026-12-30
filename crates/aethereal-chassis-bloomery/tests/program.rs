//! Programs on the native host (ADR-0064, ADR-0036): a real program holding the journal, kept in a real directory, and
//! the driver, whose runs the native executor compiles and runs from a real `.wasm` bundle, built for wasm32 by the
//! build script.
#![allow(clippy::disallowed_methods, reason = "a test reads the bundle it runs and lays out its directory")]

use aethereal_actor::Answered;
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Entry, ErasedRef, GetHead, HeadIs, Journal,
    JournalSettings, KindSchema, ReadArtifact, ReadEntries, ReadSchema, Ref, SchemaRead, Seq,
};
use aethereal_bloomery_program::{
    BundleDescribed, BundleManifest, Call, Called, DescribeBundle, Driver, DriverSettings, Fault, FaultReason,
    Memoized, Program, ProgramManifest, ProgramRef, Requested, SECTION_NAME, Transition, read_manifest, section,
};
use aethereal_chassis_headless::Headless;
use aethereal_data::{Budget, Kind, KindId, Plain, from_bytes, to_bytes};
use aethereal_guest_program::{
    ClockEcho, Clocked, Double, Doubled, Echoed, HttpsProbe, Number, Numbers, OOM_BYTES_PER_UNIT, Oom, Orphan,
    PanicTrap, Report, SampledEcho, Spin, Sum, SumRefs, VERBOSE_BYTES, Verbose, verbose_detail,
};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Host};
use core::num::NonZeroU32;
use core::str;
use std::path::PathBuf;
use std::{env, fs, process, thread};

/// A directory for one test, named for it, removed when dropped: the journal is kept beneath `journal/`.
struct Dir(PathBuf);

impl Dir {
    /// An empty directory for `test`.
    fn new(test: &str) -> Self {
        let root = env::temp_dir().join(format!("aethereal-bloomery-program-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&root);

        Self(root)
    }

    /// The journal's settings, kept here, within bounds no test reaches but the bundle fits.
    fn settings(&self) -> JournalSettings {
        JournalSettings {
            root: self.0.join("journal").display().to_string(),
            most_artifact_bytes: 1 << 24,
            most_batch_events: 64,
            most_read_entries: 64,
            ..JournalSettings::default()
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A program holding the journal, kept in `dir`, and the driver, within `driver`, built and started.
fn engine(dir: &Dir, driver: DriverSettings) -> Result<Harness<Headless>, Unheard> {
    engine_on(dir, driver, EngineSettings::default())
}

/// A program holding the journal in `dir` and the driver as `driver` says, on an engine sized as `sized` says, built
/// and started.
fn engine_on(dir: &Dir, driver: DriverSettings, sized: EngineSettings) -> Result<Harness<Headless>, Unheard> {
    Harness::of(
        Headless::program()
            .with_engine(sized)
            .root_by::<aethereal_chassis_bloomery::host::NativeJournal>(dir.settings())
            .root_by::<aethereal_chassis_bloomery::host::NativeDriver>(driver),
    )
}

/// The bundle the build script built, as its `.wasm` bytes.
fn wasm() -> Vec<u8> {
    let Ok(wasm) = fs::read(env!("AETHEREAL_GUEST_PROGRAM")) else {
        panic!("the build script built the bundle");
    };
    wasm
}

/// The log's head, as the journal answers it.
fn head(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(asked)? else {
        panic!("the journal answers its head");
    };

    Ok(head)
}

/// Appends `batch` at the head as it is, which commits.
fn commit(harness: &mut Harness<Headless>, batch: &Batch) -> Result<(), Unheard> {
    let journal = harness.root::<Journal>();
    let expect_head = head(harness)?;
    let batch = harness.put(to_bytes(batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head, batch })?;
    let Answered::Yes(appended) = harness.answer(asked)? else {
        panic!("the journal answers every append");
    };
    assert!(matches!(appended, Appended::Committed { .. }), "the batch commits, not {appended:?}");

    Ok(())
}

/// Commits `bundle` as a blob, and the numbers `values`, each a number of its own, in one batch with a number as its
/// event so it holds one: the bundle and each number staged returned.
fn seed(
    harness: &mut Harness<Headless>,
    bundle: Vec<u8>,
    values: &[u32],
) -> Result<(Ref<Blob>, Vec<Ref<Number>>), Unheard> {
    let mut batch = Batch::new();
    let bundle = batch.stage(&Blob(bundle))?;
    let numbers = values.iter().map(|&value| batch.stage(&Number { value })).collect::<Result<Vec<_>, _>>()?;
    batch.event(&Number { value: 0 }, Cause::Seed)?;
    commit(harness, &batch)?;

    Ok((bundle, numbers))
}

/// Commits `input` as an artifact, and answers with its reference.
fn stage(harness: &mut Harness<Headless>, input: &Numbers) -> Result<Ref<Numbers>, Unheard> {
    let mut batch = Batch::new();
    let staged = batch.stage(input)?;
    batch.event(&Number { value: 0 }, Cause::Seed)?;
    commit(harness, &batch)?;

    Ok(staged)
}

/// What the driver answers a call of `P` of `bundle` on `input`, seeded.
fn call<P: Program>(
    harness: &mut Harness<Headless>,
    bundle: Ref<Blob>,
    input: Ref<P::Input>,
) -> Result<Called, Unheard> {
    let driver = harness.root::<Driver>();
    let program = ProgramRef::of::<P>(bundle);
    let asked = harness.ask(driver, &Call { program, input: input.erase(), cause: Cause::Seed })?;
    let Answered::Yes(called) = harness.answer(asked)? else {
        panic!("the driver answers every call");
    };

    Ok(called)
}

/// Why the call answered `called` failed, which it did.
fn fault_reason(called: &Called) -> FaultReason {
    let Called::Fault { reason, .. } = called else {
        panic!("the call fails, not {called:?}");
    };
    *reason
}

/// Every entry of the log.
fn log(harness: &mut Harness<Headless>) -> Result<Vec<Entry>, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 64 })?;
    let Answered::Yes(EntriesRead::Read { entries, .. }) = harness.answer(asked)? else {
        panic!("the journal reads its log");
    };
    let bytes = harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 20))?)
}

/// The events of `K` in `entries`, each with its position and cause.
fn events<K: Kind + Plain>(entries: &[Entry]) -> Vec<(Seq, Cause, K)> {
    entries
        .iter()
        .filter(|entry| entry.kind_key == K::KEY)
        .filter_map(|entry| {
            let event = from_bytes::<K>(&entry.payload, &mut Budget::new(1 << 16)).ok()?;
            Some((entry.seq, entry.cause, event))
        })
        .collect()
}

/// The artifact `reference` names, as the journal keeps it on disk.
fn artifact<K: Kind + Plain>(harness: &mut Harness<Headless>, reference: ErasedRef) -> Result<K, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadArtifact { digest: reference.digest() })?;
    let Answered::Yes(ArtifactRead::Found { kind_id, payload, .. }) = harness.answer(asked)? else {
        panic!("the journal keeps the artifact");
    };
    assert_eq!(kind_id, KindId::of::<K>());
    let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(from_bytes::<K>(&bytes, &mut Budget::new(1 << 16))?)
}

/// The settings of a driver that runs every program here, unless a test bounds one tighter.
fn settings() -> DriverSettings {
    DriverSettings { most_concurrent_runs: 2, memory_limit_bytes: 16 << 20, ..DriverSettings::default() }
}

#[test]
fn a_bundle_is_described_from_its_section_as_its_programs_declare() -> Result<(), Unheard> {
    // Catches a description read from anything but the bundle's own section, or one that loses a program's mode, doc,
    // or kinds on its way through the journal and the driver.
    let dir = Dir::new("describe");
    let mut harness = engine(&dir, settings())?;
    let (bundle, _) = seed(&mut harness, wasm(), &[])?;
    let driver = harness.root::<Driver>();
    let asked = harness.ask(driver, &DescribeBundle { bundle })?;
    let Answered::Yes(BundleDescribed::Found { manifest }) = harness.answer(asked)? else {
        panic!("the bundle is described");
    };
    let bytes = harness.read(&manifest).map(<[u8]>::to_vec).unwrap_or_default();
    let described = from_bytes::<BundleManifest>(&bytes, &mut Budget::new(1 << 20))?;

    let declared = BundleManifest {
        programs: vec![
            ProgramManifest::of::<Double>(),
            ProgramManifest::of::<SumRefs>(),
            ProgramManifest::of::<Orphan>(),
            ProgramManifest::of::<Spin>(),
            ProgramManifest::of::<Oom>(),
            ProgramManifest::of::<PanicTrap>(),
            ProgramManifest::of::<SampledEcho>(),
            ProgramManifest::of::<Verbose>(),
            ProgramManifest::of::<ClockEcho>(),
            ProgramManifest::of::<HttpsProbe>(),
        ],
    };
    assert_eq!(described, declared);

    Ok(())
}

#[test]
fn a_pure_run_commits_its_transition_and_the_same_call_again_is_memoized() -> Result<(), Unheard> {
    // Catches a run whose result is not what the module made, a transition not caused by its request, and a second
    // call of a pure program on the same input that runs it again rather than reusing the first's result.
    let dir = Dir::new("double");
    let mut harness = engine(&dir, settings())?;
    let (bundle, numbers) = seed(&mut harness, wasm(), &[21])?;

    let Called::Transition { seq, result } = call::<Double>(&mut harness, bundle, numbers[0])? else {
        panic!("the run finishes");
    };
    assert_eq!(artifact::<Doubled>(&mut harness, result)?, Doubled { value: 42 });
    let entries = log(&mut harness)?;
    let transitions = events::<Transition>(&entries);
    let [(at, Cause::Entry(request), transition)] = transitions.as_slice() else {
        panic!("one transition, caused by its request, not {transitions:?}");
    };
    assert_eq!((*at, transition.result), (seq, result));
    assert!(entries.iter().any(|entry| entry.seq == *request));

    let again = call::<Double>(&mut harness, bundle, numbers[0])?;
    assert!(matches!(again, Called::Memoized { result: reused, of, .. } if reused == result && of == seq), "{again:?}");

    Ok(())
}

#[test]
fn a_run_reads_what_it_names_from_the_journal_in_one_round_and_commits_what_it_staged() -> Result<(), Unheard> {
    // Catches a read the executor does not resume the run with, artifacts handed back in another order than asked,
    // and an intermediate artifact, or its kind's schema, not committed beside the result that cites it.
    let dir = Dir::new("sum");
    let mut harness = engine(&dir, settings())?;
    let (bundle, numbers) = seed(&mut harness, wasm(), &[3, 4, 5])?;
    let input = stage(&mut harness, &Numbers { numbers: numbers.clone() })?;

    let Called::Transition { result, .. } = call::<SumRefs>(&mut harness, bundle, input)? else {
        panic!("the run finishes");
    };
    let report = artifact::<Report>(&mut harness, result)?;
    assert_eq!(artifact::<Sum>(&mut harness, report.sum.erase())?, Sum { total: 12, parts: numbers });
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadSchema { kind_id: KindId::of::<Sum>() })?;
    assert_eq!(harness.answer(asked)?, Answered::Yes(SchemaRead::Found(KindSchema::of::<Sum>())));

    Ok(())
}

#[test]
fn a_run_that_stages_what_its_result_does_not_reach_is_a_fault() -> Result<(), Unheard> {
    // Catches an executor's output committed unchecked, an orphan artifact entering the journal.
    let dir = Dir::new("orphan");
    let mut harness = engine(&dir, settings())?;
    let (bundle, numbers) = seed(&mut harness, wasm(), &[1])?;

    assert_eq!(fault_reason(&call::<Orphan>(&mut harness, bundle, numbers[0])?), FaultReason::OrphanStaged);

    Ok(())
}

#[test]
fn a_run_that_burns_its_fuel_is_out_of_fuel() -> Result<(), Unheard> {
    // Catches a store given no fuel bound, which loops for ever on a compute thread, or fuel exhaustion read as any
    // trap.
    let dir = Dir::new("spin");
    let mut harness = engine(&dir, DriverSettings { fuel_per_run: 1_000_000, ..settings() })?;
    let (bundle, numbers) = seed(&mut harness, wasm(), &[1])?;

    assert_eq!(fault_reason(&call::<Spin>(&mut harness, bundle, numbers[0])?), FaultReason::OutOfFuel);

    Ok(())
}

#[test]
fn a_run_that_outgrows_its_memory_is_out_of_memory() -> Result<(), Unheard> {
    // Catches a memory bound not enforced on the run's store, and a growth refused read as the trap the module's
    // allocator makes of it.
    let dir = Dir::new("oom");
    let mut harness = engine(&dir, settings())?;
    let most = u32::try_from((16 << 20) / OOM_BYTES_PER_UNIT).unwrap_or(u32::MAX);
    let (bundle, numbers) = seed(&mut harness, wasm(), &[1, most])?;

    let Called::Transition { result, .. } = call::<Oom>(&mut harness, bundle, numbers[0])? else {
        panic!("a run within its memory finishes");
    };
    let held = u32::try_from(OOM_BYTES_PER_UNIT).unwrap_or(u32::MAX);
    assert_eq!(artifact::<Doubled>(&mut harness, result)?, Doubled { value: held });
    assert_eq!(fault_reason(&call::<Oom>(&mut harness, bundle, numbers[1])?), FaultReason::OutOfMemory);

    Ok(())
}

#[test]
fn a_run_that_panics_is_trapped() -> Result<(), Unheard> {
    // Catches a trap that takes the host down with it, or one read as running out of memory or fuel.
    let dir = Dir::new("panic");
    let mut harness = engine(&dir, settings())?;
    let (bundle, numbers) = seed(&mut harness, wasm(), &[1])?;

    assert_eq!(fault_reason(&call::<PanicTrap>(&mut harness, bundle, numbers[0])?), FaultReason::Trapped);

    Ok(())
}

#[test]
fn a_programs_failure_said_at_length_reaches_the_journal_and_its_caller_whole() -> Result<(), Unheard> {
    // Catches a detail carried inline in the job's answer or the call's, which a turn cannot read past its limit on
    // one piece of mail, so the program's own failure is lost to "the job did not finish" and its caller told nothing.
    let sized = EngineSettings { read_limit: 1024, ..EngineSettings::default() };
    assert!(VERBOSE_BYTES > usize::try_from(sized.read_limit).unwrap_or(usize::MAX));
    let dir = Dir::new("verbose");
    let mut harness = engine_on(&dir, settings(), sized)?;
    let (bundle, numbers) = seed(&mut harness, wasm(), &[1])?;

    let Called::Fault { seq, reason, detail } = call::<Verbose>(&mut harness, bundle, numbers[0])? else {
        panic!("the verbose program's call fails");
    };
    assert_eq!(reason, FaultReason::Failed);
    assert_eq!(harness.read(detail.as_bytes()), Some(verbose_detail().as_bytes()));
    let entries = log(&mut harness)?;
    let fault = events::<Fault>(&entries).into_iter().find(|(at, ..)| *at == seq).map(|(.., fault)| fault);
    assert_eq!(fault.map(|fault| fault.detail), Some(verbose_detail()));

    Ok(())
}

#[test]
fn a_sampled_program_runs_again_each_time_it_is_called() -> Result<(), Unheard> {
    // Catches a sampled run memoized as a pure one is, which would answer a fresh sample with a stale one.
    let dir = Dir::new("sampled");
    let mut harness = engine(&dir, settings())?;
    let (bundle, numbers) = seed(&mut harness, wasm(), &[9])?;

    let first = call::<SampledEcho>(&mut harness, bundle, numbers[0])?;
    let second = call::<SampledEcho>(&mut harness, bundle, numbers[0])?;
    let (Called::Transition { seq: first, result }, Called::Transition { seq: second, .. }) = (first, second) else {
        panic!("each call runs");
    };
    assert_ne!(first, second);
    assert_eq!(artifact::<Echoed>(&mut harness, result)?, Echoed { value: 9 });
    let entries = log(&mut harness)?;
    assert_eq!(events::<Transition>(&entries).len(), 2);
    assert!(events::<Memoized>(&entries).is_empty());

    Ok(())
}

#[test]
fn a_sampled_run_reads_and_sleeps_on_its_drivers_clock_and_commits_what_it_read() -> Result<(), Unheard> {
    // Catches a clock effect the real module cannot ask across its boundary, or the driver cannot answer, and a sleep
    // that resumes its run before the wall time reaches its deadline.
    let dir = Dir::new("clock");
    let mut harness = engine(&dir, settings())?;
    let (bundle, numbers) = seed(&mut harness, wasm(), &[10])?;

    let Called::Transition { seq, result } = call::<ClockEcho>(&mut harness, bundle, numbers[0])? else {
        panic!("the run finishes");
    };
    let Clocked { before, after } = artifact::<Clocked>(&mut harness, result)?;
    assert!(after >= before + 10, "it woke at {after}, short of {before} and 10 milliseconds");
    let entries = log(&mut harness)?;
    assert!(events::<Transition>(&entries).iter().any(|(at, ..)| *at == seq));

    Ok(())
}

/// The programs a hand-built module declares: what lets its manifest read, so the module is refused for itself.
const DECLARED: &[&section::Declared] = &[&section::Declared::of::<Double>()];
const ROOM: usize = section::room(DECLARED);
const LEN: usize = section::len::<ROOM>(DECLARED);
const MANIFEST: [u8; LEN] = section::bytes::<LEN, ROOM>(DECLARED);

/// `value` in unsigned LEB128.
fn leb(mut value: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    loop {
        let low = u8::try_from(value & 0x7f).unwrap_or(0);
        value >>= 7;
        if value == 0 {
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

/// A module declaring `double` in its manifest that imports one function, `env::f`, and has nothing else: what no
/// program module may be.
fn importing() -> Vec<u8> {
    let types = wasm_section(1, &[1, 0x60, 0, 0]);
    let imports = wasm_section(2, &[1, 3, b'e', b'n', b'v', 1, b'f', 0, 0]);
    let name = SECTION_NAME.as_bytes();
    let custom = wasm_section(0, &[leb(name.len()), name.to_vec(), MANIFEST.to_vec()].concat());

    [b"\0asm\x01\0\0\0".to_vec(), types, imports, custom].concat()
}

#[test]
fn a_bundle_that_imports_anything_is_invalid() -> Result<(), Unheard> {
    // Catches an executor that links a module whose manifest reads whatever it imports, handing a program a way out
    // of its inbox.
    let dir = Dir::new("import");
    let mut harness = engine(&dir, settings())?;
    let module = importing();
    assert!(read_manifest(&module).is_ok(), "the module's manifest reads, so the driver hands it to the executor");
    let (bundle, numbers) = seed(&mut harness, module, &[1])?;

    assert_eq!(fault_reason(&call::<Double>(&mut harness, bundle, numbers[0])?), FaultReason::BundleInvalid);

    Ok(())
}

#[test]
fn a_restarted_engine_reuses_a_pure_result_its_journal_kept() -> Result<(), Unheard> {
    // Catches a driver that knows only the runs of its own life, running a pure program again after a restart rather
    // than reading its result back from the log on disk.
    let dir = Dir::new("restart");
    let mut harness = engine(&dir, settings())?;
    let (bundle, numbers) = seed(&mut harness, wasm(), &[5])?;
    let Called::Transition { seq, result } = call::<Double>(&mut harness, bundle, numbers[0])? else {
        panic!("the run finishes");
    };
    drop(harness);

    let mut harness = engine(&dir, settings())?;
    let again = call::<Double>(&mut harness, bundle, numbers[0])?;
    assert!(matches!(again, Called::Memoized { result: reused, of, .. } if reused == result && of == seq), "{again:?}");
    assert_eq!(artifact::<Doubled>(&mut harness, result)?, Doubled { value: 10 });

    Ok(())
}

/// A program bundle declaring `double` whose `aethereal_start` recurses `depth` frames (spilling 8 `i64` values per
/// frame) and then executes `unreachable`. Completing all `depth` frames therefore traps with `unreachable`, whereas
/// exhausting the WebAssembly stack traps with `call stack exhausted`.
fn recursive_program(depth: usize) -> Vec<u8> {
    let vector = |items: &[Vec<u8>]| [leb(items.len()), items.concat()].concat();
    let name = |text: &str| [leb(text.len()), text.as_bytes().to_vec()].concat();
    let types = vector(&[vec![0x60, 1, 0x7f, 1, 0x7f], vec![0x60, 1, 0x7f, 1, 0x7e]]);
    // func 0: aethereal_alloc (i32)->i32, func 1: recurse (i32)->i32, func 2: aethereal_start (i32)->i64,
    // func 3: aethereal_resume (i32)->i64
    let functions = vector(&[vec![0], vec![0], vec![1], vec![1]]);
    let exports = vector(&[
        [name("memory"), vec![2, 0]].concat(),
        [name("aethereal_alloc"), vec![0, 0]].concat(),
        [name("aethereal_start"), vec![0, 2]].concat(),
        [name("aethereal_resume"), vec![0, 3]].concat(),
    ]);
    // aethereal_alloc: returns offset 0 in the 1-page memory.
    let alloc_body = vec![0, 0x41, 0, 0x0b];
    // recurse(n): if n == 0 return 0; else spill 8 i64s, call recurse(n - 1), sum and return.
    let mut recurse_body = vec![1, 1, 0x7f, 0x20, 0, 0x45, 0x04, 0x40, 0x41, 0, 0x0f, 0x0b];
    for offset in 0..8u8 {
        recurse_body.extend([0x20, 0, 0xad, 0x42, offset, 0x7c]);
    }
    recurse_body.extend([0x20, 0, 0x41, 1, 0x6b, 0x10, 1, 0x21, 1]);
    recurse_body.extend([0x7c; 7]);
    recurse_body.extend([0xa7, 0x20, 1, 0x6a, 0x0b]);
    // Encode `depth` as signed LEB128 for `i32.const` (unsigned LEB128 would sign-extend values whose top 7-bit
    // chunk has bit 6 set, turning e.g. 10,000 into a negative number).
    let mut sleb = Vec::new();
    let mut remaining = i32::try_from(depth).unwrap_or(i32::MAX);
    loop {
        let byte = u8::try_from(remaining & 0x7f).unwrap_or(0);
        remaining >>= 7;
        let done = (remaining == 0 && byte & 0x40 == 0) || (remaining == -1 && byte & 0x40 != 0);
        if done {
            sleb.push(byte);
            break;
        }
        sleb.push(byte | 0x80);
    }
    // aethereal_start: call recurse(depth), drop result, then trap with unreachable.
    let mut start_body = vec![0, 0x41];
    start_body.extend(sleb);
    start_body.extend([0x10, 1, 0x1a, 0x00, 0x0b]);
    let resume_body = vec![0, 0x42, 0, 0x0b];
    let bodies = vector(&[
        [leb(alloc_body.len()), alloc_body].concat(),
        [leb(recurse_body.len()), recurse_body].concat(),
        [leb(start_body.len()), start_body].concat(),
        [leb(resume_body.len()), resume_body].concat(),
    ]);
    let section_name = SECTION_NAME.as_bytes();
    let custom = wasm_section(0, &[leb(section_name.len()), section_name.to_vec(), MANIFEST.to_vec()].concat());

    [
        b"\0asm\x01\0\0\0".to_vec(),
        wasm_section(1, &types),
        wasm_section(3, &functions),
        wasm_section(5, &[1, 0, 1]),
        wasm_section(7, &exports),
        wasm_section(10, &bodies),
        custom,
    ]
    .concat()
}

#[test]
fn raised_max_wasm_stack_runs_and_traps_cleanly_from_a_two_mib_calling_thread() -> Result<(), Unheard> {
    // Catches Worker 0 running on a 2 MiB calling thread and aborting on its OS guard page instead of trapping
    // cleanly when `DriverSettings::max_wasm_stack_bytes` is raised above 512 KiB.
    let handle = thread::Builder::new().name(String::from("two-mib-caller")).stack_size(2 << 20).spawn(
        || -> Result<(), Unheard> {
            let dir = Dir::new("raised-stack");
            let driver = DriverSettings { max_wasm_stack_bytes: 4 << 20, fuel_per_run: 100_000_000, ..settings() };
            let sized = EngineSettings { workers: NonZeroU32::MIN, ..EngineSettings::default() };
            let mut harness = engine_on(&dir, driver, sized)?;

            // 30,000 frames (~800+ KiB) exceeds the 512 KiB default stack, so reaching `unreachable` proves the raised
            // 4 MiB stack limit is active end-to-end.
            let (deep_bundle, numbers) = seed(&mut harness, recursive_program(30_000), &[1])?;
            let Called::Fault { reason, detail, .. } = call::<Double>(&mut harness, deep_bundle, numbers[0])? else {
                panic!("deep recursive test module traps at unreachable");
            };
            assert_eq!(reason, FaultReason::Trapped);
            let deep_text = harness.read(detail.as_bytes()).and_then(|bytes| str::from_utf8(bytes).ok()).unwrap_or("");
            assert!(deep_text.contains("unreachable"), "expected unreachable after deep recursion, got: {deep_text}");

            // 250,000 frames (~8+ MiB) exceeds both the 4 MiB Wasm stack limit and the calling thread's 2 MiB OS stack,
            // so returning `FaultReason::Trapped` ("call stack exhausted") proves Worker 0 runs on its sized stack.
            let (overflow_bundle, numbers) = seed(&mut harness, recursive_program(250_000), &[2])?;
            let Called::Fault { reason, detail, .. } = call::<Double>(&mut harness, overflow_bundle, numbers[0])?
            else {
                panic!("overflow recursive test module traps on stack exhaustion");
            };
            assert_eq!(reason, FaultReason::Trapped);
            let overflow_text =
                harness.read(detail.as_bytes()).and_then(|bytes| str::from_utf8(bytes).ok()).unwrap_or("");
            assert!(overflow_text.contains("call stack exhausted"), "expected stack exhaustion, got: {overflow_text}");

            Ok(())
        },
    );
    let Ok(handle) = handle else {
        panic!("2 MiB test thread spawns");
    };
    let Ok(result) = handle.join() else {
        panic!("2 MiB test thread did not panic");
    };

    result
}

#[test]
fn a_restarted_headless_engine_marks_an_in_flight_request_interrupted_on_disk() -> Result<(), Unheard> {
    // Catches a headless SQLite restart failing to record `FaultReason::Interrupted` for a `Requested` entry left
    // in flight when the previous engine dropped mid-run.
    let dir = Dir::new("restart-interrupted");
    let (bundle, slow_input, fast_input) = {
        let mut harness = engine(&dir, settings())?;
        let (bundle, numbers) = seed(&mut harness, wasm(), &[60_000, 7])?;
        let driver = harness.root::<Driver>();
        let _in_flight = harness.ask(
            driver,
            &Call { program: ProgramRef::of::<ClockEcho>(bundle), input: numbers[0].erase(), cause: Cause::Seed },
        )?;
        // Step until the `Requested` entry commits to the SQLite ledger on disk, then drop the engine mid-run.
        while events::<Requested>(&log(&mut harness)?).is_empty() {
            harness.step();
        }
        (bundle, numbers[0], numbers[1])
    };

    let mut restarted = engine(&dir, settings())?;
    let called = call::<Double>(&mut restarted, bundle, fast_input)?;
    let Called::Transition { seq: transition_seq, result } = called else {
        panic!("new call completes after startup recovery, got {called:?}");
    };
    assert_eq!(artifact::<Doubled>(&mut restarted, result)?, Doubled { value: 14 });

    let entries = log(&mut restarted)?;
    let requests = events::<Requested>(&entries);
    let Some(slow_request_seq) =
        requests.iter().find_map(|(seq, _, req)| (req.input == slow_input.erase()).then_some(*seq))
    else {
        panic!("in-flight request persisted before restart");
    };
    let interrupted: Vec<_> = events::<Fault>(&entries)
        .into_iter()
        .filter(|(_, cause, fault)| {
            *cause == Cause::Entry(slow_request_seq) && fault.reason == FaultReason::Interrupted
        })
        .collect();
    assert_eq!(interrupted.len(), 1, "expected exactly one Interrupted fault for the abandoned request");
    assert!(interrupted[0].0 < transition_seq, "recovery must commit before post-restart calls run");

    Ok(())
}

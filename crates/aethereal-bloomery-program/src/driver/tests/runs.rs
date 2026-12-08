//! Each request's run, from its bundle's manifest to the terminal entry it commits.

use super::*;
use crate::{BundleManifest, ReadError, read_manifest};
use aethereal_actor::{Entry as Logged, Table, path};
use aethereal_bloomery_journal::{ArtifactRead, ReadArtifact, ReadSchema, SchemaRead};

/// The one fault `entries` hold, caused by the request at `request`.
fn the_fault(entries: &[Entry], request: u64) -> crate::Fault {
    let mut faults = faults(entries);
    assert_eq!(faults.len(), 1, "one fault is committed, of {entries:?}");
    let (_, cause, fault) = faults.remove(0);
    assert_eq!(cause, Cause::Entry(Seq::new(request)));

    fault
}

/// The fault the driver commits for the request `batch` makes, run over `vault`.
fn fault_of(vault: Shared, batch: &Batch) -> Result<crate::Fault, Unheard> {
    let mut harness = over(vault)?;
    commit(&mut harness, batch)?;
    settle(&mut harness);

    Ok(the_fault(&log(&mut harness)?, 1))
}

/// The names of the resources logged as dropped by each [`ProgramRun`] that turned since the engine began recording
/// turns, as of the last step: what each gave and no mail carried, or was handed and did not take (ADR-0010).
fn dropped_by_runs(harness: &mut Harness<Desk>) -> Vec<String> {
    let engine = Steps::engine(harness.host());
    let mut seats: Vec<_> = engine
        .take_turned()
        .into_iter()
        .filter(|turned| *turned.path.last().kind() == ProgramRun::NAME)
        .map(|turned| turned.actor)
        .collect();
    seats.sort_by_key(|seated| (seated.seat.number(), seated.id.bits()));
    seats.dedup();

    seats
        .into_iter()
        .flat_map(|seated| engine.log(seated))
        .filter_map(|entry| match entry {
            Logged::Dropped(name) => Some(name.to_string()),
            _ => None,
        })
        .collect()
}

/// A batch staging the bundle, the numbers `values`, and the numbers' list, and requesting `SumAll` on the list: their
/// references returned beside it.
fn summing(values: &[u32]) -> (Batch, Vec<Ref<Number>>) {
    let mut batch = Batch::new();
    let Ok(bundle) = batch.stage(&bundle()) else {
        panic!("the bundle stages");
    };
    let refs: Vec<Ref<Number>> = values.iter().filter_map(|&value| batch.stage(&Number { value }).ok()).collect();
    let Ok(input) = batch.stage(&numbers(refs.clone())) else {
        panic!("the numbers stage");
    };
    assert_eq!(batch.event(&Requested::for_program::<SumAll>(bundle, input), Cause::Seed), Ok(()));

    (batch, refs)
}

#[test]
fn a_request_commits_its_runs_transition_with_what_it_staged_caused_by_the_request() -> Result<(), Unheard> {
    // Catches a transition not caused by its request, a result whose artifacts or kinds' schemas are not committed with
    // it, reads answered out of order or not at all, and a run that lets go of its suspended run by giving it to no
    // mail, which the engine drops and logs as lost, where closing drops what it holds with no record (ADR-0010).
    let mut harness = fresh()?;
    Steps::engine(harness.host()).record_turns();
    let (batch, refs) = summing(&[1, 2]);
    commit(&mut harness, &batch)?;
    settle(&mut harness);

    let entries = log(&mut harness)?;
    let sum = sum_ref(4, refs);
    let [(seq, cause, transition)] = transitions(&entries).try_into().unwrap_or_else(|all| panic!("{all:?}"));
    assert_eq!((seq, cause), (Seq::new(2), Cause::Entry(Seq::new(1))));
    assert_eq!(transition.result_for::<SumAll>(), Some(sum));
    let journal = harness.root::<Journal>();
    let artifact = harness.ask(journal, &ReadArtifact { digest: sum.digest() })?;
    let schema = harness.ask(journal, &ReadSchema { kind_id: KindId::of::<Sum>() })?;
    assert!(matches!(harness.answer(artifact)?, Answered::Yes(ArtifactRead::Found { .. })));
    assert_eq!(harness.answer(schema)?, Answered::Yes(SchemaRead::Found(KindSchema::of::<Sum>())));
    assert_eq!(dropped_by_runs(&mut harness), Vec::<String>::new());

    Ok(())
}

#[test]
fn a_read_of_an_artifact_the_journal_lacks_reads_as_missing_to_the_program() -> Result<(), Unheard> {
    // Catches a missing artifact handed to the program as empty bytes, or a read round that waits for good on it.
    let (batch, refs) = summing(&[1, 2]);
    let vault = Shared::over(&Arc::new(Memory::default())).forgetting(vec![refs[1].digest()]);
    let fault = fault_of(vault, &batch)?;

    assert_eq!(fault.reason, FaultReason::Trapped);
    assert_eq!(fault.detail, ReadError::Missing(refs[1].erase()).to_string());

    Ok(())
}

#[test]
fn a_pure_programs_result_is_reused_without_running_it_and_a_sampled_ones_or_a_fault_never_is() -> Result<(), Unheard> {
    // Catches a pure request run again, a sampled one reused, a reuse naming another transition than the one that made
    // the result, and a failed run's fault reused as though it were a result.
    let mut harness = fresh()?;
    let (batch, program, input) = requesting::<Double>(&bundle(), 3);
    commit(&mut harness, &batch)?;
    settle(&mut harness);

    let mut again = Batch::new();
    assert_eq!(again.event(&Requested { program, input: input.erase() }, Cause::Seed), Ok(()));
    commit(&mut harness, &again)?;
    let reused = settle(&mut harness);

    let entries = log(&mut harness)?;
    let reuse = Memoized { program, input: input.erase(), result: doubled_ref(6).erase(), of: Seq::new(2) };
    assert_eq!(memoized(&entries), vec![(Seq::new(4), Cause::Entry(Seq::new(3)), reuse)]);
    assert_eq!(count::<CompileProgramBundle>(&reused), 0);

    let sampled = summing(&[1]).0;
    for _ in 0..2 {
        commit(&mut harness, &sampled)?;
        assert_eq!(count::<CompileProgramBundle>(&settle(&mut harness)), 0);
    }
    let (failing, failing_program, failing_input) = requesting::<Failing>(&bundle(), 1);
    commit(&mut harness, &failing)?;
    settle(&mut harness);
    let mut failing_again = Batch::new();
    let request = Requested { program: failing_program, input: failing_input.erase() };
    assert_eq!(failing_again.event(&request, Cause::Seed), Ok(()));
    commit(&mut harness, &failing_again)?;
    settle(&mut harness);

    let entries = log(&mut harness)?;
    assert_eq!(transitions(&entries).len(), 3, "each sampled run commits its own transition");
    assert_eq!(faults(&entries).len(), 2, "each failing run fails anew");
    assert_eq!(memoized(&entries).len(), 1);

    Ok(())
}

#[test]
fn a_call_is_answered_as_its_request_ends_and_a_bundle_is_described_from_its_section() -> Result<(), Unheard> {
    // Catches a call answered before its terminal entry commits or with another request's, a reuse answered as a run,
    // and a description that runs the bundle or reads another section.
    let mut harness = fresh()?;
    let (batch, bundle_ref, input) = seeding(&bundle(), 4);
    commit(&mut harness, &batch)?;
    let mut invalid = Batch::new();
    let Ok(not_a_module) = invalid.stage(&Blob(b"not a module".to_vec())) else {
        panic!("a blob stages");
    };
    assert_eq!(invalid.event(&Number { value: 0 }, Cause::Seed), Ok(()));
    commit(&mut harness, &invalid)?;

    let double = ProgramRef::of::<Double>(bundle_ref);
    let failing = ProgramRef::of::<Failing>(bundle_ref);
    let result = doubled_ref(8).erase();
    assert_eq!(call(&mut harness, double, input.erase())?, Called::Transition { seq: Seq::new(4), result });
    let memoized = Called::Memoized { seq: Seq::new(6), result, of: Seq::new(4) };
    assert_eq!(call(&mut harness, double, input.erase())?, memoized);
    let Called::Fault { seq, reason, detail } = call(&mut harness, failing, input.erase())? else {
        panic!("the failing program's call fails");
    };
    assert_eq!((seq, reason), (Seq::new(8), FaultReason::Trapped));
    assert_eq!(harness.read(detail.as_bytes()), Some(FAILING_DETAIL.as_bytes()));

    let driver = harness.root::<Driver>();
    let found = harness.ask(driver, &DescribeBundle { bundle: bundle_ref })?;
    let Answered::Yes(BundleDescribed::Found { manifest }) = harness.answer(found)? else {
        panic!("the bundle is described");
    };
    let manifest = harness.read(&manifest).map(<[u8]>::to_vec).unwrap_or_default();
    let manifest = from_bytes::<BundleManifest>(&manifest, &mut Budget::new(1 << 20))?;
    assert_eq!(Ok(manifest), read_manifest(&bundle().0));
    let invalid = harness.ask(driver, &DescribeBundle { bundle: not_a_module })?;
    let missing = harness.ask(driver, &DescribeBundle { bundle: staged(&Blob(Vec::new())) })?;
    assert!(matches!(harness.answer(invalid)?, Answered::Yes(BundleDescribed::Invalid { .. })));
    assert!(matches!(harness.answer(missing)?, Answered::Yes(BundleDescribed::Missing)));

    Ok(())
}

#[test]
fn an_executor_without_the_bundle_compiled_is_handed_its_bytes_once() -> Result<(), Unheard> {
    // Catches a driver that compiles a bundle on every run rather than caching its compiled code handle once.
    let mut harness = fresh()?;
    let (batch, program, _) = requesting::<Double>(&bundle(), 3);
    commit(&mut harness, &batch)?;
    assert_eq!(count::<CompileProgramBundle>(&settle(&mut harness)), 1, "the bundle compiles once on its first run");

    let mut other = Batch::new();
    let staged = other.stage(&Number { value: 5 });
    let Ok(five) = staged else {
        panic!("a number stages");
    };
    assert_eq!(other.event(&Requested { program, input: five.erase() }, Cause::Seed), Ok(()));
    commit(&mut harness, &other)?;

    assert_eq!(
        count::<CompileProgramBundle>(&settle(&mut harness)),
        0,
        "subsequent runs reuse the cached ProgramBundleCode"
    );
    assert_eq!(transitions(&log(&mut harness)?).len(), 2);

    Ok(())
}

#[test]
fn an_output_that_breaks_what_a_programs_must_hold_to_commits_as_a_fault() -> Result<(), Unheard> {
    // Catches an output committed with an artifact its result does not reach, an event a program forged, or a result
    // of another kind than its program declares.
    let calm = || Shared::over(&Arc::new(Memory::default()));
    let orphan = fault_of(calm(), &requesting::<Orphan>(&bundle(), 1).0)?;
    let forged = fault_of(calm(), &requesting::<Forge>(&bundle(), 1).0)?;
    let misdeclared = fault_of(calm(), &requesting::<Misdeclared>(&misdeclared(), 1).0)?;

    assert_eq!(orphan.reason, FaultReason::OrphanStaged);
    assert_eq!(forged.reason, FaultReason::DisallowedEffect);
    assert_eq!(misdeclared.reason, FaultReason::Failed);

    Ok(())
}

#[test]
fn a_run_that_asks_for_an_effect_is_let_go_and_fails() -> Result<(), Unheard> {
    // Catches a suspended run kept alive after its effect is refused, a ProgramRun child left running after fault, and
    // a run let go of by giving it to no mail, which the engine drops and logs as lost (ADR-0010).
    let mut harness = fresh()?;
    Steps::engine(harness.host()).record_turns();
    commit(&mut harness, &requesting::<Effect>(&bundle(), 1).0)?;
    settle(&mut harness);

    assert_eq!(the_fault(&log(&mut harness)?, 1).reason, FaultReason::DisallowedEffect);
    let run_path = path::<ProgramRun>(1);
    let engine = Steps::engine(harness.host());
    assert!(Table::resolve(engine.table(), run_path.names()).is_none(), "ProgramRun closes after faulting");
    assert_eq!(dropped_by_runs(&mut harness), Vec::<String>::new());

    Ok(())
}

#[test]
fn a_fault_detail_longer_than_a_turn_reads_of_mail_reaches_the_journal_and_its_caller_whole() -> Result<(), Unheard> {
    // Catches a detail carried as text inline in the job's answer or the call's, which a turn cannot read past its
    // limit on one piece of mail, so the run's fault is lost to "the job did not finish" and its caller told nothing.
    let engine = EngineSettings { read_limit: 1024, ..EngineSettings::default() };
    assert!(VERBOSE_BYTES > usize::try_from(engine.read_limit).unwrap_or(usize::MAX));
    let vault = Shared::over(&Arc::new(Memory::default()));
    let mut harness = running_on(Arc::new(Holding::over(vault, Vec::new())), DriverSettings::default(), engine)?;
    let (batch, bundle_ref, input) = seeding(&bundle(), 1);
    commit(&mut harness, &batch)?;

    let verbose = ProgramRef::of::<Verbose>(bundle_ref);
    let Called::Fault { seq, reason, detail } = call(&mut harness, verbose, input.erase())? else {
        panic!("the verbose program's call fails");
    };
    assert_eq!(reason, FaultReason::Trapped);
    assert_eq!(harness.read(detail.as_bytes()), Some(verbose_detail().as_bytes()));
    let entries = log(&mut harness)?;
    let fault = faults(&entries).into_iter().find(|(at, ..)| *at == seq).map(|(.., fault)| fault);
    assert_eq!(fault.map(|fault| fault.detail), Some(verbose_detail()));

    Ok(())
}

#[test]
fn a_request_its_bundle_or_input_cannot_run_fails_before_it_starts() -> Result<(), Unheard> {
    // Catches a run started on a bundle the journal lacks or that is not a module, of a program it does not declare,
    // or on an input that is missing or of another kind than the program takes.
    let calm = || Shared::over(&Arc::new(Memory::default()));
    let (batch, program, input) = requesting::<Double>(&bundle(), 1);
    let bundle_missing = fault_of(calm().forgetting(vec![program.bundle.digest()]), &batch)?;
    let input_missing = fault_of(calm().forgetting(vec![input.digest()]), &batch)?;
    let invalid = fault_of(calm(), &requesting::<Double>(&Blob(b"not a module".to_vec()), 1).0)?;

    let mut unknown = Batch::new();
    let staged = unknown.stage(&bundle()).and_then(|bundle| Ok((bundle, unknown.stage(&Number { value: 1 })?)));
    let Ok((bundle_ref, one)) = staged else {
        panic!("a bundle and a number stage");
    };
    let absent = ProgramRef { bundle: bundle_ref, name: ProgramName::new("absent") };
    assert_eq!(unknown.event(&Requested { program: absent, input: one.erase() }, Cause::Seed), Ok(()));
    let unknown = fault_of(calm(), &unknown)?;

    let mut mistyped = Batch::new();
    let Ok(doubled) = mistyped.stage(&Doubled { value: 1 }) else {
        panic!("a doubled number stages");
    };
    let mistaken = Requested { program, input: doubled.erase() };
    let staged = mistyped.stage(&bundle()).and_then(|_| mistyped.event(&mistaken, Cause::Seed));
    assert_eq!(staged, Ok(()));
    let mistyped = fault_of(calm(), &mistyped)?;

    assert_eq!(bundle_missing.reason, FaultReason::BundleMissing);
    assert_eq!(input_missing.reason, FaultReason::InputMissing);
    assert_eq!(invalid.reason, FaultReason::BundleInvalid);
    assert_eq!(unknown.reason, FaultReason::UnknownProgram);
    assert_eq!(mistyped.reason, FaultReason::InputType);

    Ok(())
}

#[test]
fn a_faults_detail_is_cut_to_its_bound_on_a_character_boundary() -> Result<(), Unheard> {
    // Catches a detail committed whole past its bound, or cut inside a character, which is no longer text.
    let runner = Holding::over(Shared::over(&Arc::new(Memory::default())), Vec::new());
    let settings = DriverSettings { most_fault_detail_bytes: 5, ..DriverSettings::default() };
    let mut harness = running(Arc::new(runner), settings)?;
    commit(&mut harness, &requesting::<Failing>(&bundle(), 1).0)?;
    settle(&mut harness);

    assert_eq!(the_fault(&log(&mut harness)?, 1).detail, "éé");

    Ok(())
}

#[test]
fn a_run_reading_more_than_64_artifacts_pipelines_reads_in_order() -> Result<(), Unheard> {
    // Catches a read window that drops targets past `MOST_INFLIGHT_READS`, mis-indexes pipelined replies, or hangs
    // before resuming the run.
    let mut harness = fresh()?;
    let values: Vec<u32> = (1_u32..=150).collect();
    let (batch, refs) = summing(&values);
    commit(&mut harness, &batch)?;
    settle(&mut harness);

    let entries = log(&mut harness)?;
    let expected: u32 = values.iter().copied().sum::<u32>() + 1;
    let expected_ref = sum_ref(expected, refs);
    let [(_, cause, transition)] = transitions(&entries).try_into().unwrap_or_else(|all| panic!("{all:?}"));
    assert_eq!(cause, Cause::Entry(Seq::new(1)));
    assert_eq!(transition.result, expected_ref.erase());

    Ok(())
}

#[test]
fn an_unanswered_compile_job_preserves_its_reason_in_the_fault_detail() -> Result<(), Unheard> {
    // Catches a driver fault that discards `Unanswered` behind a generic string when a compile job fails to answer.
    let runner =
        Arc::new(Holding::over(Shared::over(&Arc::new(Memory::default())), vec![KindId::of::<CompileProgramBundle>()]));
    let mut harness = running(Arc::clone(&runner), DriverSettings::default())?;
    commit(&mut harness, &requesting::<Double>(&bundle(), 7).0)?;
    settle(&mut harness);
    assert_eq!(runner.count(), 1);
    runner.fail_all();
    harness.step();
    settle(&mut harness);

    let fault = the_fault(&log(&mut harness)?, 1);
    assert_eq!(fault.reason, FaultReason::Failed);
    assert!(fault.detail.contains("Faulted"), "expected Unanswered::Faulted in detail, got {:?}", fault.detail);

    Ok(())
}

//! The WASI root on a desk whose host hands it a scripted executor, each run on a worker whose blocking turn the test
//! pumps as the harness hands it out (ADR-0071, ADR-0072).

use crate::{
    ExecuteWasi, Exited, RunBounds, RunWasi, Staged, StoreEntry, Variable, Wasi, WasiConfig, WasiExecutor,
    WasiFaultReason, WasiHost, WasiLimits, WasiOutcome, WasiRan, WasiRun, WasiSettings, WasiWorker,
};
use aethereal_actor::{Answered, Bytes, Cancels, Fault, Time, Turn, Unanswered, actor, path};
use aethereal_data::{Bound, Budget, Digest, KindId, Plain, from_bytes, text, to_bytes};
use aethereal_substrate::harness::{Asked, Benched, Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

desk!(
    /// A desk whose host hands the root the scripted executor.
    struct Desk(());
);

desk!(
    /// A desk whose host hands the root no executor.
    struct Bare(());
);

/// The root begun as a host begins it, handed the scripted executor.
impl Bootstrap<Desk> for Wasi {
    const SECTION: &'static str = "wasi";
    type Settings = WasiSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: WasiSettings, (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(), Unbuilt> {
        let bounds = settings.bounds().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        let host = cx.hand(WasiHost::new(scripted()));
        cx.begin(&(), WasiConfig { bounds, host: Some(host) })?;

        Ok(())
    }
}

/// The root begun on a host that has no executor to hand it.
impl Bootstrap<Bare> for Wasi {
    const SECTION: &'static str = "wasi";
    type Settings = WasiSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: WasiSettings, (): (), cx: &mut Bootstrapping<'_, Bare, Self>) -> Result<(), Unbuilt> {
        let bounds = settings.bounds().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        cx.begin(&(), WasiConfig { bounds, host: None })?;

        Ok(())
    }
}

/// What the scripted executor does with a run, chosen by its module's digest.
#[derive(Debug, Clone, Copy)]
enum Script {
    /// Exits 0, its result its input, a file staged for each store entry under its digest holding its bytes, its
    /// standard output the bounds it was run within, and its standard error empty.
    Echo,
    /// Exits with this code, leaving nothing.
    Exit(u32),
    /// Faults for this reason.
    Fault(WasiFaultReason),
}

/// An executor that answers each run as the script of its module says, and refuses a module it has no script for.
struct Scripted(BTreeMap<Digest, Script>);

impl WasiExecutor for Scripted {
    fn run(&self, run: WasiRun, _: Option<&dyn Cancels>) -> WasiOutcome {
        self.outcome(&run)
    }
}

impl Scripted {
    /// What the script of `run`'s module says it comes to.
    fn outcome(&self, run: &WasiRun) -> WasiOutcome {
        let Some(script) = self.0.get(&run.module_digest) else {
            return WasiOutcome::Fault { reason: WasiFaultReason::InvalidModule, detail: text!("no script") };
        };
        match *script {
            Script::Echo => WasiOutcome::Exited(Exited {
                exit_code: 0,
                result: Some(run.input.to_vec()),
                staged: run
                    .store
                    .iter()
                    .map(|file| Staged { name: text!("{}", file.digest), bytes: file.bytes.to_vec() })
                    .collect(),
                stdout: to_bytes(&run.bounds).unwrap_or_default(),
                stderr: Vec::new(),
            }),
            Script::Exit(exit_code) => WasiOutcome::Exited(Exited {
                exit_code,
                result: None,
                staged: Vec::new(),
                stdout: Vec::new(),
                stderr: Vec::new(),
            }),
            Script::Fault(reason) => WasiOutcome::Fault { reason, detail: text!("scripted") },
        }
    }
}

/// The modules the tests run, each its own bytes, by what its script does.
const ECHO: &[u8] = b"echo";
const EXIT: &[u8] = b"exit";
const TRAP: &[u8] = b"trap";

/// The executor every test's host hands the root: [`ECHO`] echoes, [`EXIT`] exits 42, and [`TRAP`] traps.
fn scripted() -> Arc<dyn WasiExecutor> {
    let scripts = BTreeMap::from([
        (Digest::of(ECHO), Script::Echo),
        (Digest::of(EXIT), Script::Exit(42)),
        (Digest::of(TRAP), Script::Fault(WasiFaultReason::Trapped)),
    ]);

    Arc::new(Scripted(scripts))
}

/// A harness running the root with `settings`, handed the scripted executor.
fn running(settings: WasiSettings) -> Result<Harness<Desk>, Unheard> {
    Harness::of(Desk::program().root_with::<Wasi>(settings))
}

/// A harness running the root with its default settings.
fn inline() -> Result<Harness<Desk>, Unheard> {
    running(WasiSettings::default())
}

/// A store entry holding `bytes`, put.
fn entry(harness: &mut Harness<Desk>, bytes: &[u8]) -> Result<StoreEntry, Unheard> {
    Ok(StoreEntry { digest: Digest::of(bytes), bytes: harness.put(bytes.to_vec())? })
}

/// The request to run `module` on `input` and `store` within `limits`, handed no arguments and no environment.
fn request(
    harness: &mut Harness<Desk>,
    module: &[u8],
    input: &[u8],
    store: Vec<StoreEntry>,
    limits: Option<WasiLimits>,
) -> Result<RunWasi, Unheard> {
    Ok(RunWasi {
        module: harness.put(module.to_vec())?,
        input: harness.put(input.to_vec())?,
        store,
        args: Vec::new(),
        env: Vec::new(),
        limits,
    })
}

/// Asks the root to run `module` on `input` and `store` within `limits`.
fn ask(
    harness: &mut Harness<Desk>,
    module: &[u8],
    input: &[u8],
    store: Vec<StoreEntry>,
    limits: Option<WasiLimits>,
) -> Result<Asked<WasiRan>, Unheard> {
    let root = harness.root::<Wasi>();
    let run = request(harness, module, input, store, limits)?;

    harness.ask(root, &run)
}

/// What the root answered `asked` once every worker's turn has run, which it answers.
fn ran(harness: &mut Harness<Desk>, asked: Asked<WasiRan>) -> Result<WasiRan, Unheard> {
    harness.settle_blocking();

    answered(harness, asked)
}

/// What the root answered `asked`, which it answers without a worker's turn run for it.
fn answered<H: Benched>(harness: &mut Harness<H>, asked: Asked<WasiRan>) -> Result<WasiRan, Unheard> {
    let Answered::Yes(ran) = harness.answer(asked)? else {
        panic!("the root answers every run");
    };

    Ok(ran)
}

/// The bytes `blob` holds.
fn read(harness: &mut Harness<Desk>, blob: &Bytes) -> Vec<u8> {
    harness.read(blob).map(<[u8]>::to_vec).unwrap_or_default()
}

/// Why a run that came to `ran` failed, which it did.
fn reason(ran: &WasiRan) -> WasiFaultReason {
    let WasiRan::Fault { reason, .. } = ran else {
        panic!("the run fails, not {ran:?}");
    };
    *reason
}

#[test]
fn a_run_hands_its_input_store_and_bounds_to_the_executor_and_answers_what_it_left() -> Result<(), Unheard> {
    // Catches a store not deduplicated by digest or not in its digests' order, an input, result, or staged file lost
    // or swapped on its way through the worker's blobs, and limits not resolved against the root's before the run.
    let mut harness = inline()?;
    let (first, second) = (entry(&mut harness, b"first")?, entry(&mut harness, b"second")?);
    let store = vec![second.clone(), first.clone(), second.clone()];
    let limits = WasiLimits {
        fuel: Some(1_000),
        memory_limit_bytes: 1 << 20,
        max_wasm_stack_bytes: 1 << 16,
        most_output_bytes: Some(1 << 12),
    };
    let asked = ask(&mut harness, ECHO, b"input", store, Some(limits))?;

    let WasiRan::Done { exit_code, result, staged, stdout, stderr } = ran(&mut harness, asked)? else {
        panic!("the echo finishes");
    };
    assert_eq!(exit_code, 0);
    assert_eq!(result.map(|result| read(&mut harness, &result)), Some(b"input".to_vec()));
    let mut expected = [(first.digest, b"first".to_vec()), (second.digest, b"second".to_vec())];
    expected.sort();
    let staged: Vec<(Digest, Vec<u8>)> = staged
        .iter()
        .map(|file| {
            (
                Digest::from_hex(&file.name).unwrap_or_else(|| panic!("named by a digest")),
                read(&mut harness, &file.bytes),
            )
        })
        .collect();
    assert_eq!(staged, expected);
    let bounds = from_bytes::<RunBounds>(&read(&mut harness, &stdout), &mut Budget::new(1 << 10))?;
    let most_stream_bytes = WasiSettings::default().most_stream_bytes;
    let expected =
        RunBounds { fuel: Some(1_000), memory_limit_bytes: 1 << 20, most_stream_bytes, most_output_bytes: 1 << 12 };
    assert_eq!(bounds, expected);
    assert!(read(&mut harness, &stderr).is_empty());

    Ok(())
}

#[test]
fn an_exit_code_and_a_fault_are_answered_as_the_executor_says() -> Result<(), Unheard> {
    // Catches a non-zero exit read as a fault or as 0, and an executor's fault reason lost on its way to the asker.
    let mut harness = inline()?;
    let exiting = ask(&mut harness, EXIT, b"", Vec::new(), None)?;
    let trapping = ask(&mut harness, TRAP, b"", Vec::new(), None)?;

    let exited = ran(&mut harness, exiting)?;
    assert!(matches!(exited, WasiRan::Done { exit_code: 42, result: None, .. }), "{exited:?}");
    assert_eq!(reason(&ran(&mut harness, trapping)?), WasiFaultReason::Trapped);

    Ok(())
}

#[test]
fn a_store_entry_whose_digest_is_not_its_bytes_hash_is_refused_before_the_run() -> Result<(), Unheard> {
    // Catches a store trusted by the digest it names: a module would read bytes at a path that does not name them.
    let mut harness = inline()?;
    let forged = StoreEntry { digest: Digest::of(b"claimed"), bytes: harness.put(b"held".to_vec())? };
    let asked = ask(&mut harness, ECHO, b"", vec![forged], None)?;

    assert_eq!(reason(&ran(&mut harness, asked)?), WasiFaultReason::InvalidStore);

    Ok(())
}

#[test]
fn limits_past_the_root_s_are_refused_without_a_run() -> Result<(), Unheard> {
    // Catches a request's limits handed to the executor unchecked, past what its host sized it for.
    let mut harness = inline()?;
    let limits = WasiLimits {
        fuel: None,
        memory_limit_bytes: WasiSettings::default().memory_limit_bytes + 1,
        max_wasm_stack_bytes: 1,
        most_output_bytes: None,
    };
    let asked = ask(&mut harness, ECHO, b"", Vec::new(), Some(limits))?;

    assert_eq!(reason(&ran(&mut harness, asked)?), WasiFaultReason::LimitsRefused);

    Ok(())
}

#[test]
fn an_invocation_no_module_can_read_back_is_refused_without_a_run() -> Result<(), Unheard> {
    // Catches arguments and variables handed to the executor unchecked, where the module would read another
    // environment than the one asked for.
    let mut harness = inline()?;
    let root = harness.root::<Wasi>();
    let mut run = request(&mut harness, ECHO, b"", Vec::new(), None)?;
    run.env = vec![Variable { name: text!("NAME=VALUE"), value: text!("") }];
    let asked = harness.ask(root, &run)?;

    assert_eq!(reason(&ran(&mut harness, asked)?), WasiFaultReason::InvalidInvocation);
    assert!(harness.state(root)?.running.is_empty());

    Ok(())
}

#[test]
fn runs_past_the_bound_wait_in_order_and_past_the_queue_are_busy() -> Result<(), Unheard> {
    // Catches more runs in flight than the bound, a waiting run started out of order or never once one ends, and a
    // queue that grows past its bound rather than answering busy.
    let settings = WasiSettings { most_concurrent_runs: 2, most_queued_runs: 1, ..WasiSettings::default() };
    let mut harness = running(settings)?;
    let root = harness.root::<Wasi>();
    let first = ask(&mut harness, EXIT, b"", Vec::new(), None)?;
    let second = ask(&mut harness, ECHO, b"second", Vec::new(), None)?;
    let third = ask(&mut harness, ECHO, b"third", Vec::new(), None)?;
    let fourth = ask(&mut harness, ECHO, b"fourth", Vec::new(), None)?;

    assert_eq!(reason(&answered(&mut harness, fourth)?), WasiFaultReason::Busy);
    harness.settle();
    let state = harness.state(root)?;
    assert_eq!((state.running.len(), state.queue.len()), (2, 1));
    assert_eq!(Steps::engine(harness.host()).blocking_in_flight().len(), 2);

    harness.pump_one_blocking();
    assert!(matches!(answered(&mut harness, first)?, WasiRan::Done { exit_code: 42, .. }));
    harness.settle();
    let state = harness.state(root)?;
    assert_eq!((state.running.len(), state.queue.len()), (2, 0));

    let results = [ran(&mut harness, second)?, answered(&mut harness, third)?].map(|ran| {
        let WasiRan::Done { result: Some(result), .. } = ran else {
            panic!("the echo finishes");
        };
        result
    });
    let results = results.map(|result| read(&mut harness, &result));
    assert_eq!(results, [b"second".to_vec(), b"third".to_vec()]);
    harness.settle();
    assert!(harness.state(root)?.running.is_empty());

    Ok(())
}

#[test]
fn a_root_its_host_handed_no_executor_answers_every_run_that_it_failed() -> Result<(), Unheard> {
    // Catches a root with no executor that holds a run no worker could answer, or spawns a worker with nothing to run
    // it on.
    let mut harness = Harness::of(Bare::program().root::<Wasi>())?;
    let root = harness.root::<Wasi>();
    let run = RunWasi {
        module: harness.put(ECHO.to_vec())?,
        input: harness.put(Vec::new())?,
        store: Vec::new(),
        args: Vec::new(),
        env: Vec::new(),
        limits: None,
    };
    let asked = harness.ask(root, &run)?;

    assert_eq!(reason(&answered(&mut harness, asked)?), WasiFaultReason::ExecutionFailed);
    harness.settle();
    assert!(Steps::engine(harness.host()).blocking_in_flight().is_empty());

    Ok(())
}

/// Tells the asker to ask the root for `run`, due at `due`.
#[derive(Bound)]
#[kind(name = "aether.test.wasi.probe")]
struct Probe {
    run: RunWasi,
    due: Time,
}

/// What the asker keeps while its ask is out.
#[derive(Plain)]
#[kind(name = "aether.test.wasi.probing")]
struct Probing;

/// A root that asks the WASI root for runs by a deadline, keeping what became of each.
#[derive(Bound)]
#[kind(name = "aether.test.wasi.asker")]
struct Asker {
    unanswered: Vec<Unanswered>,
}

#[actor(depends(Wasi))]
impl Asker {
    fn begin(asker: Self) -> Result<Self, Fault> {
        Ok(asker)
    }

    #[tell]
    fn probe(&mut self, Probe { run, due }: Probe, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Wasi>(())).within(due).ask(&run, &Probing)?;

        Ok(())
    }

    #[answer]
    fn probed(
        &mut self,
        (answered, Probing): (Answered<WasiRan>, Probing),
        _: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::No(unanswered) = answered {
            self.unanswered.push(unanswered);
        }

        Ok(())
    }
}

#[test]
fn a_run_whose_asker_stopped_waiting_is_interrupted_once_it_started_from_the_queue() -> Result<(), Unheard> {
    // Catches a run started from the queue, in a later turn than the one that held its request, asked of its worker
    // without its asker's deadline, so the root never learns the asker stopped waiting; and the root's interrupt not
    // reaching the worker's turn, which would run on for no one.
    let mut harness = running(WasiSettings { most_concurrent_runs: 1, ..WasiSettings::default() })?;
    harness.add_root::<Asker>(&(), Asker { unanswered: Vec::new() })?;
    let (root, asker) = (harness.root::<Wasi>(), harness.root::<Asker>());
    let first = ask(&mut harness, EXIT, b"", Vec::new(), None)?;
    let run = request(&mut harness, ECHO, b"", Vec::new(), None)?;
    harness.tell(asker, &Probe { run, due: Time::from_nanos(1_000_000) })?;
    harness.settle();
    assert_eq!(harness.state(root)?.queue.len(), 1);

    harness.pump_one_blocking();
    assert!(matches!(answered(&mut harness, first)?, WasiRan::Done { exit_code: 42, .. }));
    harness.settle();
    let away = Steps::engine(harness.host()).blocking_in_flight();
    assert!(away.len() == 1 && !away[0].cancelled, "the queued run is away, its asker waiting: {away:?}");

    harness.advance(Duration::from_millis(2));
    harness.settle();
    assert_eq!(harness.state(asker)?.unanswered, [Unanswered::Expired]);
    assert!(harness.state(root)?.running.is_empty());
    let away = Steps::engine(harness.host()).blocking_in_flight();
    assert!(away.len() == 1 && away[0].cancelled, "the root interrupted the run's worker: {away:?}");

    harness.settle_blocking();
    assert!(Steps::engine(harness.host()).blocking_in_flight().is_empty());

    Ok(())
}

#[test]
fn the_kinds_are_the_same_with_and_without_host() {
    // Catches a field of the root's state or of its mail gated on a feature, or a resource laid out by what it is: a
    // guest built without `host` that asks the root would name kinds its host has none of.
    // Tripwire: the ids of the root's name and its state's layout, and of its request and answer, the same with and
    // without `host`.
    let id = |kind: KindId| u64::from_le_bytes(kind.plain_bytes());
    assert_eq!(id(KindId::of::<Wasi>()), 0x40dd_e307_a6f5_97cd);
    assert_eq!(id(KindId::of::<RunWasi>()), 0x2001_2f45_5e37_16ff);
    assert_eq!(id(KindId::of::<WasiRan>()), 0x362f_9856_4655_8995);
    assert_eq!(id(KindId::of::<ExecuteWasi>()), 0x76e2_b139_9d26_802b);
    assert_eq!(id(KindId::of::<WasiWorker>()), 0xd90e_bb3e_e6ab_64be);
    assert_eq!(id(KindId::of::<WasiConfig>()), 0x7c2e_8d34_cc8b_5d3e);
}

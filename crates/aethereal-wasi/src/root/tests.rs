//! The WASI root on a desk whose jobs run over a scripted executor, inline as they are handed out or held until the
//! test lets them go (ADR-0036, ADR-0071).

use crate::{
    ExecuteWasi, Exited, RunBounds, RunWasi, Staged, StoreEntry, Variable, Wasi, WasiExecutor, WasiFaultReason,
    WasiLimits, WasiOutcome, WasiRan, WasiRun, WasiRunning, WasiSettings,
};
use aethereal_actor::{Answered, Bytes, JobId, JobType, Service, Services};
use aethereal_data::{Budget, Digest, KindId, from_bytes, text, to_bytes};
use aethereal_substrate::harness::{Asked, Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Inline, Jobs, Taken, Unbuilt};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

desk!(
    /// A desk that keeps nothing: its jobs are run by the runner the test sets on its engine.
    struct Desk(());
);

/// The root begun as a host begins it, its executor served by the runner the test sets.
impl Bootstrap<Desk> for Wasi {
    const SECTION: &'static str = "wasi";
    type Settings = WasiSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: WasiSettings, (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        cx.begin(&(), config)?;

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
    fn run(&self, run: WasiRun) -> WasiRunning<'_> {
        let outcome = self.outcome(&run);

        Box::pin(async move { outcome })
    }
}

impl Scripted {
    /// What the script of `run`'s module says it comes to, answered at once.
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

/// The executor every test serves: [`ECHO`] echoes, [`EXIT`] exits 42, and [`TRAP`] traps.
fn scripted() -> Arc<Services> {
    let scripts = BTreeMap::from([
        (Digest::of(ECHO), Script::Echo),
        (Digest::of(EXIT), Script::Exit(42)),
        (Digest::of(TRAP), Script::Fault(WasiFaultReason::Trapped)),
    ]);

    Arc::new(Service::<dyn WasiExecutor>::of(Arc::new(Scripted(scripts))).added_to(Services::none()))
}

/// Runs every job inline as it is handed out, over the scripted executor, but the runs, which it keeps in the order
/// handed until the test lets the first go. A runner is handed jobs through `&self`, so what it holds is behind a lock
/// of its own; the test reads how many runs are in flight from the root's state, never from it.
struct Holding {
    inline: Inline,
    held: Mutex<VecDeque<(JobId, JobType, Taken)>>,
}

impl Holding {
    fn new() -> Self {
        Self { inline: Inline::new(scripted()), held: Mutex::default() }
    }

    /// What it holds, whatever a thread that panicked holding it left.
    fn held(&self) -> MutexGuard<'_, VecDeque<(JobId, JobType, Taken)>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs the run it was handed first of those it holds.
    fn release_first(&self) {
        let first = self.held().pop_front();
        let Some((id, of, taken)) = first else {
            panic!("a run is held");
        };
        self.inline.start(id, of, taken);
    }
}

impl Jobs for Holding {
    fn start(&self, id: JobId, of: JobType, job: Taken) {
        if of.kind() != KindId::of::<ExecuteWasi>() {
            self.inline.start(id, of, job);
            return;
        }
        self.held().push_back((id, of, job));
    }

    fn stop(&self, _: JobId) {}

    fn most(&self) -> usize {
        usize::MAX
    }
}

/// A harness running the root with `settings` over `runner`.
fn running(runner: Arc<dyn Jobs>, settings: WasiSettings) -> Result<Harness<Desk>, Unheard> {
    let mut harness = Harness::of(Desk::program().root_with::<Wasi>(settings))?;
    Steps::engine(harness.host()).set_jobs(runner);

    Ok(harness)
}

/// A harness running the root with its default settings, every run inline.
fn inline() -> Result<Harness<Desk>, Unheard> {
    running(Arc::new(Inline::new(scripted())), WasiSettings::default())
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

/// What the root answered `asked`, which it answers.
fn ran(harness: &mut Harness<Desk>, asked: Asked<WasiRan>) -> Result<WasiRan, Unheard> {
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
    // or swapped on its way through the job's blobs, and limits not resolved against the root's before the run.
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
    let holding = Arc::new(Holding::new());
    let settings = WasiSettings { most_concurrent_runs: 2, most_queued_runs: 1, ..WasiSettings::default() };
    let mut harness = running(Arc::clone(&holding) as Arc<dyn Jobs>, settings)?;
    let root = harness.root::<Wasi>();
    let first = ask(&mut harness, EXIT, b"", Vec::new(), None)?;
    let second = ask(&mut harness, ECHO, b"second", Vec::new(), None)?;
    let third = ask(&mut harness, ECHO, b"third", Vec::new(), None)?;
    let fourth = ask(&mut harness, ECHO, b"fourth", Vec::new(), None)?;

    assert_eq!(reason(&ran(&mut harness, fourth)?), WasiFaultReason::Busy);
    let state = harness.state(root)?;
    assert_eq!((state.running.len(), state.queue.len()), (2, 1));

    holding.release_first();
    assert!(matches!(ran(&mut harness, first)?, WasiRan::Done { exit_code: 42, .. }));
    let state = harness.state(root)?;
    assert_eq!((state.running.len(), state.queue.len()), (2, 0));

    holding.release_first();
    holding.release_first();
    let results = [ran(&mut harness, second)?, ran(&mut harness, third)?].map(|ran| {
        let WasiRan::Done { result: Some(result), .. } = ran else {
            panic!("the echo finishes");
        };
        result
    });
    let results = results.map(|result| read(&mut harness, &result));
    assert_eq!(results, [b"second".to_vec(), b"third".to_vec()]);
    assert!(harness.state(root)?.running.is_empty());

    Ok(())
}

#[test]
fn the_kinds_are_the_same_with_and_without_host() {
    // Catches a field of the root's state or of its mail gated on a feature, or a resource laid out by what it is: a
    // guest built without `host` that asks the root would name kinds its host has none of.
    // Tripwire: the ids of the root's name and its state's layout, and of its request and answer, the same with and
    // without `host`.
    let id = |kind: KindId| u64::from_le_bytes(kind.plain_bytes());
    assert_eq!(id(KindId::of::<Wasi>()), 0x1bf6_95d1_c80b_21bc);
    assert_eq!(id(KindId::of::<RunWasi>()), 0x2001_2f45_5e37_16ff);
    assert_eq!(id(KindId::of::<WasiRan>()), 0x362f_9856_4655_8995);
    assert_eq!(id(KindId::of::<ExecuteWasi>()), 0x76e2_b139_9d26_802b);
}

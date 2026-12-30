//! The view and reactor executors driven directly, as the reactors' jobs drive them, on the bundles the build script
//! built and on modules built by hand that break the boundary (ADR-0065).

use super::bundle::{compile_reactors, compile_views};
use super::{ViewSnapshotDirectory, WasmReactorExecutor, WasmViewExecutor};
use aethereal_actor::Uncancellable;
use aethereal_bloomery_journal::{BYTES_PER_WRITTEN, Batch, Cause, Entry, Journaled, Seq};
use aethereal_bloomery_program::decode;
use aethereal_bloomery_reactor::section::{reactor, view};
use aethereal_bloomery_reactor::{
    DeclaredReactor, DeclaredView, LiveFold, LiveQuery, LiveSnapshot, OpenedView, REACTOR_SECTION_NAME, ReactionLimits,
    Reactor, ReactorExecutionStep, ReactorExecutor, ReactorFaultReason, ReactorName, ReactorNeed, ReactorResume,
    ReactorSettings, ReactorStart, VIEW_SECTION_NAME, View, ViewExecutor, ViewFaultReason, ViewInstance, ViewLimits,
    ViewName, ViewQueryCall, ViewQueryReply,
};
use aethereal_chassis_headless::wasm::handmade::{self, Function};
use aethereal_chassis_headless::wasm::{Origin, Scratch};
use aethereal_data::{Bare, Budget, Decode, Digest, Encode, Kind, KindId, Reader, Writer};
use aethereal_guest_reactor::{Echo, Ping, Pong};
use aethereal_guest_view::{Bump, Hoarding, LEDGER, Ledger, Panicking, Poke, ScaledSum, Spinning, Total, Totalled};
use std::{fs, iter};

/// The bundle the build script built at `path`.
#[allow(clippy::disallowed_methods, reason = "a test reads the bundle it runs")]
fn bundle(path: &str) -> Vec<u8> {
    let Ok(wasm) = fs::read(path) else {
        panic!("the build script built the bundle at {path}");
    };
    wasm
}

/// The views' bundle.
fn views() -> Vec<u8> {
    bundle(env!("AETHEREAL_GUEST_VIEW"))
}

/// The reactors' bundle.
fn reactors() -> Vec<u8> {
    bundle(env!("AETHEREAL_GUEST_REACTOR"))
}

/// Limits no view here reaches but those that test them.
const VIEW_LIMITS: ViewLimits = ViewLimits { fuel_per_call: 100_000_000, memory_limit_bytes: 16 << 20 };

/// Limits no reaction here reaches but those that test them.
const REACTION_LIMITS: ReactionLimits = ReactionLimits { fuel_per_reaction: 100_000_000, memory_limit_bytes: 16 << 20 };

/// A view executor sized as the reactors' by default.
fn view_executor() -> WasmViewExecutor {
    let Ok(executor) = WasmViewExecutor::new(&ReactorSettings::default()) else {
        panic!("the view executor starts");
    };
    executor
}

/// A reactor executor sized from `settings`.
fn reactor_executor(settings: &ReactorSettings) -> WasmReactorExecutor {
    let Ok(executor) = WasmReactorExecutor::new(settings) else {
        panic!("the reactor executor starts");
    };
    executor
}

/// The entries `events` make, seeded, from the position `first` on.
fn entries<K: Kind + Encode<Journaled>>(first: u64, events: &[K]) -> Vec<Entry> {
    let mut batch = Batch::new();
    for event in events {
        assert_eq!(batch.event(event, Cause::Seed), Ok(()));
    }
    let (_, events, _) = batch.into_parts();

    events.into_iter().zip(first..).map(|(event, seq)| event.into_entry(Seq::new(seq), 0)).collect()
}

/// `value`'s bare bytes: a query, or an answer, as it crosses a view's boundary.
fn bare<T: Encode<Bare>>(value: &T) -> Vec<u8> {
    let mut out = Writer::<Bare>::new(());
    assert_eq!(value.encode(&mut out), Ok(()));
    out.into_bytes()
}

/// The `T` the bare bytes `bytes` hold.
fn from_bare<T: Decode<Bare>>(bytes: &[u8]) -> T {
    let mut budget = Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN));
    let Ok(value) = T::decode(&mut Reader::<Bare>::new(bytes, &mut budget, ())) else {
        panic!("the bytes read");
    };
    value
}

/// The view `name` of `wasm`, opened by `executor` within `limits`, which opens.
fn open(executor: &WasmViewExecutor, wasm: &[u8], name: ViewName, limits: ViewLimits) -> ViewInstance {
    let code = executor.compile(Digest::of(wasm), wasm).expect("the view bundle compiles");
    let opened = code.open(name, limits, &Uncancellable);
    let OpenedView::Ready(view) = opened else {
        panic!("the view {name} opens, not {opened:?}");
    };
    view
}

/// What the ledger `view` answers its query.
fn totalled(view: &mut ViewInstance) -> Totalled {
    let LiveQuery::Reply(ViewQueryReply::Answer { kind_key, kind_id, payload }) =
        view.query(&bare(&Total), &Uncancellable)
    else {
        panic!("the ledger answers");
    };
    assert_eq!((kind_key, kind_id), (Totalled::KEY, KindId::of::<Totalled>()));
    from_bare(&payload)
}

#[test]
fn a_view_opens_by_its_name_folds_and_answers_and_one_its_bundle_lacks_is_unknown() {
    // Catches a view opened whatever its name, the guest's own refusal read as a failure rather than as a name the
    // manifest lacks, and a query handed in as anything but its bare bytes, which the module would not read.
    let executor = view_executor();
    let wasm = views();
    let code = executor.compile(Digest::of(&wasm), &wasm).expect("the view bundle compiles");
    let absent = code.open(ViewName::new("absent"), VIEW_LIMITS, &Uncancellable);
    assert!(matches!(absent, OpenedView::Fault { reason: ViewFaultReason::UnknownView, .. }), "{absent:?}");

    let mut ledger = open(&executor, &wasm, LEDGER, VIEW_LIMITS);
    assert_eq!(totalled(&mut ledger), Totalled { total: 0, doubled: 0 });
    assert_eq!(ledger.fold_batch(entries(1, &[Bump { by: 3 }, Bump { by: 4 }]), &Uncancellable), LiveFold::Done);
    assert_eq!(totalled(&mut ledger), Totalled { total: 7, doubled: 0 });
    assert!(matches!(ledger.snapshot(&Uncancellable), LiveSnapshot::Snapshot(_)));
}

#[test]
fn view_and_reactor_bundles_kept_compiled_load_in_fresh_executors_and_run_after_their_epoch_moved() {
    // Catches executors whose `cache_dir` setting is ignored, or whose engines key their modules apart from fresh
    // executors' of the same settings, so every launch compiles its bundles again; and a view's or a reaction's store
    // left unarmed on its engine, which checks its epoch, so it traps at its first check once the epoch has moved.
    let scratch = Scratch::new("reactors");
    let settings = ReactorSettings { cache_dir: scratch.setting(), ..ReactorSettings::default() };
    let views_made = || WasmViewExecutor::new(&settings).unwrap_or_else(|unstarted| panic!("{unstarted}"));
    let (views, reactors) = (views(), reactors());
    assert!(views_made().compile(Digest::of(&views), &views).is_ok(), "the view bundle compiles");
    assert!(reactor_executor(&settings).compile(Digest::of(&reactors), &reactors).is_ok(), "the reactors compile");
    assert_eq!(scratch.cached(), 2);
    let fresh_views = views_made();
    let fresh_reactors = reactor_executor(&settings);
    let (view_engine, view_disk) = fresh_views.compiler();
    let (reactor_engine, reactor_disk) = fresh_reactors.compiler();
    let views_loaded = compile_views(view_engine, view_disk, &views).map(|(_, origin)| origin);
    let reactors_loaded = compile_reactors(reactor_engine, reactor_disk, &reactors).map(|(_, origin)| origin);
    assert_eq!((views_loaded, reactors_loaded), (Ok(Origin::Loaded), Ok(Origin::Loaded)));
    view_engine.increment_epoch();
    reactor_engine.increment_epoch();

    let mut ledger = open(&fresh_views, &views, LEDGER, VIEW_LIMITS);
    assert_eq!(ledger.fold_batch(entries(1, &[Bump { by: 3 }]), &Uncancellable), LiveFold::Done);
    assert_eq!(totalled(&mut ledger), Totalled { total: 3, doubled: 0 });
    let Ok(code) = fresh_reactors.compile(Digest::of(&reactors), &reactors) else {
        panic!("the reactor bundle loads");
    };
    let step = code.start(ping(Echo::NAME, 4), REACTION_LIMITS, &Uncancellable);
    assert!(matches!(step, ReactorExecutionStep::Suspended { .. }), "the echo runs to its query, not {step:?}");
    assert_eq!(scratch.cached(), 2);
}

/// Whether a ledger opened with `fuel` for each call opens and folds `batch`.
fn folds_within(executor: &WasmViewExecutor, wasm: &[u8], batch: &[Entry], fuel: u64) -> bool {
    let limits = ViewLimits { fuel_per_call: fuel, ..VIEW_LIMITS };
    let Ok(code) = executor.compile(Digest::of(wasm), wasm) else {
        return false;
    };
    let OpenedView::Ready(mut view) = code.open(LEDGER, limits, &Uncancellable) else {
        return false;
    };

    view.fold_batch(batch.to_vec(), &Uncancellable) == LiveFold::Done
}

#[test]
fn each_call_of_a_view_is_given_its_fuel_afresh() {
    // Catches fuel given once, as a view opens, rather than to each call: a view that folds within its bound on every
    // call runs dry after a few, and its runner faults a healthy view as out of fuel.
    let executor = view_executor();
    let wasm = views();
    let batch = entries(1, &[Bump { by: 1 }, Bump { by: 2 }, Bump { by: 3 }]);
    // The least fuel a call opens the ledger and folds the batch in, found by halving: fuel burns the same for the
    // same module and input, so this is the bound itself.
    let (mut short, mut enough) = (0, VIEW_LIMITS.fuel_per_call);
    assert!(folds_within(&executor, &wasm, &batch, enough));
    while enough - short > 1 {
        let middle = short + (enough - short) / 2;
        if folds_within(&executor, &wasm, &batch, middle) {
            enough = middle;
        } else {
            short = middle;
        }
    }

    let mut ledger = open(&executor, &wasm, LEDGER, ViewLimits { fuel_per_call: enough, ..VIEW_LIMITS });
    for _ in 0..8 {
        assert_eq!(ledger.fold_batch(batch.clone(), &Uncancellable), LiveFold::Done);
    }
    assert_eq!(totalled(&mut ledger), Totalled { total: 48, doubled: 0 });
}

#[test]
fn a_view_that_burns_its_fuel_outgrows_its_memory_or_traps_is_told_apart() {
    // Catches each of a view's ways to fail read as any other: a refused growth read as the trap its allocator makes of
    // it, fuel exhaustion read as any trap, and the fault placed at no entry of its batch.
    let executor = view_executor();
    let wasm = views();
    let limits = ViewLimits { fuel_per_call: 1_000_000, ..VIEW_LIMITS };
    for (name, expected) in [
        (Spinning::NAME, ViewFaultReason::OutOfFuel),
        (Hoarding::NAME, ViewFaultReason::OutOfMemory),
        (Panicking::NAME, ViewFaultReason::Trapped),
    ] {
        let mut view = open(&executor, &wasm, name, limits);
        let folded = view.fold_batch(entries(5, &[Poke]), &Uncancellable);
        let LiveFold::Fault { reason, entry, .. } = folded else {
            panic!("the view {name} fails, not {folded:?}");
        };
        assert_eq!((reason, entry), (expected, Seq::new(5)), "the view {name}");
    }
}

/// The start of a reaction of `name` to a ping of `value`.
fn ping(name: ReactorName, value: u32) -> ReactorStart {
    let Some(entry) = entries(9, &[Ping { value }]).pop() else {
        panic!("a ping makes an entry");
    };
    ReactorStart { name, entry, config: None }
}

#[test]
fn a_reaction_suspends_at_its_query_and_resumes_to_its_batch_and_an_unknown_reactor_is_refused() {
    // Catches a reaction run whatever its reactor's name, a store not carried across its query, and a resumption
    // through another export than the module's own.
    let executor = reactor_executor(&ReactorSettings::default());
    let wasm = reactors();
    let digest = Digest::of(&wasm);
    let Ok(code) = executor.compile(digest, &wasm) else {
        panic!("the reactor bundle compiles");
    };
    let absent = code.start(ping(ReactorName::new("absent"), 1), REACTION_LIMITS, &Uncancellable);
    assert!(matches!(absent, ReactorExecutionStep::Fault { reason: ReactorFaultReason::UnknownReactor, .. }));

    let step = code.start(ping(Echo::NAME, 4), REACTION_LIMITS, &Uncancellable);
    let ReactorExecutionStep::Suspended { need: ReactorNeed::Query(calls), run } = step else {
        panic!("the echo queries the ledger, not {step:?}");
    };
    let call =
        ViewQueryCall { view: LEDGER, kind_key: Total::KEY, kind_id: KindId::of::<Total>(), payload: bare(&Total) };
    assert_eq!(calls, vec![call]);
    let answer = ViewQueryReply::Answer {
        kind_key: Totalled::KEY,
        kind_id: KindId::of::<Totalled>(),
        payload: bare(&Totalled { total: 5, doubled: 0 }),
    };
    let step = run.resume(&ReactorResume::Answers(vec![answer]), &Uncancellable);
    let ReactorExecutionStep::Done { batch } = step else {
        panic!("the echo finishes, not {step:?}");
    };
    let pongs: Vec<Pong> = batch.events().iter().filter_map(|event| decode::<Pong>(event.payload()).ok()).collect();
    assert_eq!(pongs, vec![Pong { value: 4, seen: 5, version: 1 }]);
}

#[test]
fn the_pool_holds_the_reactions_the_root_keeps_and_one_let_go_frees_its_instance() {
    // Catches a pool not sized for the reactions the root keeps in flight, and a reaction let go whose instance stays
    // taken, so a burst of reactions the root drops leaves no room for the next.
    let settings = ReactorSettings { most_concurrent_reactions: 1, ..ReactorSettings::default() };
    let executor = reactor_executor(&settings);
    let wasm = reactors();
    let digest = Digest::of(&wasm);
    let Ok(code) = executor.compile(digest, &wasm) else {
        panic!("the reactor bundle compiles");
    };
    let start = || code.start(ping(Echo::NAME, 1), REACTION_LIMITS, &Uncancellable);

    // The pool holds two instances for a root of one reaction in flight: both are taken by these, suspended.
    let (first, second) = (start(), start());
    let (ReactorExecutionStep::Suspended { run: _first, .. }, ReactorExecutionStep::Suspended { run: second, .. }) =
        (first, second)
    else {
        panic!("each reaction queries");
    };
    let full = start();
    assert!(matches!(full, ReactorExecutionStep::Fault { reason: ReactorFaultReason::Failed, .. }), "{full:?}");

    drop(second);
    let third = start();
    assert!(matches!(third, ReactorExecutionStep::Suspended { .. }), "{third:?}");
}

/// The views a hand-built view module declares: what lets its manifest read, so the module is judged for itself.
const VIEWS: &[&DeclaredView] = &[&DeclaredView::of::<Ledger>()];
const VIEW_ROOM: usize = view::room(VIEWS);
const VIEW_LEN: usize = view::len::<VIEW_ROOM>(VIEWS);
const VIEW_MANIFEST: [u8; VIEW_LEN] = view::bytes::<VIEW_LEN, VIEW_ROOM>(VIEWS);

/// The reactors a hand-built reactor module declares.
const REACTORS: &[&DeclaredReactor] = &[&DeclaredReactor::of::<Echo>()];
const REACTOR_ROOM: usize = reactor::room(REACTORS);
const REACTOR_LEN: usize = reactor::len::<REACTOR_ROOM>(REACTORS);
const REACTOR_MANIFEST: [u8; REACTOR_LEN] = reactor::bytes::<REACTOR_LEN, REACTOR_ROOM>(REACTORS);

#[test]
fn a_module_that_breaks_its_boundary_is_invalid_and_its_host_reads_nothing_past_it() {
    // Catches a view module opened that lacks an export, or one whose reply its host reads from where the module says
    // it lies without checking that it lies in its memory, and a reactor module linked whatever it imports.
    let executor = view_executor();
    // The reply each export answers is 128 KiB long, at 0: past the module's one page.
    let outside = 1 << 17;
    let exports = ["aethereal_view_init", "aethereal_view_fold", "aethereal_view_resume", "aethereal_view_query"];
    let all: Vec<Function> = iter::once(Function::zero("aethereal_alloc"))
        .chain(exports.iter().map(|&name| Function::constant(name, outside)))
        .collect();
    let lacking: Vec<Function> = all.iter().take(all.len() - 1).cloned().collect();
    let custom = Some((VIEW_SECTION_NAME, VIEW_MANIFEST.as_slice()));
    let missing_export = handmade::module(&lacking, custom);
    assert!(executor.compile(Digest::of(&missing_export), &missing_export).is_err());
    let out_of_bounds = handmade::module(&all, custom);
    let code = executor.compile(Digest::of(&out_of_bounds), &out_of_bounds).expect("the exports are present");
    let opened = code.open(LEDGER, VIEW_LIMITS, &Uncancellable);
    assert!(matches!(opened, OpenedView::Fault { reason: ViewFaultReason::BundleInvalid, .. }), "{opened:?}");

    let executor = reactor_executor(&ReactorSettings::default());
    let wasm = handmade::importing((REACTOR_SECTION_NAME, REACTOR_MANIFEST.as_slice()));
    let compiled = executor.compile(Digest::of(&wasm), &wasm);
    assert!(compiled.is_err(), "an importing reactor module does not compile");
}

#[test]
fn wasm_view_snapshots_and_restores_across_fresh_instances() {
    // Catches broken WASM snapshot/restore exports, failure to refuel, corrupt-restore acceptance, or views without
    // snapshots failing instead of reporting unavailable.
    let executor = view_executor();
    let wasm = views();

    // Ledger implements snapshot/restore: fold into instance A, capture snapshot, restore into fresh instance B.
    let mut a = open(&executor, &wasm, LEDGER, VIEW_LIMITS);
    let batch = entries(1, &[Bump { by: 13 }, Bump { by: 29 }]);
    assert_eq!(a.fold_batch(batch, &Uncancellable), LiveFold::Done);
    assert_eq!(totalled(&mut a), Totalled { total: 42, doubled: 0 });

    let LiveSnapshot::Snapshot(bytes) = a.snapshot(&Uncancellable) else {
        panic!("ledger should produce a snapshot across WASM");
    };

    let mut b = open(&executor, &wasm, LEDGER, VIEW_LIMITS);
    assert_eq!(b.restore(&bytes, &Uncancellable), Ok(()));
    assert_eq!(totalled(&mut b), Totalled { total: 42, doubled: 0 });

    // Folding more entries after restore continues from the restored state.
    assert_eq!(b.fold_batch(entries(3, &[Bump { by: 8 }]), &Uncancellable), LiveFold::Done);
    assert_eq!(totalled(&mut b), Totalled { total: 50, doubled: 0 });

    // Corrupt snapshot bytes are rejected cleanly.
    let mut c = open(&executor, &wasm, LEDGER, VIEW_LIMITS);
    assert!(c.restore(&[0xff, 0x00, 0x01], &Uncancellable).is_err());

    // ScaledSum does not override View::snapshot -> LiveSnapshot::Unavailable.
    let mut scaled = open(&executor, &wasm, ScaledSum::NAME, VIEW_LIMITS);
    assert_eq!(scaled.snapshot(&Uncancellable), LiveSnapshot::Unavailable);
}

#[test]
#[allow(clippy::disallowed_methods, reason = "test creates and removes its own temp directory")]
fn view_snapshot_directory_persists_prunes_older_and_ignores_corrupt_files() {
    use aethereal_bloomery_journal::Blob;
    use aethereal_bloomery_reactor::{StoredViewSnapshot, ViewRef, ViewSnapshotStore};
    use std::{env, process};

    let root = env::temp_dir().join(format!("aethereal-view-snap-dir-{}", process::id()));
    let _ = fs::remove_dir_all(&root);
    let store = ViewSnapshotDirectory::new(&root);
    let mut batch = Batch::new();
    let bundle = batch.stage(&Blob(b"bundle-v1".to_vec())).unwrap_or_else(|e| panic!("stage blob: {e}"));
    let view = ViewRef { bundle, name: LEDGER };

    let snap_4 =
        StoredViewSnapshot { at_seq: Seq::new(4), entry_digest: Digest::of(b"entry-4"), bytes: vec![1, 2, 3, 4] };
    let snap_8 =
        StoredViewSnapshot { at_seq: Seq::new(8), entry_digest: Digest::of(b"entry-8"), bytes: vec![5, 6, 7, 8, 9] };

    futures_lite_block(store.save(view, snap_4.clone())).unwrap_or_else(|e| panic!("save 4: {e}"));
    let loaded = futures_lite_block(store.load(view, Seq::new(10), 1024)).unwrap_or_else(|e| panic!("load 4: {e}"));
    assert_eq!(loaded, Some(snap_4));

    // Saving seq 8 atomically replaces and prunes seq 4.
    futures_lite_block(store.save(view, snap_8.clone())).unwrap_or_else(|e| panic!("save 8: {e}"));
    let loaded = futures_lite_block(store.load(view, Seq::new(10), 1024)).unwrap_or_else(|e| panic!("load 8: {e}"));
    assert_eq!(loaded, Some(snap_8));
    assert_eq!(
        futures_lite_block(store.load(view, Seq::new(7), 1024)).unwrap_or_else(|e| panic!("load <=7: {e}")),
        None
    );

    // Payload exceeding most_bytes is skipped cleanly.
    assert_eq!(
        futures_lite_block(store.load(view, Seq::new(10), 4)).unwrap_or_else(|e| panic!("load small bound: {e}")),
        None
    );

    // Corrupting the file on disk causes load to return Ok(&Uncancellable) cleanly rather than crashing.
    let snap_path = store.view_dir(view).join("00000000000000000008.snap");
    assert!(snap_path.exists());
    fs::write(&snap_path, b"corrupted garbage bytes").unwrap_or_else(|e| panic!("corrupt write: {e}"));
    assert_eq!(
        futures_lite_block(store.load(view, Seq::new(10), 1024)).unwrap_or_else(|e| panic!("load corrupt: {e}")),
        None
    );

    let _ = fs::remove_dir_all(&root);
}

/// Polls a future backed by a background thread until completion without pulling in an async runtime.
fn futures_lite_block<F: Future>(future: F) -> F::Output {
    use std::pin::pin;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};
    use std::thread::{self, Thread};

    struct Park(Thread);
    impl Wake for Park {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(Park(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
        thread::park();
    }
}

/// A cancellation hook already triggered before WebAssembly starts.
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
fn a_cancelled_reaction_unwinds_before_executing() {
    // Catches `WasmReactorBundle::start` ignoring `cancel` or forgetting to arm its store's epoch before running.
    let executor = reactor_executor(&ReactorSettings::default());
    let wasm = reactors();
    let Ok(code) = executor.compile(Digest::of(&wasm), &wasm) else {
        panic!("the reactor bundle compiles");
    };
    let step = code.start(ping(Echo::NAME, 4), REACTION_LIMITS, &AlreadyCancelled);
    assert!(
        matches!(step, ReactorExecutionStep::Fault { reason: ReactorFaultReason::Failed, .. }),
        "expected cancelled fault, got {step:?}"
    );
}

#[test]
fn a_cancelled_view_unwinds_before_executing() {
    // Catches `WasmViewBundle::open` or `WasmView::{fold_batch, query, snapshot, restore}` ignoring `cancel` or
    // forgetting to arm the store's epoch before running WebAssembly.
    let executor = view_executor();
    let wasm = views();
    let Ok(code) = executor.compile(Digest::of(&wasm), &wasm) else {
        panic!("the view bundle compiles");
    };
    let opened = code.open(LEDGER, VIEW_LIMITS, &AlreadyCancelled);
    assert!(
        matches!(opened, OpenedView::Fault { reason: ViewFaultReason::Failed, .. }),
        "expected cancelled fault on open, got {opened:?}"
    );

    let mut view = open(&executor, &wasm, LEDGER, VIEW_LIMITS);
    let folded = view.fold_batch(entries(1, &[Bump { by: 3 }]), &AlreadyCancelled);
    assert!(
        matches!(folded, LiveFold::Fault { reason: ViewFaultReason::Failed, .. }),
        "expected cancelled fault on fold_batch, got {folded:?}"
    );

    let mut view = open(&executor, &wasm, LEDGER, VIEW_LIMITS);
    let queried = view.query(&bare(&Total), &AlreadyCancelled);
    assert!(
        matches!(queried, LiveQuery::Fault { reason: ViewFaultReason::Failed, .. }),
        "expected cancelled fault on query, got {queried:?}"
    );

    let mut view = open(&executor, &wasm, LEDGER, VIEW_LIMITS);
    let snap = view.snapshot(&AlreadyCancelled);
    assert!(
        matches!(snap, LiveSnapshot::Fault { reason: ViewFaultReason::Failed, .. }),
        "expected cancelled fault on snapshot, got {snap:?}"
    );
}

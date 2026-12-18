//! View snapshotting, verified restore, and fallback tests in `ViewRunner` (ADR-0065).

use super::*;
use aethereal_actor::Services;
use aethereal_bloomery_journal::{Batch, Blob, Cause, Entry, Head, Ref, Seq, Symbol};
use aethereal_bloomery_program::{FaultError, decode};
use aethereal_data::{Kind, Str, text};
use aethereal_substrate::InlineBlocking;
use alloc::collections::BTreeMap;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const SNAP_SUM: ViewName = ViewName::new("snap_sum");

/// A snapshotting view that sums `Bump` events and records how many entries were folded in this instance.
#[derive(Default)]
struct SnapSum {
    total: u64,
}

impl View for SnapSum {
    const NAME: ViewName = SNAP_SUM;
    type Subscribes = (Event<Bump>,);
    type Query = Total;
    type Answer = Totalled;

    async fn fold(&mut self, entry: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        let Bump { by } = decode::<Bump>(&entry.payload).map_err(|_| FaultError::new(text!("bad bump")))?;
        self.total += u64::from(by);
        Ok(())
    }

    fn query(&self, _: &Total) -> Result<Totalled, FaultError> {
        Ok(Totalled { total: self.total })
    }

    fn snapshot(&self) -> Option<Vec<u8>> {
        Some(self.total.to_le_bytes().to_vec())
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<(), FaultError> {
        let raw: [u8; 8] = bytes.try_into().map_err(|_| FaultError::new(text!("expected 8-byte total")))?;
        self.total = u64::from_le_bytes(raw);
        Ok(())
    }
}

/// In-memory [`ViewSnapshotStore`] fake handed through the `Send + Sync` service seam so snapshot tests can inspect
/// and tamper with stored snapshots deterministically. Uses a `Mutex` because `ViewSnapshotStore` is called through
/// `&self` from `Runner::Io` jobs.
#[derive(Default)]
struct MemorySnapshots {
    entries: Mutex<BTreeMap<ViewRef, Vec<StoredViewSnapshot>>>,
}

impl MemorySnapshots {
    fn put(&self, view: ViewRef, snapshot: StoredViewSnapshot) {
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        guard.entry(view).or_default().push(snapshot);
    }

    fn latest(&self, view: ViewRef) -> Option<StoredViewSnapshot> {
        let guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        guard.get(&view).and_then(|list| list.iter().max_by_key(|snap| snap.at_seq).cloned())
    }

    fn replace_latest_bytes(&self, view: ViewRef, bytes: Vec<u8>) {
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(list) = guard.get_mut(&view)
            && let Some(last) = list.last_mut()
        {
            last.bytes = bytes;
        }
    }

    fn replace_latest_digest(&self, view: ViewRef, digest: Digest) {
        let mut guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(list) = guard.get_mut(&view)
            && let Some(last) = list.last_mut()
        {
            last.entry_digest = digest;
        }
    }
}

impl ViewSnapshotStore for MemorySnapshots {
    fn load(&self, view: ViewRef, at_most_seq: Seq, most_bytes: u64) -> SnapshotLoading<'_> {
        let found = {
            let guard = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
            guard.get(&view).and_then(|list| {
                list.iter()
                    .filter(|snap| {
                        snap.at_seq <= at_most_seq && u64::try_from(snap.bytes.len()).is_ok_and(|n| n <= most_bytes)
                    })
                    .max_by_key(|snap| snap.at_seq)
                    .cloned()
            })
        };
        Box::pin(async move { Ok(found) })
    }

    fn save(&self, view: ViewRef, snapshot: StoredViewSnapshot) -> SnapshotSaving<'_> {
        self.put(view, snapshot);
        Box::pin(async { Ok(()) })
    }
}

/// Instrumented [`ViewExecutor`] fake handed through the `Send + Sync` service seam when testing the snapshot
/// restore seam itself: `folded_entries` proves restored views skip already-snapshotted history (invisible through
/// query answers alone), and `trap_on_snapshot` injects a module halt during snapshot capture.
struct CountingExecutor {
    bundle_digest: Digest,
    folded_entries: Arc<AtomicUsize>,
    trap_on_snapshot: Arc<AtomicBool>,
}

struct CountingBundle {
    folded_entries: Arc<AtomicUsize>,
    trap_on_snapshot: Arc<AtomicBool>,
}

struct CountingView {
    inner: Replayed,
    folded_entries: Arc<AtomicUsize>,
    trap_on_snapshot: Arc<AtomicBool>,
}

const SNAP_SUM_DECLARED: &DeclaredView = &DeclaredView::of::<SnapSum>();

impl LiveView for CountingView {
    fn fold_batch(&mut self, entries: Vec<Entry>, cancel: Option<&dyn aethereal_actor::Cancels>) -> LiveFold {
        self.folded_entries.fetch_add(entries.len(), Ordering::SeqCst);
        self.inner.fold_batch(entries, cancel)
    }

    fn resume(&mut self, input: ViewFoldResume, cancel: Option<&dyn aethereal_actor::Cancels>) -> LiveFold {
        self.inner.resume(input, cancel)
    }

    fn query(&mut self, query: &[u8], cancel: Option<&dyn aethereal_actor::Cancels>) -> LiveQuery {
        self.inner.query(query, cancel)
    }

    fn snapshot(&mut self, cancel: Option<&dyn aethereal_actor::Cancels>) -> LiveSnapshot {
        if self.trap_on_snapshot.load(Ordering::SeqCst) {
            return LiveSnapshot::Fault { reason: ViewFaultReason::Trapped, detail: text!("snapshot trapped") };
        }
        self.inner.snapshot(cancel)
    }

    fn restore(&mut self, bytes: &[u8], cancel: Option<&dyn aethereal_actor::Cancels>) -> Result<(), FaultError> {
        self.inner.restore(bytes, cancel)
    }
}

impl CompiledViewBundle for CountingBundle {
    fn open(&self, name: ViewName, _: ViewLimits, _: Option<&dyn aethereal_actor::Cancels>) -> OpenedView {
        if name != SNAP_SUM {
            return OpenedView::Fault { reason: ViewFaultReason::UnknownView, detail: text!("unknown view") };
        }
        OpenedView::Ready(ViewInstance::new(CountingView {
            inner: Replayed { declared: SNAP_SUM_DECLARED, calls: Vec::new() },
            folded_entries: Arc::clone(&self.folded_entries),
            trap_on_snapshot: Arc::clone(&self.trap_on_snapshot),
        }))
    }
}

impl ViewExecutor for CountingExecutor {
    fn compile(&self, bundle_digest: Digest, _: &[u8]) -> Result<ViewBundleCode, Str> {
        if bundle_digest != self.bundle_digest {
            return Err(text!("unknown bundle"));
        }
        Ok(ViewBundleCode::new(CountingBundle {
            folded_entries: Arc::clone(&self.folded_entries),
            trap_on_snapshot: Arc::clone(&self.trap_on_snapshot),
        }))
    }
}

fn snap_bundle_bytes() -> Vec<u8> {
    const VIEWS: &[&DeclaredView] = &[SNAP_SUM_DECLARED];
    const ROOM: usize = view::room(VIEWS);
    const LEN: usize = view::len::<ROOM>(VIEWS);
    const SECTION: [u8; LEN] = view::bytes::<LEN, ROOM>(VIEWS);
    module(VIEW_SECTION_NAME, &SECTION)
}

fn harness_with_snapshots(
    memory: &Arc<Memory>,
    snapshots: &Arc<MemorySnapshots>,
    bundle_digest: Digest,
    folded_entries: &Arc<AtomicUsize>,
    trap_on_snapshot: &Arc<AtomicBool>,
    settings: &ReactorSettings,
) -> Result<Harness<Desk>, Unheard> {
    let view_exec = Arc::new(CountingExecutor {
        bundle_digest,
        folded_entries: Arc::clone(folded_entries),
        trap_on_snapshot: Arc::clone(trap_on_snapshot),
    });
    let services = Service::<dyn Vault>::of(Arc::clone(memory) as Arc<dyn Vault>).added_to(
        Service::<dyn ViewSnapshotStore>::of(Arc::clone(snapshots) as Arc<dyn ViewSnapshotStore>)
            .added_to(Services::none()),
    );
    let runner = Arc::new(Inline::new(Arc::new(services)));
    let program = Desk::program().with_cycle::<()>().root_with::<Journal>(roomy());
    let mut harness = Harness::of(program)?;
    let engine = Steps::engine(harness.host());
    engine.set_jobs(runner);
    engine.set_blocking(Arc::new(InlineBlocking));
    engine.record_jobs();
    let views = engine.hand(ViewCompiler::new(view_exec));
    let reactors = engine.hand(ReactorCompiler::new(Arc::new(Replaying::new())));
    let Ok(config) = settings.config() else {
        panic!("the settings fit");
    };
    harness.add_root::<Reactors>(&(), config.with_compilers(views, reactors))?;

    Ok(harness)
}

fn deploy_snap_sum(harness: &mut Harness<Desk>, wasm: Vec<u8>) -> Result<ViewRef, Unheard> {
    let mut batch = Batch::new();
    let bundle: Ref<Blob> = batch.stage(&Blob(wasm))?;
    let view = ViewRef { bundle, name: SNAP_SUM };
    let mut set = ReactorSet::default();
    set.views.insert(SNAP_SUM, view);
    let set_ref = batch.stage(&set)?;
    batch.event(&Head::new(Symbol::new("reactors/active")).move_to(set_ref).into_event(), Cause::Seed)?;
    commit(harness, &batch)?;
    Ok(view)
}

fn seed_bumps(harness: &mut Harness<Desk>, values: &[u32]) -> Result<(), Unheard> {
    let mut batch = Batch::new();
    for &by in values {
        batch.event(&Bump { by }, Cause::Seed)?;
    }
    commit(harness, &batch)
}

fn query_total(harness: &mut Harness<Desk>) -> Result<u64, Unheard> {
    settle(harness);
    let reactors = harness.root::<Reactors>();
    let Ok(bytes) = to_bare(&Total) else {
        panic!("Total encodes");
    };
    let query = harness.put(bytes)?;
    let asked = harness.ask(reactors, &QueryView { view: SNAP_SUM, query })?;
    let reply = harness.answer(asked)?;
    let Answered::Yes(ViewQueried::Answer { payload, .. }) = reply else {
        panic!("snap_sum should answer, got {reply:?}");
    };
    let Some(raw) = harness.read(&payload) else {
        panic!("payload readable");
    };
    let Ok(totalled) = from_bare::<Totalled>(raw) else {
        panic!("Totalled decodes");
    };
    Ok(totalled.total)
}

#[test]
fn periodic_snapshot_restores_on_restart_and_skips_historical_entries() -> Result<(), Unheard> {
    // Catches a runner that fails to capture snapshots, fails to restore them on restart, or still replays already
    // snapshotted entries from Seq::ZERO.
    let memory = Arc::new(Memory::default());
    let snapshots = Arc::new(MemorySnapshots::default());
    let wasm = snap_bundle_bytes();
    let mut probe = Batch::new();
    let bundle_ref = probe.stage(&Blob(wasm.clone()))?;
    let digest = bundle_ref.digest();

    let settings =
        ReactorSettings { view_catchup_batch_size: 4, view_snapshot_every_entries: 4, ..ReactorSettings::default() };

    // Boot 1: deploy and fold 6 bumps (total = 21).
    let folded_1 = Arc::new(AtomicUsize::new(0));
    let trap = Arc::new(AtomicBool::new(false));
    let view_ref = {
        let mut h1 = harness_with_snapshots(&memory, &snapshots, digest, &folded_1, &trap, &settings)?;
        let view_ref = deploy_snap_sum(&mut h1, wasm)?;
        seed_bumps(&mut h1, &[1, 2, 3, 4, 5, 6])?;
        assert_eq!(query_total(&mut h1)?, 21);
        settle(&mut h1);
        view_ref
    };
    assert_eq!(folded_1.load(Ordering::SeqCst), 6);
    let saved = snapshots.latest(view_ref).unwrap_or_else(|| panic!("expected a snapshot to be persisted"));
    assert!(saved.at_seq.value() >= 4, "snapshot seq should be >= 4, got {}", saved.at_seq.value());

    // Boot 2: restart against the same journal and snapshot store; add 2 more bumps (7 + 8 = 15, new total = 36).
    let folded_2 = Arc::new(AtomicUsize::new(0));
    let mut h2 = harness_with_snapshots(&memory, &snapshots, digest, &folded_2, &trap, &settings)?;
    assert_eq!(query_total(&mut h2)?, 21);
    let replayed_on_boot = folded_2.load(Ordering::SeqCst);
    assert!(
        replayed_on_boot < 6,
        "restored view should skip snapshotted entries; folded {replayed_on_boot} entries instead"
    );
    seed_bumps(&mut h2, &[7, 8])?;
    assert_eq!(query_total(&mut h2)?, 36);
    assert_eq!(folded_2.load(Ordering::SeqCst), replayed_on_boot + 2);
    Ok(())
}

#[test]
fn corrupt_snapshot_bytes_fall_back_cleanly_to_full_replay() -> Result<(), Unheard> {
    // Catches a runner that faults the view or keeps tainted state when `View::restore` returns an error.
    let memory = Arc::new(Memory::default());
    let snapshots = Arc::new(MemorySnapshots::default());
    let wasm = snap_bundle_bytes();
    let mut probe = Batch::new();
    let digest = probe.stage(&Blob(wasm.clone()))?.digest();
    let settings =
        ReactorSettings { view_catchup_batch_size: 4, view_snapshot_every_entries: 4, ..ReactorSettings::default() };

    let trap = Arc::new(AtomicBool::new(false));
    let view_ref = {
        let mut h1 =
            harness_with_snapshots(&memory, &snapshots, digest, &Arc::new(AtomicUsize::new(0)), &trap, &settings)?;
        let view_ref = deploy_snap_sum(&mut h1, wasm)?;
        seed_bumps(&mut h1, &[10, 20, 30, 40])?;
        assert_eq!(query_total(&mut h1)?, 100);
        settle(&mut h1);
        view_ref
    };

    // Corrupt stored snapshot payload (wrong length for 8-byte counter).
    snapshots.replace_latest_bytes(view_ref, vec![0xff, 0x00]);

    let folded_2 = Arc::new(AtomicUsize::new(0));
    let mut h2 = harness_with_snapshots(&memory, &snapshots, digest, &folded_2, &trap, &settings)?;
    assert_eq!(query_total(&mut h2)?, 100);
    assert_eq!(folded_2.load(Ordering::SeqCst), 4);
    Ok(())
}

#[test]
fn stale_entry_digest_falls_back_cleanly_to_full_replay() -> Result<(), Unheard> {
    // Catches restoring a snapshot captured against a different journal that happened to share the same ViewRef and Seq.
    let memory = Arc::new(Memory::default());
    let snapshots = Arc::new(MemorySnapshots::default());
    let wasm = snap_bundle_bytes();
    let mut probe = Batch::new();
    let digest = probe.stage(&Blob(wasm.clone()))?.digest();
    let settings =
        ReactorSettings { view_catchup_batch_size: 4, view_snapshot_every_entries: 4, ..ReactorSettings::default() };

    let trap = Arc::new(AtomicBool::new(false));
    let view_ref = {
        let mut h1 =
            harness_with_snapshots(&memory, &snapshots, digest, &Arc::new(AtomicUsize::new(0)), &trap, &settings)?;
        let view_ref = deploy_snap_sum(&mut h1, wasm)?;
        seed_bumps(&mut h1, &[5, 5, 5, 5])?;
        assert_eq!(query_total(&mut h1)?, 20);
        settle(&mut h1);
        view_ref
    };

    // Tamper with both the entry digest and snapshot bytes to verify digest check rejects before restoring.
    snapshots.replace_latest_digest(view_ref, Digest::of(b"wrong-journal-entry"));
    snapshots.replace_latest_bytes(view_ref, 9999_u64.to_le_bytes().to_vec());

    let folded_2 = Arc::new(AtomicUsize::new(0));
    let mut h2 = harness_with_snapshots(&memory, &snapshots, digest, &folded_2, &trap, &settings)?;
    assert_eq!(query_total(&mut h2)?, 20);
    assert_eq!(folded_2.load(Ordering::SeqCst), 4);
    Ok(())
}

#[test]
fn oversized_snapshot_is_skipped_without_faulting_the_view() -> Result<(), Unheard> {
    // Catches failing or panicking when a snapshot payload exceeds `most_view_snapshot_bytes`.
    let memory = Arc::new(Memory::default());
    let snapshots = Arc::new(MemorySnapshots::default());
    let wasm = snap_bundle_bytes();
    let mut probe = Batch::new();
    let digest = probe.stage(&Blob(wasm.clone()))?.digest();
    let settings = ReactorSettings {
        view_catchup_batch_size: 4,
        view_snapshot_every_entries: 4,
        most_view_snapshot_bytes: 4,
        ..ReactorSettings::default()
    };

    let trap = Arc::new(AtomicBool::new(false));
    let mut h1 = harness_with_snapshots(&memory, &snapshots, digest, &Arc::new(AtomicUsize::new(0)), &trap, &settings)?;
    let view_ref = deploy_snap_sum(&mut h1, wasm)?;
    seed_bumps(&mut h1, &[1, 2, 3, 4])?;
    assert_eq!(query_total(&mut h1)?, 10);
    settle(&mut h1);
    assert!(snapshots.latest(view_ref).is_none());
    Ok(())
}

#[test]
fn snapshot_trap_faults_the_view_rather_than_continuing_with_tainted_store() -> Result<(), Unheard> {
    // Catches swallowing a WASM halt during snapshot capture and continuing to serve a possibly corrupted store.
    let memory = Arc::new(Memory::default());
    let snapshots = Arc::new(MemorySnapshots::default());
    let wasm = snap_bundle_bytes();
    let mut probe = Batch::new();
    let digest = probe.stage(&Blob(wasm.clone()))?.digest();
    let settings =
        ReactorSettings { view_catchup_batch_size: 4, view_snapshot_every_entries: 4, ..ReactorSettings::default() };

    let trap = Arc::new(AtomicBool::new(true));
    let mut h1 = harness_with_snapshots(&memory, &snapshots, digest, &Arc::new(AtomicUsize::new(0)), &trap, &settings)?;
    let _ = deploy_snap_sum(&mut h1, wasm)?;
    seed_bumps(&mut h1, &[1, 2, 3, 4])?;
    settle(&mut h1);

    let reactors = h1.root::<Reactors>();
    let Ok(bytes) = to_bare(&Total) else {
        panic!("Total encodes");
    };
    let query = h1.put(bytes)?;
    let asked = h1.ask(reactors, &QueryView { view: SNAP_SUM, query })?;
    assert!(matches!(h1.answer(asked)?, Answered::Yes(ViewQueried::Faulted)));
    let faults: Vec<ViewFault> = log(&mut h1)?
        .into_iter()
        .filter(|e| e.kind_key == ViewFault::KEY)
        .filter_map(|e| decode::<ViewFault>(&e.payload).ok())
        .collect();
    assert!(faults.iter().any(|f| f.view == SNAP_SUM && f.reason == ViewFaultReason::Trapped));
    Ok(())
}

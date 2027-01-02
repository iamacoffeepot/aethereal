//! Reactive query subscriptions (`WatchView`, `UnwatchView`, `ViewUpdated`) and same-state query caching on
//! [`ViewRunner`] (ADR-0065).

use super::*;
use aethereal_actor::{Beginning, Bytes, Fault, Turn, actor, path};
use aethereal_data::Bound;

/// Where a test [`Watcher`] sends its watch or unwatch mail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "test.reactor.watch_target")]
enum WatchTarget {
    /// Through [`Reactors`] (`path::<Reactors>(())`).
    Root,
    /// Directly to a view's [`ViewRunner`] at `/reactors/view/<name>`.
    Runner(ActorRef<ViewRunner>),
}

/// Tells a [`Watcher`] to subscribe to `(view, query)`.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "test.reactor.start_watch")]
struct StartWatch {
    target: WatchTarget,
    view: ViewName,
    query: Bytes,
}

/// Tells a [`Watcher`] to cancel `watch` on `view`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "test.reactor.stop_watch")]
struct StopWatch {
    target: WatchTarget,
    view: ViewName,
    watch: WatchId,
}

/// Tells a [`Watcher`] to close itself so [`ViewRunner`] observes its death via `Ended`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor.close_watcher")]
struct CloseWatcher;

/// Ask tag kept by [`Watcher`] while awaiting [`ViewWatched`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor.watcher_tag")]
struct WatcherTag;

/// Configuration for a test [`Watcher`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor.watcher_config")]
struct WatcherConfig;

/// Test actor that subscribes to view updates and records every [`ViewWatched`] and [`ViewUpdated`] it receives.
#[derive(Bound)]
#[kind(name = "test.reactor.watcher")]
struct Watcher {
    watched: Vec<ViewWatched>,
    updates: Vec<ViewUpdated>,
}

#[actor(key = u64, depends(Reactors))]
impl Watcher {
    fn begin(_: WatcherConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { watched: Vec::new(), updates: Vec::new() })
    }

    #[tell]
    fn start(
        &mut self,
        StartWatch { target, view, query }: StartWatch,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let mail = WatchView { view, query };
        match target {
            WatchTarget::Root => {
                turn.to(path::<Reactors>(())).ask(&mail, &WatcherTag)?;
            }
            WatchTarget::Runner(runner) => {
                turn.to(runner).ask(&mail, &WatcherTag)?;
            }
        }

        Ok(())
    }

    #[tell]
    fn stop(&mut self, StopWatch { target, view, watch }: StopWatch, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mail = UnwatchView { view, watch };
        match target {
            WatchTarget::Root => {
                turn.to(path::<Reactors>(())).send(&mail)?;
            }
            WatchTarget::Runner(runner) => {
                turn.to(runner).send(&mail)?;
            }
        }

        Ok(())
    }

    #[tell]
    fn close(&mut self, CloseWatcher: CloseWatcher, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[answer]
    fn watched(&mut self, (answered, WatcherTag): (Answered<ViewWatched>, WatcherTag)) -> Result<(), Fault> {
        if let Answered::Yes(reply) = answered {
            self.watched.push(reply);
        }

        Ok(())
    }

    #[tell]
    fn view_updated(&mut self, updated: ViewUpdated) -> Result<(), Fault> {
        self.updates.push(updated);

        Ok(())
    }
}

/// Spawns a keyed test [`Watcher`] root actor and returns its reference.
fn spawn_watcher(harness: &mut Harness<Desk>, key: u64) -> Result<ActorRef<Watcher>, Unheard> {
    harness.add_root::<Watcher>(&key, WatcherConfig)?;
    settle(harness);

    Ok(harness.keyed::<Watcher>(&key))
}

/// Sends `StartWatch` to `watcher` and settles, returning the last [`ViewWatched`] reply.
fn start_watch<Q: Encode<Bare>>(
    harness: &mut Harness<Desk>,
    watcher: ActorRef<Watcher>,
    target: WatchTarget,
    view: ViewName,
    query: &Q,
) -> Result<ViewWatched, Unheard> {
    let query = harness.put(bare(query))?;
    harness.tell(watcher, &StartWatch { target, view, query })?;
    settle(harness);
    let state = harness.state(watcher)?;
    let Some(&last) = state.watched.last() else {
        panic!("watcher did not receive ViewWatched");
    };

    Ok(last)
}

/// Extracts the decoded `KeyedAnswer` values from every `ViewQueried::Answer` update recorded by `watcher`.
fn keyed_values(harness: &mut Harness<Desk>, watcher: ActorRef<Watcher>) -> Result<Vec<u64>, Unheard> {
    let updates = harness.state(watcher)?.updates.clone();
    let mut values = Vec::with_capacity(updates.len());
    for update in updates {
        let ViewQueried::Answer { kind_key, kind_id, payload } = update.answer else {
            panic!("expected ViewQueried::Answer, got {:?}", update.answer);
        };
        assert_eq!((kind_key, kind_id), (KeyedAnswer::KEY, KindId::of::<KeyedAnswer>()));
        let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
        let Ok(answer) = from_bare::<KeyedAnswer>(&bytes) else {
            panic!("keyed answer decodes");
        };
        values.push(answer.value);
    }

    Ok(values)
}

/// Extracts the [`WatchId`] from `reply`, panicking if the watch did not register.
fn expect_watching(reply: ViewWatched) -> WatchId {
    match reply {
        ViewWatched::Watching { watch } => watch,
        other => panic!("expected ViewWatched::Watching, got {other:?}"),
    }
}

/// Extracts the payload blob from an answer update, panicking on non-answer variants.
fn expect_answer_payload(answer: ViewQueried) -> Bytes {
    match answer {
        ViewQueried::Answer { payload, .. } => payload,
        other => panic!("expected ViewQueried::Answer, got {other:?}"),
    }
}

/// Drains held `ViewWorker` blocking turns until both the engine and holding queue are quiescent.
fn drain_workers(harness: &mut Harness<Desk>, workers: &Holding) {
    loop {
        settle(harness);
        if !workers.let_go_one() {
            break;
        }
    }
    settle(harness);
}

#[test]
fn initial_watch_pushes_via_reactors_and_direct_runner() -> Result<(), Unheard> {
    // Catches a WatchView that registers without emitting the initial ViewUpdated, or fails to push directly when
    // forwarded through Reactors.
    let mut harness = fresh()?;
    let bundle = views_keyed_one();
    deploy(&mut harness, &Deployment::default().view(KEYED, &bundle))?;
    seed(&mut harness, &[BumpKey { key: 1, by: 4 }])?;

    let via_root = spawn_watcher(&mut harness, 1)?;
    let via_runner = spawn_watcher(&mut harness, 2)?;
    let view_runner = runner(&mut harness, KEYED);

    let w1 = start_watch(&mut harness, via_root, WatchTarget::Root, KEYED, &KeyQuery::Key(1))?;
    let w2 = start_watch(&mut harness, via_runner, WatchTarget::Runner(view_runner), KEYED, &KeyQuery::Key(1))?;
    let ViewWatched::Watching { watch: id1 } = w1 else {
        panic!("expected Watching via root, got {w1:?}");
    };
    let ViewWatched::Watching { watch: id2 } = w2 else {
        panic!("expected Watching via runner, got {w2:?}");
    };
    assert_ne!(id1, id2);

    let updates_root = harness.state(via_root)?.updates.clone();
    let updates_runner = harness.state(via_runner)?.updates.clone();
    assert_eq!(updates_root.len(), 1);
    assert_eq!(updates_runner.len(), 1);
    assert_eq!(updates_root[0].watch, id1);
    assert_eq!(updates_root[0].view, KEYED);
    assert_eq!(updates_runner[0].watch, id2);
    assert_eq!(updates_runner[0].view, KEYED);
    assert_eq!(keyed_values(&mut harness, via_root)?, [4]);
    assert_eq!(keyed_values(&mut harness, via_runner)?, [4]);

    Ok(())
}

#[test]
fn unrelated_events_emit_zero_watch_updates() -> Result<(), Unheard> {
    // Catches a ViewRunner that invalidates watches or triggers re-evaluation when a log page contains zero entries
    // matching the view's subscriptions.
    let memory = Arc::new(Memory::default());
    let workers = Arc::new(Holding::over(&memory, vec![ViewWorker::NAME]));
    let mut harness = running(Arc::clone(&workers), ReactorSettings::default())?;
    let bundle = views_keyed_one();
    let (batch, _) = Deployment::default().view(KEYED, &bundle).batch();
    commit(&mut harness, &batch)?;
    drain_workers(&mut harness, &workers);

    let watcher = spawn_watcher(&mut harness, 1)?;
    let query = harness.put(bare(&KeyQuery::Key(1)))?;
    harness.tell(watcher, &StartWatch { target: WatchTarget::Root, view: KEYED, query })?;
    drain_workers(&mut harness, &workers);
    assert_eq!(keyed_values(&mut harness, watcher)?, [0]);

    let mut unrelated = Batch::new();
    for value in 1..=3 {
        assert_eq!(unrelated.event(&Ping { value }, Cause::Seed), Ok(()));
    }
    commit(&mut harness, &unrelated)?;
    settle(&mut harness);

    assert_eq!(workers.count(), 0, "unrelated events must never wake ViewWorker");
    assert_eq!(keyed_values(&mut harness, watcher)?, [0]);

    Ok(())
}

#[test]
fn keyed_slice_suppression_notifies_only_changed_slice() -> Result<(), Unheard> {
    // Catches missing answer-digest deduplication that broadcasts ViewUpdated to watchers whose query slice did not
    // change when another key mutated.
    let mut harness = fresh()?;
    let bundle = views_keyed_one();
    deploy(&mut harness, &Deployment::default().view(KEYED, &bundle))?;

    let w_key1 = spawn_watcher(&mut harness, 1)?;
    let w_key2 = spawn_watcher(&mut harness, 2)?;
    let w_all = spawn_watcher(&mut harness, 3)?;
    assert!(matches!(
        start_watch(&mut harness, w_key1, WatchTarget::Root, KEYED, &KeyQuery::Key(1))?,
        ViewWatched::Watching { .. }
    ));
    assert!(matches!(
        start_watch(&mut harness, w_key2, WatchTarget::Root, KEYED, &KeyQuery::Key(2))?,
        ViewWatched::Watching { .. }
    ));
    assert!(matches!(
        start_watch(&mut harness, w_all, WatchTarget::Root, KEYED, &KeyQuery::All)?,
        ViewWatched::Watching { .. }
    ));
    assert_eq!(keyed_values(&mut harness, w_key1)?, [0]);
    assert_eq!(keyed_values(&mut harness, w_key2)?, [0]);
    assert_eq!(keyed_values(&mut harness, w_all)?, [0]);

    seed(&mut harness, &[BumpKey { key: 1, by: 5 }])?;
    assert_eq!(keyed_values(&mut harness, w_key1)?, [0, 5]);
    assert_eq!(keyed_values(&mut harness, w_key2)?, [0]);
    assert_eq!(keyed_values(&mut harness, w_all)?, [0, 5]);

    seed(&mut harness, &[BumpKey { key: 2, by: 7 }])?;
    assert_eq!(keyed_values(&mut harness, w_key1)?, [0, 5]);
    assert_eq!(keyed_values(&mut harness, w_key2)?, [0, 7]);
    assert_eq!(keyed_values(&mut harness, w_all)?, [0, 5, 12]);

    Ok(())
}

#[test]
fn shared_watch_deduplicates_execution_and_shares_payload_blob() -> Result<(), Unheard> {
    // Catches a runner that executes a watched query once per subscriber instead of once per distinct query digest
    // and fanning out shared immutable Bytes handles.
    let memory = Arc::new(Memory::default());
    let workers = Arc::new(Holding::over(&memory, vec![ViewWorker::NAME]));
    let mut harness = running(Arc::clone(&workers), ReactorSettings::default())?;
    let bundle = views_keyed_one();
    let (batch, _) = Deployment::default().view(KEYED, &bundle).batch();
    commit(&mut harness, &batch)?;
    drain_workers(&mut harness, &workers);

    let w1 = spawn_watcher(&mut harness, 1)?;
    let w2 = spawn_watcher(&mut harness, 2)?;
    let q1 = harness.put(bare(&KeyQuery::Key(1)))?;
    let q2 = harness.put(bare(&KeyQuery::Key(1)))?;
    harness.tell(w1, &StartWatch { target: WatchTarget::Root, view: KEYED, query: q1 })?;
    harness.tell(w2, &StartWatch { target: WatchTarget::Root, view: KEYED, query: q2 })?;
    drain_workers(&mut harness, &workers);
    assert_eq!(keyed_values(&mut harness, w1)?, [0]);
    assert_eq!(keyed_values(&mut harness, w2)?, [0]);

    let mut bump = Batch::new();
    assert_eq!(bump.event(&BumpKey { key: 1, by: 9 }, Cause::Seed), Ok(()));
    commit(&mut harness, &bump)?;
    settle(&mut harness);
    // Turn 1: FoldEntries on ViewWorker.
    assert_eq!(workers.count(), 1);
    assert!(workers.let_go_one());
    settle(&mut harness);
    // Turn 2: Single deduplicated QueryBatch on ViewWorker covering both watchers.
    assert_eq!(workers.count(), 1);
    assert!(workers.let_go_one());
    settle(&mut harness);
    assert_eq!(workers.count(), 0);

    assert_eq!(keyed_values(&mut harness, w1)?, [0, 9]);
    assert_eq!(keyed_values(&mut harness, w2)?, [0, 9]);
    let u1 = harness.state(w1)?.updates.last().cloned();
    let u2 = harness.state(w2)?.updates.last().cloned();
    let (Some(u1), Some(u2)) = (u1, u2) else {
        panic!("both watchers must have received updates");
    };
    let p1 = expect_answer_payload(u1.answer);
    let p2 = expect_answer_payload(u2.answer);
    assert_eq!(p1.id(), p2.id(), "shared watch fan-out must share the exact same Bytes blob handle");

    Ok(())
}

#[test]
fn shadow_swap_pushes_when_answer_changes_and_suppresses_when_identical() -> Result<(), Unheard> {
    // Catches a shadow swap that forgets to re-evaluate watches on the new version, or emits a redundant push when
    // the new version produces identical answer bytes.
    let mut harness = fresh()?;
    let v1 = views_keyed_one();
    let v2_same = views_keyed_same();
    let v3_ten = views_keyed_ten();
    deploy(&mut harness, &Deployment::default().view(KEYED, &v1))?;
    seed(&mut harness, &[BumpKey { key: 1, by: 3 }])?;

    let watcher = spawn_watcher(&mut harness, 1)?;
    assert!(matches!(
        start_watch(&mut harness, watcher, WatchTarget::Root, KEYED, &KeyQuery::Key(1))?,
        ViewWatched::Watching { .. }
    ));
    assert_eq!(keyed_values(&mut harness, watcher)?, [3]);

    // Shadow upgrade to a distinct bundle producing identical answers: must suppress redundant push.
    deploy(&mut harness, &Deployment::default().view(KEYED, &v2_same))?;
    assert_eq!(keyed_values(&mut harness, watcher)?, [3]);

    // Shadow upgrade to scaled bundle: answer changes 3 -> 30 and must push.
    deploy(&mut harness, &Deployment::default().view(KEYED, &v3_ten))?;
    assert_eq!(keyed_values(&mut harness, watcher)?, [3, 30]);

    Ok(())
}

#[test]
fn unwatch_stops_notifications_and_enforces_ownership() -> Result<(), Unheard> {
    // Catches an UnwatchView that either fails to stop future notifications or lets another actor cancel a watch it
    // does not own.
    let mut harness = fresh()?;
    let bundle = views_keyed_one();
    deploy(&mut harness, &Deployment::default().view(KEYED, &bundle))?;

    let owner = spawn_watcher(&mut harness, 1)?;
    let intruder = spawn_watcher(&mut harness, 2)?;
    let view_runner = runner(&mut harness, KEYED);
    let watch = expect_watching(start_watch(&mut harness, owner, WatchTarget::Root, KEYED, &KeyQuery::Key(1))?);
    assert_eq!(keyed_values(&mut harness, owner)?, [0]);

    // Another actor attempting to cancel owner's watch (via root and directly) must be ignored.
    harness.tell(intruder, &StopWatch { target: WatchTarget::Root, view: KEYED, watch })?;
    harness.tell(intruder, &StopWatch { target: WatchTarget::Runner(view_runner), view: KEYED, watch })?;
    settle(&mut harness);
    seed(&mut harness, &[BumpKey { key: 1, by: 4 }])?;
    assert_eq!(keyed_values(&mut harness, owner)?, [0, 4]);

    // Owner cancelling its own watch stops all subsequent updates.
    harness.tell(owner, &StopWatch { target: WatchTarget::Root, view: KEYED, watch })?;
    settle(&mut harness);
    seed(&mut harness, &[BumpKey { key: 1, by: 6 }])?;
    assert_eq!(keyed_values(&mut harness, owner)?, [0, 4]);

    Ok(())
}

#[test]
fn subscriber_death_unregisters_all_owned_watches() -> Result<(), Unheard> {
    // Catches a ViewRunner that forgets to call turn.watch(subscriber) or fails to clean up all watches owned by an
    // actor when it ends, leaking zombie watch evaluations on future folds.
    let memory = Arc::new(Memory::default());
    let workers = Arc::new(Holding::over(&memory, vec![ViewWorker::NAME]));
    let mut harness = running(Arc::clone(&workers), ReactorSettings::default())?;
    let bundle = views_keyed_one();
    let (batch, _) = Deployment::default().view(KEYED, &bundle).batch();
    commit(&mut harness, &batch)?;
    drain_workers(&mut harness, &workers);

    let watcher = spawn_watcher(&mut harness, 1)?;
    let q1 = harness.put(bare(&KeyQuery::Key(1)))?;
    let q2 = harness.put(bare(&KeyQuery::Key(2)))?;
    harness.tell(watcher, &StartWatch { target: WatchTarget::Root, view: KEYED, query: q1 })?;
    harness.tell(watcher, &StartWatch { target: WatchTarget::Root, view: KEYED, query: q2 })?;
    drain_workers(&mut harness, &workers);
    assert_eq!(keyed_values(&mut harness, watcher)?, [0, 0]);

    harness.tell(watcher, &CloseWatcher)?;
    settle(&mut harness);

    let mut bump = Batch::new();
    assert_eq!(bump.event(&BumpKey { key: 1, by: 10 }, Cause::Seed), Ok(()));
    commit(&mut harness, &bump)?;
    settle(&mut harness);
    // Only the FoldEntries turn should run; zero QueryBatch turns should follow because all watches were cleaned up.
    assert_eq!(workers.count(), 1);
    assert!(workers.let_go_one());
    settle(&mut harness);
    assert_eq!(workers.count(), 0, "dead subscriber's watches must not trigger QueryBatch");

    Ok(())
}

#[test]
fn same_seq_query_cache_hits_without_worker_and_invalidates_on_matching_fold_and_swap() -> Result<(), Unheard> {
    // Catches a query cache that re-runs ViewWorker on identical queries at the same state, fails to share the cached
    // Bytes blob handle, or serves stale cached bytes after a matching fold or shadow swap.
    let memory = Arc::new(Memory::default());
    let workers = Arc::new(Holding::over(&memory, vec![ViewWorker::NAME]));
    let mut harness = running(Arc::clone(&workers), ReactorSettings::default())?;
    let v1 = views_keyed_one();
    let v2_ten = views_keyed_ten();
    let (batch, _) = Deployment::default().view(KEYED, &v1).batch();
    commit(&mut harness, &batch)?;
    let mut seed_batch = Batch::new();
    assert_eq!(seed_batch.event(&BumpKey { key: 1, by: 5 }, Cause::Seed), Ok(()));
    commit(&mut harness, &seed_batch)?;
    drain_workers(&mut harness, &workers);

    // First query misses cache and runs on ViewWorker once.
    let first_ask = asking_direct(&mut harness, KEYED, &KeyQuery::Key(1))?;
    settle(&mut harness);
    assert_eq!(workers.count(), 1);
    assert!(workers.let_go_one());
    settle(&mut harness);
    let ViewQueried::Answer { payload: first_payload, .. } = queried(&mut harness, first_ask)? else {
        panic!("expected cached answer");
    };
    let first_id = first_payload.id();

    // Second identical query at the same state hits cache with zero ViewWorker turns and identical BlobId.
    let second_ask = asking_direct(&mut harness, KEYED, &KeyQuery::Key(1))?;
    settle(&mut harness);
    assert_eq!(workers.count(), 0, "same-seq cache hit must not wake ViewWorker");
    let ViewQueried::Answer { payload: second_payload, .. } = queried(&mut harness, second_ask)? else {
        panic!("expected cache hit");
    };
    assert_eq!(second_payload.id(), first_id);

    // Unrelated journal event advances seq without matching SUBSCRIBES; cache remains valid.
    let mut unrelated = Batch::new();
    assert_eq!(unrelated.event(&Ping { value: 99 }, Cause::Seed), Ok(()));
    commit(&mut harness, &unrelated)?;
    settle(&mut harness);
    assert_eq!(workers.count(), 0);
    let third_ask = asking_direct(&mut harness, KEYED, &KeyQuery::Key(1))?;
    settle(&mut harness);
    assert_eq!(workers.count(), 0, "unrelated events must not invalidate query cache");
    let ViewQueried::Answer { payload: third_payload, .. } = queried(&mut harness, third_ask)? else {
        panic!("expected cache hit after unrelated event");
    };
    assert_eq!(third_payload.id(), first_id);

    // Matching fold invalidates the cache so the next query runs on ViewWorker and returns updated state.
    let mut matching = Batch::new();
    assert_eq!(matching.event(&BumpKey { key: 1, by: 2 }, Cause::Seed), Ok(()));
    commit(&mut harness, &matching)?;
    drain_workers(&mut harness, &workers);
    let fourth_ask = asking_direct(&mut harness, KEYED, &KeyQuery::Key(1))?;
    settle(&mut harness);
    assert_eq!(workers.count(), 1, "matching fold must invalidate query cache");
    assert!(workers.let_go_one());
    settle(&mut harness);
    let ViewQueried::Answer { payload: fourth_payload, .. } = queried(&mut harness, fourth_ask)? else {
        panic!("expected fresh answer after matching fold");
    };
    assert_ne!(fourth_payload.id(), first_id);
    let fourth_bytes = harness.read(&fourth_payload).map(<[u8]>::to_vec).unwrap_or_default();
    assert_eq!(from_bare::<KeyedAnswer>(&fourth_bytes), Ok(KeyedAnswer { value: 7 }));

    // Shadow swap invalidates the cache so the next query runs on v2 and returns the scaled value.
    let (swap_batch, _) = Deployment::default().view(KEYED, &v2_ten).batch();
    commit(&mut harness, &swap_batch)?;
    drain_workers(&mut harness, &workers);
    let fifth_ask = asking_direct(&mut harness, KEYED, &KeyQuery::Key(1))?;
    settle(&mut harness);
    assert_eq!(workers.count(), 1, "shadow swap must invalidate query cache");
    assert!(workers.let_go_one());
    settle(&mut harness);
    let ViewQueried::Answer { payload: fifth_payload, .. } = queried(&mut harness, fifth_ask)? else {
        panic!("expected fresh answer after shadow swap");
    };
    let fifth_bytes = harness.read(&fifth_payload).map(<[u8]>::to_vec).unwrap_or_default();
    assert_eq!(from_bare::<KeyedAnswer>(&fifth_bytes), Ok(KeyedAnswer { value: 70 }));

    Ok(())
}

#[test]
fn watch_on_non_deployed_retired_and_faulted_views_notifies_cleanly() -> Result<(), Unheard> {
    // Catches a WatchView on a missing or faulted view that hangs instead of answering NotDeployed/Faulted, or a
    // retired/faulting view that silently abandons active watchers.
    let mut harness = fresh()?;
    let watcher = spawn_watcher(&mut harness, 1)?;

    // Non-deployed view returns NotDeployed immediately.
    let missing = start_watch(&mut harness, watcher, WatchTarget::Root, KEYED, &KeyQuery::Key(1))?;
    assert_eq!(missing, ViewWatched::NotDeployed);

    // Retiring a watched view pushes ViewQueried::NotDeployed to active watchers.
    let bundle = views_keyed_one();
    deploy(&mut harness, &Deployment::default().view(KEYED, &bundle))?;
    let watch = expect_watching(start_watch(&mut harness, watcher, WatchTarget::Root, KEYED, &KeyQuery::Key(1))?);
    assert_eq!(harness.state(watcher)?.updates.len(), 1);

    deploy(&mut harness, &Deployment::default())?;
    let updates = harness.state(watcher)?.updates.clone();
    assert_eq!(updates.len(), 2);
    assert_eq!(updates[1].watch, watch);
    assert_eq!(updates[1].answer, ViewQueried::NotDeployed);

    // Faulting a watched view pushes ViewQueried::Faulted, and subsequent WatchView returns ViewWatched::Faulted.
    let broken = views_broken();
    deploy(&mut harness, &Deployment::default().view(SUM, &broken))?;
    let fault_watcher = spawn_watcher(&mut harness, 2)?;
    let sum_watch = expect_watching(start_watch(&mut harness, fault_watcher, WatchTarget::Root, SUM, &Total)?);
    assert_eq!(harness.state(fault_watcher)?.updates.len(), 1);

    seed(&mut harness, &[Bump { by: 1 }])?;
    let fault_updates = harness.state(fault_watcher)?.updates.clone();
    assert_eq!(fault_updates.len(), 2);
    assert_eq!(fault_updates[1].watch, sum_watch);
    assert_eq!(fault_updates[1].answer, ViewQueried::Faulted);

    let late = start_watch(&mut harness, fault_watcher, WatchTarget::Root, SUM, &Total)?;
    assert_eq!(late, ViewWatched::Faulted);

    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor.watched_client_tag")]
struct ClientWatchTag(crate::WatchTicket);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor.watched_client_cmd")]
enum ClientCmd {
    Watch(KeyQuery),
    Unwatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.reactor.watched_client_cfg")]
struct ClientConfig;

#[derive(Default)]
struct ClientSlot {
    watched: crate::Watched<KeyedCounts<1, 0>>,
}

#[derive(Bound)]
#[kind(name = "test.reactor.watched_client")]
struct WatchedClient {
    slot: aethereal_data::Ephemeral<ClientSlot>,
    change_count: u32,
}

#[actor(key = u64, depends(Reactors))]
impl WatchedClient {
    fn begin(_: ClientConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { slot: aethereal_data::Ephemeral::default(), change_count: 0 })
    }

    #[tell]
    fn cmd(&mut self, cmd: ClientCmd, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match cmd {
            ClientCmd::Watch(query) => {
                let _ = self.slot.watched.watch(query, turn, ClientWatchTag)?;
            }
            ClientCmd::Unwatch => {
                let _ = self.slot.watched.unwatch(turn)?;
            }
        }
        Ok(())
    }

    #[answer]
    fn watched(
        &mut self,
        (answered, ClientWatchTag(ticket)): (Answered<ViewWatched>, ClientWatchTag),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.slot.watched.on_watched(ticket, answered, turn)? {
            self.change_count += 1;
        }
        Ok(())
    }

    #[tell]
    fn updated(&mut self, updated: ViewUpdated, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.slot.watched.on_updated(&updated, turn) {
            self.change_count += 1;
        }
        Ok(())
    }
}

#[test]
fn watched_helper_tracks_live_keyed_view_and_switches_queries_cleanly() -> Result<(), Unheard> {
    // Catches Watched<V> failing end-to-end against real Reactors + ViewRunner on initial watch, live journal folds,
    // query re-binding (unwatch old + watch new), or unwatch teardown.
    let mut harness = fresh()?;
    let bundle = views_keyed_one();
    deploy(&mut harness, &Deployment::default().view(KEYED, &bundle))?;

    harness.add_root::<WatchedClient>(&99, ClientConfig)?;
    settle(&mut harness);
    let client = harness.keyed::<WatchedClient>(&99);

    harness.tell(client, &ClientCmd::Watch(KeyQuery::Key(1)))?;
    settle(&mut harness);
    assert_eq!(harness.state(client)?.slot.watched.value(), Some(&KeyedAnswer { value: 0 }));
    let changes_after_init = harness.state(client)?.change_count;
    assert_eq!(changes_after_init, 1);

    // Mutate key 1 -> Watched updates automatically; mutate key 2 -> suppressed cleanly.
    seed(&mut harness, &[BumpKey { key: 1, by: 5 }])?;
    assert_eq!(harness.state(client)?.slot.watched.value(), Some(&KeyedAnswer { value: 5 }));
    assert_eq!(harness.state(client)?.change_count, 2);

    seed(&mut harness, &[BumpKey { key: 2, by: 12 }])?;
    assert_eq!(harness.state(client)?.slot.watched.value(), Some(&KeyedAnswer { value: 5 }));
    assert_eq!(harness.state(client)?.change_count, 2);

    // Switch query to key 2 -> automatically unwatches key 1 and receives key 2 value (12).
    harness.tell(client, &ClientCmd::Watch(KeyQuery::Key(2)))?;
    settle(&mut harness);
    assert_eq!(harness.state(client)?.slot.watched.value(), Some(&KeyedAnswer { value: 12 }));

    // Mutating key 1 no longer triggers updates; mutating key 2 does.
    let changes_on_k2 = harness.state(client)?.change_count;
    seed(&mut harness, &[BumpKey { key: 1, by: 100 }])?;
    assert_eq!(harness.state(client)?.change_count, changes_on_k2);
    seed(&mut harness, &[BumpKey { key: 2, by: 3 }])?;
    assert_eq!(harness.state(client)?.slot.watched.value(), Some(&KeyedAnswer { value: 15 }));
    assert_eq!(harness.state(client)?.change_count, changes_on_k2 + 1);

    // Unwatch resets cleanly to Idle and ignores subsequent mutations.
    harness.tell(client, &ClientCmd::Unwatch)?;
    settle(&mut harness);
    assert_eq!(harness.state(client)?.slot.watched.state(), &crate::WatchState::Idle);
    let changes_after_unwatch = harness.state(client)?.change_count;
    seed(&mut harness, &[BumpKey { key: 2, by: 50 }])?;
    assert_eq!(harness.state(client)?.change_count, changes_after_unwatch);

    Ok(())
}

#[test]
fn await_view_and_await_barrier_answer_once_view_deploys_and_reaches_seq() -> Result<(), Unheard> {
    // Catches `Reactors::AwaitView` failing to wake a waiter when a view deploys later, or `Reactors::AwaitBarrier`
    // answering before the barrier and active views have folded through `through`.
    use crate::mail::{AwaitBarrier, AwaitView, BarrierReached, ViewAvailable};

    let mut harness = fresh()?;
    let reactors = harness.root::<Reactors>();

    // Ask AwaitView before KEYED is deployed -> held until deploy().
    let wait_view = harness.ask(reactors, &AwaitView { view: KEYED })?;
    settle(&mut harness);
    assert!(!harness.is_answered(&wait_view), "AwaitView must hold while view is not deployed");

    let bundle = views_keyed_one();
    deploy(&mut harness, &Deployment::default().view(KEYED, &bundle))?;
    assert_eq!(harness.answer(wait_view)?, Answered::Yes(ViewAvailable::Ready));

    // AwaitView after deployment answers Ready immediately.
    let wait_again = harness.ask(reactors, &AwaitView { view: KEYED })?;
    settle(&mut harness);
    assert_eq!(harness.answer(wait_again)?, Answered::Yes(ViewAvailable::Ready));

    // AwaitBarrier for a future seq holds until the event lands and KEYED folds through it.
    let snap_ask = harness.ask(reactors, &crate::InspectReactors)?;
    settle(&mut harness);
    let Answered::Yes(snap) = harness.answer(snap_ask)? else {
        panic!("InspectReactors must answer");
    };
    let next_seq = snap.barrier_seq.next().expect("next seq");
    let wait_barrier = harness.ask(reactors, &AwaitBarrier { through: next_seq })?;
    settle(&mut harness);
    assert!(!harness.is_answered(&wait_barrier), "AwaitBarrier must hold until barrier reaches through");

    seed(&mut harness, &[BumpKey { key: 1, by: 7 }])?;
    let Answered::Yes(BarrierReached { barrier }) = harness.answer(wait_barrier)? else {
        panic!("AwaitBarrier must answer BarrierReached");
    };
    assert!(barrier >= next_seq, "barrier {barrier:?} must reach {next_seq:?}");

    Ok(())
}

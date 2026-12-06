//! Views and reactors on the native host (ADR-0065, ADR-0036): a real program holding the journal, kept in a real
//! directory, the driver, and the reactors, whose views and reactions the native executors compile and run from real
//! `.wasm` bundles, built for wasm32 by the build script, closing the loop from a domain event through a view, a
//! reaction, and a program's run back into the view.
#![allow(clippy::disallowed_methods, reason = "a test reads the bundles it runs and lays out its directory")]

use aethereal_actor::{ActorRef, Answered, Table};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_data::{Bare, Budget, Decode, Encode, Kind, KindId, KindKey, Reader, Writer, from_bytes, to_bytes};
use aethereal_guest_clerk::{Clerk, ClerkConfig, Consult, Consulted, Note, Noted, Recall, Recalled};
use aethereal_guest_reactor::{
    Bonus, BonusEcho, Doubler, Echo, Hog, Loop, Looper, Nosy, Order, Orphan, Panicker, Ping, Pong, Smuggler, Spinner,
};
use aethereal_guest_view::{
    Bump, HOARD_BYTES, Hoarding, LEDGER, Ledger, Panicking, Poke, Scale, Scaled, ScaledSum, Shattering, Spinning,
    Summarized, Summary, Total, Totalled,
};
use aethereal_mobius_journal::framing::BYTES_PER_WRITTEN;
use aethereal_mobius_journal::{
    Append, Appended, Batch, Blob, Cause, EntriesRead, Entry, GetHead, Head, HeadIs, Journal, JournalSettings,
    Journaled, ReadEntries, Ref, Seq, Symbol,
};
use aethereal_mobius_program::{Driver, DriverSettings, Requested, Transition, decode};
use aethereal_mobius_reactor::section::{reactor, view};
use aethereal_mobius_reactor::{
    DeclaredReactor, DeclaredView, DescribeReactorBundle, DescribeViewBundle, QueryView, REACTOR_SECTION_NAME, Reactor,
    ReactorAdvanced, ReactorBundleDescribed, ReactorBundleManifest, ReactorFault, ReactorFaultReason, ReactorManifest,
    ReactorName, ReactorRef, ReactorSet, ReactorSettings, Reactors, VIEW_SECTION_NAME, View, ViewBundleDescribed,
    ViewBundleManifest, ViewFault, ViewFaultReason, ViewManifest, ViewName, ViewQueried, ViewRef, ViewRunner,
};
use aethereal_substrate::Host;
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::slice;
use std::sync::Arc;
use std::{env, fs, process};

/// A directory for one test, named for it, removed when dropped: the journal is kept beneath `journal/`.
struct Dir(PathBuf);

impl Dir {
    /// An empty directory for `test`.
    fn new(test: &str) -> Self {
        let root = env::temp_dir().join(format!("aethereal-mobius-reactor-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&root);

        Self(root)
    }

    /// The journal's settings, kept here, within bounds no test reaches but the bundles fit.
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

/// The reactors' settings every test runs within, unless it bounds them tighter: memories no view or reaction here
/// outgrows but the hoarding ones, and fuel none burns but the spinning ones.
fn settings() -> ReactorSettings {
    ReactorSettings {
        view_fuel_limit: 50_000_000,
        view_memory_limit_bytes: 16 << 20,
        reactor_fuel_limit: 50_000_000,
        reactor_memory_limit_bytes: 16 << 20,
        ..ReactorSettings::default()
    }
}

/// A program holding the journal, kept in `dir`, the driver, and the reactors within `reactors`, built and started.
fn engine(dir: &Dir, reactors: ReactorSettings) -> Result<Harness<Headless>, Unheard> {
    let driver = DriverSettings { most_concurrent_runs: 2, memory_limit_bytes: 16 << 20, ..DriverSettings::default() };
    Harness::of(
        Headless::program()
            .root_with::<Journal>(dir.settings())
            .root_with::<Driver>(driver)
            .root_with::<Reactors>(reactors),
    )
}

/// The bundle the build script built at `path`, as its `.wasm` bytes.
fn bundle(path: &str) -> Vec<u8> {
    let Ok(wasm) = fs::read(path) else {
        panic!("the build script built the bundle at {path}");
    };
    wasm
}

/// The first version of the views' bundle.
fn views() -> Vec<u8> {
    bundle(env!("AETHEREAL_GUEST_VIEW"))
}

/// The second version of the views' bundle.
fn views_v2() -> Vec<u8> {
    bundle(env!("AETHEREAL_GUEST_VIEW_V2"))
}

/// The first version of the reactors' bundle.
fn reactors() -> Vec<u8> {
    bundle(env!("AETHEREAL_GUEST_REACTOR"))
}

/// The second version of the reactors' bundle.
fn reactors_v2() -> Vec<u8> {
    bundle(env!("AETHEREAL_GUEST_REACTOR_V2"))
}

/// The programs' bundle.
fn programs() -> Vec<u8> {
    bundle(env!("AETHEREAL_GUEST_PROGRAM"))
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

/// Appends `batch` at the head, retrying at the head it moved to while the reactors append beside it, and answers with
/// the position of its first entry.
fn commit(harness: &mut Harness<Headless>, batch: &Batch) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    loop {
        let expect_head = head(harness)?;
        let bytes = harness.put(to_bytes(batch)?)?;
        let asked = harness.ask(journal, &Append { expect_head, batch: bytes })?;
        let Answered::Yes(appended) = harness.answer(asked)? else {
            panic!("the journal answers every append");
        };
        match appended {
            Appended::Committed { first, .. } => return Ok(first),
            Appended::HeadMoved { .. } => {}
            refused => panic!("the journal commits the batch, not {refused:?}"),
        }
    }
}

/// A batch of the seeded events `events`.
fn seeding<K: Kind + Encode<Journaled>>(events: &[K]) -> Batch {
    let mut batch = Batch::new();
    for event in events {
        assert_eq!(batch.event(event, Cause::Seed), Ok(()));
    }
    batch
}

/// Commits the seeded events `events`, and answers with the position of the first.
fn seed<K: Kind + Encode<Journaled>>(harness: &mut Harness<Headless>, events: &[K]) -> Result<Seq, Unheard> {
    commit(harness, &seeding(events))
}

/// Commits `wasm` as a blob, beside a poke so the batch holds an event, and answers with its reference.
fn keep(harness: &mut Harness<Headless>, wasm: Vec<u8>) -> Result<Ref<Blob>, Unheard> {
    let mut batch = Batch::new();
    let blob = batch.stage(&Blob(wasm))?;
    batch.event(&Bump { by: 0 }, Cause::Seed)?;
    commit(harness, &batch)?;

    Ok(blob)
}

/// What to deploy: each view and reactor, by its name, from its bundle's bytes.
#[derive(Default)]
struct Deployment {
    views: Vec<(ViewName, Vec<u8>)>,
    reactors: Vec<(ReactorName, Vec<u8>, Option<aethereal_mobius_journal::ErasedRef>)>,
}

impl Deployment {
    /// It, with the view `name` of `wasm`.
    fn view(mut self, name: ViewName, wasm: Vec<u8>) -> Self {
        self.views.push((name, wasm));
        self
    }

    /// It, with the reactor `name` of `wasm`, with no static config.
    fn reactor(mut self, name: ReactorName, wasm: Vec<u8>) -> Self {
        self.reactors.push((name, wasm, None));
        self
    }

    /// It, with the reactor `name` of `wasm`, bound to static config `config`.
    fn reactor_configured(
        mut self,
        name: ReactorName,
        wasm: Vec<u8>,
        config: aethereal_mobius_journal::ErasedRef,
    ) -> Self {
        self.reactors.push((name, wasm, Some(config)));
        self
    }

    /// A batch staging its bundles and its set and moving the deployment's head to it, then seeding `events`.
    fn batch<K: Kind + Encode<Journaled>>(&self, events: &[K]) -> Result<Batch, Unheard> {
        let mut batch = Batch::new();
        let mut set = ReactorSet::default();
        for (name, wasm) in &self.views {
            let bundle = batch.stage(&Blob(wasm.clone()))?;
            set.views.insert(*name, ViewRef { bundle, name: *name });
        }
        for (name, wasm, config) in &self.reactors {
            let bundle = batch.stage(&Blob(wasm.clone()))?;
            set.reactors.insert(*name, ReactorRef { bundle, name: *name, config: *config });
        }
        let set = batch.stage(&set)?;
        batch.event(&Head::<ReactorSet>::new(Symbol::new("reactors/active")).move_to(set).into_event(), Cause::Seed)?;
        for event in events {
            batch.event(event, Cause::Seed)?;
        }

        Ok(batch)
    }

    /// Commits it, and answers with the position of its head's move.
    fn commit(&self, harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
        commit(harness, &self.batch::<Bump>(&[])?)
    }
}

/// Every entry of the log.
fn log(harness: &mut Harness<Headless>) -> Result<Vec<Entry>, Unheard> {
    let journal = harness.root::<Journal>();
    let mut entries: Vec<Entry> = Vec::new();
    loop {
        let since = entries.last().map_or(Seq::ZERO, |entry| entry.seq);
        let asked = harness.ask(journal, &ReadEntries { since, limit: 64 })?;
        let Answered::Yes(EntriesRead::Read { entries: page, .. }) = harness.answer(asked)? else {
            panic!("the journal reads its log");
        };
        let bytes = harness.read(&page).map(<[u8]>::to_vec).unwrap_or_default();
        let page = from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 22))?;
        if page.is_empty() {
            return Ok(entries);
        }
        entries.extend(page);
    }
}

/// The events of `K` in `entries`, each with its position and cause.
fn events<K: Kind + Decode<Journaled>>(entries: &[Entry]) -> Vec<(Seq, Cause, K)> {
    entries
        .iter()
        .filter(|entry| entry.kind_key == K::KEY)
        .filter_map(|entry| Some((entry.seq, entry.cause, decode::<K>(&entry.payload).ok()?)))
        .collect()
}

/// The events of `K` in `entries`, alone.
fn values<K: Kind + Decode<Journaled>>(entries: &[Entry]) -> Vec<K> {
    events::<K>(entries).into_iter().map(|(.., event)| event).collect()
}

/// The log, once `done` holds of it, the harness stepping the host until it does or the wait is spent.
fn logged(harness: &mut Harness<Headless>, mut done: impl FnMut(&[Entry]) -> bool) -> Result<Vec<Entry>, Unheard> {
    let mut read: Result<Vec<Entry>, Unheard> = Ok(Vec::new());
    waiting::until(BUDGET, || {
        harness.step();
        read = log(harness);

        read.as_deref().is_ok_and(&mut done)
    });

    read
}

/// What a view answered a query.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Reply<A> {
    /// Its answer, of the kind asked for.
    Answer(A),
    /// An answer of another kind: another version's.
    Other(KindKey),
    /// It refused the query.
    Refused,
    /// No view of that name is deployed.
    NotDeployed,
    /// The view's version failed, and none warms to replace it.
    Faulted,
}

/// `value`'s bare bytes: a query as it crosses into a view's module.
fn bare<T: Encode<Bare>>(value: &T) -> Vec<u8> {
    let mut out = Writer::<Bare>::new(());
    assert_eq!(value.encode(&mut out), Ok(()));
    out.into_bytes()
}

/// The `A` the bare bytes `bytes` hold.
fn from_bare<A: Decode<Bare>>(bytes: &[u8]) -> A {
    let mut budget = Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN));
    let Ok(value) = A::decode(&mut Reader::<Bare>::new(bytes, &mut budget, ())) else {
        panic!("the answer reads");
    };
    value
}

/// Where a query is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// Of the reactors' root, which forwards it.
    Root,
    /// Of the view's runner, at `/reactors/view/<name>`.
    Runner,
}

/// What the view `view` answers `query`, asked where `at` says.
fn query<Q: Encode<Bare>, A: Kind + Decode<Bare>>(
    harness: &mut Harness<Headless>,
    at: Asked,
    view: ViewName,
    query: &Q,
) -> Result<Reply<A>, Unheard> {
    let query = harness.put(bare(query))?;
    let asked = match at {
        Asked::Root => {
            let reactors = harness.root::<Reactors>();
            harness.ask(reactors, &QueryView { view, query })?
        }
        Asked::Runner => {
            let runner = runner(harness, view);
            harness.ask(runner, &QueryView { view, query })?
        }
    };
    let Answered::Yes(queried) = harness.answer(asked)? else {
        panic!("every query is answered");
    };

    Ok(reply(harness, queried))
}

/// What a view answered, `queried`, read as a [`Reply`] of `A`.
fn reply<A: Kind + Decode<Bare>>(harness: &mut Harness<Headless>, queried: ViewQueried) -> Reply<A> {
    match queried {
        ViewQueried::Answer { kind_key, kind_id, payload } if (kind_key, kind_id) == (A::KEY, KindId::of::<A>()) => {
            let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
            Reply::Answer(from_bare(&bytes))
        }
        ViewQueried::Answer { kind_key, .. } => Reply::Other(kind_key),
        ViewQueried::Fault { .. } => Reply::Refused,
        ViewQueried::NotDeployed => Reply::NotDeployed,
        ViewQueried::Faulted => Reply::Faulted,
    }
}

/// The runner of the view `name`, beneath the reactors' root.
fn runner(harness: &mut Harness<Headless>, name: ViewName) -> ActorRef<ViewRunner> {
    let path = aethereal_actor::path::<ViewRunner>(name);
    let found = Steps::engine(harness.host()).table().found(path.names(), KindId::of::<ViewRunner>());
    let Some(seated) = found else {
        panic!("the view {name} has a runner");
    };

    ActorRef::found(seated)
}

/// What the view `view` answers `asked` once it answers `expected`, the harness stepping the host until it does or
/// the wait is spent.
fn answered<Q: Encode<Bare>, A: Kind + Decode<Bare> + PartialEq>(
    harness: &mut Harness<Headless>,
    view: ViewName,
    asked: &Q,
    expected: &A,
) -> Result<Reply<A>, Unheard> {
    let mut reply = Ok(Reply::NotDeployed);
    waiting::until(BUDGET, || {
        harness.step();
        reply = query::<Q, A>(harness, Asked::Root, view, asked);

        matches!(&reply, Ok(Reply::Answer(answer)) if answer == expected)
    });

    reply
}

/// The ledger's first answer.
fn totalled(total: u64, doubled: u32) -> Reply<Totalled> {
    Reply::Answer(Totalled { total, doubled })
}

#[test]
fn a_domain_event_closes_the_loop_through_a_view_a_reaction_and_a_program_back_into_the_view() -> Result<(), Unheard> {
    // Catches any link of the loop broken on the real host: a view whose module does not fold what the journal
    // commits, a reaction that queries a view not yet folded up to its entry, a request its reactor's batch does not
    // carry to the driver, or a program's result the view does not read back from the journal; and a query answered
    // by the root that differs from the one its runner answers directly.
    let dir = Dir::new("loop");
    let mut harness = engine(&dir, settings())?;
    let programs = keep(&mut harness, programs())?;
    Deployment::default().view(LEDGER, views()).reactor(Doubler::NAME, reactors()).commit(&mut harness)?;

    let mut batch = seeding(&[Bump { by: 3 }, Bump { by: 4 }]);
    batch.event(&Order { programs }, Cause::Seed)?;
    let first = commit(&mut harness, &batch)?;
    let order = Seq::new(first.value() + 2);

    assert_eq!(answered(&mut harness, LEDGER, &Total, &Totalled { total: 7, doubled: 14 })?, totalled(7, 14));
    assert_eq!(query::<Total, Totalled>(&mut harness, Asked::Runner, LEDGER, &Total)?, totalled(7, 14));
    let entries = log(&mut harness)?;
    let requested = events::<Requested>(&entries);
    let [(request, Cause::Entry(cause), _)] = requested.as_slice() else {
        panic!("one request, caused by the order, not {requested:?}");
    };
    assert_eq!(*cause, order);
    let transitions = events::<Transition>(&entries);
    assert!(matches!(transitions.as_slice(), [(_, Cause::Entry(cause), _)] if cause == request), "{transitions:?}");
    let advanced = values::<ReactorAdvanced>(&entries);
    assert_eq!(advanced, vec![ReactorAdvanced { reactor: Doubler::NAME, through: order }]);
    assert_eq!(values::<ReactorFault>(&entries), vec![]);
    assert_eq!(values::<ViewFault>(&entries), vec![]);

    Ok(())
}

#[test]
fn a_view_upgraded_keeps_answering_from_its_first_version_until_its_second_swaps_in_whole() -> Result<(), Unheard> {
    // Catches an upgrade that stops a view answering while its second version warms, one that answers from a second
    // version folded part of the way, and one that swaps back: every answer is the whole log's, in one version, and
    // once the second answers the first never does again.
    let dir = Dir::new("swap");
    let mut harness = engine(&dir, settings())?;
    let scaled = ScaledSum::NAME;
    Deployment::default().view(scaled, views()).commit(&mut harness)?;
    seed(&mut harness, &[Bump { by: 2 }, Bump { by: 5 }])?;
    assert_eq!(answered(&mut harness, scaled, &Scale, &Scaled { total: 7 })?, Reply::Answer(Scaled { total: 7 }));

    Deployment::default().view(scaled, views_v2()).commit(&mut harness)?;
    let mut seen = Vec::new();
    waiting::until(BUDGET, || {
        harness.step();
        let reply = query::<Scale, Scaled>(&mut harness, Asked::Root, scaled, &Scale);
        let swapped = matches!(reply, Ok(Reply::Answer(Scaled { total: 70 })));
        seen.push(reply);

        swapped
    });
    let Some(swapped) = seen.iter().position(|reply| matches!(reply, Ok(Reply::Answer(Scaled { total: 70 })))) else {
        panic!("the second version swaps in, not {seen:?}");
    };
    assert!(seen[..swapped].iter().all(|reply| matches!(reply, Ok(Reply::Answer(Scaled { total: 7 })))), "{seen:?}");
    // The wait ends at the first answer from the second version: the first must not answer again after it, to the
    // root or at its runner.
    for at in [Asked::Root, Asked::Runner, Asked::Root] {
        assert_eq!(query::<Scale, Scaled>(&mut harness, at, scaled, &Scale)?, Reply::Answer(Scaled { total: 70 }));
    }

    seed(&mut harness, &[Bump { by: 1 }])?;
    assert_eq!(answered(&mut harness, scaled, &Scale, &Scaled { total: 80 })?, Reply::Answer(Scaled { total: 80 }));
    assert_eq!(values::<ViewFault>(&log(&mut harness)?), vec![]);

    Ok(())
}

#[test]
fn a_view_and_a_reactor_upgraded_together_cut_over_at_one_entry_across_a_breaking_query() -> Result<(), Unheard> {
    // Catches a reactor's second version run against the first version of the view it reads, or its first against
    // the view's second, while the view warms: the two versions ask and answer kinds the other does not read, so
    // either half-upgraded reaction fails rather than answering.
    let dir = Dir::new("cutover");
    let mut harness = engine(&dir, settings())?;
    let first = Deployment::default().view(LEDGER, views()).reactor(Echo::NAME, reactors());
    commit(&mut harness, &first.batch(&[Bump { by: 5 }])?)?;
    seed(&mut harness, &[Ping { value: 1 }])?;
    logged(&mut harness, |entries| !values::<Pong>(entries).is_empty())?;

    // The upgrade, a bump, and a ping in one batch: the ping's entry follows the move at once, as the view warms.
    let second = Deployment::default().view(LEDGER, views_v2()).reactor(Echo::NAME, reactors_v2());
    let mut batch = second.batch(&[Bump { by: 2 }])?;
    batch.event(&Ping { value: 2 }, Cause::Seed)?;
    commit(&mut harness, &batch)?;
    let summarized = Summarized { total: 7, doubled: 0, bumps: 2 };
    assert_eq!(answered(&mut harness, LEDGER, &Summary, &summarized)?, Reply::Answer(summarized));
    seed(&mut harness, &[Ping { value: 3 }])?;

    let entries = logged(&mut harness, |entries| values::<Pong>(entries).len() >= 3)?;
    let pongs = values::<Pong>(&entries);
    let [one, two, three] = pongs.as_slice() else {
        panic!("one pong for each ping, not {pongs:?}");
    };
    assert_eq!(*one, Pong { value: 1, seen: 5, version: 1 });
    assert!(matches!(two, Pong { value: 2, seen: 7, version: 1 | 2 }), "{two:?}");
    assert_eq!(*three, Pong { value: 3, seen: 7, version: 2 });
    assert_eq!(values::<ReactorFault>(&entries), vec![]);
    assert_eq!(values::<ViewFault>(&entries), vec![]);

    Ok(())
}

#[test]
fn a_restarted_engine_folds_its_views_again_and_reacts_to_nothing_twice() -> Result<(), Unheard> {
    // Catches a view whose state a restart loses without folding the log on disk again from its start, and a root that
    // reacts again after a restart to entries its reactors already committed reactions to, emitting their intents a
    // second time.
    let dir = Dir::new("restart");
    let mut harness = engine(&dir, settings())?;
    let programs = keep(&mut harness, programs())?;
    let deployment =
        Deployment::default().view(LEDGER, views()).reactor(Doubler::NAME, reactors()).reactor(Echo::NAME, reactors());
    deployment.commit(&mut harness)?;
    let mut batch = seeding(&[Bump { by: 3 }, Bump { by: 4 }]);
    batch.event(&Order { programs }, Cause::Seed)?;
    commit(&mut harness, &batch)?;
    assert_eq!(answered(&mut harness, LEDGER, &Total, &Totalled { total: 7, doubled: 14 })?, totalled(7, 14));
    let first_ping = seed(&mut harness, &[Ping { value: 1 }])?;
    let before = logged(&mut harness, |entries| !values::<Pong>(entries).is_empty())?;
    drop(harness);

    let mut harness = engine(&dir, settings())?;
    // Asked as the engine begins: the root holds it until its replay has deployed the view again, which serves once it
    // has folded the whole log on disk.
    assert_eq!(query::<Total, Totalled>(&mut harness, Asked::Root, LEDGER, &Total)?, totalled(7, 14));
    // A ping after the restart: once it is answered, the root has passed every entry before it.
    let ping = seed(&mut harness, &[Ping { value: 2 }])?;
    let after = logged(&mut harness, |entries| values::<Pong>(entries).len() >= 2)?;

    assert_eq!(after[..before.len()], before[..]);
    let added: Vec<KindKey> = after[before.len()..].iter().map(|entry| entry.kind_key).collect();
    assert_eq!(added, vec![Ping::KEY, Pong::KEY, ReactorAdvanced::KEY]);
    assert_eq!(values::<Requested>(&after).len(), 1);
    assert_eq!(values::<Transition>(&after).len(), 1);
    let echoed: Vec<Seq> = values::<ReactorAdvanced>(&after)
        .into_iter()
        .filter(|advanced| advanced.reactor == Echo::NAME)
        .map(|advanced| advanced.through)
        .collect();
    assert_eq!(echoed, vec![first_ping, ping]);
    assert_eq!(values::<Pong>(&after).iter().map(|pong| pong.value).collect::<Vec<_>>(), vec![1, 2]);
    assert_eq!(values::<ReactorFault>(&after), vec![]);

    Ok(())
}

#[test]
fn a_reactor_that_answers_itself_is_stopped_at_the_loop_iteration_limit() -> Result<(), Unheard> {
    // Catches a self-looping WASM reactor running past `most_loop_iterations` even when `most_causal_depth` is high,
    // and one stopped short of the iterations its settings allow.
    let most_loop_iterations = 3;
    let dir = Dir::new("loop-limit");
    let mut harness = engine(&dir, ReactorSettings { most_loop_iterations, most_causal_depth: 256, ..settings() })?;
    Deployment::default().reactor(Looper::NAME, reactors()).commit(&mut harness)?;
    seed(&mut harness, &[Loop { value: 0 }])?;

    let entries = logged(&mut harness, |entries| !values::<ReactorFault>(entries).is_empty())?;
    let loops = events::<Loop>(&entries);
    let values_looped: Vec<u32> = loops.iter().map(|(.., looped)| looped.value).collect();
    assert_eq!(values_looped, (0..=most_loop_iterations + 1).collect::<Vec<_>>());
    let faults = values::<ReactorFault>(&entries);
    let [fault] = faults.as_slice() else {
        panic!("one fault, not {faults:?}");
    };
    assert_eq!((fault.reactor, fault.reason), (Looper::NAME, ReactorFaultReason::LoopLimit));
    assert_eq!(Some(fault.entry), loops.last().map(|(seq, ..)| *seq));

    Ok(())
}

#[test]
fn each_way_a_view_or_a_reaction_fails_in_its_module_is_recorded_as_its_own() -> Result<(), Unheard> {
    // Catches a module's failure on the real host read as another: fuel exhaustion as a trap, a refused growth as the
    // trap its allocator makes of it, an orphan staged committed unchecked, an undeclared query answered; and one
    // failing view or reaction stopping the others reacting to the same entry.
    let dir = Dir::new("faults");
    let bounded = ReactorSettings { view_fuel_limit: 5_000_000, reactor_fuel_limit: 5_000_000, ..settings() };
    assert!(HOARD_BYTES > usize::try_from(bounded.view_memory_limit_bytes).unwrap_or(usize::MAX));
    let mut harness = engine(&dir, bounded)?;
    let mut deployment = Deployment::default();
    for name in [LEDGER, Spinning::NAME, Hoarding::NAME, Panicking::NAME] {
        deployment = deployment.view(name, views());
    }
    let forged_reactors = rewrite_reactor_manifest(&reactors(), |manifest| {
        if let Some(nosy) = manifest.reactors.iter_mut().find(|r| r.name == Nosy::NAME) {
            nosy.reads.clear();
        }
        if let Some(smuggler) = manifest.reactors.iter_mut().find(|r| r.name == Smuggler::NAME) {
            smuggler.emits.clear();
        }
    });
    for name in [Spinner::NAME, Hog::NAME, Panicker::NAME, Orphan::NAME] {
        deployment = deployment.reactor(name, reactors());
    }
    for name in [Nosy::NAME, Smuggler::NAME] {
        deployment = deployment.reactor(name, forged_reactors.clone());
    }
    deployment.commit(&mut harness)?;
    let poke = seed(&mut harness, &[Poke])?;

    let entries = logged(&mut harness, |entries| {
        values::<ReactorFault>(entries).len() >= 6 && values::<ViewFault>(entries).len() >= 3
    })?;
    let reactors: BTreeMap<ReactorName, (Seq, ReactorFaultReason)> = values::<ReactorFault>(&entries)
        .into_iter()
        .map(|fault| (fault.reactor, (fault.entry, fault.reason)))
        .collect();
    let expected = BTreeMap::from([
        (Spinner::NAME, (poke, ReactorFaultReason::OutOfFuel)),
        (Hog::NAME, (poke, ReactorFaultReason::OutOfMemory)),
        (Panicker::NAME, (poke, ReactorFaultReason::Trapped)),
        (Orphan::NAME, (poke, ReactorFaultReason::OrphanStaged)),
        (Nosy::NAME, (poke, ReactorFaultReason::UndeclaredView)),
        (Smuggler::NAME, (poke, ReactorFaultReason::UndeclaredEmission)),
    ]);
    assert_eq!(reactors, expected);
    let views: BTreeMap<ViewName, (Seq, ViewFaultReason)> =
        values::<ViewFault>(&entries).into_iter().map(|fault| (fault.view, (fault.entry, fault.reason))).collect();
    let expected = BTreeMap::from([
        (Spinning::NAME, (poke, ViewFaultReason::OutOfFuel)),
        (Hoarding::NAME, (poke, ViewFaultReason::OutOfMemory)),
        (Panicking::NAME, (poke, ViewFaultReason::Trapped)),
    ]);
    assert_eq!(views, expected);
    assert_eq!(query::<Scale, Scaled>(&mut harness, Asked::Root, Spinning::NAME, &Scale)?, Reply::Faulted);
    assert_eq!(query::<Total, Totalled>(&mut harness, Asked::Root, LEDGER, &Total)?, totalled(0, 0));

    Ok(())
}

#[test]
fn a_burst_of_queries_at_a_view_is_answered_whole_and_leaves_it_serving() -> Result<(), Unheard> {
    // Catches a runner that hands its view every query waiting in one round: past a few hundred, the round's answer is
    // more than one piece of mail may carry, comes back unread, and fails a healthy view with its queries.
    const BURST: usize = 2000;
    let dir = Dir::new("burst");
    let mut harness = engine(&dir, settings())?;
    Deployment::default().view(LEDGER, views()).commit(&mut harness)?;
    seed(&mut harness, &[Bump { by: 3 }])?;
    assert_eq!(answered(&mut harness, LEDGER, &Total, &Totalled { total: 3, doubled: 0 })?, totalled(3, 0));

    let runner = runner(&mut harness, LEDGER);
    let mut asked = Vec::with_capacity(BURST);
    for _ in 0..BURST {
        let query = harness.put(bare(&Total))?;
        asked.push(harness.ask(runner, &QueryView { view: LEDGER, query })?);
    }
    let mut replies = Vec::with_capacity(BURST);
    for answered in harness.answers(asked)? {
        let Answered::Yes(queried) = answered else {
            panic!("every query is answered");
        };
        replies.push(reply::<Totalled>(&mut harness, queried));
    }

    let answers = replies.iter().filter(|&reply| *reply == totalled(3, 0)).count();
    assert_eq!(answers, BURST, "{:?}", replies.iter().find(|&reply| *reply != totalled(3, 0)));
    assert_eq!(query::<Total, Totalled>(&mut harness, Asked::Runner, LEDGER, &Total)?, totalled(3, 0));
    assert_eq!(values::<ViewFault>(&log(&mut harness)?), vec![]);

    Ok(())
}

/// Asks the ledger's runner one query, without waiting for its answer, and answers with the largest total of `seen`
/// and of the ledger's answers that have arrived since this was last asked.
fn stream_once(harness: &mut Harness<Headless>, seen: u64) -> Result<u64, Unheard> {
    let runner = runner(harness, LEDGER);
    let query = harness.put(bare(&Total))?;
    let _unread = harness.ask(runner, &QueryView { view: LEDGER, query })?;
    let mut seen = seen;
    for arrival in harness.arrived() {
        if let Some(ViewQueried::Answer { payload, .. }) = arrival.read::<ViewQueried>()? {
            let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
            seen = seen.max(from_bare::<Totalled>(&bytes).total);
        }
    }

    Ok(seen)
}

#[test]
fn a_view_catching_up_while_a_query_comes_every_step_reaches_the_log_s_end() -> Result<(), Unheard> {
    // Catches a runner that always starts a round of the queries waiting before its next batch: with a query coming
    // during every round it never folds again, and its answers stay where it stood as the log moved on.
    const BUMPS: u64 = 200;
    let dir = Dir::new("stream");
    let mut harness = engine(&dir, ReactorSettings { view_catchup_batch_size: 4, ..settings() })?;
    Deployment::default().view(LEDGER, views()).commit(&mut harness)?;
    assert_eq!(answered(&mut harness, LEDGER, &Total, &Totalled { total: 0, doubled: 0 })?, totalled(0, 0));
    let bumps = vec![Bump { by: 1 }; usize::try_from(BUMPS).unwrap_or(usize::MAX)];
    for chunk in bumps.chunks(50) {
        seed(&mut harness, chunk)?;
    }

    let mut seen = 0;
    let mut streamed = Ok(());
    waiting::until(BUDGET, || {
        harness.step();
        match stream_once(&mut harness, seen) {
            Ok(total) => seen = total,
            Err(unheard) => streamed = Err(unheard),
        }

        let is_caught_up = seen == BUMPS;
        let is_broken = streamed.is_err();
        is_caught_up || is_broken
    });

    streamed?;
    assert_eq!(seen, BUMPS);
    assert_eq!(values::<ViewFault>(&log(&mut harness)?), vec![]);

    Ok(())
}

#[test]
fn a_view_whose_query_traps_fails_at_once_without_waiting_for_another_fold() -> Result<(), Unheard> {
    // Catches a query's trap read as the view's own refusal, which keeps an instance the trap may have half-changed
    // serving, and a failure recorded only once a later fold meets it, which a log that has stopped moving never
    // brings: nothing is committed after the deployment but the fault.
    let dir = Dir::new("query-trap");
    let mut harness = engine(&dir, settings())?;
    let moved = Deployment::default().view(Shattering::NAME, views()).commit(&mut harness)?;

    // Asked until the root has deployed the view: the first query it forwards to it traps it.
    let mut first = Ok(Reply::NotDeployed);
    waiting::until(BUDGET, || {
        harness.step();
        first = query::<Scale, Scaled>(&mut harness, Asked::Root, Shattering::NAME, &Scale);

        !matches!(first, Ok(Reply::NotDeployed))
    });
    assert_eq!(first?, Reply::Faulted);

    let entries = logged(&mut harness, |entries| !values::<ViewFault>(entries).is_empty())?;
    let faults = values::<ViewFault>(&entries);
    let [fault] = faults.as_slice() else {
        panic!("one fault, not {faults:?}");
    };
    assert_eq!((fault.view, fault.reason), (Shattering::NAME, ViewFaultReason::Trapped));
    let after: Vec<KindKey> = entries.iter().filter(|entry| entry.seq > moved).map(|entry| entry.kind_key).collect();
    assert_eq!(after, vec![ViewFault::KEY]);
    for at in [Asked::Runner, Asked::Root] {
        assert_eq!(query::<Scale, Scaled>(&mut harness, at, Shattering::NAME, &Scale)?, Reply::Faulted);
    }

    Ok(())
}

/// The views a hand-built view module declares: what lets its manifest read, so the module is refused for itself.
const VIEWS: &[&DeclaredView] = &[&DeclaredView::of::<Ledger>()];
const VIEW_ROOM: usize = view::room(VIEWS);
const VIEW_LEN: usize = view::len::<VIEW_ROOM>(VIEWS);
const VIEW_MANIFEST: [u8; VIEW_LEN] = view::bytes::<VIEW_LEN, VIEW_ROOM>(VIEWS);

/// The reactors a hand-built reactor module declares.
const REACTORS: &[&DeclaredReactor] = &[&DeclaredReactor::of::<Looper>()];
const REACTOR_ROOM: usize = reactor::room(REACTORS);
const REACTOR_LEN: usize = reactor::len::<REACTOR_ROOM>(REACTORS);
const REACTOR_MANIFEST: [u8; REACTOR_LEN] = reactor::bytes::<REACTOR_LEN, REACTOR_ROOM>(REACTORS);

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

/// A module declaring `manifest` in the section `section` that imports one function, `env::f`, and has nothing else:
/// what no view or reactor module may be.
fn importing(section: &str, manifest: &[u8]) -> Vec<u8> {
    let types = wasm_section(1, &[1, 0x60, 0, 0]);
    let imports = wasm_section(2, &[1, 3, b'e', b'n', b'v', 1, b'f', 0, 0]);
    let name = section.as_bytes();
    let custom = wasm_section(0, &[leb(name.len()), name.to_vec(), manifest.to_vec()].concat());

    [b"\0asm\x01\0\0\0".to_vec(), types, imports, custom].concat()
}

#[test]
fn a_bundle_that_is_no_module_or_imports_anything_is_invalid() -> Result<(), Unheard> {
    // Catches a bundle whose manifest does not read deployed as though it did, and a module whose manifest reads
    // linked whatever it imports, handing a view or a reaction a way out of its inbox.
    let dir = Dir::new("invalid");
    let mut harness = engine(&dir, settings())?;
    let garbage = ViewName::new("garbage");
    let deployment = Deployment::default()
        .view(garbage, b"not a module".to_vec())
        .view(LEDGER, importing(VIEW_SECTION_NAME, &VIEW_MANIFEST))
        .reactor(Looper::NAME, importing(REACTOR_SECTION_NAME, &REACTOR_MANIFEST));
    let moved = deployment.commit(&mut harness)?;
    let looped = seed(&mut harness, &[Loop { value: 0 }])?;

    let entries = logged(&mut harness, |entries| {
        !values::<ReactorFault>(entries).is_empty() && values::<ViewFault>(entries).len() >= 2
    })?;
    let views: BTreeMap<ViewName, ViewFaultReason> =
        values::<ViewFault>(&entries).into_iter().map(|fault| (fault.view, fault.reason)).collect();
    let expected =
        BTreeMap::from([(garbage, ViewFaultReason::BundleInvalid), (LEDGER, ViewFaultReason::BundleInvalid)]);
    assert_eq!(views, expected);
    let faults = values::<ReactorFault>(&entries);
    let [fault] = faults.as_slice() else {
        panic!("one reaction fails, not {faults:?}");
    };
    assert_eq!((fault.reactor, fault.entry, fault.reason), (Looper::NAME, looped, ReactorFaultReason::BundleInvalid));
    assert!(values::<Loop>(&entries).len() == 1, "the looper emits nothing");
    assert!(moved < looped);

    Ok(())
}

#[test]
fn a_bundle_is_described_from_its_section_as_its_views_or_reactors_declare() -> Result<(), Unheard> {
    // Catches a description read from anything but the compiled bundle's own section, one that loses a view's kinds or
    // a reactor's reads on their way through the journal and the root, and one bundle described as the other kind.
    let dir = Dir::new("describe");
    let mut harness = engine(&dir, settings())?;
    let views = keep(&mut harness, views())?;
    let reactors = keep(&mut harness, reactors())?;
    let root = harness.root::<Reactors>();

    let asked = harness.ask(root, &DescribeViewBundle { bundle: views })?;
    let Answered::Yes(ViewBundleDescribed::Found { manifest }) = harness.answer(asked)? else {
        panic!("the view bundle is described");
    };
    let bytes = harness.read(&manifest).map(<[u8]>::to_vec).unwrap_or_default();
    let described = from_bytes::<ViewBundleManifest>(&bytes, &mut Budget::new(1 << 20))?;
    let declared = ViewBundleManifest {
        views: vec![
            ViewManifest::of::<Ledger>(),
            ViewManifest::of::<ScaledSum>(),
            ViewManifest::of::<Spinning>(),
            ViewManifest::of::<Hoarding>(),
            ViewManifest::of::<Panicking>(),
            ViewManifest::of::<Shattering>(),
        ],
    };
    assert_eq!(described, declared);

    let asked = harness.ask(root, &DescribeReactorBundle { bundle: reactors })?;
    let Answered::Yes(ReactorBundleDescribed::Found { manifest }) = harness.answer(asked)? else {
        panic!("the reactor bundle is described");
    };
    let bytes = harness.read(&manifest).map(<[u8]>::to_vec).unwrap_or_default();
    let described = from_bytes::<ReactorBundleManifest>(&bytes, &mut Budget::new(1 << 20))?;
    let declared = ReactorBundleManifest {
        reactors: vec![
            ReactorManifest::of::<Doubler>(),
            ReactorManifest::of::<Echo>(),
            ReactorManifest::of::<BonusEcho>(),
            ReactorManifest::of::<Looper>(),
            ReactorManifest::of::<Spinner>(),
            ReactorManifest::of::<Hog>(),
            ReactorManifest::of::<Panicker>(),
            ReactorManifest::of::<Orphan>(),
            ReactorManifest::of::<Nosy>(),
            ReactorManifest::of::<Smuggler>(),
        ],
    };
    assert_eq!(described, declared);

    let asked = harness.ask(root, &DescribeReactorBundle { bundle: views })?;
    assert!(matches!(harness.answer(asked)?, Answered::Yes(ReactorBundleDescribed::Invalid { .. })));
    let asked = harness.ask(root, &DescribeViewBundle { bundle: reactors })?;
    assert!(matches!(harness.answer(asked)?, Answered::Yes(ViewBundleDescribed::Invalid { .. })));

    Ok(())
}

/// Decodes a u32 LEB128 from `bytes` starting at `*pos`, advancing `*pos`.
fn read_leb(bytes: &[u8], pos: &mut usize) -> usize {
    let mut value = 0_usize;
    let mut shift = 0_u32;
    loop {
        let byte = bytes[*pos];
        *pos += 1;
        value |= usize::from(byte & 0x7f) << shift;
        if (byte & 0x80) == 0 {
            return value;
        }
        shift += 7;
    }
}

/// Rewrites the `mobius.reactors` custom section of a compiled `.wasm` module using `mutate`, for testing runtime
/// enforcement against forged manifests.
fn rewrite_reactor_manifest(wasm: &[u8], mutate: impl FnOnce(&mut ReactorBundleManifest)) -> Vec<u8> {
    let Ok(mut manifest) = aethereal_mobius_reactor::read_reactor_manifest(wasm) else {
        panic!("reactor manifest reads");
    };
    mutate(&mut manifest);
    let Ok(encoded) = to_bytes(&manifest) else {
        panic!("forged manifest encodes");
    };

    let mut out = wasm[..8].to_vec();
    let mut pos = 8;
    while pos < wasm.len() {
        let section_start = pos;
        let id = wasm[pos];
        pos += 1;
        let size = read_leb(wasm, &mut pos);
        let payload_start = pos;
        let payload_end = payload_start + size;
        pos = payload_end;

        if id == 0 {
            let mut name_pos = payload_start;
            let name_len = read_leb(wasm, &mut name_pos);
            let name = &wasm[name_pos..name_pos + name_len];
            if name == REACTOR_SECTION_NAME.as_bytes() {
                continue;
            }
        }
        out.extend_from_slice(&wasm[section_start..payload_end]);
    }

    let name = REACTOR_SECTION_NAME.as_bytes();
    let custom = wasm_section(0, &[leb(name.len()), name.to_vec(), encoded].concat());
    out.extend_from_slice(&custom);
    out
}

#[test]
fn artifact_subscription_and_static_config_work_end_to_end_across_transition_and_memoized() -> Result<(), Unheard> {
    // Catches real WASM guest `Artifact<Doubled>` subscriptions missing `Memoized` runs, or `Reactor::Config` failing
    // to travel pre-fetched through `ReactorStart::config`.
    let dir = Dir::new("artifact-config");
    let mut harness = engine(&dir, settings())?;

    let mut prep = Batch::new();
    let prog_blob = prep.stage(&Blob(programs()))?;
    let bonus_ref = prep.stage(&Bonus { extra: 42 })?;
    let five = prep.stage(&aethereal_guest_program::Number { value: 5 })?;
    prep.event(&Bump { by: 1 }, Cause::Seed)?;
    commit(&mut harness, &prep)?;

    Deployment::default()
        .view(LEDGER, views())
        .reactor_configured(BonusEcho::NAME, reactors(), bonus_ref.erase())
        .commit(&mut harness)?;

    // First run of pure `Double(5)` produces `Transition(Doubled(10))`.
    let req = Requested::for_program::<aethereal_guest_program::Double>(prog_blob, five);
    seed(&mut harness, slice::from_ref(&req))?;
    let entries = logged(&mut harness, |entries| !values::<Pong>(entries).is_empty())?;
    assert_eq!(values::<Pong>(&entries), vec![Pong { value: 10, seen: 52, version: 1 }]);

    // Second run of pure `Double(5)` produces `Memoized(Doubled(10))` — BonusEcho must fire identically!
    seed(&mut harness, slice::from_ref(&req))?;
    let entries = logged(&mut harness, |entries| values::<Pong>(entries).len() >= 2)?;
    assert_eq!(
        values::<Pong>(&entries),
        vec![Pong { value: 10, seen: 52, version: 1 }, Pong { value: 10, seen: 52, version: 1 }]
    );
    assert_eq!(values::<ReactorFault>(&entries), vec![]);

    Ok(())
}

#[test]
fn reactor_set_plan_validates_real_wasm_bundles_commits_atomically_and_rolls_back() -> Result<(), Unheard> {
    // Catches `ReactorSetPlan` accepting torn real-WASM deployments (missing read views or unbudgeted cycles), failing
    // to extract `Request<P>` -> `Artifact<P::Result>` edges from compiled manifests, or failing to apply and roll back
    // atomically via `Head<ReactorSet>`.
    use aethereal_guest_program::Doubled;
    use aethereal_mobius_reactor::{EdgeKind, ReactorSetPlan, SetError, TopologyEdge, ViewFeedEdge, rollback_batch};

    let head = Head::<ReactorSet>::new(Symbol::new("reactors/active"));

    // 1. Missing read view & unbudgeted cycle are rejected statically before touching any journal.
    let mut broken = ReactorSetPlan::new();
    let prog_blob = broken.stage_program_bundle(programs()).unwrap_or_else(|e| panic!("program stages: {e}"));
    let view_blob = broken.stage_view_bundle(views()).unwrap_or_else(|e| panic!("view stages: {e}"));
    let reactor_blob = broken.stage_reactor_bundle(reactors()).unwrap_or_else(|e| panic!("reactor stages: {e}"));
    broken
        .reactor(Doubler::NAME, ReactorRef::of::<Doubler>(reactor_blob))
        .reactor(Looper::NAME, ReactorRef::of::<Looper>(reactor_blob));
    let Err(errors) = broken.validate() else {
        panic!("expected broken plan to fail validation");
    };
    assert!(errors.contains(&SetError::MissingReadView { reactor: Doubler::NAME, view: Ledger::NAME }));
    assert!(errors.contains(&SetError::UnbudgetedCycle { cycle: vec![Looper::NAME] }));

    // 2. Complete valid plan (programs + views + configured BonusEcho + budgeted Looper) validates cleanly.
    let mut plan = ReactorSetPlan::new();
    let _prog_blob = plan.stage_program_bundle(programs()).unwrap_or_else(|e| panic!("program stages: {e}"));
    let view_blob_v1 = plan.stage_view_bundle(views()).unwrap_or_else(|e| panic!("view stages: {e}"));
    let reactor_blob_v1 = plan.stage_reactor_bundle(reactors()).unwrap_or_else(|e| panic!("reactor stages: {e}"));
    let bonus = plan.stage_config(&Bonus { extra: 7 }).unwrap_or_else(|e| panic!("config stages: {e}"));
    plan.view(Ledger::NAME, ViewRef { bundle: view_blob_v1, name: Ledger::NAME })
        .reactor(Doubler::NAME, ReactorRef::of::<Doubler>(reactor_blob_v1))
        .reactor(BonusEcho::NAME, ReactorRef::of::<BonusEcho>(reactor_blob_v1).with_config(bonus))
        .reactor(Looper::NAME, ReactorRef::of::<Looper>(reactor_blob_v1))
        .loop_budget(Looper::NAME, 2);

    let validated = plan.validate().unwrap_or_else(|e| panic!("valid plan should pass: {e:?}"));
    assert_eq!(
        validated.topology().edges,
        vec![
            TopologyEdge { from: Doubler::NAME, to: BonusEcho::NAME, via: EdgeKind::Artifact(Doubled::KEY) },
            TopologyEdge { from: Looper::NAME, to: Looper::NAME, via: EdgeKind::Event(Loop::KEY) },
        ]
    );
    assert!(validated.topology().view_feeds.contains(&ViewFeedEdge {
        from: Doubler::NAME,
        to: Ledger::NAME,
        via: EdgeKind::Artifact(Doubled::KEY),
    }));
    assert_eq!(validated.topology().cycles, vec![vec![Looper::NAME]]);

    // 3. Apply atomically in one Batch on a real Wasmtime engine, verify execution, then upgrade & roll back.
    let dir = Dir::new("atomic-plan");
    let mut harness = engine(&dir, settings())?;
    let (commit_v1, set_v1) =
        validated.into_batch(head, Cause::Seed).unwrap_or_else(|e| panic!("commit batch builds: {e}"));
    commit(&mut harness, &commit_v1)?;

    // Verify budgeted Looper stops at 2 iterations (Loop 0..=3) while host default is 16.
    seed(&mut harness, &[Loop { value: 0 }])?;
    let entries = logged(&mut harness, |entries| !values::<ReactorFault>(entries).is_empty())?;
    let looped: Vec<u32> = events::<Loop>(&entries).into_iter().map(|(.., l)| l.value).collect();
    assert_eq!(looped, vec![0, 1, 2, 3]);

    // Deploy an empty v2 ReactorSet, then roll back atomically to v1 with `rollback_batch`.
    let empty_v2 = ReactorSetPlan::new().validate().unwrap_or_else(|e| panic!("empty set validates: {e:?}"));
    let (commit_v2, _) = empty_v2.into_batch(head, Cause::Seed).unwrap_or_else(|e| panic!("empty batch: {e}"));
    commit(&mut harness, &commit_v2)?;
    let rollback = rollback_batch(head, set_v1, Cause::Seed).unwrap_or_else(|e| panic!("rollback batch: {e}"));
    commit(&mut harness, &rollback)?;

    // After rollback to v1, Doubler + BonusEcho work end-to-end on Order -> Double -> Doubled -> Pong(10 + 7 = 17).
    let mut order_batch = Batch::new();
    order_batch.event(&Bump { by: 5 }, Cause::Seed).unwrap_or_else(|e| panic!("bump encodes: {e}"));
    order_batch.event(&Order { programs: prog_blob }, Cause::Seed).unwrap_or_else(|e| panic!("order encodes: {e}"));
    commit(&mut harness, &order_batch)?;
    let entries = logged(&mut harness, |entries| !values::<Pong>(entries).is_empty())?;
    let pongs: Vec<Pong> = values::<Pong>(&entries);
    assert!(
        pongs.iter().any(|p| p.value == 10 && p.seen == 17),
        "expected BonusEcho Pong(value=10, seen=17), got {pongs:?}"
    );

    let _ = view_blob;
    Ok(())
}

#[test]
fn view_snapshots_persist_across_engine_restarts_and_recover_from_disk_corruption() -> Result<(), Unheard> {
    // Catches broken host bootstrap of ViewSnapshotDirectory, failure to persist real-WASM Ledger snapshots to disk,
    // failure to restore cleanly across full Headless engine restarts, or failure to fall back to full replay when
    // the on-disk snapshot file is corrupted.
    let dir = Dir::new("view-snapshots-restart");
    let snap_dir = dir.0.join("view_snapshots");
    let snap_settings = || ReactorSettings {
        view_snapshot_dir: snap_dir.display().to_string(),
        view_snapshot_every_entries: 4,
        view_catchup_batch_size: 4,
        ..settings()
    };

    let ledger_wasm = views();
    let mut probe = Batch::new();
    let ledger_bundle = probe.stage(&Blob(ledger_wasm.clone()))?;
    let ledger_snap_dir = snap_dir.join(ledger_bundle.digest().to_string()).join(Ledger::NAME.as_str());

    let list_snaps = || -> Vec<PathBuf> {
        fs::read_dir(&ledger_snap_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("snap"))
            .collect()
    };

    // Boot 1: deploy Ledger + Doubler, fold bumps and a program-backed Doubled result so a snapshot is written.
    {
        let mut harness = engine(&dir, snap_settings())?;
        let programs_ref = keep(&mut harness, programs())?;
        Deployment::default()
            .view(Ledger::NAME, ledger_wasm)
            .reactor(Doubler::NAME, reactors())
            .commit(&mut harness)?;

        seed(&mut harness, &[Bump { by: 3 }, Bump { by: 7 }, Bump { by: 10 }])?;
        seed(&mut harness, &[Order { programs: programs_ref }])?;
        let _ = logged(&mut harness, |entries| entries.iter().any(|entry| entry.kind_key == Transition::KEY))?;

        let mut latest = None;
        waiting::until(BUDGET, || {
            let answer = query::<Total, Totalled>(&mut harness, Asked::Root, Ledger::NAME, &Total);
            if let Ok(Reply::Answer(totalled)) = answer {
                latest = Some(totalled);
                if totalled == (Totalled { total: 20, doubled: 40 }) && !list_snaps().is_empty() {
                    return true;
                }
            }
            false
        });
        assert_eq!(latest, Some(Totalled { total: 20, doubled: 40 }));
    }

    // Confirm an on-disk snapshot file was created for Ledger under `<snap_dir>/<bundle_digest>/ledger/*.snap`.
    let snap_files = list_snaps();
    assert_eq!(snap_files.len(), 1, "expected 1 compacted snapshot file, found {snap_files:?}");

    // Boot 2: fresh Headless engine pointing at the same journal and snapshot dir restores Ledger and folds new bumps.
    {
        let mut harness = engine(&dir, snap_settings())?;
        assert_eq!(
            query::<Total, Totalled>(&mut harness, Asked::Root, Ledger::NAME, &Total)?,
            Reply::Answer(Totalled { total: 20, doubled: 40 })
        );
        seed(&mut harness, &[Bump { by: 5 }])?;
        let mut latest = None;
        waiting::until(BUDGET, || {
            if let Ok(Reply::Answer(totalled)) =
                query::<Total, Totalled>(&mut harness, Asked::Root, Ledger::NAME, &Total)
            {
                latest = Some(totalled);
                if totalled == (Totalled { total: 25, doubled: 40 }) {
                    return true;
                }
            }
            false
        });
        assert_eq!(latest, Some(Totalled { total: 25, doubled: 40 }));
    }

    // Corrupt every snapshot file on disk; Boot 3 must fall back cleanly to full replay and return exact state.
    for path in list_snaps() {
        fs::write(&path, b"corrupt-snapshot-bytes").unwrap_or_else(|e| panic!("corrupt write: {e}"));
    }
    {
        let mut harness = engine(&dir, snap_settings())?;
        assert_eq!(
            query::<Total, Totalled>(&mut harness, Asked::Root, Ledger::NAME, &Total)?,
            Reply::Answer(Totalled { total: 25, doubled: 40 })
        );
    }

    Ok(())
}

/// A program running guests, holding the journal, kept in `dir`, and the reactors, with the clerk guest a root beside
/// them, built and started.
fn clerk(dir: &Dir) -> Result<(Harness<Headless>, ActorRef<Clerk>), Unheard> {
    let program = Headless::program()
        .with_guests(Arc::new(Runtime::default()))
        .root_with::<Journal>(dir.settings())
        .root_with::<Reactors>(settings());
    let mut harness = Harness::of(program)?;
    let engine = harness.host().engine_mut();
    let Ok(code) = engine.put_code(bundle(env!("AETHEREAL_GUEST_CLERK"))) else {
        panic!("the clerk guest is fit to run");
    };
    engine.add_root_from::<Clerk>(&code, &(), &ClerkConfig)?;
    let clerk = harness.root::<Clerk>();

    Ok((harness, clerk))
}

/// What the clerk answers a [`Recall`]: its last note, read back from the log and the journal's artifact.
fn recalled(harness: &mut Harness<Headless>, clerk: ActorRef<Clerk>) -> Result<Recalled, Unheard> {
    let asked = harness.ask(clerk, &Recall)?;
    let Answered::Yes(recalled) = harness.answer(asked)? else {
        panic!("the clerk answers every recall");
    };

    Ok(recalled)
}

/// What the clerk answers a [`Consult`]: the ledger's total, asked of the reactors.
fn consult(harness: &mut Harness<Headless>, clerk: ActorRef<Clerk>) -> Result<Consulted, Unheard> {
    let asked = harness.ask(clerk, &Consult)?;
    let Answered::Yes(consulted) = harness.answer(asked)? else {
        panic!("the clerk answers every consult");
    };

    Ok(consulted)
}

/// What the clerk answers a [`Consult`] once the ledger it asks answers `expected`, the harness stepping the host until
/// it does or the wait is spent: the view folds what the journal commits on its own runner.
fn consulted(
    harness: &mut Harness<Headless>,
    clerk: ActorRef<Clerk>,
    expected: Totalled,
) -> Result<Consulted, Unheard> {
    let mut consulted = Ok(Consulted::Unanswered);
    waiting::until(BUDGET, || {
        harness.step();
        consulted = consult(harness, clerk);

        consulted == Ok(Consulted::Answer(expected))
    });

    consulted
}

/// The clerk's note of `by` committed, as it answers once the journal has told it the log reached the append.
fn noted(harness: &mut Harness<Headless>, clerk: ActorRef<Clerk>, by: u32) -> Result<(Seq, Seq), Unheard> {
    let asked = harness.ask(clerk, &Note { by })?;
    let Answered::Yes(noted) = harness.answer(asked)? else {
        panic!("the clerk answers every note");
    };
    let Noted::Committed { first, head, heard } = noted else {
        panic!("the journal commits the clerk's note, not {noted:?}");
    };
    assert_eq!(first.next(), Some(head), "the note's head move and its bump are two entries");
    assert!(heard >= head, "the clerk is told the log reached its append before it answers");

    Ok((first, head))
}

#[test]
fn a_wasm_guest_that_depends_on_the_journal_and_the_reactors_appends_hears_reads_and_queries_by_mail()
-> Result<(), Unheard> {
    // Catches the journal's or the reactors' mail failing a guest built for wasm32 with their crates: a request or an
    // answer that does not cross the guest's boundary, a blob the guest stages that its append cannot cite, a listener
    // the journal does not tell of the guest's own append, a page of the log or an artifact that does not read back in
    // the guest, or a view's answer that does not reach a guest through the reactors' root.
    let dir = Dir::new("clerk");
    let (mut harness, clerk) = clerk(&dir)?;
    Deployment::default().view(LEDGER, views()).commit(&mut harness)?;

    let (first, _) = noted(&mut harness, clerk, 5)?;
    assert_eq!(recalled(&mut harness, clerk)?, Recalled::Note { by: 5 });
    assert_eq!(
        consulted(&mut harness, clerk, Totalled { total: 5, doubled: 0 })?,
        Consulted::Answer(Totalled { total: 5, doubled: 0 })
    );

    let (second, _) = noted(&mut harness, clerk, 2)?;
    assert!(second > first);
    assert_eq!(recalled(&mut harness, clerk)?, Recalled::Note { by: 2 });
    assert_eq!(
        consulted(&mut harness, clerk, Totalled { total: 7, doubled: 0 })?,
        Consulted::Answer(Totalled { total: 7, doubled: 0 })
    );
    assert_eq!(values::<Bump>(&log(&mut harness)?), [Bump { by: 5 }, Bump { by: 2 }]);

    Ok(())
}

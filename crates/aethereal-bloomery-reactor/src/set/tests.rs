use super::*;
use crate::samples::{Echo, Note, Notes, Posted, Tally, Totaled, Totals};
use crate::{Artifact, Event, MovesHead, Queries, Reactor, ReactorEnv, Request, Requests, View, ViewEnv};
use aethereal_bloomery_journal::{Entry, KindSchema, Symbol};
use aethereal_bloomery_program::{Env, FaultError, Mode, Program, ProgramManifest, Pure};
use aethereal_data::{Kind, Migrate, Plain, Str};
use alloc::vec;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "test.set.order")]
struct Order;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.set.built")]
struct Built;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "test.set.done")]
struct Done;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.set.cfg")]
struct MyCfg {
    scale: u32,
}

#[derive(Default)]
struct BuildProg;

impl Program for BuildProg {
    const NAME: ProgramName = ProgramName::new("build");
    type Mode = Pure;
    type Input = Order;
    type Result = Built;

    async fn run(&self, _: &Order, _: &mut Env) -> Result<Built, FaultError> {
        Ok(Built)
    }
}

#[derive(Default)]
struct BuildView;

impl View for BuildView {
    const NAME: ViewName = ViewName::new("builds");
    type Subscribes = (Artifact<Built>,);
    type Query = Totals;
    type Answer = Totaled;

    async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
        Ok(())
    }

    fn query(&self, _: &Totals) -> Result<Totaled, FaultError> {
        Ok(Totaled { total: 0, posts: 0 })
    }
}

#[derive(Default)]
struct Planner;

impl Reactor for Planner {
    const NAME: ReactorName = ReactorName::new("planner");
    type Subscribes = (Event<Order>,);
    type Reads = (Tally,);
    type Emits = (Request<BuildProg>,);
    type Config = ();

    async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        let _ = env.query::<Tally>(&Totals).await?;
        let input = env.stage(&Order)?;
        let blob = env.stage(&Blob(vec![0]))?;
        Ok(env.request::<BuildProg>(blob, input)?)
    }
}

#[derive(Default)]
struct Finisher;

impl Reactor for Finisher {
    const NAME: ReactorName = ReactorName::new("finisher");
    type Subscribes = (Artifact<Built>,);
    type Reads = (BuildView,);
    type Emits = (Event<Done>, MovesHead<Done>);
    type Config = MyCfg;

    async fn react(
        &self,
        _: &Entry,
        env: &mut ReactorEnv<Self::Reads, Self::Emits, Self::Config>,
    ) -> Result<(), FaultError> {
        let _ = env.config().scale;
        let _ = env.query::<BuildView>(&Totals).await?;
        Ok(env.emit(&Done)?)
    }
}

#[derive(Default)]
struct SelfLoop;

impl Reactor for SelfLoop {
    const NAME: ReactorName = ReactorName::new("self-loop");
    type Subscribes = (Event<Order>,);
    type Reads = ();
    type Emits = (Event<Order>,);
    type Config = ();

    async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        Ok(env.emit(&Order)?)
    }
}

#[derive(Default)]
struct CycleA;

impl Reactor for CycleA {
    const NAME: ReactorName = ReactorName::new("cycle-a");
    type Subscribes = (Event<Order>,);
    type Reads = ();
    type Emits = (Event<Done>,);
    type Config = ();

    async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        Ok(env.emit(&Done)?)
    }
}

#[derive(Default)]
struct CycleB;

impl Reactor for CycleB {
    const NAME: ReactorName = ReactorName::new("cycle-b");
    type Subscribes = (Event<Done>,);
    type Reads = ();
    type Emits = (Event<Order>,);
    type Config = ();

    async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        Ok(env.emit(&Order)?)
    }
}

fn blob_ref(tag: &[u8]) -> Ref<Blob> {
    let mut batch = Batch::new();
    batch.stage(&Blob(tag.to_vec())).unwrap_or_else(|_| panic!("blob stages"))
}

fn cfg_ref<K: Kind + Encode<Journaled>>(value: &K) -> Ref<K> {
    let mut batch = Batch::new();
    batch.stage(value).unwrap_or_else(|_| panic!("config stages"))
}

fn valid_fixture() -> (ReactorSet, ResolvedSet) {
    let v_bundle = blob_ref(b"views");
    let r_bundle = blob_ref(b"reactors");
    let p_bundle = blob_ref(b"programs");
    let cfg = cfg_ref(&MyCfg { scale: 2 });

    let mut set = ReactorSet::default();
    set.views.insert(Tally::NAME, ViewRef { bundle: v_bundle, name: Tally::NAME });
    set.views.insert(BuildView::NAME, ViewRef { bundle: v_bundle, name: BuildView::NAME });
    set.reactors.insert(Planner::NAME, ReactorRef::of::<Planner>(r_bundle));
    set.reactors.insert(Finisher::NAME, ReactorRef::of::<Finisher>(r_bundle).with_config(cfg));

    let mut resolved = ResolvedSet::default();
    resolved.view_bundles.insert(
        v_bundle.digest(),
        ViewBundleManifest { views: vec![ViewManifest::of::<Tally>(), ViewManifest::of::<BuildView>()] },
    );
    resolved.reactor_bundles.insert(
        r_bundle.digest(),
        ReactorBundleManifest {
            reactors: vec![
                ReactorManifest::of::<Planner>(),
                ReactorManifest::of::<Finisher>(),
                ReactorManifest::of::<Echo>(),
                ReactorManifest::of::<SelfLoop>(),
                ReactorManifest::of::<CycleA>(),
                ReactorManifest::of::<CycleB>(),
            ],
        },
    );
    resolved
        .program_bundles
        .insert(p_bundle.digest(), ProgramBundleManifest { programs: vec![ProgramManifest::of::<BuildProg>()] });
    resolved.insert_config(cfg.erase());

    (set, resolved)
}

#[test]
fn valid_set_returns_artifact_and_view_topology() {
    // Catches missing artifact edges (`Request<P>` -> `Artifact<P::Result>`), missing view read/feed edges, or false
    // cycles on an acyclic multi-stage deployment.
    let (set, resolved) = valid_fixture();
    let topology = validate_reactor_set(&set, &resolved).unwrap_or_else(|err| panic!("expected valid set: {err:?}"));

    assert_eq!(
        topology.edges,
        vec![TopologyEdge { from: Planner::NAME, to: Finisher::NAME, via: EdgeKind::Artifact(Built::KEY) }]
    );
    assert_eq!(topology.reads, vec![(Finisher::NAME, BuildView::NAME), (Planner::NAME, Tally::NAME)]);
    assert_eq!(
        topology.view_feeds,
        vec![ViewFeedEdge { from: Planner::NAME, to: BuildView::NAME, via: EdgeKind::Artifact(Built::KEY) }]
    );
    assert!(topology.cycles.is_empty());
}

#[test]
fn torn_reads_configs_and_program_contracts_are_rejected_statically() {
    // Catches deploying a ReactorSet with a missing read view, wrong/missing/unexpected static config, or a torn
    // program contract upgrade where input/result kinds no longer match the requesting reactor.
    let (mut set, resolved) = valid_fixture();
    set.views.remove(&Tally::NAME);
    let Err(errors) = validate_reactor_set(&set, &resolved) else {
        panic!("expected validation errors");
    };
    assert!(errors.contains(&SetError::MissingReadView { reactor: Planner::NAME, view: Tally::NAME }));

    // Missing static config
    let (mut set, resolved) = valid_fixture();
    if let Some(finisher) = set.reactors.get_mut(&Finisher::NAME) {
        finisher.config = None;
    }
    let Err(errors) = validate_reactor_set(&set, &resolved) else {
        panic!("expected validation errors");
    };
    assert!(errors.contains(&SetError::ConfigMissing { reactor: Finisher::NAME, expected: MyCfg::NAME }));

    // Unexpected static config on unconfigured reactor
    let (mut set, resolved) = valid_fixture();
    let extra = cfg_ref(&MyCfg { scale: 9 });
    if let Some(planner) = set.reactors.get_mut(&Planner::NAME) {
        planner.config = Some(extra.erase());
    }
    let Err(errors) = validate_reactor_set(&set, &resolved) else {
        panic!("expected validation errors");
    };
    assert!(errors.contains(&SetError::UnexpectedConfig { reactor: Planner::NAME, bound: extra.erase() }));

    // Wrong config kind
    let (mut set, mut resolved) = valid_fixture();
    let wrong = cfg_ref(&Note { text: 1 });
    resolved.insert_config(wrong.erase());
    if let Some(finisher) = set.reactors.get_mut(&Finisher::NAME) {
        finisher.config = Some(wrong.erase());
    }
    let Err(errors) = validate_reactor_set(&set, &resolved) else {
        panic!("expected validation errors");
    };
    assert!(
        errors.iter().any(|e| matches!(e, SetError::ConfigKindMismatch { reactor, .. } if *reactor == Finisher::NAME))
    );

    // Torn program contract: BuildProg now returns `Done` instead of `Built`
    let (set, mut resolved) = valid_fixture();
    for bundle in resolved.program_bundles.values_mut() {
        bundle.programs = vec![ProgramManifest {
            name: BuildProg::NAME,
            doc: Str::empty(),
            mode: Mode::Pure,
            input: KindSchema::of::<Order>(),
            result: KindSchema::of::<Done>(),
            effects: Vec::new(),
        }];
    }
    let Err(errors) = validate_reactor_set(&set, &resolved) else {
        panic!("expected validation errors");
    };
    assert_eq!(
        errors,
        vec![SetError::ProgramContractMismatch {
            reactor: Planner::NAME,
            program: BuildProg::NAME,
            declared_input: Order::KEY,
            declared_result: Built::KEY,
        }]
    );

    // Keep unused imports exercised cleanly
    let _ = (
        Posted { notes: cfg_ref(&Notes { notes: Vec::new() }) },
        Head::<ReactorSet>::new(Symbol::new("reactors/active")),
    );
}

#[test]
fn self_and_mutual_cycles_require_explicit_non_zero_loop_budgets() {
    // Catches accidental self-loops or mutual cycles passing static validation without an explicit loop budget, and
    // checks that budgeted cycles pass while zero or dangling budgets are refused.
    let (base_set, resolved) = valid_fixture();
    let r_bundle = base_set.reactors[&Planner::NAME].bundle;

    // Self-loop unbudgeted -> rejected
    let mut set = ReactorSet::default();
    set.reactors.insert(SelfLoop::NAME, ReactorRef::of::<SelfLoop>(r_bundle));
    let Err(errors) = validate_reactor_set(&set, &resolved) else {
        panic!("expected validation errors");
    };
    assert_eq!(errors, vec![SetError::UnbudgetedCycle { cycle: vec![SelfLoop::NAME] }]);

    // Zero budget -> rejected (both ZeroLoopBudget and UnbudgetedCycle)
    set.loop_budgets.insert(SelfLoop::NAME, 0);
    let Err(errors) = validate_reactor_set(&set, &resolved) else {
        panic!("expected validation errors");
    };
    assert!(errors.contains(&SetError::ZeroLoopBudget { reactor: SelfLoop::NAME }));

    // Positive budget -> accepted with cycle reported in Topology
    set.loop_budgets.insert(SelfLoop::NAME, 4);
    let topology = validate_reactor_set(&set, &resolved).unwrap_or_else(|e| panic!("budgeted loop passes: {e:?}"));
    assert_eq!(topology.cycles, vec![vec![SelfLoop::NAME]]);

    // Mutual cycle A <-> B unbudgeted -> rejected
    let mut mutual = ReactorSet::default();
    mutual.reactors.insert(CycleA::NAME, ReactorRef::of::<CycleA>(r_bundle));
    mutual.reactors.insert(CycleB::NAME, ReactorRef::of::<CycleB>(r_bundle));
    let Err(errors) = validate_reactor_set(&mutual, &resolved) else {
        panic!("expected validation errors");
    };
    assert_eq!(errors, vec![SetError::UnbudgetedCycle { cycle: vec![CycleA::NAME, CycleB::NAME] }]);

    // Mutual cycle budgeted on CycleA -> accepted
    mutual.loop_budgets.insert(CycleA::NAME, 3);
    let topology = validate_reactor_set(&mutual, &resolved).unwrap_or_else(|e| panic!("budgeted mutual passes: {e:?}"));
    assert_eq!(topology.cycles, vec![vec![CycleA::NAME, CycleB::NAME]]);

    // Dangling budget for non-deployed reactor -> rejected
    mutual.loop_budgets.insert(Planner::NAME, 2);
    let Err(errors) = validate_reactor_set(&mutual, &resolved) else {
        panic!("expected validation errors");
    };
    assert_eq!(errors, vec![SetError::UnknownBudgetedReactor { reactor: Planner::NAME }]);
}

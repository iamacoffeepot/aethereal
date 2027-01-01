//! End-to-end real-Wasmtime tests for Bloomery's ADR-0077 CPU capability providers (`BloomeryTreeOverlay`,
//! `BloomeryJournalOverlay` over `OverlayVault`, capability gate, and fair scheduling).

use super::{
    BLOOMERY_JOURNAL_OVERLAY_KIND, BLOOMERY_TREE_OVERLAY_KIND, JournalOverlayMode, TreeOverlayParams,
    bloomery_child_journal_settings, bloomery_cpu_environment_host,
};
use aethereal_actor::{ActorRef, Answered, Fault, Guests, Table, Turn, actor, path};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{Batch, Blob, Cause, Decision, Ref, Seq, Vault};
use aethereal_bloomery_tree::{Name, Node, Tree};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{ActorPath, Bound, FilePath, Kind, KindName, Plain, Str, text, to_bytes};
use aethereal_environments::{
    CapabilityList, ClockMode, EnvironmentHost, EnvironmentOutcome, EnvironmentResult, EnvironmentSpec, Environments,
    EnvironmentsConfig, FilesAccess, ListCapabilities, MissingCapabilityPolicy, ModuleSource, OverlayPersistence,
    RawCapabilitySpec, RawEnvironmentOutcome, RawEnvironmentSpec, RawFilesCapability, RawModuleSource, RawOverlayDiff,
    RawSeededFile, RunEnvironment, StepBudget, StoppedClock,
};
use aethereal_guest_env_scenario::{
    BloomeryTreeAndJournalScenario, ChildNote, IdleScenario, QuickFailScenario, QuickPassScenario,
    ReadOnlyTreeScenario, SpinScenario,
};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, InlineBlocking, Unbuilt};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Compiled Bloomery scenario WASM guest module.
const ENV_SCENARIO_WASM: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ENV_SCENARIO"));

fn shared_guests() -> Arc<dyn Guests> {
    Arc::new(Runtime::default())
}

/// Seeds a parent in-memory `Vault` with a `Tree` holding `fixture/entry.rs` and one parent journal event at `Seq(1)`.
fn seed_parent_vault() -> (Arc<Memory>, Ref<Tree>) {
    let parent = Arc::new(Memory::default());
    let mut batch = Batch::new();
    let main_blob = batch.stage(&Blob(b"fn main() {}\n".to_vec())).expect("stage main.rs blob");
    let src_tree = Tree::new(BTreeMap::from([(Name::parse("entry.rs").expect("valid name"), Node::File(main_blob))]));
    let src_ref = batch.stage(&src_tree).expect("stage src tree");
    let root_tree =
        Tree::new(BTreeMap::from([(Name::parse("fixture").expect("valid name"), Node::Directory(src_ref))]));
    let root_ref = batch.stage(&root_tree).expect("stage root tree");
    batch.event(&ChildNote { label: text!("parent-seed") }, Cause::Seed).expect("stage parent event");

    let (artifacts, events, schemas) = batch.into_parts();
    let decision = pollster::block_on(parent.append(Seq::ZERO, 1_000, events, artifacts, schemas)).expect("append");
    assert_eq!(decision, Decision::Committed { first: Seq::new(1), head: Seq::new(1) });

    (parent, root_ref)
}

fn bloomery_host(parent: Arc<dyn Vault>) -> EnvironmentHost {
    bloomery_cpu_environment_host(shared_guests(), Arc::new(StoppedClock), parent, bloomery_child_journal_settings())
}

#[test]
fn tree_overlay_and_snapshot_journal_run_isolated_and_return_diff_without_mutating_parent() {
    // Catches broken `BloomeryTreeOverlay` tree walking, broken `OverlayVault` snapshot sequence numbering,
    // missing overlay diff capture, or child writes leaking back into the parent `Vault`.
    let (parent, root_tree) = seed_parent_vault();
    let host = bloomery_host(Arc::clone(&parent) as Arc<dyn Vault>);

    let tree_params = to_bytes(&TreeOverlayParams { tree: root_tree }).expect("encode tree params");
    let journal_cfg = to_bytes(&JournalOverlayMode::ParentSnapshotOverlay).expect("encode journal mode");

    let spec = RawEnvironmentSpec::new(BloomeryTreeAndJournalScenario::NAME)
        .with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()))
        .with_capability(RawCapabilitySpec::Files(RawFilesCapability::HostMount {
            kind: BLOOMERY_TREE_OVERLAY_KIND,
            params: tree_params,
            access: FilesAccess::WritableOverlay,
        }))
        .with_capability(RawCapabilitySpec::Custom { kind: BLOOMERY_JOURNAL_OVERLAY_KIND, config: journal_cfg })
        .with_persistence(OverlayPersistence::ReturnDiff);

    match host.run_sync(&spec) {
        RawEnvironmentOutcome::Passed { summary, diff, .. } => {
            assert_eq!(summary, text!("tree+journal ok at seq 2"));
            assert_eq!(
                diff,
                RawOverlayDiff {
                    written: vec![RawSeededFile {
                        path: FilePath::parse("fixture/entry.rs").expect("valid path"),
                        bytes: b"fn main() { println!(\"sandbox\"); }\n".to_vec(),
                    }],
                    removed: Vec::new(),
                }
            );
        }
        other => panic!("expected Passed with diff and child seq 2, got {other:?}"),
    }

    // Parent vault must remain untouched at head Seq(1).
    let parent_head = pollster::block_on(parent.open()).expect("open parent");
    assert_eq!(parent_head, Seq::new(1));
}

#[test]
fn empty_memory_journal_starts_at_seq_zero_and_read_only_tree_blocks_writes() {
    // Catches `JournalOverlayMode::EmptyMemory` inheriting parent entries or `FilesAccess::ReadOnly` allowing writes.
    let (parent, root_tree) = seed_parent_vault();
    let host = bloomery_host(Arc::clone(&parent) as Arc<dyn Vault>);
    let tree_params = to_bytes(&TreeOverlayParams { tree: root_tree }).expect("encode tree params");
    let empty_journal_cfg = to_bytes(&JournalOverlayMode::EmptyMemory).expect("encode empty mode");

    let empty_spec = RawEnvironmentSpec::new(BloomeryTreeAndJournalScenario::NAME)
        .with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()))
        .with_capability(RawCapabilitySpec::Files(RawFilesCapability::HostMount {
            kind: BLOOMERY_TREE_OVERLAY_KIND,
            params: tree_params.clone(),
            access: FilesAccess::WritableOverlay,
        }))
        .with_capability(RawCapabilitySpec::Custom { kind: BLOOMERY_JOURNAL_OVERLAY_KIND, config: empty_journal_cfg });
    assert!(
        matches!(host.run_sync(&empty_spec), RawEnvironmentOutcome::Passed { ref summary, .. } if summary.as_str() == "tree+journal ok at seq 1"),
        "EmptyMemory child journal should start at Seq(0) and commit child event at Seq(1)"
    );

    let ro_spec = RawEnvironmentSpec::new(ReadOnlyTreeScenario::NAME)
        .with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()))
        .with_capability(RawCapabilitySpec::Files(RawFilesCapability::HostMount {
            kind: BLOOMERY_TREE_OVERLAY_KIND,
            params: tree_params,
            access: FilesAccess::ReadOnly,
        }));
    assert!(
        matches!(host.run_sync(&ro_spec), RawEnvironmentOutcome::Passed { ref summary, .. } if summary.as_str() == "tree read-only enforced")
    );
}

#[test]
fn bloomery_host_enforces_fail_budget_stall_duplicate_and_missing_capability_gates() {
    // Catches regressions in failure verdicts, step budget, stall detection, duplicate checks, or missing policies.
    let (parent, _) = seed_parent_vault();
    let host = bloomery_host(parent);
    let base =
        |kind: KindName| RawEnvironmentSpec::new(kind).with_module(RawModuleSource::Inline(ENV_SCENARIO_WASM.to_vec()));

    assert!(matches!(
        host.run_sync(&base(QuickFailScenario::NAME)),
        RawEnvironmentOutcome::Failed { ref reason, .. } if reason.as_str() == "bloomery failure"
    ));

    let spin = base(SpinScenario::NAME).with_clock(ClockMode::Stepped(StepBudget::Max(16)));
    assert_eq!(host.run_sync(&spin), RawEnvironmentOutcome::StepBudgetExceeded { steps_run: 16 });

    assert!(matches!(host.run_sync(&base(IdleScenario::NAME)), RawEnvironmentOutcome::Stalled { .. }));

    let dup = base(QuickPassScenario::NAME)
        .with_capability(RawCapabilitySpec::Custom { kind: BLOOMERY_JOURNAL_OVERLAY_KIND, config: Vec::new() })
        .with_capability(RawCapabilitySpec::Custom { kind: BLOOMERY_JOURNAL_OVERLAY_KIND, config: Vec::new() });
    assert_eq!(
        host.run_sync(&dup),
        RawEnvironmentOutcome::DuplicateCapability { kind: Str::copy_str(BLOOMERY_JOURNAL_OVERLAY_KIND.as_str()) }
    );

    let missing_fail = base(QuickPassScenario::NAME)
        .with_capability(RawCapabilitySpec::Custom {
            kind: KindName::new("bloomery.env.unregistered"),
            config: Vec::new(),
        })
        .with_missing_capability(MissingCapabilityPolicy::Fail);
    assert!(matches!(host.run_sync(&missing_fail), RawEnvironmentOutcome::Failed { steps_run: 0, .. }));

    let missing_skip = base(QuickPassScenario::NAME)
        .with_capability(RawCapabilitySpec::Custom {
            kind: KindName::new("bloomery.env.unregistered"),
            config: Vec::new(),
        })
        .with_missing_capability(MissingCapabilityPolicy::Skip);
    assert!(matches!(host.run_sync(&missing_skip), RawEnvironmentOutcome::Skipped { .. }));
}

#[derive(Debug, Default, Plain)]
#[kind(name = "bloomery.env.test.fair_caller")]
struct FairCaller {
    tags: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.fair_caller_config")]
struct FairCallerConfig;

#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.env.test.fair_submit")]
struct FairSubmit {
    tag: u64,
    spec: EnvironmentSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.fair_read")]
struct FairRead;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.fair_tags")]
struct FairTags(Vec<u64>);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.env.test.fair_ctx")]
struct FairCtx(u64);

#[actor(key = u64, depends(Environments))]
impl FairCaller {
    fn begin(_: FairCallerConfig) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn submit(&mut self, msg: FairSubmit, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Environments>(())).ask(&RunEnvironment { spec: msg.spec }, &FairCtx(msg.tag))?;

        Ok(())
    }

    #[request]
    fn read(&mut self, _: FairRead) -> Result<FairTags, Fault> {
        Ok(FairTags(self.tags.clone()))
    }

    #[answer]
    fn completed(
        &mut self,
        (answered, FairCtx(tag)): (Answered<EnvironmentResult>, FairCtx),
        _: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(EnvironmentResult { outcome: EnvironmentOutcome::Passed { .. }, .. }) = answered {
            self.tags.push(tag);
        }

        Ok(())
    }
}

desk!(
    struct BloomeryEnvDesk(());
);

impl Bootstrap<BloomeryEnvDesk> for Environments {
    const SECTION: &'static str = "bloomery_environments";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, BloomeryEnvDesk, Self>) -> Result<(), Unbuilt> {
        let (parent, _) = seed_parent_vault();
        let host = bloomery_host(parent);
        let given = cx.hand(host);
        cx.begin(&(), EnvironmentsConfig { host: given, max_concurrent_cpu: 2 })?;

        Ok(())
    }
}

#[test]
fn bloomery_environments_root_lists_bloomery_providers_and_serves_concurrent_callers() -> Result<(), Unheard> {
    // Catches missing Bloomery provider registration in `ListCapabilities` or broken concurrent caller dispatch.
    let program = BloomeryEnvDesk::program().with_cycle::<()>().root::<Environments>();
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    let envs = harness.root::<Environments>();
    let asked = harness.ask(envs, &ListCapabilities)?;
    let Answered::Yes(CapabilityList { capabilities }) = harness.answer(asked)? else {
        panic!("ListCapabilities should answer");
    };
    assert!(capabilities.contains(&Str::copy_str(BLOOMERY_TREE_OVERLAY_KIND.as_str())));
    assert!(capabilities.contains(&Str::copy_str(BLOOMERY_JOURNAL_OVERLAY_KIND.as_str())));

    Steps::engine(harness.host()).add_root::<FairCaller>(&1, FairCallerConfig).expect("add caller 1");
    Steps::engine(harness.host()).add_root::<FairCaller>(&2, FairCallerConfig).expect("add caller 2");
    let table = Steps::engine(harness.host()).table();
    let c1 = ActorRef::<FairCaller>::found(
        Table::resolve(table, &ActorPath::new("bloomery.env.test.fair_caller:1")).expect("caller 1"),
    );
    let c2 = ActorRef::<FairCaller>::found(
        Table::resolve(table, &ActorPath::new("bloomery.env.test.fair_caller:2")).expect("caller 2"),
    );

    let wasm = harness.put(ENV_SCENARIO_WASM.to_vec())?;
    let spec = EnvironmentSpec::new(QuickPassScenario::NAME).with_module(ModuleSource::Inline(wasm));
    harness.tell(c1, &FairSubmit { tag: 1, spec: spec.clone() })?;
    harness.tell(c1, &FairSubmit { tag: 2, spec: spec.clone() })?;
    harness.tell(c2, &FairSubmit { tag: 10, spec: spec.clone() })?;
    harness.tell(c2, &FairSubmit { tag: 20, spec })?;
    harness.settle_blocking();

    let a1 = harness.ask(c1, &FairRead)?;
    let Answered::Yes(FairTags(mut t1)) = harness.answer(a1)? else {
        panic!("caller 1 should answer");
    };
    let a2 = harness.ask(c2, &FairRead)?;
    let Answered::Yes(FairTags(mut t2)) = harness.answer(a2)? else {
        panic!("caller 2 should answer");
    };
    t1.sort_unstable();
    t2.sort_unstable();
    assert_eq!(t1, vec![1, 2]);
    assert_eq!(t2, vec![10, 20]);

    Ok(())
}

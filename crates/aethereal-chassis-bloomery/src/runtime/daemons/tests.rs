//! Focused unit and live-engine integration tests for [`StudioDaemons`] and [`DaemonsProjection`].

use super::StudioDaemons;
use aethereal_actor::{Beginning, Fault, Turn, actor, path};
use aethereal_bloomery_ops::{
    DaemonAction, DaemonControlPhase, DaemonNotice, DaemonsAvailability, DaemonsProjection, DaemonsSnapshot,
    ListSyncNeeded, SubscribeStudioDaemons, UnsubscribeStudioDaemons,
};
use aethereal_chassis_headless::Headless;
use aethereal_daemons::{
    CodeStatus, DaemonEntry, DaemonEvent, DaemonId, DaemonState, Daemons, DependencyRestart, HolderSummary,
    RestartPolicy, RestartRefused, RestartResult, StartRefused, StopMode, StopRefused, StopResult,
};
use aethereal_data::{ActorId, ActorPath, Digest, KeyName, KindName, Plain, Str};
use aethereal_files::Files;
use aethereal_library::Library;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::Tools;

fn sample_entry(
    kind: &'static str,
    key: Option<&'static str>,
    path: &'static str,
    state: DaemonState,
    code_status: CodeStatus,
) -> DaemonEntry {
    let kind_name = KindName::new(kind);
    let key_name = key.map(KeyName::new);
    let path = ActorPath::new(path);
    DaemonEntry {
        kind: kind_name,
        key: key_name,
        path,
        state,
        generation: 1,
        crashes: 0,
        restart: RestartPolicy::Permanent,
        on_dependency_restart: DependencyRestart::OneForOne,
        dependencies: Vec::new(),
        code_status,
        holders: Vec::new(),
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.daemons_observer_config")]
struct DaemonsObserverConfig;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.test.daemons_observer_cmd")]
enum ObserverCmd {
    Subscribe,
    Unsubscribe,
    Action(DaemonAction),
}

#[derive(Debug, Default, Plain)]
#[kind(name = "bloomery.test.daemons_observer")]
struct DaemonsObserver {
    snapshots: Vec<DaemonsSnapshot>,
}

#[actor(depends(StudioDaemons))]
impl DaemonsObserver {
    fn begin(_: DaemonsObserverConfig, _turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn on_cmd(&mut self, cmd: ObserverCmd, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match cmd {
            ObserverCmd::Subscribe => {
                turn.to(path::<StudioDaemons>(())).send(&SubscribeStudioDaemons)?;
            }
            ObserverCmd::Unsubscribe => {
                turn.to(path::<StudioDaemons>(())).send(&UnsubscribeStudioDaemons)?;
            }
            ObserverCmd::Action(action) => {
                turn.to(path::<StudioDaemons>(())).send(&action)?;
            }
        }

        Ok(())
    }

    #[tell]
    fn on_snapshot(&mut self, snapshot: DaemonsSnapshot) {
        self.snapshots.push(snapshot);
    }
}

impl<H: Host> Bootstrap<H> for DaemonsObserver {
    const SECTION: &'static str = "daemons_observer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), DaemonsObserverConfig)?;
        Ok(())
    }
}

#[test]
fn projection_sorts_deterministically_and_applies_reactive_daemon_events() {
    // Catches unsorted daemon snapshots, stale state after DaemonEvent transitions, or lost CodeStatus updates.
    let mut projection = DaemonsProjection::default();
    assert_eq!(projection.snapshot().availability, DaemonsAvailability::Pending);

    let alpha_b = sample_entry(
        "bloomery.alpha",
        Some("worker-b"),
        "aether.daemons/bloomery.alpha:worker-b",
        DaemonState::Running,
        CodeStatus::UpToDate,
    );
    let zeta = sample_entry(
        "bloomery.zeta",
        None,
        "aether.daemons/bloomery.zeta",
        DaemonState::Running,
        CodeStatus::OutOfDate { running: Digest::of(b"v1"), head: Digest::of(b"v2"), pinned_by: Vec::new() },
    );
    let alpha_a = sample_entry(
        "bloomery.alpha",
        Some("worker-a"),
        "aether.daemons/bloomery.alpha:worker-a",
        DaemonState::Starting,
        CodeStatus::UpToDate,
    );
    let alpha_singleton = sample_entry(
        "bloomery.alpha",
        None,
        "aether.daemons/bloomery.alpha",
        DaemonState::Running,
        CodeStatus::UpToDate,
    );

    assert_eq!(
        projection.apply_event(DaemonEvent::Snapshot {
            daemons: vec![zeta.clone(), alpha_b.clone(), alpha_a.clone(), alpha_singleton.clone()],
        }),
        ListSyncNeeded::No
    );

    let snap = projection.snapshot();
    assert_eq!(snap.availability, DaemonsAvailability::Connected);
    let ordered_ids: Vec<DaemonId> = snap.daemons.iter().map(|record| record.entry.id()).collect();
    assert_eq!(
        ordered_ids,
        vec![
            DaemonId::singleton(KindName::new("bloomery.alpha")),
            DaemonId::instanced(KindName::new("bloomery.alpha"), KeyName::new("worker-a")),
            DaemonId::instanced(KindName::new("bloomery.alpha"), KeyName::new("worker-b")),
            DaemonId::singleton(KindName::new("bloomery.zeta")),
        ],
        "daemons must sort deterministically by (kind, key)"
    );

    // Incremental Restarting -> Faulted -> Unresponsive -> Upgraded -> Stopped transitions.
    let worker_a = DaemonId::instanced(KindName::new("bloomery.alpha"), KeyName::new("worker-a"));
    assert_eq!(
        projection.apply_event(DaemonEvent::Restarting {
            id: worker_a.clone(),
            attempt: 2,
            next_at_nanos: 5_000_000_000,
        }),
        ListSyncNeeded::Refresh
    );
    assert_eq!(
        projection.snapshot().daemons[1].entry.state,
        DaemonState::Backoff { attempt: 2, next_at_nanos: 5_000_000_000 }
    );

    assert_eq!(
        projection.apply_event(DaemonEvent::Faulted {
            id: worker_a.clone(),
            crashes: 5,
            reason: Str::from_static("trapped in begin"),
        }),
        ListSyncNeeded::Refresh
    );
    assert_eq!(
        projection.snapshot().daemons[1].entry.state,
        DaemonState::Faulted { crashes: 5, reason: Str::from_static("trapped in begin") }
    );
    assert_eq!(projection.snapshot().daemons[1].entry.crashes, 5);

    let zeta_id = DaemonId::singleton(KindName::new("bloomery.zeta"));
    assert_eq!(
        projection.apply_event(DaemonEvent::Upgraded {
            id: zeta_id.clone(),
            running: Digest::of(b"v1"),
            head: Digest::of(b"v2"),
        }),
        ListSyncNeeded::Refresh
    );
    assert_eq!(projection.snapshot().daemons[3].entry.code_status, CodeStatus::UpToDate);

    assert_eq!(projection.apply_event(DaemonEvent::Unresponsive { id: zeta_id.clone() }), ListSyncNeeded::Refresh);
    assert_eq!(projection.snapshot().daemons[3].entry.state, DaemonState::Unresponsive);

    assert_eq!(projection.apply_event(DaemonEvent::Stopped { id: worker_a, clean: true }), ListSyncNeeded::Refresh);
    assert_eq!(projection.snapshot().daemons.len(), 3);

    assert_eq!(projection.apply_event(DaemonEvent::PublishSynced { number: 7 }), ListSyncNeeded::Refresh);
}

#[test]
fn projection_tracks_control_phases_and_surfaces_refusal_notices() {
    // Catches dropped RestartRefused / StopRefused messages, duplicate concurrent control ops, or sticky notices.
    let mut projection = DaemonsProjection::default();
    let baker = DaemonId::singleton(KindName::new("ichor.mesh.baker"));
    projection.apply_full_list(vec![sample_entry(
        "ichor.mesh.baker",
        None,
        "aether.daemons/ichor.mesh.baker",
        DaemonState::Running,
        CodeStatus::UpToDate,
    )]);

    assert!(projection.begin_control(&baker, DaemonControlPhase::Restarting));
    assert!(!projection.begin_control(&baker, DaemonControlPhase::Stopping), "second concurrent op ignored");
    assert_eq!(projection.snapshot().daemons[0].control_phase, DaemonControlPhase::Restarting);

    let holder = HolderSummary { actor: ActorId::new(7), path: Some(ActorPath::new("screens/ichor.viewer:1")) };
    projection.finish_restart(&baker, Ok(RestartResult::Refused(RestartRefused::InUse { holders: vec![holder] })));

    let after_refused = projection.snapshot();
    assert_eq!(after_refused.daemons[0].control_phase, DaemonControlPhase::Idle);
    assert!(after_refused.daemons[0].notice.is_refused());
    let detail = after_refused.daemons[0].notice.message();
    assert!(detail.as_str().contains("1 active holder"), "expected holder count in refusal: {detail}");
    assert!(detail.as_str().contains("screens/ichor.viewer:1"), "expected holder path in refusal: {detail}");

    assert!(projection.dismiss_notice(&baker));
    assert_eq!(projection.snapshot().daemons[0].notice, DaemonNotice::None);

    // Stop refusal for a daemon no longer in the tracked list surfaces on global_notice instead of being dropped.
    let missing = DaemonId::singleton(KindName::new("bloomery.gone"));
    assert!(projection.begin_control(&missing, DaemonControlPhase::Stopping));
    projection.finish_stop(&missing, Ok(StopResult::Refused(StopRefused::NotRunning(missing.clone()))));
    let global = projection.snapshot().global_notice;
    assert!(global.is_refused());
    assert!(global.message().as_str().contains("bloomery.gone"));

    assert!(projection.dismiss_global_notice());
    assert_eq!(projection.snapshot().global_notice, DaemonNotice::None);

    // RespawnFailed refusal carries underlying StartRefused detail.
    assert!(projection.begin_control(&baker, DaemonControlPhase::Restarting));
    projection.finish_restart(
        &baker,
        Ok(RestartResult::Refused(RestartRefused::RespawnFailed(StartRefused::NotPublished(KindName::new(
            "ichor.mesh.baker",
        ))))),
    );
    assert!(projection.snapshot().daemons[0].notice.message().as_str().contains("not published"));
}

#[test]
fn studio_daemons_subscribes_on_demand_routes_control_refusals_and_detaches_when_idle() -> Result<(), Unheard> {
    // Catches idle `SubscribeDaemons` traffic when zero UI subscribers exist, broken on-demand `Daemons::bootstrap`
    // -> `StudioDaemons` -> direct subscriber delivery, dropped control refusals, or leaked subscriptions on detach.
    let program = Headless::program()
        .root::<Files>()
        .root::<Library>()
        .root::<Tools>()
        .root::<Daemons>()
        .root::<StudioDaemons>()
        .root::<DaemonsObserver>();
    let mut harness = Harness::of(program)?;
    harness.settle();

    let studio_daemons = harness.root::<StudioDaemons>();
    let observer = harness.root::<DaemonsObserver>();

    // Zero UI subscribers at startup -> StudioDaemons stays detached from Daemons with zero idle traffic.
    assert_eq!(harness.state(studio_daemons)?.subscriber_count(), 0);
    assert!(!harness.state(studio_daemons)?.is_feed_subscribed());
    assert!(harness.state(observer)?.snapshots.is_empty());

    // First UI subscriber attaches -> StudioDaemons subscribes on demand and delivers Connected snapshot directly.
    harness.tell(observer, &ObserverCmd::Subscribe)?;
    harness.settle();
    assert_eq!(harness.state(studio_daemons)?.subscriber_count(), 1);
    assert!(harness.state(studio_daemons)?.is_feed_subscribed());
    let initial = harness.state(observer)?.snapshots.last().expect("initial DaemonsSnapshot delivered");
    assert_eq!(initial.availability, DaemonsAvailability::Connected);
    assert!(initial.daemons.is_empty());

    // Direct Restart for an absent daemon flows through StudioDaemons -> DaemonsControl and surfaces NotRunning.
    let missing = DaemonId::singleton(KindName::new("bloomery.nonexistent.daemon"));
    harness.tell(observer, &ObserverCmd::Action(DaemonAction::Restart { id: missing, mode: StopMode::Unused }))?;
    harness.settle();
    let after_restart = harness.state(observer)?.snapshots.last().expect("snapshot after restart refusal");
    assert!(after_restart.global_notice.is_refused());
    assert!(
        after_restart.global_notice.message().as_str().contains("bloomery.nonexistent.daemon"),
        "refusal notice must name the missing daemon: {}",
        after_restart.global_notice.message()
    );

    // Refresh clears the global notice and re-queries ListDaemons directly.
    harness.tell(observer, &ObserverCmd::Action(DaemonAction::Refresh))?;
    harness.settle();
    let after_refresh = harness.state(observer)?.snapshots.last().expect("snapshot after refresh");
    assert_eq!(after_refresh.global_notice, DaemonNotice::None);
    assert_eq!(after_refresh.availability, DaemonsAvailability::Connected);

    // Last subscriber detaches -> StudioDaemons unsubscribes from Daemons so zero idle events arrive.
    harness.tell(observer, &ObserverCmd::Unsubscribe)?;
    harness.settle();
    assert_eq!(harness.state(studio_daemons)?.subscriber_count(), 0);
    assert!(!harness.state(studio_daemons)?.is_feed_subscribed());

    Ok(())
}

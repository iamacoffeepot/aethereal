//! Real-Wasmtime integration test for [`BakerDaemon`] supervised by [`Daemons`] (ADR-0075, ADR-0076).
#![cfg(all(feature = "bundled", not(target_arch = "wasm32")))]

use aethereal_actor::{Answered, Bytes, ErasedActorRef, Fault, ProtocolRef, Table, Tick, actor};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_chassis_headless::{FileRoots, Headless};
use aethereal_daemons::{
    DaemonList, DaemonSpec, DaemonState, Daemons, DaemonsControl, DaemonsQuery, ListDaemons, StartDaemon, StartResult,
    StopDaemon, StopMode, StopResult,
};
use aethereal_data::{ActorPath, Bound, Kind, Plain, text, to_bytes};
use aethereal_files::Files;
use aethereal_ichor_mesh::{Bake, Baked, BakerDaemon, Baking, Detail};
use aethereal_ichor_sdf::{
    Bone, BoneId, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid,
};
use aethereal_library::{Defaulted, Defaults, Library};
use aethereal_math::{Quat, Vec3};
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use std::sync::Arc;

/// The compiled WASM guest containing `BakerDaemon` and `BakeWorker`.
const GUEST: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ICHOR_BAKE"));

const DETAIL: Detail = Detail { cell_meters: 0.05, halvings: 1 };

#[derive(Bound)]
#[kind(name = "aether.test.ichor.control_bridge")]
struct ControlBridge {
    control: ProtocolRef<DaemonsControl>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.test.ichor.control_bridge_config")]
struct ControlBridgeConfig {
    control: ProtocolRef<DaemonsControl>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.ichor.get_control")]
struct GetControl;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.test.ichor.control_handle")]
struct ControlHandle {
    control: ErasedActorRef,
}

#[actor]
impl ControlBridge {
    fn begin(config: ControlBridgeConfig) -> Result<Self, Fault> {
        Ok(Self { control: config.control })
    }

    #[request]
    fn get_control(&mut self, _: GetControl) -> Result<ControlHandle, Fault> {
        Ok(ControlHandle { control: self.control.erase() })
    }
}

impl<H: Host> Bootstrap<H> for ControlBridge {
    const SECTION: &'static str = "test_ichor_control_bridge";
    type Settings = ();
    type Needs = (ProtocolRef<DaemonsControl>,);
    type Provides = ();

    async fn bootstrap((): (), (control,): Self::Needs, cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ControlBridgeConfig { control })?;

        Ok(())
    }
}

fn ball(radius: f32) -> Form {
    let rest = RigidPose { rotation: Quat::IDENTITY, translation: Vec3::ZERO };
    let paint = Paint { material: MaterialId(0), pigment: [0; 4], ink: 1.0 };
    let shape =
        Shape::RoundCone { from: Vec3::ZERO, to: Vec3::ZERO, from_radius_meters: radius, to_radius_meters: radius };
    Form {
        skeleton: Skeleton { bones: vec![Bone { name: text!("root"), parent: Parent::Root, rest }] },
        materials: 1,
        nodes: vec![SdfNode::Shape { shape, paint, bone: BoneId(0) }],
        solids: vec![Solid::new(NodeId(0))],
        ribbons: Vec::new(),
        expressions: Vec::new(),
        glows: Vec::new(),
    }
}

fn find_seated(harness: &mut Harness<Headless>, path: &ActorPath) -> Option<aethereal_actor::Seated> {
    let table = Steps::engine(harness.host()).table();
    Table::resolve_binding(table, path).or_else(|| Table::resolve(table, path))
}

fn resolve_baking(harness: &mut Harness<Headless>, path: &ActorPath) -> ProtocolRef<Baking> {
    let seated = find_seated(harness, path).expect("BakerDaemon must be live at path");

    ProtocolRef::<Baking>::found(seated)
}

#[test]
fn baker_daemon_autostarts_caches_stops_and_respawns_at_generation_one() -> Result<(), Unheard> {
    // Catches `BakerDaemon` failing `Daemons` eligibility (`parent = Daemons`, `replaceable`, `Supervised`), `{}` JSON
    // config decoding, `Baking` protocol serving, cross-request caching, graceful `Stop`, or generation-1 respawn.
    let scratch = Scratch::new("baker_daemon_lifecycle");
    let roots = FileRoots {
        assets: scratch.named("assets"),
        save: scratch.named("save"),
        code: scratch.named("code"),
        cache: scratch.named("cache"),
        readers: 2,
    };
    let program = Headless::program()
        .with_cycle::<(Tick,)>()
        .with_guests(Arc::new(Runtime::default()))
        .root_with::<Files>(roots)
        .root::<Library>()
        .root::<Daemons>()
        .root::<ControlBridge>();
    let mut harness = Harness::of(program)?;

    let bridge = harness.root::<ControlBridge>();
    let asked = harness.ask(bridge, &GetControl)?;
    let Answered::Yes(ControlHandle { control }) = harness.answer(asked)? else {
        panic!("ControlBridge must return DaemonsControl handle");
    };
    let control = ProtocolRef::<DaemonsControl>::found(control.seated());

    // Publish the guest module: `Daemons` autostart launches `BakerDaemon` with default `{}` config at generation 0.
    let library = harness.root::<Library>();
    let blob: Bytes = harness.put(GUEST.to_vec())?;
    let published = harness.ask(library, &Defaults { modules: vec![blob] })?;
    let answered = harness.answer(published)?;
    assert!(matches!(answered, Answered::Yes(Defaulted::Taken { .. })), "Defaults refused: {answered:?}");
    harness.step();

    let daemons = harness.root::<Daemons>().protocol::<DaemonsQuery>();
    let listed = harness.ask(daemons, &ListDaemons)?;
    let Answered::Yes(DaemonList { daemons: entries }) = harness.answer(listed)? else {
        panic!("ListDaemons should answer");
    };
    let entry = entries
        .iter()
        .find(|entry| entry.kind == BakerDaemon::NAME)
        .expect("BakerDaemon must be auto-started by Daemons");
    assert_eq!(entry.state, DaemonState::Running);
    let path = entry.path.clone();

    // First bake executes on the WASM daemon and populates its cache.
    let gen0 = resolve_baking(&mut harness, &path);
    let form_a = harness.put(to_bytes(&ball(0.1))?)?;
    let first = harness.ask(gen0, &Bake { form: form_a, sculpts: Vec::new(), detail: DETAIL })?;
    harness.settle_blocking();
    let Answered::Yes(Baked::Made(first_made)) = harness.answer(first)? else {
        panic!("BakerDaemon gen 0 should bake");
    };

    // Second identical bake hits `BakerDaemon`'s cache immediately without spawning blocking work.
    let form_b = harness.put(to_bytes(&ball(0.1))?)?;
    let second = harness.ask(gen0, &Bake { form: form_b, sculpts: Vec::new(), detail: DETAIL })?;
    harness.settle();
    assert!(!harness.pump_one_blocking(), "cached BakerDaemon hit spawns no blocking worker");
    let Answered::Yes(Baked::Made(second_made)) = harness.answer(second)? else {
        panic!("BakerDaemon cache hit should answer Baked::Made");
    };
    assert_eq!(second_made.key, first_made.key);

    // Graceful `Supervised::Stop` via `DaemonsControl::StopDaemon`.
    let stop = harness.ask(control, &StopDaemon { kind: BakerDaemon::NAME, key: None, mode: StopMode::Unused })?;
    assert_eq!(harness.answer(stop)?, Answered::Yes(StopResult::Stopped));
    harness.step();
    assert!(find_seated(&mut harness, &path).is_none(), "gen 0 daemon stopped cleanly");

    // Respawn via `DaemonsControl::StartDaemon` at generation 1 with a fresh `ActorId`.
    let start = harness.ask(control, &StartDaemon(DaemonSpec::singleton(BakerDaemon::NAME)))?;
    let Answered::Yes(StartResult::Started { path: respawned_path }) = harness.answer(start)? else {
        panic!("BakerDaemon should respawn at generation 1");
    };
    assert_eq!(respawned_path, path);
    harness.step();
    let gen1 = resolve_baking(&mut harness, &respawned_path);
    assert_ne!(gen1.id(), gen0.id(), "respawned BakerDaemon has a distinct ActorId at generation 1");
    let gen1_path = Steps::engine(harness.host()).table().path(gen1.id()).expect("gen 1 path present").to_string();
    assert_eq!(gen1_path, "aether.daemons/ichor.mesh.baker_daemon:1");

    // New generation speaks `Baking` and bakes cleanly.
    let form_c = harness.put(to_bytes(&ball(0.1))?)?;
    let third = harness.ask(gen1, &Bake { form: form_c, sculpts: Vec::new(), detail: DETAIL })?;
    harness.settle_blocking();
    let Answered::Yes(Baked::Made(third_made)) = harness.answer(third)? else {
        panic!("BakerDaemon gen 1 should bake");
    };
    assert_eq!(third_made.key, first_made.key);

    Ok(())
}

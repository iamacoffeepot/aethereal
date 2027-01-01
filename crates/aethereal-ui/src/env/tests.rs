//! Deterministic headless tests for [`Environments`], [`EnvHost`], [`EnvBoard`], overlay hot-swapping via
//! `Library::StageBytes`, [`AgentDriveTelemetry`], activity transitions, live resizing, VRAM slot caps, and PNG
//! capture.

use super::*;
use crate::prelude::*;
use crate::{InspectScreen, PinLayer, SandboxAction, SandboxInput, ScreenInspected};
use aethereal_actor::{
    Answered, Anywhere, Beginning, Birth, BlobId, BlobType, Bytes, Declared, Fault, Guests, Links, Prepare, Refused,
    Render, Requests, Runs, Services, Tick, Turn, Unfit, actor,
};
use aethereal_data::{Bound, KindName, Str, text};
use aethereal_files::{Files, FilesConfig, MemoryMount, MemoryMountConfig, RegisterMount};
use aethereal_library::{BytesPublished, Library, PublishBytes};
use aethereal_math::Vec2;
use aethereal_render::mapping::{Mapped, Mapping};
use aethereal_render::pass::Interface;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::Front;
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{
    Bootstrap, Bootstrapping, EngineSettings, Feed, Host, Inline, InlineBlocking, Jobs, Unbuilt,
};
use aethereal_window::{Opening, Windows};
use core::any::Any;
use core::time::Duration;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex, PoisonError};

const COUNTER_V1_WASM: &[u8] = b"env-counter-v1-wasm";
const COUNTER_V2_WASM: &[u8] = b"env-counter-v2-wasm";
const BACKDROP_V1_WASM: &[u8] = b"env-backdrop-v1-wasm";
const UNFIT_WASM: &[u8] = b"env-unfit-wasm";

const COUNTER_KIND: KindName = KindName::new("aether.ui.env_test.counter");
const BACKDROP_KIND: KindName = KindName::new("aether.ui.env_test.backdrop");

#[derive(Bound)]
#[kind(name = "aether.ui.env_test.counter")]
struct CounterV1 {
    count: u32,
    ui: Screen,
}

crate::style! {
    env_root { padding: 12, gap: 8, background: rgb(18, 22, 30) }
    env_btn { padding: 10, background: rgb(42, 110, 210) }
    env_text { font_size: 16, colour: "#f0f4ff" }
    env_backdrop { padding: 8, background: rgb(10, 14, 22) }
}

crate::view! { CounterV1, ui,
    Column { style: env_root,
        Text { style: env_text, "v1: {self.count}" }
        Button { style: env_btn, click => self.increment(),
            Text { style: env_text, "Increment" }
        }
        Button { style: env_btn, click => self.quit(),
            Text { style: env_text, "Self Close" }
        }
    }
}

impl Controls for CounterV1 {}

#[crate::events]
impl CounterV1 {
    fn increment(&mut self, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.count += 1;

        Ok(())
    }

    #[allow(clippy::unused_self, reason = "view! event method takes &mut self")]
    fn quit(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

#[actor(parent = Anywhere, key = u64, with(crate::screen))]
impl CounterV1 {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(config.frame);
        let ui = Screen::begin(target, config.viewport, turn)?;

        Ok(Self { count: 0, ui })
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    #[allow(clippy::unused_self, reason = "handler takes &mut self")]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

#[derive(Bound)]
#[kind(name = "aether.ui.env_test.counter")]
struct CounterV2 {
    count: u32,
    ui: Screen,
}

crate::view! { CounterV2, ui,
    Column { style: env_root,
        Text { style: env_text, "v2: {self.count}" }
        Button { style: env_btn, click => self.increment(),
            Text { style: env_text, "Increment" }
        }
    }
}

impl Controls for CounterV2 {}

#[crate::events]
impl CounterV2 {
    fn increment(&mut self, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.count += 1;

        Ok(())
    }
}

#[actor(parent = Anywhere, key = u64, with(crate::screen))]
impl CounterV2 {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(config.frame);
        let ui = Screen::begin(target, config.viewport, turn)?;

        Ok(Self { count: 0, ui })
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    #[allow(clippy::unused_self, reason = "handler takes &mut self")]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

#[derive(Bound)]
#[kind(name = "aether.ui.env_test.backdrop")]
struct BackdropScreen {
    ui: Screen,
}

crate::view! { BackdropScreen, ui,
    Column { style: env_backdrop,
        Text { style: env_text, "Backdrop" }
    }
}

impl Controls for BackdropScreen {}

#[actor(parent = Anywhere, key = u64, with(crate::screen))]
impl BackdropScreen {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(config.frame);
        let ui = Screen::begin(target, config.viewport, turn)?;

        Ok(Self { ui })
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    #[allow(clippy::unused_self, reason = "handler takes &mut self")]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

/// Fake `Guests` runtime serving `COUNTER_V1_WASM`, `COUNTER_V2_WASM`, and `BACKDROP_V1_WASM` by blob content.
struct EnvTestGuests {
    counter_v1: Links,
    counter_v2: Links,
    backdrop: Links,
    loaded: Mutex<BTreeMap<BlobId, Vec<u8>>>,
}

impl EnvTestGuests {
    fn new() -> Self {
        Self {
            counter_v1: Links::default().with::<CounterV1>(),
            counter_v2: Links::default().with::<CounterV2>(),
            backdrop: Links::default().with::<BackdropScreen>(),
            loaded: Mutex::default(),
        }
    }

    fn links_and_kind(&self, id: BlobId) -> Option<(&Links, KindName)> {
        let guard = self.loaded.lock().unwrap_or_else(PoisonError::into_inner);
        let bytes = guard.get(&id)?.as_slice();
        if bytes == COUNTER_V2_WASM {
            Some((&self.counter_v2, COUNTER_KIND))
        } else if bytes == COUNTER_V1_WASM {
            Some((&self.counter_v1, COUNTER_KIND))
        } else if bytes == BACKDROP_V1_WASM {
            Some((&self.backdrop, BACKDROP_KIND))
        } else {
            None
        }
    }
}

impl Guests for EnvTestGuests {
    fn load(&self, id: BlobId, bytes: &[u8]) -> Result<(), Unfit> {
        if bytes == UNFIT_WASM {
            return Err(Unfit::Undeclared);
        }
        self.loaded.lock().unwrap_or_else(PoisonError::into_inner).insert(id, bytes.to_vec());

        Ok(())
    }

    fn unload(&self, id: BlobId) {
        self.loaded.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
    }

    fn made(&self, code: BlobId, declared: &'static Declared) -> Option<Arc<BlobType>> {
        let (links, _) = self.links_and_kind(code)?;
        links.get(declared.name()).map(|link| {
            Arc::new(BlobType { blob: code, declared: aethereal_actor::DeclaredRef::from_static(link.declared) })
        })
    }

    fn named(&self, code: BlobId, kind: &KindName) -> Option<Arc<BlobType>> {
        let (links, _) = self.links_and_kind(code)?;
        links.get(kind).map(|link| {
            Arc::new(BlobType { blob: code, declared: aethereal_actor::DeclaredRef::from_static(link.declared) })
        })
    }

    fn kinds(&self, code: BlobId) -> Vec<KindName> {
        self.links_and_kind(code).map_or_else(Vec::new, |(_, kind)| vec![kind])
    }

    fn types(&self, code: BlobId) -> Option<Arc<[aethereal_actor::DeclaredRef]>> {
        let (links, kind) = self.links_and_kind(code)?;
        let declared = links.get(&kind).map(|link| aethereal_actor::DeclaredRef::from_static(link.declared))?;

        Some(Arc::from([declared]))
    }

    fn begin(
        &self,
        code: &Bytes,
        made: &Arc<BlobType>,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        let Some((links, _)) = self.links_and_kind(code.id()) else {
            return Err(Refused::NotMade);
        };
        let Some(link) = links.get(made.declared.name()) else {
            return Err(Refused::NotMade);
        };

        (link.begin)(config, birth)
    }
}

desk!(
    struct HeadlessEnvDesk(HeadlessEnvKept);
);

#[derive(Default)]
struct HeadlessEnvKept {
    device: Option<wgpu::Device>,
    mappings: Option<Requests<Mapping>>,
    mapped: Option<Feed<Mapped>>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<HeadlessEnvDesk> for Files {
    const SECTION: &'static str = "files";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, HeadlessEnvDesk, Self>) -> Result<(), Unbuilt> {
        let mount = cx.begin_beside::<MemoryMount>(&(), MemoryMountConfig::default())?;
        cx.begin(&(), FilesConfig::new(RegisterMount::built_in(mount.protocol())))?;

        Ok(())
    }
}

impl Bootstrap<HeadlessEnvDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, HeadlessEnvDesk, Self>) -> Result<(), Unbuilt> {
        let opening = Opening::new(cx.source(), cx.controller());
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        cx.host().ends.push(Box::new(hosting));

        Ok(())
    }
}

impl Bootstrap<HeadlessEnvDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, HeadlessEnvDesk, Self>) -> Result<(), Unbuilt> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok();
        let requested = adapter
            .and_then(|adapter| pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok());
        let (device, queue) = requested.unwrap_or_else(|| wgpu::Device::noop(&wgpu::DeviceDescriptor::default()));

        let gpu = cx.hand(Gpu::new(device.clone(), queue));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let front = cx.hand(front);
        let (presenting, presents) = cx.controller();
        let (mapping, mapping_requests) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
        let config = RendererConfig {
            gpu,
            front,
            presenting,
            windows: Vec::new(),
            mapping,
            mapped,
            surfaced,
            roots: Vec::new(),
        };
        cx.begin(&(), config)?;

        let host = cx.host();
        host.device = Some(device);
        host.mappings = Some(mapping_requests);
        host.mapped = Some(mapped_feed);
        host.ends.extend([Box::new(fronting) as Box<dyn Any>, Box::new(presents), Box::new(surfaced_feed)]);

        Ok(())
    }
}

fn build_harness() -> Result<Harness<HeadlessEnvDesk>, Unheard> {
    let guests = Arc::new(EnvTestGuests::new());
    let settings = EngineSettings { read_limit: 1 << 20, mail_bytes: 0, blob_bytes: 1 << 24, ..Default::default() };
    let program = HeadlessEnvDesk::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(guests)
        .with_engine(settings)
        .root::<Files>()
        .root::<Library>()
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Environments>();
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))) as Arc<dyn Jobs>);
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    let library = harness.root::<Library>();
    let defaults = harness.ask(library, &aethereal_library::Defaults { modules: Vec::new() })?;
    let _ = harness.answer(defaults)?;
    harness.settle();

    let counter_blob = harness.put(COUNTER_V1_WASM.to_vec())?;
    let backdrop_blob = harness.put(BACKDROP_V1_WASM.to_vec())?;
    let published = harness.ask(library, &PublishBytes { modules: vec![counter_blob, backdrop_blob] })?;
    let Answered::Yes(BytesPublished::Published { .. }) = harness.answer(published)? else {
        panic!("publishing v1 heads succeeded");
    };
    harness.settle();

    Ok(harness)
}

fn tick_frames(harness: &mut Harness<HeadlessEnvDesk>, count: usize) {
    for _ in 0..count {
        harness.advance(Duration::from_millis(16));
        harness.settle_blocking();
    }
}

fn inspect_pin(harness: &mut Harness<HeadlessEnvDesk>, id: EnvId, pin: PinName) -> Result<ScreenInspected, Unheard> {
    let envs = harness.root::<Environments>();
    let ask = harness.ask(
        envs,
        &InspectEnv { id, pin, request: InspectScreen { focus_path: None, include_non_interactive: true } },
    )?;
    let Answered::Yes(EnvInspectReply::Inspected(snapshot)) = harness.answer(ask)? else {
        panic!("inspect_env succeeded");
    };

    Ok(snapshot)
}

fn contains_text(snapshot: &ScreenInspected, needle: &str) -> bool {
    snapshot.nodes.iter().any(|node| node.text.as_str() == needle)
}

fn capture_png_size(harness: &mut Harness<HeadlessEnvDesk>, id: EnvId) -> Result<(u32, u32), Unheard> {
    let envs = harness.root::<Environments>();
    let ask = harness.ask(envs, &CaptureEnv { id, crop: None, longest: None })?;
    harness.settle();

    let Some(device) = harness.host().kept().device.clone() else {
        panic!("device kept");
    };
    let Some(feed) = harness.host().kept().mapped.clone() else {
        panic!("mapped feed kept");
    };
    let pending = harness.host().kept().mappings.as_ref().map_or_else(Vec::new, Requests::take);
    for mapping in pending {
        let feed = feed.clone();
        mapping.start(move |mapped| {
            let _ = feed.push(mapped);
        });
    }
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    harness.settle();

    let Answered::Yes(EnvCaptureReply::Image { png, .. }) = harness.answer(ask)? else {
        panic!("capture_env returned PNG");
    };
    let png_bytes = harness.read(&png).expect("PNG blob readable").to_vec();
    let decoder = png::Decoder::new(Cursor::new(&png_bytes));
    let mut reader = decoder.read_info().expect("valid PNG header");
    let buf_size = reader.output_buffer_size().expect("PNG buffer size");
    let mut pixels = vec![0_u8; buf_size];
    let frame_info = reader.next_frame(&mut pixels).expect("PNG frame decoded");

    Ok((frame_info.width, frame_info.height))
}

#[test]
fn two_concurrent_envs_maintain_isolated_frames_multi_layer_pins_and_state() -> Result<(), Unheard> {
    // Catches draw-list or state cross-bleed across concurrent Branch Environments and wrong Back/Board/Top ordering.
    let mut harness = build_harness()?;
    let envs = harness.root::<Environments>();

    let env1 = EnvBranchId::new(1);
    let env2 = EnvBranchId::new(2);
    let initial_pins = vec![
        EnvPinSpec { name: PinName::new("backdrop"), kind: BACKDROP_KIND, layer: PinLayer::Back },
        EnvPinSpec { name: PinName::new("counter"), kind: COUNTER_KIND, layer: PinLayer::Top },
    ];

    let open1 = harness.ask(
        envs,
        &OpenEnv {
            branch_id: env1,
            label: text!("Branch 1"),
            branch: text!("feat/one"),
            seed: SeedMode::CopyOnWrite,
            width_pixels: 320,
            height_pixels: 200,
            scale: 1.0,
            initial_pins: initial_pins.clone(),
        },
    )?;
    let Answered::Yes(EnvReply::Opened(info1)) = harness.answer(open1)? else {
        panic!("env 1 opened");
    };

    let open2 = harness.ask(
        envs,
        &OpenEnv {
            branch_id: env2,
            label: text!("Branch 2"),
            branch: text!("feat/two"),
            seed: SeedMode::Clean,
            width_pixels: 360,
            height_pixels: 240,
            scale: 1.0,
            initial_pins,
        },
    )?;
    let Answered::Yes(EnvReply::Opened(info2)) = harness.answer(open2)? else {
        panic!("env 2 opened");
    };

    assert_ne!(info1.frame, info2.frame, "each EnvHost must own its own FrameId");
    assert_ne!(info1.texture, info2.texture, "each EnvHost must own its own TextureId");
    assert!(info1.frame.is_some() && info1.texture.is_some());
    assert_eq!(info1.seed, SeedMode::CopyOnWrite);
    assert_eq!(info2.seed, SeedMode::Clean);

    // Pin a Board-layer screen onto env1 and verify Back -> Board -> Top draw order.
    let pin_mid = harness.ask(
        envs,
        &PinEnvScreen {
            id: EnvId::Branch(env1),
            pin: EnvPinSpec { name: PinName::new("stage"), kind: COUNTER_KIND, layer: PinLayer::Board },
        },
    )?;
    let Answered::Yes(EnvReply::Updated(updated1)) = harness.answer(pin_mid)? else {
        panic!("board-layer pin succeeded");
    };
    let layers: Vec<(PinName, PinLayer)> = updated1.pins.iter().map(|p| (p.name.clone(), p.layer)).collect();
    assert_eq!(
        layers,
        vec![
            (PinName::new("backdrop"), PinLayer::Back),
            (PinName::new("stage"), PinLayer::Board),
            (PinName::new("counter"), PinLayer::Top),
        ]
    );

    tick_frames(&mut harness, 4);

    // Drive Increment twice on env1's Top counter; env2's counter and env1's Board stage stay at 0.
    for _ in 0..2 {
        let drive = harness.ask(
            envs,
            &DriveEnv {
                id: EnvId::Branch(env1),
                pin: PinName::new("counter"),
                action_label: text!("click increment"),
                input: SandboxInput { action: SandboxAction::ClickLabel { text: text!("Increment") } },
            },
        )?;
        let Answered::Yes(EnvDriveReply::Applied { applied, .. }) = harness.answer(drive)? else {
            panic!("drive succeeded");
        };
        assert!(applied.applied);
        tick_frames(&mut harness, 2);
    }

    let snap_env1_top = inspect_pin(&mut harness, EnvId::Branch(env1), PinName::new("counter"))?;
    let snap_env1_board = inspect_pin(&mut harness, EnvId::Branch(env1), PinName::new("stage"))?;
    let snap_env2_top = inspect_pin(&mut harness, EnvId::Branch(env2), PinName::new("counter"))?;
    let snap_env1_back = inspect_pin(&mut harness, EnvId::Branch(env1), PinName::new("backdrop"))?;
    assert!(contains_text(&snap_env1_top, "v1: 2"));
    assert!(contains_text(&snap_env1_board, "v1: 0"));
    assert!(contains_text(&snap_env2_top, "v1: 0"));
    assert!(contains_text(&snap_env1_back, "Backdrop"));

    // Unpin the Board screen cleanly and confirm ListEnvs reflects remaining layers.
    let unpin = harness.ask(envs, &UnpinEnvScreen { id: EnvId::Branch(env1), name: PinName::new("stage") })?;
    let Answered::Yes(EnvReply::Updated(after_unpin)) = harness.answer(unpin)? else {
        panic!("unpin succeeded");
    };
    assert_eq!(after_unpin.pins.len(), 2);

    Ok(())
}

#[test]
fn stage_env_overlay_validates_and_hot_reloads_only_target_env() -> Result<(), Unheard> {
    // Catches overlay staging mutating Library live heads, leaking into sibling Environments, or losing layer order.
    let mut harness = build_harness()?;
    let envs = harness.root::<Environments>();

    let env1 = EnvBranchId::new(1);
    let env2 = EnvBranchId::new(2);
    let pins = vec![
        EnvPinSpec { name: PinName::new("backdrop"), kind: BACKDROP_KIND, layer: PinLayer::Back },
        EnvPinSpec { name: PinName::new("counter"), kind: COUNTER_KIND, layer: PinLayer::Top },
    ];

    for (branch_id, label) in [(env1, "Env 1"), (env2, "Env 2")] {
        let open = harness.ask(
            envs,
            &OpenEnv {
                branch_id,
                label: Str::copy_str(label),
                branch: text!("feat/overlay"),
                seed: SeedMode::CopyOnWrite,
                width_pixels: 320,
                height_pixels: 200,
                scale: 1.0,
                initial_pins: pins.clone(),
            },
        )?;
        let Answered::Yes(EnvReply::Opened(_)) = harness.answer(open)? else {
            panic!("branch env opened");
        };
    }
    tick_frames(&mut harness, 4);

    // Unfit module is rejected by Library::StageBytes without touching env1.
    let unfit_blob = harness.put(UNFIT_WASM.to_vec())?;
    let bad =
        harness.ask(envs, &StageEnvOverlay { id: EnvId::Branch(env1), kind: COUNTER_KIND, wasm_bytes: unfit_blob })?;
    let Answered::Yes(EnvOverlayReply::Refused(_)) = harness.answer(bad)? else {
        panic!("unfit wasm must be refused");
    };

    // Wrong-kind module is rejected cleanly.
    let backdrop_blob = harness.put(BACKDROP_V1_WASM.to_vec())?;
    let wrong_kind = harness
        .ask(envs, &StageEnvOverlay { id: EnvId::Branch(env1), kind: COUNTER_KIND, wasm_bytes: backdrop_blob })?;
    let Answered::Yes(EnvOverlayReply::Refused(_)) = harness.answer(wrong_kind)? else {
        panic!("wrong-kind wasm must be refused");
    };

    // Production refuses unpromoted overlay staging.
    let v2_blob = harness.put(COUNTER_V2_WASM.to_vec())?;
    let prod_refused = harness
        .ask(envs, &StageEnvOverlay { id: EnvId::Production, kind: COUNTER_KIND, wasm_bytes: v2_blob.clone() })?;
    let Answered::Yes(EnvOverlayReply::Refused(_)) = harness.answer(prod_refused)? else {
        panic!("production must refuse overlay staging");
    };

    // Stage v2 onto env1 alone: hot-reloads env1's counter while preserving Back -> Top order and leaving env2 at v1.
    let staged =
        harness.ask(envs, &StageEnvOverlay { id: EnvId::Branch(env1), kind: COUNTER_KIND, wasm_bytes: v2_blob })?;
    let Answered::Yes(EnvOverlayReply::Staged { info, reloaded_pins }) = harness.answer(staged)? else {
        panic!("valid overlay staged");
    };
    assert_eq!(reloaded_pins, vec![PinName::new("counter")]);
    assert_eq!(info.overlay_kinds, vec![COUNTER_KIND]);
    assert_eq!(
        info.pins.iter().map(|p| (&p.name, p.layer)).collect::<Vec<_>>(),
        vec![(&PinName::new("backdrop"), PinLayer::Back), (&PinName::new("counter"), PinLayer::Top)]
    );

    tick_frames(&mut harness, 4);

    let snap1 = inspect_pin(&mut harness, EnvId::Branch(env1), PinName::new("counter"))?;
    let snap2 = inspect_pin(&mut harness, EnvId::Branch(env2), PinName::new("counter"))?;
    assert!(contains_text(&snap1, "v2: 0"), "env1 must hot-reload to v2");
    assert!(contains_text(&snap2, "v1: 0"), "env2 must stay on v1 head");

    // Newly pinned screen of COUNTER_KIND on env1 picks up the staged v2 overlay.
    let extra = harness.ask(
        envs,
        &PinEnvScreen {
            id: EnvId::Branch(env1),
            pin: EnvPinSpec { name: PinName::new("extra"), kind: COUNTER_KIND, layer: PinLayer::Board },
        },
    )?;
    let Answered::Yes(EnvReply::Updated(_)) = harness.answer(extra)? else {
        panic!("extra pin succeeded");
    };

    // Opening a brand-new env3 still spawns COUNTER_KIND from Library's untouched v1 live head.
    let env3 = EnvBranchId::new(3);
    let open3 = harness.ask(
        envs,
        &OpenEnv {
            branch_id: env3,
            label: text!("Env 3"),
            branch: text!("feat/fresh"),
            seed: SeedMode::Clean,
            width_pixels: 320,
            height_pixels: 200,
            scale: 1.0,
            initial_pins: vec![EnvPinSpec {
                name: PinName::new("counter"),
                kind: COUNTER_KIND,
                layer: PinLayer::Board,
            }],
        },
    )?;
    let Answered::Yes(EnvReply::Opened(_)) = harness.answer(open3)? else {
        panic!("env3 opened");
    };
    tick_frames(&mut harness, 4);

    let snap1_extra = inspect_pin(&mut harness, EnvId::Branch(env1), PinName::new("extra"))?;
    let snap3 = inspect_pin(&mut harness, EnvId::Branch(env3), PinName::new("counter"))?;
    assert!(contains_text(&snap1_extra, "v2: 0"), "new pin on overlaid env1 uses v2");
    assert!(contains_text(&snap3, "v1: 0"), "Library live head must remain v1");

    Ok(())
}

#[test]
fn drive_telemetry_capture_activity_resize_vram_cap_and_teardown() -> Result<(), Unheard> {
    // Catches broken telemetry recording, activity/pause transitions, resize frame reallocation, capture readback,
    // unexpected screen exit syncing, or leaked VRAM slots after close.
    let mut harness = build_harness()?;
    let envs = harness.root::<Environments>();

    let env1 = EnvBranchId::new(10);
    let open = harness.ask(
        envs,
        &OpenEnv {
            branch_id: env1,
            label: text!("Workbench"),
            branch: text!("feat/telemetry"),
            seed: SeedMode::CopyOnWrite,
            width_pixels: 320,
            height_pixels: 200,
            scale: 1.0,
            initial_pins: vec![
                EnvPinSpec { name: PinName::new("backdrop"), kind: BACKDROP_KIND, layer: PinLayer::Back },
                EnvPinSpec { name: PinName::new("counter"), kind: COUNTER_KIND, layer: PinLayer::Top },
            ],
        },
    )?;
    let Answered::Yes(EnvReply::Opened(initial)) = harness.answer(open)? else {
        panic!("env opened");
    };
    tick_frames(&mut harness, 4);

    // Drive ClickLabel and verify AgentDriveTelemetry records resolved pointer, pressed=true, label, and millis.
    let drive_click = harness.ask(
        envs,
        &DriveEnv {
            id: EnvId::Branch(env1),
            pin: PinName::new("counter"),
            action_label: text!("click increment"),
            input: SandboxInput { action: SandboxAction::ClickLabel { text: text!("Increment") } },
        },
    )?;
    let Answered::Yes(EnvDriveReply::Applied { applied, telemetry }) = harness.answer(drive_click)? else {
        panic!("drive click succeeded");
    };
    assert!(applied.applied);
    assert!(telemetry.pointer.is_some());
    assert!(telemetry.pressed);
    assert_eq!(telemetry.action_label, text!("click increment"));
    assert!(telemetry.updated_millis > 0);

    // Drive HoverAt and verify pressed=false and exact pointer coordinate in ListEnvs.
    let hover_at = Vec2::new(18.0, 42.0);
    let drive_hover = harness.ask(
        envs,
        &DriveEnv {
            id: EnvId::Branch(env1),
            pin: PinName::new("counter"),
            action_label: text!("hover header"),
            input: SandboxInput { action: SandboxAction::HoverAt { at: hover_at } },
        },
    )?;
    let Answered::Yes(EnvDriveReply::Applied { telemetry: hover_telemetry, .. }) = harness.answer(drive_hover)? else {
        panic!("drive hover succeeded");
    };
    assert_eq!(hover_telemetry.pointer, Some(hover_at));
    assert!(!hover_telemetry.pressed);
    assert_eq!(hover_telemetry.action_label, text!("hover header"));

    // Activity transitions update EnvInfo cleanly.
    for activity in
        [EnvActivity::Idle, EnvActivity::UserViewing, EnvActivity::UserInteracting, EnvActivity::AgentDriving]
    {
        let set = harness.ask(envs, &SetEnvActivity { id: EnvId::Branch(env1), activity })?;
        let Answered::Yes(EnvReply::Updated(info)) = harness.answer(set)? else {
            panic!("set activity succeeded");
        };
        assert_eq!(info.activity, activity);
    }

    // Capture PNG at initial 320x200.
    tick_frames(&mut harness, 3);
    assert_eq!(capture_png_size(&mut harness, EnvId::Branch(env1))?, (320, 200));

    let snap_before_scale = inspect_pin(&mut harness, EnvId::Branch(env1), PinName::new("counter"))?;
    let btn_height_1x = snap_before_scale
        .nodes
        .iter()
        .find(|node| node.interactive && node.text.as_str() == "Increment")
        .map_or(0.0, |node| node.rect.height());

    // Scale-only ResizeEnv keeps the same FrameId & TextureId while notifying screens in place (doubling HiDPI pixel sizes).
    let scale_resize =
        harness.ask(envs, &ResizeEnv { id: EnvId::Branch(env1), width_pixels: 320, height_pixels: 200, scale: 2.0 })?;
    let Answered::Yes(EnvReply::Updated(scaled)) = harness.answer(scale_resize)? else {
        panic!("scale-only resize succeeded");
    };
    assert_eq!(scaled.frame, initial.frame);
    assert_eq!(scaled.texture, initial.texture);
    assert!((scaled.scale - 2.0).abs() < f32::EPSILON);
    tick_frames(&mut harness, 3);
    let snap_scaled = inspect_pin(&mut harness, EnvId::Branch(env1), PinName::new("counter"))?;
    let btn_height_2x = snap_scaled
        .nodes
        .iter()
        .find(|node| node.interactive && node.text.as_str() == "Increment")
        .map_or(0.0, |node| node.rect.height());
    assert!(
        btn_height_2x > btn_height_1x * 1.5,
        "expected HiDPI scale 2.0 to enlarge laid-out button height: 1x={btn_height_1x}, 2x={btn_height_2x}"
    );

    // Physical-dimension ResizeEnv reallocates FrameId/TextureId and captures at the new 400x260 size.
    let dim_resize =
        harness.ask(envs, &ResizeEnv { id: EnvId::Branch(env1), width_pixels: 400, height_pixels: 260, scale: 1.0 })?;
    let Answered::Yes(EnvReply::Updated(resized)) = harness.answer(dim_resize)? else {
        panic!("dimension resize succeeded");
    };
    assert_ne!(resized.frame, initial.frame, "dimension resize must allocate a fresh offscreen FrameId");
    assert_ne!(resized.texture, initial.texture, "dimension resize must allocate a fresh offscreen TextureId");
    assert_eq!((resized.width_pixels, resized.height_pixels), (400, 260));
    tick_frames(&mut harness, 4);
    assert_eq!(capture_png_size(&mut harness, EnvId::Branch(env1))?, (400, 260));

    // Self-closing one pinned screen removes only that pin and keeps the Environment and its Back layer alive.
    let self_close = harness.ask(
        envs,
        &DriveEnv {
            id: EnvId::Branch(env1),
            pin: PinName::new("counter"),
            action_label: text!("self close"),
            input: SandboxInput { action: SandboxAction::ClickLabel { text: text!("Self Close") } },
        },
    )?;
    let _ = harness.answer(self_close)?;
    tick_frames(&mut harness, 2);

    let listed = harness.ask(envs, &ListEnvs)?;
    let Answered::Yes(list) = harness.answer(listed)? else {
        panic!("list_envs succeeded");
    };
    assert_eq!(list.max_envs, DEFAULT_MAX_ENVS);
    assert_eq!(list.envs.len(), 1);
    assert_eq!(list.envs[0].pins.len(), 1);
    assert_eq!(list.envs[0].pins[0].name, PinName::new("backdrop"));
    assert_eq!(list.envs[0].telemetry.as_ref().map(|t| t.action_label.as_str()), Some("self close"));

    // Fill up to DEFAULT_MAX_ENVS (4) and verify a 5th open is refused until one closes.
    for raw in [11_u64, 12, 13] {
        let open = harness.ask(
            envs,
            &OpenEnv {
                branch_id: EnvBranchId::new(raw),
                label: text!("Cap {raw}"),
                branch: text!("feat/cap"),
                seed: SeedMode::Clean,
                width_pixels: 160,
                height_pixels: 120,
                scale: 1.0,
                initial_pins: Vec::new(),
            },
        )?;
        let Answered::Yes(EnvReply::Opened(_)) = harness.answer(open)? else {
            panic!("cap env {raw} opened");
        };
    }

    let overflow = harness.ask(
        envs,
        &OpenEnv {
            branch_id: EnvBranchId::new(99),
            label: text!("Overflow"),
            branch: text!("feat/overflow"),
            seed: SeedMode::Clean,
            width_pixels: 160,
            height_pixels: 120,
            scale: 1.0,
            initial_pins: Vec::new(),
        },
    )?;
    let Answered::Yes(EnvReply::Refused(_)) = harness.answer(overflow)? else {
        panic!("opening past max_envs must be refused");
    };

    // Closing one env frees its VRAM slot so opening branch 99 succeeds cleanly.
    let close = harness.ask(envs, &CloseEnv { id: EnvId::Branch(env1) })?;
    let Answered::Yes(EnvReply::Closed) = harness.answer(close)? else {
        panic!("close_env succeeded");
    };
    tick_frames(&mut harness, 2);

    let reopen = harness.ask(
        envs,
        &OpenEnv {
            branch_id: EnvBranchId::new(99),
            label: text!("Reopened"),
            branch: text!("feat/reopened"),
            seed: SeedMode::Clean,
            width_pixels: 160,
            height_pixels: 120,
            scale: 1.0,
            initial_pins: Vec::new(),
        },
    )?;
    let Answered::Yes(EnvReply::Opened(info99)) = harness.answer(reopen)? else {
        panic!("reopen after close succeeded");
    };
    assert_eq!(info99.id, EnvId::Branch(EnvBranchId::new(99)));

    // Closing Production is always refused.
    let close_prod = harness.ask(envs, &CloseEnv { id: EnvId::Production })?;
    let Answered::Yes(EnvReply::Refused(_)) = harness.answer(close_prod)? else {
        panic!("closing production must be refused");
    };

    Ok(())
}

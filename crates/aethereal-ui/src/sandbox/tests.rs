//! End-to-end tests for [`UiSandbox`], [`SandboxHost`], [`UiSandboxTools`], `Library::StageBytes`, and
//! `Origin::Locked` unpromoted guest spawning on a zero-window headless harness.

use super::*;
use crate::prelude::*;
use crate::{NodeVisibility, SandboxAction, SandboxInputApplied, ScreenInspected};
use aethereal_actor::{
    Answered, Anywhere, Beginning, Birth, BlobId, BlobType, Bytes, Declared, Fault, Guests, Links, Prepare, Refused,
    Render, Requests, Runs, Service, Services, Spares, Tick, Turn, Unfit, actor,
};
use aethereal_data::{Bound, Budget, FilePath, KindName, Plain, Str, from_bytes, text, to_bytes};
use aethereal_files::{
    ByteRange, Files, FilesConfig, Listing, ListingEntries, Namespace, Read, ReadPart, Reading, ReadingPart, Removing,
    Stating, Storage, Unread, Unremoved, Unwritten, Writing,
};
use aethereal_library::{BytesPublished, Library, PublishBytes};
use aethereal_render::mapping::{Mapped, Mapping};
use aethereal_render::pass::Interface;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::Front;
use aethereal_render::{Crop, Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{
    Bootstrap, Bootstrapping, EngineSettings, Feed, Host, Inline, InlineBlocking, Jobs, Unbuilt,
};
use aethereal_tools::{CallTool, Called, Caller, Done, ListTools, ToolSpec, Tools};
use aethereal_window::{Opening, Windows};
use core::any::Any;
use core::future;
use core::time::Duration;
use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex, PoisonError};

const COUNTER_V1_WASM: &[u8] = b"counter-v1-wasm";
const COUNTER_V2_WASM: &[u8] = b"counter-v2-wasm";
const UNFIT_WASM: &[u8] = b"unfit-wasm";

/// Shared actor kind name implemented by both v1 (published head) and v2 (unpromoted candidate blob).
const COUNTER_KIND: KindName = KindName::new("aether.ui.test.counter_screen");

/// Test screen v1: displays `"v1: <count>"` with an `"Increment"` button and a `"Self Close"` button.
#[derive(Bound)]
#[kind(name = "aether.ui.test.counter_screen")]
struct CounterScreenV1 {
    count: u32,
    ui: Screen,
}

crate::style! {
    root_panel { padding: 16, gap: 12, background: rgb(18, 22, 30) }
    action_btn { padding: 12, background: rgb(42, 110, 210) }
    label_text { font_size: 16, colour: "#f0f4ff" }
}

crate::view! { CounterScreenV1, ui,
    Column { style: root_panel,
        Text { style: label_text, "v1: {self.count}" }
        Button { style: action_btn, click => self.increment(),
            Text { style: label_text, "Increment" }
        }
        Button { style: action_btn, click => self.quit(),
            Text { style: label_text, "Self Close" }
        }
    }
}

impl Controls for CounterScreenV1 {}

#[crate::events]
impl CounterScreenV1 {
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
impl CounterScreenV1 {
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

/// Test screen v2: same `KindName` as v1, simulating an unpromoted candidate `.wasm` displaying `"v2: <count>"`.
#[derive(Bound)]
#[kind(name = "aether.ui.test.counter_screen")]
struct CounterScreenV2 {
    count: u32,
    ui: Screen,
}

crate::view! { CounterScreenV2, ui,
    Column { style: root_panel,
        Text { style: label_text, "v2: {self.count}" }
        Button { style: action_btn, click => self.increment(),
            Text { style: label_text, "Increment" }
        }
    }
}

impl Controls for CounterScreenV2 {}

#[crate::events]
impl CounterScreenV2 {
    fn increment(&mut self, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.count += 1;

        Ok(())
    }
}

#[actor(parent = Anywhere, key = u64, with(crate::screen))]
impl CounterScreenV2 {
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

/// Fake `Guests` runtime dispatching `COUNTER_V1_WASM` -> `CounterScreenV1` and `COUNTER_V2_WASM` -> `CounterScreenV2`.
struct VersionedGuests {
    v1_links: Links,
    v2_links: Links,
    loaded: Mutex<BTreeMap<BlobId, Vec<u8>>>,
}

impl VersionedGuests {
    fn new() -> Self {
        let v1_links = Links::default().with::<CounterScreenV1>();
        let v2_links = Links::default().with::<CounterScreenV2>();

        Self { v1_links, v2_links, loaded: Mutex::default() }
    }

    fn is_v2(&self, id: BlobId) -> bool {
        self.loaded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id)
            .is_some_and(|bytes| bytes.as_slice() == COUNTER_V2_WASM)
    }

    fn links_for(&self, id: BlobId) -> &Links {
        if self.is_v2(id) {
            &self.v2_links
        } else {
            &self.v1_links
        }
    }
}

impl Guests for VersionedGuests {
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
        let links = self.links_for(code);
        links.get(declared.name()).map(|link| {
            Arc::new(BlobType { blob: code, declared: aethereal_actor::DeclaredRef::from_static(link.declared) })
        })
    }

    fn named(&self, code: BlobId, kind: &KindName) -> Option<Arc<BlobType>> {
        let is_loaded = self.loaded.lock().unwrap_or_else(PoisonError::into_inner).contains_key(&code);
        if !is_loaded {
            return None;
        }
        let links = self.links_for(code);
        links.get(kind).map(|link| {
            Arc::new(BlobType { blob: code, declared: aethereal_actor::DeclaredRef::from_static(link.declared) })
        })
    }

    fn kinds(&self, code: BlobId) -> Vec<KindName> {
        let is_loaded = self.loaded.lock().unwrap_or_else(PoisonError::into_inner).contains_key(&code);
        if is_loaded {
            vec![COUNTER_KIND]
        } else {
            Vec::new()
        }
    }

    fn types(&self, code: BlobId) -> Option<Arc<[aethereal_actor::DeclaredRef]>> {
        let links = self.links_for(code);
        let declared = links.get(&COUNTER_KIND).map(|link| aethereal_actor::DeclaredRef::from_static(link.declared))?;

        Some(Arc::from([declared]))
    }

    fn begin(
        &self,
        code: &Bytes,
        made: &Arc<BlobType>,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        let links = self.links_for(code.id());
        let Some(link) = links.get(made.declared.name()) else {
            return Err(Refused::NotMade);
        };

        (link.begin)(config, birth)
    }
}

/// Minimal empty in-memory file storage so `Library` finishes starting cleanly.
#[derive(Default)]
struct EmptyStorage;

impl Storage for EmptyStorage {
    fn read<'a>(&'a self, _: Namespace, _: &'a FilePath, lent: Spares) -> Reading<'a> {
        Box::pin(future::ready(Read { bytes: Err(Unread::Missing), lent }))
    }

    fn read_range<'a>(&'a self, _: Namespace, _: &'a FilePath, _: ByteRange, lent: Spares) -> ReadingPart<'a> {
        Box::pin(future::ready(ReadPart { part: Err(Unread::Missing), lent }))
    }

    fn stat<'a>(&'a self, _: Namespace, _: &'a FilePath) -> Stating<'a> {
        Box::pin(future::ready(Err(Unread::Missing)))
    }

    fn write<'a>(&'a self, _: Namespace, _: &'a FilePath, _: Vec<u8>) -> Writing<'a> {
        Box::pin(future::ready(Err(Unwritten::Unavailable)))
    }

    fn append<'a>(&'a self, _: Namespace, _: &'a FilePath, _: Vec<u8>) -> Writing<'a> {
        Box::pin(future::ready(Err(Unwritten::Unavailable)))
    }

    fn remove<'a>(&'a self, _: Namespace, _: &'a FilePath) -> Removing<'a> {
        Box::pin(future::ready(Err(Unremoved::Missing)))
    }

    fn open_staged<'a>(&'a self, _: u64, _: Namespace, _: &'a FilePath) -> Writing<'a> {
        Box::pin(future::ready(Err(Unwritten::Unavailable)))
    }

    fn write_staged(&self, _: u64, _: Vec<u8>) -> Writing<'_> {
        Box::pin(future::ready(Err(Unwritten::Unavailable)))
    }

    fn commit_staged(&self, _: u64) -> Writing<'_> {
        Box::pin(future::ready(Err(Unwritten::Unavailable)))
    }

    fn discard_staged(&self, _: u64) -> Writing<'_> {
        Box::pin(future::ready(Ok(())))
    }

    fn list(&self, _: Namespace) -> Listing<'_> {
        Box::pin(future::ready(Ok(Vec::new())))
    }

    fn list_entries<'a>(&'a self, _: Namespace, _: Option<&'a FilePath>) -> ListingEntries<'a> {
        Box::pin(future::ready(Ok(Vec::new())))
    }
}

desk!(
    struct HeadlessSandboxDesk(HeadlessSandboxKept);
);

#[derive(Default)]
struct HeadlessSandboxKept {
    device: Option<wgpu::Device>,
    mappings: Option<Requests<Mapping>>,
    mapped: Option<Feed<Mapped>>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<HeadlessSandboxDesk> for Files {
    const SECTION: &'static str = "files";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, HeadlessSandboxDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), FilesConfig)?;

        Ok(())
    }
}

impl Bootstrap<HeadlessSandboxDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, HeadlessSandboxDesk, Self>) -> Result<(), Unbuilt> {
        let opening = Opening::new(cx.source(), cx.controller());
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        cx.host().ends.push(Box::new(hosting));

        Ok(())
    }
}

impl Bootstrap<HeadlessSandboxDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, HeadlessSandboxDesk, Self>) -> Result<(), Unbuilt> {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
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

fn sandbox_harness() -> Result<Harness<HeadlessSandboxDesk>, Unheard> {
    let guests = Arc::new(VersionedGuests::new());
    let settings = EngineSettings { read_limit: 1 << 20, mail_bytes: 0, blob_bytes: 1 << 24, ..Default::default() };
    let program = HeadlessSandboxDesk::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(guests)
        .with_engine(settings)
        .root::<Files>()
        .root::<Library>()
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Tools>()
        .root::<UiSandbox>();
    let services = Service::<dyn Storage>::of(Arc::new(EmptyStorage)).added_to(Services::none());
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))) as Arc<dyn Jobs>);
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    // Wait for Library to finish its startup listing of `Code` and become open.
    let library = harness.root::<Library>();
    let open = harness.ask(library, &aethereal_library::Defaults { modules: Vec::new() })?;
    let _ = harness.answer(open)?;
    harness.settle();

    // Publish v1 as the live head for `COUNTER_KIND`.
    let v1_blob = harness.put(COUNTER_V1_WASM.to_vec())?;
    let published = harness.ask(library, &PublishBytes { modules: vec![v1_blob] })?;
    let Answered::Yes(BytesPublished::Published { .. }) = harness.answer(published)? else {
        panic!("publishing CounterScreenV1 head succeeded");
    };
    harness.settle();

    Ok(harness)
}

fn pump_mappings(harness: &mut Harness<HeadlessSandboxDesk>) {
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
}

fn run_frames(harness: &mut Harness<HeadlessSandboxDesk>, count: usize) {
    for _ in 0..count {
        harness.advance(Duration::from_millis(16));
        harness.settle_blocking();
    }
}

fn decode_png_size(bytes: &[u8]) -> (u32, u32) {
    let decoder = png::Decoder::new(Cursor::new(bytes));
    let reader = decoder.read_info().expect("valid PNG header");
    let info = reader.info();

    (info.width, info.height)
}

fn call_tool_json<I: Plain, O: Plain>(
    harness: &mut Harness<HeadlessSandboxDesk>,
    tool: &str,
    input: &I,
) -> Result<Result<O, Str>, Unheard> {
    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("Tools answers ListTools");
    };
    let blob = harness.put(to_bytes(input)?)?;
    let asked = harness.ask(
        tools,
        &CallTool { tool: Str::copy_str(tool), revision: sheets.revision, input: blob, caller: Caller::Owner },
    )?;
    let outcome = match harness.answer(asked)? {
        Answered::Yes(Called::Output(bytes)) => {
            let data = harness.read(&bytes).map(<[u8]>::to_vec).unwrap_or_default();
            Ok(from_bytes::<O>(&data, &mut Budget::new(1 << 18))?)
        }
        Answered::Yes(Called::Refused(why)) => Err(why),
        other => Err(text!("unexpected answer: {other:?}")),
    };

    Ok(outcome)
}

fn find_button_path(snapshot: &ScreenInspected, label: &str) -> Str {
    snapshot
        .nodes
        .iter()
        .find(|node| node.interactive && node.text.as_str().contains(label))
        .unwrap_or_else(|| panic!("expected interactive node containing `{label}`, got {:?}", snapshot.nodes))
        .path
        .clone()
}

fn has_text(snapshot: &ScreenInspected, needle: &str) -> bool {
    snapshot.nodes.iter().any(|node| node.text.as_str().contains(needle))
}

#[test]
#[allow(clippy::too_many_lines, reason = "end-to-end sandbox lifecycle verification")]
fn sandbox_opens_inspects_drives_isolates_captures_and_closes_without_any_window() -> Result<(), Unheard> {
    // Catches offscreen Frame::Texture sandboxes failing to spawn without OS windows, bleeding state across two
    // instances of the same screen kind, failing GPU ReadBack -> PngEncoder PNG output, or leaking open slots on close.
    let mut harness = sandbox_harness()?;
    let manager = harness.root::<UiSandbox>();

    let open_a = harness.ask(
        manager,
        &OpenUiSandbox {
            kind: COUNTER_KIND,
            width: Some(640),
            height: Some(480),
            scale: Some(1.0),
            name: Some(PinName::new("alpha")),
        },
    )?;
    let Answered::Yes(UiSandboxReply::Opened(info_a)) = harness.answer(open_a)? else {
        panic!("opening sandbox A succeeded");
    };
    assert_eq!(info_a.width, 640);
    assert_eq!(info_a.height, 480);
    assert!(!info_a.locked_blob);

    let open_b = harness.ask(
        manager,
        &OpenUiSandbox {
            kind: COUNTER_KIND,
            width: Some(400),
            height: Some(300),
            scale: Some(1.0),
            name: Some(PinName::new("beta")),
        },
    )?;
    let Answered::Yes(UiSandboxReply::Opened(info_b)) = harness.answer(open_b)? else {
        panic!("opening sandbox B succeeded");
    };

    run_frames(&mut harness, 4);

    // Inspect both sandboxes before clicking: both start at `v1: 0`.
    let insp_a = harness.ask(
        manager,
        &InspectUiSandbox { sandbox_id: info_a.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap_a)) = harness.answer(insp_a)? else {
        panic!("inspect A succeeded");
    };
    assert!(has_text(&snap_a, "v1: 0"), "sandbox A starts at v1: 0: {:?}", snap_a.nodes);
    assert!(snap_a.nodes.iter().all(|node| node.visibility == NodeVisibility::Full));

    let inc_path = find_button_path(&snap_a, "Increment");

    // Click Increment in sandbox A only.
    let drive_a = harness.ask(
        manager,
        &DriveUiSandbox { sandbox_id: info_a.sandbox_id, action: SandboxAction::ClickPath { path: inc_path } },
    )?;
    let Answered::Yes(UiSandboxDriveReply::Applied(applied_a)) = harness.answer(drive_a)? else {
        panic!("drive A succeeded");
    };
    assert!(applied_a.applied);
    run_frames(&mut harness, 2);
    let insp_a_after = harness.ask(
        manager,
        &InspectUiSandbox { sandbox_id: info_a.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap_a_after)) = harness.answer(insp_a_after)? else {
        panic!("inspect A after click succeeded");
    };
    assert!(has_text(&snap_a_after, "v1: 1"), "sandbox A incremented to v1: 1: {:?}", snap_a_after.nodes);

    // Sandbox B of the exact same screen kind remains completely untouched at `v1: 0`.
    let insp_b = harness.ask(
        manager,
        &InspectUiSandbox { sandbox_id: info_b.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap_b)) = harness.answer(insp_b)? else {
        panic!("inspect B succeeded");
    };
    assert!(has_text(&snap_b, "v1: 0"), "sandbox B stayed isolated at v1: 0");

    // Run a Render cycle and capture sandbox A's offscreen texture as PNG (full and shrunk).
    run_frames(&mut harness, 1);
    let cap_full =
        harness.ask(manager, &CaptureUiSandbox { sandbox_id: info_a.sandbox_id, crop: None, longest: None })?;
    harness.settle();
    pump_mappings(&mut harness);
    let Answered::Yes(UiSandboxCaptureReply::Image { png, text }) = harness.answer(cap_full)? else {
        panic!("full sandbox capture returned PNG image");
    };
    let png_bytes = harness.read(&png).expect("PNG bytes readable").to_vec();
    assert_eq!(decode_png_size(&png_bytes), (640, 480));
    assert!(text.as_str().contains("640x480"), "caption: {text}");

    let cap_shrunk = harness.ask(
        manager,
        &CaptureUiSandbox {
            sandbox_id: info_a.sandbox_id,
            crop: Some(Crop::Region { x: 0, y: 0, width: 320, height: 240 }),
            longest: Some(128),
        },
    )?;
    harness.settle();
    pump_mappings(&mut harness);
    let Answered::Yes(UiSandboxCaptureReply::Image { png: shrunk_png, .. }) = harness.answer(cap_shrunk)? else {
        panic!("cropped shrunk capture returned PNG image");
    };
    let shrunk_bytes = harness.read(&shrunk_png).expect("shrunk PNG bytes readable").to_vec();
    assert_eq!(decode_png_size(&shrunk_bytes), (128, 96));

    // Close sandbox A and confirm only sandbox B remains listed.
    let close_a = harness.ask(manager, &CloseUiSandbox { sandbox_id: info_a.sandbox_id })?;
    let Answered::Yes(UiSandboxReply::Closed) = harness.answer(close_a)? else {
        panic!("close A succeeded");
    };
    harness.settle();

    let list_ask = harness.ask(manager, &ListUiSandboxes)?;
    let Answered::Yes(list) = harness.answer(list_ask)? else {
        panic!("list succeeded");
    };
    assert_eq!(list.sandboxes.len(), 1);
    assert_eq!(list.sandboxes[0].sandbox_id, info_b.sandbox_id);

    Ok(())
}

#[test]
fn sandbox_stages_and_locks_unpromoted_wasm_blob_without_moving_live_heads() -> Result<(), Unheard> {
    // Catches `StageBytes` accidentally publishing a live head, or `Origin::Locked` guests getting downgraded back to
    // the live head by `engine/upgrade.rs` on subsequent steps.
    let mut harness = sandbox_harness()?;
    let manager = harness.root::<UiSandbox>();

    // Open a head sandbox (v1).
    let open_head = harness.ask(
        manager,
        &OpenUiSandbox { kind: COUNTER_KIND, width: Some(320), height: Some(240), scale: None, name: None },
    )?;
    let Answered::Yes(UiSandboxReply::Opened(head_info)) = harness.answer(open_head)? else {
        panic!("head sandbox opened");
    };
    assert!(!head_info.locked_blob);

    // Open an unpromoted candidate v2 blob sandbox.
    let v2_blob = harness.put(COUNTER_V2_WASM.to_vec())?;
    let open_v2 = harness.ask(
        manager,
        &OpenUiSandboxBlob {
            kind: COUNTER_KIND,
            module: v2_blob,
            width: Some(320),
            height: Some(240),
            scale: None,
            name: Some(PinName::new("candidate-v2")),
        },
    )?;
    let Answered::Yes(UiSandboxReply::Opened(v2_info)) = harness.answer(open_v2)? else {
        panic!("unpromoted v2 blob sandbox opened");
    };
    assert!(v2_info.locked_blob);

    // Run multiple full frames so Prepare lays out v2 and any head-upgrade sweep would run if `Code::Locked` were not isolated.
    run_frames(&mut harness, 4);

    // Verify v2 sandbox is STILL running v2 (`"v2: 0"`), NOT downgraded to v1!
    let insp_v2 = harness.ask(
        manager,
        &InspectUiSandbox { sandbox_id: v2_info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap_v2)) = harness.answer(insp_v2)? else {
        panic!("inspect v2 succeeded");
    };
    assert!(has_text(&snap_v2, "v2: 0"), "pinned candidate stayed on v2: {:?}", snap_v2.nodes);

    // Click Increment on v2 -> `"v2: 1"`.
    let v2_inc = find_button_path(&snap_v2, "Increment");
    let drive_v2 = harness.ask(
        manager,
        &DriveUiSandbox { sandbox_id: v2_info.sandbox_id, action: SandboxAction::ClickPath { path: v2_inc } },
    )?;
    let Answered::Yes(UiSandboxDriveReply::Applied(applied_v2)) = harness.answer(drive_v2)? else {
        panic!("drive v2 succeeded");
    };
    assert!(applied_v2.applied);
    run_frames(&mut harness, 2);
    let insp_v2_after = harness.ask(
        manager,
        &InspectUiSandbox { sandbox_id: v2_info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap_v2_after)) = harness.answer(insp_v2_after)? else {
        panic!("inspect v2 after click succeeded");
    };
    assert!(has_text(&snap_v2_after, "v2: 1"), "v2 incremented to v2: 1: {:?}", snap_v2_after.nodes);

    // Verify opening a brand new head sandbox STILL spawns v1 (live head was NEVER moved!).
    let open_head_after = harness.ask(
        manager,
        &OpenUiSandbox { kind: COUNTER_KIND, width: Some(320), height: Some(240), scale: None, name: None },
    )?;
    let Answered::Yes(UiSandboxReply::Opened(head_after)) = harness.answer(open_head_after)? else {
        panic!("second head sandbox opened");
    };
    run_frames(&mut harness, 4);
    let insp_after = harness.ask(
        manager,
        &InspectUiSandbox { sandbox_id: head_after.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap_after)) = harness.answer(insp_after)? else {
        panic!("inspect second head succeeded");
    };
    assert!(has_text(&snap_after, "v1: 0"), "Library live head remained v1: {:?}", snap_after.nodes);

    // Unfit blob is cleanly refused without crashing or leaking slots.
    let bad_blob = harness.put(UNFIT_WASM.to_vec())?;
    let open_bad = harness.ask(
        manager,
        &OpenUiSandboxBlob {
            kind: COUNTER_KIND,
            module: bad_blob,
            width: Some(320),
            height: Some(240),
            scale: None,
            name: None,
        },
    )?;
    let Answered::Yes(UiSandboxReply::Refused(why)) = harness.answer(open_bad)? else {
        panic!("unfit blob should be refused");
    };
    assert!(why.as_str().contains("refused"), "unexpected refusal: {why}");

    Ok(())
}

#[test]
fn sandbox_enforces_vram_cap_and_reclaims_slot_on_self_close() -> Result<(), Unheard> {
    // Catches exceeding `DEFAULT_MAX_SANDBOXES` VRAM slots or leaking a slot when a sandboxed screen closes itself.
    let mut harness = sandbox_harness()?;
    let manager = harness.root::<UiSandbox>();

    let mut opened = Vec::new();
    for _ in 0..DEFAULT_MAX_SANDBOXES {
        let ask = harness.ask(
            manager,
            &OpenUiSandbox { kind: COUNTER_KIND, width: Some(256), height: Some(256), scale: None, name: None },
        )?;
        let Answered::Yes(UiSandboxReply::Opened(info)) = harness.answer(ask)? else {
            panic!("opening sandbox within cap succeeded");
        };
        opened.push(info);
    }

    // 5th open exceeds `DEFAULT_MAX_SANDBOXES = 4` and is refused.
    let overflow = harness.ask(
        manager,
        &OpenUiSandbox { kind: COUNTER_KIND, width: Some(256), height: Some(256), scale: None, name: None },
    )?;
    let Answered::Yes(UiSandboxReply::Refused(why)) = harness.answer(overflow)? else {
        panic!("5th sandbox should be refused by cap");
    };
    assert!(why.as_str().contains("limit reached"), "unexpected cap message: {why}");

    run_frames(&mut harness, 4);

    // Click "Self Close" inside sandbox 0 so the screen ends itself without `close_ui_sandbox`.
    let insp = harness.ask(
        manager,
        &InspectUiSandbox { sandbox_id: opened[0].sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?;
    let Answered::Yes(UiSandboxInspectReply::Inspected(snap)) = harness.answer(insp)? else {
        panic!("inspect succeeded");
    };
    let quit_path = find_button_path(&snap, "Self Close");
    let drive = harness.ask(
        manager,
        &DriveUiSandbox { sandbox_id: opened[0].sandbox_id, action: SandboxAction::ClickPath { path: quit_path } },
    )?;
    let _ = harness.answer(drive)?;
    harness.settle();

    // The dead sandbox's slot was reclaimed automatically, so opening another succeeds.
    let replacement = harness.ask(
        manager,
        &OpenUiSandbox { kind: COUNTER_KIND, width: Some(256), height: Some(256), scale: None, name: None },
    )?;
    let Answered::Yes(UiSandboxReply::Opened(_)) = harness.answer(replacement)? else {
        panic!("slot reclaimed after sandboxed screen self-closed");
    };

    Ok(())
}

#[test]
fn sandbox_tools_worker_serves_all_six_mcp_tools() -> Result<(), Unheard> {
    // Catches broken ToolSpec wiring, wrong tool names, or capture_ui_sandbox failing to return `Called::Image`.
    let mut harness = sandbox_harness()?;

    let info: SandboxInfo = call_tool_json(
        &mut harness,
        <OpenUiSandbox as ToolSpec>::NAME,
        &OpenUiSandbox { kind: COUNTER_KIND, width: Some(320), height: Some(200), scale: None, name: None },
    )?
    .expect("open_ui_sandbox via Tools");

    let list: UiSandboxList = call_tool_json(&mut harness, <ListUiSandboxes as ToolSpec>::NAME, &ListUiSandboxes)?
        .expect("list_ui_sandboxes via Tools");
    assert_eq!(list.sandboxes.len(), 1);

    run_frames(&mut harness, 4);

    let snap: ScreenInspected = call_tool_json(
        &mut harness,
        <InspectUiSandbox as ToolSpec>::NAME,
        &InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?
    .expect("inspect_ui_sandbox via Tools");
    let inc_path = find_button_path(&snap, "Increment");

    let applied: SandboxInputApplied = call_tool_json(
        &mut harness,
        <DriveUiSandbox as ToolSpec>::NAME,
        &DriveUiSandbox { sandbox_id: info.sandbox_id, action: SandboxAction::ClickPath { path: inc_path } },
    )?
    .expect("sandbox_input via Tools");
    assert!(applied.applied);
    run_frames(&mut harness, 2);
    let snap_after: ScreenInspected = call_tool_json(
        &mut harness,
        <InspectUiSandbox as ToolSpec>::NAME,
        &InspectUiSandbox { sandbox_id: info.sandbox_id, focus_path: None, include_non_interactive: Some(true) },
    )?
    .expect("inspect_ui_sandbox after click via Tools");
    assert!(has_text(&snap_after, "v1: 1"));

    // Step Render and call capture_ui_sandbox via Tools -> expects `Called::Image`.
    run_frames(&mut harness, 1);
    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("ListTools succeeded");
    };
    let cap_input =
        harness.put(to_bytes(&CaptureUiSandbox { sandbox_id: info.sandbox_id, crop: None, longest: Some(160) })?)?;
    let cap_ask = harness.ask(
        tools,
        &CallTool {
            tool: Str::copy_str(<CaptureUiSandbox as ToolSpec>::NAME),
            revision: sheets.revision,
            input: cap_input,
            caller: Caller::Owner,
        },
    )?;
    harness.settle();
    pump_mappings(&mut harness);
    let Answered::Yes(Called::Image { png, .. }) = harness.answer(cap_ask)? else {
        panic!("capture_ui_sandbox via Tools returned Called::Image");
    };
    let png_bytes = harness.read(&png).expect("PNG bytes").to_vec();
    assert_eq!(decode_png_size(&png_bytes), (160, 100));

    let _: Done = call_tool_json(
        &mut harness,
        <CloseUiSandbox as ToolSpec>::NAME,
        &CloseUiSandbox { sandbox_id: info.sandbox_id },
    )?
    .expect("close_ui_sandbox via Tools");

    Ok(())
}

desk!(
    struct RealGpuSandboxDesk(RealGpuSandboxKept);
);

#[derive(Default)]
struct RealGpuSandboxKept {
    skipped: bool,
    device: Option<wgpu::Device>,
    mappings: Option<Requests<Mapping>>,
    mapped: Option<Feed<Mapped>>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<RealGpuSandboxDesk> for Files {
    const SECTION: &'static str = "files";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, RealGpuSandboxDesk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), FilesConfig)?;

        Ok(())
    }
}

impl Bootstrap<RealGpuSandboxDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, RealGpuSandboxDesk, Self>) -> Result<(), Unbuilt> {
        let opening = Opening::new(cx.source(), cx.controller());
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;
        cx.host().ends.push(Box::new(hosting));

        Ok(())
    }
}

impl Bootstrap<RealGpuSandboxDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, RealGpuSandboxDesk, Self>) -> Result<(), Unbuilt> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).ok();
        let requested = adapter
            .and_then(|adapter| pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok());
        let (device, queue, skipped) = if let Some((device, queue)) = requested {
            (device, queue, false)
        } else {
            let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
            (device, queue, true)
        };
        cx.host().skipped = skipped;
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

#[test]
fn on_a_gpu_offscreen_sandbox_renders_real_ui_pixels_with_zero_windows() -> Result<(), Unheard> {
    // Catches an offscreen Frame::Texture sandbox whose DrawList or Interface pass is never executed on the GPU,
    // leaving the captured PNG completely black even when a real GPU adapter is available.
    let guests = Arc::new(VersionedGuests::new());
    let settings = EngineSettings { read_limit: 1 << 20, mail_bytes: 0, blob_bytes: 1 << 24, ..Default::default() };
    let program = RealGpuSandboxDesk::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(guests)
        .with_engine(settings)
        .root::<Files>()
        .root::<Library>()
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Tools>()
        .root::<UiSandbox>();
    let services = Service::<dyn Storage>::of(Arc::new(EmptyStorage)).added_to(Services::none());
    let mut harness = Harness::of(program)?;
    if harness.host().kept().skipped {
        return Ok(());
    }
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))) as Arc<dyn Jobs>);
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

    let library = harness.root::<Library>();
    let open = harness.ask(library, &aethereal_library::Defaults { modules: Vec::new() })?;
    let _ = harness.answer(open)?;
    harness.settle();

    let v1_blob = harness.put(COUNTER_V1_WASM.to_vec())?;
    let published = harness.ask(library, &PublishBytes { modules: vec![v1_blob] })?;
    let Answered::Yes(BytesPublished::Published { .. }) = harness.answer(published)? else {
        panic!("publishing CounterScreenV1 head succeeded");
    };
    harness.settle();

    let manager = harness.root::<UiSandbox>();
    let opened = harness.ask(
        manager,
        &OpenUiSandbox { kind: COUNTER_KIND, width: Some(320), height: Some(200), scale: Some(1.0), name: None },
    )?;
    let Answered::Yes(UiSandboxReply::Opened(info)) = harness.answer(opened)? else {
        panic!("real-GPU sandbox opened");
    };

    for _ in 0..5 {
        harness.advance(Duration::from_millis(16));
        harness.settle_blocking();
    }

    let cap = harness.ask(manager, &CaptureUiSandbox { sandbox_id: info.sandbox_id, crop: None, longest: None })?;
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

    let Answered::Yes(UiSandboxCaptureReply::Image { png, .. }) = harness.answer(cap)? else {
        panic!("real-GPU capture returned PNG");
    };
    let png_bytes = harness.read(&png).expect("PNG bytes").to_vec();
    let decoder = png::Decoder::new(Cursor::new(&png_bytes));
    let mut reader = decoder.read_info().expect("valid PNG");
    let buf_size = reader.output_buffer_size().expect("PNG buffer size");
    let mut pixels = vec![0_u8; buf_size];
    let frame_info = reader.next_frame(&mut pixels).expect("PNG decoded");
    assert_eq!((frame_info.width, frame_info.height), (320, 200));

    // Verify rendered panel/button pixels are non-black (action_btn is rgb(42, 110, 210), root_panel is rgb(18, 22, 30)).
    let rgb = &pixels[..frame_info.buffer_size()];
    let has_blue_button = rgb.chunks_exact(3).any(|px| px[2] > 150 && px[1] > 70 && px[0] < 80);
    let has_panel_bg = rgb.chunks_exact(3).any(|px| px[0] > 10 && px[2] > 20);
    assert!(has_panel_bg, "expected rendered panel background pixels in offscreen PNG");
    assert!(has_blue_button, "expected rendered blue button pixels in offscreen PNG");

    Ok(())
}

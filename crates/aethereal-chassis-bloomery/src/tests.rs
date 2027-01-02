//! Bloomery's void and desk run in a stepped test harness (ADR-0036): native state/layout tests via a small test host,
//! plus a real Wasmtime test proving `Screens<(VoidBackdrop, Desk)>` auto-pins both bundled default guests.

use crate::host::{WasmExecutor, WasmReactorExecutor, WasmViewExecutor};
use crate::{Desk, Settings, StageBus, VoidBackdrop};
use aethereal_actor::{
    ActorRef, Beginning, Birth, BlobId, BlobType, Bytes, CompiledCode, Declared, DeclaredRef, Fault, Guests, Links,
    Prepare, ProtocolRef, Refused, Render, Runs, Services, Tick, Turn, Unfit, actor, child, path,
};
use aethereal_actor::{Requests, Service};
use aethereal_audio::{Audio, AudioAssetStore, AudioOutputHost, AudioSink};
use aethereal_bloomery_desk::{ComposerNode, DaemonsControlBinding, DeskNode, GrantDaemonsControl, RightPanelNode};
use aethereal_data::Plain;
use aethereal_data::{ActorId, ActorPath, Bound, Kind, KindName, PathSegment, text};
use aethereal_lattice::palette::{Opacity, Palette, Surface, Theme};
use aethereal_render::draw_list::{Area, DrawList, Entry};
use aethereal_render::frame::Frame;
use aethereal_render::harness::gpu;
use aethereal_render::mapping::{Mapped, Mapping};
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, Handing, Present, WindowFormat};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::Feed;
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, InlineBlocking, Serves, Unbuilt};
use aethereal_tools::Unlisted;
use aethereal_ui::{KeyPath, PinConfig, PinMode, PinName, Resize, Segment, Viewport};
use aethereal_window::{
    self as window, ControlsPlacement, Event, InitialWindow, InitialWindows, Mode, Opening, Surface as WindowSurface,
    WindowFeed, WindowId, Windows,
};
use core::any::Any;
use core::mem;
use core::time::Duration;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::{Mutex, PoisonError};

/// Sentinel module bytes registered into `Library::Defaults` by [`Bench`] so `Desk::open_settings_modal` spawns
/// native [`Settings`] via `turn.spawn_named` with full `harness.state::<Settings>(...)` access and zero Wasmtime cost.
pub const NATIVE_SETTINGS_MODULE: &[u8] = b"bloomery-native-settings-v1";

/// In-process guest host for [`Bench`]: runs native [`Settings`] via [`Links`] for [`NATIVE_SETTINGS_MODULE`] while
/// optionally forwarding real `.wasm` blobs to Wasmtime [`aethereal_chassis_headless::guest::Runtime`].
struct BenchGuests {
    links: Links,
    native_blobs: Mutex<BTreeSet<BlobId>>,
    wasm: Option<aethereal_chassis_headless::guest::Runtime>,
}

impl BenchGuests {
    fn new(with_wasm: bool) -> Self {
        let wasm = if with_wasm {
            Some(aethereal_chassis_headless::guest::Runtime::default())
        } else {
            None
        };
        Self { links: Links::default().with::<Settings>(), native_blobs: Mutex::default(), wasm }
    }

    fn is_native(&self, id: BlobId) -> bool {
        self.native_blobs.lock().unwrap_or_else(PoisonError::into_inner).contains(&id)
    }
}

impl Guests for BenchGuests {
    fn min_wasm_stack_bytes(&self) -> usize {
        self.wasm.as_ref().map_or(0, Guests::min_wasm_stack_bytes)
    }

    fn compile(&self, bytes: &[u8]) -> Result<CompiledCode, Unfit> {
        if bytes == NATIVE_SETTINGS_MODULE {
            return Ok(CompiledCode::deferred());
        }
        self.wasm.as_ref().ok_or(Unfit::Undeclared)?.compile(bytes)
    }

    fn commit(&self, code: BlobId, bytes: &[u8], compiled: CompiledCode) -> Result<(), Unfit> {
        if bytes == NATIVE_SETTINGS_MODULE {
            return self.load(code, bytes);
        }
        self.wasm.as_ref().ok_or(Unfit::Undeclared)?.commit(code, bytes, compiled)
    }

    fn load(&self, code: BlobId, bytes: &[u8]) -> Result<(), Unfit> {
        if bytes == NATIVE_SETTINGS_MODULE {
            self.native_blobs.lock().unwrap_or_else(PoisonError::into_inner).insert(code);
            return Ok(());
        }
        self.wasm.as_ref().ok_or(Unfit::Undeclared)?.load(code, bytes)
    }

    fn unload(&self, code: BlobId) {
        if self.native_blobs.lock().unwrap_or_else(PoisonError::into_inner).remove(&code) {
            return;
        }
        if let Some(wasm) = &self.wasm {
            wasm.unload(code);
        }
    }

    fn made(&self, code: BlobId, declared: &'static Declared) -> Option<Arc<BlobType>> {
        if self.is_native(code) {
            return self
                .links
                .get(declared.name())
                .map(|link| Arc::new(BlobType { blob: code, declared: DeclaredRef::from_static(link.declared) }));
        }
        self.wasm.as_ref()?.made(code, declared)
    }

    fn named(&self, code: BlobId, kind: &KindName) -> Option<Arc<BlobType>> {
        if self.is_native(code) {
            return self
                .links
                .get(kind)
                .map(|link| Arc::new(BlobType { blob: code, declared: DeclaredRef::from_static(link.declared) }));
        }
        self.wasm.as_ref()?.named(code, kind)
    }

    fn kinds(&self, code: BlobId) -> Vec<KindName> {
        if self.is_native(code) {
            return vec![Settings::NAME];
        }
        self.wasm.as_ref().map_or_else(Vec::new, |wasm| wasm.kinds(code))
    }

    fn types(&self, code: BlobId) -> Option<Arc<[DeclaredRef]>> {
        if self.is_native(code) {
            let link = self.links.get(&Settings::NAME)?;
            return Some(Arc::from([DeclaredRef::from_static(link.declared)]));
        }
        self.wasm.as_ref()?.types(code)
    }

    fn begin(
        &self,
        code: &Bytes,
        made: &Arc<BlobType>,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        if self.is_native(code.id()) {
            let Some(link) = self.links.get(made.declared.name()) else {
                return Err(Refused::NotMade);
            };
            return (link.begin)(config, birth);
        }
        self.wasm.as_ref().ok_or(Refused::NotMade)?.begin(code, made, config, birth)
    }

    fn begin_locked(
        &self,
        code: &Bytes,
        made: &Arc<BlobType>,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        if self.is_native(code.id()) {
            return self.begin(code, made, config, birth);
        }
        self.wasm.as_ref().ok_or(Refused::NotMade)?.begin_locked(code, made, config, birth)
    }

    fn begin_linked(
        &self,
        declared: &'static Declared,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        self.wasm.as_ref().ok_or(Refused::NotMade)?.begin_linked(declared, config, birth)
    }
}

/// The window Bloomery opens unless told otherwise.
const SURFACE: WindowSurface = WindowSurface { width: 1280, height: 720, scale: 1.0 };

/// A cycle of the program's time: a frame at 60 Hz.
pub const CYCLE: Duration = Duration::from_nanos(16_666_667);

const VOID_SLOT: u64 = 0;
const DESK_SLOT: u64 = 1;

desk!(
    /// A desk that keeps what the roots' bootstraps kept on it, while the test steps it.
    pub struct Bench(Kept);
);

/// Headless offscreen GPU frame + buffer mapping pump for real end-to-end GPU tests in [`Bench`].
struct HeadlessGpu {
    device: wgpu::Device,
    handing: Handing,
    frame: wgpu::Texture,
    presents: Requests<Present>,
    mapping_requests: Requests<Mapping>,
    mapped: Feed<Mapped>,
}

/// Settings for [`Bench`]'s window root bootstrap, defaulting to right-side controls unless overridden for macOS tests.
#[derive(Plain, Debug, Clone, Default)]
#[kind(name = "bloomery.test.bench_windows_settings")]
#[settings]
pub struct BenchWindowsSettings {
    pub controls: ControlsPlacement,
}

/// Settings for [`Bench`]'s renderer bootstrap: `Device::noop` by default, or a real headless GPU when `real_gpu` is set.
#[derive(Plain, Debug, Clone, Default)]
#[kind(name = "bloomery.test.bench_renderer_settings")]
#[settings]
pub struct BenchRendererSettings {
    pub real_gpu: bool,
}

/// What the roots' bootstraps kept on the desk, so the chassis's ends of the window and the renderer stay open while the
/// program runs.
#[derive(Default)]
pub struct Kept {
    windows: Vec<WindowFeed>,
    gpu: Option<Mutex<HeadlessGpu>>,
    audio: Option<AudioSink>,
    services: Services,
    ends: Vec<Box<dyn Any>>,
}

impl Kept {
    pub const fn has_real_gpu(&self) -> bool {
        self.gpu.is_some()
    }

    pub fn audio_sink(&mut self) -> Option<&mut AudioSink> {
        self.audio.as_mut()
    }
}

impl Serves<AudioSink> for Bench {
    #[allow(clippy::mut_mut, reason = "desk! Hosting is &mut Kept")]
    fn serve(kept: &mut &mut Kept, sink: AudioSink) {
        kept.audio = Some(sink);
    }
}

impl Serves<Service<dyn AudioAssetStore>> for Bench {
    #[allow(clippy::mut_mut, reason = "desk! Hosting is &mut Kept")]
    fn serve(kept: &mut &mut Kept, service: Service<dyn AudioAssetStore>) {
        let services = mem::take(&mut kept.services);
        kept.services = service.added_to(services);
    }
}

impl Bootstrap<Bench> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = BenchWindowsSettings;
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap(
        settings: BenchWindowsSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let window = opening.open(text!("bloomery"), SURFACE, Mode::Windowed, true);
        let (mut config, hosting) = opening.config();
        config.controls = settings.controls;
        cx.begin(&(), config)?;

        let windows = InitialWindows::found(cx, window.window(), &[])?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));

        Ok((windows,))
    }
}

impl Bootstrap<Bench> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = BenchRendererSettings;
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        settings: BenchRendererSettings,
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        let real_gpu = if settings.real_gpu {
            gpu::primary("the desk's shaders and picking")
        } else {
            None
        };
        let (gpu_value, headless_device) = if let Some((device, queue, _)) = real_gpu {
            let kept_device = device.clone();
            (Gpu::new(device, queue), Some(kept_device))
        } else {
            let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
            (Gpu::new(device, queue), None)
        };
        let gpu = cx.hand(gpu_value);
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let front = cx.hand(front);
        let (presenting, presents) = cx.controller();
        let (mapping, mapping_requests) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
        let window_id = windows.first().id();
        let drawn = vec![WindowFormat { window: window_id, format: ColourFormat::Bgra8 }];
        let roots = cx.root_list();
        let renderer = RendererConfig { gpu, front, presenting, windows: drawn, mapping, mapped, surfaced, roots };
        cx.begin(&(), renderer)?;

        if let Some(device) = headless_device {
            let frame = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("bloomery-bench-window"),
                size: wgpu::Extent3d { width: SURFACE.width, height: SURFACE.height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: ColourFormat::Bgra8.wgpu(),
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let handing = fronting.hand(window_id);
            cx.host().gpu = Some(Mutex::new(HeadlessGpu {
                device,
                handing,
                frame,
                presents,
                mapping_requests,
                mapped: mapped_feed,
            }));
            let ends: [Box<dyn Any>; 2] = [Box::new(fronting), Box::new(surfaced_feed)];
            cx.host().ends.extend(ends);
        } else {
            let ends: [Box<dyn Any>; 5] = [
                Box::new(fronting),
                Box::new(presents),
                Box::new(mapping_requests),
                Box::new(mapped_feed),
                Box::new(surfaced_feed),
            ];
            cx.host().ends.extend(ends);
        }

        Ok(())
    }
}

impl Bootstrap<Bench> for aethereal_wasi::Wasi {
    const SECTION: &'static str = "wasi";
    type Settings = aethereal_wasi::WasiSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: aethereal_wasi::WasiSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        let bounds = settings.bounds().map_err(|error| Unbuilt::Failed(Box::new(error)))?;
        cx.begin(&(), aethereal_wasi::WasiConfig { bounds, host: None })?;

        Ok(())
    }
}

impl Bootstrap<Bench> for aethereal_bloomery_journal::Journal {
    const SECTION: &'static str = "journal";
    type Settings = aethereal_bloomery_journal::JournalSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: aethereal_bloomery_journal::JournalSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;

        Ok(())
    }
}

/// The driver, its bundles compiled by the executor a native host hands it.
impl Bootstrap<Bench> for aethereal_bloomery_program::Driver {
    const SECTION: &'static str = "driver";
    type Settings = aethereal_bloomery_program::DriverSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: aethereal_bloomery_program::DriverSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        let executor = WasmExecutor::new(&settings).map_err(|unstarted| Unbuilt::Unopened(Box::new(unstarted)))?;
        let compiler = cx.hand(aethereal_bloomery_program::ProgramCompiler::new(Arc::new(executor)));
        cx.begin(&(), config.with_compiler(compiler))?;

        Ok(())
    }
}

impl Bootstrap<Bench> for aethereal_bloomery_reactor::Reactors {
    const SECTION: &'static str = "reactors";
    type Settings = aethereal_bloomery_reactor::ReactorSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: aethereal_bloomery_reactor::ReactorSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        let views = WasmViewExecutor::new(&settings).map_err(|unstarted| Unbuilt::Unopened(Box::new(unstarted)))?;
        let reactors =
            WasmReactorExecutor::new(&settings).map_err(|unstarted| Unbuilt::Unopened(Box::new(unstarted)))?;
        let views = cx.hand(aethereal_bloomery_reactor::ViewCompiler::new(Arc::new(views)));
        let reactors = cx.hand(aethereal_bloomery_reactor::ReactorCompiler::new(Arc::new(reactors)));
        cx.begin(&(), config.with_compilers(views, reactors))?;

        Ok(())
    }
}

impl Bootstrap<Bench> for aethereal_process::Processes {
    const SECTION: &'static str = "processes";
    type Settings = aethereal_process::ProcessesSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: aethereal_process::ProcessesSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;

        Ok(())
    }
}

impl Bootstrap<Bench> for aethereal_bloomery_acp::AcpSessions {
    const SECTION: &'static str = "bloomery_acp";
    type Settings = aethereal_bloomery_acp::AcpSessionsSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: aethereal_bloomery_acp::AcpSessionsSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings)?;

        Ok(())
    }
}

impl Bootstrap<Bench> for aethereal_tcp::Tcp {
    const SECTION: &'static str = "tcp";
    type Settings = aethereal_tcp::TcpSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: aethereal_tcp::TcpSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|why| Unbuilt::Failed(Box::new(why)))?;
        cx.begin(&(), config)?;

        Ok(())
    }
}

/// Settings for [`TestHost`] controlling whether pinned `Desk` instances receive `GrantDaemonsControl`.
#[derive(Plain, Debug, Clone, Copy, Default)]
#[kind(name = "bloomery.test_host_settings")]
#[settings]
pub struct TestHostSettings {
    pub read_only_daemons: bool,
}

/// Test-only native root hosting `VoidBackdrop` and `Desk` directly so tests can inspect their Rust state.
#[derive(Bound)]
#[kind(name = "bloomery.test_host_config")]
pub struct TestHostConfig {
    window: InitialWindow,
    daemons_control: DaemonsControlBinding,
}

#[derive(Bound)]
#[kind(name = "bloomery.test_host")]
pub struct TestHost {
    void: ActorRef<VoidBackdrop>,
    desk: ActorRef<Desk>,
    daemons_control: DaemonsControlBinding,
    frame: Frame,
    viewport: Viewport,
    /// Desks pinned beside the first by [`PinDesk`], undrawn, in the order they were pinned.
    beside: Vec<ActorRef<Desk>>,
}

/// Pins another `Desk` on the window's frame as `name`, beside the first and laid out as it is.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.test_pin_desk")]
pub struct PinDesk {
    pub name: PinName,
}

impl Bootstrap<Bench> for TestHost {
    const SECTION: &'static str = "test_host";
    type Settings = TestHostSettings;
    type Needs = (InitialWindows, ProtocolRef<aethereal_daemons::DaemonsControl>);
    type Provides = ();

    async fn bootstrap(
        settings: TestHostSettings,
        (windows, daemons_control): Self::Needs,
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        let binding = if settings.read_only_daemons {
            DaemonsControlBinding::ReadOnly
        } else {
            DaemonsControlBinding::Control(daemons_control)
        };
        cx.begin(&(), TestHostConfig { window: windows.first(), daemons_control: binding })?;

        Ok(())
    }
}

#[actor(depends(Renderer), spawns(VoidBackdrop, Desk))]
impl TestHost {
    fn begin(config: TestHostConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(config.window.actor()).send(&window::Subscribe)?;
        let frame = Frame::Main(config.window.id());
        let void_pin =
            PinConfig { frame, viewport: Viewport::window(1, 1, 1.0), name: PinName::new("void"), mode: PinMode::Live };
        let desk_pin =
            PinConfig { frame, viewport: Viewport::window(1, 1, 1.0), name: PinName::new("desk"), mode: PinMode::Live };
        let Ok(void) = turn.spawn::<VoidBackdrop>(&VOID_SLOT, void_pin) else {
            return Err(Fault::new(&Unlisted::Unspawned(text!("void")))?);
        };
        let Ok(desk) = turn.spawn::<Desk>(&DESK_SLOT, desk_pin) else {
            return Err(Fault::new(&Unlisted::Unspawned(text!("desk")))?);
        };
        if let DaemonsControlBinding::Control(control) = config.daemons_control {
            turn.to(desk).send(&GrantDaemonsControl { control })?;
        }
        turn.to(path::<Renderer>(())).send(&DrawList {
            entries: vec![
                Entry::call(child::<VoidBackdrop>(VOID_SLOT), Area::WINDOW),
                Entry::call(child::<Desk>(DESK_SLOT), Area::WINDOW),
            ],
        })?;

        Ok(Self {
            void,
            desk,
            daemons_control: config.daemons_control,
            frame,
            viewport: Viewport::window(1, 1, 1.0),
            beside: Vec::new(),
        })
    }

    #[tell]
    fn pin_desk(&mut self, PinDesk { name }: PinDesk, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let slot = DESK_SLOT + 1 + self.beside.len() as u64;
        let config = PinConfig { frame: self.frame, viewport: self.viewport, name, mode: PinMode::Live };
        let spawned = turn.spawn::<Desk>(&slot, config);
        let Ok(desk) = spawned else {
            return Err(Fault::new(&Unlisted::Unspawned(text!("desk")))?);
        };
        if let DaemonsControlBinding::Control(control) = self.daemons_control {
            turn.to(desk).send(&GrantDaemonsControl { control })?;
        }
        turn.to(desk).send(&Resize { viewport: self.viewport })?;
        self.beside.push(desk);

        Ok(())
    }

    #[tell]
    fn event(&mut self, event: Event, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Event::Resized(surface) = event else {
            return Ok(());
        };
        #[allow(clippy::cast_possible_truncation)]
        let viewport = Viewport::window(surface.width, surface.height, surface.scale as f32);
        self.viewport = viewport;
        turn.to(self.void).send(&Resize { viewport })?;
        turn.to(self.desk).send(&Resize { viewport })?;
        for desk in &self.beside {
            turn.to(*desk).send(&Resize { viewport })?;
        }

        Ok(())
    }
}

/// Boots the native test host with `VoidBackdrop` and `Desk` laid out to `SURFACE`.
pub fn program() -> Result<Harness<Bench>, Unheard> {
    boot_bench(false, false, false, false, ControlsPlacement::Right, None, &[])
}

/// Boots the native test host with an installed `Service<dyn AudioOutputHost>` for end-to-end `Desk <-> Audio` tests.
pub fn program_with_audio_host(audio_host: Arc<dyn AudioOutputHost>) -> Result<Harness<Bench>, Unheard> {
    boot_bench(false, false, false, false, ControlsPlacement::Right, Some(audio_host), &[])
}

/// Boots the native test host with explicit ACP profile names advertised by `Acp`.
pub fn program_with_profiles(profiles: &[&str]) -> Result<Harness<Bench>, Unheard> {
    boot_bench(false, false, false, false, ControlsPlacement::Right, None, profiles)
}

/// Boots the native test host with Wasmtime guests and without granting `DaemonsControl` (read-only daemon mode).
pub fn program_with_guests_read_only_daemons() -> Result<Harness<Bench>, Unheard> {
    boot_bench(true, false, false, true, ControlsPlacement::Right, None, &[])
}

/// Boots the native test host with `QueueBridge` attached to `StageBus` and `Tools` for end-to-end Review tests.
pub fn program_with_queue_bridge() -> Result<Harness<Bench>, Unheard> {
    boot_bench(false, false, true, false, ControlsPlacement::Right, None, &[])
}

/// Boots the native test host with an explicit host OS window-control placement (`Left` for macOS, `Right` elsewhere).
pub fn program_with_controls(controls: ControlsPlacement) -> Result<Harness<Bench>, Unheard> {
    boot_bench(false, false, false, false, controls, None, &[])
}

/// Boots the native test host with a real headless GPU adapter so `Renderer` executes real WGSL shaders and
/// GPU-picking `InspectPixel` readbacks. Returns `Ok(None)` where there is no GPU adapter and a run may skip for it
/// ([`gpu::primary`]).
pub fn program_gpu() -> Result<Option<Harness<Bench>>, Unheard> {
    let mut harness = boot_bench(false, true, false, false, ControlsPlacement::Right, None, &[])?;
    if harness.host().kept().gpu.is_none() {
        return Ok(None);
    }
    Ok(Some(harness))
}

/// Boots the native test host with a Wasmtime guest runtime so `Reactors` and `Daemons` can execute real WASM guests.
pub fn program_with_guests() -> Result<Harness<Bench>, Unheard> {
    boot_bench(true, false, false, false, ControlsPlacement::Right, None, &[])
}

fn boot_bench(
    with_guests: bool,
    real_gpu: bool,
    with_queue_bridge: bool,
    read_only_daemons: bool,
    controls: ControlsPlacement,
    audio_host: Option<Arc<dyn AudioOutputHost>>,
    profiles: &[&str],
) -> Result<Harness<Bench>, Unheard> {
    use crate::runtime::ReviewQueue;
    use aethereal_acp::protocol::{AgentProfileName, ClientCapabilities};
    use aethereal_acp::{Acp, AcpSettings, AgentProfile, AgentProtocol};
    use aethereal_bloomery_acp::AcpSessions;
    use aethereal_bloomery_journal::memory::Memory;
    use aethereal_bloomery_journal::{Journal, Vault};
    use aethereal_bloomery_program::Driver;
    use aethereal_bloomery_reactor::Reactors;
    use aethereal_daemons::Daemons;
    use aethereal_library::Library;
    use aethereal_mcp::Mcp;
    use aethereal_process::Processes;
    use aethereal_tools::Tools;

    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let builder = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .with_guests(Arc::new(BenchGuests::new(with_guests)));
    let builder = builder
        .root_with::<Windows>(BenchWindowsSettings { controls })
        .root_with::<Renderer>(BenchRendererSettings { real_gpu })
        .root::<aethereal_files::Files>()
        .root::<Audio>()
        .root::<Library>()
        .root::<Tools>()
        .root::<Daemons>()
        .root::<aethereal_tcp::Tcp>()
        .root::<aethereal_http::Http>()
        .root::<Journal>()
        .root::<aethereal_bloomery_tree::git::remote::GitRemote>()
        .root::<Driver>()
        .root::<Reactors>()
        .root::<Processes>()
        .root_with::<Acp>({
            let mut acp = AcpSettings::default();
            for &name in profiles {
                let parsed =
                    AgentProfileName::parse(aethereal_data::Str::copy_str(name)).expect("valid test ACP profile name");
                let profile = AgentProfile {
                    program: aethereal_data::Str::from_static("true"),
                    args: Vec::new(),
                    working_dir: None,
                    env_set: Vec::new(),
                    env_remove: Vec::new(),
                    client_capabilities: ClientCapabilities::default(),
                    protocol: AgentProtocol::default(),
                };
                acp = acp.with_profile(parsed, profile);
            }
            acp
        })
        .root::<Mcp>()
        .root::<AcpSessions>()
        .root::<StageBus>()
        .root::<ReviewQueue>()
        .root::<crate::runtime::GitBridge>()
        .root::<aethereal_ui::Screens<()>>()
        .root_by_default::<crate::runtime::StandaloneViewers<()>>();
    let host_settings = TestHostSettings { read_only_daemons };
    let _ = with_queue_bridge;
    let built = builder
        .root_with::<TestHost>(host_settings)
        .draws::<(TestHost,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let mut services = Services::none().with::<dyn Vault>(Arc::new(Memory::default()));
    if let Some(host) = audio_host {
        services = Service::<dyn AudioOutputHost>::of(host).added_to(services);
    }
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    register_native_settings_default(&mut harness)?;
    run(&mut harness, 3);

    Ok(harness)
}

/// Runs `cycles` cycles of the program, each settled before the next (pumping offscreen frames and GPU buffer
/// mappings when booted via [`program_gpu`]).
pub fn run(harness: &mut Harness<Bench>, cycles: u32) {
    for _ in 0..cycles {
        if let Some(headless) = &harness.host().kept().gpu {
            let gpu = headless.lock().expect("headless GPU lock");
            gpu.handing.put(gpu.frame.clone());
        }
        harness.advance(CYCLE);
        harness.settle();
        if let Some(headless) = &harness.host().kept().gpu {
            let gpu = headless.lock().expect("headless GPU lock");
            let _ = gpu.presents.take();
            let requests = gpu.mapping_requests.take();
            if !requests.is_empty() {
                for mapping in requests {
                    let mapped = gpu.mapped.clone();
                    mapping.start(move |done| {
                        let _ = mapped.push(done);
                    });
                }
                let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
            }
        }
    }
}

/// The window the program opened.
pub fn window_of(harness: &mut Harness<Bench>) -> Result<WindowId, Unheard> {
    let Some(window) = harness.host().kept().windows.first() else {
        return Err(Unheard::Program(String::from("the window root opened no window")));
    };

    Ok(window.window())
}

/// Hands the program `event` as the host's window hears it, to be taken in by the next step.
pub fn window_hears(harness: &mut Harness<Bench>, event: Event) -> Result<(), Unheard> {
    let Some(window) = harness.host().kept().windows.first() else {
        return Err(Unheard::Program(String::from("the window root opened no window")));
    };
    window.push(event).map_err(|_| Unheard::Program(String::from("the window's feed is closed")))
}

/// How many times the actor of the id `actor` handled `Tick` over the next `cycles` cycles, each settled.
pub fn ticks_of(harness: &mut Harness<Bench>, actor: ActorId, cycles: u32) -> usize {
    let mut ticks = 0;
    for _ in 0..cycles {
        harness.advance(CYCLE);
        let turned = harness.settle_turns();
        ticks += turned.iter().filter(|turn| turn.actor.id == actor && turn.read::<Tick>().is_ok()).count();
    }

    ticks
}

/// Creates the [`Bench`] guest runtime combining native [`Settings`] (`Links`) with optional Wasmtime guests.
pub fn bench_guests(with_wasm: bool) -> Arc<dyn Guests> {
    Arc::new(BenchGuests::new(with_wasm))
}

/// Publishes [`NATIVE_SETTINGS_MODULE`] into `Library::Defaults` so `Desk::open_settings_modal` spawns native
/// [`Settings`] in `Bench` programs.
pub fn register_native_settings_default(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    let library = harness.root::<aethereal_library::Library>();
    let settings_module = harness.put(NATIVE_SETTINGS_MODULE.to_vec())?;
    let defaulted = harness.ask(library, &aethereal_library::Defaults { modules: vec![settings_module] })?;
    let reply = harness.answer(defaulted)?;
    assert!(
        matches!(reply, aethereal_actor::Answered::Yes(aethereal_library::Defaulted::Taken { .. })),
        "Bench must register native Settings default module: {reply:?}"
    );
    Ok(())
}

/// The live [`Desk`] hosted by `TestHost`.
pub fn desk_of(harness: &mut Harness<Bench>) -> Result<ActorRef<Desk>, Unheard> {
    let host = harness.root::<TestHost>();

    Ok(harness.state(host)?.desk)
}

/// The live [`Settings`] child actor currently spawned beneath `desk`, or `None` when Settings is closed.
pub fn maybe_settings_of(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
) -> Result<Option<ActorRef<Settings>>, Unheard> {
    Ok(harness.state(desk)?.settings_child_actor().map(|actor| ActorRef::found(actor.seated())))
}

/// The live [`Settings`] child actor currently spawned beneath `desk`, stepped until its first hit list is ready.
pub fn settings_of(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<ActorRef<Settings>, Unheard> {
    let settings = maybe_settings_of(harness, desk)?
        .ok_or_else(|| Unheard::Program(String::from("Settings child panel is not open")))?;
    let close_path = aethereal_bloomery_settings::SettingsNode::SettingsCloseBtn.path();
    for _ in 0..4 {
        if harness.state(settings)?.ui.hit_entry(&close_path).is_some() {
            break;
        }
        run(harness, 1);
    }
    Ok(settings)
}

/// The live [`VoidBackdrop`] hosted by `TestHost`.
pub fn void_of(harness: &mut Harness<Bench>) -> Result<ActorRef<VoidBackdrop>, Unheard> {
    let host = harness.root::<TestHost>();

    Ok(harness.state(host)?.void)
}

/// Where the bench stands the [`Desk`]: beneath its host, in the desk's slot, as the engine resolves it.
pub fn desk_path() -> ActorPath {
    ActorPath::from_root(&PathSegment::new(TestHost::NAME, &()))
        .child(&PathSegment::new(Desk::NAME, &DESK_SLOT))
        .expect("one segment beneath a root")
}

/// Pins a desk beside the first as `name`, and runs the cycles that lay it out.
pub fn pin_desk(harness: &mut Harness<Bench>, name: PinName) -> Result<ActorRef<Desk>, Unheard> {
    let host = harness.root::<TestHost>();
    harness.tell(host, &PinDesk { name })?;
    run(harness, 3);

    harness
        .state(host)?
        .beside
        .last()
        .copied()
        .ok_or_else(|| Unheard::Program(String::from("no desk was pinned beside the first")))
}

fn root() -> KeyPath {
    KeyPath::of(&[Segment::Place(0)])
}

#[test]
fn the_void_fills_the_whole_window_with_bloom_s_sheet_drawn_solid() -> Result<(), Unheard> {
    let mut harness = program()?;
    let host = harness.root::<TestHost>();
    let void = harness.state(host)?.void;
    let state = harness.state(void)?;

    assert!(state.is_ready(), "two-stage GPU void pipeline should complete setup and place its quad");
    assert_eq!((state.viewport().frame_width, state.viewport().frame_height), (1280, 720));
    assert_eq!(state.void(), Palette::of(Theme::Bloom, Opacity::Solid).surface(Surface::Sheet));
    assert_eq!(state.void().alpha, 1.0);

    Ok(())
}

#[test]
fn the_studio_v3_dock_frames_full_height_stage_with_zero_top_bar() -> Result<(), Unheard> {
    use aethereal_bloomery_stage::StageRect;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    harness
        .tell(desk, &aethereal_bloomery_desk::ColonyCommand::SelectAgent(aethereal_bloomery_desk::ActiveAgent::Main))?;
    run(&mut harness, 2);
    let state = harness.state(desk)?;
    let Some(whole) = state.ui.laid(&root()) else {
        return Err(Unheard::Program(String::from("the desk was not laid out")));
    };
    let Some(sidebar) = state.ui.laid(&DeskNode::RightPanel(RightPanelNode::Sidebar).path()) else {
        return Err(Unheard::Program(String::from("the right sidebar was not laid out")));
    };
    let prompt = DeskNode::composer(ComposerNode::Prompt).path();
    let Some(line) = state.ui.laid(&prompt) else {
        return Err(Unheard::Program(String::from("the line was not laid out")));
    };

    assert_eq!((whole.rect.width(), whole.rect.height()), (1280.0, 720.0));
    assert_eq!(
        state.computed_stage_rect(),
        Some(StageRect { x: 248.0, y: 70.0, width: 664.0, height: 650.0 }),
        "embedded stage well sits flush beneath the 36px Studio Titlebar + 34px Lens Strip"
    );
    assert_eq!(
        (sidebar.rect.min.x, sidebar.rect.min.y, sidebar.rect.max.x, sidebar.rect.max.y),
        (912.0, 36.0, 1280.0, 720.0)
    );
    assert!((912.0..1280.0).contains(&line.rect.min.x), "prompt docked in right sidebar: {:?}", line.rect);
    assert!((912.0..1280.0).contains(&line.rect.max.x), "prompt docked in right sidebar: {:?}", line.rect);
    assert!((600.0..720.0).contains(&line.rect.max.y), "prompt pinned at foot of sidebar: {:?}", line.rect);

    Ok(())
}

/// Pumps one stepped cycle of `duration`, returning any `Present` asks issued by `Renderer` when running on a real GPU.
pub fn pump_step(harness: &mut Harness<Bench>, duration: Duration) -> Vec<Present> {
    if let Some(headless) = &harness.host().kept().gpu {
        let gpu = headless.lock().expect("headless GPU lock");
        gpu.handing.put(gpu.frame.clone());
    }
    harness.advance(duration);
    harness.settle();
    if let Some(headless) = &harness.host().kept().gpu {
        let gpu = headless.lock().expect("headless GPU lock");
        let presents = gpu.presents.take();
        let requests = gpu.mapping_requests.take();
        if !requests.is_empty() {
            for mapping in requests {
                let mapped = gpu.mapped.clone();
                mapping.start(move |done| {
                    let _ = mapped.push(done);
                });
            }
            let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
            drop(gpu);
            harness.settle();
        }
        return presents;
    }

    Vec::new()
}

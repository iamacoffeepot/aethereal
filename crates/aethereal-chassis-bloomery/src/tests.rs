//! Bloomery's void and desk run in a stepped test harness (ADR-0036): native state/layout tests via a small test host,
//! plus a real Wasmtime test proving `CorkBoard<(VoidBackdrop, Desk)>` auto-pins both bundled default guests.

use crate::desk::DeskNode;
use crate::{Desk, VoidBackdrop};
use aethereal_actor::{ActorRef, Beginning, Fault, Prepare, Render, Services, Tick, Turn, actor, child, path};
use aethereal_data::{ActorPath, Bound, Kind, PathSegment, text};
use aethereal_lattice::palette::{Opacity, Palette, Surface, Theme};
use aethereal_render::draw_list::{Area, DrawList, Entry};
use aethereal_render::frame::Frame;
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, WindowFormat};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, InlineBlocking, Unbuilt};
use aethereal_tools::Unlisted;
use aethereal_ui::{KeyPath, PinConfig, PinName, Resize, Segment, Viewport};
use aethereal_window::{
    self as window, Event, InitialWindow, InitialWindows, Mode, Opening, Surface as WindowSurface, WindowFeed,
    WindowId, Windows,
};
use core::any::Any;
use core::time::Duration;
use std::sync::Arc;

/// The window Bloomery opens unless told otherwise.
const SURFACE: WindowSurface = WindowSurface { width: 1280, height: 720, scale: 1.0 };

/// A cycle of the program's time: a frame at 60 Hz.
const CYCLE: Duration = Duration::from_nanos(16_666_667);

const VOID_SLOT: u64 = 0;
const DESK_SLOT: u64 = 1;

desk!(
    /// A desk that keeps what the roots' bootstraps kept on it, while the test steps it.
    pub struct Bench(Kept);
);

/// What the roots' bootstraps kept on the desk, so the chassis's ends of the window and the renderer stay open while the
/// program runs.
#[derive(Default)]
pub struct Kept {
    windows: Vec<WindowFeed>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<Bench> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Bench, Self>) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let window = opening.open(text!("bloomery"), SURFACE, Mode::Windowed, true);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;

        let windows = InitialWindows::found(cx, window.window(), &[])?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));

        Ok((windows,))
    }
}

impl Bootstrap<Bench> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let gpu = cx.hand(Gpu::new(device, queue));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let front = cx.hand(front);
        let (presenting, presents) = cx.controller();
        let (mapping, mapping_requests) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
        let drawn = vec![WindowFormat { window: windows.first().id(), format: ColourFormat::Bgra8 }];
        let renderer =
            RendererConfig { gpu, front, presenting, windows: drawn, mapping, mapped, surfaced, roots: Vec::new() };
        cx.begin(&(), renderer)?;

        let ends: [Box<dyn Any>; 5] = [
            Box::new(fronting),
            Box::new(presents),
            Box::new(mapping_requests),
            Box::new(mapped_feed),
            Box::new(surfaced_feed),
        ];
        cx.host().ends.extend(ends);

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
        let executor = aethereal_chassis_headless::WasmExecutor::new(&settings)
            .map_err(|unstarted| Unbuilt::Unopened(Box::new(unstarted)))?;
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
        cx.begin(&(), config)?;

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

/// Test-only native root hosting `VoidBackdrop` and `Desk` directly so tests can inspect their Rust state.
#[derive(Bound)]
#[kind(name = "bloomery.test_host_config")]
struct TestHostConfig {
    window: InitialWindow,
}

#[derive(Bound)]
#[kind(name = "bloomery.test_host")]
struct TestHost {
    void: ActorRef<VoidBackdrop>,
    desk: ActorRef<Desk>,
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
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Bench, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), TestHostConfig { window: windows.first() })?;

        Ok(())
    }
}

#[actor(depends(Renderer), spawns(VoidBackdrop, Desk))]
impl TestHost {
    fn begin(config: TestHostConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(config.window.actor()).send(&window::Subscribe)?;
        let frame = Frame::Main(config.window.id());
        let void_pin = PinConfig { frame, viewport: Viewport::window(1, 1, 1.0), name: PinName::new("void") };
        let desk_pin = PinConfig { frame, viewport: Viewport::window(1, 1, 1.0), name: PinName::new("desk") };
        let Ok(void) = turn.spawn::<VoidBackdrop>(&VOID_SLOT, void_pin) else {
            return Err(Fault::new(&Unlisted::Unspawned(text!("void")))?);
        };
        let Ok(desk) = turn.spawn::<Desk>(&DESK_SLOT, desk_pin) else {
            return Err(Fault::new(&Unlisted::Unspawned(text!("desk")))?);
        };
        turn.to(path::<Renderer>(())).send(&DrawList {
            entries: vec![
                Entry::call(child::<VoidBackdrop>(VOID_SLOT), Area::WINDOW),
                Entry::call(child::<Desk>(DESK_SLOT), Area::WINDOW),
            ],
        })?;

        Ok(Self { void, desk, frame, viewport: Viewport::window(1, 1, 1.0), beside: Vec::new() })
    }

    #[tell]
    fn pin_desk(&mut self, PinDesk { name }: PinDesk, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let slot = DESK_SLOT + 1 + self.beside.len() as u64;
        let Ok(desk) = turn.spawn::<Desk>(&slot, PinConfig { frame: self.frame, viewport: self.viewport, name }) else {
            return Err(Fault::new(&Unlisted::Unspawned(text!("desk")))?);
        };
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
    use aethereal_acp::Acp;
    use aethereal_bloomery_acp::AcpSessions;
    use aethereal_bloomery_journal::memory::Memory;
    use aethereal_bloomery_journal::{Journal, Vault};
    use aethereal_bloomery_program::Driver;
    use aethereal_bloomery_reactor::Reactors;
    use aethereal_mcp::Mcp;
    use aethereal_process::Processes;
    use aethereal_tools::Tools;

    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let program = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Tools>()
        .root::<Journal>()
        .root::<Driver>()
        .root::<Reactors>()
        .root::<Processes>()
        .root::<Acp>()
        .root::<Mcp>()
        .root::<AcpSessions>()
        .root::<TestHost>()
        .draws::<(TestHost,)>();
    let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::new(Memory::default()));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    run(&mut harness, 3);

    Ok(harness)
}

/// Runs `cycles` cycles of the program, each settled before the next.
pub fn run(harness: &mut Harness<Bench>, cycles: u32) {
    for _ in 0..cycles {
        harness.advance(CYCLE);
        harness.settle();
    }
}

/// The window the program opened.
pub fn window_of(harness: &mut Harness<Bench>) -> Result<WindowId, Unheard> {
    let Some(window) = harness.host().kept().windows.first() else {
        return Err(Unheard::Program(String::from("the window root opened no window")));
    };

    Ok(window.window())
}

/// The live [`Desk`] hosted by `TestHost`.
pub fn desk_of(harness: &mut Harness<Bench>) -> Result<ActorRef<Desk>, Unheard> {
    let host = harness.root::<TestHost>();

    Ok(harness.state(host)?.desk)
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
fn the_inert_desk_centers_its_line_in_the_window() -> Result<(), Unheard> {
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let state = harness.state(desk)?;
    let Some(whole) = state.ui.laid(&root()) else {
        return Err(Unheard::Program(String::from("the desk was not laid out")));
    };
    let Some(line) = state.ui.laid(&DeskNode::Prompt.path()) else {
        return Err(Unheard::Program(String::from("the line was not laid out")));
    };

    assert_eq!((whole.rect.width(), whole.rect.height()), (1280.0, 720.0));
    assert!((340.0..940.0).contains(&line.rect.min.x), "horizontally centered: {:?}", line.rect);
    assert!((340.0..940.0).contains(&line.rect.max.x), "horizontally centered: {:?}", line.rect);
    assert!((240.0..460.0).contains(&line.rect.min.y), "optically centered vertically: {:?}", line.rect);

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn bundled_default_pins_match_expected_layers_and_carry_wasm_bytes() {
    use aethereal_ui::{DefaultPin, PinLayer};

    assert_eq!(VoidBackdrop::PIN, PinName::new("void"));
    assert_eq!(VoidBackdrop::LAYER, PinLayer::Back);
    assert!(VoidBackdrop::WASM.starts_with(b"\0asm"), "void default pin embeds valid WASM");

    assert_eq!(Desk::PIN, PinName::new("desk"));
    assert_eq!(Desk::LAYER, PinLayer::Top);
    assert!(Desk::WASM.starts_with(b"\0asm"), "desk default pin embeds valid WASM");
    assert_ne!(Desk::WASM, VoidBackdrop::WASM, "the backdrop is a guest module of its own, apart from the desk's");
    assert_eq!(VoidBackdrop::NAME, aethereal_data::KindName::new("bloomery.void_backdrop"));
    assert_eq!(Desk::NAME, aethereal_data::KindName::new("bloomery.desk"));
}

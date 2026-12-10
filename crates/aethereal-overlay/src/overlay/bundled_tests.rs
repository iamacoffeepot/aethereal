//! End-to-end Wasmtime tests for the bundled [`Overlay`] guest on [`CorkBoard<(Overlay,)>`] (ADR-0015, ADR-0053,
//! ADR-0054): verifies the compiled `.wasm` loads into `Runtime`, auto-pins into `PinLayer::Top`, serves its tools
//! (`mark`, `memory` via host telemetry ABI, `set_theme`) across the guest boundary, renders frames cleanly when
//! toggled open, and hot-reloads in place via `Library` `publish` preserving state across `Upgrades::take_over`.

use super::Overlay;
use crate::tools::{ChooseOpacity, ChooseTheme, Mark, Memory, MemoryShown, OpacitiesShown, OverlayTools, ThemesShown};
use aethereal_actor::{Answered, Prepare, Render, Service, Services, Spares, Tick};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{ActorPath, Budget, FilePath, Kind, PathSegment, Plain, Str, from_bytes, text, to_bytes};
use aethereal_files::{
    ByteRange, Files, FilesConfig, Listing, ListingEntries, Namespace, Read, ReadPart, Reading, ReadingPart, Removing,
    Stat, Stating, Storage, Unlisted, Unread, Unremoved, Unwritten, Writing,
};
use aethereal_lattice::palette::{Opacity, Theme};
use aethereal_library::{Library, LibraryTool, Publish, PublishRecord, ReadUpgrades, Upgrading};
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, WindowFormat};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, InlineBlocking, Jobs, Unbuilt};
use aethereal_tools::{CallTool, Called, Caller, Done, ListTools, Toolbox, Tools};
use aethereal_ui::{CorkBoard, DefaultPin, ListScreens, PinLayer, PinName, PinnedScreen, ScreenList};
use aethereal_window::{Event, InitialWindows, Mode, Opening, Surface, WindowFeed, Windows};
use core::any::Any;
use core::future;
use core::time::Duration;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

const SURFACE: Surface = Surface { width: 1280, height: 720, scale: 1.0 };
const CYCLE: Duration = Duration::from_nanos(16_666_667);
const ANSWER_BYTES: usize = 1 << 20;

/// In-memory `Code` storage for testing `Library` startup and live `publish` hot-reload without touching disk.
#[derive(Clone, Default)]
struct MemoryCode {
    /// `Storage` is a `Send + Sync` job service shared between the test and `Files` jobs.
    files: Arc<Mutex<BTreeMap<FilePath, Vec<u8>>>>,
}

impl MemoryCode {
    fn put(&self, name: &str, bytes: Vec<u8>) {
        let path = FilePath::parse(name).expect("valid file path");
        self.files.lock().unwrap_or_else(PoisonError::into_inner).insert(path, bytes);
    }
}

impl Storage for MemoryCode {
    fn read<'a>(&'a self, _: Namespace, path: &'a FilePath, lent: Spares) -> Reading<'a> {
        let bytes = self.files.lock().unwrap_or_else(PoisonError::into_inner).get(path).cloned().ok_or(Unread::Missing);

        Box::pin(future::ready(Read { bytes, lent }))
    }

    fn read_range<'a>(&'a self, _: Namespace, path: &'a FilePath, range: ByteRange, lent: Spares) -> ReadingPart<'a> {
        let part = self.files.lock().unwrap_or_else(PoisonError::into_inner).get(path).map(|file| range.part_of(file));
        let part = part.ok_or(Unread::Missing);

        Box::pin(future::ready(ReadPart { part, lent }))
    }

    fn stat<'a>(&'a self, _: Namespace, path: &'a FilePath) -> Stating<'a> {
        let bytes = self.files.lock().unwrap_or_else(PoisonError::into_inner).get(path).map(Vec::len);
        let stat = bytes.map(|bytes| Stat { bytes: u64::try_from(bytes).unwrap_or(u64::MAX), modified: None });
        let stat = stat.ok_or(Unread::Missing);

        Box::pin(future::ready(stat))
    }

    fn write<'a>(&'a self, _: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner).insert(path.clone(), bytes);

        Box::pin(future::ready(Ok(())))
    }

    fn append<'a>(&'a self, _: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner).entry(path.clone()).or_default().extend(bytes);

        Box::pin(future::ready(Ok(())))
    }

    fn remove<'a>(&'a self, _: Namespace, path: &'a FilePath) -> Removing<'a> {
        let removed = self.files.lock().unwrap_or_else(PoisonError::into_inner).remove(path);

        Box::pin(future::ready(removed.map(drop).ok_or(Unremoved::Missing)))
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
        Box::pin(future::ready(Err(Unwritten::Unavailable)))
    }

    fn list(&self, _: Namespace) -> Listing<'_> {
        let paths: Vec<FilePath> = self.files.lock().unwrap_or_else(PoisonError::into_inner).keys().cloned().collect();

        Box::pin(future::ready(Ok(paths)))
    }

    /// It lists no entries, which nothing here asks for.
    fn list_entries<'a>(&'a self, _: Namespace, _: Option<&'a FilePath>) -> ListingEntries<'a> {
        Box::pin(future::ready(Err(Unlisted::Unavailable)))
    }
}

desk!(
    struct Desk(Kept);
);

#[derive(Default)]
struct Kept {
    windows: Vec<WindowFeed>,
    ends: Vec<Box<dyn Any>>,
}

impl Bootstrap<Desk> for Files {
    const SECTION: &'static str = "files";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), FilesConfig)?;

        Ok(())
    }
}

impl Bootstrap<Desk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let window = opening.open(text!("corkboard"), SURFACE, Mode::Windowed, true);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;

        let windows = InitialWindows::found(cx, window.window(), &[])?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));

        Ok((windows,))
    }
}

impl Bootstrap<Desk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Desk, Self>,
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

/// Boots a `CorkBoard<(Overlay,)>` program on a real Wasmtime [`Runtime`] with noop rendering and in-memory `Code`.
fn guest_corkboard() -> Result<(Harness<Desk>, MemoryCode), Unheard> {
    let code = MemoryCode::default();
    let settings = EngineSettings { read_limit: 1 << 20, mail_bytes: 0, blob_bytes: 1 << 26, ..Default::default() };
    let program = Desk::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(Arc::new(Runtime::default()))
        .with_engine(settings)
        .root::<Files>()
        .root::<Library>()
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Tools>()
        .root::<CorkBoard<(Overlay,)>>()
        .root::<Toolbox<(LibraryTool,), Tools>>();
    let services = Service::<dyn Storage>::of(Arc::new(code.clone())).added_to(Services::none());
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))) as Arc<dyn Jobs>);
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    // Let Library publish defaults, CorkBoard pin Overlay, and Overlay spawn & offer OverlayTools.
    harness.settle();
    harness.advance(CYCLE);
    harness.settle();

    Ok((harness, code))
}

/// Calls a named tool through `Tools` and decodes its typed answer.
fn call_tool<I: Plain, O: Plain>(
    harness: &mut Harness<Desk>,
    tool: &str,
    input: &I,
) -> Result<Result<O, Str>, Unheard> {
    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("`Tools` answers `ListTools`");
    };
    let blob = harness.put(to_bytes(input)?)?;
    let asked = harness.ask(
        tools,
        &CallTool { tool: Str::copy_str(tool), revision: sheets.revision, input: blob, caller: Caller::Owner },
    )?;
    let outcome = match harness.answer(asked)? {
        Answered::Yes(Called::Output(bytes)) => {
            let data = harness.read(&bytes).map(<[u8]>::to_vec).unwrap_or_default();
            Ok(from_bytes::<O>(&data, &mut Budget::new(ANSWER_BYTES))?)
        }
        Answered::Yes(Called::Refused(why)) => Err(why),
        other => Err(text!("unexpected answer: {other:?}")),
    };

    Ok(outcome)
}

/// Sends a backtick key press to the board's window and advances one frame.
fn press_backtick(harness: &mut Harness<Desk>) {
    let event = Event::KeyDown { code: text!("Backquote"), key: text!("`"), repeat: false };
    harness.host().kept().windows[0].push(event).expect("window feed is open");
    harness.advance(CYCLE);
    harness.settle();
}

/// Appends a valid custom WebAssembly section to `Overlay::WASM` so `Library::publish` sees a distinct module hash
/// exporting the same actors and triggers a live in-place hot-reload.
fn patched_overlay_wasm() -> Vec<u8> {
    let mut bytes = Overlay::WASM.to_vec();
    // Custom section (id = 0x00), payload len = 5: name len = 3 ("rev"), payload = "2".
    bytes.extend_from_slice(&[0x00, 0x05, 0x03, b'r', b'e', b'v', b'2']);
    bytes
}

/// The overlay as the board reports it: pinned in `Top`, its actor in the board's first slot, never respawned.
fn overlay_pinned() -> PinnedScreen {
    let board = ActorPath::from_root(&PathSegment::new(CorkBoard::<()>::NAME, &()));
    let actor = board.child(&PathSegment::new(Overlay::NAME, &0_u64)).expect("one segment beneath a root");

    PinnedScreen { name: PinName::new("overlay"), kind: Overlay::NAME, layer: PinLayer::Top, actor }
}

#[test]
fn bundled_overlay_pins_as_wasm_guest_serves_tools_and_renders() -> Result<(), Unheard> {
    // Catches `aethereal_overlay_guest.wasm` failing to load in Wasmtime, `CorkBoard<(Overlay,)>` failing to auto-pin
    // it in `PinLayer::Top`, guest `OverlayTools` failing to register with `Tools`, host telemetry (`engine_stats` /
    // `recent`) failing across the WASM ABI, or rendering the toggled-open overlay trapping in WASM.
    let (mut harness, _) = guest_corkboard()?;

    let listed: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("list_screens succeeds");
    assert_eq!(listed.screens, vec![overlay_pinned()]);

    // Calling `mark` proves OverlayTools (WASM guest) talks to Overlay (WASM guest) over `OverlayControl`.
    let _: Done = call_tool(&mut harness, "mark", &Mark { text: text!("guest-boot") })?.expect("mark succeeds");

    // Calling `memory` exercises `turn.engine_stats()` across the WASM host ABI: at least Overlay & OverlayTools run
    // as WASM guests, so `largest_guests` must be non-empty.
    let memory: MemoryShown = call_tool(&mut harness, "memory", &Memory { most: Some(8) })?.expect("memory succeeds");
    assert!(
        !memory.largest_guests.is_empty(),
        "WASM guest OverlayTools must see live guest instances in engine_stats: {memory:?}"
    );

    // Calling `set_theme` verifies request/reply round-trip from guest OverlayTools to guest Overlay.
    let themed: ThemesShown =
        call_tool(&mut harness, "set_theme", &ChooseTheme::naming(Theme::Slate))?.expect("set_theme succeeds");
    assert_eq!(themed.current, Theme::Slate.name());
    let opacitied: OpacitiesShown =
        call_tool(&mut harness, "set_opacity", &ChooseOpacity::naming(Opacity::Solid))?.expect("set_opacity succeeds");
    assert_eq!(opacitied.current, Opacity::Solid.name());

    // Step through Hidden -> Band -> Console with backtick, stepping frames so the WASM guest reads `turn.recent()`,
    // lays out its full `view!` tree, and renders cleanly on noop wgpu without trapping.
    press_backtick(&mut harness);
    harness.advance(Duration::from_secs(1));
    harness.settle();
    press_backtick(&mut harness);
    harness.advance(Duration::from_secs(1));
    harness.settle();

    // Overlay is still pinned and responsive after rendering both Band and Console.
    let listed_after: ScreenList =
        call_tool(&mut harness, "list_screens", &ListScreens)?.expect("list_screens after render");
    assert_eq!(listed_after.screens.len(), 1);

    Ok(())
}

#[test]
fn bundled_overlay_hot_reloads_in_place_via_library_publish() -> Result<(), Unheard> {
    // Catches `Portability` or `Upgrades::take_over` breaking on either `Overlay` or `OverlayTools` during a live
    // Wasmtime hot-reload, or losing state (`Theme::Slate`) across the upgrade.
    let (mut harness, code) = guest_corkboard()?;

    // Mutate state before upgrade so we can assert it survives `take_over`.
    let themed: ThemesShown =
        call_tool(&mut harness, "set_theme", &ChooseTheme::naming(Theme::Slate))?.expect("set_theme succeeds");
    assert_eq!(themed.current, Theme::Slate.name());
    let opacitied: OpacitiesShown =
        call_tool(&mut harness, "set_opacity", &ChooseOpacity::naming(Opacity::Solid))?.expect("set_opacity succeeds");
    assert_eq!(opacitied.current, Opacity::Solid.name());

    // Place a patched overlay module in `Code` and publish it through `LibraryTool`.
    code.put("overlay-v2.wasm", patched_overlay_wasm());
    let path = FilePath::parse("overlay-v2.wasm").expect("valid path");
    let published: PublishRecord =
        call_tool(&mut harness, "publish", &Publish { paths: vec![path] })?.expect("publish succeeds");
    let PublishRecord::Published { modules, .. } = published else {
        panic!("expected Published, got {published:?}");
    };
    assert_eq!(modules.len(), 1);
    assert!(modules[0].kinds.contains(&Overlay::NAME));
    assert!(modules[0].kinds.contains(&OverlayTools::NAME));

    // Step until the upgrade settles.
    harness.advance(CYCLE);
    harness.settle();

    let upgrades: Upgrading = call_tool(&mut harness, "upgrades", &ReadUpgrades {})?.expect("upgrades succeeds");
    assert!(
        upgrades.guests.is_empty(),
        "both Overlay and OverlayTools should upgrade immediately with none waiting: {upgrades:?}"
    );
    let moved_overlay = upgrades.heads.iter().find(|h| h.kind == Overlay::NAME).map_or(0, |h| h.moved);
    let moved_tools = upgrades.heads.iter().find(|h| h.kind == OverlayTools::NAME).map_or(0, |h| h.moved);
    assert_eq!(moved_overlay, 1, "Overlay must have upgraded in place: {upgrades:?}");
    assert_eq!(moved_tools, 1, "OverlayTools must have upgraded in place: {upgrades:?}");

    // Verify theme state survived the Wasmtime hot-reload and tools remain responsive.
    let after: ThemesShown =
        call_tool(&mut harness, "set_theme", &ChooseTheme::listing())?.expect("set_theme query after reload");
    assert_eq!(after.current, Theme::Slate.name(), "theme must persist across hot-reload");
    let after_opacity: OpacitiesShown =
        call_tool(&mut harness, "set_opacity", &ChooseOpacity::listing())?.expect("set_opacity query after reload");
    assert_eq!(after_opacity.current, Opacity::Solid.name(), "opacity must persist across hot-reload");

    // Still pinned once in Top.
    let listed: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("list_screens");
    assert_eq!(listed.screens, vec![overlay_pinned()]);

    Ok(())
}

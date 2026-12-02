//! Tests for [`PinName`], [`PinLayer`], [`CorkBoardTools`] command-line flags, [`CorkBoard`]'s full pin / layer /
//! resize / reorder / unpin / crash-cleanup lifecycle, and [`CorkBoard<D>`] bundled [`DefaultPins`] startup via
//! [`Library`] (`Defaults` + `Code` override precedence).

use super::*;
use aethereal_actor::{
    ActorRef, Anywhere, Birth, BlobId, BlobType, Bytes, Declared, Guests, Links, Prepare, Render, Runs, Service,
    Services, Spares, Tick, Unfit,
};
use aethereal_data::{Budget, FilePath, Schema, SchemaNodes, from_bytes, from_json, to_bytes, to_json};
use aethereal_files::{
    Files, FilesConfig, Listing, Namespace, Read, Reading, Removing, Storage, Unread, Unremoved, Writing,
};
use aethereal_library::Library;
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, WindowFormat};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, Jobs, Unbuilt};
use aethereal_tools::{CallTool, Called, Caller, CommandLine, Done, FlagsFault, ListTools, ToolSheet, Tools};
use aethereal_window::{InitialWindows, Mode, Opening, Surface, WindowFeed, Windows};
use core::any::Any;
use core::future;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

const SURFACE: Surface = Surface { width: 1280, height: 720, scale: 1.0 };

const BACK_WASM: &[u8] = b"back-wasm";
const TOP_WASM: &[u8] = b"top-wasm";
const SHARED_WASM: &[u8] = b"shared-wasm";
const OVERRIDE_WASM: &[u8] = b"override-wasm";

/// A stub pinned screen actor that records its initial config and every [`Resize`] received, and closes on [`Unpin`]
/// or on [`SelfClose`].
#[derive(Debug, Plain)]
#[kind(name = "aether.ui.test.stub_screen")]
struct StubScreen {
    name: PinName,
    viewports: Vec<Viewport>,
}

/// Tells [`StubScreen`] to close itself without going through `unpin_screen`, to verify `CorkBoard`'s `#[ended]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.test.self_close")]
struct SelfClose;

#[actor(parent = Anywhere, key = u64)]
impl StubScreen {
    fn begin(config: PinConfig) -> Result<Self, Fault> {
        Ok(Self { name: config.name, viewports: vec![config.viewport] })
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    fn resize(&mut self, resize: Resize) -> Result<(), Fault> {
        self.viewports.push(resize.viewport);
        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    #[allow(clippy::unused_self, reason = "handler takes &mut self")]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();
        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    #[allow(clippy::unused_self, reason = "handler takes &mut self")]
    fn self_close(&mut self, _: SelfClose, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();
        Ok(())
    }
}

/// A second stub actor with the wrong config kind, so `pin_screen` refuses it with `Refused::Config`.
#[derive(Debug, Plain)]
#[kind(name = "aether.ui.test.wrong_config")]
struct WrongConfig;

#[derive(Debug, Plain)]
#[kind(name = "aether.ui.test.bad_config_screen")]
struct BadConfigScreen;

#[actor(parent = Anywhere, key = u64)]
impl BadConfigScreen {
    fn begin(_: WrongConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    #[allow(clippy::unused_self, reason = "handler takes &mut self")]
    fn resize(&mut self, _: Resize) -> Result<(), Fault> {
        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    #[allow(clippy::unused_self, reason = "handler takes &mut self")]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();
        Ok(())
    }
}

/// Macro for concise pinned default-screen test actors.
macro_rules! stub_default_actor {
    ($ty:ident, $kind:literal, $pin:literal, $layer:expr, $wasm:expr) => {
        #[derive(Debug, Plain)]
        #[kind(name = $kind)]
        struct $ty {
            name: PinName,
        }

        #[actor(parent = Anywhere, key = u64)]
        impl $ty {
            fn begin(config: PinConfig) -> Result<Self, Fault> {
                Ok(Self { name: config.name })
            }

            #[tell]
            #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
            #[allow(clippy::unused_self, reason = "handler takes &mut self")]
            fn resize(&mut self, _: Resize) -> Result<(), Fault> {
                Ok(())
            }

            #[tell]
            #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
            #[allow(clippy::unused_self, reason = "handler takes &mut self")]
            fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
                turn.close();
                Ok(())
            }
        }

        impl crate::DefaultPin for $ty {
            const PIN: PinName = PinName::new($pin);
            const LAYER: PinLayer = $layer;
            const WASM: &'static [u8] = $wasm;
        }
    };
}

stub_default_actor!(BackDefault, "aether.ui.test.back_default", "backdrop", PinLayer::Back, BACK_WASM);
stub_default_actor!(TopDefault, "aether.ui.test.top_default", "overlay", PinLayer::Top, TOP_WASM);
stub_default_actor!(SharedA, "aether.ui.test.shared_a", "shared-a", PinLayer::Back, SHARED_WASM);
stub_default_actor!(SharedB, "aether.ui.test.shared_b", "shared-b", PinLayer::Top, SHARED_WASM);

type LoadedModules = BTreeMap<BlobId, (Vec<KindName>, Vec<u8>)>;
type BegunLog = Arc<Mutex<Vec<(KindName, Vec<u8>)>>>;

/// In-process `Guests` implementation backed by `Links`, mapping fake module bytes to specific stub kinds so tests
/// exercise real `Library::Defaults`, `Code` override precedence, and `turn.spawn_named::<Pinned>` without compiling
/// WASM during unit tests.
struct NativeGuests {
    links: Links,
    loaded: Mutex<LoadedModules>,
    begun: BegunLog,
}

impl NativeGuests {
    fn new() -> Self {
        let links = Links::default()
            .with::<StubScreen>()
            .with::<BadConfigScreen>()
            .with::<BackDefault>()
            .with::<TopDefault>()
            .with::<SharedA>()
            .with::<SharedB>();

        Self { links, loaded: Mutex::default(), begun: Arc::default() }
    }

    fn begun_log(&self) -> BegunLog {
        Arc::clone(&self.begun)
    }

    fn kinds_for_bytes(bytes: &[u8]) -> Vec<KindName> {
        match bytes {
            BACK_WASM => vec![BackDefault::NAME],
            TOP_WASM | OVERRIDE_WASM => vec![TopDefault::NAME],
            SHARED_WASM => vec![SharedA::NAME, SharedB::NAME],
            _ => vec![StubScreen::NAME, BadConfigScreen::NAME],
        }
    }
}

impl Guests for NativeGuests {
    fn load(&self, id: BlobId, bytes: &[u8]) -> Result<(), Unfit> {
        self.loaded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id, (Self::kinds_for_bytes(bytes), bytes.to_vec()));
        Ok(())
    }

    fn unload(&self, id: BlobId) {
        self.loaded.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
    }

    fn made(&self, code: BlobId, declared: &'static Declared) -> Option<&'static BlobType> {
        let kinds = self.kinds(code);
        if !kinds.iter().any(|kind| kind == declared.name()) {
            return None;
        }
        self.links
            .get(declared.name())
            .map(|link| &*Box::leak(Box::new(BlobType { blob: code, declared: link.declared })))
    }

    fn named(&self, code: BlobId, kind: &KindName) -> Option<&'static BlobType> {
        let kinds = self.kinds(code);
        if !kinds.iter().any(|made| made == kind) {
            return None;
        }
        self.links.get(kind).map(|link| &*Box::leak(Box::new(BlobType { blob: code, declared: link.declared })))
    }

    fn kinds(&self, code: BlobId) -> Vec<KindName> {
        self.loaded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&code)
            .map_or_else(|| vec![StubScreen::NAME, BadConfigScreen::NAME], |(kinds, _)| kinds.clone())
    }

    fn types(&self, code: BlobId) -> Option<Arc<[&'static Declared]>> {
        let kinds = self.kinds(code);
        let declared: Vec<&'static Declared> =
            kinds.iter().filter_map(|kind| self.links.get(kind).map(|link| link.declared)).collect();
        Some(Arc::from(declared))
    }

    fn begin(
        &self,
        code: &Bytes,
        made: &'static BlobType,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        let Some(link) = self.links.get(made.declared.name()) else {
            return Err(Refused::NotMade);
        };
        let bytes = self
            .loaded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&code.id())
            .map(|(_, bytes)| bytes.clone())
            .unwrap_or_default();
        self.begun.lock().unwrap_or_else(PoisonError::into_inner).push((made.declared.name().clone(), bytes));
        (link.begin)(config, birth)
    }
}

/// In-memory file storage for `Files` + `Library` tests, exposing files under `Namespace::Code`.
#[derive(Default)]
struct MemoryCode {
    files: Mutex<BTreeMap<FilePath, Vec<u8>>>,
}

impl MemoryCode {
    fn with_files(entries: &[(&str, &[u8])]) -> Self {
        let mut files = BTreeMap::new();
        for (path, bytes) in entries {
            let parsed = FilePath::parse(*path).expect("test path");
            files.insert(parsed, bytes.to_vec());
        }

        Self { files: Mutex::new(files) }
    }
}

impl Storage for MemoryCode {
    fn read<'a>(&'a self, _: Namespace, path: &'a FilePath, lent: Spares) -> Reading<'a> {
        let bytes = self.files.lock().unwrap_or_else(PoisonError::into_inner).get(path).cloned().ok_or(Unread::Missing);

        Box::pin(future::ready(Read { bytes, lent }))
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

    fn list(&self, _: Namespace) -> Listing<'_> {
        let paths: Vec<FilePath> = self.files.lock().unwrap_or_else(PoisonError::into_inner).keys().cloned().collect();

        Box::pin(future::ready(Ok(paths)))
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
        let window = opening.open("board", SURFACE, Mode::Windowed, true);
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

fn board_harness() -> Result<Harness<Desk>, Unheard> {
    let (harness, _) = library_board_harness::<()>(&[("app.wasm", b"stub")])?;

    Ok(harness)
}

fn library_board_harness<D: DefaultPins>(code_files: &[(&str, &[u8])]) -> Result<(Harness<Desk>, BegunLog), Unheard> {
    let guests = Arc::new(NativeGuests::new());
    let begun = guests.begun_log();
    let settings = EngineSettings { read_limit: 1 << 20, mail_bytes: 0, blob_bytes: 1 << 24, ..Default::default() };
    let program = Desk::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(guests)
        .with_engine(settings)
        .root::<Files>()
        .root::<Library>()
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Tools>()
        .root::<CorkBoard<D>>();
    let services = Service::<dyn Storage>::of(Arc::new(MemoryCode::with_files(code_files))).added_to(Services::none());
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))) as Arc<dyn Jobs>);
    harness.settle();

    Ok((harness, begun))
}

fn call_tool<I: Plain, O: Plain>(
    harness: &mut Harness<Desk>,
    tool: &str,
    input: &I,
) -> Result<Result<O, String>, Unheard> {
    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(sheets) = harness.answer(listed)? else {
        panic!("`Tools` answers `ListTools`");
    };
    let blob = harness.put(to_bytes(input)?)?;
    let asked = harness.ask(
        tools,
        &CallTool { tool: String::from(tool), revision: sheets.revision, input: blob, caller: Caller::Owner },
    )?;
    let outcome = match harness.answer(asked)? {
        Answered::Yes(Called::Output(bytes)) => {
            let data = harness.read(&bytes).map(<[u8]>::to_vec).unwrap_or_default();
            Ok(from_bytes::<O>(&data, &mut Budget::new(1 << 16))?)
        }
        Answered::Yes(Called::Refused(why)) => Err(why),
        other => Err(format!("unexpected answer: {other:?}")),
    };

    Ok(outcome)
}

#[test]
fn pin_name_round_trips_as_a_bare_json_string_and_rejects_invalid_keys() {
    // Catches `PinName` serializing as a wrapper struct (`{"0":"notes"}`) instead of a bare JSON string, or accepting
    // invalid actor key names.
    let schema = SchemaNodes::of(&PinName::SHAPE);
    let name = PinName::new("clock-utc");
    let bytes = to_bytes(&name).expect("encodes");
    let json = to_json(&schema, &bytes, &mut Budget::new(1024)).expect("writes JSON");
    assert_eq!(json, "\"clock-utc\"");

    let decoded_bytes = from_json(&schema, &json, &mut Budget::new(1024)).expect("reads JSON");
    let decoded = from_bytes::<PinName>(&decoded_bytes, &mut Budget::new(1024)).expect("decodes");
    assert_eq!(decoded, name);

    let invalid_bytes = from_json(&schema, "\"-bad\"", &mut Budget::new(1024)).expect("JSON string");
    assert!(from_bytes::<PinName>(&invalid_bytes, &mut Budget::new(1024)).is_err());
}

#[test]
fn every_sheet_s_flags_fit_its_input_and_reads_cli_words() {
    // Catches a `#[flag]` mismatch (`Offered::BadFlags`) or a CLI form that fails to read `PinName`, `KindName`,
    // `--layer`, or `--at` on `CorkBoardTools`.
    let sheets: Vec<ToolSheet> = CorkBoardTools::sheets();
    let refused: Vec<(&str, FlagsFault)> = sheets
        .iter()
        .filter_map(|sheet| CommandLine::of(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();
    assert!(refused.is_empty(), "{refused:?}");

    let pin_sheet = sheets.iter().find(|sheet| sheet.name == "pin_screen").expect("pin_screen sheet");
    let cli = CommandLine::of(pin_sheet).expect("pin_screen CLI");
    let bytes = cli.input("notes aether.guest.notes --layer back --at 0", &mut Budget::new(1024)).expect("parses CLI");
    let parsed = from_bytes::<PinScreen>(&bytes, &mut Budget::new(1024)).expect("decodes PinScreen");
    assert_eq!(
        parsed,
        PinScreen {
            name: PinName::new("notes"),
            kind: KindName::new("aether.guest.notes"),
            layer: Some(PinLayer::Back),
            at: Some(0),
        }
    );

    let reorder_sheet = sheets.iter().find(|sheet| sheet.name == "reorder_screen").expect("reorder_screen sheet");
    let reorder_cli = CommandLine::of(reorder_sheet).expect("reorder_screen CLI");
    let bytes = reorder_cli.input("notes 0 --layer top", &mut Budget::new(1024)).expect("parses reorder CLI");
    let parsed = from_bytes::<ReorderScreen>(&bytes, &mut Budget::new(1024)).expect("decodes ReorderScreen");
    assert_eq!(parsed, ReorderScreen { name: PinName::new("notes"), index: 0, layer: Some(PinLayer::Top) });
}

fn pin_stub(
    harness: &mut Harness<Desk>,
    name: &'static str,
    kind: KindName,
    at: Option<u32>,
) -> Result<Result<PinnedScreen, String>, Unheard> {
    call_tool(harness, "pin_screen", &PinScreen { name: PinName::new(name), kind, layer: None, at })
}

#[test]
fn corkboard_pins_resizes_reorders_unpins_repins_and_cleans_up_ended_screens() -> Result<(), Unheard> {
    // Catches `CorkBoard` failing to spawn by name under `Pinned`, failing to emit `Entry::call_named` with
    // `Area::WINDOW` in draw order, failing to forward window `Resize`, burning a `PinName` after unpin (via
    // `KeyTaken`), leaving dead screens in the draw list when they close themselves, or failing to refuse duplicates,
    // unpublished kinds, and bad configs.
    let mut harness = board_harness()?;
    let board = harness.root::<CorkBoard>();

    // Starts empty.
    let initial: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("lists");
    assert!(initial.screens.is_empty());

    // Refuses unpublished kind and wrong config kind.
    let missing = pin_stub(&mut harness, "ghost", KindName::new("aether.ui.test.missing"), None)?;
    assert!(missing.as_ref().is_err_and(|why| why.contains("no code is published")), "{missing:?}");

    let bad_cfg = pin_stub(&mut harness, "bad", BadConfigScreen::NAME, None)?;
    assert!(bad_cfg.as_ref().is_err_and(|why| why.contains("PinConfig")), "{bad_cfg:?}");

    // Pin two screens: `main` then `bg` inserted at index 0 (bottom of Board).
    let main_pinned = pin_stub(&mut harness, "main", StubScreen::NAME, None)?.expect("pins main");
    assert_eq!(
        main_pinned,
        PinnedScreen { name: PinName::new("main"), kind: StubScreen::NAME, layer: PinLayer::Board }
    );

    let dup = pin_stub(&mut harness, "main", StubScreen::NAME, None)?;
    assert!(dup.as_ref().is_err_and(|why| why.contains("already pinned")), "{dup:?}");

    let _ = pin_stub(&mut harness, "bg", StubScreen::NAME, Some(0))?.expect("pins bg at 0");

    let listed: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("lists");
    let names: Vec<String> = listed.screens.iter().map(|s| s.name.to_string()).collect();
    assert_eq!(names, vec!["bg", "main"]);
    assert_eq!(
        harness.state(board)?.draw_list(),
        DrawList {
            entries: vec![
                Entry::call_named(&StubScreen::NAME, &1u64, Area::WINDOW),
                Entry::call_named(&StubScreen::NAME, &0u64, Area::WINDOW),
            ],
        }
    );

    // Resize the window -> forwarded to every pinned screen.
    let resized = Surface { width: 1920, height: 1080, scale: 2.0 };
    harness.tell(board, &Event::Resized(resized))?;
    harness.settle();
    let expected_vp = Viewport::window(1920, 1080, 2.0);
    assert_eq!(harness.state(board)?.viewport(), expected_vp);
    let seated: Vec<_> = harness.state(board)?.pins.iter().map(|pin| pin.actor.seated()).collect();
    for actor in seated {
        let state = harness.state(ActorRef::<StubScreen>::found(actor))?;
        assert_eq!(state.viewports.last().copied(), Some(expected_vp));
    }

    // Reorder `bg` to top of its layer (index 1).
    let _: Done =
        call_tool(&mut harness, "reorder_screen", &ReorderScreen { name: PinName::new("bg"), index: 1, layer: None })?
            .expect("reorders bg");
    assert_eq!(
        harness.state(board)?.draw_list(),
        DrawList {
            entries: vec![
                Entry::call_named(&StubScreen::NAME, &0u64, Area::WINDOW),
                Entry::call_named(&StubScreen::NAME, &1u64, Area::WINDOW),
            ],
        }
    );

    // Unpin `main` and immediately re-pin `main`: must succeed without `KeyTaken`.
    let _: Done =
        call_tool(&mut harness, "unpin_screen", &UnpinScreen { name: PinName::new("main") })?.expect("unpins main");
    let _ = pin_stub(&mut harness, "main", StubScreen::NAME, None)?.expect("re-pins main cleanly");
    assert_eq!(
        harness.state(board)?.draw_list(),
        DrawList {
            entries: vec![
                Entry::call_named(&StubScreen::NAME, &1u64, Area::WINDOW),
                Entry::call_named(&StubScreen::NAME, &2u64, Area::WINDOW),
            ],
        }
    );

    // If a pinned screen closes itself without `unpin_screen`, `CorkBoard`'s `#[ended]` removes it.
    let bg_seated = harness.state(board)?.pins[0].actor.seated();
    harness.tell(ActorRef::<StubScreen>::found(bg_seated), &SelfClose)?;
    harness.settle();
    let after_close: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("lists");
    let after_names: Vec<String> = after_close.screens.iter().map(|s| s.name.to_string()).collect();
    assert_eq!(after_names, vec!["main"]);
    assert_eq!(
        harness.state(board)?.draw_list(),
        DrawList { entries: vec![Entry::call_named(&StubScreen::NAME, &2u64, Area::WINDOW)] }
    );

    Ok(())
}

#[test]
fn pin_layers_keep_back_beneath_board_and_top_above_unless_explicitly_moved() -> Result<(), Unheard> {
    // Catches `Back` screens being covered or displaced out of order by `Board` pins, `Top` screens being buried by
    // later default `pin_screen` calls, or `reorder_screen` failing to clamp within a layer or move across layers.
    let mut harness = board_harness()?;

    let _: PinnedScreen = call_tool(
        &mut harness,
        "pin_screen",
        &PinScreen { name: PinName::new("overlay"), kind: StubScreen::NAME, layer: Some(PinLayer::Top), at: None },
    )?
    .expect("pins overlay in Top");
    let _: PinnedScreen = call_tool(
        &mut harness,
        "pin_screen",
        &PinScreen { name: PinName::new("app-a"), kind: StubScreen::NAME, layer: None, at: None },
    )?
    .expect("pins app-a in Board");
    let _: PinnedScreen = call_tool(
        &mut harness,
        "pin_screen",
        &PinScreen { name: PinName::new("bg"), kind: StubScreen::NAME, layer: Some(PinLayer::Back), at: None },
    )?
    .expect("pins bg in Back");
    let _: PinnedScreen = call_tool(
        &mut harness,
        "pin_screen",
        &PinScreen { name: PinName::new("app-b"), kind: StubScreen::NAME, layer: None, at: None },
    )?
    .expect("pins app-b in Board");

    let listed: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("lists");
    let order: Vec<(String, PinLayer)> = listed.screens.iter().map(|s| (s.name.to_string(), s.layer)).collect();
    assert_eq!(
        order,
        vec![
            (String::from("bg"), PinLayer::Back),
            (String::from("app-a"), PinLayer::Board),
            (String::from("app-b"), PinLayer::Board),
            (String::from("overlay"), PinLayer::Top),
        ]
    );

    // Reordering `app-b` to index 0 stays inside `Board` (does not slip behind `bg`).
    let _: Done = call_tool(
        &mut harness,
        "reorder_screen",
        &ReorderScreen { name: PinName::new("app-b"), index: 0, layer: None },
    )?
    .expect("reorders within Board");
    let listed: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("lists");
    let order: Vec<(String, PinLayer)> = listed.screens.iter().map(|s| (s.name.to_string(), s.layer)).collect();
    assert_eq!(
        order,
        vec![
            (String::from("bg"), PinLayer::Back),
            (String::from("app-b"), PinLayer::Board),
            (String::from("app-a"), PinLayer::Board),
            (String::from("overlay"), PinLayer::Top),
        ]
    );

    // Explicit `--layer` moves `bg` out of `Back` to the top of `Top`.
    let _: Done = call_tool(
        &mut harness,
        "reorder_screen",
        &ReorderScreen { name: PinName::new("bg"), index: 99, layer: Some(PinLayer::Top) },
    )?
    .expect("moves bg to Top");
    let listed: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("lists");
    let order: Vec<(String, PinLayer)> = listed.screens.iter().map(|s| (s.name.to_string(), s.layer)).collect();
    assert_eq!(
        order,
        vec![
            (String::from("app-b"), PinLayer::Board),
            (String::from("app-a"), PinLayer::Board),
            (String::from("overlay"), PinLayer::Top),
            (String::from("bg"), PinLayer::Top),
        ]
    );

    Ok(())
}

#[test]
fn corkboard_with_default_pins_publishes_via_library_and_pins_in_layers() -> Result<(), Unheard> {
    // Catches `CorkBoard<(BackDefault, TopDefault)>` failing to register defaults via `Library::Defaults`, failing to
    // auto-pin them into `Back` and `Top`, or `CorkBoardTools` failing to reach a generic `CorkBoard<D>`.
    let (mut harness, _) = library_board_harness::<(BackDefault, TopDefault)>(&[("app.wasm", b"stub")])?;

    let listed: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("lists");
    assert_eq!(
        listed.screens,
        vec![
            PinnedScreen { name: PinName::new("backdrop"), kind: BackDefault::NAME, layer: PinLayer::Back },
            PinnedScreen { name: PinName::new("overlay"), kind: TopDefault::NAME, layer: PinLayer::Top },
        ]
    );

    // Pinning a normal app screen lands between `backdrop` (Back) and `overlay` (Top).
    let _: PinnedScreen = call_tool(
        &mut harness,
        "pin_screen",
        &PinScreen { name: PinName::new("notes"), kind: StubScreen::NAME, layer: None, at: None },
    )?
    .expect("pins notes");
    let listed: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("lists");
    let order: Vec<(String, PinLayer)> = listed.screens.iter().map(|s| (s.name.to_string(), s.layer)).collect();
    assert_eq!(
        order,
        vec![
            (String::from("backdrop"), PinLayer::Back),
            (String::from("notes"), PinLayer::Board),
            (String::from("overlay"), PinLayer::Top),
        ]
    );

    Ok(())
}

#[test]
fn corkboard_deduplicates_shared_wasm_bytes_across_default_pins() -> Result<(), Unheard> {
    // Catches two `DefaultPin` types exported from one shared `.wasm` bundle being sent twice in `Defaults`, which
    // would trip `Defaulted::Twice` and prevent either default from pinning.
    let (mut harness, _) = library_board_harness::<(SharedA, SharedB)>(&[])?;

    let listed: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("lists");
    assert_eq!(
        listed.screens,
        vec![
            PinnedScreen { name: PinName::new("shared-a"), kind: SharedA::NAME, layer: PinLayer::Back },
            PinnedScreen { name: PinName::new("shared-b"), kind: SharedB::NAME, layer: PinLayer::Top },
        ]
    );

    Ok(())
}

#[test]
fn code_override_wins_over_bundled_default_pin_on_startup() -> Result<(), Unheard> {
    // Catches a bundled default overwriting a newer module already present in `Code`, or `CorkBoard<D>` failing to pin
    // a default when `Library` answers `Defaulted::Taken { published: 0, kept: 1 }`.
    let (mut harness, begun) = library_board_harness::<TopDefault>(&[("override.wasm", OVERRIDE_WASM)])?;

    let listed: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("lists");
    assert_eq!(
        listed.screens,
        vec![PinnedScreen { name: PinName::new("overlay"), kind: TopDefault::NAME, layer: PinLayer::Top }]
    );

    // Verify `TopDefault` was spawned from `OVERRIDE_WASM`'s bytes rather than `TOP_WASM`'s bundled bytes.
    let spawned = begun.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(spawned.as_slice(), &[(TopDefault::NAME, OVERRIDE_WASM.to_vec())]);

    Ok(())
}

#[test]
fn every_list_sheet_is_bounded() {
    // Catches a tool whose output carries an unbounded sequence without a limit and omitted count (ADR-0037).
    let sheets = CorkBoardTools::sheets();
    let refused: Vec<(&str, aethereal_tools::ListBoundFault)> = sheets
        .iter()
        // `list_screens` is bounded by the screens pinned to the board.
        .filter(|sheet| !&["list_screens"].contains(&sheet.name.as_str()))
        .filter_map(|sheet| aethereal_tools::list_bound(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}

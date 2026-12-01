//! Tests for [`PinName`], [`CorkBoardTools`] command-line flags, and [`CorkBoard`]'s full pin / resize / reorder /
//! unpin / crash-cleanup lifecycle using real `turn.spawn_named::<Pinned>`.

use super::*;
use aethereal_actor::{
    ActorRef, Anywhere, Birth, BlobId, BlobType, Bytes, Declared, Given, Guests, Handle, Links, Prepare, Publisher,
    Render, Runs, Tick, Unfit,
};
use aethereal_data::{Budget, Schema, SchemaNodes, from_bytes, from_json, to_bytes, to_json};
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, WindowFormat};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::{Harness, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Unbuilt};
use aethereal_tools::{CallTool, Called, Caller, CommandLine, Done, FlagsFault, ListTools, Tool, ToolSheet, Tools};
use aethereal_window::{InitialWindows, Mode, Opening, Surface, WindowFeed, Windows};
use core::any::Any;
use std::sync::Arc;

const SURFACE: Surface = Surface { width: 1280, height: 720, scale: 1.0 };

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

/// In-process `Guests` implementation backed by `Links` with zero locks or shared mutable state, so `CorkBoard` tests
/// exercise real `turn.spawn_named::<Pinned>` without compiling WASM during unit tests.
struct NativeGuests {
    links: Links,
    kinds: Vec<KindName>,
    declared: Arc<[&'static Declared]>,
}

impl NativeGuests {
    fn new() -> Self {
        let links = Links::default().with::<StubScreen>().with::<BadConfigScreen>();
        let kinds = vec![StubScreen::NAME, BadConfigScreen::NAME];
        let declared: Arc<[&'static Declared]> =
            Arc::from([Declared::of::<StubScreen>(), Declared::of::<BadConfigScreen>()]);

        Self { links, kinds, declared }
    }
}

impl Guests for NativeGuests {
    fn load(&self, _: BlobId, _: &[u8]) -> Result<(), Unfit> {
        Ok(())
    }

    fn unload(&self, _: BlobId) {}

    fn made(&self, code: BlobId, declared: &'static Declared) -> Option<&'static BlobType> {
        self.links
            .get(declared.name())
            .map(|link| &*Box::leak(Box::new(BlobType { blob: code, declared: link.declared })))
    }

    fn named(&self, code: BlobId, kind: &KindName) -> Option<&'static BlobType> {
        self.links.get(kind).map(|link| &*Box::leak(Box::new(BlobType { blob: code, declared: link.declared })))
    }

    fn kinds(&self, _: BlobId) -> Vec<KindName> {
        self.kinds.clone()
    }

    fn types(&self, _: BlobId) -> Option<Arc<[&'static Declared]>> {
        Some(Arc::clone(&self.declared))
    }

    fn begin(
        &self,
        _: &Bytes,
        made: &'static BlobType,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        let Some(link) = self.links.get(made.declared.name()) else {
            return Err(Refused::NotMade);
        };
        (link.begin)(config, birth)
    }
}

/// Tiny test root holding the engine's publisher to publish our native stub module.
#[derive(Bound)]
#[kind(name = "aether.ui.test.pub_config")]
struct PubConfig {
    publisher: Given<Publisher>,
    module: Bytes,
}

#[derive(Plain)]
#[kind(name = "aether.ui.test.pub_failed")]
struct PubFailed;

#[derive(Bound)]
#[kind(name = "aether.ui.test.pub_root")]
struct PubRoot {
    publisher: Handle<Publisher>,
}

#[actor]
impl PubRoot {
    fn begin(config: PubConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let publisher = turn.take(config.publisher)?;
        if turn.publish(&publisher, &[config.module]).is_err() {
            return Err(Fault::new(&PubFailed)?);
        }

        Ok(Self { publisher })
    }
}

impl Bootstrap<Desk> for PubRoot {
    const SECTION: &'static str = "pub_root";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(), Unbuilt> {
        let publisher = cx.publisher()?;
        let module = cx.put_code(b"stub".to_vec())?;
        cx.begin(&(), PubConfig { publisher, module })?;

        Ok(())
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
    let settings = EngineSettings { read_limit: 1 << 20, mail_bytes: 0, blob_bytes: 1 << 24, ..Default::default() };
    let program = Desk::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_guests(Arc::new(NativeGuests::new()))
        .with_engine(settings)
        .root::<PubRoot>()
        .root::<Windows>()
        .root::<Renderer>()
        .root::<Tools>()
        .root::<CorkBoard>();
    let mut harness = Harness::of(program)?;
    harness.settle();

    Ok(harness)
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
    // Catches a `#[flag]` mismatch (`Offered::BadFlags`) or a CLI form that fails to read `PinName`, `KindName`, or
    // `--at` on `CorkBoardTools`.
    let sheets: Vec<ToolSheet> = CorkBoardTools::sheets();
    let refused: Vec<(&str, FlagsFault)> = sheets
        .iter()
        .filter_map(|sheet| CommandLine::of(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();
    assert!(refused.is_empty(), "{refused:?}");

    let pin_sheet = sheets.iter().find(|sheet| sheet.name == "pin_screen").expect("pin_screen sheet");
    let cli = CommandLine::of(pin_sheet).expect("pin_screen CLI");
    let bytes = cli.input("notes aether.guest.notes --at 0", &mut Budget::new(1024)).expect("parses CLI");
    let parsed = from_bytes::<PinScreen>(&bytes, &mut Budget::new(1024)).expect("decodes PinScreen");
    assert_eq!(
        parsed,
        PinScreen { name: PinName::new("notes"), kind: KindName::new("aether.guest.notes"), at: Some(0) }
    );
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
    let missing: Result<PinnedScreen, String> = call_tool(
        &mut harness,
        "pin_screen",
        &PinScreen { name: PinName::new("ghost"), kind: KindName::new("aether.ui.test.missing"), at: None },
    )?;
    assert!(missing.as_ref().is_err_and(|why| why.contains("no code is published")), "{missing:?}");

    let bad_cfg: Result<PinnedScreen, String> = call_tool(
        &mut harness,
        "pin_screen",
        &PinScreen { name: PinName::new("bad"), kind: BadConfigScreen::NAME, at: None },
    )?;
    assert!(bad_cfg.as_ref().is_err_and(|why| why.contains("PinConfig")), "{bad_cfg:?}");

    // Pin two screens: `main` then `bg` inserted at index 0 (bottom).
    let main_pinned: PinnedScreen = call_tool(
        &mut harness,
        "pin_screen",
        &PinScreen { name: PinName::new("main"), kind: StubScreen::NAME, at: None },
    )?
    .expect("pins main");
    assert_eq!(main_pinned, PinnedScreen { name: PinName::new("main"), kind: StubScreen::NAME });

    let dup: Result<PinnedScreen, String> = call_tool(
        &mut harness,
        "pin_screen",
        &PinScreen { name: PinName::new("main"), kind: StubScreen::NAME, at: None },
    )?;
    assert!(dup.as_ref().is_err_and(|why| why.contains("already pinned")), "{dup:?}");

    let _: PinnedScreen = call_tool(
        &mut harness,
        "pin_screen",
        &PinScreen { name: PinName::new("bg"), kind: StubScreen::NAME, at: Some(0) },
    )?
    .expect("pins bg at 0");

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

    // Reorder `bg` to top (index 1).
    let _: Done = call_tool(&mut harness, "reorder_screen", &ReorderScreen { name: PinName::new("bg"), index: 1 })?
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
    let _: PinnedScreen = call_tool(
        &mut harness,
        "pin_screen",
        &PinScreen { name: PinName::new("main"), kind: StubScreen::NAME, at: None },
    )?
    .expect("re-pins main cleanly");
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

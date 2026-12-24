//! Tests for [`PinName`], [`PinLayer`], [`CorkBoardTools`] command-line flags, [`CorkBoard`]'s full pin / layer /
//! resize / reorder / unpin / crash-cleanup lifecycle, and [`CorkBoard<D>`] bundled [`DefaultPins`] startup via
//! [`Library`] (`Defaults` + `Code` override precedence), and what it tells each [`BoardSubscribe`]r as [`BoardEvent`].

use super::*;
use crate::desk::Desk;
use crate::prelude::{Button, Column, Inside, Popup, Raises, Side, Text, TextInput};
use crate::widgets::{Enter, Trigger};
use crate::{Controls, LayoutFindingKind, Screen, Target};
use aethereal_actor::{
    Actor, ActorRef, Anywhere, Birth, BlobId, BlobType, Bytes, Declared, Guests, Held, Links, Prepare, Render, Reply,
    Root, Runs, Service, ServiceFuture, Services, Spares, Tick, Unfit,
};
use aethereal_data::{Budget, FilePath, Schema, SchemaNodes, Str, from_bytes, from_json, text, to_bytes, to_json};
use aethereal_files::{
    ByteRange, Files, FilesConfig, Listing, ListingEntries, Namespace, Read, ReadPart, Reading, ReadingPart, Removing,
    Stat, Stating, Storage, Unlisted, Unread, Unremoved, Unwritten, Writing,
};
use aethereal_library::Library;
use aethereal_render::Renderer;
use aethereal_render::pass::Interface;
use aethereal_substrate::harness::{Askable, Harness, Steps, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Inline, InlineBlocking, Jobs, Unbuilt};
use aethereal_tools::{CallTool, Called, Caller, CommandLine, Done, FlagsFault, ListTools, ToolSheet, Tools};
use aethereal_window::{Surface, Windows};
use core::time::Duration;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

const BACK_WASM: &[u8] = b"back-wasm";
const TOP_WASM: &[u8] = b"top-wasm";
const SHARED_WASM: &[u8] = b"shared-wasm";
const OVERRIDE_WASM: &[u8] = b"override-wasm";

/// A stub pinned screen actor that records its initial config, where it stands, and every [`Resize`] received, and
/// closes on [`Unpin`] or on [`SelfClose`].
#[derive(Debug, Plain)]
#[kind(name = "aether.ui.test.stub_screen")]
struct StubScreen {
    name: PinName,
    path: ActorPath,
    viewports: Vec<Viewport>,
}

/// Tells [`StubScreen`] to close itself without going through `unpin_screen`, to verify `CorkBoard`'s `#[ended]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.test.self_close")]
struct SelfClose;

#[actor(parent = Anywhere, key = u64)]
impl StubScreen {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { name: config.name, path: turn.path().clone(), viewports: vec![config.viewport] })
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

    #[tell]
    #[allow(clippy::unused_self, reason = "handler takes &mut self")]
    fn trap(&mut self, _: Trap) -> Result<(), Fault> {
        Err(Fault::new(&Trap)?)
    }
}

/// Tells [`StubScreen`] to fail its turn, as a screen that traps does, to verify `CorkBoard` tells its subscribers the
/// screen faulted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.test.trap")]
struct Trap;

/// A live `#[actor(with(crate::screen))]` pinned screen used to test `inspect_screen` and `drive_screen` end to end
/// through `CorkBoard` and `Tools`.
#[derive(Bound)]
#[kind(name = "aether.ui.test.interactive_screen")]
struct InteractiveScreen {
    count: u32,
    draft: Str,
    ui: Screen,
}

crate::style! {
    live_root { gap: 8, padding: 12 }
    live_btn { width: 140, height: 32 }
    live_tiny_btn { width: 8, height: 8 }
    live_input { width: 200, height: 32 }
    live_text { width: 120, height: 24 }
}

crate::view! { InteractiveScreen, ui,
    Column { style: live_root,
        Text { style: live_text, "count: {self.count}" }
        Text { style: live_text, "draft: {self.draft}" }
        Button { style: live_btn, click => self.increment(),
            Text { style: live_text, "Increment" }
        }
        Button { style: live_tiny_btn, click => self.increment(),
            Text { style: live_text, "Tiny" }
        }
        Popup { side: Side::Below, modal: false, inside: Inside::default(), trigger: Trigger::Hover,
            Text { style: live_text, "Details" }
            Text { style: live_text, "Popup Body" }
        }
        TextInput { style: live_input, text: String::from(self.draft.as_str()), most_lines: 1, enter: Enter::Submits, change => |v: String| self.draft = Str::from_owned(v), submit: Raises::Nothing, blur: Raises::Nothing }
    }
}

impl Controls for InteractiveScreen {}

#[crate::events]
impl InteractiveScreen {
    fn increment(&mut self, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.count += 1;

        Ok(())
    }
}

#[actor(parent = Anywhere, key = u64, with(crate::screen))]
impl InteractiveScreen {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(config.frame);
        let ui = Screen::begin(target, config.viewport, turn)?;

        Ok(Self { count: 0, draft: Str::empty(), ui })
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    #[allow(clippy::unused_self, reason = "handler takes &mut self")]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

/// Tells a listener to send [`BoardSubscribe`] again, as a subscriber that forgot it had does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.test.resubscribe")]
struct Resubscribe;

/// Tells a listener to close, so `CorkBoard` lets it go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.test.leave")]
struct Leave;

/// Asks a listener for what it has heard once it has heard the board say it is ready: answered with [`Heard`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.test.when_ready")]
struct WhenReady;

/// Every [`BoardEvent`] a listener has heard, in order.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.test.heard")]
struct Heard {
    events: Vec<BoardEvent>,
}

/// What a listener begins with: nothing heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.test.listener_config")]
struct ListenerConfig;

/// A root that subscribes to the board `CorkBoard<D>` as it begins and keeps each [`BoardEvent`] it hears, in order.
macro_rules! listener {
    ($ty:ident, $kind:literal) => {
        struct $ty<D = ()> {
            heard: Vec<BoardEvent>,
            /// Each [`WhenReady`] asked before the board said it was ready.
            waiting: Vec<Held<Heard>>,
            board: PhantomData<fn() -> D>,
        }

        impl<D> $ty<D> {
            fn has_heard_ready(&self) -> bool {
                self.heard.iter().any(|event| matches!(event, BoardEvent::Ready { .. }))
            }
        }

        impl<D> Schema for $ty<D> {
            const SHAPE: Shape = Shape::Struct {
                name: stringify!($ty),
                fields: &[
                    Field { name: "heard", shape: Vec::<BoardEvent>::SHAPE },
                    Field { name: "waiting", shape: Vec::<Held<Heard>>::SHAPE },
                ],
            };
        }

        impl<D> Kind for $ty<D> {
            const NAME: KindName = KindName::new($kind);
        }

        impl<D, B: Boundary> Encode<B> for $ty<D>
        where
            Vec<BoardEvent>: Encode<B>,
            Vec<Held<Heard>>: Encode<B>,
        {
            fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
                self.heard.encode(out)?;
                self.waiting.encode(out)
            }
        }

        impl<D, B: Boundary> Decode<B> for $ty<D>
        where
            Vec<BoardEvent>: Decode<B>,
            Vec<Held<Heard>>: Decode<B>,
        {
            fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
                Ok(Self { heard: Vec::decode(input)?, waiting: Vec::decode(input)?, board: PhantomData })
            }
        }

        #[actor(depends(CorkBoard<D>))]
        impl<D: DefaultPins> $ty<D> {
            fn begin(_: ListenerConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
                turn.to(path::<CorkBoard<D>>(())).send(&BoardSubscribe)?;
                Ok(Self { heard: Vec::new(), waiting: Vec::new(), board: PhantomData })
            }

            #[tell]
            fn board_event(&mut self, event: BoardEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
                self.heard.push(event);
                if !self.has_heard_ready() {
                    return Ok(());
                }
                let heard = Heard { events: self.heard.clone() };
                for held in self.waiting.drain(..) {
                    turn.answer(held, &heard)?;
                }
                Ok(())
            }

            #[request]
            fn when_ready(&mut self, _: WhenReady, turn: &mut Turn<'_, Self>) -> Result<Reply<Heard>, Fault> {
                if self.has_heard_ready() {
                    return Ok(Reply::Now(Heard { events: self.heard.clone() }));
                }
                let (held, later) = turn.hold();
                self.waiting.push(held);
                Ok(Reply::Later(later))
            }

            #[tell]
            #[allow(clippy::unused_self, reason = "handler takes &mut self")]
            fn resubscribe(&mut self, _: Resubscribe, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
                turn.to(path::<CorkBoard<D>>(())).send(&BoardSubscribe)?;
                Ok(())
            }

            #[tell]
            #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
            #[allow(clippy::unused_self, reason = "handler takes &mut self")]
            fn leave(&mut self, _: Leave, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
                turn.close();
                Ok(())
            }
        }

        impl<D: DefaultPins> Bootstrap<Desk> for $ty<D> {
            const SECTION: &'static str = $kind;
            type Settings = ();
            type Needs = ();
            type Provides = ();

            async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(), Unbuilt> {
                cx.begin(&(), ListenerConfig)?;

                Ok(())
            }
        }
    };
}

listener!(Listener, "aether.ui.test.listener");
listener!(Latecomer, "aether.ui.test.latecomer");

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
            .with::<InteractiveScreen>()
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
            _ => vec![StubScreen::NAME, InteractiveScreen::NAME, BadConfigScreen::NAME],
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

    fn made(&self, code: BlobId, declared: &'static Declared) -> Option<Arc<BlobType>> {
        let kinds = self.kinds(code);
        if !kinds.iter().any(|kind| kind == declared.name()) {
            return None;
        }
        self.links.get(declared.name()).map(|link| {
            Arc::new(BlobType { blob: code, declared: aethereal_actor::DeclaredRef::from_static(link.declared) })
        })
    }

    fn named(&self, code: BlobId, kind: &KindName) -> Option<Arc<BlobType>> {
        let kinds = self.kinds(code);
        if !kinds.iter().any(|made| made == kind) {
            return None;
        }
        self.links.get(kind).map(|link| {
            Arc::new(BlobType { blob: code, declared: aethereal_actor::DeclaredRef::from_static(link.declared) })
        })
    }

    fn kinds(&self, code: BlobId) -> Vec<KindName> {
        self.loaded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&code)
            .map_or_else(|| vec![StubScreen::NAME, BadConfigScreen::NAME], |(kinds, _)| kinds.clone())
    }

    fn types(&self, code: BlobId) -> Option<Arc<[aethereal_actor::DeclaredRef]>> {
        let kinds = self.kinds(code);
        let declared: Vec<aethereal_actor::DeclaredRef> = kinds
            .iter()
            .filter_map(|kind| {
                self.links.get(kind).map(|link| aethereal_actor::DeclaredRef::from_static(link.declared))
            })
            .collect();
        Some(Arc::from(declared))
    }

    fn begin(
        &self,
        code: &Bytes,
        made: &Arc<BlobType>,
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

        ServiceFuture::ready(Read { bytes, lent })
    }

    fn read_range<'a>(&'a self, _: Namespace, path: &'a FilePath, range: ByteRange, lent: Spares) -> ReadingPart<'a> {
        let part = self.files.lock().unwrap_or_else(PoisonError::into_inner).get(path).map(|file| range.part_of(file));
        let part = part.ok_or(Unread::Missing);

        ServiceFuture::ready(ReadPart { part, lent })
    }

    fn stat<'a>(&'a self, _: Namespace, path: &'a FilePath) -> Stating<'a> {
        let bytes = self.files.lock().unwrap_or_else(PoisonError::into_inner).get(path).map(Vec::len);
        let stat = bytes.map(|bytes| Stat { bytes: u64::try_from(bytes).unwrap_or(u64::MAX), modified: None });
        let stat = stat.ok_or(Unread::Missing);

        ServiceFuture::ready(stat)
    }

    fn write<'a>(&'a self, _: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner).insert(path.clone(), bytes);

        ServiceFuture::ready(Ok(()))
    }

    fn append<'a>(&'a self, _: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner).entry(path.clone()).or_default().extend(bytes);

        ServiceFuture::ready(Ok(()))
    }

    fn remove<'a>(&'a self, _: Namespace, path: &'a FilePath) -> Removing<'a> {
        let removed = self.files.lock().unwrap_or_else(PoisonError::into_inner).remove(path);

        ServiceFuture::ready(removed.map(drop).ok_or(Unremoved::Missing))
    }

    fn open_staged<'a>(&'a self, _: u64, _: Namespace, _: &'a FilePath) -> Writing<'a> {
        ServiceFuture::ready(Err(Unwritten::Unavailable))
    }

    fn write_staged(&self, _: u64, _: Vec<u8>) -> Writing<'_> {
        ServiceFuture::ready(Err(Unwritten::Unavailable))
    }

    fn commit_staged(&self, _: u64) -> Writing<'_> {
        ServiceFuture::ready(Err(Unwritten::Unavailable))
    }

    fn discard_staged(&self, _: u64) -> Writing<'_> {
        ServiceFuture::ready(Err(Unwritten::Unavailable))
    }

    fn list(&self, _: Namespace) -> Listing<'_> {
        let paths: Vec<FilePath> = self.files.lock().unwrap_or_else(PoisonError::into_inner).keys().cloned().collect();

        ServiceFuture::ready(Ok(paths))
    }

    /// It lists no entries, which nothing here asks for.
    fn list_entries<'a>(&'a self, _: Namespace, _: Option<&'a FilePath>) -> ListingEntries<'a> {
        ServiceFuture::ready(Err(Unlisted::Unavailable))
    }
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
        .root::<CorkBoard<D>>()
        .root::<Listener<D>>();
    let services = Service::<dyn Storage>::of(Arc::new(MemoryCode::with_files(code_files))).added_to(Services::none());
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))) as Arc<dyn Jobs>);
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let _ = heard_when_ready::<Listener<D>>(&mut harness)?;
    let library = harness.root::<Library>();
    let open = harness.ask(library, &aethereal_library::Defaults { modules: Vec::new() })?;
    let _ = harness.answer(open)?;
    harness.settle();

    Ok((harness, begun))
}

/// What the listening root `L` has heard, once it has heard the board say it is ready: `Library` takes the board's
/// defaults over jobs an idle engine does not count, so a test waits on the board's own word, not on the engine
/// settling.
fn heard_when_ready<L>(harness: &mut Harness<Desk>) -> Result<Vec<BoardEvent>, Unheard>
where
    L: Actor<Key = ()> + Root,
    ActorRef<L>: Askable<WhenReady, Answer = Heard>,
{
    let listener = harness.root::<L>();
    let asked = harness.ask(listener, &WhenReady)?;
    let Answered::Yes(Heard { events }) = harness.answer(asked)? else {
        panic!("a listener answers `WhenReady`");
    };
    harness.settle();

    Ok(events)
}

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
            Ok(from_bytes::<O>(&data, &mut Budget::new(1 << 16))?)
        }
        Answered::Yes(Called::Refused(why)) => Err(why),
        other => Err(text!("unexpected answer: {other:?}")),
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

    let inspect_sheet = sheets.iter().find(|sheet| sheet.name == "inspect_screen").expect("inspect_screen sheet");
    let inspect_cli = CommandLine::of(inspect_sheet).expect("inspect_screen CLI");
    let bytes = inspect_cli.input("desk -f 0/1", &mut Budget::new(1024)).expect("parses inspect_screen CLI");
    let parsed = from_bytes::<InspectBoardScreen>(&bytes, &mut Budget::new(1024)).expect("decodes InspectBoardScreen");
    assert_eq!(
        parsed,
        InspectBoardScreen {
            name: PinName::new("desk"),
            focus_path: Some(Str::from_static("0/1")),
            include_non_interactive: None,
        }
    );
}

fn pin_stub(
    harness: &mut Harness<Desk>,
    name: &'static str,
    kind: KindName,
    at: Option<u32>,
) -> Result<Result<PinnedScreen, Str>, Unheard> {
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
    assert_eq!(main_pinned, pinned("main", StubScreen::NAME, PinLayer::Board, 0));

    let dup = pin_stub(&mut harness, "main", StubScreen::NAME, None)?;
    assert!(dup.as_ref().is_err_and(|why| why.contains("already pinned")), "{dup:?}");

    let _ = pin_stub(&mut harness, "bg", StubScreen::NAME, Some(0))?.expect("pins bg at 0");

    let listed: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("lists");
    let names: Vec<String> = listed.screens.iter().map(|s| s.name.to_string()).collect();
    assert_eq!(names, vec!["bg", "main"]);
    // Catches a listed path the board made up rather than the one each screen stands at, as the screen itself reads
    // it, or a board path other than the board's own.
    assert_eq!(listed.board, board_path());
    assert_eq!(listed.viewport, harness.state(board)?.viewport());
    let seated: Vec<_> = harness.state(board)?.pins.iter().map(|pin| pin.actor.seated()).collect();
    let mut stood = Vec::new();
    for actor in seated {
        stood.push(harness.state(ActorRef::<StubScreen>::found(actor))?.path.clone());
    }
    let listed_paths: Vec<ActorPath> = listed.screens.iter().map(|screen| screen.actor.clone()).collect();
    assert_eq!(listed_paths, stood);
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
            pinned("backdrop", BackDefault::NAME, PinLayer::Back, 0),
            pinned("overlay", TopDefault::NAME, PinLayer::Top, 1),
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
        vec![pinned("shared-a", SharedA::NAME, PinLayer::Back, 0), pinned("shared-b", SharedB::NAME, PinLayer::Top, 1),]
    );

    Ok(())
}

#[test]
fn code_override_wins_over_bundled_default_pin_on_startup() -> Result<(), Unheard> {
    // Catches a bundled default overwriting a newer module already present in `Code`, or `CorkBoard<D>` failing to pin
    // a default when `Library` answers `Defaulted::Taken { published: 0, kept: 1 }`.
    let (mut harness, begun) = library_board_harness::<TopDefault>(&[("override.wasm", OVERRIDE_WASM)])?;

    let listed: ScreenList = call_tool(&mut harness, "list_screens", &ListScreens)?.expect("lists");
    assert_eq!(listed.screens, vec![pinned("overlay", TopDefault::NAME, PinLayer::Top, 0)]);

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
        // `list_screens` is bounded by the screens pinned to the board; `inspect_screen` is bounded by the widgets
        // laid out on the single inspected screen (and optionally scoped by `focus_path`).
        .filter(|sheet| !&["list_screens", "inspect_screen"].contains(&sheet.name.as_str()))
        .filter_map(|sheet| aethereal_tools::list_bound(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
        .collect();

    assert!(refused.is_empty(), "{refused:?}");
}

/// Where the board stands in every test: a root, its path its kind alone.
fn board_path() -> ActorPath {
    ActorPath::from_root(&PathSegment::new(CorkBoard::<()>::NAME, &()))
}

/// A screen as the board reports it pinned: named `name`, of `kind` in `layer`, its actor keyed beneath the board by
/// the `slot` it was spawned into.
fn pinned(name: &'static str, kind: KindName, layer: PinLayer, slot: u64) -> PinnedScreen {
    let actor = board_path().child(&PathSegment::new(kind.clone(), &slot)).expect("one segment beneath a root");

    PinnedScreen { name: PinName::new(name), kind, layer, actor }
}

/// What the program's [`Listener`] has heard from its board `CorkBoard<D>`.
fn heard<D: DefaultPins>(harness: &mut Harness<Desk>) -> Result<Vec<BoardEvent>, Unheard> {
    let listener = harness.root::<Listener<D>>();

    Ok(harness.state(listener)?.heard.clone())
}

/// The screens `(BackDefault, TopDefault)` pin as the board starts.
fn default_screens() -> Vec<PinnedScreen> {
    vec![
        pinned("backdrop", BackDefault::NAME, PinLayer::Back, 0),
        pinned("overlay", TopDefault::NAME, PinLayer::Top, 1),
    ]
}

#[test]
fn an_early_subscriber_hears_loading_then_ready_with_the_defaults_pinned() -> Result<(), Unheard> {
    // Catches a board that says it is ready before `Library` has taken its defaults and they are pinned, that never
    // says so to a subscriber who asked while loading, or that tells each default pinned beside `Ready`.
    let (mut harness, _) = library_board_harness::<(BackDefault, TopDefault)>(&[])?;

    assert_eq!(
        heard::<(BackDefault, TopDefault)>(&mut harness)?,
        vec![BoardEvent::Loading, BoardEvent::Ready { screens: default_screens() }]
    );

    Ok(())
}

#[test]
fn a_late_subscriber_hears_ready_at_once_and_only_once_however_often_it_asks() -> Result<(), Unheard> {
    // Catches a subscriber who asks after the defaults settled left waiting for a `Ready` already sent, or one that asks
    // twice held twice and told everything twice.
    let (mut harness, _) = library_board_harness::<(BackDefault, TopDefault)>(&[("app.wasm", b"stub")])?;
    harness.add_root::<Latecomer<(BackDefault, TopDefault)>>(&(), ListenerConfig)?;
    let latecomer = harness.root::<Latecomer<(BackDefault, TopDefault)>>();
    harness.tell(latecomer, &Resubscribe)?;

    assert_eq!(
        heard_when_ready::<Latecomer<(BackDefault, TopDefault)>>(&mut harness)?,
        vec![BoardEvent::Ready { screens: default_screens() }]
    );

    let _ = pin_stub(&mut harness, "notes", StubScreen::NAME, None)?.expect("pins notes");
    let notes = pinned("notes", StubScreen::NAME, PinLayer::Board, 2);
    assert_eq!(
        harness.state(latecomer)?.heard,
        vec![BoardEvent::Ready { screens: default_screens() }, BoardEvent::ScreenPinned(notes)]
    );

    Ok(())
}

#[test]
fn a_board_with_no_defaults_is_ready_with_no_screens_from_its_start() -> Result<(), Unheard> {
    // Catches a board declaring no defaults left `Loading` for ever, as nothing would ever answer its `Defaults`.
    let mut harness = board_harness()?;

    assert_eq!(heard::<()>(&mut harness)?, vec![BoardEvent::Ready { screens: Vec::new() }]);

    Ok(())
}

#[test]
fn a_subscriber_hears_each_screen_pinned_reordered_unpinned_and_ended_and_is_let_go_as_it_ends() -> Result<(), Unheard>
{
    // Catches a change to the board kept from its subscribers, a reorder told with the index asked rather than the one
    // clamped to, a screen that closed itself told as faulted or one that failed told as clean, a screen unpinned
    // through the tool also told as ended, and a subscriber that ended kept and sent to.
    let mut harness = board_harness()?;
    let board = harness.root::<CorkBoard>();
    let screen = |name: &'static str, slot: u64| pinned(name, StubScreen::NAME, PinLayer::Board, slot);

    let _ = pin_stub(&mut harness, "notes", StubScreen::NAME, None)?.expect("pins notes");
    let _ = pin_stub(&mut harness, "clock", StubScreen::NAME, None)?.expect("pins clock");
    let _ = pin_stub(&mut harness, "chart", StubScreen::NAME, None)?.expect("pins chart");
    let _: Done = call_tool(
        &mut harness,
        "reorder_screen",
        &ReorderScreen { name: PinName::new("notes"), index: 99, layer: None },
    )?
    .expect("reorders notes");
    let _: Done =
        call_tool(&mut harness, "unpin_screen", &UnpinScreen { name: PinName::new("clock") })?.expect("unpins");
    let seated: Vec<_> = harness.state(board)?.pins.iter().map(|pin| pin.actor.seated()).collect();
    let [chart, notes] = seated.as_slice() else {
        panic!("chart and notes stay pinned: {seated:?}");
    };
    harness.tell(ActorRef::<StubScreen>::found(*chart), &SelfClose)?;
    harness.settle();
    harness.tell(ActorRef::<StubScreen>::found(*notes), &Trap)?;
    harness.settle();

    assert_eq!(
        heard::<()>(&mut harness)?,
        vec![
            BoardEvent::Ready { screens: Vec::new() },
            BoardEvent::ScreenPinned(screen("notes", 0)),
            BoardEvent::ScreenPinned(screen("clock", 1)),
            BoardEvent::ScreenPinned(screen("chart", 2)),
            BoardEvent::ScreenReordered { name: PinName::new("notes"), layer: PinLayer::Board, index: 2 },
            BoardEvent::ScreenUnpinned { name: PinName::new("clock"), kind: StubScreen::NAME, layer: PinLayer::Board },
            BoardEvent::ScreenEnded {
                name: PinName::new("chart"),
                kind: StubScreen::NAME,
                layer: PinLayer::Board,
                faulted: false,
            },
            BoardEvent::ScreenEnded {
                name: PinName::new("notes"),
                kind: StubScreen::NAME,
                layer: PinLayer::Board,
                faulted: true,
            },
        ]
    );

    let listener = harness.root::<Listener>();
    harness.tell(listener, &Leave)?;
    harness.settle();
    assert!(harness.state(board)?.subscribers.references().is_empty(), "the ended listener is let go");

    Ok(())
}

fn inspect_live(harness: &mut Harness<Desk>, name: &'static str) -> Result<ScreenInspected, Unheard> {
    Ok(call_tool(
        harness,
        "inspect_screen",
        &InspectBoardScreen { name: PinName::new(name), focus_path: None, include_non_interactive: Some(true) },
    )?
    .expect("inspect_screen succeeds"))
}

fn drive_live(
    harness: &mut Harness<Desk>,
    name: &'static str,
    action: SandboxAction,
) -> Result<SandboxInputApplied, Unheard> {
    Ok(call_tool(harness, "drive_screen", &DriveBoardScreen { name: PinName::new(name), action })?
        .expect("drive_screen succeeds"))
}

fn step_frames(harness: &mut Harness<Desk>, frames: usize) {
    for _ in 0..frames {
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }
}

#[test]
fn corkboard_inspect_screen_and_drive_screen_navigate_live_pinned_screens_semantically() -> Result<(), Unheard> {
    // Catches `inspect_screen` or `drive_screen` failing to forward through `CorkBoard` onto a live pinned `Screen`,
    // missing layout findings, or failing semantic `ClickPath`/`HoverPath`/`ClickLabel`/`TypeText` dispatch without
    // pixel coordinates.
    let mut harness = board_harness()?;
    let _ = pin_stub(&mut harness, "desk", InteractiveScreen::NAME, None)?.expect("pins interactive screen");
    step_frames(&mut harness, 3);

    let snapshot = inspect_live(&mut harness, "desk")?;
    assert!(snapshot.nodes.iter().any(|node| node.text.as_str() == "count: 0"), "{:?}", snapshot.nodes);
    let increment_path = snapshot
        .nodes
        .iter()
        .find(|node| node.interactive && node.text.as_str() == "Increment")
        .expect("interactive Increment button")
        .path
        .clone();
    let popup_path = snapshot
        .nodes
        .iter()
        .find(|node| node.interactive && node.text.starts_with("Details"))
        .expect("interactive Details hover trigger")
        .path
        .clone();
    let input_path = snapshot
        .nodes
        .iter()
        .find(|node| node.interactive && node.path != increment_path && node.path != popup_path && node.text.is_empty())
        .expect("interactive TextInput")
        .path
        .clone();
    assert!(snapshot.findings.iter().any(|finding| finding.kind == LayoutFindingKind::SmallHitTarget));

    let interactive_only: ScreenInspected = call_tool(
        &mut harness,
        "inspect_screen",
        &InspectBoardScreen {
            name: PinName::new("desk"),
            focus_path: Some(increment_path.clone()),
            include_non_interactive: Some(false),
        },
    )?
    .expect("scoped inspect_screen succeeds");
    assert_eq!(interactive_only.nodes.len(), 1);
    assert_eq!(interactive_only.nodes[0].path, increment_path);

    let click_path = drive_live(&mut harness, "desk", SandboxAction::ClickPath { path: increment_path.clone() })?;
    assert!(click_path.applied && click_path.raised_events >= 1);
    assert_eq!(click_path.hit_path.as_ref(), Some(&increment_path));
    step_frames(&mut harness, 1);
    assert!(inspect_live(&mut harness, "desk")?.nodes.iter().any(|node| node.text.as_str() == "count: 1"));

    let click_label =
        drive_live(&mut harness, "desk", SandboxAction::ClickLabel { text: Str::from_static("Increment") })?;
    assert!(click_label.applied);
    assert_eq!(click_label.hit_path.as_ref(), Some(&increment_path));
    step_frames(&mut harness, 1);
    assert!(inspect_live(&mut harness, "desk")?.nodes.iter().any(|node| node.text.as_str() == "count: 2"));

    let hover = drive_live(&mut harness, "desk", SandboxAction::HoverPath { path: popup_path.clone() })?;
    assert!(hover.applied);
    assert_eq!(hover.hit_path.as_ref(), Some(&popup_path));
    step_frames(&mut harness, 2);
    assert!(inspect_live(&mut harness, "desk")?.nodes.iter().any(|node| node.text.as_str() == "Popup Body"));

    let focused = drive_live(&mut harness, "desk", SandboxAction::ClickPath { path: input_path.clone() })?;
    assert_eq!(focused.focused_path.as_ref(), Some(&input_path));
    step_frames(&mut harness, 1);
    let typed = drive_live(&mut harness, "desk", SandboxAction::TypeText { text: Str::from_static("bloom") })?;
    assert!(typed.applied);
    step_frames(&mut harness, 1);
    assert!(inspect_live(&mut harness, "desk")?.nodes.iter().any(|node| node.text.as_str() == "draft: bloom"));

    Ok(())
}

#[test]
fn corkboard_inspect_and_drive_refuse_unknown_non_screen_and_missing_targets() -> Result<(), Unheard> {
    // Catches `inspect_screen` or `drive_screen` failing to refuse unknown screen names, non-`Screen` pinned actors,
    // or nonexistent semantic paths and labels.
    let mut harness = board_harness()?;
    let _ = pin_stub(&mut harness, "backdrop", StubScreen::NAME, None)?.expect("pins non-screen stub");
    let _ = pin_stub(&mut harness, "desk", InteractiveScreen::NAME, None)?.expect("pins interactive screen");
    for _ in 0..3 {
        harness.advance(Duration::from_millis(16));
        harness.settle();
    }

    let missing_inspect: Result<ScreenInspected, Str> = call_tool(
        &mut harness,
        "inspect_screen",
        &InspectBoardScreen { name: PinName::new("ghost"), focus_path: None, include_non_interactive: None },
    )?;
    assert!(missing_inspect.as_ref().is_err_and(|why| why.contains("no screen named")), "{missing_inspect:?}");

    let missing_drive: Result<SandboxInputApplied, Str> = call_tool(
        &mut harness,
        "drive_screen",
        &DriveBoardScreen {
            name: PinName::new("ghost"),
            action: SandboxAction::ClickLabel { text: Str::from_static("Increment") },
        },
    )?;
    assert!(missing_drive.as_ref().is_err_and(|why| why.contains("no screen named")), "{missing_drive:?}");

    let non_screen_inspect: Result<ScreenInspected, Str> = call_tool(
        &mut harness,
        "inspect_screen",
        &InspectBoardScreen { name: PinName::new("backdrop"), focus_path: None, include_non_interactive: None },
    )?;
    assert!(non_screen_inspect.as_ref().is_err_and(|why| why.contains("does not support")), "{non_screen_inspect:?}");

    let non_screen_drive: Result<SandboxInputApplied, Str> = call_tool(
        &mut harness,
        "drive_screen",
        &DriveBoardScreen {
            name: PinName::new("backdrop"),
            action: SandboxAction::ClickLabel { text: Str::from_static("Increment") },
        },
    )?;
    assert!(non_screen_drive.as_ref().is_err_and(|why| why.contains("does not support")), "{non_screen_drive:?}");

    let bad_path: Result<SandboxInputApplied, Str> = call_tool(
        &mut harness,
        "drive_screen",
        &DriveBoardScreen {
            name: PinName::new("desk"),
            action: SandboxAction::ClickPath { path: Str::from_static("0/999") },
        },
    )?;
    assert!(bad_path.as_ref().is_err_and(|why| why.contains("no visible hit target")), "{bad_path:?}");

    let bad_hover: Result<SandboxInputApplied, Str> = call_tool(
        &mut harness,
        "drive_screen",
        &DriveBoardScreen {
            name: PinName::new("desk"),
            action: SandboxAction::HoverPath { path: Str::from_static("0/999") },
        },
    )?;
    assert!(bad_hover.as_ref().is_err_and(|why| why.contains("no visible hit target")), "{bad_hover:?}");

    let bad_label: Result<SandboxInputApplied, Str> = call_tool(
        &mut harness,
        "drive_screen",
        &DriveBoardScreen {
            name: PinName::new("desk"),
            action: SandboxAction::ClickLabel { text: Str::from_static("No Such Button") },
        },
    )?;
    assert!(bad_label.as_ref().is_err_and(|why| why.contains("no visible interactive widget")), "{bad_label:?}");

    Ok(())
}

#[test]
fn board_layer_pins_receive_inset_viewport_and_expand_when_chrome_collapses() -> Result<(), Unheard> {
    // Catches `PinLayer::Board` stage screens rendering full-window under top/side chrome instead of receiving the
    // inset rect from `SetBoardViewport` and expanding cleanly when panels close.
    let mut harness = board_harness()?;
    let board = harness.root::<CorkBoard>();

    harness.tell(board, &Event::Resized(Surface { width: 1440, height: 900, scale: 1.0 }))?;
    harness.settle();

    let inset = Rect2 { min: Vec2::new(220.0, 68.0), max: Vec2::new(1072.0, 900.0) };
    harness.tell(board, &SetBoardViewport { rect: Some(inset) })?;
    harness.settle();

    let _: PinnedScreen = call_tool(
        &mut harness,
        "pin_screen",
        &PinScreen { name: PinName::new("void"), kind: StubScreen::NAME, layer: Some(PinLayer::Back), at: None },
    )?
    .expect("pins back layer");
    let _: PinnedScreen = call_tool(
        &mut harness,
        "pin_screen",
        &PinScreen { name: PinName::new("stage-1"), kind: StubScreen::NAME, layer: Some(PinLayer::Board), at: None },
    )?
    .expect("pins board stage");

    let stage_actor = harness
        .state(board)?
        .pins
        .iter()
        .find(|pin| pin.name == PinName::new("stage-1"))
        .map(|pin| ActorRef::<StubScreen>::found(pin.actor.seated()))
        .expect("stage-1 actor");
    let back_actor = harness
        .state(board)?
        .pins
        .iter()
        .find(|pin| pin.name == PinName::new("void"))
        .map(|pin| ActorRef::<StubScreen>::found(pin.actor.seated()))
        .expect("void actor");

    assert_eq!(harness.state(stage_actor)?.viewports.last().map(|v| v.size), Some(Vec2::new(852.0, 832.0)));
    assert_eq!(harness.state(back_actor)?.viewports.last().map(|v| v.size), Some(Vec2::new(1440.0, 900.0)));
    assert_eq!(harness.state(board)?.board_area(), Area::inherit(inset));

    // Closing both sidebars expands the stage cleanly to full width below the 36px titlebar.
    let expanded = Rect2 { min: Vec2::new(0.0, 36.0), max: Vec2::new(1440.0, 900.0) };
    harness.tell(board, &SetBoardViewport { rect: Some(expanded) })?;
    harness.settle();
    assert_eq!(harness.state(stage_actor)?.viewports.last().map(|v| v.size), Some(Vec2::new(1440.0, 864.0)));
    assert_eq!(harness.state(board)?.board_area(), Area::inherit(expanded));

    Ok(())
}

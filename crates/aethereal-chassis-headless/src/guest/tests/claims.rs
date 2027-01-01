use super::*;
use crate::scratch::Scratch;
use crate::wasm::Origin as LoadedFrom;

/// The path of the librarian root.
fn librarian() -> ActorPath {
    ActorPath::from_root(&PathSegment::new(echo::Librarian::NAME, &()))
}

/// A native actor that pings the librarian for a book of five as it begins, keeps how long the book it is sent is
/// and what its first byte is, read from the store, and sends the book back; and keeps the pong it is answered
/// with too.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.borrower")]
struct Borrower {
    read: Vec<u64>,
}

impl Tallies for Borrower {
    fn tally(&self) -> &[u64] {
        &self.read
    }
}

#[actor]
impl Borrower {
    fn begin(_: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        if let Some(librarian) = turn.resolve(&librarian()).and_then(|found| turn.cast::<(Ping,)>(found)) {
            turn.to(librarian).send(&Ping { n: 5 })?;
        }

        Ok(Self { read: Vec::new() })
    }

    #[tell]
    fn book(&mut self, book: echo::Book, turn: &mut Turn<'_, Self, ActorRef<echo::Librarian>>) -> Result<(), Fault> {
        let bytes = turn.read(&book.blob);
        let read = [bytes.len() as u64, bytes.first().copied().map_or(0, u64::from)];
        self.read.extend(read);
        turn.to(*turn.from()).send(&book)?;

        Ok(())
    }

    #[tell]
    fn pong(&mut self, pong: echo::Pong) -> Result<(), Fault> {
        self.read.push(pong.n);

        Ok(())
    }
}

/// A native actor that tells the librarian to shut, as it begins.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.shutter")]
struct Shutter;

#[actor]
impl Shutter {
    fn begin(_: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        if let Some(librarian) = turn.resolve(&librarian()).and_then(|found| turn.cast::<(echo::Shut,)>(found)) {
            turn.to(librarian).send(&echo::Shut)?;
        }

        Ok(Self)
    }
}

#[test]
fn a_guest_holds_the_blobs_it_refers_to_and_no_other() {
    // Catches a guest's reference that does not keep its blob, one read out of its config or mail that its host
    // does not take, a blob it read or put that its host does not serve it, mail it sends whose reference does not
    // keep the blob until it is read, a reference kept past its actor's end, and a reference made from an id the
    // guest was never given that its host honours.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(ledger) = engine.add_root::<Ledger>(&(), Volley { pings: 0 }) else {
        panic!("the ledger begins");
    };
    let Ok(book) = engine.put_blob(b"hello world".to_vec()) else {
        panic!("the book is put");
    };
    let tell = ActorPath::from_root(&PathSegment::new(Ledger::NAME, &()));
    let Ok(_) = engine.add_root_from::<echo::Librarian>(&code, &(), &echo::Shelf { book, tell }) else {
        panic!("the librarian begins, and reads its book");
    };
    settle(&mut engine);
    let kept_by_librarian = engine.blobs_held().0;

    let Ok(borrower) = engine.add_root::<Borrower>(&(), Volley { pings: 0 }) else {
        panic!("the borrower begins");
    };
    settle(&mut engine);

    // An echo keeps the blob's instance after the librarian ends, so what the librarian held goes as it ends, and
    // not with the instance.
    let Ok(_) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
        panic!("an echo begins");
    };
    let Ok(_) = engine.add_root::<Shutter>(&(), Volley { pings: 0 }) else {
        panic!("the shutter begins");
    };
    settle(&mut engine);
    let after_closing = engine.blobs_held().0;

    let Ok(secret) = engine.put_blob(b"secret".to_vec()) else {
        panic!("the secret is put");
    };
    let forge = echo::Forge { engine: secret.id().engine(), bits: secret.id().bits() };
    let forged = engine.add_root_from::<echo::Forger>(&code, &(), &forge);

    let told = [kept::<Ledger>(&engine, ledger), kept::<Borrower>(&engine, borrower)];
    assert_eq!(sorted(told), [5, 7, 11, 105]);
    // The blob lent out goes once the mail that carried it is gone, by the time the librarian has closed.
    assert_eq!((kept_by_librarian, after_closing), (2, 1));
    assert!(matches!(forged, Err(Refused::Began(_))));
}

/// What a patron asks the librarian for: a book of `len` bytes, and whether to keep it.
#[derive(Plain)]
#[kind(name = "aether.test.patron_config")]
struct Borrowing {
    len: u64,
    keeps: bool,
}

/// A native actor that pings the librarian for a book as it begins, and keeps the book it is sent or drops it, as
/// its config says.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.patron")]
struct Patron {
    keeps: bool,
    books: Vec<Bytes>,
}

#[actor(key = u64)]
impl Patron {
    fn begin(borrowing: Borrowing, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        if let Some(librarian) = turn.resolve(&librarian()).and_then(|found| turn.cast::<(Ping,)>(found)) {
            turn.to(librarian).send(&Ping { n: borrowing.len })?;
        }

        Ok(Self { keeps: borrowing.keeps, books: Vec::new() })
    }

    #[tell]
    fn book(&mut self, book: echo::Book) -> Result<(), Fault> {
        if self.keeps {
            self.books.push(book.blob);
        }

        Ok(())
    }
}

#[test]
fn a_guests_put_is_copied_into_a_buffer_its_actor_kept() {
    // Catches a host that copies what its guest puts into a new buffer each time, so a guest's buffers are never
    // reused, and one that hands the buffer of a guest's freed blob back to no actor (ADR-0042): the librarian's
    // book of six hundred is put in the buffer its book of a thousand was, which the store counts by its capacity.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(book) = engine.put_blob(b"hello world".to_vec()) else {
        panic!("the book is put");
    };
    let tell = ActorPath::from_root(&PathSegment::new(Patron::NAME, &0_u64));
    let Ok(_) = engine.add_root_from::<echo::Librarian>(&code, &(), &echo::Shelf { book, tell }) else {
        panic!("the librarian begins");
    };
    let Ok(_) = engine.add_root::<Patron>(&1, Borrowing { len: 1000, keeps: false }) else {
        panic!("the first patron begins");
    };
    settle(&mut engine);
    // The mail that carried the first book keeps it until that mail's arena is written again.
    let clock = Monotonic::new();
    for _ in 0..3 {
        engine.step(Time::ZERO, WallTime::ZERO, &clock);
    }
    let (blobs, bytes) = engine.blobs_held();

    let Ok(_) = engine.add_root::<Patron>(&2, Borrowing { len: 600, keeps: true }) else {
        panic!("the second patron begins");
    };
    settle(&mut engine);

    assert_eq!(engine.blobs_held(), (blobs + 1, bytes + 1000));
}

#[test]
fn a_guest_that_forges_a_reference_ends_its_instance_for_forging_it() {
    // Catches a reference made from an id the guest was never given that its host honours, one its host reports as
    // a trap or another break than the one it is, and an actor in the same instance that ends for another reason
    // than the one its instance was dropped for.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(echo) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
        panic!("an echo begins");
    };
    let Some(seat) = engine.table().seat(echo) else {
        panic!("the echo is seated");
    };
    let echo = Seated { id: echo, seat };
    let Ok(secret) = engine.put_blob(b"secret".to_vec()) else {
        panic!("the secret is put");
    };

    let forge = echo::Forge { engine: secret.id().engine(), bits: secret.id().bits() };
    let forged = engine.add_root_from::<echo::Hoarder>(&code, &(), &forge);
    settle(&mut engine);

    let is_forged = |fault: &Fault| fault.kind() == KindId::of::<Forged>();
    let refused_forged = matches!(&forged, Err(Refused::Began(fault)) if is_forged(fault));
    let ended_forged = |entry: &aethereal_actor::Entry| match entry {
        aethereal_actor::Entry::Failed(fault) => is_forged(fault),
        _ => false,
    };
    assert!(refused_forged, "the hoarder is refused for forging");
    assert!(engine.log(echo).any(ended_forged), "the echo, in the same instance, ended for the forging");
    assert!(!engine.table().is_live(echo.id));
}

/// A native actor that pings the spendthrift for a book of three, as it begins.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.dun")]
struct Dun;

#[actor]
impl Dun {
    fn begin(_: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let spendthrift = ActorPath::from_root(&PathSegment::new(echo::Spendthrift::NAME, &()));
        if let Some(spendthrift) = turn.resolve(&spendthrift).and_then(|found| turn.cast::<(Ping,)>(found)) {
            turn.to(spendthrift).send(&Ping { n: 3 })?;
        }

        Ok(Self)
    }

    #[tell]
    fn book(&mut self, _: echo::Book) -> Result<(), Fault> {
        Ok(())
    }
}

#[test]
fn a_child_of_a_guests_turn_its_host_fails_is_ended_in_the_guest() {
    // Catches a child the guest kept in its instance in a turn whose send its host refused, which the engine drops
    // and never ends: its state, and the references in it, would stay in the instance for as long as it lives.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    // An echo keeps the blob's instance after the spendthrift fails.
    let Ok(_) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
        panic!("an echo begins");
    };
    let Ok(spendthrift) = engine.add_root_from::<echo::Spendthrift>(&code, &(), &echo::EchoConfig) else {
        panic!("the spendthrift begins");
    };
    let Some(seat) = engine.table().seat(spendthrift) else {
        panic!("the spendthrift is seated");
    };
    let spendthrift = Seated { id: spendthrift, seat };
    settle(&mut engine);
    let before = engine.blobs_held().0;

    let Ok(_) = engine.add_root::<Dun>(&(), Volley { pings: 0 }) else {
        panic!("the dun begins");
    };
    settle(&mut engine);
    let after = engine.blobs_held().0;

    // Its log names the mail its host refused, and then the fault by its kind's name, not its id.
    let logged: Vec<String> = engine
        .log(spendthrift)
        .filter_map(|entry| match entry {
            aethereal_actor::Entry::Line { text, .. } => Some(text.clone()),
            aethereal_actor::Entry::Failed(fault) => Some(fault.to_string()),
            _ => None,
        })
        .collect();
    let refused =
        "refused its send of aether.guest.book to aether.test.dun: it refers to a blob its sender does not hold";
    assert_eq!(logged, [refused, "aether.actor.false_send (0 bytes)"]);
    assert_eq!(after, before, "the book its librarian kept is let go");
}

#[test]
fn a_guest_reads_within_the_engines_limit() {
    // Catches a guest that reads its config, or its host what it hands in, within a limit of its own and not the
    // engine's.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let mut tell = ActorPath::from_root(&PathSegment::new(echo::Librarian::NAME, &()));
    while let Ok(deeper) = tell.child(&PathSegment::new(echo::Librarian::NAME, &())) {
        tell = deeper;
    }
    let mut began = Vec::new();
    for read_limit in [256, 1 << 20] {
        let (mut engine, code) = with_echo(Engine::new(parts, read_limit, 0, 1 << 21, 0));
        let Ok(book) = engine.put_blob(b"hello world".to_vec()) else {
            panic!("the book is put");
        };
        let shelf = echo::Shelf { book, tell: tell.clone() };
        began.push(engine.add_root_from::<echo::Librarian>(&code, &(), &shelf).is_ok());
    }

    assert_eq!(began, [false, true], "a shelf past the engine's limit is not read");
}

/// A native actor that keeps each pong it is told.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.mourner")]
struct Mourner {
    pongs: Vec<u64>,
}

impl Tallies for Mourner {
    fn tally(&self) -> &[u64] {
        &self.pongs
    }
}

#[actor]
impl Mourner {
    fn begin(_: Volley) -> Result<Self, Fault> {
        Ok(Self { pongs: Vec::new() })
    }

    #[tell]
    fn pong(&mut self, pong: Pong) -> Result<(), Fault> {
        self.pongs.push(pong.n);

        Ok(())
    }
}

/// A native actor that, as it begins, pings the first parting twice and tells it to shut, and pings the second
/// once and then with a zero, which fails it.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.dismisser")]
struct Dismisser;

#[actor]
impl Dismisser {
    fn begin(_: Volley, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let parting = |key: u64| ActorPath::from_root(&PathSegment::new(echo::Parting::NAME, &key));
        if let Some(first) = turn.resolve(&parting(1)).and_then(|found| turn.cast::<(Ping, echo::Shut)>(found)) {
            turn.to(first).send(&Ping { n: 1 })?.send(&Ping { n: 1 })?.send(&echo::Shut)?;
        }
        if let Some(second) = turn.resolve(&parting(2)).and_then(|found| turn.cast::<(Ping,)>(found)) {
            turn.to(second).send(&Ping { n: 1 })?.send(&Ping { n: 0 })?;
        }

        Ok(Self)
    }
}

#[test]
fn a_guests_closing_turn_runs_on_its_state_and_sends() {
    // Catches a guest actor that ends with no closing turn, one whose closing turn runs on another's state or is
    // not told why it runs, and a closing turn's send refused.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(mourner) = engine.add_root::<Mourner>(&(), Volley { pings: 0 }) else {
        panic!("the mourner begins");
    };
    let tell = ActorPath::from_root(&PathSegment::new(Mourner::NAME, &()));
    for key in [1, 2] {
        let farewell = echo::Farewell { tell: tell.clone() };
        let Ok(_) = engine.add_root_from::<echo::Parting>(&code, &key, &farewell) else {
            panic!("a parting begins");
        };
    }
    let Ok(_) = engine.add_root::<Dismisser>(&(), Volley { pings: 0 }) else {
        panic!("the dismisser begins");
    };
    settle(&mut engine);

    assert_eq!(sorted([kept::<Mourner>(&engine, mourner)]), [611, 620]);
}

#[test]
fn a_guest_state_taken_into_another_parts_instance_keeps_the_blobs_it_refers_to() {
    // Catches a child taken out of one part's instance whose blob is let go while its state is out, one taken into
    // its own part's instance that is not served the blob its state refers to, and a reference still counted in
    // the instance it left, or counted twice in the one it joined, that keeps the blob once the child has ended.
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    // An echo and the archive are seated in the two parts, each keeping its part's instance for as long as it
    // lives, so a reference left counted in either keeps the book.
    let Ok(_) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
        panic!("an echo begins");
    };
    let Ok(book) = engine.put_blob(b"hello world".to_vec()) else {
        panic!("the book is put");
    };
    let Ok(_) = engine.add_root_from::<echo::Archive>(&code, &(), &echo::Stacks { book, readers: 8 }) else {
        panic!("the archive begins, with its readers");
    };
    settle(&mut engine);

    let part_of = |path: &ActorPath| {
        let seat = engine.table().resolve(path).and_then(|id| engine.table().seat(id));
        let Some(seat) = seat else {
            panic!("{path} is seated");
        };
        seat.index() % parts.get()
    };
    let archive = ActorPath::from_root(&PathSegment::new(echo::Archive::NAME, &()));
    let echo = ActorPath::from_root(&PathSegment::new(echo::Echo::NAME, &()));
    let reader = |key: u64| {
        let Ok(path) = archive.child(&PathSegment::new(echo::Reader::NAME, &key)) else {
            panic!("a reader's path is not too deep");
        };
        path
    };
    let readers: Vec<ActorPath> = (0..8).map(reader).collect();
    let elsewhere = readers.iter().filter(|path| part_of(path) != part_of(&archive)).count();
    assert_ne!(part_of(&echo), part_of(&archive), "the echo and the archive keep both parts' instances");
    assert!(elsewhere > 0, "some reader is seated in another part than the archive");
    let held_while_reading = engine.blobs_held().0;

    let Ok(asker) = engine.add_root::<Asker>(&8, Asks { paths: readers }) else {
        panic!("the asker begins");
    };
    settle(&mut engine);

    assert_eq!(kept::<Asker>(&engine, asker), [11; 8]);
    // The code and the book while the readers live, and the code alone once they have closed.
    assert_eq!((held_while_reading, engine.blobs_held().0), (2, 1));
}

#[test]
fn compiled_code_is_let_go_of_with_the_last_blob_of_its_bytes() {
    // Catches compiled code kept once the engine has let go of every blob of its bytes, which a runtime whose code
    // is put again each time it is changed would keep forever, and compiled code let go of while another blob of
    // the same bytes is held.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let runtime = Arc::new(Runtime::default());
    let mut engine =
        Engine::new(parts, 1024, 0, 1 << 22, 0).with_guests(Arc::clone(&runtime) as Arc<dyn Guests>).ready();
    let (Ok(first), Ok(second)) = (engine.put_code(ECHO.to_vec()), engine.put_code(ECHO.to_vec())) else {
        panic!("the echo guest is fit to run");
    };
    assert_ne!(first.id(), second.id(), "each put is a blob of its own");
    let compiled = || runtime.compiled.read().map_or(usize::MAX, |compiled| compiled.by_hash.len());
    let clock = Monotonic::new();

    drop(first);
    engine.step(Time::ZERO, WallTime::ZERO, &clock);
    let with_one = compiled();
    drop(second);
    engine.step(Time::ZERO, WallTime::ZERO, &clock);

    assert_eq!((with_one, compiled()), (1, 0));
}

#[test]
fn code_whose_blob_is_freed_makes_nothing() {
    // Catches code kept once the engine has let go of its blob, which would run actors from bytes no longer held.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let runtime = Arc::new(Runtime::default());
    let mut engine =
        Engine::new(parts, 1024, 0, 1 << 21, 0).with_guests(Arc::clone(&runtime) as Arc<dyn Guests>).ready();
    let Ok(code) = engine.put_code(ECHO.to_vec()) else {
        panic!("the echo guest is fit to run");
    };
    let id = code.id();
    let echo = Declared::of::<echo::Echo>();
    let was_made = runtime.made(id, echo).is_some();
    drop(code);
    engine.step(Time::ZERO, WallTime::ZERO, &Monotonic::new());

    assert_eq!((was_made, runtime.made(id, echo).is_some()), (true, false));
}

#[test]
fn unloading_a_guest_blob_frees_its_declared_and_blob_type_metadata() {
    // Catches guest declarations or `BlobType` descriptors leaking past blob unload across repeated reloads (ADR-0015).
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let runtime = Arc::new(Runtime::default());
    let mut engine =
        Engine::new(parts, 1024, 0, 1 << 21, 0).with_guests(Arc::clone(&runtime) as Arc<dyn Guests>).ready();
    let Ok(code) = engine.put_code(ECHO.to_vec()) else {
        panic!("the echo guest is fit to run");
    };
    let id = code.id();
    let echo = Declared::of::<echo::Echo>();
    let Some(made) = runtime.made(id, echo) else {
        panic!("loaded guest exposes Echo BlobType");
    };
    let weak_blob_type = Arc::downgrade(&made);
    let Some(weak_declared) = made.declared.downgrade() else {
        panic!("guest declaration must be reference-counted, not static");
    };
    drop(made);
    assert!(weak_blob_type.upgrade().is_some(), "BlobType stays alive while blob is loaded");
    assert!(weak_declared.upgrade().is_some(), "Declared stays alive while blob is loaded");

    drop(code);
    engine.step(Time::ZERO, WallTime::ZERO, &Monotonic::new());

    assert!(weak_blob_type.upgrade().is_none(), "BlobType must be freed once its guest blob unloads");
    assert!(weak_declared.upgrade().is_none(), "Declared must be freed once its guest blob unloads");
}

#[test]
fn a_guest_types_config_kind_and_handlers_read_back_as_its_native_build_declares_them() {
    // Catches a host that reads a guest type's config kind, a handler's answers, or the kind of context an answer's
    // handler is handed from its section as other kinds, or not at all, and a type built for wasm32 that declares
    // them under other ids than its native build, so a spawn by name would check a config against another kind, a
    // cast to a named protocol read other answers, and a move compare other contexts (ADR-0016, ADR-0054,
    // ADR-0059). The echo makes requests answered now, the steward requests answered later, the brood is
    // configured by a kind of its own, and the foreman handles the answers to its jobs with a context.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let runtime = Arc::new(Runtime::default());
    let mut engine =
        Engine::new(parts, 1024, 0, 1 << 21, 0).with_guests(Arc::clone(&runtime) as Arc<dyn Guests>).ready();
    let Ok(code) = engine.put_code(ECHO.to_vec()) else {
        panic!("the echo guest is fit to run");
    };
    let native = [
        Declared::of::<echo::Echo>(),
        Declared::of::<echo::Steward>(),
        Declared::of::<echo::Brood>(),
        Declared::of::<echo::Foreman>(),
    ];
    let declares = |declared: &Declared| (declared.config(), declared.handlers().to_vec());
    let Ok(codes) = runtime.codes.read() else {
        panic!("the codes are not poisoned");
    };
    let held = codes.get(&code.id());

    let read: Vec<_> = native
        .iter()
        .map(|native| held.and_then(|held| held.of_kind(native.name())).map(|made| declares(&made.declared)))
        .collect();
    let expected: Vec<_> = native.iter().map(|native| Some(declares(native))).collect();

    assert_eq!(read, expected);
}

#[test]
fn code_whose_section_misstates_a_state_is_refused_where_it_is_put() {
    // Catches a host that takes a section in without checking each type's state against its id, so a moving
    // actor's state would be read by a schema of another layout than its kind's (ADR-0006, ADR-0054).
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let mut engine = Engine::new(parts, 1024, 0, 1 << 22, 0).with_guests(Arc::new(Runtime::default())).ready();
    let Some(declared) = custom_section(ECHO, section::NAME) else {
        panic!("the echo guest declares what it makes");
    };
    let Ok(mut made) = section::read(declared, &mut Budget::new(1 << 20)) else {
        panic!("the echo guest's section reads back");
    };
    let Some(first) = made.first_mut() else {
        panic!("the echo guest makes a type");
    };
    first.state = SchemaNodes::of(&u8::SHAPE);
    let misstated = first.name.clone();
    let Ok(section) = to_bytes(&made) else {
        panic!("a section encodes");
    };

    let refused = engine.put_code(prefixed(ECHO, section::NAME, &section)).err();

    assert_eq!(refused, Some(CodeRefused::Unfit(Unfit::Misstated(misstated))));
}

/// Why `runtime` refuses the code `bytes`: nothing when it takes it.
fn unfit(runtime: &Runtime, bytes: &[u8]) -> Option<Unfit> {
    Guests::compile(runtime, bytes).err()
}

/// The echo guest without its section `aethereal.abi`: its name is written over with another's of the same length.
fn unhashed() -> Vec<u8> {
    let named = wasmparser::Parser::new(0).parse_all(ECHO).find_map(|payload| match payload {
        Ok(wasmparser::Payload::CustomSection(custom)) if custom.name() == ABI_SECTION => Some(custom.data_offset()),
        _ => None,
    });
    let Some(data_at) = named else {
        panic!("the echo guest carries its ABI's hash");
    };
    let name_at = data_at - ABI_SECTION.len();
    let mut code = ECHO.to_vec();
    code[name_at] = b'_';

    code
}

#[test]
fn code_of_another_abi_is_refused_and_says_which() {
    // Catches a host that runs a guest whose records it would misread: one built before the hash was carried, one of
    // another hash, and one whose section is no hash, read as if it were.
    let runtime = Runtime::default();
    let host = GUEST_ABI_HASH;
    let stale = prefixed(ECHO, ABI_SECTION, &(!host).to_le_bytes());
    let short = prefixed(ECHO, ABI_SECTION, &host.to_le_bytes()[..7]);
    let long = prefixed(ECHO, ABI_SECTION, &[host.to_le_bytes(), host.to_le_bytes()].concat());

    assert_eq!(unfit(&runtime, ECHO), None);
    assert_eq!(unfit(&runtime, &unhashed()), Some(Unfit::AbiMismatch { guest: None, host }));
    assert_eq!(unfit(&runtime, &stale), Some(Unfit::AbiMismatch { guest: Some(!host), host }));
    assert_eq!(unfit(&runtime, &short), Some(Unfit::AbiMismatch { guest: None, host }));
    assert_eq!(unfit(&runtime, &long), Some(Unfit::AbiMismatch { guest: None, host }));
}

#[test]
fn code_of_another_abi_kept_compiled_on_disk_is_refused() {
    // Catches the check made only of code compiled now: a stale guest an earlier launch left compiled in the cache
    // would load from there and run.
    let host = GUEST_ABI_HASH;
    let stale = prefixed(ECHO, ABI_SECTION, &(!host).to_le_bytes());

    let scratch = Scratch::new("stale-guests");
    let launch = || Runtime::with_cache_dir(scratch.root().to_path_buf());
    let earlier = launch();
    let (engine, disk) = earlier.compiler();
    assert!(compile(engine, disk, &stale).is_ok(), "the stale guest compiles");

    let fresh = launch();
    let (engine, disk) = fresh.compiler();
    let loaded = compile(engine, disk, &stale).map(|(_, origin)| origin);
    assert!(matches!(loaded, Ok(LoadedFrom::Loaded)), "the stale guest is in the cache: {loaded:?}");

    assert_eq!(unfit(&fresh, &stale), Some(Unfit::AbiMismatch { guest: Some(!host), host }));
}

/// `code`, with a section `name` of `section` before its own, which its host reads in its place.
fn prefixed(code: &[u8], name: &str, section: &[u8]) -> Vec<u8> {
    let name = name.as_bytes();
    let payload: Vec<u8> =
        leb(name.len()).into_iter().chain(name.iter().copied()).chain(section.iter().copied()).collect();
    let (header, sections) = code.split_at(8);

    header.iter().copied().chain([0]).chain(leb(payload.len())).chain(payload).chain(sections.iter().copied()).collect()
}

/// `value` as a module writes a size: seven bits a byte, low first, the high bit set on every byte but the last.
fn leb(value: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut left = value;
    loop {
        let low = u8::try_from(left & 0x7f).unwrap_or(0);
        left >>= 7;
        if left == 0 {
            bytes.push(low);

            return bytes;
        }
        bytes.push(low | 0x80);
    }
}

/// When a prober's ping is due: a millisecond after the start of the test's clock.
const PROBE_DUE: Time = Time::from_nanos(1_000_000);

/// What a prober is made from: the envoy guest's code.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.prober_config")]
struct ProberConfig {
    code: Bytes,
}

/// What became of a request, as a prober keeps it: the pong it was answered with, or why it was not, with which
/// request it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Probed {
    Pong { at: u64, n: u64 },
    No { at: u64, why: Unanswered },
}

impl Probed {
    /// What the envoy told, kept.
    const fn of(heard: &echo::Heard) -> Self {
        match *heard {
            echo::Heard::Pong { at, n } => Self::Pong { at, n },
            echo::Heard::No { at, why } => Self::No { at, why },
        }
    }
}

/// A native actor that spawns the envoy guest from its code as it begins and asks it a ping of `7` within
/// [`PROBE_DUE`], keeping what became of its ping and what the envoy told it of its own ask (ADR-0041).
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.prober")]
struct Prober {
    /// What became of its ping.
    answered: Vec<Probed>,
    /// What the envoy told it became of its own ask.
    told: Vec<Probed>,
}

#[actor(spawns(echo::Envoy))]
impl Prober {
    fn begin(config: ProberConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let Ok(envoy) = turn.spawn_from::<echo::Envoy>(Origin::Blob(&config.code), &(), &echo::EchoConfig) else {
            return Err(Fault::new(&echo::Shut)?);
        };
        turn.to(envoy.protocol::<Pings>()).within(PROBE_DUE).ask(&echo::Ping { n: 7 }, &Which { at: 7 })?;

        Ok(Self { answered: Vec::new(), told: Vec::new() })
    }

    #[answer]
    fn pong(&mut self, (pong, which): (Answered<echo::Pong>, Which)) -> Result<(), Fault> {
        let probed = match pong {
            Answered::Yes(pong) => Probed::Pong { at: which.at, n: pong.n },
            Answered::No(why) => Probed::No { at: which.at, why },
        };
        self.answered.push(probed);

        Ok(())
    }

    #[tell]
    fn heard(&mut self, heard: echo::Heard) -> Result<(), Fault> {
        self.told.push(Probed::of(&heard));

        Ok(())
    }
}

/// What the prober `id` stands for in `engine` was answered and told.
fn probed(engine: &Engine, id: ActorId) -> (Vec<Probed>, Vec<Probed>) {
    let Some(seat) = engine.table().seat(id) else {
        panic!("the prober is seated");
    };
    let Some(prober) = engine.state::<Prober>(Seated { id, seat }) else {
        panic!("the prober is live");
    };

    (prober.answered.clone(), prober.told.clone())
}

#[test]
fn a_guests_ask_for_a_request_it_holds_inherits_the_requests_deadline() {
    // Catches a guest's ask that drops the deadline of the request its turn handles, its library or its host
    // filing it due never: the steward it asks would hold the envoy's request for good once the prober gave up.
    let Some(parts) = NonZeroUsize::new(4) else {
        panic!("four is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 64));
    let Ok(prober) = engine.add_root::<Prober>(&(), ProberConfig { code }) else {
        panic!("the prober begins");
    };
    let clock = Monotonic::new();
    while !engine.is_idle() {
        engine.step(Time::ZERO, WallTime::ZERO, &clock);
    }
    let waiting = probed(&engine, prober);

    engine.step(PROBE_DUE, WallTime::ZERO, &clock);
    while !engine.is_idle() {
        engine.step(PROBE_DUE, WallTime::ZERO, &clock);
    }

    assert_eq!(waiting, (Vec::new(), Vec::new()), "nothing comes before the deadline");
    let expired = Probed::No { at: 7, why: Unanswered::Expired };
    assert_eq!(probed(&engine, prober), (vec![expired], vec![expired]), "the envoy's ask expired with the ping");
}

/// What became of a ping or a parcel asked of the echo: the number its pong held, or why none came.
fn pong_of(answered: Answered<echo::Pong>) -> Result<u64, Unanswered> {
    match answered {
        Answered::Yes(pong) => Ok(pong.n),
        Answered::No(why) => Err(why),
    }
}

#[test]
fn a_guest_asked_what_it_cannot_read_lives_on_and_its_asker_hears_unreadable() -> Result<(), Unheard> {
    // Catches a guest's library that fails the turn of mail it cannot read, which ends the guest, and a host that
    // does not tell its engine, so the asker hears `Unreplied`, or nothing.
    for (parts, hops) in [(1, 0), (4, 64)] {
        let Some(parts) = NonZeroUsize::new(parts) else {
            panic!("an engine has parts");
        };
        let (mut engine, code) = with_echo(Engine::new(parts, 256, 1 << 20, 1 << 21, hops));
        let Ok(_) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
            panic!("the echo begins");
        };
        let mut harness = Harness::bare(engine)?;
        let echo = harness.root::<echo::Echo>();

        let past = harness.ask(echo, &echo::Parcel { text: Str::from_owned("7".repeat(1024)) })?;
        let unread = harness.answer(past).map(pong_of)?;
        let within = harness.ask(echo, &echo::Parcel { text: Str::from_owned("7".repeat(16)) })?;
        let read = harness.answer(within).map(pong_of)?;

        assert_eq!(unread, Err(Unanswered::Unreadable), "{parts} parts, {hops} hops");
        assert_eq!(read, Ok(16), "{parts} parts, {hops} hops: the echo lived to answer the next");
    }

    Ok(())
}

#[test]
fn a_guest_reads_recent_logs_and_engine_stats_through_the_host() -> Result<(), Unheard> {
    // Catches `turn.recent` or `turn.engine_stats` returning empty / `Unread` inside a WASM guest, failing to carry
    // logged lines and step cursors across the guest host-call boundary, or reporting zero guest memory.
    let Some(parts) = NonZeroUsize::new(2) else {
        panic!("two is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 256, 1 << 20, 1 << 21, 64));
    let Ok(_) = engine.add_root_from::<echo::Echo>(&code, &(), &echo::EchoConfig) else {
        panic!("the echo begins");
    };
    let mut harness = Harness::bare(engine)?;
    let echo = harness.root::<echo::Echo>();
    // Settle once so `echo began` is folded into the recent log view before the guest reads it.
    harness.settle();

    let first = harness.ask(echo, &echo::ReadTelemetry { since: 0 })?;
    let Answered::Yes(first) = harness.answer(first)? else {
        panic!("the echo answers telemetry");
    };
    assert!(first.lines.iter().any(|line| line == "echo began"), "expected `echo began` in {:?}", first.lines);
    assert!(first.recent_next > 0, "expected advanced step cursor: {first:?}");
    assert!(first.stats_read, "expected `EngineStats::Read` inside guest: {first:?}");
    assert!(first.guest_bytes > 0, "expected live guest memory > 0: {first:?}");
    assert_eq!(first.blobs_most, 1 << 21, "expected blob store limit: {first:?}");
    assert!(first.largest_guests >= 1, "expected at least one guest instance: {first:?}");

    // Reading again from `first.recent_next` sees no duplicate entries.
    let second = harness.ask(echo, &echo::ReadTelemetry { since: first.recent_next })?;
    let Answered::Yes(second) = harness.answer(second)? else {
        panic!("the echo answers second telemetry");
    };
    assert!(second.lines.is_empty(), "expected no duplicates past cursor: {second:?}");

    Ok(())
}

/// What a native driver tells the handover guest as it begins.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.handover_step")]
enum HandoverStep {
    Store(Bytes),
    Release,
    ReplayReleased,
    MeasureHeld,
}

/// A native actor that receives books and records their exact bytes.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.book_catcher")]
struct BookCatcher {
    received: Vec<Vec<u8>>,
}

#[actor]
impl BookCatcher {
    fn begin(_: Volley) -> Result<Self, Fault> {
        Ok(Self { received: Vec::new() })
    }

    #[tell]
    fn book(&mut self, book: echo::Book, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.received.push(turn.read(&book.blob).to_vec());

        Ok(())
    }

    #[tell]
    fn step(&mut self, step: HandoverStep, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let path = ActorPath::from_root(&PathSegment::new(echo::Handover::NAME, &()));
        let Some(found) = turn.resolve(&path) else {
            return Err(Fault::new(&Doom)?);
        };
        match step {
            HandoverStep::Store(blob) => {
                if let Some(handover) = turn.cast::<(echo::Book,)>(found) {
                    turn.to(handover).send(&echo::Book { blob })?;
                }
            }
            HandoverStep::Release => {
                if let Some(handover) = turn.cast::<(echo::ReleaseHeld,)>(found) {
                    turn.to(handover).send(&echo::ReleaseHeld)?;
                }
            }
            HandoverStep::ReplayReleased => {
                if let Some(handover) = turn.cast::<(echo::ReplayReleased,)>(found) {
                    turn.to(handover).send(&echo::ReplayReleased)?;
                }
            }
            HandoverStep::MeasureHeld => {
                if let Some(handover) = turn.cast::<(echo::MeasureHeld,)>(found) {
                    turn.to(handover).send(&echo::MeasureHeld)?;
                }
            }
        }

        Ok(())
    }
}

/// A one-shot native driver that forwards one `HandoverStep` to `BookCatcher` as it begins.
#[derive(aethereal_data::Bound)]
#[kind(name = "aether.test.handover_driver")]
struct HandoverDriver;

#[actor(key = u64)]
impl HandoverDriver {
    fn begin(step: HandoverStep, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let catcher = ActorPath::from_root(&PathSegment::new(BookCatcher::NAME, &()));
        if let Some(catcher) = turn.resolve(&catcher).and_then(|found| turn.cast::<(HandoverStep,)>(found)) {
            turn.to(catcher).send(&step)?;
        }

        Ok(Self)
    }
}

#[test]
fn a_guest_moving_its_last_held_blob_into_a_send_delivers_it_and_still_rejects_resending_it_later() {
    // Catches `take_pins` evicting a blob whose refcount dropped from 1 to 0 in the same turn before `replay`
    // pins outbound sends, while ensuring a subsequent turn still rejects attempts to resend that released id.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(catcher) = engine.add_root::<BookCatcher>(&(), Volley { pings: 0 }) else {
        panic!("the book catcher begins");
    };
    let Ok(handover) = engine.add_root_from::<echo::Handover>(&code, &(), &echo::EchoConfig) else {
        panic!("the handover begins");
    };
    let Some(handover_seat) = engine.table().seat(handover) else {
        panic!("the handover is seated");
    };
    let handover_seated = Seated { id: handover, seat: handover_seat };
    let before_blob = engine.blobs_held().0;
    let payload = b"terrain-heightfield-payload".to_vec();
    let Ok(blob) = engine.put_blob(payload.clone()) else {
        panic!("the blob is put");
    };
    // Keep one pin alive in the engine store across Turn 3 so rejection proves instance ownership was revoked, not GC.
    let held_outside = blob.clone();

    // Turn 1: Handover receives `blob` and stores it in actor state; the incoming mail is then dropped.
    let Ok(_) = engine.add_root::<HandoverDriver>(&1, HandoverStep::Store(blob)) else {
        panic!("the store driver begins");
    };
    settle(&mut engine);

    // Turn 2: Handover moves `blob` out of state, sends `Book` to `BookCatcher`, and drops its own last local copy.
    let Ok(_) = engine.add_root::<HandoverDriver>(&2, HandoverStep::Release) else {
        panic!("the release driver begins");
    };
    settle(&mut engine);
    assert_eq!(state::<BookCatcher>(&engine, catcher).received, vec![payload]);

    // Turn 3: Handover no longer holds the released blob (even though it is still live in the store); attempting to
    // send its raw `BlobId` must still fail with `false_send`.
    let Ok(_) = engine.add_root::<HandoverDriver>(&3, HandoverStep::ReplayReleased) else {
        panic!("the replay driver begins");
    };
    settle(&mut engine);
    let logged: Vec<String> = engine
        .log(handover_seated)
        .filter_map(|entry| match entry {
            aethereal_actor::Entry::Line { text, .. } => Some(text.clone()),
            aethereal_actor::Entry::Failed(fault) => Some(fault.to_string()),
            _ => None,
        })
        .collect();
    let refused = "refused its send of aether.guest.book to aether.test.book_catcher: it refers to a blob its sender does not hold";
    assert_eq!(logged, [refused, "aether.actor.false_send (0 bytes)"]);

    // Dropping the outside pin and rotating mail arenas frees the blob with zero leaked guest pins.
    drop(held_outside);
    let clock = Monotonic::new();
    for _ in 0..3 {
        engine.step(Time::ZERO, WallTime::ZERO, &clock);
    }
    assert_eq!(engine.blobs_held().0, before_blob);
}

#[test]
fn a_guest_moving_its_last_held_blob_into_a_reply_delivers_it() -> Result<(), Unheard> {
    // Catches `take_pins` evicting a blob moved out of guest actor state into a `#[request]` reply in the same turn.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(_) = engine.add_root_from::<echo::Handover>(&code, &(), &echo::EchoConfig) else {
        panic!("the handover begins");
    };
    let mut harness = Harness::bare(engine)?;
    let handover_ref = harness.root::<echo::Handover>();
    let payload = b"reply-moved-blob".to_vec();
    let blob = harness.put(payload.clone())?;

    // Turn 1: Handover stores `blob` in actor state.
    harness.tell(handover_ref, &echo::Book { blob })?;
    harness.settle();

    // Turn 2: Handover moves `blob` out of state into the reply and drops its last local copy.
    let asked = harness.ask(handover_ref, &echo::TakeBook)?;
    let Answered::Yes(reply_book) = harness.answer(asked)? else {
        panic!("handover replies with its moved blob");
    };
    assert_eq!(harness.read(&reply_book.blob), Some(payload.as_slice()));

    Ok(())
}

#[test]
fn a_guest_moving_its_last_held_blob_into_a_job_delivers_the_pin() {
    // Catches `take_pins` evicting a blob dropped from actor state in the same turn before `Unfiled::run_due`
    // pins the job's carried blobs during replay.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let jobs = Arc::new(Inline::new(Arc::new(Services::none())));
    let setup =
        Engine::new(parts, 1024, 0, 1 << 21, 0).with_jobs(jobs).with_guest_jobs(vec![JobType::of::<echo::Measure>()]);
    let (mut engine, code) = with_echo(setup);
    let Ok(_) = engine.add_root::<BookCatcher>(&(), Volley { pings: 0 }) else {
        panic!("the book catcher begins");
    };
    let Ok(handover) = engine.add_root_from::<echo::Handover>(&code, &(), &echo::EchoConfig) else {
        panic!("the handover begins");
    };
    let Ok(blob) = engine.put_blob(vec![9_u8; 17]) else {
        panic!("the blob is put");
    };

    // Turn 1: store the blob in actor state.
    let Ok(_) = engine.add_root::<HandoverDriver>(&1, HandoverStep::Store(blob)) else {
        panic!("the store driver begins");
    };
    settle(&mut engine);

    // Turn 2: move the blob out into a `Measure` job and drop the actor's last local copy in the same turn.
    let Ok(_) = engine.add_root::<HandoverDriver>(&2, HandoverStep::MeasureHeld) else {
        panic!("the measure driver begins");
    };
    settle(&mut engine);
    engine.bring();
    settle(&mut engine);

    assert_eq!(lines(&engine, handover), ["1 measured 17"]);
}

#[test]
fn a_guest_closing_turn_sending_its_last_held_blob_delivers_it() -> Result<(), Unheard> {
    // Catches `Guest::end` calling `take_pins` and evicting blobs dropped with `self` before replaying sends made
    // during `end(self, turn)`.
    let Some(parts) = NonZeroUsize::new(1) else {
        panic!("one is not zero");
    };
    let (mut engine, code) = with_echo(Engine::new(parts, 1024, 0, 1 << 21, 0));
    let Ok(_) = engine.add_root::<BookCatcher>(&(), Volley { pings: 0 }) else {
        panic!("the book catcher begins");
    };
    let payload = b"closing-turn-blob".to_vec();
    let Ok(book) = engine.put_blob(payload.clone()) else {
        panic!("the book is put");
    };
    let tell = ActorPath::from_root(&PathSegment::new(BookCatcher::NAME, &()));
    let Ok(_) = engine.add_root_from::<echo::Bequeather>(&code, &(), &echo::Shelf { book, tell }) else {
        panic!("the bequeather begins");
    };
    let mut harness = Harness::bare(engine)?;
    let bequeather_ref = harness.root::<echo::Bequeather>();
    let catcher_ref = harness.root::<BookCatcher>();
    harness.settle();

    harness.tell(bequeather_ref, &echo::Shut)?;
    harness.settle();
    assert_eq!(harness.state(catcher_ref)?.received, vec![payload]);

    Ok(())
}

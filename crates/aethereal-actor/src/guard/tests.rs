//! The guards' tests: which senders the library's guards that compare seats admit, which case of a derived guard a
//! sender is handed as, and where dispatch hands what a guard refuses.

use super::{Checks, Itself, NativeActor, Parent, Sender};
use crate::Actor;
use crate::{
    Above, ActorRef, Asked, Chain, Declared, Due, Effect, ErasedActorRef, Fault, Guard, Instances, Item, Keeps, Level,
    Mail, MailId, Runs, SeatNumber, Seated, SenderType, SentAs, StateSchema, Table, Tie, Turn, Turning, Unreadable,
    What, actor, section,
};
use aethereal_data::{ActorId, ActorPath, Budget, Kind, KindId, PathSegment, Plain};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// A table that holds the actors listed, each of the type its declaration names.
struct Typed(Vec<(Seated, &'static Declared)>);

impl Table for Typed {
    fn resolve(&self, _: &ActorPath) -> Option<Seated> {
        None
    }

    fn reach(&self, _: &ActorPath, _: aethereal_data::KindKey) -> Seated {
        Seated { id: ActorId::new(0), seat: SeatNumber::NOWHERE }
    }

    fn reach_child(&self, _: ActorId, _: &PathSegment, _: aethereal_data::KindKey) -> Option<Seated> {
        None
    }

    fn child(&self, parent: ActorId, _: &PathSegment) -> ActorId {
        parent
    }

    fn is_live(&self, id: ActorId) -> bool {
        self.declared(id).is_some()
    }

    fn held(&self, id: ActorId) -> bool {
        self.is_live(id)
    }

    fn child_seat(&self, _: ActorId) -> Option<SeatNumber> {
        None
    }

    fn blob(&self, _: crate::BlobId) -> Option<&crate::Stored> {
        None
    }

    fn blob_hash(&self, _: crate::BlobId) -> Option<aethereal_data::Digest> {
        None
    }

    #[cfg(feature = "std")]
    fn head(&self, _: &aethereal_data::KindName) -> Option<crate::Bytes> {
        None
    }

    #[cfg(feature = "std")]
    fn published(&self) -> u64 {
        0
    }

    fn now(&self) -> crate::Time {
        crate::Time::ZERO
    }

    fn wall_time(&self) -> crate::WallTime {
        crate::WallTime::ZERO
    }

    fn runs_stage(&self, _: KindId) -> bool {
        true
    }

    fn declared(&self, id: ActorId) -> Option<crate::DeclaredRef> {
        self.0.iter().find(|(listed, _)| listed.id == id).map(|(_, declared)| crate::DeclaredRef::from_static(declared))
    }
}

/// Mail a door takes only from itself.
#[derive(Plain)]
#[kind(name = "aether.test.knock")]
struct Knock;

/// Mail a door takes only from the hall it stands in.
#[derive(Plain)]
#[kind(name = "aether.test.shut")]
struct Shut;

/// The parent of doors, which handles nothing.
#[derive(Plain)]
#[kind(name = "aether.test.hall")]
struct Hall;

#[actor(key = u64)]
impl Hall {
    fn begin(hall: Self) -> Result<Self, Fault> {
        Ok(hall)
    }
}

/// A door in a hall, which logs each piece of mail its handlers take.
#[derive(Plain)]
#[kind(name = "aether.test.door")]
struct Door;

#[actor(key = u64, parent = Hall)]
impl Door {
    fn begin(door: Self) -> Result<Self, Fault> {
        Ok(door)
    }

    #[tell]
    fn knock(&mut self, _: Knock, turn: &mut Turn<'_, Self, Itself>) -> Result<(), Fault> {
        turn.log(Level::Info, "knocked");

        Ok(())
    }

    #[tell]
    fn shut(&mut self, _: Shut, turn: &mut Turn<'_, Self, Parent>) -> Result<(), Fault> {
        turn.log(Level::Info, "shut");

        Ok(())
    }
}

static PATH: ActorPath = ActorPath::new("aether.test.door");
const HALL: Seated = Seated { id: ActorId::new(1), seat: SeatNumber::new(0) };
/// Another hall, beside the door's own.
const OTHER_HALL: Seated = Seated { id: ActorId::new(2), seat: SeatNumber::new(1) };
const DOOR: Seated = Seated { id: ActorId::new(3), seat: SeatNumber::new(2) };
/// Another door in the same hall: a sibling of the door's type.
const SIBLING: Seated = Seated { id: ActorId::new(4), seat: SeatNumber::new(3) };

/// What a door was handed: the lines it logged, and the effects its turn asked for.
struct Handed {
    lines: Vec<String>,
    effects: Vec<Effect>,
}

impl Handed {
    /// Whether the turn asked the engine to treat its mail as refused: to answer a request `Unreadable`, and otherwise
    /// drop it.
    fn was_refused(&self) -> bool {
        self.effects.iter().any(|effect| *effect.what() == What::Unread(Unreadable::Refused))
    }
}

/// What the door that stands beneath `HALL` did with mail of `kind` from `from`, with every actor here in the table.
fn handed(kind: KindId, from: Seated) -> Handed {
    handed_to(Door, kind, from)
}

/// What `actor`, seated where the door is, beneath `HALL`, did with mail of `kind` from `from`, with every actor here in
/// the table, and a door beside it. The mail is stamped as sent by the type `from` is of here, or by none for an actor
/// not here.
fn handed_to<A: Actor>(actor: A, kind: KindId, from: Seated) -> Handed {
    let sent_as = tabled::<A>().declared(from.id).map_or(SentAs::Engine, SentAs::Actor);

    handed_as(actor, kind, from, &sent_as)
}

/// Every actor here, in a table: the halls, the actor of type `A` seated where the door is, and a door beside it.
fn tabled<A: Actor>() -> Typed {
    let hall = Declared::of::<Hall>();

    Typed(vec![(HALL, hall), (OTHER_HALL, hall), (DOOR, Declared::of::<A>()), (SIBLING, Declared::of::<Door>())])
}

/// What `actor`, seated where the door is, beneath `HALL`, did with mail of `kind` from `from`, stamped as sent by
/// `sent_as`, with every actor here in the table.
fn handed_as<A: Actor>(actor: A, kind: KindId, from: Seated, sent_as: &SentAs) -> Handed {
    let hall = Declared::of::<Hall>();
    let table = tabled::<A>();
    let mut asked = Asked::new();
    let mut actor: Box<dyn Runs> = Box::new(actor);
    let mut instances = Instances::default();
    let chain = Chain { root: MailId { sender: from.id, count: 1 }, depth: 1 };
    let above = Above::Actor(HALL, crate::DeclaredRef::from_static(hall));
    let turning = Turning::new(
        DOOR,
        &PATH,
        &above,
        &table,
        &(),
        &mut asked,
        &mut instances,
        Keeps::Claimed(Box::leak(Box::default())),
        0,
        from,
        chain,
        Tie::TELL,
        Due::Never,
    );
    let mail = Mail::new(kind, &[], &crate::PinSource::NOTHING, from, SenderType::Stamped(sent_as), chain, 0);
    let turned = actor.turn(Item::Mail(mail), turning);
    assert!(turned.is_ok(), "a refusal does not fail the turn");

    let lines = asked.lines().iter().map(|line| String::from(asked.text(line))).collect();

    Handed { lines, effects: asked.effects().to_vec() }
}

#[test]
fn itself_admits_the_receivers_own_seat_and_refuses_a_sibling_of_its_type() {
    // Catches `Itself` compared by type alone, which admits a sibling in another seat, and a refused sender handed to
    // the handler, or dropped without the refusal the engine answers a request `Unreadable` for.
    let own = handed(KindId::of::<Knock>(), DOOR);
    let sibling = handed(KindId::of::<Knock>(), SIBLING);

    assert_eq!(own.lines, ["knocked"]);
    assert!(!own.was_refused());
    assert!(sibling.was_refused());
    assert!(sibling.lines.iter().all(|line| line.starts_with("refused aether.test.knock")), "{:?}", sibling.lines);
}

#[test]
fn parent_admits_the_actor_above_by_seat_and_refuses_another_of_its_type() {
    // Catches `Parent` compared by type alone, which admits any hall where the door stands in one.
    let own = handed(KindId::of::<Shut>(), HALL);
    let other = handed(KindId::of::<Shut>(), OTHER_HALL);

    assert_eq!(own.lines, ["shut"]);
    assert!(!own.was_refused());
    assert!(other.was_refused());
}

/// Mail a bell takes from the hall it stands in or from a door.
#[derive(Plain)]
#[kind(name = "aether.test.ring")]
struct Ring;

/// Who may ring a bell: the hall, or a door.
#[derive(Guard)]
enum Visitor {
    Hall(ActorRef<Hall>),
    Door(ActorRef<Door>),
}

/// A bell in a hall, written as one block: it logs who rang it, as the case and the actor its guard handed on, and a knock from anyone but itself it refuses with a
/// line of its own.
#[derive(Plain)]
#[kind(name = "aether.test.bell")]
struct Bell;

#[actor(key = u64, parent = Hall)]
impl Bell {
    fn begin(bell: Self) -> Result<Self, Fault> {
        Ok(bell)
    }

    #[tell]
    fn ring(&mut self, _: Ring, turn: &mut Turn<'_, Self, Visitor>) -> Result<(), Fault> {
        let (by, sender) = match turn.from() {
            Visitor::Hall(hall) => ("the hall", hall.id()),
            Visitor::Door(door) => ("a door", door.id()),
        };
        turn.log(Level::Info, format_args!("rung by {by} {}", sender.bits()));

        Ok(())
    }

    #[tell]
    fn knock(&mut self, _: Knock, turn: &mut Turn<'_, Self, Itself>) -> Result<(), Fault> {
        turn.log(Level::Info, "knocked");

        Ok(())
    }

    #[refused]
    fn knock_refused(&mut self, _: Knock, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.log(Level::Info, "knock refused");

        Ok(())
    }
}

#[test]
fn a_derived_guard_hands_the_case_of_the_senders_type_and_refuses_another() {
    // Catches a derived guard that tries its cases in another order or hands a sender as the wrong case, and one that
    // admits a sender of no case's type.
    let hall = handed_to(Bell, KindId::of::<Ring>(), HALL);
    let door = handed_to(Bell, KindId::of::<Ring>(), SIBLING);
    let stranger = handed_to(Bell, KindId::of::<Ring>(), Seated { id: ActorId::new(9), seat: SeatNumber::new(8) });

    assert_eq!(hall.lines, ["rung by the hall 1"]);
    assert_eq!(door.lines, ["rung by a door 4"]);
    assert!(stranger.was_refused());
}

#[test]
fn a_refused_method_takes_what_its_kinds_guard_refused() {
    // Catches a block that writes no `refused` for its `#[refused]`, which leaves the default, and one that hands the
    // refused mail to the handler.
    let own = handed_to(Bell, KindId::of::<Knock>(), DOOR);
    let other = handed_to(Bell, KindId::of::<Knock>(), SIBLING);

    assert_eq!(own.lines, ["knocked"]);
    assert_eq!(other.lines, ["knock refused"]);
    assert!(!other.was_refused());
}

/// Mail a vault takes only from a native actor of a type it lists as its admins.
#[derive(Plain)]
#[kind(name = "aether.test.unseal")]
struct Unseal;

/// A vault in a hall, which holds the types of its admins as data, read when it is run: no type parameter names them.
#[derive(Plain)]
#[kind(name = "aether.test.vault")]
struct Vault {
    admins: Vec<KindId>,
}

/// Who may unseal a vault: a native actor of a type the vault lists, whatever the type is.
struct Admins;

impl Guard<Vault> for Admins {
    type Sent = ErasedActorRef;
}

impl<K> Checks<Vault, K> for Admins {
    fn admits(vault: &Vault, _: &K, sender: &Sender<'_>) -> Option<ErasedActorRef> {
        let is_admin = vault.admins.iter().any(|&admin| sender.is_native_actor(admin));

        is_admin.then(|| sender.reference())
    }
}

#[actor(key = u64, parent = Hall)]
impl Vault {
    fn begin(vault: Self) -> Result<Self, Fault> {
        Ok(vault)
    }

    #[tell]
    fn unseal(&mut self, _: Unseal, turn: &mut Turn<'_, Self, Admins>) -> Result<(), Fault> {
        turn.log(Level::Info, "unsealed");

        Ok(())
    }
}

/// The hall's type as a guest's section names it, read back by its host as a guest's: its name and state's layout, so
/// its id, are the native hall's (ADR-0006, ADR-0015).
fn hall_by_guest() -> crate::DeclaredRef {
    const TYPES: &[&Declared] = &[Declared::of::<Hall>()];
    const ROOM: usize = section::room(TYPES);
    const LEN: usize = section::len::<ROOM>(TYPES);
    const BYTES: [u8; LEN] = section::bytes::<LEN, ROOM>(TYPES);

    let Ok(made) = section::read(&BYTES, &mut Budget::new(1 << 16)) else {
        panic!("a section that names a native type reads back");
    };

    made[0].to_declared()
}

#[test]
fn a_guard_of_listed_native_types_admits_only_the_programs_own_actor_of_one() {
    // Catches a guard read at run time that compares the type's id alone, as `actor` does, which admits a guest whose
    // section names a listed native type, its id the same, or the outside stamped with that id; and one that admits a
    // native type it does not list, or mail the engine sent.
    let vault = || Vault { admins: vec![KindId::of::<Hall>()] };
    let unseal = KindId::of::<Unseal>();
    let forged = hall_by_guest();
    let id = KindId::of::<Hall>();
    let outside = crate::DeclaredRef::shared(Declared::taking_every_kind(
        Hall::NAME,
        id,
        Hall::KEY,
        StateSchema::of::<Hall>(),
        id,
    ));

    let native =
        handed_as(vault(), unseal, HALL, &SentAs::Actor(crate::DeclaredRef::from_static(Declared::of::<Hall>())));
    let unlisted =
        handed_as(vault(), unseal, SIBLING, &SentAs::Actor(crate::DeclaredRef::from_static(Declared::of::<Door>())));
    let by_guest = handed_as(vault(), unseal, OTHER_HALL, &SentAs::Actor(forged.clone()));
    let by_outside = handed_as(vault(), unseal, OTHER_HALL, &SentAs::Actor(outside));
    let by_engine = handed_as(vault(), unseal, HALL, &SentAs::Engine);

    assert!(SentAs::Actor(forged).is(id), "the guest's stamp names the hall's id");
    assert_eq!(native.lines, ["unsealed"]);
    assert!(unlisted.was_refused());
    assert!(by_guest.was_refused());
    assert!(by_outside.was_refused());
    assert!(by_engine.was_refused());
}

/// A strongroom in a hall, which takes an unseal only from a native hall, named as a type.
#[derive(Plain)]
#[kind(name = "aether.test.strongroom")]
struct Strongroom;

#[actor(key = u64, parent = Hall)]
impl Strongroom {
    fn begin(strongroom: Self) -> Result<Self, Fault> {
        Ok(strongroom)
    }

    #[tell]
    fn unseal(&mut self, _: Unseal, turn: &mut Turn<'_, Self, NativeActor<Hall>>) -> Result<(), Fault> {
        let hall = turn.from().id();
        turn.log(Level::Info, format_args!("unsealed by {}", hall.bits()));

        Ok(())
    }
}

#[test]
fn native_actor_admits_only_the_programs_own_actor_of_its_type() {
    // Catches `NativeActor` checked as `ActorRef` is, by the type's id alone, which admits a guest whose section names
    // the hall's id, or the outside stamped with it; and one that admits another native type, or mail the engine sent.
    let unseal = KindId::of::<Unseal>();
    let id = KindId::of::<Hall>();
    let outside = crate::DeclaredRef::shared(Declared::taking_every_kind(
        Hall::NAME,
        id,
        Hall::KEY,
        StateSchema::of::<Hall>(),
        id,
    ));

    let native =
        handed_as(Strongroom, unseal, HALL, &SentAs::Actor(crate::DeclaredRef::from_static(Declared::of::<Hall>())));
    let other_type =
        handed_as(Strongroom, unseal, SIBLING, &SentAs::Actor(crate::DeclaredRef::from_static(Declared::of::<Door>())));
    let by_guest = handed_as(Strongroom, unseal, OTHER_HALL, &SentAs::Actor(hall_by_guest()));
    let by_outside = handed_as(Strongroom, unseal, OTHER_HALL, &SentAs::Actor(outside));
    let by_engine = handed_as(Strongroom, unseal, HALL, &SentAs::Engine);

    assert_eq!(native.lines, ["unsealed by 1"]);
    assert!(!native.was_refused());
    for refused in [other_type, by_guest, by_outside, by_engine] {
        assert!(refused.was_refused());
        assert!(refused.lines.iter().all(|line| line.starts_with("refused aether.test.unseal")), "{:?}", refused.lines);
    }
}

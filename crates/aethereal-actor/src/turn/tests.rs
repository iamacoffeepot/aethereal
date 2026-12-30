//! The turn's tests: what a spawn, a send, and a failed `begin` leave in a turn's effect buffers.

use super::*;
#[cfg(feature = "std")]
use crate::Actor;
use crate::PinSource;
use crate::decoded::Refs;
use crate::records::Staging;
use crate::{ActorsWriter, Answered, Code, Mailed, NoContext, Runs, SeatNumber, SentAs, SyncTurn, Written};
use crate::{
    Anyone, Anywhere, Beginning, Claim, Claimed, Ended, Ending, Fault, Hosted, How, Item, Itself, Keeping, Kept, Mail,
    MailId, NotHeld, Payload, Resource, Subscribers, Tick, Unspawned, actor, child, parent, path, protocol,
};
use aethereal_data::Writer;
use aethereal_data::{Bound, Budget, DecodeError, Fnv, KeyName, Plain};
use alloc::boxed::Box;
use alloc::string::ToString;
use alloc::vec;
use core::sync::atomic::{AtomicBool, Ordering};

/// A table that holds the actors listed, and computes a child's id as some fold of its parent's and its segment.
#[derive(Default)]
struct Listed(Vec<(Seated, ActorPath)>);

impl Listed {
    /// The seat of the actor listed under `id`.
    fn seat(&self, id: ActorId) -> Option<SeatNumber> {
        self.0.iter().find(|(made, _)| made.id == id).map(|(made, _)| made.seat)
    }
}

impl Table for Listed {
    fn resolve(&self, path: &ActorPath) -> Option<Seated> {
        self.0.iter().find(|(_, held)| held == path).map(|(made, _)| *made)
    }

    fn reach(&self, path: &ActorPath, key: aethereal_data::KindKey) -> Seated {
        self.resolve(path)
            .filter(|seated| self.declared(seated.id).is_some_and(|declared| declared.key() == key))
            .unwrap_or(Seated { id: ActorId::new(0), seat: SeatNumber::NOWHERE })
    }

    /// Nothing: the table holds no actor's type.
    fn reach_child(&self, _: ActorId, _: &PathSegment, _: aethereal_data::KindKey) -> Option<Seated> {
        None
    }

    fn child(&self, parent: ActorId, segment: &PathSegment) -> ActorId {
        ActorId::new(Fnv::resume(parent.bits()).bytes(segment.to_string().as_bytes()).finish())
    }

    fn is_live(&self, id: ActorId) -> bool {
        self.0.iter().any(|(made, _)| made.id == id)
    }

    fn held(&self, id: ActorId) -> bool {
        self.is_live(id)
    }

    fn child_seat(&self, id: ActorId) -> Option<SeatNumber> {
        self.seat(id)
    }

    fn blob(&self, _: crate::BlobId) -> Option<&Stored> {
        None
    }

    fn blob_hash(&self, _: crate::BlobId) -> Option<Digest> {
        None
    }

    /// Nothing is published to a table of listed actors.
    #[cfg(feature = "std")]
    fn head(&self, _: &KindName) -> Option<Bytes> {
        None
    }

    #[cfg(feature = "std")]
    fn published(&self) -> u64 {
        0
    }

    fn now(&self) -> Time {
        Time::ZERO
    }

    fn wall_time(&self) -> crate::WallTime {
        crate::WallTime::ZERO
    }

    fn runs_stage(&self, _: KindId) -> bool {
        true
    }

    /// Every actor listed is a leaf.
    fn declared(&self, id: ActorId) -> Option<crate::DeclaredRef> {
        let is_listed = self.is_live(id);

        is_listed.then(|| crate::DeclaredRef::from_static(Declared::of::<Leaf>()))
    }
}

/// Mail that asks a leaf to say it was poked.
#[derive(Plain)]
#[kind(name = "aether.test.poke")]
struct Poke;

/// A leaf's answer to a poke.
#[derive(Plain)]
#[kind(name = "aether.test.poked")]
struct Poked;

/// Mail that asks a leaf to close.
#[derive(Plain)]
#[kind(name = "aether.test.shut")]
struct Shut;

/// Mail that hands a leaf a reference.
#[derive(Bound)]
#[kind(name = "aether.test.meet")]
struct Meet {
    other: ErasedActorRef,
}

/// Why a leaf told to fail did not begin.
#[derive(Debug, PartialEq, Plain)]
#[kind(name = "aether.test.told_to_fail")]
struct ToldToFail;

/// Whether a leaf's `begin` fails.
#[derive(Plain)]
#[kind(name = "aether.test.leaf_config")]
struct LeafConfig {
    fails: bool,
}

/// An actor with no children.
#[derive(Plain)]
#[kind(name = "aether.test.leaf")]
struct Leaf;

#[actor(key = u64, parent = Anywhere, spawns(Herald))]
impl Leaf {
    fn begin(config: LeafConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        if config.fails {
            turn.log(Level::Warn, "told to fail");
            return Err(Fault::new(&ToldToFail)?);
        }

        Ok(Self)
    }

    #[request]
    fn poke(&mut self, _: Poke) -> Result<Poked, Fault> {
        Ok(Poked)
    }

    /// A leaf takes the answer to a poke, and does nothing with it.
    #[tell]
    fn poked(&mut self, _: Poked) -> Result<(), Fault> {
        Ok(())
    }

    #[tell]
    fn shut(&mut self, _: Shut, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[tell]
    fn meet(&mut self, Meet { other }: Meet, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(other) = turn.cast::<(Poke,)>(other) {
            turn.to(other).send(&Poke)?;
        }

        Ok(())
    }

    /// A leaf may watch, as the subscribers it holds do.
    #[ended]
    fn ended(&mut self, _: Ended) -> Result<(), Fault> {
        Ok(())
    }

    /// A leaf may subscribe to ticks.
    #[on]
    fn tick(&mut self, _: Tick) -> Result<(), Fault> {
        Ok(())
    }
}

/// How many leaves a branch spawns, and whether the last of them fails to begin.
#[derive(Plain)]
#[kind(name = "aether.test.branch_config")]
struct BranchConfig {
    leaves: u64,
    last_fails: bool,
}

/// A singleton that spawns leaves in its `begin`, and takes their answers to its pokes.
#[derive(Plain)]
#[kind(name = "aether.test.branch")]
struct Branch;

#[actor(parent = Herald, spawns(Leaf, Herald))]
impl Branch {
    /// Spawns its leaves, poking each that begins.
    fn begin(config: BranchConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        for key in 0..config.leaves {
            let is_last = key + 1 == config.leaves;
            let fails = is_last && config.last_fails;
            match turn.spawn::<Leaf>(&key, LeafConfig { fails }) {
                Ok(leaf) => {
                    turn.to(leaf).send(&Poke)?;
                }
                Err(Refused::Began(fault)) => return Err(fault),
                Err(_) => {}
            }
        }

        Ok(Self)
    }

    /// A branch takes the answer to a poke, and does nothing with it.
    #[tell]
    fn poked(&mut self, _: Poked) -> Result<(), Fault> {
        Ok(())
    }
}

/// A singleton that tells its parent it began, and on ending tells it why.
#[derive(Plain)]
#[kind(name = "aether.test.herald")]
struct Herald;

/// A herald's parent is a leaf.
#[actor(parent = Anywhere, spawns(Branch, Leaf))]
impl Herald {
    fn begin(_config: Poke, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(parent::<(Poked,)>()).send(&Poked)?;

        Ok(Self)
    }

    fn end(self, turn: &mut Ending<'_, Self>) -> Result<(), Fault> {
        if turn.why() == Why::Closed {
            turn.to(parent::<(Shut,)>()).send(&Shut)?;
        }

        Ok(())
    }
}

/// Where a turn's first piece of mail with no bytes is written: at the start of an arena of its own.
const NOTHING: Payload = Payload::InArena { slot: 0, start: 0, len: 0, pieces: 1 };

static ROOT: ActorPath = ActorPath::new("aether.test.root");
const ME: Seated = seated(1, 100);
/// Where in its chain the item a test's turn handles came.
const CHAIN: Chain = Chain { root: MailId { sender: ME.id, count: 1 }, depth: 1 };

/// The turn of the actor of type `Me` that `me` names, at `path`, reading `table` and adding to `asked`, handling a
/// poke from `source`.
fn opened<'a, Me: Actor<Mode = SyncTurn>>(
    me: Seated,
    path: &'a ActorPath,
    above: &'a Above,
    table: &'a dyn Table,
    asked: &'a mut Asked,
    source: Seated,
) -> Turn<'a, Me> {
    // A turn built for a test lends no instance its handler reads, so it is lent a part's empty instances for as long
    // as the turn lives.
    let instances = Box::leak(Box::default());

    Turning::new(
        me,
        path,
        above,
        table,
        &(),
        asked,
        instances,
        Keeps::Claimed(Box::leak(Box::default())),
        0,
        source,
        CHAIN,
        Tie::TELL,
        Due::Never,
    )
    .declaring::<Me, Anyone>(Declared::of::<Me>(), ErasedActorRef::new(source))
}

/// The actor `bits` names, in the seat numbered `seat`.
const fn seated(bits: u64, seat: u64) -> Seated {
    Seated { id: ActorId::new(bits), seat: SeatNumber::new(seat) }
}

/// The spawn effect of the leaf under `key`, in the seat numbered `seat`.
fn leaf_spawn(key: u64, seat: u64) -> What {
    let key = KeyName::new(["0", "1"][usize::from(key == 1)]);

    What::SpawnInstanced { from: Code::Linked(Declared::of::<Leaf>()), key, seat: SeatNumber::new(seat) }
}

/// The spawn effect of the branch, in the seat numbered `seat`.
fn branch_spawn(seat: u64) -> What {
    What::Spawn { from: Code::Linked(Declared::of::<Branch>()), seat: SeatNumber::new(seat) }
}

#[test]
fn child_begins_inside_its_parents_turn() {
    // Catches a child's effects placed before its own spawn or signed by its parent, a child that is not held aside
    // under the id, path, and seat its spawn gives it, and two children given one seat.
    let table = Listed::default();
    let mut asked = Asked::new();
    let mut turn = opened::<Herald>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);
    let Ok(branch) = turn.spawn::<Branch>(&(), BranchConfig { leaves: 2, last_fails: false }) else {
        panic!("the branch and its leaves begin");
    };

    let branch_segment = PathSegment::new(Branch::NAME, &());
    assert_eq!(branch.id(), table.child(ME.id, &branch_segment));
    let by_branch = |what| Effect::new(branch.seated(), what);
    let spawn_branch = Effect::new(ME, branch_spawn(0));
    assert_eq!(asked.effects(), [spawn_branch, by_branch(leaf_spawn(0, 1)), by_branch(leaf_spawn(1, 2))]);

    let (_, stood, _, _, _) = asked.into_parts();
    let paths: Vec<_> = stood.iter().map(|child| child.path().clone()).collect();
    let leaves = [
        "aether.test.root/aether.test.branch/aether.test.leaf:0",
        "aether.test.root/aether.test.branch/aether.test.leaf:1",
    ];
    assert_eq!(
        paths,
        [ActorPath::new(leaves[0]), ActorPath::new(leaves[1]), ActorPath::new("aether.test.root/aether.test.branch")]
    );
    assert_eq!(stood[2].seated(), branch.seated());
    let seats: Vec<u64> = stood.iter().map(|child| child.seated().seat.number()).collect();
    assert_eq!(seats, [1, 2, 0]);
}

#[test]
fn a_child_this_turn_stood_up_is_found_beneath_its_actor_and_no_other() {
    // Catches `turn.child` missing a child this turn stood up, which its table does not hold yet, finding one beneath
    // another actor, or one of another kind (ADR-0022).
    let table = Listed::default();
    let mut asked = Asked::new();
    let mut turn = opened::<Herald>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);
    let Ok(leaf) = turn.spawn::<Leaf>(&0, LeafConfig { fails: false }) else {
        panic!("the leaf begins");
    };
    let me = turn.me();
    let other = ErasedActorRef::new(seated(2, 101));

    assert_eq!(turn.child::<Leaf>(me, &0), Some(leaf));
    assert_eq!(turn.child::<Leaf>(me, &1), None, "no leaf stands at that key");
    assert_eq!(turn.child::<Leaf>(other, &0), None, "the leaf stands beneath this actor");
    assert_eq!(turn.seat.found_child(ME.id, &PathSegment::new(Leaf::NAME, &0u64), Poke::KEY), None);
}

#[test]
fn used_key_is_refused_and_asks_for_nothing() {
    // Catches a second child at a key the turn has used, and one at a key the table holds from an earlier step.
    let held = ActorPath::new("aether.test.root/aether.test.leaf:1");
    let table = Listed::default();
    let held_id = table.child(ME.id, &held.last());
    let table = Listed(vec![(Seated { id: held_id, seat: SeatNumber::new(7) }, held)]);
    let mut asked = Asked::new();
    let mut turn = opened::<Herald>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);

    assert!(turn.spawn::<Leaf>(&0, LeafConfig { fails: false }).is_ok());
    assert_eq!(turn.spawn::<Leaf>(&0, LeafConfig { fails: false }), Err(Refused::KeyTaken));
    assert_eq!(turn.spawn::<Leaf>(&1, LeafConfig { fails: false }), Err(Refused::KeyTaken));
    assert_eq!(asked.effects(), [Effect::new(ME, leaf_spawn(0, 0))]);
}

#[test]
fn failed_begin_leaves_its_fault_and_no_child() {
    // Catches a failed child held aside as if it began, the children it stood up outliving it, a key or a seat that a
    // failed begin used up, mail it or a child of it sent kept, and a line it logged lost.
    let table = Listed::default();
    let mut asked = Asked::new();
    let mut turn = opened::<Herald>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);
    let refused = turn.spawn::<Branch>(&(), BranchConfig { leaves: 2, last_fails: true });
    let Err(Refused::Began(fault)) = refused else {
        panic!("the branch's last leaf fails, and the branch with it");
    };
    assert_eq!(fault.read(&mut Budget::new(0)), Ok(Some(ToldToFail)));

    assert_eq!(asked.effects(), [], "the failed branch's spawn, and its leaves', are taken back");
    assert_eq!(asked.mailed(), [], "the poke of the leaf that began is taken back with the branch");
    let lines: Vec<&str> = asked.lines().iter().map(|line| asked.text(line)).collect();
    assert_eq!(lines, ["told to fail"]);

    let mut turn = opened::<Herald>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);
    assert!(turn.spawn::<Branch>(&(), BranchConfig { leaves: 0, last_fails: false }).is_ok());
    let (buffers, stood, _, seats, _) = asked.into_parts();
    assert_eq!(buffers.effects, [Effect::new(ME, branch_spawn(0))]);
    assert_eq!(stood.len(), 1);
    assert_eq!(seats.into_parts().0, [SeatNumber::new(2), SeatNumber::new(1)]);
}

#[test]
fn begin_and_end_send_as_their_own_actor() {
    // Catches a `begin`'s mail signed by the parent whose turn it runs in or placed before its spawn, and a
    // closing turn that does not learn why it runs.
    let table = Listed(vec![(ME, ROOT.clone())]);
    let mut asked = Asked::new();
    let mut turn = opened::<Leaf>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);
    let Ok(herald) = turn.spawn::<Herald>(&(), Poke) else {
        panic!("the herald begins");
    };
    // The herald's `begin` sends as the herald: stamped with its type, not its parent's (ADR-0058).
    let sent_as = SentAs::Actor(crate::DeclaredRef::from_static(Declared::of::<Herald>()));
    let to_parent = |kind| Mailed {
        by: herald.seated(),
        sent_as: sent_as.clone(),
        to: ME,
        count: 1,
        kind,
        bytes: NOTHING,
        tie: Tie::TELL,
        due: Due::Never,
    };
    let spawn = Effect::new(ME, What::Spawn { from: Code::Linked(Declared::of::<Herald>()), seat: SeatNumber::new(0) });
    assert_eq!(asked.effects(), [spawn]);
    assert_eq!(asked.mailed(), [to_parent(KindId::of::<Poked>())]);

    let Ok(path) = ROOT.child(&PathSegment::new(Herald::NAME, &())) else {
        panic!("a child of the root fits");
    };
    let end = |why| {
        let mut asked = Asked::new();
        let above = Above::Actor(ME, crate::DeclaredRef::from_static(Declared::of::<Leaf>()));
        let mut instances = Instances::default();
        let closing = Closing::new(
            herald.seated(),
            &path,
            &above,
            &table,
            &mut asked,
            &mut instances,
            Keeps::Claimed(Box::leak(Box::default())),
            0,
            why,
        );
        let ended = Runs::end(Box::new(Herald), closing);

        (ended, asked.into_parts().0.mailed)
    };
    assert_eq!(end(Why::Closed), (Ok(()), vec![to_parent(KindId::of::<Shut>())]));
    assert_eq!(end(Why::Faulted), (Ok(()), Vec::new()));
}

#[test]
fn child_past_the_deepest_path_is_refused() {
    // Catches a spawn that asks for a child the table could never name.
    let Ok(deepest) =
        (1..ActorPath::MAX_DEPTH).try_fold(ROOT.clone(), |path, _| path.child(&PathSegment::new(Leaf::NAME, &0u64)))
    else {
        panic!("a path of the greatest depth fits");
    };
    let table = Listed::default();
    let mut asked = Asked::new();
    let mut turn = opened::<Herald>(ME, &deepest, &Above::CHASSIS, &table, &mut asked, ME);

    assert_eq!(turn.spawn::<Leaf>(&0, LeafConfig { fails: false }), Err(Refused::TooDeep));
    assert!(asked.effects().is_empty());
}

#[test]
fn handler_asks_by_the_kind_of_its_mail() {
    // Catches mail read as a kind it is not, a send that loses its kind or its target, an answer left naming the
    // sender instead of the actor the mail came from, and a reference in mail read as another actor.
    let other = seated(9, 5);
    let table = Listed(vec![(other, ActorPath::new("aether.test.other"))]);
    let mut leaf: Box<dyn Runs> = Box::new(Leaf);
    let handle = |leaf: &mut Box<dyn Runs>, table: &Listed, kind, bytes: &[u8], tie| {
        let mut asked = Asked::new();
        let mut instances = Instances::default();
        let turning = Turning::new(
            ME,
            &ROOT,
            &Above::CHASSIS,
            table,
            &(),
            &mut asked,
            &mut instances,
            Keeps::Claimed(Box::leak(Box::default())),
            0,
            other,
            CHAIN,
            tie,
            Due::Never,
        );
        // The leaf's handlers take mail from anyone, so the type its sender sent it as is never read.
        let (sent_as, chain) = (SenderType::ENGINE, Chain { root: MailId { sender: other.id, count: 1 }, depth: 1 });
        let mail = Mail::new(kind, bytes, &PinSource::NOTHING, other, sent_as, chain, 64);
        let handled = leaf.turn(Item::Mail(mail), turning);

        let Buffers { mailed, effects, .. } = asked.into_parts().0;

        (handled, mailed, effects)
    };

    let poked = Mailed {
        by: ME,
        sent_as: SentAs::Actor(crate::DeclaredRef::from_static(Declared::of::<Leaf>())),
        to: other,
        count: 1,
        kind: KindId::of::<Poked>(),
        bytes: NOTHING,
        tie: Tie::answers(1),
        due: Due::Never,
    };
    assert_eq!(handle(&mut leaf, &table, KindId::of::<Poke>(), &[], Tie::asks(1)), (Ok(()), vec![poked], Vec::new()));
    let closed = vec![Effect::new(ME, What::Close)];
    assert_eq!(handle(&mut leaf, &table, KindId::of::<Shut>(), &[], Tie::TELL), (Ok(()), Vec::new(), closed));
    assert_eq!(handle(&mut leaf, &table, KindId::of::<Poked>(), &[], Tie::TELL), (Ok(()), Vec::new(), Vec::new()));

    let meet = Written::of(&ErasedActorRef::new(other)).map(|written| written.bytes().to_vec());
    let Ok(meet) = meet else {
        panic!("a reference is written");
    };
    let poke = Mailed {
        by: ME,
        sent_as: SentAs::Actor(crate::DeclaredRef::from_static(Declared::of::<Leaf>())),
        to: other,
        count: 1,
        kind: KindId::of::<Poke>(),
        bytes: NOTHING,
        tie: Tie::TELL,
        due: Due::Never,
    };
    assert_eq!(handle(&mut leaf, &table, KindId::of::<Meet>(), &meet, Tie::TELL), (Ok(()), vec![poke], Vec::new()));
}

#[test]
fn mail_to_a_parent_by_what_it_takes_reaches_it_only_when_its_type_lists_every_kind() {
    // Catches a parent target that skips its cast, sending to a parent that does not take the protocol, and one that
    // finds an actor above a root.
    let above = seated(7, 3);
    let table = Listed(vec![(above, ROOT.clone())]);
    let Ok(path) = ROOT.child(&PathSegment::new(Leaf::NAME, &0u64)) else {
        panic!("a child of the root fits");
    };
    let sent = |over: Above| {
        let mut asked = Asked::new();
        let mut turn = opened::<Leaf>(ME, &path, &over, &table, &mut asked, ME);
        let takes = turn.to(parent::<(Poke,)>()).send(&Poke).is_ok();
        let lacks = turn.to(parent::<(Poke, ToldToFail)>()).send(&Poke).is_ok();
        let to: Vec<Seated> = asked.into_parts().0.mailed.iter().map(|mailed| mailed.to).collect();

        (takes && lacks, to)
    };

    let nowhere = |id| Seated { id: ActorId::new(id), seat: SeatNumber::NOWHERE };
    assert_eq!(
        sent(Above::Actor(above, crate::DeclaredRef::from_static(Declared::of::<Leaf>()))),
        (true, vec![above, nowhere(7)])
    );
    // Above a root is nowhere, for both: one run of two pieces.
    assert_eq!(sent(Above::Chassis), (true, vec![nowhere(0)]));
}

#[test]
fn mail_to_a_child_by_its_type_reaches_it_only_when_it_was_made_and_is_of_that_type() {
    // Catches a child target that reaches a place the sender never made a child at, or one whose actor is of another
    // type, as two types of one name share an id.
    let probe = Listed::default();
    let leaf = Seated { id: probe.child(ME.id, &PathSegment::new(Leaf::NAME, &0u64)), seat: SeatNumber::new(4) };
    let branch = Seated { id: probe.child(ME.id, &PathSegment::new(Branch::NAME, &())), seat: SeatNumber::new(5) };
    // The table says every actor it holds is a leaf, so the one at the branch's place is of another type.
    let table = Listed(vec![(leaf, ROOT.clone()), (branch, ROOT.clone())]);
    let mut asked = Asked::new();
    let mut turn = opened::<Herald>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);

    assert!(turn.to(child::<Leaf>(0)).send(&Poke).is_ok());
    assert!(turn.to(child::<Branch>(())).send(&Poked).is_ok());
    assert!(turn.to(child::<Leaf>(9)).send(&Poke).is_ok());

    let to: Vec<Seated> = asked.into_parts().0.mailed.iter().map(|mailed| mailed.to).collect();
    let never = probe.child(ME.id, &PathSegment::new(Leaf::NAME, &9u64));
    let nowhere = |id| Seated { id, seat: SeatNumber::NOWHERE };
    assert_eq!(to, [leaf, nowhere(branch.id), nowhere(never)]);
}

#[test]
fn mail_to_a_place_beneath_a_child_reaches_the_actor_its_types_and_keys_name() {
    // Catches a place beneath the sender built with its segments out of order, a key put on the keyless segment, or
    // one found from the root rather than from the sender.
    let Ok(sender) = ROOT.child(&PathSegment::new(Leaf::NAME, &1u64)) else {
        panic!("a child of the root fits");
    };
    let beneath = sender
        .child(&PathSegment::new(Herald::NAME, &()))
        .and_then(|herald| herald.child(&PathSegment::new(Leaf::NAME, &5u64)));
    let Ok(beneath) = beneath else {
        panic!("a place three deep fits");
    };
    let leaf = seated(9, 6);
    let table = Listed(vec![(leaf, beneath)]);
    let mut asked = Asked::new();
    let mut turn = opened::<Leaf>(ME, &sender, &Above::CHASSIS, &table, &mut asked, ME);

    assert!(turn.to(child::<(Herald, Leaf)>(5)).send(&Poke).is_ok());
    assert!(turn.to(child::<(Herald, Leaf)>(6)).send(&Poke).is_ok());

    let to: Vec<Seated> = asked.into_parts().0.mailed.iter().map(|mailed| mailed.to).collect();
    assert_eq!(to, [leaf, Seated { id: ActorId::new(0), seat: SeatNumber::NOWHERE }]);
}

#[test]
fn a_reference_casts_to_a_protocol_only_when_its_type_lists_every_kind() {
    // Catches a cast that answers when its actor's type lists some kinds of the protocol and not all, one that answers
    // for an actor the table does not hold, and one that loses the seat it was handed.
    let leaf = seated(7, 3);
    let table = Listed(vec![(leaf, ROOT.clone())]);
    let mut asked = Asked::new();
    let mut turn = opened::<Leaf>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);
    let held = ErasedActorRef::new(leaf);

    let cast = turn.cast::<(Shut, Poke)>(held);
    let converted: ProtocolRef<(Poke, Shut)> = ActorRef::<Leaf>::new(leaf).protocol();
    assert_eq!(cast, Some(converted.narrow()));
    assert_eq!(turn.cast::<(Poke, ToldToFail)>(held), None);
    assert_eq!(turn.cast::<(Poke,)>(ErasedActorRef::new(seated(8, 4))), None);
}

/// A root keyed by a number, as a typed path names one.
#[derive(Plain)]
#[kind(name = "aether.test.crown")]
struct Crown;

/// What a crown is made from: nothing.
#[derive(Plain)]
#[kind(name = "aether.test.crown_config")]
struct CrownConfig;

#[actor(key = u64, depends(Self))]
impl Crown {
    fn begin(_: CrownConfig) -> Result<Self, Fault> {
        Ok(Self)
    }
}

#[test]
fn a_typed_path_is_found_only_where_an_actor_of_its_type_stands() {
    // Catches a lookup that proves whatever type stands at the path as the path's, and one that answers for a path
    // nothing live stands at.
    let crown = path::<Crown>(1);
    let other = path::<Crown>(2);
    let leaf = seated(7, 3);
    let table = Listed(vec![(ME, crown.names().clone()), (leaf, other.names().clone())]);
    let mut asked = Asked::new();
    let turn = opened::<Crown>(ME, crown.names(), &Above::CHASSIS, &table, &mut asked, ME);

    assert_eq!(turn.found(&crown), Some(ActorRef::new(ME)));
    assert_eq!(turn.found(&other), None);
    assert_eq!(turn.found(&path::<Crown>(3)), None);
}

#[test]
fn mail_sent_to_all_is_a_piece_for_each_receiver_with_its_bytes_written_once() {
    // Catches a send to all that writes its bytes again for each receiver, sends one of them nothing or two pieces,
    // gives two pieces one count, or sends them out of the order given.
    let receivers = [seated(9, 5), seated(8, 6), seated(7, 7)];
    let table = Listed(Vec::new());
    let mut asked = Asked::new();
    let mut turn = opened::<Leaf>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);
    let references = receivers.map(ActorRef::<Leaf>::new);
    let meeting = Meet { other: ErasedActorRef::new(receivers[0]) };

    assert!(turn.to(&references).send(&meeting).is_ok());
    assert!(turn.to(&references[..0]).send(&meeting).is_ok());

    let (buffers, _, _, _, _) = asked.into_parts();
    let seen: Vec<(Seated, u64)> = buffers.mailed.iter().map(|mailed| (mailed.to, mailed.count)).collect();
    assert_eq!(seen, [(receivers[0], 1), (receivers[1], 2), (receivers[2], 3)]);
    let first = buffers.mailed[0].bytes;
    let is_shared = buffers.mailed.iter().all(|mailed| mailed.bytes == first);
    assert!(is_shared, "every piece reads the one copy of the bytes");
}

#[test]
fn mail_sent_through_a_protocol_reference_reaches_the_actor_it_refers_to() {
    // Catches a protocol reference that sends to another seat than the one it was made with, alone or in a send to
    // all.
    let receivers = [seated(9, 5), seated(8, 6), seated(7, 7)];
    let table = Listed(Vec::new());
    let mut asked = Asked::new();
    let mut turn = opened::<Leaf>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);
    let references: [ProtocolRef<(Poke,)>; 3] = receivers.map(|receiver| ActorRef::<Leaf>::new(receiver).protocol());

    assert!(turn.to(references[0]).send(&Poke).is_ok());
    assert!(turn.to(&references[1..]).send(&Poke).is_ok());

    let (buffers, _, _, _, _) = asked.into_parts();
    let seen: Vec<(Seated, KindId)> = buffers.mailed.iter().map(|mailed| (mailed.to, mailed.kind)).collect();
    let poke = KindId::of::<Poke>();
    assert_eq!(seen, [(receivers[0], poke), (receivers[1], poke), (receivers[2], poke)]);
}

/// What a leaf is poked, shut, and introduced by, as a named protocol: a poke is answered, a shut is not, and nor is
/// a meeting, though a leaf sends a poke on to the actor it meets, which is no reply.
#[protocol(Poke(answers = Poked), Shut, Meet)]
struct Poking;

#[test]
fn mail_sent_through_a_named_protocol_reaches_the_actor_it_refers_to() {
    // Catches a reference to a named protocol that sends to another seat than the one it was made with, and one that
    // does not narrow to the tuple of a kind it takes.
    let receivers = [seated(9, 5), seated(8, 6)];
    let table = Listed(Vec::new());
    let mut asked = Asked::new();
    let mut turn = opened::<Leaf>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);
    let references: [ProtocolRef<Poking>; 2] = receivers.map(|receiver| ActorRef::<Leaf>::new(receiver).protocol());

    assert!(turn.to(references[0]).send(&Poke).is_ok());
    let shuts: ProtocolRef<(Shut,)> = references[1].narrow();
    assert!(turn.to(shuts).send(&Shut).is_ok());

    let (buffers, _, _, _, _) = asked.into_parts();
    let seen: Vec<(Seated, KindId)> = buffers.mailed.iter().map(|mailed| (mailed.to, mailed.kind)).collect();
    assert_eq!(seen, [(receivers[0], KindId::of::<Poke>()), (receivers[1], KindId::of::<Shut>())]);
}

#[test]
fn subscribers_are_held_once_watched_once_and_leave_by_ending_or_unsubscribing() {
    // Catches a subscriber held or watched twice, one that does not leave when it ends or unsubscribes, and the
    // last subscriber moved into a leaver's place but still found at its old one.
    let [first, second, third] = [seated(9, 5), seated(8, 6), seated(7, 7)];
    let table = Listed(Vec::new());
    let mut asked = Asked::new();
    let mut turn = opened::<Leaf>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);
    let listener = |at: Seated| -> ProtocolRef<(Poke,)> { ActorRef::<Leaf>::new(at).protocol() };
    let mut subscribers = Subscribers::new();

    let added = [first, second, third, second].map(|at| subscribers.subscribe(&mut turn, listener(at)));
    assert_eq!(added, [true, true, true, false]);
    assert!(subscribers.unsubscribe(listener(first)));
    assert_eq!(subscribers.references(), [listener(third), listener(second)]);
    assert!(subscribers.ended(&Ended::new(third, How::Closed)));
    assert!(!subscribers.ended(&Ended::new(first, How::Closed)));
    assert!(!subscribers.unsubscribe(listener(third)));
    assert_eq!(subscribers.references(), [listener(second)]);

    let watched: Vec<Seated> = asked
        .effects()
        .iter()
        .filter_map(|effect| match effect.what() {
            What::Watch { of, .. } => Some(of.seated()),
            _ => None,
        })
        .collect();
    assert_eq!(watched, [first, second, third]);
}

#[test]
fn subscribers_kept_in_an_actors_state_are_read_back_in_order_each_found_where_it_is_held() {
    // Catches a list read back without where each subscriber is held, so one that unsubscribes or ends after its
    // holder's state was carried is never removed; one read back out of the order it was written in; and a list whose
    // references are not each noted as they are read, so a reader proves and holds none of them (ADR-0054).
    let [first, second, third] = [seated(9, 5), seated(8, 6), seated(7, 7)];
    let table = Listed(Vec::new());
    let mut asked = Asked::new();
    let mut turn = opened::<Leaf>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);
    let listener = |at: Seated| -> ProtocolRef<(Poke,)> { ActorRef::<Leaf>::new(at).protocol() };
    let mut subscribers = Subscribers::new();
    for at in [first, second, third] {
        subscribers.subscribe(&mut turn, listener(at));
    }

    let mut noted = Vec::new();
    let written = Written::of(&subscribers);
    let read = written.map(|written| written.read_with::<Subscribers<(Poke,)>>(256, Refs::Noted(&mut noted)));
    let Ok(Ok(mut read)) = read else {
        panic!("the subscribers are written and read back");
    };
    let noted: Vec<Seated> = noted.iter().map(|decoded| decoded.on).collect();
    assert_eq!(noted, [first, second, third]);
    assert_eq!(read.references(), [listener(first), listener(second), listener(third)]);
    assert!(read.unsubscribe(listener(first)));
    assert!(read.ended(&Ended::new(second, How::Closed)));
    assert_eq!(read.references(), [listener(third)]);
}

#[test]
fn back_to_back_mail_of_one_kind_to_one_receiver_is_one_run() {
    // Catches a run joining mail to another receiver or of another kind, one counted from the wrong piece, and a
    // piece of a run read from the bytes of another.
    let (other, third) = (seated(9, 5), seated(8, 6));
    let table =
        Listed(vec![(other, ActorPath::new("aether.test.other")), (third, ActorPath::new("aether.test.third"))]);
    let mut asked = Asked::new();
    let mut turn = opened::<Leaf>(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, ME);
    let meet = |to: Seated| Meet { other: ErasedActorRef::new(to) };
    let sends = [(other, true), (other, true), (other, true), (other, false), (third, true), (other, true)];
    for (to, meets) in sends {
        let mut target = turn.to(ActorRef::<Leaf>::new(to));
        let sent = if meets {
            target.send(&meet(third))
        } else {
            target.send(&Poke)
        };
        assert!(sent.is_ok());
    }

    let (buffers, _, arena, _, _) = asked.into_parts();
    let seen: Vec<(Seated, u64, KindId, u32)> =
        buffers.mailed.iter().map(|mailed| (mailed.to, mailed.count, mailed.kind, mailed.bytes.pieces())).collect();
    let (meets, pokes) = (KindId::of::<Meet>(), KindId::of::<Poke>());
    assert_eq!(seen, [(other, 1, meets, 3), (other, 4, pokes, 1), (third, 5, meets, 1), (other, 6, meets, 1)]);

    let run = buffers.mailed[0].bytes;
    let alone = buffers.mailed[2].bytes;
    assert_eq!(arena.read(run.piece(2, run.each())), arena.read(alone), "each piece holds a meeting with the third");
}

/// The turn of `Leaf` handling an item tied as `tie` from `source`, with what it asks put in `asked`.
fn leaf_turn<'a>(asked: &'a mut Asked, table: &'a Listed, source: Seated, tie: Tie) -> Turn<'a, Leaf> {
    let instances = Box::leak(Box::default());
    let turning = Turning::new(
        ME,
        &ROOT,
        &Above::CHASSIS,
        table,
        &(),
        asked,
        instances,
        Keeps::Claimed(Box::leak(Box::default())),
        0,
        source,
        CHAIN,
        tie,
        Due::Never,
    );

    turning.declaring::<Leaf, Anyone>(Declared::of::<Leaf>(), ErasedActorRef::new(source))
}

#[test]
fn an_answer_stands_alone_and_answers_only_the_request_handled() {
    // Catches an answer joined to the run of a send before it, its tie lost in the run; an answer to mail that asked
    // for none sent back to its source; and a second answer to one request.
    let source = seated(9, 5);
    let table = Listed(vec![(source, ActorPath::new("aether.test.source"))]);
    let answered = |tie: Tie| {
        let mut asked = Asked::new();
        let mut turn = leaf_turn(&mut asked, &table, source, tie);
        let sent = turn.to(ActorRef::<Leaf>::new(source)).send(&Poke).is_ok();
        let first = turn.answer_now(&Poke).is_ok();
        let second = turn.answer_now(&Poke).is_ok();
        let seen: Vec<(u32, Tie)> =
            asked.into_parts().0.mailed.iter().map(|mailed| (mailed.bytes.pieces(), mailed.tie)).collect();

        (sent && first, second, seen)
    };

    assert_eq!(answered(Tie::TELL), (true, true, vec![(1, Tie::TELL)]));
    assert_eq!(answered(Tie::asks(7)), (true, false, vec![(1, Tie::TELL), (1, Tie::answers(7))]));
}

#[test]
fn a_hold_of_what_the_turn_does_not_owe_fails_the_turn() {
    // Catches a hold that cannot fail letting a turn go on as if it held: a hold of mail that asked for no answer, a
    // second hold of one request, and an answer returned now after a hold.
    let source = seated(9, 5);
    let table = Listed(vec![(source, ActorPath::new("aether.test.source"))]);
    let settled = |tie: Tie, holds: usize| {
        let mut asked = Asked::new();
        let mut turn = leaf_turn(&mut asked, &table, source, tie);
        let held: Vec<_> = (0..holds).map(|_| turn.hold::<Poked>()).collect();
        let answered = turn.answer_now(&Poked).is_ok();
        drop(held);

        (turn.settled().is_ok(), answered)
    };

    assert_eq!(settled(Tie::asks(7), 0), (true, true));
    assert_eq!(settled(Tie::asks(7), 1), (true, false));
    assert_eq!(settled(Tie::asks(7), 2), (false, false));
    assert_eq!(settled(Tie::TELL, 1), (false, false));
}

#[test]
fn a_turn_with_its_guard_set_aside_counts_its_mail_and_its_answer_as_the_turn_it_was_lent_from() {
    // Catches a turn lent by `unguarded` that counts its mail apart from the guarded turn's, so two pieces share one
    // count, and one whose answer the guarded turn does not see, so the request is answered twice.
    let source = seated(9, 5);
    let table = Listed(vec![(source, ActorPath::new("aether.test.source"))]);
    let mut asked = Asked::new();
    let instances = Box::leak(Box::default());
    let opened = Turning::new(
        ME,
        &ROOT,
        &Above::CHASSIS,
        &table,
        &(),
        &mut asked,
        instances,
        Keeps::Claimed(Box::leak(Box::default())),
        0,
        source,
        CHAIN,
        Tie::asks(7),
        Due::Never,
    );
    let mut turn = opened.declaring::<Leaf, Itself>(Declared::of::<Leaf>(), ActorRef::new(source));
    let leaf = ActorRef::<Leaf>::new(source);

    let lent = turn.unguarded(|turn| turn.to(leaf).send(&Poke).is_ok() && turn.answer_now(&Poked).is_ok());
    let sent = turn.to(leaf).send(&Poke).is_ok();
    let answered_again = turn.answer_now(&Poked).is_ok();

    assert!(lent && sent);
    assert!(!answered_again, "the request was answered in the lent turn");
    let counts: Vec<(u64, Tie)> = asked.into_parts().0.mailed.iter().map(|mailed| (mailed.count, mailed.tie)).collect();
    assert_eq!(counts, [(1, Tie::TELL), (2, Tie::answers(7)), (3, Tie::TELL)]);
}

/// A resource, which a guest's host holds a guest to the claims of.
struct Lamp;

impl Resource for Lamp {}

#[test]
fn a_host_holds_a_guest_to_what_it_claims_of_resources() {
    // Catches a host that takes a guest's word for what it took, gave, or carried: a resource taken twice, one taken
    // that came from another sender, one given that it never held, and one carried by mail it did not send.
    let (other, stranger) = (seated(9, 5), seated(8, 4));
    let table = Listed::default();
    let mut asked = Asked::new();
    let mut instances = Instances::default();
    let mut keeping = Keeping::default();
    keeping.arrive(other, MailId { sender: other.id, count: 1 }, Kept::new(7, Lamp));
    keeping.arrive(stranger, MailId { sender: stranger.id, count: 1 }, Kept::new(8, Lamp));
    let keeps = keeping.keeps();
    let turning = Turning::new(
        ME,
        &ROOT,
        &Above::CHASSIS,
        &table,
        &(),
        &mut asked,
        &mut instances,
        keeps,
        0,
        other,
        CHAIN,
        Tie::TELL,
        Due::Never,
    );
    let (mut hosted, _) = turning.hosted(Declared::of_ref::<Leaf>());
    let claim = |ticket, what| Claim { by: ME, ticket, what };

    assert_eq!(hosted.claim(claim(7, Claimed::Took)), Ok(()));
    assert_eq!(hosted.claim(claim(7, Claimed::Took)), Err(NotHeld), "a resource is taken once");
    assert_eq!(hosted.claim(claim(8, Claimed::Took)), Err(NotHeld), "it came from another sender");
    assert_eq!(hosted.claim(claim(9, Claimed::Gave)), Err(NotHeld), "it was never held");
    assert_eq!(hosted.claim(claim(7, Claimed::Gave)), Ok(()));
    assert_eq!(hosted.claim(claim(7, Claimed::Carried { send: 0 })), Err(NotHeld), "no mail was sent");
}

#[test]
fn a_hosted_spawn_of_a_type_that_does_not_stand_beneath_its_spawner_fails() {
    // Catches a guest's turn handed a child whose type does not stand beneath its spawner's, and a child's own spawn
    // in its `begin` checked against its spawner's type rather than its own (ADR-0022).
    let table = Listed::default();
    let mut asked = Asked::new();
    let mut keeping = Keeping::default();
    let mut hosted =
        Hosted::beginning(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, Declared::of_ref::<Herald>(), &mut keeping);
    let branch = || Code::Linked(Declared::of::<Branch>());
    let herald = || Code::Linked(Declared::of::<Herald>());

    let Ok(child) = hosted.spawn(ME, branch(), None, SeatNumber::new(1)) else {
        panic!("a branch stands beneath a herald");
    };
    let by_child = hosted.spawn(child, branch(), None, SeatNumber::new(2));
    assert_eq!(by_child, Err(Unspawned::Unadmitted), "a branch stands beneath a herald, not a branch");
    assert!(hosted.spawn(child, herald(), None, SeatNumber::new(3)).is_ok(), "a herald stands anywhere");
}

#[test]
fn a_hosted_spawn_of_a_type_its_spawner_does_not_list_fails() {
    // Catches a guest's turn handed a child whose type its spawner's does not list among what it spawns, though where
    // the child stands admits it: a child the program's build check never walked, whose reach was never checked
    // (ADR-0059).
    let table = Listed::default();
    let mut asked = Asked::new();
    let mut keeping = Keeping::default();
    let mut hosted =
        Hosted::beginning(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, Declared::of_ref::<Leaf>(), &mut keeping);
    let leaf = Code::Linked(Declared::of::<Leaf>());
    let herald = Code::Linked(Declared::of::<Herald>());

    let unlisted = hosted.spawn(ME, leaf, Some(KeyName::new("0")), SeatNumber::new(1));
    assert_eq!(unlisted, Err(Unspawned::Unadmitted), "a leaf stands anywhere, but a leaf lists only heralds");
    assert!(hosted.spawn(ME, herald, None, SeatNumber::new(2)).is_ok(), "a leaf lists heralds");
}

#[test]
fn a_hosted_watch_by_an_actor_whose_type_handles_no_ending_fails() {
    // Catches a guest's turn handed a watch by an actor whose ending could never be handed to it, and a child's watch
    // in its `begin` checked against its spawner's type rather than its own (ADR-0013).
    let table = Listed::default();
    let mut asked = Asked::new();
    let mut keeping = Keeping::default();
    let mut hosted =
        Hosted::beginning(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, Declared::of_ref::<Branch>(), &mut keeping);
    let leaf = Code::Linked(Declared::of::<Leaf>());
    let Ok(child) = hosted.spawn(ME, leaf, Some(KeyName::new("0")), SeatNumber::new(1)) else {
        panic!("a branch declares its leaves");
    };

    assert_eq!(hosted.watch(ME, child), Err(FalseWatch), "a branch handles no ending");
    assert_eq!(hosted.watch(child, ME), Ok(()), "a leaf handles endings");
}

#[test]
fn a_hosted_subscription_to_a_stage_its_actors_type_does_not_handle_fails() {
    // Catches a guest's turn handed a subscription to a stage its actor's type has no handler of, and a child's in its
    // `begin` checked against its spawner's type rather than its own (ADR-0020).
    let table = Listed::default();
    let mut asked = Asked::new();
    let mut keeping = Keeping::default();
    let mut hosted =
        Hosted::beginning(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, Declared::of_ref::<Branch>(), &mut keeping);
    let leaf = Code::Linked(Declared::of::<Leaf>());
    let Ok(child) = hosted.spawn(ME, leaf, Some(KeyName::new("0")), SeatNumber::new(1)) else {
        panic!("a branch declares its leaves");
    };
    let tick = KindId::of::<Tick>();

    assert_eq!(hosted.stage(ME, Staging::Subscribe(tick)), Err(FalseStage), "a branch handles no tick");
    assert_eq!(hosted.stage(child, Staging::Subscribe(tick)), Ok(()), "a leaf handles ticks");
    assert_eq!(hosted.stage(child, Staging::Unsubscribe(tick)), Ok(()));
}

/// Mail that hands a reference to an actor that is shut, which a leaf takes.
#[derive(Bound)]
#[kind(name = "aether.test.shuts")]
struct Shuts {
    to: ProtocolRef<(Shut,)>,
}

/// Mail that hands a reference to an actor that is told it failed, which no leaf takes.
#[derive(Bound)]
#[kind(name = "aether.test.fails")]
struct Fails {
    to: ProtocolRef<(ToldToFail,)>,
}

/// What a fallback of a leaf that holds its own proofs, handed `kind` as mail from `source`, reads it as.
#[cfg(feature = "std")]
fn read_by_fallback<K: Kind + Encode<Actors> + Decode<Actors>>(
    table: &Listed,
    source: Seated,
    kind: &K,
) -> Result<Option<K>, DecodeError> {
    let mut held = Vec::new();
    let mut out = Writer::<Actors>::new(ActorsWriter::new(&mut held));
    assert_eq!(kind.encode(&mut out), Ok(()), "the mail writes");
    let bytes = out.into_bytes();
    let pins = PinSource::lying(&bytes, &held);
    let sender_type = SenderType::ENGINE;
    let mail = Mail::new(KindId::of::<K>(), &bytes, &pins, source, sender_type, CHAIN, 64);

    let (mut asked, mut keeping, instances) = (Asked::new(), Keeping::default(), Box::leak(Box::default()));
    let (keeps, tie) = (keeping.keeps(), Tie::TELL);
    let turning = Turning::new(
        ME,
        &ROOT,
        &Above::CHASSIS,
        table,
        &(),
        &mut asked,
        instances,
        keeps,
        0,
        source,
        CHAIN,
        tie,
        Due::Never,
    );
    let mut turn = turning.declaring::<Leaf, Anyone>(Declared::of::<Leaf>(), ErasedActorRef::new(source));

    turn.read_mail::<K>(&mail)
}

#[cfg(feature = "std")]
#[test]
fn a_fallback_reads_mail_with_each_protocol_reference_proven_as_its_actor_reads_it() {
    // Catches a fallback's read that refuses every protocol reference, as a read where no actor reads it does, and one
    // that takes a reference to an actor whose type does not keep its protocol as proven.
    let target = seated(9, 5);
    let table = Listed(vec![(target, ActorPath::new("aether.test.target"))]);

    let kept = read_by_fallback(&table, target, &Shuts { to: ActorRef::<Leaf>::new(target).protocol() });
    let unkept = read_by_fallback(&table, target, &Fails { to: ProtocolRef::found(target) });

    assert!(matches!(kept, Ok(Some(Shuts { to })) if to.seated() == target));
    assert!(matches!(unkept, Err(DecodeError::Refused { .. })));
}

/// Flip-switch [`Cancels`] implementation for testing mid-turn cancellation fail-fast behavior.
struct SwitchCancel(AtomicBool);

impl Cancels for SwitchCancel {
    fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    fn on_cancel(&self, _wake: Box<dyn FnOnce() + Send>) {}
}

/// Resource held inside the mid-turn cancellation test.
struct Token;

impl Resource for Token {}

/// Blocking actor type used to construct a [`BlockingTurn`] in unit tests.
#[derive(Plain)]
#[kind(name = "aether.test.blocking_cancel_probe")]
struct CancelProbe;

#[actor(blocking)]
impl CancelProbe {
    fn begin(_: Tick) -> Result<Self, Fault> {
        Ok(Self)
    }
}

#[test]
fn cancelled_blocking_turn_fails_resource_operations_with_cancelled_fault() {
    // Catches `BlockingTurn::{keep, open}` silently succeeding after the parent interrupts the turn instead of failing
    // fast with `Cancelled` via `?`.
    let table = Listed::default();
    let (mut asked, mut keeping, mut instances) = (Asked::new(), Keeping::default(), Instances::default());
    let keeps = keeping.keeps();
    let cancel = SwitchCancel(AtomicBool::new(false));
    let source = seated(2, 1);
    let turning = Turning::new(
        ME,
        &ROOT,
        &Above::CHASSIS,
        &table,
        &(),
        &mut asked,
        &mut instances,
        keeps,
        0,
        source,
        CHAIN,
        Tie::TELL,
        Due::Never,
    )
    .cancelled_by(&cancel);
    let mut turn = turning.declaring::<CancelProbe, Anyone>(Declared::of::<CancelProbe>(), ErasedActorRef::new(source));

    let Ok(mut handle) = turn.keep(Token) else {
        panic!("keep succeeds while running");
    };
    assert!(turn.open(&mut handle).is_ok(), "open succeeds while running");

    cancel.0.store(true, Ordering::Release);

    let Err(keep_err) = turn.keep(Token) else {
        panic!("keep fails fast after cancel");
    };
    let Err(open_err) = turn.open(&mut handle) else {
        panic!("open fails fast after cancel");
    };
    assert_eq!(keep_err.kind(), KindId::of::<Cancelled>());
    assert_eq!(open_err.kind(), KindId::of::<Cancelled>());
}

#[derive(Plain)]
#[kind("aether.test.bare_ping")]
struct BarePing;

#[derive(Plain)]
#[kind("aether.test.bare_pong")]
struct BarePong(u32);

#[derive(Plain)]
#[kind("aether.test.bare_fire")]
struct BareFire;

#[derive(Plain)]
#[kind("aether.test.bare_done")]
struct BareDone;

#[derive(Plain)]
#[kind("aether.test.bare_responder")]
struct BareResponder;

#[actor]
impl BareResponder {
    fn begin(responder: Self) -> Self {
        responder
    }

    #[request]
    fn ping(&mut self, _: BarePing) -> Result<BarePong, Fault> {
        Ok(BarePong(7))
    }

    #[request]
    fn fire(&mut self, _: BareFire) -> Result<BareDone, Fault> {
        Ok(BareDone)
    }
}

#[derive(Plain)]
#[kind("aether.test.infallible_actor")]
struct InfallibleActor {
    ticks: u32,
    last_pong: u32,
    ended_seen: u32,
    others_seen: u32,
}

#[actor(depends(BareResponder))]
impl InfallibleActor {
    fn begin(initial: Self) -> Self {
        initial
    }

    fn end(self) {}

    #[tell]
    fn nudge(&mut self, _: BarePing) {
        if self.ticks == 99 {
            return;
        }
        self.ticks += 1;
    }

    #[on]
    fn tick(&mut self, _: Tick) {
        self.ticks += 10;
    }

    #[answer]
    fn pong(&mut self, answered: Answered<BarePong>) {
        if let Answered::Yes(BarePong(value)) = answered {
            self.last_pong = value;
        }
    }

    #[answer]
    fn done(&mut self, _: Answered<BareDone>) {}

    #[ended]
    fn watched_ended(&mut self, _: Ended) {
        self.ended_seen += 1;
    }

    #[others]
    fn fallback(&mut self, _: Mail<'_>) {
        self.others_seen += 1;
    }
}

#[test]
fn ask_bare_and_infallible_actor_handlers_work_end_to_end() {
    // Catches `Toward::ask_bare` writing a mismatched context, contextless `#[answer]` failing to decode `NoContext`,
    // or infallible `#[actor]` handlers breaking early returns and trait dispatch.
    let target = seated(5, 2);
    let table = Listed(vec![(target, ActorPath::new("aether.test.bare_responder"))]);
    let (mut asked, mut keeping, mut instances) = (Asked::new(), Keeping::default(), Instances::default());
    let keeps = keeping.keeps();
    let source = seated(2, 1);
    let turning = Turning::new(
        ME,
        &ROOT,
        &Above::CHASSIS,
        &table,
        &(),
        &mut asked,
        &mut instances,
        keeps,
        0,
        source,
        CHAIN,
        Tie::TELL,
        Due::Never,
    );
    let mut turn =
        turning.declaring::<InfallibleActor, Anyone>(Declared::of::<InfallibleActor>(), ErasedActorRef::new(source));
    assert!(turn.to(ActorRef::<BareResponder>::new(target)).ask_bare(&BarePing).is_ok());
    assert!(turn.to(ActorRef::<BareResponder>::new(target)).ask_bare(&BareFire).is_ok());

    let asks: Vec<_> = asked.asks_mut().iter().map(|(_, awaited)| awaited.asking().clone()).collect();
    assert_eq!(asks.len(), 2);
    let ping_asking = &asks[0];
    let fire_asking = &asks[1];
    assert_eq!(ping_asking.answer, KindId::of::<BarePong>());
    assert_eq!(fire_asking.answer, KindId::of::<BareDone>());
    assert_eq!(ping_asking.context.read::<NoContext>(64), Ok(NoContext));
    assert_eq!(fire_asking.context.read::<NoContext>(64), Ok(NoContext));

    let mut actor = InfallibleActor { ticks: 0, last_pong: 0, ended_seen: 0, others_seen: 0 };
    let chain = Chain { root: MailId { sender: target.id, count: 1 }, depth: 1 };
    let run_item = |actor: &mut InfallibleActor, item: Item<'_>| {
        let mut asked = Asked::new();
        let mut instances = Instances::default();
        let turning = Turning::new(
            ME,
            &ROOT,
            &Above::CHASSIS,
            &table,
            &(),
            &mut asked,
            &mut instances,
            Keeps::Claimed(Box::leak(Box::default())),
            0,
            target,
            CHAIN,
            Tie::TELL,
            Due::Never,
        );
        Runs::turn(actor, item, turning)
    };

    let ping_mail =
        Mail::new(KindId::of::<BarePing>(), &[], &PinSource::NOTHING, target, SenderType::ENGINE, chain, 64);
    assert_eq!(run_item(&mut actor, Item::Mail(ping_mail)), Ok(()));
    assert_eq!(actor.ticks, 1);

    actor.ticks = 99;
    let ping_early =
        Mail::new(KindId::of::<BarePing>(), &[], &PinSource::NOTHING, target, SenderType::ENGINE, chain, 64);
    assert_eq!(run_item(&mut actor, Item::Mail(ping_early)), Ok(()));
    assert_eq!(actor.ticks, 99);

    let tick_bytes = Written::of(&Tick { elapsed_nanos: 1, delta_nanos: 1 }).expect("tick bytes");
    let tick_mail =
        Mail::new(KindId::of::<Tick>(), tick_bytes.bytes(), &PinSource::NOTHING, target, SenderType::ENGINE, chain, 64);
    assert_eq!(run_item(&mut actor, Item::Mail(tick_mail)), Ok(()));
    assert_eq!(actor.ticks, 109);

    let pong_bytes = Written::of(&BarePong(7)).expect("pong bytes");
    let reply_mail = Mail::new(
        KindId::of::<BarePong>(),
        pong_bytes.bytes(),
        &PinSource::NOTHING,
        target,
        SenderType::ENGINE,
        chain,
        64,
    );
    assert_eq!(run_item(&mut actor, Item::Answer { mail: reply_mail, asking: ping_asking }), Ok(()));
    assert_eq!(actor.last_pong, 7);

    let done_mail =
        Mail::new(KindId::of::<BareDone>(), &[], &PinSource::NOTHING, target, SenderType::ENGINE, chain, 64);
    assert_eq!(run_item(&mut actor, Item::Answer { mail: done_mail, asking: fire_asking }), Ok(()));

    let ended = Ended::new(target, How::Closed);
    assert_eq!(run_item(&mut actor, Item::Ended(ended)), Ok(()));
    assert_eq!(actor.ended_seen, 1);

    let other_mail =
        Mail::new(KindId::of::<BareFire>(), &[], &PinSource::NOTHING, target, SenderType::ENGINE, chain, 64);
    assert_eq!(run_item(&mut actor, Item::Mail(other_mail)), Ok(()));
    assert_eq!(actor.others_seen, 1);
}

/// A blocking actor, which lists no interrupt, as none does.
#[derive(Plain)]
#[kind(name = "aether.test.miner")]
struct Miner;

#[actor(blocking, parent = Anywhere)]
impl Miner {
    fn begin(_: Poke) -> Result<Self, Fault> {
        Ok(Self)
    }
}

/// A sync parent of a blocking child and of a sync one.
#[derive(Plain)]
#[kind(name = "aether.test.foreman")]
struct Foreman;

#[actor(parent = Anywhere, spawns(Miner, Leaf))]
impl Foreman {
    fn begin(_: Poke) -> Result<Self, Fault> {
        Ok(Self)
    }
}

/// The turn of the actor `ME`, whose type declares `declared`, handling a tell from itself, as a host runs it.
#[cfg(feature = "std")]
fn hosting<'a>(table: &'a Listed, asked: &'a mut Asked, declared: &'a crate::DeclaredRef) -> Hosted<'a> {
    let instances = Box::leak(Box::default());
    let keeps = Keeps::Claimed(Box::leak(Box::default()));
    let turning = Turning::new(
        ME,
        &ROOT,
        &Above::CHASSIS,
        table,
        &(),
        asked,
        instances,
        keeps,
        0,
        ME,
        CHAIN,
        Tie::TELL,
        Due::Never,
    );

    turning.hosted(declared).0
}

/// Spawns a miner and a leaf, by `ME`, in `hosted`, whose type lists both.
#[cfg(feature = "std")]
fn crewed(hosted: &mut Hosted<'_>) -> (Seated, Seated) {
    let miner = hosted.spawn(ME, Code::Linked(Declared::of::<Miner>()), None, SeatNumber::new(1));
    let leaf = Code::Linked(Declared::of::<Leaf>());
    let leaf = hosted.spawn(ME, leaf, Some(KeyName::new("0")), SeatNumber::new(2));
    let (Ok(miner), Ok(leaf)) = (miner, leaf) else {
        panic!("a foreman declares miners and leaves");
    };

    (miner, leaf)
}

#[cfg(feature = "std")]
#[test]
fn a_hosted_interrupt_is_sent_only_as_a_tell_to_a_blocking_actor() {
    // Catches a guest's `turn.interrupt` refused as mail its child does not list, which ends the guest; and the leave
    // given it passed to other mail: an interrupt forged to a sync actor, live already or spawned in the turn, one that
    // asks a request, and mail of another kind the blocking child does not list (ADR-0072).
    let other = seated(9, 5);
    let table = Listed(vec![(other, ActorPath::new("aether.test.other"))]);
    let mut asked = Asked::new();
    let mut hosted = hosting(&table, &mut asked, Declared::of_ref::<Foreman>());
    let (miner, leaf) = crewed(&mut hosted);
    let interrupt = KindId::of::<Interrupt>();
    let asks = Request::Asks { answer: interrupt, context: Written::new(Vec::new(), Vec::new()), due: Due::Never };

    assert_eq!(hosted.send(ME, miner, interrupt, &[], Request::Not, &[]), Ok(()), "a blocking child is interrupted");
    assert_eq!(hosted.send(ME, leaf, interrupt, &[], Request::Not, &[]), Err(FalseSend), "a sync child is not");
    assert_eq!(hosted.send(ME, other, interrupt, &[], Request::Not, &[]), Err(FalseSend), "nor a live sync actor");
    assert_eq!(hosted.send(ME, miner, interrupt, &[], asks, &[]), Err(FalseSend), "an interrupt asks nothing");
    assert_eq!(
        hosted.send(ME, miner, KindId::of::<Poke>(), &[], Request::Not, &[]),
        Err(FalseSend),
        "a miner lists no poke"
    );

    let sent: Vec<(Seated, KindId)> =
        asked.into_parts().0.mailed.iter().map(|mailed| (mailed.to, mailed.kind)).collect();
    assert_eq!(sent, [(miner, interrupt)], "what is refused is not sent");
}

#[cfg(feature = "std")]
#[test]
fn a_hosted_interrupt_is_sent_only_from_a_sync_actors_own_turn() {
    // Catches a guest let interrupt where no native code can, as `interrupt` is a sync turn's alone: from a `begin`,
    // its own or a child's, and from a blocking actor's turn (ADR-0072).
    let table = Listed::default();
    let interrupt = KindId::of::<Interrupt>();

    let mut asked = Asked::new();
    let mut keeping = Keeping::default();
    let foreman = Declared::of_ref::<Foreman>();
    let mut begin = Hosted::beginning(ME, &ROOT, &Above::CHASSIS, &table, &mut asked, foreman, &mut keeping);
    let (miner, _) = crewed(&mut begin);
    let by_begin = begin.send(ME, miner, interrupt, &[], Request::Not, &[]);

    let mut asked = Asked::new();
    let mut turn = hosting(&table, &mut asked, foreman);
    let (miner, leaf) = crewed(&mut turn);
    let by_child = turn.send(leaf, miner, interrupt, &[], Request::Not, &[]);

    let mut asked = Asked::new();
    let mut blocking = hosting(&table, &mut asked, Declared::of_ref::<Miner>());
    let by_blocking = blocking.send(ME, ME, interrupt, &[], Request::Not, &[]);

    assert_eq!(by_begin, Err(FalseSend), "a begin interrupts nothing");
    assert_eq!(by_child, Err(FalseSend), "nor does a child's begin");
    assert_eq!(by_blocking, Err(FalseSend), "nor does a blocking turn");
}

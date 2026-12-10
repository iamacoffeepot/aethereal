//! Resources a blocking actor keeps, takes, and gives, as a sync actor does: what its `begin` took is its own in every
//! turn and its closing turn, what comes with its mail is its turn's to take, and what it gives goes with the mail that
//! carries it once the turn lands, each dropped as its log records when nothing takes it (ADR-0010, ADR-0072).

use super::super::MOST_BLOCKING_INBOX;
use crate::Engine;
use crate::harness::{Bench, Harness, Steps, Unheard};
use aethereal_actor::{
    ActorRef, Answered, Beginning, BlockingTurn, Ending, Entry, Fault, Given, Handle, Resource, Turn, Unanswered, actor,
};
use aethereal_data::{Bound, Plain};
use std::any;
use std::num::NonZeroUsize;

/// A resource: a value that is not data, told apart by its light.
struct Lamp {
    light: u64,
}

impl Resource for Lamp {}

/// What the log records a dropped lamp as.
fn lamp() -> &'static str {
    any::type_name::<Lamp>()
}

/// What a holder is made from: the lamps its `begin` takes.
#[derive(Bound)]
#[kind(name = "aether.test.blocking_resources.holder_config")]
struct HolderConfig {
    lamps: Vec<Given<Lamp>>,
}

/// Asks a holder for the light of each lamp it keeps.
#[derive(Plain)]
#[kind(name = "aether.test.blocking_resources.shine")]
struct Shine;

/// The light of each lamp a holder keeps, in the order it came to keep them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.blocking_resources.shone")]
struct Shone {
    lights: Vec<u64>,
}

/// Hands a holder lamps, which it takes or leaves as `takes` says.
#[derive(Bound)]
#[kind(name = "aether.test.blocking_resources.stash")]
struct Stash {
    lamps: Vec<Given<Lamp>>,
    takes: Takes,
}

/// Whether a holder takes the lamps it is handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Takes {
    Every,
    None,
}

/// How many lamps a holder keeps, once it has handled a stash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.blocking_resources.stashed")]
struct Stashed {
    holds: u64,
}

/// Asks a holder to make a lamp of light `light`, keep it, and give it back with its answer, then do what `then`
/// says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.blocking_resources.make")]
struct Make {
    light: u64,
    then: Then,
}

/// What a holder does once it has given the lamp it made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Then {
    /// Answers with it.
    Answers,
    /// Fails with [`Failed`].
    Fails,
    /// Its code panics.
    Panics,
}

/// The reason a holder fails with.
#[derive(Plain)]
#[kind(name = "aether.test.blocking_resources.failed")]
struct Failed;

/// A lamp a holder made, given back with its answer.
#[derive(Bound)]
#[kind(name = "aether.test.blocking_resources.made")]
struct Made {
    lamp: Given<Lamp>,
}

/// Tells a holder to close.
#[derive(Plain)]
#[kind(name = "aether.test.blocking_resources.close")]
struct Close;

/// The light of each lamp a holder still kept in its closing turn, told to its parent.
#[derive(Plain)]
#[kind(name = "aether.test.blocking_resources.last")]
struct Last {
    lights: Vec<u64>,
}

/// A blocking actor that keeps lamps, each turn apart from the steps.
#[derive(Bound)]
#[kind(name = "aether.test.blocking_resources.holder")]
struct Holder {
    lamps: Vec<Handle<Lamp>>,
}

#[actor(blocking, key = u64, parent = Keeper)]
impl Holder {
    fn begin(config: HolderConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let lamps = config.lamps.into_iter().map(|given| turn.take(given)).collect::<Result<_, _>>()?;

        Ok(Self { lamps })
    }

    #[request]
    fn shine(&mut self, _: Shine, turn: &mut BlockingTurn<'_, Self>) -> Result<Shone, Fault> {
        let lights = self.lamps.iter().map(|handle| turn.resource(handle).map(|lamp| lamp.light));

        Ok(Shone { lights: lights.collect::<Result<_, _>>()? })
    }

    #[request]
    fn stash(&mut self, stash: Stash, turn: &mut BlockingTurn<'_, Self>) -> Result<Stashed, Fault> {
        if stash.takes == Takes::Every {
            for given in stash.lamps {
                self.lamps.push(turn.take(given)?);
            }
        }
        let holds = u64::try_from(self.lamps.len()).unwrap_or(u64::MAX);

        Ok(Stashed { holds })
    }

    #[request]
    fn make(&mut self, make: Make, turn: &mut BlockingTurn<'_, Self>) -> Result<Made, Fault> {
        let kept = turn.keep(Lamp { light: make.light })?;
        let lamp = turn.give(kept)?;
        match make.then {
            Then::Answers => {}
            Then::Fails => return Err(Fault::new(&Failed)?),
            Then::Panics => panic!("a blocking turn that panics after it gave"),
        }

        Ok(Made { lamp })
    }

    #[tell]
    fn close(&mut self, _: Close, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    fn end(self, turn: &mut Ending<'_, Self>) -> Result<(), Fault> {
        let mut lights = Vec::new();
        for mut handle in self.lamps {
            lights.push(turn.open(&mut handle)?.light);
        }
        let parent = turn.parent();
        turn.to(parent).send(&Last { lights })?;

        Ok(())
    }
}

/// What a test tells the keeper to do with its holder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.blocking_resources.order")]
enum Order {
    /// Ask it for the light of each lamp it keeps.
    Shine,
    /// Make a lamp of each of these lights, and hand them to it, all in one piece of mail, for it to take or leave.
    Stash { first: u64, count: u64, takes: Takes },
    /// Hand it this many pieces of mail at once, each with a lamp it takes, the light of each counting on from
    /// `first`.
    Flood { first: u64, count: u64 },
    /// Ask it to make a lamp and give it back, to take or leave as `takes` says.
    Make { make: Make, takes: Takes },
    /// Close it.
    Close,
}

/// What became of what the keeper asked its holder, as it keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Did {
    /// It shone with these lights.
    Shone(Vec<u64>),
    /// It held this many lamps once it handled a stash.
    Stashed(u64),
    /// It gave back a lamp of this light, which the keeper took.
    Got(u64),
    /// It gave back a lamp, which the keeper left.
    Left,
    /// It closed still keeping lamps of these lights.
    Last(Vec<u64>),
    /// What it was asked went unanswered.
    Unanswered(Unanswered),
}

/// What the keeper keeps for an ask of its holder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.blocking_resources.asking")]
struct Asking;

/// What the keeper keeps for an ask that its holder make a lamp: whether it takes what comes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.blocking_resources.making")]
struct Making {
    takes: Takes,
}

/// What the keeper is made from: the light of the lamp it makes and gives its holder as it begins.
#[derive(Plain)]
#[kind(name = "aether.test.blocking_resources.keeper_config")]
struct KeeperConfig {
    light: u64,
}

/// The root of these tests: the parent of one holder, which it hands lamps to, asks, and takes lamps from.
#[derive(Bound)]
#[kind(name = "aether.test.blocking_resources.keeper")]
struct Keeper {
    holder: ActorRef<Holder>,
    /// The lamps its holder gave it.
    lamps: Vec<Handle<Lamp>>,
    did: Vec<Did>,
}

#[actor(spawns(Holder))]
impl Keeper {
    fn begin(config: KeeperConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let kept = turn.keep(Lamp { light: config.light })?;
        let lamps = vec![turn.give(kept)?];
        let Ok(holder) = turn.spawn(&0, HolderConfig { lamps }) else {
            return Err(Fault::new(&Failed)?);
        };

        Ok(Self { holder, lamps: Vec::new(), did: Vec::new() })
    }

    #[tell]
    fn order(&mut self, order: Order, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match order {
            Order::Shine => {
                turn.to(self.holder).ask(&Shine, &Asking)?;
            }
            Order::Stash { first, count, takes } => {
                let lamps = (first..first + count).map(|light| made(turn, light)).collect::<Result<_, _>>()?;
                turn.to(self.holder).ask(&Stash { lamps, takes }, &Asking)?;
            }
            Order::Flood { first, count } => {
                for light in first..first + count {
                    let lamps = vec![made(turn, light)?];
                    turn.to(self.holder).ask(&Stash { lamps, takes: Takes::Every }, &Asking)?;
                }
            }
            Order::Make { make, takes } => {
                turn.to(self.holder).ask(&make, &Making { takes })?;
            }
            Order::Close => {
                turn.to(self.holder).send(&Close)?;
            }
        }

        Ok(())
    }

    #[answer]
    fn shone(&mut self, (answered, Asking): (Answered<Shone>, Asking)) -> Result<(), Fault> {
        let did = match answered {
            Answered::Yes(shone) => Did::Shone(shone.lights),
            Answered::No(why) => Did::Unanswered(why),
        };
        self.did.push(did);

        Ok(())
    }

    #[answer]
    fn stashed(&mut self, (answered, Asking): (Answered<Stashed>, Asking)) -> Result<(), Fault> {
        let did = match answered {
            Answered::Yes(stashed) => Did::Stashed(stashed.holds),
            Answered::No(why) => Did::Unanswered(why),
        };
        self.did.push(did);

        Ok(())
    }

    #[answer]
    fn made(
        &mut self,
        (answered, Making { takes }): (Answered<Made>, Making),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let did = match answered {
            Answered::Yes(_) if takes == Takes::None => Did::Left,
            Answered::Yes(made) => {
                let mut handle = turn.take(made.lamp)?;
                let light = turn.open(&mut handle)?.light;
                self.lamps.push(handle);
                Did::Got(light)
            }
            Answered::No(why) => Did::Unanswered(why),
        };
        self.did.push(did);

        Ok(())
    }

    #[tell]
    fn last(&mut self, last: Last) -> Result<(), Fault> {
        self.did.push(Did::Last(last.lights));

        Ok(())
    }
}

/// A lamp of light `light`, made and given in `turn`, to hand on in mail.
fn made(turn: &mut Turn<'_, Keeper>, light: u64) -> Result<Given<Lamp>, Fault> {
    let kept = turn.keep(Lamp { light })?;

    turn.give(kept)
}

/// Each engine the tests run in: how many parts, and how many fused hops each part runs at most in a step.
const ENGINES: [(usize, usize); 2] = [(1, 64), (4, 0)];

/// A harness holding a keeper and its holder, and the two.
type Keeping = (Harness<Bench>, ActorRef<Keeper>, ActorRef<Holder>);

/// A harness over an engine in `parts` parts running at most `hops` fused hops each, holding a keeper whose holder's
/// `begin` took a lamp of light `3`: the keeper, and its holder.
fn keeping((parts, hops): (usize, usize)) -> Result<Keeping, Unheard> {
    let Some(parts) = NonZeroUsize::new(parts) else {
        panic!("an engine has parts");
    };
    // Read limits room for the lights of every lamp a flood hands it.
    let mut harness = Harness::bare(Engine::new(parts, 1 << 16, 1 << 20, 1 << 20, hops).ready())?;
    harness.add_root::<Keeper>(&(), KeeperConfig { light: 3 })?;
    harness.settle();
    let keeper = harness.root::<Keeper>();
    let holder = harness.state(keeper)?.holder;

    Ok((harness, keeper, holder))
}

/// Tells `keeper` `order`, and runs every turn it leads to, blocking ones among them, to its end.
fn order(harness: &mut Harness<Bench>, keeper: ActorRef<Keeper>, order: Order) -> Result<(), Unheard> {
    harness.tell(keeper, &order)?;
    harness.settle_blocking();

    Ok(())
}

/// What `keeper` did, in order.
fn did(harness: &mut Harness<Bench>, keeper: ActorRef<Keeper>) -> Result<Vec<Did>, Unheard> {
    Ok(harness.state(keeper)?.did.clone())
}

/// The names of the resources the log of `actor` records as dropped.
fn dropped<T>(harness: &mut Harness<Bench>, actor: ActorRef<T>) -> Vec<String> {
    harness
        .host()
        .engine()
        .log(actor.seated())
        .filter_map(|entry| match entry {
            Entry::Dropped(name) => Some(String::from(name.as_ref())),
            _ => None,
        })
        .collect()
}

#[test]
fn a_blocking_actor_opens_what_its_begin_took_in_its_turns_and_its_closing_turn() -> Result<(), Unheard> {
    // Catches what a blocking actor's `begin` took left in its seat, where its turns apart and its closing turn never
    // reach it, and its own resources not counted while it is home.
    for engine in ENGINES {
        let (mut harness, keeper, holder) = keeping(engine)?;
        let held = harness.resources(holder);
        order(&mut harness, keeper, Order::Shine)?;
        order(&mut harness, keeper, Order::Close)?;

        let did = did(&mut harness, keeper)?;

        assert_eq!(held, 1, "{engine:?}: it keeps the lamp its `begin` took");
        assert_eq!(did, [Did::Shone(vec![3]), Did::Last(vec![3])], "{engine:?}");
    }

    Ok(())
}

#[test]
fn a_blocking_turn_takes_what_came_with_its_mail_and_what_it_leaves_is_dropped_as_its_log_records()
-> Result<(), Unheard> {
    // Catches what came with an item left at the seat, where the turn apart cannot take it, carried to a turn of
    // another item, and what the turn left kept for good, or dropped with no record in the actor's log.
    for engine in ENGINES {
        let (mut harness, keeper, holder) = keeping(engine)?;
        order(&mut harness, keeper, Order::Stash { first: 7, count: 2, takes: Takes::Every })?;
        order(&mut harness, keeper, Order::Stash { first: 9, count: 1, takes: Takes::None })?;
        order(&mut harness, keeper, Order::Shine)?;
        let held = harness.resources(holder);

        let did = did(&mut harness, keeper)?;

        let expected = [Did::Stashed(3), Did::Stashed(3), Did::Shone(vec![3, 7, 8])];
        assert_eq!(did, expected, "{engine:?}: it took what came with its first stash, and left the second's");
        assert_eq!(held, 3, "{engine:?}: what it left is not kept");
        assert_eq!(dropped(&mut harness, holder), [lamp()], "{engine:?}: what it left is dropped as its log records");
    }

    Ok(())
}

#[test]
fn what_a_blocking_turn_keeps_and_gives_goes_with_its_answer() -> Result<(), Unheard> {
    // Catches a resource a blocking turn gave left behind as the turn lands, or carried under the count its mail had
    // apart rather than the one it was folded under, so the turn of its answer that leaves it does not drop it.
    let made = |light, takes| Order::Make { make: Make { light, then: Then::Answers }, takes };
    for engine in ENGINES {
        let (mut harness, keeper, holder) = keeping(engine)?;
        order(&mut harness, keeper, made(5, Takes::Every))?;
        order(&mut harness, keeper, made(6, Takes::None))?;
        order(&mut harness, keeper, made(7, Takes::Every))?;

        let did = did(&mut harness, keeper)?;

        assert_eq!(did, [Did::Got(5), Did::Left, Did::Got(7)], "{engine:?}");
        assert_eq!(harness.resources(keeper), 2, "{engine:?}: the keeper keeps what it took, and nothing it left");
        assert_eq!(dropped(&mut harness, keeper), [lamp()], "{engine:?}: what it left is dropped as its log records");
        assert!(dropped(&mut harness, holder).is_empty(), "{engine:?}: the holder dropped nothing");
    }

    Ok(())
}

#[test]
fn what_a_blocking_turn_gave_before_it_failed_or_panicked_is_dropped_as_its_log_records() -> Result<(), Unheard> {
    // Catches a resource a failed or panicked blocking turn gave sent on with its mail, as a turn that failed sends
    // nothing, or dropped with no record in the actor's log; and the closing turn of an actor whose turn failed, whose
    // state is whole, not reaching what it keeps.
    let ended = Did::Unanswered(Unanswered::Ended);
    for engine in ENGINES {
        // A panic may have torn the state, so its closing turn runs none of its code.
        for (then, expected) in
            [(Then::Fails, vec![Did::Last(vec![3]), ended.clone()]), (Then::Panics, vec![ended.clone()])]
        {
            let (mut harness, keeper, holder) = keeping(engine)?;
            order(&mut harness, keeper, Order::Make { make: Make { light: 5, then }, takes: Takes::Every })?;

            let did = did(&mut harness, keeper)?;

            assert_eq!(did, expected, "{engine:?} {then:?}: the holder ended");
            assert_eq!(harness.resources(keeper), 0, "{engine:?} {then:?}: nothing reached the keeper");
            assert_eq!(dropped(&mut harness, holder), [lamp()], "{engine:?} {then:?}: its log records the drop");
        }
    }

    Ok(())
}

#[test]
fn an_item_past_a_full_inbox_drops_what_came_with_it_as_its_log_records() -> Result<(), Unheard> {
    // Catches what came with an item the full inbox dropped kept at the seat for good, or carried to the turn of
    // another item, and what came with the items queued behind a turn lost before their turns.
    let inbox = u64::try_from(MOST_BLOCKING_INBOX).unwrap_or(u64::MAX);
    for engine in ENGINES {
        let (mut harness, keeper, holder) = keeping(engine)?;
        order(&mut harness, keeper, Order::Flood { first: 100, count: inbox + 2 })?;
        order(&mut harness, keeper, Order::Shine)?;

        let did = did(&mut harness, keeper)?;

        let (stashed, rest) = did.split_at(MOST_BLOCKING_INBOX + 2);
        let taken = stashed.iter().filter(|did| matches!(did, Did::Stashed(_))).count();
        let unreplied = stashed.iter().filter(|did| **did == Did::Unanswered(Unanswered::Unreplied)).count();
        let mut lights = vec![3];
        lights.extend(100..=100 + inbox);
        assert_eq!(taken, MOST_BLOCKING_INBOX + 1, "{engine:?}: the turn away and the inbox's took theirs");
        assert_eq!(unreplied, 1, "{engine:?}: the one past the inbox was answered unreplied");
        assert_eq!(rest, [Did::Shone(lights)], "{engine:?}: each lamp taken is its own item's, in order");
        assert_eq!(dropped(&mut harness, holder), [lamp()], "{engine:?}: the dropped item's lamp is in its log");
        assert_eq!(harness.resources(holder), MOST_BLOCKING_INBOX + 2, "{engine:?}");
    }

    Ok(())
}

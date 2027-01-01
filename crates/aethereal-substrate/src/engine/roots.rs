//! Adding root actors, handing resources before a root begins, and exposing root heads and upgrades.

use super::ask::Waiting;
use super::birth::{self};
use super::gift::{self, Arrival};
use super::lifecycle::{self, LIFECYCLE};
use super::route::senders;
use super::run::keep_lines;
use super::since::{Sees, Since};
use super::{Engine, Publishing, ROOTS, SecondPublisher, parity};
use crate::heads::{HEADS, Head};
use crate::id::root_id;
use crate::{Context, lives, log, stream};
use aethereal_actor::Actor;
use aethereal_actor::{
    Above, ActorName, ActorRef, ActorsWriter, Asked, Beginning, Birth, Buffers, Bytes, Carried, Code, Declared, Effect,
    Gift, Given, Giver, Instances, Keeping, NoDefers, Publisher, Refused, Resource, Root, Runs, Seated, Standings,
    Stood, Table, What,
};
use aethereal_data::{ActorId, ActorPath, Encode, KindName, PathSegment, Writer};
use std::mem;
use std::sync::Arc;

impl Engine {
    /// Makes a root of type `A` under `key`, for the chassis, and answers with its id (ADR-0008). It builds only for
    /// a type that stands at the top (ADR-0022).
    ///
    /// The root's `begin` runs here, and what it asked for is applied before this returns, as a step's effects
    /// are. A root is made between steps.
    ///
    /// # Errors
    ///
    /// Refused when the key is taken, `A` subscribes to a stage the lifecycle does not run, or `begin` fails.
    ///
    /// # Panics
    ///
    /// Panics when an actor is made under an id the table already holds for another path (ADR-0008).
    pub fn add_root<A: Root + Actor>(&mut self, key: &A::Key, config: A::Config) -> Result<ActorId, Refused> {
        Ok(self.begin_root::<A>(key, config)?.id())
    }

    /// Makes a root of type `A` under `key`, as [`Self::add_root`] does, and answers with its reference: what a
    /// bootstrap hands over (ADR-0029).
    pub(crate) fn begin_root<A: Root + Actor>(
        &mut self,
        key: &A::Key,
        config: A::Config,
    ) -> Result<ActorRef<A>, Refused> {
        let segment = PathSegment::new(A::NAME, key);
        let RootConfig { gifts, .. } = self.take_root_config(&config)?;

        let declared = Declared::of::<A>();
        let made = self.add_root_made(
            &segment,
            Code::Linked(declared),
            gifts,
            |me, path, table, asked, instances, keeping| {
                let mut beginning = Beginning::new(me, path, table, asked, instances, keeping.keeps());
                let root = A::begin(config, &mut beginning).map_err(Refused::Began)?;

                Ok(Box::new(root))
            },
        )?;

        Ok(ActorRef::found(made))
    }

    /// Keeps `value`, a resource the chassis made, and answers with what names it, to put in the config of the root
    /// it is for (ADR-0010). The engine holds it until [`Self::add_root`] is given that config, which hands it to the
    /// root's `begin` to take: what the `begin` does not take is dropped, and recorded in the root's log.
    pub fn hand<R: Resource>(&mut self, value: R) -> Given<R> {
        let ticket = self.ticket();
        let (gift, given) = Gift::handed(ticket, value);
        self.handed.push(gift);

        given
    }

    /// Makes the engine's one publisher and hands it in, for the config of the root that is to say which blob each kind
    /// is (ADR-0010, ADR-0054): the engine holds it until [`Self::add_root`] is given that config, as it holds what
    /// [`Self::hand`] hands in. The engine makes one in its life, so a program has one, and only its holder publishes.
    ///
    /// # Errors
    ///
    /// [`SecondPublisher`] once the engine has handed its publisher out.
    pub fn publisher(&mut self) -> Result<Given<Publisher>, SecondPublisher> {
        let is_handed = matches!(self.publishing, Publishing::Handed);
        if is_handed {
            return Err(SecondPublisher);
        }
        let ticket = self.ticket();
        let (gift, given) = Publisher::handed(ticket);
        self.handed.push(gift);
        self.publishing = Publishing::Handed;

        Ok(given)
    }

    /// The head of the kind `kind`, as of the last step: the blob last published for it, and that publish's number
    /// (ADR-0054). Nothing when no code has been published for it.
    #[must_use]
    pub fn head(&self, kind: &KindName) -> Option<&Head> {
        self.heads.shard(HEADS).head(kind)
    }

    /// Each kind's head with what its publish has moved, and each publish's group that waits or is parked, by the live
    /// guest it waits on or that parked it, as of the last step, read between steps as a turn reads them (ADR-0054).
    #[must_use]
    pub fn moves(&self) -> Standings {
        let name = |id| self.table.name(id).filter(|_| self.table.is_live(id)).map(ActorName::Path);

        self.heads.shard(HEADS).standings(name)
    }

    /// A ticket for a resource the chassis hands in: from the writer of what is sent between steps, which no other
    /// resource has had.
    pub(in crate::engine) fn ticket(&mut self) -> u64 {
        let mut puts = self.puts(ROOTS, 0);
        let ticket = puts.ticket();
        self.puts[ROOTS] = puts;

        ticket
    }

    /// Takes out the resources the chassis handed in that `config` holds, for the root it is the config of.
    /// Encodes a root's `config` at [`Actors`](aethereal_actor::Actors) and takes every resource ticket encoded out of
    /// `self.handed` before returning any encode error, so a refused root never leaves handed gifts (such as an open
    /// `Source`) behind.
    fn take_root_config<C: Encode<aethereal_actor::Actors>>(&mut self, config: &C) -> Result<RootConfig, Refused> {
        let mut held = Vec::new();
        let mut carried = Vec::new();
        let mut out = Writer::<aethereal_actor::Actors>::new(ActorsWriter::carrying(&mut held, &mut carried));
        let encoded = config.encode(&mut out);
        let bytes = out.into_bytes();
        let gifts = self.take_handed(&carried);
        encoded.map_err(|_| Refused::NotMade)?;

        Ok(RootConfig { bytes, held, carried, gifts })
    }

    /// Takes out the resources the chassis handed in that `tickets` name.
    pub(in crate::engine) fn take_handed(&mut self, tickets: &[u64]) -> Vec<Gift> {
        let (gifts, rest) = mem::take(&mut self.handed).into_iter().partition(|gift| tickets.contains(&gift.ticket()));
        self.handed = rest;

        gifts
    }

    /// Makes a root of type `C` under `key` whose code is the blob `code` pins, for the chassis, and answers with its
    /// id (ADR-0009, ADR-0015): [`Self::add_root`] for a root a guest runs. Its `begin` runs in the instance of the
    /// blob of the part it is seated in.
    ///
    /// # Errors
    ///
    /// Refused when the key is taken, the blob makes no actor of `C`'s type, `C` subscribes to a stage the lifecycle
    /// does not run, or `begin` fails.
    ///
    /// # Panics
    ///
    /// Panics when an actor is made under an id the table already holds for another path (ADR-0008).
    pub fn add_root_from<C: Root + Actor>(
        &mut self,
        code: &Bytes,
        key: &C::Key,
        config: &C::Config,
    ) -> Result<ActorId, Refused> {
        Ok(self.begin_root_from::<C>(code, key, config)?.id())
    }

    /// Makes a root of type `C` under `key` whose code is the blob `code` pins, as [`Self::add_root_from`] does, and
    /// answers with its reference: what a bootstrap hands over (ADR-0029).
    pub(crate) fn begin_root_from<C: Root + Actor>(
        &mut self,
        code: &Bytes,
        key: &C::Key,
        config: &C::Config,
    ) -> Result<ActorRef<C>, Refused> {
        let segment = PathSegment::new(C::NAME, key);
        let RootConfig { bytes, held, carried, gifts } = self.take_root_config(config)?;
        let made = self.guests.made(code.id(), Declared::of::<C>()).ok_or(Refused::NotMade)?;
        let guests = Arc::clone(&self.guests);

        let made = self.add_root_made(
            &segment,
            Code::Blob(made.clone()),
            gifts,
            |me, path, table, asked, instances, keeping| {
                let (above, refers, carried) = (&Above::CHASSIS, &held, &carried);
                let defers = &mut NoDefers;
                let birth = Birth { me, path, above, table, asked, instances, refers, keeping, carried, defers };

                guests.begin(code, &made, &bytes, birth)
            },
        )?;

        Ok(ActorRef::found(made))
    }

    /// Makes a root at `segment`, from `from`, which `begin` makes as it is seated as `me`, at its path, reading the
    /// table, adding to what is asked, lent its part's instances, and keeping what it keeps. Its config holds `gifts`,
    /// the resources the chassis handed in for it, which are dropped when it is refused. Answers where it is seated.
    pub(in crate::engine) fn add_root_made(
        &mut self,
        segment: &PathSegment,
        from: Code,
        gifts: Vec<Gift>,
        begin: impl FnOnce(
            Seated,
            &ActorPath,
            &dyn Table,
            &mut Asked,
            &mut Instances,
            &mut Keeping,
        ) -> Result<Box<dyn Runs>, Refused>,
    ) -> Result<Seated, Refused> {
        let id = root_id(segment);
        let path = ActorPath::from_root(segment);
        // The lifecycle's name is the engine's: its stages' chains begin at its id (ADR-0020).
        let is_lifecycle = segment.kind() == &LIFECYCLE;
        let is_taken = self.table.holds_root(id) || is_lifecycle;
        if is_taken {
            return Err(Refused::KeyTaken);
        }
        self.staged(from.declared())?;
        let check = |path: &ActorPath, key, relying: &[aethereal_actor::Relying], replaceable: bool| {
            if replaceable {
                self.table.holds_protocol_binding(path, key, relying)
            } else {
                self.table.holds_protocol(path, key, relying)
            }
        };
        if let Some((segment, why)) = from.declared().missing(check) {
            return Err(match why {
                aethereal_actor::Unreached::Missing => Refused::Missing(segment.name.clone()),
                aethereal_actor::Unreached::Incompatible => Refused::Incompatible(segment.name.clone()),
            });
        }

        // Mail sent between steps is read in the next step, with the mail the last step's turns sent. The root sits in
        // the part with fewest actors, and the children its `begin` stands up beside it while the part has room, then
        // in whichever part has numbered fewest new seats.
        let parity = parity(self.step);
        let home = self.emptiest();
        let mut seats = self.lend_seats(home);
        let me = Seated { id, seat: seats.own() };
        let blob_room = self.blobs.room();
        let mut asked =
            Asked::writing(self.arena(parity, ROOTS, 0), seats, self.puts(ROOTS, blob_room), self.most_kept_bytes);
        asked.buffers_mut().gifts = gifts;
        let table = Since {
            table: &self.table,
            fusing: None,
            sees: Sees::Step,
            blobs: &self.blobs,
            now: self.now,
            wall_time: self.wall_time,
            cycle: self.staging.cycle(),
            log: &self.log,
            stats: &self.stats,
            flight: &self.flight,
            heads: &self.heads,
        };
        let mut keeping = Keeping::default();
        // The root begins in the part it is seated in, lent that part's instances.
        let made = begin(me, &path, &table, &mut asked, &mut self.instances[home], &mut keeping);
        self.stats.measure(home, &self.instances[home]);
        let mut expiring = Vec::new();
        let stood = birth::waiting(asked.take_stood(), &mut asked, &mut expiring);
        let waiting = Waiting::of_begin(me, asked.take_asks_by(me), &mut expiring);
        let advanced_generations: Vec<_> = asked.advanced_generations().collect();
        let (mut buffers, _, arena, mut seats, mut puts) = asked.into_parts();
        self.arenas[parity][ROOTS] = arena;
        // A root is made between steps, when nothing reads the store, so what its `begin` put is taken in at once.
        self.blobs.take_in(&mut puts);
        self.puts[ROOTS] = puts;
        // A root's `begin` sends on `Boot`, which `Start` waits for (ADR-0012, ADR-0020).
        let context = Context { root: lifecycle::boot(), depth: 1 };
        let root = match made {
            Ok(root) => root,
            Err(refused) => {
                seats.give_back(me.seat);
                for (child, _) in stood {
                    seats.give_back(child.seated().seat);
                }
                self.take_back_lent(home, seats);
                // A `begin` that fails asks for nothing, as a failed turn does, but for the endings its host reported
                // of other actors, which are folded as a root's effects are; its lines are dropped (ADR-0009). What
                // it was given and gave is dropped with it, since it was never live (ADR-0010).
                keep_lines(&mut buffers, me);
                buffers.lines.clear();
                buffers.gifts.clear();
                self.fold_began(buffers, Vec::new(), context, parity, me);

                return Err(refused);
            }
        };
        self.take_back_lent(home, seats);
        let root_declared = from.declared_ref();
        let made = match segment.key() {
            None => What::Root { from },
            Some(key) => What::RootInstanced { from, key: key.clone() },
        };
        buffers.effects.insert(0, Effect::new(me, made));
        let ended = |actor: ActorId| !self.table.is_live(actor);
        let resolve = |target_path: &ActorPath, key, replaceable: bool| {
            let seated = if replaceable {
                Table::found_binding(&self.table, target_path, key)?
            } else {
                Table::found(&self.table, target_path, key)?
            };
            let target_declared = Table::declared(&self.table, seated.id)?;

            Some((seated.id, target_declared))
        };
        keeping.held_mut().rely_depends(me, &root_declared, resolve, &ended, &mut buffers.effects);

        for (slot_id, next_gen) in advanced_generations {
            self.table.advance_generation(slot_id, next_gen);
        }
        self.table.made_root(id);
        self.seat(me, path, Above::Chassis, root, keeping, waiting);
        self.fold_began(buffers, stood, context, parity, me);
        self.deadlines.keep(&mut expiring);
        self.arm();

        Ok(me)
    }

    /// Folds what the `begin` of the root `root` asked for, in `context`, between steps: its lines, its effects with
    /// the children it stood up, its mail, and the resources it gave, into every view, and marks every part waiting
    /// for what they hand on.
    pub(in crate::engine) fn fold_began(
        &mut self,
        buffers: Buffers,
        stood: Vec<(Stood, Waiting)>,
        context: Context,
        parity: usize,
        root: Seated,
    ) {
        // A `begin` cancels nothing: it has run no job before it.
        let Buffers { mailed, lines, effects, gifts, jobs, cancelled: _ } = buffers;
        let written = &self.arenas[parity];
        self.log.fold_records(lines.into_iter().map(log::line), written);
        self.fold_turn(&effects, stood, context);
        let written = &self.arenas[parity];
        let sent = senders(&mailed, &jobs).into_iter().map(|(actor, count)| lives::sent(actor, count));
        self.lives.fold_records(sent, written);
        self.watches.fold(&effects, &context, written);
        self.stages.fold(&effects, &context, written);
        self.heads.fold(&effects, &context, written);
        self.streams.fold_records(mailed.into_iter().map(|mailed| stream::entry(mailed, &context)), written);
        self.give_between(gifts, root);
        // Most `begin`s run no job.
        if !jobs.is_empty() {
            self.start_jobs(jobs.into_iter());
        }
        let mut forward = mem::take(&mut self.spare.forward);
        for shard in self.watches.shards_mut() {
            shard.settle(&mut forward);
        }
        self.hand_on(forward);
        for part in 0..self.seating.len() {
            self.expected[part] = self.expect(part);
        }
        self.waiting.extend(0..self.seating.len());
        // A `begin` that published moved a head between steps, and its group is looked at now.
        self.move_groups();
    }

    /// Hands each resource in `gifts`, given in the `begin` of the root `root`, to the actor its mail goes to, its
    /// children stood up among them, now: the engine holds every part between steps. What no mail carries, or whose
    /// receiver is not live, is dropped, and recorded in the log of whoever gave it, the root for the chassis.
    pub(in crate::engine) fn give_between(&mut self, gifts: Vec<Gift>, root: Seated) {
        let mut lost = Vec::new();
        for Gift { by, on, kept } in gifts {
            let giver = match by {
                Giver::Actor(giver) => giver,
                Giver::Chassis => root,
            };
            match on {
                Carried::To { to, mail } => {
                    let part = self.part(to.seat);
                    let mut bucket = vec![Arrival { to, by: giver, mail, kept }];
                    gift::arrive_all(&mut self.actors[part], &mut bucket, &mut lost);
                }
                Carried::Nowhere => lost.push((giver, kept.name())),
            }
        }
        self.log.fold_records(lost.into_iter().map(|(by, name)| log::dropped(by, name)), &[]);
    }
}

/// A root's encoded config and the resources taken out of `Engine::handed` for it.
struct RootConfig {
    bytes: Vec<u8>,
    held: Vec<(u32, Bytes)>,
    carried: Vec<u64>,
    gifts: Vec<Gift>,
}

//! The view of each kind's head: the blob last published for it, numbered by the engine, and the actors that moved
//! onto it; and each publish's group, the running guests behind the heads it moved, with what became of looking at it
//! between steps, and the guests stood up behind a head since (ADR-0009, ADR-0011, ADR-0054).

use crate::{Context, View};
use aethereal_actor::{
    ActorName, Arena, Behind, BlobType, Bytes, Code, Effect, HeadMoves, Standing, Standings, WaitsOn, What,
};
use aethereal_data::{ActorId, KindName};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

/// The view of each kind's head, folded from `Publish`, and of each publish's group, folded from what the engine
/// records as it looks at the group between steps (ADR-0054).
///
/// Every head is kept under one key, so the publishes of a step are folded
/// in one part, in the order they were asked: only the actor that holds the
/// engine's one publisher asks one, so the order is its own. A publish is of a
/// group of blobs, and moves the head of every kind their modules make under
/// its one number, which each of those heads takes. A head keeps a pin on its
/// blob, so the blob is kept while it is the head, and let go of once another
/// blob is published for the kind.
///
/// A publish's group is the running guests behind the heads that still carry
/// its number, so a guest behind a head a later publish moved again is in the
/// later publish's group. What became of each look at a group is kept under the
/// same key: the engine looks between steps, in the order of the publishes. A
/// guest stood up from a blob that is not its kind's head is behind it, and
/// joins the group of the publish that made the head, which is looked at again.
pub struct Heads;

/// One part of the view: every head and every group, in the part their key falls in, and none in the others.
#[derive(Default)]
pub struct Shard {
    /// The head of each kind code has been published for.
    heads: HashMap<KindName, Head>,
    /// How many publishes have been folded: the number of the last, none before the first.
    published: u64,
    /// The number of each publish whose group is looked at between steps: one that has neither moved nor been parked
    /// since it was published, or since a guest stood up behind one of its heads joined it.
    looking: BTreeSet<u64>,
    /// Each group that waits on a guest or is parked, by the number of its publish: the guest, and where the group
    /// stands. Kept until the group moves, or, parked, until one of its heads moves again.
    held: BTreeMap<u64, Held>,
}

/// A kind's head: the blob last published for it, that publish's number, and the actors that moved onto it
/// (ADR-0054).
#[derive(Debug)]
pub struct Head {
    blob: Bytes,
    number: u64,
    /// How many actors have moved onto it.
    moved: u64,
    /// The fields the old states of those that moved lacked.
    absent: BTreeSet<String>,
}

/// A group that has not moved: the guest of it that it waits on or that parked it, and why it has not.
struct Held {
    guest: ActorId,
    kind: KindName,
    why: Why,
}

/// Why a group has not moved.
enum Why {
    /// It waits on the guest, for what `on` says: it first waited, on any guest, after the step numbered `since`, and
    /// last after the one numbered `last`. Of those steps, `flushed` it waited on mail or an ask its guests sent one
    /// another, each step counted once however often the group was looked at in it, the one numbered `last` among
    /// them when `counted`.
    Waiting { on: WaitsOn, since: u64, last: u64, flushed: u64, counted: bool },
    /// It is parked, as the guest did not move, for `reason`.
    Parked { reason: String },
}

/// What the view keeps of a publish, or of a look at a publish's group.
pub enum Record {
    /// Each blob, with a pin of the view's own, published as the head of the kind it is paired with, every one under
    /// the publish numbered `number`: one group's.
    Published { heads: Vec<(KindName, Bytes)>, number: u64 },
    /// The group of the publish numbered `publish` was looked at between steps, and this became of it.
    Looked { publish: u64, became: Became },
    /// A guest was stood up from the blob, of the type, that this names.
    Stood(Arc<BlobType>),
}

/// What became of a look at a publish's group (ADR-0054).
pub enum Became {
    /// Every guest of it moved, each of the kind it names, its old state lacking the fields it names: none, when no
    /// guest is behind its heads any more.
    Moved(Vec<(KindName, Vec<String>)>),
    /// It waits on the guest `guest`, of the kind `kind`, for what `on` says, after the step numbered `step`: on mail or
    /// an ask one of its guests sent another when `within`, which counts the step toward the most a group waits so.
    Waiting { guest: ActorId, kind: KindName, on: WaitsOn, within: bool, step: u64 },
    /// It did not move, as the guest `guest`, of the kind `kind`, did not, for `reason`: it is parked.
    Parked { guest: ActorId, kind: KindName, reason: String },
}

/// The key every head is kept under.
pub const HEADS: u64 = 0;

impl Head {
    /// The blob last published for the kind.
    #[must_use]
    pub const fn blob(&self) -> &Bytes {
        &self.blob
    }

    /// The number of the publish that made it the head, from one, counted over every kind (ADR-0054).
    #[must_use]
    pub const fn number(&self) -> u64 {
        self.number
    }
}

/// The key and record of what became of the look at the group of the publish numbered `publish`.
#[must_use]
pub const fn looked(publish: u64, became: Became) -> (u64, Record) {
    (HEADS, Record::Looked { publish, became })
}

impl Shard {
    /// The head of the kind `kind`, as of the last fold: nothing when no code has been published for it.
    #[must_use]
    pub fn head(&self, kind: &KindName) -> Option<&Head> {
        self.heads.get(kind)
    }

    /// How many publishes have been folded: the number of the last, nought before the first.
    #[must_use]
    pub const fn published(&self) -> u64 {
        self.published
    }

    /// Whether a publish's group is to be looked at between steps.
    #[must_use]
    pub fn is_looking(&self) -> bool {
        !self.looking.is_empty()
    }

    /// The number of each publish whose group is to be looked at between steps, in order.
    pub fn looking(&self) -> impl Iterator<Item = u64> + '_ {
        self.looking.iter().copied()
    }

    /// How many steps the group of the publish numbered `publish` will have waited on mail or an ask its guests sent
    /// one another, that its new code would drop, once it waits on such after the step numbered `step` too: each step
    /// counted once, however often the group is looked at in it (ADR-0054).
    #[must_use]
    pub fn flushed_after(&self, publish: u64, step: u64) -> u64 {
        match self.held.get(&publish) {
            Some(Held { why: Why::Waiting { last, flushed, counted, .. }, .. }) => {
                let is_counted = *counted && *last == step;

                flushed + u64::from(!is_counted)
            }
            _ => 1,
        }
    }

    /// Each kind whose head the publish numbered `publish` made and no later publish has moved, with its head, sorted
    /// by kind: the heads of its group.
    #[must_use]
    pub fn of_publish(&self, publish: u64) -> Vec<(&KindName, &Head)> {
        let mut heads: Vec<(&KindName, &Head)> = self.heads.iter().filter(|(_, head)| head.number == publish).collect();
        heads.sort_by(|a, b| a.0.cmp(b.0));

        heads
    }

    /// Each head with what its publish has moved, sorted by kind, and each group that waits or is parked, in the order
    /// of its publish, by the guest of it that `name` names: `name` names a live actor, and passes over one that is not
    /// (ADR-0054).
    pub fn standings(&self, mut name: impl FnMut(ActorId) -> Option<ActorName>) -> Standings {
        let mut heads: Vec<HeadMoves> = self
            .heads
            .iter()
            .map(|(kind, head)| HeadMoves {
                kind: kind.clone(),
                publish: head.number,
                moved: head.moved,
                absent: head.absent.iter().cloned().collect(),
            })
            .collect();
        heads.sort_by(|a, b| a.kind.cmp(&b.kind));

        let behind = self
            .held
            .iter()
            .filter_map(|(&publish, held)| {
                let actor = name(held.guest)?;
                let standing = match &held.why {
                    Why::Waiting { on, since, last, .. } => {
                        let steps = u32::try_from(last.saturating_sub(*since).saturating_add(1)).unwrap_or(u32::MAX);
                        Standing::Waiting { on: *on, steps }
                    }
                    Why::Parked { reason } => Standing::Parked { reason: reason.clone() },
                };

                Some(Behind { actor, kind: held.kind.clone(), publish, standing })
            })
            .collect();

        Standings { heads, behind }
    }

    /// Takes in the publish numbered `number`, which makes each blob of `heads` the head of the kind it is paired with,
    /// which no actor has moved onto yet: the pin on each blob it replaces is dropped. Its group is looked at between
    /// steps, and so is each parked group one of whose heads it moves again.
    fn publish(&mut self, heads: Vec<(KindName, Bytes)>, number: u64) {
        self.published = number;
        for (kind, blob) in heads {
            let head = Head { blob, number, moved: 0, absent: BTreeSet::new() };
            let Some(was) = self.heads.insert(kind, head) else {
                continue;
            };
            if let Some(Held { why: Why::Parked { .. }, .. }) = self.held.get(&was.number) {
                self.held.remove(&was.number);
                self.looking.insert(was.number);
            }
        }
        self.looking.insert(number);
    }

    /// Takes in a guest stood up from the blob, of the type, that `made` names: one behind its kind's head joins the
    /// group of the publish that made the head, which is looked at between steps, unless it is parked, when the guest
    /// waits with it until one of its heads moves again (ADR-0054).
    fn stood(&mut self, made: &BlobType) {
        let Some(head) = self.heads.get(made.declared.name()) else {
            return;
        };

        let is_behind = head.blob.id() != made.blob;
        let is_parked = matches!(self.held.get(&head.number), Some(Held { why: Why::Parked { .. }, .. }));
        if is_behind && !is_parked {
            self.looking.insert(head.number);
        }
    }

    /// Takes in what became of a look at the group of the publish numbered `publish`: a move counts each guest on its
    /// kind's head while that is still the publish's and lets the group go, a wait counts the steps the group has
    /// waited since it first waited, on whichever guest and for whatever reason, and, once each, those it waited on
    /// mail or an ask its guests sent one another, and a park keeps the group from being looked at again.
    fn look(&mut self, publish: u64, became: Became) {
        match became {
            Became::Moved(guests) => {
                for (kind, absent) in guests {
                    if let Some(head) = self.heads.get_mut(&kind)
                        && head.number == publish
                    {
                        head.moved += 1;
                        head.absent.extend(absent);
                    }
                }
                self.held.remove(&publish);
                self.looking.remove(&publish);
            }
            Became::Waiting { guest, kind, on, within, step } => {
                let (since, flushed, was_counted) = match self.held.get(&publish) {
                    Some(Held { why: Why::Waiting { since, last, flushed, counted, .. }, .. }) => {
                        (*since, *flushed, *counted && *last == step)
                    }
                    _ => (step, 0, false),
                };
                let counts = within && !was_counted;
                let flushed = flushed + u64::from(counts);
                let why = Why::Waiting { on, since, last: step, flushed, counted: within || was_counted };
                self.held.insert(publish, Held { guest, kind, why });
            }
            Became::Parked { guest, kind, reason } => {
                self.held.insert(publish, Held { guest, kind, why: Why::Parked { reason } });
                self.looking.remove(&publish);
            }
        }
    }
}

impl View for Heads {
    type Shard = Shard;
    type Record = Record;

    fn takes<'a>(effect: &'a Effect, _: &'a Context) -> impl Iterator<Item = (u64, Record)> + 'a {
        let record = match effect.what() {
            What::Publish { heads, number } => {
                let published = Record::Published { heads: heads.clone(), number: *number };
                Some((HEADS, published))
            }
            What::Root { from: Code::Blob(made) }
            | What::RootInstanced { from: Code::Blob(made), .. }
            | What::Spawn { from: Code::Blob(made), .. }
            | What::SpawnInstanced { from: Code::Blob(made), .. } => Some((HEADS, Record::Stood(made.clone()))),
            _ => None,
        };

        record.into_iter()
    }

    /// A publish is taken in as [`Shard::publish`] says, a look as [`Shard::look`] says, and a guest stood up as
    /// [`Shard::stood`] says.
    fn fold(shard: &mut Shard, _: u64, record: Record, _: &[Arena]) {
        match record {
            Record::Published { heads, number } => shard.publish(heads, number),
            Record::Looked { publish, became } => shard.look(publish, became),
            Record::Stood(made) => shard.stood(&made),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a look after the step numbered `step` that found the group waiting on `on` folds, `within` when what held it
    /// came from inside the group.
    fn waited(on: WaitsOn, within: bool, step: u64) -> Became {
        Became::Waiting { guest: ActorId::new(1), kind: KindName::new("aether.test.held"), on, within, step }
    }

    #[test]
    fn a_step_counts_toward_the_most_flush_steps_once_and_only_when_held_from_inside_the_group() {
        // Catches two looks in one step counted as two steps, a step held only from outside the group or by `Later`
        // counted, and a step held from inside after a look that found `Later` in the same step left uncounted.
        let mut shard = Shard::default();
        shard.look(1, waited(WaitsOn::Mail, true, 4));
        shard.look(1, waited(WaitsOn::Mail, true, 4));
        assert_eq!(shard.flushed_after(1, 4), 1, "a second look in the same step counts nothing more");
        shard.look(1, waited(WaitsOn::Ask, false, 5));
        shard.look(1, waited(WaitsOn::Later, false, 6));
        assert_eq!(shard.flushed_after(1, 7), 2, "steps held from outside or by `Later` do not count");
        shard.look(1, waited(WaitsOn::Later, false, 7));
        shard.look(1, waited(WaitsOn::Mail, true, 7));

        assert_eq!(shard.flushed_after(1, 7), 2, "a step held from inside after a `Later` look in it counts once");
        assert_eq!(shard.flushed_after(1, 8), 3);
    }
}

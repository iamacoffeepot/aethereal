//! The children a step's turns stood up, seated where their seats lie when the part is folded (ADR-0011).

use super::ask::Waiting;
use super::blocking::{BlockingShard, Relay};
use super::debts::Debts;
use super::due::Expiring;
use super::made::Made;
use super::{Held, Holding, Seating, Sitting, part};
use crate::BySeat;
use aethereal_actor::{Above, Asked, Keeping, Runs, Seated, Stood};
use aethereal_data::{ActorId, ActorPath};
use std::mem;
use std::sync::Arc;

/// What one child a turn stood up asks of a part: to be seated in it, or to be noted in its parent's seat there.
pub(super) enum Birth {
    /// The child the actor `me` names, at `path`, under `above`, to seat with what it keeps and the requests its
    /// `begin` asked.
    Child { me: Seated, path: ActorPath, above: Above, actor: Box<dyn Runs>, keeping: Keeping, waiting: Waiting },
    /// The child `child` the actor `parent` made, to note in the parent's seat (ADR-0008).
    Made { parent: Seated, child: ActorId },
}

/// One writer's births in a step, each in the bucket of the part it is for: the part of the child's seat, and of
/// its parent's.
#[derive(Default)]
pub(super) struct Births {
    /// A bucket for each part.
    buckets: Vec<Vec<Birth>>,
}

impl Births {
    /// An empty row of buckets, one for each of `parts` parts.
    pub(super) fn of_parts(parts: usize) -> Self {
        Self { buckets: (0..parts).map(|_| Vec::new()).collect() }
    }

    /// How many births this row holds for the part numbered `part`.
    pub(super) fn records(&self, part: usize) -> usize {
        self.buckets[part].len()
    }

    /// Puts the children one turn stood up, `stood`, in the buckets of their parts, each with the note of it for its
    /// parent's part.
    ///
    /// A child is stood up after the children its `begin` stood up, so they are taken from the back: a parent goes
    /// into its bucket before the note of any child of it, and is seated first.
    pub(super) fn stand(&mut self, stood: Vec<(Stood, Waiting)>) {
        let parts = self.buckets.len();
        for (child, waiting) in stood.into_iter().rev() {
            let (me, path, above, actor, keeping) = child.into_parts();
            if let Above::Actor(parent, _) = above {
                self.buckets[part(parent.seat, parts)].push(Birth::Made { parent, child: me.id });
            }
            self.buckets[part(me.seat, parts)].push(Birth::Child { me, path, above, actor, keeping, waiting });
        }
    }

    /// Takes the bucket of the part numbered `part` out, leaving an empty one in its place, to fold.
    pub(super) fn take(&mut self, part: usize) -> Vec<Birth> {
        mem::take(&mut self.buckets[part])
    }

    /// Puts back the bucket of the part numbered `part`, emptied, for its room.
    pub(super) fn give_back(&mut self, part: usize, bucket: Vec<Birth>) {
        self.buckets[part] = bucket;
    }

    /// The bucket of the part numbered `part`, to fold where it lies.
    pub(super) fn bucket_mut(&mut self, part: usize) -> &mut Vec<Birth> {
        &mut self.buckets[part]
    }
}

/// Folds one writer's births for a part, in the order the writer put them, into its seats and actors, leaves the
/// bucket empty, with its room, and answers with how many children it seated.
pub(super) fn seat_all(
    seating: &mut Seating,
    actors: &mut BySeat<Held>,
    bucket: &mut Vec<Birth>,
    blocking: &Arc<BlockingShard>,
) -> usize {
    let mut seated = 0;
    for birth in bucket.drain(..) {
        match birth {
            Birth::Child { me, path, above, actor, keeping, waiting } => {
                sit(seating, actors, (me, path, above), (actor, keeping, waiting), blocking);
                seated += 1;
            }
            Birth::Made { parent, child } => note(seating, parent, child),
        }
    }

    seated
}

/// Seats the actor `me` names, at `path`, under `above`, in its part's `seating` and `actors`, with what it keeps and
/// the requests it waits on. A blocking actor is seated behind a stand-in that hands its turns out through `blocking`,
/// and keeps what its `begin` took with it, apart from the seat, where what is given it arrives until the stand-in
/// carries it to the turn of its mail (ADR-0010, ADR-0072).
pub(super) fn sit(
    seating: &mut Seating,
    actors: &mut BySeat<Held>,
    (me, path, above): (Seated, ActorPath, Above),
    (actor, keeping, waiting): (Box<dyn Runs>, Keeping, Waiting),
    blocking: &Arc<BlockingShard>,
) {
    let kind = actor.declared().id();
    let (actor, keeping): (Box<dyn Runs>, Keeping) = if actor.declared().is_blocking() {
        (Box::new(Relay::seat(actor, keeping, (me, &path, above.clone()), blocking)), Keeping::default())
    } else {
        (actor, keeping)
    };
    let prepares = actor.prepares();
    seating.seated.insert(me, Sitting { path, above, kind, made: Made::none(), prepares });
    actors.insert(me, Held { actor: Holding::Here(actor), keeping, waiting, debts: Debts::default() });
}

/// Each child in `stood`, stood up in one turn, with the requests its `begin` asked, taken out of `asked`, each with a
/// deadline added to `expiring` (ADR-0041).
pub(super) fn waiting(stood: Vec<Stood>, asked: &mut Asked, expiring: &mut Vec<Expiring>) -> Vec<(Stood, Waiting)> {
    stood
        .into_iter()
        .map(|child| {
            let me = child.seated();
            let waiting = Waiting::of_begin(me, asked.take_asks_by(me), expiring);
            (child, waiting)
        })
        .collect()
}

/// Notes in the seat of `parent`, in its part's `seating`, that it made the child `child`. A parent that has left
/// its seat has no keys to keep.
pub(super) fn note(seating: &mut Seating, parent: Seated, child: ActorId) {
    if let Some(sitting) = seating.seated.get_mut(parent) {
        sitting.made.insert(child);
    }
}

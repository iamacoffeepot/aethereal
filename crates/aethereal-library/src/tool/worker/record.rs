//! What the library's tools answer, made from what the library and the engine hold: a publish, module by module, and
//! what the engine records of the moves onto every kind's head, read when an agent asks (ADR-0054).

use super::super::{BehindGuest, GuestStanding, GuestWaits, HeadRecord, HolderRecord, Upgrading};
use crate::Holder;
use aethereal_actor::{HeadMoves, Pool, Standing, Standings, WaitsOn};
use aethereal_data::Str;
use aethereal_tools::spoken_name;
use core::fmt::Write as _;

impl HolderRecord {
    /// `holder` as the agent reads it, its path written in a buffer of `pool`'s.
    pub(super) fn of(Holder { path, kinds }: Holder, pool: &mut Pool<'_>) -> Self {
        let mut actor = pool.utf8(0);
        // Writing into a buffer of the turn's copies the path once, into the `Str`, and gives the buffer back.
        let _ = write!(actor, "{path}");

        Self { actor: actor.into_str(), kinds }
    }
}

impl Upgrading {
    /// Every head `standings` shows, with what its publish has moved, and every group it shows that has not moved.
    #[must_use]
    pub fn of(standings: &Standings) -> Self {
        let heads = standings.heads.iter().map(HeadRecord::of);
        let guests = standings.behind.iter().map(|behind| BehindGuest {
            actor: spoken_name(&behind.actor),
            kind: behind.kind.clone(),
            publish: behind.publish,
            standing: GuestStanding::of(&behind.standing),
        });

        Self { heads: heads.collect(), guests: guests.collect() }
    }
}

impl HeadRecord {
    /// `head` as the agent reads it.
    fn of(head: &HeadMoves) -> Self {
        let HeadMoves { kind, publish, moved, absent } = head;

        let absent = absent.iter().map(|field| Str::copy_str(field));

        Self { kind: kind.clone(), publish: *publish, moved: *moved, absent: absent.collect() }
    }
}

impl GuestStanding {
    /// `standing` as the agent reads it.
    fn of(standing: &Standing) -> Self {
        match standing {
            Standing::Waiting { on, steps } => Self::Waiting { on: GuestWaits::of(*on), steps: *steps },
            Standing::Parked { reason } => Self::Parked { reason: Str::copy_str(reason) },
        }
    }
}

impl GuestWaits {
    /// `on` as the agent reads it.
    const fn of(on: WaitsOn) -> Self {
        match on {
            WaitsOn::Later => Self::Later,
            WaitsOn::Mail => Self::Mail,
            WaitsOn::Ask => Self::Ask,
            WaitsOn::Ending => Self::Ending,
        }
    }
}

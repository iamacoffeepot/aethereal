//! Guests moving onto their kinds' new code, a publish's group at a time: between steps, where the engine holds every
//! part, each publish's group that is behind its heads is looked at, in the order of the publishes, and moves whole or
//! not at all (ADR-0054).

#[cfg(any(test, feature = "harness"))]
use super::outside;
use super::{Engine, Held, Holding, part};
use crate::heads::{self, Became, HEADS};
use crate::{BySeat, Context, lives, log};
use aethereal_actor::{
    BlobId, Bytes, Declared, Effect, Fault, Guests, Level, LiveGuest, MailId, Moving, Seated, Staged, Table, Unkept,
    Unstaged, Upgrade, What, unkept,
};
use aethereal_data::{ActorId, ActorPath, KindName};
use std::slice;

/// A guest of a publish's group: where it sits, its kind, and its kind's head (ADR-0054).
struct Member {
    me: Seated,
    part: usize,
    kind: KindName,
    head: Bytes,
}

/// The guests of a publish's group, and whether what they are relied on for lets the group move.
struct Gathered {
    /// Each guest behind the group's heads, sorted by kind, then by id.
    members: Vec<Member>,
    checked: Checked,
}

/// Whether the new code of a group's guests keeps what each is relied on for by holders outside the group (ADR-0054).
enum Checked {
    /// It does: the group may move.
    Kept,
    /// The guest `guest`, of the kind `kind`, is relied on for what its new code does not keep, by the holder outside
    /// the group `unkept` names, with the reliance: the group is parked.
    Unkept { guest: ActorId, kind: KindName, unkept: Unkept },
}

impl Engine {
    /// Looks at each publish's group that is behind its heads, in the order of the publishes, between steps, where the
    /// engine holds every part (ADR-0054). Each is checked for what its guests are relied on for, each guest is asked
    /// whether to move, and the group moves when every guest answers `Now`, whole or not at all.
    pub(super) fn move_groups(&mut self) {
        let heads = self.heads.shard(HEADS);
        // Most steps end with no group behind.
        if !heads.is_looking() {
            return;
        }
        let publishes: Vec<u64> = heads.looking().collect();
        for publish in publishes {
            self.look(publish);
        }
    }

    /// Looks at the group of the publish numbered `publish`: let go of when no guest is behind its heads; parked when
    /// one is relied on, for what its new code does not keep, by a holder outside it; held by a guest that answers
    /// `Later`; and moved when every guest answers `Now` and is staged onto its new code.
    fn look(&mut self, publish: u64) {
        let Gathered { members, checked } = self.group_of(publish);
        if members.is_empty() {
            self.heads.fold_records([heads::looked(publish, Became::Moved(Vec::new()))], &[]);
            return;
        }
        if let Checked::Unkept { guest, kind, unkept } = checked {
            let reason = format!("it is relied on for {unkept}, which its new code does not take");
            self.park(publish, &members, (guest, kind), reason);
            return;
        }
        let asks_now = self.ask_each(publish, &members);
        if asks_now {
            self.move_each(publish, members);
        }
    }

    /// The guests of the group of the publish numbered `publish`: each live guest of a kind whose head that publish
    /// made, and no later one moved, that runs other code than the head and can still run. And the first of them
    /// relied on for what its new code does not keep by a holder outside the group, as the table stands between steps.
    /// The group is the guests that move: a guest already on its kind's head does not, so nothing checks its
    /// references again, and a reliance it holds is held from outside the group, as a native's is. A guest on the head
    /// keeps what it is relied on for itself, as it was proven on the code it runs.
    fn group_of(&mut self, publish: u64) -> Gathered {
        let Self { table, heads, actors, instances, lives, guests, seating, .. } = self;
        let parts = seating.len();
        let mut behind: Vec<(LiveGuest<'_>, &'static Declared)> = Vec::new();
        let mut members = Vec::new();
        for (kind, head) in heads.shard(HEADS).of_publish(publish) {
            let Some(onto) = made(&**guests, head.blob().id(), kind) else {
                continue;
            };
            Table::guests_of(&*table, kind, &mut |guest| {
                let me = Seated { id: guest.id, seat: guest.seat };
                let part = part(guest.seat, parts);
                let is_live = lives.at(part).life(me).is_some_and(lives::Life::is_live);
                if !is_live {
                    return;
                }
                let Some(moving) = moving(&mut actors[part], me) else {
                    return;
                };
                if moving.is_behind(head.blob().id(), &mut instances[part]) {
                    behind.push((guest, onto));
                    members.push(Member { me, part, kind: kind.clone(), head: head.blob().clone() });
                }
            });
        }
        members.sort_by(|a, b| (&a.kind, a.me.id.bits()).cmp(&(&b.kind, b.me.id.bits())));
        behind.sort_by(|(a, _), (b, _)| (a.declared.name(), a.id.bits()).cmp(&(b.declared.name(), b.id.bits())));

        let checked = match unkept(&*table, &behind) {
            Some((at, unkept)) => {
                let (guest, _) = behind[at];
                Checked::Unkept { guest: guest.id, kind: guest.declared.name().clone(), unkept }
            }
            None => Checked::Kept,
        };

        Gathered { members, checked }
    }

    /// Asks each guest of the group of the publish numbered `publish`, `members`, in a call of its own, whether to
    /// move, until one does not answer `Now`: whether every one did. One that answers `Later` holds the group, which
    /// waits on it and is asked again after the next step; a call that breaks ends its guest, with every other actor
    /// of its instance, and the group is looked at again after the next step, without it.
    fn ask_each(&mut self, publish: u64, members: &[Member]) -> bool {
        for member in members {
            let Member { me, part, .. } = *member;
            let asked = {
                let Self { actors, instances, .. } = self;
                let Some(moving) = moving(&mut actors[part], me) else {
                    return false;
                };
                moving.ask(&mut instances[part])
            };
            self.stats.measure(part, &self.instances[part]);
            #[cfg(any(test, feature = "harness"))]
            if let Ok(answer) = asked {
                outside::Recording::of(self.recording, self.step).asked_to_move(
                    me,
                    answer,
                    publish,
                    &mut self.asked_to_move,
                );
            }
            match asked {
                Ok(Upgrade::Now) => {}
                Ok(Upgrade::Later) => {
                    let became = Became::Waiting { guest: me.id, kind: member.kind.clone(), step: self.step };
                    self.heads.fold_records([heads::looked(publish, became)], &[]);
                    return false;
                }
                Err(broken) => {
                    self.end(broken.ended);
                    return false;
                }
            }
        }

        true
    }

    /// Stages each guest of the group of the publish numbered `publish`, `members`, onto its new code, and once every
    /// one is, commits each move: the table and each guest's seat learn its new type as the moves are folded, and each
    /// guest logs its move. When one is not staged, each staged one is undone, so every guest runs its old code with
    /// the state it had: the group is parked when the new code did not take a guest's state, and looked at again after
    /// the next step when the old code broke giving one up, without the guests that ended with it.
    fn move_each(&mut self, publish: u64, members: Vec<Member>) {
        let mut staged: Vec<Staged> = Vec::with_capacity(members.len());
        for member in &members {
            let Member { me, part, .. } = *member;
            let stage = {
                let Self { actors, instances, .. } = self;
                let Some(moving) = moving(&mut actors[part], me) else {
                    self.unstage_each(&members, staged);
                    return;
                };
                moving.stage(&member.head, &mut instances[part])
            };
            self.stats.measure(part, &self.instances[part]);
            match stage {
                Ok(one) => staged.push(one),
                Err(unstaged) => {
                    self.unstage_each(&members, staged);
                    match unstaged {
                        Unstaged::Refused { reason, ended } => {
                            self.end(ended);
                            self.park(publish, &members, (me.id, member.kind.clone()), reason);
                        }
                        Unstaged::Broke(broken) => self.end(broken.ended),
                    }
                    return;
                }
            }
        }

        let mut moved = Vec::with_capacity(members.len());
        let mut effects = Vec::with_capacity(members.len());
        let mut said = Vec::with_capacity(members.len());
        for (member, staged) in members.into_iter().zip(staged) {
            let Member { me, part, kind, .. } = member;
            let (made, absent) = (staged.made(), staged.absent().to_vec());
            {
                let Self { actors, instances, .. } = self;
                // Each guest was staged in this look, so each is here.
                let Some(moving) = moving(&mut actors[part], me) else {
                    continue;
                };
                moving.commit(staged, &mut instances[part]);
            }
            self.stats.measure(part, &self.instances[part]);
            // The plan weighs the guest's next turns by the type it moved onto.
            if let Some(sitting) = self.seating[part].seated.get_mut(me) {
                sitting.kind = made.declared.id();
            }
            let listed = if absent.is_empty() {
                String::from("none")
            } else {
                absent.join(", ")
            };
            said.push(log::said(me, Level::Info, format!("moved to publish {publish}; absent: {listed}")));
            effects.push(Effect::new(me, What::Moved { made }));
            moved.push((kind, absent));
        }
        self.log.fold_records(said, &[]);
        self.heads.fold_records([heads::looked(publish, Became::Moved(moved))], &[]);
        self.fold_between(&effects);
    }

    /// Undoes each move of `staged`, made of the guests of `members` it is paired with in order, last first.
    fn unstage_each(&mut self, members: &[Member], staged: Vec<Staged>) {
        for (member, staged) in members.iter().zip(staged).rev() {
            let Member { me, part, .. } = *member;
            let Self { actors, instances, .. } = self;
            if let Some(moving) = moving(&mut actors[part], me) {
                moving.unstage(staged, &mut instances[part]);
            }
            self.stats.measure(part, &self.instances[part]);
        }
    }

    /// Parks the group of the publish numbered `publish`, `members`, as the guest `stopped`, of the kind it is paired
    /// with, did not move, for `reason`: each guest logs that it did not move, the guest that did not for `reason`, and
    /// the rest for it.
    fn park(&mut self, publish: u64, members: &[Member], (stopped, kind): (ActorId, KindName), reason: String) {
        let named = Table::path_of(&self.table, stopped).as_ref().map_or_else(String::new, ActorPath::to_string);
        let said: Vec<_> = members
            .iter()
            .map(|member| {
                let line = if member.me.id == stopped {
                    format!("did not move to publish {publish}: {reason}; parked")
                } else {
                    format!("did not move to publish {publish}: {named}, of its group, did not: {reason}; parked")
                };

                log::said(member.me, Level::Error, line)
            })
            .collect();
        self.log.fold_records(said, &[]);
        let became = Became::Parked { guest: stopped, kind, reason };
        self.heads.fold_records([heads::looked(publish, became)], &[]);
    }

    /// Ends each actor of `ended`, for the fault it is paired with, as a call into its instance broke between steps
    /// (ADR-0015).
    fn end(&mut self, ended: Vec<(Seated, Fault)>) {
        let effects: Vec<Effect> =
            ended.into_iter().map(|(actor, fault)| Effect::new(actor, What::Failed(fault))).collect();

        self.fold_between(&effects);
    }

    /// Folds `effects`, what the engine asked of guests as it moved them between steps, as a turn's are, each in a chain
    /// of its own begun by its actor: each new type into the table, and each ending, whose closing turn runs in the
    /// next step (ADR-0015, ADR-0054).
    fn fold_between(&mut self, effects: &[Effect]) {
        if effects.is_empty() {
            return;
        }
        for effect in effects {
            let context = Context { root: MailId { sender: effect.by(), count: 0 }, depth: 1 };
            self.fold_turn(slice::from_ref(effect), Vec::new(), context);
        }
        // An ending's watchers are shown it once its closing turn has run, in the next step.
        for part in 0..self.seating.len() {
            self.expected[part] = self.expect(part);
        }
        self.waiting.extend(0..self.seating.len());
    }
}

/// What the type the code of `blob` makes of the kind `kind` declares, as `guests` holds the code: none when it makes
/// none, which a head never is.
fn made(guests: &dyn Guests, blob: BlobId, kind: &KindName) -> Option<&'static Declared> {
    guests.types(blob)?.iter().copied().find(|declared| declared.name() == kind)
}

/// What the engine reaches of the actor `me` names, in `actors`, its part's, to move it: none when it is not here, or
/// its code never moves.
fn moving(actors: &mut BySeat<Held>, me: Seated) -> Option<&mut dyn Moving> {
    let Some(Held { actor: Holding::Here(actor), .. }) = actors.get_mut(me) else {
        return None;
    };

    actor.moving()
}

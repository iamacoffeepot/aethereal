//! Guests moving onto their kinds' new code, a publish's group at a time: between steps, where the engine holds every
//! part, each publish's group that is behind its heads is looked at, in the order of the publishes, and moves whole or
//! not at all, once its old code has taken what is on its way to it that its new code would not (ADR-0054).

#[cfg(any(test, feature = "harness"))]
use super::outside;
use super::{Engine, Held, Holding, part};
use crate::heads::{self, Became, HEADS};
use crate::{BySeat, Context, lives, log};
use aethereal_actor::{
    Asking, BlobId, Bytes, Check, Declared, Effect, Fault, Guests, Level, LiveGuest, MailId, Moving, Seated, Staged,
    Table, Unkept, Unstaged, Upgrade, WaitsOn, What, unkept,
};
use aethereal_data::{ActorId, ActorPath, KindId, KindName};
use std::slice;

/// A guest of a publish's group: where it sits, what the type of the code it runs declares, its kind's head, and what
/// the head's type of its kind declares (ADR-0054).
struct Member {
    me: Seated,
    part: usize,
    was: &'static Declared,
    head: Bytes,
    onto: &'static Declared,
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
    /// `Later`, or by what is on its way to a guest that its new code would not take, until it has waited
    /// `most_flush_steps` steps on that, when it is parked; and moved when every guest answers `Now`, nothing is on its
    /// way that holds it, and every guest is staged onto its new code.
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
        if !asks_now {
            return;
        }
        if let Some((at, on)) = self.on_its_way(&members) {
            let Member { me, onto, .. } = members[at];
            // Its guests keep sending one another what their new code drops, or keep an ask out whose answer it does
            // not take as their old code does.
            let flushed = self.heads.shard(HEADS).flushed(publish);
            if flushed >= self.most_flush_steps {
                let reason = format!("it waited {flushed} steps, the most a group waits, on {}", on.what());
                self.park(publish, &members, (me.id, onto.name().clone()), reason);
                return;
            }
            let became = Became::Waiting { guest: me.id, kind: onto.name().clone(), on, step: self.step };
            self.heads.fold_records([heads::looked(publish, became)], &[]);
            return;
        }

        self.move_each(publish, members);
    }

    /// Where among `members`, a group whose every guest answered `Now`, the first guest is whose old code is to take
    /// what is on its way to it before the group moves, and what that is: an ask it waits on whose answer its new code
    /// has no handler for, or would hand with another kind of context than the ask kept; or mail its old code takes and
    /// its new code does not. Each would be dropped by the move, though what it came through proved it would be read
    /// (ADR-0054). None when the group may move.
    ///
    /// Each guest's asks are read in its seat, and the mail waiting in each part a guest sits in is read once.
    fn on_its_way(&self, members: &[Member]) -> Option<(usize, WaitsOn)> {
        let asking = members.iter().position(|member| self.awaits_unread(member));
        if let Some(at) = asking {
            return Some((at, WaitsOn::Ask));
        }

        self.mailed_unread(members).map(|at| (at, WaitsOn::Mail))
    }

    /// Whether the guest `member` waits on an ask whose answer its new code has no handler for, or would hand with
    /// another kind of context than its old code's handler, which the ask kept (ADR-0017, ADR-0054).
    fn awaits_unread(&self, member: &Member) -> bool {
        let Some(held) = self.actors[member.part].get(member.me) else {
            return false;
        };
        let mut asks = held.waiting.asks();

        asks.any(|asking| !hands_alike(member.was, member.onto, asking.answer))
    }

    /// Where among `members` the first guest is that mail waits for, between steps, of a kind its old code takes and
    /// its new code does not: an answer is not read here, as the ask it answers is still waited on. None when no such
    /// mail waits.
    fn mailed_unread(&self, members: &[Member]) -> Option<usize> {
        let mut parts: Vec<usize> = members.iter().map(|member| member.part).collect();
        parts.sort_unstable();
        parts.dedup();
        let mut by_id: Vec<(u64, usize)> =
            members.iter().enumerate().map(|(at, member)| (member.me.id.bits(), at)).collect();
        by_id.sort_unstable();

        let mut first = None;
        for part in parts {
            for (to, envelope) in self.streams.at(part).queued() {
                let Ok(found) = by_id.binary_search_by_key(&to, |(bits, _)| *bits) else {
                    continue;
                };
                let at = by_id[found].1;
                let Member { was, onto, .. } = members[at];
                // An answer is handed as its ask says, which `awaits_unread` reads.
                let is_answer = envelope.tying.answers();
                let is_dropped = was.handles_mail_of(envelope.kind) && !onto.handles_mail_of(envelope.kind);
                let holds = !is_answer && is_dropped;
                if holds {
                    first = Some(first.map_or(at, |earlier: usize| earlier.min(at)));
                }
            }
        }

        first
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
                    members.push(Member { me, part, was: guest.declared, head: head.blob().clone(), onto });
                }
            });
        }
        members.sort_by(|a, b| (a.onto.name(), a.me.id.bits()).cmp(&(b.onto.name(), b.me.id.bits())));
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
                    let kind = member.onto.name().clone();
                    let became = Became::Waiting { guest: me.id, kind, on: WaitsOn::Later, step: self.step };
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

    /// Stages each guest of the group of the publish numbered `publish`, `members`, onto its new code, every reference
    /// its new state and the contexts of its asks hold checked against the code its actor runs once the group has
    /// moved, and once every one is, commits each move: the table and each guest's seat learn its new type as the moves
    /// are folded, each guest's holder set is made what its new state and its asks hold, the resources it no longer
    /// holds a handle to are let go of, and each guest logs its move. When one is not staged, each staged one is
    /// undone, so every guest runs its old code with the state it had: the group is parked when the new code did not
    /// take a guest's state, or a reference it would hold fails its check, and looked at again after the next step when
    /// the old code broke giving one up, without the guests that ended with it.
    fn move_each(&mut self, publish: u64, members: Vec<Member>) {
        let mut group: Vec<(ActorId, &'static Declared)> =
            members.iter().map(|member| (member.me.id, member.onto)).collect();
        group.sort_unstable_by_key(|(guest, _)| guest.bits());
        let mut staged: Vec<Staged> = Vec::with_capacity(members.len());
        for member in &members {
            let Member { me, part, .. } = *member;
            let stage = {
                let Self { actors, instances, table, .. } = self;
                let Some(Held { actor: Holding::Here(actor), waiting, .. }) = actors[part].get_mut(me) else {
                    self.unstage_each(&members, staged);
                    return;
                };
                let Some(moving) = actor.moving() else {
                    self.unstage_each(&members, staged);
                    return;
                };
                let asks: Vec<&Asking> = waiting.asks().collect();
                moving.stage(&member.head, &mut instances[part], Check::new(&*table, &group, &asks))
            };
            self.stats.measure(part, &self.instances[part]);
            match stage {
                Ok(one) => staged.push(one),
                Err(unstaged) => {
                    self.unstage_each(&members, staged);
                    match unstaged {
                        Unstaged::Refused { reason, ended } => {
                            self.end(ended);
                            self.park(publish, &members, (me.id, member.onto.name().clone()), reason);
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
            let Member { me, part, onto, .. } = member;
            let (made, absent) = (staged.made(), staged.absent().to_vec());
            if let Some(held) = self.actors[part].get_mut(me) {
                held.keeping.moved(me, staged.holds(), &mut effects);
            }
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
            moved.push((onto.name().clone(), absent));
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

/// Whether the new code `onto` hands the answer of the kind `answer`, to an ask the old code `was` made, the context the
/// ask kept: it has a handler for the answer, of the context kind the old code's handler has (ADR-0017, ADR-0054).
fn hands_alike(was: &Declared, onto: &Declared, answer: KindId) -> bool {
    let context = onto.context_of(answer);
    let is_handled = context.is_some();
    let is_same = context == was.context_of(answer);

    is_handled && is_same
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

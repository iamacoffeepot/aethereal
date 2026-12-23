//! Guests moving onto their kinds' new code, a publish's group at a time: between steps, where the engine holds every
//! part, each publish's group that is behind its heads is looked at, in the order of the publishes, and moves whole or
//! not at all, once its old code has taken what is on its way to it that its new code would not (ADR-0054).

#[cfg(any(test, feature = "harness"))]
use super::outside;
use super::{Engine, Held, Holding, part};
use crate::heads::{self, Became, HEADS};
use crate::stream::Queued;
use crate::{BySeat, Context, lives, log, stages};
use aethereal_actor::{
    Asking, Awaited, BlobId, Bytes, Check, Declared, DeclaredRef, Effect, Fault, Guests, Level, LiveGuest, MailId,
    Moving, Seated, Staged, Table, Tied, Unkept, Unstaged, Upgrade, WaitsOn, What, unkept,
};
use aethereal_data::{ActorId, ActorPath, KindId, KindName};
use std::slice;

/// A guest of a publish's group: where it sits, what the type of the code it runs declares, its kind's head, and what
/// the head's type of its kind declares (ADR-0054).
struct Member {
    me: Seated,
    part: usize,
    was: DeclaredRef,
    head: Bytes,
    onto: DeclaredRef,
}

impl Member {
    /// Whether its new code runs its turns otherwise than its old code: sync where it was blocking, or blocking where it
    /// was sync (ADR-0072).
    fn recolors(&self) -> bool {
        self.was.is_blocking() != self.onto.is_blocking()
    }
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

/// What holds a group whose every guest answered `Now` from moving (ADR-0054).
#[derive(Clone, Copy)]
struct Holds {
    /// Where among the group's guests the guest is whose old code is to take it.
    at: usize,
    on: WaitsOn,
    /// Whether a guest of the group sent it: mail one guest sent another, or an ask one guest waits on that it asked of
    /// another. Only a step held so counts toward `most_flush_steps`: what comes from outside the group stops without
    /// the group's doing, and an ask of an actor outside it has its own due time.
    within: bool,
}

/// What waits in the parts a group's guests sit in, as the flush reads it.
struct Queue {
    /// The item that holds the group that names its guest, as [`sooner`] picks it: none when nothing that waits does.
    first: Option<Holds>,
    /// Each ask of a guest of the group whose request or answer waits between two of its guests: the asker's id's bits,
    /// and its count of the ask.
    asked: Vec<(u64, u64)>,
}

/// What a guest stays subscribed to that its new code has no handler for, which parks its group (ADR-0054).
#[derive(Clone, Copy)]
enum Unheeded {
    /// The endings of the actors it watches whose endings are still to come.
    Endings,
    /// The stage of this kind (ADR-0020).
    Stage(KindId),
}

impl Unheeded {
    /// Why a group is parked on a guest that stays subscribed to it.
    fn reason(self) -> String {
        match self {
            Self::Endings => String::from("it watches an actor whose ending its new code has no handler for"),
            Self::Stage(stage) => {
                let bits = stages::key(stage);
                format!("it is subscribed to the stage of kind {bits:#018x}, which its new code has no handler for")
            }
        }
    }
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
    /// one is relied on, for what its new code does not keep, by a holder outside it, or stays subscribed to what its new
    /// code has no handler for; held by a guest that answers `Later`, or by what is on its way to a guest that its new
    /// code would not take as its old code does, until it has waited `most_flush_steps` steps on what its guests sent
    /// one another, when it is parked; and moved when every guest answers `Now`, nothing is on its way that holds it,
    /// and every guest is staged onto its new code.
    fn look(&mut self, publish: u64) {
        let Gathered { members, checked } = self.group_of(publish);
        if members.is_empty() {
            self.heads.fold_records([heads::looked(publish, Became::Moved(Vec::new()))], &[]);
            return;
        }
        // A sync guest sits in its seat, and a blocking one behind a stand-in that runs its turns apart from the steps:
        // two ways of running that a move between steps does not turn one into the other (ADR-0072).
        let recolored = members.iter().find(|member| member.recolors());
        if let Some(Member { me, onto, .. }) = recolored {
            let me = *me;
            let (was, now) = if onto.is_blocking() {
                ("sync", "blocking")
            } else {
                ("blocking", "sync")
            };
            let reason = format!("blocking mode changed: its new code is {now}, and it runs as {was}");
            self.park(publish, &members, (me.id, onto.name().clone()), reason);
            return;
        }
        if let Checked::Unkept { guest, kind, unkept } = checked {
            let reason = format!("it is relied on for {unkept}, which its new code does not take");
            self.park(publish, &members, (guest, kind), reason);
            return;
        }
        if let Some((at, unheeded)) = self.unheeded(&members) {
            let Member { me, onto, .. } = &members[at];
            let me = *me;
            self.park(publish, &members, (me.id, onto.name().clone()), unheeded.reason());
            return;
        }
        let asks_now = self.ask_each(publish, &members);
        if !asks_now {
            return;
        }
        if let Some(Holds { at, on, within }) = self.on_its_way(&members) {
            let Member { me, onto, .. } = &members[at];
            let me = *me;
            // Its guests keep sending one another what their new code drops, or keep asking one another what it does
            // not take the answer to as their old code does. What comes from outside the group stops without it.
            let most = self.most_flush_steps;
            let is_past_most = self.heads.shard(HEADS).flushed_after(publish, self.step) > u64::from(most.get());
            let is_spent = within && is_past_most;
            if is_spent {
                let reason = format!("it waited {most} steps, the most a group waits, on {}", on.what());
                self.park(publish, &members, (me.id, onto.name().clone()), reason);
                return;
            }
            let became = Became::Waiting { guest: me.id, kind: onto.name().clone(), on, within, step: self.step };
            self.heads.fold_records([heads::looked(publish, became)], &[]);
            return;
        }

        self.move_each(publish, members);
    }

    /// Where among `members` the first guest is that stays subscribed to what its new code has no handler for, and
    /// what that is: the endings of actors it watches that are still to come, or a stage. The next such ending, or
    /// the stage's next sending, would be handed to code with no handler for it, which traps its instance, and only
    /// the watched actor's ending or the guest's own word ends either, so waiting would not clear it (ADR-0020,
    /// ADR-0054). None when no guest does. Read between steps, as the views stand.
    fn unheeded(&self, members: &[Member]) -> Option<(usize, Unheeded)> {
        for (at, member) in members.iter().enumerate() {
            let Member { me, was, onto, .. } = member;
            let me = *me;
            // Only a type with a handler for endings watches, so the watches are walked only for a guest whose new
            // code drops it.
            let drops_endings = was.handles_endings() && !onto.handles_endings();
            if drops_endings {
                let watches = self.watches.shards().any(|part| part.is_watching(me.id));
                if watches {
                    return Some((at, Unheeded::Endings));
                }
            }
            // A stage its old code handles is one it may be subscribed to.
            let heeds = |stage| onto.stages(stage) || !self.stages.shard(stages::key(stage)).subscribes(stage, me.id);
            if let Some(stage) = was.unstaged(heeds) {
                return Some((at, Unheeded::Stage(stage)));
            }
        }

        None
    }

    /// What holds `members`, a group whose every guest answered `Now`, from moving, if anything does: a guest whose
    /// old code is to take what is on its way to it, and what that is. An ask it waits on whose answer its new code
    /// has no handler for, or would hand with another kind of context than the ask kept; mail its old code takes and
    /// its new code does not, or, for a request, does not answer with the kind its old code does; or the ending of an
    /// actor it watched, when its new code has no handler for endings. Each would be dropped by the move, or handed
    /// to code that does not take it as it was proven to be (ADR-0054). Of several, the first guest held by what its
    /// guests sent one another, then the first held at all: an ask before mail. None when the group may move.
    ///
    /// Each guest's asks are read in its seat, and the items waiting in each part a guest sits in are read once.
    fn on_its_way(&self, members: &[Member]) -> Option<Holds> {
        let mut by_id: Vec<(u64, usize)> =
            members.iter().enumerate().map(|(at, member)| (member.me.id.bits(), at)).collect();
        by_id.sort_unstable();
        let member_at = |bits: u64| by_id.binary_search_by_key(&bits, |(member, _)| *member).ok().map(|at| by_id[at].1);
        let Queue { first, mut asked } = self.queued_for(members, &member_at);
        asked.sort_unstable();

        let mut held = None;
        for (at, member) in members.iter().enumerate() {
            let Some(waits) = self.actors[member.part].get(member.me) else {
                continue;
            };
            for (count, awaited) in waits.waiting.awaits() {
                if hands_alike(&member.was, &member.onto, awaited.asking().answer) {
                    continue;
                }
                let is_request = matches!(awaited, Awaited::Request(_));
                let within = is_request && self.asked_within(members, (member.me, count), &asked);
                held = Some(sooner(held, Holds { at, on: WaitsOn::Ask, within }));
            }
        }

        first.into_iter().fold(held, |held, other| Some(sooner(held, other)))
    }

    /// What waits, between steps, in the parts the guests of `members` sit in, for one of them, whose index among them
    /// `member_at` finds by its id's bits: the item that holds the group that names its guest, when one does; and the
    /// asks of a guest of it that another is still to answer, or whose answer from
    /// another waits, by its id's bits and its count of the ask.
    fn queued_for(&self, members: &[Member], member_at: &impl Fn(u64) -> Option<usize>) -> Queue {
        let mut parts: Vec<usize> = members.iter().map(|member| member.part).collect();
        parts.sort_unstable();
        parts.dedup();

        let mut queue = Queue { first: None, asked: Vec::new() };
        for part in parts {
            for (to, queued) in self.streams.at(part).queued() {
                let Some(at) = member_at(to) else {
                    continue;
                };
                let Member { was, onto, .. } = &members[at];
                let (holds, within) = match queued {
                    Queued::Ended => (was.handles_endings() && !onto.handles_endings(), false),
                    Queued::Mail { id, envelope } => {
                        let kind = envelope.kind;
                        let within = member_at(id.sender.bits()).is_some();
                        match envelope.tying.tie(id.count).read() {
                            // An answer is handed as its ask says, which the ask's own check reads.
                            Tied::Answers(count) | Tied::Unanswered(count) => {
                                if within {
                                    queue.asked.push((to, count));
                                }
                                (false, within)
                            }
                            Tied::Asks(count) => {
                                if within {
                                    queue.asked.push((id.sender.bits(), count));
                                }
                                (was.handles_mail_of(kind) && !answers_alike(was, onto, kind), within)
                            }
                            Tied::Tell => (was.handles_mail_of(kind) && !onto.handles_mail_of(kind), within),
                        }
                    }
                };
                if holds {
                    let on = match queued {
                        Queued::Ended => WaitsOn::Ending,
                        Queued::Mail { .. } => WaitsOn::Mail,
                    };
                    queue.first = Some(sooner(queue.first, Holds { at, on, within }));
                }
            }
        }

        queue
    }

    /// Whether the ask the guest `asker` of `members` waits on, of the count paired with it, was asked of another guest
    /// of them: that guest still holds it, or, as `between` says, sorted, its request or its answer waits between them.
    fn asked_within(&self, members: &[Member], (asker, count): (Seated, u64), between: &[(u64, u64)]) -> bool {
        let is_on_its_way = between.binary_search(&(asker.id.bits(), count)).is_ok();
        let is_held = members.iter().any(|member| {
            let held = self.actors[member.part].get(member.me);

            held.is_some_and(|held| held.debts.owes(asker, count))
        });

        is_on_its_way || is_held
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
        let mut behind: Vec<(LiveGuest<'_>, DeclaredRef)> = Vec::new();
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
                    behind.push((guest, onto.clone()));
                    members.push(Member {
                        me,
                        part,
                        was: guest.declared.clone(),
                        head: head.blob().clone(),
                        onto: onto.clone(),
                    });
                }
            });
        }
        members.sort_by(|a, b| (a.onto.name(), a.me.id.bits()).cmp(&(b.onto.name(), b.me.id.bits())));
        behind.sort_by(|(a, _), (b, _)| (a.declared.name(), a.id.bits()).cmp(&(b.declared.name(), b.id.bits())));

        let behind_refs: Vec<(LiveGuest<'_>, &Declared)> =
            behind.iter().map(|(guest, onto)| (*guest, onto.as_declared())).collect();
        let checked = match unkept(&*table, &behind_refs) {
            Some((at, unkept)) => {
                let (guest, _) = &behind[at];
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
                    let on = WaitsOn::Later;
                    let became = Became::Waiting { guest: me.id, kind, on, within: false, step: self.step };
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
        let mut group: Vec<(ActorId, DeclaredRef)> =
            members.iter().map(|member| (member.me.id, member.onto.clone())).collect();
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
                let asks: Vec<&Asking> = waiting.awaits().map(|(_, awaited)| awaited.asking()).collect();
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
            let (made, absent) = (staged.made().clone(), staged.absent().to_vec());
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

/// Whether the new code `onto` answers a request of `kind` as the old code `was` does: it lists the kind, and answers
/// it with the kind its old code's handler does, or with nothing as it does; or, as the old code, takes it only by a
/// fallback or a stage's handler. What a reliance's `kept_by` reads, for a request on its way (ADR-0054).
fn answers_alike(was: &Declared, onto: &Declared, kind: KindId) -> bool {
    let is_handled = onto.handles_mail_of(kind);
    let is_same = onto.answers_with(kind) == was.answers_with(kind);

    is_handled && is_same
}

/// `held`, when there is one, or `other`, whichever names the guest a group is held by: one held by what its guests sent one another
/// before one held by what came from outside it, then the first guest, then the one found first.
fn sooner(held: Option<Holds>, other: Holds) -> Holds {
    let Some(held) = held else {
        return other;
    };
    let is_within_first = other.within && !held.within;
    let is_alike = other.within == held.within;
    let is_earlier = is_alike && other.at < held.at;
    let is_sooner = is_within_first || is_earlier;

    if is_sooner {
        other
    } else {
        held
    }
}

/// What the type the code of `blob` makes of the kind `kind` declares, as `guests` holds the code: none when it makes
/// none, which a head never is.
fn made(guests: &dyn Guests, blob: BlobId, kind: &KindName) -> Option<DeclaredRef> {
    guests.types(blob)?.iter().find(|declared| declared.name() == kind).cloned()
}

/// What the engine reaches of the actor `me` names, in `actors`, its part's, to move it: none when it is not here, or
/// its code never moves.
fn moving(actors: &mut BySeat<Held>, me: Seated) -> Option<&mut dyn Moving> {
    let Some(Held { actor: Holding::Here(actor), .. }) = actors.get_mut(me) else {
        return None;
    };

    actor.moving()
}

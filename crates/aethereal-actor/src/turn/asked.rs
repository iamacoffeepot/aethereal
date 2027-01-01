//! What one turn has asked for: its buffers, stood-up children, and staging lists (ADR-0009, ADR-0010).

use super::read::StoodUp;
use crate::Submitted;
use crate::decoded::Decoded;
use crate::{
    Arena, Awaited, Claim, DeclaredRef, Due, Effect, Gift, JobId, Keeping, Line, Mailed, Owed, Owes, Puts, Runs,
    SeatNumber, Seated, Seats, SentAs, Table, Tie, Unanswered,
};
use aethereal_data::{ActorId, ActorPath, KindId};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
#[cfg(feature = "std")]
use core::convert::Infallible;
use core::mem;

/// What one turn has asked for, in the lists it fills as it runs: the mail it sent, the lines it logged, its effects,
/// and the resources it gave, in the order it asked for each; and the children it stood up (ADR-0009, ADR-0010).
///
/// The engine makes one for a turn and takes it back when the turn returns.
/// Nothing in it has happened yet: the engine alone applies what is asked.
/// Same-turn binding override for a logical child slot (ADR-0076).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlotBinding {
    /// Bound in this turn to the given concrete target actor.
    Bound(ActorId),
    /// Explicitly unbound in this turn.
    Unbound,
}

/// Outcome of looking up a logical child slot in the current turn's overlay (ADR-0076).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SlotState {
    /// Untouched in this turn; fall back to the table.
    Unchanged,
    /// Bound in this turn to the given concrete target actor.
    Bound(ActorId),
    /// Explicitly unbound in this turn.
    Unbound,
}

/// Rare same-turn scratch state for replaceable child spawns and logical bindings, boxed out of line so ordinary
/// turns pay only a null-pointer check (ADR-0076).
#[derive(Default)]
pub(super) struct SlotScratch {
    pub(super) bound_slots: BTreeMap<u64, SlotBinding>,
    pub(super) next_generations: BTreeMap<u64, u64>,
}

impl SlotScratch {
    /// Empties both maps, keeping their storage for reuse across turns on the same worker.
    fn clear(&mut self) {
        if !self.bound_slots.is_empty() {
            self.bound_slots.clear();
        }
        if !self.next_generations.is_empty() {
            self.next_generations.clear();
        }
    }
}

pub struct Asked {
    pub(super) buffers: Buffers,
    pub(super) stood: Vec<Stood>,
    /// The seats of the children in `stood`, and what their types declare, under the bits of their ids, to find
    /// whether one stands at a key, where it sits, and what it is in a lookup.
    pub(crate) stood_seats: BTreeMap<u64, (SeatNumber, DeclaredRef)>,
    /// Rare same-turn logical slot bindings and generation counters, allocated only when a turn spawns or unbinds a
    /// replaceable child (ADR-0076).
    pub(super) slots: Option<Box<SlotScratch>>,
    /// Where the bytes of the mail the turn sends, and the text of the lines it logs, are written.
    pub(super) arena: Arena,
    /// The seats the children the turn spawns are given.
    pub(super) seats: Seats,
    /// The blobs its worker has put in the step, and the room it has left to put more (ADR-0014).
    pub(super) puts: Puts,
    /// The tickets of the resources the mail being written holds, noted as it is written: empty between sends.
    pub(super) carrying: Vec<u64>,
    /// The protocol references the last value read in a turn held, noted as it was read, for its reader to prove once
    /// it was read: cleared as each such read begins, and kept for its room (ADR-0054).
    pub(super) noted: Vec<Decoded>,
    /// What a guest's code claimed of its resources, in the order it claimed it, for its host to hold it to: always
    /// empty in native code, whose resources move as it asks (ADR-0015).
    pub(super) claims: Vec<Claim>,
    /// The requests the turn running asked and the jobs it ran, each by the actor that asked it, the turn's own or a
    /// child's `begin`, with the context each keeps, for the engine to file beside its asker once the turn has run
    /// (ADR-0017, ADR-0018): empty between turns.
    pub(super) asks: Vec<(Seated, Awaited)>,
    /// What the turn running did to the debts its actor holds, in the order it did it, for the engine to file once the
    /// turn has run (ADR-0017): empty between turns.
    pub(super) owes: Vec<Owes>,
    /// How many publishes the turns that fill it have asked: kept over a worker's whole share of a step, so each is
    /// numbered on from the last the heads view had folded as the step began (ADR-0054).
    pub(super) published: u64,
    /// The most bytes of buffers each actor keeps, the engine's setting: what a buffer a turn gives back is kept under,
    /// as a freed blob's is (ADR-0042).
    pub(super) most_kept_bytes: usize,
}

/// The buffers of what turns ask for: kept by a worker over its share of a step, and filled by each turn in turn.
#[derive(Default)]
pub struct Buffers {
    /// The mail sent, in the order sent.
    pub mailed: Vec<Mailed>,
    /// The lines logged, in the order logged.
    pub lines: Vec<Line>,
    /// Everything else asked for: the effects on the lives of actors, in the order asked for.
    pub effects: Vec<Effect>,
    /// The resources given, each with where it is carried, in the order given (ADR-0010).
    pub gifts: Vec<Gift>,
    /// The jobs run, in the order run, for the engine to take out to its host (ADR-0018).
    pub jobs: Vec<Submitted>,
    /// The jobs cancelled, in the order cancelled, for the engine to ask its host to stop (ADR-0018).
    pub cancelled: Vec<JobId>,
}

/// How long each of the buffers was at some moment: where what was asked after it begins.
#[derive(Clone, Copy)]
pub(super) struct Marks {
    pub(super) mailed: usize,
    pub(super) effects: usize,
    pub(super) jobs: usize,
}

impl Buffers {
    /// The count of the last piece of mail `by` sent, or job it ran, which takes a count among what it sends
    /// (ADR-0018), when it sent or ran any.
    #[must_use]
    pub fn last_sent(&self, by: Seated) -> Option<u64> {
        let sent = self.mailed.iter().filter(|mailed| mailed.by.id == by.id);
        let mailed = sent.map(|mailed| mailed.count + u64::from(mailed.bytes.pieces()) - 1).max();
        let ran = self.jobs.iter().filter(|job| job.by.id == by.id).map(|job| job.count).max();

        mailed.max(ran)
    }

    /// How long the buffers a failed `begin` takes back from are.
    pub(super) fn marks(&self) -> Marks {
        Marks { mailed: self.mailed.len(), effects: self.effects.len(), jobs: self.jobs.len() }
    }

    /// Whether every buffer is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        let no_mail = self.mailed.is_empty();
        let no_lines = self.lines.is_empty();
        let no_effects = self.effects.is_empty();
        let no_gifts = self.gifts.is_empty();
        let no_jobs = self.jobs.is_empty();
        let no_cancels = self.cancelled.is_empty();

        no_mail && no_lines && no_effects && no_gifts && no_jobs && no_cancels
    }
}

impl Asked {
    /// Nothing asked for yet, with mail written to an arena of its own, children seated as in an engine kept in one
    /// part, and blobs put and buffers kept with no bound on their bytes, for no engine: none numbers itself
    /// `u32::MAX`.
    #[must_use]
    pub fn new() -> Self {
        Self::writing(Arena::default(), Seats::one_part(), Puts::new(u32::MAX, 0, usize::MAX), usize::MAX)
    }

    /// Nothing asked for yet, with mail written to `arena`, after what it already holds, children seated from
    /// `seats`, blobs put into `puts`, and each actor keeping at most `most_kept_bytes` of buffers.
    #[must_use]
    pub fn writing(arena: Arena, seats: Seats, puts: Puts, most_kept_bytes: usize) -> Self {
        Self::continuing(Buffers::default(), arena, seats, puts, most_kept_bytes)
    }

    /// Nothing asked for yet, in `buffers`, emptied and kept for their room, with mail written to `arena`, after what
    /// it already holds, children seated from `seats`, blobs put into `puts`, after what it already holds, and each
    /// actor keeping at most `most_kept_bytes` of buffers.
    #[must_use]
    pub fn continuing(buffers: Buffers, arena: Arena, seats: Seats, puts: Puts, most_kept_bytes: usize) -> Self {
        debug_assert!(buffers.is_empty(), "a turn begins with its buffers emptied");

        let (carrying, claims, asks, owes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let (stood, stood_seats, noted) = (Vec::new(), BTreeMap::new(), Vec::new());
        let published = 0;

        Self {
            buffers,
            stood,
            stood_seats,
            slots: None,
            arena,
            seats,
            puts,
            carrying,
            noted,
            claims,
            asks,
            owes,
            published,
            most_kept_bytes,
        }
    }

    /// Begins the next turn, once what the last asked for has been taken out of the buffers. The children the last
    /// turn stood up have been taken with [`Self::take_stood`].
    ///
    /// The engine keeps one of these for a worker's whole share of a step, and not one for each turn, so a turn
    /// moves nothing in or out, and every buffer holds only what the turn running asked for.
    #[inline]
    pub fn next_turn(&mut self) {
        debug_assert!(self.buffers.is_empty(), "a turn begins with its buffers emptied");
        debug_assert!(self.asks.is_empty(), "a turn begins with every request asked before it filed or dropped");
        // Most turns stand up no child, and clearing even an empty map walks it.
        if !self.stood_seats.is_empty() {
            self.stood_seats.clear();
        }
        if let Some(slots) = &mut self.slots {
            slots.clear();
        }
    }

    /// Empties everything asked for, the arena's bytes among it, keeping the room of each: for a guest, whose host has
    /// read what it asked for after each call (ADR-0015).
    #[cfg(feature = "guest")]
    pub(crate) fn empty(&mut self) {
        self.buffers.mailed.clear();
        self.buffers.lines.clear();
        self.buffers.effects.clear();
        self.buffers.gifts.clear();
        self.buffers.jobs.clear();
        self.buffers.cancelled.clear();
        self.claims.clear();
        self.stood.clear();
        self.stood_seats.clear();
        if let Some(slots) = &mut self.slots {
            slots.clear();
        }
        self.asks.clear();
        self.owes.clear();
        self.arena.clear(0);
    }

    /// Lets go of the pins the mail written holds, keeping the mail: for a guest, whose host pins what its mail refers
    /// to itself (ADR-0015).
    #[cfg(feature = "guest")]
    pub(crate) fn let_go_of_pins(&mut self) {
        self.arena.let_go();
    }

    /// How many children have been stood up since the buffers were last emptied: for a guest, whose turns of a batch
    /// all add to them (ADR-0015).
    #[cfg(feature = "guest")]
    pub(crate) fn stood_count(&self) -> usize {
        self.stood.len()
    }

    /// Whether this turn has asked for nothing in any buffer.
    #[must_use]
    pub fn asked_nothing(&self) -> bool {
        self.buffers.is_empty()
    }

    /// Whether the turn running has asked anything (ADR-0017).
    #[must_use]
    pub fn has_asked(&self) -> bool {
        !self.asks.is_empty()
    }

    /// Whether the turn running asked a request, held one, answered a held one (ADR-0017), or cancelled a job
    /// (ADR-0018).
    #[must_use]
    pub fn is_tied(&self) -> bool {
        let has_asked = !self.asks.is_empty();
        let has_owes = !self.owes.is_empty();
        let has_cancelled = !self.buffers.cancelled.is_empty();

        has_asked || has_owes || has_cancelled
    }

    /// Whether the turn running held a request or answered a held one (ADR-0017).
    #[must_use]
    pub fn has_owes(&self) -> bool {
        !self.owes.is_empty()
    }

    /// What the turn running did to the debts its actor holds, in the order it did it (ADR-0017).
    #[must_use]
    pub fn owes(&self) -> &[Owes] {
        &self.owes
    }

    /// Takes what the turn running did to the debts its actor holds, in the order it did it: for the engine, which
    /// files it once the turn has run, and drops it when the turn failed (ADR-0017).
    pub fn take_owes(&mut self) -> impl Iterator<Item = Owes> + '_ {
        self.owes.drain(..)
    }

    /// The requests the turns of a guest's call asked and the jobs they ran, and those of the `begin`s of the children
    /// they stood up, each by its asker with its context, in the order asked: for its host to file beside the mail that
    /// asks each, or the job (ADR-0015, ADR-0017, ADR-0018).
    #[cfg(any(test, feature = "guest"))]
    pub(crate) fn asks_mut(&mut self) -> &mut [(Seated, Awaited)] {
        &mut self.asks
    }

    /// Takes every request the turn running asked and job it ran, and those of the `begin`s of the children it stood
    /// up, each with its context: for the engine, which drops them when the turn failed (ADR-0017, ADR-0018).
    pub fn take_asks(&mut self) -> impl Iterator<Item = Awaited> + '_ {
        self.asks.drain(..).map(|(_, awaited)| awaited)
    }

    /// Takes the requests the actor `by` asked and the jobs it ran, each with its context, in the order asked: for the
    /// engine, which files them beside `by` once the turn has run, the turn's own actor's and each child's it stood
    /// up, whose `begin` asked them (ADR-0017, ADR-0018).
    pub fn take_asks_by(&mut self, by: Seated) -> impl Iterator<Item = Awaited> + '_ {
        self.asks.extract_if(.., move |(asker, _)| *asker == by).map(|(_, awaited)| awaited)
    }

    /// What the engine says to `to` of its request of the count `request`, which `by` did not answer, as `why`: mail of
    /// kind [`Unanswered`], the `count`th `by` is counted as sending, written to this arena and not yet sent
    /// (ADR-0017). The engine says it, so it is stamped as sent by no actor's code: `by` may have ended, or never been.
    #[must_use]
    pub fn unanswered(&mut self, by: Seated, to: Seated, count: u64, request: u64, why: Unanswered) -> Mailed {
        let Ok(bytes) = self.arena.write_mail(&why) else {
            unreachable!("a reason why a request was not answered is a byte, and refers to nothing");
        };
        let (kind, tie) = (KindId::of::<Unanswered>(), Tie::unanswered(request));

        Mailed { by, sent_as: SentAs::Engine, to, count, kind, bytes, tie, due: Due::Never }
    }

    /// Whether `by`, which had sent `sent` pieces of mail before the turn running, has answered the request of the
    /// count `request` of the actor `asker` in that turn, or held it (ADR-0017). The buffers hold earlier turns' mail
    /// too, which a count above `sent` leaves out.
    #[must_use]
    pub fn has_answered(&self, by: Seated, sent: u64, asker: Seated, request: u64) -> bool {
        let sent_in_turn = |mailed: &&Mailed| mailed.by.id == by.id && mailed.count > sent;
        let replied = self.buffers.mailed.iter().filter(sent_in_turn).any(|mailed| mailed.answers(asker, request));
        let owed = Owed { holder: by, asker, request };
        let held = self.owes.iter().any(|owes| matches!(owes, Owes::Holds { owed: held, .. } if *held == owed));

        replied || held
    }

    /// Whether the mail `by`'s turn running was handed did not read, so its handler did not run (ADR-0017).
    #[must_use]
    pub fn was_unread(&self, by: Seated) -> bool {
        self.buffers.effects.iter().any(|effect| effect.is_unread_by(by))
    }

    /// The count of the last piece of mail `by` sent in the turn running, or job it ran, which takes a count among
    /// what it sends (ADR-0018), when it sent or ran any.
    #[must_use]
    pub fn last_sent(&self, by: Seated) -> Option<u64> {
        self.buffers.last_sent(by)
    }

    /// Takes the children this turn stood up, each in the order its `begin` finished.
    pub fn take_stood(&mut self) -> Vec<Stood> {
        mem::take(&mut self.stood)
    }

    /// Every list, earlier turns' entries first.
    #[must_use]
    pub const fn buffers(&self) -> &Buffers {
        &self.buffers
    }

    /// Every list, earlier turns' entries first, for the engine to add its own to, route, and empty.
    pub fn buffers_mut(&mut self) -> &mut Buffers {
        &mut self.buffers
    }

    /// The seats children are given, for the engine to give back those of children that did not stay.
    pub fn seats_mut(&mut self) -> &mut Seats {
        &mut self.seats
    }

    /// The seats children are given, the blobs' puts, and the arena mail is written to, lent together: to a batch
    /// prepared ahead, whose turns' children and blobs its host asks for in calls out, and whose hop's pins lie in
    /// the arena (ADR-0015), and to a child its host begins apart.
    /// The most bytes of buffers each actor keeps, which a buffer a turn drops unput is kept under (ADR-0042).
    #[must_use]
    pub const fn most_kept_bytes(&self) -> usize {
        self.most_kept_bytes
    }

    pub fn lent(&mut self) -> (&mut Seats, &mut Puts, &Arena) {
        (&mut self.seats, &mut self.puts, &self.arena)
    }

    /// The seats children are given, the blobs' puts, and the resources the turn has given, lent together: to a batch
    /// prepared ahead, or a child begun apart, whose host may hand one of those resources to a child of other code
    /// (ADR-0010, ADR-0015).
    pub fn lent_gifts(&mut self) -> (&mut Seats, &mut Puts, &Arena, &mut Vec<Gift>) {
        (&mut self.seats, &mut self.puts, &self.arena, &mut self.buffers.gifts)
    }

    /// The seats children are given, the blobs' puts, the resources the turn has given, and the children it stood up,
    /// lent together to a child of a guest's code its host begins for the turn: the host proves each reference the
    /// child's `begin` reads against the children stood up before it, as a native read does (ADR-0010, ADR-0015,
    /// ADR-0054).
    pub fn lent_to_child(&mut self) -> (&mut Seats, &mut Puts, &mut Vec<Gift>, StoodUp<'_>) {
        (&mut self.seats, &mut self.puts, &mut self.buffers.gifts, StoodUp::of(&self.stood_seats))
    }

    /// What a guest's code claimed of its resources since what it asked for was last emptied, in the order claimed:
    /// for its library, which writes them for its host (ADR-0015).
    #[must_use]
    pub fn claims(&self) -> &[Claim] {
        &self.claims
    }

    /// Takes in what `other` asked for: a child's `begin` its host ran apart from the turn that spawned it, while the
    /// turn's code waited on a call out (ADR-0015). Its mail and lines are copied into this arena, each piece of mail
    /// with pins of its own, and its effects and the children it stood up follow this turn's own.
    #[cfg(feature = "std")]
    pub fn take_in(&mut self, other: Self) {
        self.take_lines(&other);
        let Self { buffers, stood, stood_seats, slots, arena, asks, .. } = other;
        for mailed in buffers.mailed {
            self.copy_mail(&arena, &mailed);
        }
        self.asks.extend(asks);
        self.buffers.effects.extend(buffers.effects);
        self.buffers.gifts.extend(buffers.gifts);
        self.buffers.jobs.extend(buffers.jobs);
        self.buffers.cancelled.extend(buffers.cancelled);
        self.stood.extend(stood);
        self.stood_seats.extend(stood_seats);
        if let Some(other_slots) = slots {
            let mine = self.slots.get_or_insert_with(|| Box::new(SlotScratch::default()));
            mine.bound_slots.extend(other_slots.bound_slots);
            mine.next_generations.extend(other_slots.next_generations);
        }
    }

    /// Copies the lines `other` logged into this arena, after this turn's own: what a child's `begin` its host ran
    /// apart leaves when it was refused, as a refused child's lines are kept.
    pub fn take_lines(&mut self, other: &Self) {
        for line in &other.buffers.lines {
            if let Ok(text) = self.arena.write_text(other.text(line)) {
                self.buffers.lines.push(Line { text, ..*line });
            }
        }
    }

    /// Copies `mailed`, whose bytes lie in `from`, into this arena, piece by piece, each holding pins of its own on
    /// the blobs it refers to.
    #[cfg(feature = "std")]
    pub fn copy_mail(&mut self, from: &Arena, mailed: &Mailed) {
        for (index, piece) in (0_u64..).zip(mailed.bytes.each_piece()) {
            let Some(bytes) = from.read(piece) else {
                continue;
            };
            let copied = self.arena.write_holding(|mut out, held| {
                let base = u32::try_from(out.len()).unwrap_or(u32::MAX);
                out.extend_from_slice(bytes);
                from.pin_copied(piece, base, held);

                (out, Ok::<(), Infallible>(()))
            });
            let Ok(copied) = copied;
            let count = mailed.count + index;
            self.buffers.mailed.push(Mailed {
                by: mailed.by,
                sent_as: mailed.sent_as.clone(),
                to: mailed.to,
                count,
                kind: mailed.kind,
                bytes: copied,
                tie: mailed.tie,
                due: mailed.due,
            });
        }
    }

    /// The arena the turn's mail and lines were written to.
    #[must_use]
    pub const fn arena(&self) -> &Arena {
        &self.arena
    }

    /// The mail this turn sent, in the order sent.
    #[must_use]
    pub fn mailed(&self) -> &[Mailed] {
        &self.buffers.mailed
    }

    /// The jobs this turn ran, in the order run (ADR-0018).
    #[must_use]
    pub fn jobs(&self) -> &[Submitted] {
        &self.buffers.jobs
    }

    /// The jobs this turn cancelled, in the order cancelled (ADR-0018).
    #[must_use]
    pub fn cancelled(&self) -> &[JobId] {
        &self.buffers.cancelled
    }

    /// The lines this turn logged, in the order logged.
    #[must_use]
    pub fn lines(&self) -> &[Line] {
        &self.buffers.lines
    }

    /// The text of `line`, one this arena holds.
    #[must_use]
    pub fn text(&self, line: &Line) -> &str {
        let bytes = self.arena.read(line.text).unwrap_or_default();

        str::from_utf8(bytes).unwrap_or_default()
    }

    /// This turn's other effects, in the order they were asked for.
    #[must_use]
    pub fn effects(&self) -> &[Effect] {
        &self.buffers.effects
    }

    /// The buffers, the children stood up, each child in the order its `begin` finished, the arena the mail was
    /// written to, the seats not given out, and the blobs put.
    #[must_use]
    pub fn into_parts(self) -> (Buffers, Vec<Stood>, Arena, Seats, Puts) {
        (self.buffers, self.stood, self.arena, self.seats, self.puts)
    }

    /// The seat of the child stood up in this turn under the id `id`, when there is one.
    pub(super) fn stood_seat(&self, id: ActorId) -> Option<SeatNumber> {
        self.stood_seats.get(&id.bits()).map(|(seat, _)| *seat)
    }

    /// What the type of the child stood up in this turn under the id `id` declares, when there is one.
    pub(crate) fn stood_declared(&self, id: ActorId) -> Option<DeclaredRef> {
        StoodUp::of(&self.stood_seats).declared(id)
    }

    /// Whether this turn recorded any logical slot binding or generation changes (ADR-0076).
    #[inline]
    #[must_use]
    pub fn has_binding_changes(&self) -> bool {
        self.slots.as_ref().is_some_and(|slots| !slots.bound_slots.is_empty() || !slots.next_generations.is_empty())
    }

    /// Empties same-turn slot scratch (for example when a turn fails and its spawns are discarded) (ADR-0076).
    #[inline]
    pub fn clear_slots(&mut self) {
        if let Some(slots) = &mut self.slots {
            slots.clear();
        }
    }

    /// `(logical_slot_id, next_generation)` entries advanced by replaceable child spawns in this turn (ADR-0076).
    pub fn advanced_generations(&self) -> impl Iterator<Item = (ActorId, u64)> + '_ {
        self.slots
            .iter()
            .flat_map(|slots| slots.next_generations.iter().map(|(&bits, &next_gen)| (ActorId::new(bits), next_gen)))
    }

    /// Same-turn binding state for logical slot `slot` (ADR-0076).
    pub(super) fn bound_slot(&self, slot: ActorId) -> SlotState {
        let Some(slots) = self.slots.as_deref() else {
            return SlotState::Unchanged;
        };
        match slots.bound_slots.get(&slot.bits()).copied() {
            Some(SlotBinding::Bound(target)) => SlotState::Bound(target),
            Some(SlotBinding::Unbound) => SlotState::Unbound,
            None => SlotState::Unchanged,
        }
    }

    /// Same-turn generation override for logical slot `slot`, when advanced earlier in this turn (ADR-0076).
    pub(super) fn next_generation(&self, slot: ActorId) -> Option<u64> {
        self.slots.as_deref()?.next_generations.get(&slot.bits()).copied()
    }

    /// Records a same-turn binding of `slot` to `target` and advances the slot's next generation to `next_gen`.
    pub(super) fn record_bind(&mut self, slot: ActorId, target: ActorId, next_gen: u64) {
        let slots = self.slots.get_or_insert_with(|| Box::new(SlotScratch::default()));
        slots.bound_slots.insert(slot.bits(), SlotBinding::Bound(target));
        slots.next_generations.insert(slot.bits(), next_gen);
    }

    /// Restores a logical slot's same-turn binding and generation override after a failed child `begin`.
    pub(super) fn restore_slot(&mut self, slot: ActorId, prev_bound: SlotState, prev_gen: Option<u64>) {
        let Some(slots) = self.slots.as_deref_mut() else {
            return;
        };
        match prev_bound {
            SlotState::Bound(target) => {
                slots.bound_slots.insert(slot.bits(), SlotBinding::Bound(target));
            }
            SlotState::Unbound => {
                slots.bound_slots.insert(slot.bits(), SlotBinding::Unbound);
            }
            SlotState::Unchanged => {
                slots.bound_slots.remove(&slot.bits());
            }
        }
        match prev_gen {
            Some(gen_num) => {
                slots.next_generations.insert(slot.bits(), gen_num);
            }
            None => {
                slots.next_generations.remove(&slot.bits());
            }
        }
    }
}

impl Default for Asked {
    /// As [`Asked::new`].
    fn default() -> Self {
        Self::new()
    }
}

/// Whether the actor `id` stands for has ended, as a turn reads `table` and the children it stood up, `stood`: the
/// table did not hold it as the step began, nor was it stood up since. What a watch sees as ended, and a holder drops
/// its proofs of (ADR-0008, ADR-0054).
pub fn has_ended(table: &dyn Table, stood: &BTreeMap<u64, (SeatNumber, DeclaredRef)>, id: ActorId) -> bool {
    let is_stood = stood.contains_key(&id.bits());

    !is_stood && !table.held(id)
}

/// A child stood up in a turn and held aside until the engine applies its spawn (ADR-0009).
///
/// Until then it exists for no one but its parent.
pub struct Stood {
    pub(super) me: Seated,
    pub(super) path: ActorPath,
    pub(super) above: Above,
    pub(super) actor: Box<dyn Runs>,
    /// What its `begin` kept and took (ADR-0010).
    pub(super) keeping: Keeping,
}

/// What stands directly above an actor: the actor [`Turn::parent`](super::Doing::parent) answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Above {
    /// Nothing: the actor is a root, made for the chassis.
    Chassis,
    /// The actor that spawned it, its seat, and what its type declares, which a child's `begin` cannot read from the
    /// table while its parent is still being stood up.
    Actor(Seated, DeclaredRef),
    /// The actor that spawned it, and its seat, of a type the code running this one does not hold: a parent of other
    /// code, as a guest sees it. Its sends to it are checked by its host (ADR-0015).
    Elsewhere(Seated),
}

impl Above {
    /// A static [`Above::Chassis`] value for borrowing as a root's parent.
    pub const CHASSIS: Self = Self::Chassis;
}

impl Stood {
    /// The child's id.
    #[must_use]
    pub const fn id(&self) -> ActorId {
        self.me.id
    }

    /// The child, and the seat it was given.
    #[must_use]
    pub const fn seated(&self) -> Seated {
        self.me
    }

    /// Where the child stands.
    #[must_use]
    pub const fn path(&self) -> &ActorPath {
        &self.path
    }

    /// The actor that stood the child up.
    #[must_use]
    pub const fn above(&self) -> &Above {
        &self.above
    }

    /// What the child's type declares (ADR-0013).
    #[must_use]
    pub fn declared(&self) -> DeclaredRef {
        self.actor.declared()
    }

    /// The child itself, for the engine to run.
    #[must_use]
    pub fn into_actor(self) -> Box<dyn Runs> {
        self.actor
    }

    /// The child taken apart, for the engine to seat it: who it is and where it sits, its path, what stands above
    /// it, the child itself, and what it keeps.
    #[must_use]
    pub fn into_parts(self) -> (Seated, ActorPath, Above, Box<dyn Runs>, Keeping) {
        (self.me, self.path, self.above, self.actor, self.keeping)
    }
}

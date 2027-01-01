//! Answering guest calls out from the host and recording claims, births, and reliances.

use super::instance::{Foreign, Holdings};
use super::{Codes, Running};

use aethereal_actor::records::{BEGIN_LOCAL, Other, Spawning, blob_at, refusal};
use aethereal_actor::section::{self};
use aethereal_actor::{
    Above, Arena, Asked, Birth, BlobId, BlobType, Bytes, Cancels, Children, DeclaredRef, Defers, Gift, Holds,
    Instances, Keeping, Maker, Pinning, Proof, ProtocolId, Puts, Reads, Refused, Relying, Runs, SeatNumber, Seated,
    Seats, SentAs, StoodUp, Stored, Table, Was, take_loose_ticket,
};
use aethereal_data::Digest;
use aethereal_data::{ActorId, ActorPath, KindName};
use std::collections::VecDeque;
use std::mem;
use std::sync::{Arc, Weak};

/// What a call's calls out are answered from: what its batch, or its root's `begin`, was lent, the instances of its
/// part but its own, which is lent out while the call is under way, and what it gave.
pub(super) struct Answering<'a> {
    pub(super) table: &'a dyn Table,
    pub(super) made: &'a dyn Children,
    pub(super) seats: &'a mut Seats,
    pub(super) puts: &'a mut Puts,
    pub(super) instances: &'a mut Instances,
    pub(super) codes: &'a Weak<Codes>,
    /// Each type the call's code makes, whose depends a typed path its guest reaches is checked against (ADR-0059).
    pub(crate) types: &'a [Arc<BlobType>],
    pub(super) given: &'a mut Given,
    /// The pins the call's instance holds, as the call began.
    pub(super) holdings: &'a Holdings,
    /// The type the sender of each item of the batch the call runs sent it as, stamped at the send, by the item's place
    /// in the batch: what the guest asks of a sender a guard checks (ADR-0058). Empty for a call that runs no batch.
    pub(crate) sent_as: &'a [SentAs],
    /// What the actor whose turns or `begin` the call runs holds of resources, which a child of other code it spawns
    /// may be handed in its config (ADR-0010), and the buffers it keeps, which what it puts is copied into (ADR-0042).
    pub(super) holds: Holds<'a>,
    /// The actor whose turns or `begin` the call runs, which makes the blobs the call puts (ADR-0042), and holds what
    /// the proofs of its turns rely on (ADR-0054).
    pub(super) me: Seated,
    /// The children the turn that spawned the actor whose `begin` the call runs stood up before it, which a proof the
    /// call makes reads before the table, as a native read does: none for a call that runs a batch or a closing turn,
    /// whose guest stands up its own children, which its host learns of from the call's records (ADR-0054).
    pub(super) stood: StoodUp<'a>,
    /// Where a read the call makes defers its proof to when it is of a sibling the call's actor's spawner, a guest,
    /// stood up before it in the call that began it, whose type that guest's host learns only once that call is done:
    /// nothing but for the `begin` of a child of other code a guest's call spawned. A batch's or a closing turn's guest
    /// hands its own children their configs as they are, unread (ADR-0054).
    pub(super) spawner: &'a mut dyn Defers,
    /// The most bytes of buffers each actor keeps, which a child of other code begun for the call keeps its buffers
    /// under (ADR-0042).
    pub(super) most_kept_bytes: usize,
    /// What asks the blocking turn the call runs to stop, which its guest's look at whether it was asked reads: none
    /// for any other call, whose guest is answered that nothing asked (ADR-0072).
    pub(super) cancels: Option<&'a dyn Cancels>,
    /// Encoded response bytes prepared by a variable-length read host call (`aethereal_recent_len`,
    /// `aethereal_engine_stats_len`) for the guest's immediately following `aethereal_reply_read` (ADR-0053).
    pub(super) reply: Vec<u8>,
}

/// What the host gave a call into a guest that is still to be handed to the engine: the seats it gave the guest's
/// children, in the order given, and the children of other code it began for the guest, in the order the guest
/// asked for them, each with the turn of the call that asked.
#[derive(Default)]
pub(super) struct Given {
    pub(super) seats: Vec<SeatNumber>,
    pub(super) births: VecDeque<(u32, Foreign)>,
    /// The pins on the blobs offered to the call's instance, which it may take references to though it holds none:
    /// what the items handed in, a config, a state taken in, or a put refer to, plus pins the call released from the
    /// instance's holdings that stay alive until the call's turns finish replaying (ADR-0014).
    pub(super) offered: Vec<Bytes>,
    /// The tickets of the resources the host handed to children of other code in their configs as it began them,
    /// before the call's claims of them are held to: what the guest claims of them is already done (ADR-0010).
    pub(super) handed: Vec<u64>,
    /// The proofs the host checked for the call's turns that their holders did not hold already as the call began,
    /// in the order the guest asked: each held, and handed to the engine, with the records of the turn that asked
    /// (ADR-0054).
    pub(super) relied: Vec<ReliedIn>,
    /// What each of `relied` wrote of its protocol, one after another, as the guest wrote it.
    pub(super) relied_bytes: Vec<u8>,
    /// The proofs the call's turns checked themselves and asked the host to rely on, and the reads its host took as
    /// kept of children it gave seats in the call, whose types it did not know yet, in the order asked: each checked
    /// with the records of the turn that asked, once its children are known, before anything is relied on (ADR-0054).
    pub(super) vouched: Vec<Vouched>,
    /// What each of `vouched` wrote of its protocol, one after another, as the guest wrote it.
    pub(super) vouched_bytes: Vec<u8>,
}

/// A proof a turn of a call into a guest made, and its host checked: `by` relies on the guest `on` stands for for the
/// protocol the guest wrote, from `from` to `to` in the call's relied bytes, proven of the type `read` declares, as the
/// call's `turn`th turn asks (ADR-0054).
pub(super) struct ReliedIn {
    pub(super) turn: u32,
    pub(super) by: ActorId,
    pub(super) on: ActorId,
    pub(crate) read: DeclaredRef,
    pub(super) from: usize,
    pub(super) to: usize,
}

/// A proof a turn of a call into a guest asked its host to rely on, which the host checks once the turn's children are
/// known: `by` relies on the actor `on` stands for for the protocol the guest `wrote`, as the call's `turn`th turn asks,
/// checked as `checked` says (ADR-0054).
pub(super) struct Vouched {
    pub(super) turn: u32,
    pub(super) by: ActorId,
    pub(super) on: ActorId,
    pub(super) wrote: Wrote,
    pub(super) checked: Checked,
}

/// Who checked a proof a call is to rely on before its host did.
#[derive(Clone, Copy)]
pub(super) enum Checked {
    /// The guest, which vouched for it: a proof of itself, its parent, or a child the turn stood up, which the host
    /// checks again, and which fails the turn when the actor is none of those.
    ByGuest,
    /// No one: a read of a reference to an actor the host gave a seat in the call, which it took as kept as it did not
    /// know the actor's type yet. The actor is a child the turn spawned, or it never stood up, and the reference is one
    /// to an actor that has ended, which relies on nothing.
    Deferred,
}

/// Where what a guest wrote of a vouched proof's protocol lies.
pub(super) enum Wrote {
    /// In the call's vouched bytes, from `from` to `to`.
    Kept { from: usize, to: usize },
    /// Outside the guest's memory: a proof that does not hold.
    Outside,
}

impl<'a> Answering<'a> {
    /// What answers the calls out of a call that runs the turns or `begin` of the actor `me`, on `running`, from what
    /// its batch was lent, the instances of its part, and the code its runtime holds, a read of a sibling its spawner
    /// stood up in the call that began it deferring its proof to `spawner`.
    pub(super) fn of(
        Reads { table, made, seats, puts, holds, most_kept_bytes }: Reads<'a>,
        instances: &'a mut Instances,
        running: &'a Running,
        given: &'a mut Given,
        (holdings, sent_as, stood): (&'a Holdings, &'a [SentAs], StoodUp<'a>),
        spawner: &'a mut dyn Defers,
        me: Seated,
    ) -> Self {
        let (codes, types) = (&running.code.codes, &*running.code.types);

        Self {
            table,
            made,
            seats,
            puts,
            instances,
            codes,
            types,
            given,
            holdings,
            sent_as,
            holds,
            me,
            stood,
            spawner,
            most_kept_bytes,
            cancels: None,
            reply: Vec::new(),
        }
    }

    /// The same answering, for a blocking turn's call, which `cancels` asks to stop (ADR-0072).
    pub(super) fn cancelled_by(self, cancels: Option<&'a dyn Cancels>) -> Self {
        Self { cancels, ..self }
    }

    /// The type the sender of the `item`th item of the batch the call runs sent it as: none past the batch's last
    /// item, or in a call that runs no batch.
    pub(crate) fn sender_type(&self, item: u32) -> Option<&'a SentAs> {
        let index = usize::try_from(item).ok()?;

        self.sent_as.get(index)
    }

    /// Whether the type of the actor `on` stands for keeps each [`Relying`] `written` holds, one after another as
    /// [`Relying::to_bytes`] writes them, or the actor has ended, as the table and the children the call was handed
    /// show it: what a cast or a decode of a protocol reference the call's `turn`th turn made reads, held by `by`
    /// (ADR-0016, ADR-0054). When it keeps them, relies on it for them, as [`Self::rely_on`] does. Bytes that do not read
    /// back are kept by no type.
    ///
    /// Each kind is read against the type, even of a guest its holder proved the protocol of before: the host finds the
    /// protocol by a hash of what the guest wrote, which a guest can forge, so a proof made before skips only the asks.
    #[allow(
        clippy::inline_always,
        reason = "once for every cast a guest asks its host of, which its read's call would keep out of line, measured"
    )]
    #[inline(always)]
    pub(super) fn proves(&mut self, turn: u32, (by, on): (ActorId, ActorId), written: &[u8]) -> Proof {
        // The table holds a child stood up in the step only once its stands are folded.
        let Some(declared) = self.stood.declared(on).or_else(|| self.table.declared(on)) else {
            return Proof::Ended;
        };
        let Some(mut relying) = Relying::read_all(written) else {
            return Proof::Unkept;
        };
        let kept = relying.all(|relying| relying.kept_by(&declared));
        if !kept {
            return Proof::Unkept;
        }
        self.rely_on(turn, (by, on), declared, written);

        Proof::Kept
    }

    /// What the proof of a reference the call's `turn`th turn read, held by `by`, to the actor `on` names, for the
    /// protocol `written` holds, finds, as [`Self::proves`] finds it (ADR-0054). A read of an actor that neither the
    /// table nor the children the call was handed hold is of a sibling stood up before the call's actor, when the host
    /// of the guest call that began the call's actor gave the sibling's seat in that call. That host learns the
    /// sibling's type from the call's records once it is done, so the read is taken as kept, and proven then.
    pub(super) fn reads(&mut self, turn: u32, (by, on): (ActorId, Seated), written: &[u8]) -> Proof {
        match self.proves(turn, (by, on.id), written) {
            Proof::Ended => self.defer((by, on), written),
            proof => proof,
        }
    }

    /// Defers to the call's spawner, as [`Self::reads`] says, the proof of a reference to `on`, held by `by`, for the
    /// protocol `written` holds, when the spawner's host gave `on`'s seat in its call: answers that it is kept, and
    /// otherwise that `on` has ended. Kept out of line, as most reads find their actor.
    #[cold]
    #[inline(never)]
    pub(super) fn defer(&mut self, (by, on): (ActorId, Seated), written: &[u8]) -> Proof {
        if !self.spawner.gave(on.seat) {
            return Proof::Ended;
        }
        self.spawner.defer((by, on.id), written);

        Proof::Kept
    }

    /// Whether the type the sender of the batch's `item`th item, the actor `source` stands for, sent it as keeps each
    /// [`Relying`] `written` holds, as the engine stamped it at the send: what a guard the turn of that item ran reads
    /// (ADR-0058). When it does, relies on the sender for them, held by the call's actor, for that turn, as
    /// [`Self::rely_on`] does. Bytes that do not read back, and an item past the batch, are kept by no type.
    pub(crate) fn sent_proves(&mut self, item: u32, source: ActorId, written: &[u8]) -> bool {
        let proven = Relying::read_all(written).zip(self.sender_type(item));
        let Some((mut relying, sent_as)) = proven else {
            return false;
        };
        let SentAs::Actor(declared) = sent_as else {
            return false;
        };
        let kept = relying.all(|relying| relying.kept_by(declared));
        if kept {
            self.rely_on(item, (self.me.id, source), declared.clone(), written);
        }

        kept
    }

    /// Notes that the call's `turn`th turn asked, held by `by`, to rely on the actor `on` stands for for the protocol
    /// `written` holds, one [`Relying`] after another as [`Relying::to_bytes`] writes them, which it proved itself
    /// (ADR-0054): none when they lie outside the guest's memory. Nothing is taken on the guest's word: the proof is
    /// checked with the turn's records, once the children it spawned are known, and fails the turn when it does not
    /// hold.
    pub(super) fn vouch(&mut self, turn: u32, (by, on): (ActorId, ActorId), written: Option<&[u8]>) {
        self.given.note(turn, (by, on), written, Checked::ByGuest);
    }

    /// Notes that `by` relies on the actor `on` stands for for the protocol `written` holds, by a proof the call's
    /// `turn`th turn made of its type as `read` declares, to hold and hand the engine with the records of that turn
    /// (ADR-0054). Nothing of a native actor, whose code never moves, nor of a proof the call's actor made before, of
    /// the same type, which writes nothing.
    pub(crate) fn rely_on(&mut self, turn: u32, (by, on): (ActorId, ActorId), read: DeclaredRef, written: &[u8]) {
        if !read.moves() {
            return;
        }
        let is_own = by == self.me.id;
        let was_proven = self.holds.keeping.held().holds_proof(on, ProtocolId::written(written), &read);
        if is_own && was_proven {
            return;
        }
        let from = self.given.relied_bytes.len();
        self.given.relied_bytes.extend_from_slice(written);

        self.given.relied.push(ReliedIn { turn, by, on, read, from, to: self.given.relied_bytes.len() });
    }

    /// Whether the actor at `path` stands beneath a root of a type one of the call's code's types depends on: what a
    /// typed path its guest reaches must, as a native build checks (ADR-0059).
    pub(super) fn depends_beneath(&self, path: &ActorPath) -> bool {
        self.types.iter().any(|made| made.declared.depends_beneath(path))
    }

    /// A pin on the blob `blob`, when the call's instance holds one or one was offered to the call: what lets its guest
    /// name the blob (ADR-0014).
    pub(super) fn knows(&self, blob: BlobId) -> Option<Bytes> {
        self.holdings.pin(blob).or_else(|| self.given.offer(blob))
    }

    /// The bytes of the blob `blob`, when the guest may read it.
    pub(super) fn blob(&self, blob: BlobId) -> Option<&[u8]> {
        self.knows(blob)?;

        self.puts.stored(blob).or_else(|| self.table.blob(blob)).map(Stored::bytes)
    }

    /// The content hash of the blob `blob`, when the guest may read it: the one the store kept, or one computed now and
    /// noted for the store to keep, as a native turn's is.
    pub(super) fn hash(&mut self, blob: BlobId) -> Option<Digest> {
        if let Some(kept) = self.table.blob_hash(blob) {
            self.knows(blob)?;
            return Some(kept);
        }
        let hash = Digest::of(self.blob(blob)?);
        self.puts.hashed(blob, hash);

        Some(hash)
    }

    /// A buffer with room for at least `room` bytes, from those the actor whose call it is keeps, to copy what its
    /// guest puts into (ADR-0042).
    pub(super) fn buffer(&mut self, room: usize) -> Vec<u8> {
        self.holds.keeping.buffer(room)
    }

    /// The head of the kind `kind`, as the heads view stood when the step began, offered to the call so its guest may
    /// spawn from it: answers with its blob's id, and nothing when the kind has no head (ADR-0054).
    pub(super) fn head(&mut self, kind: &KindName) -> Option<BlobId> {
        let pin = self.table.head(kind)?;
        let id = pin.id();
        self.given.offered.push(pin);

        Some(id)
    }

    /// Copies the lazily cached [`section::Made`] bytes for `kind` in `blob` into `self.reply` when this guest holds
    /// or was offered `blob` and `blob` defines `kind`, returning the byte length (ADR-0015, ADR-0059).
    pub fn prepare_named(&mut self, blob: BlobId, kind: &KindName) -> u32 {
        self.reply.clear();
        let Some(pin) = self.knows(blob) else {
            return 0;
        };
        let Some(codes) = self.codes.upgrade() else {
            return 0;
        };
        let Ok(codes) = codes.read() else {
            return 0;
        };
        let Some(encoded) = codes.get(&pin.id()).and_then(|code| code.encoded_made_of_kind(kind)) else {
            return 0;
        };
        let Ok(len) = u32::try_from(encoded.len()) else {
            return 0;
        };
        self.reply.extend_from_slice(encoded);

        len
    }

    /// Puts `bytes` as a blob made by the actor whose call it is, into the worker's puts, and offers it to the call:
    /// answers with its id.
    pub(super) fn put(&mut self, bytes: Vec<u8>) -> Result<BlobId, Refused> {
        let pin = self.puts.pinned(bytes, Maker::Actor(self.me))?;
        let id = pin.id();
        self.given.offered.push(pin);

        Ok(id)
    }

    /// Puts `bytes` as a blob of text made by the actor whose call it is, as [`Self::put`] puts bytes: checked once
    /// here, as they come from a guest, which the host does not trust to have written UTF-8, and kept as text, which no
    /// read checks again (ADR-0062). Bytes that are no text, or text past the room, are refused, and their buffer goes back to the actor.
    pub(super) fn put_utf8(&mut self, bytes: Vec<u8>) -> Result<BlobId, Refused> {
        let mut text = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(unchecked) => {
                self.holds.keeping.keep_buffer(unchecked.into_bytes(), self.most_kept_bytes);
                return Err(Refused::NotMade);
            }
        };
        let pin = match self.puts.pinned_utf8(&mut text, Maker::Actor(self.me)) {
            Ok(pin) => pin,
            Err(refused) => {
                self.holds.keeping.keep_buffer(text.into_bytes(), self.most_kept_bytes);
                return Err(refused);
            }
        };
        let id = pin.id();
        self.given.offered.push(pin.into());

        Ok(id)
    }

    /// Begins the child of other code `spawning` names, apart from the call under way, into what it asks for of its
    /// own, lent the call's seats and puts: kept for the turn that spawned it to take in. Answers as [`refusal`]
    /// writes it. A child the host gave no seat, or one it began already, is refused.
    pub(super) fn spawn(&mut self, spawning: &Spawning) -> u64 {
        let me = spawning.me();
        let is_given = self.given.seats.contains(&me.seat);
        let is_begun = self.given.births.iter().any(|(_, birth)| birth.is(me));
        if !is_given || is_begun {
            return refusal(&Refused::NotMade);
        }
        // Each reference in the config names a blob the guest may name, and its pin goes with the config.
        let mut refers = Vec::with_capacity(spawning.refs.len());
        for &at in &spawning.refs {
            let pin = spawning.config.get(at as usize..).and_then(blob_at).and_then(|blob| self.knows(blob));
            let Some(pin) = pin else {
                return refusal(&Refused::NotMade);
            };
            refers.push((at, pin));
        }
        let mut asked = Asked::writing(Arena::default(), Seats::default(), Puts::new(0, 0, 0), self.most_kept_bytes);
        // Each resource the config holds is handed to the child as it begins, from what its spawner holds: given by
        // it, as natively.
        let mut handed = Vec::with_capacity(spawning.carried.len());
        for &ticket in &spawning.carried {
            let Some((kept, was)) = self.holds.hand(ticket) else {
                self.put_back(&mut asked, &mut Keeping::default(), handed);
                return refusal(&Refused::NotMade);
            };
            asked.buffers_mut().gifts.push(Gift::loose(spawning.by(), kept));
            handed.push((ticket, was));
        }
        self.lend(&mut asked);
        let mut keeping = Keeping::default();
        let began = self.begin(spawning, &refers, &mut asked, &mut keeping);
        self.lend(&mut asked);
        let (birth, answer) = match began {
            BeginOutcome::Foreign { from, runs } => {
                self.given.handed.extend(handed.iter().map(|(ticket, _)| *ticket));
                (Foreign::Began { me, from, runs, asked, keeping }, 0)
            }
            BeginOutcome::Local => {
                self.put_back(&mut asked, &mut keeping, handed);
                return BEGIN_LOCAL;
            }
            BeginOutcome::Refused(refused) => {
                // A child that never began took nothing, so what it was handed goes back where it was, as natively
                // it never left its spawner's gifts.
                self.put_back(&mut asked, &mut keeping, handed);
                // The child never began, so neither did any it stood up: their seats go back, and the guest gives
                // back the child's own as it takes the spawn back.
                for below in asked.take_stood() {
                    self.seats.give_back(below.seated().seat);
                }
                let answer = refusal(&refused);
                (Foreign::Refused { asked, refused }, answer)
            }
        };
        self.given.births.push_back((spawning.turn, birth));

        answer
    }

    /// Puts back each resource in `handed` where it was, with the ticket it was handed under, out of what a refused
    /// child begun apart was handed, `asked`, and kept as it began, `keeping`.
    pub(super) fn put_back(&mut self, asked: &mut Asked, keeping: &mut Keeping, handed: Vec<(u64, Was)>) {
        for (ticket, was) in handed {
            let left = take_loose_ticket(&mut asked.buffers_mut().gifts, ticket);
            let kept = left.or_else(|| keeping.give_up_any(ticket).map(|(kept, _)| kept));
            if let Some(kept) = kept {
                self.holds.put_back(kept, was);
            }
        }
    }

    /// Swaps the call's seats and puts with `asked`'s: lends them to a child begun apart, and takes them back.
    pub(super) fn lend(&mut self, asked: &mut Asked) {
        let (seats, puts, _) = asked.lent();
        mem::swap(self.seats, seats);
        mem::swap(self.puts, puts);
    }

    /// Begins the child `spawning` names into `asked`, from the native type the program keeps of its kind, or the
    /// type of its blob, when that declares itself as the guest holds it: answers with its code, and the child. A
    /// reference the child reads to a sibling the guest stood up before it in the call is proven once the call's
    /// records name the sibling's type (ADR-0054).
    pub(super) fn begin(
        &mut self,
        spawning: &Spawning,
        refers: &[Pinning],
        asked: &mut Asked,
        keeping: &mut Keeping,
    ) -> BeginOutcome {
        match self.begin_inner(spawning, refers, asked, keeping) {
            Ok(outcome) => outcome,
            Err(refused) => BeginOutcome::Refused(refused),
        }
    }

    fn begin_inner(
        &mut self,
        spawning: &Spawning,
        refers: &[Pinning],
        asked: &mut Asked,
        keeping: &mut Keeping,
    ) -> Result<BeginOutcome, Refused> {
        let carried = &spawning.carried;
        let me = spawning.me();
        let path = &spawning.path;
        let above = Above::Elsewhere(spawning.by());
        let table = self.table;
        match spawning.from {
            Other::Linked => {
                let link = self.instances.links().get(&spawning.kind).ok_or(Refused::NotMade)?;
                let is_same = section::of(link.declared) == spawning.declared;
                if !is_same {
                    return Err(Refused::NotMade);
                }
                if let Some(by_declared) = table.declared(spawning.by().id) {
                    let stands = link.declared.admits(by_declared.id());
                    let listed = by_declared.spawns_target(link.declared);
                    if !(stands && listed) {
                        return Err(Refused::Unplaced);
                    }
                }
                let instances = &mut *self.instances;
                let defers = &mut Deferring { turn: spawning.turn, given: &mut *self.given };
                let birth =
                    Birth { me, path, above: &above, table, asked, instances, refers, keeping, carried, defers };

                Ok(BeginOutcome::Foreign {
                    from: aethereal_actor::Code::Linked(link.declared),
                    runs: (link.begin)(&spawning.config, birth)?,
                })
            }
            Other::Blob { engine, bits } | Other::Locked { engine, bits } => {
                let is_locked = matches!(spawning.from, Other::Locked { .. });
                // The guest spawns only from code it holds a reference to, as a native turn does.
                let pin = self.knows(BlobId::new(engine, bits)).ok_or(Refused::NotMade)?;
                let blob = pin.id();
                let codes = self.codes.upgrade().ok_or(Refused::NotMade)?;
                let (made, is_same) = codes
                    .read()
                    .ok()
                    .and_then(|codes| {
                        let (made, expected) = codes.get(&blob)?.of_kind_with_section(&spawning.kind)?;

                        Some((made, expected == spawning.declared.as_slice()))
                    })
                    .ok_or(Refused::NotMade)?;
                if !is_same {
                    return Err(Refused::NotMade);
                }
                if let Some(by_declared) = table.declared(spawning.by().id) {
                    let stands = made.declared.admits(by_declared.id());
                    let listed = by_declared.spawns_target(&made.declared);
                    if !(stands && listed) {
                        return Err(Refused::Unplaced);
                    }
                }
                if !is_locked && self.types.first().is_some_and(|own| own.blob == blob) {
                    return Ok(BeginOutcome::Local);
                }
                let guests = self.instances.guests();
                let instances = &mut *self.instances;
                let defers = &mut Deferring { turn: spawning.turn, given: &mut *self.given };
                let birth =
                    Birth { me, path, above: &above, table, asked, instances, refers, keeping, carried, defers };

                let begun = guests.begin(&pin, &made, &spawning.config, birth)?;
                let code = if is_locked {
                    aethereal_actor::Code::Locked(made)
                } else {
                    aethereal_actor::Code::Blob(made)
                };

                Ok(BeginOutcome::Foreign { from: code, runs: begun })
            }
        }
    }
}

impl Given {
    /// Whether it holds nothing.
    pub(super) fn is_empty(&self) -> bool {
        let no_seats = self.seats.is_empty();
        let no_births = self.births.is_empty();
        let no_offers = self.offered.is_empty();
        let none_handed = self.handed.is_empty();
        let none_relied = self.relied.is_empty();
        let none_vouched = self.vouched.is_empty();

        no_seats && no_births && no_offers && none_handed && none_relied && none_vouched
    }

    /// Whether the host gave the seat `seat` in the call.
    pub(super) fn gave(&self, seat: SeatNumber) -> bool {
        self.seats.contains(&seat)
    }

    /// Notes that the call's `turn`th turn asked, held by `by`, to rely on the actor `on` stands for for the protocol
    /// `written` holds, one [`Relying`] after another as [`Relying::to_bytes`] writes them, checked before as `checked`
    /// says: none when they lie outside the guest's memory. It is checked with the turn's records, once the children it
    /// spawned are known (ADR-0054).
    pub(super) fn note(&mut self, turn: u32, (by, on): (ActorId, ActorId), written: Option<&[u8]>, checked: Checked) {
        let wrote = match written {
            Some(written) => {
                let from = self.vouched_bytes.len();
                self.vouched_bytes.extend_from_slice(written);

                Wrote::Kept { from, to: self.vouched_bytes.len() }
            }
            None => Wrote::Outside,
        };

        self.vouched.push(Vouched { turn, by, on, wrote, checked });
    }

    /// A pin on the blob `blob`, when one was offered to the call.
    pub(super) fn offer(&self, blob: BlobId) -> Option<Bytes> {
        self.offered.iter().find(|offered| offered.id() == blob).cloned()
    }

    /// Notes that the guest took back the child in `seat`, whose seat went back to `seats`: when it is a child of
    /// other code that began, the seats of the children it stood up go back too, and only its lines are kept.
    pub(super) fn take_back(&mut self, seat: SeatNumber, seats: &mut Seats) {
        let at = self.births.iter().position(|(_, birth)| birth.is_in(seat));
        let taken = at.and_then(|at| Some((at, self.births.remove(at)?)));
        if let Some((at, (turn, Foreign::Began { mut asked, .. }))) = taken {
            for below in asked.take_stood() {
                seats.give_back(below.seated().seat);
            }
            self.births.insert(at, (turn, Foreign::TakenBack { asked }));
        }
    }

    /// Gives back with `give_back` every seat it holds, and those of the children each child of other code that
    /// began stood up, and lets go of every such child: what the call asked for is not handed to the engine.
    pub(super) fn give_back(&mut self, mut give_back: impl FnMut(SeatNumber)) {
        for seat in self.seats.drain(..) {
            give_back(seat);
        }
        for (_, birth) in self.births.drain(..) {
            if let Foreign::Began { mut asked, .. } = birth {
                for below in asked.take_stood() {
                    give_back(below.seated().seat);
                }
            }
        }
        self.offered.clear();
        self.handed.clear();
        self.relied.clear();
        self.relied_bytes.clear();
        self.vouched.clear();
        self.vouched_bytes.clear();
    }
}

/// What a child of other code begun apart for the `turn`th turn of a call into a guest defers the proof of a reference
/// it reads to: what the host gave the call, whose seats it reads and whose turn's records the proof is checked with
/// (ADR-0054).
pub(super) struct Deferring<'g> {
    turn: u32,
    given: &'g mut Given,
}

impl Defers for Deferring<'_> {
    fn gave(&self, seat: SeatNumber) -> bool {
        self.given.gave(seat)
    }

    fn defer(&mut self, held: (ActorId, ActorId), written: &[u8]) {
        self.given.note(self.turn, held, Some(written), Checked::Deferred);
    }
}

/// Outcome of attempting to begin a guest's child of other code on the host.
pub(super) enum BeginOutcome {
    Foreign { from: aethereal_actor::Code, runs: Box<dyn Runs> },
    Local,
    Refused(Refused),
}

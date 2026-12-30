//! Guest wasm instances, linear memory inbox/outbox marshalling, and blob/resource holdings.

use super::actor::Lives;
use super::answering::{Answering, Given};
use super::calls_out::{Checking, Lending, lending};
use super::replay::{carried_pins, count, handed_mail, lying, one_turn, record};
use super::{Code, NO_HANDLE};

use crate::wasm::{Cancelled, EpochCanceller, arm_epoch, ride_epochs};
use aethereal_actor::records::{
    self, Gone, Handed, HolderRecord, ItemHead, Kept, OutHead, PinRecord, Reread, Span, StoodRecord, TakenOver, Waited,
};
use aethereal_actor::{
    Asked, Asking, Batch, BlobId, Broke, Bytes, Cancels, Fault, Hosted, How, Item, Keeping, Loadable,
    Memory as InstanceMemory, Peeked, Refused, Runs, SeatNumber, Seated, SentAs, Upgrade, Why, holders,
};
use aethereal_data::{Budget, from_bytes, to_bytes};
use std::collections::BTreeMap;
use std::ptr::NonNull;
use wasmtime::{Memory, Store, TypedFunc};

/// One instance of a blob, a part's, and the calls its host makes of it.
pub(super) struct Instance {
    /// Its number among the instances its part has loaded, which no other of them takes: an actor of an instance a
    /// trap dropped is never run in one made after it under the same key (ADR-0015).
    pub(super) number: u64,
    pub(super) store: Store<Lending>,
    pub(super) memory: Memory,
    pub(super) inbox: TypedFunc<u32, u32>,
    pub(super) out: TypedFunc<(), u64>,
    pub(super) begin: TypedFunc<(u32, u64, u64, u32), u32>,
    pub(super) take_in: TypedFunc<(u32, u64, u64, u32), u32>,
    pub(super) take_out: TypedFunc<u32, u64>,
    pub(super) turns: TypedFunc<(u32, u32, u32, u64), u64>,
    pub(super) upgrade: TypedFunc<u32, u32>,
    pub(super) take_over: TypedFunc<(u32, u64, u64, u32), u64>,
    pub(super) reread: TypedFunc<(u32, u32), u64>,
    pub(super) pins: TypedFunc<(), u64>,
    pub(super) holders: TypedFunc<(), u64>,
    pub(super) end: TypedFunc<(u32, u32), u64>,
    pub(super) drop: TypedFunc<u32, ()>,
    /// Where the guest's inbox is, and how many bytes it has room for: asked for again only when it must grow.
    pub(super) inbox_at: usize,
    pub(super) inbox_room: usize,
    /// The actors that live in it: the part drops it when the last ends, and a trap in it ends them all.
    pub(super) actors: Vec<Seated>,
    /// The pins its actors hold on blobs: dropped with it, as a trap drops it (ADR-0014).
    pub(super) holdings: Holdings,
    /// The type the sender of each item of the batch handed in last sent it as, stamped at the send, by the item's
    /// place in the batch: kept for the call that runs the batch to answer its guest from, and its room kept for the
    /// next batch (ADR-0058).
    pub(crate) sent_as: Vec<SentAs>,
    /// Formatted Wasmtime trap detail recorded when a guest call traps so the host can log it before dropping the
    /// instance.
    pub last_trap: Option<String>,
}

/// The pins an instance's actors hold on blobs, by blob: how many references to each the instance holds, and one pin
/// of the engine's that keeps the blob while it holds any (ADR-0014). An instance's actors share one memory and trust
/// one another, so its references are counted together.
#[derive(Default)]
pub(super) struct Holdings {
    pub(super) blobs: BTreeMap<BlobId, Holding>,
}

/// How many references to one blob an instance holds, and the pin that keeps the blob for them.
pub(super) struct Holding {
    pub(super) pin: Bytes,
    pub(super) count: u64,
}

/// A child of other code its host was asked to begin for a guest, apart from the guest's turn, which takes in what
/// its `begin` asked for when it is handed back (ADR-0015).
pub(super) enum Foreign {
    /// It began, from `from`, run by `runs`, keeping `keeping`, and its `begin` asked for what is in `asked`.
    Began { me: Seated, from: aethereal_actor::Code, runs: Box<dyn Runs>, asked: Asked, keeping: Keeping },
    /// It was refused so: of what its `begin` asked for, only the lines in `asked` are kept.
    Refused { asked: Asked, refused: Refused },
    /// It began, and the guest took it back, as the `begin` that spawned it was refused: only the lines in `asked`
    /// are kept.
    TakenBack { asked: Asked },
}

impl Holdings {
    /// A pin on the blob `blob`, when the instance holds a reference to it.
    pub(super) fn pin(&self, blob: BlobId) -> Option<Bytes> {
        self.blobs.get(&blob).map(|holding| holding.pin.clone())
    }

    /// Takes in `changes`, what a call into the instance changed of its references to blobs, a pin on a blob it held
    /// none of taken from `offered`: false when one names a blob the instance held no reference to and none was
    /// offered, or drops more than it holds, as its code then came by an id it was not given (ADR-0014).
    pub(super) fn change(&mut self, changes: impl IntoIterator<Item = PinRecord>, offered: &[Bytes]) -> bool {
        for PinRecord { blob, by } in changes {
            let had = self.blobs.get(&blob).map_or(0, |holding| holding.count);
            let Some(count) = had.checked_add_signed(by) else {
                return false;
            };
            match (had, count) {
                (_, 0) => {
                    self.blobs.remove(&blob);
                }
                (0, _) => {
                    let Some(pin) = offered.iter().find(|offered| offered.id() == blob) else {
                        return false;
                    };
                    self.blobs.insert(blob, Holding { pin: pin.clone(), count });
                }
                _ => {
                    if let Some(holding) = self.blobs.get_mut(&blob) {
                        holding.count = count;
                    }
                }
            }
        }

        true
    }
}

impl Foreign {
    /// Whether it is the child `me` that began.
    pub(super) fn is(&self, me: Seated) -> bool {
        matches!(self, Self::Began { me: began, .. } if *began == me)
    }

    /// Whether it is the child in `seat` that began.
    pub(super) fn is_in(&self, seat: SeatNumber) -> bool {
        matches!(self, Self::Began { me, .. } if me.seat == seat)
    }

    /// The code of the child in `seat`, when it is that child and it began.
    pub(super) fn code_in(&self, seat: SeatNumber) -> Option<aethereal_actor::Code> {
        match self {
            Self::Began { me, from, .. } if me.seat == seat => Some(from.clone()),
            _ => None,
        }
    }

    /// The fault its `begin` returned, when it was refused for one.
    pub(super) fn fault(&self) -> Option<Fault> {
        match self {
            Self::Refused { refused: Refused::Began(fault), .. } => Some(fault.clone()),
            _ => None,
        }
    }

    /// Hands it to `hosted`, the turn that spawned it: what its `begin` asked for and the child when it began, and only
    /// the lines it logged otherwise. Nothing when the turn spawned no such child.
    pub(super) fn hand(self, hosted: &mut Hosted<'_>) -> Option<()> {
        match self {
            Self::Began { me, runs, asked, keeping, .. } => hosted.take_in(me, asked, runs, keeping),
            Self::Refused { asked, .. } | Self::TakenBack { asked } => {
                hosted.take_lines(&asked);
                Some(())
            }
        }
    }
}

impl Loadable for Instance {
    fn memory(&self) -> InstanceMemory {
        let Some(first) = self.actors.first() else {
            return InstanceMemory::Uncounted;
        };
        let bytes = u64::try_from(self.memory.data_size(&self.store)).unwrap_or(u64::MAX);
        let actors = u32::try_from(self.actors.len()).unwrap_or(u32::MAX);

        InstanceMemory::Guest { bytes, actors, first: *first }
    }
}

impl Instance {
    /// A new instance of `code`, numbered `number` among its part's, whose reads of mail, config, and state allocate at
    /// most `read_limit` bytes, as the engine's do.
    ///
    /// # Panics
    ///
    /// Panics when the code cannot be instantiated, which its checks as it entered rule out.
    pub(super) fn load(code: &Code, read_limit: usize, number: u64) -> Self {
        let mut store = Store::new(code.module.module().engine(), Lending::Between);
        // An instance runs on through every tick of its engine's epoch but while a blocking turn's call that is asked to
        // stop runs in it, which [`stoppable`] arms it for.
        ride_epochs(&mut store);
        let Ok(instance) = code.module.instantiate(&mut store) else {
            panic!("guest code that entered is instantiated");
        };
        let memory = instance.get_memory(&mut store, "memory");
        let inbox = instance.get_typed_func(&mut store, "aethereal_inbox");
        let out = instance.get_typed_func(&mut store, "aethereal_out");
        let begin = instance.get_typed_func(&mut store, "aethereal_begin");
        let take_in = instance.get_typed_func(&mut store, "aethereal_take_in");
        let take_out = instance.get_typed_func(&mut store, "aethereal_take_out");
        let turns = instance.get_typed_func(&mut store, "aethereal_turns");
        let pins = instance.get_typed_func(&mut store, "aethereal_pins");
        let end = instance.get_typed_func(&mut store, "aethereal_end");
        let drop = instance.get_typed_func(&mut store, "aethereal_drop");
        let limit = instance.get_typed_func::<u32, ()>(&mut store, "aethereal_read_limit");
        let upgrade = instance.get_typed_func(&mut store, "aethereal_upgrade");
        let take_over = instance.get_typed_func(&mut store, "aethereal_take_over");
        let reread = instance.get_typed_func(&mut store, "aethereal_reread");
        let (Some(memory), Ok(inbox), Ok(out), Ok(begin), Ok(take_in), Ok(take_out), Ok(turns), Ok(pins), Ok(end)) =
            (memory, inbox, out, begin, take_in, take_out, turns, pins, end)
        else {
            panic!("guest code that entered has its exports");
        };
        let (Ok(drop), Ok(holders)) = (drop, instance.get_typed_func(&mut store, "aethereal_holders")) else {
            panic!("guest code that entered has its exports");
        };
        let (Ok(upgrade), Ok(take_over), Ok(reread)) = (upgrade, take_over, reread) else {
            panic!("guest code that entered has its exports");
        };
        // A limit past what a guest's memory can address holds it to that memory.
        let read_limit = u32::try_from(read_limit).unwrap_or(u32::MAX);
        let Ok(()) = limit.and_then(|limit| limit.call(&mut store, read_limit)) else {
            panic!("guest code that entered takes its read limit");
        };

        Self {
            number,
            store,
            memory,
            inbox,
            out,
            begin,
            take_in,
            take_out,
            turns,
            upgrade,
            take_over,
            reread,
            pins,
            holders,
            end,
            drop,
            inbox_at: 0,
            inbox_room: 0,
            actors: Vec::new(),
            holdings: Holdings::default(),
            sent_as: Vec::new(),
            last_trap: None,
        }
    }
}

impl Instance {
    /// Runs the `begin` of the `of`th type the code makes, for `me`, from `handed`, its segment's naming and config,
    /// its calls out answered from `answering`: the handle the guest keeps the actor under, and the head of what it
    /// asked for.
    ///
    /// # Errors
    ///
    /// Why the call broke.
    pub(super) fn begin(
        &mut self,
        of: u32,
        me: Seated,
        handed: &[u8],
        answering: &mut Answering<'_>,
    ) -> Result<(u32, OutHead), Broke> {
        let len = self.write_inbox(handed);
        let Self { store, memory, begin, out, last_trap, .. } = self;
        let handle = lending((&mut *store, *memory), answering, |store| {
            begin.call(store, (of, me.id.bits(), me.seat.number(), len))
        });
        let handle = record_trap(handle, last_trap)?;
        let out = record_trap(out.call(&mut *store, ()), last_trap)?;
        let wrote = self.out_head(out).and_then(one_turn)?;

        Ok((handle, wrote))
    }

    /// Takes the actor the guest keeps under `handle` out of the instance: where it stands and its state, as the guest
    /// wrote them, and a pin on each blob they refer to, which the instance no longer counts.
    ///
    /// # Errors
    ///
    /// Why the call broke: [`Broke::Garbled`] too when it wrote nothing, as it held no such actor or its state did
    /// not encode.
    pub(super) fn take_out(&mut self, handle: u32) -> Result<Lives, Broke> {
        let out = record_trap(self.take_out.call(&mut self.store, handle), &mut self.last_trap)?;
        let state = self.written(out)?;
        let is_written = !state.is_empty();
        if !is_written {
            return Err(Broke::Garbled);
        }
        let state = state.to_vec();
        let carried = carried_pins(&state, &self.holdings, &[])?;
        self.holders(&[])?;
        let pins = self.pins()?;
        let is_honest = self.holdings.change(pins, &[]);
        if !is_honest {
            return Err(Broke::Forged);
        }

        Ok(Lives::Out { state, carried })
    }

    /// Takes `me`, an actor of the `of`th type the code makes, into the instance from `state`, its path and state as
    /// the guest that took it out wrote them, the references in them to the blobs `carried` pins: the handle the guest
    /// keeps it under.
    ///
    /// # Errors
    ///
    /// Why the call broke: [`Broke::Garbled`] too when the guest did not take the actor in, as its state did not read
    /// back.
    pub(super) fn take_in(&mut self, of: u32, me: Seated, state: &[u8], carried: &[Bytes]) -> Result<u32, Broke> {
        let len = self.write_inbox(state);
        let handle = self.take_in.call(&mut self.store, (of, me.id.bits(), me.seat.number(), len));
        let handle = record_trap(handle, &mut self.last_trap)?;
        self.holders(&[me])?;
        let pins = self.pins()?;
        let is_honest = self.holdings.change(pins, carried);
        if !is_honest {
            return Err(Broke::Forged);
        }
        let is_taken = handle != NO_HANDLE;
        if !is_taken {
            return Err(Broke::Garbled);
        }

        Ok(handle)
    }

    /// What the actor the guest keeps under `handle` answers, asked whether to move onto its kind's head in a call with
    /// no turn (ADR-0054).
    ///
    /// # Errors
    ///
    /// Why the call broke: [`Broke::Garbled`] too when it answered neither, as it holds no such actor.
    pub(super) fn upgrade(&mut self, handle: u32) -> Result<Upgrade, Broke> {
        let answer = record_trap(self.upgrade.call(&mut self.store, handle), &mut self.last_trap)?;

        match answer {
            0 => Ok(Upgrade::Later),
            1 => Ok(Upgrade::Now),
            _ => Err(Broke::Garbled),
        }
    }

    /// Builds `me`, an actor of the `of`th type the code makes, in the instance from the state another version of its
    /// code left: that version's state schema, as it is written, and the state as that version took it out, the
    /// references in it to the blobs `carried` pins, its new type's `take_over` handed its portable form. The handle
    /// the guest keeps it under, or the reason it was refused, read within `read_limit` bytes (ADR-0054).
    ///
    /// # Errors
    ///
    /// Why the call broke: a trap in `take_over` among them.
    pub(super) fn take_over(
        &mut self,
        of: u32,
        me: Seated,
        (schema, state): (&[u8], &[u8]),
        carried: &[Bytes],
        read_limit: usize,
    ) -> Result<Result<u32, String>, Broke> {
        let handed: Vec<u8> = count(schema.len()).to_le_bytes().iter().chain(schema).chain(state).copied().collect();
        let len = self.write_inbox(&handed);
        let out = self.take_over.call(&mut self.store, (of, me.id.bits(), me.seat.number(), len));
        let out = record_trap(out, &mut self.last_trap)?;
        let taken = from_bytes::<TakenOver>(self.written(out)?, &mut Budget::new(read_limit));
        let taken = taken.map_err(|_| Broke::Garbled)?;
        self.holders(&[me])?;
        let pins = self.pins()?;
        let is_honest = self.holdings.change(pins, carried);
        if !is_honest {
            return Err(Broke::Forged);
        }
        let built = match taken {
            TakenOver::Taken { handle } => Ok(handle),
            TakenOver::Refused { reason } => Err(reason),
        };

        Ok(built)
    }

    /// Reads again what `me`, the actor the guest keeps under `handle`, holds, as its code reads it: its state, and the
    /// context of each of `asks`, the asks it still waits on, each protocol reference proven as `checking` proves it,
    /// read within `read_limit` bytes (ADR-0054). The ticket of each handle they hold, or why they did not read.
    ///
    /// # Errors
    ///
    /// Why the call broke: a trap in the read among them.
    pub(super) fn reread(
        &mut self,
        (handle, me): (u32, Seated),
        asks: &[&Asking],
        checking: &mut Checking<'_>,
        read_limit: usize,
    ) -> Result<Result<Vec<u64>, String>, Broke> {
        let waited: Vec<Waited> = asks
            .iter()
            .map(|asking| {
                let mut context = Vec::new();
                let pins = asking.context.pins().iter().map(Bytes::id);
                records::write_carried(&mut context, asking.context.bytes(), pins);
                Waited { count: asking.count, answer: asking.answer, context }
            })
            .collect();
        let handed = to_bytes(&waited).map_err(|_| Broke::Garbled)?;
        let len = self.write_inbox(&handed);
        let Self { store, memory, reread, .. } = self;
        *store.data_mut() = Lending::Moving { checking: NonNull::from(checking).cast(), memory: *memory };
        let out = reread.call(&mut *store, (handle, len));
        *store.data_mut() = Lending::Between;
        let out = record_trap(out, &mut self.last_trap)?;
        let reread = from_bytes::<Reread>(self.written(out)?, &mut Budget::new(read_limit));
        let reread = reread.map_err(|_| Broke::Garbled)?;
        self.holders(&[me])?;
        let pins = self.pins()?;
        let offered: Vec<Bytes> = asks.iter().flat_map(|asking| asking.context.pins()).cloned().collect();
        let is_honest = self.holdings.change(pins, &offered);
        if !is_honest {
            return Err(Broke::Forged);
        }
        let read = match reread {
            Reread::Held { tickets } => Ok(tickets),
            Reread::Refused { reason } => Err(reason),
        };

        Ok(read)
    }

    /// Runs the closing turn of the actor the guest keeps under `handle`, which runs as `why` says, its calls out
    /// answered from `answering`: the head of what it asked for.
    ///
    /// # Errors
    ///
    /// Why the call broke.
    pub(super) fn end(&mut self, handle: u32, why: Why, answering: &mut Answering<'_>) -> Result<OutHead, Broke> {
        let Self { store, memory, end, last_trap, .. } = self;
        let out = lending((store, *memory), answering, |store| end.call(store, (handle, records::why_code(why))));
        let out = record_trap(out, last_trap)?;

        self.out_head(out).and_then(one_turn)
    }

    /// Drops the actor the guest keeps under `handle`, with no closing turn, which drops its state and its references,
    /// and takes in what that changed of the instance's pins.
    pub(super) fn drop_actor(&mut self, handle: u32) {
        let dropped = self.drop.call(&mut self.store, handle);
        let pins = dropped.map_err(|_| Broke::Trapped).and_then(|()| self.holders(&[])).and_then(|()| self.pins());
        if let Ok(pins) = pins {
            self.holdings.change(pins, &[]);
        }
    }

    /// What the guest's last call changed of its references to blobs, asked of it after a call that writes no other
    /// records.
    ///
    /// # Errors
    ///
    /// Why the call broke.
    pub(super) fn pins(&mut self) -> Result<Vec<PinRecord>, Broke> {
        let out = self.pins.call(&mut self.store, ()).map_err(|_| Broke::Trapped)?;
        let pins = self.written(out)?.chunks(PinRecord::BYTES).map(PinRecord::read);

        pins.collect::<Option<_>>().ok_or(Broke::Garbled)
    }

    /// The bytes a call wrote in the guest's memory, where `out` says they lie: its address in the high 32 bits, and
    /// its length in the low.
    ///
    /// # Errors
    ///
    /// [`Broke::Garbled`] when they do not lie in its memory.
    pub(super) fn written(&self, out: u64) -> Result<&[u8], Broke> {
        let at = u32::try_from(out >> 32).unwrap_or(u32::MAX);
        let len = u32::try_from(out & u64::from(u32::MAX)).unwrap_or(u32::MAX);
        let span = Span { at, len };

        lying(self.memory.data(&self.store), span).ok_or(Broke::Garbled)
    }

    /// Takes into `holdings` what the call that wrote `wrote` changed of the instance's references to blobs, a
    /// reference to a blob it held none of allowed when `given` offered it.
    ///
    /// # Errors
    ///
    /// [`Broke::Forged`] when the guest named a blob it was not given, and [`Broke::Garbled`] when the records do not
    /// read back.
    pub(super) fn take_pins(&self, wrote: &OutHead, holdings: &mut Holdings, given: &Given) -> Result<(), Broke> {
        // Most calls change no reference to a blob.
        if wrote.pins == 0 {
            return Ok(());
        }
        let data = self.memory.data(&self.store);
        let pins = (0..wrote.pins).map(|index| PinRecord::read(record(data, wrote.pins_at, index, PinRecord::BYTES)?));
        let pins: Vec<PinRecord> = pins.collect::<Option<_>>().ok_or(Broke::Garbled)?;
        let is_honest = holdings.change(pins, &given.offered);
        if !is_honest {
            return Err(Broke::Forged);
        }

        Ok(())
    }

    /// Takes in what the call that wrote `wrote` changed of how many values hold its actors' debts (ADR-0017).
    ///
    /// # Errors
    ///
    /// [`Broke::Garbled`] when the records do not read back.
    #[inline]
    pub(super) fn take_holders(&self, wrote: &OutHead, also: &[Seated]) -> Result<(), Broke> {
        // Most calls make, write and drop no held request.
        if wrote.holders == 0 {
            return Ok(());
        }
        self.take_written_holders(wrote, also)
    }

    /// As [`Self::take_holders`], for a call that wrote some. Kept out of line, as most write none.
    #[cold]
    #[inline(never)]
    pub(super) fn take_written_holders(&self, wrote: &OutHead, also: &[Seated]) -> Result<(), Broke> {
        let data = self.memory.data(&self.store);
        let records = (0..wrote.holders)
            .map(|index| HolderRecord::read(record(data, wrote.holders_at, index, HolderRecord::BYTES)?));
        let records: Vec<HolderRecord> = records.collect::<Option<_>>().ok_or(Broke::Garbled)?;
        self.let_go(records, also);

        Ok(())
    }

    /// Takes in what the guest's last call changed of how many values hold its actors' debts, asked of it after a call
    /// that writes no other records (ADR-0017).
    ///
    /// # Errors
    ///
    /// Why the call broke.
    pub(super) fn holders(&mut self, also: &[Seated]) -> Result<(), Broke> {
        let out = self.holders.call(&mut self.store, ()).map_err(|_| Broke::Trapped)?;
        let records = self.written(out)?.chunks(HolderRecord::BYTES).map(HolderRecord::read);
        let records: Vec<HolderRecord> = records.collect::<Option<_>>().ok_or(Broke::Garbled)?;
        self.let_go(records, also);

        Ok(())
    }

    /// Notes each of `records` whose debt is one of the instance's actors', or of `also`, as a native held request's
    /// changes are noted. A guest's code says nothing of another code's debts, so the rest are passed over, as natively
    /// a change to a debt of an actor in another part is (ADR-0017).
    pub(super) fn let_go(&self, records: Vec<HolderRecord>, also: &[Seated]) {
        for HolderRecord { owed, by } in records {
            let is_ours = self.actors.contains(&owed.holder) || also.contains(&owed.holder);
            if is_ours {
                holders::change(owed, by);
            }
        }
    }

    /// Offers to the batch's turns a pin on each blob each child the call that wrote `wrote` took out of the instance
    /// refers to, from `holdings`, the instance's as the call began, or `given`'s offers.
    ///
    /// # Errors
    ///
    /// [`Broke::Forged`] when the instance held no reference to one, and [`Broke::Garbled`] when the records do not
    /// read back.
    pub(super) fn offer_taken_out(&self, wrote: &OutHead, holdings: &Holdings, given: &mut Given) -> Result<(), Broke> {
        // Most calls stand up no child.
        let stood = (wrote.watches_at.saturating_sub(wrote.stood_at)) as usize / StoodRecord::BYTES;
        if stood == 0 {
            return Ok(());
        }
        let data = self.memory.data(&self.store);
        for index in 0..count(stood) {
            let stood = record(data, wrote.stood_at, index, StoodRecord::BYTES).and_then(StoodRecord::read);
            let Kept::Out { state } = stood.ok_or(Broke::Garbled)?.held else {
                continue;
            };
            let carried = carried_pins(lying(data, state).ok_or(Broke::Garbled)?, holdings, &given.offered)?;
            given.offered.extend(carried);
        }

        Ok(())
    }

    /// Writes the items of `batch` straight into the guest's inbox, each an [`ItemHead`] and then its bytes, adds to
    /// `offered` a pin on each blob an item refers to, and answers with how many items and how many bytes.
    pub(super) fn hand_in(&mut self, batch: &dyn Batch, offered: &mut Vec<Bytes>) -> (u32, u32) {
        let mut items = 0;
        let mut len = 0;
        // What each ending's fault is written in, as few items are.
        let mut failed = Vec::new();
        self.sent_as.clear();
        batch.each(&mut |peeked| {
            peeked.item.pinned().each(|_, pin| offered.push(pin.clone()));
            items += 1;
            // The guest asks of an item's sender by the item's place in the batch, so an ending, which no actor sent as
            // mail, keeps its place as the engine's own.
            let sent_as = match &peeked.item {
                Item::Mail(mail) | Item::Answer { mail, .. } | Item::Unanswered { mail, .. } => {
                    mail.sender_type().stamped().cloned().unwrap_or(SentAs::Engine)
                }
                Item::Ended(_) => SentAs::Engine,
            };
            self.sent_as.push(sent_as);
            let (handed, bytes) = match &peeked.item {
                Item::Mail(mail) => (handed_mail(mail.kind(), peeked.tie, peeked.due), mail.bytes()),
                Item::Ended(ended) => match ended.how() {
                    How::Closed => (Handed::Ended(Gone::Closed), &[][..]),
                    How::Failed(fault) => {
                        failed.clear();
                        records::write_fault(&mut failed, fault);
                        (Handed::Ended(Gone::Failed), &failed[..])
                    }
                    How::Earlier => (Handed::Ended(Gone::Earlier), &[][..]),
                },
                Item::Answer { .. } | Item::Unanswered { .. } => {
                    len = self.hand_in_filed(&peeked, len, offered);
                    return;
                }
            };
            let head = ItemHead { handed, source: peeked.source, chain: peeked.chain, len: count(bytes.len()) };
            let at = len;
            len += ItemHead::BYTES + bytes.len();
            self.make_room(len);
            let inbox = &mut self.memory.data_mut(&mut self.store)[self.inbox_at..];
            inbox[at..at + ItemHead::BYTES].copy_from_slice(&head.to_bytes());
            inbox[at + ItemHead::BYTES..len].copy_from_slice(bytes);
        });

        (items, count(len))
    }

    /// Writes `peeked`, what became of a request, into the guest's inbox at `at`, its [`ItemHead`], its mail's bytes
    /// and then the context its asker kept for it, adds to `offered` a pin on each blob the context refers to, and
    /// answers with where it ends (ADR-0014, ADR-0017). Kept out of line, as most items are mail.
    #[cold]
    #[inline(never)]
    pub(super) fn hand_in_filed(&mut self, peeked: &Peeked<'_>, at: usize, offered: &mut Vec<Bytes>) -> usize {
        let (mail, asking) = match &peeked.item {
            Item::Answer { mail, asking } | Item::Unanswered { mail, asking } => (mail, asking),
            Item::Mail(_) | Item::Ended(_) => return at,
        };
        // The context goes in with the blob of each reference it holds, as a state taken in does, and the call is
        // offered their pins, as the guest takes references of its own to them.
        let mut context = Vec::new();
        let pins = asking.context.pins();
        records::write_carried(&mut context, asking.context.bytes(), pins.iter().map(Bytes::id));
        offered.extend(pins.iter().cloned());
        let (request, len, due) = (asking.count, count(context.len()), asking.due);
        let handed = match &peeked.item {
            Item::Answer { .. } => Handed::Answer { kind: mail.kind(), request, context: len, due },
            _ => Handed::Unanswered { answer: asking.answer, request, context: len, due },
        };
        let bytes = mail.bytes();
        let item_len = bytes.len() + context.len();
        let head = ItemHead { handed, source: peeked.source, chain: peeked.chain, len: count(item_len) };
        let (bytes_at, context_at, len) =
            (at + ItemHead::BYTES, at + ItemHead::BYTES + bytes.len(), at + ItemHead::BYTES + item_len);
        self.make_room(len);
        let inbox = &mut self.memory.data_mut(&mut self.store)[self.inbox_at..];
        inbox[at..bytes_at].copy_from_slice(&head.to_bytes());
        inbox[bytes_at..context_at].copy_from_slice(bytes);
        inbox[context_at..len].copy_from_slice(&context);

        len
    }

    /// Copies `bytes` into the guest's inbox, and answers with how many there are.
    pub(super) fn write_inbox(&mut self, bytes: &[u8]) -> u32 {
        self.make_room(bytes.len());
        self.memory.data_mut(&mut self.store)[self.inbox_at..][..bytes.len()].copy_from_slice(bytes);

        count(bytes.len())
    }

    /// Makes the guest's inbox hold at least `len` bytes, keeping what it holds: at least twice its room when it grows,
    /// so a batch that writes item after item asks for room only now and then.
    pub(super) fn make_room(&mut self, len: usize) {
        let short = self.inbox_room < len;
        if !short {
            return;
        }
        let room = len.max(2 * self.inbox_room).max(256);
        let Ok(at) = self.inbox.call(&mut self.store, count(room)) else {
            panic!("a guest makes room for what it is handed");
        };
        self.inbox_at = at as usize;
        self.inbox_room = room;
    }

    /// The head of what the guest's last call asked for, which `out` says where it lies.
    ///
    /// # Errors
    ///
    /// [`Broke::Garbled`] when it does not read back.
    pub(super) fn out_head(&self, out: u64) -> Result<OutHead, Broke> {
        OutHead::read(self.written(out)?).ok_or(Broke::Garbled)
    }
}

/// Makes `call` into the instance whose store is `store`, stopped apart from the guest's code once `cancels` asks the
/// blocking turn it runs to stop: the store is armed for the call alone, its engine's epoch moved by the stop, so the
/// code traps at its next loop head or function entry, and the call breaks [`Broke::Cancelled`] (ADR-0071, ADR-0072).
/// Once it returns, the store rides its engine's epochs again, so a stop asked of a turn that has ended stops none of
/// the calls after it. A call no one can stop, a sync turn's, runs as it is.
///
/// # Errors
///
/// Why the call broke: [`Broke::Cancelled`] when it was stopped, and [`Broke::Trapped`] for any other trap.
pub(super) fn stoppable<R>(
    store: &mut Store<Lending>,
    cancels: Option<&dyn Cancels>,
    last_trap: &mut Option<String>,
    call: impl FnOnce(&mut Store<Lending>) -> wasmtime::Result<R>,
) -> Result<R, Broke> {
    let Some(cancels) = cancels else {
        return record_trap(call(store), last_trap);
    };
    let canceller = EpochCanceller::new(store.engine());
    // A fresh canceller has not cancelled, so the store is armed; the turn's stop, asked already or asked later, is
    // what cancels it, at once as it is registered when it was asked already.
    if arm_epoch(store, &canceller).is_err() {
        ride_epochs(store);
        return Err(Broke::Cancelled);
    }
    let stops = canceller.clone();
    cancels.on_cancel(Box::new(move || stops.cancel()));
    let called = call(store);
    ride_epochs(store);

    called.map_err(|error| broke_by(&error, last_trap))
}

/// Records the formatted Wasmtime trap message into `last_trap` and maps `Err` to [`Broke::Trapped`].
fn record_trap<R>(result: wasmtime::Result<R>, last_trap: &mut Option<String>) -> Result<R, Broke> {
    result.map_err(|error| {
        *last_trap = Some(format_trap(&error));
        Broke::Trapped
    })
}

/// Why a call that returned `error` broke: stopped, when its canceller unwound it, and trapped otherwise.
fn broke_by(error: &wasmtime::Error, last_trap: &mut Option<String>) -> Broke {
    let is_stopped = error.downcast_ref::<Cancelled>().is_some();
    if is_stopped {
        return Broke::Cancelled;
    }
    *last_trap = Some(format_trap(error));

    Broke::Trapped
}

/// Formats a concise Wasmtime trap message with the root trap cause first, followed by the backtrace, bounded for
/// actor logs so log truncation never drops the underlying trap reason (such as `call stack exhausted`).
fn format_trap(error: &wasmtime::Error) -> String {
    const MAX_TRAP_BYTES: usize = 1024;
    let cause = error.root_cause().to_string();
    let raw = format!("guest wasm trap: {cause}\n{error:?}");
    if raw.len() <= MAX_TRAP_BYTES {
        return raw;
    }
    let mut end = MAX_TRAP_BYTES.saturating_sub(3);
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &raw[..end])
}

#[cfg(test)]
mod trap_tests {
    use super::format_trap;
    use wasmtime::{Config, Engine, Module, Store};

    #[test]
    fn format_trap_puts_root_cause_before_truncated_backtrace() {
        // Catches `format_trap` formatting `{error:?}` before the root cause, which caused 1024-byte log truncation
        // to cut off `wasm trap: call stack exhausted` at the bottom of deep backtraces.
        let mut config = Config::new();
        config.max_wasm_stack(64 << 10);
        let engine = Engine::new(&config).unwrap_or_else(|error| panic!("engine: {error:#}"));
        // Minimal WebAssembly binary: `(module (func (export "recurse") call 0))`.
        let wasm: &[u8] = &[
            0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic + version
            0x01, 0x04, 0x01, 0x60, 0x00, 0x00, // type section: () -> ()
            0x03, 0x02, 0x01, 0x00, // function section: func 0 -> type 0
            0x07, 0x0b, 0x01, 0x07, b'r', b'e', b'c', b'u', b'r', b's', b'e', 0x00, 0x00, // export "recurse"
            0x0a, 0x06, 0x01, 0x04, 0x00, 0x10, 0x00, 0x0b, // code section: call 0; end
        ];
        let module = Module::new(&engine, wasm).unwrap_or_else(|error| panic!("module: {error:#}"));
        let mut store = Store::new(&engine, ());
        let instance =
            wasmtime::Instance::new(&mut store, &module, &[]).unwrap_or_else(|error| panic!("instance: {error:#}"));
        let func =
            instance.get_typed_func::<(), ()>(&mut store, "recurse").unwrap_or_else(|error| panic!("func: {error:#}"));
        let error = func.call(&mut store, ()).expect_err("unbounded recursion must exhaust stack");
        let formatted = format_trap(&error);
        assert!(formatted.len() <= 1024, "trap message must stay within 1024-byte actor log bound");
        assert!(
            formatted.starts_with("guest wasm trap: "),
            "trap message must keep `guest wasm trap: ` prefix, got: {formatted}"
        );
        let first_line = formatted.lines().next().unwrap_or("");
        assert!(
            first_line.contains("call stack exhausted"),
            "trap root cause must appear on the first line before backtrace truncation, got: {first_line}"
        );
    }
}

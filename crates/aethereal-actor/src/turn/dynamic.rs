//! Actor-type-erased turn handles for runtime-defined actors such as Quine guests (ADR-0066).
//!
//! Static Rust actors use [`Turn`](crate::Turn), [`Beginning`](crate::Beginning), and [`Ending`](crate::Ending), which
//! check sends and answers against compile-time Rust types. A runtime-defined actor (loaded through
//! `aethereal_actor::guest::Type::dynamic`) carries its wire [`Declared`] descriptor at runtime and emits pre-encoded
//! ADR-0002 bytes through [`DynamicBeginning`], [`DynamicTurn`], and [`DynamicEnding`], reusing [`Seat`] and the host's
//! guest runtime checks identically.

#[cfg(feature = "guest")]
use super::asked::{Above, Asked};
#[cfg(feature = "std")]
use super::refused::Refused;
use super::seat::{Owing, Replying, Seat};
use super::{Chain, Closing, Turning, Why};
use crate::{
    Actors, Asking, Awaited, Declared, Due, ErasedActorRef, Fault, Instances, Level, Mail, NotOwed, Owed, Owes, Seated,
    Tie, Time, WallTime, What, Within, Written,
};
#[cfg(feature = "std")]
use crate::{Bytes, Utf8};
#[cfg(feature = "guest")]
use crate::{Keeps, Table};
use aethereal_data::{ActorPath, DecodeError, EncodeError, KindId, Reader, Writer};
#[cfg(feature = "std")]
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

/// Context lent to a dynamic actor's `begin` call (ADR-0066).
pub struct DynamicBeginning<'a> {
    seat: Seat<'a>,
    instances: &'a mut Instances,
}

#[cfg(feature = "guest")]
impl<'a> DynamicBeginning<'a> {
    /// Opens a dynamic `begin` context over `declared`.
    #[allow(clippy::too_many_arguments, reason = "mirrors Beginning::beneath for dynamic guest actors")]
    pub(crate) fn new(
        declared: &'static Declared,
        me: Seated,
        path: &'a ActorPath,
        above: Above,
        table: &'a dyn Table,
        asked: &'a mut Asked,
        instances: &'a mut Instances,
        keeps: Keeps<'a>,
    ) -> Self {
        let (keeps, _, held) = keeps.split(asked.most_kept_bytes);
        let seat = Seat {
            me,
            path,
            above,
            table,
            made: &(),
            asked,
            keeps,
            held,
            sent: 0,
            sent_before: 0,
            declared,
            owing: Owing::NOTHING,
            due: Due::Never,
        };

        Self { seat, instances }
    }
}

impl DynamicBeginning<'_> {
    /// This actor's erased reference.
    #[must_use]
    pub const fn me(&self) -> ErasedActorRef {
        self.seat.me()
    }

    /// This actor's path in the tree.
    #[must_use]
    pub const fn path(&self) -> &ActorPath {
        self.seat.path
    }

    /// Maximum decode byte budget configured for this instance.
    #[must_use]
    pub const fn read_limit(&self) -> usize {
        self.instances.read_limit()
    }

    /// Appends a log line at `level`.
    pub fn log(&mut self, level: Level, text: impl fmt::Display) {
        self.seat.logger().log(level, text);
    }

    /// Encodes a message of `kind` with `write` over an [`Actors`] writer and sends it as a tell to `to`.
    ///
    /// # Errors
    ///
    /// Why encoding or carrying the message failed.
    pub fn send_with(
        &mut self,
        to: ErasedActorRef,
        kind: KindId,
        write: impl FnOnce(&mut Writer<'_, Actors>) -> Result<(), EncodeError>,
    ) -> Result<(), EncodeError> {
        let target = to.seated();
        let is_like_last = self.seat.last_send().is_some_and(|(last, prev)| last == target && prev == kind);

        self.seat.write_with_after(target, kind, write, is_like_last, Tie::TELL, Due::Never)
    }

    /// Sends pre-encoded ADR-0002 bytes of kind `kind` as a tell to `to`.
    ///
    /// # Errors
    ///
    /// Why queueing the message failed.
    pub fn send_raw(&mut self, to: ErasedActorRef, kind: KindId, raw: &[u8]) -> Result<(), EncodeError> {
        self.send_with(to, kind, |out| {
            out.bytes().extend_from_slice(raw);
            Ok(())
        })
    }

    /// Encodes a request of `kind` with `write` and its wait context with `context` and sends it to `to`.
    ///
    /// # Errors
    ///
    /// Why encoding the request or its wait context failed.
    pub fn ask_with(
        &mut self,
        to: ErasedActorRef,
        kind: KindId,
        write: impl FnOnce(&mut Writer<'_, Actors>) -> Result<(), EncodeError>,
        answer: KindId,
        context: impl FnOnce(&mut Writer<'_, Within>) -> Result<(), EncodeError>,
        due: Due,
    ) -> Result<(), EncodeError> {
        let count = self.seat.sent + 1;
        let written = Written::writing(context)?;
        self.seat.write_with_after(to.seated(), kind, write, false, Tie::asks(count), due)?;
        self.seat
            .asked
            .asks
            .push((self.seat.me, Awaited::Request(Asking { count, answer, context: written, lent: Vec::new(), due })));

        Ok(())
    }

    /// Sends pre-encoded ADR-0002 bytes of kind `kind` as a request to `to`, keeping raw `context` bytes until
    /// answered with `answer` or until `due`.
    ///
    /// # Errors
    ///
    /// Why queueing the request failed.
    pub fn ask_raw(
        &mut self,
        to: ErasedActorRef,
        kind: KindId,
        raw: &[u8],
        answer: KindId,
        context: &[u8],
        due: Due,
    ) -> Result<(), EncodeError> {
        self.ask_with(
            to,
            kind,
            |out| {
                out.bytes().extend_from_slice(raw);
                Ok(())
            },
            answer,
            |out| {
                out.bytes().extend_from_slice(context);
                Ok(())
            },
            due,
        )
    }

    /// Subscribes this actor to the lifecycle stage `stage`.
    pub fn subscribe_raw(&mut self, stage: KindId) {
        self.seat.ask(What::Subscribe(stage));
    }

    /// Watches `of` for its ending.
    pub fn watch(&mut self, of: ErasedActorRef) {
        self.seat.watch(of);
    }

    /// Resolves `path` to a live actor, if any.
    #[must_use]
    pub fn resolve(&self, path: &ActorPath) -> Option<ErasedActorRef> {
        self.seat.resolve(path)
    }

    /// Current engine step clock.
    #[must_use]
    pub fn now(&self) -> Time {
        self.seat.table.now()
    }

    /// Current host wall-clock time.
    #[must_use]
    pub fn wall_time(&self) -> WallTime {
        self.seat.table.wall_time()
    }

    /// Stores `bytes` as an immutable engine blob.
    #[cfg(feature = "std")]
    pub fn put_bytes(&mut self, bytes: impl Into<Vec<u8>>) -> Result<Bytes, Refused> {
        self.seat.put(bytes)
    }

    /// Reads the bytes of `blob`.
    #[cfg(feature = "std")]
    #[must_use]
    pub fn read_bytes(&self, blob: &Bytes) -> &[u8] {
        self.seat.read(blob)
    }

    /// Stores owned UTF-8 text as an immutable [`Utf8`] blob.
    #[cfg(feature = "std")]
    pub fn put_utf8_owned(&mut self, text: String) -> Result<Utf8, Refused> {
        self.seat.put_utf8_owned(text)
    }

    /// Reads the UTF-8 text of `text`.
    #[cfg(feature = "std")]
    #[must_use]
    pub fn read_utf8(&self, text: &Utf8) -> &str {
        self.seat.read_utf8(text)
    }
}

/// Dynamic turn handle opened from [`Turning::into_dynamic`] (ADR-0066).
pub struct DynamicTurn<'a> {
    seat: Seat<'a>,
    instances: &'a mut Instances,
    source: Seated,
    chain: Chain,
}

impl<'a> DynamicTurn<'a> {
    /// Opens a dynamic turn from `turning` for an actor declared as `declared`.
    pub(super) fn from_turning(turning: Turning<'a>, declared: &'static Declared) -> Self {
        let Turning { me, path, above, table, made, asked, instances, keeps, sent, source, chain, tie, due } = turning;
        let (keeps, _, held) = keeps.split(asked.most_kept_bytes);
        let seat = Seat {
            me,
            path,
            above,
            table,
            made,
            asked,
            keeps,
            held,
            sent,
            sent_before: sent,
            declared,
            owing: Owing::Item(tie),
            due,
        };

        Self { seat, instances, source, chain }
    }

    /// This actor's erased reference.
    #[must_use]
    pub const fn me(&self) -> ErasedActorRef {
        self.seat.me()
    }

    /// Sender of the item this turn is handling.
    #[must_use]
    pub const fn source(&self) -> ErasedActorRef {
        ErasedActorRef::new(self.source)
    }

    /// Chain metadata of the item this turn is handling.
    #[must_use]
    pub const fn chain(&self) -> Chain {
        self.chain
    }

    /// This actor's path in the tree.
    #[must_use]
    pub const fn path(&self) -> &ActorPath {
        self.seat.path
    }

    /// Maximum decode byte budget configured for this instance.
    #[must_use]
    pub const fn read_limit(&self) -> usize {
        self.instances.read_limit()
    }

    /// Appends a log line at `level`.
    pub fn log(&mut self, level: Level, text: impl fmt::Display) {
        self.seat.logger().log(level, text);
    }

    /// Decodes `mail`'s payload with `read`, proving any protocol references against this actor's host and offering
    /// any carried blob pins (ADR-0014, ADR-0054).
    ///
    /// # Errors
    ///
    /// Why decoding failed, including trailing bytes or an unproven protocol reference.
    pub fn read_mail_with<T>(
        &mut self,
        mail: &Mail<'_>,
        read: impl FnOnce(&mut Reader<'_, Actors>) -> Result<T, DecodeError>,
    ) -> Result<T, DecodeError> {
        self.seat.proven_dynamic(|refs| mail.contents_with(refs, read))
    }

    /// Encodes a message of `kind` with `write` over an [`Actors`] writer and sends it as a tell to `to`.
    ///
    /// # Errors
    ///
    /// Why encoding or carrying the message failed.
    pub fn send_with(
        &mut self,
        to: ErasedActorRef,
        kind: KindId,
        write: impl FnOnce(&mut Writer<'_, Actors>) -> Result<(), EncodeError>,
    ) -> Result<(), EncodeError> {
        let target = to.seated();
        let is_like_last = self.seat.last_send().is_some_and(|(last, prev)| last == target && prev == kind);

        self.seat.write_with_after(target, kind, write, is_like_last, Tie::TELL, Due::Never)
    }

    /// Sends pre-encoded ADR-0002 bytes of kind `kind` as a tell to `to`.
    ///
    /// # Errors
    ///
    /// Why queueing the message failed.
    pub fn send_raw(&mut self, to: ErasedActorRef, kind: KindId, raw: &[u8]) -> Result<(), EncodeError> {
        self.send_with(to, kind, |out| {
            out.bytes().extend_from_slice(raw);
            Ok(())
        })
    }

    /// Answers the current request immediately using `write` over an [`Actors`] writer.
    /// Dropped cleanly if the current item was a tell rather than a request (ADR-0017, ADR-0059).
    ///
    /// # Errors
    ///
    /// Why encoding or carrying the reply failed.
    pub fn reply_with(
        &mut self,
        kind: KindId,
        write: impl FnOnce(&mut Writer<'_, Actors>) -> Result<(), EncodeError>,
    ) -> Result<(), EncodeError> {
        let Replying::Request(count) = self.seat.owing.answers()? else {
            return Ok(());
        };
        self.seat.write_with_after(self.source, kind, write, false, Tie::answers(count), Due::Never)?;
        self.seat.owing = Owing::Answered;

        Ok(())
    }

    /// Answers the current request immediately with pre-encoded ADR-0002 bytes of kind `kind`.
    /// Dropped cleanly if the current item was a tell rather than a request (ADR-0017, ADR-0059).
    ///
    /// # Errors
    ///
    /// Why queueing the reply failed.
    pub fn reply_raw(&mut self, kind: KindId, raw: &[u8]) -> Result<(), EncodeError> {
        self.reply_with(kind, |out| {
            out.bytes().extend_from_slice(raw);
            Ok(())
        })
    }

    /// Encodes a request of `kind` with `write` and its wait context with `context` and sends it to `to`.
    ///
    /// # Errors
    ///
    /// Why encoding the request or its wait context failed.
    pub fn ask_with(
        &mut self,
        to: ErasedActorRef,
        kind: KindId,
        write: impl FnOnce(&mut Writer<'_, Actors>) -> Result<(), EncodeError>,
        answer: KindId,
        context: impl FnOnce(&mut Writer<'_, Within>) -> Result<(), EncodeError>,
        due: Due,
    ) -> Result<(), EncodeError> {
        let count = self.seat.sent + 1;
        let effective_due = match due {
            Due::Never => self.seat.due,
            other @ Due::Before(_) => other,
        };
        let written = Written::writing(context)?;
        self.seat.write_with_after(to.seated(), kind, write, false, Tie::asks(count), effective_due)?;
        self.seat.asked.asks.push((
            self.seat.me,
            Awaited::Request(Asking { count, answer, context: written, lent: Vec::new(), due: effective_due }),
        ));

        Ok(())
    }

    /// Sends pre-encoded ADR-0002 bytes of kind `kind` as a request to `to`.
    ///
    /// # Errors
    ///
    /// Why queueing the request failed.
    pub fn ask_raw(
        &mut self,
        to: ErasedActorRef,
        kind: KindId,
        raw: &[u8],
        answer: KindId,
        context: &[u8],
        due: Due,
    ) -> Result<(), EncodeError> {
        self.ask_with(
            to,
            kind,
            |out| {
                out.bytes().extend_from_slice(raw);
                Ok(())
            },
            answer,
            |out| {
                out.bytes().extend_from_slice(context);
                Ok(())
            },
            due,
        )
    }

    /// Holds the current request so it can be answered in a later turn with [`Self::answer_with`] or
    /// [`Self::answer_raw`].
    ///
    /// # Errors
    ///
    /// [`NotOwed`] when this turn does not owe an answer.
    pub fn hold_raw(&mut self, answer: KindId) -> Result<Owed, NotOwed> {
        self.seat.hold(self.source, answer)
    }

    /// Answers a previously held request `owed` using `write` over an [`Actors`] writer.
    ///
    /// # Errors
    ///
    /// Why encoding or carrying the answer failed.
    pub fn answer_with(
        &mut self,
        owed: Owed,
        kind: KindId,
        write: impl FnOnce(&mut Writer<'_, Actors>) -> Result<(), EncodeError>,
    ) -> Result<(), EncodeError> {
        self.seat.write_with_after(owed.asker, kind, write, false, Tie::answers(owed.request), Due::Never)?;
        self.seat.asked.owes.push(Owes::Answers { owed, answer: kind });

        Ok(())
    }

    /// Answers a previously held request `owed` with pre-encoded ADR-0002 bytes of kind `kind`.
    ///
    /// # Errors
    ///
    /// Why queueing the answer failed.
    pub fn answer_raw(&mut self, owed: Owed, kind: KindId, raw: &[u8]) -> Result<(), EncodeError> {
        self.answer_with(owed, kind, |out| {
            out.bytes().extend_from_slice(raw);
            Ok(())
        })
    }

    /// Subscribes this actor to the lifecycle stage `stage`.
    pub fn subscribe_raw(&mut self, stage: KindId) {
        self.seat.ask(What::Subscribe(stage));
    }

    /// Unsubscribes this actor from the lifecycle stage `stage`.
    pub fn unsubscribe_raw(&mut self, stage: KindId) {
        self.seat.ask(What::Unsubscribe(stage));
    }

    /// Watches `of` for its ending.
    pub fn watch(&mut self, of: ErasedActorRef) {
        self.seat.watch(of);
    }

    /// Requests that this actor close after the current turn completes.
    pub fn close(&mut self) {
        self.seat.ask(What::Close);
    }

    /// Resolves `path` to a live actor, if any.
    #[must_use]
    pub fn resolve(&self, path: &ActorPath) -> Option<ErasedActorRef> {
        self.seat.resolve(path)
    }

    /// Current engine step clock.
    #[must_use]
    pub fn now(&self) -> Time {
        self.seat.table.now()
    }

    /// Current host wall-clock time.
    #[must_use]
    pub fn wall_time(&self) -> WallTime {
        self.seat.table.wall_time()
    }

    /// Stores `bytes` as an immutable engine blob.
    #[cfg(feature = "std")]
    pub fn put_bytes(&mut self, bytes: impl Into<Vec<u8>>) -> Result<Bytes, Refused> {
        self.seat.put(bytes)
    }

    /// Reads the bytes of `blob`.
    #[cfg(feature = "std")]
    #[must_use]
    pub fn read_bytes(&self, blob: &Bytes) -> &[u8] {
        self.seat.read(blob)
    }

    /// Stores owned UTF-8 text as an immutable [`Utf8`] blob.
    #[cfg(feature = "std")]
    pub fn put_utf8_owned(&mut self, text: String) -> Result<Utf8, Refused> {
        self.seat.put_utf8_owned(text)
    }

    /// Reads the UTF-8 text of `text`.
    #[cfg(feature = "std")]
    #[must_use]
    pub fn read_utf8(&self, text: &Utf8) -> &str {
        self.seat.read_utf8(text)
    }

    /// Finishes the turn, returning a fault if the turn violated hold/answer obligations.
    pub fn settled(self) -> Result<(), Fault> {
        if self.seat.owing == Owing::Misheld {
            return Err(Fault::bare::<NotOwed>());
        }

        Ok(())
    }
}

/// Dynamic closing-turn handle opened from [`Closing::into_dynamic`] (ADR-0066).
pub struct DynamicEnding<'a> {
    seat: Seat<'a>,
    why: Why,
}

impl<'a> DynamicEnding<'a> {
    /// Opens a dynamic closing turn from `closing` for an actor declared as `declared`.
    pub(super) fn from_closing(closing: Closing<'a>, declared: &'static Declared) -> Self {
        let Closing { me, path, above, table, asked, instances: _, keeps, sent, why } = closing;
        let (keeps, _, held) = keeps.split(asked.most_kept_bytes);
        let seat = Seat {
            me,
            path,
            above,
            table,
            made: &(),
            asked,
            keeps,
            held,
            sent,
            sent_before: sent,
            declared,
            owing: Owing::NOTHING,
            due: Due::Never,
        };

        Self { seat, why }
    }

    /// Why this actor is ending.
    #[must_use]
    pub const fn why(&self) -> Why {
        self.why
    }

    /// This actor's erased reference.
    #[must_use]
    pub const fn me(&self) -> ErasedActorRef {
        self.seat.me()
    }

    /// Appends a log line at `level`.
    pub fn log(&mut self, level: Level, text: impl fmt::Display) {
        self.seat.logger().log(level, text);
    }

    /// Encodes a message of `kind` with `write` over an [`Actors`] writer and sends it as a tell to `to`.
    ///
    /// # Errors
    ///
    /// Why encoding or carrying the message failed.
    pub fn send_with(
        &mut self,
        to: ErasedActorRef,
        kind: KindId,
        write: impl FnOnce(&mut Writer<'_, Actors>) -> Result<(), EncodeError>,
    ) -> Result<(), EncodeError> {
        let target = to.seated();
        let is_like_last = self.seat.last_send().is_some_and(|(last, prev)| last == target && prev == kind);

        self.seat.write_with_after(target, kind, write, is_like_last, Tie::TELL, Due::Never)
    }

    /// Sends pre-encoded ADR-0002 bytes of kind `kind` as a tell to `to`.
    ///
    /// # Errors
    ///
    /// Why queueing the message failed.
    pub fn send_raw(&mut self, to: ErasedActorRef, kind: KindId, raw: &[u8]) -> Result<(), EncodeError> {
        self.send_with(to, kind, |out| {
            out.bytes().extend_from_slice(raw);
            Ok(())
        })
    }
}

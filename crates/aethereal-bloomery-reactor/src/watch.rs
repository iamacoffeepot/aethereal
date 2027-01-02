//! Ergonomic `no_std` client helper [`Watched`] for reactive [`WatchView`] subscriptions (ADR-0065).
//!
//! Tracks one active or pending watch against [`Reactors`], handling:
//! - Automatic [`UnwatchView`] + re-subscribe when switching queries (and no-op when re-watching an equal query),
//! - Out-of-order arrival where a direct 1-hop [`ViewUpdated`] from `ViewRunner` reaches the subscriber before the
//!   2-hop [`ViewWatched`] answer forwarded through [`Reactors`],
//! - Automatic [`UnwatchView`] cleanup if a superseded `WatchView` ask finishes after a query switch or [`Watched::unwatch`],
//! - Stale [`WatchId`] filtering, answer [`KindId`] verification, and [`from_bare`] decoding.

use crate::mail::{UnwatchView, ViewQueried, ViewUpdated, ViewWatched, WatchId, WatchView};
use crate::{Reactors, View, from_bare, to_bare};
use aethereal_actor::guard::Guard;
use aethereal_actor::{
    Answered, Askable, Beginning, Bytes, Fault, Mailing, Path, Reachable, Reaches, Refused, Seated, Turn, Within, path,
};
use aethereal_bloomery_journal::Seq;
use aethereal_data::{Decode, Encode, Kind, KindId, Plain};
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;
use core::mem;

/// Maximum buffered out-of-order [`ViewUpdated`] entries kept while awaiting a [`ViewWatched`] answer.
const MOST_EARLY_UPDATES: usize = 16;

/// Fault payload emitted when the actor arena refuses staging encoded query bytes for a [`WatchView`] ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.watch_stage_refused")]
struct WatchStageRefused;

/// Monotonic client-side correlation token identifying one [`WatchView`] ask made by [`Watched`].
///
/// Embed this inside the actor's ask context enum (for example `enum MyWatch { Git(WatchTicket) }`) and pass it back
/// to [`Watched::on_watched`] so answers from superseded watch asks are cleanly unwatched without leaking subscriptions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.reactor.watch_ticket")]
pub struct WatchTicket(u64);

impl WatchTicket {
    /// Builds a watch ticket from its raw monotonic sequence value.
    #[must_use]
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Underlying monotonic sequence value.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }
}

/// Current materialized state of a [`Watched`] view subscription.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum WatchState<A> {
    /// No watch is active.
    #[default]
    Idle,
    /// A [`WatchView`] subscription is active or subscribing and awaits its first [`ViewUpdated`].
    Pending,
    /// The view answered with a decoded value folded through `seq`.
    Ready {
        /// Journal sequence the view had folded through when producing `value`.
        seq: Seq,
        /// Decoded view answer.
        value: A,
    },
    /// The view is not currently deployed in [`Reactors`] (or was retired).
    NotDeployed,
    /// The view faulted, refused the query, or returned an answer that failed layout or decode checks.
    Faulted,
}

/// Current subscription binding of a [`Watched`] view handle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WatchBinding<Q> {
    /// Not subscribed to any query.
    #[default]
    Unwatched,
    /// Waiting for [`ViewWatched`] for `query` under `ticket`.
    Subscribing {
        /// Client correlation token for the in-flight [`WatchView`] ask.
        ticket: WatchTicket,
        /// Query currently being subscribed.
        query: Q,
    },
    /// Subscribed to `query` under server-assigned `watch`.
    Active {
        /// Active watched query.
        query: Q,
        /// Server-assigned watch identifier carried on [`ViewUpdated`] and [`UnwatchView`].
        watch: WatchId,
    },
}

/// Turn or `begin` context capable of staging query bytes and mailing [`Reactors`].
pub trait WatchTurn<'a, Me>: Mailing<'a, Me> {
    /// Stages encoded query bytes into an immutable [`Bytes`] blob handle.
    fn stage_bytes(&mut self, bytes: Vec<u8>) -> Result<Bytes, Refused>;
}

impl<'a, Me> WatchTurn<'a, Me> for Beginning<'a, Me> {
    fn stage_bytes(&mut self, bytes: Vec<u8>) -> Result<Bytes, Refused> {
        self.put(bytes)
    }
}

impl<'a, Me, F: Guard<Me>, M> WatchTurn<'a, Me> for Turn<'a, Me, F, M> {
    fn stage_bytes(&mut self, bytes: Vec<u8>) -> Result<Bytes, Refused> {
        self.put(bytes)
    }
}

/// Read-only access to [`Bytes`] blob payloads when decoding [`ViewUpdated`] notifications.
pub trait ReadBlob {
    /// Borrows the raw bytes of `blob`.
    fn read_bytes<'b>(&'b self, blob: &'b Bytes) -> &'b [u8];
}

impl<Me, F: Guard<Me>, M> ReadBlob for Turn<'_, Me, F, M> {
    fn read_bytes<'b>(&'b self, blob: &'b Bytes) -> &'b [u8] {
        self.read(blob)
    }
}

impl<Me> ReadBlob for Beginning<'_, Me> {
    fn read_bytes<'b>(&'b self, blob: &'b Bytes) -> &'b [u8] {
        self.read(blob)
    }
}

/// Internal subscription binding carrying buffered out-of-order updates while awaiting [`ViewWatched`].
enum Binding<V: View> {
    Unwatched,
    Subscribing { ticket: WatchTicket, query: V::Query, early: Vec<(WatchId, WatchState<V::Answer>)> },
    Active { query: V::Query, watch: WatchId },
}

/// Client-side state machine managing one reactive [`WatchView`] subscription for view `V`.
pub struct Watched<V: View> {
    next_ticket: u64,
    binding: Binding<V>,
    state: WatchState<V::Answer>,
    _view: PhantomData<fn() -> V>,
}

impl<V: View> Default for Watched<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V: View> fmt::Debug for Watched<V>
where
    V::Query: fmt::Debug,
    V::Answer: fmt::Debug,
{
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Watched")
            .field("view", &V::NAME)
            .field("next_ticket", &self.next_ticket)
            .field("binding", &self.binding())
            .field("state", &self.state)
            .finish()
    }
}

impl<V: View> Watched<V> {
    /// Creates an unwatched handle in [`WatchState::Idle`].
    #[must_use]
    pub const fn new() -> Self {
        Self { next_ticket: 0, binding: Binding::Unwatched, state: WatchState::Idle, _view: PhantomData }
    }

    /// Current materialized watch state.
    #[must_use]
    pub const fn state(&self) -> &WatchState<V::Answer> {
        &self.state
    }

    /// Current subscription binding borrowing the active or subscribing query, if any.
    #[must_use]
    pub fn binding(&self) -> WatchBinding<&V::Query> {
        match &self.binding {
            Binding::Unwatched => WatchBinding::Unwatched,
            Binding::Subscribing { ticket, query, .. } => WatchBinding::Subscribing { ticket: *ticket, query },
            Binding::Active { query, watch } => WatchBinding::Active { query, watch: *watch },
        }
    }

    /// Decoded view answer when in [`WatchState::Ready`].
    #[must_use]
    pub const fn value(&self) -> Option<&V::Answer> {
        match &self.state {
            WatchState::Ready { value, .. } => Some(value),
            WatchState::Idle | WatchState::Pending | WatchState::NotDeployed | WatchState::Faulted => None,
        }
    }

    /// Journal sequence folded by the latest [`WatchState::Ready`] answer.
    #[must_use]
    pub const fn seq(&self) -> Option<Seq> {
        match &self.state {
            WatchState::Ready { seq, .. } => Some(*seq),
            WatchState::Idle | WatchState::Pending | WatchState::NotDeployed | WatchState::Faulted => None,
        }
    }

    /// Query currently subscribed or subscribing, if any.
    #[must_use]
    pub const fn query(&self) -> Option<&V::Query> {
        match &self.binding {
            Binding::Unwatched => None,
            Binding::Subscribing { query, .. } | Binding::Active { query, .. } => Some(query),
        }
    }

    /// Server-assigned [`WatchId`] once confirmed by [`ViewWatched::Watching`].
    #[must_use]
    pub const fn watch_id(&self) -> Option<WatchId> {
        match &self.binding {
            Binding::Active { watch, .. } => Some(*watch),
            Binding::Unwatched | Binding::Subscribing { .. } => None,
        }
    }

    /// Subscribes to `query` on `V` through [`Reactors`], returning `true` if a new [`WatchView`] ask was sent.
    ///
    /// - If already actively or pendingly watching an equal `query` (and not faulted), does nothing and returns `false`.
    /// - If currently bound to a different active watch, sends [`UnwatchView`] for the old watch first.
    /// - Sets [`WatchState::Pending`] while awaiting the new query's initial [`ViewUpdated`].
    pub fn watch<'a, Me, T, C, I1, I2>(
        &mut self,
        query: V::Query,
        turn: &mut T,
        context: impl FnOnce(WatchTicket) -> C,
    ) -> Result<bool, Fault>
    where
        V::Query: PartialEq,
        T: WatchTurn<'a, Me>,
        Path<Reactors>: Askable<Me, WatchView, C, I1> + Reaches<Me, UnwatchView, I2>,
        C: Kind + Encode<Within> + Decode<Within>,
    {
        self.watch_at(path::<Reactors>(()), query, turn, context)
    }

    /// Subscribes to `query` on `V` through an explicit `target` (for example a `ProtocolRef` handed to a child UI
    /// panel), returning `true` if a new [`WatchView`] ask was sent.
    pub fn watch_at<'a, Me, T, R, C, I1, I2>(
        &mut self,
        target: R,
        query: V::Query,
        turn: &mut T,
        context: impl FnOnce(WatchTicket) -> C,
    ) -> Result<bool, Fault>
    where
        V::Query: PartialEq,
        T: WatchTurn<'a, Me>,
        R: Clone
            + Reachable<Me, At = Seated, Through = R>
            + Askable<Me, WatchView, C, I1>
            + Reaches<Me, UnwatchView, I2>,
        C: Kind + Encode<Within> + Decode<Within>,
    {
        if self.is_already_watching(&query) {
            return Ok(false);
        }

        let raw = to_bare(&query)?;
        let Ok(staged) = turn.stage_bytes(raw) else {
            return Err(Fault::new(&WatchStageRefused)?);
        };

        if let Some(old_watch) = self.watch_id() {
            turn.toward(target.clone()).send(&UnwatchView { view: V::NAME, watch: old_watch })?;
        }

        let ticket = self.begin_subscribing(query);
        let ctx = context(ticket);
        turn.toward(target).ask(&WatchView { view: V::NAME, query: staged }, &ctx)?;

        Ok(true)
    }

    /// Cancels any active watch on [`Reactors`] and resets to [`WatchState::Idle`], returning `true` if a watch or
    /// pending subscription was cleared.
    pub fn unwatch<'a, Me, T, I>(&mut self, turn: &mut T) -> Result<bool, Fault>
    where
        T: Mailing<'a, Me>,
        Path<Reactors>: Reaches<Me, UnwatchView, I>,
    {
        self.unwatch_at(path::<Reactors>(()), turn)
    }

    /// Cancels any active watch through an explicit `target` and resets to [`WatchState::Idle`].
    pub fn unwatch_at<'a, Me, T, R, I>(&mut self, target: R, turn: &mut T) -> Result<bool, Fault>
    where
        T: Mailing<'a, Me>,
        R: Reachable<Me, At = Seated, Through = R> + Reaches<Me, UnwatchView, I>,
    {
        let (cleared, old_watch) = self.clear_binding();
        if let Some(watch) = old_watch {
            turn.toward(target).send(&UnwatchView { view: V::NAME, watch })?;
        }

        Ok(cleared)
    }

    /// Processes the [`ViewWatched`] answer paired with `ticket`, returning `true` only if visible state changed.
    ///
    /// If `ticket` belongs to a superseded or cancelled watch that succeeded on the server, this sends
    /// [`UnwatchView`] immediately so no stale subscription leaks on `ViewRunner`.
    /// If a 1-hop [`ViewUpdated`] for the confirmed [`WatchId`] already arrived before [`ViewWatched`], it is
    /// applied immediately and `true` is returned.
    pub fn on_watched<'a, Me, T, I>(
        &mut self,
        ticket: WatchTicket,
        answered: Answered<ViewWatched>,
        turn: &mut T,
    ) -> Result<bool, Fault>
    where
        V::Answer: PartialEq,
        T: Mailing<'a, Me>,
        Path<Reactors>: Reaches<Me, UnwatchView, I>,
    {
        self.on_watched_at(path::<Reactors>(()), ticket, answered, turn)
    }

    /// Processes the [`ViewWatched`] answer paired with `ticket` against an explicit `target`.
    pub fn on_watched_at<'a, Me, T, R, I>(
        &mut self,
        target: R,
        ticket: WatchTicket,
        answered: Answered<ViewWatched>,
        turn: &mut T,
    ) -> Result<bool, Fault>
    where
        V::Answer: PartialEq,
        T: Mailing<'a, Me>,
        R: Reachable<Me, At = Seated, Through = R> + Reaches<Me, UnwatchView, I>,
    {
        let (changed, stale_watch) = self.apply_watched(ticket, answered);
        if let Some(watch) = stale_watch {
            turn.toward(target).send(&UnwatchView { view: V::NAME, watch })?;
        }

        Ok(changed)
    }

    /// Processes a pushed [`ViewUpdated`] notification, returning `true` only if visible state changed.
    ///
    /// Ignores updates for other views or stale [`WatchId`]s. Updates arriving while still [`WatchBinding::Subscribing`]
    /// are buffered by [`WatchId`] and applied once [`Self::on_watched`] confirms the matching watch.
    pub fn on_updated<R: ReadBlob>(&mut self, updated: &ViewUpdated, reader: &R) -> bool
    where
        V::Answer: PartialEq,
    {
        if updated.view != V::NAME {
            return false;
        }
        let decoded = decode_update::<V>(updated, reader);

        self.apply_decoded_update(updated.watch, decoded)
    }

    fn is_already_watching(&self, query: &V::Query) -> bool
    where
        V::Query: PartialEq,
    {
        match &self.binding {
            Binding::Subscribing { query: current, .. } => current == query,
            Binding::Active { query: current, .. } => {
                current == query && !matches!(self.state, WatchState::NotDeployed | WatchState::Faulted)
            }
            Binding::Unwatched => false,
        }
    }

    fn begin_subscribing(&mut self, query: V::Query) -> WatchTicket {
        self.next_ticket = self.next_ticket.saturating_add(1);
        let ticket = WatchTicket::new(self.next_ticket);
        self.binding = Binding::Subscribing { ticket, query, early: Vec::new() };
        self.state = WatchState::Pending;

        ticket
    }

    fn clear_binding(&mut self) -> (bool, Option<WatchId>) {
        let previous = mem::replace(&mut self.binding, Binding::Unwatched);
        self.state = WatchState::Idle;
        match previous {
            Binding::Unwatched => (false, None),
            Binding::Subscribing { .. } => (true, None),
            Binding::Active { watch, .. } => (true, Some(watch)),
        }
    }

    fn apply_watched(&mut self, ticket: WatchTicket, answered: Answered<ViewWatched>) -> (bool, Option<WatchId>)
    where
        V::Answer: PartialEq,
    {
        let is_current = matches!(self.binding, Binding::Subscribing { ticket: current, .. } if current == ticket);
        if !is_current {
            let stale = match answered {
                Answered::Yes(ViewWatched::Watching { watch }) => Some(watch),
                Answered::Yes(ViewWatched::NotDeployed | ViewWatched::Faulted) | Answered::No(_) => None,
            };
            return (false, stale);
        }

        let Binding::Subscribing { query, early, .. } = mem::replace(&mut self.binding, Binding::Unwatched) else {
            return (false, None);
        };

        match answered {
            Answered::Yes(ViewWatched::Watching { watch }) => {
                self.binding = Binding::Active { query, watch };
                if let Some((_, buffered)) = early.into_iter().find(|(id, _)| *id == watch) {
                    if matches!(buffered, WatchState::NotDeployed) {
                        self.binding = Binding::Unwatched;
                    }
                    return (self.apply_state(buffered), None);
                }
                (false, None)
            }
            Answered::Yes(ViewWatched::NotDeployed) | Answered::No(_) => {
                (self.apply_state(WatchState::NotDeployed), None)
            }
            Answered::Yes(ViewWatched::Faulted) => (self.apply_state(WatchState::Faulted), None),
        }
    }

    fn apply_decoded_update(&mut self, watch: WatchId, decoded: WatchState<V::Answer>) -> bool
    where
        V::Answer: PartialEq,
    {
        match &mut self.binding {
            Binding::Unwatched => false,
            Binding::Subscribing { early, .. } => {
                if let Some((_, slot)) = early.iter_mut().find(|(id, _)| *id == watch) {
                    *slot = decoded;
                } else {
                    if early.len() >= MOST_EARLY_UPDATES {
                        early.remove(0);
                    }
                    early.push((watch, decoded));
                }
                false
            }
            Binding::Active { watch: active, .. } => {
                if watch != *active {
                    return false;
                }
                if matches!(decoded, WatchState::NotDeployed) {
                    self.binding = Binding::Unwatched;
                }
                self.apply_state(decoded)
            }
        }
    }

    /// Updates `self.state` to `next`, returning `true` only when visible state changed.
    fn apply_state(&mut self, next: WatchState<V::Answer>) -> bool
    where
        V::Answer: PartialEq,
    {
        match (&self.state, &next) {
            (WatchState::Ready { value: old, .. }, WatchState::Ready { value: new, .. }) => {
                let changed = old != new;
                self.state = next;
                changed
            }
            _ => {
                let changed = self.state != next;
                self.state = next;
                changed
            }
        }
    }
}

fn decode_update<V: View>(updated: &ViewUpdated, reader: &impl ReadBlob) -> WatchState<V::Answer> {
    match &updated.answer {
        ViewQueried::Answer { kind_id, payload, .. } if *kind_id == KindId::of::<V::Answer>() => {
            match from_bare::<V::Answer>(reader.read_bytes(payload)) {
                Ok(value) => WatchState::Ready { seq: updated.seq, value },
                Err(_) => WatchState::Faulted,
            }
        }
        ViewQueried::Answer { .. } | ViewQueried::Fault { .. } | ViewQueried::Faulted => WatchState::Faulted,
        ViewQueried::NotDeployed => WatchState::NotDeployed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ViewEnv, ViewName};
    use aethereal_actor::Unanswered;
    use aethereal_bloomery_journal::Entry;
    use aethereal_bloomery_program::FaultError;
    use aethereal_data::Plain;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "test.watched.query")]
    enum SampleQuery {
        Alpha,
        Beta,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "test.watched.answer")]
    struct SampleAnswer(u64);

    #[derive(Default)]
    struct SampleView;

    impl View for SampleView {
        const NAME: ViewName = ViewName::new("test.sample");

        type Subscribes = ();
        type Query = SampleQuery;
        type Answer = SampleAnswer;

        async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
            Ok(())
        }

        fn query(&self, _: &SampleQuery) -> Result<SampleAnswer, FaultError> {
            Ok(SampleAnswer(0))
        }
    }

    #[test]
    fn early_update_buffers_until_watch_confirms_and_ignores_stale_ids() {
        // Catches 1-hop ViewUpdated arriving before 2-hop ViewWatched (or a stale WatchId colliding during re-bind).
        let mut watched = Watched::<SampleView>::new();
        assert_eq!(watched.state(), &WatchState::Idle);
        assert_eq!(watched.binding(), WatchBinding::Unwatched);

        let t1 = watched.begin_subscribing(SampleQuery::Alpha);
        assert!(watched.is_already_watching(&SampleQuery::Alpha));
        assert!(!watched.is_already_watching(&SampleQuery::Beta));
        assert_eq!(watched.state(), &WatchState::Pending);

        // Two early updates arrive: one for a stale old id (9) and one for the real id (10).
        assert!(
            !watched.apply_decoded_update(
                WatchId::new(9),
                WatchState::Ready { seq: Seq::new(3), value: SampleAnswer(999) },
            )
        );
        assert!(
            !watched.apply_decoded_update(
                WatchId::new(10),
                WatchState::Ready { seq: Seq::new(4), value: SampleAnswer(42) },
            )
        );
        assert_eq!(watched.state(), &WatchState::Pending);

        // Confirming watch 10 applies ONLY id 10's buffered update immediately.
        let (changed, stale) =
            watched.apply_watched(t1, Answered::Yes(ViewWatched::Watching { watch: WatchId::new(10) }));
        assert!(changed);
        assert_eq!(stale, None);
        assert_eq!(watched.value(), Some(&SampleAnswer(42)));
        assert_eq!(watched.seq(), Some(Seq::new(4)));
        assert_eq!(watched.watch_id(), Some(WatchId::new(10)));

        // Identical value at a newer seq updates seq without signaling visible change.
        assert!(
            !watched.apply_decoded_update(
                WatchId::new(10),
                WatchState::Ready { seq: Seq::new(5), value: SampleAnswer(42) },
            )
        );
        assert_eq!(watched.seq(), Some(Seq::new(5)));

        // Stale WatchId(9) is ignored once active on WatchId(10).
        assert!(
            !watched.apply_decoded_update(
                WatchId::new(9),
                WatchState::Ready { seq: Seq::new(6), value: SampleAnswer(1234) },
            )
        );
        assert_eq!(watched.value(), Some(&SampleAnswer(42)));
    }

    #[test]
    fn superseded_subscription_and_unwatch_return_stale_watch_ids_for_cleanup() {
        // Catches WatchId leaks when a client switches queries or unwatches before an in-flight WatchView answers.
        let mut watched = Watched::<SampleView>::new();
        let t1 = watched.begin_subscribing(SampleQuery::Alpha);
        let t2 = watched.begin_subscribing(SampleQuery::Beta);
        assert_ne!(t1, t2);

        // Late answer for superseded t1 must surface WatchId(1) for immediate UnwatchView cleanup.
        let (changed, stale) =
            watched.apply_watched(t1, Answered::Yes(ViewWatched::Watching { watch: WatchId::new(1) }));
        assert!(!changed);
        assert_eq!(stale, Some(WatchId::new(1)));
        assert_eq!(watched.binding(), WatchBinding::Subscribing { ticket: t2, query: &SampleQuery::Beta });

        // Active t2 binds cleanly, and unwatch returns its WatchId(2) and resets to Idle.
        let (changed, stale) =
            watched.apply_watched(t2, Answered::Yes(ViewWatched::Watching { watch: WatchId::new(2) }));
        assert!(!changed);
        assert_eq!(stale, None);
        assert_eq!(watched.watch_id(), Some(WatchId::new(2)));

        let (cleared, old) = watched.clear_binding();
        assert!(cleared);
        assert_eq!(old, Some(WatchId::new(2)));
        assert_eq!(watched.state(), &WatchState::Idle);
        assert_eq!(watched.binding(), WatchBinding::Unwatched);

        // Second unwatch is a clean no-op.
        assert_eq!(watched.clear_binding(), (false, None));
    }

    #[test]
    fn not_deployed_faulted_and_unanswered_transitions_allow_clean_resubscribe() {
        // Catches terminal status updates leaving stale WatchIds or blocking retries after view deployment.
        let mut watched = Watched::<SampleView>::new();

        let t1 = watched.begin_subscribing(SampleQuery::Alpha);
        let (changed, stale) = watched.apply_watched(t1, Answered::Yes(ViewWatched::NotDeployed));
        assert!(changed);
        assert_eq!(stale, None);
        assert_eq!(watched.state(), &WatchState::NotDeployed);
        assert!(!watched.is_already_watching(&SampleQuery::Alpha));

        let t2 = watched.begin_subscribing(SampleQuery::Alpha);
        let (changed, stale) = watched.apply_watched(t2, Answered::No(Unanswered::Ended));
        assert!(changed);
        assert_eq!(stale, None);
        assert_eq!(watched.state(), &WatchState::NotDeployed);

        let t3 = watched.begin_subscribing(SampleQuery::Alpha);
        let (changed, stale) = watched.apply_watched(t3, Answered::Yes(ViewWatched::Faulted));
        assert!(changed);
        assert_eq!(stale, None);
        assert_eq!(watched.state(), &WatchState::Faulted);
        assert!(!watched.is_already_watching(&SampleQuery::Alpha));

        // Active watch receiving Faulted stays bound for shadow-swap recovery, while NotDeployed unbinds.
        let t4 = watched.begin_subscribing(SampleQuery::Alpha);
        let _ = watched.apply_watched(t4, Answered::Yes(ViewWatched::Watching { watch: WatchId::new(7) }));
        assert!(watched.apply_decoded_update(WatchId::new(7), WatchState::Faulted));
        assert_eq!(watched.state(), &WatchState::Faulted);
        assert_eq!(watched.watch_id(), Some(WatchId::new(7)));
        assert!(!watched.is_already_watching(&SampleQuery::Alpha));

        assert!(watched.apply_decoded_update(WatchId::new(7), WatchState::NotDeployed));
        assert_eq!(watched.state(), &WatchState::NotDeployed);
        assert_eq!(watched.binding(), WatchBinding::Unwatched);
    }
}

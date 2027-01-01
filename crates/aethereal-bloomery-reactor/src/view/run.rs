//! The view's poll runner: one view's state, folded through batches of entries on one thread, suspended at each read
//! and resumed with its answer, and queried between folds (ADR-0065, §3, §5).
//!
//! A fold moves the view into its future, which hands it back when it ends, so nothing borrows the view across a
//! suspension: a query while a fold is suspended is refused, as the view's state is part-way through the batch.

use super::ViewAsk;
use crate::exchange::{Exchange, Shared, from_bare, shared, take, to_bare};
use crate::wire::{ViewFoldResume, ViewFoldStep, ViewQueryReply};
use crate::{SubscriptionSet, View, ViewEnv, matches_subscriptions};
use aethereal_bloomery_journal::{Entry, Seq};
use aethereal_bloomery_program::FaultError;
use aethereal_data::{Kind, KindId, KindName, SchemaNodes, Str, text};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::future::Future;
use core::mem;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};

/// One view's state, and the fold that may be suspended in it (ADR-0065).
///
/// ```rust
/// use aethereal_data::{Migrate, Plain, to_bytes};
/// use aethereal_bloomery_journal::{Cause, Entry, Seq};
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::{Event, View, ViewEnv, ViewFoldStep, ViewName, ViewQueryReply, ViewRun};
///
/// #[derive(Plain)]
/// #[kind(name = "example.run.count")]
/// struct Count;
///
/// #[derive(Debug, PartialEq, Plain)]
/// #[kind(name = "example.run.counted")]
/// struct Counted(u64);
///
/// #[derive(Default)]
/// struct Entries(u64);
///
/// impl View for Entries {
///     const NAME: ViewName = ViewName::new("entries");
///
///     type Subscribes = (Event<Counted>,);
///     type Query = Count;
///     type Answer = Counted;
///
///     async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
///         self.0 += 1;
///         Ok(())
///     }
///
///     fn query(&self, _: &Count) -> Result<Counted, FaultError> {
///         Ok(Counted(self.0))
///     }
/// }
///
/// # use aethereal_data::{Kind, KindId};
/// let entry = Entry {
///     seq: Seq::new(1),
///     kind_key: Counted::KEY,
///     kind_id: KindId::of::<Counted>(),
///     cause: Cause::Seed,
///     recorded_at_millis: 0,
///     payload: to_bytes(&Counted(0)).unwrap(),
///     citations: Vec::new(),
/// };
/// let mut run = ViewRun::new::<Entries>();
/// assert_eq!(run.fold_batch(vec![entry]), ViewFoldStep::Done);
/// let ViewQueryReply::Answer { payload, .. } = run.query(&to_bytes(&Count).unwrap()) else {
///     panic!("a view at rest answers");
/// };
/// assert_eq!(payload, to_bytes(&Counted(1)).unwrap());
/// ```
pub struct ViewRun {
    state: State,
    schemas: Rc<RefCell<BTreeMap<KindId, SchemaNodes>>>,
}

/// Where a view stands.
enum State {
    /// At rest between folds: it answers queries.
    Ready(Box<dyn Materialized>),
    /// A fold waits to be resumed.
    Folding {
        /// The fold's future, which owns the view until it ends.
        future: Folding,
        /// What it shares with its environment.
        exchange: Shared<ViewAsk, ViewFoldResume>,
        /// The position of the entry it is folding.
        entry: Rc<Cell<Seq>>,
    },
    /// A fold failed or was left waiting on what nothing answers: its state no longer folds its entries.
    Broken,
}

/// A fold's future, handing the view back as it ends.
type Folding = Pin<Box<dyn Future<Output = Folded>>>;

/// How a fold ended: the view, and the entry it failed on, if it did.
struct Folded {
    view: Box<dyn Materialized>,
    outcome: Result<(), (Seq, FaultError)>,
}

impl ViewRun {
    /// The view `V` as it begins, folded through nothing.
    #[must_use]
    pub fn new<V: View + 'static>() -> Self {
        Self {
            state: State::Ready(Box::new(Materializing(V::default()))),
            schemas: Rc::new(RefCell::new(BTreeMap::new())),
        }
    }

    /// Whether a fold waits to be resumed.
    #[must_use]
    pub const fn is_folding(&self) -> bool {
        matches!(self.state, State::Folding { .. })
    }

    /// Folds `entries`, in their order, skipping any of a kind the view does not subscribe to, and polls the fold
    /// once: it yields its first step.
    pub fn fold_batch(&mut self, entries: Vec<Entry>) -> ViewFoldStep {
        let view = match mem::replace(&mut self.state, State::Broken) {
            State::Ready(view) => view,
            folding @ State::Folding { .. } => {
                self.state = folding;
                return refused(Seq::ZERO, text!("a fold is suspended, so another does not start"));
            }
            State::Broken => return refused(Seq::ZERO, text!("the view faulted, so it folds nothing more")),
        };
        let exchange = shared();
        let entry = Rc::new(Cell::new(Seq::ZERO));
        let future =
            view.fold_all(entries, ViewEnv::new(Rc::clone(&exchange), Rc::clone(&self.schemas)), Rc::clone(&entry));
        self.state = State::Folding { future, exchange, entry };

        self.drive()
    }

    /// Resumes the suspended fold with `input`, the answer to the step it yielded last, and polls it once: it yields
    /// its next step.
    pub fn resume(&mut self, input: ViewFoldResume) -> ViewFoldStep {
        let State::Folding { exchange, .. } = &self.state else {
            return refused(Seq::ZERO, text!("no fold is suspended to resume"));
        };
        *exchange.borrow_mut() = Exchange::Answered(input);

        self.drive()
    }

    /// Answers the query whose plain bytes are `query` from the view's state: refused while a fold is suspended or
    /// after one failed.
    #[must_use]
    pub fn query(&self, query: &[u8]) -> ViewQueryReply {
        match &self.state {
            State::Ready(view) => view.query(query),
            State::Folding { .. } => ViewQueryReply::Fault(text!("the view is part-way through a fold")),
            State::Broken => ViewQueryReply::Fault(text!("the view faulted, so it answers nothing")),
        }
    }

    /// The view's state as bytes, at rest: none when it keeps no snapshots, or is not at rest.
    #[must_use]
    pub fn snapshot(&self) -> Option<Vec<u8>> {
        match &self.state {
            State::Ready(view) => view.snapshot(),
            State::Folding { .. } | State::Broken => None,
        }
    }

    /// Takes the state `bytes`, which a view of the same code's [`snapshot`](Self::snapshot) wrote, in place of its
    /// own, at rest.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<(), FaultError> {
        match &mut self.state {
            State::Ready(view) => view.restore(bytes),
            State::Folding { .. } => Err(FaultError::new(text!("the view is part-way through a fold"))),
            State::Broken => Err(FaultError::new(text!("the view faulted, so it restores nothing"))),
        }
    }

    /// Polls the suspended fold once, and answers with the step it yields: what it asks for when it waits, or how it
    /// ended, after which the view is at rest, or broken.
    fn drive(&mut self) -> ViewFoldStep {
        let State::Folding { future, exchange, entry } = &mut self.state else {
            return refused(Seq::ZERO, text!("no fold is suspended to poll"));
        };
        let polled = future.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        let at = entry.get();
        let (state, step) = match (polled, take(exchange)) {
            (Poll::Pending, Exchange::Asking(ViewAsk::Read(targets))) => return ViewFoldStep::Read(targets),
            (Poll::Pending, Exchange::Asking(ViewAsk::ReadSchema(kind_id))) => {
                return ViewFoldStep::ReadSchema(kind_id);
            }
            (Poll::Ready(Folded { view, outcome: Ok(()) }), _) => (State::Ready(view), ViewFoldStep::Done),
            (Poll::Ready(Folded { outcome: Err((entry, error)), .. }), _) => {
                (State::Broken, ViewFoldStep::Fault { entry, detail: error.detail().clone() })
            }
            // A fold that waits on what it did not ask its environment for waits for ever: nothing else resumes it.
            (Poll::Pending, _) => {
                (State::Broken, refused(at, text!("the view awaited something other than its reads")))
            }
        };
        self.state = state;

        step
    }
}

/// The step that refuses a fold, on the entry at `entry`, saying why.
fn refused(entry: Seq, detail: Str) -> ViewFoldStep {
    ViewFoldStep::Fault { entry, detail }
}

/// A view, its type erased: what its runner folds, queries, and snapshots through, by bytes.
trait Materialized {
    /// The fold of `entries` into the view, moved into the future, which hands it back as it ends, writing the
    /// position of each entry it folds into `at`.
    fn fold_all(self: Box<Self>, entries: Vec<Entry>, env: ViewEnv, at: Rc<Cell<Seq>>) -> Folding;

    /// The reply to the query whose plain bytes are `query`.
    fn query(&self, query: &[u8]) -> ViewQueryReply;

    /// [`View::snapshot`].
    fn snapshot(&self) -> Option<Vec<u8>>;

    /// [`View::restore`].
    fn restore(&mut self, bytes: &[u8]) -> Result<(), FaultError>;
}

/// The view `V`, as its runner holds it.
struct Materializing<V>(V);

impl<V: View + 'static> Materialized for Materializing<V> {
    fn fold_all(self: Box<Self>, entries: Vec<Entry>, mut env: ViewEnv, at: Rc<Cell<Seq>>) -> Folding {
        Box::pin(async move {
            let mut this = self;
            let subscribed = entries.iter().filter(|entry| matches_subscriptions(entry, V::Subscribes::SUBSCRIPTIONS));
            for entry in subscribed {
                at.set(entry.seq);
                if let Err(error) = this.0.fold(entry, &mut env).await {
                    return Folded { view: this, outcome: Err((entry.seq, error)) };
                }
            }

            Folded { view: this, outcome: Ok(()) }
        })
    }

    fn query(&self, query: &[u8]) -> ViewQueryReply {
        let answer = from_bare::<V::Query>(query)
            .map_err(|error| text!("the query is not a {}: {error}", KindName::of::<V::Query>()))
            .and_then(|query| self.0.query(&query).map_err(|error| error.detail().clone()))
            .and_then(|answer| to_bare(&answer).map_err(|error| text!("the answer does not encode: {error}")));
        match answer {
            Ok(payload) => {
                ViewQueryReply::Answer { kind_key: V::Answer::KEY, kind_id: KindId::of::<V::Answer>(), payload }
            }
            Err(detail) => ViewQueryReply::Fault(detail),
        }
    }

    fn snapshot(&self) -> Option<Vec<u8>> {
        self.0.snapshot()
    }

    fn restore(&mut self, bytes: &[u8]) -> Result<(), FaultError> {
        self.0.restore(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Note, Notes, Posted, Tally, Totaled, Totals, entry, plain, staged};
    use aethereal_bloomery_journal::{Cause, ErasedRef, Ref};
    use alloc::vec;

    /// A list of notes of `texts`: its references, and the list.
    fn notes(texts: &[u32]) -> (Vec<Ref<Note>>, Notes) {
        let refs: Vec<Ref<Note>> = texts.iter().map(|&text| staged(&Note { text })).collect();
        (refs.clone(), Notes { notes: refs })
    }

    /// The entry at `seq` posting `notes`.
    fn posted(seq: u64, notes: &Notes) -> Entry {
        entry(seq, &Posted { notes: staged(notes) }, Cause::Seed)
    }

    /// The bytes of each of `notes`, as the journal hands them in.
    fn handed(texts: &[u32]) -> ViewFoldResume {
        ViewFoldResume::Artifacts(texts.iter().map(|&text| Some(plain(&Note { text }))).collect())
    }

    /// What `run` answers its totals with.
    fn totals(run: &ViewRun) -> ViewQueryReply {
        run.query(&plain(&Totals))
    }

    /// The reply answering `totaled`.
    fn answered(totaled: Totaled) -> ViewQueryReply {
        ViewQueryReply::Answer { kind_key: Totaled::KEY, kind_id: KindId::of::<Totaled>(), payload: plain(&totaled) }
    }

    #[test]
    fn a_fold_skips_what_the_view_does_not_subscribe_to_and_suspends_at_each_read() {
        // Catches a runner that folds an entry of a kind the view does not subscribe to, reads that go out one at a
        // time rather than in one round, and an answer not handed to the read that asked.
        let (refs, list) = notes(&[1, 2]);
        let erased: Vec<ErasedRef> = refs.iter().map(|reference| reference.erase()).collect();
        let mut run = ViewRun::new::<Tally>();
        let step = run.fold_batch(vec![entry(1, &Note { text: 9 }, Cause::Seed), posted(2, &list)]);
        assert_eq!(step, ViewFoldStep::Read(vec![staged(&list).erase()]));
        assert_eq!(run.resume(ViewFoldResume::Artifacts(vec![Some(plain(&list))])), ViewFoldStep::Read(erased));
        assert_eq!(run.resume(handed(&[1, 2])), ViewFoldStep::Done);
        assert!(!run.is_folding());
        assert_eq!(totals(&run), answered(Totaled { total: 3, posts: 1 }));
    }

    #[test]
    fn a_query_while_a_fold_is_suspended_or_not_of_the_views_kind_is_refused() {
        // Catches a view that answers from state part-way through a batch, or reads a query's bytes as its own kind
        // whatever they hold.
        let (_, list) = notes(&[1]);
        let mut run = ViewRun::new::<Tally>();
        assert!(matches!(run.fold_batch(vec![posted(1, &list)]), ViewFoldStep::Read(_)));
        assert!(matches!(totals(&run), ViewQueryReply::Fault(_)));
        assert!(matches!(run.fold_batch(vec![posted(2, &list)]), ViewFoldStep::Fault { .. }));
        assert!(run.is_folding());
        assert!(matches!(run.query(&[1, 2, 3]), ViewQueryReply::Fault(_)));
    }

    #[test]
    fn a_fold_that_fails_names_its_entry_and_leaves_the_view_answering_nothing() {
        // Catches a fault blamed on the batch's first entry rather than the one that failed, and a view that keeps
        // answering, or folding, from state no longer the fold of its entries.
        let (_, good) = notes(&[4]);
        let (_, bad) = notes(&[0]);
        let mut run = ViewRun::new::<Tally>();
        assert!(matches!(run.fold_batch(vec![posted(1, &good), posted(2, &bad)]), ViewFoldStep::Read(_)));
        assert!(matches!(run.resume(ViewFoldResume::Artifacts(vec![Some(plain(&good))])), ViewFoldStep::Read(_)));
        assert!(matches!(run.resume(handed(&[4])), ViewFoldStep::Read(_)));
        assert!(matches!(run.resume(ViewFoldResume::Artifacts(vec![Some(plain(&bad))])), ViewFoldStep::Read(_)));
        let step = run.resume(handed(&[0]));
        assert_eq!(step, ViewFoldStep::Fault { entry: Seq::new(2), detail: text!("a note of nothing") });
        assert!(matches!(totals(&run), ViewQueryReply::Fault(_)));
        assert!(matches!(run.fold_batch(vec![posted(3, &good)]), ViewFoldStep::Fault { .. }));
    }

    #[test]
    fn a_read_answered_with_another_count_of_artifacts_fails_the_fold() {
        // Catches an answer of another length matched up by position, so a view folds a note it did not read.
        let (_, list) = notes(&[1, 2]);
        let mut run = ViewRun::new::<Tally>();
        assert!(matches!(run.fold_batch(vec![posted(5, &list)]), ViewFoldStep::Read(_)));
        assert!(matches!(run.resume(ViewFoldResume::Artifacts(vec![Some(plain(&list))])), ViewFoldStep::Read(_)));
        assert!(matches!(run.resume(handed(&[1])), ViewFoldStep::Fault { entry, .. } if entry == Seq::new(5)));
    }

    #[test]
    fn view_read_batch_fetches_mixed_kinds_in_one_round_and_skips_empty() {
        use crate::{ReadBatch, ViewEnv, ViewName};
        use aethereal_bloomery_journal::{Cause, Entry, Ref};
        use aethereal_bloomery_program::{FaultError, ReadError, decode};
        use aethereal_data::{Kind, Plain};

        #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
        #[kind(name = "test.view.mixed_tag")]
        struct Tag {
            weight: u32,
        }

        #[derive(Debug, Clone, PartialEq, Eq, Plain, aethereal_data::Migrate)]
        #[kind(name = "test.view.mixed_posted")]
        struct MixedPosted {
            tag: Ref<Tag>,
            notes: Vec<Ref<Note>>,
        }

        #[derive(Default)]
        struct MixedView(u32);

        impl View for MixedView {
            const NAME: ViewName = ViewName::new("mixed-view");
            type Subscribes = (crate::Event<MixedPosted>,);
            type Query = Totals;
            type Answer = Totaled;

            async fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
                let _ = env.read_batch(ReadBatch::new()).await;
                let ev = decode::<MixedPosted>(&entry.payload).map_err(|_| FaultError::new(text!("bad event")))?;
                let mut batch = ReadBatch::new();
                let tag_slot = batch.add(ev.tag);
                let notes_slice = batch.add_all(&ev.notes);
                let mut fetched = env.read_batch(batch).await;
                let tag = fetched.take(tag_slot)?;
                for item in fetched.take_all(notes_slice) {
                    match item {
                        Ok(note) => self.0 = self.0.saturating_add(note.text.saturating_mul(tag.weight)),
                        Err(ReadError::Missing(_)) => {}
                        Err(other) => return Err(other.into()),
                    }
                }
                Ok(())
            }

            fn query(&self, _: &Totals) -> Result<Totaled, FaultError> {
                Ok(Totaled { total: self.0, posts: 1 })
            }
        }

        let tag_val = Tag { weight: 10 };
        let note_a = Note { text: 4 };
        let note_missing = Note { text: 7 };
        let tag_ref = staged(&tag_val);
        let note_a_ref = staged(&note_a);
        let note_missing_ref = staged(&note_missing);
        let ev = MixedPosted { tag: tag_ref, notes: vec![note_a_ref, note_missing_ref] };
        let entry = Entry {
            seq: Seq::new(1),
            kind_key: MixedPosted::KEY,
            kind_id: KindId::of::<MixedPosted>(),
            cause: Cause::Seed,
            recorded_at_millis: 0,
            payload: plain(&ev),
            citations: vec![tag_ref.erase(), note_a_ref.erase(), note_missing_ref.erase()],
        };

        let mut run = ViewRun::new::<MixedView>();
        let ViewFoldStep::Read(targets) = run.fold_batch(vec![entry]) else {
            panic!("mixed batch yields one ViewFoldStep::Read");
        };
        assert_eq!(targets, [tag_ref.erase(), note_a_ref.erase(), note_missing_ref.erase()]);
        assert_eq!(
            run.resume(ViewFoldResume::Artifacts(vec![Some(plain(&tag_val)), Some(plain(&note_a)), None])),
            ViewFoldStep::Done
        );
        let ViewQueryReply::Answer { payload, .. } = totals(&run) else {
            panic!("view answers after fold");
        };
        assert_eq!(from_bare::<Totaled>(&payload), Ok(Totaled { total: 40, posts: 1 }));
    }

    #[test]
    fn view_macro_migrates_prior_layout_entry_through_read_schema_and_caches_schema() {
        // Catches a `#[view]` `#[on]` handler faulting on a prior-layout entry instead of evolving via `ReadSchema`,
        // or re-requesting the same `KindId` schema on subsequent entries of the same layout.
        use aethereal_data::{Migrate, Plain, Schema, SchemaNodes};

        #[derive(Debug, Clone, PartialEq, Eq, Plain)]
        #[kind(name = "test.migrate.view_event")]
        struct EventV1 {
            count: u64,
        }

        #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
        #[kind(name = "test.migrate.view_event")]
        struct EventV2 {
            #[migrate(default = 10)]
            bonus: u64,
            count: u64,
        }

        #[derive(Plain)]
        #[kind(name = "test.migrate.view_query")]
        struct AskSum;

        #[derive(Debug, PartialEq, Eq, Plain)]
        #[kind(name = "test.migrate.view_answer")]
        struct SumAnswer(u64);

        #[derive(Default)]
        struct EvolvingSum(u64);

        #[crate::view(name = "evolving.sum", query = AskSum, answer = SumAnswer)]
        impl EvolvingSum {
            #[query]
            fn answer(&self, _: &AskSum) -> Result<SumAnswer, FaultError> {
                Ok(SumAnswer(self.0))
            }

            #[on]
            fn on_event(&mut self, ev: EventV2) -> Result<(), FaultError> {
                self.0 += ev.count + ev.bonus;
                Ok(())
            }
        }

        let e1 = entry(1, &EventV1 { count: 5 }, Cause::Seed);
        let e2 = entry(2, &EventV1 { count: 7 }, Cause::Seed);
        let mut run = ViewRun::new::<EvolvingSum>();

        assert_eq!(run.fold_batch(vec![e1]), ViewFoldStep::ReadSchema(KindId::of::<EventV1>()));
        assert_eq!(run.resume(ViewFoldResume::Schema(Some(SchemaNodes::of(&EventV1::SHAPE)))), ViewFoldStep::Done);
        // Second entry with the same prior `KindId` must hit the per-view cache with zero `ReadSchema` round trips.
        assert_eq!(run.fold_batch(vec![e2]), ViewFoldStep::Done);

        let ViewQueryReply::Answer { payload, .. } = run.query(&plain(&AskSum)) else {
            panic!("evolving view must answer after folding prior-layout entries");
        };
        assert_eq!(payload, plain(&SumAnswer((5 + 10) + (7 + 10))));
    }

    #[test]
    fn missing_required_field_in_prior_layout_faults_view_naming_field() {
        // Catches silent zero-defaulting when a prior-layout entry lacks a required field without `#[migrate(default)]`.
        use aethereal_data::{Migrate, Plain, Schema, SchemaNodes};

        #[derive(Debug, Clone, PartialEq, Eq, Plain)]
        #[kind(name = "test.migrate.strict_event")]
        struct StrictV1 {
            id: u32,
        }

        #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
        #[kind(name = "test.migrate.strict_event")]
        struct StrictV2 {
            id: u32,
            required_tag: u32,
        }

        #[derive(Plain)]
        #[kind(name = "test.migrate.strict_query")]
        struct Ask;

        #[derive(Plain)]
        #[kind(name = "test.migrate.strict_answer")]
        struct Ans(u32);

        #[derive(Default)]
        struct StrictView(u32);

        #[crate::view(name = "strict.view", query = Ask, answer = Ans)]
        impl StrictView {
            #[query]
            fn answer(&self, _: &Ask) -> Result<Ans, FaultError> {
                Ok(Ans(self.0))
            }

            #[on]
            fn on_strict(&mut self, ev: StrictV2) -> Result<(), FaultError> {
                self.0 += ev.id + ev.required_tag;
                Ok(())
            }
        }

        let mut run = ViewRun::new::<StrictView>();
        assert_eq!(
            run.fold_batch(vec![entry(1, &StrictV1 { id: 3 }, Cause::Seed)]),
            ViewFoldStep::ReadSchema(KindId::of::<StrictV1>())
        );
        let resumed = run.resume(ViewFoldResume::Schema(Some(SchemaNodes::of(&StrictV1::SHAPE))));
        let ViewFoldStep::Fault { entry: failed_at, detail } = resumed else {
            panic!("missing required field must fault the view");
        };
        assert_eq!(failed_at, Seq::new(1));
        assert!(detail.as_str().contains("required_tag"), "fault detail should name missing field: {detail}");
    }
}

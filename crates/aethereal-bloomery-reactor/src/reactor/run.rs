//! The reactor's poll runner: one reaction, polled on one thread, suspended at each read or query and resumed with its
//! answer (ADR-0065, §4–§5).

use super::env::ReactorAsk;
use crate::exchange::{Exchange, Shared, shared, take};
use crate::wire::{ReactorResume, ReactorStep};
use crate::{ConfigForm, Reactor, ReactorEnv, SubscriptionSet, matches_subscriptions};
use aethereal_bloomery_journal::{Entry, Journaled};
use aethereal_data::{Decode, IntoKinds, Kind, text};
use alloc::boxed::Box;
use alloc::rc::Rc;
use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};

/// One reaction: suspended at a read or a query, or none (ADR-0065).
///
/// ```rust
/// use aethereal_data::{Kind, KindId, Evolve, Plain, to_bytes};
/// use aethereal_bloomery_journal::{Cause, Entry, Seq};
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::{Event, Reactor, ReactorEnv, ReactorName, ReactorRun, ReactorStep};
///
/// #[derive(Plain)]
/// #[kind(name = "example.run.ping")]
/// struct Ping;
///
/// #[derive(Plain)]
/// #[kind(name = "example.run.pong")]
/// struct Pong;
///
/// #[derive(Default)]
/// struct Answer;
///
/// impl Reactor for Answer {
///     const NAME: ReactorName = ReactorName::new("answer");
///
///     type Subscribes = (Event<Ping>,);
///     type Reads = ();
///     type Emits = (Event<Pong>,);
///     type Config = ();
///
///     async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
///         Ok(env.emit(&Pong)?)
///     }
/// }
///
/// let ping = Entry {
///     seq: Seq::new(7),
///     kind_key: Ping::KEY,
///     kind_id: KindId::of::<Ping>(),
///     cause: Cause::Seed,
///     recorded_at_millis: 0,
///     payload: to_bytes(&Ping).unwrap(),
///     citations: Vec::new(),
/// };
/// let mut run = ReactorRun::new();
/// let ReactorStep::Done { batch } = run.start::<Answer>(ping) else {
///     panic!("a reactor that reads nothing finishes at once");
/// };
/// assert_eq!(batch.events()[0].cause(), Cause::Entry(Seq::new(7)));
/// ```
pub struct ReactorRun {
    state: State,
}

/// Where a reaction stands.
enum State {
    /// No reaction is suspended: none began, or the last one ended.
    Idle,
    /// A reaction waits to be resumed.
    Suspended {
        /// The reaction's future, which owns its entry and environment.
        future: Pin<Box<dyn Future<Output = ReactorStep>>>,
        /// What it shares with its environment.
        exchange: Shared<ReactorAsk, ReactorResume>,
    },
}

impl ReactorRun {
    /// No reaction.
    #[must_use]
    pub const fn new() -> Self {
        Self { state: State::Idle }
    }

    /// Whether a reaction waits to be resumed.
    #[must_use]
    pub const fn is_suspended(&self) -> bool {
        matches!(self.state, State::Suspended { .. })
    }

    /// Starts an unconfigured reactor `R` reacting to `entry`, in place of any reaction suspended, and polls it once:
    /// it yields its first step. An entry that does not match `R::Subscribes` is refused before it runs.
    pub fn start<R: Reactor<Config = ()> + 'static>(&mut self, entry: Entry) -> ReactorStep {
        self.start_inner::<R>(entry, ())
    }

    /// Starts a configured reactor `R` reacting to `entry` with `config`, in place of any reaction suspended, and polls
    /// it once: it yields its first step. An entry that does not match `R::Subscribes` is refused before it runs.
    pub fn start_with_config<R: Reactor + 'static>(&mut self, entry: Entry, config: R::Config) -> ReactorStep
    where
        R::Config: Kind + Decode<Journaled> + IntoKinds<Kinds = (R::Config,)>,
    {
        self.start_inner::<R>(entry, config)
    }

    /// Starts `R` with no static config bytes through a type-erased [`DeclaredReactor`](crate::DeclaredReactor).
    pub(crate) fn start_unconfigured_erased<R: Reactor + 'static>(&mut self, entry: Entry) -> ReactorStep {
        match <<R::Config as IntoKinds>::Kinds as ConfigForm>::decode_empty() {
            Ok(config) => self.start_inner::<R>(entry, config),
            Err(error) => ReactorStep::Fault(error.detail().clone()),
        }
    }

    /// Starts `R` with pre-fetched static config `bytes` through a type-erased [`DeclaredReactor`](crate::DeclaredReactor).
    pub(crate) fn start_configured_erased<R: Reactor + 'static>(&mut self, entry: Entry, bytes: &[u8]) -> ReactorStep {
        match <<R::Config as IntoKinds>::Kinds as ConfigForm>::decode_bytes(bytes) {
            Ok(config) => self.start_inner::<R>(entry, config),
            Err(error) => ReactorStep::Fault(error.detail().clone()),
        }
    }

    /// Runs `R` on `entry` with its already-decoded `config`.
    fn start_inner<R: Reactor + 'static>(
        &mut self,
        entry: Entry,
        config: <<R::Config as IntoKinds>::Kinds as ConfigForm>::Value,
    ) -> ReactorStep {
        self.state = State::Idle;
        if !matches_subscriptions(&entry, R::Subscribes::SUBSCRIPTIONS) {
            return ReactorStep::Fault(text!("the reactor does not subscribe to the entry's kind"));
        }

        let exchange = shared();
        let mut env = ReactorEnv::<R::Reads, R::Emits, R::Config>::new(entry.seq, config, Rc::clone(&exchange));
        let future = Box::pin(async move {
            let outcome = R::default().react(&entry, &mut env).await;
            env.finish(outcome)
        });
        self.state = State::Suspended { future, exchange };

        self.drive()
    }

    /// Resumes the suspended reaction with `input`, the answer to the step it yielded last, and polls it once: it
    /// yields its next step.
    pub fn resume(&mut self, input: ReactorResume) -> ReactorStep {
        let State::Suspended { exchange, .. } = &self.state else {
            return ReactorStep::Fault(text!("no reaction is suspended to resume"));
        };
        *exchange.borrow_mut() = Exchange::Answered(input);

        self.drive()
    }

    /// Polls the suspended reaction once, and answers with the step it yields: what it asks for when it waits, or how
    /// it ended, after which no reaction is suspended.
    fn drive(&mut self) -> ReactorStep {
        let State::Suspended { future, exchange } = &mut self.state else {
            return ReactorStep::Fault(text!("no reaction is suspended to poll"));
        };
        let polled = future.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        let step = match (polled, take(exchange)) {
            (Poll::Pending, Exchange::Asking(ReactorAsk::Read(targets))) => return ReactorStep::Read(targets),
            (Poll::Pending, Exchange::Asking(ReactorAsk::Query(calls))) => return ReactorStep::Query(calls),
            (Poll::Pending, Exchange::Asking(ReactorAsk::ReadSchema(kind_id))) => {
                return ReactorStep::ReadSchema(kind_id);
            }
            (Poll::Ready(step), _) => step,
            // A reaction that waits on what it did not ask its environment for waits for ever: nothing else resumes it.
            (Poll::Pending, _) => ReactorStep::Fault(text!(
                "the reactor awaited something other than its environment's reads and queries"
            )),
        };
        self.state = State::Idle;

        step
    }
}

impl Default for ReactorRun {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Echo, Note, Notes, Posted, Tally, Totaled, Totals, decoded, entry, plain, staged};
    use crate::{
        AnyRequest, EmissionSet, Event, ReactorName, ReadBatch, View, ViewQueryCall, ViewQueryReply,
        verify_reaction_output,
    };
    use aethereal_bloomery_journal::{Blob, Cause, KindSchema, Ref, Seq, StagedArtifact, StagedEvent};
    use aethereal_bloomery_program::{FaultError, ProgramRef, ReadError, Requested, Transition, decode};
    use aethereal_data::{Kind, KindId};
    use alloc::vec;
    use alloc::vec::Vec;

    /// The entry at `seq` posting a list of one note of 1, and the list.
    fn posted(seq: u64) -> (Entry, Notes) {
        let list = Notes { notes: vec![staged(&Note { text: 1 })] };
        (entry(seq, &Posted { notes: staged(&list) }, Cause::Seed), list)
    }

    /// The reply answering `totaled`.
    fn answered(totaled: Totaled) -> ViewQueryReply {
        ViewQueryReply::Answer { kind_key: Totaled::KEY, kind_id: KindId::of::<Totaled>(), payload: plain(&totaled) }
    }

    /// The step `Echo` yields reacting to the entry at `seq` once its read is answered: its query.
    fn queried(run: &mut ReactorRun, seq: u64) -> ReactorStep {
        let (post, list) = posted(seq);
        assert_eq!(run.start::<Echo>(post), ReactorStep::Read(vec![staged(&list).erase()]));
        run.resume(ReactorResume::Artifacts(vec![Some(plain(&list))]))
    }

    #[test]
    fn a_reaction_suspends_at_its_read_and_its_query_and_finishes_with_what_it_emitted() {
        // Catches a query asked of another view or in another kind, an answer not handed to the query that asked, and
        // an emitted event not caused by the entry reacted to, which its host would refuse.
        let mut run = ReactorRun::new();
        let call = ViewQueryCall {
            view: Tally::NAME,
            kind_key: Totals::KEY,
            kind_id: KindId::of::<Totals>(),
            payload: plain(&Totals),
        };
        assert_eq!(queried(&mut run, 4), ReactorStep::Query(vec![call]));
        let ReactorStep::Done { batch } =
            run.resume(ReactorResume::Answers(vec![answered(Totaled { total: 6, posts: 3 })]))
        else {
            panic!("the reaction finishes once its query is answered");
        };
        assert!(!run.is_suspended());
        assert_eq!(batch.artifacts()[0].payload(), plain(&Note { text: 6 }));
        assert_eq!(batch.events().iter().map(StagedEvent::cause).collect::<Vec<_>>(), [Cause::Entry(Seq::new(4))]);
        assert_eq!(verify_reaction_output(&batch, Seq::new(4), 1, <Echo as Reactor>::Emits::EMISSIONS), Ok(()));
    }

    #[test]
    fn an_answer_of_another_kind_a_view_fault_or_a_read_answer_fails_the_reaction() {
        // Catches an answer read as the view's whatever kind it is of, a view's fault taken for an answer, and a query
        // that takes a read's answer as its own.
        let wrong_kind = ViewQueryReply::Answer {
            kind_key: Totals::KEY,
            kind_id: KindId::of::<Totaled>(),
            payload: plain(&Totaled { total: 0, posts: 0 }),
        };
        let answers = [
            ReactorResume::Answers(vec![wrong_kind]),
            ReactorResume::Answers(vec![ViewQueryReply::Fault(text!("tally faulted"))]),
            ReactorResume::Answers(vec![]),
            ReactorResume::Artifacts(vec![]),
        ];
        for answer in answers {
            let mut run = ReactorRun::new();
            assert!(matches!(queried(&mut run, 4), ReactorStep::Query(_)));
            assert!(matches!(run.resume(answer.clone()), ReactorStep::Fault(_)), "{answer:?}");
            assert!(!run.is_suspended());
        }
    }

    #[test]
    fn an_unsubscribed_entry_or_resume_when_idle_is_refused() {
        // Catches a reaction started on an entry that does not match its subscriptions, or a resume when no reaction
        // is suspended.
        let mut run = ReactorRun::new();
        let note = entry(3, &Note { text: 1 }, Cause::Seed);
        assert!(matches!(run.start::<Echo>(note), ReactorStep::Fault(_)));
        assert!(!run.is_suspended());
        assert!(matches!(run.resume(ReactorResume::Answers(vec![])), ReactorStep::Fault(_)));
    }

    #[test]
    fn reactor_read_batch_fetches_mixed_kinds_in_one_round_and_skips_empty() {
        use crate::{Event, Reactor, ReactorEnv, ReactorName, ReadBatch};
        use aethereal_bloomery_journal::{Cause, Entry, Ref};
        use aethereal_bloomery_program::{FaultError, ReadError, decode};
        use aethereal_data::Plain;

        #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
        #[kind(name = "test.reactor.mixed_tag")]
        struct Tag {
            bias: u32,
        }

        #[derive(Debug, Clone, PartialEq, Eq, Plain, aethereal_data::Evolve)]
        #[kind(name = "test.reactor.mixed_trigger")]
        struct MixedTrigger {
            tag: Ref<Tag>,
            notes: Vec<Ref<Note>>,
        }

        #[derive(Default)]
        struct MixedReactor;

        impl Reactor for MixedReactor {
            const NAME: ReactorName = ReactorName::new("mixed-reactor");

            type Subscribes = (Event<MixedTrigger>,);
            type Reads = ();
            type Emits = (Event<Posted>,);
            type Config = ();

            async fn react(
                &self,
                entry: &Entry,
                env: &mut ReactorEnv<Self::Reads, Self::Emits>,
            ) -> Result<(), FaultError> {
                let _ = env.read_batch(ReadBatch::new()).await;
                let ev = decode::<MixedTrigger>(&entry.payload).map_err(|_| FaultError::new(text!("bad trigger")))?;
                let mut batch = ReadBatch::new();
                let tag_slot = batch.add(ev.tag);
                let notes_slice = batch.add_all(&ev.notes);
                let mut fetched = env.read_batch(batch).await;
                let tag = fetched.take(tag_slot)?;
                let mut sum = tag.bias;
                for item in fetched.take_all(notes_slice) {
                    match item {
                        Ok(note) => sum = sum.saturating_add(note.text),
                        Err(ReadError::Missing(_)) => sum = sum.saturating_add(100),
                        Err(other) => return Err(other.into()),
                    }
                }
                let out = env.stage(&Note { text: sum })?;
                let list = env.stage(&Notes { notes: vec![out] })?;
                Ok(env.emit(&Posted { notes: list })?)
            }
        }

        let tag_val = Tag { bias: 5 };
        let note_a = Note { text: 6 };
        let note_missing = Note { text: 9 };
        let tag_ref = staged(&tag_val);
        let note_a_ref = staged(&note_a);
        let note_missing_ref = staged(&note_missing);
        let ev = MixedTrigger { tag: tag_ref, notes: vec![note_a_ref, note_missing_ref] };
        let trigger = entry(3, &ev, Cause::Seed);

        let mut run = ReactorRun::new();
        let ReactorStep::Read(targets) = run.start::<MixedReactor>(trigger) else {
            panic!("mixed batch yields one ReactorStep::Read");
        };
        assert_eq!(targets, [tag_ref.erase(), note_a_ref.erase(), note_missing_ref.erase()]);

        let ReactorStep::Done { batch } =
            run.resume(ReactorResume::Artifacts(vec![Some(plain(&tag_val)), Some(plain(&note_a)), None]))
        else {
            panic!("reaction finishes in one round trip");
        };
        assert_eq!(batch.events().len(), 1);
        let expected_note = staged(&Note { text: 111 });
        assert!(batch.artifacts().iter().any(|art| art.reference() == expected_note.erase()));
    }

    /// A side of a square: the input of [`Square`], a program no reactor below is built with.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, aethereal_data::Plain)]
    #[kind(name = "test.reactor.side")]
    struct Side {
        length: u32,
    }

    /// A square's area: the result of [`Square`].
    #[derive(Debug, Clone, Copy, PartialEq, Eq, aethereal_data::Plain)]
    #[kind(name = "test.reactor.area")]
    struct Area {
        size: u64,
    }

    /// Squares a side: the program the reactors below ask for and read the run of, by its reference alone.
    #[derive(Default)]
    struct Square;

    impl aethereal_bloomery_program::Program for Square {
        const NAME: aethereal_bloomery_program::ProgramName = aethereal_bloomery_program::ProgramName::new("square");
        type Mode = aethereal_bloomery_program::Pure;
        type Input = Side;
        type Result = Area;

        async fn run(&self, input: &Side, _: &mut aethereal_bloomery_program::Env) -> Result<Area, FaultError> {
            Ok(Area { size: u64::from(input.length) * u64::from(input.length) })
        }
    }

    /// An event asking for a run of `program` on a value of the kind `schema` describes, whose plain bytes are
    /// `payload`: all a reactor needs to stage a program's input it was not built with.
    #[derive(Debug, Clone, PartialEq, Eq, aethereal_data::Plain, aethereal_data::Evolve)]
    #[kind(name = "test.reactor.commission")]
    struct Commission {
        program: ProgramRef,
        schema: KindSchema,
        payload: Vec<u8>,
    }

    /// An event of what a run's input and result, and its bundle, read as: their plain bytes.
    #[derive(Debug, Clone, PartialEq, Eq, aethereal_data::Plain)]
    #[kind(name = "test.reactor.collected")]
    struct Collected {
        bundle: Blob,
        input: Vec<u8>,
        result: Vec<u8>,
    }

    /// On each commission, stages its input from its bytes and schema and asks for the run on it.
    #[derive(Default)]
    struct Commissioner;

    impl Reactor for Commissioner {
        const NAME: ReactorName = ReactorName::new("commissioner");

        type Subscribes = (Event<Commission>,);
        type Reads = ();
        type Emits = (AnyRequest,);
        type Config = ();

        async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
            let Commission { program, schema, payload } = decoded::<Commission>(entry)?;
            let input = env.stage_erased(schema, payload, Vec::new())?;

            Ok(env.request_erased(program, input)?)
        }
    }

    /// On each commission, stages its input from its bytes and schema, and asks for nothing.
    #[derive(Default)]
    struct Hoarder;

    impl Reactor for Hoarder {
        const NAME: ReactorName = ReactorName::new("hoarder");

        type Subscribes = (Event<Commission>,);
        type Reads = ();
        type Emits = ();
        type Config = ();

        async fn react(&self, entry: &Entry, env: &mut ReactorEnv) -> Result<(), FaultError> {
            let Commission { schema, payload, .. } = decoded::<Commission>(entry)?;
            env.stage_erased(schema, payload, Vec::new())?;

            Ok(())
        }
    }

    /// On each run, reads its result's bytes, then its bundle, typed, and its input's bytes in one round, and emits
    /// what it read.
    #[derive(Default)]
    struct Collector;

    impl Reactor for Collector {
        const NAME: ReactorName = ReactorName::new("collector");

        type Subscribes = (Event<Transition>,);
        type Reads = ();
        type Emits = (Event<Collected>,);
        type Config = ();

        async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
            let Transition { program, input, result } = decoded::<Transition>(entry)?;
            let result = env.read_erased(result).await?;
            let mut batch = ReadBatch::new();
            let bundle = batch.add(program.bundle);
            let input = batch.add_erased(input);
            let mut fetched = env.read_batch(batch).await;
            let collected = Collected { bundle: fetched.take(bundle)?, input: fetched.take_erased(input)?, result };

            Ok(env.emit(&collected)?)
        }
    }

    /// The commission of a run of [`Square`] of the bundle `bundle` on `side`, as the entry at `seq`.
    fn commissioned(seq: u64, bundle: Ref<Blob>, side: Side) -> Entry {
        let commission = Commission {
            program: ProgramRef::of::<Square>(bundle),
            schema: KindSchema::of::<Side>(),
            payload: plain(&side),
        };
        entry(seq, &commission, Cause::Seed)
    }

    #[test]
    fn a_reaction_stages_and_requests_a_programs_input_it_was_not_built_with_as_a_typed_one_would() {
        // Catches an erased input staged under another digest or kind than the program's typed input, so the driver
        // reads another artifact or refuses it as not its input, and a request that does not cite what it staged, so the
        // host refuses the reaction as staging an orphan.
        let bundle = staged(&Blob(vec![0, 1, 2]));
        let side = Side { length: 3 };
        let mut run = ReactorRun::new();
        let ReactorStep::Done { batch } = run.start::<Commissioner>(commissioned(5, bundle, side)) else {
            panic!("a reaction that reads nothing finishes at once");
        };

        let input = staged(&side);
        assert_eq!(batch.artifacts().iter().map(StagedArtifact::reference).collect::<Vec<_>>(), [input.erase()]);
        assert_eq!(batch.artifacts()[0].payload(), plain(&side));
        let requested = Requested::for_program::<Square>(bundle, input);
        let event = &batch.events()[0];
        assert_eq!((event.kind_key(), event.payload()), (Requested::KEY, plain(&requested).as_slice()));
        assert_eq!(requested.input_for::<Square>(), Some(input));
        assert_eq!(verify_reaction_output(&batch, Seq::new(5), 1, <Commissioner as Reactor>::Emits::EMISSIONS), Ok(()));
    }

    #[test]
    fn an_erased_input_no_event_cites_is_an_orphan_and_bytes_not_of_their_kind_fail_the_reaction() {
        // Catches an erased staging the host's check of what a reaction staged does not see, and bytes that are not of
        // the schema they are staged with kept for the journal to refuse the whole reaction's batch.
        let bundle = staged(&Blob(vec![0, 1, 2]));
        let side = Side { length: 3 };
        let mut run = ReactorRun::new();
        let ReactorStep::Done { batch } = run.start::<Hoarder>(commissioned(5, bundle, side)) else {
            panic!("a reaction that reads nothing finishes at once");
        };
        assert_eq!(
            verify_reaction_output(&batch, Seq::new(5), 1, <Hoarder as Reactor>::Emits::EMISSIONS),
            Err(crate::ReactionOutputError::OrphanStaged { orphan: staged(&side).erase() })
        );

        let mut truncated = commissioned(6, bundle, side);
        let mut commission = decode::<Commission>(&truncated.payload).unwrap_or_else(|_| panic!("it reads"));
        commission.payload.pop();
        truncated.payload = plain(&commission);
        assert!(matches!(run.start::<Commissioner>(truncated), ReactorStep::Fault(_)));
    }

    #[test]
    fn a_reaction_reads_a_runs_result_and_input_as_bytes_beside_a_typed_read_in_one_round() {
        // Catches an erased read that asks for another artifact, decodes or alters the bytes it hands back, or takes a
        // round trip of its own beside the typed read it was batched with.
        let bundle_blob = Blob(vec![0, 1, 2]);
        let bundle = staged(&bundle_blob);
        let (side, area) = (Side { length: 3 }, Area { size: 9 });
        let transition = Transition {
            program: ProgramRef::of::<Square>(bundle),
            input: staged(&side).erase(),
            result: staged(&area).erase(),
        };
        let mut run = ReactorRun::new();

        assert_eq!(
            run.start::<Collector>(entry(8, &transition, Cause::Seed)),
            ReactorStep::Read(vec![transition.result])
        );
        assert_eq!(
            run.resume(ReactorResume::Artifacts(vec![Some(plain(&area))])),
            ReactorStep::Read(vec![bundle.erase(), transition.input])
        );
        let ReactorStep::Done { batch } =
            run.resume(ReactorResume::Artifacts(vec![Some(plain(&bundle_blob)), Some(plain(&side))]))
        else {
            panic!("the reaction finishes once its reads are answered");
        };
        let collected = Collected { bundle: bundle_blob, input: plain(&side), result: plain(&area) };
        assert_eq!(batch.events()[0].payload(), plain(&collected));
        assert_eq!(verify_reaction_output(&batch, Seq::new(8), 1, <Collector as Reactor>::Emits::EMISSIONS), Ok(()));
    }

    #[test]
    fn an_erased_read_of_nothing_asks_nothing_and_one_of_a_missing_artifact_names_it() {
        // Catches an empty erased read that yields a round trip its host must answer, and a missing artifact read as
        // empty bytes rather than named as missing: the reaction fails on any other answer.
        #[derive(Default)]
        struct Missing;

        impl Reactor for Missing {
            const NAME: ReactorName = ReactorName::new("missing");

            type Subscribes = (Event<Transition>,);
            type Reads = ();
            type Emits = ();
            type Config = ();

            async fn react(&self, entry: &Entry, env: &mut ReactorEnv) -> Result<(), FaultError> {
                let transition = decoded::<Transition>(entry)?;
                let nothing = env.read_all_erased(&[]).await.is_empty();
                let named = env.read_erased(transition.result).await == Err(ReadError::Missing(transition.result));
                if !(nothing && named) {
                    return Err(FaultError::new(text!("the reads answered something else")));
                }

                Ok(())
            }
        }

        let bundle = staged(&Blob(vec![0]));
        let transition = Transition {
            program: ProgramRef::of::<Square>(bundle),
            input: staged(&Side { length: 1 }).erase(),
            result: staged(&Area { size: 1 }).erase(),
        };
        let mut run = ReactorRun::new();
        assert_eq!(
            run.start::<Missing>(entry(2, &transition, Cause::Seed)),
            ReactorStep::Read(vec![transition.result])
        );
        assert!(matches!(run.resume(ReactorResume::Artifacts(vec![None])), ReactorStep::Done { .. }));
    }

    #[test]
    fn reactor_macro_evolves_prior_layout_entry_through_read_schema() {
        // Catches a `#[reactor]` `#[on]` handler faulting on a prior-layout entry instead of evolving via `ReadSchema`.
        use aethereal_data::{Evolve, KindId, Plain, Schema, SchemaNodes};

        #[derive(Debug, Clone, PartialEq, Eq, Plain)]
        #[kind(name = "test.evolve.reactor_trigger")]
        struct TriggerV1 {
            value: u32,
        }

        #[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
        #[kind(name = "test.evolve.reactor_trigger")]
        struct TriggerV2 {
            value: u32,
            #[evolve(default = 5)]
            scale: u32,
        }

        #[derive(Debug, Clone, PartialEq, Eq, Plain)]
        #[kind(name = "test.evolve.reactor_output")]
        struct Emitted(u32);

        #[derive(Default)]
        struct EvolvingReactor;

        #[crate::reactor(name = "evolving.reactor", emits = (Event<Emitted>,))]
        impl EvolvingReactor {
            #[on]
            fn on_trigger(
                &self,
                ev: TriggerV2,
                env: &mut ReactorEnv<Self::Reads, Self::Emits>,
            ) -> Result<(), aethereal_bloomery_program::FaultError> {
                Ok(env.emit(&Emitted(ev.value * ev.scale))?)
            }
        }

        let mut run = ReactorRun::new();
        assert_eq!(
            run.start::<EvolvingReactor>(entry(4, &TriggerV1 { value: 6 }, Cause::Seed)),
            ReactorStep::ReadSchema(KindId::of::<TriggerV1>())
        );
        let resumed = run.resume(ReactorResume::Schema(Some(SchemaNodes::of(&TriggerV1::SHAPE))));
        let ReactorStep::Done { batch } = resumed else {
            panic!("evolving reactor must finish after receiving prior schema");
        };
        assert_eq!(batch.events().len(), 1);
        assert_eq!(batch.events()[0].payload(), plain(&Emitted(30)));
    }
}

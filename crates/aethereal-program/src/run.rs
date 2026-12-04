//! The poll runner: one program's run, polled on one thread, suspended at each read and resumed with its answer
//! (ADR-0064, §4–§5).
//!
//! A run is the program's future, boxed with its input and environment. Its reads post what they ask for to an
//! exchange the run shares with its environment, and wait there for the answer; nothing wakes the run but being
//! resumed, so its waker does nothing.

use crate::env::decode;
use crate::{Env, Program, ResumeInput, Step};
use aethereal_data::{Decode, Kind, KindName};
use aethereal_journal::{ErasedRef, Journaled};
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::future::Future;
use core::mem;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};

/// One program's run: suspended at a read, or none (ADR-0064).
///
/// ```rust
/// use aethereal_data::Plain;
/// use aethereal_data::to_bytes;
/// use aethereal_journal::Batch;
/// use aethereal_program::{Env, FaultError, Mode, Program, ProgramName, Run, Step};
///
/// #[derive(Debug, PartialEq, Plain)]
/// #[kind(name = "example.program.word")]
/// struct Word(String);
///
/// #[derive(Default)]
/// struct Shout;
///
/// impl Program for Shout {
///     const NAME: ProgramName = ProgramName::new("shout");
///     const MODE: Mode = Mode::Pure;
///     type Input = Word;
///     type Result = Word;
///
///     async fn run(&self, input: &Word, _: &mut Env) -> Result<Word, FaultError> {
///         Ok(Word(input.0.to_uppercase()))
///     }
/// }
///
/// let word = Word(String::from("hello"));
/// let input = Batch::new().stage(&word).unwrap().erase();
/// let mut run = Run::new();
/// let Step::Done { batch, .. } = run.start::<Shout>(input, &to_bytes(&word).unwrap()) else {
///     panic!("a program that reads nothing finishes at once");
/// };
/// assert_eq!(batch.artifacts().len(), 1);
/// assert!(!run.is_suspended());
/// ```
pub struct Run {
    state: State,
}

/// Where a run stands.
enum State {
    /// No run is suspended: none began, or the last one ended.
    Idle,
    /// A run waits to be resumed.
    Suspended {
        /// The program's future, which owns its input and environment.
        future: Pin<Box<dyn Future<Output = Step>>>,
        /// What it shares with its environment.
        exchange: Rc<RefCell<Exchange>>,
    },
}

impl Run {
    /// No run.
    #[must_use]
    pub const fn new() -> Self {
        Self { state: State::Idle }
    }

    /// Whether a run waits to be resumed.
    #[must_use]
    pub const fn is_suspended(&self) -> bool {
        matches!(self.state, State::Suspended { .. })
    }

    /// Starts a run of `P` on the input `input_ref` names, whose plain bytes are `input`, in place of any run
    /// suspended, and polls it once: it yields its first step.
    pub fn start<P>(&mut self, input_ref: ErasedRef, input: &[u8]) -> Step
    where
        P: Program + 'static,
        P::Input: 'static,
        P::Result: 'static,
    {
        self.state = State::Idle;
        let input = match read_input::<P::Input>(input_ref, input) {
            Ok(input) => input,
            Err(detail) => return Step::Fault(detail),
        };
        let exchange = Rc::new(RefCell::new(Exchange::Quiet));
        let mut env = Env::new(Rc::clone(&exchange));
        let future = Box::pin(async move {
            let outcome = P::default().run(&input, &mut env).await;
            env.finish(outcome)
        });
        self.state = State::Suspended { future, exchange };

        self.drive()
    }

    /// Resumes the suspended run with `input`, the answer to the step it yielded last, and polls it once: it yields
    /// its next step.
    pub fn resume(&mut self, input: ResumeInput) -> Step {
        let State::Suspended { exchange, .. } = &self.state else {
            return Step::Fault(String::from("no run is suspended to resume"));
        };
        *exchange.borrow_mut() = Exchange::Answered(input);

        self.drive()
    }

    /// Polls the suspended run once, and answers with the step it yields: what it asks for when it waits, or how it
    /// ended, after which no run is suspended.
    fn drive(&mut self) -> Step {
        let State::Suspended { future, exchange } = &mut self.state else {
            return Step::Fault(String::from("no run is suspended to poll"));
        };
        let polled = future.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        let asked = mem::replace(&mut *exchange.borrow_mut(), Exchange::Awaiting);
        let step = match (polled, asked) {
            (Poll::Pending, Exchange::Asking(targets)) => return Step::Read(targets),
            (Poll::Ready(step), _) => step,
            // A run that waits on what it did not ask its environment for waits for ever: nothing else resumes it.
            (Poll::Pending, _) => {
                Step::Fault(String::from("the program awaited something other than its environment's reads"))
            }
        };
        self.state = State::Idle;

        step
    }
}

impl Default for Run {
    fn default() -> Self {
        Self::new()
    }
}

/// The input `K` that `payload`, the plain bytes handed in as the artifact `input_ref` names, holds: refused, saying
/// why, when the reference is not to a `K`, by its kind's key and id, or the bytes do not read as one. The journal
/// checked the bytes against the reference as it fetched them, so only the reference's kind is checked here.
fn read_input<K: Kind + Decode<Journaled>>(input_ref: ErasedRef, payload: &[u8]) -> Result<K, String> {
    if input_ref.typed::<K>().is_none() {
        return Err(format!("the input is not a {}", KindName::of::<K>()));
    }

    decode(payload).map_err(|error| format!("the input does not read: {error}"))
}

/// What a run's reads share with its poller: the one round trip a run has out at a time.
pub enum Exchange {
    /// Nothing asked or answered.
    Quiet,
    /// A read asked for these artifacts, and the poller has yet to take them out.
    Asking(Vec<ErasedRef>),
    /// The poller took the ask out, and the run waits to be resumed.
    Awaiting,
    /// The run was resumed with this, for the read to take.
    Answered(ResumeInput),
}

/// A read's round trip: it asks, once, then waits until it is answered.
pub struct Ask {
    exchange: Rc<RefCell<Exchange>>,
    state: Asking,
}

/// Where a round trip stands.
enum Asking {
    /// It has yet to ask for these artifacts.
    Unasked(Vec<ErasedRef>),
    /// It asked, and waits for the answer.
    Asked,
}

impl Ask {
    /// A round trip through `exchange` for `targets`.
    pub(crate) const fn new(exchange: Rc<RefCell<Exchange>>, targets: Vec<ErasedRef>) -> Self {
        Self { exchange, state: Asking::Unasked(targets) }
    }
}

impl Future for Ask {
    type Output = ResumeInput;

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<ResumeInput> {
        let this = &mut *self;
        match mem::replace(&mut this.state, Asking::Asked) {
            // Nothing to read is answered at once, without a round trip.
            Asking::Unasked(targets) if targets.is_empty() => Poll::Ready(ResumeInput::Artifacts(Vec::new())),
            Asking::Unasked(targets) => {
                *this.exchange.borrow_mut() = Exchange::Asking(targets);
                Poll::Pending
            }
            Asking::Asked => {
                let mut exchange = this.exchange.borrow_mut();
                match mem::replace(&mut *exchange, Exchange::Awaiting) {
                    Exchange::Answered(input) => Poll::Ready(input),
                    other => {
                        *exchange = other;
                        Poll::Pending
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Double, Doubled, Number, Numbers, Stall, Sum, SumAll, plain, staged, staged_value};
    use crate::verify_output;
    use aethereal_data::{KindId, to_bytes};
    use aethereal_journal::Ref;
    use alloc::vec;

    /// The input naming the numbers `values`, its reference, and its plain bytes.
    fn numbers(values: &[u32]) -> (Vec<Ref<Number>>, ErasedRef, Vec<u8>) {
        let refs: Vec<Ref<Number>> = values.iter().map(|&value| staged(&Number { value })).collect();
        let input = Numbers { numbers: refs.clone() };
        let Ok(bytes) = to_bytes(&input) else {
            panic!("the input encodes")
        };
        (refs, staged(&input).erase(), bytes)
    }

    #[test]
    fn a_run_suspends_at_each_read_and_finishes_with_what_it_staged() {
        // Catches reads that go out one at a time rather than in one round, an answer not handed to the read that
        // asked, and a result that is not staged with the artifacts it cites.
        let (refs, input, bytes) = numbers(&[1, 2]);
        let erased: Vec<ErasedRef> = refs.iter().map(|reference| reference.erase()).collect();
        let mut run = Run::new();
        assert_eq!(run.start::<SumAll>(input, &bytes), Step::Read(erased.clone()));
        assert_eq!(
            run.resume(ResumeInput::Artifacts(vec![Some(plain(1)), Some(plain(2))])),
            Step::Read(vec![erased[0]])
        );
        let Step::Done { result, batch } = run.resume(ResumeInput::Artifacts(vec![Some(plain(1))])) else {
            panic!("the run finishes once its reads are answered");
        };
        assert_eq!(staged_value::<Sum>(&batch, result), Some(Sum { total: 4, parts: refs }));
        assert_eq!(verify_output(result, &batch, Sum::KEY, KindId::of::<Sum>()), Ok(()));
        assert!(!run.is_suspended());
    }

    #[test]
    fn a_read_not_answered_with_its_artifacts_fails_the_run() {
        // Catches a read that takes bytes past the artifact it decodes, a missing artifact read as empty, and an
        // answer of another length matched up by position.
        let (_, input, bytes) = numbers(&[1, 2]);
        let answers = [
            ResumeInput::Artifacts(vec![Some(plain(1)), Some(vec![0; 5])]),
            ResumeInput::Artifacts(vec![Some(plain(1)), None]),
            ResumeInput::Artifacts(vec![Some(plain(1))]),
        ];
        for answer in answers {
            let mut run = Run::new();
            assert!(matches!(run.start::<SumAll>(input, &bytes), Step::Read(_)));
            assert!(matches!(run.resume(answer.clone()), Step::Fault(_)), "{answer:?}");
            assert!(!run.is_suspended());
        }
    }

    #[test]
    fn an_input_not_of_the_programs_kind_or_not_reading_as_one_is_refused_before_it_runs() {
        // Catches a run started on an input whose reference is to another kind, which the program would read as its
        // own, or whose bytes do not read as one in full.
        let two = staged(&Number { value: 2 }).erase();
        let mut run = Run::new();
        assert!(matches!(run.start::<Double>(staged(&Doubled { value: 2 }).erase(), &plain(2)), Step::Fault(_)));
        assert!(matches!(run.start::<Double>(two, &[0; 5]), Step::Fault(_)));
        let Step::Done { result, batch } = run.start::<Double>(two, &plain(2)) else {
            panic!("a program that reads nothing finishes as it starts");
        };
        assert_eq!(staged_value::<Doubled>(&batch, result), Some(Doubled { value: 4 }));
    }

    #[test]
    fn a_run_that_waits_on_anything_but_a_read_fails_and_none_is_left_to_resume() {
        // Catches a runner that leaves a run suspended on what nothing will answer, or resumes a run that ended.
        let mut run = Run::new();
        assert!(matches!(run.start::<Stall>(staged(&Number { value: 1 }).erase(), &plain(1)), Step::Fault(_)));
        assert!(!run.is_suspended());
        assert!(matches!(run.resume(ResumeInput::Artifacts(vec![])), Step::Fault(_)));
    }
}

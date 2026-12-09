//! The WASI root: a singleton that runs each [`RunWasi`] as a job on `Runner::Compute`, so a run never holds a step,
//! as many at once as its settings allow and the rest in the order asked (ADR-0071).

#[cfg(test)]
mod tests;

use crate::invocation;
use crate::job::{ExecuteWasi, Executing};
use crate::{RunWasi, WasiConfig, WasiFaultReason, WasiRan};
use aethereal_actor::{Answered, Due, Fault, Held, Level, Reply, Turn, actor};
use aethereal_data::{Bound, text};
use std::collections::{BTreeMap, VecDeque};

/// The WASI capability's root, at `path::<Wasi>(())`: it runs `wasi_snapshot_preview1` modules over content-addressed
/// inputs on its host's executor, each run a job of its own on `Runner::Compute`, apart from every step (ADR-0071).
///
/// A run is answered once its job ends. Past `most_concurrent_runs` in flight, a request waits, in the order asked,
/// and past `most_queued_runs` waiting it is answered [`WasiFaultReason::Busy`]. A waiting request whose asker's
/// deadline passes is let go of as it comes to the front, as the engine has answered its asker; a run already in
/// flight runs to its end, within its fuel, as its executor cannot be stopped part of the way through, and its answer is
/// dropped by the engine.
#[derive(Bound)]
#[kind(name = "aether.wasi")]
pub struct Wasi {
    config: WasiConfig,
    /// Each run in flight, by the number it was given, with the request it answers.
    running: BTreeMap<u64, Held<WasiRan>>,
    /// The requests waiting for a run, in the order asked.
    queue: VecDeque<Waiting>,
    /// The number the next run is given.
    next: u64,
}

/// A request waiting for a run.
#[derive(Bound)]
struct Waiting {
    held: Held<WasiRan>,
    run: ExecuteWasi,
}

#[actor]
impl Wasi {
    fn begin(config: WasiConfig) -> Result<Self, Fault> {
        Ok(Self { config, running: BTreeMap::new(), queue: VecDeque::new(), next: 0 })
    }

    #[request]
    fn run_wasi(&mut self, asked: RunWasi, turn: &mut Turn<'_, Self>) -> Result<Reply<WasiRan>, Fault> {
        let RunWasi { module, input, store, args, env, limits } = asked;
        let bounds = match self.config.bounds(limits.as_ref()) {
            Ok(bounds) => bounds,
            Err(detail) => return Ok(Reply::Now(WasiRan::Fault { reason: WasiFaultReason::LimitsRefused, detail })),
        };
        if let Err(detail) = invocation::checked(&args, &env) {
            return Ok(Reply::Now(WasiRan::Fault { reason: WasiFaultReason::InvalidInvocation, detail }));
        }
        let run = ExecuteWasi { module, input, store, args, env, bounds };

        if self.has_room() {
            let (held, later) = turn.hold();
            self.start(Waiting { held, run }, turn)?;
            return Ok(Reply::Later(later));
        }

        if self.queue.len() >= usize::try_from(self.config.most_queued_runs).unwrap_or(usize::MAX) {
            let detail = text!("{} runs are in flight and {} wait", self.running.len(), self.queue.len());
            return Ok(Reply::Now(WasiRan::Fault { reason: WasiFaultReason::Busy, detail }));
        }
        let (held, later) = turn.hold();
        self.queue.push_back(Waiting { held, run });

        Ok(Reply::Later(later))
    }

    #[answer]
    fn executed(
        &mut self,
        (answered, Executing { number }): (Answered<WasiRan>, Executing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.running.remove(&number) else {
            return Ok(());
        };
        let ran = match answered {
            Answered::Yes(ran) => ran,
            Answered::No(unanswered) => WasiRan::Fault {
                reason: WasiFaultReason::ExecutionFailed,
                detail: text!("the run's job was not answered: {unanswered:?}"),
            },
        };
        turn.answer(held, &ran)?;

        self.pump(turn)
    }
}

impl Wasi {
    /// Whether another run may start now: fewer than its bound are in flight, and none waits before it.
    fn has_room(&self) -> bool {
        let below = self.running.len() < usize::try_from(self.config.most_concurrent_runs).unwrap_or(usize::MAX);
        let first = self.queue.is_empty();

        below && first
    }

    /// Starts the run `waiting` asks for, as a job on `Runner::Compute`, holding its request until the job ends.
    fn start(&mut self, Waiting { held, run }: Waiting, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let number = self.next;
        self.next += 1;
        turn.run(&run, &Executing { number })?;
        self.running.insert(number, held);

        Ok(())
    }

    /// Starts the waiting runs there is room for, in the order asked, letting go of those whose asker stopped waiting.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let most = usize::try_from(self.config.most_concurrent_runs).unwrap_or(usize::MAX);
        while self.running.len() < most {
            let Some(waiting) = self.queue.pop_front() else {
                return Ok(());
            };

            // The engine answered its asker as its deadline passed: a run now would answer no one.
            if let Due::Before(due) = waiting.held.due()
                && due <= turn.now()
            {
                turn.log(Level::Info, format_args!("a WASI run's asker stopped waiting before it started"));
                continue;
            }
            self.start(waiting, turn)?;
        }

        Ok(())
    }
}

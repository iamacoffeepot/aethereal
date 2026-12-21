//! The WASI root: a singleton that runs each [`RunWasi`] on a blocking worker of its own, so a run never holds a step,
//! as many at once as its settings allow and the rest in the order asked (ADR-0071, ADR-0072).

#[cfg(test)]
mod tests;

use crate::invocation;
use crate::{
    ExecuteWasi, Executing, RunWasi, WarmWasi, WasiBounds, WasiFaultReason, WasiHost, WasiRan, WasiWorker,
    WasiWorkerConfig,
};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Due, Ended, Fault, Given, Handle, Held, Level, Reply, Spawn, Turn, Unanswered, actor,
};
use aethereal_data::{Bound, text};
use std::collections::{BTreeMap, VecDeque};

/// What the WASI root is made from: its bounds, and the host's executor, which its chassis hands it as it bootstraps
/// (ADR-0010, ADR-0071). A root handed none answers every run that it failed, as no module can run where it stands.
#[derive(Bound)]
#[kind(name = "aether.wasi.config")]
pub struct WasiConfig {
    pub bounds: WasiBounds,
    pub host: Option<Given<WasiHost>>,
}

/// The WASI capability's root, at `path::<Wasi>(())`: it runs `wasi_snapshot_preview1` modules over content-addressed
/// inputs on its host's executor, each run on a [`WasiWorker`] of its own, a blocking child whose turn runs the module
/// apart from every step, on the host's blocking crew (ADR-0071, ADR-0072).
///
/// A run is answered once its worker answers. Past `most_concurrent_runs` in flight, a request waits, in the order
/// asked, and past `most_queued_runs` waiting it is answered [`WasiFaultReason::Busy`]. A run is asked of its worker by
/// its asker's deadline: a waiting request whose deadline passes is let go of as it comes to the front, as the engine
/// has answered its asker, and once the deadline of a run in flight passes the engine answers the root that it expired,
/// and the root interrupts its worker, so the run stops where it stands. A root that ends stops every run still in
/// flight, as each worker ends with it.
#[derive(Bound)]
#[kind(name = "aether.wasi")]
pub struct Wasi {
    bounds: WasiBounds,
    /// The host's executor, a share of which each worker is given: none where the chassis handed none.
    host: Option<Handle<WasiHost>>,
    /// Each run in flight, by the number it was given, which keys its worker.
    running: BTreeMap<u64, Running>,
    /// Interrupted workers still unwinding their host pool slots before ending.
    draining: BTreeMap<u64, ActorRef<WasiWorker>>,
    /// The requests waiting for a run, in the order asked.
    queue: VecDeque<Waiting>,
    /// The number the next run is given.
    next: u64,
}

/// A run in flight: the request it answers, and the worker running it.
#[derive(Bound)]
struct Running {
    held: Held<WasiRan>,
    worker: ActorRef<WasiWorker>,
}

/// A request waiting for a run.
#[derive(Bound)]
struct Waiting {
    held: Held<WasiRan>,
    run: ExecuteWasi,
}

#[actor(spawns(WasiWorker))]
impl Wasi {
    fn begin(config: WasiConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let WasiConfig { bounds, host } = config;
        let host = host.map(|given| turn.take(given)).transpose()?;

        Ok(Self { bounds, host, running: BTreeMap::new(), draining: BTreeMap::new(), queue: VecDeque::new(), next: 0 })
    }

    /// Pre-compiles or loads `module` into the host's executor cache on a background blocking worker.
    #[tell]
    fn warm_wasi(&mut self, warm: WarmWasi, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(host) = &self.host else {
            return Ok(());
        };
        let number = self.next;
        self.next += 1;
        let share = turn.resource(host)?.share();
        let kept = turn.keep(share)?;
        let host = turn.give(kept)?;
        if let Ok(worker) = turn.spawn::<WasiWorker>(&number, WasiWorkerConfig { host }) {
            turn.to(worker).send(&warm)?;
        }

        Ok(())
    }

    #[request]
    fn run_wasi(&mut self, asked: RunWasi, turn: &mut Turn<'_, Self>) -> Result<Reply<WasiRan>, Fault> {
        let RunWasi { module, input, store, args, env, limits } = asked;
        let bounds = match self.bounds.resolve(limits.as_ref()) {
            Ok(bounds) => bounds,
            Err(detail) => return Ok(Reply::Now(WasiRan::Fault { reason: WasiFaultReason::LimitsRefused, detail })),
        };
        if let Err(detail) = invocation::checked(&args, &env) {
            return Ok(Reply::Now(WasiRan::Fault { reason: WasiFaultReason::InvalidInvocation, detail }));
        }
        if self.host.is_none() {
            return Ok(Reply::Now(unhosted()));
        }
        let run = ExecuteWasi { module, input, store, args, env, bounds };

        if self.has_room() {
            let (held, later) = turn.hold();
            self.start(Waiting { held, run }, turn)?;
            return Ok(Reply::Later(later));
        }

        if self.queue.len() >= usize::try_from(self.bounds.most_queued_runs).unwrap_or(usize::MAX) {
            let detail = text!("{} runs are in flight and {} wait", self.in_flight(), self.queue.len());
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
        let Some(Running { held, worker }) = self.running.remove(&number) else {
            return Ok(());
        };
        let ran = match answered {
            Answered::Yes(ran) => ran,
            // Its asker's deadline passed, and the engine answered it: interrupt the worker and hold its slot until
            // `Ended` confirms its blocking thread has unwound and released its pooled Wasmtime memory.
            Answered::No(Unanswered::Expired) => {
                turn.watch(worker);
                turn.interrupt(worker)?;
                self.draining.insert(number, worker);
                return Ok(());
            }
            Answered::No(unanswered) => WasiRan::Fault {
                reason: WasiFaultReason::ExecutionFailed,
                detail: text!("the run's worker did not answer: {unanswered:?}"),
            },
        };
        turn.answer(held, &ran)?;

        self.pump(turn)
    }

    #[ended]
    fn worker_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let gone = ended.actor().id();
        let before = self.draining.len();
        self.draining.retain(|_, worker| worker.id() != gone);
        if self.draining.len() != before {
            self.pump(turn)?;
        }

        Ok(())
    }
}

impl Wasi {
    /// Count of workers currently occupying a host concurrency slot (active runs plus interrupted workers unwinding).
    fn in_flight(&self) -> usize {
        self.running.len().saturating_add(self.draining.len())
    }

    /// Whether another run may start now: fewer than its bound are in flight, and none waits before it.
    fn has_room(&self) -> bool {
        let below = self.in_flight() < usize::try_from(self.bounds.most_concurrent_runs).unwrap_or(usize::MAX);
        let first = self.queue.is_empty();

        below && first
    }

    /// Starts the run `waiting` asks for on a worker of its own, given a share of the host's executor, holding its
    /// request until the worker answers. A worker refused its seat, or a root with no executor to share, answers the
    /// request that the run failed.
    fn start(&mut self, Waiting { held, run }: Waiting, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let number = self.next;
        self.next += 1;
        let Some(host) = &self.host else {
            turn.answer(held, &unhosted())?;
            return Ok(());
        };
        let share = turn.resource(host)?.share();
        let kept = turn.keep(share)?;
        let host = turn.give(kept)?;
        let worker = match turn.spawn::<WasiWorker>(&number, WasiWorkerConfig { host }) {
            Ok(worker) => worker,
            Err(refused) => {
                let detail = text!("the run's worker was refused: {refused:?}");
                turn.answer(held, &WasiRan::Fault { reason: WasiFaultReason::ExecutionFailed, detail })?;
                return Ok(());
            }
        };
        turn.to(worker).within(held.due()).ask(&run, &Executing { number })?;
        self.running.insert(number, Running { held, worker });

        Ok(())
    }

    /// Starts the waiting runs there is room for, in the order asked, letting go of those whose asker stopped waiting.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let most = usize::try_from(self.bounds.most_concurrent_runs).unwrap_or(usize::MAX);
        while self.in_flight() < most {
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

/// The answer to a run on a root its host handed no executor: no module can run where it stands.
fn unhosted() -> WasiRan {
    WasiRan::Fault {
        reason: WasiFaultReason::ExecutionFailed,
        detail: text!("the host handed the root no WASI executor"),
    }
}

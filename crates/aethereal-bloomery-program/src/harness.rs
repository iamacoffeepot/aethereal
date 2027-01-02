//! Programs run natively, for a test of what drives them with no runtime of guests (ADR-0064): a bundle whose every run
//! is replayed through its program's own [`Run`], a fresh one at each step. A `Run` is held on one thread, as a guest's
//! is in its instance, and a suspended run travels between threads, so what travels is what the run was started on and
//! each answer it was resumed with.

use crate::{
    CompiledProgramBundle, Declared, ExecutionLimits, ExecutionStep, FaultReason, ResumeInput, Run, StartRequest,
    Suspended, SuspendedRun,
};
use aethereal_actor::Cancels;
use aethereal_data::text;
use alloc::boxed::Box;
use alloc::vec::Vec;

/// A compiled bundle of these programs, its limits not kept: what a test's executor compiles a bundle's bytes as.
pub struct ReplayedPrograms(pub &'static [&'static Declared]);

/// A run suspended: what it was started on, and each answer it was resumed with since.
struct Replay {
    declared: &'static Declared,
    request: StartRequest,
    answers: Vec<ResumeInput>,
}

impl Replay {
    /// Replays the run, and answers with its step, suspending it again when it waits.
    fn step(self) -> ExecutionStep {
        let mut run = Run::new();
        let mut step = self.declared.start(&mut run, self.request.input_ref, &self.request.input_bytes);
        for answer in &self.answers {
            step = run.resume(answer.clone());
        }

        ExecutionStep::of_guest(step, move || SuspendedRun::new(self))
    }
}

impl Suspended for Replay {
    fn resume(mut self: Box<Self>, input: ResumeInput, _: &dyn Cancels) -> ExecutionStep {
        self.answers.push(input);
        self.step()
    }
}

impl CompiledProgramBundle for ReplayedPrograms {
    fn start(&self, request: StartRequest, _: ExecutionLimits, _: &dyn Cancels) -> ExecutionStep {
        let Some(&declared) = self.0.iter().find(|declared| declared.name() == request.name) else {
            return ExecutionStep::Fault { reason: FaultReason::UnknownProgram, detail: text!("no such program") };
        };

        Replay { declared, request, answers: Vec::new() }.step()
    }
}

//! The headless host as a program's host: its own section, and how it bootstraps and runs a program (ADR-0029).

#[cfg(test)]
mod tests;

use crate::{Exit, Headless, Poller, Runners, WorkerStack};
use aethereal_actor::{Service, Services};
use aethereal_audio::{AudioAssetStore, AudioSink, MemoryAudioAssetStore};
use aethereal_data::Plain;
use aethereal_pace::Clockwork;
use aethereal_substrate::{Builds, Host, ProgramError, Serves, Settled};
use aethereal_tcp::Readiness;
use core::any::TypeId;
use core::num::{NonZeroU32, NonZeroUsize};
use core::time::Duration;
use std::mem;
use std::sync::Arc;

/// How the headless host runs a program: its section, `running` (ADR-0028).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "aether.headless.running")]
#[settings]
pub struct RunningSettings {
    /// The milliseconds between cycles.
    #[flag]
    pub every_millis: u64,
    /// The milliseconds `Stop` is given to finish once the program is asked to stop.
    #[flag]
    pub stop_within_millis: u64,
    /// The compute and blocking-actor crew threads to run beside the step workers (ADR-0072). When unset, takes the
    /// physical cores the step workers leave free across spare caches, up to [`crate::MOST_BESIDE_THREADS`].
    #[flag]
    pub blocking_workers: Option<NonZeroU32>,
}

impl Default for RunningSettings {
    fn default() -> Self {
        Self { every_millis: 16, stop_within_millis: 1000, blocking_workers: None }
    }
}

impl RunningSettings {
    /// The configured blocking-worker count, as the host counts threads.
    #[must_use]
    pub fn blocking_worker_threads(&self) -> Option<NonZeroUsize> {
        self.blocking_workers.map(|count| NonZeroUsize::try_from(count).unwrap_or(NonZeroUsize::MAX))
    }
}

/// What a native host keeps as its program bootstraps, for the runners it makes once its roots have (ADR-0029): the
/// services its roots serve its jobs, whatever they are (ADR-0034), and the poller the runners' thread for waiting
/// sleeps in, which a root may serve its jobs before the runners are made (ADR-0033), and the pacer's clockwork, which
/// asks nothing unless the program lists a pacer (ADR-0045).
pub struct Serving {
    services: Services,
    poller: Arc<Poller>,
    clockwork: Clockwork,
    worker_stack: WorkerStack,
    audio: Option<AudioSink>,
    audio_asset_store_served: bool,
}

impl Serving {
    /// Nothing served yet, and a poller with nothing armed.
    ///
    /// # Panics
    ///
    /// Panics when the host cannot make its poller.
    #[must_use]
    pub fn new() -> Self {
        Self {
            services: Services::none(),
            poller: Arc::new(Poller::new()),
            clockwork: Clockwork::unlisted(),
            worker_stack: WorkerStack::Default,
            audio: None,
            audio_asset_store_served: false,
        }
    }

    /// The poller the runners will sleep in, as the service that tells a job when a socket is ready (ADR-0033).
    #[must_use]
    pub fn readiness(&self) -> Service<dyn Readiness> {
        Service::of(Arc::clone(&self.poller) as Arc<dyn Readiness>)
    }

    /// The poller the runners will sleep in, shared, for a service of another capability that waits through it: the
    /// process capability's launcher waits on its programs' pipes there (ADR-0040).
    #[must_use]
    pub fn poller(&self) -> Arc<dyn Readiness> {
        Arc::clone(&self.poller) as Arc<dyn Readiness>
    }

    /// Keeps `service`, which a root's bootstrap served.
    pub fn serve<S: ?Sized + Send + Sync + 'static>(&mut self, service: Service<S>) {
        if TypeId::of::<S>() == TypeId::of::<dyn AudioAssetStore>() {
            self.audio_asset_store_served = true;
        }
        self.services = service.added_to(mem::take(&mut self.services));
    }

    /// Keeps the audio root's real-time sink, in place of any kept before (ADR-0073 §6).
    pub fn serve_audio(&mut self, sink: AudioSink) {
        self.audio = Some(sink);
    }

    /// Keeps the pacer's clockwork, in place of any kept before.
    pub fn serve_clockwork(&mut self, clockwork: Clockwork) {
        self.clockwork = clockwork;
    }

    /// Raises the worker and job thread stack requirement to the stricter of the current value and `worker_stack`.
    pub const fn serve_worker_stack(&mut self, worker_stack: WorkerStack) {
        self.worker_stack = self.worker_stack.max_with(worker_stack);
    }

    /// The worker stack sizing requested by the program's bootstrapped roots.
    #[must_use]
    pub const fn worker_stack(&self) -> WorkerStack {
        self.worker_stack
    }

    /// The runners on the cores an engine on `workers` workers leaves free, their jobs reaching the services served,
    /// their thread for waiting sleeping in the poller.
    #[must_use]
    pub fn runners(self, workers: NonZeroUsize) -> Runners {
        self.runners_with_blocking(workers, None)
    }

    /// The runners beside an engine on `workers` step workers, with an optional explicit `blocking_workers` count,
    /// their jobs reaching the services served and their thread for waiting sleeping in the poller.
    #[must_use]
    pub fn runners_with_blocking(self, workers: NonZeroUsize, blocking_workers: Option<NonZeroUsize>) -> Runners {
        Runners::beside_configured(
            workers,
            blocking_workers,
            Arc::new(self.services),
            self.poller,
            self.worker_stack.min_bytes(),
        )
    }
}

impl Default for Serving {
    fn default() -> Self {
        Self::new()
    }
}

impl Host for Headless {
    type Running = RunningSettings;
    type Hosting<'host> = Serving;
    type Exit = Exit;
    type Error = ProgramError;

    /// Bootstraps the program, then runs it as [`Headless::run`] does, every `every_millis`, giving `Stop`
    /// `stop_within_millis`. A program whose boot failed is reported as one that did not start,
    /// [`ProgramError::Unbooted`], as a failed bootstrap is (ADR-0029).
    fn run(settled: Settled<Self>) -> Result<Exit, ProgramError> {
        let every = Duration::from_millis(settled.running().every_millis);
        let stop_within = Duration::from_millis(settled.running().stop_within_millis);

        match Self::build(settled)?.run(every, stop_within) {
            Exit::Unbooted(why) => Err(ProgramError::Unbooted(why)),
            exit @ (Exit::Stopped(_) | Exit::OutOfTime(_)) => Ok(exit),
        }
    }
}

/// Every service of every capability is kept the same way, so the host names none (ADR-0034).
impl<S: ?Sized + Send + Sync + 'static> Serves<Service<S>> for Headless {
    fn serve(serving: &mut Serving, service: Service<S>) {
        serving.serve(service);
    }
}

impl Serves<AudioSink> for Headless {
    fn serve(serving: &mut Serving, sink: AudioSink) {
        serving.serve_audio(sink);
    }
}

impl Serves<Clockwork> for Headless {
    fn serve(serving: &mut Serving, clockwork: Clockwork) {
        serving.serve_clockwork(clockwork);
    }
}

impl Serves<WorkerStack> for Headless {
    fn serve(serving: &mut Serving, worker_stack: WorkerStack) {
        serving.serve_worker_stack(worker_stack);
    }
}

impl Builds for Headless {
    /// Bootstraps the program, blocking this thread on each root's bootstrap, then makes its runners with what its
    /// roots served, on the cores its workers leave free (ADR-0029): the host holding its engine on as many workers as
    /// its settings say.
    fn build(settled: Settled<Self>) -> Result<Self, ProgramError> {
        let workers = settled.engine().worker_threads();
        let blocking_workers = settled.running().blocking_worker_threads();

        let (mut engine, mut serving) = pollster::block_on(settled.bootstrap(Serving::new()))?;
        // Handed on as the runners are made: the runners take what the roots served their jobs, the host the clock.
        let audio = serving.audio.take();
        if audio.is_some() && !serving.audio_asset_store_served {
            serving.serve(Service::<dyn AudioAssetStore>::of(Arc::new(MemoryAudioAssetStore::default())));
        }
        let clockwork = mem::take(&mut serving.clockwork);
        serving.serve_worker_stack(Self::guest_worker_stack(&engine));
        let worker_stack = serving.worker_stack();
        serving.runners_with_blocking(workers, blocking_workers).run_for(&mut engine);

        Ok(Self::with_worker_stack(engine, workers, worker_stack).with_clockwork(clockwork).with_audio_sink(audio))
    }
}

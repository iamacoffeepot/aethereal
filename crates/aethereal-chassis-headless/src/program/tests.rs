//! The headless host making its runners for the job types its program lists (ADR-0029).

use crate::Headless;
use aethereal_actor::{Answered, Beginning, Fault, Held, Job, Later, Runner, Running, Sleep, Slept, Tick, Turn, actor};
use aethereal_data::{Bound, Plain};
use aethereal_substrate::harness::{Budget, Harness, Turned, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use core::time::Duration;

/// A job that answers with one more than `n`.
#[derive(Plain)]
#[kind(name = "aether.test.count")]
struct Count {
    n: u64,
}

/// What a count answers with.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.counted")]
struct Counted {
    n: u64,
}

impl Job for Count {
    type Done = Counted;
    const RUNNER: Runner = Runner::Compute;

    async fn run(self, _: &mut Running) -> Result<Counted, Fault> {
        Ok(Counted { n: self.n + 1 })
    }
}

/// What a counter keeps for its job: nothing.
#[derive(Plain)]
#[kind(name = "aether.test.nothing_kept")]
struct NothingKept;

/// A root that runs a count as it begins, while its program bootstraps: the test reads its answer from the turn it
/// was handed.
#[derive(Bound)]
#[kind(name = "aether.test.counter")]
struct Counter;

#[actor]
impl Counter {
    fn begin(_: NothingKept, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.run(&Count { n: 1 }, &NothingKept)?;

        Ok(Self)
    }

    #[answer]
    fn counted(&mut self, _: (Answered<Counted>, NothingKept)) -> Result<(), Fault> {
        Ok(())
    }
}

impl<H: Host> Bootstrap<H> for Counter {
    const SECTION: &'static str = "counter";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), NothingKept)?;

        Ok(())
    }
}

#[test]
fn a_program_s_jobs_run_on_the_runners_its_host_makes() -> Result<(), Unheard> {
    // Catches a host that makes no runners, or makes them without the job types its program lists: the count is
    // answered faulted, or never, and the test's wait is spent. Its `begin` runs the count as the program bootstraps,
    // before the host has made its runners, so the count waits for them.
    let mut harness = Harness::of(Headless::program().with_cycle::<(Tick,)>().root::<Counter>())?;
    // Only the turns of the wait's own steps are read, as `Harness::step_turns` reads them.
    let _ = harness.host().engine_mut().take_turned();
    let turned = harness.wait_until(|harness| {
        let turned = harness.host().engine_mut().take_turned();

        Ok((!turned.is_empty()).then_some(turned))
    })?;

    let counted: Vec<Result<Counted, Unheard>> = turned.iter().map(Turned::read).collect();
    assert_eq!(counted, [Ok(Counted { n: 2 })]);

    Ok(())
}

/// Request asking [`Sleeper`] to wait `millis` milliseconds on `Runner::Io` before answering.
#[derive(Plain)]
#[kind(name = "aether.test.nap")]
struct Nap {
    millis: u64,
}

/// Reply sent once [`Sleeper`] finishes sleeping.
#[derive(Debug, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.napped")]
struct Napped;

/// Root actor that sleeps on `Runner::Io` before replying, exercising `Headless::park_idle` wakeup and wait budgets.
/// Context carried across [`Sleeper`]'s `Sleep` job so it answers the waiting caller once woken.
#[derive(Bound)]
#[kind(name = "aether.test.waking")]
struct Waking(Held<Napped>);

/// It keeps how many of its naps have woken, for a test that reads its state rather than its answer.
#[derive(Bound)]
#[kind(name = "aether.test.sleeper")]
struct Sleeper {
    woken: u64,
}

#[actor]
impl Sleeper {
    fn begin(_: NothingKept) -> Result<Self, Fault> {
        Ok(Self { woken: 0 })
    }

    #[request]
    fn nap(&mut self, Nap { millis }: Nap, turn: &mut Turn<'_, Self>) -> Result<Later<Napped>, Fault> {
        let (held, later) = turn.hold();
        turn.run(&Sleep { until: turn.now() + Duration::from_millis(millis) }, &Waking(held))?;

        Ok(later)
    }

    #[answer]
    fn woke(&mut self, (_, Waking(held)): (Answered<Slept>, Waking), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.woken += 1;
        turn.answer(held, &Napped)?;

        Ok(())
    }
}

impl<H: Host> Bootstrap<H> for Sleeper {
    const SECTION: &'static str = "sleeper";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), NothingKept)?;

        Ok(())
    }
}

#[test]
fn headless_harness_respects_configured_budget_and_wakes_from_idle_park() -> Result<(), Unheard> {
    // Catches `Headless` hardcoding the 30-second budget or `park_idle` failing to wake when a `Runner::Io` job
    // finishes under `Budget::Unlimited`.
    let mut harness =
        Harness::of(Headless::program().root::<Sleeper>())?.with_budget(Budget::Real(Duration::from_millis(20)));
    let sleeper = harness.root::<Sleeper>();

    // A short real-time budget refuses promptly instead of waiting 30 seconds.
    let slow = harness.ask(sleeper, &Nap { millis: 200 })?;
    assert!(matches!(harness.answer(slow), Err(Unheard::Spent { .. })));

    // Under `Budget::Unlimited`, `park_idle` parks with zero stages and wakes as soon as the `Sleep` job completes.
    harness.set_budget(Budget::Unlimited);
    let quick = harness.ask(sleeper, &Nap { millis: 30 })?;
    assert_eq!(harness.answer(quick)?, Answered::Yes(Napped));

    Ok(())
}

#[test]
fn waiting_until_a_state_holds_parks_while_the_engine_waits_on_a_job() -> Result<(), Unheard> {
    // Catches `Harness::wait_until` over a real-time host checking again and again while the engine is idle on a
    // `Sleep` job, rather than parking on its waker until the job wakes it. A spinning wait checks thousands of times
    // in 50 milliseconds; a parked one checks before the nap starts, once it is idle, and once the nap has woken, with
    // room for the thread's spurious wakes.
    let mut harness = Harness::of(Headless::program().root::<Sleeper>())?;
    let sleeper = harness.root::<Sleeper>();
    let napping = harness.ask(sleeper, &Nap { millis: 50 })?;
    let mut checks = 0;

    let woken = harness.wait_until(|harness| {
        checks += 1;
        let woken = harness.state(sleeper)?.woken;

        Ok((woken > 0).then_some(woken))
    })?;

    assert_eq!(woken, 1);
    assert!(checks <= 16, "checked {checks} times while the engine waited on its job");
    assert_eq!(harness.answer(napping)?, Answered::Yes(Napped));

    Ok(())
}

#[test]
fn headless_program_bootstraps_audio_root_and_exposes_audio_sink() -> Result<(), Unheard> {
    // Catches missing `Serves<AudioSink>` or default `MemoryAudioAssetStore` registration on `Headless`.
    use aethereal_actor::Tick;
    use aethereal_audio::{Audio, AudioSettings, CreateTrack, NoteOn, TrackCreated};
    use aethereal_data::text;

    let mut harness =
        Harness::of(Headless::program().with_cycle::<(Tick,)>().root_with::<Audio>(AudioSettings::default()))?;
    let audio = harness.root::<Audio>();
    let asked = harness.ask(audio, &CreateTrack { name: text!("Lead"), instrument: None })?;
    let Answered::Yes(TrackCreated { track }) = harness.answer(asked)? else {
        panic!("Audio root did not answer CreateTrack");
    };
    harness.tell(audio, &NoteOn { track, pitch_midi: 69, velocity: 0.85, offset_frames: 0 })?;
    harness.step();

    let mut stereo = vec![0.0_f32; 256 * 2];
    let Some(sink) = harness.host().audio_sink() else {
        return Err(Unheard::Program(String::from("Headless did not keep AudioSink")));
    };
    sink.process_block(&mut stereo);

    assert!(stereo.iter().all(|sample| sample.is_finite()), "rendered stereo output must be finite");
    let peak = stereo.iter().map(|sample| sample.abs()).fold(0.0_f32, f32::max);
    assert!(peak > 1e-4, "Headless AudioSink should synthesize non-silent stereo audio, peak={peak}");

    Ok(())
}

#[test]
fn headless_running_settings_reads_blocking_workers_flag() {
    // Catches a missing or broken `--running.blocking-workers` flag on `Headless`.
    use crate::RunningSettings;
    use crate::native::{Invocation, Invoked, NativeLayers};
    use aethereal_data::config::RootSettings;
    use aethereal_substrate::RUNNING;
    use core::num::NonZeroU32;
    use std::ffi::OsString;
    use std::iter;

    let empty_env = iter::empty::<(OsString, OsString)>();
    let default_read = Headless::program()
        .read("test", Invocation::new(["test"], empty_env.clone()))
        .expect("default invocation parses");
    let Invoked::Run(default_program) = default_read else {
        panic!("expected Invoked::Run for default invocation");
    };
    let mut default_config = default_program.configuration().expect("default config decodes");
    let default_running = RunningSettings::take(&mut default_config, RUNNING).expect("running section decodes");
    assert_eq!(default_running.blocking_workers, None);

    let configured_read = Headless::program()
        .read("test", Invocation::new(["test", "--running.blocking-workers", "12"], empty_env))
        .expect("blocking-workers invocation parses");
    let Invoked::Run(configured_program) = configured_read else {
        panic!("expected Invoked::Run for configured invocation");
    };
    let mut configured_config = configured_program.configuration().expect("configured config decodes");
    let configured_running = RunningSettings::take(&mut configured_config, RUNNING).expect("running section decodes");
    assert_eq!(configured_running.blocking_workers, NonZeroU32::new(12));
}

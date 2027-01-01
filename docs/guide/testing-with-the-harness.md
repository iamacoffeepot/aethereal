# Testing an Actor with the Harness

`aethereal_substrate::harness::Harness` (ADR-0036) lets a test participate in an engine as a typed actor on the
outside: it sends mail (`tell`), makes requests (`ask` / `answer`), answers requests sent to it (`asked` / `reply` /
`unanswered`), reads mail sent to it (`heard`), steps turns, advances virtual time, and inspects actor state and
recorded turns — all without shared locks, atomics, or sleeps.

## Choosing `Harness::bare` vs `Harness::of`

- **`Harness::bare(engine)`** wraps a bare `Engine` on a `Bench` with a **deterministic stepped clock**:
  - Zero chassis threads are spawned.
  - `harness.advance(Duration)` moves the engine's clock (`turn.now()`) forward explicitly, so time-based logic and
    request deadlines (`Due::Before`) are 100% deterministic and never flaky.
  - `harness.set_wall_time(WallTime)` sets the wall time every later step carries (`turn.wall_time()`), the Unix epoch
    until it is set, so what an actor dates is deterministic too. A `Harness::of` test fixes it on its host with
    `harness.host().set_wall_clock(WallClock::Fixed(..))`.
  - `harness.set_turn_length(Duration)` states how long every turn of a later step is measured to take, no time until it
    is set, so what the engine makes of slow turns (`turn.recent_stalls()`) is tested without one. Set it between steps
    to make one step's turns slower than another's.
  - Waiting verbs (`answer`, `heard`, `asked`) step the engine up to a fixed step budget (`Budget::Steps`) and fail
    with `Unheard::Spent` naming what they waited for if nothing arrives.
- **`Harness::of(program)`** bootstraps a full `Program<Headless, Roots>` on native workers (`Budget::Real`), so tests
  can exercise real TCP, files, processes, and `Bootstrap` wiring end to end.

## Observing without shared state

Do not smuggle observations out of actors through static locks, atomics, or channels:

- Query actors with typed mail (`ask` / `answer`) or read their state directly with `harness.state(actor_ref)`.
- Inspect what ran with `harness.step_turns()` or `harness.settle_turns()`.
- Check that no unexpected mail arrived at the outside with `harness.rest()`.
- When testing a `Harness::of` program whose chassis thread produces an asynchronous side effect, wait with
  `aethereal_chassis_headless::waiting::until` rather than `thread::sleep`.

## Example 1: deterministic actor test with `Harness::bare`

Tests one-way mail (`tell`), direct state inspection (`state`), typed request/reply (`ask` / `answer`), and
deterministic virtual clock advancement (`advance` observed through `turn.now()`):

```rust
use aethereal_actor::{Answered, Fault, Time, Turn, actor};
use aethereal_data::Plain;
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Harness, Unheard};
use core::time::Duration;
use std::num::NonZeroUsize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guide.harness.add")]
struct Add(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guide.harness.read")]
struct Read;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guide.harness.snapshot")]
struct Snapshot {
    total: u32,
    at_millis: u64,
}

#[derive(Debug, Default, Plain)]
#[kind(name = "aether.guide.harness.accumulator_config")]
struct AccumulatorConfig;

#[derive(Debug, Default, Plain)]
#[kind(name = "aether.guide.harness.accumulator")]
struct Accumulator {
    total: u32,
}

#[actor]
impl Accumulator {
    fn begin(_: AccumulatorConfig) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[tell]
    fn add(&mut self, Add(amount): Add) -> Result<(), Fault> {
        self.total += amount;
        Ok(())
    }

    #[request]
    fn read(&mut self, _: Read, turn: &mut Turn<'_, Self>) -> Result<Snapshot, Fault> {
        let elapsed = turn.now().saturating_duration_since(Time::ZERO);
        let at_millis = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        Ok(Snapshot { total: self.total, at_millis })
    }
}

fn main() -> Result<(), Unheard> {
    let setup = Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 20, 0)
        .add_root::<Accumulator>(&(), AccumulatorConfig)
        .expect("accumulator root begins");
    let mut harness = Harness::bare(setup.ready())?;
    let acc = harness.root::<Accumulator>();

    // One-way `tell` updates state; observe both via `state()` and via typed request/reply.
    harness.tell(acc, &Add(10))?;
    harness.tell(acc, &Add(32))?;
    harness.settle();
    assert_eq!(harness.state(acc)?.total, 42);

    // Advance virtual time deterministically without sleeping.
    harness.advance(Duration::from_millis(250));
    let asked = harness.ask(acc, &Read)?;
    assert_eq!(harness.answer(asked)?, Answered::Yes(Snapshot { total: 42, at_millis: 250 }));
    assert!(harness.rest().is_empty());
    Ok(())
}
```

## Example 2: testing a full `Program` with `Harness::of`

When a test needs `Bootstrap` wiring or real chassis roots (`Files`, `Tcp`, `Tools`), pass a `Program` to
`Harness::of`:

```rust
use aethereal_actor::{Answered, Fault, actor};
use aethereal_chassis_headless::Headless;
use aethereal_data::Plain;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Host};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guide.harness.ping")]
struct Ping(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guide.harness.pong")]
struct Pong(u32);

#[derive(Debug, Default, Plain, Bootstrap)]
#[kind(name = "aether.guide.harness.echo")]
#[settings]
struct Echo;

#[actor]
impl Echo {
    fn begin(echo: Self) -> Result<Self, Fault> {
        Ok(echo)
    }

    #[request]
    fn ping(&mut self, Ping(n): Ping) -> Result<Pong, Fault> {
        Ok(Pong(n + 1))
    }
}

fn main() -> Result<(), Unheard> {
    let mut harness = Harness::of(Headless::program().root::<Echo>())?;
    let echo = harness.root::<Echo>();
    let asked = harness.ask(echo, &Ping(41))?;
    assert_eq!(harness.answer(asked)?, Answered::Yes(Pong(42)));
    Ok(())
}
```

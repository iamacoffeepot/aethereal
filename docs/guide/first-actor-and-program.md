# Writing Your First Actor and Program

An Aethereal **program** is a typed list of **root actors** hosted on a **chassis** (an implementation of
`aethereal_substrate::Host`, such as `Headless`, `Desktop`, or the browser chassis). Actors communicate only by typed
mail: no shared mutable state, no blocking calls, and no ad-hoc threads.

## Core traits and attributes

- **`Plain` or `Bound` + `#[kind(name = "...")]`** (`aethereal_data`): every mail type, actor config type, and actor
  state type is a named `Kind` with a schema and binary encoding. Bare `()` is not a `Kind`: an actor with no config
  fields defines a small unit struct (such as `struct CounterConfig;`) or takes `Self` directly when its state is
  `Plain`. Use `#[derive(Plain)]` for pure data, and `#[derive(Bound)]` when a type carries actor references
  (`ActorRef<T>`, `ProtocolRef<P>`), blobs (`Bytes`), or held reply tickets (`Held<T>`).
- **`#[actor]`** (`aethereal_actor`): placed on an `impl MyActor` block. It generates `Actor`, `Handles`, `Root`,
  `Depends`, and `Spawns` from the methods you write:
  - `fn begin(config: Config) -> Result<Self, Fault>` (optionally taking `&mut Beginning<'_, Self>`) constructs the
    actor.
  - `#[tell]` marks a one-way message handler.
  - `#[request]` marks a request/reply handler whose return type `Result<Reply, Fault>` (or `Result<Later<Reply>,
    Fault>`) declares the answer kind.
  - `#[answer]` marks a handler for the answer to an outgoing `turn.to(...).ask(...)` call, paired with the state you
    attached to that request.
  - `#[actor(depends(A, B), spawns(C))]` lists the roots this actor reaches by typed `path::<T>(())` (`Actor::Depends`)
    and any child actor types it spawns (`Actor::Spawns`). The program verifies this closure at compile time
    (ADR-0059): calling `turn.to(path::<Counter>(()))` without listing `Counter` in `depends(...)` — or without
    listing `.root::<Counter>()` in the `Program` — fails to compile.
- **`Bootstrap<H>`** (`aethereal_substrate`): explains how a root starts up on a chassis `H` — which configuration
  section it reads (`SECTION` / `Settings`), what values it takes from roots bootstrapped earlier (`Needs`), what it
  provides to roots bootstrapped later (`Provides`), and how it calls `cx.begin(&key, config)` (ADR-0029).
  - For a singleton root whose `Config` is its settings (`Default + Plain` with `#[settings]`) and that needs and
    provides nothing, derive it with `#[derive(aethereal_substrate::Bootstrap)]`.
  - Implement `Bootstrap<H>` manually when a root validates settings, registers chassis resources, uses a non-unit key,
    or consumes values provided by an earlier root.
- **`Program<H, Roots>`** (`aethereal_substrate`): built from `Headless::program()` (or `Desktop::program()`) by
  chaining `.root::<T>()` or `.root_with::<T>(settings)`. In a binary, finish with `.launch("my_program")` from
  `aethereal_chassis_headless::native::NativeLayers` to read CLI flags, environment variables, and config files; in a
  test, hand the `Program` to `Harness::of(program)`.

## Complete example

Two roots: `Counter` increments a count on each `Next` request; `Greeter` declares `depends(Counter)` so it can reach
`Counter` through `path::<Counter>(())` without passing references through config. Because `Greeter` holds an
in-flight `Held<Greeting>` while waiting for `Counter`, `Greeter` derives `Bound`.

```rust
use aethereal_actor::{Answered, Fault, Held, Later, Turn, actor, path};
use aethereal_chassis_headless::Headless;
use aethereal_data::{Bound, Plain};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Host};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guide.first.next")]
struct Next;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.guide.first.count")]
struct Count(u64);

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.guide.first.greet")]
struct Greet {
    who: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.guide.first.greeting")]
struct Greeting(String);

#[derive(Debug, Default, Plain)]
#[kind(name = "aether.guide.first.counter_config")]
#[settings]
struct CounterConfig;

#[derive(Debug, Default, Plain, Bootstrap)]
#[kind(name = "aether.guide.first.counter")]
struct Counter {
    seen: u64,
}

#[actor]
impl Counter {
    fn begin(_: CounterConfig) -> Result<Self, Fault> {
        Ok(Self { seen: 0 })
    }

    #[request]
    fn next(&mut self, _: Next) -> Result<Count, Fault> {
        self.seen += 1;
        Ok(Count(self.seen))
    }
}

/// Carried across the async ask to `Counter` so `Greeter` knows who to answer.
#[derive(Debug, Plain)]
#[kind(name = "aether.guide.first.pending_greet")]
struct PendingGreet {
    who: String,
    ticket: u64,
}

#[derive(Debug, Default, Plain)]
#[kind(name = "aether.guide.first.greeter_config")]
#[settings]
struct GreeterConfig;

#[derive(Debug, Default, Bound, Bootstrap)]
#[kind(name = "aether.guide.first.greeter")]
struct Greeter {
    next_ticket: u64,
    waiting: Vec<(u64, Held<Greeting>)>,
}

#[actor(depends(Counter))]
impl Greeter {
    fn begin(_: GreeterConfig) -> Result<Self, Fault> {
        Ok(Self::default())
    }

    #[request]
    fn greet(&mut self, Greet { who }: Greet, turn: &mut Turn<'_, Self>) -> Result<Later<Greeting>, Fault> {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        let (held, later) = turn.hold();
        self.waiting.push((ticket, held));
        turn.to(path::<Counter>(())).ask(&Next, &PendingGreet { who, ticket })?;
        Ok(later)
    }

    #[answer]
    fn counted(
        &mut self,
        (answered, PendingGreet { who, ticket }): (Answered<Count>, PendingGreet),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pos) = self.waiting.iter().position(|(t, _)| *t == ticket) else {
            return Ok(());
        };
        let (_, held) = self.waiting.swap_remove(pos);
        let text = match answered {
            Answered::Yes(Count(n)) => format!("hello #{n}, {who}"),
            Answered::No(_) => format!("hello, {who}"),
        };
        turn.answer(held, &Greeting(text))?;
        Ok(())
    }
}

fn main() -> Result<(), Unheard> {
    let program = Headless::program().root::<Counter>().root::<Greeter>();
    let mut harness = Harness::of(program)?;

    let greeter = harness.root::<Greeter>();
    let first = harness.ask(greeter, &Greet { who: String::from("world") })?;
    let second = harness.ask(greeter, &Greet { who: String::from("aethereal") })?;

    assert_eq!(harness.answer(first)?, Answered::Yes(Greeting(String::from("hello #1, world"))));
    assert_eq!(harness.answer(second)?, Answered::Yes(Greeting(String::from("hello #2, aethereal"))));
    Ok(())
}
```

## Notes

- **Root order**: roots bootstrap in the order listed. If root `B` takes a value in `Bootstrap::Needs` that root `A`
  returns in `Bootstrap::Provides` (for example `Tcp` providing dialers, or `Files` providing file roots), list `A`
  before `B`.
- **Launching a binary**: replace `Harness::of(program)` with
  `aethereal_chassis_headless::native::NativeLayers::launch(program, "my_program")`. That parses CLI flags,
  `MY_PROGRAM_*` environment variables, and an optional config file, then runs the engine until exit.
- **Why there is no `Sends` list**: ADR-0059 replaced the older `Actor::Sends` list with `Actor::Depends` (roots
  reached by typed path) and `Actor::Spawns` (child actor types spawned). Every individual `send` and `ask` is still
  checked against the target's `Handles` list where it is written.

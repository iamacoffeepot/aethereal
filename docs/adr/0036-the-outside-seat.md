# ADR-0036: The outside seat, through which a test asks and is asked

- **Status:** Accepted
- **Date:** 2026-10-28

## Context

A test of an actor wants what a caller of that actor gets: send it something, step the engine, and read back the typed answer. The engine gives a test no way to do that.

What it gives instead is two one-way roads, both for a chassis rather than a test:

- **In:** a source (ADR-0010: `Engine::source`, `Feed`, `Engine::bring`). The chassis pushes events onto a feed, and the engine brings each in between steps as mail from the source's owner to itself. Nothing comes back along it.
- **Out:** a controller (ADR-0019: `Controller`, `Requests`). The actor that owns one pushes requests the host takes between steps. They are values on a queue, not mail: nothing can answer them, and they are not typed by any protocol.

So every test so far writes an actor of its own to stand in for the caller, and has that actor record what happened somewhere the test can read it after stepping. Somewhere is a static: a `thread_local!` or `Mutex` log of lines (`SAID`, `say`, `said` in `aethereal-substrate/tests/streams.rs` and about twenty more files), or atomics (`PORT`, `DONE` in `aethereal-chassis-headless/tests/http.rs`). That has three costs.

- What the test asserts on is text the stand-in formatted, not the value the engine delivered. A stand-in that formats wrongly, or two that write the same line, pass or fail for the wrong reason.
- A static is shared by every test on its thread or process, so each test must drain it first, and the order in which tests run can leak lines between them.
- Every answer a test wants needs a handler written for it (`Handles<Answer<O, C>>`) on the stand-in, so a test grows a new actor for each thing it asks.

The obvious fix, one harness actor that runs whatever a test orders, fails on that last point. An actor handles each answer kind through its own `Handles<Answer<O, C>>` impl, fixed when it is compiled, so one generic actor cannot receive whatever answer kind a test asks for.

A test also needs to be asked. An HTTP stack asks its handler, the last of its layers, a `Request<A, C>` (ADR-0035), and a test of it wants to be that handler: take the request, decide, and answer with a typed `Response`.

## Decision

**The engine seats one actor for the host to speak through, the outside.** It is a root like any other, made by the host as the engine is set up. Its code is the engine's own: a `Runs` (ADR-0013) that takes every piece of mail it is handed, whatever its kind, and pushes it, still written, onto a queue the host takes from between steps, as a controller's requests are taken (ADR-0019: `Requests::take`). It runs no handler and sends nothing in its turns.

Because it sits in a seat (`Holding::Here`), everything the engine keeps for an actor, it keeps for the outside unchanged: its life (`Lives`), its stream, the requests it asked and is waiting on (ADR-0017: `Held::waiting`), the requests it holds (`Held::debts`), and its watches. No view learns of a second kind of actor.

**The host sends from the outside between steps,** as it brings a source's events (`Engine::bring`): written into the arena for mail sent between steps, with the outside as the sender, each the root of a chain of its own (ADR-0012). The engine counts them as the outside's sends, so a request it asks has a mail id like any other (ADR-0017: `MailId`), and its answer routes back to the outside's seat, where the outside's turn puts it on the queue.

**A harness is a host and its outside, which a test owns and steps.**

```rust
let program = Headless::program().with_cycle::<(Tick,)>().root::<Tcp>();
let mut harness = Harness::of(program)?;
let tcp = harness.root::<Tcp>();                                      // ActorRef<Tcp>, proven when the program was built
let listen = Listen { port: 0, interface: Interface::Loopback, framing: Framing::Chunks { most_bytes: 1024 } };

let listening = harness.ask(tcp, &listen)?;                           // Asked<Listening>: a ticket typed by the answer
let Answered::Yes(Listening::Bound { port, .. }) = harness.answer(listening)? else { panic!("bound") };

// .. a stack of the test's own, whose last layer is the handler the outside stands in for (ADR-0035)
let request = harness.asked::<Request<(), ()>>()?;                    // Requested<Request<(), ()>>: a request asked of the outside
harness.reply(request, &Response::new(Status::Ok, "text/plain", b"hi".to_vec()))?;
```

- **Asking.** `Harness::ask(target, &kind)` builds only when the target's protocol answers the kind with one kind (ADR-0016: `Carries<K>::Answers`), the same check a turn's ask makes. It answers with `Asked<O>`, which holds the request's mail id and is typed by the answer. `Harness::answer(asked)` steps until that request's answer is on the queue and decodes it as `Answered<O>`, so a test sees `Unanswered::Ended`, `Failed`, `Unreplied`, and `Faulted` as the asker would. `Harness::tell` sends mail that asks for nothing. Requests asked before a step land in that step, so asking several and waiting on them is a batch: `Harness::answers` takes a tuple of `Asked`, or a `Vec` of one type, and answers with the same shape, each of its own type, under one budget.
- **Being asked.** `Harness::protocol::<P>()` makes a `ProtocolRef<P>` to the outside. The outside takes every kind, so the reference is as true for it as `ActorRef::protocol` is for a type that handles each of `P`'s kinds. For the same reason its declaration says it takes every kind, so a `turn.cast` of a reference to it, which a subscribe makes, holds: a guest cannot declare this. `Harness::asked::<K>()` steps until mail of kind `K` asked of the outside is on the queue and answers with `Requested<K>`: the request, and what `Harness::reply` answers it with. A held request the test never answers waits, since the outside never ends.
- **Hearing.** A test's own actor that talks to the test as a peer takes a `ProtocolRef<P>` to the outside in its config and tells it, and `Harness::heard::<K>()` takes what it told, decoded. It is for mail that is part of what the test exercises, never for an actor to report on itself: see the turn record and state reads below.
- **Reading the queue.** The queue keeps what arrived in order. `asked`, `answer`, and `heard` each take the first entry that matches what they ask for and leave the rest, and `Harness::rest` answers with what is left, so a test can assert that nothing else came. Mail of a kind other than the one asked for is a typed refusal naming both kinds, never a panic inside the harness.
- **Stepping.** `Harness::step` runs one step. Every verb that waits steps until what it waits for has arrived or its budget is spent, and refuses with where it stood. Over a bare `Engine` the default budget is a count of steps and the clock is one the test moves (`Harness::advance`), so a run is the same every time. How long a turn is measured to take is the test's to say too (`Harness::set_turn_length`, no time until it is set), so a test of what the engine makes of slow turns, such as the stalls it records, runs none. Over a host whose own threads do work the test waits on, such as the headless host's sockets and jobs, the default budget is real time (30 seconds) and `Steps::park_idle` parks the waiting thread on the engine's waker when idle rather than spinning. What a test reads by asking or from state rather than from an arrival, such as a log that grows or a view that changes, it waits on with `Harness::wait_until(check)`: `check` runs first, so a wait already met spends no step, and again after each single step, so over a bare engine no state that holds for one step is missed and none is stepped past; over a host whose own threads do work, it parks as the other verbs do while the engine is idle, so a `check` that asks and waits for its own answer is not run again until something wakes the engine. What `check` refuses with ends the wait at once. Callers driving long-running workloads can override the per-harness budget at runtime via `Harness::with_budget` or `Harness::set_budget` (including `Budget::Unlimited`).

**What a test observes of a turn, it reads from outside the turn.** Mail to the outside is mail: a failed turn's is dropped, each piece takes a count, and a turn's first send may fuse. A test of those mechanics that had its actors report by mail would change what it measures, and would never hear from a turn that failed. So no actor reports on itself. A test reads two things, neither of which an actor takes part in.

- **The turn record.** Behind the `harness` feature, the engine records each turn it runs, of a waiting item or a hop, and each closing turn: the actor, the step, how the turn came to run, the item still written, and how it ended. Nothing is sent or counted, so a turn runs the same whether it is recorded or not, and a turn that failed is recorded as one that did not. The item is copied without a pin on any blob its mail refers to, so a record holds nothing in the engine's store (ADR-0014): a test that records every turn and never takes them leaves the blob budget, the recycling of a freed blob's buffer, and the unloading of a guest's module as they would be unrecorded. A blob read out of a recorded turn is refused as unheld; a test reads a blob from what the outside took, which keeps its pins until the test lets it go. Each part records its own turns, gathered in the order of the parts, so a run reads the same every time, though across parts it is no single timeline. `Harness::step_turns` steps once and answers with that step's turns, each read as the mail its actor was handed. `Harness::settle_turns` steps until the engine is idle and answers with every turn. It is only over a bare engine, since a host's own threads can bring work to an idle one.

  ```rust
  let turns = harness.step_turns();
  assert_eq!(turns[0].read::<Note>()?, Note::new("fail"));
  assert!(turns[0].failed());
  assert!(turns[2].is_hop());
  ```

- **State reads.** What only an actor knows, such as whether a lookup found a child, it keeps in a typed field of its own state. `Harness::state(reference)` reads that state between steps, by downcasting the `Runs` in its seat. An actor that has ended has no state left to read, so a test of one reads the turn record; a guest's state lies in its instance, so a test of a guest reads the turn record too.

  ```rust
  assert_eq!(harness.state(node)?.found, [true]);
  ```

**The harness lives in `aethereal-substrate`, behind a `harness` feature.** The outside is engine code, and the substrate's own tests use the harness under `cfg(test)`. Any other crate turns the feature on in its dev-dependencies. A host the harness steps implements one trait there, which gives the harness its engine between steps and runs a step; the headless host implements it.

**A test that needs a whole program bootstraps it on a desk.** A desk is a host of the test's own, named with `desk!(struct Desk(Kept))`, or `desk!(struct Desk(Kept, Running))` when the test reads a section of its own. It bootstraps a program as a chassis does (ADR-0029), its roots in order, each handed what the roots before it provided, on a hosting of `&mut Kept` the roots' bootstraps keep their ends on; it keeps that, and the settings it read, for the test to read back; and it runs nothing itself. Its engine is stepped as a bare engine's is, on the test's thread at a time the test moves, so `Harness::of(program)` over it steps it, advances it, and settles it to whatever end the test chooses. The test names its own host type, rather than a generic one the harness owns, so that a test may write a bootstrap on it for a root of another crate, a window root or a renderer: `Bootstrap<Desk<Kept>>` for a root the test does not own is a foreign trait over foreign types, which the orphan rule refuses. The macro writes only the host's impls; what a desk does is the harness's `Desk<Kept, Running>`, which the host derefs to.

**Two of those bootstraps are given.** Every test that draws needs the same window root and the same renderer, and differs only in the window's size, the GPU, and which of the chassis's ends it reads. `aethereal_window::harness::open_one`, and `open_none` for a program with no window, and `aethereal_render::harness::begin_on` are those bootstraps, over `Bootstrapping<'_, H, A>` for any host `H`, so the `impl` the orphan rule asks of the test is one call, and the test keeps the ends it answers with. The renderer begins with the program's root list, as on a chassis, so a screen's list is walked from the root that placed it. A test of a screen writes neither: `aethereal_ui::harness::Desk` is a desk with both, one window and a renderer on a device that draws nothing, and the test bootstraps the roots of its own crate on it, which the orphan rule allows. A test with a root of a third crate that no chassis bootstraps for it, a files root over memory say, still names its own desk. Each is behind its crate's `harness` feature, which only a dev-dependency turns on, so no release build holds any of it.

## Consequences

- Tests assert on the values the engine delivered, decoded by the type the test asked for, not on lines a stand-in formatted, and tests of the engine's mechanics assert on the turns it ran, hops and failures among them, where they could once only infer them from the order of lines.
- No test keeps a static. Each harness owns its engine and its queue, so tests are independent of the thread they run on and of each other.
- A test needs an actor of its own only for the behaviour under test. One that only stood in for a caller goes away.
- HTTP's unanswered cases become ordinary assertions: the harness, as the handler, can end, fail, or stay silent, and the test reads the status the client got.
- The engine grows recording points where turns run, compiled out unless the `harness` feature is on, so a program pays nothing for them.
- The engine grows one seat it makes for itself, and between-steps sends from it on the path `bring` already takes. Nothing a program runs can reach the outside except through a reference the host handed in, and a program not run by a harness has no outside.
- `ProtocolRef` gains a second maker outside a turn, `Harness::protocol`. It is the one reference in the engine whose truth rests on the receiver taking every kind rather than on its declared handlers.
- Follow-on work, in order: the outside seat and the harness, then the tests replaced crate by crate (`aethereal-substrate`, `aethereal-actor`, `aethereal-chassis-headless`, `aethereal-chassis-browser`, `aethereal-window`), adding the HTTP cases no test covers today, and then MCP.

## Alternatives considered

- **One harness actor that runs the test's orders.** An actor handles each answer kind through an impl fixed at compile time, so a generic one cannot receive whatever a test asks for without an erased handler hook in the engine, which is the outside under another name and with a handler table in the way.
- **A source in and a controller out.** A controller's requests are plain values, not mail, so nothing could answer them and no protocol types them; the test would still read what an actor chose to push.
- **A stand-in actor per test, reporting through a channel instead of a static.** It removes the sharing between tests but keeps the formatted lines and the new actor for every answer kind.
- **Actors that report by mail to the outside.** It holds for an actor that only stands in for a caller, and fails for a test of the engine's mechanics: a failed turn's report is dropped with its mail, each report takes a count, and the first of a turn's sends fuses to the outside in place of the send under test.
- **Actors that report through the engine's log.** A line is no send and a failed turn keeps its lines, but a test would still assert on text an actor formatted, which this decision exists to end, and a log is kept per actor, so the order across actors is lost.
- **An outside that is not seated, its mail taken off the stream before it is run.** Every view would need to know of an actor that is not in the table, and the requests it asks would have nowhere to be kept.

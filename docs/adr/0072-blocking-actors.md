# ADR-0072: Blocking actors

- **Status:** Proposed
- **Date:** 2026-12-10

## Context

Every turn runs inside a step (ADR-0011: `Engine::plan`, `Reading::run`, `Engine::apply`). A turn that computes for a long time holds up the step it runs in, and every actor whose turns wait on that step. Work that is long by nature reaches the engine today as a job (ADR-0018: `Job`, `Runner::Compute`, `Jobs::start`). A job is a function of its bytes: it reads no actor's state, keeps nothing from one run to the next, and its answer is mail its actor handles in a later turn. An actor whose work is long and stateful (a language server's index, a compiler session, an interpreter holding a heap) must then split itself into an actor and a stream of jobs, and carry its state across the boundary in every request and answer.

What is already decided and leaned on here:

- **Steps, parts, and fused hops** (ADR-0011, ADR-0013: `Engine::step`, `Folding::fold`, `Hops`). Every view folds the same in whatever order turns come.
- **Mail, chains, and the stream** (ADR-0012, ADR-0017: `Streams`, `Waiting`, `Debts`, `Owes::Holds`, `Owes::Answers`, `Unanswered`). A request is filed as a debt of the actor that holds it, and answered `Unanswered::Ended` once that actor ends (`Debts::take_all` in the closing turn).
- **Generations** (ADR-0008: `Seated`): mail to an actor that has ended is dropped, even once another actor sits in its seat.
- **Blobs and their pins** (ADR-0014, ADR-0042: `Bytes`, `Puts`, `pins::change`, `Engine::sweep_blobs`).
- **Jobs, the bell, and the feed of finished work** (ADR-0018: `Finish::done`, `Bell::ring`, `Engine::bring`). A thread outside the engine pushes onto a queue no one waits on, and the engine brings what it pushed in between steps.
- **The host's blocking crew** (`aethereal-chassis-headless`'s `BlockingCrew`, `GroupHint`): one queue for each group of cores that share a last-level cache, with each thread taking from the others once its own is empty (ADR-0011).
- **Deadlines** (ADR-0041: `Deadlines`, `Engine::arm`, `Alarm`), which wake the host through a `Sleep` it runs on the engine's behalf.
- **Guards and typed references** (ADR-0058, ADR-0059: `Turn<'a, Me, F>`, `ActorRef<T>`, `Spawn`).

## Decision

**An actor's type has one of two colors: sync, as every actor has been, or blocking (`#[actor(blocking)]`). A blocking actor's turns run one at a time, apart from the steps, on the host's blocking crew. Each turn reads a snapshot of the step its item arrived in, and is folded whole into the step it lands in. Mail between the colors is the same typed mail through the same references, so the color does not spread to the actors that talk to it. A blocking turn's type (`BlockingTurn`) leaves out what would read the live engine or stand something up beside the steps.**

### 1. Two colors, one mail

`Actor` gains `type Mode: TurnMode`, either `SyncTurn` or `Blocking`, and `const DEADLINE_NANOS: Option<u64>`. `Turn<'a, Me, F = Anyone, M = SyncTurn>` takes the color as its third parameter, and `BlockingTurn<'a, Me, F = Anyone>` is `Turn<'a, Me, F, Blocking>`. Every handler of a type takes a turn of the type's own color (`Handles::handle`, `Receives::handle`, both written against `<Self as Actor>::Mode`), so a blocking type's handler that names a sync turn does not build.

The color belongs to the actor, never to a handler. Each item an actor takes is then handled under one rule, its turns keep their order, and its state is in exactly one place: in its seat between turns, or with the one turn in flight. A handler-level color would let one actor's sync and blocking turns race over its state.

Mail does not carry the color. A sync actor sends to, asks, and is answered by a blocking actor through an `ActorRef<T>` or a `ProtocolRef<P>`, exactly as it would a sync one. Neither side's code names the other's color.

`#[actor(blocking)]` emits `type Mode = Blocking`. `#[actor(blocking, deadline_millis = N)]` also emits `DEADLINE_NANOS = Some(N * 1_000_000)`, with the multiplication checked, and `N` must be more than nought. The macro refuses `deadline_millis` without `blocking`, and `spawns(...)` with it, so a blocking type's `Spawns` is `()`. `Declared::is_blocking()` and `Declared::deadline_nanos()` carry the color to the engine, which reads only what the type declared.

### 2. What a blocking turn may do

`Turn`'s methods fall into three blocks:

- **Shared by both colors:** sending and asking (`to`, `Mailing`), answering and holding (`hold`, `answer`, `answer_now`), reading what the item carries (`from`, `sender`, `chain`), resources (`keep`, `open`, `give`, `take`), its own blobs (`put`, `read`), the step's time (`now`, `wall_time`), logging, and closing (`close`, `quit`). So is `is_cancelled`, which is always `false` in a sync turn.
- **Sync only:** spawning (the `Spawn` trait is implemented for `Doing<'_, Me, F, SyncTurn>` alone), table lookups (`resolve`, `cast`), jobs (`run`), lifecycle and watch subscriptions (`subscribe`, `unsubscribe`, `watch`), the library (`publish`, `load_code`, `commit_code`, `discard_code`), stats (`engine_stats`, `recent`, `logged`), and `interrupt`.
- **Blocking only, in effect:** `is_cancelled` reads what the engine sets: the turn's `CancelToken` natively, through the `Cancels` the turn is opened with (`Turning::cancelled_by`), and in a guest the call out `aethereal_is_cancelled`, which its host answers from the same token, and answers nought for a sync turn's call.
- **Blocking only:** compiling a guest module apart from the library (`compile_code`, which hands back a `CompiledCode` for the turn to keep and give, never taking it in under a blob's id), the turn's stop itself (`cancel_hook`, for a native runtime that runs code the flag cannot reach to register its own stop with `Cancels::on_cancel`), and a blob the item pins as the engine's own shared buffer (`read_shared`, for a runtime that reads the bytes past the turn's borrow while the turn waits on it). Each is work that would hold a step, and so has no place in a sync turn.

Each line of the sync block reads the live table, or stands something up that the step's fold must see whole: a child seated in a part, a job handed to the host, a subscription filed in a view. A blocking turn runs while steps fold around it, so none of these has a meaning there. A method its type does not have is the compiler's check (`E0599`), and a sync turn pays nothing for it.

### 3. Snapshot isolation at step `N`, folded at step `N+k`

A blocking actor's seat holds a stand-in, `Relay`, in place of the actor (`aethereal-substrate`'s `engine::blocking`). The steps run the stand-in as they run any actor: its mail arrives through its stream in its senders' order, fused hops reach it, and its watches, generations, and closing turn are the engine's usual ones. Nothing on the sync path tests a color; the only new work in a step is `Engine::dispatch_blocking`, which returns at once when no turn left.

In the step `N` an item arrives in, the stand-in's turn does the following:

1. **Copies the item out of the step's arena** (`Turning::relay`, `Relayed`), with a pin of its own on every blob the item refers to. A blob the item carries stays readable however many sweeps pass before the turn runs.
2. **Holds the request, if the item is one.** It files `Owes::Holds` under the kind `Relaying`, so the engine does not answer the request `Unreplied` when the stand-in's turn returns. The debt stands until the actor's turn settles it, or the actor ends.
3. **Takes a `Snapshot` of the table.** The snapshot holds the step's time and wall time, and knows four kinds of actor: the actor itself, its parent, the item's sender, and every singleton on the typed paths its type depends on. It also holds the blobs pinned by the item (including an answer's request context) and the blobs currently pinned in the actor's own state — tracked across turns by `Relay` from initial `state_pins` plus per-turn net pin deltas — shared with the store rather than copied (`Table::shared`, or a shared handle to a just-landed turn's `put` until the step folds it into the store). Nothing of the live engine is borrowed.
4. **Sends the actor away** with all of it (`BlockingWork`). The actor's code and state leave the seat with the turn, so nothing in the engine can read them while the turn is in flight.

Once the step has been applied, the engine hands each turn that left to its `BlockingRunner`. The runner calls `BlockingWork::run` once, on whatever thread. The turn's code runs on a `Turning` over the snapshot, writing into an arena and puts of its own. A panic is caught. The changes the turn makes to pins and to the holders of debts are captured on that thread (`pins::apart`, `holders::apart`), not noted into the buffer of whichever thread it happens to be on. The outcome (`BlockingDone`) is pushed onto a queue no one waits on, and the bell rings, as for a job (ADR-0018).

At the next bring, `Engine::bring_blocking` hands each turn back to its stand-in, along with mail from the actor to itself (`BlockingLanded`). In the step `N+k` that mail is handled, the stand-in folds the turn into its own turn (`Turning::land`):

- **Lines** are copied.
- **Mail and asks** are counted on from what the actor has sent since the turn left, which includes the engine's own landing mail.
- **Answers** to held requests become answers under `Relaying`.
- **The request the turn handled** is settled as the turn left it: answered, still held, or neither. When neither, the engine answers it `Unreplied`, or `Unreadable` when its bytes did not read.
- **Blobs the turn put** are handed to the step's writer (`Puts::hand_over`).
- **The captured changes to pins and holders** are noted as the landing turn's own.
- **Resources the turn gave** go with the mail that carries them, their mail ids counted on as the mail's are. One it gave that no mail carries is dropped, and its log records it.

The step then folds all of it exactly as it folds any turn: atomically, in one step, with one context. Mail sent to an actor that ended while the turn was in flight is dropped by generation, as any mail to an ended actor is (ADR-0008). The first turn queued behind it, if any, leaves in the same landing turn, on a snapshot of step `N+k`.

The actor's own blobs are written through a writer of their own, numbered from `2^15` up to one below the writer jobs number their blobs under. The engine keeps these writers in a pool and hands one to each turn as it leaves, so every blob put apart has an id no other blob has had. A writer is given the room the blob budget has left when the turn leaves (ADR-0014). Turns in flight at once may together put more than that, and the budget is checked again as their blobs are taken in.

Resources go with the actor as its state does (ADR-0010). What its `begin` took is kept beside it in its seat (`Resident`), lent to each turn, and to its closing turn (`Closing::lent`), so its `end` opens what it kept. Resources that come with an item are taken out of the engine's arrivals as the item is copied (`Resources::take_arriving_for`, by the item's mail id, `Turning::with_mail`), carried with the turn, and arrive in its keeping as it starts. What the turn does not take is dropped as it returns, and the actor's log records it, as a sync turn's untaken resources are. A turn that panics, fails, or passes its deadline gives nothing: what it gave is dropped and logged, as a failed sync turn's gifts are, so a resource is never handed on by a turn the engine did not keep.

### 4. A bounded inbox

While a turn is in flight, each item that arrives is copied, held as a debt if it is a request, and queued behind it, up to `MOST_BLOCKING_INBOX = 256`. Past that, an item is dropped with a warning in the actor's log, and a request among them is answered `Unreplied` by the engine at once. An actor stuck in a long turn then holds a bounded share of the engine's memory, and its askers learn quickly that it is busy rather than waiting on a queue that only grows.

### 5. Interrupts are the parent's poison pill

`Turn::interrupt(child)` exists only in a sync turn, and only for an `ActorRef<C>` with `C: Actor<Mode = Blocking>`. It sends `Interrupt` (`aether.actor.interrupt`) to the child. The child's stand-in reads it without handing it to the child's code: if the mail comes from any actor other than its parent (`Above`), it is dropped with a warning; from its parent, it acts as a clean poison pill ending the child with [`Cancelled`](aethereal_actor::Cancelled):

- **Pre-execution & runtime hooks:** If the turn has not started yet on a worker thread, `Relayed::run` skips invoking the actor's handler completely. If a turn is in flight, its `CancelToken` is flipped immediately, tripping any registered runtime hook (`BlockingTurn::cancel_hook() -> &dyn Cancels`, e.g. Wasmtime's `EpochCanceller` or WASI) and infecting `BlockingTurn` so fallible resource operations (`open`, `resource`, `keep`, `give`, `take`) fail fast with `Cancelled` via `?`.
- **Engine-enforced boundary:** Whether the child is idle (`State::Home`), in flight (`State::Away`), or waiting to land (`State::Back`), the stand-in ends the child immediately with `Cancelled`, drops queued inbox items (answering every in-flight and queued request `Unanswered::Ended`), releases held blobs and resources, and discards any late landing unread so torn state or stale mail never survives—even if the actor never checks `turn.is_cancelled()`. No secondary `Cancel*` / `Close*` mail is needed alongside `turn.interrupt(child)`.

The interrupt is mail rather than an engine effect, so it is ordered with the parent's other mail to the child, and routing, the views, and the fold needed no new case. Only the parent may interrupt: stopping a child is part of its lifecycle, as its spawn was.

### 6. What ends a blocking actor, and what it leaves

A blocking turn can come back panicked, failed, or past its deadline. In each case the actor ends:

- **Panic.** The landing turn fails with `TurnPanicked`. The actor's state, which the panic may have left torn, is dropped unread, and its closing turn runs nothing of its code.
- **Fault.** The landing turn fails with the turn's own fault. The actor's state is whole, so its closing turn runs its `end`, on the stepping thread, as a sync actor's does.
- **Deadline.** A type with `deadline_millis` gives each turn until the time of the step it left in plus that much. When a step's time reaches the deadline, `Engine::expire_blocking` sets the turn's flag and sends the actor's stand-in `BlockingExpired`. The stand-in then fails with `DeadlinePassed`, dropping the state unread. The deadline wakes the host as a request's does (`Engine::arm`), so it is kept while the turn never returns. A turn that does come back after its actor ended is dropped. Only its changes to pins are noted, as a job's are, and its writer goes back to the pool.

Once the actor has ended, every request its stand-in holds, whether for the turn in flight or one queued, is answered `Answered::No(Unanswered::Ended)` in its closing turn, as any actor's debts are (ADR-0017). An actor whose closing turn runs while a turn is away sets that turn's flag, so the turn can stop early. Torn state is never reused: the engine never hands a later item to a state a turn did not return whole.

### 7. The engine shows its waiting

Two plain values are read off the engine between steps, for a tool or a test, and no turn reads them:

- **`Engine::blocking_in_flight() -> Vec<InFlightBlocking>`** describes each turn in flight: its actor's path and seat, the time it started, how long it has been in flight as of the last step's time, its deadline, the depth of its inbox, and whether it has been asked to stop.
- **`Engine::waiting_asks() -> Vec<WaitingAsk>`** describes every request an actor holds: its asker's path, the holder's path and seat, and the asker's count of the request. These are the edges of the graph of who waits on whom. A blocking actor holds each request it is asked from the step it arrives in, so a cycle of asks through blocking actors, or a cascade of `Ended` answers, can be traced to where it began.

### 8. One crew, near its cache

To prevent cross-library concurrency leaks without manual priority coloring or per-actor semaphores, the engine dispatches blocking turns via **virtual-time fair scheduling (`vtime`) paired with guarded elastic overflow**:

- Each actor kind accumulates virtual worker time (`vtime += elapsed_nanos`) from measured turn execution under Start-time Fair Queuing (SFQ), with active flights' live elapsed time included. A monotonic virtual clock advances to each dispatched turn's start `vtime`, and an idle kind snaps up to that virtual clock on arrival so quiet kinds leap ahead of a kind that just finished a heavy turn without hoarding unbounded credit while idle.
- Base crew slots (`W` L3-local threads) are always filled from the waiting kind with the lowest effective `vtime`, converging to fair CPU share under contention without starving heavy kinds.
- When all `W` base slots are busy and a waiting kind currently has zero turns in flight (`in_flight == 0`), the engine dispatches that locked-out kind to a temporary unpinned overflow worker (capped at `W`, retiring after idle timeout) once either all base workers have been running for 5 ms or the locked-out turn has waited 5 ms. Already-running kinds never spill into overflow slots, avoiding heavy core oversubscription.

A host runs blocking turns on the crew that runs its jobs, never on threads of their own. `aethereal-chassis-headless`'s `Runners` keeps one `Arc<BlockingCrew<BlockingTask>>`, where `BlockingTask` is `Job(JobId, JobType, Taken)` or `Actor(BlockingWork)`. `Runners::blocking_runner()` hands the engine a `BlockingRunner` over that same crew, and `Runners::run_for(engine)` sets both the jobs and the blocking runner. `Headless::build` and the desktop chassis's `App::open` call it. Each turn is handed to the crew with `submit_near(GroupHint::new(near), ...)`. `near` is the cache group its actor's last turn ran on, which `BlockingDone` carries back and the stand-in keeps, so an actor whose state fills a cache comes back to it while a thread there is free.

The harness pumps turns rather than running them on threads (`Engine::blocking_queued`, `Engine::pump_one_blocking`, `Engine::pump_blocking`, `Harness::settle_blocking`). Each pumped turn runs on the test's thread, at the point the test chooses, so a test can state exactly what happened while the turn was away. The engine is complete in this single-threaded mode, as ADR-0001 requires. A browser has one thread: its chassis sets `InlineBlocking`, which runs each turn as it is handed out between steps, holding up the steps for as long as the turn runs.

### 9. What follows

- **PR 3b (implemented)** runs a guest's blocking actor off the steps in a Wasmtime `Instance` of its own:
  - **Its own instances.** The guest's section carries each type's color and deadline (`section::Turns`), so its host reads `Declared::is_blocking()` and `Declared::deadline_nanos()` as a native program does. A blocking guest is taken out of the instance it began in, whatever part it sits in, and its stand-in keeps an `Instances` of its own beside it (`Resident`), lent to each of its turns (`Apart`), its closing turn (`Closing::lent`), and its moves. Its first turn loads its instance there from the shared compiled module (ADR-0071), and every later turn finds it warm. Nothing of a part's instances is touched, and when the actor ends, by a fault, a trap, a stop, or its deadline, its instances go with it, so the memory a stopped turn left is never run again and no other actor shares it.
  - **A stop within a tenth of a millisecond.** A blocking turn is opened with what stops it (`Preparing::cancels`, `Turning::cancels`), none for a sync turn. A guest's host arms the turn's call with an `EpochCanceller` of its own (`arm_epoch`) and registers the canceller with the token (`CancelToken::on_cancel`), which runs it at once when the token was set already. A parent's interrupt, the type's deadline, or the engine dropping sets the token, which moves the engine's epoch: the guest's code traps at its next loop head or function entry, whether or not it ever reads its flag, the turn fails with `Cancelled` (`Broke::Cancelled`), its instance is dropped, and its actor ends, every request it holds answered `Ended`. Every other store of the engine finds its own canceller clear and rides on (`ride_epochs`). Once the call returns, the store rides the epochs again, so a stop asked of a turn that has ended stops none after it.
  - **Moves under ADR-0054.** The stand-in is what the engine moves (`Runs::moving`), when its actor's code moves. Home between turns, it hands each call on to the guest, lent the guest's own instances. With a turn away, it answers that it is behind and `Later`, so its publish's group waits on it, recorded as waiting, and moves once the turn has landed. A publish that would change a guest's color, sync to blocking or back, parks its group (`blocking mode changed`): a seat and a stand-in run turns in ways a move between steps does not turn one into the other.
- **PR 4a (implemented)** moves the compute work that ran as jobs onto blocking actors, each a keyed child of the actor that wants the work, on the same crew:
  - **Module compiles.** The library spawns a `CodeCompiler` for each module of a batch. Its turn compiles the module (`compile_code`), keeps what it compiled, and gives it back with its answer, then closes. The library commits a batch once every compiler has answered, and interrupts the rest when one is refused, so a compiler asked to stop hands nothing back.
  - **WASI runs (ADR-0071).** The WASI root spawns a `WasiWorker` for each run, given a share of the host's executor (`WasiHost`), a resource the chassis hands the root as it bootstraps. The worker's turn runs the module on the crew's thread it runs on, with the turn's stop registered as the run's epoch cancel (`cancel_hook`). Its ask carries its asker's deadline, and once that passes the root interrupts it.
  - **Bundle compiles (ADR-0064, ADR-0065).** The driver compiles a program's bundle on a `ProgramBundleCompiler`, a view's runner a view's on a `ViewBundleCompiler`, and the reactors a reaction's on a `ReactorBundleCompiler`, each a keyed child given a share of the executor the chassis handed its root as a resource (`ProgramCompiler`, `ViewCompiler`, `ReactorCompiler`). Each turn gives back the compiled bundle with its answer, then closes. A compile that panics ends its compiler, and its asker reads the bundle as failed.
  - **Stacks and sizing.** A host's crew runs these turns on threads at least as deep as its roots ask (`Serves<WorkerStack>`), so a bootstrap that runs WebAssembly asks for the stack its settings allow, and no capability keeps threads of its own. By default, `Runners::beside` fills the spare physical cores across spare L3 cache groups left free by step workers up to `MOST_BESIDE_THREADS` (`32`), so 16- to 32-core hosts scale blocking actors without starving step, render, or audio threads; native hosts (`Headless` and `Desktop`, including Bloomery) also expose `RunningSettings::blocking_workers` (`--running.blocking-workers`) to override the exact crew size while keeping every blocking thread on the spare cache groups.
- **PR 4b (implemented)** moves the remaining pure-compute jobs in rendering and Bloomery onto blocking actors on the same crew:
  - **Clip encoding (ADR-0045).** `RecordTool` spawns a keyed `ClipRecorder` child per clip that owns `Handle<ActiveEncoder>` in place across every frame (no `Given<ClipEncoder>` ping-pong per frame, warm L3 cache affinity via `GroupHint`), encodes frames in FIFO order, finishes the MP4 into a blob, and closes.
  - **Frame capture, glyph, and mark generation (ADR-0043, ADR-0052, ADR-0061).** `CaptureTool` spawns keyed `PngEncoder` children, and `Renderer` spawns keyed `GlyphGenerator` and `MarkGenerator` children off the render step thread.
  - **Bloomery startup seeding.** `Boot` and `SabiSeed` spawn `GenesisPreparer` and `SabiSeedPreparer` blocking children to unpack and hash archives and seed toolchains off the step thread.
  - **Bloomery build driver (ADR-0071).** `BuildDriver` runs directly as a `#[actor(blocking)]` root so cold toolchain/base unpacking, planning, and closure blob hashing stay off the step barrier, using bounded chunked `Journal::ReadArtifacts` batches (`64` digests per ask, at most `4` batches in flight) to respect `MOST_BLOCKING_INBOX`.
  - **Git remote packfile runs (ADR-0068).** `FetchRun` and `PushRun` run as `#[actor(blocking)]` children of `GitRemote` so packfile zlib inflate/deflate, delta reconstruction, and SHA-1 hashing stay off the step barrier, with bounded `Stage` concurrency (`64` in flight) on fetch and bounded chunked `Journal::ReadArtifacts` batches (`64` digests per ask, at most `4` batches in flight) on push.
  - **Bloomery reactions and views (ADR-0065).** `Reaction` runs as a `#[actor(blocking)]` child of `Reactors` with `EpochCanceller` wired to `turn.interrupt(child)` on `Stop` and sequential chunked `Journal::ReadArtifacts` batches (`64` digests per ask). Each `ViewRunner` stays a thin sync coordinator (absorbing unbounded `QueryView` bursts, interleaving catch-up with bounded 64-query batches, and running `Runner::Io` snapshot jobs) and spawns a private `#[actor(blocking)]` `ViewWorker` child per live/warming version that owns `Handle<ViewInstance>` across turns with `EpochCanceller` wired to `turn.interrupt(worker)` on `Retire`/`Stop` and at most one request in flight at a time (keeping its blocking inbox depth `<= 1`).
  - **Native files (ADR-0032, ADR-0039).** `DirectoriesMount` spawns up to `files.readers` keyed `DiskWorker` children, which do every read, write, removal, listing, and staged step on the disk, one request in flight for each, in place of a pool of threads the storage kept for itself.
  - Only `Draw` (trivial OS CSPRNG) and `TlsOpen`/`TlsHandshakeStep` (host `Service<dyn TlsConnector>`) remain on `Runner::Compute`.

## Consequences

- An actor whose work is long and stateful is written as one actor with ordinary handlers. It keeps its state across turns and answers its askers as any actor does, and the steps never wait on it.
- The sync path is unchanged. A step with no blocking actor runs the same code as before, plus one length check of an empty queue (`dispatch_blocking`). The views, routing, fusing, and the fold have no new case.
- `type Mode` is a required item of `Actor`, since associated type defaults are unstable. Every `#[actor]` type emits it. The one hand-written `Actor` implementation in the tree (`aethereal-http`'s `forward!`) writes `type Mode = SyncTurn`.
- A blocking turn reads less of the world than a sync one:
  - **Actors.** Its snapshot knows itself, its parent, the item's sender, and its type's declared singletons. A typed path through a keyed actor resolves to nowhere, and a blocking actor reaches such an actor by a reference it holds or was sent.
  - **Blobs.** It reads the blobs its item (and answer context) pins, those it puts itself, and any blob (`Bytes` or `Utf8`) pinned in its own state from `begin` or an earlier turn. `Relay` initializes its held-blob set from `Runs::state_pins` at birth (and after a guest code upgrade commits) and updates it from each landed turn's net state pin deltas, so every snapshot includes the actor's held blobs by `Arc<Stored>` without copying bytes or rescanning actor state.
- A blocking actor's `begin` runs in its parent's turn, as a sync actor's does, and its closing turn runs in a step. Both are short by contract.
- The engine holds a blocking actor's state with the turn in flight, not in its seat, so `Engine::state` reads it only between turns.
- A browser runs blocking turns inline, between steps, so a long turn there still holds up its page. What PR 3b and Web Workers make of that is left to a later ADR.

## Alternatives considered

- **Diverting a blocking actor's mail out of the route and the fold into a queue of its own.** Every view (streams, watches, debts, generations) would then need a second path for blocking actors, and every change to one would need to be made twice. The stand-in keeps one path, at the cost of copying each item once.
- **Blocking handlers on a sync actor.** One actor's state would be reached by turns of both colors, so either the sync turns wait for the blocking one, which is the step stall again, or they race it.
- **Letting a blocking turn read the live table behind a lock.** That makes the fold wait for a turn, and a turn reads a table that changes under it, so what it read would no longer be what any step saw.
- **`Effect::Interrupt` routed to the child's seat.** This adds an effect, a view record, and a case to every fold for what mail already carries, and it would not be ordered with the parent's other mail.
- **Ending only the turn on a panic or deadline, and keeping the actor.** The state the turn had borrowed may be torn, and a later turn would read it as if it were whole.
- **Threads of its own for blocking actors.** These would compete with the job crew for the cores the steps leave free, and keep caches apart that the crew's groups keep warm.

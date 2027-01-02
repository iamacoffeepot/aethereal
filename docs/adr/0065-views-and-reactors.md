# ADR-0065: Views and reactors

- **Status:** Proposed
- **Date:** 2026-12-04

## Context

With `aethereal-bloomery-journal` (ADR-0063) and `aethereal-bloomery-program` (ADR-0064) on `main`, the hub has an append-only ledger of typed events and content-addressed artifacts, plus an off-step WebAssembly `Driver` that executes `Requested` programs and records `Transition` / `Memoized` / `Fault` entries.

Two capabilities are still missing to close the loop into a programmable, reactive system:

1. **Queryable current state (Views):** The journal stores events in sequence order, not domain indexes. Answering questions like *"which tasks are open?"* or *"what is the latest verified patch for branch X?"* by scanning from `Seq::ZERO` on every query does not scale, and hardcoding domain folds in native Rust requires recompiling the hub for every new workflow.
2. **Automated coordination (Reactors):** Programs are leaf computations; something must observe committed events (`Transition`, `HeadMoved`, domain events), inspect current projected state, and emit `0..N` follow-up intents (`Requested` program runs, `HeadMoved` updates, or new domain events) so independent workflows compose through the journal without coupling to one another.

Three architectural constraints shape the design:

- **No step-barrier stalls (ADR-0011):** Replaying tens of thousands of journal entries to warm a view must run in bounded paged batches with per-call fuel and memory caps just like programs (ADR-0064), keeping one-time WASM compilation off the steps on blocking compiler actors (ADR-0072).
- **No duplicated views:** Multiple reactors, UIs, and agents frequently read the same projection (e.g., `tasks`, `prs`). Embedding private views inside every reactor duplicates RAM and replay CPU linearly in the number of reactors and forces full replay on every reactor code edit.
- **No single-mailbox query bottleneck:** High-fanout UI and agent queries across many views should scale across engine partitions rather than serializing behind one coordinator mailbox.

What is already decided and leaned on here:

- **The journal** (ADR-0063: `Entry`, `Seq`, `Cause`, `Ref<K>`, `ErasedRef`, `Blob`, `Head<K>`, `HeadMoved`, `Batch`, `StagedArtifact`, `Causes`, `Journal`, `Listen`, `Advanced`, `Append`, `ReadEntries`, `ReadArtifact`).
- **Programs and the driver** (ADR-0064: `Program`, `ProgramRef`, `Requested`, `Transition`, `Memoized`, `Fault`, `verify_output`, `read_wasm_section`, standalone zero-import WASM ABI, `Resource`-owned Wasmtime stores, pooling allocator, and `aethereal_data::constant` compile-time section encoding).
- **Actor resources, boundaries, and mail** (ADR-0010, ADR-0018, ADR-0022, ADR-0028, ADR-0034, ADR-0042, ADR-0062: `Resource`, `Handle<R>`, `Given<R>`, `Running::take`/`Running::hand`, `Bytes`, `Utf8`, `FixedStr`, `Str`, `KeyName`).

## Decision

**A new crate, `aethereal-bloomery-reactor`, separates shared, long-lived *Views* from stateless, one-off *Reactors*. Both are authored as zero-import `#![no_std]` WebAssembly modules stored in `Journal` as `Ref<Blob>` and deployed via a `Head<ReactorSet>`. A dedicated singleton root actor (`Reactors`, separate from `Driver`) watches `Journal` and `Head<ReactorSet>`, spawns one thin sync child actor (`ViewRunner`) per active view to buffer queries, manage snapshot I/O, and coordinate warm-and-swap upgrades, delegates all WebAssembly view execution (`open`, `restore`, `fold_batch`, `resume`, bounded `QueryBatch`, and `snapshot`) to private `#[actor(blocking)]` child actors (`ViewWorker`, one per live/warming version, with `EpochCanceller` mid-call cancellation wired to `ViewRunner::retire`/`stop` and one-time bundle compilation on a blocking `ViewBundleCompiler` beneath the runner), and runs each triggered reaction as its own instanced `#[actor(blocking)]` child actor (`Reaction`) on the host's blocking crew (ADR-0072), with `EpochCanceller` mid-step cancellation wired to `Reactors::stop` (`turn.interrupt(child)`), chunked `Journal::ReadArtifacts` batches (up to 64 digests per ask), and one-time reactor bundle compilation on a blocking `ReactorBundleCompiler` beneath the root.**

### 1. Crate layout and single feature gate

Mirroring `aethereal-bloomery-journal` and `aethereal-bloomery-program`:

- **`aethereal-bloomery-reactor` (`#![no_std]` + `alloc`, `#![forbid(unsafe_code)]`):**
  - **Core (always enabled, zero `aethereal-actor` dependency):** depends only on `aethereal-data`, `aethereal-bloomery-journal` (`default-features = false`), and `aethereal-bloomery-program` (`default-features = false`). Contains vocabulary and journal kinds, the pure `Cursors` fold, `View` and `Reactor` authoring traits, `ViewEnv` and `ReactorEnv`, single-threaded poll runners, wire codecs, `verify_reaction_output`, compile-time `bloomery.views` / `bloomery.reactors` section encoders + readers, and the `views!(...)` / `reactors!(...)` macros.
  - **Host (`host` feature, default-on on host; disabled in `.wasm` guests with `guest` feature):** isolated behind a single `#[cfg(feature = "host")] mod host;` + `pub use` in `src/lib.rs`. Contains `ViewExecutor` and `ReactorExecutor` traits, `ViewCompiler` / `ReactorCompiler` / `ViewBundleCode` / `ViewInstance` / `ReactorBundleCode` / `SuspendedReaction` actor `Resource`s, `ReactorSettings`/`ReactorConfig`/`ReactorBounds`, `ViewRunner` and `Reaction` child actors, the blocking `ViewBundleCompiler` and `ReactorBundleCompiler` children, `Reactors` root actor, the snapshot store's jobs, and actor mail.
- **Native Wasmtime executors in `aethereal-chassis-headless`** (`cfg(not(target_arch = "wasm32"))`): implement `ViewExecutor`, `ReactorExecutor`, and `Bootstrap<Headless> for Reactors`, which hands them the root as its `ViewCompiler` and `ReactorCompiler` (`cx.hand`, ADR-0010), sharing Wasmtime compilation/limiter/LRU helpers with `src/driver/`.

### 2. Identity, deployment (`Head<ReactorSet>`), and journal kinds

```rust
/// Validated view identifier: 1..=64 bytes matching `KeyName::spells` (also implements `TypedKey` for `ViewRunner`).
pub struct ViewName(FixedStr<64>);

/// Validated reactor identifier: 1..=64 bytes matching `KeyName::spells`.
pub struct ReactorName(FixedStr<64>);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.reactor.view_ref")]
pub struct ViewRef {
    pub bundle: Ref<Blob>,
    pub name: ViewName,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.reactor.reactor_ref")]
pub struct ReactorRef {
    pub bundle: Ref<Blob>,
    pub name: ReactorName,
    pub config: Option<ErasedRef>,
}

/// Active deployment artifact pointed to by `Head<ReactorSet>` (default symbol `"reactors/active"`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.set")]
pub struct ReactorSet {
    pub views: BTreeMap<ViewName, ViewRef>,
    pub reactors: BTreeMap<ReactorName, ReactorRef>,
    pub loop_budgets: BTreeMap<ReactorName, u32>,
}
```

Adding, upgrading, or removing a view or reactor is an ordinary `HeadMoved` event on `Head<ReactorSet>`, giving full audit history and instant rollback.

Journal events emitted by the host:

```rust
/// Records that `reactor` finished reacting to `through`, committed atomically in the same `Batch` as its intents.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.advanced")]
pub struct ReactorAdvanced {
    pub reactor: ReactorName,
    pub through: Seq,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.fault")]
pub struct ReactorFault {
    pub reactor: ReactorName,
    pub entry: Seq,
    pub reason: ReactorFaultReason,
    pub detail: Str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.fault_reason")]
pub enum ReactorFaultReason {
    BundleMissing,
    BundleInvalid,
    UnknownReactor,
    UndeclaredView,
    UndeclaredEmission,
    ConfigMissing,
    ConfigInvalid,
    ViewUnavailable,
    OrphanStaged,
    IntentLimit,
    LoopLimit,
    OutOfFuel,
    OutOfMemory,
    Trapped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.view_fault")]
pub struct ViewFault {
    pub view: ViewName,
    pub entry: Seq,
    pub reason: ViewFaultReason,
    pub detail: Str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.reactor.view_fault_reason")]
pub enum ViewFaultReason {
    BundleMissing,
    BundleInvalid,
    UnknownView,
    OutOfFuel,
    OutOfMemory,
    Trapped,
    Failed,
}
```

A pure fold **`Cursors`** over `&Entry` tracks each reactor's latest committed `ReactorAdvanced::through` (`BTreeMap<ReactorName, Seq>`), enabling exactly-once reaction recovery across restarts without a separate checkpoint store.

### 3. Authoring Views (shared, stateful projections)

```rust
pub trait View: Default {
    const NAME: ViewName;
    const DOC: &'static str = "";
    /// Event kinds (`Event<E>`) and produced artifact kinds (`Artifact<A>`) folded by this view, as a plain Rust tuple.
    type Subscribes: SubscriptionSet;

    type Query: Kind + Decode<Bare> + Encode<Bare>;
    type Answer: Kind + Encode<Bare> + Decode<Bare>;

    /// Fold one matching entry into `&mut self` (may lazily read cited journal artifacts): usually
    /// `dispatch_fold(self, entry, env).await`, handing it to the view's `OnFold` handlers.
    fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> impl Future<Output = Result<(), FaultError>>;

    /// Synchronous, read-only query over current materialized state.
    fn query(&self, query: &Self::Query) -> Result<Self::Answer, FaultError>;

    /// Optional snapshot/restore seam for fast restarts when code hash is unchanged.
    fn snapshot(&self) -> Option<Vec<u8>> {
        None
    }

    fn restore(&mut self, _bytes: &[u8]) -> Result<(), FaultError> {
        Err(FaultError::new(text!("snapshots are not implemented for this view")))
    }
}
```

- **Typed subscription dispatch:** A view or a reactor never matches an entry's kind key or decodes its payload by hand. Each `SubscriptionItem` is also `Deliverable`, naming what a matching entry hands its handler and producing it from `&Entry`:

  ```rust
  pub trait Deliverable: SubscriptionItem {
      type Delivered;
      /// `None` when `entry` does not match; a fault when it matches by key but not by layout, or does not decode.
      fn deliver(entry: &Entry) -> Option<Result<Self::Delivered, FaultError>>;
  }

  #[diagnostic::on_unimplemented(/* names the missing `Event<K>` / `Artifact<K>` */)]
  pub trait OnFold<Item: Deliverable>: View {
      fn on(&mut self, entry: &Entry, value: Item::Delivered, env: &mut ViewEnv)
          -> impl Future<Output = Result<(), FaultError>>;
  }

  #[diagnostic::on_unimplemented(/* names the missing `Event<K>` / `Artifact<K>` */)]
  pub trait OnReaction<Item: Deliverable>: Reactor {
      fn on(
          &self,
          entry: &Entry,
          value: Item::Delivered,
          env: &mut ReactorEnv<Self::Reads, Self::Emits, Self::Config>,
      ) -> impl Future<Output = Result<(), FaultError>>;
  }

  pub async fn dispatch_fold<V: View>(view: &mut V, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError>
  where V::Subscribes: DispatchFold<V>;
  pub async fn dispatch_reaction<R: Reactor>(
      reactor: &R,
      entry: &Entry,
      env: &mut ReactorEnv<R::Reads, R::Emits, R::Config>,
  ) -> Result<(), FaultError>
  where R::Subscribes: DispatchReaction<R>;
  ```

  - **Handler macros (`#[view]`, `#[reactor]`, `#[on]`):** Mirroring `#[actor]`, authors annotate an inherent `impl` block with `#[view(name = "...", query = Q, answer = A)]` or `#[reactor(name = "...", reads = (...), emits = (...))]` and mark each typed handler method `#[on]` (for `Event<E>`) or `#[on(artifact)]` (for `Artifact<A>`). The macro derives `Subscribes` directly from the handler parameter signatures and routes every matching entry through `dispatch_fold` / `dispatch_reaction`, eliminating separate subscription tuples and manual `kind_key` checks.
  - `Event<E>` (for `E: Kind + Decode<Journaled> + Migrate<Journaled>`) delivers `E`: it matches on `entry.kind_key == E::KEY`. When `entry.kind_id == KindId::of::<E>()`, it takes the fast direct `decode::<E>` path; when `entry.kind_id` differs (another layout of the same `KindName`), it fetches the recorded `SchemaNodes` through `ViewEnv::read_schema` / `ReactorEnv::read_schema` (cached per `KindId` on `ViewRun`, backed by `Journal::ReadSchema`) and projects fields by name via `NamedSchema` + `NamedFields` (`Migrate::migrate`, ADR-0054, ADR-0063), faulting only when the schema is unavailable or `E::migrate` rejects a missing required field or incompatible layout.
  - `Artifact<A>` delivers `Ref<A>`: it matches when `produced_artifact(entry)`, a `Transition`'s or a `Memoized`'s `result`, carries `A::KEY`, so a cache hit is delivered as a run is, and faults when `ErasedRef::typed::<A>()` refuses the result's layout.
  - `DispatchFold<V>` / `DispatchReaction<R>` are implemented for `()` (delivering nothing) and every subscription tuple up to 16 items, by the same macro that writes the tuples' contracts, bounded on `V: OnFold<Ti>` / `R: OnReaction<Ti>` for every item. A view or a reactor that subscribes to an item without a handler for it fails to build, with an error naming that `Event<K>` or `Artifact<K>`; one that handles an item it does not subscribe to is never handed it.
  - An entry is delivered to **every** item it matches, in the tuple's declared order, so subscribing to both `Event<Transition>` and `Artifact<A>` hands a run of an `A` to both deterministically. An entry no item matches is handed to none and dispatches to `Ok(())`. The first fault, a delivery's or a handler's, ends the dispatch and is the fold's or the reaction's fault.
  - `fold` / `react` stay the traits' one required entry point, so a view or reactor that wants every entry raw (a wildcard counter, a test of the host's filtering) still writes its own.
- **Memory discipline:** Views store compact indexes, counters, and `Ref<K>` digests—never raw file/blob bodies—and are hard-capped by Wasmtime's `ResourceLimiter` (`view_memory_limit_bytes`).
- **Fast catch-up:**
  1. Host filters entries against `SUBSCRIBES` in native Rust before invoking WASM.
  2. Catch-up feeds matching entries in bounded **batches** (`FoldEntries` -> `fold_batch(entries: &[Entry])`) on a private blocking `ViewWorker` child so thousands of entries fold off the step barrier in a handful of WASM boundary crossings.
  3. Optional `snapshot`/`restore` across optional WASM exports `aethereal_view_snapshot() -> u64` (`ViewSnapshotReply`) and `aethereal_view_restore(len: u32) -> u64` (`ViewRestoreReply`) enables periodic host-local snapshotting keyed by `(ViewRef, Seq)` via `Service<dyn ViewSnapshotStore>` (`ViewSnapshotDirectory` on native hosts). On open, `ViewRunner` loads the latest snapshot at or before `reach()`, verifies its stored journal entry fingerprint at `at_seq` against `Journal`, and restores into a fresh instance; any missing, stale, oversized, or failing snapshot drops any tainted instance and falls back cleanly to replaying from `Seq::ZERO`.
- **Warm-and-swap upgrades:** When `Head<ReactorSet>` points an existing `ViewName` to a new `Ref<Blob>`, its `ViewRunner` compiles v2 once on a `ViewBundleCompiler` child, spawns a separate blocking `ViewWorker` for v2, and warms v2 from `Seq::ZERO` in paged batches on the blocking crew in parallel with live v1's `ViewWorker` serving queries and folds, then swaps v2 in atomically once caught up and interrupts/closes v1's worker.

### 4. Authoring Reactors (stateless, one-off policies)

```rust
pub trait Reactor: Default {
    const NAME: ReactorName;
    const DOC: &'static str = "";
    /// Event kinds (`Event<E>`) and produced artifact kinds (`Artifact<A>`, matching both `Transition` and `Memoized`)
    /// that trigger this reactor, as a plain Rust tuple.
    type Subscribes: SubscriptionSet;
    /// Shared views this reactor may query, as a plain Rust tuple; guaranteed folded through `entry.seq` before `react` runs.
    type Reads: ViewSet;
    /// Events (`Event<K>`), program requests (`Request<P>` or `AnyRequest`), and head moves (`MovesHead<K>`) this
    /// reactor may emit, as a plain Rust tuple.
    type Emits: EmissionSet;
    /// Static deployment configuration artifact bound on `ReactorRef::config` (or `()` for none), pre-fetched once at
    /// deploy time and exposed through `env.config()`.
    type Config: ConfigSpec;

    /// Usually `dispatch_reaction(self, entry, env).await`, handing the entry to the reactor's `OnReaction` handlers.
    fn react(
        &self,
        entry: &Entry,
        env: &mut ReactorEnv<Self::Reads, Self::Emits, Self::Config>,
    ) -> impl Future<Output = Result<(), FaultError>>;
}
```

- **Typed dispatch:** A reactor implements `OnReaction<Item>` for each item of `Subscribes` and reacts through `dispatch_reaction`, with the delivery, ordering, and build-time exhaustiveness of a view's `OnFold` (§3).

- **`ReactorEnv` wraps `aethereal_bloomery_journal::Batch` directly:**
  - `env.read<K>(ref).await` / `env.read_all<K>(&refs).await` / `env.read_batch(batch).await` — lazy batched journal artifact reads (single kind or mixed-kind `ReadBatch` → `FetchedBatch` in one round-trip, typed and erased slots mixed; plain bytes already verified by `Journal`).
  - `env.read_erased(erased_ref).await` / `env.read_all_erased(&erased_refs).await` — the plain bytes of artifacts of kinds the reactor was not built with (such as a `Transition`'s `result`), as `Result<Vec<u8>, ReadError>`, over the same `ReactorStep::Read` round trip: the host and the wire are those of a typed read.
  - `env.config()` — borrows the pre-fetched, decoded static configuration artifact bound on `ReactorRef::config` (or `&()` when `Config = ()`) with zero view queries or per-reaction journal reads.
  - `env.query::<V>(&query).await` / `env.query_all::<V>(&queries).await` (via `Queries<I>`) — typed queries gated at typecheck time by `Reads: ListsView<V, I>` and independently enforced at runtime by the host from the bundle's manifest (`ReactorFaultReason::UndeclaredView`).
  - `env.stage<K>(&value)` — stages an artifact into the reaction's `Batch` (e.g., an `Input` artifact for a program run).
  - `env.stage_erased(schema, payload, citations)` — stages an artifact of a kind the reactor was not built with from its `KindSchema` and plain bytes, checked by `Batch::stage_erased` (ADR-0063), so a reactor can stage the input of another bundle's program for `request_erased` without that program's Rust `Input` type. It is held to `verify_reaction_output` as any staged artifact is: one no emitted event reaches is `OrphanStaged`.
  - `env.request::<P>(bundle, input_ref)` (via `Requests<I>`) / `env.request_erased(program_ref, input)` — appends a `Requested` event into `Batch`, gated at typecheck time by `Emits: ListsEmission<Request<P>, I>` / `ListsEmission<AnyRequest, I>`.
  - `env.move_head<K>(head, target)` — appends a `HeadMoved` event into `Batch`, gated at typecheck time by `Emits: ListsEmission<MovesHead<K>, I>`.
  - `env.emit<K>(&event)` — appends a domain event into `Batch`, gated at typecheck time by `Emits: ListsEmission<Event<K>, I>`.
- **Stateless & instant upgrades:** Reactors hold zero state across entries. Each matching entry runs as an isolated `Reaction` child actor directly on the engine's worker threads (sharing a `ReactorBundleCode` compiled once on a `ReactorBundleCompiler`, reusing the same pooling/limiter model as `aethereal-bloomery-program`) and drops its `Store` immediately on completion or fault—upgrading a reactor to v2 takes 0ms with no replay.
- **Output verification & atomic exactly-once commit:**
  - `verify_reaction_output` enforces `batch.events().len() <= most_intents_per_reaction`, stamps/verifies `Cause::Entry(entry.seq)` on every emitted event, forbids reactors from forging the records only a host writes — `ReactorAdvanced` / `ReactorFault` / `ViewFault`, and the `Driver`-owned program outcomes `Transition` / `Memoized` / `Fault` — checks every emitted event, `Requested` program/input, and `HeadMoved` target kind against the reactor's declared `manifest.emits` (otherwise `ReactorFaultReason::UndeclaredEmission`), and verifies every staged artifact in `batch.artifacts()` is reachable from at least one emitted event's citations (otherwise `ReactorFaultReason::OrphanStaged`).
  - The host appends `ReactorAdvanced { reactor, through: entry.seq }` (`Cause::Entry(entry.seq)`) to that same `Batch` and commits atomically to `Journal::Append` (retrying on `Appended::HeadMoved`).
  - On restart, any `entry.seq <= cursors.get(reactor)` is skipped for reactions (while views rebuild normally), guaranteeing exactly-once intent emission across restarts.
  - **Runaway-loop and depth guardrails:** Before running `reactor` on `entry`, the host checks two independent bounds folded from the journal's causal links and `ReactorAdvanced` / `ReactorFault` records:
    1. **Per-reactor loop re-entry (`most_loop_iterations`, default `16`):** how many times `reactor` already produced an ancestor entry on `entry.seq`'s causal chain. Self-loops and mutual cycles stop promptly at `most_loop_iterations` while acyclic multi-stage DAGs are unaffected.
    2. **Acyclic causal depth ceiling (`most_causal_depth`, default `256`):** total `Cause::Entry` hops from `Cause::Seed`.
    Exceeding either bound refuses the reaction and records `ReactorFaultReason::LoopLimit`. Default `most_intents_per_reaction` is `256` (within `JournalSettings::most_batch_events = 1024`) so wide fan-outs commit in a single batch without self-event chunking.

### 5. Standalone WASM ABIs and custom sections

Both view bundles and reactor bundles use zero host imports and reuse `aethereal_data::constant` + `aethereal_bloomery_program::read_wasm_section`:

- **View bundle (`views!(ViewA, ViewB, ...)`):**
  - Custom section **`bloomery.views`**: `Plain`-encoded `ViewBundleManifest` (`name`, `doc`, `subscribes: Vec<KindKey>`, `query` and `answer` `KindName`/`KindKey`/`KindId`/`SchemaNodes`).
  - Exports: `memory`, `aethereal_alloc(u32) -> u32`, `aethereal_view_init(u32) -> u64`, `aethereal_view_fold(u32) -> u64`, `aethereal_view_resume(u32) -> u64`, `aethereal_view_query(u32) -> u64`.
- **Reactor bundle (`reactors!(ReactorA, ReactorB, ...)`):**
  - Custom section **`bloomery.reactors`**: `Plain`-encoded `ReactorBundleManifest` (`name`, `doc`, `subscribes: Vec<KindKey>`, `reads: Vec<ViewName>`).
  - Exports: `memory`, `aethereal_alloc(u32) -> u32`, `aethereal_react_start(u32) -> u64`, `aethereal_react_resume(u32) -> u64`.
  - Wire step enums: `ViewFoldStep::{Read(Vec<ErasedRef>), ReadSchema(KindId), Done, Fault { entry, detail }}` resumed with `ViewFoldResume::{Artifacts(Vec<Option<Vec<u8>>>), Schema(Option<SchemaNodes>)}`; `ReactorStep::{Read(Vec<ErasedRef>), Query(Vec<ViewQueryCall>), ReadSchema(KindId), Done { batch: Batch }, Fault(Str)}` resumed with `ReactorResume::{Artifacts(Vec<Option<Vec<u8>>>), Answers(Vec<ViewQueryReply>), Schema(Option<SchemaNodes>)}`.

### 6. Actor topology, `Resource` ownership, and two-phase consistency

```text
Reactors (singleton root, depends = [Journal])
  ├── /reactors/view/<name>         (thin sync ViewRunner child actor, key = ViewName)
  │     ├── .../compiler/<id>       (ephemeral blocking ViewBundleCompiler child, key = u64)
  │     └── .../worker/<gen>        (private blocking ViewWorker child per version, key = u64)
  ├── /reactors/compiler/<id>       (ephemeral blocking ReactorBundleCompiler child, key = u64)
  ├── /reactors/reaction/<id>       (ephemeral blocking Reaction child actor, key = u64)
  └── ...
```

- **`ViewRunner` thin sync child actor (`#[actor(parent = Reactors, key = ViewName, spawns(ViewBundleCompiler, ViewWorker))]`) & private blocking `ViewWorker` (`#[actor(blocking, parent = ViewRunner, key = u64)]`):**
  - `ViewRunner` never runs WebAssembly on the step thread: it buffers incoming `QueryView` bursts, coordinates `Journal::ReadEntries` / `Journal::ReadArtifact` reads and `Runner::Io` snapshot jobs, and spawns one private `#[actor(blocking)]` `ViewWorker` per version (`live` and optional warming v2) that owns its `Handle<ViewInstance>` across turns (zero `Mutex<HashMap>` in the host executor).
  - Keeps a share of the root's `ViewCompiler`, handed in its spawn config, asks a blocking `ViewBundleCompiler` child `CompileViewBundle` once when deploying a version (see *Compiling a bundle* below), hands the compiled `ViewBundleCode` to a fresh `ViewWorker`, and sends at most one request in flight to each `ViewWorker` at a time (`OpenView`, `FoldEntries`, `ResumeArtifacts`, bounded `QueryBatch` of up to 64 queries, or `TakeSnapshot`), so `ViewWorker`'s blocking inbox depth stays `<= 1` and external query bursts can never overflow `MOST_BLOCKING_INBOX` or starve control traffic. `ViewRunner::retire` and `ViewRunner::stop` call `turn.interrupt(worker)` so in-flight WebAssembly calls unwind immediately via `EpochCanceller`.
  - Serves `QueryView { query: Bytes } -> ViewQueried` directly on its own engine partition (so UI panels and agents querying different views run in parallel without funneling through `Reactors`).
  - Answers a query by what it holds, never by how far a version has folded: a healthy version serving, or any version warming, accepts it, and a query that comes while the only version is still opening or warming waits for it to serve, so a caller asking just after a deployment never reads the view as missing. A runner with no version answers `ViewQueried::NotDeployed` (never deployed, retired, or the program stopping); one whose version failed with none warming to replace it answers `ViewQueried::Faulted`. A first version that fails as it warms stays held as the failed version, so the view keeps answering `Faulted` rather than collapsing into `NotDeployed`, and the queries it held are answered `Faulted` with it.
  - **Initial spawn hold:** `Reactors` spawns a runner and tells it to `Deploy` in one turn, but the runner is seated, and reachable at `/reactors/view/<name>`, a step before that mail reaches it. Until its first `Deploy` or `Retire`, a runner is `AwaitingDeploy`: it accepts and holds every query, and reports no `ViewReached`. `Deploy` warms the version that then answers them; `Retire` answers them `NotDeployed`. A direct ask in that step is never answered `NotDeployed` for a view about to serve.
  - **Bounded query batching and catch-up interleaving:** `ViewRunner` buffers arbitrary `QueryView` bursts in its own queue and dispatches up to 64 queued queries per `QueryBatch` turn to its live `ViewWorker` (carrying `Bytes` blob handles, keeping reply mail small), replying to each caller individually via `turn.answer`. When both queued queries and catch-up pages are pending, `ViewRunner` strictly alternates one catch-up page and one bounded query batch—so continuous queries never starve catch-up or `ViewReached` and large catch-ups never starve queries.
  - **Reactive query subscriptions (`WatchView`) and same-state query cache:** Actors can subscribe to a view query via `WatchView { view, query: Bytes } -> ViewWatched` (directly on `/reactors/view/<name>` or forwarded through `Reactors`, which passes the subscriber's proven `ProtocolRef<(ViewUpdated,)>` via `Speaks<(ViewUpdated,)>` so `ViewRunner` pushes `ViewUpdated { watch, view, seq, answer }` directly with zero root hop) and cancel via `UnwatchView { view, watch }` (enforcing ownership by subscriber `ActorId`). `ViewRunner` groups active watches by query BLAKE3 digest so multiple watchers on the same `(view, query)` share one query execution and fan out cloned immutable `Bytes` handles, deduplicates pushes per watcher by framed BLAKE3 answer digest (`(kind_key, kind_id, payload)`) so unrelated events or mutations to other keys emit zero mail, notifies active watchers on fault (`ViewQueried::Faulted`) or retirement (`ViewQueried::NotDeployed`), and watches each distinct subscriber once (`turn.watch`) so `Ended` cleans up dead subscribers automatically. Alongside watches, `ViewRunner` keeps a bounded same-state query cache (up to 64 distinct queries per serving generation, invalidated only when the serving version folds at least one matching entry, swaps, faults, or retires) so repeated `QueryView` asks and newly attached watchers against an idle caught-up view answer immediately with cloned `Bytes` handles and zero WebAssembly execution. Under `feature = "mail"`, `aethereal-bloomery-reactor` provides the `#![no_std]` client helper `Watched<V: View>` (modeling `WatchState<A>` and `WatchBinding<Q>` as explicit enums with zero `Option<T>` domain state), which handles query switching (auto-unwatching superseded watches), buffers 1-hop `ViewUpdated` messages arriving before the 2-hop `ViewWatched` reply, decodes `V::Answer` via `from_bare`, and ignores stale `WatchId`s.
  - **Query halts fail the view at once:** `LiveView::query` answers `LiveQuery::Reply(ViewQueryReply)`, the view's answer or its own refusal (`FaultError`), after which it is as sound as before, or `LiveQuery::Fault { reason, detail }`, a halt in its module (trapped, out of fuel, out of memory), after which its state may be half-changed. When a query halts, `ViewRunner` drops the `ViewInstance` immediately, answers the halting query and every remaining queued query `Faulted`, and fails the version in the same turn, so `ViewFault` is recorded and the root abandons the queries its reactions wait on without waiting for a later fold to meet the poisoned store, which a log that has stopped moving never brings.
  - Reports `ViewReached { name, seq }` back to `Reactors` when an `Advance { to }` completes.
  - **Pinned targets:** `Deploy` carries the entry the new version is pinned to, `target = barrier`, the root's barrier as it deploys, and never further: a view deployed again by a restart's replay is not folded past an entry a reactor had yet to commit a reaction to before the crash, so that reaction still sees the view at exactly its entry. A first version serves once it is home and has folded up to its pin, however far `Advance` has moved the target since; it then folds on to the target, and `ViewReached` still waits for the version serving to reach the target, so the Phase 1 → Phase 2 barrier is unchanged. Requiring the first version to catch the moving target exactly would starve it while entries keep arriving.
- **`Reactors` singleton root actor (`path::<Reactors>(())`, `depends = [Journal]`):**
  - Subscribes to `Journal` (`Listen` / `Advanced`), folds `Heads`, `Causes`, and `Cursors` from `Seq::ZERO` to current `head`, reads active `ReactorSet` from `Head<ReactorSet>`, and spawns/upgrades/stops `ViewRunner` children to match.
  - **Two-phase consistency per journal advance (`Seq` barrier):**
    1. **Phase 1 (Views advance to `seq`):** `Reactors` tells subscribed `ViewRunner` children to `Advance { to: seq }` (running in parallel across engine partitions).
    2. **Phase 2 (Reactors react to `seq`):** Once every view in Reactor `R`'s `READS` has reported `ViewReached(seq)`, `ViewRunner`s stay pinned at `seq` while `Reactors` spawns each reaction as an isolated `Reaction` child actor (up to `most_concurrent_reactions`, sharing a `ReactorBundleCode` compiled once per bundle digest on a `ReactorBundleCompiler`). Each `Reaction` starts via `StartReaction` on its own worker partition, steps its Wasmtime store in place on actor worker threads, fans out `Journal::ReadArtifact` reads and `ViewRunner::QueryView` queries directly without funneling through `Reactors`, handles `ViewFailed` if a serving view faults mid-round, runs `verify_reaction_output`, packs `[Intents..., ReactorAdvanced]` (or `ReactorFault + ReactorAdvanced`), reports `ReactionFinished` to `Reactors`'s append lane, and closes (`Reactors` watches every child so an unexpected exit commits a fault rather than stalling the barrier).
    3. Only after Phase 2 finishes for `seq` do `ViewRunner`s advance to `seq + 1` — guaranteeing every reactor sees an exact, race-free multi-view snapshot at `seq`.
  - **Updates, warm-and-swap, and rollback (via `Head<ReactorSet>`):**
    - **Reactor upgrade (`v1 -> v2`):** In-flight reactions on `v1` finish; `v2` takes over on the next `Seq` inheriting the same `ReactorName` cursor (`through`). A newly added `ReactorName` initializes its cursor to the `Seq` of the `HeadMoved` that added it (never `Seq::ZERO`), so deploying a new reactor never replays side effects across historical entries.
    - **View upgrade (`v1 -> v2`):** `ViewRunner` keeps `v1` live (serving queries and live folds) while compiling `v2` once on a `ViewBundleCompiler`, opening it on its worker thread, and warming it in paged `fold_batch` calls from `Seq::ZERO` on its worker thread. Once `v2` is home and has folded as far as `v1` (or up to its pin, when `v1` has failed), it tells the root `ViewWarmed`; the root answers `Swap` between reactions. As the `Swap` arrives, the runner pins the **cutover**, the furthest entry either version is already bound to reach (the end of a batch in flight, or the target while a page of the log is being read, so a page in flight is never emptied by the cap), and no further than the target. Both versions fold up to the cutover and no further, and once `v2` is home at it and `v1` is home at it or has failed, `ViewRunner` swaps `live = v2` in one turn and drops `v1`; `v2` then folds on to the target. Pinning the cutover keeps the swap from waiting for both versions to meet a target the root keeps moving. If `v2` faults during warm-up, `ViewRunner` records `ViewFault`, drops `v2`, and leaves `v1` serving live. If `v3` arrives while `v2` is still warming, `v2` is dropped immediately and `v3` warms in its place.
    - **Coordinated View + Reactor cutover:** When one `HeadMoved` updates both a view and a reactor that lists that view in `READS`, `Reactors` keeps `v1` of that reactor paired with `v1` of the warming view until warm-up completes, cutting both over on the exact same `Seq` so breaking `Query`/`Answer` schema changes never hit a half-upgraded mismatch window. Reactors not reading the warming view cut over immediately.
    - **Dangling reads refused whole:** Before `Reactors` touches a live view or reactor, it checks every reactor of the set whose bundle manifest reads and declares it: each `ViewName` in its `reads` must be a view the set names. A set with any reactor reading a view it does not name is refused as a whole, as a set that cannot be read is: every view, reactor, bundle, and config of the deployment before it stands as it was, and no reactor of the refused set is added, upgraded, or removed. Each such reactor is recorded with `ReactorFault { reason: ViewUnavailable }` at the move, naming the views it misses, and a `ReactorAdvanced` through it. The advance moves no reactor still reacting past an entry it has yet to react to, since every entry up to the move is behind the barrier, and it is what keeps a restart from recording the refusal twice: the replay refuses the same set again, as the check reads only the set and its bundles, and records a fault only for a reactor whose cursor stands before the move, as a reactor that cannot run is recorded once. A reactor whose own bundle is missing, invalid, or does not declare it declares no reads; it is deployed broken, with its own fault, as before. `validate_reactor_set` refuses such a set before it is ever committed; this check keeps a set moved past that validation from deploying a reactor that fails every reaction.
    - **A view removed retires once nothing reacting reads it:** A set that removes a view and moves a reactor off it to a view still warming keeps that reactor's old version reacting until the new view swaps in, and the old version still reads the removed view. The removed view is therefore marked retiring, not let go: its runner keeps its version folding as the barrier moves and serving the old version's queries (and those asked of it directly or through `Reactors`), until no deployed reactor's version reacting reads it. Each cutover that completes as a view swaps in looks again, and retires each view retiring that nothing reacting reads, freeing its bundles then. If the view the reactor moves to fails as it warms, the cutover is cancelled, the old version stays, and the removed view it reads stays serving with it. A later set that names a retiring view again at the same version deploys it once more as it runs, with nothing to warm; at another version, it warms beside the one still serving, as any upgrade does. A view removed that no version reacting reads is let go at once, as the move is made, whatever else still warms.
    - **Whole-set static validation and atomic planning (`validate_reactor_set`, `ReactorSetPlan`, `rollback_batch`):** Before any `Head<ReactorSet>` moves, `validate_reactor_set` checks every view/reactor bundle manifest, every `Reads` view dependency, every static `Config` schema/kind match, every `Request<P>` program input/result kind against resolved program manifests, host-reserved emissions, and iterative Tarjan SCC cycle detection (requiring an explicit positive budget in `ReactorSet::loop_budgets` for every cycle, which also overrides the host's default `most_loop_iterations` at runtime). `ReactorSetPlan` stages new bundles and config artifacts without touching the live head, validates the whole proposed set, exposes the derived static `Topology` (`edges`, `reads`, `view_feeds`, `cycles`), and produces one atomic `Batch` moving `Head<ReactorSet>` (or `rollback_batch` to move back to a prior `Ref<ReactorSet>`).
    - **Removal and rollback:** Removing a reactor stops new reactions; removing a view stops `/reactors/view/<name>` and frees its `Handle<ViewInstance>` once no reactor's version reacting reads it. Moving `Head<ReactorSet>` back to a prior `Ref<ReactorSet>` rolls reactors back immediately and warm-swaps views back using their cached modules.
  - **Interactive mail (ADR-0042 / ADR-0062 clean):**
    - `QueryView { view: ViewName, query: Bytes } -> ViewQueried` (convenience forwarding on `Reactors`, alongside direct asks to `/reactors/view/<name>`), answered `Answer`, `Fault` (the view refused the query), `NotDeployed`, or `Faulted`; a reaction's query answered `NotDeployed` or `Faulted` fails it as `ReactorFaultReason::ViewUnavailable`. `Reactors` holds a query that comes while it replays the log it began with (its head not yet known, the log still being folded, its barrier short of that head, or a view deployed not yet reported `ViewReached` at it) and forwards it once the barrier and every deployed view have reached the head, so a restarted engine never answers a view missing only because its replay has yet to deploy it again; a view whose version failed still reports `ViewReached`, so it holds nothing back, and on an empty log the head is `0`, no view is deployed, and queries are forwarded at once. Queries still held as the program stops are answered `NotDeployed`. A reaction asks only a view whose version serves: a runner whose version failed holds a query while a replacement warms, and that replacement swaps in only between reactions, so the reaction fails as `ViewUnavailable` rather than waiting on itself.
    - `DescribeViewBundle { bundle: Ref<Blob> } -> ViewBundleDescribed` and `DescribeReactorBundle { bundle: Ref<Blob> } -> ReactorBundleDescribed`.
    - All fault details crossing job/actor mail travel as `Bytes` / `Utf8` blobs, bounded to `most_fault_detail_bytes`.
- **Host seams (ADR-0010, ADR-0034, ADR-0072):**
  - `ViewExecutor`: single-method trait `compile(&self, bundle_digest, bundle_wasm) -> Result<ViewBundleCode, Str>` invoked once per deployed bundle on a `ViewBundleCompiler` (`CompileViewBundle`), returning a shareable `ViewBundleCode` (`Arc<dyn CompiledViewBundle>`) that `ViewRunner` opens on its worker thread into a `ViewInstance` (`Resource`) whose methods (`fold_batch`, `resume`, `query`, `snapshot`, `restore`) run directly in place. `WasmView` calls optional `aethereal_view_snapshot` and `aethereal_view_restore` exports under per-call fuel/memory limits, reporting module halts on `snapshot` as `LiveSnapshot::Fault` so a poisoned store is dropped rather than served.
  - `ViewSnapshotStore`: optional host-local persistence service (`LoadViewSnapshot` / `SaveViewSnapshot` on `Runner::Io`), configured via `ReactorSettings` (`view_snapshot_dir`, `view_snapshot_every_entries`, `most_view_snapshot_bytes`) and backed natively by `ViewSnapshotDirectory` (atomic write-and-rename with automatic pruning of older snapshots per `ViewRef`).
  - `ReactorExecutor`: single-method trait `compile(&self, bundle_digest, bundle_wasm) -> Result<ReactorBundleCode, Str>` invoked once per bundle digest on a `ReactorBundleCompiler` (`CompileReactorBundle`), returning a shareable `ReactorBundleCode` (`Arc<dyn CompiledReactorBundle>`) that `Reaction` actors instantiate directly on worker threads and resume in place via `SuspendedReaction::resume_in_place`.
  - **Compiling a bundle:** the executors are not services the host serves its jobs. The root's bootstrap hands them to it as resources, `cx.hand(ViewCompiler::new(..))` and `cx.hand(ReactorCompiler::new(..))`, carried in `ReactorConfig { bounds: ReactorBounds, views: Option<Given<ViewCompiler>>, reactors: Option<Given<ReactorCompiler>> }` (`ReactorSettings::config` makes it with none, `ReactorConfig::with_compilers` adds both), and `Reactors` takes each into a handle it keeps for its life. It gives each `ViewRunner` it spawns a share of its `ViewCompiler` (`ViewCompiler::share`) in `ViewRunnerConfig::compiler`, which the runner keeps for its life. To compile a version's bundle, the runner gives a share of its compiler to a new `ViewBundleCompiler`, a `#[actor(blocking, parent = ViewRunner, key = u64)]` child keyed by a count the runner keeps, and asks it `CompileViewBundle` with `CompilingView { generation }`; the root does the same for a reactor's bundle with a `ReactorBundleCompiler` (`parent = Reactors`), asked `CompileReactorBundle` with `Compiling { digest }`. A compiler's one turn compiles on the host's crew of blocking threads apart from the steps (inline between steps on a host with one thread), keeps and gives what it compiled as `Ready { code }`, or puts the detail of a bundle that does not compile, cut to its bound, as `Fault { reason: BundleInvalid, detail }`, and closes itself. A compiler that ends without answering is answered `Unanswered`, which faults the version or the waiting reactions `Failed` with what became of it. A host that hands no compiler, or a compiler refused its seat, faults the version or the reaction at once in the asker's own turn: `Failed`, "the host serves no view executor" / "the host serves no reactor executor" or why the seat was refused.
  - Native Wasmtime implementations in `aethereal-chassis-headless` hold only their `Engine`, `RwLock<ModuleCache>`, and memory bounds — zero run-table mutexes.
  - Each validates a bundle once, as it compiles it: its manifest reads, it imports nothing (`BundleInvalid` otherwise), and it exports `memory`, `aethereal_alloc`, and its kind's entry points of their shapes; the manifest is kept beside the compiled module, so a view or reactor name the bundle does not declare is refused as `UnknownView` / `UnknownReactor` before any instance is made. A store's `ResourceLimiter` marks a refused growth, so a module's allocator trapping on it is told apart as `OutOfMemory` from `OutOfFuel`, `Trapped`, and `Failed`.
  - A view's halt is reported where it happens, never kept in its instance to be met later: `fold_batch` and `resume` answer `LiveFold::Fault`, and `query` answers `LiveQuery::Fault`, each with the halt's reason.
  - Fuel: a view's instance is refuelled to `fuel_per_call` at each `fold_batch` (its resumptions burn what is left) and each `query`; a reaction is given `fuel_per_reaction` once, for its start and every resumption.
  - Determinism and stack/table limits: both engines enable `cranelift_nan_canonicalization(true)` and `relaxed_simd_deterministic(true)`, cap their WebAssembly call stack at `max_wasm_stack_bytes` (default 512 KiB, sizing host worker and compute job thread stacks with headroom when raised), and size pooled reaction tables to `max_table_elements` (default 65,536).
  - Exception handling: both engines enable `wasm_exceptions(true)` (backed by `gc-drc`, with `wasm_gc(false)` and `wasm_function_references(false)` explicitly disabled); pooled reaction engines bound `total_gc_heaps` to the pool's slot count.
  - Allocation: reactions are short-lived and arrive in bursts, so the reactor executor takes their instances from a pooling allocator sized from `most_concurrent_reactions` (two slots each, as a reaction the root lets go is dropped as its turn ends, possibly after the next starts). Views are few, long-lived, and unbounded in number by any setting, so the view executor allocates each instance on demand as it opens rather than capping deployments at a pool size fixed ahead; each memory still reserves only its bound. Both engines check their epoch, as every engine of the native host does, each view's and reaction's store armed to run on through every tick, and both keep the modules they compile in the host's shared `.cwasm` disk cache when `ReactorSettings::cache_dir` names a directory (ADR-0071).

## Consequences

- **Step-barrier & fuel safety:** Bundle compilation (`ViewBundleCompiler`, `ReactorBundleCompiler`), steady-state view execution (`ViewWorker`), and reactions (`Reaction`) all run apart from the steps on `#[actor(blocking)]` actors on the host's blocking crew (ADR-0072), with `EpochCanceller` mid-call cancellation wired to `ViewRunner::retire`/`stop` and `Reactors::stop`, bounded catch-up batches, per-call fuel, and memory caps.
- **No duplicated views & 0ms reactor upgrades:** Shared views fold once and stay in RAM once across any number of reactors, UIs, and agents; stateless reactors upgrade instantaneously with zero replay.
- **Partitioned query scaling:** Spawning one native `ViewRunner` child per view removes the single-mailbox query bottleneck across views and keeps warm-and-swap isolated to small 1-view state machines.
- **Off-barrier parallelism & zero step stalls:** Running both `Reaction` and private `ViewWorker` children on the blocking crew keeps arbitrary WASM folding, querying, snapshotting, and reacting off the step barrier so UI frames and sync actors never stall behind view catch-up, while thin sync `ViewRunner` parents absorb unbounded query bursts, batch queries (up to 64 per worker turn), and run v1 queries and v2 warming concurrently on separate crew threads.
- **Single-view query serialization & +1 hop (explicit trade-offs):** Each `ViewInstance` holds one mutable Wasmtime `Store`, so queries to the *same* view serialize (parallelism is across distinct views, not within one hot view). Reactor-to-view queries pay one actor-step hop (`Reactors -> ViewRunner`), while direct UI/agent queries to `/reactors/view/<name>` pay zero extra hops.

## Phased delivery

1. **PR 1 — Pure Layer 1 core (`crates/aethereal-bloomery-reactor`, zero `aethereal-actor` dep):**
   - Vocabulary & journal kinds (`ViewName`, `ReactorName`, `ViewRef`, `ReactorRef`, `ReactorSet`, `ReactorAdvanced`, `ReactorFault`, `ViewFault`), pure `Cursors` fold.
   - `View` / `ViewEnv`, `Reactor` / `ReactorEnv` (wrapping `Batch`), `verify_reaction_output`, poll runners, wire codecs, compile-time `bloomery.views` / `bloomery.reactors` section writers + readers, `views!(...)` / `reactors!(...)` macros, and unit + doctest suite.
2. **PR 2 — Host services, `ViewRunner` child actor, and `Reactors` root actor (`host` feature):**
   - Single `#[cfg(feature = "host")] mod host;` boundary in `aethereal-bloomery-reactor`.
   - `ViewExecutor` / `ReactorExecutor` traits, `Resource`-owned `ViewBundleCode` / `ViewInstance` / `ReactorBundleCode` / `SuspendedReaction`, `ReactorSettings`/`ReactorConfig`, `ViewRunner`, the bundle compilers, `Reactors` (Phase 1 → Phase 2 barrier, warm-and-swap, `most_causal_depth` loop limit, `most_intents_per_reaction`, `HeadMoved` retry, blob fault details), and `aethereal-substrate` harness tests with in-memory executors.
3. **PR 3 — Native Wasmtime executors & end-to-end integration tests (`aethereal-chassis-headless`):**
   - `WasmViewExecutor`, `WasmReactorExecutor`, and `Bootstrap<Headless> for Reactors` (sharing Wasmtime compile/cache/limiter helpers cleanly with `src/driver/`).
   - Real compiled `.wasm` view and reactor test bundles (`guests/view`, `guests/reactor`: two modules, as each macro writes its own `aethereal_alloc`, each built again with its second version for the upgrade tests) and end-to-end tests in `tests/reactor.rs` exercising the complete **`Journal → ViewRunner → Reactor → Driver (Program) → Transition → View → Query`** loop on disk SQLite, warm-and-swap View v1→v2 upgrade, restart idempotency, and `LoopLimit` / `OutOfFuel` / `OutOfMemory` / `OrphanStaged` faults.

## Amendment: Native View/Reactor Executors & `Boot<H>` Relocation

`WasmViewExecutor`, `WasmReactorExecutor`, `ViewSnapshotDirectory`, and `NativeReactors` (`impl<H: Serves<WorkerStack> + Serves<Service<dyn ViewSnapshotStore>>> Boot<H>`) now live in `aethereal-chassis-bloomery::host::reactors` (reusing `aethereal-chassis-headless::wasm` and `Program::root_by`, ADR-0029) so `aethereal-chassis-headless` and `aethereal-chassis-desktop` carry zero Bloomery dependencies.

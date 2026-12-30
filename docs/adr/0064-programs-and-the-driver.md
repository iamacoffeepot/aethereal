# ADR-0064: Programs and the driver

- **Status:** Proposed
- **Date:** 2026-12-03

## Context

The hub now has a single append-only, content-addressed ledger (`aethereal-bloomery-journal`, ADR-0063) storing typed events, framed artifacts, self-describing `KindSchema` records, and mutable `Head<K>` pointers. What is missing is a safe, reproducible, self-describing way to *compute* new artifacts from existing ones and record provenance in that ledger.

Existing execution primitives on `main` serve different roles:

- **Guest actors** (`aethereal-actor`, ADR-0015, ADR-0054) are long-lived, addressable, stateful processes that execute turns inside the engine's lockstep steps (ADR-0011). A long CPU computation inside a guest actor turn stalls the step barrier for every other actor (`Journal`, `Render`, `Http`), and the native guest runtime intentionally shares one Wasmtime linear memory per `(blob, partition)` across actors of the same blob.
- **Host services and `Runner::Cpu` jobs** (ADR-0011, ADR-0018, ADR-0034) run compute off the step thread on worker pools without blocking engine steps, as the library's compilers do on blocking actors (ADR-0072).
- **Processes / shell commands** execute unstructured host binaries with ambient OS authority and untyped byte streams, leaving no schema-typed contract or content-addressed code provenance.

What is already decided and leaned on here:

- **The journal** (ADR-0063: `Ref<K>`, `ErasedRef`, `Blob`, `Text`, `Journaled`, `Batch`, `StagedArtifact`, `KindSchema`, `Seq`, `Cause`, `Entry`, `Journal`, `Listen`, `Advanced`, `Append`, `ReadEntries`, `ReadArtifact`). A `Batch` is `Plain` data that collects `StagedArtifact`s, their `Journaled` citations, and `KindSchema`s in one encoding pass and re-verifies every digest and citation atomically on `Journal::Append`.
- **Plain data, kind identity, and schemas** (ADR-0002, ADR-0003, ADR-0004, ADR-0006, ADR-0062: `Plain`, `Kind`, `KindName`, `KindKey`, `KindId`, `SchemaNodes`, `Digest`, `FixedStr`, `Str`, `Bytes`, `Utf8`).
- **Host services and configuration** (ADR-0028, ADR-0034: `Job`, `Runner::Cpu`, `Running::service`, `Bootstrapping`, settings/config sections).

## Decision

**A new crate, `aethereal-bloomery-program`, defines content-addressed, typed WebAssembly computations (`Program`s), the singleton root coordinator (`Driver`), and per-invocation child actors (`ProgramRun`) that step isolated Wasmtime instances directly on the engine's actor worker threads. Only one-time bundle compilation runs off the steps, on a blocking `ProgramBundleCompiler` child the driver stands up for it over the `ProgramCompiler` resource its host hands it (`CompileProgramBundle` → `ProgramBundleCode`, ADR-0072). Program modules themselves remain stateless, zero-import WASM with a three-export resumable ABI and a compile-time `bloomery.programs` manifest section. Every invocation is requested and finalized in `Journal` (`Requested` → `Transition` | `Memoized` | `Fault`), with deterministic `Pure` runs memoized by `(ProgramRef, input)` and `Sampled` runs reserved for mediated host capabilities.**

### 1. Crate layout and zero-dependency guest path

A `.wasm` program crate must compile quickly without pulling in `aethereal-actor` or any host runtime.

- **`aethereal-bloomery-journal` `actor` feature:** Gate `Journal`, `Vault`, `mail`, `jobs`, `settings`, and the `ActorsWriter`/`WithinWriter` `Cite` impls behind a default-on `actor` feature (`default = ["actor"]`). With `default-features = false`, `aethereal-bloomery-journal` is `#![no_std]` + `alloc` depending solely on `aethereal-data`.
- **`aethereal-bloomery-program` (`#![no_std]` + `alloc`, `#![forbid(unsafe_code)]`):**
  - **Core (always enabled, depends only on `aethereal-data` and `aethereal-bloomery-journal` with `default-features = false`):** execution vocabulary and Journal event kinds, pure `Memo` and `Pending` folds, the `Program` authoring trait and `Env`, the single-threaded future poll runner, `Step`/`ResumeInput` wire types, `BundleManifest` and a pure-Rust WASM custom-section scanner, output reachability verification, and the `bundle!(...)` registration macro.
  - **Driver (`driver` feature, default-on on host; disabled in `.wasm` guests):** the `Executor` / `CompiledProgramBundle` / `ProgramBundleCode` / `SuspendedRun` seams and the `ProgramCompiler` resource over an `Executor`, `DriverSettings`/`DriverConfig`/`DriverBounds`, `Driver` singleton root coordinator, `ProgramRun` instanced child actor, the blocking `ProgramBundleCompiler` child each one-time `CompileProgramBundle` is asked of, and `Driver` actor mail (`Call`, `DescribeBundle`, `RegisterCapability`).
- **Native Wasmtime `Executor` in `aethereal-chassis-headless`** (`cfg(not(target_arch = "wasm32"))`): implements `Executor` using Wasmtime with per-run fuel and memory limits, a compiled-module cache keyed by `Digest`, and detached `Send` stores across yields. `aethereal-bloomery-program` itself compiles cleanly for `wasm32-unknown-unknown` as both host and guest.

### 2. Program identity, modes, and Journal event kinds

Compiled program bundles live in the `Journal` as ordinary `Blob` artifacts (`Ref<Blob>`). Named mutable pointers to "the current bundle" or "the current program" are ordinary `Head<Blob>` or `Head<ProgramRef>` pointers in the `Journal`—no separate library or code directory is used.

```rust
/// Validated program name within a bundle: 1..=64 ASCII bytes,
/// starting with `[a-z0-9]` followed by `[a-z0-9._-]` (matching `KeyName`).
pub struct ProgramName(FixedStr<64>);

/// Content-addressed identity of one program inside a compiled `.wasm` bundle.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.program.ref")]
pub struct ProgramRef {
    pub bundle: Ref<Blob>,
    pub name: ProgramName,
}

/// Determinism contract of a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.mode")]
pub enum Mode {
    /// Deterministic over `(ProgramRef, input)` and the immutable artifacts it reads; memoizable.
    Pure,
    /// Non-deterministic or invokes mediated host capabilities; never memoized.
    Sampled,
}
```

Every execution lifecycle is recorded as Journal events:

```rust
/// Request to execute `program` on `input`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.requested")]
pub struct Requested {
    pub program: ProgramRef,
    pub input: ErasedRef,
}

/// Successful execution of a `Requested` entry (`Cause::Entry(request_seq)`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.transition")]
pub struct Transition {
    pub program: ProgramRef,
    pub input: ErasedRef,
    pub result: ErasedRef,
}

/// Memoized completion of a `Pure` `Requested` entry (`Cause::Entry(request_seq)`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.memoized")]
pub struct Memoized {
    pub program: ProgramRef,
    pub input: ErasedRef,
    pub result: ErasedRef,
    /// Sequence number of the original `Transition` entry whose result is reused.
    pub of: Seq,
}

/// Failed execution of a `Requested` entry (`Cause::Entry(request_seq)`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.fault")]
pub struct Fault {
    pub program: ProgramRef,
    pub input: ErasedRef,
    pub reason: FaultReason,
    pub detail: Str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.program.fault_reason")]
pub enum FaultReason {
    BundleMissing,
    BundleInvalid,
    UnknownProgram,
    InputMissing,
    InputType,
    InputDecode,
    DisallowedEffect,
    OrphanStaged,
    OutOfFuel,
    OutOfMemory,
    Trapped,
    Interrupted,
    Failed,
}
```

Invariants:
- Every `Transition`, `Memoized`, and `Fault` carries `Cause::Entry(request_seq)` pointing to its `Requested` entry.
- Every `Requested` reaches at most one terminal entry (`Transition`, `Memoized`, or `Fault`), giving downstream readers, Reactors, and callers a uniform 1:1 completion model.
- `Driver` truncates `Fault::detail` to `most_fault_detail_bytes` (on a UTF-8 char boundary) before appending: a slice of the same `Str`, so the cut copies nothing.
- Every text a journaled entry holds is a `Str`, never a `String`, as `Journaled` admits no `String` (ADR-0062 §5, ADR-0063): `Fault::detail`, a manifest's `doc` (`Str::from_static(P::DOC)`, which allocates nothing), and the detail a module's `Step::Fault` yields.

### 3. Pure folds (`Memo` and `Pending`)

Following `Heads` and `Causes` in `aethereal-bloomery-journal`, `aethereal-bloomery-program` provides two pure, zero-dependency folds over `&Entry`:

- **`Memo`:** maps `(ProgramRef, input: ErasedRef) -> (Seq, result: ErasedRef)` for committed `Transition` entries.
  - Because `ProgramRef::bundle` is a `Ref<Blob>` (content hash of the `.wasm`) and `input` is an `ErasedRef` (kind + content hash), any change to code or input automatically misses the cache.
  - `Fault` entries never populate `Memo`; transient failures remain retryable.
  - `Memo` records only `Pure` runs (`Driver` only consults `Memo` when the target program's manifest declares `Mode::Pure`).
- **`Pending`:** tracks `Requested` entries (`Seq -> Requested`) that have not yet been closed by a `Transition`, `Memoized`, or `Fault` with matching `Cause::Entry(req_seq)`.
  - On startup, every entry remaining in `Pending` after catching up to the Journal head represents work interrupted by a crash or restart.

### 4. Authoring SDK, `Env`, and output verification

Authors implement `Program` in ordinary `#![no_std]` + `alloc` Rust without touching actor or WASM plumbing:

```rust
pub trait Program: Default {
    const NAME: ProgramName;
    const DOC: &'static str = "";

    type Mode: ProgramMode; // `Pure` or `Sampled<Effects>`
    type Input: Kind + Decode<Journaled>;
    type Result: Kind + Encode<Journaled>;

    async fn run(&self, input: &Self::Input, env: &mut Env<Self::Mode>) -> Result<Self::Result, FaultError>;
}
```

- **The mode and its effects are types:** `Pure` and `Sampled<E: EffectSet = ()>` are zero-sized markers implementing a sealed `ProgramMode { const MODE: Mode; const EFFECTS: &'static [KindKey]; }`, which writes both `Mode` and the deduplicated list of declared effect request `KindKey`s into the manifest (`ProgramManifest::effects`). `Env<M: ProgramMode = Pure>` reads and stages in every mode; only `Env<Sampled<E>>` has effect methods (§7), each gated by `E: ListsEffect<Ef, I>`, so a pure program calling any effect or a sampled program calling an undeclared effect fails to compile.

- **Unified lazy `async fn run` with batched reads:** `Env::read<K>(&mut self, reference: Ref<K>)` yields `Step::Read(vec![reference.erase()])`, `Env::read_all<K>(&mut self, refs: &[Ref<K>])` yields `Step::Read(refs)` for one kind, and `Env::read_batch(&mut self, batch: ReadBatch)` yields `Step::Read(refs)` across arbitrary mixed kinds in a single round-trip (returning a `FetchedBatch` decoded via single-use `ReadSlot<K>` / `ReadSlice<K>` handles, or taken as the journal's plain bytes via single-use `ErasedReadSlot` / `ErasedReadSlice` handles from `ReadBatch::add_erased` / `add_all_erased`, for an artifact of a kind the reader was not built with, typed and erased slots mixed in one batch) so `Driver` fans reads out concurrently across `Journal`'s reader threads instead of paying N+1 step round-trips. Programs that need no extra reads simply never `.await` inside `run`.
- **Direct `Batch` staging:** `Env` owns an `aethereal_bloomery_journal::Batch`. `env.stage<K>(&mut self, value: &K) -> Result<Ref<K>, EncodeError>` calls `Batch::stage`, automatically computing the framed `Ref<K>`, collecting `Journaled` citations, and capturing `KindSchema` for guest-defined kinds that `Driver` was never compiled with.
- **Domain errors vs. `FaultError`:** Domain outcomes that downstream workflows react to (e.g., `BuildOutcome::Failed(Diagnostics)`) belong in `Self::Result`. Returning `Err(FaultError)` signals an execution fault (`FaultReason::Failed`).
- **`FaultError::new(detail: Str)` takes the detail as the `Str` it is kept as (ADR-0062):** a literal is `FaultError::new(text!("the number doubled overflows"))`, a constant, and a formatted detail `text!("the input does not read: {error}")`, inline with no heap allocation up to 30 bytes. It takes no `impl Into<String>`, so no detail is formatted into a `String` only to be copied again.
- **Output verification (`verify_output`):** Before `Driver` commits `Step::Done { result, batch }`, it verifies:
  1. `batch.events().is_empty()` — programs cannot forge arbitrary Journal events.
  2. `result` is present in `batch.artifacts()` and matches the program's declared `Result` `(KindKey, KindId)`.
  3. Every artifact in `batch.artifacts()` is reachable from `result` through `StagedArtifact::citations()` — unreachable staged artifacts fail with `FaultReason::OrphanStaged`.
  4. `Driver` appends `Transition { program, input, result }` (`Cause::Entry(request_seq)`) to that same `Batch` and sends it to `Journal::Append`, where `Journal` independently re-verifies every digest, framing, citation, and schema.

### 5. Standalone WASM Program ABI and `bloomery.programs` section

`aethereal_bloomery_program::bundle!(ProgA, ProgB, ...)` emits nothing on non-`wasm` targets (so native tests and callers can import the crate's `Input`/`Result` types directly). On `target_family = "wasm"`, it emits:

1. **Zero host imports.** A program `.wasm` cannot invoke WASI, syscalls, clocks, or actor host calls.
2. **One custom section (`bloomery.programs`)** containing the `Plain`-encoded `BundleManifest` (`Vec<ProgramManifest>` with `name`, `mode`, `doc`, `input` and `result` `KindName`/`KindKey`/`KindId`/`SchemaNodes`, and `effects: Vec<KindKey>`), generated at compile time using a `const fn` `SchemaNodes` writer (shared with `aethereal-data`). `read_manifest` rejects any `Mode::Pure` entry whose `effects` is non-empty (`ManifestError::Misstated`).
   - A ~35-line pure-Rust `#![no_std]` WASM custom-section scanner in `aethereal-bloomery-program` extracts `bloomery.programs` directly from raw `.wasm` bytes without compiling or instantiating WASM.
3. **Three function exports plus linear `memory`:**
   - `aethereal_alloc(len: u32) -> u32`: resizes the run's single reusable guest inbox buffer and returns its pointer.
   - `aethereal_start(len: u32) -> u64`: decodes `StartRequest` (`name`, `input_ref`, `input_bytes`) from inbox, constructs the program's future, polls it once with a minimal no-op waker, writes the encoded `Step` into the guest outbox, and returns packed `((out_ptr as u64) << 32) | (out_len as u64)`.
   - `aethereal_resume(len: u32) -> u64`: decodes `ResumeInput` from inbox, delivers it to the suspended future, polls once, writes the next encoded `Step` into the outbox, and returns packed `(out_ptr, out_len)`.

Wire types crossing the WASM boundary:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum Step {
    Read(Vec<ErasedRef>),
    Effect(EffectCall),
    Done { result: ErasedRef, batch: Batch },
    Fault(Str),
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum ResumeInput {
    Artifacts(Vec<Option<Vec<u8>>>),
    EffectReply(EffectResult),
}
```

### 6. The `Executor` host seam and `Driver` root actor

#### `Executor` (ADR-0010, ADR-0072)

`Executor` is a host trait in `aethereal-bloomery-program` (gated behind `driver`), which its host hands the driver as a `ProgramCompiler` resource (below), with one method:

- `start(bundle_digest, bundle_wasm: Option<&[u8]>, request: StartRequest, limits) -> ExecutionStep`

`ExecutionStep` distinguishes `NeedBundle`, `NeedRead { run: SuspendedRun, targets }`, `NeedEffect { run: SuspendedRun, call }`, `Done { result, batch }`, `Fault { reason, detail: Str }` (mapping Wasmtime fuel exhaustion → `OutOfFuel`, memory-limit hit → `OutOfMemory`, trap → `Trapped`, bad module/imports/exports/section or a module that breaks the boundary → `BundleInvalid`, a program's own `FaultError` → `Failed`).

A run suspended between its steps is owned, not looked up: the executor keeps no run.

```rust
pub trait Suspended: Send + 'static {
    fn resume(self: Box<Self>, input: ResumeInput) -> ExecutionStep;
}

/// A suspended run, an actor resource (ADR-0010).
pub struct SuspendedRun(Box<dyn Suspended>);
impl Resource for SuspendedRun {}
```

- `StartRun` (and `ResumeRun`) hands the suspended run back to `Driver` in its answer as `Stepped::NeedRead { run: Given<SuspendedRun>, .. }` (`job.hand`, ADR-0018).
- `Driver` takes it (`turn.take`) into a `Handle<SuspendedRun>` in its per-run state while its reads are fetched, holding no thread, and gives it (`turn.give`) to `ResumeRun { run: Given<SuspendedRun>, .. }`, which takes it (`job.take`) and calls `resume` directly on `Runner::Cpu`, with no executor lookup.
- A run the driver lets go — refused at an effect, failed by a read the journal could not make, or held as the program stops — is given and carried by no mail, or not taken from the step that handed it, so it is dropped as the turn ends, its store with it, as the driver's log records. A job cancelled or failed drops what it holds. There is no token, no table of runs, and no job to drop one.
- A fault's detail crosses mail as a blob, never inline: `Stepped::Fault { reason, detail: Bytes }` (its UTF-8 bytes, cut to `most_fault_detail_bytes` on a char boundary in the job, as a job puts only bytes) and `Called::Fault { seq, reason, detail: Utf8 }`, so a detail longer than what a turn reads of one piece of mail (the engine's `read_limit`) reaches the journal and the caller whole.

Native Wasmtime implementation in `aethereal-chassis-headless`:
- Dedicated `wasmtime::Engine` configured with `consume_fuel(true)`, `cranelift_nan_canonicalization(true)`, `relaxed_simd_deterministic(true)`, configurable `max_wasm_stack_bytes` (default 512 KiB, automatically sizing actor worker and compute job OS thread stacks with host headroom when raised), WebAssembly exception handling (`wasm_exceptions(true)` backed by `gc-drc`, with `wasm_gc(false)` and `wasm_function_references(false)` explicitly disabled; the actor guest runtime disables `gc_support(false)` altogether), and Wasmtime's pooling instance allocator (`PoolingAllocationConfig`, sized from `most_concurrent_runs`, `most_suspended_runs`, `memory_limit_bytes`, and `max_table_elements`, default 65,536, with `total_gc_heaps` bounded to the same slot count) so per-run `Store` creation resets linear memory in microseconds without `mmap`/`munmap` churn under bursty `Pure` workloads. The pool holds two slots per run in flight, as a run the driver lets go is dropped only as its turn ends or its job's answer lands, and one per suspended run, as the driver resumes an answered run ahead of any new request (§7). Each memory reserves only `memory_limit_bytes`, so the pool's address-space reservation is its slot count times that bound. The engine also checks its epoch (`epoch_interruption(true)`), as every engine of the native host does (ADR-0071), and each run's store is armed to run on through every tick (`ride_epochs`), as nothing cancels a run yet. The modules it compiles are kept in the host's shared `.cwasm` disk cache when `DriverSettings::cache_dir` names a directory (ADR-0071), so a launch maps the programs a launch before it compiled rather than compiling them again.
- Rejects any WASM module that declares host imports or lacks `memory` / `aethereal_alloc` / `aethereal_start` / `aethereal_resume` / valid `bloomery.programs`.
- Compiles each `.wasm` blob once and caches the `Module` in an LRU bounded by `most_compiled_bundles`, keyed by `Digest`, compiling outside the cache's lock and dropping an evicted module outside it.
- Each run executes in its own fresh Wasmtime `Store` with a `ResourceLimiter` (`memory_limit_bytes`) and fuel budget (`fuel_per_run`). Between yields (`NeedRead` / `NeedEffect`), the `Send` `Store` travels inside the `SuspendedRun` the driver owns, with **zero OS thread held**; dropping it returns its instance to the pool.

#### Compiling a bundle (ADR-0010, ADR-0072)

The executor is not a service the host serves its jobs. The driver's bootstrap hands it to the root as a resource, `cx.hand(ProgramCompiler::new(executor))`, carried in `DriverConfig { bounds: DriverBounds, compiler: Option<Given<ProgramCompiler>> }` (`DriverSettings::config` makes it with no compiler, `DriverConfig::with_compiler` adds one), and the driver's `begin` takes it into an `Option<Handle<ProgramCompiler>>` it keeps for its life.

- To compile a bundle, the driver gives a share of its compiler (`ProgramCompiler::share`, kept and given in its turn) to a new `ProgramBundleCompiler`: a `#[actor(blocking, parent = Driver, key = u64)]` child keyed by a count the driver keeps, so each compile has a seat of its own. It asks the child `CompileProgramBundle { bundle_digest, bundle_wasm, most_fault_detail_bytes }` with `Compiling { digest }` as its context.
- The compiler's one turn compiles on the host's crew of blocking threads, apart from the steps (inline between steps on a host with one thread), keeps and gives what it compiled as `ProgramBundleCompiled::Ready { code: Given<ProgramBundleCode> }`, or puts the detail of a bundle that does not compile, cut to its bound, as `ProgramBundleCompiled::Fault { reason: BundleInvalid, detail }`, and closes itself: it holds no seat once it has answered.
- A compiler that ends without answering (its turn panicked) is answered `Unanswered`, which faults each run waiting on the bundle `Failed` with what became of it.
- A host that hands no compiler, or a compiler refused its seat, faults the bundle at once in the driver's own turn: `Failed`, "the host serves no executor" or why the seat was refused, kept as the bundle's fault for each later run of it.

#### `Driver` singleton root actor (`path::<Driver>(())`)

- **Configuration (`DriverSettings` / `DriverBounds`, ADR-0028), with the compiler its host hands it beside them in `DriverConfig`:** `most_concurrent_runs`, `most_suspended_runs`, `fuel_per_run`, `memory_limit_bytes`, `max_wasm_stack_bytes`, `max_table_elements`, `most_compiled_bundles`, `most_fault_detail_bytes`. Every bound but `most_fault_detail_bytes` must be non-zero.
  - `most_concurrent_runs` bounds the runs **in flight**: waiting on their bundle's compile, stepping, reading from the journal, or committing.
  - `most_suspended_runs` bounds the `Sampled` runs **held suspended** on an effect that waits: a `ClockUntil` sleep or a relayed capability (§7). They hold no place in flight, so runs that sleep or wait on a slow capability never starve `Pure` runs.
- **Startup (`Phase::CatchingUp` → `Phase::Ready`):**
  1. Sends `Listen` to `Journal` and pages `ReadEntries` from `Seq::ZERO` to current head, folding into `Memo` and `Pending`.
  2. For any entries still in `Pending` at head, appends chunked `Batch`es of `Fault { reason: Interrupted }` (`Cause::Entry(req_seq)`) — adaptively halving the chunk size down to single-event batches if the journal rejects a chunk with `Appended::TooLarge` — and enters `Phase::Ready` once every open request has been recovered.
- **Journal-driven dispatch:**
  - On `Advanced { head }`, pages new entries, updates `Memo` and `Pending`, and enqueues newly seen `Requested` entries (bounded by `most_concurrent_runs + most_suspended_runs` live runs, FIFO overflow queue).
  - For each dispatched `Requested`:
    1. Reads and caches the bundle's `BundleManifest` (from `Journal::ReadArtifact` if not already known), checking `BundleMissing` / `BundleInvalid` / `UnknownProgram` / `InputType`.
    2. If `Mode::Pure` and `Memo` already has `(program, input) -> (of, result)`, appends `Memoized { program, input, result, of }` (`Cause::Entry(req_seq)`) with no compilation or spawn.
    3. Otherwise compiles the bundle once by asking a `ProgramBundleCompiler` child `CompileProgramBundle` (returning a shareable `Handle<ProgramBundleCode>` cached by digest on `Driver`), clones the `ProgramBundleCode` into a new `ProgramRun` child actor keyed by `req_seq` under `Driver`, and watches it (`turn.watch`).
  - Inside `ProgramRun` (running on its own partition and actor worker thread):
    1. `begin` keeps `Handle<ProgramBundleCode>` and asks `Journal` for the input artifact (zero WASM in `Driver`'s turn so spawn bursts spread across partitions).
    2. On `ArtifactRead`, instantiates an isolated Wasmtime store from `ProgramBundleCode` and steps it directly on the actor worker thread; subsequent yields resume in place via `turn.open(&mut run)?.resume_in_place(...)`, dropping the inner store immediately on `Done` or `Fault`.
    3. Fans out `NeedRead` directly to `Journal::ReadArtifact`, serves `ClockNow` and past-deadline `ClockUntil` inline in-turn, runs future `ClockUntil` waits on `Runner::Io` (`Sleep`), asks registered `EffectHandler` actors directly, verifies `Done` via `verify_output`, packs the terminal batch, sends `RunFinished` to `Driver`'s serialized append lane, and closes.
- **Interactive actor mail (ADR-0062 clean):**
  - `Call { program: ProgramRef, input: ErasedRef, cause: Cause } -> Called`: appends `Requested` to `Journal` and replies once its terminal `Transition` / `Memoized` / `Fault` commits, a fault's detail as a `Utf8` blob.
  - `DescribeBundle { bundle: Ref<Blob> } -> BundleDescribed`: returns the `BundleManifest` (encoded in `Bytes`) without instantiating WASM, so agents, tools, and UIs can discover a bundle's programs and schemas.

### 7. Layer 3: `Sampled` effects, the driver's `Clock`, and capability handlers

`Step::Effect(EffectCall)` and `ResumeInput::EffectReply(EffectResult)` are part of the wire protocol from day one, so the WASM ABI does not change for effects.

#### Typed effects in the SDK

```rust
pub trait Effect {
    type Request: Kind + Encode<Bare> + Decode<Bare>;
    type Reply: Kind + Encode<Bare> + Decode<Bare>;
}

impl<Effects: EffectSet> Env<Sampled<Effects>> {
    pub fn effect<E: Effect, I>(&mut self, request: &E::Request) -> impl Future<Output = Result<E::Reply, EffectError>>
    where
        Effects: ListsEffect<E, I>;
    pub fn now<I>(&mut self) -> impl Future<Output = Result<u64, EffectError>>
    where
        Effects: ListsEffect<ClockNow, I>; // wall time, Unix-epoch millis
    pub fn sleep_until<I>(&mut self, deadline_millis: u64) -> impl Future<Output = Result<u64, EffectError>>
    where
        Effects: ListsEffect<ClockUntil, I>;
}
```

- `effect` encodes the request as an `EffectCall { kind_key, kind_id, payload }`, yields `Step::Effect`, and on `ResumeInput::EffectReply` checks the reply's `kind_key` **and** `kind_id` against `E::Reply` before decoding it. `EffectError` is `Encode`, `Decode`, `ReplyKind`, or `Unanswered`, and converts into `FaultError`.
- Effect capability crates define extension traits gated by `ListsEffect` (e.g. `impl<E: ListsEffect<HttpsRequest, I>, I> HttpsEnv<I> for Env<Sampled<E>>`).
- `ProgramRun` independently enforces `declared.effects.contains(&call.kind_key)` on both the inline clock fast path and the capability relay path, faulting undeclared calls with `FaultReason::DisallowedEffect` without invoking any handler.
- Kinds cross by id, so a host serves effects whose kinds it was never built with.

#### The driver's own `Clock`

`ClockNow` (`bloomery.program.clock.now`) and `ClockUntil { deadline_millis }` (`bloomery.program.clock.until`), each answered with `ClockTime { millis }` (`bloomery.program.clock.time`), are served by `Driver` itself and cannot be registered by another actor.

- `ClockNow` answers `turn.wall_time()` at once.
- `ClockUntil` answers at once when the wall time has reached the deadline. Otherwise the run is held suspended and the driver runs `aethereal_actor::Sleep { until: turn.now() + (deadline − wall) }` on `Runner::Io`. When `Slept` arrives it reads the wall time again: if the wall clock still lags the deadline, it sleeps again for what is left, so a run is never answered a time short of its deadline.
- Deadlines are wall times so a program can write one into an artifact. They are not yet durable across a restart: a run asleep when the engine stops is failed as `Interrupted` like any run left open (§6).

#### Capability handlers (ADR-0042, ADR-0062)

```rust
#[protocol(HandleEffect(answers = EffectHandled))]
pub struct EffectHandler;

pub struct RegisterCapability { pub kind_id: KindId, pub handler: ProtocolRef<EffectHandler> } // told to Driver
pub struct HandleEffect { pub call: Bytes }  // the EffectCall's plain bytes
pub enum EffectHandled {
    Replied { reply: Bytes }, // the EffectResult's plain bytes
    Denied { detail: Utf8 },
    Failed { detail: Utf8 },
}
```

- `RegisterCapability` maps a request kind to a handler, replacing any earlier one. The driver watches the handler (`turn.watch`), and when it ends (`Ended`) every kind it served is unregistered.
- When a `Sampled` run yields `NeedEffect` of a registered kind, the driver holds its `Handle<SuspendedRun>` and asks the handler `HandleEffect`. Then:
  - `Replied` resumes the run with the reply.
  - `Denied` drops the run and commits `Fault { reason: DisallowedEffect }` with the handler's detail.
  - `Failed`, or an ask left unanswered (the handler ended, failed, or let it go), drops the run and commits `Fault { reason: Failed }`.
- An effect of a kind nothing serves, and **any** effect a `Mode::Pure` program yields (possible only from a module not built through the SDK), drops the run and commits `Fault { reason: DisallowedEffect }`. The compile-time `Env<Pure>` restriction and this runtime check enforce the same rule.

#### Effect bridges: `aethereal-bloomery-effects`

`aethereal-bloomery-program` declares the `Effect` trait, the relay, and the driver's own clock, and no other effect: it names no protocol, so the program runtime never depends on a capability. A capability crate (`aethereal-http`, and each standalone capability after it) names no program type, so it never depends on the program runtime. What joins the two is a bridge crate, `aethereal-bloomery-effects`, above both: one module per effect, holding its contract and, behind a feature of the same name, the host's handler that serves it over its capability.

- **Contract (default, `#![no_std]` + `alloc`, `#![forbid(unsafe_code)]`):** depends on `aethereal-data`, and `aethereal-bloomery-program` and `aethereal-bloomery-journal` with `default-features = false`, alone, beside what one effect's contract names of its capability without its host (`aethereal-tools`'s specs). A program's module depends on it with no capability, no store of secrets, no cryptography, and no actor runtime, and asks for an effect through an extension trait on `Env<Sampled>`.
- **Handler (the effect's feature):** turns on `aethereal-bloomery-program`'s `driver` and the capability crates the handler serves over, and is a singleton root that depends on the capability's root and `Driver`, and registers for the request's kind as it begins. Its `HandleEffect` turn admits only the driver (`NativeActor<Driver>`), and reads the call and writes the reply with `decode_effect_request` and `encode_effect_reply`. Every handler answers the driver through one module of the crate's own: a reply, a refusal (`Denied`) for a call of another kind, a failure for one that does not read, and, when the engine has no room for the answer, the effect let go, which the driver reads as unanswered.

The dependency graph points one way: `aethereal-bloomery-effects` → (`aethereal-bloomery-program`, capabilities); never a capability → `aethereal-bloomery-program`, nor `aethereal-bloomery-program` → a capability.

#### Outbound HTTPS (ADR-0066, ADR-0067 §5)

`HttpsRequest` (`bloomery.effects.https.request`), answered with `HttpsOutcome` (`Ok(HttpsReply)` or `Err(HttpsError)`, since `Result` is not a kind), is the first effect served by a handler other than the driver. Its contract is plain data in `aethereal-bloomery-effects`'s `https` module, so a module asks for it with `env.https_fetch(&request)` (the `HttpsEnv` trait) and depends on nothing of the host's; a request names its secret only by its name in the host's store (`HttpsAuth::bearer`, `header`, `basic`), never by its bytes.

- `aethereal-bloomery-effects`'s `HttpsEffects` (behind its `https` feature, which adds `aethereal-http`, `aethereal-secrets`, `aethereal-tcp`, the actor runtime, and the driver) is a singleton root that depends on `Http` and `Driver` and registers for the request's kind as it begins.
- It checks every field of a request (host, header names, secret name, target, and the headers the client would refuse, by the client's own `Outgoing::writable`) before anything is dialed, and answers a request that would not write `InvalidRequest`.
- It dials `Peer::Tls` alone, one connection per effect, so effects of many runs are served at once; asks the client one `Fetch`, carrying `SecretAuth`; and shuts the client once it answers. The client borrows the secret in the scope of the server dialed and scrubs the response (ADR-0067, §5): the handler never touches `SecretStore`, and neither it nor the program holds the secret's bytes.
- A client that ends before answering is answered `Unanswered` by the engine, which the handler reads as `Failed`, so no run is stranded. When the engine has no room for a reply the effect is let go, which the driver reads as unanswered.

#### The engine's tools (ADR-0037, ADR-0053)

`ListToolsRequest` (`bloomery.effects.tools.list`), answered with `ToolsListed { revision, tools }` (`bloomery.effects.tools.listed`), and `CallToolRequest { tool, revision, input }` (`bloomery.effects.tools.call`), answered with `ToolOutcome` (`Output(bytes)`, `Image { png, text }`, or `Refused(why)`), let a program list the tools its engine holds and call one, as any actor of the engine asks its `Tools` root. Their contract is plain data in `aethereal-bloomery-effects`'s `tools` module, over `aethereal-tools` without its `host` feature, so the crate stays `no_std` with no actor runtime: a module asks with `env.list_tools()` and `env.call_tool(&request)` (the `ListToolsEnv` and `CallToolEnv` traits). Each `ToolDescriptor` carries a tool's name, description, input schema, and `aethereal_tools::Output` itself, so the contract holds no second copy of what a tool answers with.

- `env.call_typed(&input)` calls the tool whose `ToolSpec` the input implements: it names `ToolSpec::NAME`, writes the input's plain bytes, and reads the outcome through `ToolOutput::from_value_bytes` or `ToolOutput::from_image`, so a spec answering a plain value refuses an image (`ToolReplyError::UnexpectedImage`) and one answering `ToolImage` refuses a value (`UnexpectedValue`). A refusal is `ToolCallError::Refused`, and every `ToolCallError` converts into `FaultError`.
- A call's `revision` is the set its input was written for, as a listing read it; `Tools` refuses a call of a set changed since, so bytes written for a schema withdrawn never reach a tool offered again under its name. None calls the set as the handler last heard it, for a program that names a tool by its spec rather than by a listing.
- `aethereal-bloomery-effects`'s `ToolsEffects` (behind its `tools` feature, which adds `aethereal-tools`'s `host`, the actor runtime, and the driver) is a singleton root that depends on `Tools` and `Driver`, `Subscribe`s to `Tools` to keep the revision it last heard, and registers for both requests' kinds as it begins.
- It asks `Tools` `ListTools` or `CallTool` for each effect, one ask per effect so effects of many runs are served at once, a call's input put in a blob and asked as the owner's (`Caller::Owner`): the engine's own program is its owner's side, as its console is. It answers with what `Tools` answered, blobs read out; `Tools` itself refuses a tool it does not hold and a worker that does not answer. An ask `Tools` leaves unanswered is answered `Failed`, so no run is stranded, and a call whose input finds no room in the engine is failed before anything is asked.

#### The engine's library (ADR-0054)

`PublishModulesRequest { modules }` (`bloomery.effects.library.publish`), each module a `Ref<Blob>` to an artifact the journal keeps, answered with `PublishOutcome` (`bloomery.effects.library.outcome`), lets a program publish guest modules as one group, the head of every kind each makes, as any actor of the engine asks its `Library` root. Its contract is plain data in `aethereal-bloomery-effects`'s `library` module, over `aethereal-bloomery-journal` without its `actor` feature and `aethereal-data`'s `ActorPath`, `KindId`, and `KindName`, so the crate stays `no_std` with no actor runtime and no dependency on `aethereal-library`: a module asks with `env.publish_modules(&request)` (the `LibraryEnv` trait). `PublishOutcome` is `Published { publish, made }`, each `PublishedModule { module, kinds }` at its place in the request; `BlobMissing { module }` when the journal keeps no artifact under its digest, or one of another kind; `BlobCorrupt { module }` when the bytes kept are not the artifact, or do not read as a `Blob`; the library's `Unfit { module }`, `MakesNothing { module }`, `Twice { kind }`, `Dependents { holders }` (each `PublishHolder { path, kinds }`), `Refused`, `Nothing`, and `Unopened`; and `Failed(why)` when the journal could not read or did not answer, or the engine had no room for a module.

- `aethereal-bloomery-effects`'s `LibraryEffects` (behind its `library` feature, which adds `aethereal-library`, the journal's `actor` feature, the actor runtime, and the driver) is a singleton root that depends on `Journal`, `Library`, and `Driver`, and registers for the request's kind as it begins.
- It answers a request naming no module `Nothing` at once. Otherwise it asks `Journal` `ReadArtifact` for every module at once, checks each is a `Blob`, and puts its bytes as a blob of the engine; once all are read it asks `Library` `PublishBytes` (ADR-0054), and answers with what `Library` answered, the blobs of its answer read out. The first module that is no blob answers the effect, and the reads still to come are let go. Each effect is served by asks of its own, so effects of many runs are served at once; one `Library` leaves unanswered is failed, so no run is stranded.

#### The host's lifecycle

No program asks for it, but a reactor answers it: `aethereal-bloomery-effects`'s `lifecycle` module holds what a host appends of its own life, plain data with no feature and no host dependency, so a reactor's module subscribes to `Event<Booted>` with nothing of the host. `Booted { started_millis }` (`bloomery.lifecycle.booted`) is appended once per launch, with `Cause::Seed`, by a host chassis after its initial capabilities and runtime roots are ready, `started_millis` the host's wall time then, in milliseconds since the Unix epoch.

- Bloomery's `Boot<D>` is that root: listed last, after the journal, the driver, the reactors, the library, the tools, every effects handler, and the corkboard `CorkBoard<D>`, it sends the board `BoardSubscribe` and waits for `BoardEvent::Ready`, which the board says only once `Library` has taken its defaults and they are pinned, or at once when it declares none. It then asks `Tools` `ListTools`, answered after every offer asked before it, so the toolbox's and the board's tools have settled, and appends one batch holding `Booted` to the journal, again at the head the journal names when it answers `HeadMoved`, as the driver does. It ignores every later `BoardEvent`, so a launch appends one `Booted`, and a relaunch over the same journal one more, which a reactor's cursor reacts to alone.
- A refused or unanswered list or append is logged, and `Boot` appends nothing more that launch.

#### Active run budget and shutdown

Because each invocation is its own `#[actor(blocking)]` `ProgramRun` actor (ADR-0072), its WebAssembly `start`/`resume` steps execute off the main step barrier on the host's fair-scheduled blocking crew while a run sleeping on `ClockUntil` or awaiting an `EffectHandler` occupies no worker thread—only its seat and isolated Wasmtime store.

- `ProgramRun` batches `Step::Read` requests into `Journal::ReadArtifacts` asks (executed in one SQLite read transaction per batch on the native vault) and delegates `ClockUntil` timers to its sync parent `Driver` via `SleepUntil`.
- `Driver` bounds live `ProgramRun` children to `most_concurrent_runs + most_suspended_runs`, matching Wasmtime's pooling allocator slots. Excess requests wait in FIFO order and spawn as active runs commit.
- `Driver` watches every spawned `ProgramRun`; if a child ends unexpectedly before sending `RunFinished`, `Driver` commits a `Fault` so no request is stranded.
- On `Stop`, `Driver` cancels delegated `Sleep` jobs, interrupts every active `ProgramRun` via `turn.interrupt(child)` (unwinding any running WebAssembly step immediately via `EpochCanceller`), sends `CancelRun` to close idle children, and answers waiting callers `Unavailable`.

Program-to-program sub-calls (`env.call`) are intentionally omitted from v1. Composition across programs happens through callers or Reactors (ADR-0065).

## Consequences

- **Actor-scheduled concurrency & cooperative yields:** Each invocation runs on the engine's partitioned, core-pinned actor workers with direct mailbox reads/effects and zero `Driver` fan-in; like UI and protocol actors, programs yield cooperatively via `Env` and offload genuinely heavy or blocking work to native effects/jobs, while fuel and memory limits contain runaway modules as ordinary `Fault` entries.
- **Fast guest compiles & minimal ABI:** Program `.wasm` crates depend only on `#![no_std]` data/journal/program crates with zero host imports and zero actor runtime overhead, opening the door to non-Rust WASM authors later.
- **Full provenance & memoization:** Every derived artifact links back to exact code hash, input hash, and `Cause`, while `Pure` runs skip redundant work automatically.
- **Clean testing:** `Driver` tests run with an in-memory Rust `Executor` (fast, deterministic, `wasm32`-host compatible); `aethereal-chassis-headless` tests compile and execute real `.wasm` bundles under Wasmtime.
- **Trade-off:** Introducing `Executor` adds a second Wasmtime usage beside `aethereal-chassis-headless`'s guest actor runtime. Keeping them separate is deliberate: guest actors need engine imports and shared per-partition linear memory; programs need 0 imports, per-run isolated stores, and fuel/memory limits.

## Phased delivery

1. **PR 1 — Pure Layer 1 core (no runtime/actor/WASM deps):**
   - `aethereal-bloomery-journal` default-on `actor` feature; lift `const fn` `SchemaNodes` section writer helper into `aethereal-data` (reused by `aethereal-actor` and `aethereal-bloomery-program`).
   - New `aethereal-bloomery-program` crate core: vocabulary & Journal kinds, `Memo` and `Pending` folds, `Program` trait + `Env` + poll runner + `Step`/`ResumeInput`, `verify_output`, `BundleManifest` + pure-Rust WASM custom-section scanner, `bundle!(...)` macro, and unit tests.
2. **PR 2 — `Executor` trait and `Driver` root actor:**
   - `driver` feature in `aethereal-bloomery-program`: `Executor` trait, `DriverSettings`/`DriverConfig`, `Driver` root actor, `Runner::Cpu` jobs, `Call`/`DescribeBundle` mail, startup `Interrupted` recovery, and harness tests with an in-memory `Executor`.
3. **PR 3 — Native Wasmtime `Executor` in `aethereal-chassis-headless`:**
   - `WasmExecutor` implementing `Executor` (`consume_fuel`, `StoreLimits`, compiled-module LRU, detached `Send` stores), `Bootstrap<Headless> for Driver`, and integration tests compiling and running real `.wasm` program bundles (including traps, fuel exhaustion, lazy `env.read`, and `OrphanStaged`).
4. **PR 4 — Layer 3 (`Sampled` capability relay and driver-native `Clock`):**
   - `Pure`/`Sampled` mode types and `Env<Sampled>` effects, the typed `Effect` trait, the driver's `ClockNow`/`ClockUntil`, the `EffectHandler` relay with `RegisterCapability`, and the `most_suspended_runs` budget, with harness tests and a real Wasmtime `clock-echo` run.

## Amendment: Native `Executor` & `Boot<H>` Relocation

`WasmExecutor` and `NativeDriver` (`impl<H: Serves<WorkerStack>> Boot<H>`) now live in `aethereal-chassis-bloomery::host::driver` (reusing the generic Wasmtime helpers in `aethereal-chassis-headless::wasm` and `Program::root_by`, ADR-0029) so `aethereal-chassis-headless` and `aethereal-chassis-desktop` carry zero Bloomery dependencies.

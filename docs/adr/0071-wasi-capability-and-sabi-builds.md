# ADR-0071: The WASI capability, and builds run as WASI modules

- **Status:** Proposed
- **Date:** 2026-12-09

## Context

Building a guest today happens outside the engine: `cargo` and `rustc` run on the host, and what they leave is published through the library (ADR-0054: `Library`, `PublishBytes`). A program that edits its own screens and actors live, as Bloomery does, wants the build itself inside the engine: deterministic, content-addressed, memoizable, and runnable where the engine runs, the browser included. Sabi (`https://github.com/iamacoffeepot/sabi`) is a Rust toolchain built as `wasm32-wasip1` modules for exactly that: `analyse.wasm` (the compiler's front end, which recurses deeply and wants a 64 MiB WebAssembly stack), `emit.wasm`, and `link.wasm`, each a stateless program that reads its request and a store of artifacts named by their BLAKE3 digests, and leaves its answer in files. Its `sabi-wasi` crate answers every call of `wasi_snapshot_preview1` from a tree held in memory, with a clock and random bytes that are fixed sequences: it has no dependencies and calls nothing of the operating system.

What is already decided and leaned on here:

- **Programs and the driver** (ADR-0064: `Driver`, `Executor`, `ProgramBundleCode`, `aethereal_start`, `aethereal_resume`). A program is a module that imports nothing and exports a resumable three-function ABI; the driver journals each run's request and outcome.
- **Views and reactors** (ADR-0065: `ViewExecutor`, `ReactorExecutor`), which share the native host's engine helpers (`aethereal-chassis-headless`'s `wasm` module: `engine`, `Modules`, `Limiter`, `halt`, `worker_stack`).
- **The library** (ADR-0054: `Library`, `PublishBytes`, `Defaults`, the `aethereal.declared` section), which holds the engine's one publisher and moves each kind's head, migrating the live state of the actors of a kind onto new code.
- **Jobs and host services** (ADR-0018, ADR-0034: `Job`, `Runner::Compute`, `Running::service`, `Service`), and bootstraps (ADR-0029: `Bootstrap`, `Bootstrapping::serve`, `Serves`).
- **Deadlines** (ADR-0041: `Held::due`, `Due`), which the engine answers as `Unanswered::Expired` on its own.

A WASI module is neither a program nor a guest. It imports preview 1, which a program may not; it runs to its end in one call rather than yielding; it reads a file tree rather than an inbox; and it carries no actor kinds.

## Decision

**A new capability crate, `aethereal-wasi`, holds one root, `Wasi` (`aether.wasi`), which runs `wasi_snapshot_preview1` modules over content-addressed blobs. Each `RunWasi` is a job on `Runner::Compute`, run by a `WasiExecutor` the chassis serves the root's jobs. The crate names no WebAssembly runtime. The native chassis serves `WasmWasiExecutor`, in `aethereal-chassis-headless`'s `wasi` module, over Wasmtime `=48.0.11` and `sabi-wasi` (commit `887c6c61aed779b1a3dfe7302f175ffe98b52510`, its `wasmtime` feature on). A module and everything it reads are immutable blobs named by digest, never code the library publishes.**

### 1. A capability of its own, not the driver's

The driver's ABI (ADR-0064, §5: `aethereal_start`, `aethereal_resume`, a module that imports nothing) stays as it is. Teaching it preview 1 would give every program a second ABI. It would also make the driver's checks (`check` refusing any import) depend on which of the two a bundle declares, and put a run that blocks for seconds among runs that yield in microseconds. A standalone root keeps apart what a WASI run needs: a 64 MiB WebAssembly stack and an operating-system stack deeper still, large compiled modules (a compiler's front end is tens of megabytes), and, later, snapshots of the store's tree. Any program on any chassis can list the root, so it serves more than Sabi: `rustfmt.wasm`, linters, and parsers run the same way.

### 2. Modules are blobs, not library code

The library (ADR-0054) manages what is mutable: each kind's head, which a publish moves, migrating live state through `aethereal.declared`. A WASI module has no kind, no state, and no instance that outlives its run, so publishing it would mean nothing. A module, its input, and every store entry are therefore `Bytes` blobs, as a program's bundle is a journal `Blob` (ADR-0064, §2). The executor keeps what it compiled by the module's digest (`Modules`), and a later slice memoizes a run by the digests of its module, input, and store, in the journal. What a build leaves is where the library comes in: the guest module a Sabi link writes to `/out/result` is a blob, and that blob goes straight to `Library::PublishBytes`.

### 3. The run contract

`RunWasi { module, input, store: Vec<StoreEntry { digest, bytes }>, args: Vec<Str>, env: Vec<Variable { name, value }>, limits: Option<WasiLimits> }` is answered `WasiRan::Done { exit_code, result, staged, stdout, stderr }` or `WasiRan::Fault { reason: WasiFaultReason, detail }`. Each run sees exactly this:

- **One preopened directory, `/`, read-only** (`Files::ROOT`, descriptor 3): its input at `/in/input`, each store entry at `/store/<ab>/<digest>`, `<digest>` the 64 lowercase hex digits of its BLAKE3 hash and `<ab>` their first two, and a writable `/out` holding a writable `/out/staged`. Every byte is in memory: the input and each entry are `sabi_wasi::Content` over an `Arc<[u8]>`, and what the module writes stays in `sabi_wasi::Files`. No file on the host's disk is made or read.
- **What the module writes is bounded.** The files it writes hold at most `most_output_bytes` together (`Files::with_write_limit`; 256 MiB by default, room for a link's output). A write, allocation, or growth past the bound is refused whole with `NOSPC`, so the module sees the failure and the host's memory does not grow with it. A request may name a smaller bound in its `WasiLimits`, never a larger one.
- **Store entries are checked before the run.** Each entry's bytes are hashed and must match its digest (`WasiFaultReason::InvalidStore`). Entries of one digest are one file, since checked entries of one digest hold the same bytes.
- **Exactly the arguments and environment the request names** (`Wasi::set_args`, `Wasi::set_env`), and none of the host's. Empty means none at all: no `argv[0]` is added, so a tool such as `rustfmt.wasm` is handed its flags as written, and the request is part of what a run is named by. The root refuses (`InvalidInvocation`) an argument or variable a module could not read back as given: one holding a NUL, a variable name that is empty or holds `=`, and a name given twice.
- **A clock and random bytes that are fixed sequences** (`sabi_wasi::Clock`, `sabi_wasi::Random`): each clock read moves it `STEP_NANOS`, and the random bytes are `SplitMix64` from a fixed seed. Two runs of one request come to the same answer, on every machine.
- **No network, and nothing of the operating system.** The socket calls answer an error number, standard input is empty, and no call reaches a host file.
- **Every one of preview 1's 46 functions is linked**, by `sabi_wasi::link` itself, behind the crate's `wasmtime` feature: the 45 answered by `sabi_wasi::calls`, and `proc_exit`, whose status ends the run as a `sabi_wasi::Exit` error the executor reads as the exit code. Returning from `_start` is exit code 0. `fd_renumber` moves a standard stream aside and back, so `rustc`'s standard output is gathered by moving descriptor 1 aside, opening a file, which lands on the lowest free number, 1, and moving the stream back.
- **What the run left:** `/out/result` when it is a file the module wrote, every file it wrote directly in `/out/staged` ordered by name, and each standard stream kept up to `most_stream_bytes`, past which what is written is let go and the module is told it was written. A run that exits non-zero still answers `Done`: its code is the module's own verdict, not a fault.

A module is refused (`WasiFaultReason::InvalidModule`) when it does not compile; imports anything but a function of `wasi_snapshot_preview1`, or a name of it the linker does not define (`Linker::instantiate_pre`); or exports no 32-bit unshared `memory` or no `_start` of type `() -> ()`. Running out of fuel, the memory limiter refusing a growth, and any other trap are told apart (`FuelExhausted`, `MemoryLimitExceeded`, `Trapped`) by the same classification the driver uses (`halt`, `Limiter`).

### 4. The chassis seam and the execution model

`aethereal-wasi` defines `WasiExecutor::run(&self, WasiRun) -> WasiOutcome`, a blocking call made on a job's thread. `WasiRun` carries the module's digest and bytes, the input and each checked store file as `Arc<[u8]>`, its arguments and environment, and the run's resolved `RunBounds`. The trait is served as `Service<dyn WasiExecutor>`, the way the driver's `Executor` is (ADR-0034). `begin_wasi`, behind the crate's `host` feature, serves it and begins the root; a chassis's own bootstrap makes its executor and calls it. Without `host` the crate is its root and its mail alone and builds for `wasm32-unknown-unknown`, with no substrate and no runtime, as a guest that asks the root builds it. The root's state holds nothing of its host's, so it keeps one layout in every build and is not erased (ADR-0006: its kinds' ids are pinned by a test run with and without `host`).

The root resolves each request's limits against its settings (`WasiConfig::bounds`). A request may ask for less fuel, memory, or output than the root's, never more. The WebAssembly stack is the engine's, one for every run, so a request names the stack it needs, and one deeper than the host's is refused (`LimitsRefused`). Up to `most_concurrent_runs` runs are in flight at once, each an `ExecuteWasi` job on `Runner::Compute`, so builds of many codegen units fan out across the compute threads without holding a step. Past that bound requests wait in the order asked, and past `most_queued_runs` waiting a request is answered `Busy`. A waiting request whose deadline (`Held::due`) has passed when it reaches the front is let go of, since the engine has already answered its asker `Expired`. A run in flight cannot be stopped part of the way through: it runs to its end within its fuel, and the engine drops its late answer.

`WasmWasiExecutor` lives in `aethereal-chassis-headless`'s `wasi` module and is shared by every native host through `bootstrap_wasi`: the headless host's bootstrap is it, the desktop's calls it, and Bloomery runs on those hosts. It reuses the native host's `wasm` helpers: an on-demand `engine` that burns fuel and canonicalizes NaNs, `Modules` keyed by digest holding each module's `InstancePre` (compiled and linked once), and the `Limiter` and `halt` the driver's runs use. Each run's store carries a fresh `sabi_wasi::Wasi` and its fuel. The store's data, `World`, holds the `Wasi` and the run's `Limiter`, and hands `sabi_wasi::link`'s calls the `Wasi` through `AsMut`. The run's standard output and standard error are owned by that `Wasi` (`Wasi::with_streams`), each a plain buffer kept up to its bound, and come back with its files when the run ends (`Wasi::into_parts`): nothing is shared between the run and the executor, so nothing is locked. A WebAssembly stack deeper than the job thread's own (`worker_stack`) would run into that thread's guard page before Wasmtime could trap, so such a run takes a scoped thread of its own, sized to the stack and its headroom, which the job waits on. The host's workers and job threads keep their own stacks: the 64 MiB a compiler's analysis needs is spent only by the runs that take it. A browser chassis later serves its own executor, over `WebAssembly.instantiate` and the same `sabi-wasi` compiled into its glue, and the root does not change.

### 5. Delivery

1. **Slice 1 (this):** `aethereal-wasi`, its root and mail, and the native `WasmWasiExecutor`, tested with a scripted executor and through the live root over real modules.
2. **Slice 2:** Bloomery's Sabi build, a `BuildPlanner` program that plans a crate graph's units and a `BuildReactor` and `BuildView` that drive `analyse.wasm`, `emit.wasm`, and `link.wasm` through the root, each run memoized in the journal by the digests of its module, input, and store. The frozen base layer, the standard library's artifacts, is a store laid down once.
3. **Slice 3:** Bloomery's live build: diffs, diagnostics, and hot reload of what a link leaves through `Library::PublishBytes`, and optionally a host-side cache of store trees, mapped copy-on-write on Linux so a run's store is not copied.

## Consequences

- **The driver's ABI is untouched.** Programs stay zero-import, and a build that runs for seconds never sits among runs that yield.
- **Builds are reproducible and memoizable by construction**: everything a run sees is named by digest, and its clock and randomness are fixed.
- **Any program can run a WASI tool** by listing the root, on any native host, and on a browser host once its executor exists.
- **Every byte a run reads is copied once more than it must be.** A job reads its blobs as copies the engine made as it handed the job out (`Copied`), and `sabi_wasi::Content` must be `'static`, so the job copies each into an `Arc<[u8]>`. A store of many megabytes is copied per run until a later slice keeps store trees on the host.
- **What a run leaves is bounded twice**: by `most_output_bytes` while it runs, and by the engine's budget for blobs as it is put, where a run whose outputs do not fit is answered `ExecutionFailed`.
- **A run in flight is not cancelled.** A deadline frees the asker, not the compute thread, which is held until the run's fuel or its end. Epoch interruption would let a later slice stop a run.
- **`sabi-wasi` is a git dependency**, admitted by `deny.toml`'s `allow-git` and pinned by its commit (`887c6c61aed779b1a3dfe7302f175ffe98b52510`), with default features off so it stays without dependencies wherever the `wasmtime` feature is not asked for.

## Alternatives considered

- **Preview 1 inside the driver.** It would give programs two ABIs, weaken the driver's import check, and put long blocking runs among resumable ones.
- **Modules published through the library.** A WASI module has no kind and no state to migrate, and the library's heads are mutable where a build step must be immutable and named by digest.
- **`wasmtime-wasi`.** Its file system is the host's directories, preopened, so a store held in memory would need a file system of its own anyway; its clock and randomness are the host's unless replaced; and it pulls in an async runtime and system interfaces this host does not otherwise build.
- **Raising every worker's stack to the WebAssembly stack, as the driver does** (`Serves<WorkerStack>`). At 64 MiB that would size every step worker and job thread for a few build runs. A scoped thread per run costs one spawn, small beside a compiler's run.
- **Runs that hold a step, on actor workers.** A compiler's run takes seconds, and the step barrier would wait on it.

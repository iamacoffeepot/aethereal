# ADR-0077: App-Supplied Sandboxed Environments

- **Status:** Accepted
- **Date:** 2027-01-01
- **Relates to:** ADR-0001 (host chassis), ADR-0006 (kind layout and feature erasure), ADR-0011 (`Engine`), ADR-0015 (guest runtime), ADR-0032 (`Files`), ADR-0054 (`Library`), ADR-0063 (`Journal` / `Vault`), ADR-0068 (`Tree` / `Commit`), ADR-0072 (blocking actors), ADR-0075 (`Daemons`), ADR-0076 (replaceable actors), Bloomery ADR-0002

## Context

Aethereal applications are static `Program<H>` topologies booted once at process startup into a single `aethereal_substrate::Engine`. That leaves three growing gaps:

1. **Test harness drift and WASM reachability:** Actor and offscreen-render test suites currently hand-roll bespoke native mini-apps (`aethereal_substrate::harness::Harness`, custom studio fixtures). These duplicate and drift from real application wiring, and cannot be compiled into `wasm32-unknown-unknown` because WASM guest crates cannot import native `aethereal-substrate` or `aethereal-render` (`wgpu`).
2. **Full-subsystem isolation:** Verifying candidate `.wasm` modules, daemons, file mutations, journal writes, or custom 3D scenes requires hard isolation of `Files`, `Journal`, `Daemons`, `Render`, fast-forward deterministic stepping, and runaway fault boundaries so experimental or buggy code cannot corrupt or stall the live host universe.
3. **Interactive in-app playtesting:** Running a live game or tool world inside an editor host requires pausing, single-stepping, resetting, and isolating file or state mutations without clobbering durable branches or hitching the 60 Hz host compositor.

All three problems are the same problem: spawning an isolated, sandboxed **actor universe** wired from the host application's real capabilities.

## Decision

### 1. An `Environment` is a managed child `Engine` supplied by the host application

In `aethereal-substrate`, an `Engine` already is a pure, self-contained actor universe (`ActorTable`, `Streams`, `Watches`, `Blobs`, `Deadlines`, deterministic `plan -> reading -> apply` step loop) with no OS window, disk, network, or threads of its own. Attempting to partition multiple environments inside a single `Engine` would duplicate singleton scoping, clocks, and fault boundaries — reinventing `Engine` inside `Engine`.

Instead, **each `Environment` is a managed child `Engine` spawned and driven by the host application's `Environments` root**:

- **Zero singleton collisions:** Every actor inside a child universe addresses normal root paths (`Files`, `Library`, `Daemons`, `Render`, `Journal`, `TestControl`) with zero multi-tenant path hacks. Guest code cannot tell whether it runs in production, a live playtest sandbox, or a headless test run.
- **Hard fault and tick isolation:** Panics, traps, infinite loops, daemon restarts, or fast-forwarded deterministic stepping inside a child `Engine` cannot corrupt or stall the parent `Engine`.
- **Cheap instantiation by sharing immutable host resources:**

| Resource | Shared vs Fresh per `Environment` | Approximate Cost |
| :--- | :--- | :--- |
| Compiled `.wasm` code (`Arc<dyn Guests>`) | **Shared** across process (compiled once by digest) | ~0.1 millis instantiation, 0 extra compile |
| GPU handles (`wgpu::Device`, `wgpu::Queue`) | **Shared** across host | ~0.1 millis, ~1–4 MiB VRAM per offscreen target |
| Branch files (`Ref<Tree>` blobs) | **Shared** read-only content-addressed store | 0 copy, 0 disk I/O |
| `aethereal_substrate::Engine` | **Fresh** per `Environment` (single-threaded `Engine::step()`) | < 1 millis startup, ~2 MiB RAM, dropped on exit |

### 2. Clean crate layering (`aethereal-environments` has zero domain or UI dependencies)

`aethereal-environments` is a strictly general substrate-adjacent crate:

- **Default / guest surface (`no_std` + `alloc`, `wasm32`-clean):** Defines the typed `Plain` protocol (`aether.env.*`) over content-addressed `Digest` / `Vec<u8>` / `KindName` (`EnvironmentId`, `StepBudget`, `ClockMode`, `MissingCapabilityPolicy`, `OverlayPersistence`, `FilesCapability`, `CapabilitySpec`, `ModuleSource`, `EnvironmentSpec`, `OverlayDiff`, `EvidenceItem`, `EnvironmentOutcome`, `TestControl` / `TestControlProtocol`, `Scenario`, `Environments` / `EnvironmentsProtocol`).
- **Host runtime (`#[cfg(feature = "host")] mod host;`):** Gated behind a single module boundary (plus ADR-0006 `erase(without = "host")` markers for `TestControl` and `Environments`). Defines the `CapabilityProvider` and `HostMountProvider` traits, `EnvironmentHost` / `EnvironmentHostBuilder`, built-in general providers (`Library`, `Daemons`, `Files` via `OverlayMount`, `AudioSilent`), duplicate/missing capability gate, single-threaded child `Engine` runner, and per-caller fair-scheduled `Environments` root actor.
- **Zero Bloomery or UI dependencies:** `aethereal-environments` never depends on `aethereal-bloomery-*` or `aethereal-ui`. Host applications supply domain capability providers through `CapabilitySpec::Custom` and `FilesCapability::HostMount` (for example, Bloomery Studio registers `BloomeryTreeOverlay` over `Ref<Tree>` and `BloomeryJournalOverlay` over `OverlayVault`, and later offscreen GPU `Renderer` and `Screens` / `ViewportTexture` providers).
- **Shared host wiring helper:** Host chassis crates (such as `aethereal-chassis-bloomery`) factor shared core root-configuration helpers so `main.rs` and `Environments` providers register core roots without configuration drift.

### 3. Kernel-actor isolation without mail filtering

Sandboxing is enforced structurally by topology, never by intercepting or filtering actor mail inside `aethereal-substrate`. Every kernel-level root in an Aethereal application falls into one of three buckets:

| Kernel Actor Bucket | Examples | Behavior in a Sandboxed Child `Environment` |
| :--- | :--- | :--- |
| **1. Pure in-memory roots** | `Library`, `Daemons`, `Tools`, `Toolbox`, `Screens`, `Pacer`, `Reactors` | **Run unmodified** — they perform no direct OS, disk, or network I/O. |
| **2. Host-backed stateful seams** | `Journal` (`trait Vault`), `Files` (`FileMount`), `Windows` + `Renderer`, `Audio` | **Inject isolated backends:** `Journal` over `OverlayVault` (empty RAM or read-only snapshot at a fixed `Seq` watermark + private RAM write overlay, never touching `journal.sqlite` or `journal.lock`); `Files` over `OverlayMount` (read-only or writable copy-on-write RAM overlay with diff capture); virtual `Windows` + offscreen `Renderer` (or shared `ViewportTexture`) + silent `Audio`. |
| **3. External world / side-effect roots** | `Tcp`, `Tls`, `Http`, `Secrets`, `Processes`, `Acp`, `Mcp`, `Link`, `GitRemote`, `Wasi` | **Omitted by default** (absent from `ActorTable`, therefore structurally unaddressable), or replaced by an explicit host-registered stub provider when requested. |

#### One durable `Journal` rule and explicit persistence

- There is always **one durable `Journal`** per host process, owned exclusively by the live host universe.
- Child universes execute read-write strictly in RAM over immutable inputs (`SeededFiles`, `Ref<Tree>`, or a fixed parent `Vault` watermark). Concurrent child universes cannot collide on files, branches, or database locks.
- Crossing back to durable state is explicit:
  - `OverlayPersistence::Discard` drops all child writes on exit (default for tests).
  - `OverlayPersistence::ReturnDiff` returns the recorded `OverlayDiff` (`written` files and `removed` paths) so the host caller may inspect or commit it through the normal single-writer flow.

### 4. Child-`Engine` `Job` and `BlockingActor` (ADR-0072) execution model

Child universes must never spawn nested worker thread pools, starve the live host compositor, or deadlock the host's `BlockingCrew`:

- **Single-threaded stepping per child `Engine`:** Each child `Engine` runs `Engine::step()` on one host worker thread (spawned as an ADR-0072 `#[actor(blocking)]` child worker under `Environments`). Parallelism happens **across** child universes, never inside one.
- **Synchronous in-memory jobs and blocking child actors inside a child `Engine`:**
  - Every child `Engine` uses `InlineBlocking` (`engine.pump_blocking()`) so blocking child actors inside the child universe (such as `Library`'s `CodeCompiler`) run synchronously on the child's stepping thread without touching the parent `BlockingCrew`.
  - Every child `Engine` installs a deterministic `SteppedJobs` runner (`trait Jobs`): non-`Sleep` jobs (such as `OverlayVault` queries against a parent `Vault`) run synchronously to completion on the child's stepping thread (blocking only that single child thread if an underlying async parent reader pool answers), while `Sleep` jobs (both actor timers and `Engine` deadline alarms) are held in a virtual min-heap so `ClockMode::Stepped` advances virtual time deterministically to the earliest scheduled wake in zero wall-clock time.
  - Because `SteppedJobs` tracks all pending `Sleep` timers alongside `engine.is_idle()`, `engine.blocking_queued()`, and `engine.blocking_in_flight()`, quiescence detection is exact and deterministic.

### 5. `OverlayVault` sequence numbering and `Reactors` warm-start semantics

`OverlayVault` (in `aethereal-bloomery-journal`) implements `trait Vault` over an explicit `OverlayBase` enum (no `Option<Arc<dyn Vault>>` state):

- **`OverlayBase::Empty`:** Starts at `Seq::ZERO` purely in RAM — the fast default for unit and actor scenarios.
- **`OverlayBase::Snapshot { parent, watermark }`:**
  - Preserves parent sequence numbers `0..=watermark` identically so existing `Seq` references and causal links (`Cause::Entry(seq)` for `seq <= watermark`) remain valid.
  - Enforces strict snapshot isolation: `read_entries` clamps parent reads strictly to `entry.seq <= watermark` and ignores any entries appended to `parent` after `watermark` was captured.
  - Routes all child `stage` and `append` operations exclusively to a private RAM overlay, assigning child-appended entries `watermark + 1, watermark + 2, ...` without mutating `parent`.
  - Resolves `read_artifact`, `stat_artifact`, `read_artifact_citations`, and `read_schema` overlay-first with read-only fallback to `parent`.
  - Concurrent `OverlayVault` instances sharing the same `parent` are completely isolated from one another.
- **`Reactors` warm-start:** Snapshot-backed child universes that opt into `Reactors` either seed from parent view checkpoints at `watermark` or replay strictly from `0..=watermark` plus child overlay entries, never mutating parent snapshots on disk.

### 6. Declarative protocol, capability gate, and scenario entrypoint

```mermaid
flowchart LR
    Caller["Actor / Program / Playtest UI"] -->|"RunEnvironment(EnvironmentSpec)"| EnvRoot["Environments Root (Host Injector)"]
    EnvRoot -->|"Validate duplicates & providers"| Gate{"Capability Gate"}
    Gate -->|"Duplicate"| Dup["DuplicateCapability"]
    Gate -->|"Missing"| Policy["MissingCapabilityPolicy: Fail | Skip"]
    Gate -->|"Granted"| Sched["Per-Caller FairScheduler + Bounded Permits"]
    Sched --> Worker["ADR-0072 Blocking EnvRunner"]
    Worker --> Child["Child Engine (TestControl + Granted Providers)"]
    Child -->|"EnvironmentOutcome (Pass/Fail/Diff/Evidence)"| Caller
```

- **No zero-default footguns:** `StepBudget` is an explicit enum (`StepBudget::Default` = `10_000` steps, `StepBudget::Max(u32)`), and `ClockMode::Stepped(StepBudget)` defaults to `StepBudget::Default`.
- **Upfront Capability Gate:** Before scheduling a worker, `Environments` validates the requested `capabilities` list:
  - Duplicate or conflicting capability entries are rejected immediately with `EnvironmentOutcome::DuplicateCapability { kind }`.
  - Any requested capability or `HostMount` kind not vendored by the host is rejected immediately as `EnvironmentOutcome::Failed` (under `MissingCapabilityPolicy::Fail`) or `EnvironmentOutcome::Skipped { reason }` (under `MissingCapabilityPolicy::Skip`).
- **Plain `#[actor]` scenario entrypoint (no separate `#[scenario]` macro):** A scenario is a normal `#[actor(parent = TestControl, ...)]` exported by a guest `.wasm` module and addressed by `KindName`. It implements the single-message `Scenario` protocol (`StartScenario`) and talks to `TestControl` (`ReportPass`, `ReportFail`, `RecordEvidence`). If the scenario actor faults or traps before reporting a verdict, `TestControl`'s watch records `Failed` automatically.
- **Playtest input routing and focus (Phase C):** When a live `Realtime` playtest viewport is mounted inside a host screen via `ViewportTexture`, clicking the viewport captures keyboard/pointer focus, `Escape` (or the host studio chord) releases focus back to the host UI, and focus loss releases all held keys cleanly.

### 7. Concurrency, fair scheduling, and runaway protections

1. **Split CPU and 1-slot GPU per-caller round-robin fair queues with bounded concurrency:** `Environments` classifies runs into `RunLane::Cpu` (no `Render` capability) and `RunLane::Gpu` (`CapabilitySpec::Render`), queuing pending runs per caller `ActorId` in independent round-robin queues dispatched up to `max_concurrent_cpu` (default `2`, leaving host `BlockingCrew` threads free for `Journal`, `Wasi`, `TestRunner`, and `Acp`) and `max_concurrent_gpu` (default `1`) so offscreen renders keep VRAM flat and never hitch the 60 Hz compositor while CPU-only runs continue concurrently.
2. **Three orthogonal runaway protections:**
   - **Wall-clock timeout (`timeout_millis` via host `Clock` + cancellation propagation / Wasmtime `EpochCanceller`):** Bounds wall-clock execution time (`EnvironmentOutcome::TimedOut`).
   - **Step budget (`StepBudget` on `ClockMode::Stepped`):** Catches infinite actor ping-pong loops in milliseconds (`EnvironmentOutcome::StepBudgetExceeded`).
   - **Quiescence / stall detection:** When the child `Engine` has zero pending mail, zero queued/in-flight blocking turns, and zero pending `Sleep` timers without a `TestControl` verdict, execution aborts immediately with `EnvironmentOutcome::Stalled`.
3. **Bounded memory:** Child `Engine`s boot with bounded `mail_bytes` and `blob_bytes` budgets and drop all state immediately on exit.

### 8. Location transparency and phased rollout

Because every `Environments` request and reply is pure `Plain` data over content-addressed `Digest` / `Vec<u8>`, callers are location-transparent across local execution and future remote hub RPC proxies.

1. **Phase A (this ADR + implementation):** `aethereal-environments` protocol & host runtime (`OverlayMount`, `SteppedJobs`, `TestControl`, `Environments` root with `FairScheduler` and ADR-0072 blocking workers), `OverlayVault` in `aethereal-bloomery-journal`, and Bloomery CPU capability providers (`BloomeryTreeOverlay`, `BloomeryJournalOverlay`, `Library`, `Daemons`, `Files`) in `aethereal-chassis-bloomery`.
2. **Phase B (implemented):** Built-in offscreen GPU `RenderMode::Offscreen` (`CapabilitySpec::Render`) sharing `wgpu::Device` / `Queue` via `EnvironmentHostBuilder::with_shared_gpu` behind a split CPU + 1-slot GPU per-caller round-robin scheduler (`DEFAULT_MAX_CONCURRENT_GPU = 1`), deterministic `AdvanceFrames` / `ReadFrame` (`FrameCapture` with PNG `Bytes` and BLAKE3 `rgba_digest`, recorded as `CapturedFrame`s on `EnvironmentOutcome`), guest-addressable `Screens` (`run(with = "board")`), and Bloomery's `BloomeryScreensProvider` (`bloomery.env.screens`) + `bloomery_gpu_environment_host`.
3. **Phase C1 (implemented):** Stateful interactive sessions on `Environments` (`OpenSession`, `StepSession`, `SetSessionPlayback`, `ResetSession`, `ResizeSession`, `DriveSessionInput` with automatic `FocusLost` held-key/button release, `CaptureSessionFrame`, `CloseSession`, `ListSessions`) each owned by one persistent ADR-0072 `#[actor(blocking)]` `EnvSession` child actor (holding zero threads between messages and zero lock wrappers) driven via non-blocking `Sleep` ticks over the shared split CPU / 1-slot GPU permit pool (`DEFAULT_MAX_SESSIONS = 4`); zero-copy same-device GPU texture adoption in `aethereal-render` (`SharedTexture` handed directly via typed `Given<SharedTexture>` actor mail with zero side-tables or locks, `SharedGpuHandle`, host-only `AdoptSharedTexture`, `RebindSharedTexture`, `MarkSharedTextureDirty`, and `Release::Texture`) surfaced directly through `SessionTexture::Bound(TextureId)`; and live Bloomery Studio registration (`BloomeryEnvironments`, `BloomeryJournalModuleResolver`, `EnvironmentTools`).
4. **Phase C2 (implemented):** Add host-driven child environments (`EnvironmentEntry::HostDriven`), UI-agnostic `SessionCommandProvider` / `CommandSession` hooks, `Library::ReadHeadBytes`, `PinMode::Offscreen`, Bloomery's `open_screen_environment` / `open_build_environment` / `inspect_environment` / `drive_environment_screen` / `capture_environment_image` / `control_environment_stage` / `read_environment_logs` tools, migrate `test_screen`, `inspect_screen`, Desk, and Desk tests onto child-`Engine` `Environments`, and retire the legacy in-engine offscreen UI sandbox root and build-sandbox tool.
5. **Phase D:** Location-transparent remote hub proxy over `aethereal-link` with content-addressed missing-blob sync.

## Consequences

- Guest crates can express full multi-actor, `Files`, `Library`, `Daemons`, and `Journal` scenarios in pure `wasm32-unknown-unknown` without importing `aethereal-substrate` or native host crates.
- `aethereal-environments` stays small, `no_std`-compatible for guests, and strictly decoupled from Bloomery and UI crates.
- Host applications compose isolated universes from their own real capability providers, eliminating harness drift while enforcing hard fault, storage, and scheduling boundaries.

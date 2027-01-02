# ADR-0075: Daemons — dynamic shared guest actors

- **Status:** Accepted
- **Date:** 2026-12-31

## Context

Aethereal currently provides two actor lifetimes:

1. **Engine roots** (`aethereal_actor::Root`, `aethereal_substrate::Bootstrap`), listed at program build time and sealed before the first step (ADR-0008, ADR-0029). Roots are native capabilities (`Renderer`, `Files`, `Windows`, `Audio`, `Library`, `Tools`) whose faults end the engine.
2. **Private children** (`Spawn::spawn`), tied to one parent actor and unaddressable outside that parent's subtree — plus **UI screens** pinned beneath `Screens` (`aethereal_ui::Screens`, `turn.spawn_named::<Pinned>`) that live per window/tab.

What is missing is a **user-space daemon** layer: dynamic, headless WASM actors loaded from `Library` (`aethereal_library::Library`) that outlive any single UI screen or caller, can be addressed by typed path from across the engine, and can be started, stopped, upgraded, and supervised without restarting the host binary or hardcoding domain crates into `main.rs`.

Concrete needs that drive this across both Bloomery and standalone Aethereal games:

- **Shared domain runtimes & caches:** e.g., a shared 3D baking/rendering host serving 20–50 open viewer tabs without duplicating shaders, bakers, or baked GPU meshes per tab; or moddable/plugin game systems (AI director, audio mixer, economy sim, language server) loaded dynamically from `.wasm`.
- **Fault isolation:** unlike a kernel `Root`, a trapping WASM child actor ends cleanly and notifies its parent via `#[ended]` (as `Screens::ended` relies on), never crashing the host process.
- **Zero bespoke discovery layer:** `aethereal_actor::Rooted` and `aethereal_actor::path::<T>` already allow any actor whose parent is a `Top` root to be reached by typed path and declared in `#[actor(depends(...))]` (ADR-0022, ADR-0059). `Seat::reaching` (`aethereal_actor::turn::seat`) already validates every singleton path in `Declared::depends()` against `Table::holds_protocol` before a spawned actor's `begin` runs, refusing with `Refused::Missing` or `Refused::Incompatible`.
- **Existing live-reliance and hot-upgrade machinery:** `Table::holders` and `Table::guests_of` (`aethereal_actor::boundary::Table`) already expose step-start read-only views of every live reliance edge and guest blob hash, and `Library` publish groups already coordinate atomic hot-upgrades via `Upgrades` (ADR-0054).
- **Tools integration:** `Tools` (`aethereal_tools::Tools`) already accepts dynamic `Offer` / `OfferScoped` from any actor speaking `Tooling` and auto-withdraws a worker's tools on `Ended` (`Table::ended`, `Scoped::ended`), but currently refuses same-worker updates with `Offered::Taken`.

## Decision

Introduce a new crate **`aethereal-daemons`** providing a single sealed kernel root, **`Daemons`**, that supervises dynamic shared WASM actors published in `Library`. `Daemons` is pure Aethereal mechanism with zero UI or Bloomery coupling.

### 1. Topology and Addressing

`Daemons` is a singleton kernel root (`parent = Top`, `key = ()`) registered via `Bootstrap<H>`.

Dynamic shared actors declare **`parent = Daemons, replaceable`** (ADR-0076):

- **Singleton daemons (`#[actor(parent = Daemons, replaceable)]`, `key = ()`):** addressable anywhere via `path::<MyDaemon>(())` and declared in `#[actor(depends(MyDaemon))]` (or narrowed `depends(MyDaemon as MyProto)`, ADR-0059). `Seat::reaching` resolves the logical binding and automatically enforces both existence (`Refused::Missing`) and protocol compatibility (`Refused::Incompatible`) whenever a dependent spawns.
- **Instanced (keyed) daemons (`#[actor(parent = Daemons, key = K, replaceable)]`):** addressable via `path::<MyDaemon>(key)`. The instance's identity lives in its logical key `K` (readable inside `begin` and turns via `turn.key()`, with the monotonic generation readable via `turn.generation()`), rather than being duplicated in `Config`. As with `Windows` → `Window(id)`, keyed paths are resolved dynamically at runtime (`turn.found` / `ask`).

```text
Top
 ├── Library        (code heads & ADR-0054 publish groups)
 ├── Tools          (global & scoped tool routing)
 ├── Screens        (dynamic UI screens)
 └── Daemons        (dynamic headless shared actors)
      ├── Baker                 key = ()         (/daemons/baker)
      ├── IchorHost             key = ()         (/daemons/ichor_host)
      └── WorldSim              key = WorldId    (/daemons/world_sim/<id>)
```

### 2. Daemon Contract and Dynamic Spawn Seam

Every actor supervised by `Daemons` conforms to a minimal 1-message lifecycle protocol, **`Supervised`**:

- **`Stop` (`#[tell]`):** requests graceful shutdown. The daemon flushes any pending work and calls `turn.close()` (or the `acknowledge_stop(turn)` helper).

To spawn heterogeneous daemons without forcing a single config or key type across all daemons:

- Extend `aethereal-actor`'s `Declared` / `aethereal.declared` section with `config_schema` (`StateSchema` / `SchemaNodes`), and extend `Spawn` with **`spawn_named_raw`** and **`spawn_named_raw_from`** taking an optional `KeyName` (validated against `Declared::keyed()`) and raw `Plain` config bytes (validated against `Declared::config_schema()` via `SchemaNodes::validate_bytes`). Combined with ADR-0076 (`replaceable`), each restart or crash respawn allocates the next monotonic `Generation<K>` concrete path and re-binds the stable logical slot in `Table` while preserving ADR-0008 concrete path permanence.
- **`DaemonStart` specification:**
  - `kind: KindName` — published in `Library` with `parent = Daemons`.
  - `key: Option<KeyName>` (or decoded from `Option<Json>` when entered via JSON tools) — omitted (`None`) for singleton `key = ()`; `Some(key)` for instanced daemons.
  - `config: Option<Json>` — omitted (`None`) passes `()` for unit configs or decodes `{}` (built-in defaults) for struct configs; `Some(json)` overrides defaults when starting explicitly (e.g., host memory caps or deterministic test budgets).
  - `restart: RestartPolicy`
  - `on_dependency_restart: DependencyRestart`
  - `stop_grace_nanos: u64` (defaults to `DEFAULT_STOP_GRACE_NANOS`, e.g., `5_000_000_000`)
- Storing `config` as `Option<Json>` lets `Daemons` replay it cleanly on respawn even after the daemon hot-upgrades its `Config` struct (`v1 → v2`), avoiding `OutdatedLayout` on stale `Plain` bytes.

### 3. Publish Barrier, Engine Presets, and Startup Ordering (`SyncPublish`, `Start`, `StartBatch`)

`Daemons` declares `depends(Library)` (listed after `Library` in `Program`) and inspects `Declared::depends()` directly from `Table`'s folded `Library` heads view (`turn.head(&kind)`).

- **Tight `Library` ↔ `Daemons` publish barrier (`PublishHook` / `SyncPublish`):**
  - `aethereal-library` defines a narrow barrier protocol `PublishHook` (`SyncPublish { number, kinds }` → `PublishSynced::{Ready, Failed { kind, why }}`) and `RegisterPublishHook { hook: ProtocolRef<PublishHook> }` on `Library` (avoiding any circular dependency from `aethereal-library` to `aethereal-daemons`). `Library` watches the registered hook and clears it if the hook actor ends.
  - Programs without `Daemons` register no hook and pay zero barrier overhead.
  - When `Daemons` begins, it registers its private `Controller` as `Library`'s `PublishHook` (keeping ambient `path::<Daemons>(())` strictly read-only `DaemonsQuery`). If `Library` already published code before registration arrived, `Library` immediately sends a catch-up `SyncPublish`.
  - Whenever `Library` publishes a non-empty group (`Code` startup scan, `Defaults`, `PublishModules`, or `PublishBytes`), it commits the publish via `turn.publish(...)` so heads fold into `Table`, holds the publish caller's reply, and asks the registered `PublishHook` with `SyncPublish { number, kinds }`.
  - With `DaemonsSettings::autostart` enabled (the default), `Daemons` selects every eligible published singleton daemon (`parent = Daemons`, `replaceable`, `key = ()`, speaking `Supervised`) that is neither already tracked nor administratively stopped, expands any missing transitive singleton daemon dependencies, validates presets and acyclicity upfront, spawns wave-by-wave across steps using each kind's `DaemonPreset` (or default `{}`), and runs a post-final-wave confirmation step to verify every spawned daemon is live and folded in `Table`.
  - **Fail-closed publish semantics:** If any daemon fails validation, traps in `begin()`, or exits during startup, `Daemons` rolls back every partial daemon started in that `SyncPublish` batch in reverse wave order (`StopMode::Force`) and answers `PublishSynced::Failed { kind, why }`. `Library` logs the error and refuses the held caller (`Refused` / `Stopped` on initial `Code`), never answering `Published` or `Taken`. Only on `PublishSynced::Ready` does `Library` answer `Published` / `Taken` — guaranteeing callers can immediately spawn or message depended-on singleton daemons on the very next turn with zero race and without weakening `Seat::reaching()`.
  - `Daemons` also emits `DaemonEvent::PublishSynced { number }` to `DaemonsQuery` subscribers once publish `number` settles.
  - Explicitly stopping a singleton daemon via `DaemonsControl::Stop` marks it administratively stopped so subsequent publishes do not resurrect it; explicit `Start` / `StartBatch` clears that mark.
- **Engine config presets (`DaemonPreset`, `DaemonsSettings`, `ConfigureDaemon`):**
  - `DaemonPreset` bundles `config: Option<Json>`, `restart: RestartPolicy`, `on_dependency_restart: DependencyRestart`, and `stop_grace_nanos: u64`.
  - Hosts configure initial presets and `autostart: bool` via `DaemonsSettings` (`presets: BTreeMap<KindName, DaemonPreset>`), and privileged controllers can register or update presets dynamically at runtime via `DaemonsControl::ConfigureDaemon { kind, preset }` → `DaemonConfigured`.
- **`Start(DaemonSpec)` (with recursive transitive singleton dependency startup):**
  - Rejects upfront if the kind is unpublished, does not declare `parent = Daemons`, does not opt into ADR-0076 `replaceable` (`Declared::is_replaceable()`), does not speak `Supervised`, or already runs under that `(kind, key)`.
  - If declared singleton `parent = Daemons` dependencies are not currently live, walks `Declared::depends()` transitively. When every missing dependency is an eligible published replaceable `Supervised` singleton daemon (and acyclic), starts the missing dependencies in earlier topological waves using their configured `DaemonPreset` (or default `{}`), then starts `spec.kind` in the final wave. Refuses upfront with `StartRefused::MissingDependency(KindName)` if any dependency is unpublished, ineligible, or unavailable, and `StartRefused::Cycle(Vec<KindName>)` on cycles.
- **`StartBatch(Vec<DaemonSpec>)` (topological wave startup):**
  - Builds the dependency DAG across singleton `parent = Daemons` edges (plus any explicit ordering edges for instanced daemons).
  - Rejects cycles (`BatchRefused::Cycle`) and missing external dependencies upfront before spawning anything.
  - Spawns wave-by-wave across steps: wave 0 starts daemons whose dependencies are already live, waits one step for `Table` to fold them in (also catching any immediate `begin()` trap before dependents spawn), then starts wave 1, and so on. Answers `Reply::Later` once all waves are live (or reports the failing wave).
- **A refused start leaves nothing it started.** When one daemon of a `StartBatch`, or of a `Start` with missing dependencies, is refused, or one already started ends before the rest have, `Daemons` stops every daemon that request started, as a publish does: the last wave first, under `StopMode::Force`, answering `Refused` once they have ended. It stops only those. A daemon that ran before the request keeps running, and one an administrator had stopped is marked stopped again. A publish, a `Start`, and a `StartBatch` are one start (`StartOp`), told apart only by who is answered.

### 4. Supervision, Restart Policies, and Crash-Loop Protection

`Daemons` calls `turn.watch(child)` on every spawned daemon and handles `#[ended]`:

- **`RestartPolicy`:**
  - `Permanent` — respawns on exit/trap with exponential backoff; trips a circuit breaker into `DaemonState::Faulted` if crash rate exceeds threshold (e.g., 5 crashes within 10 seconds), preventing runaway CPU spin.
  - `Transient` — respawns on trap/fault only; stays stopped if the daemon ended cleanly.
  - `Temporary` — never auto-restarts.
- **`DependencyRestart` (when a daemon's singleton dependency restarts):**
  - `OneForOne` *(default)* — dependents stay running; asks sent during the 1-step restart return `Unanswered::Ended`, and subsequent sends to `path::<Dep>(())` automatically route to the respawned instance.
  - `Cascade` *(opt-in)* — for tightly-coupled stateful dependents; `Daemons` gracefully stops cascade-dependents in reverse DAG order and respawns them once the dependency is live again.

### 5. Shutdown Modes and Guaranteed Termination

`Stop { kind, key, mode }` supports three explicit modes:

1. **`StopMode::Unused`** *(default)* — queries `turn.holders_of(id)` for live domain actors relying on this daemon's current concrete generation (excluding `Daemons` itself, which holds `Supervised` from spawning, and the engine `Tools` registry, which auto-withdraws a daemon's tools on `Ended`). If any exist, refuses with `StopRefused::InUse { holders }` naming each holder's actor path. Otherwise sends `Stop` and starts the grace timer.
2. **`StopMode::Cascade`** — computes the reverse topological closure of dependent daemons, sends `Stop` leaf-first and waits for `Ended` at each level so every daemon's `end()` can still talk to its dependencies while flushing.
3. **`StopMode::Force`** — sends `Stop` immediately regardless of live holders, starting the grace timer.

**Grace-timeout & guaranteed kill without accidental data loss:**

- Under `Unused` and `Cascade`, if a daemon fails to exit within `stop_grace_nanos`, `Daemons` never silently force-kills it (avoiding data loss while flushing); it transitions the entry to `DaemonState::Unresponsive` and notifies subscribers.
- Under `StopMode::Force`, if the daemon ignores `Stop` past `stop_grace_nanos`, `Daemons` invokes a parent-only **`turn.terminate_child(child)`** primitive (`aethereal-actor` `What::Terminate` / `Terminated`, applied by `aethereal-substrate` between steps) that forcibly ends that direct child actor and its live subtree without running their closing turns, answers pending asks with `Unanswered::Ended`, releases blobs, resources, jobs, and reliances, and delivers `Ended` to all watchers. Thus a wedged WASM daemon can always be evicted without restarting the engine.

### 6. Reliance Completeness and Out-of-Date Visibility

- **Reliance completeness in `aethereal-actor`:** Extend actor spawn, root creation, and guest upgrade staging (`HolderSet::rely_depends` / `HolderSet::hold_depends`) so that when an actor declares a singleton guest path in `Declared::depends()`, it records `What::Relied` + `What::Holding` for that target in its `HolderSet` (mirroring runtime `ProtocolRef` proofs in `relied.rs`). This ensures `Table::holders` is complete for both ADR-0054 `Library::Publish` refusal checks and `Daemons` `StopMode::Unused` — even if a caller only ever uses `path::<D>(())` without storing an `ActorRef`.
- **Native read-only accessors:** Expose narrow native-only views on `Turn` / `Beginning` (`holders_of`, `holders`, `guests_of`, `head` returning `PublishedHead`, and `blob_hash`) so `Daemons` can read `Table::holders`, `Table::guests_of`, and published `Library` heads directly (just as `Library` and `LogsTool` already read engine views).
- **Out-of-date status:** `Daemons::List` compares each running daemon's blob id/hash (`turn.guests_of`, `turn.blob_hash`) against `turn.head(&kind)` and reports `UpToDate` vs `OutOfDate { running, head, pinned_by }`. Compatible upgrades proceed automatically in-place via `Library` + `Upgrades` (ADR-0054).

### 7. Tools and Control Authority

- **Tools offered by daemons (direct, zero proxy):**
  - Daemons declare `depends(Tools)` and call `Tools::Offer` (or `OfferScoped`) directly — zero proxy hop on tool calls, and `Tools` already auto-withdraws all tools on `Ended`.
  - On `Restart`, `Daemons` always waits for `Ended(old)` in step `N` before spawning `new`, so `Tools` clears `old`'s tools in step `N` and `new`'s `Offer` succeeds in step `N+1` with zero `Offered::Taken` race.
  - Extend `aethereal-tools` with **`ReplaceOffer`** (atomic same-worker replacement of tool sheets for a `worker: ProtocolRef<Tooling>`) so hot-upgraded daemons can add, edit, or withdraw tools after `take_over` with zero flicker.
- **Control vs. query authority (capability-gated, zero ACL tables):**
  - **`DaemonsQuery`** (`List`, `Subscribe`, `Unsubscribe`) is readable at ambient `path_as::<Daemons, DaemonsQuery>(())` by any actor declaring `depends(Daemons as DaemonsQuery)`. On-demand UI surfaces such as Bloomery's `Desk` subscribe only while their daemon settings view is open and send `UnsubscribeDaemons` on close so closed views incur zero idle traffic.
  - **`DaemonsControl`** (`Start`, `StartBatch`, `Stop`, `Restart`, `ConfigureDaemon`) is capability-gated: `Daemons::bootstrap` returns `Provides = (ProtocolRef<DaemonsControl>,)` (serving control through a dedicated host-held child controller), so only roots/hosts that explicitly receive `ProtocolRef<DaemonsControl>` (e.g., `Boot`, `ViewerBridge`, `DaemonsTools`) — or trusted screens to which host `Boot` directly grants that unforgeable `ProtocolRef<DaemonsControl>` token (such as `Desk`) — can start, stop, or force-terminate daemons without a middleman bridge actor. Arbitrary guest stages cannot kill shared daemons.
- **Management tools (`DaemonsTools`, mirroring `ScreensTools`):**
  - Opt-in `Toolbox` `Tool` (`parent = Anywhere`, `depends(Daemons as DaemonsQuery)`, `type Needs = (ProtocolRef<DaemonsControl>,)`) offering `list_daemons`, `start_daemon`, `stop_daemon`, and `restart_daemon` using the host's `ProtocolRef<DaemonsControl>` gathered by `Toolbox` at bootstrap (ADR-0037).

## Consequences

**Positive:**
- Dynamic shared WASM actors become first-class citizens across all Aethereal programs (Bloomery, standalone moddable games, headless servers) without breaking ADR-0008's sealed root table.
- Stages and other actors address singleton daemons using normal `path::<T>(())` and `depends(...)` with zero custom lookup protocol or `ActorRef` injection.
- `HolderSet::rely_depends` / `Seat::reaching` closes an existing reliance-tracking gap for direct-path callers under ADR-0054 hot-upgrades as well as enabling accurate `StopMode::Unused`.
- `Tools::ReplaceOffer` unlocks flicker-free tool updates on hot-upgraded guest actors generally.
- Trapping WASM daemons are isolated from the host process, auto-restarted with circuit-breaking, and forcibly evictable on `StopMode::Force` if wedged.

**Negative / Costs:**
- Adds a small parent-only `terminate_child` primitive to `aethereal-actor` / `aethereal-substrate` (cleaning up pending asks, debts, watches, blobs, jobs, and resources without running the terminated actor's closing turn).
- Adds `config_schema` to `Declared` / `aethereal.declared` and a dynamic raw-bytes `spawn_named_raw` path to `aethereal-actor` (validated against `SchemaNodes`).
- Instanced daemons (`key != ()`) do not get compile-time/spawn-time `reaching()` checks on callers (same trade-off already accepted for `Windows` → `Window(id)`).

**Follow-on work (intentionally out of scope here):**
- Workspace/Bloomery policy deciding *which* daemons to start for installed bundles or on viewer open.
- Multi-environment / sandbox isolation across engine scopes (deferred to its own ADR).

## Alternatives considered

- **Allowing dynamic `Top` roots after engine boot:** Violates ADR-0008 / ADR-0029 ("a running engine gains no root"), conflates trapping user-space WASM with fatal kernel roots, and complicates `RootList` compile-time ordering.
- **Hardcoding domain daemons (e.g., Ichor `Baker` / rendering host) as native roots in `main.rs`:** Couples the host OS binary to domain crates at compile time and breaks dynamic installation and hot-reloading.
- **Loose async `LibraryPublished` pub-sub without a publish barrier:** Creates a race where `Library::Publish` answers `Published` before `Daemons` has started and folded newly published daemons into `Table` (causing immediate `Seat::reaching()` `Refused::Missing` failures) and silently succeeds even when a required daemon traps in `begin()`. A tight `PublishHook` barrier preserves strict `Seat::reaching()` while making publish fail-closed.
- **Hidden lazy auto-spawning inside `Seat::reaching()`:** Obscures ownership, supervision, and shutdown lifecycle inside the kernel actor table rather than keeping daemon startup explicit in `Daemons`.
- **Proxying daemon tools through `Daemons`:** Adds call-path indirection without preventing a daemon with `depends(Tools)` from calling `Tools` directly; tool-registration policy belongs in `Tools`.
- **Silent force-kill on `StopMode::Unused` / `Cascade` timeout:** Risks data loss if a daemon is legitimately flushing state; restricting `terminate_child` to explicit `StopMode::Force` preserves safety while guaranteeing evictability.

# Bloomery ADR-0006: `aethereal-bloomery-swarm` — Composable Multi-Stage Swarm Graphs & ACP Orchestration

- **Status:** Superseded (retired in favor of programmable `#[agent]` actors and Colony Mailbox; `DomainReviewCard` in `aethereal-bloomery-stage` is preserved for rich patch/media review)
- **Date:** 2026-12-26
- **Scope:** Bloomery (`aethereal-bloomery-swarm`, `aethereal-bloomery-acp`, `aethereal-bloomery-stage`, `aethereal-bloomery-desk`, `aethereal-ui`, `aethereal-chassis-bloomery`)
- **Depends on:** ADR-0006, ADR-0056, ADR-0062, ADR-0068, ADR-0069, ADR-0070, Bloomery ADR-0001, Bloomery ADR-0002, Bloomery ADR-0003, Bloomery ADR-0004, Bloomery ADR-0005

## Context

Bloomery already runs multiple concurrent peer ACP agents per project on isolated journal branches (`branch/desk-*`, `StageAgentScope`, Bloomery ADR-0002), enforces fail-closed per-session MCP tool scopes (`PermissionPolicy::OfferedToolsOnly`, `SessionDriver::Acp`, ADR-0070), verifies guest builds offscreen (`UiSandbox`, Bloomery ADR-0004), renders texture-resident inline images and modal overlays (`widgets::Picture`, `Arrange::Popup`, ADR-0056), and gates merges through the Patch Queue with Sabi Cost & Attention telemetry (`QueueBridge`, Bloomery ADR-0003).

However, today's multi-agent workflow has two structural gaps:
1. **Human-pumped turns:** Peer agents in `Chat` wait for human `UserPrompted` turns and cannot execute autonomous build, evaluation, and rework loops without manual prompting between every step.
2. **Blank-canvas topology guesswork vs. rigid scripts:** Constructing a multi-agent workflow from scratch feels nebulous, while hard-coded external orchestrator scripts live outside Bloomery's journal, capability boundaries, and Desk UI—and cannot be edited live when a run uncovers a new failure mode (such as inserting a parity-conversion stage or injecting a blind specialist evaluation pass mid-flight).

Five engineering principles govern reliable autonomous multi-agent loops:
- **Verification is easier than generation:** Looping a generator against deterministic oracles and blind evaluators turns difficult one-shot generation into bounded hill-climbing.
- **Decorrelated evaluation prevents confirmation bias:** A fresh context blocked from reading the author's code or rationale cannot rationalize away visible defects.
- **Independent parallel evaluators reduce variance:** Running orthogonal diagnostic checklists without exposing panelists' responses to one another filters single-run noise.
- **Non-blocking watchers avoid review-queue spam:** Continuous read-only code hygiene belongs in a deduplicated suggestion table that promotes to actionable work only on explicit user choice.
- **Project isolation remains strict:** Swarms mutate only their own isolated project (`project/<id>`, Bloomery ADR-0001); cross-project coordination flows through typed, read-only artifact handoffs rather than shared write trees.

## Decision

### 1. New Dedicated Crate: `aethereal-bloomery-swarm`

Following Bloomery's crate boundary pattern (`aethereal-acp`, `aethereal-bloomery-bundle`, `aethereal-bloomery-acp`), swarm orchestration lives in its own dedicated crate **`crates/aethereal-bloomery-swarm`**:

- **Default target (sans-I/O, `wasm32-unknown-unknown`-clean, zero UI/chassis dependencies):**
  - Owns all `Plain` wire types (`Str` / `BoundedStr` per ADR-0062, single-layout kinds per ADR-0006), `SwarmGraph` DAG model, safe live-mutation operations (`SwarmGraphMutated`), `CritiqueCard` definitions, quorum/routing logic, advisor deduplication, starter blueprint constructors (`Foundry`, `Atelier`, `Crystallize`, `Council`), and a pure deterministic state machine (`advance(&SwarmState, SwarmEvent) -> Vec<SwarmEffect>`).
  - Compiled directly into `wasm32` **Desk UI** (for rendering and live-editing the Center Topology Map) and native hosts with zero duplicated vocabulary.
  - Exhaustively unit-testable in milliseconds without spawning ACP processes or external models.
- **Host runtime (`aethereal-chassis-bloomery::runtime::swarm::SwarmDirector`):**
  - Mirrors `QueueBridge` inside `aethereal-chassis-bloomery::runtime` so `aethereal-bloomery-swarm` stays zero-chassis and acyclic with `aethereal-bloomery-programs` and `aethereal-bloomery-views`.
  - Folds all 14 `bloomery.swarm.*` journal events via `aethereal_bloomery_swarm::advance`, registers and serves the six role-fenced Swarm MCP tools on `Tools`, enforces `PermissionPolicy::OfferedToolsOnly` + `offered_tools(fence)` when spawning `AcpSessions`, and exposes typed control requests for Desk UI and headless runners.

### 2. Composable Multi-Stage `SwarmGraph` (6 Node Kinds + 4 Starter Blueprints)

Every swarm is a typed, multi-stage directed graph (`SwarmGraph`) composed from six node kinds:

| Node Kind | Role in the Graph | Mutates Project? |
| :--- | :--- | :--- |
| **`Oracle`** | Locked ground truth (tests, parity thresholds, Canon Pack, reference renders, triangle or frame-millis budgets) wired into any stage or gate | No (pinned input) |
| **`Worker`** | Active agent(s) owning a stage/lane on isolated branches (`branch/swarm-<run>-<node>`) | Yes (own branch only) |
| **`ExpertGate`** | Blocking gate or injected specialist panel emitting `Pass`, `Rework`, `Analysis`, or `TasteFork` | No (host-fenced) |
| **`Watcher`** | Asynchronous read-only background reviewer watching `HEAD` or a stage boundary, populating the Suggestion Table | No (strictly read-only) |
| **`OwnerGate`** | Human checkpoint for `TasteFork` decisions, stage sign-off, or Patch Queue merge | Human decision |
| **`Board`** | Shared durable communication bus and task ledger spanning the graph | Journal log |

```mermaid
flowchart LR
    subgraph S1["Stage 1: Authoring"]
        O1["Oracle (Canon & Budgets)"] --> W1["Worker A"]
        O1 --> W2["Worker B"]
    end
    subgraph G1["Injected ExpertGate"]
        E1["3 Blind Visual Evaluators"]
    end
    subgraph S2["Stage 2: Crystallize"]
        O2["Oracle (Locked Reference)"] --> W3["Converter Worker"]
        W3 --> E2["Parity Gate"]
    end
    W1 --> E1
    W2 --> E1
    E1 -->|REWORK| W1
    E1 -->|REWORK| W2
    E1 -->|ANALYSIS / PASS| W3
    E2 -->|REWORK| W3
    E2 -->|TASTE_FORK| OG["OwnerGate (Review)"]
    E2 -->|PASS| PQ["Patch Queue -> HEAD"]
    PQ -.->|Read-Only Watch| WA["Watcher (Advisor Table)"]
    WA -.->|Promote| W3
```

To eliminate blank-canvas guesswork, `aethereal-bloomery-swarm` ships **four starter blueprints** (and allows saving any customized graph as a reusable project blueprint):

| Blueprint | Domain Fit | Default Stages & Nodes | Default Watchers |
| :--- | :--- | :--- | :--- |
| **`Foundry`** | Engine crates, tools, Bloomery screens | `Architect` (ADR/seams) -> `1..N Domain Workers` -> `Adversarial Code Gate` -> `Patch Queue` | Code Advisor (`Perf` / `Boilerplate` / `Simplify`) |
| **`Atelier`** | Characters, creatures, props, shaders, UI lookdev | `1..3 Parallel Lookdev Workers` -> `3-Expert Blind Visual Gate` -> `OwnerGate` | Budget & style-invariant watcher |
| **`Crystallize`** | Porting & optimizing locked prototypes | `Converter Worker` -> `Parity Builder` -> `Visual & Metric Parity Gate` -> `Patch Queue` | Code Advisor on target crate |
| **`Council`** | Read-only audits, ADR prep, codebase triage | `2..3 Orthogonal Read-Only Lenses` -> `Synthesizer` (no write stages) | *(Ranked output table is the deliverable)* |

### 3. Safe Dynamic Live Topology Editing (`SwarmGraphMutated`)

Graphs remain editable after launch so users can adjust topology, inject an `ExpertGate`, attach a new `Oracle`, or insert a downstream stage mid-flight on the Center Canvas while preserving full board and transcript history:

1. **Journal-versioned graph mutations:** Every structural edit appends a `SwarmGraphMutated { run_id, graph_version, ops }` event (`AddNode`, `RemoveNode`, `ConnectEdge`, `DisconnectEdge`, `AttachOracle`, `UpdateNodeConfig`, `InsertGateOnEdge`), keeping journal replay deterministic.
2. **Safe-point application rules:**
   - **Immediate (non-destructive):** Adding a `Watcher`, attaching a new `Oracle`, appending a downstream stage, injecting an `ExpertGate` on an upcoming edge, or changing a queued node's model/effort takes effect immediately—when the active worker finishes its turn, the baton routes into the updated graph.
   - **Turn-boundary (in-flight write safety):** Rewiring or removing a *currently running* `Worker` queues cleanly for turn completion, or applies immediately when the user chooses **Interrupt & Apply** (issuing `session/cancel` to that single node first).
3. **Hard stability bounds:** Every graph carries explicit `max_concurrent_sessions`, `max_rework_rounds` per loop edge, `max_turns`, and `turn_timeout_millis`; hitting any bound transitions cleanly to `Paused`.

### 4. Six-Part `CritiqueCard` Anatomy (Evaluation Engineering)

Every `ExpertGate` and `Watcher` node is configured by a typed, reusable **`CritiqueCard`** rather than an unstructured system prompt:

1. **Diagnostic Checklist & Calibration Anchor:** Narrow, orthogonal craft checks (e.g., silhouette negative space, gaze convergence, cast shadow anchoring, `wasm32` determinism, complexity bounds) paired with explicit grade/pass calibration instead of persona backstory fluff.
2. **Host-Enforced Information Fence (`PermissionPolicy::OfferedToolsOnly`, ADR-0070):**
   - `VisualGate` nodes receive **only** `read_artifact_image` / `capture_ui_sandbox` + `swarm_submit_verdict`—physically blocked from reading source code, git commits, or builder prose.
   - Parallel panelists inside a multi-expert `ExpertGate` are blinded to each other's responses until all finish.
   - `CodeGate` nodes receive read-only `SourceTools`, `BuildTools`, and `UiSandbox` so they independently reproduce tests and renders rather than trusting self-reported claims.
   - `Watcher` nodes receive strictly read-only inspection tools + `swarm_propose_suggestion`—physically unable to mutate branches or touch `Queue`.
3. **Bound Evidence & Oracle Inputs:** Explicit input list—current artifact/diff, **previous round's artifact** (for regression detection), locked reference sheets or Canon excerpts, and numeric bounds (`max_triangles`, `max_outline_pixels`, `frame_budget_millis`).
4. **Typed Verdict Contract:** Machine-routable output payload:
   - `verdict`: `Pass` | `Rework` | `Analysis` *(injected specialist diagnosis routed into the next stage)* | `TasteFork`
   - `must_fix`: hard-capped list (default `<= 5` items), each requiring `location`, `observable_defect`, and `concrete_fix_target`.
   - `do_not_regress`: explicit lock list of verified traits the next round must preserve.
5. **Deterministic Quorum / Aggregation Rule:** Pure function in `aethereal-bloomery-swarm` combining panel verdicts—for example, unanimous `Pass` advances the stage; any `Rework` routes back with deduplicated `must_fix` items prioritized by overlap (`>= 2` panelists); irreconcilable subjective splits raise a `TasteFork` to `OwnerGate`.
6. **Round Memory Mode:** `BlindFresh` (zero prior bias on Round 1) or `ChecklistDelta` (Round 2+ receives only Round N-1's artifact plus its prior `must_fix` and `do_not_regress` checklist).

`aethereal-bloomery-swarm` ships a starter **Critique Library** (Portrait Autopsy Panel, Creature/Prop Silhouette Panel, Painterly Medium Panel, Adversarial Build & Parity Reviewer, Pixel-Parity Gate, and Perf / Boilerplate / Simplify Watchers) that users can drop onto any edge via `+` and customize per project.

### 5. Project Isolation & Federated Cross-Project Artifact Requests

A project declares its default graph/overrides in `swarm.toml` beside `bloom.toml`:

```toml
blueprint = "atelier"            # foundry | atelier | crystallize | council | custom
target    = "assets/character-a"
oracle    = [
  "canon/character-a.md",
  "refs/cast_reference_sheet.png",
  "max_triangles = 260000",
  "frame_budget_millis = 1.0",
]
pause_on  = "taste_fork"         # never | taste_fork | every_round

[limits]
max_concurrent_sessions = 3
max_rework_rounds = 4
turn_timeout_millis = 1800000
watcher_cooldown_millis = 900000
```

**Isolation & cross-project coordination:**
- Every swarm run is bound strictly to one `StageAgentScope` (`project/<id>` or `Void`); its `Worker`s may only commit to branches inside that project and merge through that project's Patch Queue.
- Upstream inputs from other projects (Canon Packs, locked sculpt bundles, environment kits) are mounted solely as **read-only BLAKE3-pinned artifacts**.
- **Federated Artifact Requests:** When a multi-project goal spans boundaries (e.g., a World project needing a new prop from a Kit project and a sound bank from an Audio project), the requesting swarm never edits another project's tree. Instead, it emits a typed `ArtifactRequest` (spec + oracle constraints) into the target project's inbox and parks a dependency edge on the returned BLAKE3 digest. The target project fulfills it through its own isolated swarm and Patch Queue.

### 6. Autonomous ACP Execution & Remote Worker Parity

`SwarmDirector` (`aethereal-bloomery-swarm::host`) reuses `aethereal-acp` and `aethereal-bloomery-acp` without introducing a second agent runtime:
- **Durable journal events:** `SwarmRunStarted`, `SwarmGraphMutated`, `SwarmNodeTransitioned`, `SwarmBoardPosted`, `SwarmVerdictRecorded`, `SwarmSuggestionProposed`, `SwarmSuggestionResolved`, `SwarmTasteForkRaised`, `SwarmTasteForkAnswered`, `SwarmArtifactRequested`, `SwarmRunPaused`, `SwarmRunResumed`, `SwarmRunCompleted`.
- **Event-driven pumping:** On `TurnCompleted`, `BuildCompleted`, `BuildDeployed`, or `SwarmGraphMutated`, `SwarmDirector` feeds the event into the pure state machine and executes returned `SwarmEffect`s (`SpawnAcpSlot`, `PromptSlot`, `CancelSlot`, `HibernateSlot`, `EnqueuePatch`, `NotifyOwner`, `EmitArtifactRequest`).
- **Deduplicated `Watcher` waves:** Watchers trigger on canonical head moves past `watcher_cooldown_millis` and deduplicate suggestions by `(category, dedupe_key)` so long-running projects maintain a tight, actionable table.
- **Local & remote ACP parity:** Because `aethereal-acp` is sans-I/O over JSON-RPC 2.0 (ADR-0070), any node's `SlotTransport` can target either a local stdio profile or a remote Streamable HTTP/WebSocket ACP worker pool with identical graph, journal, and UI behavior.

### 7. Desk Workbench Integration: Center Topology Map & Dedicated `Swarm` Tab

Synchronous single-agent **`Chat`** (human-directed pair-programming) and asynchronous **`Swarm`** (graph-directed pipelines) remain cleanly separate while preserving Bloomery ADR-0002's continuous 32px header horizon and strict 2-row chrome budget:

- **Header tabs:**
  - **Center Stage:** `Stage` (or `Canvas` on `Void`) plus instanced `Swarm` and `Review` tabs when open.
  - **Right Project Panel (`DrawerTab`):** `Chat | Swarm | Queue | Files | Export`. `Chat` stays strictly single-agent; `Swarm` acts as the contextual inspector for the active graph. The user can flip Center Stage back to `Stage` (or `Canvas`) at any time while the swarm keeps running.
- **Right Panel `Swarm` Tab (Strict 2-Row Chrome Budget — Matching `Chat`):**
  - **Row 1 (32px global header):** `Chat | Swarm | Queue | Files | Export`.
  - **Row 2 (Swarm Tab Strip — exact parity with `Chat`'s agent strip):** `[● Parity Port] [◌ Code Watch] [+]  Archived (0)`. Clicking a tab switches *both* the Center Topology Map and Right Inspector to that swarm; clicking `+` opens a lazy `DraftSwarmTab` (zero ACP sessions allocated until **Launch**). No third or fourth stacked bar is added above content.
  - **Selection-driven body (follows clicked Stage or Node on Center Map):**
    - *No node selected (default):* One natural scrollable feed — compact collapsible **Stage Outcome** cards at the top (produced branch/commit, Oracle scorecard deltas, `Files` branch link, and inline `Picture` thumbnails) flowing straight into the chronological **Board** stream below, where visual handoffs and critic verdicts also embed inline `Picture` thumbnails (automatically GPU-texture-resident only while visible via `aethereal-ui`'s `screen/pictures` and viewport residency, ADR-0056).
    - **Modal Image Lightbox (`aethereal-ui` `Popup` + `Picture`):** Clicking any thumbnail in the Swarm timeline, Stage card, or `Chat` dims the window behind a top-layer modal scrim (`Arrange::Popup`, `Inert` background, `Escape` / click-outside to close, ADR-0056) and opens a shared zoom-and-pan `Lightbox` widget (wheel zoom, drag pan, `1:1` / `Fit` toggle, and `Left`/`Right` stepping across rounds `R1 -> R2 -> R3`).
    - *Click a Stage header, `Worker`, `ExpertGate`, `Watcher`, or `Oracle` on the Center Map:* Switches the body to that item's focused view with a single inline `<- Board` crumb—showing the **Stage Receipt**, live **ACP Transcript Peek** + `CritiqueCard` / MCP fence + `<Provider> <Model> <Effort>` switcher, deduplicated **Advisor Suggestion Table** (`All | Perf | Boilerplate | Simplify | Dismissed (0)` with borderless `Promote` / `Dismiss`), or locked **Oracle** specs.
  - **Bottom Steering Composer:** Posts a high-priority `Owner` directive to the Board (or steers the selected node directly).
- **Existing `Files` Tab Reuse (Branch & Diff Switcher — No Duplicate Code Viewer):**
  - The existing **`Files`** tab gains a quiet branch/ref picker (`engine/main`, `branch/swarm-*`, `branch/desk-*`) plus a `Diff vs. main` toggle in its sub-header. Clicking `Inspect Branch in Files` from any Stage card or Worker node jumps straight to `Files` pinned to that isolated branch without mutating the active workspace.
- **Center Stage `Swarm` Canvas (Pure Spatial Topology Map + Run Controls):**
  - Holds the active swarm's compact overlay control pill (`Foundry · v1 · Turn 14 · Rework 1/4` + borderless `Pause` / `Stop`, using `HibernateSession` on pause and `session/cancel` on stop, keeping run controls out of the narrow right column).
  - Renders the selected swarm tab's interactive multi-stage graph (`Oracle -> Workers -> ExpertGates -> Queue` + `Watchers` + Federated Artifact Requests), with clickable **Stage containers** showing compact outcome badges, active glowing baton edges, node states (`compiling`, `judging`, `hibernated`), and inline thumbnails on visual nodes.
  - Hovering any edge reveals `+` to **inject an `ExpertGate` from the Critique Library**, insert a new stage, or add an `OwnerGate` live (`SwarmGraphMutated`).
  - When a lazy `DraftSwarmTab` is selected, Center Stage renders an interactive live preview of the chosen blueprint graph that updates as the user configures presets or Oracles before clicking **Launch**.
- **Outputs Gallery (`Lightbox`) and Domain Review Cards (`Review`):**
  - Visual outputs emitted across stages (turnarounds, multi-mood strips, pixel-diff heatmaps, `UiSandbox` captures) open in the unified modal `Lightbox` and Center `Review` surface with Stage and Round scrubbing (`R1 | R2 | R3`) and attached blind-critic verdicts.
  - Clicking a waiting `TasteFork` or `Queue` item opens Center `Review` with either unified diff + Sabi Cost/Attention + `Preview Live` (`Foundry`), or side-by-side contact sheets + pixel-diff / triangle / frame-millis deltas + blind panel verdicts (`Atelier` / `Crystallize`).
- **Left `Projects` Sidebar Heartbeat:** Quiet pulsing indicator when an isolated project has an active swarm, plus a compact badge for waiting `TasteFork`s, `Queue` merges, or inbound `ArtifactRequest`s—zero workspace mixing.

## Consequences

- **Clean crate boundary:** `aethereal-bloomery-swarm` keeps all graph, critique, quorum, and state-machine logic sans-I/O, dual-target (`wasm32-unknown-unknown` + native), and reusable by both Bloomery Desk and headless remote runners.
- **No false choice between rigid and nebulous:** Starter blueprints make spawning predictable while live `SwarmGraph` editing and edge-injectable `CritiqueCard`s handle mid-flight course corrections without losing history.
- **Host-enforced evaluation hygiene:** Blindness, read-only watching, and independent parallelism are enforced by `PermissionPolicy::OfferedToolsOnly` and pure quorum functions rather than prompt honor systems.
- **Shared UI primitives:** Adding `Lightbox` in `aethereal-ui` and a branch switcher in `Files` benefits `Chat`, `Swarm`, and `Review` together without duplicating viewers.
- **Trade-off — graph UI investment:** Rendering and live-editing a spatial DAG inside `aethereal-ui` takes more upfront care than a flat list, so Phase 1 ships the pure crate + `SwarmDirector` + text Board/Advisor before interactive canvas editing in Phase 2.
- **Deferred security hardening (WASM guest ACP isolation):** Raw `Acp` and `AcpSessions` roots remain host-owned (`CapabilityTier::Elevated` in `aethereal-bloomery-bundle::inspect`); future hardening should enforce runtime `CapabilityTier::Standard` root allowlists on `UiSandbox` and standard user `.wasm` guests, routing any intentional guest-triggered orchestration through a project-scoped, budget-capped `SwarmBus` instead.

## Alternatives considered

- **Placing swarm state inside `aethereal-chassis-bloomery` and `aethereal-bloomery-views`:** Rejected because it duplicates types between `wasm32` Desk and native host, bloats the chassis, and blocks headless runner reuse without desktop dependencies.
- **Static, uneditable preset pipelines:** Rejected because real runs routinely need mid-flight stage insertion or specialist `ExpertGate` injection without discarding board and transcript history.
- **Nesting swarms inside `Chat` or stacking multiple sub-tab bars in the right drawer:** Rejected because synchronous pair-programming and asynchronous multi-stage graphs are distinct interaction models, and stacked chrome bars starve vertical reading space.
- **Global cross-project write swarms:** Rejected because mutating multiple project trees simultaneously breaks Bloomery ADR-0001 isolation and atomic rollback; Federated Artifact Requests solve multi-project delivery safely.

## Phased implementation roadmap

1. **Phase 1 *(Complete)* — `crates/aethereal-bloomery-swarm` Sans-I/O Core & `SwarmDirector` (`Foundry` + `Council`):**
   - Create `crates/aethereal-bloomery-swarm` with `SwarmGraph`, `CritiqueCard`, `SwarmGraphMutated`, starter blueprints, quorum aggregation, advisor deduplication, and exhaustive deterministic state-machine tests (`wasm32-unknown-unknown` + native).
   - Implement `aethereal-chassis-bloomery::runtime::swarm::SwarmDirector` wired to `AcpSessions` and `PermissionPolicy::OfferedToolsOnly` role-fenced MCP toolsets.
2. **Phase 2 *(Complete — Phase 2A `#1161` + Phase 2B)* — Desk Center Topology Map, Right `Swarm` Tab, `Lightbox` & `Files` Branch Switcher:**
   - **Phase 2A *(Complete, `#1161`)*:** Add unified modal `Lightbox` (dimmed `Arrange::Popup` scrim + zoom/pan/round-scrub `Picture`) in `aethereal-ui` / `aethereal-lattice`.
   - **Phase 2B *(Complete)*:** Add `StageBus` Swarm bridge (`StageSwarmSnapshot`, `StageSwarmAction`, `SwarmDirector` live sync), `Stage` + instanced `Swarm` center tabs and `Chat | Swarm | Queue | Files | Export` right-panel tabs in `aethereal-bloomery-desk`, 2-row Swarm tab strip (`+` lazy `DraftSwarmTab` + persistent `Archived (0)`), interactive Topology Map with `+` edge `ExpertGate` injection, inline Stage Outcome & Board `Picture` thumbnails opening the unified `Lightbox`, read-only `Files` branch + `Diff vs. main` switcher (`SourceTools::diff_branch`), and quiet Projects sidebar active-swarm badges.
3. **Phase 3 *(Complete)* — Visual Gatekeeping (`Atelier` + `Crystallize`):**
   - Wire host-fenced `read_artifact_image` (`ReadArtifactImageProgram`, strict PNG/JPEG/WebP validation by `Digest` only) and `capture_ui_sandbox` captures for `VisualOnly` / parity `VisualGate` nodes with `BlindFresh` (R1) vs. `ChecklistDelta` (R2+) prompt evidence binding, inline GPU-viewport-resident node thumbnails on the Center Topology Map opening the unified `#1161` `Lightbox` across rounds (`R1 -> R2 -> R3`), and side-by-side Visual Review Cards in Desk's Center `Review` surface reusing `#1163` `DomainReviewCard`.
4. **Phase 4 *(Complete)* — Cross-Project Pinned Mounts, Federated Requests & Remote ACP Parity:**
   - Compose read-only BLAKE3-pinned cross-project mounts (`PinnedMount` on `SwarmGraph` and `[[mounts]]` in `swarm.toml`) directly onto `#1162`'s first-class `Node::Link(BranchLink { follow: false })` with `ReadOnlyLink` write-fencing intact.
   - Add `swarm_request_artifact` (`SwarmRequestArtifactProgram`, `ScopedWorker` fence only), cross-project durable inbox routing (`runtime/swarm/federation.rs`), automatic and explicit fulfillment/decline actions (`LaunchFulfillmentSwarm`, `FulfillArtifactRequest`, `DeclineArtifactRequest`), quiet Left Projects Sidebar badges, and compact `Artifact Requests` cards inside Desk's Right `Swarm` Tab.
   - Add remote Streamable HTTP/SSE/NDJSON ACP transport parity (`aethereal_acp::remote` + `BindSessionRemote` in `aethereal-bloomery-acp`) reusing the shared sans-I/O `AcpMachine` with TLS-only `SecretAuth` bearer names, deterministic `LoopbackRemoteAcp` server, Desk Node Inspector remote badge, and standalone headless runner binary `bloomery-swarm`.

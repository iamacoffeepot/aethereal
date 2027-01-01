# Bloomery ADR-0002: Sandboxed Environments, Deterministic Verification & Playtest Viewports

- **Status:** Accepted
- **Date:** 2027-01-01
- **Depends on:** ADR-0001, ADR-0011, ADR-0015, ADR-0020, ADR-0032, ADR-0054, ADR-0056, ADR-0063, ADR-0068, ADR-0072, ADR-0075, ADR-0077, Bloomery ADR-0001

## 1. Context

Bloomery Studio builds, verifies, and previews candidate guest `.wasm` modules — UI screens (`Desk`, `Stage`, `VoidBackdrop`), autonomous daemons (`BakerDaemon`, `TreeLoader`), reactors, and interactive game worlds — before anything is promoted onto durable branches or the live workbench.

Testing and previewing inside the live Studio `Engine` cannot isolate `Files`, `Journal`, `Daemons`, fast-forward deterministic stepping, or runaway faults from the active 60 Hz desktop session. Conversely, native-only test harnesses duplicate Studio wiring and cannot be invoked from WASM agents or programs.

Bloomery therefore adopts **ADR-0077 (App-Supplied Sandboxed Environments)** as its single isolation architecture across headless CI verification, agent-driven scenario and UI proofs, and live interactive playtesting.

## 2. Decision

### 2.1 Child-`Engine` Environments Supplied by Bloomery Studio

Bloomery Studio registers an `Environments` host root (`aethereal-environments`) populated with Bloomery's host-supplied capability providers. Every verification run or live playtest boots a fresh, isolated child `aethereal_substrate::Engine` sharing only immutable host resources (`Arc<dyn Guests>` compiled WASM cache, content-addressed read-only `Ref<Tree>` blobs, and shared `wgpu::Device` / `Queue`):

- **CPU Foundation Providers (Phase A):**
  - **`Files` (`OverlayMount` + `BloomeryTreeOverlay`):** Mounts either an empty RAM filesystem, seeded files, or a content-addressed `Ref<Tree>` read from the parent `Vault` (read-only or copy-on-write RAM overlay with optional `OverlayPersistence::ReturnDiff`).
  - **`Journal` (`BloomeryJournalOverlay` over `OverlayVault`):** Runs a real `Journal` root backed by `OverlayVault::empty()` (fast unit/actor default) or `OverlayVault::snapshot(parent, watermark)` (preserving parent `Seq` `0..=watermark`, ignoring parent writes past `watermark`, and landing child writes in RAM at `watermark + 1, ...` without ever touching `journal.sqlite` or `journal.lock`).
  - **`Library` and `Daemons`:** Run unmodified inside the child `Engine` over the shared compiled guest runtime, publishing candidate modules cleanly without affecting live Studio heads.
  - **`TestControl`:** Built-in child root spawning the guest scenario `#[actor(parent = TestControl)]` by `KindName` and collecting typed `ReportPass`, `ReportFail`, and `RecordEvidence` verdicts.
- **Offscreen GPU Verification Providers (Phase B):**
  - **`Render` (`Offscreen`):** Shares the host `wgpu::Device` and `Queue` behind a 1-slot GPU semaphore so VRAM stays flat and offscreen captures never hitch the 60 Hz Studio compositor.
  - **Deterministic commands:** Supports layout inspection (`Inspect` returning `InspectNode` trees and automated `AuditReport` findings for `Overflow`, `ClippedText`, `ZeroSize`, and `OverlappingHitTargets`), GPU frame capture (`Capture` -> PNG / pixels), synthetic input driving (`Drive`), and breakpoint resizing (`Resize`).
- **Interactive Playtest Viewports (Phase C):**
  - **`ScreenViewport` via `ViewportTexture`:** Renders a `Realtime` child `Engine` directly into a shared `ViewportTexture` mounted inside a Studio `Screen` or full-window host `ViewportShell` (`Cmd+0` / `← Back to Production` always remains native host Rust so a trapped candidate guest can never lock out the workbench).
  - **Focus and input routing:** Clicking the playtest viewport captures pointer and keyboard input; pressing `Escape` (or the Studio release chord) returns focus to Studio, and focus loss releases all held keys cleanly.
  - **Transport controls & diff commit:** Supports `Pause`, single `Step`, `Reset`, and optional `OverlayPersistence::ReturnDiff` so edits made inside an interactive environment can be reviewed and committed onto a branch through the single durable `Journal`.

### 2.2 Single-Threaded Child Stepping & Fair Scheduling

- Each child `Engine` steps single-threaded on one host worker thread (ADR-0072 blocking child actor under `Environments`), running in-memory jobs and child blocking actors synchronously (`SteppedJobs` + `InlineBlocking`) so `ClockMode::Stepped` advances timers deterministically without spawning nested worker pools or deadlocking `BlockingCrew`.
- `Environments` enforces per-caller round-robin fair scheduling (`FairScheduler`) with bounded CPU concurrency permits (default `2`) and three orthogonal runaway protections: wall-clock timeout (`timeout_millis`), step budget (`StepBudget`), and immediate quiescence/stall detection (`Stalled`).

### 2.3 Shared Root-Wiring Blueprint & Proof Ledger Integration

- `aethereal-chassis-bloomery` factors shared core root-configuration helpers so live Studio startup and `Environments` capability providers stay aligned without wiring drift.
- Verification verdicts feed directly into Bloomery's proof ledger (`ProofRecorded`) with fail-closed semantics: `MissingCapabilityPolicy::Fail` and `MissingCapabilityPolicy::Skip` both leave required proofs unsatisfied.

## 3. Consequences

- One child-`Engine` primitive (`aethereal-environments`) serves CPU actor/daemon/journal scenarios, headless CI visual and layout verification, agent self-testing, and live interactive playtesting through `ViewportTexture`.
- Live Studio (`Production`) pays zero extra GPU or storage overhead when idle and remains completely insulated from candidate `.wasm` traps, runaway loops, daemon crash-loops, or RAM-only `Files` / `Journal` mutations.
- Guest scenario and UI actors address standard singleton root paths (`Files`, `Library`, `Daemons`, `Journal`, `TestControl`) with zero bespoke sandbox mirrors or multi-tenant path hacks.

## 4. Alternatives Considered

- **Driving the live desktop window with OS-level input automation:** Rejected because it hijacks user focus, fails in headless CI, and cannot safely run unpromoted `.wasm` modules.
- **Sharing one `Engine` across live Studio and candidate previews:** Rejected because a shared `Engine` cannot isolate `Files`, `Journal`, `Daemons`, deterministic stepped clocks, or runaway guest loops without duplicating `Engine` inside `Engine`.
- **Hot-swapping unverified guest builds directly onto live Studio:** Rejected because a layout panic, trap, or input bug in candidate code can lock the user out of the workbench needed to recover.

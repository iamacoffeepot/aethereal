# Bloomery ADR-0003: Patch Queue & Sabi Steering Review Loop

- **Status:** Accepted
- **Scope:** Bloomery (`aethereal-chassis-bloomery::runtime::queue`, `aethereal-bloomery-stage`, `aethereal-bloomery-desk`, `aethereal-bloomery-programs`)

## Context

When agents edit Bloomery itself or user projects, publishing unreviewed builds straight onto `engine/main` or mutating live actors without human sign-off risks breaking the running studio or landing regressions that are hard to trace. At the same time, reviewing raw diffs alone misses whether compiled guest code meets performance bounds, exhibits static quality/attention issues, or actually looks, sounds, and performs right across visual, audio, and multi-panel critique domains.

Bloomery needs a structured review loop that:
- Routes every branch change through one consistent Patch Queue (`Ready to Review`) before merging into `engine/main` or promoting live.
- Attaches deterministic compiler-emitted Sabi Cost ledgers and Sabi Attention diagnostics directly to each build and patch review.
- Attaches typed Domain Review Cards—side-by-side visual contact sheets, quantitative before/after metrics with budget bounds, adversarial `CritiqueCard` verdicts from `SwarmDirector`, and optional A/B audio comparisons—without bloating live `StageBus` snapshots.
- Lets the user inspect visual/audio/metric evidence and the unified diff, preview the compiled `.wasm` live in isolation, and merge, request changes, or discard in one click.

## Decision

1. **Branch-isolated patch queuing (`QueueBridge` & `enqueue_patch`):**
   - Agents edit exclusively on isolated journal branches (`branch/desk-*`, never mutating `engine/main`, `engine/deployed`, or `engine/upstream` directly; ADR-0068).
   - Once a branch compiles cleanly via Sabi (`request_build`, ADR-0071), `SubmitPatchProgram` calls the `enqueue_patch` engine tool served by `QueueBridge` (`crates/aethereal-chassis-bloomery/src/runtime/queue/`).
   - `QueueBridge` computes the real unified diff and three-way merge cleanliness against `engine/main`, pairs the patch with its completed build IDs and compiled `.wasm` artifact references, and publishes it to `StageBus` for the `Ready to Review` list in Desk's `Queue` tab.

2. **Sabi Cost & Sabi Attention steering loop (`check_steering_cadence`, `evaluate_build_steering`):**
   - Sabi builds emit structured sidecar artifacts in the journal alongside the linked `.wasm`: a `.cost.ledger` (function complexity tiers, bounds, and certificates) and Sabi Attention findings (role, resolution, location, score, and markdown summary).
   - `QueueBridge` reads those build artifacts (`BuildSabiArtifacts`, `SabiEvaluator`) and serves two steering tools to agents:
     - `check_steering_cadence`: reports the active steering cadence (`per-edit`, `per-compile`, or `pre-pr`).
     - `evaluate_build_steering`: evaluates Sabi Cost and Attention outputs for a completed build and returns a concise steering card without queuing a patch, allowing agents to self-correct before asking for human review.
   - When a patch enters `Ready to Review`, Desk's center Review surface renders dedicated **Sabi Cost** (`review_cost_panel`) and **Sabi Attention** (`review_attention_panel`) cards beside the unified diff, recording user verdicts (`AttentionVerdictRecorded`) into the journal.

3. **Domain Review Cards (`DomainReviewCard`, `attach_review_card`, and `SwarmDirector` critique integration):**
   - `aethereal-bloomery-stage` defines the typed, `Plain` + `Evolve` `DomainReviewCard` (`bloomery.review.domain_card`) vocabulary attachable to any queued patch or branch:
     - `domain: ReviewDomain` (`Visual`, `Audio`, `Performance`, `General`) with `title` and concise `summary`.
     - `comparisons: Vec<VisualComparison>`: Before/After or standalone visual contact sheets (for example 5-view character turntables or shader parity frames) referencing content-addressed `Journal` PNG/JPEG `Ref<Blob>`s plus `diff_note` and pixel dimensions.
     - `metrics: Vec<ReviewMetric>`: Before/after or standalone quantitative metrics with `higher_is_better` and optional `budget_limit`, deterministically classified into `Pass`, `Neutral`, `Warn`, or `Regressed`.
     - `critiques: Vec<ReviewCritique>`: Constructible directly via `From<&CritiqueCard>`, `from_panel_verdict`, and `from_verdict` from `aethereal-bloomery-swarm` so adversarial picture-only and code critics flow natively into Review with reviewer role, verdict (`Approve`, `NeedsWork`, `Block`), score, and findings.
     - `audio_ab: Option<AudioComparison>`: Optional A/B audio comparison referencing content-addressed `Journal` `Ref<Blob>` clips with `duration_millis` and format label.
   - `QueueBridge` serves the `attach_review_card` engine tool, which validates incoming payloads, stages any raw PNG/JPEG or audio bytes as content-addressed `Journal` `Blob`s, appends a durable `DomainReviewAttached` journal event, and updates `StageBus`. `QueueBridge` also folds `SwarmRunStarted`, `SwarmGraphMutated`, `SwarmNodeTransitioned`, and `SwarmVerdictRecorded` journal entries so `SwarmDirector` `ExpertGate` verdicts automatically attach a Swarm Critique card to the matching branch's queued patch and survive journal replay/restart.
   - `StageBus` snapshots carry only lean `Ref<Blob>` digests and card metadata—never raw megabyte image buffers. Desk issues `Journal::ReadArtifact` and decodes `Pixels` on demand strictly for the **currently selected patch** open in Review.
   - Desk's Review surface renders `DomainReviewCard`s at the top of `ReviewStage` with a `SegmentedControl` (`Review` | `Diff`), side-by-side Before/After frames opening full-resolution `Lightbox` zoom (`Esc` to close), scannable metric delta pills, collapsible `Disclosure` critic rows, and a restrained `Play A (Before)` / `Play B (After)` / `Stop` audio A/B strip routed through `StageBusCommand::ReviewAudioPreview`.

4. **Review actions & isolated live preview (`StageQueueAction`):**
   - From the `Queue` tab or center Review view, the user can:
     - **Inspect Domain Review Cards, Diff & Sabi Audit:** Evaluate visual frames, quantitative deltas, critic verdicts, and audio A/B clips first, alongside syntax-highlighted unified diffs, merge-cleanliness indicators, Sabi Cost ledgers, and Sabi Attention findings.
     - **Preview Live:** Opens the patch's unpromoted compiled `.wasm` via `open_build_ui_sandbox` (Bloomery ADR-0004) or isolated preview pin without mutating `engine/main` or `Library` heads, with a `Back to Diff` bar (`review_preview_bar`).
     - **Approve & Merge / Promote:** Merges the patch branch into `engine/main` (`merge_branch`) and deploys its builds atomically (`publish_build`, Bloomery ADR-0005), moving live actors onto the new code (ADR-0054).
     - **Discard / Request Changes:** Drops the queued patch or returns feedback to the originating agent branch.

## Consequences

- Every change—whether to `Void` or to a user project—follows the same auditable branch -> build -> steer -> review -> merge pipeline.
- Visual, audio, performance, and multi-panel critic evidence travels durably in the Journal with full citation integrity while keeping `StageBus` traffic lightweight.
- Agents can iterate freely on their own branches and run Sabi steering checks before interrupting the user.
- `QueueBridge` watches journal events (`BuildRequested`, `StepCompleted`, `BuildCompleted`, `BuildFailed`, `UserPrompted`, `ToolWaveDispatched`, `TurnCompleted`, `DomainReviewAttached`, `SwarmVerdictRecorded`) so active agent, build, and domain review telemetry stays live without polling.

## Alternatives considered

- **Auto-publishing every passing build directly to `engine/main`:** Rejected because a syntactically valid build can still regress layout, UX feel, or cost bounds and lock the user out of a usable studio shell.
- **Running Sabi Cost/Attention only as an external CI gate:** Rejected because surfacing compiler-verified bounds and attention findings inside the live Review surface and via `evaluate_build_steering` shortens the agent feedback loop from minutes to seconds.
- **Inlining raw PNG/WAV bytes directly in `StageHubSnapshot`:** Rejected because cloning multi-megabyte media payloads on every `StageBus` broadcast would stall UI updates and inflate actor mail budgets; staging content-addressed `Journal` `Blob`s and loading on demand for the selected patch keeps `StageBus` lean.

# Bloomery ADR-0003: Patch Queue & Sabi Steering Review Loop

- **Status:** Accepted
- **Scope:** Bloomery (`aethereal-chassis-bloomery::runtime::queue`, `aethereal-bloomery-stage`, `aethereal-bloomery-desk`, `aethereal-bloomery-programs`)

## Context

When agents edit Bloomery itself or user projects, publishing unreviewed builds straight onto `engine/main` or mutating live actors without human sign-off risks breaking the running studio or landing regressions that are hard to trace. At the same time, reviewing raw diffs alone misses whether compiled guest code meets performance bounds or exhibits static quality/attention issues.

Bloomery needs a structured review loop that:
- Routes every branch change through one consistent Patch Queue (`Ready to Review`) before merging into `engine/main` or promoting live.
- Attaches deterministic compiler-emitted Sabi Cost ledgers and Sabi Attention diagnostics directly to each build and patch review.
- Lets the user inspect the unified diff, preview the compiled `.wasm` live in isolation, and merge, request changes, or discard in one click.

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

3. **Review actions & isolated live preview (`StageQueueAction`):**
   - From the `Queue` tab or center Review view, the user can:
     - **Inspect Diff & Sabi Audit:** View syntax-highlighted unified diffs, merge-cleanliness indicators, Sabi Cost ledgers, and Sabi Attention findings.
     - **Preview Live:** Opens the patch's unpromoted compiled `.wasm` via `open_build_ui_sandbox` (Bloomery ADR-0004) or isolated preview pin without mutating `engine/main` or `Library` heads, with a `Back to Diff` bar (`review_preview_bar`).
     - **Approve & Merge / Promote:** Merges the patch branch into `engine/main` (`merge_branch`) and deploys its builds atomically (`publish_build`, Bloomery ADR-0005), moving live actors onto the new code (ADR-0054).
     - **Discard / Request Changes:** Drops the queued patch or returns feedback to the originating agent branch.

## Consequences

- Every change—whether to `Void` or to a user project—follows the same auditable branch -> build -> steer -> review -> merge pipeline.
- Agents can iterate freely on their own branches and run Sabi steering checks before interrupting the user.
- `QueueBridge` watches journal events (`BuildRequested`, `StepCompleted`, `BuildCompleted`, `BuildFailed`, `UserPrompted`, `ToolWaveDispatched`, `TurnCompleted`) so active agent and build telemetry stays live without polling.

## Alternatives considered

- **Auto-publishing every passing build directly to `engine/main`:** Rejected because a syntactically valid build can still regress layout, UX feel, or cost bounds and lock the user out of a usable studio shell.
- **Running Sabi Cost/Attention only as an external CI gate:** Rejected because surfacing compiler-verified bounds and attention findings inside the live Review surface and via `evaluate_build_steering` shortens the agent feedback loop from minutes to seconds.

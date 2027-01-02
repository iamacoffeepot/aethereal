# Bloomery ADR-0006: Live `HumanActor` Mailbox (`Inbox`), Receiver-Owned Verification & Typed `Patch` Stages

- **Status:** Accepted
- **Date:** 2026-12-31
- **Scope:** Bloomery (`aethereal-bloomery-agent`, `aethereal-bloomery-agents`, `aethereal-bloomery-stage`, `aethereal-bloomery-patch`, `aethereal-chassis-bloomery::runtime::{agent, viewer}`)
- **Depends on:** ADR-0001, ADR-0006, ADR-0008, ADR-0054, ADR-0063, ADR-0068, ADR-0071, ADR-0076, Bloomery ADR-0001, Bloomery ADR-0002, Bloomery ADR-0003, Bloomery ADR-0005

## 1. Context

Previously, Bloomery separated human-facing agent outputs across bespoke subsystems: a dedicated Patch Queue (`Queue` tab + host-side `submit_patch` / `enqueue_patch` gating in `QueueBridge`), separate inline chat prompts for questions, separate build error banners, and duplicate host copies of `HumanInbox`. Meanwhile, Bloomery already has typed `Stage::Input` dispatch (Bloomery ADR-0003), actor-owned branches and `(tree_hash, crate)` Sabi builds (Bloomery ADR-0001), and replaceable `#[agent]` WASM actors addressed uniformly by `ActorPath` (ADR-0076, Bloomery ADR-0005).

Modeling the human operator as a real, live, replaceable `#[agent]` actor (`HumanActor`) at its own logical `ActorPath`—owning the single authoritative `HumanInbox` and running receiver-side verification on incoming `Patch` mail—collapses patch review, code promotions, escalations, and compile errors into one uniform actor-and-Stage mechanism without a privileged "root companion" agent role or overloaded sender-side submission plumbing.

## 2. Decision

### 2.1 `HumanActor` Is a Normal Replaceable `#[agent]` at Its Logical `ActorPath`
- **Spawned live on boot:** `HumanActor` (`crates/aethereal-bloomery-agents/src/human.rs`) is spawned on boot beneath the colony supervisor as a real replaceable WASM `#[agent]` actor (`#[actor(parent = Anywhere, replaceable)]`, ADR-0076) at its stable logical `ActorPath` (e.g., `.../human`, concrete generations `.../human:0`, `.../human:1`, rendered concisely to LLMs as `human`).
- **Identical hot-swap and rollback guarantees:** By default `HumanActor` runs on `Origin::Head` from `ACTIVE_AGENTS`, upgrading in place via `Library::PublishBytes` and `Upgrades::take_over` without disturbing its state or live sub-actors. It can also switch to a branch `Origin::Locked` preview (`CodeSource::Branch(HeadRef)`) just like any other `#[agent]`, with automatic rollback to the last-known-good `.wasm` on manifest validation, staging, `begin()`, or `take_over` failure.
- **Native sub-actors:** Because `HumanActor` is an ordinary `#[agent]` in Aethereal's supervision tree, it can spawn its own specialist child actors beneath itself (e.g., `.../human/patch-gate`, `.../human/triage`) to run parallel checks, isolate blocking verification, or automate routine inbox handling.
- **Uniform `ActorPath` addressing:** Any agent in the colony—regardless of project or depth—communicates with the human through the exact same `send_mail` primitive targeting `HumanActor`'s `ActorPath` used for peer-to-peer messaging. There is no special `Recipient::Human` variant.

### 2.2 Single Source of Truth for `HumanInbox`
- **`HumanActor` owns `HumanInbox` exclusively:** Duplicate `HumanInbox` buffers on `AgentBus` and `Colony` are eliminated. Every message, `Patch` proposal, escalation, compile error, and circuit-breaker notice addressed to `HumanActor`'s `ActorPath` is delivered directly into `HumanActor::on_mail` (or typed `HumanActor` handlers).
- **Authoritative snapshot projection:** `HumanActor` maintains the single durable `HumanInbox` state (persisting across `Origin::Head` upgrades via `Upgrades::take_over` and across restarts) and exposes its live snapshot (`ReadHumanActorInbox` on `HumanMailbox` / pushed `HumanInbox` updates) to Desk's Right Panel `Inbox` tab and to `InboxStage` (`Input = HumanInbox`).
- **Direct human & peer actions:** Desk resolves or marks entries read through `HumanActor` directly, and `HumanActor`'s `#[agent(shared)]` / session-local `#[tool]` actions (`list_inbox`, `mark_resolved`, `set_auto_triage`, etc.) mutate that same single source of truth.

### 2.3 Receiver-Owned `Patch` Verification (Retiring Sender-Side `submit_patch` / `enqueue_patch`)
Sending a patch is ordinary typed `PatchProposal` mail—not a special sender-side submission RPC:
- **Lightweight typed `PatchProposal` mail:** An authoring agent finishes its commits (typically after running the pure `(tree_hash, crate)` `build` program) and invokes its session-local `send_patch` `#[tool]` (or `agent::send_mail_to` with `MailPayload::PatchProposal(PatchProposal)` carrying `branch`, `head_tree`, `base`, `summary`, `crate_target`, `build_ref`, `discharges`, `review_card`, and `evidence`) addressed to the reviewer actor's `ActorPath`—either `.../human` or a parent/reviewer agent's `ActorPath`.
- **Receiver-owned verification pipeline:** The receiving actor (`HumanActor`, a child actor under `.../human/patch-gate`, or a code-owning parent agent) tracks the pending proposal in durable state and requests pure host verification via `agent::verify_patch` (`AgentGuest::VerifyPatchProposal` -> `AgentActor::PatchVerified` / `Agent::on_patch_verified`), then applies its own programmable Rust triage policy (`PatchPolicy`: default `BounceFailuresToSender`, `BounceAndRecord`, or `RecordOnly`, configurable via `set_patch_policy`) at `0` tokens:
  1. `Colony` checks its `(head_tree, crate)` Sabi build index—consuming the instant `0`ms cached build when the sender already built, failing fast on a known `BuildFailed`, waiting on an in-flight build, or triggering `plan_crate_graph` + `request_build` when missing.
  2. Once the guest `cdylib` build passes, `Colony` identifies the edited workspace package crate(s) from the diff (including edited library crates whose `cdylib` build resolved downstream) and runs WASM unit tests (`PlanMode::UnitTests` via `plan_crate_graph` + `request_build`, reusing cached `(head_tree, test_target)` builds, then `list_tests` + `run_test_batch` on `TestRunner`), degrading cleanly to `PatchTestSummary::NoTests` or `PatchTestSummary::Skipped` when a crate has no tests or the host has no test runner / base-layer test harness, and returning `PatchVerificationOutcome::TestsFailed` when unit tests fail to compile or fail at runtime.
  3. `Colony` runs a `VerifyPatchJob` over `Vault` computing unified diff hunks (`diff_trees_in_vault`), whether the patch merges into its target, and Sabi Cost / Sabi Attention evaluation, stages the diff `Blob` and enriched `Patch` artifact in `Vault`, and replies with typed `PatchVerified` carrying `PatchTestSummary`. The diff a reviewer reads is bounded; each file cut or left out says so in its place, with how many changed lines are not shown, and the summary counts such files. A patch whose diff cannot be made, or that the vault does not keep, is not `Verified`: it is refused as `CompileFailed`, with why.
  4. On `CompileFailed`, `TestsFailed`, or `NeedsAttention`, `HumanActor`'s default `BounceFailuresToSender` policy mails a concise diagnostic straight back to the sender's `ActorPath` at `0` LLM tokens so the authoring agent can fix and resend without polluting `HumanInbox`.
  4. On `Verified`, `HumanActor` records the enriched `Patch` entry (with `DataLink::for_patch`, diff, attention/cost metadata, and review card) in `HumanInbox`, while `Colony` publishes `ColonyPatchSummary` directly to `ProtocolRef<ColonyControl>` subscribers and sends `ReviewAction::RegisterVerifiedPatch` directly to `ReviewQueue` (`path::<ReviewQueue>(())`), which journals `PatchQueued`. Durable review state (queued/closed patches, merge-check outcomes, domain review cards, attention verdicts, steering cadence, and project roster) is folded exclusively by `ReviewView` (`bloomery.review`) inside `Reactors`; `Desk`, `PatchStage`, and `InboxStage` bind `Watched<ReviewView>` directly and send live review commands (`CompletePatch`, `DiscardPatch`, `TogglePreviewPatch`, `LoadPatchFileDiff`, `RecordAttentionVerdict`, `SetSteeringCadence`, `SetProjectRoster`) directly to `ReviewQueue` with zero `StageBus` proxying and zero `Journal::Listen` shadow scanning.
- **Whether a patch merges is told by merging it:** `MergeStatus` comes from the merge `merge_branch` makes, worked out by the same code (`Merging`) over `Vault` with nothing kept, so a patch is told to overlap only when it and its target changed one path differently, and not because the target moved on. `ReviewQueue` watches `ReviewView` and makes that merge anew for every open patch each time `engine/main` moves, journaling `PatchMergeChecked` back into `ReviewView`. Until it is made the patch is `Checking`, and when it cannot be made, as for a commit that does not read or histories with no one merge base, it is `Unknown`: neither claims that it merges or that it does not.
- **Retires sender-side `submit_patch` / `enqueue_patch`:** Separating authoring (`build` + `send_patch`) from reviewer policy retires `SubmitPatchProgram` (`submit_patch`), legacy `QueueBridge`, and `StageQueueSync`, letting every reviewer actor (human or parent agent) define its own acceptance gates in ordinary Rust.

### 2.4 Generic Typed Data Links (`Inbox` & Inline `Chat`)
Every entry stored in `HumanInbox` carries the sender's typed `ActorPath`, concise text, and zero or more typed data references (ADR-0063 `KindKey` + content-addressed `Ref<Blob>` or structured `Plain` payload):
- **`Patch`:** A verified, evidence-enriched diff artifact targeting `engine/main` (or a nearest code-owning ancestor), used identically for application edits, Bloomery self-edits, `HumanActor` edits, and `codeBranch` promotions.
- **`Message` (`AskHuman`):** An escalation or decision request from an agent (`Needs You`), linking directly back to that agent's Chat.
- **`CompileError`:** A failed self-edit build diagnostic referencing the agent's `codeBranch` source file (opening its Code Stage).
- **`CircuitBreaker`:** An alert emitted when autonomous agent-to-agent turns hit the hard host safety cap.
- **Extensible to any `Stage::Input` type:** Any future typed artifact (profiler trace, frame comparison, audio bounce, sculpt snapshot) links through the exact same inbox and chat attachment mechanism and opens in whatever `Stage` declares `type Input = T`.

### 2.5 Typed `Patch` Stage (`Input = Patch`) & Preserved Sabi Review Evidence
Retiring the bespoke Patch Queue subsystem, patch review is simply a deployed typed `Stage` declaring `type Input = Patch`:
- Opening a `Patch` link—either from `Inbox` or inline inside an agent's `Chat`—opens a closable **`Patch` Stage** tab in the Center `LensStrip`.
- The `Patch` Stage renders:
  - **Unified diff** and merge cleanliness against its target branch (`engine/main` or nearest code ancestor).
  - **Sabi Cost & Sabi Attention cards:** Deterministic compiler-emitted `.cost.ledger` complexity bounds/certificates and Sabi Attention diagnostics alongside user verdict recording (`AttentionVerdictRecorded`).
  - **Typed `DomainReviewCard` attachments (`bloomery.review.domain_card`):** Optional visual contact sheets (`VisualComparison`), quantitative budget metrics (`ReviewMetric` classified into `Pass` / `Neutral` / `Warn` / `Regressed`), review critiques (`ReviewCritique`), and A/B audio comparisons (`AudioComparison`).
  - **Isolated Live Preview:** Opens the patch's compiled candidate `.wasm` in an isolated child-`Engine` `Environment` (ADR-0077, Bloomery ADR-0002) without mutating `engine/main` or `Library`.
  - **Explicit Human Actions:** **`Apply to main`** (executes three-way merge into `engine/main` + atomic `publish_build` deploy per Bloomery ADR-0001 and marks the entry resolved on `HumanActor`), **`Dismiss`**, and **`Chat: <Agent>`** to jump straight to the author agent to steer changes.

### 2.6 `Inbox` as Panel Tab and as a Stage
- In Desk's Right Panel, **`Chat | Inbox | Files`** replaces `Chat | Queue | Files`:
  - **`Inbox`** displays an unread count badge and lists pending typed messages from `HumanActor`'s authoritative `HumanInbox` across the entire colony (including collapsed projects and deep subtrees).
  - Jumping from an `Inbox` alert into an agent's `Chat` surfaces a single quiet **`<- Back to Inbox`** return bar at the top of `Chat` so triaging multiple alerts stays frictionless.
  - Clicking **`Open Stage`** in `Inbox` opens `HumanInbox` itself as a full Center Stage tab (`Input = HumanInbox`).

### 2.7 Programming Your Own `HumanActor` & Default Trust Boundary
- **No privileged "root" companion paradigm:** Updating `HumanActor` uses the exact same loop as any other `#[agent]` actor in the repository:
  1. Edit `HumanActor` (or its child verifier/triage actors) on an isolated branch—either directly via the `Code` button in `Inbox` or by asking any chat agent.
  2. Compile with the pure `(tree_hash, crate)` `build` program and optionally preview live by switching `HumanActor`'s `CodeSource` to `Branch(head)` (`Origin::Locked` hot-swap with automatic rollback on fault).
  3. Send a typed `Patch` mail to `.../human`, review the diff/evidence in `PatchStage`, and click **`Apply to main`**, which merges to `engine/main` and publishes to `ACTIVE_AGENTS`, hot-swapping `HumanActor` in place on `Origin::Head`.
- **Autonomous by default:** Agents may read the repo, run `0`-token reflexes, edit their own `OwnedBranch` and `codeBranch`, spawn children up to `max_depth`, call exported colony-shared agent tools, and send `Patch` mail or messages to `.../human` (or any reviewer `ActorPath`).
- **Strictly human-gated:** Only the human operator can click **`Apply to main`** (advancing `engine/main` / `engine/deployed` / `ACTIVE_AGENTS`) or push to a Git remote (Bloomery ADR-0001).

## 3. Consequences

- Patch review, code promotions, compile errors, escalations, and future rich artifacts flow through one live replaceable `HumanActor` owning one authoritative `HumanInbox`—eliminating shadow inbox state on `AgentBus` and `Colony`.
- Moving `Patch` verification from sender-side `submit_patch` / `enqueue_patch` to the receiving actor makes review gates genuinely programmable in Rust per reviewer (human or parent agent) while preserving Sabi Cost, Sabi Attention, and `DomainReviewCard` evidence as typed data on `Patch`.
- `HumanActor` evolves through the exact same branch -> `build` -> `Patch` mail -> `Apply to main` -> `ACTIVE_AGENTS` hot-swap loop as every other `#[agent]` with zero special-case "root companion" tier.

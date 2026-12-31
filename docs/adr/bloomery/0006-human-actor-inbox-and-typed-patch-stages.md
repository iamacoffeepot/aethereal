# Bloomery ADR-0006: `Human` Actor Mailbox (`Inbox`) & Typed `Patch` Stages

- **Status:** Accepted
- **Date:** 2026-12-30
- **Scope:** Bloomery (`aethereal-bloomery-agent`, `aethereal-bloomery-stage`, `aethereal-bloomery-desk`, `aethereal-chassis-bloomery::runtime::{queue, viewer}`)
- **Depends on:** ADR-0001, ADR-0006, ADR-0054, ADR-0063, ADR-0068, ADR-0071, Bloomery ADR-0001, Bloomery ADR-0002, Bloomery ADR-0003, Bloomery ADR-0005

## 1. Context

Previously, Bloomery separated human-facing agent outputs across bespoke subsystems: a dedicated Patch Queue (`Queue` tab + `review.rs`) for branch diffs, separate inline chat prompts for questions, and separate build error banners. Meanwhile, Bloomery already has typed `Stage::Input` dispatch (Bloomery ADR-0003) and actor-owned branches (Bloomery ADR-0001).

When agents form an autonomous colony (Bloomery ADR-0005), modeling the human operator as a first-class actor (`Human`) with a generic typed mailbox (`Inbox`) collapses patch review, code promotions, escalations, and compile errors into one uniform actor-and-Stage mechanism—without forcing a privileged "root companion" agent role.

## 2. Decision

### 2.1 `Human` Is a First-Class Actor (`Recipient::Human`)
- The human operator is represented by a built-in actor identity `Recipient::Human` owning a durable, journaled mailbox (`HumanInbox`).
- Any agent in the colony—regardless of project or depth—communicates with the human through the exact same `agent::send_mail` primitive used for peer-to-peer messaging.
- **No privileged "root" companion agent:** Any agent the user chats with can edit the user's application, Bloomery itself, another agent, or even `Human`'s own mailbox actor on its `OwnedBranch` and send a typed `Patch` to `Recipient::Human`.
- **Programmable `Human` actor:** `Human`'s own mailbox actor is ordinary Rust code in the repository (e.g. `guests/agents/src/human.rs`), inspectable and editable directly (via a `Code` button in `Inbox` or via a `Patch` from any agent). Over time, users can add deterministic `0`-token inbox rules (such as auto-applying clean formatting patches or batching low-priority notifications) using the same `#[agent]` / `#[actor]` mechanism.

### 2.2 Generic Typed Data Links (`Inbox` & Inline `Chat`)
Every message delivered to `Human` carries a sender `AgentId`, concise text, and zero or more typed data references (ADR-0063 `KindKey` + content-addressed `Ref<Blob>` or structured `Plain` payload):
- **`Patch`:** A typed diff artifact targeting `engine/main` (or a nearest code-owning ancestor), used identically for application edits, Bloomery self-edits, `Human` actor edits, and `codeBranch` promotions.
- **`Message` (`AskHuman`):** An escalation or decision request from an agent (`Needs You`), linking directly back to that agent's Chat.
- **`CompileError`:** A failed self-edit build diagnostic referencing the agent's `codeBranch` source file (opening its Code Stage).
- **`CircuitBreaker`:** An alert emitted when autonomous agent-to-agent turns hit the safety cap.
- **Extensible to any `Stage::Input` type:** Any future typed artifact (profiler trace, frame comparison, audio bounce, sculpt snapshot) links through the exact same inbox and chat attachment mechanism and opens in whatever `Stage` declares `type Input = T`.

### 2.3 Typed `Patch` Stage (`Input = Patch`) & Preserved Sabi Review Evidence
Retiring the bespoke Patch Queue subsystem, patch review is simply a deployed typed `Stage` declaring `type Input = Patch`:
- Opening a `Patch` link—either from `Inbox` or inline inside an agent's `Chat`—opens a closable **`Patch` Stage** tab in the Center `LensStrip`.
- The `Patch` Stage renders:
  - **Unified diff** and merge cleanliness against its target branch (`engine/main` or nearest code ancestor).
  - **Sabi Cost & Sabi Attention cards:** Deterministic compiler-emitted `.cost.ledger` complexity bounds/certificates and Sabi Attention diagnostics alongside user verdict recording (`AttentionVerdictRecorded`), plus agent pre-submission steering tools (`check_steering_cadence`, `evaluate_build_steering`).
  - **Typed `DomainReviewCard` attachments (`bloomery.review.domain_card`):** Optional visual contact sheets (`VisualComparison`), quantitative budget metrics (`ReviewMetric` classified into `Pass` / `Neutral` / `Warn` / `Regressed`), review critiques (`ReviewCritique`), and A/B audio comparisons (`AudioComparison`).
  - **Isolated Live Preview:** Opens the patch's compiled candidate `.wasm` in an offscreen `UiSandbox` (Bloomery ADR-0002) without mutating `engine/main` or `Library`.
  - **Explicit Human Actions:** **`Apply to main`** (executes three-way merge into `engine/main` + atomic `publish_build` deploy per Bloomery ADR-0001 and marks the inbox item resolved), **`Dismiss`**, and **`Chat: <Agent>`** to jump straight to the author agent to steer changes.

### 2.4 `Inbox` as Panel Tab and as a Stage
- In Desk's Right Panel, **`Chat | Inbox | Files`** replaces `Chat | Queue | Files`:
  - **`Inbox`** displays an unread count badge and lists pending typed messages addressed to `Human` across the entire colony (including collapsed projects and deep subtrees).
  - Jumping from an `Inbox` alert into an agent's `Chat` surfaces a single quiet **`<- Back to Inbox`** return bar at the top of `Chat` so triaging multiple alerts stays frictionless.
  - Clicking **`Open Stage`** in `Inbox` opens `HumanInbox` itself as a full Center Stage tab (`Input = HumanInbox`).

### 2.5 Default Trust Boundary
- **Autonomous by default:** Agents may read the repo, run `0`-token reflexes, edit their own `OwnedBranch` and `codeBranch`, spawn children up to `max_depth`, call exported agent tools, and send `Patch`es or messages to `Human`.
- **Strictly human-gated:** Only `Human` can click **`Apply to main`** (advancing `engine/main` / `engine/deployed`) or push to a Git remote (Bloomery ADR-0001).

## 3. Consequences

- Patch review, code promotions, compile errors, escalations, and future rich artifacts share one generic actor mailbox and one typed `Stage` dispatch path.
- Sabi Cost, Sabi Attention, and `DomainReviewCard` investments remain intact as typed data attached to `Patch` rather than locked inside a hardcoded queue UI.
- Any agent can propose rebuilds or updates to Bloomery or `Human` safely without introducing a privileged "root agent" tier.

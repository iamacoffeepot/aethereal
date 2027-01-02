# Bloomery ADR-0004: Semantic Pinning, Spatial Markup & Viewer Resolution

- **Status:** Accepted
- **Date:** 2026-12-30
- **Scope:** Bloomery (`aethereal-bloomery-stage`, `aethereal-bloomery-desk`, `aethereal-chassis-bloomery::runtime::viewer`)
- **Depends on:** ADR-0001, ADR-0006, ADR-0032, ADR-0041, ADR-0042, ADR-0056, ADR-0062, ADR-0063, ADR-0068, Bloomery ADR-0001, Bloomery ADR-0003

## 1. Context

In Bloomery, the human's primary creative loop is **seeing** an artifact truthfully inside a center `Stage` (from the right camera angle, lighting, playback frame, or cutaway) and **communicating spatial intent** to an agent using Bloomery's Markup Canvas (`Pen`, `Arrow`, `Box`, `:pin_N:`, and `UI X-Ray` inspector) and Chat.

To make spatial feedback precise across both runnable apps and file-backed stages without coupling `Desk` to domain-specific formats (meshes, rigs, shaders, audio, diffs), Bloomery needs:
- A deterministic, OS-style default viewer resolution cascade with studio-local mutable preferences.
- A narrow typed viewer protocol (`OpenTarget`, `StageRect`, `ProbePin`, `SaveViewerState`) decoupling `Desk` from domain renderers.
- Strictly per-chat markup buffers so spatial annotations belong to the conversation being authored rather than leaking across agents.

## 2. Decision

### 2.1 Composition & Layer Flow
- `Desk` renders the 3-pane workbench chrome on `Screens`'s `Overlay` layer with a transparent center cutout (`StageRect`) whenever an actor-backed `Stage` is active in the center tab strip.
- Each active `Stage` actor renders into `StageRect` on the `Board` layer underneath `Desk`'s markup overlay, so `Pen` / `Arrow` / `Box` strokes, `:pin_N:` markers, and `UI X-Ray` overlays composite uniformly over any stage (2D UI, 3D mesh, shader, or game) with zero per-stage markup code.
- `BuiltinViewer::Text` and `BuiltinViewer::Hex` render directly inside `Desk` as always-available fallbacks for any file tab.

### 2.2 Validated Matchers & OS-Style 4-Tier Default Resolution Cascade (`aethereal_bloomery_stage::viewer`)
File and typed-data targets match stages via validated `Plain` matchers (`ViewerMatcher::Kind(KindKey)`, `ViewerMatcher::AnyEnvelope`, `ViewerMatcher::Extension(FileExtension)`). No numeric priority scores exist. When opening `(project_id, path, detected_matchers)`, `ViewerRegistry` picks the initial `ViewerKind` in strict order:
1. **Per-file choice:** Most recent explicit selection stored for `(project_id, path)` (if still available).
2. **Per-project default:** Association configured for `(project_id, matcher)` (specificity order: `Kind` -> `AnyEnvelope` -> `Extension`).
3. **Studio global default:** Association configured for `matcher` in **Settings -> File Viewers** (`SettingsTab::FileViewers`).
4. **Registered match / Built-in fallback:** Most specific matching deployed `Stage` from `StageSet` (deterministic tie-break by registration order), otherwise `BuiltinViewer::Text` (valid UTF-8) or `BuiltinViewer::Hex` (binary).

In any file tab header, a quiet `1px` neutral hairline dropdown lists all matching deployed stages followed by `Text` and `Hex`, plus footer actions **Default for project** and **Default for Studio**.

### 2.3 Viewer Actor Protocol (`OpenTarget`, `StageRect`, `ProbePin`, `SaveViewerState`)
- **`OpenTarget { mount: Mount, path: FilePath, kind: ViewerTargetKind, reason: OpenReason, saved_state: Option<Bytes> }`:** Sent with `OpenReason::Initial` when a file-backed stage tab opens, and with `OpenReason::BranchUpdated` whenever a branch commit changes the watched file blob digest or enclosing bundle directory Merkle `Tree` digest, reloading the already-pinned viewer in place while preserving interactive view state.
  - A target is a place in a branch mount (`BranchMount`, ADR-0068), never a raw journal blob ref, so bundle viewers can open sibling files in the same folder without extra host indirection.
  - `Viewers` inspects targets cheaply over `Files` (first `4_096` bytes for framed ADR-0063 / `Envelope` header peeking and UTF-8 sniffing; opening a bundle directory peeks its child `ichor.asset.bin` manifest header through the exact same `ViewerMatcher::Kind` path). A folder row in `Files` only expands and collapses; clicking `ichor.asset.bin` opens the bundle's stage directly, and Desk surfaces a quiet right-aligned binary kind badge (for example `ichor.asset.character_manifest`) beside framed / `Envelope` entries.
- **`ProbePin { point: Vec2 }` -> `ProbePinReply { context: Option<PinContext> }`:**
  - When a user drops `:pin_N:` over a stage declaring `SUPPORTS_PROBE_PIN = true`, `Desk` issues a `ProbePin` request with a `150` millisecond `ask_within` deadline (ADR-0041), correlated by `pin_id`.
  - Returning `Some(PinContext { summary, fields })` enriches the pin tooltip and attaches structured semantic facts (such as mesh part, material, bone, or shader pass) directly into the prompt sent to the agent.
  - Returning `None` (empty background) or timing out cleanly falls back to a plain 2D `:pin_N:` without stalling interaction.
- **`SaveViewerState { path: FilePath, state: Bytes }`:** Debounced, size-capped (`<= 16_384` bytes) opaque UI state (camera orbit, cutaway, zoom) persisted outside both the project's Merkle tree (inspecting never dirties Git) and the append-only Journal (stored in studio-local `viewer-prefs.json` with LRU eviction). The file is replaced whole and synced at each change, by a blocking child of `Viewers` (ADR-0072), so a power cut leaves the preferences as they were or as they became. One that does not read is never written over: it is set aside as `viewer-prefs.json.unreadable-<n>`, and the preferences begin anew.

### 2.4 Per-Chat Markup & Draft Buffers
- Every agent conversation owns an isolated `ComposerDraft` buffer holding its draft text, markdown preview flag, `Pen` / `Arrow` / `Box` strokes (with undo stack), `:pin_N:` pins (with resolved `PinContext`), `UI X-Ray` targets, and recorded clips.
- Switching between agents immediately stashes the outgoing agent's buffer and restores the incoming agent's marks onto the active stage canvas, so spatial annotations never bleed between chats and reappear intact when returning to an agent.
- Sending a prompt bundles only the active agent's buffer and clears it cleanly upon dispatch.

### 2.5 Lifecycle & Crash Isolation
- `Viewers` observes `GenesisView` (`active_stages`) via `Watched<GenesisView>` and branch head moves via `Watched<BranchView>`, refreshing open file stages automatically when commits land on their branch with zero raw `Journal::Listen` or head scanning.
- Switching tabs sends `SetActive(false)` / `SetActive(true)` so at most one heavy 3D viewport renders per frame.
- Stage faults (`ScreenEnded { faulted: true }`) clear the faulted tab cleanly without crashing `Desk` and offer calm fallback to `BuiltinViewer::Text` / `Hex`.

## 3. Consequences

- Domain viewers (3D characters, sculpts, shaders, audio, diffs) live completely outside `Desk` and `aethereal-chassis-bloomery`, sharing one spatial markup and semantic pinning surface.
- Studio-local viewer preferences never pollute Git history or append-only journal logs.
- Per-chat markup buffers let the user maintain concurrent spatial review threads across multiple agents in a colony without losing work.

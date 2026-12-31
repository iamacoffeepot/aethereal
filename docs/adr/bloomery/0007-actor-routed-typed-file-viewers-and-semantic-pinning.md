# Bloomery ADR-0007: Actor-Routed Typed File Viewers & Semantic Pinning

- **Status:** Accepted (extended by [Bloomery ADR-0008](0008-unified-project-workspace-and-runnable-file-tabs.md); amended by [Bloomery ADR-0009](0009-typed-stages-wasm-section-and-stage-set.md): viewers and apps unify as typed `Stage`s declared in `bloomery.stages`, deployed via `StageSet`, and instanced 1-actor-per-tab)
- **Date:** 2026-12-30
- **Scope:** Bloomery (`aethereal-bloomery-stage`, `aethereal-bloomery-bundle`, `aethereal-bloomery-desk`, `aethereal-chassis-bloomery`, `aethereal-bloomery-sabi-base`)
- **Depends on:** ADR-0001, ADR-0006, ADR-0032, ADR-0041, ADR-0056, ADR-0062, ADR-0063, ADR-0068, Bloomery ADR-0001, Bloomery ADR-0002

## 1. Context

In an AI-native studio like Bloomery, agents author and edit code, SDFs, rigs, sculpts, shaders, and audio patches directly on Merkle branches (`branch/desk-*`, ADR-0068). The human's primary loop is **seeing** the artifact truthfully (from the right angle, lighting, motion, cutaway, or overlay) and **communicating** intent back to the agent using Bloomery's spatial **Markup Canvas** (Pen, Arrow, Box, `:pin_N:`) and Chat.

Today, Bloomery already supports **instanced multi-file center tabs** (`OpenFileTab` / `ProjectOpenFiles` in `Desk`) alongside the project `Stage`, `Swarm`, and `Review` tabs, and unified global settings in the **Settings modal** (`SettingsTab`). However:
- Opening a file tab only renders Desk's built-in text/code/markdown view (`view/stage/file.rs`).
- Binary or structured assets (16-byte `[KindKey][KindId][Plain]` framed blobs per ADR-0063, `asset.json` bundles such as Ichor characters, `.sculpt` meshes, shaders, audio patches) cannot be inspected visually inside the center file tab.
- Dropping `:pin_N:` on a 3D or structured view yields only a 2D pixel coordinate rather than semantic domain context (bone, material, world position, sculpt piece).

We do **not** want to build monolithic direct-manipulation editors inside `aethereal-chassis-bloomery`, nor leak domain crates (such as `aethereal-ichor-*`) into Bloomery's host chassis.

## 2. Decision

Introduce **Actor-Routed Typed File Viewers** in Bloomery Studio:

1. **Built-in vs. Actor Viewers (`ViewerKind`):**
   - Everyday `Text` and `Hex` views (`ViewerKind::Builtin`) render directly inside `Desk` at zero spawn latency so browsing `.rs` / `.toml` / `.json` files stays instant.
   - Domain viewers (`ViewerKind::Actor(KindName)`) are ordinary Sabi-compiled `wasm32` `Screen` actors pinned on `CorkBoard` (`PinLayer::Board`) — never host chassis code and never cross-actor DOM injection into `Desk`.
2. **Typed matching (`ViewerMatcher`)** routes files and bundle directories to registered viewers using validated domain types (`KindKey`, normalized `AssetBundleKind`, or normalized `FileExtension` — zero unnormalized stringly-typed IDs).
3. **OS-style `"Open With"` / Default resolution** lets users switch between any matching viewer from a quiet hairline viewer picker, the active viewer's name beside a chevron icon, inside the active center file tab header, backed by a deterministic 4-tier cascade (per-file → per-project → Studio global in `SettingsTab::FileViewers` → single registered match or `Builtin(Text | Hex)` fallback).
4. **Warm per-slot viewer reuse (`ViewerSlotKey { pane: PaneId, kind: KindName }`):**
   - Keying viewer pins by `(PaneId, KindName)` (using `PaneId::PRIMARY` today, split-pane ready tomorrow) reuses the warm Wasmtime instance, `ichor.render.stage`, GPU pipelines, and bakers when clicking across files of the same type via `OpenTarget` instead of churning GPU state per click.
   - Switching to a file tab suspends the project's active `Stage` (`on_active(false)`) without unpinning or destroying its live state; closing the last open tab using a viewer `KindName` (or switching projects) cleanly closes and unpins that viewer slot.
5. **Two-message viewer protocol (`OpenTarget` + optional `ProbePin`):**
   - Lives in `aethereal_bloomery_stage::viewer` (`#[no_std]`, already packed in `aethereal-bloomery-sabi-base` — no extra protocol crate).
   - `OpenTarget` fires on open and each time the target's branch moves, for live hot-reload. It names the target by mount and path, and the viewer reads it from `Files`.
   - `ProbePin { point }` returns `Option<PinContext>` within a bounded `150ms` deadline (`ask_within`, ADR-0041) and plugs into Desk's existing `PinTarget::Viewer` / `PinSource` pipeline.
6. **Studio-local mutable viewer preferences (outside the Git tree and outside the append-only Journal):**
   - Default viewer associations and debounced per-file viewer state (`<= 16_384` bytes, host-keyed by `(ProjectId, TreePath, KindName)`) are persisted in a mutable studio-local preferences store beside Bloomery's data directory — never dirtying project Git branches and never bloating the immutable Journal log with camera-orbit events.

## 3. Architecture

### 3.1 Composition & Layer Flow

```text
  Click file / bundle in [Files] (or file chip in [Chat / Queue])
                                │
                                ▼
                  ┌───────────────────────────┐
                  │ Inspect Target (cheap)    │  first 16 bytes -> KindKey
                  │                           │  asset.json     -> AssetBundleKind
                  │                           │  filename       -> FileExtension
                  └─────────────┬─────────────┘
                                │
                                ▼
                ┌───────────────────────────────┐
                │   ViewerRegistry (Host)       │  ◄── bloom.toml [[viewers]]
                │  + OS-style 4-tier Resolver   │      + Studio-installed packs
                │  + Mutable Studio Prefs Store │      + dynamic StageGuest offer
                └───────────────┬───────────────┘
                                │  resolves ViewerKind + full viewer picker list
                                ▼
  ┌───────────────────────────────────────────────────────────────────────────┐
  │ Existing Center Tab Bar:  [ Stage ]  [ ichor.asset.json × ]  [ main.rs × ]│
  │ File Tab Header:          wren/ichor.asset.json       [ 3D Model ▾ ]      │
  ├───────────────────────────────────────────────────────────────────────────┤
  │ Top layer (Desk):      Chrome + Markup Canvas (Pen, Arrow, Box, :pin_N:)  │
  │                        (opaque panel for Builtin; transparent cutout for  │
  │                         Actor viewer, forwarding center StageRect)        │
  │                              │                                            │
  │                              │ on drop :pin_1: at (x, y) [150ms timeout]  │
  │                              ▼  ProbePin { point } -> Option<PinContext>  │
  │ Board layer (Viewer):  Warm wasm32 Viewer Screen Actor                    │
  │                        keyed by ViewerSlotKey { pane, kind }              │
  │                        (reused via OpenTarget across files of same kind)  │
  │                              ▲  OpenTarget { mount, path, kind, state }  │
  │                              │  + StageRect (center well below header)    │
  │                              │                                            │
  │                        Files / BranchMount + Studio-local Prefs Store     │
  └───────────────────────────────────────────────────────────────────────────┘
                                │
                                │  PinTarget::Viewer(ViewerPin) -> Chat prompt
                                ▼
                       [Chat Composer ──> Agent]
                                │
                                │  commits edits on branch
                                └──────► OpenTarget re-fires live!
```

### 3.2 Composition Model & Coexistence with the Project Stage

- **Built-in viewers (`ViewerKind::Builtin`):** `Desk` renders `Text` and `Hex` directly inside `view/stage/file.rs` (`stage_well_overlay`), with zero actor spawn cost.
- **Actor viewers (`ViewerKind::Actor(kind)`):**
  - `Desk` renders only the compact file tab header (path + quiet `1px` neutral hairline viewer picker) above a transparent cutout matching `StageLens::Stage`.
  - The active project's `Stage` pin stays mounted on `CorkBoard` (suspended via `StageControl::SetActive(false)` and hidden behind the active viewer or marked inactive) so opening a file never wipes running game/app state.
  - The viewer actor is pinned on `CorkBoard` (`PinLayer::Board`) under a dedicated viewer pin name derived from `ViewerSlotKey { pane, kind }`, receiving its logical center bounds through the existing `StageRect` seam.
  - If a viewer actor traps or exits unexpectedly (`BoardEvent::ScreenEnded { faulted: true }`), the host clears the viewer pin, keeps `Desk` and the project `Stage` alive, and transitions the active tab cleanly to `ViewerKind::Builtin(BuiltinViewer::Hex)` with a calm diagnostic banner.
- **Reserved future path (Inline Thumbnails):** Small inline preview cards in Chat/Files can later render to offscreen `Frame::Texture` handles (`TextureId` for `Sample::Texture`). Out of scope for v1.

## 4. Protocol & Types (`aethereal_bloomery_stage::viewer`)

All types live in `crates/aethereal-chassis-bloomery/guests/stage/src/viewer.rs` (`#[no_std]`, packed into `aethereal-bloomery-sabi-base`, re-exported from `aethereal_bloomery_stage`).

### 4.1 Validated Matchers, Kinds & Slot Keys

```rust
/// Normalized lowercase file extension without leading dot (e.g. `"sculpt"`, `"wgsl"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.file_extension")]
pub struct FileExtension(Str);

/// Normalized lowercase `asset.json` bundle kind identifier (e.g. `"character"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.asset_bundle_kind")]
pub struct AssetBundleKind(Str);

/// Identifies a workbench viewport pane (`PaneId::PRIMARY` today; split panes later).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.pane_id")]
pub struct PaneId(u16);

/// Key identifying one reusable warm viewer actor slot on `CorkBoard`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.slot_key")]
pub struct ViewerSlotKey {
    pub pane: PaneId,
    pub kind: KindName,
}

/// Built-in viewers rendered directly inside `Desk` at zero spawn cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.builtin")]
pub enum BuiltinViewer {
    Text,
    Hex,
}

/// Either a built-in `Desk` view or a pinned `wasm32` viewer `Screen` actor.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.kind")]
pub enum ViewerKind {
    Builtin(BuiltinViewer),
    Actor(KindName),
}

/// What kind of file or bundle directory a viewer can render.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.matcher")]
pub enum ViewerMatcher {
    /// Any 16-byte framed typed blob whose header `KindKey` matches (ADR-0063).
    Kind(KindKey),
    /// A bundle whose `ichor.asset.json` or `asset.json` names this kind, opened by that file or by its directory.
    AssetBundle(AssetBundleKind),
    /// Fallback match on normalized lowercase file extension without leading dot.
    Extension(FileExtension),
}

/// Where a registered viewer came from (Studio-wide vs scoped to one project).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.origin")]
pub enum ViewerOrigin {
    Studio,
    Project(ProjectId),
}

/// Metadata declaring one registered actor viewer.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.spec")]
pub struct ViewerSpec {
    pub actor_kind: KindName,
    pub label: Str,
    pub matchers: Vec<ViewerMatcher>,
    pub supports_probe_pin: bool,
    pub origin: ViewerOrigin,
}
```

### 4.2 Registration Sources & Boot Hygiene

1. **Built-in Desk viewers:** `BuiltinViewer::Text` and `BuiltinViewer::Hex` are always available as fallbacks in every viewer picker.
2. **Manifest registration (`bloom.toml [[viewers]]`):** Any `.bloom` pack (Studio-installed viewer pack or project bundle) can declare `[[viewers]]` entries naming `actor_kind`, `label`, `matchers`, and `supports_probe_pin`.
   - **Boot invariant:** `bloomery.boot` (`runtime/boot/scan.rs`) MUST exclude viewer actor kinds and helper actors exported alongside them in `guest!(...)` from legacy project-pin recovery so installing a viewer pack never spawns phantom projects in the sidebar.
   - **Module resolution:** Studio-installed viewer packs publish their `.wasm` modules into `Library` at boot (`ViewerOrigin::Studio`, available in all projects); project-local viewers resolve strictly inside their owning `ProjectId` (`ViewerOrigin::Project(project_id)`).
3. **Dynamic registration:** Analogous to `OfferStageTools`, an active stage or installed viewer bundle can offer its `Vec<ViewerSpec>` on `StageBus`.

### 4.3 OS-Style 4-Tier Default Resolution Cascade

No numeric priority scores. When opening `(project_id, path, detected_matchers)`, the resolver picks the initial `ViewerKind` in strict order:

1. **Per-file choice:** Most recent explicit viewer selection stored for `(project_id, path)` (if still registered/available).
2. **Per-project default:** Association configured for `(project_id, matcher)` (checked in specificity order: `Kind` → `AssetBundle` → `Extension`).
3. **Studio global default:** Association configured for `matcher` in Settings modal → **File Viewers** (`SettingsTab::FileViewers`).
4. **Registered match / Built-in fallback:** If a non-builtin viewer matches (most specific matcher first, Studio/project deterministic tie-break by registration order), open it; otherwise fall back to `BuiltinViewer::Text` (valid UTF-8) or `BuiltinViewer::Hex` (binary).

In the active file tab header:
- A quiet `1px` neutral hairline dropdown, its trigger the active viewer's name and a chevron icon, lists all matching actor viewers followed by `Text` and `Hex`.
- Footer actions: **Default for project** and **Default for Studio**.

### 4.4 Viewer Actor Protocol (`OpenTarget`, `StageRect`, `ProbePin`, `SaveViewerState`)

```rust
/// Sent when opening a target, and again each time the target's branch moves.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer.open_target")]
pub struct OpenTarget {
    /// The mount the target is in: a branch's `BranchMount` (ADR-0068).
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
    pub kind: ViewerTargetKind,
    /// Best-effort studio-local viewer state blob (`ADR-0042` handle) for `(stage, path, actor_kind)`.
    /// Decode failure must fall back to defaults without faulting.
    pub saved_state: Option<Bytes>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.target_kind")]
pub enum ViewerTargetKind {
    File,
    Directory,
}

/// Optional request sent when the user drops `:pin_N:` over an active viewer viewport (150ms deadline, ADR-0041).
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.viewer.probe_pin")]
pub struct ProbePin {
    /// Logical coordinates relative to the viewer's `StageRect` origin.
    pub point: Vec2,
}

/// Reply to [`ProbePin`]: `None` when the point hits empty background (falls back to plain 2D `:pin_N:`).
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.viewer.probe_pin_reply")]
pub struct ProbePinReply {
    pub context: Option<PinContext>,
}

/// Structured semantic context attached to a dropped `:pin_N:` via `PinTarget::Viewer`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.viewer.pin_context")]
pub struct PinContext {
    /// Short human-readable summary shown in the pin tooltip (e.g. "head · Glass (10) · wren.head").
    pub summary: Str,
    /// Key-value semantic facts forwarded to the agent alongside pin coordinates.
    pub fields: Vec<(Str, Str)>,
}

/// Debounced, size-capped (`<= 16_384` bytes) viewer UI state sent to `StageBus`.
/// The host stamps `(stage, path, actor_kind)` from the sender actor's active slot (`ADR-0042` `Bytes` handle).
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer.save_state")]
pub struct SaveViewerState {
    pub path: FilePath,
    pub state: Bytes,
}
```

**A target is a place in a mount, not a journal reference.** A viewer depends on `Files` (ADR-0032) and on nothing of the journal or of trees: it asks `ReadFile` for a `File`, and for a `Directory` `ListEntries` beneath `path` and then `ReadFile` for each entry, naming each file by its path within the directory. A bundle viewer opened with a `File` is given the bundle's descriptor, and lists the directory that file is in, or the whole mount when it is at the root, to find the slots beside it. The same viewer therefore opens a target in any mount `Files` serves.

**`ViewerBridge` inspects through the same mount.** It asks `Files` over `BranchMount { branch }` (ADR-0068 §7) and never walks a commit or a tree itself:
- `ReadRange` of the first 4 KiB of `path`. What it reads is a `File`, matched by its framed header and its extension, and sniffed as text or binary. A file named `ichor.asset.json` or `asset.json` is read up to 64 KiB instead, and is matched by its `AssetBundleKind` ahead of its extension, so clicking a bundle's descriptor in `Files` opens its viewer with `Text` and `Hex` offered in the same tab. A folder row in `Files` only expands and collapses.
- Where no file is, `ListEntries` beneath `path`. One that lists any file is a `Directory`, whose `ichor.asset.json` or `asset.json` is read, at most 64 KiB of it, for its `AssetBundleKind`.
- Anything else, a path no `FilePath` spells among it, resolves by its name alone and is sent no `OpenTarget`.

**The bridge follows the journal for head moves alone.** A move of `stages/active` loads the `StageSet`, a typed artifact and no file of a branch, with `ReadArtifact`. A move of a branch inspects each open file of it again and sends its viewer `OpenTarget`. A mount and a path are the same before and after a commit, so the bridge keeps with each target the entry that last moved its branch, and opens it anew only when that entry changes. Every commit on the branch therefore reloads its open viewers, whether or not it changed their files.

### 4.5 Studio-Local Mutable Viewer Preferences

Per-file viewer choices, per-project defaults, Studio global defaults, and opaque per-file viewer state blobs (`<= 16_384` bytes each, LRU-bounded) are stored in a **studio-local mutable preferences file** (`viewer-prefs.json` / studio data dir) outside both:
- the project's Merkle source tree (inspecting files never creates Git diffs), and
- the append-only `Journal` log (orbiting a camera never appends permanent journal history).

## 5. Lifecycle & Resource Safety

1. **Reuse within type, close when unused:** Switching from `wren/` to `sparrow/` (same `ViewerSlotKey { pane, kind }`) reuses the warm viewer actor via `OpenTarget` after flushing `wren/`'s `saved_state`. Closing the last open file tab using `kind`, switching a tab to another `ViewerKind` when no other tab uses `kind`, or switching projects sends `Unpin` to close the actor and release all child actors (`ichor.render.stage`, `Performer`, `Baker`) and GPU targets.
2. **Suspend inactive views:** Switching between a `Stage` tab and a file viewer tab sends `SetActive(false)` to the background viewport and `SetActive(true)` to the foreground viewport so at most one heavy 3D viewport renders per frame.
3. **Bounded inspection & probe deadlines:** Target inspection asks `Files` for at most the first 4 KiB of a file, or 64 KiB of an `ichor.asset.json` or `asset.json` (§4.4). `ProbePin` uses a `150ms` `ask_within` deadline (ADR-0041) correlated by `pin_id` so unresponsive viewers never stall pin drops and late replies are ignored.
4. **Crash isolation:** Viewer faults (`ScreenEnded { faulted: true }`) clear the slot cleanly, preserve `Desk` and the project `Stage`, and offer a calm fallback to `BuiltinViewer::Hex` / `Text`.

## 6. Phased Implementation Plan

- **Phase 1a — Protocol, Manifest, Registry & Host Viewer Runtime (PR 1):**
  - `aethereal_bloomery_stage::viewer` typed protocol (`#[no_std]`, packed in `aethereal-bloomery-sabi-base`).
  - `bloom.toml [[viewers]]` schema, parser, renderer, validation in `aethereal-bloomery-bundle` + `boot/scan.rs` exclusion of viewer/helper kinds.
  - `aethereal-chassis-bloomery::runtime::viewer`: `ViewerRegistry`, 4-tier OS-style resolver, studio-local mutable prefs persistence, cheap framed-header/`asset.json`/extension target inspector over `Files`, `ViewerSlotKey` `CorkBoard` pin lifecycle, and live refresh as a branch moves.
- **Phase 1b — Desk Integration (PR 2):**
  - Center file tab hairline viewer picker + default actions (`Default for project` / `Default for Studio`).
  - Transparent center cutout + `StageRect` forwarding when `ViewerKind::Actor` is active; instant built-in `Text` / `Hex` rendering when `ViewerKind::Builtin` is active.
  - Settings modal → **File Viewers** (`SettingsTab::FileViewers`) global defaults table.
- **Phase 2 — Semantic `ProbePin` & Markup Integration (PR 3):**
  - `PinTarget::Viewer(ViewerPin)` in `Desk`, `150ms` `ask_within` `ProbePin` dispatch correlated by `pin_id`, tooltip summary rendering, and structured `PinContext.fields` attachment into Chat composer prompts.
- **Phase 3 — Reference Viewers with Zero Chassis Code (PR 4):**
  - Studio-installable **Character** viewer (`AssetBundle("character")`) and **Sculpt** viewer (`Kind(ichor.mesh.sculpt_contents)` + `Extension("sculpt")`) built on `aethereal-ichor-viewer`, implementing `OpenTarget`, `SaveViewerState`, and `ProbePin` via `aethereal-ichor-render::picked`.

## 7. Non-Goals

- No direct-manipulation authoring/sculpting/gizmo tools baked into `Desk` or `aethereal-chassis-bloomery`.
- No cross-actor DOM injection into `Desk`'s widget tree.
- No storing transient viewer UI state inside project Git trees or the append-only `Journal` log.

## 8. Verification Criteria

- Clicking a typed blob or `asset.json` bundle in `Files` routes to the configured default viewer inside the instanced center file tab underneath the Markup Canvas, while `.rs` / `.toml` files open instantaneously via `BuiltinViewer::Text`.
- Switching between two assets of the same viewer type reuses the warm `ViewerSlotKey { pane, kind }` actor via `OpenTarget` without recreating GPU pipelines; closing the last tab of that type releases all child actors and GPU targets (`render_stats` targets return to baseline).
- Switching `3D Model` ↔ `Text` ↔ `Hex` swaps cleanly and preserves the running project `Stage` state on return.
- Per-file choice > per-project default > Studio global default > fallback resolves deterministically, and per-file viewer state survives close/reopen without modifying the project branch tree or growing the Journal.
- Dropping `:pin_1:` on a viewer attaches `Option<PinContext>` into `PinTarget::Viewer` and the Chat prompt (falling back cleanly to plain 2D `:pin_1:` on `None` or `150ms` timeout), and branch commits hot-reload the open viewer live.

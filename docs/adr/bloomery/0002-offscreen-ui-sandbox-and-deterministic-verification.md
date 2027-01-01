# Bloomery ADR-0002: Isolated Environments, Live Viewport Switching & Deterministic Verification

- **Status:** Accepted
- **Date:** 2026-12-31
- **Scope:** Bloomery & UI (`aethereal-ui`, `aethereal-chassis-bloomery`, `aethereal-bloomery-stage`, `aethereal-bloomery-desk`)
- **Depends on:** ADR-0015, ADR-0021, ADR-0043, ADR-0056, Bloomery ADR-0001, Bloomery ADR-0005

## 1. Context

Testing and previewing Bloomery UI, Stage, Backdrop, and `#[agent]` changes against the live desktop window is fragile when treated as two separate systems (a hidden offscreen sandbox plus ad-hoc live preview mirrors):

1. **Intrusive live mutation:** Synthetic pointer/key automation interferes with the user’s cursor and active stage, while unpromoted guest `.wasm` builds cannot be visually verified without mutating live `Library` heads or risking locking the user out when editing `Desk` itself.
2. **Duplicated mirror logic:** Bespoke guest-side sandbox mirrors (such as `crates/aethereal-chassis-bloomery/guests/desk/src/sandbox.rs`) drift from real runtime behavior because guests cannot address their own isolated `StageBus` transparently.
3. **Hidden vs. live preview split:** Agents and humans want to inspect and drive the exact same isolated offscreen instance both programmatically (headless CI audits, PNG capture, synthetic input) and visually (full-window switching or side-by-side preview inside `Production`).

We need one unified isolation primitive—an **Environment**—that runs real compiled guest `.wasm` modules against isolated offscreen GPU frames and RAM-only state, supports both live human viewing/interaction and deterministic automated verification, and keeps `Production` completely unbreakable.

## 2. Decision

### 2.1 Unified `Environment` Abstraction (`EnvId`)
Replace the split between offscreen sandboxes and live previews with one typed primitive: an **Environment**, identified by a typed `EnvId` (no stringly-typed IDs):
- `EnvId::Production`: the single permanent production Environment backed by the real durable `Journal` and live `engine/deployed` modules.
- `EnvId::Branch(EnvBranchId)`: an ephemeral, isolated Environment keyed per working branch or agent session, layered over `engine/deployed` with candidate `.wasm` overrides.

### 2.2 Shared Engine Roots, `ViewportShell` & `Environments` Supervisor
All Environments share one set of engine roots (`Renderer`, `Library`, `Journal`, `Sabi`/`BuildTools`, `AcpSessions`) while isolating per-Environment UI boards, stage state, and optional agent buses:

- **`ViewportShell` (thin host-owned root, zero replaceable guest WASM):**
  - Owns the OS window’s `Frame::Main(WindowId)` directly in native host Rust code so a broken guest edit to `Desk` or any `Stage` can never trap or blank the top-level shell.
  - When `EnvId::Production` is active, `Production` renders directly onto the window frame with `0` extra GPU copies.
  - When an `EnvId::Branch(id)` Environment is active, `ViewportShell` blits that Environment’s offscreen `Frame::Texture` (`TextureId`) full-window at 60fps.
  - Draws **only** the unbreakable host switcher chrome (`Production ▾` / `← Back to Production`, `Observe` vs `Interact` toggle, and a ghost agent-cursor ring when observing synthetic agent input).
  - Routes OS input safely: directly into `Production` when active; into the active Branch Environment when in `Interact` mode; blocked from mutating the Branch Environment when in `Observe` mode while keeping host switcher controls and the `Cmd+0` escape hatch unconditionally responsive.

- **`Environments` supervisor (replaces `UiSandbox`):**
  - Supervises keyed `EnvHost` children, enforcing an explicit VRAM/offscreen-texture cap and pausing idle Branch Environments automatically so background sandboxes never starve GPU memory or frame budgets.
  - **`EnvHost:Production`:** owns the live `EnvBoard` (`VoidBackdrop` + `Stages` + `Desk`), the durable `StageBus` backed by the real `Journal`, `ViewerBridge`, `AgentBus`, and `AgentBridge`.
  - **`EnvHost:Branch(id)`:** owns:
    - A layered module overlay (`BTreeMap<KindName, ModuleHash>`) staging candidate `.wasm` builds via `Library::StageBytes` (never `PublishBytes`) and falling back to `engine/deployed` for every unedited kind.
    - Its own `EnvBoard` targeting a dedicated offscreen `Frame::Texture` (`TextureId`), guaranteeing zero draw-list cross-bleed because `Renderer` walks every `Frame::Texture` strictly from its maker actor.
    - A RAM-only `EnvStageBus` initialized in either `SeedMode::CopyOnWrite` (forked read-only from `Production` state) or `SeedMode::Clean` (deterministic empty/fixture state)—never mutating the real `Journal`.
    - `EnvViewerBridge`, pinning candidate `Stage`s strictly onto that Branch Environment’s `EnvBoard`.
    - An optional `EnvAgentBus` isolating test colony mail, timers, and `0`-token reflexes when verifying self-edited `#[agent]` modules (Bloomery ADR-0005).

### 2.3 Two Live Views Over the Exact Same `TextureId`
Every Branch Environment exposes its offscreen `Frame::Texture` (`TextureId`) through two zero-duplication views without spawning a second guest instance:
1. **Top-level `Production ▾` host switcher:** Full-window viewport switch via `ViewportShell` (`Cmd+Shift+[` / `]` to cycle Environments, `Cmd+0` instant escape hatch back to `Production`). Designed for full-window verification—especially editing `Desk` itself or watching an agent drive its Branch Environment live with a ghost cursor ring.
2. **Embedded `EnvPreview` Stage tab inside `Production`:** Mounts the same `TextureId` inside a closable Stage tab in `Production` for side-by-side `Stage` or `VoidBackdrop` iteration while keeping Production `Chat` and `Files` visible.

### 2.4 `PinConfig` Decoupling (Retiring Guest Sandbox Mirrors)
`aethereal_ui::PinConfig` carries a typed `env_bus: Option<ActorPath>` populated by each `EnvBoard` when pinning a screen:
- Guests address their own Environment’s `StageBus` identically in `EnvId::Production` and `EnvId::Branch(id)` by resolving `config.env_bus` (defaulting to the root `StageBus` in `Production`).
- This retires bespoke guest-side mirror shims such as `crates/aethereal-chassis-bloomery/guests/desk/src/sandbox.rs`, ensuring tests and previews exercise the exact same guest code path as `Production`.

### 2.5 Deterministic Verification, Agent Tools & CI Gate
`Environments` preserves and generalizes all deterministic verification primitives over any `EnvId::Branch(id)`:
- **Deterministic commands:**
  - `Inspect`: invokes `Screen::Inspect` and returns the full layout tree (`InspectNode`) plus automated `AuditReport` findings (`Overflow`, `ClippedText`, `ZeroSize`, `OverlappingHitTargets`).
  - `Capture`: triggers a real GPU render pass on the Environment’s `Frame::Texture` and captures the rendered PNG frame (`FrameCaptured`).
  - `Drive`: injects synthetic `PointerMoved`, `PointerPressed`, `PointerReleased`, `Scrolled`, `KeyPressed`, or `TextTyped` events directly into the Environment (optionally resolving a named widget’s audited center point) and updates the ghost agent-cursor state visible in `Observe` mode.
  - `Resize`: resizes the offscreen target and re-runs layout to verify narrow, wide, and HiDPI breakpoints.
- **Host agent tools:** Expose Environment lifecycle and verification tools over the engine tool bus so agents can open a Branch Environment from a completed Sabi `build_id` (staged via `Library::StageBytes`), inspect layout audits, capture PNG frames, drive interactive flows, resize breakpoints, and close the Environment before submitting a `Patch` to `Human`’s `Inbox` (Bloomery ADR-0006).
- **Zero-error layout audit gate in CI (`desk_tests/sandbox.rs`):** Headless and GPU-backed tests run over `Environments` across `1024x700` and `1440x900` viewports and all four themes, asserting zero `Overflow`, `ClippedText`, `ZeroSize`, or `OverlappingHitTargets` findings across interactive state transitions.

## 3. Consequences

- One unified `Environment` primitive serves headless CI verification, agent self-testing, side-by-side `EnvPreview` tabs, and full-window `Desk` self-editing over the exact same `TextureId`.
- `Production` pays `0` extra GPU copies when active and remains completely insulated from candidate `.wasm` crashes, draw-list leaks, or RAM-only `EnvStageBus` state mutations.
- `ViewportShell` stays pure native host Rust with zero replaceable guest WASM, guaranteeing `Cmd+0` and `← Back to Production` always work even if a candidate `Desk` build traps on frame 0.
- `PinConfig::env_bus` eliminates bespoke guest sandbox shims so branch previews execute the authentic guest `StageBus` path.

## 4. Alternatives Considered

- **Driving the live desktop window with OS-level input automation:** Rejected because it hijacks the user’s pointer/focus, fails in headless CI, and cannot preview unpromoted `.wasm` modules safely.
- **Maintaining separate offscreen `UiSandbox` and live preview mirrors:** Rejected because duplicate guest mirror code (`guests/desk/src/sandbox.rs`) diverges from `Production` and cannot preview full-window `Desk` edits safely.
- **Hot-swapping unverified `Desk` builds directly onto `Production`:** Rejected because a layout panic or input bug in candidate guest code can lock the user out of the workbench needed to recover.

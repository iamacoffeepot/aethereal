# Bloomery ADR-0002: Offscreen `UiSandbox` & Deterministic UI Verification

- **Status:** Accepted
- **Date:** 2026-12-30
- **Scope:** Bloomery & UI (`aethereal-ui::sandbox`, `aethereal-chassis-bloomery::runtime::sandbox`, `aethereal-bloomery-desk`)
- **Depends on:** ADR-0015, ADR-0021, ADR-0043, ADR-0056, Bloomery ADR-0001

## 1. Context

Testing and previewing Bloomery UI changes against the live desktop window is fragile and intrusive: synthetic clicks interfere with the user's cursor and active stage, unpromoted guest builds cannot be visually verified without mutating live `Library` heads, and purely headless state tests miss real layout bugs (viewport overflow, clipped text, overlapping hit targets, or broken GPU rendering).

We need an isolated offscreen sandbox that renders real compiled guest screens onto their own GPU textures, exposes deterministic layout/audit inspection and synthetic input, and lets both agents and CI verify UI changes without touching the live window or `Library`.

## 2. Decision

1. **Pure offscreen `UiSandbox` actor (`aethereal-ui::sandbox`):**
   - `UiSandbox` spawns under `CorkBoard` on an isolated offscreen `Surface` + `Stage` + `Camera` with configurable logical dimensions (`width_pixels`, `height_pixels`) and `dpi_scale` (default `1.0`).
   - Compiled guest screen modules are loaded via `Library::StageBytes` (never `PublishBytes`), keeping live window heads untouched, and pinned via `CorkBoard::Pin { origin: Origin::Locked }` so the sandboxed screen runs on its exact candidate `.wasm` bytes.
   - `UiSandbox` supports four deterministic commands:
     - `Audit`: invokes `Screen::Inspect` and returns the full layout tree (`InspectNode`) plus automated `AuditReport` findings (`Overflow`, `ClippedText`, `ZeroSize`, `OverlappingHitTargets`).
     - `Capture`: triggers a real GPU render pass on the offscreen target and captures the rendered PNG frame (`FrameCaptured`).
     - `Interact`: injects synthetic `PointerMoved`, `PointerPressed`, `PointerReleased`, `Scrolled`, `KeyPressed`, or `TextTyped` events directly into the sandboxed screen, optionally targeting a named widget by `name: Option<Str>` (auto-resolving its audited center point).
     - `Resize`: resizes the offscreen target and re-runs layout to verify narrow, wide, and HiDPI breakpoints.

2. **Host `UiSandboxTools` for agents (`runtime/sandbox.rs`):**
   - Exposes `open_build_ui_sandbox`, `audit_ui_sandbox`, `capture_ui_sandbox`, `interact_ui_sandbox`, `resize_ui_sandbox`, and `close_ui_sandbox` over the engine tool bus.
   - `open_build_ui_sandbox` reads a completed Sabi build's compiled `.wasm` blob directly from the journal by `build_id` and opens a fresh `UiSandbox`, enabling agents to audit and visually inspect their own UI edits before submitting a `Patch` to `Human`'s `Inbox` (Bloomery ADR-0006).

3. **Zero-warning layout audit gate in CI (`desk_tests/sandbox.rs`):**
   - Headless and GPU-backed tests exercise `Desk` across `1024x700` and `1440x900` viewports and all four themes, asserting zero `Overflow`, `ClippedText`, `ZeroSize`, or `OverlappingHitTargets` findings after interactive state transitions.

## 3. Consequences

- Agents verify visual polish, layout geometry, and click/hover flows on real compiled guest `.wasm` modules with zero interference in the user's live window.
- Layout regressions are caught deterministically by `Screen::Inspect` audits in fast unit/integration tests as well as pixel captures.
- Unpromoted candidate `.wasm` builds stay strictly isolated under `Library::StageBytes` + `Origin::Locked` until `Human` applies the `Patch` to `engine/main`.

## 4. Alternatives Considered

- **Driving the live desktop window with OS-level input automation:** Rejected because it hijacks the user's pointer/focus, fails in headless CI, and cannot preview unpromoted `.wasm` modules safely.
- **Testing layout with DOM/HTML mocks instead of real `aethereal-ui` screens:** Rejected because real glyph shaping, flex/scroll layout, and GPU rendering bugs only surface inside the actual `aethereal-ui` renderer.

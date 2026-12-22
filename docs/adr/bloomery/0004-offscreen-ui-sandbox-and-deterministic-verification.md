# Bloomery ADR-0004: Offscreen `UiSandbox` & Deterministic UI Verification

- **Status:** Accepted
- **Scope:** Bloomery & UI (`aethereal-ui::sandbox`, `aethereal-chassis-bloomery::runtime::sandbox`, `aethereal-bloomery-desk`)

## Context

Testing and previewing Bloomery UI changes against the live desktop window is fragile and intrusive: synthetic clicks interfere with the user's cursor and active stage, unpromoted guest builds cannot be visually verified without mutating live `Library` heads, and purely headless state tests miss real layout bugs (viewport overflow, clipped text, overlapping hit targets, or broken GPU rendering).

We need an isolated offscreen sandbox that renders real compiled guest screens onto their own GPU textures, exposes deterministic layout/audit inspection and synthetic input, and lets both agents and CI verify UI changes without touching the live window or `Library`.

## Decision

1. **Isolated offscreen GPU sandboxes (`aethereal-ui::UiSandbox`):**
   - `UiSandbox` spawns a screen actor onto a dedicated offscreen render target (with its own isolated window/viewport, input routing, and GPU texture) without opening an OS window or touching live `CorkBoard` pins.
   - An explicit sandbox cap bounds concurrent offscreen textures (`list_ui_sandboxes`, `close_ui_sandbox`) so GPU memory stays bounded.
   - Five MCP/engine tools expose the sandbox lifecycle:
     - `open_ui_sandbox`: opens a published guest screen kind in an isolated offscreen sandbox.
     - `open_build_ui_sandbox` (`BuildSandboxTool` in `runtime/sandbox.rs`): resolves a completed Sabi build's compiled `.wasm` blob from `BuildView` and `Journal` and stages it via `OpenUiSandboxBlob` without moving any live `Library` head.
     - `inspect_ui_sandbox`: returns the laid-out widget tree (exact pixel rects, clip visibility, text, interactivity) plus deterministic UX/layout audit findings (viewport overflow, clipped content, overlapping/zero-size/undersized hit targets).
     - `sandbox_input`: dispatches synthetic pointer moves, clicks, wheel scrolls, keys, and typed text directly into the sandbox without touching OS input state.
     - `capture_ui_sandbox`: reads back the offscreen GPU texture as a PNG (optionally cropped and scaled) for visual inspection.

2. **Isolated Desk cloning & deterministic fixtures (`aethereal-bloomery-desk`):**
   - When `Desk` runs inside an offscreen sandbox (`is_sandbox()`), it clones live `StageBus` metadata for realistic rendering while refusing live destructive mutations (such as mutating the user's real journal, exporting files, or hijacking the live window).
   - Named Desk fixtures (`fixture-chat`, `fixture-review`, `fixture-bloom`) seed deterministic high-signal states (streaming markdown + tool groups, Sabi Cost & Attention review cards, Capability & Trust Review modals) so both agents and Vulkan GPU tests in `desk_tests::sandbox` can verify exact pixel geometry, full-viewport scrims, and visual regressions reproducibly.

## Consequences

- Agents can preview unpromoted Sabi builds (`open_build_ui_sandbox`), click through interactive flows (`sandbox_input`), assert zero layout/overlap/clipping defects (`inspect_ui_sandbox`), and inspect real Vulkan PNG captures (`capture_ui_sandbox`) before enqueueing a patch.
- CI runs real headless Vulkan GPU tests (`sandboxed_desk_fixture_*`) on `ubuntu-latest` (Mesa) without requiring a window manager or display server.
- Visual regressions (such as scrim sizing bugs, popup elevation contrast, or narrow-viewport overflows) are caught deterministically at the layout-tree and GPU-frame level.

## Alternatives considered

- **Driving the live OS window for agent self-verification:** Rejected because synthetic input hijacks the user's live desktop session and requires promoting untested code onto live `Library` heads.
- **DOM/HTML-only mockup tests or pure unit tests without GPU layout:** Rejected because `aethereal-ui` lays out widgets through its own CSS Grid/Flex solver and MSDF/wgpu renderer; only running the real layout engine and renderer catches true rendering and hit-testing bugs.

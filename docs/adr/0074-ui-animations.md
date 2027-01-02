# ADR-0074: Declarative UI animations are ephemeral, deterministic, and paint-only

- **Status:** Accepted
- **Date:** 2026-12-26

## Context

Screens built with `aethereal-ui` (ADR-0056: `Screen`, `Style`, `Draws`, `Listings`, `Layouts`) snap abruptly between hover, press, focus, selection, and open/closed visual states. Authors need smooth micro-interactions (colour fades, opacity cascades, sliding drawers/toasts, tactile press scale, and sprung widget indicators) without breaking any of the load-bearing invariants of the UI runtime:

- **Zero actor-schema churn (ADR-0054):** Live screens embed `Screen` inside their actor state. Adding animation state to the serialized `Screen` schema would churn guest upgrade schemas for purely transient mid-frame interpolation.
- **Deterministic time (ADR-0001, ADR-0045):** Nothing reads wall-clock time (`Instant::now()`). Every animation advances strictly from the chassis `Time` handed into `Screen::prepare_at`.
- **Zero layout reflow:** Animating visual polish must never invalidate Taffy (`Layouts::lay_out`) or shift pointer hit targets (`Entry::Hit`).
- **Zero idle cost:** When no animation is active and the view tree is unchanged, `Screen::prepare_at` must remain an `Outcome::Unchanged` no-op emitting zero GPU orders (ADR-0031, ADR-0056).
- **Deterministic offscreen verification:** Offscreen `Environments` frames (`PinMode::Offscreen` / `Frame::Texture`) and `ScreenDriver` / `settle_for_verify` invariant checks must remain bit-exact and free of mid-flight animation variance unless explicitly opted into motion testing.

This design builds directly on existing renderer primitives: `Entry::Shift { origin, clip }` / `Entry::Unshift` (ADR-0055) for GPU subtree translation, and `PlaceText { opacity, .. }` / `MoveText { opacity, .. }` (ADR-0052) for zero-reshape text opacity fading.

## Decision

### Pure `no_std`-compatible motion primitives (`aethereal_ui::style::motion`)

- **`Easing`:** `Linear`, `EaseOutCubic`, `EaseInOutCubic`, `EaseOutExpo`, implemented with pure `core` polynomial arithmetic (`Easing::sample`) clamped to `0.0..=1.0` with exact `0.0` and `1.0` endpoints.
- **`Transition`:** `{ duration_millis: u32, delay_millis: u32, easing: Easing }` with `const` presets (`Transition::none()`, `Transition::fast()` at 100 ms `EaseOutCubic`, `Transition::normal()` at 160 ms `EaseOutCubic`, `Transition::ease`, `.with_delay_millis`).
- **`Spring`:** `{ stiffness: f32, damping: f32, mass: f32 }` with critically damped presets (`Spring::snappy()` ~130 ms, `Spring::gentle()` ~220 ms) and `Spring::step(value, velocity, target, dt_seconds)` clamped to `MAX_SPRING_STEP_SECONDS = 0.033` s and sub-stepped via unconditionally stable implicit Euler so large frame hitches never diverge or oscillate.
- **`Motion`:** Unified curve enum (`Motion::Instant` | `Motion::Ease(Transition)` | `Motion::Spring(Spring)`), defaulting to `Motion::Instant` so existing screens keep 100% identical behaviour until opted in.
- **`Cycle`:** Stateless periodic source `{ period_millis: u32 }` providing `phase(now_nanos)`, `radians(now_nanos)`, and cosine `pulse(now_nanos)` with zero mutable state.
- **`MotionPolicy`:** `Full` (live window `Frame::Main` default), `Reduced` (collapses spatial `translate`/`scale` tracks to instant while keeping smooth colour/opacity fades), and `Instant` (snaps all tracks at `t = 1.0`, default for offscreen `PinMode::Offscreen` / `Frame::Texture` screens and `Screen::settle_for_verify`).
- **`lerp_colour`:** Premultiplied linear-light colour interpolation preventing dark RGB fringing across `Colour::CLEAR` endpoints.

### Paint-only `Style` channels and `style!` support

`Style` adds six paint- and transform-only properties, all ignored by `Style::same_layout` so animating them never runs Taffy:

- `opacity: f32` (default `1.0`, cascaded multiplicatively to descendants)
- `translate: Vec2` (default `Vec2::ZERO`, logical pixels, applied via `Slot::Shift` / `Entry::Shift`)
- `scale: f32` (default `1.0`, visual uniform scale around `transform_origin`)
- `transform_origin: Vec2` (default `Vec2::new(0.5, 0.5)`)
- `press_scale: Option<f32>` (default `None`, multiplied into `scale` while pressed)
- `transition: Motion` (default `Motion::Instant`)

`aethereal-ui-macros`'s `style!` macro accepts all six properties (`xy(x, y)` for `translate`/`transform_origin`, numeric shorthand for `press_scale`, and `Into<Motion>` for `transition`).

### Ephemeral `Animator` inside `Screen.unkept`

- **`Animator` lives in `Screen.unkept` (`Ephemeral<Worked>`):** Zero fields are added to `Screen`'s serialized `Bound` schema.
- **Single-lookup per-node storage:** `Animator` keeps one `ByPath<NodeAnim>` hash map storing all seven standard style channels (`Background`, `BorderColour`, `Foreground`, `Opacity`, `TranslateX`, `TranslateY`, `Scale`) inline alongside optional widget-internal `Custom(u16)` slots exposed via `Draws::animate_scalar`. Hot-path lookups borrow `&KeyPath` directly (`Animator::sample_node`, zero `KeyPath::clone()` per frame), static `Motion::Instant` nodes skip all channel work, and `Animator::advance` steps only nodes with active tracks in O(active_nodes).
- **Mount seeding, settling, and generation-stamped pruning:** First sight of a `KeyPath` seeds at its target (unless explicitly pre-seeded via `Screen::seed_animation_scalar` / `Screen::seed_animation_colour`). Mid-flight retargeting preserves velocity on springs. Tracks within `SETTLE_EPSILON` (`1e-3`) of target (and velocity for springs) snap to the exact target and are cleared after one final paint pass. Unmounted `KeyPath`s are pruned in place via monotonic layout generation stamps (`Animator::prune_unseen`) only when tree structure or screen state changed, with zero per-frame `HashSet` allocations.
- **Rendering integration:**
  - Effective `opacity` cascades multiplicatively through `Around` and `Draws::opacity()`, modulating quad fill/border, capsule, shadow, and MSDF mark alpha, and wiring into `draw::Placing::opacity` so `PlaceText` and `MoveText` fade text on the GPU without re-shaping glyphs.
  - Non-zero `translate` emits `Slot::Shift { origin, clip }` / `Slot::Unshift` (`Entry::Shift` / `Entry::Unshift`) around the node and its subtree, shifting descendants on the GPU without rewriting child vertex buffers.
  - Non-identity `scale` composes a `VisualTransform` around `origin = box.min + box.size * transform_origin` and transforms draw geometry inside `Draws` (clamped to the outer clip) while leaving Taffy layout boxes and `Entry::Hit` rectangles at their settled coordinates.
- **Targeted `O(dirty)` animation-only repaint fast path (`screen/targeted.rs`):** When an animation ticks on an otherwise unchanged screen (`same && !stale && animated`, with `Fresh::Current`, `Sent::Current`, `in_making == 0`, and `Listings`/`Animator` aligned with the current `Shape::generation()`), both `Screen::prepare_at` and `Screen::prepare_last_at` attempt `targeted::try_repaint` before falling back to full `Screen::lay_out`:
  - `NodeAnim` stamps each node's flat index during layout so `Animator::advance` produces sorted, deduplicated `dirty_indices` (covering both active tracks and tracks that just settled on that tick) with zero extra path-to-index maps.
  - A two-phase validation pass redraws only the dirty nodes (and the subtree `at..shape.subtree_end(at)` of any dirty container whose cascaded `opacity` or `scale` changed) against cached read-only `ListingSnapshot` data (`laid`, `state`, `standing`, `parent_opacity`, `parent_transform`, `has_translate_shift`), verifying that every emitted draw layer still matches its existing `Screen::layers` slot (`Layer::can_update_in_place`) without waiting for font metrics.
  - If validation passes, `Listings::update_visual` and `Layer::update_in_place` commit atomically in place—emitting only the dirty nodes' minimal GPU updates (`WriteInstances` / `MoveText` / `WriteText` / `UpdateText`) with zero full-tree walk, zero `DrawList` rebuild, and zero `texts.begin()`/`sweep()` eviction.
  - Any structural or non-local case (`translate` emitting or clearing `Slot::Shift`, popups, child actor slots, culled/unlisted nodes, draw-layer count or binding/capacity changes, or external settles from `set_motion_policy`/`settle_animations`) bails out before mutating layers and falls back seamlessly to full `Screen::lay_out` with bit-identical output.
- **Continuous `Cycle` scheduling (`Draws::animate_cycle` / `Draws::animate_cycle_after_hold`):** Stateless periodic widgets (focused idle `TextInput` caret blinks and `BusySpinner` marks) register per-frame targeted repaint ticks inside `Animator` under `MotionPolicy::Full` only, automatically sweeping on layout passes when unfocused or idle (zero idle ticks when unfocused or under `Reduced`/`Instant`). Per-node input activity timestamps (`Animator::note_activity`) live ephemerally in `NodeAnim` so a focused `TextInput` caret stays solid for `450 ms` after recent keystroke, pointer, paste, or IME activity before blinking on a `1060 ms` period without changing `Editing`'s serialized schema.
- **Built-in stock widget micro-interactions:**
  - `Toggle` springs its thumb travel and premultiplied track colour crossfade with `Spring::snappy()` via `Draws::animate_scalar` on the targeted `O(dirty)` fast path.
  - `Slider` eases its hover/drag knob growth and subtle accent halo over `110 ms EaseOutCubic` via `Draws::animate_scalar` with zero layout reflow and targeted fast-path updates.
  - `Tabs` springs its active header fill and underline X/width across tab changes via two custom `Draws::animate_scalar` slots (offset relative to `laid.rect.min.x`, seeded at mount so zero initial flash, drawing all header quads before header texts so layer order stays stable on the targeted fast path).
  - `TextInput` blinks its focused idle caret via `Draws::animate_cycle_after_hold(Cycle::new(1060), 450_000_000)` on a constant caret layer so every blink tick hits `targeted::try_repaint` while unfocused inputs emit zero ticks and `Reduced`/`Instant` stay solid.
  - `press::shade` smoothly crossfades hover/press overlay tints whenever `style.transition` is active and `hover_background`/`press_background` are unset, and `Svg` animates `angle` changes through `style.transition` (`Widget::svg_source` generalizes MSDF mark registration to custom spinning mark widgets).
- **Popup and tooltip enter/exit motion (`screen/popups/exit.rs`):**
  - **Enter:** Opening a `Popup` or `Tooltip` under `MotionPolicy::Full` seeds a `110 ms EaseOutCubic` opacity fade (`0.0 -> 1.0`) plus a `4 px` directional `Slot::Shift` slide away from its anchor (modal scrims fade in alongside). Under `MotionPolicy::Reduced`, spatial translation collapses to `0 px` while the opacity fade remains smooth; under `MotionPolicy::Instant`, popups mount immediately at `opacity = 1.0` and `0 px` offset.
  - **Exit:** Closing a `Popup` or `Tooltip` under `MotionPolicy::Full` or `Reduced` drops its pointer hit layer (`Slot::Hit`, `Slot::Backdrop`, `Slot::Dismiss`) and focus trap immediately on frame 0 so clicks never stall behind a closing overlay, while retaining an ephemeral visual-only snapshot (`Slot::Draw`, `Slot::Shift`, `Slot::Unshift`) in `Screen.unkept` (`PopupExits`) that fades out via `Content::scaled_opacity` over `90 ms EaseOutCubic` (`1.0 -> 0.0`) and auto-drops cleanly on completion (or immediately if re-opened). Under `MotionPolicy::Instant`, closing leaves zero exit snapshot.
- **Controls and verification API:** `Screen` exposes `has_active_animations`, `motion_policy`, `set_motion_policy`, `settle_animations`, `advance_time_millis`, `seed_animation_scalar`, `seed_animation_colour`, `layout_runs`, and `targeted_animation_repaints`.

## Consequences

- **Zero visual or performance regression on existing screens:** Default `Motion::Instant` keeps existing draw lists, `Listings` cache hits, and offscreen `Environments` captures unchanged until a style or widget opts in.
- **Zero Taffy reflow and `O(dirty)` steady-state animation ticks:** `Style::same_layout` ignores all six fields and `Layouts::lay_out` returns its cached `Laidout` immediately on full passes, while steady-state paint/opacity/scale/custom ticks bypass `Screen::lay_out` altogether via `targeted::try_repaint` (~1–2 µs per animation tick for a single hovered control or `Button { Text }` in a 2,000+ node tree, versus ~970 µs for a full `lay_out` pass).
- **Restrained motion by default across stock widgets and `aethereal-lattice`:** Stock controls (`Toggle`, `Slider`, `Tabs`, `TextInput`, `Popup`, `Tooltip`, `Svg`) and lattice controls (`toned` buttons/chips/menu items, `PrimaryButton`, `ActionButton`, `IconButton`, `ListRow`, `TabButton`, `Disclosure`) carry smooth, critically damped micro-interactions by default while offscreen `Environments` and `settle_for_verify` screens stay bit-exact under `MotionPolicy::Instant`.
- **Ephemeral state across hot upgrades:** Live code swaps (ADR-0054) drop in-flight tracks and re-seed cleanly at the next frame's targets.

## Alternatives considered

- **Storing animation tracks in `Screen`'s `Bound` state:** Would bloat serialized actor state and break ADR-0054 upgrade compatibility for transient sub-second interpolation values.
- **Running Taffy on every animated frame:** Would waste CPU on layout and jitter pointer hit targets; separating visual transforms from layout keeps hit-testing stable and layout cost at zero.
- **Pulling in `libm` or an external spring crate:** Pure `core` Horner polynomials and implicit-Euler integration keep `aethereal-ui` dependency-free and `wasm32-unknown-unknown` clean.

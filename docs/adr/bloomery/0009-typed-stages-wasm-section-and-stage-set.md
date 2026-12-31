# Bloomery ADR-0009: Typed Stages, `bloomery.stages` WASM Section & `StageSet`

- **Status:** Accepted (amends [Bloomery ADR-0007](0007-actor-routed-typed-file-viewers-and-semantic-pinning.md) and [Bloomery ADR-0008](0008-unified-project-workspace-and-runnable-file-tabs.md))
- **Date:** 2026-12-30
- **Scope:** Bloomery (`aethereal-bloomery-stage`, `aethereal-bloomery-pong`, `aethereal-bloomery-sandbox`, `aethereal-bloomery-desk`, `aethereal-chassis-bloomery`)
- **Depends on:** ADR-0001, ADR-0015, ADR-0054, ADR-0063, ADR-0064, ADR-0065, ADR-0071, Bloomery ADR-0002, Bloomery ADR-0007, Bloomery ADR-0008

## 1. Context

Bloomery's three headless guest primitives already follow a single, compile-time-verified WebAssembly custom-section pattern:
- **Programs** (`aethereal-bloomery-program`): `bundle!(...)` emits `bloomery.programs`.
- **Views** (`aethereal-bloomery-reactor`): `views!(...)` emits `bloomery.views`.
- **Reactors** (`aethereal-bloomery-reactor`): `reactors!(...)` emits `bloomery.reactors`, deployed via `ReactorSet` at Journal head `reactors/active`.

By contrast, interactive tab programs (standalone apps like `Pong` and `Sandbox`, and file-backed viewers like the Ichor Character and Sculpt viewers) were previously split across two concepts ("apps" vs "viewers") and declared in `bloom.toml` manifests (`[entry]`, `[[viewers]]`, and `helper_kinds` blocklists). That created three problems:
1. **Overloaded `bloom.toml`:** `bloom.toml` had to distinguish executable apps from viewer-only packs and duplicate actor `KindName`s and matchers as strings outside Rust's type system.
2. **Duplicate guest declarations:** Every stage crate had to invoke both `aethereal_actor::guest!(...)` and `aethereal_bloomery_stage::stage!(...)`, and manually list helper actors (`helper_kinds`) so `bloomery.boot` would not treat internal actors as launchable stages.
3. **Sharded per-type viewer state:** Multiplexing multiple open file tabs through one shared actor instance per `(PaneId, KindName)` created a split instancing rule between standalone stages and file-backed stages, and forced per-tab state to be sharded across one actor.

## 2. Decision

Unify standalone apps and file viewers into a single **Stage** primitive matching `Program`, `View`, and `Reactor`:

### 2.1 Typed `Stage::Input` Defines the Trigger
Every Bloomery Stage implements `aethereal_bloomery_stage::Stage` and specifies `type Input: IntoKinds<Kinds: StageInputForm>` (reusing `aethereal_data::IntoKinds`, exact mirror of `aethereal_bloomery_reactor::ConfigForm`):
- `type Input = ()` (`StageInputSpec::Standalone`): launchable directly with no input (games, sandboxes, studio tools).
- `type Input = SculptContents` (any `Kind`, zero wrapper -> `StageInputSpec::BlobKind(T::KEY)`): opens any 16-byte ADR-0063 framed typed blob matching `T::KEY`.
- `type Input = AssetBundle<T>` (`StageInputSpec::AssetBundle("character")`): opens any bundle whose `ichor.asset.json` or `asset.json` holds a matching `"kind"`. The stage matches that file directly, and finds the bundle's other slots in the file's parent folder.
- `type Input = Extension<T>` (`StageInputSpec::Extension("wgsl")`): opens unframed files matching a validated lowercase extension.

The Rust `Input` type *is* the trigger—there is no separate TOML manifest or stringly-typed trigger list that can drift from the actor's implementation.

### 2.2 Stacked `#[stage(...)]` & `stages!(...)` Subsume `guest!(...)` and Emit `bloomery.stages`
- **Single-stage crates** stack `#[stage(label = "Pong")]` (with optional `input = Type`, `probe_pin`, `helpers(...)`) directly above `#[actor(...)]` on one unified `impl` block—automatically injecting `with(aethereal_bloomery_stage::stage)`, generating `impl Stage`, and expanding `stages!(...)` (zero separate `impl Stage`, `stages!`, or `guest!` calls).
- **Multi-stage `.wasm` crates** pass `bundle = false` on each `#[stage(...)]` block and write one crate-root `stages!(CharacterViewer, SculptViewer; helpers: IchorRenderStage, Performer, Baker);`.

Expanding `stage!(...)`:
1. Generates `StageControl` and `Unpin` handlers for every listed stage.
2. Checks at compile time that all listed stages have distinct `actor_kind` names, non-empty labels, and valid `AssetBundle` / `Extension` identifiers.
3. Under `#[cfg(aethereal_guest)]`, expands `aethereal_actor::guest!(...)` over all stages **and** helpers (eliminating separate `guest!(...)` calls) and writes the `bloomery.stages` WebAssembly custom section containing **only** the listed stages (internal helpers are excluded automatically with zero `helper_kinds` blocklist).

### 2.3 `StageSet` at `stages/active` and Deployed-Only Execution
Mirroring `ReactorSet` at `reactors/active`, deployed stage `.wasm` modules live at Journal head `ACTIVE_STAGES` (`stages/active`):
```rust
#[kind(name = "bloomery.stage_set")]
pub struct StageSet {
    pub bundles: BTreeMap<FixedStr<64>, Ref<Blob>>,
}
```
- `StageSet` stores only content-addressed `.wasm` `Ref<Blob>` references (never duplicated metadata).
- The host inspects `bloomery.stages` and `aethereal.declared` directly from each `.wasm` via `read_stage_manifest` (reusing `aethereal_bloomery_program::read_wasm_section` and `aethereal_actor::section::read`), rejecting any stage whose `actor_kind` is missing from `aethereal.declared`.
- **`ViewerBridge` publishes what it offers:** a `StageSet` names modules, and `CorkBoard` pins a kind only from a `Library` head, so on every move of `stages/active` `ViewerBridge` publishes each module through `Library::PublishBytes` before it offers the stages the set declares.
  - `Library` refuses a publish until it has published `Code`, which a restart over an existing journal can outrun. `ViewerBridge` first asks it for an empty `Defaults`, which `Library` holds until then.
  - Each module is a group of its own, so one refused, as a stage built against an older engine, is logged and keeps no other from its code. Its stages are still offered, and opening one says why it cannot be pinned.
  - A module already published for its bundle is not published again, and a newer set is loaded only once the one before it is published, so an older module never takes a head back.
- **Deployed-only execution:** Just like `Views` and `Reactors`, live Bloomery tabs run deployed Stages from `StageSet` / `Library` heads (`engine/deployed`). Agents verify unmerged stage builds via `UiSandbox` (`Library::StageBytes` + `Origin::Locked`) before submitting patches to the Review Queue.

### 2.4 One Tab = One Stage Actor Instance
Every open Stage tab owns its own `CorkBoard` pin (`PinName` per tab -> fresh `key = u64` actor instance under `CorkBoard`), whether `Input = ()` or file-backed:
- **Open tab:** `CorkBoard` pins a dedicated actor instance; file-backed stages receive `OpenTarget`, naming their target by mount and path (Bloomery ADR-0007 §4.4), and again each time its branch moves.
- **Switch tabs:** Backgrounded tabs receive `SetActive(false)` (zero simulation ticks and zero GPU draw passes while keeping live camera, playback, or game state intact in memory); foreground tabs receive `SetActive(true)`.
- **Close tab:** `Unpin` tears down the actor and releases its textures cleanly.
- **Shared heavy GPU resources** (compiled shaders, `wgpu::RenderPipeline` / `ComputePipeline` objects) belong in a shared cache inside `aethereal-render::Renderer` (follow-up optimization), not by multiplexing multiple tabs through one shared Stage actor.

## 3. Phased Rollout

- **Phase 1 (Foundation & Built-In Migration):**
  - Add `StageInputForm`, `AssetBundle<T>`, `Extension<T>`, `StageInputSpec`, `StageInputKind`, `StageManifest`, `StageBundleManifest`, `StageSet`, `ACTIVE_STAGES`, `const` `bloomery.stages` section writer, and `read_stage_manifest` (with `aethereal.declared` cross-check) in `aethereal-bloomery-stage`.
  - Extend `Stage` with `type Input: IntoKinds<Kinds: StageInputForm>`, `const LABEL`, `const SUPPORTS_PROBE_PIN`, and default `on_open` / `on_probe_pin` hooks; upgrade `stage!(...)` to subsume `guest!(...)` and emit `bloomery.stages`.
  - Migrate `Pong` and `Sandbox` to single-line `stage!(...)` and verify their compiled `.wasm` binaries via `read_stage_manifest`.
- **Phase 2 (Host `StageSet` Wiring & 1-Tab-1-Actor Runtime):**
  - Persist and publish `StageSet` on boot and deploy (`engine/main` -> `engine/deployed`), driving the `Stages` launcher and viewer picker from `bloomery.stages`.
  - Switch `StageBridge` / `ViewerBridge` to 1 actor instance per tab and retire `bloom.toml` app/viewer overloading for in-repo stages.
- **Phase 3 (Ichor Stages & `Renderer` Pipeline Cache):**
  - Declare `aethereal-ichor-viewer` Character and Sculpt stages via `stage!(CharacterViewer, SculptViewer; helpers: ...)`.
  - Add transparent `ShaderModule` + pipeline caching inside `aethereal-render::Renderer`.

## 4. Consequences
- **Positive:** Single WASM custom-section architecture across all four Bloomery guest primitives (`bloomery.programs`, `bloomery.views`, `bloomery.reactors`, `bloomery.stages`); compiler-checked `KindKey`s and `KindName`s; zero TOML duplication; clean unsharded per-tab actor state.
- **Trade-off:** Unmerged stage code is tested via `UiSandbox` rather than live in-Desk branch switching, matching `Views` and `Reactors` and avoiding dual-head complexity in `Desk`.

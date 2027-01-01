# Bloomery ADR-0003: Typed Stages, `bloomery.stages` WASM Section & `StageSet`

- **Status:** Accepted
- **Date:** 2026-12-30
- **Scope:** Bloomery (`aethereal-bloomery-derive`, `aethereal-bloomery-stage`, `aethereal-bloomery-pong`, `aethereal-bloomery-sandbox`, `aethereal-bloomery-ichor`, `aethereal-bloomery-desk`, `aethereal-chassis-bloomery`, `aethereal-render`)
- **Depends on:** ADR-0001, ADR-0015, ADR-0054, ADR-0063, ADR-0064, ADR-0065, ADR-0071, Bloomery ADR-0001, Bloomery ADR-0002

## 1. Context

Bloomery's headless guest primitives follow one compile-time-verified WebAssembly custom-section pattern:
- **Programs** (`aethereal-bloomery-program`): `bundle!(...)` emits `bloomery.programs`.
- **Views** (`aethereal-bloomery-reactor`): `views!(...)` emits `bloomery.views`.
- **Reactors** (`aethereal-bloomery-reactor`): `reactors!(...)` emits `bloomery.reactors`, deployed via `ReactorSet` at Journal head `reactors/active`.

Interactive center tabs—standalone apps (`Pong`, `Sandbox`), file/asset viewers (Ichor Character and Sculpt viewers), and typed studio views (`Patch`, `Inbox`, Code)—must share this exact compile-time typed mechanism instead of duplicating actor kinds and matchers in external manifests or sharding multiple tabs through one shared actor instance.

## 2. Decision

Unify standalone apps, file viewers, and typed data viewers into one **Stage** primitive:

### 2.1 Typed `Stage::Input` Defines the Trigger
Every Bloomery Stage implements `aethereal_bloomery_stage::Stage` and specifies `type Input: IntoKinds<Kinds: StageInputForm>` (reusing `aethereal_data::IntoKinds`, mirroring `aethereal_bloomery_reactor::ConfigForm`):
- `type Input = ()` (`StageInputSpec::Standalone`): launchable directly with no input (games, sandboxes, studio tools).
- `type Input = CharacterManifest` / `SculptContents` (any `Kind`, zero wrapper -> `StageInputSpec::BlobKind(T::NAME.as_str())`, decoded as `StageInputKind::BlobKind(KindName)` and matched via `ViewerMatcher::Kind(KindKey::name(&name))`): opens any 16-byte ADR-0063 framed blob, self-describing `Envelope<T>` file (such as `ichor.asset.bin` for `CharacterManifest`), directory containing `ichor.asset.bin`, or typed inbox/patch data reference matching `T::KEY` (including `Patch` and `HumanInbox` per Bloomery ADR-0006). Carrying `KindName` in `bloomery.stages` preserves human-readable binary kind badges (`ichor.asset.character_manifest`, `ichor.mesh.sculpt`) across the Files tree, File Stage header, and Settings without stringly-typed bundle matchers.
- `type Input = AnyEnvelope` (`StageInputSpec::AnyEnvelope`): universal fallback opening any self-describing ADR-0063 `Envelope` file, ranked below exact `Kind` matchers so specialized domain viewers (such as `CharacterViewer` and `SculptViewer`) remain default while `KindViewer` serves as both default for all other envelopes and an alternate inspector for specialized envelopes.
- `type Input = Extension<T>` (`StageInputSpec::Extension("wgsl")`): opens unframed raw external or text files matching a validated lowercase extension.

The Rust `Input` type *is* the trigger—there is no separate TOML manifest or stringly-typed trigger list that can drift from the actor's implementation.

### 2.2 Stacked `#[stage(...)]` & `stages!(...)` Subsume `guest!(...)` and Emit `bloomery.stages`
- **Single-stage crates** stack `#[stage(label = "Pong")]` (with optional `input = Type`, `probe_pin`, `helpers(...)`) directly above `#[actor(...)]` on one unified `impl` block—automatically injecting `with(aethereal_bloomery_stage::stage)`, generating `impl Stage`, and expanding `stages!(...)` (zero separate `impl Stage`, `stages!`, or `guest!` calls).
- **Multi-stage `.wasm` crates** pass `bundle = false` on each `#[stage(...)]` block and write one crate-root `stages!(CharacterViewer, SculptViewer; helpers: IchorRenderStage, Performer, Baker);`.
- **Opt-in playback controls (`StagePlayback` protocol via `aethereal.declared`):** `Pause` and `StepFrames` live on an optional `StagePlayback` message/protocol rather than forcing silent no-op defaults onto every stage. A stage that handles `StagePlayback` (games, animated scenes, audio/physics sandboxes) declares it automatically in `aethereal.declared`, and `Desk` renders the `Pause | Rec | +1 | +5 | +30` header controls automatically; static stages (`Code`, `Patch`, `Inbox`, and file/asset viewers such as `Ichor`) simply omit the handler—zero boolean flag that can drift from actual behavior (Bloomery ADR-0007).

Expanding `stages!(...)`:
1. Generates `StageControl` and `Unpin` handlers for every listed stage.
2. Checks at compile time that all listed stages have distinct `actor_kind` names, non-empty labels, and valid `Extension` identifiers.
3. Under `#[cfg(aethereal_guest)]`, expands `aethereal_actor::guest!(...)` over all stages **and** helpers (eliminating separate `guest!(...)` calls) and writes the `bloomery.stages` WebAssembly custom section containing **only** the listed stages (internal helpers are excluded automatically).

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
- **`ViewerBridge` publishes what it offers:** on every move of `stages/active`, `ViewerBridge` publishes each module through `Library::PublishBytes` before offering the stages it declares.
  - Because `Library` refuses publishes until `Code` is published on boot, `ViewerBridge` first asks `Library` for an empty `Defaults` handshake.
  - Each module publishes in its own group so one refused module (e.g. built against an older engine ABI) is logged without blocking any other module.
  - Already-published bundle digests are not re-published, and a newer set loads only after the prior publish completes.
  - At launch `Boot` publishes what it restores only once `ViewerBridge` has published the set (`AwaitStageSet`): a screen a project pins, and a default screen deployed over, each as the last `BuildDeployed` of its kind left it, whatever module its `StagePinned` names. What was deployed last is thus published last, and is the head of every kind it makes, as it was before the restart. A deploy no project pins is restored when it is the last, or still makes a default screen. One that a launch before `DeploysKept` was journaled had put back stays put back.
  - A default screen deployed over, such as the desk, is on trial each time `Boot` publishes it, and in the session that deploys it, as nothing else is left to undo it with. `DeployedScreenTried` is journaled before `Boot` publishes it, and again once the board shows it with something laid out, which is when it stands. `Deploys` folds what came of it. One that faults before it stood is left by the next launch. One that faulted after it had stood, or that `Boot` published and that was not seen to stand, however the program ended, is tried again by the next launch, and left when two launches in a row that ran it ended so: a quit in the first seconds, a power cut, or one fault after hours of use does not cost a desk. A launch where it stood and did not fault clears the count. The launch that leaves it says so and runs the shipped one until another is deployed, or the same one again. `--boot.shipped-guests` starts one launch with what Bloomery ships, and leaves the deploys as journaled.
- **Deployed-only execution:** Live Bloomery tabs run deployed Stages from `StageSet` / `Library` heads (`engine/deployed`). Agents verify unmerged stage builds via `UiSandbox` (Bloomery ADR-0002) before sending a `Patch` to `Human`'s `Inbox`.

### 2.4 One Tab = One Stage Actor Instance
Every open Stage tab owns its own `Screens` pin (`PinName` per tab -> fresh `key = u64` actor instance under `Screens`), whether `Input = ()` or typed/file-backed:
- **Open tab:** `Screens` pins a dedicated actor instance; file-backed stages receive `OpenTarget`, naming their target by mount and path (Bloomery ADR-0004), and again each time its branch moves.
- **Switch tabs:** Backgrounded tabs receive `SetActive(false)` (zero simulation ticks and zero GPU draw passes while keeping live camera, playback, or game state intact in memory); foreground tabs receive `SetActive(true)`.
- **Close tab:** `Unpin` tears down the actor and releases its textures cleanly.
- **Shared heavy GPU resources:** Compiled `ShaderModule`s and pipelines are cached transparently inside `aethereal-render::Renderer` so multiple concurrent stage tabs share GPU compilation cost without sharding actor state.

## 3. Consequences

- One uniform WASM custom-section architecture across all Bloomery guest primitives (`bloomery.programs`, `bloomery.views`, `bloomery.reactors`, `bloomery.stages`, and `bloomery.agents` in Bloomery ADR-0005).
- Compiler-checked `KindKey`s and `KindName`s eliminate external manifest drift and `helper_kinds` blocklists.
- Clean unsharded per-tab actor state with transparent GPU shader/pipeline sharing in `Renderer`.
- Opt-in `StagePlayback` verified via `aethereal.declared` keeps non-animated stages free of dead playback chrome with zero redundant boolean flags.

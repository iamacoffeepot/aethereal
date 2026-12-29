# Bloomery ADR-0005: Sabi Incremental Builds, Source Heads & Release Promotion

- **Status:** Accepted
- **Scope:** Bloomery (`aethereal-chassis-bloomery::runtime::build`, `runtime::source`, `runtime::release`, `aethereal-bloomery-build`)

## Context

Bloomery compiles Rust guest crates into `wasm32-unknown-unknown` modules entirely inside the engine via Sabi (ADR-0071), without shelling out to a host `cargo` or `git` binary at runtime. For interactive live-coding and self-modification to feel fast and safe:
- Builds must avoid recompiling the Rust standard library and core Aethereal SDK crates on every edit.
- Source trees, build outputs, and live deployed code must remain coherent and atomic—never leaving `engine/deployed` pointing at a commit whose modules failed to publish.
- Rollback to the shipped release must work instantaneously even if `engine/main` or a feature branch fails to compile.

## Decision

1. **Journal-backed `Release` genesis & pure-Bloomery source heads (`runtime/release`, `runtime/source`):**
   - At genesis, `Boot` seeds a self-contained `Release` artifact into the journal containing the typed `ReleaseVersion`, the buildable source tree (`TreeArchive` imported as a `bloomery.commit`), shipped standalone `.wasm` programs, shipped UI screen `.wasm` modules, and the default `ReactorSet`.
   - Source history is tracked by four journal head conventions (ADR-0068):
     - `engine/upstream`: immutable commit shipped by the active `Release` (always rollback-safe with zero rebuilds).
     - `engine/main`: canonical accepted source tree.
     - `engine/deployed`: commit whose compiled `.wasm` modules are currently live in `Library`.
     - `branch/<name>` and `project/<id>`: isolated agent feature branches (`branch/desk-*`) and imported `.bloom` project branches (Bloomery ADR-0001).
   - `SourceTools` exposes `list_branches`, `create_branch`, `commit_workspace`, `merge_branch` (fast-forward or three-way `merge_trees` with explicit conflict reporting), and `publish_build`.

2. **Prebuilt Sabi base layer & incremental builds (`runtime/build`):**
   - On launch, `SabiSeed` seeds Sabi's WASI toolchain (`SABI_TOOLCHAIN`) and a prebuilt `wasm32-unknown-unknown` base layer (`BASE_LAYER`) containing `std` and prebuilt SDK crates (the transitive `wasm32` dependencies of `aethereal-bloomery-desk`, and the Ichor crates, named by the seed crate `aethereal-bloomery-sabi-base` and packed by `cargo xtask pack-sabi-base`) into the journal.
   - `plan_crate_graph` constructs the `Cdylib` crate graph for a target `crate_dir` inside a journal tree, linking against `Prebuilt` crates from `BASE_LAYER` so incremental builds compile only the edited crate(s).
   - `BuildTools` exposes `request_build`, `wait_for_build`, and `build_status` (backed by `BuildView` and `BuildDriver` -> `Wasi`), throttling concurrent WASI compilations cleanly so simultaneous agent builds stay responsive without exhausting host memory or CPU.

3. **Three-step atomic deploy & zero-build rollback (`publish_build`):**
   - Deploying a commit executes in three strict phases:
     1. **Coherence:** Verify every named build completed against the exact tree of the target commit (and that `engine/main` is an ancestor when `promote` is set). A deploy naming no builds against the `Release` tree (`engine/upstream`) uses the release's pre-bundled `.wasm` modules directly with zero compilation.
     2. **Atomic Library swap:** Read all target `.wasm` blobs from the journal and submit them to `Library` as one `PublishBytes` group (ADR-0054). If any module fails validation or a live actor refuses migration, the entire swap aborts and no journal head moves.
     3. **Durable head record:** Only after `Library` answers `Published` does `SourceTools` append one journal batch recording `BuildDeployed` and moving `engine/deployed` (and `engine/main` when `promote` is true).

## Consequences

- Agents compile edited guest screens in seconds against the prebuilt `BASE_LAYER` without touching host `cargo` or external toolchains.
- Failed publishes or refused guest upgrades never desynchronize `engine/deployed` from what is actually running in `Library`.
- Rolling back to `engine/upstream` is guaranteed to succeed immediately without invoking Sabi.
- Any new `wasm32` dependency added to `aethereal-bloomery-desk` is picked up automatically by `cargo xtask pack-sabi-base` (and mirrored in `runtime/build/plan/tests.rs` prebuilt fixture tests). A crate that guests may name and the desk does not use is added to `aethereal-bloomery-sabi-base`'s manifest instead.

## Alternatives considered

- **Shelling out to host `cargo` + `git` at runtime:** Rejected because Bloomery must run self-contained without requiring a host Rust/Git installation and must enforce WASI sandbox boundaries on builds (ADR-0071).
- **Moving `engine/deployed` before calling `Library::PublishBytes`:** Rejected because a refused module or guest upgrade would leave journal heads claiming broken code is live.

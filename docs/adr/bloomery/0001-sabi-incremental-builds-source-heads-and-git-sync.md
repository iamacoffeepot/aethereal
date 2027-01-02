# Bloomery ADR-0001: Sabi Incremental Builds, Actor-Owned Source Heads & Git Sync

- **Status:** Accepted
- **Date:** 2026-12-30
- **Scope:** Bloomery (`aethereal-chassis-bloomery::runtime::{build, source, release, git}`, `aethereal-bloomery-build`, `aethereal-bloomery-views`, `aethereal-bloomery-programs`, `aethereal-bloomery-tree`)
- **Depends on:** ADR-0001, ADR-0006, ADR-0054, ADR-0062, ADR-0064, ADR-0067, ADR-0068, ADR-0071

## 1. Context

Bloomery compiles Rust guest crates into `wasm32-unknown-unknown` modules entirely inside the engine via Sabi (ADR-0071), without shelling out to a host `cargo` or `git` binary at runtime. For interactive live-coding, autonomous agents, and self-modification to stay fast and safe:

- Builds must avoid recompiling the Rust standard library and core Aethereal SDK crates on every edit.
- Source trees, build outputs, and live deployed code must remain coherent and atomic—never leaving `engine/deployed` pointing at a commit whose modules failed to publish.
- Rollback to the shipped release must work instantaneously even if `engine/main` or a feature branch fails to compile.
- Every actor owns its own mutable state exclusively (ADR-0001): agents must never hold ambient write authority over `engine/main`, release heads, or another actor's branch.
- Monorepo branches must synchronize cleanly with external Git remotes over HTTPS without external `git` binaries or credential leaks.

## 2. Decision

### 2.1 Journal-Backed `Release` Genesis & Source Head Conventions (`runtime/release`, `runtime/source`)
- At genesis, `Boot` seeds a self-contained `Release` artifact into the journal containing the typed `ReleaseVersion`, the buildable source tree (`TreeArchive` imported as a `bloomery.commit`), shipped standalone `.wasm` programs, shipped UI screen `.wasm` modules, the default `ReactorSet`, the default `StageSet`, and the default `AgentSet`.
- Source history uses four journal head conventions (ADR-0068):
  - `engine/upstream`: immutable commit shipped by the active `Release` (always rollback-safe with zero rebuilds).
  - `engine/main`: canonical accepted source tree owned by `Human` (Bloomery ADR-0006).
  - `engine/deployed`: commit whose compiled `.wasm` modules are currently live in `Library`.
  - `branch/<name>`: isolated actor-owned working branches and per-agent `codeBranch` overrides (Bloomery ADR-0005).
- `SourceTools` exposes `list_branches`, `commit_workspace`, `diff_branch`, `merge_branch` (fast-forward or three-way `merge_trees_with_resolutions` with explicit conflict reporting and resolution actions), and `publish_build`; agents call the `sync_branch` core program (scoped strictly to their `owned_branch`) to commit pending workspace edits, merge `engine/main` or another head, resolve conflicts, and rebind their live workspace to the merged tree.

### 2.2 Actor-Owned Branches (`OwnedBranch` Capability)
- Every agent session receives an immutable, journal-staged `OwnedBranch` (`{ branch: Symbol, base: Symbol }`) bound into a hidden session slot (`OWNED_BRANCH_SLOT = "owned_branch"`) via `SessionBuilder::bind_input`—completely omitted from the LLM's JSON tool schema and unforgeable by the model.
- Both guest tool programs and host `SourceTools` enforce one uniform rule before staging any `Journal::Append`:
  - **Allowed:** reading, diffing, and linking *from* any branch; committing, linking, or merging *into* `owned.branch`; producing a typed `Patch` diffed against `owned.base` for delivery to `Human`'s `Inbox` (Bloomery ADR-0006).
  - **Refused:** mutating any branch other than `owned.branch` (`engine/main`, `engine/deployed`, `engine/upstream`, another agent's branch, or arbitrary static branch names) and minting unowned branches via `create_branch`.
- Canonical and release branches (`engine/main`, `engine/deployed`) are owned exclusively by `Human`; only trusted human/host actions (`owned_branch: None`) advance them.

### 2.3 Prebuilt Sabi Base Layer & Incremental Builds (`runtime/build`)
- On launch, `SabiSeed` seeds Sabi's WASI toolchain (`SABI_TOOLCHAIN`) and a prebuilt `wasm32-unknown-unknown` base layer (`BASE_LAYER`) containing `std` and prebuilt SDK crates (the transitive `wasm32` dependencies of `aethereal-bloomery-desk` and Ichor crates named by `aethereal-bloomery-sabi-base`, packed by `cargo xtask pack-sabi-base`) into the journal.
- When launched against a local workspace (`--boot.source-dir` or `--sabi.source-dir`) with an embedded Sabi toolchain, `SabiSeed` spawns `BaseRepacker` to detect stale workspace `wasm32` SDK libraries or `GUEST_ABI_HASH` drift via `<bundle>.sources.toml`'s `[repack]` recipe, incrementally recompile only the minimal dirty topological closure through `Wasi` (`analyse.wasm` + `emit.wasm`) with live `BootSplash` progress, preserve all untouched third-party crates, procedural macros, and upstream libraries byte-for-byte, and atomically replace both the `WRB1` bundle and `.sources.toml` before seeding—refusing with a crisp `cargo xtask pack-sabi-base` diagnostic whenever a procedural macro, direct `build.rs` `OUT_DIR` crate, manifest, or third-party lock entry changed.
- `plan_crate_graph` constructs the `Cdylib` crate graph for a target `crate_dir` inside a journal tree, linking against `Prebuilt` crates from `BASE_LAYER` so incremental builds compile only the edited crate(s).
- `BuildTools` exposes `request_build`, `wait_for_build`, and `build_status` (backed by `BuildView` and `BuildDriver` -> `Wasi`), throttling concurrent WASI compilations cleanly so simultaneous agent builds stay responsive without exhausting host memory or CPU.
- Build artifacts are content-addressed by source tree + crate target digest, allowing unmodified agent subtrees sharing a `codeBranch` or `engine/main` to reuse one compiled `.wasm` blob (Bloomery ADR-0005).

### 2.4 Three-Step Atomic Deploy & Zero-Build Rollback (`publish_build`)
Deploying a commit executes in three strict phases:
1. **Coherence:** Verify every named build completed against the exact tree of the target commit (and that `engine/main` is an ancestor when `promote` is set). A deploy naming no builds against `engine/upstream` uses the release's pre-bundled `.wasm` modules directly with zero compilation.
2. **Section inspection & atomic `Library` swap:** Read all target `.wasm` blobs from the journal and inspect `aethereal.declared` alongside all Bloomery custom sections (`bloomery.stages`, `bloomery.agents`, `bloomery.views`, `bloomery.reactors`, and `bloomery.programs`). Any malformed section refuses the deploy before mutating `Library` or `Journal`. Modules declaring actors (including `#[stage]` and `#[agent]` modules, or modules carrying no recognized Bloomery section) are submitted to `Library` as one `PublishBytes` group (ADR-0054); pure view, reactor, and program bundles skip `Library` cleanly. If any actor module fails validation or a live actor refuses migration, the entire swap aborts and no journal head moves.
3. **Durable head record:** Only after `Library` answers `Published` (or is skipped for pure non-actor bundles) does `SourceTools` append one atomic journal batch recording `BuildDeployed`, moving `engine/deployed` (and `engine/main` when `promote` is true and it has not moved since the coherence check), and advancing every affected section head (`ACTIVE_STAGES`, `ACTIVE_AGENTS`, `ACTIVE_REACTORS`, `RELEASE_HEAD`, and `ProgramBundleUpgraded`).

### 2.5 Git Smart HTTP Remote Sync (`GitBridge`)
- Any syncable branch head (`engine/main`, `branch/*`, `project/*`) can optionally bind to a Smart HTTP Git remote (`GitRemoteConfig`, persisted via `GitRemoteConfigured` / `GitRemoteRemoved` / `GitSynced`, folded by `GitView` (`bloomery.git`), and observed reactively by `Desk` via `Watched<GitView>`) and pull/push directly through `path::<GitBridge>(())` (`aethereal-bloomery-git`) and `aethereal-bloomery-tree::git::remote` (`git-http`) with zero external `git` binary and zero `StageBus` proxy.
- Remote URLs carrying embedded credentials (`user:token@`) and unattributed session identities (`session N` / `@aethereal.invalid`) are refused; authentication references an `aethereal-secrets` key name over HTTPS alone (`SecretAuth`, ADR-0067).
- Each remote configures an explicit `GitLinkPolicy` (`Refuse`, `Materialize`, or `Skip`) governing how cross-branch `Node::Link(BranchLink)` entries export to Git, surfaced alongside quiet `Pull` / `Push` / `Configure` controls in Desk's `Files` panel. Pushing to a remote is strictly human-initiated.

## 3. Consequences

- Agents compile edited guest crates in seconds against the prebuilt `BASE_LAYER` without host `cargo` or `git`.
- Branch isolation is capability-enforced at the host seam rather than relying on prompt discipline or brittle prefix ACLs.
- Failed publishes or refused guest upgrades never desynchronize `engine/deployed` from what is running in `Library`, and rolling back to `engine/upstream` requires zero compilation.
- Any new `wasm32` dependency added to `aethereal-bloomery-desk` is picked up automatically by `cargo xtask pack-sabi-base` (and mirrored in `runtime/build/plan/tests.rs`); crates guests may name that `Desk` does not use are added to `aethereal-bloomery-sabi-base`'s manifest instead.

## 4. Alternatives Considered

- **Shelling out to host `cargo` + `git` at runtime:** Rejected because Bloomery must run self-contained without requiring a host Rust/Git installation and must enforce WASI sandbox boundaries on builds (ADR-0071).
- **Moving `engine/deployed` before calling `Library::PublishBytes`:** Rejected because a refused module or guest upgrade would leave journal heads claiming broken code is live.

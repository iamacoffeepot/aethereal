# Bloomery ADR-0008: Unified Project Workspace, Runnable File Tabs & Actor-Owned Branches

- **Status:** Accepted (amended by [Bloomery ADR-0009](0009-typed-stages-wasm-section-and-stage-set.md): in-repo runnable apps and viewers unify under typed `Stage`s declared in `bloomery.stages` and deployed via `StageSet`, retiring `bloom.toml` overloading)
- **Date:** 2026-12-30
- **Scope:** Bloomery (`aethereal-bloomery-views`, `aethereal-bloomery-programs`, `aethereal-bloomery-reactors`, `aethereal-bloomery-desk`, `aethereal-chassis-bloomery`)
- **Depends on:** ADR-0001, ADR-0006, ADR-0062, ADR-0064, ADR-0068, Bloomery ADR-0002, Bloomery ADR-0007

## 1. Context

Bloomery originally grew around a game-editor metaphor where every project unconditionally hosted a permanent `"Stage / Canvas"` center tab, global transport buttons (`Play`, `Pause`, `Step`, `Record`), and a `"Blank stage · Ready to build"` onboarding card — even when a project held code, shaders, audio, sculpts, or multiple runnable apps.

With **Actor-Routed Typed File Viewers & Semantic Pinning** (Bloomery ADR-0007), Bloomery's primary human loop is inspecting files through actor-rendered views and communicating intent to agents over the Markup Canvas (`:pin_N:`) and Chat. A runnable app or game is itself just a presentation of a `bloom.toml` file mounted on `CorkBoard`, not a privileged special case baked into every project.

At the same time, Aethereal's core principle (`ADR-0001`) is that **every actor owns its own state exclusively and coordinates only through mail**. Giving agents implicit write access to shared branches (`engine/main`, `project/*`, or other agents' branches) violates that principle and forces brittle branch-prefix ACLs.

## 2. Decision

Unify Bloomery Studio around four principles — applying `ADR-0001` consistently from engine actors all the way up to agents, branches, and the human operator:

### 2.1 One Mono-Repo Tree & Projects as Pure Organizational Sugar
- Bloomery's Merkle Journal stores **one shared mono-repo tree (`engine/main`)** rather than separate per-project filesystems. Every agent's branch is a zero-copy fork of that mono-repo, so an agent can edit assets, shaders, and crates together in a single atomic commit and submit one clean pull request.
- A **Project** is pure workspace organization sugar over that mono-repo — grouping the open tabs, files, agents, swarms, and viewer preferences you care about together.
- Projects are **not** branch owners or branch-name prefixes, and a project does not need a runnable stage (a project may contain 0, 1, or N runnable `bloom.toml` apps, pure assets/sculpts, docs, or linked files).
- Renaming or reorganizing projects never touches branch names or write permissions.

### 2.2 Actor-Owned Branches (`OwnedBranch`) & the Human Review Mailbox
- **One agent = one owned branch:** Every agent and Swarm worker session receives an immutable, journal-staged [`OwnedBranch`](crates/aethereal-chassis-bloomery/guests/views/src/branch.rs) (`{ branch: Symbol, base: Symbol }`) stored in a hidden session slot (`OWNED_BRANCH_SLOT = "owned_branch"`).
- Every branch-mutating agent tool (`submit_patch`, `manage_git_links`, Swarm's `commit_workspace`) binds `owned_branch: Ref<OwnedBranch>` via `SessionBuilder::bind_input` — completely omitted from the LLM's JSON tool schema and unforgeable by the model.
- Both guest tool programs and host [`SourceTools`](crates/aethereal-chassis-bloomery/src/runtime/source/mod.rs) enforce the same single rule before staging any `Journal::Append`:
  - **Allowed:** reading and linking *from* any branch; committing, linking, or merging *into* `owned.branch`; submitting `owned.branch` to Review diffed against `owned.base`.
  - **Refused:** mutating any branch other than `owned.branch` — regardless of its name (`engine/main`, `engine/deployed`, `engine/upstream`, `project/*`, another agent's branch, or any arbitrary static branch name) — and minting arbitrary unowned branches via `create_branch`.
- **Coordination happens by mail:** To change something owned by another agent, an agent sends mail / delegates to the owning agent (or spawns a new agent that owns its own branch).
- **The human is an actor in the same model:** Canonical/release branches (`engine/main`, project heads) are owned by the human operator; the **Review Queue** is the human's mailbox (`submit_patch` lands diffs there, and only trusted human/host actions with `owned_branch: None` move canonical branches).
- Clean agent sessions fork from `engine/main` (retaining a temporary fallback to an existing legacy `project/<id>` head only until `.bloom` imports write directly into mono-repo directories).

### 2.3 Pure Closable Instanced Center Tabs + Calm Empty Workspace
- Remove the forced permanent `Stage / Canvas` tab from `LensStrip`. Every Center Tab — opened files, `asset.json` bundles, runnable `bloom.toml` apps, swarms, reviews, popped-out agents, and agent history — is a closable instanced tab with `min_width` and horizontal scrolling.
- Every project starts with 0 open tabs and renders a quiet **Empty Workspace** center surface (`StageLens::Empty`) when 0 tabs are open (project title + restrained `1px` neutral hairline quick actions such as `Open Files` and `Run <app>` when a runnable `bloom.toml` exists), retiring the legacy `"Blank stage · Ready to build"` game-builder card.
- Importing a `.bloom` bundle or completing an app build auto-opens/focuses that runnable app tab so playable projects remain 1-click immediate.

### 2.4 Runnable `bloom.toml` Apps Are Tabs with Contextual `42px` Header Controls
- A runnable app/game/demo declared in `bloom.toml` (root or nested subdirectory) runs on `CorkBoard`'s `Board` layer under the exact same `42px` header + `1px` rim (`43px` cutout) and Markup Canvas + `:pin_N:` + Chat pipeline as file viewers.
- Runtime transport controls (`Play / Fullscreen`, `Pause / Resume`, `Step`, `Record`, stage actions, and `"View as: App ▾"` <-> `"Text / Code"` raw `bloom.toml`) live inside the runnable App tab's `42px` header bar — never cluttering code, doc, sculpt, or character tabs or the studio titlebar.
- `Files` recognizes directories containing `bloom.toml` (runnable app) and `asset.json` (typed asset bundle) with a quiet inline `Run` / `Open` action while keeping the folder chevron to expand and inspect raw files inside.

## 3. Phased Delivery

- **Phase A (this PR):** ADR-0008 + authoritative `OwnedBranch` enforcement across `aethereal-bloomery-views`, `aethereal-bloomery-programs`, `DeskReactor`, `Swarm`, and host `SourceTools`, plus project-head seeding for clean agent sessions.
- **Phase B:** Remove the permanent `Stage / Canvas` tab, add the calm `Empty Workspace` center surface, move runtime controls (`Play / Pause / Step / Record` / stage actions) into the runnable App tab's `42px` header bar, and auto-open runnable tabs on `.bloom` import/build.
- **Phase C:** First-class `Files` tree recognition for `bloom.toml` runnable apps and `asset.json` bundles, supporting 0, 1, or N runnable apps per project opened as closable tabs directly from `Files`.

## 4. Verification Criteria

- An agent or Swarm worker can commit, merge *into*, and link *onto* strictly its own `owned.branch` (while reading/linking *from* any branch), and is hard-refused from mutating `engine/main`, `project/*`, another agent's branch, any arbitrary static branch name, or calling `create_branch` — enforced both in guest programs and authoritatively in host `SourceTools`.
- `OWNED_BRANCH_SLOT` is bound as a hidden session slot and never appears in the LLM's exposed tool JSON schema.
- Closing all tabs in any project lands on the calm Empty Workspace surface with zero phantom `Blank stage` tab, and runtime controls appear strictly in runnable App tab headers.

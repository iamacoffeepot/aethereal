# Bloomery ADR-0001: `.bloom` Single-Project Bundles

- **Status:** Partially Superseded (`.bloom` archive bundles, `aethereal-bloomery-bundle`, `bloom.toml` packaging, Desk's `Export` tab, and the `Import .bloom` modal are retired in favor of monorepo Git remotes and [Bloomery ADR-0009](0009-typed-stages-wasm-section-and-stage-set.md) `bloomery.stages`; section 4 `GitBridge` Smart HTTP remote sync remains active)
- **Scope:** Bloomery (`aethereal-chassis-bloomery`, `aethereal-bloomery-desk`)

## Context

Bloomery projects are sandboxed WebAssembly guest actors paired with editable Rust source trees compiled via Sabi. Sharing a Bloomery project or app today requires manually copying a workspace directory and building it from scratch. People need a single portable file format (`.bloom`) they can send, double-click, drag into Bloomery, inspect before running, play immediately, and fork/edit with Bloomery's agent and patch queue.

## Decision

1. **Single-project hybrid `.bloom` format (`aethereal-bloomery-bundle`):**
   - A `.bloom` file starts with the 8-byte magic header `BLMBNDL\x01`, followed by a zlib-compressed ADR-0002 `Plain` payload (`WireBloomBundle`) unpacked within an explicit byte ceiling (`256 MiB` default).
   - Every bundle carries a validated `BloomManifest` (`id`, `title`, `description`, `author`, `version`, `min_bloomery_version`, `mode`, `entry: { pin_name, actor_kind, layer }`, `crate_dir`, optional `thumbnail_svg`).
   - Three explicit modes are supported:
     - **`Hybrid` (default):** carries both the compiled `wasm32-unknown-unknown` guest `.wasm` (with BLAKE3 `Digest` integrity verification) and the project's `TreeArchive` source snapshot. Opening runs the app immediately without waiting for Sabi and also mounts the source into a project branch for live editing.
     - **`PlayOnly`:** carries manifest + compiled `.wasm` only (smaller, non-remixable distribution).
     - **`SourceOnly`:** carries manifest + `TreeArchive` only (tiny source package compiled by Sabi on open).
   - **Cross-branch Merkle links in `TreeArchive`:** `export_archive` defaults to slim mode (`ArchiveLinks::PreserveLinks`), preserving `Node::Link(BranchLink)` metadata as `ArchiveEntry::Link` without duplicating linked upstream blobs inside `.bloom` source backups. Standalone distribution can opt into `export_archive_with_links(..., ArchiveLinks::MaterializeLinks)` to inline linked subtrees and leaf blobs as self-contained regular files.

2. **Compiler-enforced static capability audit (`aethereal.declared`):**
   - Before instantiating or executing any code in a `.bloom` bundle, the host validates the `.wasm` binary via `wasmparser`, checks that its `aethereal.abi` section holds the host's own guest ABI hash (ADR-0015), checks the required Aethereal guest exports, decodes the compiler-generated `aethereal.declared` custom section via `aethereal_actor::section::read`, verifies `manifest.entry.actor_kind` is actually declared, and classifies every declared host dependency (`Depended`) into `CapabilityTier::Standard` (UI/stage/render/audio/window/pace) vs. `CapabilityTier::Elevated` (files, journal, network, secrets, processes, library, ACP/MCP).
   - Capabilities are never trusted solely from `bloom.toml` or manifest prose.

3. **Project directory convention (`bloom.toml`) & branch isolation:**
   - Standalone or exported project directories carry a human-editable `bloom.toml` beside their `Cargo.toml` and `src/`.
   - Built-in sample projects (`guests/pong`, `guests/sandbox`) include their own `bloom.toml` manifests and can be packaged into standalone `.bloom` files on demand via `bloomery pack-samples [output-dir]` (defaulting to Bloomery's user `samples/` data directory).
   - Importing a `.bloom` project mounts its source tree on its own journal branch (`project/<id>`), isolated from other projects and from Bloomery's Void shell.

4. **Per-project Git Smart HTTP remote edge (`GitBridge` & Desk Files panel):**
   - Any syncable project or branch head (`project/*`, `branch/*`, `engine/main`) can optionally bind to a Smart HTTP Git remote (`GitRemoteConfig`, persisted via `GitRemoteConfigured` / `GitRemoteRemoved` / `GitSynced`) and pull/push directly through `aethereal-bloomery-tree::git::remote` (`git-http`) with zero external `git` binary.
   - Remote URLs carrying embedded credentials (`user:token@`) and unattributed session identities (`session N` / `@aethereal.invalid`) are refused; authentication references an `aethereal-secrets` key name over HTTPS alone (`SecretAuth`).
   - Each remote configures an explicit `GitLinkPolicy` (`Refuse`, `Materialize`, or `Skip`) governing how cross-branch `Node::Link(BranchLink)` entries export to Git, surfaced alongside quiet `Pull` / `Push` / `Configure` controls in Desk's `Files` panel.

## Consequences

- `aethereal-bloomery-bundle` compiles cleanly for both `wasm32` (vocabulary & wire types for Desk UI) and native hosts (`inspect` and `fs` features) with zero new third-party dependencies.
- Bloomery ADRs live under `docs/adr/bloomery/` so Bloomery can move cleanly into its own repository without entangling core Aethereal substrate ADRs.

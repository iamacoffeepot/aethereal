# ADR-0068: Mobius Trees, Annotated Head Moves, and the Git Edge

- **Status:** Proposed
- **Date:** 2026-12-05

## Context

`aethereal-mobius-journal` (ADR-0063) provides the append-only ledger of typed events and content-addressed BLAKE3 artifacts (`Blob`, `Text`, `Ref<K>`, `Head<K>`, `HeadMoved`, `Heads`, `Batch`, `Stage`, `Append`, `ReadArtifact`, `ReadEntries`), and explicitly leaves higher-level structures — directory trees, workspace runs, and versioned source histories — to crates above it. `aethereal-mobius-program` (ADR-0064) and `aethereal-mobius-reactor` (ADR-0065) compile `#![no_std]` WebAssembly programs, views, and reactors over `aethereal-mobius-journal` with `default-features = false`.

Meanwhile, `aethereal-git` (ADR-0057) is a standalone native capability that serves a bare disk repository over Smart HTTP through `git http-backend` for hub container sessions. It has no connection to `Journal`.

Mobius — the Journal, View, Reactor, and Program system — needs:

1. **Content-addressed directory trees** inside the Journal that `#![no_std]` programs, views, reactors, and future container workspaces can read, diff, and transform purely by `Ref<Tree>` without host paths, mutable working directories, or Git internals.
2. **A minimal, first-principles commit model** so lines of work can branch, merge, revert, reset/amend, and carry human or agent intent — tuned for `Journal` rather than retrofitting Git's object format, SHA-1 hashing, packfiles, or `.git/index` into Mobius.
3. **Git compatibility at the edge** so source trees and Mobius revisions can be imported from and exported to standard Git repositories (including bare repositories served by `aethereal-git` and upstream GitHub remotes), letting existing developer tools (`git`, editors, pull requests) operate over Mobius work without forcing Git concepts into the Journal.

All text types in `Plain` kinds follow ADR-0062 (`Str` and `BoundedStr<N>` in `aethereal-data`), keeping short strings inline without heap allocation and allowing every type in the model to cross both `Journal` and `Actors` boundaries.

## Decision

### 1. Crate naming and layout: `aethereal-mobius-tree`

Mobius subsystems use the `aethereal-mobius-{library}` naming convention. This ADR introduces one crate, **`crates/aethereal-mobius-tree`**, split along the same `#![no_std]` / host feature seam as `aethereal-mobius-journal`, `aethereal-mobius-program`, and `aethereal-mobius-reactor`:

- **Core (`default-features = false`, `#![no_std]`, `#![forbid(unsafe_code)]`):** depends only on `aethereal-data`, `aethereal-mobius-journal` (`default-features = false`), and `unicode-normalization` (`default-features = false`). Holds `Name`, `TreePath`, `SymlinkTarget`, `Node`, `Tree`, `Commit`, pure tree operations, structural tree diff, and commit ancestry / merge-base. Compiles for native hosts, `wasm32-unknown-unknown` browser hosts (ADR-0001), and `wasm32` program/reactor guests.
- **`git` edge module (`feature = "git"`):** lives inside `aethereal-mobius-tree` as `aethereal_mobius_tree::git`. Pure Git plumbing parsers and formatters build on every target (including `wasm32-unknown-unknown`); native OS `git` subprocess execution and checkout materialization are gated to native targets. `aethereal-git` (ADR-0057) remains untouched and uncoupled from Mobius.

### 2. Content-addressed directory trees (`mobius.tree`)

A directory is a canonical map from validated entry name to typed node:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.tree")]
pub struct Tree {
    pub entries: BTreeMap<Name, Node>,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.tree.node")]
pub enum Node {
    File(Ref<Blob>),
    Executable(Ref<Blob>),
    Symlink(SymlinkTarget),
    Directory(Ref<Tree>),
}
```

- **Reuse of `aethereal_mobius_journal::Blob`:** regular files and executables cite `Ref<Blob>` directly. Large imports stage blobs ahead of a `Batch` via `Journal::Stage(StagePayload::Bytes)` with automatic content deduplication across trees and branches.
- **Four node kinds, no ambient metadata:** `Directory(Ref<Tree>)` preserves typed Journal citation checks (`Journaled` / `Cite`); `Executable(Ref<Blob>)` preserves the single portable mode bit; `Symlink(SymlinkTarget)` stores its relative target inline so a symlink never aliases a regular file containing the same bytes. Owner, group, timestamps, and other permission bits are dropped by design. Git submodules (`160000` gitlinks) are refused at the Git import edge rather than introducing an uncitable external reference into `Tree`.
- **Entry names (`Name(BoundedStr<255>)`):** 1 to 255 UTF-8 bytes, NFC-normalized (`unicode_normalization::is_nfc`), implementing `Plain`, `Element<B>`, and `Key` (ADR-0062: 32 bytes, zero heap allocation up to 30 bytes). Refuses `/`, NUL, C0/DEL/C1/line-separator control characters, invisible/bidi format characters, `.`, `..`, and `.git` (case-insensitively). Names are unique byte-for-byte; host case-insensitivity and Windows filename restrictions are not imposed because trees are never required to materialize on a host filesystem to be used by Mobius.
- **Paths (`TreePath(BoundedStr<1024>)` and `SymlinkTarget(BoundedStr<1024>)`):** relative, `/`-separated, non-empty, at most 1024 UTF-8 bytes, with no leading `/`, trailing `/`, or `//`. Every `TreePath` segment is a valid `Name` (no `.` or `..`); `SymlinkTarget` allows `.` and `..` segments in addition to `Name`. Both validate at construction and on decode (`DecodeError::Refused`).
- **Empty tree:** `Tree::empty()` is a valid artifact with a deterministic digest.

### 3. Minimal first-principles commits (`mobius.commit`) and `Head<Commit>`

Fundamentally, a commit in Mobius is an **annotated move of a head**. Rather than retrofitting Git's commit fields (SHA-1 OIDs, split author/committer timestamps, timezone offsets, GPG signatures, or raw extra headers) into the Journal, `Commit` holds only the four non-derivable fields required by first principles:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "mobius.commit")]
pub struct Commit {
    pub tree: Ref<Tree>,
    pub parents: Vec<Ref<Commit>>,
    pub message: Str,
    pub author: Option<Str>,
}
```

- **Why a 4-field `Commit` artifact moved by `Head<Commit>` instead of a companion event over `Head<Tree>`:**
  - `Entry::recorded_at_millis` and `Entry::cause` already record timestamp and causal provenance in the Journal — neither is duplicated on `Commit`.
  - A parent pointer cannot use `Ref<Tree>` because `Ref<Tree>` identifies *content*, not a *revision*: reverts, empty commits, and forks can all share the same `Tree` digest, making merge-base and history walks ambiguous.
  - A parent pointer cannot safely use `Seq` because `Seq` is an untyped, log-local `u64` across every event kind in one Journal: `Journal::Append` does not validate `Seq` fields inside event payloads (only `Entry::cause`), and `Seq` numbers do not survive copying history across Journals.
  - `Ref<Commit>` is the one Journal reference primitive that `Journal::Append` validates atomically (`Appended::DanglingRef` / `Appended::KindMismatch`), guarantees cryptographically acyclic by BLAKE3 hashing, and keeps portable across Journals.
  - Making `Commit` a 4-field artifact turns publishing a commit into a single native `Head::<Commit>::move_to(commit)` (`HeadMoved`), with no two-event pairing and no custom branch-table event: `aethereal_mobius_journal::Heads` is already the branch table, `Journal::Append { expect_head }` provides atomic CAS on branch moves, and `Views`/`Reactors` wake up on `HeadMoved` directly.
- **Geometry of head moves:**
  - The Journal timeline (`Seq`) is strictly forward and append-only; no historical commit is ever lost.
  - A `Head<Commit>` cursor supports all four DAG operations cleanly:
    - **Root:** `parents: []`.
    - **Linear advance:** `parents: [prev]`.
    - **Fork:** a new `Head<Commit>` starts at an existing `Ref<Commit>` (or creates a child whose `parents` names it).
    - **Merge:** `parents: [mainline, merged, ...]` (ordered; `parents[0]` is mainline).
    - **Revert vs. reset/amend:** a forward revert sets `parents: [prev]` with an older `tree`; a reset or amend reparents `parents: [earlier]` (or moves `Head<Commit>` directly back to `earlier`), leaving the abandoned revision preserved in the Journal as an unreferenced side-twig.
- **Programs and workspaces stay `Tree`-native:** `Programs` and container workspaces take `Ref<Tree>`, not `Commit`. Callers that only need a tree pass `commit.tree`, and bare `Head<Tree>` remains available whenever history and annotations are unnecessary.

### 4. Pure `#![no_std]` tree and history operations

`aethereal-mobius-tree` provides pure `#![no_std]` algorithms parameterized over minimal read/write store traits (`BlobRead` / `BlobWrite`, `TreeRead` / `TreeWrite`, `CommitRead` / `CommitWrite`, each writer extending its reader) so host actors, CLIs, and WASM `Programs` share one implementation without coupling to `Journal` mail or native I/O. `MemoryStore` implements all six in memory:

- **Tree navigation and mutation:** `lookup(root, path)`, `list(root, dir)` (canonical sorted order), and path-copying spine updates (`write`, `remove`, `move`) that allocate only the ancestor `Tree` nodes along the changed path and preserve unchanged subtree digests.
- **Structural tree diff:** `diff(from, to)` skips subtrees with equal `Ref<Tree>` digests in O(1) and emits canonical path-ordered changes (`Added`, `Modified`, `Removed`).
- **Commit history and merge-base:** ancestor traversal and lowest common ancestor (`merge_base(a, b)`) over `Commit::parents` for 3-way merges and branch range selection (`base..tip`).

### 5. Git compatibility at the edge (`aethereal_mobius_tree::git`)

The Journal holds **no Git types, OIDs, or sync events**. All Git translation lives at the boundary in `aethereal_mobius_tree::git` (`feature = "git"`), delegating packfiles and object storage to Git's own plumbing:

- **Pure plumbing, every target (`core` + `alloc`):** `GitOid` (a full 40-hex SHA-1 or 64-hex SHA-256 name in lowercase, over `BoundedStr<64>`), `GitMode` (the four carried modes), `parse_ls_tree` (`ls-tree -r -t -z` records), `format_mktree` (`mktree -z` records in a `Tree`'s canonical order), `Signature::of_author` (`Commit::author` read as `Name <email>`, or a plain name with `mobius@local`, or `Mobius <mobius@local>` for none), and `git_date` (`recorded_at_millis` as `@<unix_seconds> +0000`: the `@` marks a raw timestamp, without which Git refuses one of fewer than nine digits).
- **Native operations (`not(target_arch = "wasm32")`):** `import_tree`, `import_commit`, `export_tree`, `export_commit`, `export_range`, and `export_diff`, failing with `GitError<E>` over the store's error. Each runs `git -C <repo>` with explicit arguments and no shell, drops ambient repository-location variables (`GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, ...), refuses a revision or ref that `git` would read as an option, and on export sets every `GIT_AUTHOR_*` / `GIT_COMMITTER_*` variable and passes `--no-gpg-sign`, so the ambient user's identity and signing settings never reach an exported commit. Writing a checkout is host-tool file I/O that `Files` (ADR-0032) has no verb for (links, execute bits, arbitrary checkout paths), so that module carries a scoped `clippy::disallowed_methods` allowance.

- **Import (`git → Journal`):**
  - Lists tracked entries of a resolved revision via `git ls-tree -r -t -z` and streams file contents through one `git cat-file --batch`. Untracked files, build outputs, and ignored files are excluded by construction.
  - Maps `100644` → `Node::File`, `100755` → `Node::Executable`, `120000` → `Node::Symlink`, `040000` → `Node::Directory`, and refuses any other mode (including `160000` gitlinks) or invalid `Name`/`SymlinkTarget` naming the offending path.
  - Stages leaf `Blob`s via `Journal::Stage` and builds `Tree` nodes bottom-up in canonical order, returning `Ref<Tree>` (and optionally creating a `Commit` from the Git commit's message and author and moving a `Head<Commit>`).
- **Export (`Journal → git`):**
  - **Range export:** `export_range(base, tip)` writes `commit_range(base, tip)` in topological order onto the Git commit the caller says `base` stands for, keeping forks and the mainline-first parent order of merges; a parent that is neither `base` nor in the range is refused (`GitError::Unexported`) rather than dropped. Blobs, links, and trees shared across one export are written once.
  - **Commit/branch export (bare-repo safe, no working tree required):** given a target Git repository, an optional Git parent OID, a Mobius `Tree` or `Commit` range (`base..tip`), and a target ref, writes blobs, trees, and commits directly through `git hash-object -w --stdin`, `git mktree -z`, `git commit-tree`, and `git update-ref`, populating Git author/committer metadata from `Commit::author`, `Commit::message`, and `Entry::recorded_at_millis` (with sensible defaults when `author` is `None`). Because no working tree is needed, this writes directly into bare repositories (including the repository served by `aethereal-git`) as well as normal checkouts.
  - **Working-tree diff export:** diffs `from: Ref<Tree>` against `to: Ref<Tree>` and applies `A`/`M`/`D` (including execute bits and symlinks) into a local checkout directory: every removal first, deepest first, then every addition, so file↔directory replacements apply cleanly. Every path is joined one plain component at a time and every directory it passes through is checked not to be a link or a file, so nothing is written or removed outside the checkout; nothing is made over an untracked file, and a removed directory that still holds untracked files stays, as Git leaves it.

## Consequences

- **One clean primitive for Mobius:** `Tree` and the 4-field `Commit` become the shared vocabulary for future `aethereal-mobius-tar` / `aethereal-mobius-workspace` (Docker runs over `Ref<Tree>`) and Mobius LLM `tree.*` `Programs`, with zero Git complexity inside the core.
- **`Journal` invariants do the heavy lifting:** citation integrity (`Ref<Blob>`, `Ref<Tree>`, `Ref<Commit>`), acyclicity, reflog history (`HeadMoved`), atomic branch CAS (`Append { expect_head }`), timestamps (`recorded_at_millis`), causal lineage (`Cause`), and reactive wakeups (`Listen` / `Advanced`) all come straight from ADR-0063 with zero changes to `aethereal-mobius-journal`.
- **Intentional non-goals for v1:**
  - Historical Git author/committer timestamps, timezone offsets, GPG signatures, and lossless Git SHA-1 round-tripping are intentionally omitted from `Commit`; exported Git commits receive fresh Git OIDs rooted on the caller's chosen Git parent.
  - Files exceeding `JournalSettings::most_artifact_bytes` (64 MiB default) and Git submodules (`160000`) are refused cleanly at import.
  - Branch deletion/archival and automated background Git mirroring are deferred until a Mobius reactor needs them; both layer cleanly on top without changing `Tree` or `Commit`.
- **New dependency:** `unicode-normalization` (MIT / Apache-2.0, `default-features = false`, `#![no_std]`) in `aethereal-mobius-tree` for NFC validation of `Name`.

## Alternatives considered

- **Full Git object database inside the Journal (lossless SHA-1, packfile v2 codec, Smart HTTP server over Journal):** eliminates the bare disk repository in `aethereal-git`, but drags Git's 2005 internals (SHA-1, `OFS_DELTA`/`REF_DELTA` packfiles, raw non-UTF-8 paths, `extra_headers`, `gpgsig`, gitlinks, and an OID reverse index) into Mobius's core before Mobius has Docker workspaces or LLM tools. Can still be layered later if needed without invalidating `Tree`.
- **Trees only, with no `Commit` type (`Head<Tree>` + companion `Committed` event using `parents: Vec<Seq>` or `merged: Vec<Ref<Tree>>`):** `Ref<Tree>` cannot disambiguate reverts, empty commits, or forks; `Seq` is unchecked by `Journal::Append` and not portable across Journals; and pairing two events per commit duplicates what `Head<Commit>` gives natively in one event.
- **Putting the Mobius Git bridge inside `aethereal-git`:** couples the standalone Smart HTTP hub capability (ADR-0057) to Mobius and `Journal`, and forces Mobius tools to pull in `aethereal-http`, `aethereal-tcp`, and `aethereal-tools`.
- **Using `String` instead of `Str` / `BoundedStr<N>`:** violates ADR-0062's `Actors` mail boundary rule and forfeits zero-allocation inline storage for short filenames, paths, and author strings in WASM guests.

## Implementation plan

1. **Phase 1 (`aethereal-mobius-tree` core, `#![no_std]`):** `Name`, `TreePath`, `SymlinkTarget`, `Node`, `Tree`, `Commit`, `TreeRead`/`TreeWrite`/`CommitRead` traits, pure lookup/list/write/remove/move, structural `diff`, and commit ancestry/`merge_base`, verified on native and `wasm32-unknown-unknown`.
2. **Phase 2 (`aethereal_mobius_tree::git`, `feature = "git"`):** pure Git plumbing parsers/formatters + native import (`ls-tree`/`cat-file`), bare-repo commit/branch export (`hash-object`/`mktree`/`commit-tree`/`update-ref`), and checkout diff export, tested end-to-end against real `git` + `MemoryStore` (thin CLI / Journal Vault entry point deferred to a follow-up).

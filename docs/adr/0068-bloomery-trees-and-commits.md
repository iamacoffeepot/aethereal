# ADR-0068: Bloomery Trees, Annotated Head Moves, and the Git Edge

- **Status:** Proposed
- **Date:** 2026-12-05

## Context

`aethereal-bloomery-journal` (ADR-0063) provides the append-only ledger of typed events and content-addressed BLAKE3 artifacts (`Blob`, `Text`, `Ref<K>`, `Head<K>`, `HeadMoved`, `Heads`, `Batch`, `Stage`, `Append`, `ReadArtifact`, `ReadEntries`), and explicitly leaves higher-level structures — directory trees, workspace runs, and versioned source histories — to crates above it. `aethereal-bloomery-program` (ADR-0064) and `aethereal-bloomery-reactor` (ADR-0065) compile `#![no_std]` WebAssembly programs, views, and reactors over `aethereal-bloomery-journal` with `default-features = false`.

Bloomery — the Journal, View, Reactor, and Program system — needs:

1. **Content-addressed directory trees** inside the Journal that `#![no_std]` programs, views, reactors, and future container workspaces can read, diff, and transform purely by `Ref<Tree>` without host paths, mutable working directories, or Git internals.
2. **A minimal, first-principles commit model** so lines of work can branch, merge, revert, reset/amend, and carry human or agent intent — tuned for `Journal` rather than retrofitting Git's object format, SHA-1 hashing, packfiles, or `.git/index` into Bloomery.
3. **Standalone Git import/export at the edge — with zero dependency on an installed `git` binary** — so Bloomery can import trees/commits from and export them to Git remotes (such as GitHub over `aethereal-http` + `Peer::Tls` + `SecretAuth`, ADR-0066/0067) on any host, container, or `wasm32` target without spawning subprocesses or coupling Git concepts into the Journal.

All text types in `Plain` kinds follow ADR-0062 (`Str` and `BoundedStr<N>` in `aethereal-data`), keeping short strings inline without heap allocation and allowing every type in the model to cross both `Journal` and `Actors` boundaries.

## Decision

### 1. Crate naming and layout: `aethereal-bloomery-tree`

Bloomery subsystems use the `aethereal-bloomery-{library}` naming convention. This ADR introduces one crate, **`crates/aethereal-bloomery-tree`**, split along the same `#![no_std]` / optional feature seam as `aethereal-bloomery-journal`, `aethereal-bloomery-program`, and `aethereal-bloomery-reactor`:

- **Core (`default-features = false`, `#![no_std]`, `#![forbid(unsafe_code)]`):** depends only on `aethereal-data`, `aethereal-bloomery-journal` (`default-features = false`), and `unicode-normalization` (`default-features = false`). Holds `Name`, `TreePath`, `SymlinkTarget`, `Node`, `Tree`, `Commit`, store traits (`BlobRead` / `BlobWrite`, `TreeRead` / `TreeWrite`, `CommitRead` / `CommitWrite`, `MemoryStore`), pure tree operations, structural tree diff, and commit ancestry / merge-base. Compiles for native hosts, `wasm32-unknown-unknown` browser hosts (ADR-0001), and `wasm32` program/reactor guests.
- **Tree programs (`feature = "programs"`, §6):** `aethereal_bloomery_tree::programs`, adding only `aethereal-bloomery-program` (`default-features = false`, without the driver), so the programs stay `#![no_std]` and build into `wasm32` program bundles.
- **`git` edge module (`feature = "git"`):** lives inside `aethereal-bloomery-tree` as `aethereal_bloomery_tree::git`. Implemented 100% in pure Rust (`#![no_std]` + `alloc`, `#![forbid(unsafe_code)]`, using `miniz_oxide` for zlib inflate/deflate) with **zero external `git` binary dependency** and full `wasm32-unknown-unknown` compatibility.

### 2. Content-addressed directory trees (`bloomery.tree`)

A directory is a canonical map from validated entry name to typed node:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree")]
pub struct Tree {
    pub entries: BTreeMap<Name, Node>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.tree.link_target")]
pub enum LinkTarget {
    Tree(Ref<Tree>),
    Blob(Ref<Blob>),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.tree.branch_link")]
pub struct BranchLink {
    pub target: LinkTarget,
    pub head: Symbol,
    pub source_path: Option<TreePath>,
    pub follow: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.node")]
pub enum Node {
    File(Ref<Blob>),
    Executable(Ref<Blob>),
    Symlink(SymlinkTarget),
    Directory(Ref<Tree>),
    Link(BranchLink),
}
```

- **Reuse of `aethereal_bloomery_journal::Blob`:** regular files and executables cite `Ref<Blob>` directly. Large imports stage blobs ahead of a `Batch` via `Journal::Stage(StagePayload::Bytes)` with automatic content deduplication across trees and branches.
- **Five node kinds, no ambient metadata:** `Directory(Ref<Tree>)` preserves typed Journal citation checks (`Journaled` / `Cite`); `Executable(Ref<Blob>)` preserves the single portable mode bit; `Symlink(SymlinkTarget)` stores its relative target inline so a symlink never aliases a regular file containing the same bytes; `Link(BranchLink)` mounts a read-only cross-branch Merkle reference (`LinkTarget::Tree(Ref<Tree>)` for a branch root or subdirectory, or `LinkTarget::Blob(Ref<Blob>)` for a single file) whose pinned target is atomically validated by `Journal::Append` (`Cite`) so links can never dangle. Owner, group, timestamps, and other permission bits are dropped by design. Git submodules (`160000` gitlinks) remain refused at the Git import edge rather than introducing an uncitable external reference into `Tree`, while Git export handles `Node::Link` via an explicit `GitLinkPolicy` (`Refuse` by default, or `Materialize` / `Skip`).
- **Cross-branch link semantics:**
  - **Transparent reads:** `lookup`, `list`, `ReadFile`, `ListTree`, `SearchTree`, Sabi build loading, and Desk's File Viewer read through `Node::Link` transparently (`LinkTarget::Tree` behaves like a directory, `LinkTarget::Blob` like a file). A reference is a digest of what it names, so a sound store holds no cycle of links; a walk still follows at most 16 nested links and fails with `TreeError::TooManyLinks` past them, so a corrupt store cannot hold one without end.
  - **Read-only write fence:** `write`, `remove`, `move_entry`, and `EditFile` refuse any mutation at or inside a `Node::Link` with `TreeError::ReadOnlyLink { path, link_path, head }` (`"path '...' is inside read-only link '...' from '...'"`). Links are managed exclusively through `put_link` and `remove_link` (and the runtime `link_branch`, `sync_link`, `unlink_branch`, `list_links` tools), which refuse to descend through an existing ancestor link.
  - **Atomic diff, merge, and archive policies:** `diff` and `merge_trees` treat `Node::Link` as a single atomic leaf entry rather than expanding linked subtrees. `TreeArchive` supports slim (`ArchiveLinks::PreserveLinks`, default, preserving `ArchiveEntry::Link` metadata without duplicating linked blobs) and self-contained (`ArchiveLinks::MaterializeLinks`, inlining linked files) export policies.
- **Entry names (`Name(BoundedStr<255>)`):** 1 to 255 UTF-8 bytes, NFC-normalized (`unicode_normalization::is_nfc`), implementing `Plain`, `Element<B>`, and `Key` (ADR-0062: 32 bytes, zero heap allocation up to 30 bytes). Refuses `/`, NUL, C0/DEL/C1/line-separator control characters, invisible/bidi format characters, `.`, `..`, and `.git` (case-insensitively). Names are unique byte-for-byte; host case-insensitivity and Windows filename restrictions are not imposed because trees are never required to materialize on a host filesystem to be used by Bloomery.
- **Paths (`TreePath(BoundedStr<1024>)` and `SymlinkTarget(BoundedStr<1024>)`):** relative, `/`-separated, non-empty, at most 1024 UTF-8 bytes, with no leading `/`, trailing `/`, or `//`. Every `TreePath` segment is a valid `Name` (no `.` or `..`); `SymlinkTarget` allows `.` and `..` segments in addition to `Name`. Both validate at construction and on decode (`DecodeError::Refused`).
- **Empty tree:** `Tree::empty()` is a valid artifact with a deterministic digest.

### 3. Minimal first-principles commits (`bloomery.commit`) and `Head<Commit>`

Fundamentally, a commit in Bloomery is an **annotated move of a head**. Rather than retrofitting Git's commit fields (SHA-1 OIDs, split author/committer timestamps, timezone offsets, GPG signatures, or raw extra headers) into the Journal, `Commit` holds only the four non-derivable fields required by first principles:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.commit")]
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
  - Making `Commit` a 4-field artifact turns publishing a commit into a single native `Head::<Commit>::move_to(commit)` (`HeadMoved`), with no two-event pairing and no custom branch-table event: `aethereal_bloomery_journal::Heads` is already the branch table, `Journal::Append { expect_head }` provides atomic CAS on branch moves, and `Views`/`Reactors` wake up on `HeadMoved` directly.
- **Geometry of head moves:**
  - The Journal timeline (`Seq`) is strictly forward and append-only; no historical commit is ever lost.
  - A `Head<Commit>` cursor supports all four DAG operations cleanly:
    - **Root:** `parents: []`.
    - **Linear advance:** `parents: [prev]`.
    - **Fork:** a new `Head<Commit>` starts at an existing `Ref<Commit>` (or creates a child whose `parents` names it).
    - **Merge:** `parents: [mainline, merged, ...]` (ordered; `parents[0]` is mainline).
    - **Revert vs. reset/amend:** a forward revert sets `parents: [prev]` with an older `tree`; a reset or amend reparents `parents: [earlier]` (or moves `Head<Commit>` directly back to `earlier`), leaving the abandoned revision preserved in the Journal as an unreferenced side-twig.
- **A move lands only from where it was made.** `HeadMoved` says where a head goes and not where it came from, and `Journal::Append { expect_head }` guards the log's position and not the head's, so a batch sent again at a later position would drop whatever landed on the branch between. Whoever moves a branch from where it pointed (the branch tools, a pull, and the mount of §7) therefore reads the log to its head, which places every head at an exact entry, and appends with that entry as `expect_head`. An append refused as `HeadMoved` reads the log on from there: the batch is sent again when the branch still points where it was made from, and the change made again from the new commit when it does not. A change appended 16 times without landing is refused, saying so. The heads of what is live, `reactors/active`, `bloomery/release`, and `stages/active`, are moved by a deploy the same way, as each such move rewrites a set it read.
- **Programs and workspaces stay `Tree`-native:** `Programs` and container workspaces take `Ref<Tree>`, not `Commit`. Callers that only need a tree pass `commit.tree`, and bare `Head<Tree>` remains available whenever history and annotations are unnecessary.

### 4. Pure `#![no_std]` tree and history operations

`aethereal-bloomery-tree` provides pure `#![no_std]` algorithms parameterized over minimal read/write store traits (`BlobRead` / `BlobWrite`, `TreeRead` / `TreeWrite`, `CommitRead` / `CommitWrite`, plus `MemoryStore`) so host actors, CLIs, and WASM `Programs` share one implementation without coupling to `Journal` mail or native I/O:

- **Tree navigation and mutation:** `lookup(root, path)`, `list(root, dir)` (canonical sorted order), and path-copying spine updates (`write`, `remove`, `move_entry`) that allocate only the ancestor `Tree` nodes along the changed path and preserve unchanged subtree digests. A tree holds no empty directory but its root, as Git holds none: `remove` (and so `move_entry`) prunes each directory it leaves empty, from the one that held the entry up to the nearest that holds another, and a removal of the root's last entry leaves `Tree::empty()`. A file written into new directories and removed again gives back the tree it started from, and a diff never reports a directory emptied by a removal as still there.
- **Structural tree diff:** `diff(from, to)` skips subtrees with equal `Ref<Tree>` digests in O(1) and emits canonical path-ordered changes (`Added`, `Modified`, `Removed`).
- **Commit history and merge-base:** ancestor traversal (`is_ancestor`), lowest common ancestor (`merge_base(a, b)`), and topological range ordering (`commit_range(base, tip)`, and `commits_past(held, tips)`, which reads nothing of `held` or behind it) over `Commit::parents`.

### 5. Standalone pure-Rust Git import and export (`aethereal_bloomery_tree::git`)

Core Bloomery `Tree` and `Commit` artifacts hold **no Git internals** (no SHA-1 hashes, packfiles, or `.git` state). All Git object, packfile, and Smart HTTP translation lives at the edge in `aethereal_bloomery_tree::git` (`feature = "git"` / `feature = "git-http"`), implemented **entirely in pure Rust with zero dependency on an installed `git` binary**. Above the tree crate, `aethereal-bloomery-git` (domain vocabulary, pure `GitFold`, and the direct root `GitBridge`) and `GitView` (`bloomery.git` in `aethereal-bloomery-views`) persist and fold per-head remote configuration and sync audit events (`GitRemoteConfigured`, `GitRemoteRemoved`, `GitSynced`) in the Journal so remote bindings and sync checkpoints survive restarts without ever storing raw Git tokens or passwords (`aethereal-secrets` `SecretName` / `SecretAuth` by vault key name alone):

1. **Git object codec (`git::object`, `#![no_std]` + `alloc`):**
   - Pure-Rust FIPS 180-4 SHA-1 (`#![forbid(unsafe_code)]`) and `GitOid([u8; 20])` with strict hex parsing and formatting.
   - Canonical Git `blob`, `tree` (binary `<octal-mode> <name>\0<20-byte-oid>` sorted in Git's tree order where directories sort with a virtual trailing `/`), and `commit` (UTF-8 headers + message) encoding, decoding, and exact Git SHA-1 hashing (`sha1("<type> <len>\0<body>")`).
   - Bidirectional mapping to Bloomery `Node`, `Tree`, `Blob`, and `Commit`: maps `100644` → `Node::File`, `100755` → `Node::Executable`, `120000` → `Node::Symlink`, `40000` → `Node::Directory`, and refuses `160000` gitlinks, unsupported modes, or invalid `Name`/`SymlinkTarget` naming the offending path.
2. **Packfile v2 codec (`git::pack`, `#![no_std]` + `alloc`, `miniz_oxide`):**
   - **Decode:** parses `PACK` v2 streams, inflates `OBJ_COMMIT`, `OBJ_TREE`, `OBJ_BLOB`, and `OBJ_TAG`, applies Git's `OFS_DELTA` and `REF_DELTA` copy/insert delta reconstruction, verifies the trailing 20-byte SHA-1 pack checksum, and imports a target commit and its full tree into any `BlobWrite + TreeWrite + CommitWrite` store.
   - **Encode:** writes valid `PACK` v2 streams with zlib-compressed `blob`, `tree`, and `commit` objects and trailing SHA-1 checksum from a Bloomery `Tree` or the commits reached from a tip without passing those the remote holds (`commits_past`), preserving mainline-first merge parent order and deduplicating shared objects across the pack.
3. **Smart HTTP wire framing (`git::wire`, `#![no_std]` + `alloc`):**
   - `pkt-line` encoder/decoder (`0000` flush, `0001` delim, 4-hex length framing) and `side-band-64k` channel demultiplexer (pack data, progress, error).
   - `info/refs?service=git-upload-pack` and `info/refs?service=git-receive-pack` ref-advertisement parser.
   - `git-upload-pack` request builder (`want`, optional `deepen 1` shallow fetch, `have`, `done`) and response parser (ACK/NAK + side-band pack extraction).
   - `git-receive-pack` request builder (`<old_oid> <new_oid> <ref>\0report-status` + pack bytes) and `report-status` response parser (`unpack ok`, `ok`/`ng` per ref).
4. **Outbound Smart HTTP client (`fetch` / `push` over `aethereal-http`):**
   - Uses `aethereal-http` + `Peer::Tls` + `SecretAuth` (ADR-0066, ADR-0067) to import commits/trees from and push Bloomery commit ranges to remote Git HTTPS servers (such as GitHub) asynchronously through actor mail — zero subprocesses, zero local `.git` repository, and zero blocking I/O.
   - Lives in `aethereal_bloomery_tree::git::remote` behind the opt-in `git-http` feature (`git` plus `aethereal-actor`, `aethereal-http`, `aethereal-substrate`, `aethereal-tcp`, and the journal's `actor` feature), so program guests build the Git edge without the actor runtime, while native hosts register `GitRemote` directly via `Bootstrap<H>`.
   - `PushGit` accepts `GitLinkPolicy` (`Refuse` default, `Materialize`, or `Skip`) and an optional explicit `GitIdentity` (`name`, `email`) override so `PushRun` materializes linked subtrees/blobs from the Journal when requested and writes cleanly attributed author/committer headers without falling back to unattributed defaults.
   - **A sync names only what it moved.** `GitSynced { remote_oid, bloomery_commit }` pairs the Git commit the remote's ref names after the sync with the Bloomery commit it was read from or written as: the fetched commit for a pull, whether it moved the head, merged, or found nothing new, and the pushed tip for a push. It is never the head's own commit when the remote does not hold it, so the next push sends every commit past the pair.
   - **Each sync keeps the Git names of its commits.** A push writes a commit with the configured identity and the time of the push, so the Git commit does not read back as the Bloomery commit it was written from, and neither names the other. So each `GitSynced` cites, as `SyncedNames::New`, a `GitNames` artifact of every commit it read or sent and its Git name, none of them told before; `GitView` (`bloomery.git`) folds those of each head via `GitFold`, reading each cited `GitNames` artifact inline via `ViewEnv::read`, and keeps them when the remote is configured anew or removed, as a Git name holds wherever it is. Nothing of Git enters `Commit`. There is a name for each commit of a history, so none of this crosses as mail, which an engine reads at most `read_limit` bytes of: a fetch keeps its names in the batch its commits land in and answers the reference, and those a fetch is handed, and a push answers, are blobs. The names are used twice:
     - A pull hands them to `FetchGit`, and a Git commit one of them names is taken as that commit rather than read into another. A commit another added over a pushed one is therefore a child of the commit pushed, and fast-forwards to.
     - A push walks back from the tip and stops at each named commit behind the one the remote's ref names, its base. A merge of a branch that forked before the last sync is sent over the commit it forked from. What is not behind the base is sent, whatever names it has, as a remote whose history was rewritten no longer holds it, and so is a commit behind the base with no name, as it was never sent.
   - **A history synced before names were kept is named by its next pull.** Its events (`SyncedNames::Untold`) name only the commit each sync ended at, and a pull of theirs that found nothing new, or merged, told the head's own commit, which the remote never had: the fold names a pull's commit by where the tracking head `git/remote/<head>` then pointed, which is what the fetch read, and passes over a push that moved nothing to a name already known, so the next push sends what was never sent. The next pull asks `FetchGit` to name the whole history (`Naming::Whole`), reading what is behind the commits named as if none were. Until then a push that reaches a commit behind its base with no name is refused, asking for a pull, as the remote may hold it. A commit pushed then that no sync ended at is read back as another, so one forked from it is sent over a second copy of it.
   - `GitBridge` (`aethereal-bloomery-git`, mounted as a top-level root at `path::<GitBridge>(())`) offers its five tools (`configure_git_remote`, `remove_git_remote`, `git_remote_status`, `pull_git_remote`, `push_git_remote`) to `Tools`, queries `GitView` (`bloomery.git`) on demand through `Reactors` (holding no durable shadow `remotes` map or `Journal::Listen`/`ReadEntries` loop), receives direct `GitAction` messages from UIs (`Desk`) without going through `StageBus`, pushes strictly ephemeral in-flight activity and transient errors (`GitActivitySnapshot`) to direct subscribers (`SubscribeGitActivity` / `UnsubscribeGitActivity`, cleaned up automatically on `Ended`), and fetches into an internal remote-tracking head (`git/remote/<head>`) before fast-forwarding or running a three-way `merge_trees` merge into the target head (refusing cleanly on conflict or non-fast-forward). UI guests such as `Desk` observe durable remote configs and sync history reactively via `Watched<GitView>` (`GitQuery::All`). The root `GitRemote` (`depends(Http, Journal)`) is asked `FetchGit` (answered `FetchedGit`) and `PushGit` (answered `PushedGit`), checks the `RemoteTarget` (repository path, and a secret only over TLS) before anything is dialed, and serves each request with a `#[actor(blocking)]` child run of its own (ADR-0072), `FetchRun` or `PushRun`, on a connection of its own so packfile zlib decode/encode and SHA-1 hashing run off the step barrier; the root keeps the held request, since a held request never crosses mail, and the run tells it the outcome (`FetchFinished` / `PushFinished`). Every failure is a `Plain` `GitRemoteError`.
   - A fetch reads `info/refs?service=git-upload-pack`, resolves its ref (`HEAD` through its `symref`), posts `want` (and `deepen` when the remote advertises `shallow`) with the capabilities the remote advertised, decodes the pack within the root's bounds, imports it as far as the commits `names` has, stages each blob with bounded-concurrency `Stage` asks (up to 64 in flight), and appends every tree (subtrees first), every commit (parents first), and the `Head<Commit>` move with the caller's `Cause` as one `Batch` after `GetHead`, retrying `Appended::HeadMoved` against the head the journal answered up to `max_append_retries`. It sends no `have`s: the journal keeps the Git names of commits, and a remote told of one leaves out the trees and blobs beneath it, whose names it does not keep.
   - A push reads the tip's history as far as the commits the remote holds, then the trees and blobs of the commits it sends, through bounded chunked `ReadArtifacts` batches (up to 64 digests per ask, at most 4 batches in flight), each digest once, exports what is reached from `tip` without passing `base` or one of `names` as one pack, and, unless forced, refuses before sending anything when the remote's ref names other than `git_base_oid` (or exists when there is no base). It posts one `RefUpdate` with `report-status` and reads the report's `unpack` and the ref's `ok` / `ng`.
   - Inbound Git Smart HTTP server support over `Journal` is explicitly out of scope for this ADR and deferred to a later decision.

### 6. Tree programs (`aethereal_bloomery_tree::programs`)

The §4 operations are what an LLM session's tools (ADR-0069) and a reactor's requests most often need, so the crate offers them as first-class **pure Bloomery programs** (ADR-0064) behind the opt-in `programs` feature, rather than each caller wrapping them by hand:

| Program | Name | Input (`bloomery.tree.program.*`) | Result |
|---|---|---|---|
| `ReadFile` | `bloomery.tree.read_file` | `ReadFileInput { tree, branch?, path?, paths?, start_line?, end_line? }` | `ReadFileResult`: for `path`, `File(ReadFileOutput { bytes, total_lines, start_line, end_line, truncated, content })` (`1 | ...` line-numbered slice, bounded to 500 lines / 48 KiB); for `paths` (up to 16), `Files(Vec<FileRead>)`, each file read or refused alone and all sharing the 48 KiB |
| `ListTree` | `bloomery.tree.list_tree` | `ListTreeInput { tree, branch?, path?, recursive?, max_depth?, glob?, max_entries? }` (an empty `path` is the root; direct children alone unless `recursive` or `max_depth` says more) | `ListTreeOutput { entries: Vec<ListedEntry { path, kind: EntryKind }>, total_seen, truncated }` |
| `SearchTree` | `bloomery.tree.search_tree` | `SearchTreeInput { tree, query, path?, glob?, regex?, case_insensitive?, context_lines?, max_matches? }` | `SearchTreeOutput { matches: Vec<SearchMatch>, files_searched, truncated }` |
| `EditFile` | `bloomery.tree.edit_file` | `EditFileInput { tree, path, edit: FileEdit }`, `FileEdit` one of `Write`, `Replace`, `ReplaceLines`, `Batch`, `Move`, `Delete` | `EditFileOutput { new_tree, bytes_written, total_lines }` |
| `DiffTrees` | `bloomery.tree.diff_trees` | `DiffTreesInput { base, target, path?, include_patch?, context_lines?, max_patch_bytes? }` | `DiffTreesOutput { files: Vec<DiffFile>, truncated }` (unified Myers line patches + counts, bounded by `max_patch_bytes`) |
| `CommitLog` | `bloomery.tree.commit_log` | `CommitLogInput { commit, limit?, path? }` (Desk wrapper `bloomery.history.commit_log` accepts `revision` branch head or hex digest) | `CommitLogOutput { commits: Vec<CommitSummary>, truncated }` |
| `ShowCommit` | `bloomery.tree.show_commit` | `ShowCommitInput { commit, path?, include_patch?, context_lines?, max_patch_bytes? }` (Desk wrapper `bloomery.history.show_commit` accepts `revision`) | `ShowCommitOutput { commit, tree, parents, message, author, files, truncated }` |
| `ReadFileAt` | `bloomery.tree.read_file_at` | `ReadFileAtInput { commit, path, start_line?, end_line? }` (Desk wrapper `bloomery.history.read_file_at` accepts `revision`) | `ReadFileOutput` (same bounded `1 | ...` slice as `ReadFile`, taking no workspace slot lock) |

- **Shaped for sessions:** every input is a struct whose tree is a `Ref<Tree>` field, so a session binds it to a slot (`bind_input(field!(EditFileInput::tree), &workspace)`) and the model gives only the rest; `EditFileOutput::new_tree` binds back to the same slot (`bind_output(field!(EditFileOutput::new_tree), &workspace)`). Paths are `TreePath`, which the model writes as a string and the decode checks; text is `Str`. Each program's `DOC` is the tool's description.
- **One implementation:** a program reads the directories its operation walks through its `Env` into a store of what it fetched, then runs the §4 operation itself (`lookup`, `list`, `write`, `remove`, `diff`) over it. `ListTree` (recursive) and `DiffTrees` read a level of their walk in one round trip, and `DiffTrees` never reads a subtree both trees hold by one reference. `TreeChange` is plain data, so a diff's result holds it as it is.
- **Results cite what the journal holds:** `EditFile` stages the file's blob and each directory its spine made new, so `new_tree` is whole in the journal and every other subtree keeps its reference; an edit that leaves the file as it was makes no tree new and stages nothing more. A rewritten file keeps whether it is executable.
- **Failure is a fault:** nothing at a path, a directory or a symbolic link where a file is asked for (or a file where a directory is), contents that are not UTF-8, and a `Replace` whose `old` text is empty, absent, or ambiguous without `replace_all` fail the run with a `FaultError` naming the path and the reason, which a session tells its model as the tool's error. A `ReadFile` miss also says what is nearby: `foo/mod.rs` for an absent `foo.rs` when it is there, and otherwise up to 8 entries of the nearest directory the tree holds. `EditFile` never writes over or deletes a directory as asked, though a `Delete` of a directory's last file removes each directory it leaves empty (§4).
- **Pure:** each is `type Mode = Pure`, so the driver reuses a result for the same program and input (`Memoized`) instead of running it again.
- **Branches are read by sampled wrappers:** a head moves, so a pure program refuses `branch`. Bloomery's bundle carries `ReadFileProgram` and `ListTreeProgram` under the same names, which ask `list_branches` for the branch's tree when a call names one and then run the same read. A session's workspace slot stays at the tree it was opened or last edited at, so a link mounted on a branch after that is seen through `branch`, not through the workspace. The cost is that Bloomery's reads are run again rather than reused, as its `SearchTreeProgram`'s are.

### 7. A branch is a mount of files

What reads and writes files by a mount and a path (ADR-0032) reads and writes a branch the same way, so an artifact made outside the engine reaches a branch without a program written for it. `JournalMount`, a root actor of Bloomery's chassis, speaks `FileMount` for one kind of mount:

```rust
#[kind(name = "bloomery.files.branch")]
pub struct BranchMount { pub branch: Symbol }              // `{ "branch": "branch/assets" }` to `ResolveMount`
```

- **Every source head is read; only `branch/<name>` is written.** `engine/main`, `engine/upstream`, `engine/deployed`, and `project/<id>` move by a merge, a deploy, or a release, so a write or a removal there is `ReadOnly`. A read or a listing of a head that is not set is `Missing`, and the first write of a `branch/<name>` that is not set makes it, with a commit of no parents.
- **Links are followed to read, never to write** (§2). A read, a stat, and a listing go through a `BranchLink` to the same cap every tree operation keeps (`LinksFollowed`); a change at or beneath one is `ReadOnly`. A file is never written over a directory or a symbolic link, and one written again stays executable if it was.
- **A change is one commit, in one batch:** its blob, the directories its spine makes new, the commit, authored `bloomery`, and the head's move. A write that leaves the tree as it was commits nothing. A staged write's parts are held in the mount's memory, up to the most a file holds, and reach the journal only as it is committed, so one discarded leaves no entry and no artifact.
- **A staged write that cannot land is refused as it opens.** `OpenStaged` places the branch's head and looks up its path as a write does, so one at or beneath a `BranchLink` is `ReadOnly`, and one over a directory or a symbolic link `Failed`, before a part of it is streamed. The commit checks again, as the branch may move while the parts are written.
- **A file is as large as the journal keeps.** `JournalMountSettings::from_journal` takes the most a file holds from the journal's `most_artifact_bytes`, which `--journal.most-artifact-bytes` sets, less the 4 bytes a `Blob` counts its own in, so a file the mount takes is never `TooLarge` for the journal. The program reads the journal's settings before it begins the mount, so the mount stands after the roots listed ahead of them.
- **No change overwrites another's.** `BranchView` may be short of the log's head, so the mount reads how far the view has folded, asks it, and reads the head's moves since, which places the head at an exact entry. It appends with that entry as `expect_head`, and one refused as `HeadMoved` is read on from there and, as every move of a branch (§3), made again if the branch itself moved.
- **What a tree does not say, a listing does not make up.** A file whose path is no `FilePath` (ADR-0032), such as one with a space or a letter outside ASCII, is left out of a listing, as nothing could read it here.
- **A stat, a usage query, and a listing read no file.** `StatFile` asks the journal `StatArtifact`, while `ListEntries` and `StatUsage` ask `StatArtifacts` in batches of at most 1024 blobs, so each costs the commit, the trees it walks, and a row for each blob, however large the files are. A file's `modified` is when the journal first kept its blob, as a tree keeps no time: bytes written again, at another path or on another branch, keep the time they were first written at, so it says how old the contents are and not when the path was given them.

**The hub's `read_file`, `write_file`, and `list_mounts` reach it.** Bloomery's root `Tools` offers the three from `aethereal-files`. Its `write_file` is stood up by `HostWriteTool` with `allow_host_path`, so an operator streams a large file of the host into a branch as one commit; `WriteTool` refuses a host path to a `Caller::Scoped`, as an agent's session is. None of the three is in the desk reactor's list of tools, so an agent in Bloomery is offered none of them.

## Consequences

- **One clean primitive for Bloomery:** `Tree` and the 4-field `Commit` become the shared vocabulary for future `aethereal-bloomery-tar` / `aethereal-bloomery-workspace` (Docker runs over `Ref<Tree>`) and the Bloomery LLM tree tools, which `ReadFile`, `ListTree`, `EditFile`, and `DiffTrees` (§6) provide as pure programs, with zero Git complexity inside the core.
- **Standalone with zero external binary dependencies:** Bloomery imports from and exports to Git remotes on any host, minimal container, or `wasm32` target without requiring `git` to be installed and without blocking subprocesses.
- **`Journal` invariants do the heavy lifting:** citation integrity (`Ref<Blob>`, `Ref<Tree>`, `Ref<Commit>`), acyclicity, reflog history (`HeadMoved`), atomic branch CAS (`Append { expect_head }`), timestamps (`recorded_at_millis`), causal lineage (`Cause`), and reactive wakeups (`Listen` / `Advanced`) all come straight from ADR-0063 with zero changes to `aethereal-bloomery-journal`.
- **Intentional non-goals for v1:**
  - Historical Git author/committer timestamps, timezone offsets, GPG signatures, and lossless Git SHA-1 round-tripping are intentionally omitted from `Commit`; exported Git commits receive fresh Git OIDs rooted on the caller's chosen Git parent.
  - Git Smart HTTP server (`git-upload-pack` / `git-receive-pack` serving out of `Journal`) is deferred to a later ADR.
  - Git submodules (`160000`) are refused cleanly at import.
- **Dependencies:** `aethereal-bloomery-program` (`default-features = false`) under `feature = "programs"`; `unicode-normalization` (MIT / Apache-2.0, `default-features = false`) in core; `miniz_oxide` (MIT / Apache-2.0 / Zlib, already in `Cargo.lock`, `default-features = false`) under `feature = "git"`.

## Alternatives considered

- **Shelling out to an installed `git` binary (`ls-tree`, `cat-file`, `hash-object`, `mktree`, `commit-tree`, `update-ref`):** creates an ambient runtime dependency on an external binary (fails wherever `git` is not installed), requires blocking subprocess I/O outside actor turns, and needs a local `.git` repository on disk.
- **Pulling in `gix-*` crates:** brings a large dependency tree and transitive build cost for functionality we only need a focused import/export subset of.
- **Full Git object database inside the Journal (lossless SHA-1, Smart HTTP server over Journal):** drags Git's internal quirks (`extra_headers`, `gpgsig`, non-UTF-8 paths, gitlinks, OID reverse index) into Bloomery's core types.
- **Trees only, with no `Commit` type (`Head<Tree>` + companion `Committed` event using `parents: Vec<Seq>` or `merged: Vec<Ref<Tree>>`):** `Ref<Tree>` cannot disambiguate reverts, empty commits, or forks; `Seq` is unchecked by `Journal::Append` and not portable across Journals; and pairing two events per commit duplicates what `Head<Commit>` gives natively in one event.
- **Using `String` instead of `Str` / `BoundedStr<N>`:** violates ADR-0062's `Actors` and `Journaled` boundary rules, which refuse a `String` at compile time, and forfeits zero-allocation inline storage for short filenames, paths, and author strings in WASM guests.

## Implementation plan

Chunked into focused, reviewable PRs:

1. **Phase 1 (`aethereal-bloomery-tree` core, `#![no_std]` — landed in #894):** `Name`, `TreePath`, `SymlinkTarget`, `Node`, `Tree`, `Commit`, `TreeRead`/`TreeWrite`/`CommitRead`, `MemoryStore`, pure lookup/list/write/remove/move, structural `diff`, and commit ancestry/`merge_base`/`commit_range`.
2. **Phase 2a (Store traits + pure-Rust Git object codec):** `BlobRead`/`BlobWrite`/`CommitWrite` on `store/` & `MemoryStore`, plus `aethereal_bloomery_tree::git::object` (pure-Rust SHA-1, `GitOid`, canonical Git `blob`/`tree`/`commit` encode/decode and Bloomery conversions).
3. **Phase 2b (Pure-Rust Packfile v2 codec):** `aethereal_bloomery_tree::git::pack` using `miniz_oxide` — packfile v2 decode (`OFS_DELTA` + `REF_DELTA` + SHA-1 checksum), packfile v2 encode, and `import_pack` / `export_pack` against Bloomery stores.
4. **Phase 2c (Pure-Rust Smart HTTP framing):** `aethereal_bloomery_tree::git::wire` — `pkt-line`, `side-band-64k` demux, `info/refs` parser, `git-upload-pack` (including shallow `deepen 1`), and `git-receive-pack` + `report-status`.
5. **Phase 2d (Outbound Smart HTTP `fetch` / `push` over `aethereal-http`):** `aethereal_bloomery_tree::git::remote` under the `git-http` feature — the `GitRemote` root with its `FetchRun` and `PushRun` children, connecting `git::wire` + `git::pack` + `git::object` to `aethereal-http` + `Peer::Tls` + `SecretAuth` (ADR-0066/0067) and the journal, with end-to-end tests over scripted TLS wires whose Smart HTTP server the test plays.
6. **Phase 3 (Tree programs):** `aethereal_bloomery_tree::programs` under the `programs` feature — `ReadFile`, `ListTree`, `EditFile`, and `DiffTrees` as pure programs over the §4 operations, with tests over `Run` and end to end on the driver beside the journal.

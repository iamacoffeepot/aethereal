# ADR-0039: Saving, and the store

- **Status:** Accepted
- **Date:** 2026-11-02

## Context

The hub stack's last two slices are a hub that spawns its engines, and one that keeps the files they are spawned from. A hub that may start any program it is told of needs a list of what is allowed, a way to tell two builds of one name apart, and an answer for a binary rebuilt while an engine of it runs. A hub that starts only what was checked in to a store of its own has none of these to settle: a binary is named by the hash of its bytes, so a hash names one build, and the store keeps what a running engine was started from. So the store comes first, and spawning is the next ADR.

What is already decided:

- **`Files` reads in mounts, by a checked path, each request asked of the actor that serves the mount** (ADR-0032: `Files`, `Mount`, `FilePath`, `FileMount`). It planned saving next: mounts that are written, each file written whole by writing a sibling and renaming it over the file, natively, and through the origin private file system (OPFS) in a browser.
- **Work that waits is a job, and what a job needs of its host is a service its capability defines** (ADR-0018: `Job`; ADR-0034: `Running::service`). A native service that blocks does so on threads of its own (ADR-0032).
- **A blob's content hash is BLAKE3** (ADR-0014), which the workspace depends on.
- **A byte array is written in JSON as a hexadecimal string** (ADR-0007), so a 32-byte hash reads as 64 hex digits.
- **A tool is written in the crate it belongs to, and a program lists it** (ADR-0037, ADR-0038: `Tool`, `Toolbox<L, R>`).

The earlier engine's hub kept such a store. Its lessons kept here: binaries are read from a path on the hub's machine, as one is too large for a tool call; a name is a tag that moves to the latest build, with older builds kept until pruned; a byte budget prunes the least recently used, but never one that is named, pinned, or that a running engine was started from (its pin and hold were each added after a binary in use was evicted); and the index is rebuilt from files beside the entries, so names and pins survive a restart. Its check-in ran each binary with `--describe` to learn what it was, and so ran untrusted code to take it in, which its own notes warned of.

## Decision

**`Files` gains mounts that are written, `Save` and `Cache`, staged writes of them in parts, and a `WriteTool`. A new capability, `Store`, in `aethereal-store`, keeps binaries checked in from a path, each named by the BLAKE3 hash of its bytes, under names that move to the latest build, pruned to a byte budget.**

### Saving

```rust
pub struct Save;    // what the program saves: read and written, named `Mount::save()`
pub struct Cache;   // what the program caches: read, written, and evicted, apart from its saves, named `Mount::cache()`

impl Carries<WriteFile> for Files { type Answers = (FileWritten,); }

pub struct WriteFile { pub mount: Mount, pub path: FilePath, pub bytes: Bytes, pub how: Writes }
pub enum Writes {
    Whole,    // as the whole file: a reader sees it as it was, or all of it
    Append,   // after what the file holds, made when missing, and synced before it is answered
}
pub enum FileWritten {
    Written,
    ReadOnly,      // the mount is not written, as `Assets` is not
    Unavailable,   // the host has nowhere to write it
    Failed,        // the host could not write it
}
```

- **A write is asked of the actor that serves its mount, as a read is** (ADR-0032: `FileMount`). Natively a `DiskWorker` writes a sibling of the file and renames it over the file, and makes the directories the path names. A browser's job writes to OPFS, whose writable stream replaces a file whole as it is closed. A reader never sees half a file.
- **An append is the one other way a write lands,** for a file that only grows, such as a log (`Writes::Append`). Natively a worker opens the file to append, making it and its directories when missing, writes, and syncs before it answers; in a browser, OPFS's writable stream keeps the file's data, is moved to its end, and is closed. **It is not all or nothing:** a crash can leave a cut-off tail, so whoever appends frames what it writes and reads back only whole frames.
- **A file's writes land in the order they were asked,** whole or appended. The native host hands each to any of its workers, so two writes of one file in flight at once could land in either order: the older renamed over the newer, though both are answered `Written`. So `Files` runs one write of a file at a time. One asked of a file while another of it runs waits behind it, in the order asked, and is run once the one before it is answered; `Files` keeps each file it is writing with the writes waiting on it. A mount's actor need promise no order of its own, so the order holds whatever serves the mount. A write that actor never answers holds back the writes of its file asked after it.
- **`ReadOnly` is answered in the turn that asks,** with nothing asked of the mount's actor.
- **The bytes are a blob,** as all bytes between actors are (ADR-0042), so handing a write on from `Files` to the mount's actor, and from it to a worker, copies none of them.
- **Each host's settings gain the root of `Save`:** `save`, beside the program, natively, and nothing to set in a browser, whose OPFS is the origin's.
- **`Cache` is written as `Save` is, in a root of its own:** `cache` natively (`files.cache`, `--cache`), and the directory `cache` beside `save` in OPFS. What a program caches it may evict by the thousand, or a host may clear whole, and neither should ever reach a save; and a cache's entries are listed to be evicted oldest first (ADR-0032: `ListEntries`), which a listing that held the saves too would count among them. Each of its writes, removals, and staged writes is a change of its file as a save's is, and a file is its mount and its path, so a file of `Cache` and one of `Save` at the same path are two files, whose changes never wait on each other.
- **`WriteTool`** (`aethereal-files`, behind `tools`) writes a file whole to any mount registered that is written: `write_file { mount: { kind, params }, path, content } -> { bytes_written }`. `Files` resolves the mount (ADR-0032: `ResolveMount`), and one that is not written, as `Assets` is not, is refused before anything is asked to write. Its `content` is one of:
  - **`Text` or `Base64`,** the file itself, up to 256 KiB, landed by one `WriteFile`.
  - **`HostPath`,** a path of at most 4096 bytes on the host that runs the engine, so a file of any size is written with none of its bytes in the call, and so none in an agent's context. A blocking child, `HostReader` (ADR-0072), reads it 512 KiB at a time and lands it as a staged write, asking for each part once the one before is written. The file lands whole or not at all: a read or a part that fails discards the staged write. It reads whatever file the program's own user may, outside every mount, so it is refused unless the program makes the tool with `WriteToolConfig { allow_host_path: true }`, which a `Toolbox` never does, and always for a `Caller::Scoped` (ADR-0037) and on a browser host, which has no such files. It is the one place outside a chassis that opens a file on the disk.

### Staged writes

A file larger than the engine's budget for blobs cannot be written in one `WriteFile`, and one an actor makes over many turns, as a recording is, should not be seen by a reader until it is whole. So a file may be written in parts, staged where no reader sees them, and landed whole or let go of:

```
Files
 └─ Staged:n   a staged write of one file, keyed by the root's count; asked `WritePart` and `CommitStaged`, sent `DiscardStaged`
```

```rust
impl ChildOf for Staged { type Parent = Files; }

impl Carries<OpenStaged>   for Files  { type Answers = (StagedOpened,); }
impl Carries<WritePart>    for Staged { type Answers = (FileWritten,); }
impl Carries<CommitStaged> for Staged { type Answers = (FileWritten,); }
// DiscardStaged is told: it asks for nothing.

pub struct OpenStaged { pub mount: Mount, pub path: FilePath }
pub enum StagedOpened {
    Opened { staged: ActorRef<Staged> },   // holding it is what lets an actor write, commit, or discard it
    ReadOnly,                              // the mount is not written: answered in the turn that asks
    Unavailable,
    Failed,
}
pub struct WritePart { pub bytes: Bytes }   // each part a blob within the budget
pub struct CommitStaged;
pub struct DiscardStaged;
```

- **A staged write is a child of `Files`, as a dialed connection is of `Tcp`** (ADR-0033: `Dialed`). Holding its reference is the authority: there is no table of staged writes to check a number against, and the number that keys it, taken from the root's one count, is what names it to the mount that serves it.
- **A staged write is one of its file's changes,** beside its writes and its removals (ADR-0032: `RemoveFile`). `Files` queues an `OpenStaged` behind the changes of its file asked before it, as it queues a `WriteFile` or a `RemoveFile`, and runs none of the file's changes asked after it until the staged write has ended: committed, discarded, or faulted. So a file's changes, a write whole or appended, a removal, or a staged write, land in the order they were asked: a removal asked while a staged write is open removes what it commits, and a staged write asked while a removal runs makes the file again. Once a staged write's open is answered, `Files` stands `Staged` up beneath it, watches it, and answers the opener. When it ends, `Files` runs the file's next change; one that faulted is discarded first, as it may have left what it held.
- **Its steps are asked of the actor that serves its mount** (ADR-0032: `FileMount`): `MountOpenStaged`, `MountWriteStaged`, `MountCommitStaged`, and `MountDiscardStaged`, each keyed by the staged write's number. `Staged` runs one step at a time: parts are written in the order asked, a commit waits for the parts asked before it, and a part or a commit asked once a commit or a discard has begun is answered `Failed`. A part's blob is let go of once it is written.
- **A part that fails discards the staged write.** It may have left some of its bytes behind, so it is answered with its failure, every part and commit waiting behind it is answered `Failed`, and nothing of it is ever committed: a commit lands every part asked before it, or nothing.
- **A staged write keeps to the actor that opened it,** whatever is registered for its mount since. `Staged` watches that actor too: when it ends, every part and commit not done is answered `Failed`, and the staged write ends, so its file is free.
- **A discard is told, not asked,** so an actor may discard from the turn it closes in, which asks nothing. A part in flight is written first, then the staged write is let go of; once a commit has begun, a discard changes nothing.
- **A staged write whose opener ends is discarded.** `Staged` watches the actor that asked to open it, and is shown at once one that ended before it opened, so a write left open by an actor that faulted or closed never holds its file's other changes for good.
- **Natively, the parts are written to a sibling of the file,** named as a whole write's sibling is and beside the file, so the rename stays on one file system and is atomic. Parts are appended unsynced; the commit syncs the sibling once, renames it over the file, and syncs the directory, as a whole write does. A discard removes the sibling. The mount hands its workers one step of a staged write at a time, in the order asked, whichever workers do them, and keeps the staged writes open as a resource (ADR-0010), so as it ends, or its engine is dropped with no closing turn run, the sibling of each is removed.
- **In a browser, a staged write is one writable stream** on the file in OPFS, each part written to it, closed as it is committed, which lands the file whole, and aborted as it is discarded. OPFS makes a missing file to open a stream on it, so until a staged write of a new file is committed a reader finds it empty, and a discard removes it again. A stream is a value of the page's thread, so the browser's crate keeps each on that thread, the one every job of the page's runner is polled on.

### The store

```
Store        root, singleton, asked at path::<Store>(()); a hub lists it
```

```rust
pub use aethereal_data::Digest;     // BLAKE3 of the bytes: the type a blob's hash is (ADR-0014)

impl Carries<CheckIn>  for Store { type Answers = (CheckedIn,); }
impl Carries<ListStored> for Store { type Answers = (Stored,); }
impl Carries<Pin>      for Store { type Answers = (Pinned,); }
impl Carries<Unpin>    for Store { type Answers = (Pinned,); }
impl Carries<Hold>     for Store { type Answers = (Held,); }

pub struct CheckIn { pub path: String, pub name: StoreName }    // a path on the hub's machine
pub enum CheckedIn {
    Stored { hash: Digest, bytes: u64, fresh: bool },           // `fresh`: these bytes were not already held
    Missing,                                                    // nothing at the path
    NotAFile,                                                   // a directory, a device, or a pipe
    TooLarge,                                                   // past `most_file_bytes`
    Full,                                                       // no room within the budget, after pruning
    Failed,                                                     // the host could not read or write it
}
```

- **Check-in reads any path.** The hub is a program running as its user, and copying a file it is named is what any program does: no root or mount confines it, as none would stop a caller that can already have the user's files read some other way. **The store never gives bytes back:** an entry is listed, pinned, held, and (in the next ADR) spawned, and no ask answers its contents. Two checks keep a check-in well behaved, not safe: only a regular file is read, so a device or a pipe cannot hang it, and one past the setting `most_file_bytes` is refused, so a wrong path cannot fill the disk.
- **The copy is a job only `Store` makes, and the bytes never enter the engine.** `Stock` runs on `Io`, and the native store's service copies the file into the store's directory on threads of its own, hashing as it copies, to a sibling it renames to `entries/<hash>`. Bytes already held are not copied twice: the copy is discarded and the entry kept. A binary of tens of megabytes costs no blob budget and no mail. A browser serves no store, and `Store` is bootstrapped only by the native hosts (ADR-0029).
- **Nothing is run to check a binary in.** An entry records its hash, size, and when it was checked in. What an engine offers is learned once it links, from its `Sheets` (ADR-0038), so the store need not ask the binary.

### Names, pins, and holds

```rust
pub struct StoreName(String);   // checked at decode: 1 to 128 of ASCII letters, digits, `_`, `-`, and `.`

pub struct Stored { pub entries: Vec<Entry> }   // newest first
pub struct Entry  { pub hash: Digest, pub names: Vec<StoreName>, pub bytes: u64, pub pinned: bool, pub held: bool }
```

- **A name never spells a hash:** 64 lowercase hexadecimal digits are refused, so text naming a binary is a hash when it spells one (ADR-0040).
- **A name points at the hash last checked in under it.** A check-in moves its name. A hash that loses its last name stays in the store, unnamed, until it is pruned; so a hash always names one build, and an older build is reached by its hash.
- **A pin keeps an entry from being pruned,** asked by hash with `Pin` and cleared with `Unpin`. A name keeps it too.
- **A hold keeps an entry while its holder lives.** `Hold { hash }` is answered `Held` and watched (`turn.watch` on the asker): when the holder ends, the hold goes. It is what the next ADR's spawner asks before it starts an engine of a hash, so a name moved by a rebuild never prunes a binary that is running. A hold is kept in the root's state, not on disk: a hub's restart ends the engines it ran.

### The budget

- **The store holds at most `most_bytes`** (16 GiB by default). After each check-in it prunes the entries least recently used, checked in or held, that are neither named, pinned, nor held, until it is within the budget. A check-in that cannot fit after pruning is answered `Full`, and its copy discarded.
- Pruning is a job of the store's service, as a check-in is, run by the root with the hashes it chose.

### On disk, and across a restart

```
<root>/entries/<hash>           the bytes
<root>/entries/<hash>.entry     its record: size, when it was checked in and last used, and whether it is pinned
<root>/names                    every name, and the hash it points at
```

- **Each record is written whole,** a sibling renamed over it, as a save is. So a crash leaves the old record or the new one.
- **The root rebuilds its index from the records as it bootstraps,** with a job that reads them, so names and pins survive a hub's restart. An entry without its record, or a record without its entry, is a check-in a crash cut short, and is removed.
- The store's settings are `StoreSettings { root, most_bytes, most_file_bytes }`: `store` beside the program, 16 GiB, and 1 GiB by default.

### The tools

`aethereal-store`, behind `tools`, offers a hub four, listed in its toolbox:

```
check_in { path: String, name: String }   -> { hash, bytes, fresh }
list_stored { limit?, show?, skip? }      -> { entries: [{ hash, names, bytes, pinned, held }], omitted }
pin { binary }                            -> {}        // by a name or a hash (ADR-0040: `Binary`)
unpin { binary }                          -> {}
```

They are the owner's alone: `StoreTools` refuses every other caller (ADR-0037) before it looks the tool up, as `check_in` reads any path the hub's user can, and such a path is the owner's to name.

## Consequences

- **The next ADR's spawner starts only what was checked in,** by hash or by name, so a hub needs no list of the programs it may run, and the agent never names a path to run.
- **A rebuild is a check-in,** under the same name. Engines already running keep their build, held.
- **Check-in executes nothing.** What a binary is, beyond its bytes, is known once it runs and links.
- **The store's bytes are never read back through it.** An ask that answered them would make check-in a way to read any file the hub's user can, and would need this ADR revisited.
- Every host writes two mounts, `Save` and `Cache`, and lists what is written in each beneath a prefix (ADR-0032: `ListEntries`). `Config` is still to come.
- A file larger than the budget for blobs is written as a staged write, in parts that each fit it, and read back with ranged reads, a part at a time (ADR-0032).
- A browser host has no store, as it has no processes to spawn.

## Alternatives considered

- **Check-in confined to roots the hub's settings list.** It would keep ADR-0032's rule that no actor reads a raw host path. Rejected: the hub runs as its user, so a root confines nothing a caller could not reach otherwise, and the store gives nothing back.
- **Bytes through `Files`, as a blob read and written back.** It reuses `Files`, but every binary would need to fit the blob budget and cross the engine as mail. The store's own job copies file to file.
- **Run each binary with `--describe` at check-in.** It tells more before a spawn, but runs untrusted code to take a file in. A linked engine tells what it offers.
- **A name bound to one hash for good.** Nothing changes under a name, but every rebuild needs a new one. A hash already names one build for whoever needs that.
- **Inline bytes over a tool call.** A binary is too large for one.

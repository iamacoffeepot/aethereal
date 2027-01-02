# ADR-0032: Files

- **Status:** Accepted
- **Date:** 2026-10-23

## Context

A program reads files: the assets it ships with, and later what it saves. An actor cannot read one itself. A turn does not block (ADR-0001: a pumped, single-threaded mode in which nothing waits; ADR-0009), and a file read takes as long as the disk or the network makes it. In a browser there is no file to open at all: what a page ships with is fetched from where the page was served, and what it saves goes to the browser's storage, each a promise.

Work that takes time is a job (ADR-0018: `Job`, `Turn::run`): bytes in, bytes out, run by the host outside the steps, and answered as a request is. ADR-0018 names a file read among the work a job is for. But a job a turn may run is work any actor may ask for, and a job that read any path it was given would hand every actor the whole of the host's disk. What an actor reads must be limited to what the program means it to read, and named the same way on every host, so that one actor runs unchanged on a desktop, a headless test, and a page.

The two hosts read differently. A native host reads a directory; a browser fetches a URL, and saves into the origin private file system (OPFS), the browser's storage of directories and files for each origin, writable from a page in every major browser since 2025. A job's code is linked unchanged into each build (ADR-0018), and code for one host does not belong in a crate both build, nor in a guest, which builds for the same machine as the browser (ADR-0001, rule 1).

The earlier engine reached files by mail to one actor that owned named roots (its ADR-0041). It was the right shape, and two of its parts are kept out here: a verb that read a raw host path with no check on who asked, and a check of paths that read only their text.

## Decision

**One capability, `Files`, reads files for every other actor, in the mounts registered with it, by path.** A mount names a set of files, such as `Assets`, and an actor serves it. It is a root actor (ADR-0019), in a crate of its own, `aethereal-files`. An actor asks it, and it answers once the read is done (ADR-0017: `turn.hold`, `turn.answer`):

```rust
turn.to(files).ask(&ReadFile { mount: Mount::assets(), path: FilePath::new("tiles/grass.png")? }, &Loading { tile })?;

#[answer] fn read(&mut self, read: (Answered<FileRead>, Loading), turn: &mut Turn<'_, Self>) -> Result<(), Fault> { .. }   // Tiles'

pub enum FileRead {
    Read { bytes: Bytes },     // the whole file, as a blob (ADR-0014)
    Missing,                     // no file at that path
    Unavailable,                 // the host has nowhere to read it from
    Failed,                      // the host could not read it, or it did not fit the budget for blobs
}
```

- **A mount is a name, never a place.** Every host serves four. `Assets` (`Mount::assets()`) is read-only: the files the program ships with. `Code` (`Mount::code()`) is read-only: the guest modules a program runs (ADR-0054). `Save` (`Mount::save()`) is written (ADR-0039), and so is `Cache` (`Mount::cache()`): what the program caches, read, written, listed with `ListEntries`, and removed as `Save` is, but kept in a root of its own, so a cache that is evicted, or cleared whole, never reaches a save. Neither is listed by `ListFiles`, which lists `Code` alone. What each allows is one value, `MountCapabilities::of(&mount)`, which every host's mounts take. Where a mount's files are is a setting of `Files` on each host (ADR-0028: `#[settings]`), and an actor never learns it.
- **A path is checked when it is read.** `FilePath` is plain data whose decoder refuses a path that is not one or more segments joined by single `/`, each of `A`–`Z`, `a`–`z`, `0`–`9`, `.`, `_`, and `-`, none `.` or `..`, at most 255 bytes a segment and 1024 a path (ADR-0004: a type's decoder holds the rules it adds to its shape). So no path climbs out of its mount.
- **A path keeps its case, and its mount says what case means.** Both cases of ASCII letters are spelled, so a mount that preserves case, as a Merkle source tree or a Linux directory does, addresses and lists a repository's files by their own names: `Cargo.toml`, `README.md`, `LICENSE`, `Makefile`. Two paths that differ only by case are two paths to `Files` and to every mount that tells them apart. A mount over an operating system's directory follows its file system: where that ignores case, as macOS and Windows do by default, both open one file, a write by either replaces it, and a listing gives the one name the file system keeps. `Files` neither folds case nor asks a host whether it does, so there it does not order changes asked by two spellings of one file (ADR-0039). A program that runs on every host spells a file one way and never names two files that differ only by case.
- **The whole file comes back as a blob,** put by what read it (natively a worker, in a browser a job), so its bytes are written once, and a guest's code is a read away from `spawn_from`.

**A file is also read a range at a time,** so one larger than the engine's budget for blobs is read in parts that each fit it. `ReadRange` is a request of its own beside `ReadFile`, so a whole-file read is spelled as it was:

```rust
turn.to(files).ask(&ReadRange { mount: Mount::assets(), path, offset: 0, bytes: 1 << 20 }, &Streaming { track })?;

pub enum RangeRead {
    Read { bytes: Bytes, total_bytes: u64 },   // the bytes of the range the file holds, and how many the whole file holds
    Missing,
    Unavailable,
    Failed,                                    // as a whole read fails, or the range asked more than the budget for blobs
}
```

- **A range is cut back to the file,** by one rule every mount reads it by (`ByteRange::within`): its bytes from `offset`, at most `bytes` of them, none past the file's end. A range that begins at the end or past it reads no bytes and the file's total, which is no failure, so an asker reading in parts stops once its offset reaches the total.
- **A range asking more than the budget for blobs fails before anything is read** (`ByteRange::is_over`), on every host, whatever the file holds of it: a part that could not be put is never read into memory, and an asker learns that its parts are too large, not that its file is. A part that fits is put as a whole file's bytes are, so one the store has no room left for fails as any put does.
- **The mount reads the range alone:** natively, a seek and a read of at most `bytes` on a worker, after the file's metadata says it is a regular file and how long it is; in a browser, an asset or a module is fetched with a `Range` header, answered `206 Partial Content` with a `Content-Range` that says where it begins and the file's total, `416 Range Not Satisfiable` for one that begins past the end, or `200 OK` with the whole file by a server that serves no ranges, whose range is cut from it; and a save is a slice of its OPFS file (`Blob.slice`).

**A file is stated without being read,** so an actor learns whether it is there, how large it is, and when it last changed, before it reads it, or instead of reading it: whether to read a file larger than the budget for blobs in parts, or whether one it read before has changed. `StatFile` is a request of its own beside `ReadFile` and `ReadRange`, allowed of every mount, as a read is:

```rust
turn.to(files).ask(&StatFile { mount: Mount::save(), path }, &Checking { slot })?;

pub enum FileStat {
    Found { bytes: u64, modified: Option<WallTime> },   // how many bytes the whole file holds, and when it last changed
    Missing,                                            // no file at that path, or a directory, as a read of it is
    Unavailable,
    Failed,                                             // the host could not say, or what is there is no file, as a pipe is
}
```

- **A stat reads no bytes,** so it puts no blob, and a file of any size is stated, however much larger than the budget for blobs: the size is what an asker reads its parts against.
- **Its time is the wall clock's** (ADR-0001: `WallTime`), the moment the host's storage says the file last changed, never a time the engine reads. Natively, and for a save in a browser, there is always one. A server need not say when a file it serves changed, so an asset or a module in a browser has one only when the server answers a `Last-Modified` that reads as a date, and `None` is that, not a failure.
- **A stat is no change of its file,** so `Files` runs it at once, beside any change of that file in flight, and it finds the file as it was before that change or as the change left it.
- **Natively,** a `DiskWorker` asks the file's metadata, following a link as a read does, by the rule a ranged read checks a file by: a directory is `Missing`, and anything else that is not a regular file `Failed`, so a pipe is never opened; its size is the metadata's length and its time the metadata's time of change. **In a browser,** a save's OPFS file says its size and its `lastModified`; an asset or a module is asked of the server with a `HEAD` request, which fetches no body: `404` is `Missing`, any other answer but success `Failed`, and its size is the answer's `Content-Length`, with none to read `Failed`. A server that compresses what it serves says the size it sends, which is less than the bytes a read of it is answered, since a fetch decodes what it receives: a program's assets and modules are served as they are, or stated knowing this.

**Each host serves its four mounts from one actor of its own.** `Files` asks it what an actor asked of `Files`, keeps the asker's held request until it is answered, and answers with what the actor did. It speaks `FileMount`, as an actor that serves any other place files are kept does (below), so a host's files are served no differently from a bucket's. It checks what a mount allows again, as an actor that holds it could ask it directly.

**Each host's crate bootstraps `Files` with that actor beside it.** ADR-0029 has a host's crate write the bootstrap of a root that needs the host (`Bootstrap<H>`). That bootstrap begins the actor first (`Bootstrapping::begin_beside`), and then `Files` from a config that names it for each of the four:

```rust
// aethereal-chassis-headless; the desktop's bootstrap is the same call
pub fn bootstrap_files<H: Host>(roots: &FileRoots, cx: &mut Bootstrapping<'_, H, Files>) -> Result<(), Unbuilt> {
    let mount = cx.begin_beside::<DirectoriesMount>(&(), DirectoriesConfig::new(roots, cx.blob_bytes()))?;
    cx.begin(&(), FilesConfig::new(RegisterMount::built_in(mount.protocol())))?;

    Ok(())
}

impl Bootstrap<Headless> for Files {
    const SECTION: &'static str = "files";
    type Settings = FileRoots;                       // assets = "assets", beside the program; readers = 4
    ..
}
```

- **The mounts are in the config, not asked for by mail.** `Files` serves each mount its config names as it begins, and faults when two are of one kind; `FilesConfig::default()` names none. Mail that reaches an actor in one step is ordered by who sent it, so a registration sent as the host bootstraps could arrive after the first ask of a root listed later, which would be answered `Unavailable`. With the config, every root begun after `Files` finds all four served, in its own `begin` too.
- **A program lists `Files` once,** `.root::<Files>()`, and never the actor that serves its host's mounts, which belongs to the bootstrap that begins it.
- **The browser's settings name a URL,** `FileUrls { assets, code }`, `assets` and `code` by default, relative to the page, and `BrowserMount` fetches each file beneath them. Each host's actor is made with the engine's budget for blobs (`Bootstrapping::blob_bytes`), which it refuses a whole file or a range past. The native settings, `FileRoots { assets, save, code, cache, readers }`, name a directory for each mount, `cache` by default for `Cache` (`files.cache`, `--cache`), and how many workers read and write. A browser keeps `Cache` in OPFS beside the saves, in a directory of its own, `cache`, as it keeps the saves in `save`: neither has a setting.
- **A host that does not bootstrap `Files` cannot list it** (ADR-0029), so a program that reads files builds only for the hosts that can read them.

**Natively, `DirectoriesMount` hands each request to a blocking worker** (ADR-0072). It supervises as many `DiskWorker`s, `#[actor(blocking)]` children, as `readers` says, and each does one request a turn on the host's blocking crew (`running.blocking-workers`), where a turn may wait on the disk:

- **A worker has one request at a time.** The mount keeps the rest in the order asked and hands the next to whichever worker answers first, so as many files are read at once as there are workers, a slow one holds up no other, and no request is lost to a worker's bounded inbox. It makes a worker when a request first needs one, and another in place of one that ended, whose request is answered `Failed`.
- **What a mount asks a worker is due `Never`,** whatever its asker's deadline (ADR-0041): a worker is free once it has answered, not once its asker gave up.
- **A read lands in a buffer the worker keeps** (`BlockingTurn::split`, `Pool::buffer`) and is put from there, so a worker that reads files of one size stops allocating (ADR-0042). A file is asked what it is before it is opened, so a pipe never holds a worker, and a read stops one byte past the budget, so a file that grows as it is read never fills memory.

**In a browser, `BrowserMount` runs a job for each request.** What a page does with a file is a promise, which a job on `Io` waits on (ADR-0018) and no turn can. The jobs are private to the browser's crate and reach the page through `Fetching`, a service that crate alone names (ADR-0034), so nothing outside it depends on how a page is asked. As many run at once as are asked.

**What a host cannot do is an answer, never a difference an actor must know of.** Each host answers every request in the same `FileRead`. A native host answers `Missing` for a file that is not there and `Failed` for a read the disk refused; a browser's answers `Missing` for a fetch the server answered 404, and `Failed` for one it could not make.

**`Code`'s modules are listed** (ADR-0054). `ListFiles { mount }` is answered `FilesListed`: `Listed { paths }`, the files directly in `Code` whose names end in `.wasm`, in lower case, sorted, its modules (`Code::modules`), and not the whole tree, since a build directory holds a second copy of each module beneath it; `NotListed` in the turn that asks, for a mount that is not listed; `Missing`, for one with no directory natively or no manifest in a browser; or `Unavailable` or `Failed`, as a read is. Natively a worker reads the directory. A fetch cannot list, so in a browser it fetches `manifest` beneath the URL of `Code`, one path a line, which the page's build writes from the page's `code/` by the same rule (`Manifest`). A listing is one piece of mail, so one past the engine's `read_limit` is answered `Failed`.

**The files of a mount that is written are listed, beneath a prefix, each with its size and when it was last written.** An actor that keeps files it writes, such as a cache of built artifacts it prunes by age and size, or the records of sessions it numbers, must be able to find them without keeping its own list of them beside them, which a crash between a write and the write of the list leaves out of step with the files. `ListEntries` is a request of its own beside `ListFiles`, as `ReadRange` is beside `ReadFile`, so a listing of `Code`'s modules is spelled and answered as it was:

```rust
turn.to(files).ask(&ListEntries { mount: Mount::save(), prefix: Some(FilePath::new("cache")?) }, &Pruning)?;

pub struct FileEntry { pub path: FilePath, pub bytes: u64, pub modified: WallTime }
pub enum EntriesListed {
    Listed { entries: Vec<FileEntry> },   // every file beneath the prefix, however deep, sorted by path
    NotListed,                            // the mount is not written: answered in the turn that asks, with nothing asked of its actor
    Missing,                              // no directory of the mount yet, or the prefix names nothing, or a file
    Unavailable,
    Failed,                               // as a listing of modules fails, or one larger than the engine's `read_limit`
}
```

- **An entry's path is the file's whole path in its mount,** whatever prefix was listed, so it is read, read a range of, or removed as it stands. The entries are in one order on every host, sorted by path, each path once (`FileEntry::in_order`).
- **What a listing walks is what a path can name.** Every host takes each name it finds by one rule (`FileEntry::path_of`): a name that begins with `.` is left out, and so is one whose path no `FilePath` spells, and a directory so named is not walked. So a write's sibling and a staged write's, each named with a leading `.`, are never listed while they are written, and a stray file no path could read neither appears nor fails the listing. A file or a directory removed while it is walked is left out.
- **`modified` is the wall time the host's file system says the file was last written** (ADR-0001: `WallTime`), in milliseconds since the Unix epoch, the epoch when it says one before it. It orders files by age; like any wall time, it may go back when a clock is set back.
- **A listing is one piece of mail, so one past the engine's `read_limit` is answered `Failed`,** and an actor that keeps more files than that lists them a prefix at a time.
- **Natively,** a `DiskWorker` walks the mount's directory, with a stack of the directories still to read: it lists each regular file with its length and its modification time, and neither lists nor follows a link, so the walk never leaves the mount or goes round a loop. **In a browser,** a job walks the mount's directory of OPFS, the saves' or the cache's, from the prefix's handle, iterating each directory's handles (`values()`), and reads each file's `size` and `lastModified`; a browser that refuses its storage answers `Unavailable`.
- **It is a separate request, not a prefix on `ListFiles`.** `ListFiles` lists one level of `Code` by a rule of its own, files ending in `.wasm`, and answers paths alone, from a manifest in a browser; a listing of written files walks the whole tree and answers each file's size and time. One request for both would carry a prefix `Code` ignores and an answer whose sizes and times a module listing has no way to fill from a manifest.

**The total usage of a written mount or prefix is queried without listing every entry.** An actor that displays or enforces storage budgets over a large cache or workspace tree needs the recursive file count and byte total in a single fixed-size answer, without allocating a `Vec<FileEntry>` or exceeding mail's `read_limit`. `StatUsage` is a request of its own beside `ListEntries`, gated by the same `list_entries` capability:

```rust
turn.to(files).ask(&StatUsage { mount: Mount::cache(), prefix: None }, &Measuring)?;

pub enum UsageStat {
    Found { files: u64, bytes: u64 },   // count of files and total bytes beneath the prefix; zero of each if empty
    NotListed,                          // the mount's entries are not listed: answered in the asking turn
    Missing,                            // no directory of the mount yet, or the prefix names nothing, or a file
    Unavailable,
    Failed,
}
```

- **True storage usage, bounded reply.** Unlike `ListEntries`, `StatUsage` counts every regular file stored beneath the prefix, including hidden names (such as `.cwasm` cache files) and names no `FilePath` spells, while skipping symlinks and in-flight temporary siblings (`.saving` and `.staging`). Its reply is fixed-size regardless of file count, so it never trips `read_limit`.
- **Natively,** a `DiskWorker` walks the mount directory from the prefix with an explicit stack of directories, summing regular file counts and `metadata.len()` off the step thread. **In a browser,** a job walks the OPFS directory handles beneath the prefix and sums each file handle's `size`. **In memory and over Merkle branches,** the mount sums stored files or batched blob stats beneath the prefix without reading file bytes.

**A file of a mount that is written is removed as it is written: by an ask of `Files`, in its place among the file's writes.** An actor that keeps a file it no longer needs, such as an entry a cache evicts, must be able to remove it without reaching the host's disk itself, and a removal that overtook a write of the same file would leave the file there though the removal was answered:

```rust
impl Carries<RemoveFile> for Files { type Answers = (FileRemoved,); }

pub struct RemoveFile { pub mount: Mount, pub path: FilePath }
pub enum FileRemoved {
    Removed,       // a read of it is `Missing` from then on
    Missing,       // no file is at that path, or a directory is
    ReadOnly,      // the mount is not written, as `Assets` is not: answered in the turn that asks, with nothing asked of its actor
    Unavailable,   // the host has nowhere to remove it from
    Failed,        // the host could not remove it
}
```

- **A removal is a change of its file, as a write is,** and `Files` runs one change of a file at a time (ADR-0039): one asked while a write or a removal of that file runs waits behind it, in the order asked, and runs once the one before it is answered. A file is its mount and its path, so a file of `Cache` and one of `Save` at the same path are two files, and neither's changes wait on the other's. So a write asked after a removal makes the file again, and a removal asked after a write removes what it wrote, whichever of a host's workers would finish first.
- **A directory is never removed.** A path naming one is answered `Missing`, as a read of it is, and the directories a removed file's path named are left as they are.
- **Natively,** a `DiskWorker` removes the file, the path itself and never what a link there points at, and syncs the directory it was in before it answers, so the removal outlasts a crash, as a write's rename does. **In a browser,** a job finds the file's handle in OPFS, so a directory of that name is `Missing`, and removes it from its directory with `removeEntry`; a browser that refuses its storage answers `Unavailable`, as it does a write. Both hosts remove, so neither answers `Unavailable` for want of a way to.

**A set of files is named by a `Mount`, and any actor may serve one.** Names the engine fixed would leave files kept anywhere else, such as a branch of a journal, or whatever a guest brings, with no name `Files` takes. So a `Mount` is a kind and a target, a value of that kind, so what serves a set of files defines its name as its own type, and one kind names as many sets as it has targets:

```rust
#[kind(name = "aether.files.assets")] pub struct Assets;   // and `Save`, `Code`, `Cache`: each is one mount, its target nothing
#[kind(name = "example.bucket")] pub struct Bucket { pub name: Str }   // any crate's own

let mount = Mount::of(&Bucket { name })?;                  // `mount.decode::<Bucket>(&mut budget)` reads it back
turn.to(files).ask(&ReadFile { mount, path }, &Loading { tile })?;

#[protocol(ReadFile(answers = FileRead), WriteFile(answers = FileWritten), ..)]
pub struct FileMount;                                      // what an actor that serves a kind of mount speaks

turn.to(files).ask(&RegisterMount::of::<Bucket>(capabilities, me.protocol()), &Mounting)?;
pub enum MountRegistered { Registered, AlreadyRegistered }
```

- **`Files` holds the table of mounts, by kind.** An actor that speaks `FileMount` is registered for a kind with a `RegisterMount`, as a tool's worker is offered to its holder (ADR-0037), with the kind's name, its schema, and what its mounts allow, all of which `ListMounts` answers. A kind has one handler: a second is `AlreadyRegistered`, and an `UnregisterMount` names the handler it takes the kind from, so one naming any other is `NotOwner` and changes nothing.
- **A mount is named without its type by `ResolveMount { kind, params }`,** the kind's name and its target as JSON, for an asker that knows neither but as text, as an agent does (ADR-0037). `Files` reads the target by the schema the kind was registered with (ADR-0007: `from_json`), so the mount is the one `Mount::of` makes, and answers it with what it allows. `null` is read as `{}`, the target of a kind with no fields. A name nothing is registered under is answered with those that are, and a target that is no value of the schema with why.
- **`Files` asks the handler the request it was asked,** a `ReadFile` for a `ReadFile`, answered in the same kind, so what an actor asks of `Files` and what `Files` asks of a mount's actor are one vocabulary. Only a staged write's steps are asked in kinds of their own, by number (ADR-0039).
- **`Files` checks, and the handler serves.** What a mount does not allow (`MountCapabilities { writable, listable, list_entries }`) is answered `ReadOnly` or `NotListed` in the turn that asks, and the handler is asked nothing. A mount of a kind no handler is registered for is `Unavailable`, one of the four as much as any other: there is no other way a file is reached.
- **A file is its mount and its path,** by which `Files` runs its changes one at a time (ADR-0039), so two buckets' files at one path never wait on each other. A change is asked of a handler due `Never`, whatever its asker's deadline (ADR-0041): the next change waits until the handler has done the one before it, not until its asker gave up.
- **`Files` watches each handler,** and once it ends forgets every kind it served. What was asked of it the engine answers, as a request of an actor that ended (ADR-0017), so its asker is answered `Failed`, and a change waiting its turn is refused. An `UnregisterMount` refuses the changes waiting as `Unavailable`, and leaves those asked of the handler to it.
- **A target's bytes cross inline,** where a byte vector does not (ADR-0042): a target is a name, compared and ordered to find a file's changes, and a blob is neither plain data nor compared by what it holds. It is a few bytes, never a file's contents, which are a blob in every request.

**A mount may be kept in memory, on any host.** `MemoryMount`, in `aethereal-files`, is an actor that speaks `FileMount` over files of its own state, for files a program makes as it runs and lets go of as it ends, and for a test, which then needs no disk and fakes nothing `Files` reaches:

```rust
let config = MemoryMountConfig::default().serving::<Bucket>(capabilities).holding(MemoryFile { mount, path, bytes });
let mount = cx.begin_beside::<MemoryMount>(&(), config)?;
cx.begin(&(), FilesConfig::new(RegisterMount::built_in(mount.protocol())))?;
```

- **By default it serves the four mounts every host has,** each allowing what a host's does, and it checks what it was told each allows, as a host's does. A file its config names is there from the start, whatever its mount allows, as a program's assets are.
- **It lists as a host does:** `Code`'s modules by the one rule, and entries without the hidden names a walk leaves out. A path is only a name to it, so it keeps no directories, and a prefix no file is beneath is `Missing`.
- **Its files are its own bytes, not blobs,** so what it holds is not bounded by the engine's budget for blobs, though each read, and each range of one, is.

**This record builds reading the files a program ships with, whole or a range at a time, stating a file, measuring recursive mount or prefix usage, listing its modules, listing the files that are written, removing a file that is written, and serving a mount from an actor.** What comes after, each its own piece:

- **Saving**, in the mounts `Save` (built by ADR-0039) and `Config`, which are written: a directory natively, written whole by writing a sibling and renaming it over the file, and OPFS in a browser, whose writable stream replaces a file whole as it is closed. A browser that refuses its storage, as a private window or a sandboxed frame may, answers `Unavailable`.
- **Listing `Assets`**: a browser lists it from a manifest of the files the program ships, written when the page is built.
- **A streamed read** (ADR-0017: `Stream`), over ranged reads, for a file read as it is played: the asker asks its parts one after another today.

## Consequences

- An actor reads a file one way on every host, and what it may read is what the program's mounts hold.
- A read costs an ask of the mount's actor and what that does beneath it, an ask of a worker natively and a job in a browser: its bytes are copied once out of the host into the blob store, and the asker is answered a few steps after it asked.
- A file larger than the engine's budget for blobs cannot be read whole, and its read is answered `Failed`. It is read in ranges that each fit, the first answer saying how many bytes the whole file holds.
- A stat costs what a read's asks do, and in a browser a request to the server for an asset or a module, but no bytes of the file: an asker that only needs its size or its time of change never reads it.
- A range costs the asks a whole read does, so a file read in parts costs one of each a part; and a browser whose server serves no ranges fetches the whole file for each part and keeps only its range.
- The native host keeps no threads for files. Its workers' turns run on the blocking crew beside every other blocking actor's, so `readers`, four by default, is how many files are read at once only while the crew has threads free for them, and other long blocking turns can hold a read up.
- Two engines on one host share nothing through `Files`: each reads its own mounts' roots, and two that write one file write it as two programs would.
- A listing of written files costs a walk of the tree beneath its prefix, and a browser's a promise for each directory's handles and each file it reads the size of; an actor lists beneath the prefix it needs, not the whole mount.
- A new place to keep files is an actor that speaks `FileMount`, in the crate that owns the place: `Files`, its callers, and the hosts are unchanged.
- A handler that never answers a change holds back the changes of that file asked after it, until it ends.
- An actor keeps its files whole through `Files`, writing, reading, listing, and removing them, and needs no job of its own that reaches the disk: one that did would lose the order `Files` keeps among a file's changes, and put host file code in an actor's crate.
- A browser's assets are fetched relative to the page, so a page served beside its assets, an artifact among them, reads them with no setting.

## Alternatives considered

- **An enum of the places files are kept, `Namespace { Assets, Save, Code, Cache }`,** with a variant for each new one. Every place files are kept would be an edit to `aethereal-files`, and a place with many sets of files, as a journal has branches, has no one variant to be.
- **Callers asking a mount's actor directly.** One hop fewer, but each handler would check what its mount allows and order a file's changes for itself, and a caller would need to find the actor that serves each mount.
- **A capability with a controller and a source** (ADR-0019: `Controller`, `Requests`): `Files` pushes each read to the host, and the host brings each result back on a feed. It is how windows are made, but a window is a resource the host makes, and a read is bytes in and bytes out. It would write again, in each host, what jobs already give: running work off the steps, holding it in flight, and answering it.
- **A stat as a range of no bytes,** `ReadRange { bytes: 0, .. }`, whose answer already says the file's total. It would say no time of change, and a browser whose server serves no ranges would fetch the whole file to learn its size.
- **A prefix on `ListFiles`, with each path's size and time in `FilesListed`.** One request for both listings, but `Code`'s would ignore the prefix, and a browser's, read from a manifest, would have no size or time to answer.
- **Paths in lower case alone.** A path would then name one file on every host, whatever its file system makes of case. But `Cargo.toml` and `README.md` could be neither read nor listed, so a mount of a source tree would leave out files every repository holds.
- **A range on `ReadFile`, `range: Option<ByteRange>`.** One request for both, but every whole read would spell the range it does not ask for, and a whole read's answer would carry a total it does not need.
- **A job any actor may run, with a path to a file.** No capability. Every actor could then read any path the host can, which is what mounts exist to stop.
- **Each host's code in one job, chosen by `target_arch`.** The browser's fetch would then be built into a crate every guest builds, and a guest built for the browser's machine would carry it.
- **A job type for each host,** chosen by each host's bootstrap. Two job types for one read, and `Files` generic over which it runs.
- **A pool of the native host's own threads for files,** handed reads by a job that waits on them. It is the crew ADR-0072 already has, kept a second time, with a count of threads no other work can use.
- **A service each host implements, `dyn Storage`** (ADR-0034), its reads and writes run by jobs only `Files` makes. It served the host's files one way and every other place's another, so each request had two routes through `Files` and two spellings, and a test kept files in memory behind a lock of its own. An actor that speaks `FileMount` does all of it by mail.
- **The program listing the actor that serves its host's mounts beside `Files`.** A program would list one capability in two places, and one that forgot would find every mount `Unavailable`.
- **The host registering its mounts by mail,** as any other mount is. A root's first ask could arrive before them.

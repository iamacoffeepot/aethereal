# ADR-0032: Files

- **Status:** Accepted
- **Date:** 2026-10-23

## Context

A program reads files: the assets it ships with, and later what it saves. An actor cannot read one itself. A turn does not block (ADR-0001: a pumped, single-threaded mode in which nothing waits; ADR-0009), and a file read takes as long as the disk or the network makes it. In a browser there is no file to open at all: what a page ships with is fetched from where the page was served, and what it saves goes to the browser's storage, each a promise.

Work that takes time is a job (ADR-0018: `Job`, `Turn::run`): bytes in, bytes out, run by the host outside the steps, and answered as a request is. ADR-0018 names a file read among the work a job is for. But a job a turn may run is work any actor may ask for, and a job that read any path it was given would hand every actor the whole of the host's disk. What an actor reads must be limited to what the program means it to read, and named the same way on every host, so that one actor runs unchanged on a desktop, a headless test, and a page.

The two hosts read differently. A native host reads a directory; a browser fetches a URL, and saves into the origin private file system (OPFS), the browser's storage of directories and files for each origin, writable from a page in every major browser since 2025. A job's code is linked unchanged into each build (ADR-0018), and code for one host does not belong in a crate both build, nor in a guest, which builds for the same machine as the browser (ADR-0001, rule 1).

The earlier engine reached files by mail to one actor that owned named roots (its ADR-0041). It was the right shape, and two of its parts are kept out here: a verb that read a raw host path with no check on who asked, and a check of paths that read only their text.

## Decision

**One capability, `Files`, reads files for every other actor, in named namespaces, by path.** It is a root actor (ADR-0019), in a crate of its own, `aethereal-files`. An actor asks it, and it answers once the read is done (ADR-0017: `turn.hold`, `turn.answer`):

```rust
turn.to(files).ask(&ReadFile { namespace: Namespace::Assets, path: FilePath::new("tiles/grass.png")? }, &Loading { tile })?;

#[answer] fn read(&mut self, read: (Answered<FileRead>, Loading), turn: &mut Turn<'_, Self>) -> Result<(), Fault> { .. }   // Tiles'

pub enum FileRead {
    Read { bytes: Bytes },     // the whole file, as a blob (ADR-0014)
    Missing,                     // no file at that path
    Unavailable,                 // the host has nowhere to read it from
    Failed,                      // the host could not read it, or it did not fit the budget for blobs
}
```

- **A namespace is a name, never a place.** `Namespace` is an enum the engine fixes, `Assets` first: read-only, the files the program ships with. With only reads, no request is refused; a request a namespace does not allow, such as a write to `Assets`, comes with writing, and its answer with it. Its root is a setting of `Files` on each host (ADR-0028: `#[settings]`), and an actor never learns where a namespace's files are. `Code` is another, read-only: the guest modules a program runs (ADR-0054). `Save` is written (ADR-0039), and so is `Cache`: what the program caches, read, written, listed with `ListEntries`, and removed as `Save` is, but kept in a root of its own, so a cache that is evicted, or cleared whole, never reaches a save. Neither is listed by `ListFiles`, which lists `Code` alone (`Namespace::is_written`, `Namespace::is_listed`).
- **A path is checked when it is read.** `FilePath` is plain data whose decoder refuses a path that is not one or more segments joined by single `/`, each of `a`–`z`, `0`–`9`, `.`, `_`, and `-`, none `.` or `..`, at most 255 bytes a segment and 1024 a path (ADR-0004: a type's decoder holds the rules it adds to its shape). So no path climbs out of its namespace, and a path names one file on a host that ignores case and on one that does not.
- **The whole file comes back as a blob,** put by the job (ADR-0018: `Running::put`), so its bytes are written once, and a guest's code is a read away from `spawn_from`.

**A file is also read a range at a time,** so one larger than the engine's budget for blobs is read in parts that each fit it. `ReadRange` is a request of its own beside `ReadFile`, so a whole-file read is spelled as it was:

```rust
turn.to(files).ask(&ReadRange { namespace: Namespace::Assets, path, offset: 0, bytes: 1 << 20 }, &Streaming { track })?;

pub enum RangeRead {
    Read { bytes: Bytes, total_bytes: u64 },   // the bytes of the range the file holds, and how many the whole file holds
    Missing,
    Unavailable,
    Failed,                                    // as a whole read fails, or the range asked more than the budget for blobs
}
```

- **A range is cut back to the file,** by one rule every storage reads it by (`ByteRange::within`): its bytes from `offset`, at most `bytes` of them, none past the file's end. A range that begins at the end or past it reads no bytes and the file's total, which is no failure, so an asker reading in parts stops once its offset reaches the total.
- **A range asking more than the budget for blobs fails before anything is read** (`ByteRange::is_over`), on every host, whatever the file holds of it: a part that could not be put is never read into memory, and an asker learns that its parts are too large, not that its file is. A part that fits is put as a whole file's bytes are, so one the store has no room left for fails as the job's put does.
- **Its job, `LoadRange`, is private to `aethereal-files`,** as `Load` is, runs on `Io` beside it, and fills the buffer it is lent (ADR-0042). The storage reads the range: natively, a seek and a read of at most `bytes` on its threads, after the file's metadata says it is a regular file and how long it is; in a browser, an asset or a module is fetched with a `Range` header, answered `206 Partial Content` with a `Content-Range` that says where it begins and the file's total, `416 Range Not Satisfiable` for one that begins past the end, or `200 OK` with the whole file by a server that serves no ranges, whose range is cut from it; and a save is a slice of its OPFS file (`Blob.slice`).

**A file is stated without being read,** so an actor learns whether it is there, how large it is, and when it last changed, before it reads it, or instead of reading it: whether to read a file larger than the budget for blobs in parts, or whether one it read before has changed. `StatFile` is a request of its own beside `ReadFile` and `ReadRange`, allowed of every namespace, as a read is:

```rust
turn.to(files).ask(&StatFile { namespace: Namespace::Save, path }, &Checking { slot })?;

pub enum FileStat {
    Found { bytes: u64, modified: Option<WallTime> },   // how many bytes the whole file holds, and when it last changed
    Missing,                                            // no file at that path, or a directory, as a read of it is
    Unavailable,
    Failed,                                             // the host could not say, or what is there is no file, as a pipe is
}
```

- **A stat reads no bytes,** so it puts no blob, and a file of any size is stated, however much larger than the budget for blobs: the size is what an asker reads its parts against.
- **Its time is the wall clock's** (ADR-0001: `WallTime`), the moment the host's storage says the file last changed, never a time the engine reads. Natively, and for a save in a browser, there is always one. A server need not say when a file it serves changed, so an asset or a module in a browser has one only when the server answers a `Last-Modified` that reads as a date, and `None` is that, not a failure.
- **Its job, `Inspect`, is private to `aethereal-files`,** as `Load` is, and runs on `Io` beside it, lent no buffer. A stat is no change of its file, so `Files` runs it at once, beside any change of that file in flight, and it finds the file as it was before that change or as the change left it.
- **Natively,** `Directories` asks the file's metadata on its own threads, following a link as a read does, by the rule a ranged read checks a file by: a directory is `Missing`, and anything else that is not a regular file `Failed`, so a pipe is never opened; its size is the metadata's length and its time the metadata's time of change. **In a browser,** a save's OPFS file says its size and its `lastModified`; an asset or a module is asked of the server with a `HEAD` request, which fetches no body: `404` is `Missing`, any other answer but success `Failed`, and its size is the answer's `Content-Length`, with none to read `Failed`. A server that compresses what it serves says the size it sends, which is less than the bytes a read of it is answered, since a fetch decodes what it receives: a program's assets and modules are served as they are, or stated knowing this.

**The read is a job that only `Files` can make.** `Files` runs it on the asker's behalf, keeps the asker's held request until it is answered, and answers with what it read. The job's fields are private to `aethereal-files`, so no other actor can write one, and what an actor reads goes through the one actor that checks it.

```rust
pub struct Load { namespace: Namespace, path: FilePath }   // fields private: only `Files` makes one

impl Job for Load {
    type Done = FileRead;
    const RUNNER: Runner = Runner::Io;

    async fn run(self, job: &mut Running) -> Result<FileRead, Fault> {
        let read = job.storage().read(self.namespace, &self.path).await;   // the host's storage, as its timer is
        // its bytes put as a blob, `FileRead::Read { bytes: job.put(bytes) }`, or why it was not read
    }
}
```

- **It runs on `Io`, and the native storage reads on threads of its own.** A read waits on the disk or the network, so it runs where waiting is polled: a browser polls a job for computing once, as `Inline` does, and a fetch is a promise no single poll finishes. The native `Io` thread is one thread every timer waits on (ADR-0018), so the native storage never blocks it: it hands each read to one of a few threads of its own, which block on the disk and wake the read once its bytes are in. This is the reactor for files ADR-0018 left for the first `Io` job that needed one. **It does not run on `Compute`**, which would take a browser to run every job on its event loop whatever its runner: a browser polls a computation once, and a fetch there would always be answered that it waited.

**The host's storage reaches a job as one of its host's services** (ADR-0034: `Services`, `Running::service`). It is not handed to a job as the timer is, through a field of `Running` and an argument of every runner, with the trait in `aethereal-actor`: the storage is the file capability's own, so the trait is this crate's:

```rust
pub trait Storage: Send + Sync {
    fn read<'a>(&'a self, namespace: Namespace, path: &'a FilePath) -> Reading<'a>;   // the bytes, or `Unread`
    fn read_range<'a>(&'a self, namespace: Namespace, path: &'a FilePath, range: ByteRange) -> ReadingPart<'a>;   // a `Part`: the bytes and the file's total, or `Unread`
    fn stat<'a>(&'a self, namespace: Namespace, path: &'a FilePath) -> Stating<'a>;   // a `Stat`, `{ bytes, modified }`, or `Unread`
}

pub enum Unread { Missing, Unavailable, Failed }

let storage = job.service::<dyn Storage>();   // none when the host serves no storage
```

- `Storage`, `Reading`, `Stating`, `Stat`, `Unread`, and `Namespace` are in `aethereal-files`. `FilePath` is in `aethereal-data`, beside the other checked names (`KeyName`, `KindName`), refused at decode with `DecodeError::InvalidFilePath`. A storage answers bytes, and the job puts them; `FileRead`, which holds the blob, is in `aethereal-files`, as a blob's reference is native code's.
- **A host with no storage serves none,** and `Load` answers every read `Unavailable`, as `Inspect` does every stat.

**Each host's crate bootstraps `Files`, and hands its storage to its runners.** ADR-0029 has a host's crate write the bootstrap of a root that needs the host (`Bootstrap<H>`). The headless and desktop hosts' storage reads a directory for each namespace; the browser's fetches each asset from a URL relative to the page. The bootstrap begins `Files` and serves the host its storage and the job type it runs (ADR-0029: `cx.serve`), and the host makes its runners with both once its roots have bootstrapped (ADR-0029: `Engine::set_jobs`):

```rust
// aethereal-chassis-headless, and the desktop's beside it
impl Bootstrap<Headless> for Files {
    const SECTION: &'static str = "files";
    type Settings = FileRoots;                       // assets = "assets", beside the program; readers = 4
    type Needs = ();
    type Provides = ();

    async fn bootstrap(roots: FileRoots, (): (), cx: &mut Bootstrapping<'_, Headless, Self>) -> Result<(), Unbuilt> {
        cx.serve(Service::<dyn Storage>::of(Arc::new(Directories::new(&roots))));    // into the set its runners hand jobs
        cx.begin(&(), FilesConfig)
    }
}
```

- **A program lists `Files` once,** `.root::<Files>()`: `Files` is native, so its `Load` carries its own code (ADR-0018), and the host makes its runners with the storage its roots served (`Serving` natively, the browser's `Paging`). A program does not list `Load` among its jobs.
- **The browser's settings name a URL,** `FileUrls { assets, code }`, `assets` and `code` by default, relative to the page, and its storage, `Fetching`, fetches each file beneath them. Each host's storage is made with the engine's budget for blobs (`Bootstrapping::blob_bytes`), which it refuses a whole file or a range past. The native settings, `FileRoots { assets, save, code, cache, readers }`, name a directory for each namespace, `cache` by default for `Cache` (`files.cache`, `--cache`), and how many threads read. A browser keeps `Cache` in OPFS beside the saves, in a directory of its own, `cache`, as it keeps the saves in `save`: neither has a setting.
- **A host that does not bootstrap `Files` cannot list it** (ADR-0029), so a program that reads files builds only for the hosts that can read them.

**What a host cannot do is an answer, never a difference an actor must know of.** Each host answers every request in the same `FileRead`. A native host's storage answers `Missing` for a file that is not there and `Failed` for a read the disk refused; a browser's answers `Missing` for a fetch the server answered 404, and `Failed` for one it could not make.

**`Code`'s modules are listed** (ADR-0054). `ListFiles { namespace }` is answered `FilesListed`: `Listed { paths }`, the files directly in the namespace whose names end in `.wasm`, sorted, its modules, and not the whole tree, since a build directory holds a second copy of each module beneath it; `NotListed` in the turn that asks, for a namespace that is not listed; `Missing`, for one with no directory natively or no manifest in a browser; or `Unavailable` or `Failed`, as a read is. Natively the storage reads the directory. A fetch cannot list, so in a browser it fetches `manifest` beneath the namespace's URL, one path a line, which the page's build writes from the page's `code/` by the same rule (`Manifest`). A listing is one piece of mail, so one past the engine's `read_limit` is answered `Failed`.

**The files of a namespace that is written are listed, beneath a prefix, each with its size and when it was last written.** An actor that keeps files it writes, such as a cache of built artifacts it prunes by age and size, or the records of sessions it numbers, must be able to find them without keeping its own list of them beside them, which a crash between a write and the write of the list leaves out of step with the files. `ListEntries` is a request of its own beside `ListFiles`, as `ReadRange` is beside `ReadFile`, so a listing of `Code`'s modules is spelled and answered as it was:

```rust
turn.to(files).ask(&ListEntries { namespace: Namespace::Save, prefix: Some(FilePath::new("cache")?) }, &Pruning)?;

pub struct FileEntry { pub path: FilePath, pub bytes: u64, pub modified: WallTime }
pub enum EntriesListed {
    Listed { entries: Vec<FileEntry> },   // every file beneath the prefix, however deep, sorted by path
    NotListed,                            // the namespace is not written: answered in the turn that asks, with no job run
    Missing,                              // no directory of the namespace yet, or the prefix names nothing, or a file
    Unavailable,
    Failed,                               // as a listing of modules fails, or one larger than the engine's `read_limit`
}

pub trait Storage: Send + Sync {
    // ..
    fn list_entries<'a>(&'a self, namespace: Namespace, prefix: Option<&'a FilePath>) -> ListingEntries<'a>;   // the entries, or `Unlisted`
}
```

- **An entry's path is the file's whole path in its namespace,** whatever prefix was listed, so it is read, read a range of, or removed as it stands. The entries are in one order on every host, sorted by path, each path once (`FileEntry::in_order`).
- **What a listing walks is what a path can name.** Every host takes each name it finds by one rule (`FileEntry::path_of`): a name that begins with `.` is left out, and so is one whose path no `FilePath` spells, and a directory so named is not walked. So a write's sibling and a staged write's, each named with a leading `.`, are never listed while they are written, and a stray file no path could read neither appears nor fails the listing. A file or a directory removed while it is walked is left out.
- **`modified` is the wall time the host's file system says the file was last written** (ADR-0001: `WallTime`), in milliseconds since the Unix epoch, the epoch when it says one before it. It orders files by age; like any wall time, it may go back when a clock is set back.
- **Its job, `ScanEntries`, is private to `aethereal-files`,** beside `Scan`, on `Io`. A listing is one piece of mail, so one past the engine's `read_limit` is answered `Failed`, and an actor that keeps more files than that lists them a prefix at a time.
- **Natively,** `Directories` walks the namespace's directory on its own threads, with a stack of the directories still to read: it lists each regular file with its length and its modification time, and neither lists nor follows a link, so the walk never leaves the namespace or goes round a loop. **In a browser,** `Fetching` walks the namespace's directory of OPFS, the saves' or the cache's, from the prefix's handle, iterating each directory's handles (`values()`), and reads each file's `size` and `lastModified`; a browser that refuses its storage answers `Unavailable`.
- **It is a separate request, not a prefix on `ListFiles`.** `ListFiles` lists one level of `Code` by a rule of its own, files ending in `.wasm`, and answers paths alone, from a manifest in a browser; a listing of written files walks the whole tree and answers each file's size and time. One request for both would carry a prefix `Code` ignores and an answer whose sizes and times a module listing has no way to fill from a manifest.

**A file of a namespace that is written is removed as it is written: by an ask of `Files`, through a job only it makes, in its place among the file's writes.** An actor that keeps a file it no longer needs, such as a screenshot of a ticket it deletes, must be able to remove it without reaching the host's disk itself, and a removal that overtook a write of the same file would leave the file there though the removal was answered:

```rust
impl Carries<RemoveFile> for Files { type Answers = (FileRemoved,); }

pub struct RemoveFile { pub namespace: Namespace, pub path: FilePath }
pub enum FileRemoved {
    Removed,       // a read of it is `Missing` from then on
    Missing,       // no file is at that path, or a directory is
    ReadOnly,      // the namespace is not written, as `Assets` is not: answered in the turn that asks, with no job run
    Unavailable,   // the host has nowhere to remove it from
    Failed,        // the host could not remove it
}

pub trait Storage: Send + Sync {
    // ..
    fn remove<'a>(&'a self, namespace: Namespace, path: &'a FilePath) -> Removing<'a>;   // done, or `Unremoved`
}
pub enum Unremoved { Missing, ReadOnly, Unavailable, Failed }
```

- **The job is `Erase`, private to `aethereal-files`** beside `Load` and `Save`, on `Io`, as a write's is. With no storage served it answers `Unavailable`.
- **A removal is a change of its file, as a write is,** and `Files` runs one change of a file at a time (ADR-0039): one asked while a write or a removal of that file runs waits behind it, in the order asked, and runs once the one before it is answered. A file is its namespace and its path, so a file of `Cache` and one of `Save` at the same path are two files, and neither's changes wait on the other's. So a write asked after a removal makes the file again, and a removal asked after a write removes what it wrote, whichever of a host's threads would finish first.
- **A directory is never removed.** A path naming one is answered `Missing`, as a read of it is, and the directories a removed file's path named are left as they are.
- **Natively,** `Directories` removes the file on its own threads, the path itself and never what a link there points at, and syncs the directory it was in before it answers, so the removal outlasts a crash, as a write's rename does. **In a browser,** `Fetching` finds the file's handle in OPFS, so a directory of that name is `Missing`, and removes it from its directory with `removeEntry`; a browser that refuses its storage answers `Unavailable`, as it does a write. Both hosts remove, so neither answers `Unavailable` for want of a way to.

**A set of files is named by a `Mount`, and an actor may serve one.** A namespace is a name the engine fixes and a host's storage backs, so files kept anywhere else, such as a branch of a journal, or whatever a guest brings, have no name `Files` takes. A `Mount` is a kind and a target, a value of that kind, so what serves a set of files defines its name as its own type, and one kind names as many sets as it has targets:

```rust
#[kind(name = "aether.files.assets")] pub struct Assets;   // and `Save`, `Code`, `Cache`: each namespace is one mount
#[kind(name = "example.bucket")] pub struct Bucket { pub name: Str }   // any crate's own

let mount = Mount::of(&Bucket { name })?;                  // `mount.decode::<Bucket>(&mut budget)` reads it back
turn.to(files).ask(&MountRead { mount, path }, &Loading { tile })?;

#[protocol(MountRead(answers = FileRead), MountWrite(answers = FileWritten), ..)]
pub struct FileMount;                                      // what an actor that serves a kind of mount speaks

turn.to(files).ask(&RegisterMount::of::<Bucket>(capabilities, me.protocol()), &Mounting)?;
pub enum MountRegistered { Registered, AlreadyRegistered }
```

- **`Files` holds the table of mounts, by kind.** An actor that speaks `FileMount` is registered for a kind with a `RegisterMount`, as a tool's worker is offered to its holder (ADR-0037), with the kind's name, its schema, and what its mounts allow, all of which `ListMounts` answers. A kind has one handler: a second is `AlreadyRegistered`, and an `UnregisterMount` names the handler it takes the kind from, so one naming any other is `NotOwner` and changes nothing.
- **Each request of a namespace has one of a mount beside it,** `MountRead` beside `ReadFile` and so on, answered in the same kinds. `Files` asks the handler the same request it was asked, so what an actor asks of `Files` and what `Files` asks of a mount are one vocabulary. A staged write's steps are asked of the handler by number (ADR-0039).
- **`Files` checks, and the handler serves.** What a mount does not allow (`MountCapabilities { writable, listable, list_entries }`) is answered `ReadOnly` or `NotListed` in the turn that asks, and the handler is asked nothing. A mount of a kind no handler is registered for is `Unavailable`, unless it is a namespace's, which the host's storage still serves.
- **A file is its mount and its path,** by which `Files` runs its changes one at a time (ADR-0039), so two buckets' files at one path never wait on each other, and a write that names `Save` as a namespace and one that names it as a mount are changes of one file. A change is asked of a handler due `Never`, whatever its asker's deadline (ADR-0041), as a job is: the next change waits until the handler has done the one before it, not until its asker gave up.
- **`Files` watches each handler,** and once it ends forgets every kind it served. What was asked of it the engine answers, as a request of an actor that ended (ADR-0017), so its asker is answered `Failed`, and a change waiting its turn is refused. An `UnregisterMount` refuses the changes waiting as `Unavailable`, and leaves those asked of the handler to it.
- **A target's bytes cross inline,** where a byte vector does not (ADR-0042): a target is a name, compared and ordered to find a file's changes, and a blob is neither plain data nor compared by what it holds. It is a few bytes, never a file's contents, which are a blob in every request.

**The host's storage is on its way out.** A request of a namespace is looked up in the table first, as its mount, and only a namespace no handler is registered for runs through `Storage`, by a job, as the rest of this record says. The hosts' storages become handlers of the namespaces' mounts next, and `Storage` and its jobs go with that; then callers name a `Mount` where they name a `Namespace`, and `Namespace` goes too.

**This record builds reading the files a program ships with, whole or a range at a time, stating a file, listing its modules, listing the files that are written, removing a file that is written, and serving a mount from an actor.** What comes after, each its own piece:

- **Saving**, in the namespaces `Save` (built by ADR-0039) and `Config`, which are written: a directory natively, written whole by writing a sibling and renaming it over the file, and OPFS in a browser, whose writable stream replaces a file whole as it is closed. A browser that refuses its storage, as a private window or a sandboxed frame may, answers `Unavailable`.
- **Listing `Assets`**: a browser lists it from a manifest of the files the program ships, written when the page is built.
- **A streamed read** (ADR-0017: `Stream`), over ranged reads, for a file read as it is played: the asker asks its parts one after another today.

## Consequences

- An actor reads a file one way on every host, and what it may read is what the program's namespaces hold.
- A read costs a job and an ask: its bytes are copied once out of the host into the blob store, and the asker is answered a step or more after it asked.
- A file larger than the engine's budget for blobs cannot be read whole: its job's put does not fit, and its read is answered `Failed`, as the job is answered `Faulted` (ADR-0018). It is read in ranges that each fit, the first answer saying how many bytes the whole file holds.
- A stat costs a job and an ask, and in a browser a request to the server for an asset or a module, but no bytes of the file: an asker that only needs its size or its time of change never reads it.
- A range costs a job and an ask as a whole read does, so a file read in parts costs one of each a part; and a browser whose server serves no ranges fetches the whole file for each part and keeps only its range.
- The storage is one entry in the host's set of services (ADR-0034), which every runner hands every job; a runner made for a test with no files serves none.
- The native storage holds a few threads of its own beside the runners' (its setting `readers`, four by default), which park when there is nothing to read.
- A host makes its runners once its roots have bootstrapped (ADR-0029), so they are made with the storage the roots served, and no runner changes after it is made.
- Two engines on one host share nothing through `Files`: each reads its namespaces' roots, and two that write one file write it as two programs would.
- A listing of written files costs a walk of the tree beneath its prefix, and a browser's a promise for each directory's handles and each file it reads the size of; an actor lists beneath the prefix it needs, not the whole namespace.
- A new place to keep files is an actor that speaks `FileMount`, in the crate that owns the place: `Files`, its callers, and the hosts are unchanged. A request of one costs an ask more than the storage's job did.
- A handler that never answers a change holds back the changes of that file asked after it, until it ends, as a storage that never answers does.
- An actor keeps its files whole through `Files`, writing, reading, listing, and removing them, and needs no job of its own that reaches the disk: one that did would lose the order `Files` keeps among a file's changes, and put host file code in an actor's crate.
- A browser's assets are fetched relative to the page, so a page served beside its assets, an artifact among them, reads them with no setting.

## Alternatives considered

- **A variant of `Namespace` for each new place.** Every place files are kept would be an edit to `aethereal-files`, and a place with many sets of files, as a journal has branches, has no one variant to be.
- **Callers asking a mount's actor directly.** One hop fewer, but each handler would check what its mount allows and order a file's changes for itself, and a caller would need to find the actor that serves each mount.
- **A capability with a controller and a source** (ADR-0019: `Controller`, `Requests`): `Files` pushes each read to the host, and the host's storage brings each result back on a feed. It is how windows are made, but a window is a resource the host makes, and a read is bytes in and bytes out. It would write again, in each host, what jobs already give: running work off the steps, holding it in flight, and answering it.
- **A stat as a range of no bytes,** `ReadRange { bytes: 0, .. }`, whose answer already says the file's total. It would say no time of change, and a browser whose server serves no ranges would fetch the whole file to learn its size.
- **A prefix on `ListFiles`, with each path's size and time in `FilesListed`.** One request for both listings, but `Code`'s would ignore the prefix, and a browser's, read from a manifest, would have no size or time to answer.
- **A range on `ReadFile`, `range: Option<ByteRange>`.** One request for both, but every whole read would spell the range it does not ask for, and a whole read's answer would carry a total it does not need.
- **A job any actor may run, with a path to a file.** No capability. Every actor could then read any path the host can, which is what the namespaces exist to stop.
- **Each host's code in the job, chosen by `target_arch`.** No storage on `Running`. The browser's fetch would then be built into a crate every guest builds, and a guest built for the browser's machine would carry it.
- **A job type for each host,** chosen by each host's bootstrap. Two job types for one read, and `Files` generic over which it runs.
- **The program listing `Load` among its jobs.** A program would list one capability in two places. A native turn's job carries its code, so there is nothing to list (ADR-0018).

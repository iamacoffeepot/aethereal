//! The native host's mount and the file capability on the headless host (ADR-0032, ADR-0039, ADR-0054): each test asks
//! `Files` over a [`DirectoriesMount`] and its workers, as a program does, or the mount itself for what `Files` never
//! asks of it.

use super::disk::{self, Refused};
use super::worker::DiskWorker;
use super::*;
use crate::scratch::Scratch;
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Fault, PoolStats, Seated, Tick, Turn, WallTime, actor, path,
};
use aethereal_data::{Bound, FilePath, Kind, PathSegment};
use aethereal_files::{
    CommitStaged, EntriesListed, FileEntry, FileRead, FileRemoved, FileStat, FileWritten, FilesListed, ListEntries,
    ListFiles, Mount, MountCommitStaged, MountDiscardStaged, MountList, MountListEntries, MountOpenStaged, MountRemove,
    MountWrite, MountWriteStaged, Namespace, OpenStaged, RangeRead, ReadFile, ReadRange, RemoveFile, StagedOpened,
    StatFile, WriteFile, WritePart, Writes,
};
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, Engine, EngineSettings, Host, Unbuilt};
use std::fs::{self, File};
use std::io;
use std::num::NonZeroUsize;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A directory of files, named for `test`, removed when dropped: the assets' directory, and the saves' and the code's
/// beside it.
struct Dir(Scratch);

impl Dir {
    /// A directory whose assets are `files`, each a path beneath the assets' directory and its bytes, and with no
    /// saves and no code.
    fn new(test: &str, files: &[(&str, &[u8])]) -> Self {
        let dir = Self(Scratch::new(test));
        dir.make(Namespace::Assets, files);

        dir
    }

    /// Writes `files` in `namespace`, each a path beneath its directory and its bytes.
    fn make(&self, namespace: Namespace, files: &[(&str, &[u8])]) {
        for (path, bytes) in files {
            let file = self.file(namespace, path);
            let Some(parent) = file.parent() else {
                panic!("a file beneath the directory has a parent");
            };
            let made = fs::create_dir_all(parent).and_then(|()| fs::write(&file, bytes));
            assert!(made.is_ok(), "the test's file `{path}` is written");
        }
    }

    /// Settings naming its assets', saves', code's, and cache's directories, read and written by `readers` workers.
    fn roots(&self, readers: u32) -> FileRoots {
        let assets = self.0.named("assets");
        let save = self.0.named("save");
        let code = self.0.named("code");
        let cache = self.0.named("cache");

        FileRoots { assets, save, code, cache, readers }
    }

    /// Where the file at `path` in `namespace` is on the disk.
    fn file(&self, namespace: Namespace, path: &str) -> PathBuf {
        let directory = match namespace {
            Namespace::Assets => "assets",
            Namespace::Save => "save",
            Namespace::Code => "code",
            Namespace::Cache => "cache",
        };

        self.0.path(directory).join(path)
    }

    /// Stamps the file at `path` in `namespace` as last changed at `at`, so a test states the time it reasons about.
    fn stamp(&self, namespace: Namespace, path: &str, at: WallTime) {
        let moment = SystemTime::UNIX_EPOCH + Duration::from_millis(at.millis());
        let stamped =
            File::options().write(true).open(self.file(namespace, path)).and_then(|file| file.set_modified(moment));
        assert!(stamped.is_ok(), "the test's file `{path}` is stamped");
    }

    /// The names in the directory holding the save at `path`.
    fn beside(&self, path: &str) -> Vec<String> {
        let Some(directory) = self.file(Namespace::Save, path).parent().map(Path::to_path_buf) else {
            panic!("a save has a directory");
        };
        let Ok(entries) = fs::read_dir(directory) else {
            panic!("the save's directory is there");
        };
        let mut names: Vec<String> =
            entries.filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        names.sort();

        names
    }
}

/// The test's path `path`, which conforms.
fn checked(path: &str) -> FilePath {
    let Ok(path) = FilePath::parse(path) else {
        panic!("the test's path conforms");
    };

    path
}

/// What was answered, which every request here is.
fn yes<A>(answered: Answered<A>) -> A {
    let Answered::Yes(answer) = answered else {
        panic!("the file capability and its mount answer each request");
    };

    answer
}

/// The headless host with nothing but the file capability on it, over the directories of a test.
struct Disk {
    harness: Harness<Headless>,
    files: ActorRef<Files>,
    mount: ActorRef<DirectoriesMount>,
}

impl Disk {
    /// The capability over `roots`, with a budget for blobs roomy enough for what does not test the limit.
    fn new(roots: FileRoots) -> Result<Self, Unheard> {
        Self::within(roots, EngineSettings::default().blob_bytes)
    }

    /// The capability over `roots`, reading no more than `blob_bytes` at once.
    fn within(roots: FileRoots, blob_bytes: u64) -> Result<Self, Unheard> {
        let program = Headless::program()
            .with_engine(EngineSettings { blob_bytes, ..EngineSettings::default() })
            .with_cycle::<(Tick,)>()
            .root_with::<Files>(roots);
        let mut harness = Harness::of(program)?;
        let (files, mount) = (harness.root::<Files>(), harness.root::<DirectoriesMount>());

        Ok(Self { harness, files, mount })
    }

    /// What was read of the file at `path` in `namespace`.
    fn read(&mut self, namespace: Namespace, path: &str) -> Result<Result<Vec<u8>, Refused>, Unheard> {
        let asked = self.harness.ask(self.files, &ReadFile { namespace, path: checked(path) })?;
        let read = match yes(self.harness.answer(asked)?) {
            FileRead::Read { bytes } => Ok(self.harness.read(&bytes).unwrap_or_default().to_vec()),
            FileRead::Missing => Err(Refused::Missing),
            FileRead::Failed => Err(Refused::Failed),
            FileRead::Unavailable => panic!("`{path}` is in a namespace that is mounted"),
        };

        Ok(read)
    }

    /// What was read of `bytes` of the asset at `path` from `offset` on: the bytes and the file's total.
    fn read_range(&mut self, path: &str, offset: u64, bytes: u64) -> Result<Result<(Vec<u8>, u64), Refused>, Unheard> {
        let range = ReadRange { namespace: Namespace::Assets, path: checked(path), offset, bytes };
        let asked = self.harness.ask(self.files, &range)?;
        let read = match yes(self.harness.answer(asked)?) {
            RangeRead::Read { bytes, total_bytes } => {
                Ok((self.harness.read(&bytes).unwrap_or_default().to_vec(), total_bytes))
            }
            RangeRead::Missing => Err(Refused::Missing),
            RangeRead::Failed => Err(Refused::Failed),
            RangeRead::Unavailable => panic!("`{path}` is in a namespace that is mounted"),
        };

        Ok(read)
    }

    /// What the pool of the mount's first worker has done, once its turns have settled.
    fn pool_stats(&mut self) -> PoolStats {
        self.harness.settle_blocking();
        let engine = Steps::engine(self.harness.host());
        let worker = PathSegment::new(DiskWorker::NAME, &0_u64);
        let path = engine.table().path(self.mount.id()).and_then(|mount| mount.child(&worker).ok());
        let id = path.and_then(|path| engine.table().resolve(&path));
        let Some((id, seat)) = id.and_then(|id| Some((id, engine.table().seat(id)?))) else {
            panic!("the mount has made a worker");
        };

        engine.pool_stats(Seated { id, seat })
    }

    /// What became of writing `bytes` as the file at `path` in `namespace`.
    fn write(&mut self, namespace: Namespace, path: &str, bytes: &[u8]) -> Result<FileWritten, Unheard> {
        let write = write_file(&mut self.harness, namespace, path, bytes, Writes::Whole);
        let asked = self.harness.ask(self.files, &write)?;

        Ok(yes(self.harness.answer(asked)?))
    }

    /// What became of appending `bytes` to the file at `path` in `namespace`.
    fn append(&mut self, namespace: Namespace, path: &str, bytes: &[u8]) -> Result<FileWritten, Unheard> {
        let write = write_file(&mut self.harness, namespace, path, bytes, Writes::Append);
        let asked = self.harness.ask(self.files, &write)?;

        Ok(yes(self.harness.answer(asked)?))
    }

    /// What became of removing the file at `path` in `namespace`.
    fn remove(&mut self, namespace: Namespace, path: &str) -> Result<FileRemoved, Unheard> {
        let asked = self.harness.ask(self.files, &RemoveFile { namespace, path: checked(path) })?;

        Ok(yes(self.harness.answer(asked)?))
    }

    /// What the file at `path` in `namespace` is.
    fn stat(&mut self, namespace: Namespace, path: &str) -> Result<FileStat, Unheard> {
        let asked = self.harness.ask(self.files, &StatFile { namespace, path: checked(path) })?;

        Ok(yes(self.harness.answer(asked)?))
    }

    /// What was listed of `namespace`.
    fn list(&mut self, namespace: Namespace) -> Result<FilesListed, Unheard> {
        let asked = self.harness.ask(self.files, &ListFiles { namespace })?;

        Ok(yes(self.harness.answer(asked)?))
    }

    /// What was listed of the files written in `namespace` beneath `prefix`, or in all of it with none.
    fn entries(&mut self, namespace: Namespace, prefix: Option<&str>) -> Result<EntriesListed, Unheard> {
        let asked = self.harness.ask(self.files, &ListEntries { namespace, prefix: prefix.map(checked) })?;

        Ok(yes(self.harness.answer(asked)?))
    }

    /// The path and size of each file listed of `namespace`.
    fn sizes(&mut self, namespace: Namespace) -> Result<Vec<(String, u64)>, Unheard> {
        let EntriesListed::Listed { entries } = self.entries(namespace, None)? else {
            panic!("{namespace:?} is listed");
        };

        Ok(entries.into_iter().map(|entry| (entry.path.as_str().to_owned(), entry.bytes)).collect())
    }

    /// What the mount answers, asked to open the staged write `number` of the file at `path` in `namespace`.
    fn open_staged(&mut self, number: u64, namespace: Namespace, path: &str) -> Result<FileWritten, Unheard> {
        let open = MountOpenStaged { number, mount: Mount::from_namespace(namespace), path: checked(path) };
        let asked = self.harness.ask(self.mount, &open)?;

        Ok(yes(self.harness.answer(asked)?))
    }

    /// What the mount answers, asked to write `bytes` as the next part of the staged write `number`.
    fn write_staged(&mut self, number: u64, bytes: &[u8]) -> Result<FileWritten, Unheard> {
        let bytes = self.harness.put(bytes.to_vec())?;
        let asked = self.harness.ask(self.mount, &MountWriteStaged { number, bytes })?;

        Ok(yes(self.harness.answer(asked)?))
    }

    /// What the mount answers, asked to commit the staged write `number`.
    fn commit_staged(&mut self, number: u64) -> Result<FileWritten, Unheard> {
        let asked = self.harness.ask(self.mount, &MountCommitStaged { number })?;

        Ok(yes(self.harness.answer(asked)?))
    }

    /// What the mount answers, asked to discard the staged write `number`.
    fn discard_staged(&mut self, number: u64) -> Result<FileWritten, Unheard> {
        let asked = self.harness.ask(self.mount, &MountDiscardStaged { number })?;

        Ok(yes(self.harness.answer(asked)?))
    }
}

#[test]
fn a_file_is_read_beneath_its_namespace_s_directory() -> Result<(), Unheard> {
    // Catches a path joined to the wrong directory or not at all, a read whose bytes never wake the job that polls
    // it, and many reads at once on few workers lost or handed to the wrong read.
    let dir = Dir::new("read", &[("tiles/grass.png", b"grass"), ("a.txt", b"a")]);
    let mut disk = Disk::new(dir.roots(2))?;

    assert_eq!(disk.read(Namespace::Assets, "tiles/grass.png")?, Ok(b"grass".to_vec()));
    assert_eq!(disk.read(Namespace::Assets, "a.txt")?, Ok(b"a".to_vec()));
    let asset = asset("a.txt");
    let asked = (0..16).map(|_| disk.harness.ask(disk.files, &asset)).collect::<Result<Vec<_>, _>>()?;
    for answered in disk.harness.answers(asked)? {
        let FileRead::Read { bytes } = yes(answered) else {
            panic!("each read reads the file");
        };
        assert_eq!(disk.harness.read(&bytes), Some(&b"a"[..]));
    }

    Ok(())
}

#[test]
fn a_file_that_is_not_there_is_missing() -> Result<(), Unheard> {
    // Catches a missing file, or a directory where a file was asked for, answered as a failure the asker cannot tell
    // from a broken disk.
    let dir = Dir::new("missing", &[("tiles/grass.png", b"grass")]);
    let mut disk = Disk::new(dir.roots(1))?;

    assert_eq!(disk.read(Namespace::Assets, "tiles/stone.png")?, Err(Refused::Missing));
    assert_eq!(disk.read(Namespace::Assets, "tiles")?, Err(Refused::Missing));

    Ok(())
}

#[test]
fn a_save_is_written_whole_beneath_directories_it_makes_and_read_back() -> Result<(), Unheard> {
    // Catches a write to the wrong directory or a read of `Save` from the assets', directories a path names left
    // unmade (every first save in a slot failing), and a write whose bytes never wake the job that polls it.
    let dir = Dir::new("save", &[]);
    let mut disk = Disk::new(dir.roots(2))?;

    assert_eq!(disk.write(Namespace::Save, "slots/one/game.sav", b"saved")?, FileWritten::Written);

    assert_eq!(disk.read(Namespace::Save, "slots/one/game.sav")?, Ok(b"saved".to_vec()));
    assert_eq!(fs::read(dir.file(Namespace::Save, "slots/one/game.sav")).ok(), Some(b"saved".to_vec()));

    Ok(())
}

#[test]
fn a_write_replaces_the_file_whole_and_leaves_no_sibling() -> Result<(), Unheard> {
    // Catches a write into the file where it is, which keeps the tail of a longer file it replaces and lets a reader
    // see half of it, and a sibling left beside the file once it was renamed or failed.
    let dir = Dir::new("replace", &[]);
    let mut disk = Disk::new(dir.roots(1))?;

    assert_eq!(disk.write(Namespace::Save, "game.sav", b"a long first save")?, FileWritten::Written);
    assert_eq!(disk.write(Namespace::Save, "game.sav", b"short")?, FileWritten::Written);

    assert_eq!(disk.read(Namespace::Save, "game.sav")?, Ok(b"short".to_vec()));
    assert_eq!(dir.beside("game.sav"), vec![String::from("game.sav")]);

    Ok(())
}

#[test]
fn writes_of_one_file_at_once_each_land_whole() -> Result<(), Unheard> {
    // Catches two writes sharing one sibling, which write over each other's bytes or rename the other's away, and so
    // fail or leave a file of neither.
    let dir = Dir::new("together", &[]);
    let mut disk = Disk::new(dir.roots(4))?;
    let saves: Vec<Vec<u8>> = (0..16u8).map(|number| vec![number; 4096]).collect();

    // Asked of the mount itself, as `Files` has one change of a file with it at a time.
    let mut writes = Vec::new();
    for save in &saves {
        let write = MountWrite {
            mount: Mount::save(),
            path: checked("game.sav"),
            bytes: disk.harness.put(save.clone())?,
            how: Writes::Whole,
        };
        writes.push(disk.harness.ask(disk.mount, &write)?);
    }
    assert_eq!(disk.harness.answers(writes)?, vec![Answered::Yes(FileWritten::Written); 16]);

    let Ok(last) = disk.read(Namespace::Save, "game.sav")? else {
        panic!("the file is there");
    };
    assert!(saves.contains(&last), "the file is one save whole");
    assert_eq!(dir.beside("game.sav"), vec![String::from("game.sav")]);

    Ok(())
}

#[test]
fn a_write_beneath_a_file_or_over_a_directory_fails() -> Result<(), Unheard> {
    // Catches a write the disk refused answered as done, and a failed write that leaves its sibling behind.
    let dir = Dir::new("refused", &[]);
    let mut disk = Disk::new(dir.roots(1))?;
    assert_eq!(disk.write(Namespace::Save, "game.sav", b"saved")?, FileWritten::Written);
    assert_eq!(disk.write(Namespace::Save, "slots/one.sav", b"saved")?, FileWritten::Written);

    assert_eq!(disk.write(Namespace::Save, "game.sav/inner.sav", b"inner")?, FileWritten::Failed);
    assert_eq!(disk.write(Namespace::Save, "slots", b"over")?, FileWritten::Failed);

    assert_eq!(disk.read(Namespace::Save, "game.sav")?, Ok(b"saved".to_vec()));
    assert_eq!(dir.beside("slots/one.sav"), vec![String::from("one.sav")]);

    Ok(())
}

#[test]
fn an_append_makes_a_missing_file_and_appends_land_in_the_order_answered() -> Result<(), Unheard> {
    // Catches an append to a file not there that fails rather than making it and the directories its path names
    // (every first transcript lost), one that truncates or replaces the file, and appends sent one at a time that
    // land out of order on workers of their own.
    let dir = Dir::new("append", &[]);
    let mut disk = Disk::new(dir.roots(4))?;

    for number in 0..16u8 {
        assert_eq!(disk.append(Namespace::Save, "sessions/1/transcript", &[number; 3])?, FileWritten::Written);
    }

    let expected: Vec<u8> = (0..16u8).flat_map(|number| [number; 3]).collect();
    assert_eq!(disk.read(Namespace::Save, "sessions/1/transcript")?, Ok(expected));
    assert_eq!(dir.beside("sessions/1/transcript"), vec![String::from("transcript")]);

    Ok(())
}

#[test]
fn the_mount_writes_no_asset() -> Result<(), Unheard> {
    // Catches a mount that writes the files the program ships with when asked directly, past the capability's
    // check.
    let dir = Dir::new("assets", &[("a.txt", b"a")]);
    let mut disk = Disk::new(dir.roots(1))?;

    for (mount, path) in [(Mount::assets(), "a.txt"), (Mount::assets(), "new.txt"), (Mount::code(), "a.wasm")] {
        for how in [Writes::Whole, Writes::Append] {
            let bytes = disk.harness.put(b"b".to_vec())?;
            let write = MountWrite { mount: mount.clone(), path: checked(path), bytes, how };
            let asked = disk.harness.ask(disk.mount, &write)?;
            assert_eq!(disk.harness.answer(asked)?, Answered::Yes(FileWritten::ReadOnly), "{path} {how:?}");
        }
    }

    assert_eq!(disk.read(Namespace::Assets, "a.txt")?, Ok(b"a".to_vec()));
    assert!(!dir.file(Namespace::Assets, "new.txt").exists(), "no asset is made");

    Ok(())
}

#[test]
fn the_mount_removes_a_save_and_never_a_directory_or_an_asset() -> Result<(), Unheard> {
    // Catches a removal of the wrong directory's file, one of a file not there answered as done or as a broken disk, a
    // directory a path names removed or answered as a failure where a read of it is missing, and a mount that removes
    // the files the program ships with when asked directly, past the capability's check.
    let dir = Dir::new("remove", &[("a.txt", b"a")]);
    dir.make(Namespace::Save, &[("slots/one.sav", b"one"), ("a.txt", b"a save")]);
    let mut disk = Disk::new(dir.roots(1))?;

    assert_eq!(disk.remove(Namespace::Save, "slots/one.sav")?, FileRemoved::Removed);
    assert_eq!(disk.remove(Namespace::Save, "slots/one.sav")?, FileRemoved::Missing);
    assert_eq!(disk.remove(Namespace::Save, "slots")?, FileRemoved::Missing);
    let asset = MountRemove { mount: Mount::assets(), path: checked("a.txt") };
    let asked = disk.harness.ask(disk.mount, &asset)?;
    assert_eq!(disk.harness.answer(asked)?, Answered::Yes(FileRemoved::ReadOnly));

    assert_eq!(disk.read(Namespace::Save, "slots/one.sav")?, Err(Refused::Missing));
    assert!(dir.file(Namespace::Save, "slots").is_dir(), "the directory is left");
    assert_eq!(disk.read(Namespace::Assets, "a.txt")?, Ok(b"a".to_vec()));
    assert_eq!(disk.read(Namespace::Save, "a.txt")?, Ok(b"a save".to_vec()));

    Ok(())
}

#[test]
fn code_lists_the_modules_directly_in_its_directory_and_reads_each() -> Result<(), Unheard> {
    // Catches `Code` rooted at another namespace's directory, a listing that walks the tree (a build directory's
    // `deps/` holds a second copy of each module, which would make every kind twice), one that lists a file that is
    // no module or a directory named as one, one in the order the disk gave, and one that fails on a name no path
    // spells rather than leaving it out.
    let dir = Dir::new("code", &[("b.wasm", b"an asset")]);
    dir.make(
        Namespace::Code,
        &[
            ("b.wasm", b"b"),
            ("a.wasm", b"a"),
            ("a.d", b"a dependency file"),
            ("deps/c.wasm", b"c"),
            ("folder.wasm/inner.wasm", b"inner"),
            ("Upper.wasm", b"upper"),
        ],
    );
    let mut disk = Disk::new(dir.roots(2))?;

    assert_eq!(disk.list(Namespace::Code)?, FilesListed::Listed { paths: vec![checked("a.wasm"), checked("b.wasm")] });
    assert_eq!(disk.read(Namespace::Code, "b.wasm")?, Ok(b"b".to_vec()));

    Ok(())
}

#[test]
fn code_with_no_directory_is_missing_and_a_namespace_not_listed_is_refused() -> Result<(), Unheard> {
    // Catches a program with no code answered as one with none in it, which a library could not tell from a wrong
    // setting, and a mount that lists the assets or the saves when asked directly, past the capability's check.
    let dir = Dir::new("code-missing", &[("a.wasm", b"an asset")]);
    let mut disk = Disk::new(dir.roots(1))?;

    assert_eq!(disk.list(Namespace::Code)?, FilesListed::Missing);
    for mount in [Mount::assets(), Mount::save()] {
        let asked = disk.harness.ask(disk.mount, &MountList { mount })?;
        assert_eq!(disk.harness.answer(asked)?, Answered::Yes(FilesListed::NotListed));
    }

    Ok(())
}

/// A request for the asset at `path`.
fn asset(path: &str) -> ReadFile {
    ReadFile { namespace: Namespace::Assets, path: checked(path) }
}

/// A request to write `bytes` to the file at `path` in `namespace` as `how` says, its bytes put in `harness`.
fn write_file(
    harness: &mut Harness<Headless>,
    namespace: Namespace,
    path: &str,
    bytes: &[u8],
    how: Writes,
) -> WriteFile {
    let Ok(bytes) = harness.put(bytes.to_vec()) else {
        panic!("the bytes fit in the blobs' budget");
    };

    WriteFile { namespace, path: checked(path), bytes, how }
}

#[test]
fn an_actor_reads_an_asset_through_the_file_capability() -> Result<(), Unheard> {
    // Catches a host that mounts no namespace (every read unavailable), a read answered to no one or to the wrong
    // request, and a missing file answered as anything but missing. The program lists the capability once, and never
    // its mount.
    let dir = Dir::new("capability", &[("tiles/grass.png", b"grass")]);
    let mut harness = Harness::of(Headless::program().with_cycle::<(Tick,)>().root_with::<Files>(dir.roots(2)))?;
    let files = harness.root::<Files>();

    let grass = harness.ask(files, &asset("tiles/grass.png"))?;
    let stone = harness.ask(files, &asset("tiles/stone.png"))?;

    let (grass, stone) = harness.answers((grass, stone))?;

    let Answered::Yes(FileRead::Read { bytes }) = grass else {
        panic!("the file there is read");
    };
    assert_eq!(harness.host().engine().blob(&bytes), Some(&b"grass"[..]));
    let Answered::Yes(FileRead::Missing) = stone else {
        panic!("the file not there is missing");
    };

    Ok(())
}

#[test]
fn an_actor_writes_a_save_and_reads_it_back_through_the_file_capability() -> Result<(), Unheard> {
    // Catches a write the capability does not hold or answers to the wrong request, a host that mounts no
    // namespace for writes, and a read of `Save` that reads the assets.
    let dir = Dir::new("capability-save", &[("game.sav", b"an asset")]);
    let mut harness = Harness::of(Headless::program().with_cycle::<(Tick,)>().root_with::<Files>(dir.roots(2)))?;
    let files = harness.root::<Files>();

    let (first, other) = (
        write_file(&mut harness, Namespace::Save, "slots/game.sav", b"first", Writes::Whole),
        write_file(&mut harness, Namespace::Save, "other.sav", b"other", Writes::Whole),
    );
    let first = harness.ask(files, &first)?;
    let other = harness.ask(files, &other)?;
    let (first, other) = harness.answers((first, other))?;
    assert_eq!((first, other), (Answered::Yes(FileWritten::Written), Answered::Yes(FileWritten::Written)));

    let read = harness.ask(files, &ReadFile { namespace: Namespace::Save, path: checked("slots/game.sav") })?;
    let Answered::Yes(FileRead::Read { bytes }) = harness.answer(read)? else {
        panic!("the save written is read");
    };
    assert_eq!(harness.host().engine().blob(&bytes), Some(&b"first"[..]));

    Ok(())
}

#[test]
fn an_actor_appends_to_a_save_through_the_file_capability() -> Result<(), Unheard> {
    // Catches a capability that writes an append whole, so each one replaces the file and only the last is kept, and a
    // `how` dropped on the way to the worker.
    let dir = Dir::new("capability-append", &[]);
    let mut harness = Harness::of(Headless::program().with_cycle::<(Tick,)>().root_with::<Files>(dir.roots(2)))?;
    let files = harness.root::<Files>();

    for part in [&b"one,"[..], b"two"] {
        let append = write_file(&mut harness, Namespace::Save, "log/parts", part, Writes::Append);
        let appended = harness.ask(files, &append)?;
        assert_eq!(harness.answer(appended)?, Answered::Yes(FileWritten::Written));
    }

    assert_eq!(fs::read(dir.file(Namespace::Save, "log/parts")).ok(), Some(b"one,two".to_vec()));

    Ok(())
}

#[test]
fn a_write_or_an_append_to_assets_is_read_only_in_the_turn_that_asks() -> Result<(), Unheard> {
    // Catches a write or an append to `Assets` handed to the mount, which `Files` would take a second turn to answer
    // and which leaves the mount's own refusal the only guard, and one that writes the asset.
    let dir = Dir::new("capability-assets", &[("a.txt", b"a")]);
    let mut harness = Harness::of(Headless::program().with_cycle::<(Tick,)>().root_with::<Files>(dir.roots(2)))?;
    let files = harness.root::<Files>();
    harness.host().engine_mut().record_turns();

    for how in [Writes::Whole, Writes::Append] {
        let write = write_file(&mut harness, Namespace::Assets, "a.txt", b"b", how);
        let written = harness.ask(files, &write)?;
        assert_eq!(harness.answer(written)?, Answered::Yes(FileWritten::ReadOnly));
    }

    let turns_of_files =
        harness.host().engine_mut().take_turned().iter().filter(|turn| turn.actor == files.seated()).count();
    assert_eq!(turns_of_files, 2, "the asking turns alone");
    assert_eq!(fs::read(dir.file(Namespace::Assets, "a.txt")).ok(), Some(b"a".to_vec()));

    Ok(())
}

#[test]
fn an_actor_removes_a_save_through_the_file_capability_and_an_asset_is_read_only_in_the_turn_that_asks()
-> Result<(), Unheard> {
    // Catches a mount that hands its workers no removal (every removal failed), a removal
    // answered to no one or to the wrong request, a file not there answered as anything but missing, and a removal of
    // `Assets` handed to the mount, which `Files` would take a second turn to answer and which leaves the mount's own
    // refusal the only guard.
    let dir = Dir::new("capability-remove", &[("game.sav", b"an asset")]);
    dir.make(Namespace::Save, &[("game.sav", b"a save")]);
    let mut harness = Harness::of(Headless::program().with_cycle::<(Tick,)>().root_with::<Files>(dir.roots(2)))?;
    let files = harness.root::<Files>();
    let save = RemoveFile { namespace: Namespace::Save, path: checked("game.sav") };

    let removed = harness.ask(files, &save)?;
    assert_eq!(harness.answer(removed)?, Answered::Yes(FileRemoved::Removed));
    let again = harness.ask(files, &save)?;
    assert_eq!(harness.answer(again)?, Answered::Yes(FileRemoved::Missing));
    assert!(!dir.file(Namespace::Save, "game.sav").exists(), "the save is removed");

    harness.host().engine_mut().record_turns();
    // What the removals of the save ran is let go, so only what the removal of the asset runs is counted.
    let _ = harness.host().engine_mut().take_turned();
    let asset = harness.ask(files, &RemoveFile { namespace: Namespace::Assets, path: checked("game.sav") })?;
    assert_eq!(harness.answer(asset)?, Answered::Yes(FileRemoved::ReadOnly));
    let turns_of_files =
        harness.host().engine_mut().take_turned().iter().filter(|turn| turn.actor == files.seated()).count();
    assert_eq!(turns_of_files, 1, "the asking turn alone");
    assert_eq!(fs::read(dir.file(Namespace::Assets, "game.sav")).ok(), Some(b"an asset".to_vec()));

    Ok(())
}

#[test]
fn an_actor_lists_code_through_the_file_capability_and_assets_is_refused_in_the_turn_that_asks() -> Result<(), Unheard>
{
    // Catches a listing answered to no one or to the wrong request, a host that serves its runners not the capability's
    // job (every listing failed), and a listing of `Assets` handed to the mount, which `Files` would take a second turn
    // to answer and which leaves the mount's own refusal the only guard.
    let dir = Dir::new("capability-code", &[("a.wasm", b"an asset")]);
    dir.make(Namespace::Code, &[("guest.wasm", b"guest"), ("notes.txt", b"notes")]);
    let mut harness = Harness::of(Headless::program().with_cycle::<(Tick,)>().root_with::<Files>(dir.roots(2)))?;
    let files = harness.root::<Files>();
    harness.host().engine_mut().record_turns();

    let assets = harness.ask(files, &ListFiles { namespace: Namespace::Assets })?;
    assert_eq!(harness.answer(assets)?, Answered::Yes(FilesListed::NotListed));
    let turns_of_files =
        harness.host().engine_mut().take_turned().iter().filter(|turn| turn.actor == files.seated()).count();
    assert_eq!(turns_of_files, 1, "the asking turn alone");

    let code = harness.ask(files, &ListFiles { namespace: Namespace::Code })?;
    let listed = harness.answer(code)?;
    assert_eq!(listed, Answered::Yes(FilesListed::Listed { paths: vec![checked("guest.wasm")] }));

    Ok(())
}

#[test]
fn a_file_over_the_budget_fails_and_one_that_fills_it_is_read() -> Result<(), Unheard> {
    // Catches a read that loads a file over the blob budget into memory before refusing it, an off-by-one at the
    // budget boundary, and a file that grows past the budget while being read answered cut or read without end.
    let dir = Dir::new("budget", &[("fits.bin", &[1; 8]), ("over.bin", &[2; 9])]);
    let mut disk = Disk::within(dir.roots(1), 8)?;

    assert_eq!(disk.read(Namespace::Assets, "fits.bin")?, Ok(vec![1; 8]));
    assert_eq!(disk.read(Namespace::Assets, "over.bin")?, Err(Refused::Failed));

    let mut growing = Vec::new();
    assert_eq!(disk::read_capped(io::repeat(b'x'), &mut growing, 8), Err(Refused::Failed));
    assert_eq!(growing.len(), 9, "one byte past the budget is read, and no more");

    Ok(())
}

#[test]
fn a_worker_reads_each_file_into_the_buffer_handed_back_from_the_last() -> Result<(), Unheard> {
    // Catches a worker that reads each file into a new buffer, though the one it read the last into was handed back as
    // that read was let go of.
    let dir = Dir::new("reused", &[("big.bin", &[1; 3000])]);
    let mut disk = Disk::new(dir.roots(1))?;

    for _ in 0..5 {
        assert_eq!(disk.read(Namespace::Assets, "big.bin")?, Ok(vec![1; 3000]));
    }

    let PoolStats { allocated_buffers, reused_buffers, .. } = disk.pool_stats();
    assert_eq!((allocated_buffers, reused_buffers), (1, 4));

    Ok(())
}

#[test]
fn a_kept_buffer_too_large_for_a_file_is_kept_for_the_next_it_fits() -> Result<(), Unheard> {
    // Catches a small file read into a large kept buffer, which the budget for blobs would charge in full, and a kept
    // buffer that does not fit a read dropped rather than kept for the next.
    let dir = Dir::new("too-large", &[("big.bin", &[1; 3000]), ("small.bin", b"small")]);
    let mut disk = Disk::new(dir.roots(1))?;

    assert_eq!(disk.read(Namespace::Assets, "big.bin")?, Ok(vec![1; 3000]));
    assert_eq!(disk.read(Namespace::Assets, "small.bin")?, Ok(b"small".to_vec()));
    assert_eq!(disk.read(Namespace::Assets, "big.bin")?, Ok(vec![1; 3000]));

    let PoolStats { allocated_buffers, reused_buffers, .. } = disk.pool_stats();
    assert_eq!((allocated_buffers, reused_buffers), (2, 1));

    Ok(())
}

#[test]
fn a_part_lands_in_a_kept_buffer_that_fits_it() -> Result<(), Unheard> {
    // Catches a ranged read into a new buffer though one the worker keeps fits the part, as a whole file's read uses it.
    let dir = Dir::new("range-reused", &[("big.bin", &counting(3000))]);
    let mut disk = Disk::new(dir.roots(1))?;

    assert_eq!(disk.read(Namespace::Assets, "big.bin")?, Ok(counting(3000)));
    assert_eq!(disk.read_range("big.bin", 1000, 2000)?, Ok((counting(3000)[1000..].to_vec(), 3000)));

    let PoolStats { allocated_buffers, reused_buffers, .. } = disk.pool_stats();
    assert_eq!((allocated_buffers, reused_buffers), (1, 1));

    Ok(())
}

#[test]
fn a_read_refused_for_the_budget_takes_no_buffer() -> Result<(), Unheard> {
    // Catches a buffer made for a file or a range over the budget before it is refused, and a kept one lost to it.
    let dir = Dir::new("refused-buffer", &[("fits.bin", &[1; 8]), ("over.bin", &[2; 9])]);
    let mut disk = Disk::within(dir.roots(1), 8)?;

    assert_eq!(disk.read(Namespace::Assets, "fits.bin")?, Ok(vec![1; 8]));
    assert_eq!(disk.read(Namespace::Assets, "over.bin")?, Err(Refused::Failed));
    assert_eq!(disk.read_range("over.bin", 0, 9)?, Err(Refused::Failed));
    assert_eq!(disk.read(Namespace::Assets, "fits.bin")?, Ok(vec![1; 8]));

    let PoolStats { allocated_buffers, reused_buffers, .. } = disk.pool_stats();
    assert_eq!((allocated_buffers, reused_buffers), (1, 1));

    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn a_read_that_grows_past_the_budget_gives_its_buffer_back() -> Result<(), Unheard> {
    // Catches the buffer of a read that failed partway dropped rather than given back. A file the kernel makes as it is
    // read says it holds nothing, and so grows as it is read.
    let dir = Dir::new("grown-buffer", &[]);
    dir.make(Namespace::Assets, &[("beside.txt", b"beside")]);
    let linked = symlink("/proc/self/status", dir.file(Namespace::Assets, "grows"));
    assert!(linked.is_ok(), "the test's link is made");
    let mut disk = Disk::within(dir.roots(1), 8)?;

    assert_eq!(disk.read(Namespace::Assets, "grows")?, Err(Refused::Failed));

    assert_eq!(disk.pool_stats().returned_buffers, 1);

    Ok(())
}

#[cfg(unix)]
#[test]
fn a_fifo_is_refused_without_blocking_its_worker() -> Result<(), Unheard> {
    // Catches a worker that opens a non-regular file before checking its type, which blocks a worker for good
    // on a FIFO with no writer.
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let dir = Dir::new("fifo", &[("after.txt", b"after")]);
    let fifo = dir.file(Namespace::Assets, "pipe");
    let Ok(path) = CString::new(fifo.as_os_str().as_bytes()) else {
        panic!("the FIFO path holds no NUL byte");
    };
    // SAFETY: `path` is a valid NUL-terminated C string pointing inside this test's temporary directory.
    let made = unsafe { libc::mkfifo(path.as_ptr(), 0o600) };
    assert_eq!(made, 0, "the test creates a FIFO");
    let mut disk = Disk::new(dir.roots(1))?;

    assert_eq!(disk.read(Namespace::Assets, "pipe")?, Err(Refused::Failed));
    assert_eq!(disk.read(Namespace::Assets, "after.txt")?, Ok(b"after".to_vec()));

    Ok(())
}

/// The bytes of a test's file: 0, 1, 2, and on, round again past 255, so a part read from the wrong place reads other
/// bytes.
fn counting(count: usize) -> Vec<u8> {
    (0..=u8::MAX).cycle().take(count).collect()
}

#[test]
fn a_file_larger_than_the_budget_is_read_whole_in_parts_that_fit() -> Result<(), Unheard> {
    // Catches a seek to the wrong place or none, a part cut short of its range or run past it, a total that is the
    // part's length rather than the file's, and a last part past the file's end refused rather than cut back to it.
    let file = counting(1000);
    let dir = Dir::new("range-parts", &[("big.bin", &file)]);
    let mut disk = Disk::within(dir.roots(2), 64)?;
    assert_eq!(disk.read(Namespace::Assets, "big.bin")?, Err(Refused::Failed), "the whole file is over the budget");

    let mut read = Vec::new();
    for offset in (0..1000).step_by(64) {
        let Ok((bytes, total_bytes)) = disk.read_range("big.bin", offset, 64)? else {
            panic!("the part at {offset} is read");
        };
        assert_eq!(total_bytes, 1000);
        read.extend(bytes);
    }

    assert_eq!(read, file);

    Ok(())
}

#[test]
fn a_range_at_or_past_the_end_reads_nothing_and_the_file_s_total() -> Result<(), Unheard> {
    // Catches a range beginning at the end or past it refused or failed, a seek past the end read as an error, and an
    // offset whose end overflows as the range's length is added to it.
    let dir = Dir::new("range-end", &[("small.bin", &counting(10))]);
    let mut disk = Disk::new(dir.roots(1))?;

    for offset in [10, 11, u64::MAX] {
        assert_eq!(disk.read_range("small.bin", offset, 8)?, Ok((Vec::new(), 10)), "at {offset}");
    }
    assert_eq!(disk.read_range("small.bin", 6, 8)?, Ok((counting(10)[6..].to_vec(), 10)));

    Ok(())
}

#[test]
fn a_range_of_a_missing_file_or_a_directory_is_missing_and_one_over_the_budget_fails_unread() -> Result<(), Unheard> {
    // Catches a missing file or a directory answered as a failure the asker cannot tell from a broken disk, and a range
    // asking more than the budget read before it is refused, though the file holds less.
    let dir = Dir::new("range-refused", &[("tiles/grass.png", b"grass")]);
    let mut disk = Disk::within(dir.roots(1), 8)?;

    assert_eq!(disk.read_range("tiles/stone.png", 0, 8)?, Err(Refused::Missing));
    assert_eq!(disk.read_range("tiles", 0, 8)?, Err(Refused::Missing));
    assert_eq!(disk.read_range("tiles/grass.png", 0, 8)?, Ok((b"grass".to_vec(), 5)));
    assert_eq!(disk.read_range("tiles/grass.png", 0, 9)?, Err(Refused::Failed));

    Ok(())
}

#[test]
fn an_actor_reads_a_file_in_parts_through_the_file_capability() -> Result<(), Unheard> {
    // Catches a mount that hands its workers no ranged (every part failed), a part answered to
    // the wrong request, a range's offset or length dropped on the way to the worker, and a missing file answered as
    // anything but missing.
    let file = counting(300);
    let dir = Dir::new("capability-range", &[("big.bin", &file)]);
    let mut harness = Harness::of(Headless::program().with_cycle::<(Tick,)>().root_with::<Files>(dir.roots(2)))?;
    let files = harness.root::<Files>();
    let part = |offset| ReadRange { namespace: Namespace::Assets, path: checked("big.bin"), offset, bytes: 128 };

    let asked: Vec<_> =
        [0, 128, 256].into_iter().map(|offset| harness.ask(files, &part(offset))).collect::<Result<_, _>>()?;
    let missing = harness
        .ask(files, &ReadRange { namespace: Namespace::Assets, path: checked("none.bin"), offset: 0, bytes: 8 })?;
    let answers = harness.answers(asked)?;

    let mut read = Vec::new();
    for answer in answers {
        let Answered::Yes(RangeRead::Read { bytes, total_bytes: 300 }) = answer else {
            panic!("each part is read, with the file's total");
        };
        read.extend_from_slice(harness.read(&bytes).unwrap_or_default());
    }
    assert_eq!(read, file);
    let Answered::Yes(RangeRead::Missing) = harness.answer(missing)? else {
        panic!("the file not there is missing");
    };

    Ok(())
}

#[test]
fn staged_parts_land_beside_the_file_and_replace_it_whole_once_committed() -> Result<(), Unheard> {
    // Catches a part written over the file where a reader sees it, a sibling not renamed over the file or left behind
    // once committed, and parts landing out of the order written.
    let dir = Dir::new("staged-commit", &[]);
    let mut disk = Disk::new(dir.roots(2))?;
    assert_eq!(disk.write(Namespace::Save, "slots/game.sav", b"old")?, FileWritten::Written);

    assert_eq!(disk.open_staged(7, Namespace::Save, "slots/game.sav")?, FileWritten::Written);
    assert_eq!(disk.write_staged(7, b"first-")?, FileWritten::Written);
    assert_eq!(disk.write_staged(7, b"second")?, FileWritten::Written);
    assert_eq!(disk.read(Namespace::Save, "slots/game.sav")?, Ok(b"old".to_vec()));
    assert_eq!(dir.beside("slots/game.sav").len(), 2, "the parts are in a sibling of the file");
    assert_eq!(disk.commit_staged(7)?, FileWritten::Written);

    assert_eq!(disk.read(Namespace::Save, "slots/game.sav")?, Ok(b"first-second".to_vec()));
    assert_eq!(dir.beside("slots/game.sav"), vec![String::from("game.sav")]);
    assert_eq!(disk.write_staged(7, b"late")?, FileWritten::Failed);
    assert_eq!(disk.commit_staged(7)?, FileWritten::Failed);

    Ok(())
}

#[test]
fn a_staged_write_of_no_parts_commits_an_empty_file_beneath_directories_it_makes() -> Result<(), Unheard> {
    // Catches a sibling made only by a first part, so a commit of none renames nothing, and an open that does not make
    // the directories its path names.
    let dir = Dir::new("staged-empty", &[]);
    let mut disk = Disk::new(dir.roots(2))?;

    assert_eq!(disk.open_staged(0, Namespace::Save, "deep/er/empty")?, FileWritten::Written);
    assert_eq!(disk.commit_staged(0)?, FileWritten::Written);

    assert_eq!(disk.read(Namespace::Save, "deep/er/empty")?, Ok(Vec::new()));

    Ok(())
}

#[test]
fn a_discarded_staged_write_leaves_the_file_as_it_was_and_no_sibling() -> Result<(), Unheard> {
    // Catches a discard that lands its parts, or leaves its sibling on the disk, and one asked twice that fails.
    let dir = Dir::new("staged-discard", &[]);
    let mut disk = Disk::new(dir.roots(2))?;
    assert_eq!(disk.write(Namespace::Save, "kept", b"old")?, FileWritten::Written);
    assert_eq!(disk.open_staged(1, Namespace::Save, "kept")?, FileWritten::Written);
    assert_eq!(disk.open_staged(2, Namespace::Save, "fresh")?, FileWritten::Written);
    assert_eq!(disk.write_staged(1, b"discarded")?, FileWritten::Written);
    assert_eq!(disk.write_staged(2, b"discarded")?, FileWritten::Written);

    assert_eq!(disk.discard_staged(1)?, FileWritten::Written);
    assert_eq!(disk.discard_staged(2)?, FileWritten::Written);

    assert_eq!(disk.read(Namespace::Save, "kept")?, Ok(b"old".to_vec()));
    assert_eq!(disk.read(Namespace::Save, "fresh")?, Err(Refused::Missing));
    assert_eq!(dir.beside("kept"), vec![String::from("kept")]);
    assert_eq!(disk.discard_staged(1)?, FileWritten::Written);

    Ok(())
}

#[test]
fn a_staged_write_still_open_as_the_engine_is_dropped_leaves_no_sibling() -> Result<(), Unheard> {
    // Catches a sibling of a staged write that no commit or discard came for, left on the disk for good.
    let dir = Dir::new("staged-dropped", &[]);
    let mut disk = Disk::new(dir.roots(2))?;
    assert_eq!(disk.open_staged(3, Namespace::Save, "slot")?, FileWritten::Written);
    assert_eq!(disk.write_staged(3, b"abandoned")?, FileWritten::Written);

    drop(disk);

    assert_eq!(dir.beside("slot"), Vec::<String>::new());

    Ok(())
}

#[test]
fn the_mount_stages_no_asset() -> Result<(), Unheard> {
    // Catches a staged write of a namespace that is not written, whose commit would replace an asset.
    let dir = Dir::new("staged-assets", &[("a.txt", b"a")]);
    let mut disk = Disk::new(dir.roots(2))?;

    assert_eq!(disk.open_staged(0, Namespace::Assets, "a.txt")?, FileWritten::ReadOnly);
    assert_eq!(disk.open_staged(1, Namespace::Code, "a.wasm")?, FileWritten::ReadOnly);
    assert_eq!(disk.commit_staged(0)?, FileWritten::Failed);
    assert_eq!(disk.read(Namespace::Assets, "a.txt")?, Ok(b"a".to_vec()));

    Ok(())
}

#[test]
fn an_actor_writes_a_save_in_parts_through_the_file_capability() -> Result<(), Unheard> {
    // Catches a mount that hands its workers no staged step, a staged write not watched or ended so the
    // file's next write never runs, and parts that do not reach the disk in order.
    let dir = Dir::new("capability-staged", &[]);
    let mut harness = Harness::of(Headless::program().with_cycle::<(Tick,)>().root_with::<Files>(dir.roots(2)))?;
    let files = harness.root::<Files>();
    let open = harness.ask(files, &OpenStaged { namespace: Namespace::Save, path: checked("big/file") })?;
    let Answered::Yes(StagedOpened::Opened { staged }) = harness.answer(open)? else {
        panic!("the staged write opens");
    };

    let mut parts = Vec::new();
    for part in [&b"one,"[..], b"two,", b"three"] {
        let bytes = harness.put(part.to_vec())?;
        parts.push(harness.ask(staged, &WritePart { bytes })?);
    }
    let commit = harness.ask(staged, &CommitStaged)?;
    let after = write_file(&mut harness, Namespace::Save, "big/file", b"after", Writes::Append);
    let after = harness.ask(files, &after)?;

    assert_eq!(harness.answers(parts)?, vec![Answered::Yes(FileWritten::Written); 3]);
    assert_eq!(harness.answer(commit)?, Answered::Yes(FileWritten::Written));
    assert_eq!(harness.answer(after)?, Answered::Yes(FileWritten::Written));
    assert_eq!(fs::read(dir.file(Namespace::Save, "big/file")).ok(), Some(b"one,two,threeafter".to_vec()));
    assert_eq!(dir.beside("big/file"), vec![String::from("file")]);

    Ok(())
}

/// A moment the test stamps a file with: whole milliseconds, which every disk keeps.
const STAMPED: WallTime = WallTime::from_millis(1_700_000_000_123);

#[test]
fn the_mount_states_a_file_in_each_namespace_beneath_its_directory_without_reading_it() -> Result<(), Unheard> {
    // Catches a stat of the wrong namespace's directory, a size read from what fits the budget rather than the file, a
    // stat that reads the file and so refuses one over the budget, and a time of a change dropped, taken from the
    // wrong clock, or cut to seconds.
    let dir = Dir::new("stat", &[("big.bin", &counting(100))]);
    dir.make(Namespace::Save, &[("slots/one.sav", b"a save"), ("big.bin", b"save")]);
    dir.make(Namespace::Code, &[("guest.wasm", b"module")]);
    for (namespace, path) in
        [(Namespace::Assets, "big.bin"), (Namespace::Save, "slots/one.sav"), (Namespace::Code, "guest.wasm")]
    {
        dir.stamp(namespace, path, STAMPED);
    }
    let mut disk = Disk::within(dir.roots(1), 8)?;

    assert_eq!(disk.read(Namespace::Assets, "big.bin")?, Err(Refused::Failed));
    assert_eq!(disk.stat(Namespace::Assets, "big.bin")?, FileStat::Found { bytes: 100, modified: Some(STAMPED) });
    assert_eq!(disk.stat(Namespace::Save, "slots/one.sav")?, FileStat::Found { bytes: 6, modified: Some(STAMPED) });
    assert_eq!(disk.stat(Namespace::Code, "guest.wasm")?, FileStat::Found { bytes: 6, modified: Some(STAMPED) });
    let FileStat::Found { bytes: 4, .. } = disk.stat(Namespace::Save, "big.bin")? else {
        panic!("the save of the asset's name is the save's");
    };

    Ok(())
}

#[test]
fn a_stat_of_no_file_or_of_a_directory_is_missing_as_a_read_of_it_is() -> Result<(), Unheard> {
    // Catches a directory stated as a file of its entry's size, where a read of it is missing; a path beneath a file
    // answered failed rather than missing; and a file not there answered as a broken disk.
    let dir = Dir::new("stat-missing", &[("a.txt", b"a")]);
    dir.make(Namespace::Save, &[("slots/one.sav", b"one")]);
    let mut disk = Disk::new(dir.roots(1))?;

    assert_eq!(disk.stat(Namespace::Save, "slots")?, FileStat::Missing);
    assert_eq!(disk.stat(Namespace::Save, "slots/two.sav")?, FileStat::Missing);
    assert_eq!(disk.stat(Namespace::Assets, "a.txt/b.txt")?, FileStat::Missing);
    assert_eq!(disk.stat(Namespace::Code, "guest.wasm")?, FileStat::Missing);

    Ok(())
}

/// The wall time `secs` seconds and `millis` milliseconds after the Unix epoch, as a test sets a file's.
fn at(secs: u64, millis: u64) -> WallTime {
    WallTime::from_millis(secs * 1000 + millis)
}

impl Dir {
    /// Sets when the save at `path` was last written to `modified`.
    fn touch(&self, path: &str, modified: WallTime) {
        let file = self.file(Namespace::Save, path);
        let moment = UNIX_EPOCH + Duration::from_millis(modified.millis());
        let set = File::options().write(true).open(&file).and_then(|opened| opened.set_modified(moment));
        assert!(set.is_ok(), "the save `{path}` has its time set");
    }
}

/// The entry of the save at `path` of `bytes` bytes, last written at `modified`.
fn entry(path: &str, bytes: u64, modified: WallTime) -> FileEntry {
    FileEntry { path: checked(path), bytes, modified }
}

#[test]
fn saves_are_listed_however_deep_with_their_sizes_and_times_sorted_by_path() -> Result<(), Unheard> {
    // Catches a walk that stops at the namespace's first level, a path relative to the directory it was found in
    // rather than the namespace, a size or a time not the file's (a directory's, or the time it was read), entries in
    // the order the disk gave, and one that fails on a name no path spells, rather than leaving it out; and one that
    // lists or walks a hidden name, a write's sibling among them.
    let dir = Dir::new("entries", &[("assets-only", b"an asset")]);
    dir.make(
        Namespace::Save,
        &[
            ("slot", b"one"),
            ("cache/ab/deadbeef", b"twelve bytes"),
            ("cache/a", b""),
            ("cache/ab/.deadbeef.1-0.saving", b"half"),
            (".hidden/inside", b"hidden"),
            ("Upper/inside", b"upper"),
            ("Upper.sav", b"upper"),
        ],
    );
    let times = [("slot", at(1_700_000_000, 250)), ("cache/ab/deadbeef", at(1_600_000_000, 0)), ("cache/a", at(5, 7))];
    for (path, modified) in times {
        dir.touch(path, modified);
    }
    let mut disk = Disk::new(dir.roots(2))?;

    let listed = disk.entries(Namespace::Save, None)?;

    let expected = vec![
        entry("cache/a", 0, at(5, 7)),
        entry("cache/ab/deadbeef", 12, at(1_600_000_000, 0)),
        entry("slot", 3, at(1_700_000_000, 250)),
    ];
    assert_eq!(listed, EntriesListed::Listed { entries: expected });

    Ok(())
}

#[cfg(unix)]
#[test]
fn a_stat_of_a_fifo_fails_without_opening_it() -> Result<(), Unheard> {
    // Catches a stat that opens what it states, which blocks its worker for good on a FIFO with no writer, and a FIFO
    // stated as a file of no bytes, which an asker would then read.
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let dir = Dir::new("stat-fifo", &[("after.txt", b"after")]);
    let fifo = dir.file(Namespace::Assets, "pipe");
    let Ok(path) = CString::new(fifo.as_os_str().as_bytes()) else {
        panic!("the FIFO path holds no NUL byte");
    };
    // SAFETY: `path` is a valid NUL-terminated C string pointing inside this test's temporary directory.
    let made = unsafe { libc::mkfifo(path.as_ptr(), 0o600) };
    assert_eq!(made, 0, "the test creates a FIFO");
    let mut disk = Disk::new(dir.roots(1))?;

    assert_eq!(disk.stat(Namespace::Assets, "pipe")?, FileStat::Failed);
    let FileStat::Found { bytes: 5, .. } = disk.stat(Namespace::Assets, "after.txt")? else {
        panic!("the file after the FIFO is stated");
    };

    Ok(())
}

#[test]
fn an_actor_states_files_through_the_file_capability_as_its_writes_and_removals_leave_them() -> Result<(), Unheard> {
    // Catches a mount that hands its workers no stat (every stat failed), a stat answered to the
    // wrong request, a budget for blobs that refuses a stat of a file too large to read, and a stat that sees a save
    // as it was before a write or a removal answered since.
    let dir = Dir::new("capability-stat", &[("big.bin", &counting(100))]);
    dir.stamp(Namespace::Assets, "big.bin", STAMPED);
    let program = Headless::program()
        .with_engine(EngineSettings { blob_bytes: 32, ..Default::default() })
        .with_cycle::<(Tick,)>()
        .root_with::<Files>(dir.roots(2));
    let mut harness = Harness::of(program)?;
    let files = harness.root::<Files>();
    let save = StatFile { namespace: Namespace::Save, path: checked("slot.sav") };

    let big = harness.ask(files, &StatFile { namespace: Namespace::Assets, path: checked("big.bin") })?;
    let none = harness.ask(files, &save)?;
    let answers = harness.answers((big, none))?;
    assert_eq!(
        answers,
        (Answered::Yes(FileStat::Found { bytes: 100, modified: Some(STAMPED) }), Answered::Yes(FileStat::Missing))
    );

    let write = write_file(&mut harness, Namespace::Save, "slot.sav", b"saved", Writes::Whole);
    let written = harness.ask(files, &write)?;
    assert_eq!(harness.answer(written)?, Answered::Yes(FileWritten::Written));
    let stated = harness.ask(files, &save)?;
    let Answered::Yes(FileStat::Found { bytes: 5, modified: Some(_) }) = harness.answer(stated)? else {
        panic!("the written save is stated with its size and a time of its change");
    };

    let removed = harness.ask(files, &RemoveFile { namespace: Namespace::Save, path: checked("slot.sav") })?;
    assert_eq!(harness.answer(removed)?, Answered::Yes(FileRemoved::Removed));
    let stated = harness.ask(files, &save)?;
    assert_eq!(harness.answer(stated)?, Answered::Yes(FileStat::Missing));

    Ok(())
}

#[cfg(unix)]
#[test]
fn a_link_in_the_saves_is_neither_listed_nor_followed() -> Result<(), Unheard> {
    // Catches a walk that follows a link out of the namespace, or round a loop back into it, and lists a link as the
    // file it points at.
    let dir = Dir::new("entries-links", &[("outside", b"an asset")]);
    dir.make(Namespace::Save, &[("kept", b"kept")]);
    let save = dir.file(Namespace::Save, "");
    let linked = symlink(dir.0.root(), save.join("out"))
        .and_then(|()| symlink(&save, save.join("loop")))
        .and_then(|()| symlink(save.join("kept"), save.join("again")));
    assert!(linked.is_ok(), "the test's links are made");
    let mut disk = Disk::new(dir.roots(1))?;

    let EntriesListed::Listed { entries: listed } = disk.entries(Namespace::Save, None)? else {
        panic!("the saves are listed");
    };

    let paths: Vec<&str> = listed.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, vec!["kept"]);

    Ok(())
}

#[test]
fn a_prefix_lists_beneath_it_with_whole_paths_and_one_naming_no_directory_is_missing() -> Result<(), Unheard> {
    // Catches a prefix compared as text, so a sibling that begins with its name is listed; paths cut back to the
    // prefix, which no read could then find; a prefix naming a file listed as that file, or as an empty directory; and
    // a namespace with no directory yet answered as empty, or failed.
    let dir = Dir::new("entries-prefix", &[]);
    let mut disk = Disk::new(dir.roots(1))?;
    assert_eq!(disk.entries(Namespace::Save, None)?, EntriesListed::Missing);
    dir.make(Namespace::Save, &[("cache/ab/deadbeef", b"beef"), ("cached", b"not beneath"), ("empty/.kept", b"")]);

    let EntriesListed::Listed { entries: listed } = disk.entries(Namespace::Save, Some("cache"))? else {
        panic!("the cache is listed");
    };
    let paths: Vec<&str> = listed.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, vec!["cache/ab/deadbeef"]);
    assert_eq!(disk.read(Namespace::Save, listed[0].path.as_str())?, Ok(b"beef".to_vec()));

    assert_eq!(disk.entries(Namespace::Save, Some("empty"))?, EntriesListed::Listed { entries: Vec::new() });
    assert_eq!(disk.entries(Namespace::Save, Some("nothing"))?, EntriesListed::Missing);
    assert_eq!(disk.entries(Namespace::Save, Some("cached"))?, EntriesListed::Missing);
    assert_eq!(disk.entries(Namespace::Save, Some("cached/below"))?, EntriesListed::Missing);

    Ok(())
}

#[test]
fn a_staged_write_open_is_not_listed_until_it_is_committed() -> Result<(), Unheard> {
    // Catches a staged write's sibling listed as a file of its own, whose path no read could find, and the file it
    // replaces listed with the parts written so far rather than as it was.
    let dir = Dir::new("entries-staged", &[]);
    let mut disk = Disk::new(dir.roots(2))?;
    assert_eq!(disk.write(Namespace::Save, "slots/game.sav", b"old")?, FileWritten::Written);
    assert_eq!(disk.open_staged(4, Namespace::Save, "slots/game.sav")?, FileWritten::Written);
    assert_eq!(disk.write_staged(4, b"newer bytes")?, FileWritten::Written);
    assert_eq!(dir.beside("slots/game.sav").len(), 2, "the parts are in a sibling of the file");

    assert_eq!(disk.sizes(Namespace::Save)?, vec![(String::from("slots/game.sav"), 3)]);
    assert_eq!(disk.commit_staged(4)?, FileWritten::Written);
    assert_eq!(disk.sizes(Namespace::Save)?, vec![(String::from("slots/game.sav"), 11)]);

    Ok(())
}

#[test]
fn the_mount_lists_the_entries_of_no_namespace_not_written() -> Result<(), Unheard> {
    // Catches a mount that walks the assets or the modules when asked directly, past the capability's check.
    let dir = Dir::new("entries-assets", &[("a.txt", b"a")]);
    dir.make(Namespace::Code, &[("a.wasm", b"a")]);
    let mut disk = Disk::new(dir.roots(1))?;

    for mount in [Mount::assets(), Mount::code()] {
        let asked = disk.harness.ask(disk.mount, &MountListEntries { mount, prefix: None })?;
        assert_eq!(disk.harness.answer(asked)?, Answered::Yes(EntriesListed::NotListed));
    }

    Ok(())
}

#[test]
fn an_actor_lists_saves_through_the_file_capability_and_assets_is_refused_in_the_turn_that_asks() -> Result<(), Unheard>
{
    // Catches a mount that hands its workers no listing (every listing failed), a prefix lost
    // on the way to the mount, a staged write open through the capability listed, and a listing of `Assets` handed
    // to a job, which `Files` would take a second turn to answer.
    let dir = Dir::new("capability-entries", &[("a.txt", b"an asset")]);
    dir.make(Namespace::Save, &[("cache/ab/deadbeef", b"beef"), ("slot", b"slot")]);
    dir.touch("cache/ab/deadbeef", at(1_650_000_000, 125));
    let mut harness = Harness::of(Headless::program().with_cycle::<(Tick,)>().root_with::<Files>(dir.roots(2)))?;
    let files = harness.root::<Files>();
    harness.host().engine_mut().record_turns();
    let assets = harness.ask(files, &ListEntries { namespace: Namespace::Assets, prefix: None })?;
    assert_eq!(harness.answer(assets)?, Answered::Yes(EntriesListed::NotListed));
    let turns_of_files =
        harness.host().engine_mut().take_turned().iter().filter(|turn| turn.actor == files.seated()).count();
    assert_eq!(turns_of_files, 1, "the asking turn alone");

    let open = harness.ask(files, &OpenStaged { namespace: Namespace::Save, path: checked("cache/ab/staged") })?;
    let Answered::Yes(StagedOpened::Opened { staged }) = harness.answer(open)? else {
        panic!("the staged write opens");
    };
    let bytes = harness.put(b"in flight".to_vec())?;
    let part = harness.ask(staged, &WritePart { bytes })?;
    assert_eq!(harness.answer(part)?, Answered::Yes(FileWritten::Written));

    let cache = ListEntries { namespace: Namespace::Save, prefix: Some(checked("cache")) };
    let listed = harness.ask(files, &cache)?;
    let entries = vec![entry("cache/ab/deadbeef", 4, at(1_650_000_000, 125))];
    assert_eq!(harness.answer(listed)?, Answered::Yes(EntriesListed::Listed { entries }));

    Ok(())
}

#[test]
fn the_cache_is_written_staged_stated_removed_and_listed_in_a_directory_of_its_own() -> Result<(), Unheard> {
    // Catches `Cache` routed to the saves' directory, so a cache entry overwrites a save of the same name, an eviction
    // removes a save, or the cache's listing counts the saves as entries of its own.
    let dir = Dir::new("cache-apart", &[]);
    let mut disk = Disk::new(dir.roots(2))?;
    assert_eq!(disk.write(Namespace::Save, "a/b/c/1f", b"a save")?, FileWritten::Written);
    assert_eq!(disk.write(Namespace::Cache, "a/b/c/1f", b"cached")?, FileWritten::Written);
    assert_eq!(disk.open_staged(5, Namespace::Cache, "d/e/f/2a")?, FileWritten::Written);
    assert_eq!(disk.write_staged(5, b"staged entry")?, FileWritten::Written);
    assert_eq!(disk.commit_staged(5)?, FileWritten::Written);

    assert_eq!(fs::read(dir.file(Namespace::Cache, "a/b/c/1f")).ok(), Some(b"cached".to_vec()));
    assert_eq!(fs::read(dir.file(Namespace::Cache, "d/e/f/2a")).ok(), Some(b"staged entry".to_vec()));
    assert_eq!(disk.sizes(Namespace::Cache)?, vec![(String::from("a/b/c/1f"), 6), (String::from("d/e/f/2a"), 12)]);
    assert_eq!(disk.stat(Namespace::Save, "d/e/f/2a")?, FileStat::Missing);
    assert_eq!(disk.sizes(Namespace::Save)?, vec![(String::from("a/b/c/1f"), 6)]);

    assert_eq!(disk.remove(Namespace::Cache, "a/b/c/1f")?, FileRemoved::Removed);
    assert_eq!(disk.read(Namespace::Cache, "a/b/c/1f")?, Err(Refused::Missing));
    assert_eq!(disk.read(Namespace::Save, "a/b/c/1f")?, Ok(b"a save".to_vec()));

    Ok(())
}

#[test]
fn an_actor_writes_the_cache_in_parts_through_the_file_capability_beside_a_save_of_one_name() -> Result<(), Unheard> {
    // Catches a host whose mount refuses `Cache` as a namespace not written, and a staged cache write committed
    // into the saves' directory, or over a save of the same name written through the capability at once.
    let dir = Dir::new("capability-cache", &[]);
    let mut harness = Harness::of(Headless::program().with_cycle::<(Tick,)>().root_with::<Files>(dir.roots(2)))?;
    let files = harness.root::<Files>();
    let save = write_file(&mut harness, Namespace::Save, "slot", b"a save", Writes::Whole);
    let saving = harness.ask(files, &save)?;
    let open = harness.ask(files, &OpenStaged { namespace: Namespace::Cache, path: checked("slot") })?;
    let Answered::Yes(StagedOpened::Opened { staged }) = harness.answer(open)? else {
        panic!("the staged cache write opens");
    };

    let bytes = harness.put(b"cached".to_vec())?;
    let part = harness.ask(staged, &WritePart { bytes })?;
    let commit = harness.ask(staged, &CommitStaged)?;

    let written = Answered::Yes(FileWritten::Written);
    assert_eq!(harness.answers((saving, part, commit))?, (written.clone(), written.clone(), written));
    assert_eq!(fs::read(dir.file(Namespace::Cache, "slot")).ok(), Some(b"cached".to_vec()));
    assert_eq!(fs::read(dir.file(Namespace::Save, "slot")).ok(), Some(b"a save".to_vec()));
    let listed = harness.ask(files, &ListEntries { namespace: Namespace::Cache, prefix: None })?;
    let Answered::Yes(EntriesListed::Listed { entries }) = harness.answer(listed)? else {
        panic!("the cache is listed");
    };
    let paths: Vec<&str> = entries.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, vec!["slot"]);

    Ok(())
}

#[test]
fn a_mount_reads_as_many_files_at_once_as_it_has_workers_and_the_rest_in_the_order_asked() -> Result<(), Unheard> {
    // Catches a mount that hands its workers one request between them, so a slow read holds up every other; one that
    // hands a busy worker a second request, which waits behind its first though another worker comes free; and one
    // that leaves what waits unread once its workers are idle again.
    let files: Vec<(String, [u8; 1])> = (0..5u8).map(|number| (format!("{number}.txt"), [number])).collect();
    let laid: Vec<(&str, &[u8])> = files.iter().map(|(path, bytes)| (path.as_str(), &bytes[..])).collect();
    let dir = Dir::new("parallel", &laid);
    let engine = Engine::new(NonZeroUsize::MIN, 1 << 20, 0, 1 << 20, 0).ready();
    let mut harness = Harness::bare(engine)?;
    harness.add_root::<DirectoriesMount>(&(), DirectoriesConfig::new(&dir.roots(3), 1 << 20))?;
    let mount = harness.root::<DirectoriesMount>();
    harness.add_root::<Files>(&(), FilesConfig::mounting(RegisterMount::namespaces(mount.protocol())))?;
    let capability = harness.root::<Files>();

    let asked = files.iter().map(|(path, _)| harness.ask(capability, &asset(path))).collect::<Result<Vec<_>, _>>()?;
    harness.settle();

    assert_eq!(Steps::engine(harness.host()).blocking_in_flight().len(), 3, "a read is with each worker");
    assert!(harness.pump_one_blocking());
    harness.settle();
    assert_eq!(Steps::engine(harness.host()).blocking_in_flight().len(), 3, "the worker that answered has the next");
    let answered: Vec<bool> = asked.iter().map(|asked| harness.is_answered(asked)).collect();
    assert_eq!(answered, [true, false, false, false, false], "the first read asked is the first answered");

    harness.settle_blocking();
    for (answered, (path, expected)) in harness.answers(asked)?.into_iter().zip(&files) {
        let FileRead::Read { bytes } = yes(answered) else {
            panic!("`{path}` is read");
        };
        assert_eq!(harness.read(&bytes), Some(&expected[..]));
    }

    Ok(())
}

#[test]
fn the_steps_of_a_staged_write_asked_at_once_are_done_in_the_order_asked_by_many_workers() -> Result<(), Unheard> {
    // Catches two steps of one staged write with two workers at once, which land out of order or commit a file with
    // parts still to come.
    let dir = Dir::new("staged-together", &[]);
    let mut disk = Disk::new(dir.roots(4))?;
    let open = MountOpenStaged { number: 9, mount: Mount::save(), path: checked("log") };

    let mut steps = vec![disk.harness.ask(disk.mount, &open)?];
    for number in 0..32u8 {
        let bytes = disk.harness.put(vec![number; 3])?;
        steps.push(disk.harness.ask(disk.mount, &MountWriteStaged { number: 9, bytes })?);
    }
    steps.push(disk.harness.ask(disk.mount, &MountCommitStaged { number: 9 })?);

    assert_eq!(disk.harness.answers(steps)?, vec![Answered::Yes(FileWritten::Written); 34]);
    let expected: Vec<u8> = (0..32u8).flat_map(|number| [number; 3]).collect();
    assert_eq!(disk.read(Namespace::Save, "log")?, Ok(expected));
    assert_eq!(dir.beside("log"), vec![String::from("log")]);

    Ok(())
}

/// A program's root, which reads an asset as it begins, and keeps what it was answered.
#[derive(Bound)]
#[kind(name = "aether.test.files.reader")]
struct Reader {
    read: Seen,
}

/// What a [`Reader`] was answered.
#[derive(Bound)]
enum Seen {
    /// Nothing yet.
    Asked,
    /// The bytes of its file.
    File { bytes: Bytes },
    /// Anything else.
    Refused,
}

/// What a [`Reader`] keeps for its read.
#[derive(Debug, Bound)]
#[kind(name = "aether.test.files.seeing")]
struct Seeing;

#[actor(depends(Files))]
impl Reader {
    fn begin(_: Seeing, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Files>(())).ask(&asset("a.txt"), &Seeing)?;

        Ok(Self { read: Seen::Asked })
    }

    #[answer]
    fn saw(&mut self, (answered, Seeing): (Answered<FileRead>, Seeing), _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.read = match answered {
            Answered::Yes(FileRead::Read { bytes }) => Seen::File { bytes },
            Answered::Yes(_) | Answered::No(_) => Seen::Refused,
        };

        Ok(())
    }
}

impl Bootstrap<Headless> for Reader {
    const SECTION: &'static str = "reader";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Headless, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), Seeing)?;

        Ok(())
    }
}

#[test]
fn a_root_begun_after_the_capability_reads_a_file_as_it_begins() -> Result<(), Unheard> {
    // Catches a capability whose namespaces are mounted by mail, which a root's first ask can arrive before and be
    // answered unavailable.
    let dir = Dir::new("first-turn", &[("a.txt", b"a")]);
    let program = Headless::program().with_cycle::<(Tick,)>().root_with::<Files>(dir.roots(1)).root::<Reader>();
    let mut harness = Harness::of(program)?;
    let reader = harness.root::<Reader>();

    harness.wait_until(|harness| Ok((!matches!(harness.state(reader)?.read, Seen::Asked)).then_some(())))?;

    let Seen::File { bytes } = &harness.state(reader)?.read else {
        panic!("the asset is read, not unavailable");
    };
    let bytes = bytes.clone();
    assert_eq!(harness.read(&bytes), Some(&b"a"[..]));

    Ok(())
}

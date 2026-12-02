//! The native host's storage, and the file capability on the headless host (ADR-0032, ADR-0039, ADR-0054).

use super::*;
use aethereal_actor::{Answered, Tick, WallTime};
use aethereal_files::{
    CommitStaged, EntriesListed, FileRead, FileRemoved, FileStat, FileWritten, FilesListed, ListEntries, ListFiles,
    OpenStaged, RangeRead, ReadFile, ReadRange, RemoveFile, StagedOpened, StatFile, WriteFile, WritePart, Writes,
};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Host};
use std::env;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::process;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A read budget roomy enough for the small test files that do not test the limit.
const BUDGET_BYTES: usize = 1 << 20;

/// A directory of files, named for `test`, removed when dropped: the assets' directory, and the saves' and the code's
/// beside it.
struct Dir(PathBuf);

impl Dir {
    /// A directory whose assets are `files`, each a path beneath the assets' directory and its bytes, and with no
    /// saves and no code.
    fn new(test: &str, files: &[(&str, &[u8])]) -> Self {
        let root = env::temp_dir().join(format!("aethereal-files-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&root);
        let dir = Self(root);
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

    /// Settings naming its assets', saves', code's, and cache's directories, read and written on `readers` threads.
    fn roots(&self, readers: u32) -> FileRoots {
        let assets = self.0.join("assets").display().to_string();
        let save = self.0.join("save").display().to_string();
        let code = self.0.join("code").display().to_string();
        let cache = self.0.join("cache").display().to_string();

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

        self.0.join(directory).join(path)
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

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The test's path `path`, which conforms.
fn checked(path: &str) -> FilePath {
    let Ok(path) = FilePath::parse(path) else {
        panic!("the test's path conforms");
    };

    path
}

/// What `storage` read of the asset at `path`.
fn read(storage: &Directories, path: &str) -> Result<Vec<u8>, Unread> {
    read_in(storage, Namespace::Assets, path)
}

/// What `storage` read of the file at `path` in `namespace`, lent no buffer.
fn read_in(storage: &Directories, namespace: Namespace, path: &str) -> Result<Vec<u8>, Unread> {
    pollster::block_on(storage.read(namespace, &checked(path), Spares::new())).bytes
}

/// A buffer of `capacity` bytes, lent, and where its bytes begin.
fn lent(capacity: usize) -> (Spares, *const u8) {
    let buffer = Vec::with_capacity(capacity);
    let at = buffer.as_ptr();
    let mut lent = Spares::new();
    lent.keep(buffer, usize::MAX);

    (lent, at)
}

/// What became of `storage` writing `bytes` as the file at `path` in `namespace`.
fn write(storage: &Directories, namespace: Namespace, path: &str, bytes: &[u8]) -> Result<(), Unwritten> {
    pollster::block_on(storage.write(namespace, &checked(path), bytes.to_vec()))
}

#[test]
fn a_file_is_read_beneath_its_namespace_s_directory() {
    // Catches a path joined to the wrong directory or not at all, a read whose bytes never wake the job that polls
    // it, and many reads at once on few threads lost or handed to the wrong read.
    let dir = Dir::new("read", &[("tiles/grass.png", b"grass"), ("a.txt", b"a")]);
    let storage = Directories::new(&dir.roots(2), BUDGET_BYTES);

    assert_eq!(read(&storage, "tiles/grass.png"), Ok(b"grass".to_vec()));
    assert_eq!(read(&storage, "a.txt"), Ok(b"a".to_vec()));
    let paths = vec![FilePath::new("a.txt"); 16];
    let reads: Vec<Reading<'_>> =
        paths.iter().map(|path| storage.read(Namespace::Assets, path, Spares::new())).collect();
    for reading in reads {
        assert_eq!(pollster::block_on(reading).bytes, Ok(b"a".to_vec()));
    }
}

#[test]
fn a_read_lands_in_a_lent_buffer_that_fits_and_gives_back_one_that_does_not() {
    // Catches a read into a new buffer though one it was lent fits the file, and a lent buffer the read did not use
    // dropped rather than given back, which the actor that lent it then never gets back.
    let dir = Dir::new("lent", &[("big.bin", &[1; 3000]), ("small.bin", b"small")]);
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);
    let (fits, fits_at) = lent(4096);
    let (too_big, too_big_at) = lent(4096);

    let big = pollster::block_on(storage.read(Namespace::Assets, &checked("big.bin"), fits));
    let small = pollster::block_on(storage.read(Namespace::Assets, &checked("small.bin"), too_big));

    let Ok(big_bytes) = &big.bytes else {
        panic!("the big file is read");
    };
    assert_eq!((big_bytes.as_ptr(), &big_bytes[..]), (fits_at, &[1; 3000][..]));
    assert!(big.lent.is_empty(), "the buffer read into is not given back as well");
    let Read { bytes, lent: mut given_back } = small;
    assert_eq!(bytes, Ok(b"small".to_vec()));
    // A new buffer may be allocated where a dropped one was, so whether one was given back is asked first.
    assert!(!given_back.is_empty(), "the buffer not read into is given back");
    let unused = given_back.take(4096);
    assert_eq!(unused.as_ptr(), too_big_at);
}

#[test]
fn a_file_that_is_not_there_is_missing() {
    // Catches a missing file, or a directory where a file was asked for, answered as a failure the asker cannot tell
    // from a broken disk.
    let dir = Dir::new("missing", &[("tiles/grass.png", b"grass")]);
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);

    assert_eq!(read(&storage, "tiles/stone.png"), Err(Unread::Missing));
    assert_eq!(read(&storage, "tiles"), Err(Unread::Missing));
}

#[test]
fn a_save_is_written_whole_beneath_directories_it_makes_and_read_back() {
    // Catches a write to the wrong directory or a read of `Save` from the assets', directories a path names left
    // unmade (every first save in a slot failing), and a write whose bytes never wake the job that polls it.
    let dir = Dir::new("save", &[]);
    let storage = Directories::new(&dir.roots(2), BUDGET_BYTES);

    assert_eq!(write(&storage, Namespace::Save, "slots/one/game.sav", b"saved"), Ok(()));

    assert_eq!(read_in(&storage, Namespace::Save, "slots/one/game.sav"), Ok(b"saved".to_vec()));
    assert_eq!(fs::read(dir.file(Namespace::Save, "slots/one/game.sav")).ok(), Some(b"saved".to_vec()));
}

#[test]
fn a_write_replaces_the_file_whole_and_leaves_no_sibling() {
    // Catches a write into the file where it is, which keeps the tail of a longer file it replaces and lets a reader
    // see half of it, and a sibling left beside the file once it was renamed or failed.
    let dir = Dir::new("replace", &[]);
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);

    assert_eq!(write(&storage, Namespace::Save, "game.sav", b"a long first save"), Ok(()));
    assert_eq!(write(&storage, Namespace::Save, "game.sav", b"short"), Ok(()));

    assert_eq!(read_in(&storage, Namespace::Save, "game.sav"), Ok(b"short".to_vec()));
    assert_eq!(dir.beside("game.sav"), vec![String::from("game.sav")]);
}

#[test]
fn writes_of_one_file_at_once_each_land_whole() {
    // Catches two writes sharing one sibling, which write over each other's bytes or rename the other's away, and so
    // fail or leave a file of neither.
    let dir = Dir::new("together", &[]);
    let storage = Directories::new(&dir.roots(4), BUDGET_BYTES);
    let path = checked("game.sav");
    let saves: Vec<Vec<u8>> = (0..16u8).map(|number| vec![number; 4096]).collect();

    let writes: Vec<Writing<'_>> =
        saves.iter().map(|bytes| storage.write(Namespace::Save, &path, bytes.clone())).collect();
    for writing in writes {
        assert_eq!(pollster::block_on(writing), Ok(()));
    }

    let Ok(last) = read_in(&storage, Namespace::Save, "game.sav") else {
        panic!("the file is there");
    };
    assert!(saves.contains(&last), "the file is one save whole");
    assert_eq!(dir.beside("game.sav"), vec![String::from("game.sav")]);
}

#[test]
fn a_write_beneath_a_file_or_over_a_directory_fails() {
    // Catches a write the disk refused answered as done, and a failed write that leaves its sibling behind.
    let dir = Dir::new("refused", &[]);
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);
    assert_eq!(write(&storage, Namespace::Save, "game.sav", b"saved"), Ok(()));
    assert_eq!(write(&storage, Namespace::Save, "slots/one.sav", b"saved"), Ok(()));

    assert_eq!(write(&storage, Namespace::Save, "game.sav/inner.sav", b"inner"), Err(Unwritten::Failed));
    assert_eq!(write(&storage, Namespace::Save, "slots", b"over"), Err(Unwritten::Failed));

    assert_eq!(read_in(&storage, Namespace::Save, "game.sav"), Ok(b"saved".to_vec()));
    assert_eq!(dir.beside("slots/one.sav"), vec![String::from("one.sav")]);
}

/// What became of `storage` appending `bytes` to the file at `path` in `namespace`.
fn append(storage: &Directories, namespace: Namespace, path: &str, bytes: &[u8]) -> Result<(), Unwritten> {
    pollster::block_on(storage.append(namespace, &checked(path), bytes.to_vec()))
}

#[test]
fn an_append_makes_a_missing_file_and_appends_land_in_the_order_answered() {
    // Catches an append to a file not there that fails rather than making it and the directories its path names
    // (every first transcript lost), one that truncates or replaces the file, and appends sent one at a time that
    // land out of order on threads of their own.
    let dir = Dir::new("append", &[]);
    let storage = Directories::new(&dir.roots(4), BUDGET_BYTES);

    for number in 0..16u8 {
        assert_eq!(append(&storage, Namespace::Save, "sessions/1/transcript", &[number; 3]), Ok(()));
    }

    let expected: Vec<u8> = (0..16u8).flat_map(|number| [number; 3]).collect();
    assert_eq!(read_in(&storage, Namespace::Save, "sessions/1/transcript"), Ok(expected));
    assert_eq!(dir.beside("sessions/1/transcript"), vec![String::from("transcript")]);
}

#[test]
fn the_storage_writes_no_asset() {
    // Catches a storage that writes the files the program ships with when asked directly, past the capability's
    // check.
    let dir = Dir::new("assets", &[("a.txt", b"a")]);
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);

    assert_eq!(write(&storage, Namespace::Assets, "a.txt", b"b"), Err(Unwritten::ReadOnly));
    assert_eq!(write(&storage, Namespace::Assets, "new.txt", b"b"), Err(Unwritten::ReadOnly));
    assert_eq!(append(&storage, Namespace::Assets, "a.txt", b"b"), Err(Unwritten::ReadOnly));
    assert_eq!(append(&storage, Namespace::Code, "a.wasm", b"b"), Err(Unwritten::ReadOnly));

    assert_eq!(read(&storage, "a.txt"), Ok(b"a".to_vec()));
    assert!(!dir.file(Namespace::Assets, "new.txt").exists(), "no asset is made");
}

/// What became of `storage` removing the file at `path` in `namespace`.
fn remove(storage: &Directories, namespace: Namespace, path: &str) -> Result<(), Unremoved> {
    pollster::block_on(storage.remove(namespace, &checked(path)))
}

#[test]
fn the_storage_removes_a_save_and_never_a_directory_or_an_asset() {
    // Catches a removal of the wrong directory's file, one of a file not there answered as done or as a broken disk, a
    // directory a path names removed or answered as a failure where a read of it is missing, and a storage that removes
    // the files the program ships with when asked directly, past the capability's check.
    let dir = Dir::new("remove", &[("a.txt", b"a")]);
    dir.make(Namespace::Save, &[("slots/one.sav", b"one"), ("a.txt", b"a save")]);
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);

    assert_eq!(remove(&storage, Namespace::Save, "slots/one.sav"), Ok(()));
    assert_eq!(remove(&storage, Namespace::Save, "slots/one.sav"), Err(Unremoved::Missing));
    assert_eq!(remove(&storage, Namespace::Save, "slots"), Err(Unremoved::Missing));
    assert_eq!(remove(&storage, Namespace::Assets, "a.txt"), Err(Unremoved::ReadOnly));

    assert_eq!(read_in(&storage, Namespace::Save, "slots/one.sav"), Err(Unread::Missing));
    assert!(dir.file(Namespace::Save, "slots").is_dir(), "the directory is left");
    assert_eq!(read(&storage, "a.txt"), Ok(b"a".to_vec()));
    assert_eq!(read_in(&storage, Namespace::Save, "a.txt"), Ok(b"a save".to_vec()));
}

/// What `storage` listed of `namespace`.
fn list(storage: &Directories, namespace: Namespace) -> Result<Vec<FilePath>, Unlisted> {
    pollster::block_on(storage.list(namespace))
}

#[test]
fn code_lists_the_modules_directly_in_its_directory_and_reads_each() {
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
    let storage = Directories::new(&dir.roots(2), BUDGET_BYTES);

    assert_eq!(list(&storage, Namespace::Code), Ok(vec![checked("a.wasm"), checked("b.wasm")]));
    assert_eq!(read_in(&storage, Namespace::Code, "b.wasm"), Ok(b"b".to_vec()));
}

#[test]
fn code_with_no_directory_is_missing_and_a_namespace_not_listed_is_refused() {
    // Catches a program with no code answered as one with none in it, which a library could not tell from a wrong
    // setting, and a storage that lists the assets or the saves when asked directly, past the capability's check.
    let dir = Dir::new("code-missing", &[("a.wasm", b"an asset")]);
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);

    assert_eq!(list(&storage, Namespace::Code), Err(Unlisted::Missing));
    assert_eq!(list(&storage, Namespace::Assets), Err(Unlisted::NotListed));
    assert_eq!(list(&storage, Namespace::Save), Err(Unlisted::NotListed));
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
    // Catches a host that serves its runners no storage (every read unavailable) or not the capability's job (every
    // read failed), a read answered to no one or to the wrong request, and a missing file answered as anything but
    // missing. The program lists the capability once, and never its job.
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
    // Catches a write the capability does not hold or answers to the wrong request, a host that serves no storage
    // for writes or not the capability's job, and a read of `Save` that reads the assets.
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
    // `how` dropped on the way to the job.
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
    // Catches a write or an append to `Assets` handed to a job, which `Files` would take a second turn to answer and
    // which leaves the storage's own refusal the only guard, and one that writes the asset.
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
    // Catches a host that serves its runners not the capability's removal job (every removal failed), a removal
    // answered to no one or to the wrong request, a file not there answered as anything but missing, and a removal of
    // `Assets` handed to a job, which `Files` would take a second turn to answer and which leaves the storage's own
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
    // Catches a listing answered to no one or to the wrong request, a host that serves its runners not the
    // capability's job (every listing failed), and a listing of `Assets` handed to a job, which `Files` would take a
    // second turn to answer and which leaves the storage's own refusal the only guard.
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
fn a_file_over_the_budget_fails_and_gives_back_its_lent_buffer() {
    // Catches a read that loads a file over the blob budget into memory before refusing it, an off-by-one at the
    // budget boundary, a file that grows past the budget while being read, and a lent buffer dropped on refusal.
    let dir = Dir::new("budget", &[("fits.bin", &[1; 8]), ("over.bin", &[2; 9])]);
    let storage = Directories::new(&dir.roots(1), 8);
    let (spare, spare_at) = lent(64);

    assert_eq!(read(&storage, "fits.bin"), Ok(vec![1; 8]));

    let over = pollster::block_on(storage.read(Namespace::Assets, &checked("over.bin"), spare));
    assert_eq!(over.bytes, Err(Unread::Failed));
    let mut given_back = over.lent;
    assert!(!given_back.is_empty(), "the lent buffer is given back when a read is refused");
    let unused = given_back.take(64);
    assert_eq!(unused.as_ptr(), spare_at);

    let (mut growing_lent, growing_at) = lent(64);
    assert_eq!(read_capped(io::repeat(b'x'), &mut growing_lent, 4, 8), Err(Unread::Failed));
    assert!(!growing_lent.is_empty(), "the lent buffer is given back when a growing read overflows");
    let returned = growing_lent.take(64);
    assert_eq!(returned.as_ptr(), growing_at);
}

#[cfg(unix)]
#[test]
fn a_fifo_is_refused_without_blocking_its_reader_thread() {
    // Catches a reader that opens a non-regular file before checking its type, which blocks a reader thread for good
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
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);

    assert_eq!(read(&storage, "pipe"), Err(Unread::Failed));
    assert_eq!(read(&storage, "after.txt"), Ok(b"after".to_vec()));
}

/// What `storage` read of `bytes` of the asset at `path` from `offset` on, lent no buffer: the bytes and the file's
/// total.
fn read_range(storage: &Directories, path: &str, offset: u64, bytes: u64) -> Result<(Vec<u8>, u64), Unread> {
    let range = ByteRange { offset, bytes };
    let part = pollster::block_on(storage.read_range(Namespace::Assets, &checked(path), range, Spares::new())).part;

    part.map(|Part { bytes, total_bytes }| (bytes, total_bytes))
}

/// The bytes of a test's file: 0, 1, 2, and on, round again past 255, so a part read from the wrong place reads other
/// bytes.
fn counting(count: usize) -> Vec<u8> {
    (0..=u8::MAX).cycle().take(count).collect()
}

#[test]
fn a_file_larger_than_the_budget_is_read_whole_in_parts_that_fit() {
    // Catches a seek to the wrong place or none, a part cut short of its range or run past it, a total that is the
    // part's length rather than the file's, and a last part past the file's end refused rather than cut back to it.
    let file = counting(1000);
    let dir = Dir::new("range-parts", &[("big.bin", &file)]);
    let storage = Directories::new(&dir.roots(2), 64);
    assert_eq!(read(&storage, "big.bin"), Err(Unread::Failed), "the whole file is over the budget");

    let mut read = Vec::new();
    for offset in (0..1000).step_by(64) {
        let Ok((bytes, total_bytes)) = read_range(&storage, "big.bin", offset, 64) else {
            panic!("the part at {offset} is read");
        };
        assert_eq!(total_bytes, 1000);
        read.extend(bytes);
    }

    assert_eq!(read, file);
}

#[test]
fn a_range_at_or_past_the_end_reads_nothing_and_the_file_s_total() {
    // Catches a range beginning at the end or past it refused or failed, a seek past the end read as an error, and an
    // offset whose end overflows as the range's length is added to it.
    let dir = Dir::new("range-end", &[("small.bin", &counting(10))]);
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);

    for offset in [10, 11, u64::MAX] {
        assert_eq!(read_range(&storage, "small.bin", offset, 8), Ok((Vec::new(), 10)), "at {offset}");
    }
    assert_eq!(read_range(&storage, "small.bin", 6, 8), Ok((counting(10)[6..].to_vec(), 10)));
}

#[test]
fn a_range_of_a_missing_file_or_a_directory_is_missing_and_one_over_the_budget_fails_unread() {
    // Catches a missing file or a directory answered as a failure the asker cannot tell from a broken disk, a range
    // asking more than the budget read (and its buffer made) before it is refused, though the file holds less, and a
    // lent buffer dropped on refusal.
    let dir = Dir::new("range-refused", &[("tiles/grass.png", b"grass")]);
    let storage = Directories::new(&dir.roots(1), 8);
    let (spare, spare_at) = lent(64);

    assert_eq!(read_range(&storage, "tiles/stone.png", 0, 8), Err(Unread::Missing));
    assert_eq!(read_range(&storage, "tiles", 0, 8), Err(Unread::Missing));
    assert_eq!(read_range(&storage, "tiles/grass.png", 0, 8), Ok((b"grass".to_vec(), 5)));
    let over = ByteRange { offset: 0, bytes: 9 };
    let refused = pollster::block_on(storage.read_range(Namespace::Assets, &checked("tiles/grass.png"), over, spare));

    assert_eq!(refused.part, Err(Unread::Failed));
    let mut given_back = refused.lent;
    assert!(!given_back.is_empty(), "the lent buffer is given back when a range is refused");
    let unused = given_back.take(64);
    assert_eq!(unused.as_ptr(), spare_at);
}

#[test]
fn a_part_lands_in_a_lent_buffer_that_fits_it() {
    // Catches a ranged read into a new buffer though one it was lent fits the part, as the whole file's read uses it.
    let dir = Dir::new("range-lent", &[("big.bin", &counting(3000))]);
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);
    let (fits, fits_at) = lent(2048);

    let range = ByteRange { offset: 1000, bytes: 2000 };
    let read = pollster::block_on(storage.read_range(Namespace::Assets, &checked("big.bin"), range, fits));

    let Ok(Part { bytes, total_bytes }) = &read.part else {
        panic!("the part is read");
    };
    assert_eq!((bytes.as_ptr(), &bytes[..], *total_bytes), (fits_at, &counting(3000)[1000..], 3000));
}

#[test]
fn an_actor_reads_a_file_in_parts_through_the_file_capability() -> Result<(), Unheard> {
    // Catches a host that serves its runners not the capability's ranged job (every part failed), a part answered to
    // the wrong request, a range's offset or length dropped on the way to the job, and a missing file answered as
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

/// What became of `writing`, a step of a staged write `storage` was asked.
fn staged(writing: Writing<'_>) -> Result<(), Unwritten> {
    pollster::block_on(writing)
}

#[test]
fn staged_parts_land_beside_the_file_and_replace_it_whole_once_committed() {
    // Catches a part written over the file where a reader sees it, a sibling not renamed over the file or left behind
    // once committed, and parts landing out of the order written.
    let dir = Dir::new("staged-commit", &[]);
    let storage = Directories::new(&dir.roots(2), BUDGET_BYTES);
    assert_eq!(write(&storage, Namespace::Save, "slots/game.sav", b"old"), Ok(()));
    let path = checked("slots/game.sav");

    assert_eq!(staged(storage.open_staged(7, Namespace::Save, &path)), Ok(()));
    assert_eq!(staged(storage.write_staged(7, b"first-".to_vec())), Ok(()));
    assert_eq!(staged(storage.write_staged(7, b"second".to_vec())), Ok(()));
    assert_eq!(read_in(&storage, Namespace::Save, "slots/game.sav"), Ok(b"old".to_vec()));
    assert_eq!(dir.beside("slots/game.sav").len(), 2, "the parts are in a sibling of the file");
    assert_eq!(staged(storage.commit_staged(7)), Ok(()));

    assert_eq!(read_in(&storage, Namespace::Save, "slots/game.sav"), Ok(b"first-second".to_vec()));
    assert_eq!(dir.beside("slots/game.sav"), vec![String::from("game.sav")]);
    assert_eq!(staged(storage.write_staged(7, b"late".to_vec())), Err(Unwritten::Failed));
    assert_eq!(staged(storage.commit_staged(7)), Err(Unwritten::Failed));
}

#[test]
fn a_staged_write_of_no_parts_commits_an_empty_file_beneath_directories_it_makes() {
    // Catches a sibling made only by a first part, so a commit of none renames nothing, and an open that does not make
    // the directories its path names.
    let dir = Dir::new("staged-empty", &[]);
    let storage = Directories::new(&dir.roots(2), BUDGET_BYTES);
    let path = checked("deep/er/empty");

    assert_eq!(staged(storage.open_staged(0, Namespace::Save, &path)), Ok(()));
    assert_eq!(staged(storage.commit_staged(0)), Ok(()));

    assert_eq!(read_in(&storage, Namespace::Save, "deep/er/empty"), Ok(Vec::new()));
}

#[test]
fn a_discarded_staged_write_leaves_the_file_as_it_was_and_no_sibling() {
    // Catches a discard that lands its parts, or leaves its sibling on the disk, and one asked twice that fails.
    let dir = Dir::new("staged-discard", &[]);
    let storage = Directories::new(&dir.roots(2), BUDGET_BYTES);
    assert_eq!(write(&storage, Namespace::Save, "kept", b"old"), Ok(()));
    let (kept, fresh) = (checked("kept"), checked("fresh"));
    assert_eq!(staged(storage.open_staged(1, Namespace::Save, &kept)), Ok(()));
    assert_eq!(staged(storage.open_staged(2, Namespace::Save, &fresh)), Ok(()));
    assert_eq!(staged(storage.write_staged(1, b"discarded".to_vec())), Ok(()));
    assert_eq!(staged(storage.write_staged(2, b"discarded".to_vec())), Ok(()));

    assert_eq!(staged(storage.discard_staged(1)), Ok(()));
    assert_eq!(staged(storage.discard_staged(2)), Ok(()));

    assert_eq!(read_in(&storage, Namespace::Save, "kept"), Ok(b"old".to_vec()));
    assert_eq!(read_in(&storage, Namespace::Save, "fresh"), Err(Unread::Missing));
    assert_eq!(dir.beside("kept"), vec![String::from("kept")]);
    assert_eq!(staged(storage.discard_staged(1)), Ok(()));
}

#[test]
fn a_staged_write_still_open_as_the_storage_is_dropped_leaves_no_sibling() {
    // Catches a sibling of a staged write that no commit or discard came for, left on the disk for good.
    let dir = Dir::new("staged-dropped", &[]);
    let storage = Directories::new(&dir.roots(2), BUDGET_BYTES);
    let path = checked("slot");
    assert_eq!(staged(storage.open_staged(3, Namespace::Save, &path)), Ok(()));
    assert_eq!(staged(storage.write_staged(3, b"abandoned".to_vec())), Ok(()));

    drop(storage);

    assert_eq!(dir.beside("slot"), Vec::<String>::new());
}

#[test]
fn the_storage_stages_no_asset() {
    // Catches a staged write of a namespace that is not written, whose commit would replace an asset.
    let dir = Dir::new("staged-assets", &[("a.txt", b"a")]);
    let storage = Directories::new(&dir.roots(2), BUDGET_BYTES);

    assert_eq!(staged(storage.open_staged(0, Namespace::Assets, &checked("a.txt"))), Err(Unwritten::ReadOnly));
    assert_eq!(staged(storage.open_staged(1, Namespace::Code, &checked("a.wasm"))), Err(Unwritten::ReadOnly));
    assert_eq!(staged(storage.commit_staged(0)), Err(Unwritten::Failed));
    assert_eq!(read(&storage, "a.txt"), Ok(b"a".to_vec()));
}

#[test]
fn an_actor_writes_a_save_in_parts_through_the_file_capability() -> Result<(), Unheard> {
    // Catches a host whose runners do not run the staged write's job, a staged write not watched or ended so the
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

/// What `storage` found of the file at `path` in `namespace`.
fn stat(storage: &Directories, namespace: Namespace, path: &str) -> Result<Stat, Unread> {
    pollster::block_on(storage.stat(namespace, &checked(path)))
}

/// A moment the test stamps a file with: whole milliseconds, which every disk keeps.
const STAMPED: WallTime = WallTime::from_millis(1_700_000_000_123);

#[test]
fn the_storage_states_a_file_in_each_namespace_beneath_its_directory_without_reading_it() {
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
    let storage = Directories::new(&dir.roots(1), 8);

    assert_eq!(read(&storage, "big.bin"), Err(Unread::Failed));
    assert_eq!(stat(&storage, Namespace::Assets, "big.bin"), Ok(Stat { bytes: 100, modified: Some(STAMPED) }));
    assert_eq!(stat(&storage, Namespace::Save, "slots/one.sav"), Ok(Stat { bytes: 6, modified: Some(STAMPED) }));
    assert_eq!(stat(&storage, Namespace::Code, "guest.wasm"), Ok(Stat { bytes: 6, modified: Some(STAMPED) }));
    let Ok(Stat { bytes: 4, .. }) = stat(&storage, Namespace::Save, "big.bin") else {
        panic!("the save of the asset's name is the save's");
    };
}

#[test]
fn a_stat_of_no_file_or_of_a_directory_is_missing_as_a_read_of_it_is() {
    // Catches a directory stated as a file of its entry's size, where a read of it is missing; a path beneath a file
    // answered failed rather than missing; and a file not there answered as a broken disk.
    let dir = Dir::new("stat-missing", &[("a.txt", b"a")]);
    dir.make(Namespace::Save, &[("slots/one.sav", b"one")]);
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);

    assert_eq!(stat(&storage, Namespace::Save, "slots"), Err(Unread::Missing));
    assert_eq!(stat(&storage, Namespace::Save, "slots/two.sav"), Err(Unread::Missing));
    assert_eq!(stat(&storage, Namespace::Assets, "a.txt/b.txt"), Err(Unread::Missing));
    assert_eq!(stat(&storage, Namespace::Code, "guest.wasm"), Err(Unread::Missing));
}

/// What `storage` listed of the files written in `namespace` beneath `prefix`, or in all of it with none.
fn entries(storage: &Directories, namespace: Namespace, prefix: Option<&str>) -> Result<Vec<FileEntry>, Unlisted> {
    let prefix = prefix.map(checked);

    pollster::block_on(storage.list_entries(namespace, prefix.as_ref()))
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
fn saves_are_listed_however_deep_with_their_sizes_and_times_sorted_by_path() {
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
    let storage = Directories::new(&dir.roots(2), BUDGET_BYTES);

    let listed = entries(&storage, Namespace::Save, None);

    let expected = vec![
        entry("cache/a", 0, at(5, 7)),
        entry("cache/ab/deadbeef", 12, at(1_600_000_000, 0)),
        entry("slot", 3, at(1_700_000_000, 250)),
    ];
    assert_eq!(listed, Ok(expected));
}

#[cfg(unix)]
#[test]
fn a_stat_of_a_fifo_fails_without_opening_it() {
    // Catches a stat that opens what it states, which blocks its thread for good on a FIFO with no writer, and a FIFO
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
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);

    assert_eq!(stat(&storage, Namespace::Assets, "pipe"), Err(Unread::Failed));
    let Ok(Stat { bytes: 5, .. }) = stat(&storage, Namespace::Assets, "after.txt") else {
        panic!("the file after the FIFO is stated");
    };
}

#[test]
fn an_actor_states_files_through_the_file_capability_as_its_writes_and_removals_leave_them() -> Result<(), Unheard> {
    // Catches a host that serves its runners not the capability's stat job (every stat failed), a stat answered to the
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
fn a_link_in_the_saves_is_neither_listed_nor_followed() {
    // Catches a walk that follows a link out of the namespace, or round a loop back into it, and lists a link as the
    // file it points at.
    let dir = Dir::new("entries-links", &[("outside", b"an asset")]);
    dir.make(Namespace::Save, &[("kept", b"kept")]);
    let save = dir.file(Namespace::Save, "");
    let linked = symlink(&dir.0, save.join("out"))
        .and_then(|()| symlink(&save, save.join("loop")))
        .and_then(|()| symlink(save.join("kept"), save.join("again")));
    assert!(linked.is_ok(), "the test's links are made");
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);

    let Ok(listed) = entries(&storage, Namespace::Save, None) else {
        panic!("the saves are listed");
    };

    let paths: Vec<&str> = listed.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, vec!["kept"]);
}

#[test]
fn a_prefix_lists_beneath_it_with_whole_paths_and_one_naming_no_directory_is_missing() {
    // Catches a prefix compared as text, so a sibling that begins with its name is listed; paths cut back to the
    // prefix, which no read could then find; a prefix naming a file listed as that file, or as an empty directory; and
    // a namespace with no directory yet answered as empty, or failed.
    let dir = Dir::new("entries-prefix", &[]);
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);
    assert_eq!(entries(&storage, Namespace::Save, None), Err(Unlisted::Missing));
    dir.make(Namespace::Save, &[("cache/ab/deadbeef", b"beef"), ("cached", b"not beneath"), ("empty/.kept", b"")]);

    let Ok(listed) = entries(&storage, Namespace::Save, Some("cache")) else {
        panic!("the cache is listed");
    };
    let paths: Vec<&str> = listed.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, vec!["cache/ab/deadbeef"]);
    assert_eq!(read_in(&storage, Namespace::Save, listed[0].path.as_str()), Ok(b"beef".to_vec()));

    assert_eq!(entries(&storage, Namespace::Save, Some("empty")), Ok(Vec::new()));
    assert_eq!(entries(&storage, Namespace::Save, Some("nothing")), Err(Unlisted::Missing));
    assert_eq!(entries(&storage, Namespace::Save, Some("cached")), Err(Unlisted::Missing));
    assert_eq!(entries(&storage, Namespace::Save, Some("cached/below")), Err(Unlisted::Missing));
}

#[test]
fn a_staged_write_open_is_not_listed_until_it_is_committed() {
    // Catches a staged write's sibling listed as a file of its own, whose path no read could find, and the file it
    // replaces listed with the parts written so far rather than as it was.
    let dir = Dir::new("entries-staged", &[]);
    let storage = Directories::new(&dir.roots(2), BUDGET_BYTES);
    assert_eq!(write(&storage, Namespace::Save, "slots/game.sav", b"old"), Ok(()));
    let path = checked("slots/game.sav");
    assert_eq!(staged(storage.open_staged(4, Namespace::Save, &path)), Ok(()));
    assert_eq!(staged(storage.write_staged(4, b"newer bytes".to_vec())), Ok(()));
    assert_eq!(dir.beside("slots/game.sav").len(), 2, "the parts are in a sibling of the file");

    let sizes = |storage: &Directories| -> Vec<(String, u64)> {
        let Ok(listed) = entries(storage, Namespace::Save, None) else {
            panic!("the saves are listed");
        };
        listed.into_iter().map(|entry| (entry.path.as_str().to_owned(), entry.bytes)).collect()
    };
    assert_eq!(sizes(&storage), vec![(String::from("slots/game.sav"), 3)]);
    assert_eq!(staged(storage.commit_staged(4)), Ok(()));
    assert_eq!(sizes(&storage), vec![(String::from("slots/game.sav"), 11)]);
}

#[test]
fn the_storage_lists_the_entries_of_no_namespace_not_written() {
    // Catches a storage that walks the assets or the modules when asked directly, past the capability's check.
    let dir = Dir::new("entries-assets", &[("a.txt", b"a")]);
    dir.make(Namespace::Code, &[("a.wasm", b"a")]);
    let storage = Directories::new(&dir.roots(1), BUDGET_BYTES);

    assert_eq!(entries(&storage, Namespace::Assets, None), Err(Unlisted::NotListed));
    assert_eq!(entries(&storage, Namespace::Code, None), Err(Unlisted::NotListed));
}

#[test]
fn an_actor_lists_saves_through_the_file_capability_and_assets_is_refused_in_the_turn_that_asks() -> Result<(), Unheard>
{
    // Catches a host that serves its runners not the capability's listing job (every listing failed), a prefix lost
    // on the way to the storage, a staged write open through the capability listed, and a listing of `Assets` handed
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
fn the_cache_is_written_staged_stated_removed_and_listed_in_a_directory_of_its_own() {
    // Catches `Cache` routed to the saves' directory, so a cache entry overwrites a save of the same name, an eviction
    // removes a save, or the cache's listing counts the saves as entries of its own.
    let dir = Dir::new("cache-apart", &[]);
    let storage = Directories::new(&dir.roots(2), BUDGET_BYTES);
    assert_eq!(write(&storage, Namespace::Save, "a/b/c/1f", b"a save"), Ok(()));
    assert_eq!(write(&storage, Namespace::Cache, "a/b/c/1f", b"cached"), Ok(()));
    let staged_path = checked("d/e/f/2a");
    assert_eq!(staged(storage.open_staged(5, Namespace::Cache, &staged_path)), Ok(()));
    assert_eq!(staged(storage.write_staged(5, b"staged entry".to_vec())), Ok(()));
    assert_eq!(staged(storage.commit_staged(5)), Ok(()));

    assert_eq!(fs::read(dir.file(Namespace::Cache, "a/b/c/1f")).ok(), Some(b"cached".to_vec()));
    assert_eq!(fs::read(dir.file(Namespace::Cache, "d/e/f/2a")).ok(), Some(b"staged entry".to_vec()));
    assert_eq!(stat(&storage, Namespace::Cache, "d/e/f/2a").map(|stat| stat.bytes), Ok(12));
    assert_eq!(stat(&storage, Namespace::Save, "d/e/f/2a"), Err(Unread::Missing));
    let paths = |namespace: Namespace| -> Vec<String> {
        let Ok(listed) = entries(&storage, namespace, None) else {
            panic!("the namespace is listed");
        };
        listed.into_iter().map(|entry| entry.path.as_str().to_owned()).collect()
    };
    assert_eq!(paths(Namespace::Cache), vec![String::from("a/b/c/1f"), String::from("d/e/f/2a")]);
    assert_eq!(paths(Namespace::Save), vec![String::from("a/b/c/1f")]);

    assert_eq!(remove(&storage, Namespace::Cache, "a/b/c/1f"), Ok(()));
    assert_eq!(read_in(&storage, Namespace::Cache, "a/b/c/1f"), Err(Unread::Missing));
    assert_eq!(read_in(&storage, Namespace::Save, "a/b/c/1f"), Ok(b"a save".to_vec()));
}

#[test]
fn an_actor_writes_the_cache_in_parts_through_the_file_capability_beside_a_save_of_one_name() -> Result<(), Unheard> {
    // Catches a host whose storage refuses `Cache` as a namespace not written, and a staged cache write committed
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

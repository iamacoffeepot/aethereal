//! The file capability's root, on a desk whose writes and removals a runner of the test's own finishes last asked first,
//! as a host's threads may: the changes of one file land in the order they were asked (ADR-0032, ADR-0039).

mod cache;
mod entries;
mod staged;

use super::*;
use crate::{
    ByteRange, FileEntry, Listing, ListingEntries, Namespace, Read, ReadPart, ReadingPart, Removing, Stat, Stating,
    Storage, Unlisted, Unread, Unremoved, Unwritten, Writes, Writing,
};
use aethereal_actor::{JobId, JobType, Service, Services, Spares, WallTime};
use aethereal_data::{FilePath, KindId};
use aethereal_substrate::harness::{Harness, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Inline, Jobs, Taken, Unbuilt};
use std::future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

desk!(
    /// A desk that keeps nothing: its jobs are run by the runner the test sets on its engine.
    struct Desk(());
);

/// The root begun as a host begins it, its storage served by the runner the test sets.
impl Bootstrap<Desk> for Files {
    const SECTION: &'static str = "files";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), FilesConfig)?;

        Ok(())
    }
}

/// A file a [`Memory`] keeps, by its namespace and its path.
type Kept = (Namespace, FilePath);

/// A storage that keeps each file in memory, by its namespace and its path, so a file of one namespace is never seen in
/// another, with when it last changed, and each staged write open, by its number, beside them, holding at most
/// `most_staged_bytes` in any one: a disk that fills. Its locks are its own, as a storage is reached through `&self`
/// from the threads that run jobs; what it holds is read back through the root.
struct Memory {
    files: Mutex<BTreeMap<Kept, Stored>>,
    staged: Mutex<BTreeMap<u64, (Kept, Vec<u8>)>>,
    most_staged_bytes: usize,
}

impl Memory {
    /// A storage holding nothing, whose staged writes each hold at most `most_staged_bytes`.
    fn new(most_staged_bytes: usize) -> Self {
        Self { files: Mutex::default(), staged: Mutex::default(), most_staged_bytes }
    }

    /// The files it holds, whatever a thread that panicked holding them left.
    fn files(&self) -> MutexGuard<'_, BTreeMap<Kept, Stored>> {
        self.files.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the file at `file`, a namespace and a path, made empty when it is missing, by `edit`, and stamps it one
    /// millisecond after it last changed: a clock of its own, so each change of a file is seen to change it.
    fn change(&self, file: Kept, edit: impl FnOnce(&mut Vec<u8>)) {
        let mut files = self.files();
        let stored = files.entry(file).or_insert_with(|| Stored::new(Vec::new()));
        edit(&mut stored.bytes);
        stored.modified = WallTime::from_millis(stored.modified.millis() + 1);
        drop(files);
    }

    /// The staged writes it holds open, whatever a thread that panicked holding them left.
    fn staged(&self) -> MutexGuard<'_, BTreeMap<u64, (Kept, Vec<u8>)>> {
        self.staged.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does `done`, and answers with what it came to.
    fn done<'a>(done: Result<(), Unwritten>) -> Writing<'a> {
        Box::pin(future::ready(done))
    }
}

impl Storage for Memory {
    fn read<'a>(&'a self, namespace: Namespace, path: &'a FilePath, lent: Spares) -> crate::Reading<'a> {
        let bytes =
            self.files().get(&(namespace, path.clone())).map(|stored| stored.bytes.clone()).ok_or(Unread::Missing);

        Box::pin(future::ready(Read { bytes, lent }))
    }

    /// It does not refuse a range over the engine's budget for blobs, which it does not know: the part it reads is
    /// put, and the engine refuses it.
    fn read_range<'a>(
        &'a self,
        namespace: Namespace,
        path: &'a FilePath,
        range: ByteRange,
        lent: Spares,
    ) -> ReadingPart<'a> {
        let part = self
            .files()
            .get(&(namespace, path.clone()))
            .map(|stored| range.part_of(&stored.bytes))
            .ok_or(Unread::Missing);

        Box::pin(future::ready(ReadPart { part, lent }))
    }

    fn write<'a>(&'a self, namespace: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
        self.change((namespace, path.clone()), |held| *held = bytes);

        Self::done(Ok(()))
    }

    /// It knows every file's size without reading it, so a file of any size is stated.
    fn stat<'a>(&'a self, namespace: Namespace, path: &'a FilePath) -> Stating<'a> {
        let stat = self.files().get(&(namespace, path.clone())).map(Stored::stat).ok_or(Unread::Missing);

        Box::pin(future::ready(stat))
    }

    fn append<'a>(&'a self, namespace: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
        self.change((namespace, path.clone()), |held| held.extend(bytes));

        Self::done(Ok(()))
    }

    fn open_staged<'a>(&'a self, number: u64, namespace: Namespace, path: &'a FilePath) -> Writing<'a> {
        self.staged().insert(number, ((namespace, path.clone()), Vec::new()));

        Self::done(Ok(()))
    }

    fn write_staged(&self, number: u64, bytes: Vec<u8>) -> Writing<'_> {
        let written = match self.staged().get_mut(&number) {
            // A disk that fills takes what fits of a part, and refuses the rest.
            Some((_, held)) => {
                let room = self.most_staged_bytes.saturating_sub(held.len());
                held.extend(bytes.iter().take(room));
                let fits = bytes.len() <= room;
                if fits {
                    Ok(())
                } else {
                    Err(Unwritten::Failed)
                }
            }
            None => Err(Unwritten::Failed),
        };

        Self::done(written)
    }

    fn commit_staged(&self, number: u64) -> Writing<'_> {
        let Some((file, bytes)) = self.staged().remove(&number) else {
            return Self::done(Err(Unwritten::Failed));
        };
        self.change(file, |held| *held = bytes);

        Self::done(Ok(()))
    }

    fn discard_staged(&self, number: u64) -> Writing<'_> {
        self.staged().remove(&number);

        Self::done(Ok(()))
    }

    fn remove<'a>(&'a self, namespace: Namespace, path: &'a FilePath) -> Removing<'a> {
        let removed = self.files().remove(&(namespace, path.clone())).map(drop).ok_or(Unremoved::Missing);

        Box::pin(future::ready(removed))
    }

    fn list(&self, _: Namespace) -> Listing<'_> {
        Box::pin(future::ready(Err(Unlisted::NotListed)))
    }

    /// Each file it holds beneath `prefix`, written at [`MODIFIED`]: missing when none is, or `prefix` is a file. It
    /// refuses a namespace not written, as a host's storage does, so only `Files`' own check keeps a job from running.
    fn list_entries<'a>(&'a self, namespace: Namespace, prefix: Option<&'a FilePath>) -> ListingEntries<'a> {
        if !namespace.is_written() {
            return Box::pin(future::ready(Err(Unlisted::NotListed)));
        }
        let beneath = prefix.map(|prefix| format!("{prefix}/"));
        let found: Vec<FileEntry> = self
            .files()
            .iter()
            .filter(|((held_in, _), _)| *held_in == namespace)
            .map(|((_, path), stored)| (path, stored))
            .filter(|(path, _)| beneath.as_deref().is_none_or(|beneath| path.as_str().starts_with(beneath)))
            .map(|(path, stored)| FileEntry {
                path: path.clone(),
                bytes: u64::try_from(stored.bytes.len()).unwrap_or(u64::MAX),
                modified: stored.modified,
            })
            .collect();
        let listed = if prefix.is_some() && found.is_empty() {
            Err(Unlisted::Missing)
        } else {
            Ok(FileEntry::in_order(found))
        };

        Box::pin(future::ready(listed))
    }
}

/// A file a [`Memory`] keeps: its bytes, and when it last changed.
struct Stored {
    bytes: Vec<u8>,
    modified: WallTime,
}

impl Stored {
    /// A file of `bytes`, made at the moment its storage's clock begins.
    const fn new(bytes: Vec<u8>) -> Self {
        Self { bytes, modified: MADE }
    }

    /// What a stat of it finds.
    fn stat(&self) -> Stat {
        Stat { bytes: u64::try_from(self.bytes.len()).unwrap_or(u64::MAX), modified: Some(self.modified) }
    }
}

/// When a [`Memory`]'s clock begins: a file it holds from the start was made then, and each change of one is stamped a
/// millisecond after the one before.
const MADE: WallTime = WallTime::from_millis(1_700_000_000_000);

/// Runs every job inline as it is handed out, over a [`Memory`], but each write and each removal, which it holds until
/// the test lets the one handed out last go: so two changes in flight at once finish in the other order from the one
/// they were asked in, as two of a host's threads may finish them. A runner is handed jobs through `&self`, so the
/// changes it holds are behind a lock of its own: no mail orders it.
struct LastFirst {
    inline: Inline,
    held: Mutex<Vec<(JobId, JobType, Taken)>>,
}

impl Memory {
    /// A storage holding `files`, each a path in `Save` and its bytes.
    fn holding(files: &[(&str, &[u8])]) -> Self {
        let files =
            files.iter().map(|(path, bytes)| ((Namespace::Save, checked(path)), Stored::new(bytes.to_vec()))).collect();

        Self { files: Mutex::new(files), staged: Mutex::default(), most_staged_bytes: 0 }
    }

    /// A runner that runs every job inline as it is handed out, over this storage.
    fn inline(self) -> Inline {
        let services = Service::<dyn Storage>::of(Arc::new(self)).added_to(Services::none());

        Inline::new(Arc::new(services))
    }
}

impl LastFirst {
    /// Runs jobs over a new, empty [`Memory`] whose staged writes each hold at most `most_staged_bytes`.
    fn new(most_staged_bytes: usize) -> Self {
        Self { inline: Memory::new(most_staged_bytes).inline(), held: Mutex::default() }
    }

    /// Runs the change it holds that was handed it last.
    fn let_go_last(&self) {
        let last = self.held.lock().unwrap_or_else(PoisonError::into_inner).pop();
        let Some((id, of, job)) = last else {
            panic!("a change is held");
        };
        self.inline.start(id, of, job);
    }
}

impl Jobs for LastFirst {
    fn start(&self, id: JobId, of: JobType, job: Taken) {
        let kind = of.kind();
        let is_change = kind == KindId::of::<Save>() || kind == KindId::of::<Erase>();
        if !is_change {
            self.inline.start(id, of, job);
            return;
        }
        self.held.lock().unwrap_or_else(PoisonError::into_inner).push((id, of, job));
    }

    fn stop(&self, _: JobId) {}

    fn most(&self) -> usize {
        usize::MAX
    }
}

/// The test's path `path`, which conforms.
fn checked(path: &str) -> FilePath {
    let Ok(path) = FilePath::parse(path) else {
        panic!("the test's path conforms");
    };

    path
}

/// A request to write `bytes` as the whole of the save at `path`, its bytes put in `harness`.
fn save(harness: &mut Harness<Desk>, path: &str, bytes: &[u8]) -> Result<WriteFile, Unheard> {
    let bytes = harness.put(bytes.to_vec())?;

    Ok(WriteFile { namespace: Namespace::Save, path: checked(path), bytes, how: Writes::Whole })
}

#[test]
fn two_writes_to_one_file_land_in_the_order_asked_whatever_order_the_host_finishes_them_in() -> Result<(), Unheard> {
    // Catches a second write to a file run while the first is in flight, which a host's threads may finish first, so
    // the first lands over it and the file holds the older save though both are answered written; and a write held
    // behind another that is never run, or is answered to the other's asker.
    let runner = Arc::new(LastFirst::new(0));
    let mut harness = Harness::of(Desk::program().with_cycle::<()>().root::<Files>())?;
    Steps::engine(harness.host()).set_jobs(Arc::clone(&runner) as Arc<dyn Jobs>);
    let files = harness.root::<Files>();
    let (first, second) = (save(&mut harness, "slot1", b"first")?, save(&mut harness, "slot1", b"second")?);

    let first = harness.ask(files, &first)?;
    let second = harness.ask(files, &second)?;
    harness.settle();
    runner.let_go_last();
    harness.settle();
    runner.let_go_last();

    let answers = harness.answers((first, second))?;
    assert_eq!(answers, (Answered::Yes(FileWritten::Written), Answered::Yes(FileWritten::Written)));
    let read = harness.ask(files, &ReadFile { namespace: Namespace::Save, path: checked("slot1") })?;
    let Answered::Yes(FileRead::Read { bytes }) = harness.answer(read)? else {
        panic!("the save is read");
    };
    assert_eq!(harness.read(&bytes), Some(&b"second"[..]));

    Ok(())
}

#[test]
fn a_removal_asked_after_a_write_lands_after_it_whatever_order_the_host_finishes_them_in() -> Result<(), Unheard> {
    // Catches a removal run while a write of its file is in flight, which a host's threads may finish first, so the
    // write lands after it and the file is there again though the removal was answered removed; and a removal held
    // behind a write that is never run, or answered to the write's asker.
    let runner = Arc::new(LastFirst::new(0));
    let mut harness = Harness::of(Desk::program().with_cycle::<()>().root::<Files>())?;
    Steps::engine(harness.host()).set_jobs(Arc::clone(&runner) as Arc<dyn Jobs>);
    let files = harness.root::<Files>();
    let write = save(&mut harness, "slot1", b"saved")?;

    let written = harness.ask(files, &write)?;
    let removed = harness.ask(files, &RemoveFile { namespace: Namespace::Save, path: checked("slot1") })?;
    harness.settle();
    runner.let_go_last();
    harness.settle();
    runner.let_go_last();

    let answers = harness.answers((written, removed))?;
    assert_eq!(answers, (Answered::Yes(FileWritten::Written), Answered::Yes(FileRemoved::Removed)));
    let read = harness.ask(files, &ReadFile { namespace: Namespace::Save, path: checked("slot1") })?;
    let Answered::Yes(FileRead::Missing) = harness.answer(read)? else {
        panic!("the removed save is missing");
    };

    Ok(())
}

/// The bytes of the test's file: 0, 1, 2, and on, each a byte, so a part read from the wrong place reads other bytes.
fn counting(count: u8) -> Vec<u8> {
    (0..count).collect()
}

/// A harness running `Files` over `memory`, whose engine's budget for blobs is `blob_bytes`.
fn over(memory: Memory, blob_bytes: u64) -> Result<Harness<Desk>, Unheard> {
    let program = Desk::program()
        .with_engine(EngineSettings { blob_bytes, ..Default::default() })
        .with_cycle::<()>()
        .root::<Files>();
    let mut harness = Harness::of(program)?;
    Steps::engine(harness.host()).set_jobs(Arc::new(memory.inline()));

    Ok(harness)
}

/// A request for `bytes` of the save at `path` from `offset` on.
fn range(path: &str, offset: u64, bytes: u64) -> ReadRange {
    ReadRange { namespace: Namespace::Save, path: checked(path), offset, bytes }
}

/// Why a ranged read the test asked was not read, as `Files` answered it: a [`RangeRead`] holds a blob, so it has no
/// form to compare.
#[derive(Debug, PartialEq, Eq)]
enum NotRead {
    Missing,
    Unavailable,
    Failed,
}

/// What `harness`'s `Files` answered `read`: the bytes read and the file's total, or why it was not read.
fn part(harness: &mut Harness<Desk>, read: &ReadRange) -> Result<Result<(Vec<u8>, u64), NotRead>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, read)?;
    let answered = match harness.answer(asked)? {
        Answered::Yes(RangeRead::Read { bytes, total_bytes }) => {
            Ok((harness.read(&bytes).map(<[u8]>::to_vec).unwrap_or_default(), total_bytes))
        }
        Answered::Yes(RangeRead::Missing) => Err(NotRead::Missing),
        Answered::Yes(RangeRead::Unavailable) => Err(NotRead::Unavailable),
        Answered::Yes(RangeRead::Failed) => Err(NotRead::Failed),
        Answered::No(_) => panic!("`Files` answers every ranged read"),
    };

    Ok(answered)
}

#[test]
fn a_file_read_in_parts_one_after_another_is_the_whole_file() -> Result<(), Unheard> {
    // Catches a part read from the wrong offset or cut short of its range, so the parts put together are not the
    // file; a total that is the part's length rather than the file's, which leaves an asker no way to know it is done;
    // and a last part that runs past the file's end failed rather than cut back to it.
    let file = counting(100);
    let mut harness = over(Memory::holding(&[("big.bin", &file)]), 1 << 20)?;

    let mut read = Vec::new();
    let mut totals = Vec::new();
    for offset in (0..100).step_by(32) {
        let Ok((bytes, total_bytes)) = part(&mut harness, &range("big.bin", offset, 32))? else {
            panic!("the part at {offset} is read");
        };
        read.extend(bytes);
        totals.push(total_bytes);
    }

    assert_eq!(read, file);
    assert_eq!(totals, vec![100; 4]);

    Ok(())
}

#[test]
fn a_range_at_or_past_the_end_reads_nothing_and_the_file_s_total() -> Result<(), Unheard> {
    // Catches a range beginning at the end, or past it, answered failed, or one whose end overflows as its offset is
    // added to its length, so it panics or wraps round to read from the file's start.
    let mut harness = over(Memory::holding(&[("small.bin", &counting(10))]), 1 << 20)?;

    for offset in [10, 11, u64::MAX] {
        assert_eq!(part(&mut harness, &range("small.bin", offset, 8))?, Ok((Vec::new(), 10)), "at {offset}");
    }
    assert_eq!(part(&mut harness, &range("small.bin", 4, 0))?, Ok((Vec::new(), 10)));

    Ok(())
}

#[test]
fn a_range_of_a_missing_file_is_missing_and_one_over_the_budget_for_blobs_fails() -> Result<(), Unheard> {
    // Catches a ranged read of no file answered as anything but missing, and a part over the engine's budget for
    // blobs, whose job the engine refuses, answered to no one, so its asker waits for good.
    let mut harness = over(Memory::holding(&[("big.bin", &counting(100))]), 32)?;

    assert_eq!(part(&mut harness, &range("none.bin", 0, 8))?, Err(NotRead::Missing));
    assert_eq!(part(&mut harness, &range("big.bin", 0, 33))?, Err(NotRead::Failed));
    assert_eq!(part(&mut harness, &range("big.bin", 68, 32))?, Ok((counting(100)[68..].to_vec(), 100)));

    Ok(())
}

/// What `harness`'s `Files` answered a stat of the file at `path` in `namespace`.
fn stat(harness: &mut Harness<Desk>, namespace: Namespace, path: &str) -> Result<Answered<FileStat>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &StatFile { namespace, path: checked(path) })?;

    harness.answer(asked)
}

/// What a stat finds of a file of `bytes` its storage last changed at `modified`.
const fn found(bytes: u64, modified: WallTime) -> Answered<FileStat> {
    Answered::Yes(FileStat::Found { bytes, modified: Some(modified) })
}

#[test]
fn a_file_over_the_budget_for_blobs_is_stated_whole_where_a_read_of_it_fails() -> Result<(), Unheard> {
    // Catches a stat run as a read, whose bytes the engine refuses to put past its budget for blobs, so a file too
    // large to read cannot be sized either; a size or a time dropped on the way from the storage to the asker; and a
    // file not there answered as anything but missing.
    let mut harness = over(Memory::holding(&[("big.bin", &counting(100))]), 32)?;
    let files = harness.root::<Files>();

    let read = harness.ask(files, &ReadFile { namespace: Namespace::Save, path: checked("big.bin") })?;
    let Answered::Yes(FileRead::Failed) = harness.answer(read)? else {
        panic!("a file over the budget for blobs is not read whole");
    };
    assert_eq!(stat(&mut harness, Namespace::Save, "big.bin")?, found(100, MADE));
    assert_eq!(stat(&mut harness, Namespace::Save, "none.bin")?, Answered::Yes(FileStat::Missing));

    Ok(())
}

#[test]
fn a_stat_finds_a_save_as_its_writes_and_its_removal_left_it() -> Result<(), Unheard> {
    // Catches a stat answered from what `Files` saw before rather than from the storage, so a file written or removed
    // since is stated as it was; and two stats in flight answered to each other's askers.
    let mut harness = over(Memory::holding(&[]), 1 << 20)?;
    let files = harness.root::<Files>();
    let later = WallTime::from_millis(MADE.millis() + 1);

    assert_eq!(stat(&mut harness, Namespace::Save, "slot1")?, Answered::Yes(FileStat::Missing));
    let first = save(&mut harness, "slot1", b"first")?;
    let written = harness.ask(files, &first)?;
    assert_eq!(harness.answer(written)?, Answered::Yes(FileWritten::Written));
    let other = save(&mut harness, "slot2", b"other save")?;
    let written = harness.ask(files, &other)?;
    assert_eq!(harness.answer(written)?, Answered::Yes(FileWritten::Written));

    let one = harness.ask(files, &StatFile { namespace: Namespace::Save, path: checked("slot1") })?;
    let two = harness.ask(files, &StatFile { namespace: Namespace::Save, path: checked("slot2") })?;
    assert_eq!(harness.answers((one, two))?, (found(5, later), found(10, later)));

    let shorter = save(&mut harness, "slot1", b"one")?;
    let written = harness.ask(files, &shorter)?;
    assert_eq!(harness.answer(written)?, Answered::Yes(FileWritten::Written));
    assert_eq!(stat(&mut harness, Namespace::Save, "slot1")?, found(3, WallTime::from_millis(MADE.millis() + 2)));

    let removed = harness.ask(files, &RemoveFile { namespace: Namespace::Save, path: checked("slot1") })?;
    assert_eq!(harness.answer(removed)?, Answered::Yes(FileRemoved::Removed));
    assert_eq!(stat(&mut harness, Namespace::Save, "slot1")?, Answered::Yes(FileStat::Missing));

    Ok(())
}

#[test]
fn a_stat_on_a_host_that_serves_no_storage_is_unavailable() -> Result<(), Unheard> {
    // Catches a stat with no storage to ask answered failed or missing, which tells its asker the file is broken or
    // gone where the host only has nowhere to look, or answered to no one.
    let mut harness = Harness::of(Desk::program().with_cycle::<()>().root::<Files>())?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))));

    assert_eq!(stat(&mut harness, Namespace::Code, "guest.wasm")?, Answered::Yes(FileStat::Unavailable));

    Ok(())
}

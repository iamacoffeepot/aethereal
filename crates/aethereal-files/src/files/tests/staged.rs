//! Staged writes, on the same desk: parts land as the whole file only once committed, a staged write holds the file's
//! other changes, writes and removals, until it ends, and one whose opener ends is discarded (ADR-0039).

use super::*;
use crate::{CommitStaged, DiscardStaged, OpenStaged, Staged, StagedOpened, WritePart};
use aethereal_actor::{ActorRef, Beginning};
use aethereal_data::Kind;
use aethereal_substrate::harness::{Asked, Jobbed};

/// A harness of the root, the runner its jobs are run by, and the root.
type Harnessed = (Harness<Desk>, Arc<LastFirst>, ActorRef<Files>);

/// A harness of the root over a [`LastFirst`] whose staged writes each hold at most `most_staged_bytes`, with the
/// runner and the root.
fn harnessed(most_staged_bytes: usize) -> Result<Harnessed, Unheard> {
    let runner = Arc::new(LastFirst::new(most_staged_bytes));
    let mut harness = Harness::of(Desk::program().with_cycle::<()>().root::<Files>())?;
    Steps::engine(harness.host()).set_jobs(Arc::clone(&runner) as Arc<dyn Jobs>);
    let files = harness.root::<Files>();

    Ok((harness, runner, files))
}

/// A storage roomy enough for every staged write that does not test a full one.
const ROOMY_BYTES: usize = 1 << 16;

/// Asks `files` to open a staged write of the save at `path`.
fn open(harness: &mut Harness<Desk>, files: ActorRef<Files>, path: &str) -> Result<Asked<StagedOpened>, Unheard> {
    harness.ask(files, &OpenStaged { namespace: Namespace::Save, path: checked(path) })
}

/// The staged write `asked` opened.
fn opened(harness: &mut Harness<Desk>, asked: Asked<StagedOpened>) -> Result<ActorRef<Staged>, Unheard> {
    let Answered::Yes(StagedOpened::Opened { staged }) = harness.answer(asked)? else {
        panic!("the staged write opens");
    };

    Ok(staged)
}

/// Asks `staged` to write `bytes` as its next part.
fn part(harness: &mut Harness<Desk>, staged: ActorRef<Staged>, bytes: &[u8]) -> Result<Asked<FileWritten>, Unheard> {
    let bytes = harness.put(bytes.to_vec())?;

    harness.ask(staged, &WritePart { bytes })
}

/// Asks `files` to write `bytes` as the whole of the save at `path`.
fn whole(
    harness: &mut Harness<Desk>,
    files: ActorRef<Files>,
    path: &str,
    bytes: &[u8],
) -> Result<Asked<FileWritten>, Unheard> {
    let write = save(harness, path, bytes)?;

    harness.ask(files, &write)
}

/// The save at `path`, read through `files`: none when it is missing.
fn saved(harness: &mut Harness<Desk>, files: ActorRef<Files>, path: &str) -> Result<Option<Vec<u8>>, Unheard> {
    let read = harness.ask(files, &ReadFile { namespace: Namespace::Save, path: checked(path) })?;
    let found = match harness.answer(read)? {
        Answered::Yes(FileRead::Read { bytes }) => harness.read(&bytes).map(<[u8]>::to_vec),
        Answered::Yes(FileRead::Missing) => None,
        _ => panic!("the save is read, or missing"),
    };

    Ok(found)
}

/// How many jobs of kind `J` the engine of `harness` started since its jobs were last taken, recording them on.
fn started<J: Kind>(harness: &mut Harness<Desk>) -> usize {
    let jobbed = Steps::engine(harness.host()).take_jobbed();

    jobbed.iter().filter(|jobbed| matches!(jobbed, Jobbed::Started { kind, .. } if *kind == KindId::of::<J>())).count()
}

const WRITTEN: Answered<FileWritten> = Answered::Yes(FileWritten::Written);

#[test]
fn parts_land_as_the_whole_file_only_once_it_is_committed() -> Result<(), Unheard> {
    // Catches a part written over the file where a reader sees it, parts landing out of the order asked, a commit run
    // before the parts asked ahead of it, and a part taken after the commit.
    let (mut harness, runner, files) = harnessed(ROOMY_BYTES)?;
    let old = whole(&mut harness, files, "slot1", b"old")?;
    harness.settle();
    runner.let_go_last();
    assert_eq!(harness.answer(old)?, WRITTEN);

    let asked = open(&mut harness, files, "slot1")?;
    let staged = opened(&mut harness, asked)?;
    let first = part(&mut harness, staged, b"first-")?;
    let second = part(&mut harness, staged, b"second")?;
    assert_eq!(harness.answers((first, second))?, (WRITTEN, WRITTEN));
    assert_eq!(saved(&mut harness, files, "slot1")?.as_deref(), Some(&b"old"[..]));
    let third = part(&mut harness, staged, b"-third")?;
    let commit = harness.ask(staged, &CommitStaged)?;
    let late = part(&mut harness, staged, b"-late")?;

    let answers = harness.answers((third, commit, late))?;
    assert_eq!(answers, (WRITTEN, WRITTEN, Answered::Yes(FileWritten::Failed)));
    assert_eq!(saved(&mut harness, files, "slot1")?.as_deref(), Some(&b"first-second-third"[..]));

    Ok(())
}

#[test]
fn a_staged_write_of_no_parts_commits_an_empty_file() -> Result<(), Unheard> {
    // Catches a commit that needs a part to have made the file, and leaves none, or the file as it was.
    let (mut harness, _runner, files) = harnessed(ROOMY_BYTES)?;
    let asked = open(&mut harness, files, "empty")?;
    let staged = opened(&mut harness, asked)?;

    let commit = harness.ask(staged, &CommitStaged)?;

    assert_eq!(harness.answer(commit)?, WRITTEN);
    assert_eq!(saved(&mut harness, files, "empty")?.as_deref(), Some(&b""[..]));

    Ok(())
}

#[test]
fn a_discarded_staged_write_leaves_the_file_as_it_was_and_fails_what_waits_behind_it() -> Result<(), Unheard> {
    // Catches a discard that lands the parts, one that leaves a commit asked behind a part in flight to run, and a
    // discarded write that holds the file's next write for good.
    let (mut harness, runner, files) = harnessed(ROOMY_BYTES)?;
    let old = whole(&mut harness, files, "kept", b"old")?;
    harness.settle();
    runner.let_go_last();
    assert_eq!(harness.answer(old)?, WRITTEN);
    let (kept, fresh) = (open(&mut harness, files, "kept")?, open(&mut harness, files, "fresh")?);
    let (kept, fresh) = (opened(&mut harness, kept)?, opened(&mut harness, fresh)?);
    let written = part(&mut harness, fresh, b"discarded")?;
    assert_eq!(harness.answer(written)?, WRITTEN);
    let in_flight = part(&mut harness, kept, b"discarded")?;
    let commit = harness.ask(kept, &CommitStaged)?;

    harness.tell(kept, &DiscardStaged)?;
    harness.tell(fresh, &DiscardStaged)?;

    let answers = harness.answers((in_flight, commit))?;
    assert_eq!(answers, (WRITTEN, Answered::Yes(FileWritten::Failed)));
    let after = whole(&mut harness, files, "fresh", b"after")?;
    harness.settle();
    runner.let_go_last();
    assert_eq!(harness.answer(after)?, WRITTEN);
    assert_eq!(saved(&mut harness, files, "kept")?.as_deref(), Some(&b"old"[..]));
    assert_eq!(saved(&mut harness, files, "fresh")?.as_deref(), Some(&b"after"[..]));

    Ok(())
}

#[test]
fn a_part_that_fails_discards_the_staged_write_so_no_commit_lands_part_of_it() -> Result<(), Unheard> {
    // Catches a part that failed partway, its bytes left in the staged write, which a commit asked behind it then lands
    // as the file; and a failed write that holds the file's next write for good.
    let (mut harness, runner, files) = harnessed(4)?;
    let asked = open(&mut harness, files, "slot1")?;
    let staged = opened(&mut harness, asked)?;
    let fits = part(&mut harness, staged, b"abc")?;
    let overflows = part(&mut harness, staged, b"defgh")?;
    let commit = harness.ask(staged, &CommitStaged)?;

    let answers = harness.answers((fits, overflows, commit))?;

    let failed = Answered::Yes(FileWritten::Failed);
    assert_eq!(answers, (WRITTEN, failed.clone(), failed));
    assert_eq!(saved(&mut harness, files, "slot1")?, None);
    let after = whole(&mut harness, files, "slot1", b"after")?;
    harness.settle();
    runner.let_go_last();
    assert_eq!(harness.answer(after)?, WRITTEN);

    Ok(())
}

#[test]
fn a_write_asked_while_a_staged_write_of_its_file_is_open_runs_once_it_is_committed() -> Result<(), Unheard> {
    // Catches a write run beside an open staged write of its file, which the commit then lands over though the write
    // was asked after it.
    let (mut harness, runner, files) = harnessed(ROOMY_BYTES)?;
    let asked = open(&mut harness, files, "slot1")?;
    let staged = opened(&mut harness, asked)?;
    Steps::engine(harness.host()).record_jobs();
    let after = whole(&mut harness, files, "slot1", b"after")?;
    harness.settle();
    assert_eq!(started::<Save>(&mut harness), 0, "the write waits on the staged write");

    let written = part(&mut harness, staged, b"staged")?;
    let commit = harness.ask(staged, &CommitStaged)?;
    assert_eq!(harness.answers((written, commit))?, (WRITTEN, WRITTEN));
    harness.settle();
    runner.let_go_last();

    assert_eq!(harness.answer(after)?, WRITTEN);
    assert_eq!(saved(&mut harness, files, "slot1")?.as_deref(), Some(&b"after"[..]));

    Ok(())
}

#[test]
fn a_staged_write_asked_while_a_write_of_its_file_runs_opens_once_that_is_answered() -> Result<(), Unheard> {
    // Catches a staged write opened beside a write of its file in flight, whose commit the host may finish first, so
    // the older write lands over it.
    let (mut harness, runner, files) = harnessed(ROOMY_BYTES)?;
    Steps::engine(harness.host()).record_jobs();
    let before = whole(&mut harness, files, "slot1", b"before")?;
    let asked = open(&mut harness, files, "slot1")?;
    harness.settle();
    assert_eq!(started::<Stage>(&mut harness), 0, "the staged write waits on the write");

    runner.let_go_last();

    assert_eq!(harness.answer(before)?, WRITTEN);
    let staged = opened(&mut harness, asked)?;
    let written = part(&mut harness, staged, b"staged")?;
    let commit = harness.ask(staged, &CommitStaged)?;
    assert_eq!(harness.answers((written, commit))?, (WRITTEN, WRITTEN));
    assert_eq!(saved(&mut harness, files, "slot1")?.as_deref(), Some(&b"staged"[..]));

    Ok(())
}

/// Asks `files` to remove the save at `path`.
fn remove(harness: &mut Harness<Desk>, files: ActorRef<Files>, path: &str) -> Result<Asked<FileRemoved>, Unheard> {
    harness.ask(files, &RemoveFile { namespace: Namespace::Save, path: checked(path) })
}

#[test]
fn a_removal_asked_while_a_staged_write_of_its_file_is_open_lands_once_it_is_committed() -> Result<(), Unheard> {
    // Catches a removal run beside an open staged write of its file, which the commit then lands over though the
    // removal was asked after it, so the file is there though the removal was answered removed.
    let (mut harness, runner, files) = harnessed(ROOMY_BYTES)?;
    let asked = open(&mut harness, files, "slot1")?;
    let staged = opened(&mut harness, asked)?;
    Steps::engine(harness.host()).record_jobs();
    let removed = remove(&mut harness, files, "slot1")?;
    harness.settle();
    assert_eq!(started::<Erase>(&mut harness), 0, "the removal waits on the staged write");

    let written = part(&mut harness, staged, b"staged")?;
    let commit = harness.ask(staged, &CommitStaged)?;
    assert_eq!(harness.answers((written, commit))?, (WRITTEN, WRITTEN));
    harness.settle();
    runner.let_go_last();

    assert_eq!(harness.answer(removed)?, Answered::Yes(FileRemoved::Removed));
    assert_eq!(saved(&mut harness, files, "slot1")?, None);

    Ok(())
}

#[test]
fn a_staged_write_asked_while_a_removal_of_its_file_runs_opens_once_that_is_answered() -> Result<(), Unheard> {
    // Catches a staged write opened beside a removal of its file in flight, which the host may finish after the
    // commit, so the file the staged write landed is gone though it was asked after the removal.
    let (mut harness, runner, files) = harnessed(ROOMY_BYTES)?;
    let old = whole(&mut harness, files, "slot1", b"old")?;
    harness.settle();
    runner.let_go_last();
    assert_eq!(harness.answer(old)?, WRITTEN);
    Steps::engine(harness.host()).record_jobs();
    let removed = remove(&mut harness, files, "slot1")?;
    let asked = open(&mut harness, files, "slot1")?;
    harness.settle();
    assert_eq!(started::<Stage>(&mut harness), 0, "the staged write waits on the removal");

    runner.let_go_last();

    assert_eq!(harness.answer(removed)?, Answered::Yes(FileRemoved::Removed));
    let staged = opened(&mut harness, asked)?;
    let written = part(&mut harness, staged, b"staged")?;
    let commit = harness.ask(staged, &CommitStaged)?;
    assert_eq!(harness.answers((written, commit))?, (WRITTEN, WRITTEN));
    assert_eq!(saved(&mut harness, files, "slot1")?.as_deref(), Some(&b"staged"[..]));

    Ok(())
}

#[test]
fn a_staged_write_of_a_namespace_not_written_is_read_only_in_the_turn_that_asks() -> Result<(), Unheard> {
    // Catches a staged write of the program's assets or modules handed to the host, which a storage that does not
    // check the namespace would open.
    let (mut harness, _runner, files) = harnessed(ROOMY_BYTES)?;
    Steps::engine(harness.host()).record_jobs();

    let assets = harness.ask(files, &OpenStaged { namespace: Namespace::Assets, path: checked("tiles") })?;
    let code = harness.ask(files, &OpenStaged { namespace: Namespace::Code, path: checked("game.wasm") })?;

    let answers = harness.answers((assets, code))?;
    let read_only = matches!(answers, (Answered::Yes(StagedOpened::ReadOnly), Answered::Yes(StagedOpened::ReadOnly)));
    assert!(read_only, "each is read only, as {answers:?}");
    let jobbed = Steps::engine(harness.host()).take_jobbed();
    assert!(jobbed.is_empty(), "no job runs for a namespace not written, but {jobbed:?} did");

    Ok(())
}

#[test]
fn staged_writes_of_two_files_are_written_and_committed_apart() -> Result<(), Unheard> {
    // Catches parts of one staged write landing in another's, and a staged write of one file holding another's.
    let (mut harness, _runner, files) = harnessed(ROOMY_BYTES)?;
    let (one, two) = (open(&mut harness, files, "one")?, open(&mut harness, files, "two")?);
    let (one, two) = (opened(&mut harness, one)?, opened(&mut harness, two)?);

    let parts = vec![
        part(&mut harness, one, b"one-a")?,
        part(&mut harness, two, b"two-a")?,
        part(&mut harness, one, b"one-b")?,
        part(&mut harness, two, b"two-b")?,
    ];
    let commits = vec![harness.ask(two, &CommitStaged)?, harness.ask(one, &CommitStaged)?];

    assert_eq!(harness.answers(parts)?, vec![WRITTEN; 4]);
    assert_eq!(harness.answers(commits)?, vec![WRITTEN; 2]);
    assert_eq!(saved(&mut harness, files, "one")?.as_deref(), Some(&b"one-aone-b"[..]));
    assert_eq!(saved(&mut harness, files, "two")?.as_deref(), Some(&b"two-atwo-b"[..]));

    Ok(())
}

/// When a test's opener leaves: closes itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.test.leaves")]
enum Leaves {
    /// In the turn it asks to open a staged write, so it has ended before the write opens.
    AtOnce,
    /// Once its staged write is open, having asked it its first part.
    OnceOpened,
}

/// An actor that opens a staged write of the save at `path` through `files`, writes `part` to it, and leaves as
/// `leaves` says, never committing or discarding it.
#[derive(Bound)]
#[kind(name = "aether.files.test.opens")]
struct Opens {
    files: ActorRef<Files>,
    path: FilePath,
    part: Bytes,
    leaves: Leaves,
}

/// What an opener keeps for the staged write it opens: the part it writes to it.
#[derive(Bound)]
#[kind(name = "aether.files.test.opening")]
struct Opening {
    part: Bytes,
}

/// What an opener keeps for the part it writes: nothing, as it has left by the time it is answered.
#[derive(Plain)]
#[kind(name = "aether.files.test.parting")]
struct Parting;

/// A test's actor that opens a staged write and leaves without committing or discarding it.
#[derive(Plain)]
#[kind(name = "aether.files.test.opener")]
struct Opener;

#[actor]
impl Opener {
    fn begin(opener: Opener, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(opener)
    }

    #[tell]
    fn opens(&mut self, opens: Opens, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Opens { files, path, part, leaves } = opens;
        turn.to(files).ask(&OpenStaged { namespace: Namespace::Save, path }, &Opening { part })?;
        if leaves == Leaves::AtOnce {
            turn.close();
        }

        Ok(())
    }

    #[answer]
    fn opened(
        &mut self,
        (answered, opening): (Answered<StagedOpened>, Opening),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Answered::Yes(StagedOpened::Opened { staged }) = answered {
            turn.to(staged).ask(&WritePart { bytes: opening.part }, &Parting)?;
        }
        turn.close();

        Ok(())
    }

    #[answer]
    fn parted(&mut self, _: (Answered<FileWritten>, Parting)) -> Result<(), Fault> {
        Ok(())
    }
}

/// Tells a new opener to open a staged write of the save at `path` through `files`, write `part` to it, and leave as
/// `leaves` says.
fn opener_opens(
    harness: &mut Harness<Desk>,
    files: ActorRef<Files>,
    path: &str,
    part: &[u8],
    leaves: Leaves,
) -> Result<(), Unheard> {
    harness.add_root::<Opener>(&(), Opener)?;
    let opener = harness.root::<Opener>();
    let part = harness.put(part.to_vec())?;

    harness.tell(opener, &Opens { files, path: checked(path), part, leaves })
}

#[test]
fn a_staged_write_whose_opener_ends_is_discarded_and_lets_the_file_s_next_write_run() -> Result<(), Unheard> {
    // Catches a staged write left open for good once its opener is gone: its part never discarded, or committed, and
    // the file's next write held behind it.
    let (mut harness, runner, files) = harnessed(ROOMY_BYTES)?;
    opener_opens(&mut harness, files, "slot1", b"abandoned", Leaves::OnceOpened)?;
    harness.settle();

    let after = whole(&mut harness, files, "slot1", b"after")?;
    harness.settle();
    runner.let_go_last();

    assert_eq!(harness.answer(after)?, WRITTEN);
    assert_eq!(saved(&mut harness, files, "slot1")?.as_deref(), Some(&b"after"[..]));

    Ok(())
}

#[test]
fn a_staged_write_whose_opener_ended_while_it_waited_is_discarded_once_it_opens() -> Result<(), Unheard> {
    // Catches a staged write opened for an opener that ended while it waited behind another of its file: left open for
    // good, with no one to commit or discard it, holding the file's next write behind it.
    let (mut harness, runner, files) = harnessed(ROOMY_BYTES)?;
    let asked = open(&mut harness, files, "slot1")?;
    let staged = opened(&mut harness, asked)?;
    opener_opens(&mut harness, files, "slot1", b"abandoned", Leaves::AtOnce)?;
    harness.settle();
    let after = whole(&mut harness, files, "slot1", b"after")?;

    let written = part(&mut harness, staged, b"staged")?;
    let commit = harness.ask(staged, &CommitStaged)?;
    assert_eq!(harness.answers((written, commit))?, (WRITTEN, WRITTEN));
    assert_eq!(saved(&mut harness, files, "slot1")?.as_deref(), Some(&b"staged"[..]));
    harness.settle();
    runner.let_go_last();

    assert_eq!(harness.answer(after)?, WRITTEN);
    assert_eq!(saved(&mut harness, files, "slot1")?.as_deref(), Some(&b"after"[..]));

    Ok(())
}

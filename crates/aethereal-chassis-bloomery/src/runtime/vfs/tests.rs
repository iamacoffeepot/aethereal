//! [`JournalMount`] over the journal and the bundled `BranchView`, asked through `Files` and through the engine's tools,
//! as an agent of the hub asks it (ADR-0032, ADR-0068).

use super::{BranchMount, HostWriteTool, JournalMount, JournalMountSettings, MOST_MEASURED};
use crate::runtime::ACTIVE_REACTORS;
use crate::runtime::release::bundled_views_wasm;
use crate::tests::{Bench, run};
use aethereal_actor::{ActorRef, Actors, Answered, Beginning, Fault, Prepare, Render, Services, Tick, WallTime, actor};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Entry, GetHead, Head, HeadIs, HeadMoved, Journal,
    JournalSettings, ReadArtifact, ReadEntries, Ref, Seq, Symbol, Vault,
};
use aethereal_bloomery_reactor::{QueryView, ReactorSet, Reactors, View, ViewQueried, ViewRef};
use aethereal_bloomery_tree::{BranchLink, Commit, LinkTarget, Name, Node, Tree};
use aethereal_bloomery_views::{BranchQuery, BranchView};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_data::{
    Budget, Decode, Encode, FilePath, Json, Kind, KindName, Plain, Str, base64, fixed, from_bytes, text, to_bytes,
};
use aethereal_files::{
    CommitStaged, DiscardStaged, EntriesListed, FileContents, FileEncoding, FileEntry, FileRead, FileRemoved, FileStat,
    FileWritten, FileWrittenOutput, Files, FilesListed, ListEntries, ListFiles, ListMounts, ListMountsTool, Mount,
    MountCapabilities, MountInput, MountListOutput, OpenStaged, RangeRead, ReadFile, ReadFileInput, ReadRange,
    ReadTool, RemoveFile, Staged, StagedOpened, StatFile, WriteContent, WriteFile, WriteFileInput, WritePart,
    WriteTool, WriteToolConfig, Writes,
};
use aethereal_substrate::harness::{Askable, Asked, Harness, Steps, Unheard};
use aethereal_substrate::{EngineSettings, Host, Inline, InlineBlocking};
use aethereal_tools::{Call, CallTool, Called, Caller, ListTools, Sheets, Tool, ToolScope, Toolbox, Tools};
use std::collections::BTreeMap;
use std::fs;
use std::sync::Arc;

/// A budget for whatever a test reads back.
const READ_BYTES: usize = 1 << 24;

/// The mount of the branch `branch`.
fn branch(branch: &str) -> Mount {
    let branch = Symbol::parse(branch).expect("the test's branch is a symbol");

    Mount::of(&BranchMount { branch }).expect("a branch's mount encodes")
}

/// The branch `branch`, as an agent names its mount.
fn named(branch: &str) -> MountInput {
    let params = format!(r#"{{"branch":"{branch}"}}"#);
    let params = Json::parse(&params, &mut Budget::for_json(&params)).expect("the test's params are JSON");

    MountInput { kind: KindName::new("bloomery.files.branch"), params }
}

fn path(path: &str) -> FilePath {
    FilePath::parse(path).expect("the test's path conforms")
}

fn name(name: &str) -> Name {
    Name::parse(name).expect("the test's name conforms")
}

/// `count` bytes that count up, so a part lost, repeated, or out of its place shows.
fn varied(count: usize) -> Vec<u8> {
    (0_u32..).flat_map(u32::to_le_bytes).take(count).collect()
}

/// The wall time everything a test journals is kept at, unless it moves the clock on.
const NOW: WallTime = WallTime::from_millis(1_700_000_000_000);

/// Bloomery's mount and file tools over a journal in memory, `BranchView` deployed.
fn mounted() -> Result<Harness<Bench>, Unheard> {
    mounted_with(JournalMountSettings::default(), JournalSettings::default())
}

/// As [`mounted`], the mount of the settings `mount` over a journal of the settings `journal`.
fn mounted_with(mount: JournalMountSettings, journal: JournalSettings) -> Result<Harness<Bench>, Unheard> {
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let built = Bench::program()
        .with_cycle::<(Tick, Prepare, Render)>()
        .with_engine(settings)
        .with_guests(Arc::new(Runtime::default()))
        .root::<Files>()
        .root::<Tools>()
        .root_with::<Journal>(journal)
        .root::<Reactors>()
        .root_with::<JournalMount>(mount)
        .root::<Toolbox<(ReadTool, ListMountsTool), Tools>>()
        .root::<HostWriteTool>()
        .draws::<()>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;
    let mut harness = Harness::over(built)?;
    harness.set_wall_time(NOW);
    let services = Services::none().with::<dyn Vault>(Arc::new(Memory::default()));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    run(&mut harness, 1);

    let mut batch = Batch::new();
    let bundle = batch.stage(&Blob(bundled_views_wasm().expect("the views are bundled").to_vec()))?;
    let mut reactors = ReactorSet::default();
    reactors.views.insert(BranchView::NAME, ViewRef { bundle, name: BranchView::NAME });
    let reactors = batch.stage(&reactors)?;
    batch.event(&ACTIVE_REACTORS.move_to(reactors).into_event(), Cause::Seed)?;
    append(&mut harness, &batch)?;
    harness.wait_until(|harness| {
        harness.settle_blocking();
        let reactors = harness.root::<Reactors>();
        let query = harness.put(to_bytes(&BranchQuery::All)?)?;
        let asked = harness.ask(reactors, &QueryView { view: BranchView::NAME, query })?;
        let is_deployed = matches!(harness.answer(asked)?, Answered::Yes(ViewQueried::Answer { .. }));

        Ok(is_deployed.then_some(()))
    })?;

    Ok(harness)
}

/// What `asked` is answered, every blocking turn it waits on run between the steps.
fn answer<K: Kind + Decode<Actors>>(harness: &mut Harness<Bench>, asked: Asked<K>) -> Result<K, Unheard> {
    harness.wait_until(|harness| {
        harness.settle_blocking();

        Ok(harness.is_answered(&asked).then_some(()))
    })?;
    let Answered::Yes(answer) = harness.answer(asked)? else {
        panic!("{} is answered", K::NAME);
    };

    Ok(answer)
}

/// What `Files` answers `request`.
fn files<K: Kind + Encode<Actors>>(
    harness: &mut Harness<Bench>,
    request: &K,
) -> Result<<ActorRef<Files> as Askable<K>>::Answer, Unheard>
where
    ActorRef<Files>: Askable<K, Answer: Kind + Decode<Actors>>,
{
    let files = harness.root::<Files>();
    let asked = harness.ask(files, request)?;

    answer(harness, asked)
}

/// What the file at `at` in `mount` holds: none when it is missing.
fn held(harness: &mut Harness<Bench>, mount: &Mount, at: &str) -> Result<Option<Vec<u8>>, Unheard> {
    let found = match files(harness, &ReadFile { mount: mount.clone(), path: path(at) })? {
        FileRead::Read { bytes } => harness.read(&bytes).map(<[u8]>::to_vec),
        FileRead::Missing => None,
        FileRead::Unavailable | FileRead::Failed => panic!("{at} is read, or missing"),
    };

    Ok(found)
}

/// The write of `bytes` to the file at `at` in `mount`.
fn write(
    harness: &mut Harness<Bench>,
    mount: &Mount,
    at: &str,
    bytes: &[u8],
    how: Writes,
) -> Result<WriteFile, Unheard> {
    Ok(WriteFile { mount: mount.clone(), path: path(at), bytes: harness.put(bytes.to_vec())?, how })
}

/// Writes `bytes` whole to the file at `at` in `mount`, and answers what became of it.
fn put(harness: &mut Harness<Bench>, mount: &Mount, at: &str, bytes: &[u8]) -> Result<FileWritten, Unheard> {
    let write = write(harness, mount, at, bytes, Writes::Whole)?;

    files(harness, &write)
}

/// The log's head.
fn head(harness: &mut Harness<Bench>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;

    Ok(answer::<HeadIs>(harness, asked)?.head)
}

/// Appends `batch` at the log's head.
fn append(harness: &mut Harness<Bench>, batch: &Batch) -> Result<(), Unheard> {
    let journal = harness.root::<Journal>();
    let expect_head = head(harness)?;
    let batch = harness.put(to_bytes(batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head, batch })?;
    let appended = answer::<Appended>(harness, asked)?;
    assert!(matches!(appended, Appended::Committed { .. }), "the test's batch is appended: {appended:?}");

    Ok(())
}

/// Commits `tree`, staged in `batch`, as the first commit of `branch`, as a writer other than the mount does.
fn commit(harness: &mut Harness<Bench>, mut batch: Batch, branch: &str, tree: Ref<Tree>) -> Result<(), Unheard> {
    let commit = Commit { tree, parents: Vec::new(), message: text!("seeded"), author: None };
    let commit = batch.stage(&commit)?;
    let head = Head::<Commit>::new(Symbol::parse(branch).expect("the test's branch is a symbol"));
    batch.event(&head.move_to(commit).into_event(), Cause::Seed)?;

    append(harness, &batch)
}

/// Commits a tree of one file, `file`, to `branch`.
fn commit_file(harness: &mut Harness<Bench>, branch: &str, file: &str, bytes: &[u8]) -> Result<(), Unheard> {
    let mut batch = Batch::new();
    let blob = batch.stage(&Blob(bytes.to_vec()))?;
    let tree = batch.stage(&Tree::new(BTreeMap::from([(name(file), Node::File(blob))])))?;

    commit(harness, batch, branch, tree)
}

/// The commits each entry after `since` moved `branch` to, in order.
fn moves(harness: &mut Harness<Bench>, branch: &str, since: Seq) -> Result<Vec<Ref<Commit>>, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadEntries { since, limit: 256 })?;
    let EntriesRead::Read { entries, .. } = answer(harness, asked)? else {
        panic!("the log is read");
    };
    let bytes = harness.read(&entries).unwrap_or_default();
    let page = from_bytes::<Vec<Entry>>(bytes, &mut Budget::new(READ_BYTES))?;
    let schemas = BTreeMap::new();
    let moved =
        page.iter().filter_map(|entry| entry.dispatch(&schemas).on(|moved: HeadMoved| moved).finish().into_handled());

    Ok(moved.filter(|moved| moved.symbol.as_str() == branch).filter_map(|moved| moved.to.typed()).collect())
}

/// The artifact `reference` names.
fn artifact<K: Plain>(harness: &mut Harness<Bench>, reference: Ref<K>) -> Result<K, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadArtifact { digest: reference.digest() })?;
    let ArtifactRead::Found { payload, .. } = answer(harness, asked)? else {
        panic!("the journal keeps the artifact");
    };
    let bytes = harness.read(&payload).unwrap_or_default();

    Ok(from_bytes(bytes, &mut Budget::new(READ_BYTES))?)
}

/// What the engine's tool `tool` answers its owner's `input`: its output, or why it refused.
fn call<I: Plain, O: Plain>(harness: &mut Harness<Bench>, tool: &str, input: &I) -> Result<Result<O, Str>, Unheard> {
    let tools = harness.root::<Tools>();
    let asked = harness.ask(tools, &ListTools)?;
    let Sheets { revision, .. } = answer(harness, asked)?;
    let input = harness.put(to_bytes(input)?)?;
    let call = CallTool { tool: Str::copy_str(tool), revision, input, caller: Caller::Owner };
    let asked = harness.ask(tools, &call)?;

    match answer(harness, asked)? {
        Called::Output(output) => {
            let bytes = harness.read(&output).unwrap_or_default();
            Ok(Ok(from_bytes(bytes, &mut Budget::new(READ_BYTES))?))
        }
        Called::Refused(why) => Ok(Err(why)),
        Called::Image { .. } => panic!("a file tool answers no image"),
    }
}

/// What `write_file` answers a write of `content` to the file at `at` in `branch`.
fn write_file(
    harness: &mut Harness<Bench>,
    branch: &str,
    at: &str,
    content: WriteContent,
) -> Result<Result<FileWrittenOutput, Str>, Unheard> {
    call(harness, "write_file", &WriteFileInput { mount: named(branch), path: path(at), content })
}

/// A read of the whole file at `at` in `branch`, by `read_file`.
fn reading(branch: &str, at: &str) -> ReadFileInput {
    ReadFileInput { mount: named(branch), path: path(at), offset_bytes: None, max_bytes: None, encoding: None }
}

/// A read-only link to `target`, on `branch/upstream`.
fn link(target: LinkTarget) -> Node {
    Node::Link(BranchLink { target, head: Symbol::new("branch/upstream"), source_path: None, follow: false })
}

#[test]
fn the_tools_list_the_branch_mount_with_its_parameter_and_all_it_allows() -> Result<(), Unheard> {
    // Catches the mount registered as `MountCapabilities::WRITTEN` alone is, which refuses `ListFiles`, a parameter
    // whose schema an agent cannot fill in, and `write_file` offered twice or not at all.
    let mut harness = mounted()?;

    let listed = call::<_, MountListOutput>(&mut harness, "list_mounts", &ListMounts)?;
    let listed = listed.expect("the mounts are listed");
    let mount = listed.mounts.iter().find(|mount| mount.name.as_str() == "bloomery.files.branch");
    let mount = mount.expect("branches are mounted");
    let all = MountCapabilities { writable: true, listable: true, list_entries: true };
    assert_eq!(mount.capabilities, all);
    let schema = mount.params_schema.as_str();
    assert!(schema.contains(r#""branch":{"#) && schema.contains(r#""type":"string""#), "{schema}");

    let tools = harness.root::<Tools>();
    let asked = harness.ask(tools, &ListTools)?;
    let sheets: Sheets = answer(&mut harness, asked)?;
    let names: Vec<&str> = sheets.tools.iter().map(|sheet| sheet.name.as_str()).collect();
    for tool in ["read_file", "write_file", "list_mounts"] {
        assert_eq!(names.iter().filter(|name| **name == tool).count(), 1, "{tool} in {names:?}");
    }

    Ok(())
}

#[test]
fn write_file_makes_a_branch_and_each_write_after_keeps_what_it_held() -> Result<(), Unheard> {
    // Catches a write that needs its branch made first, one whose commit has no parent or drops the files beside it,
    // and one made on a branch as a view that has not yet folded the last write says it stands.
    let mut harness = mounted()?;
    let before = head(&mut harness)?;

    let text = WriteContent::Text(text!("fn main() {{}}\n"));
    let written = write_file(&mut harness, "branch/demo-assets", "src/main.rs", text)?;
    assert_eq!(written, Ok(FileWrittenOutput { bytes_written: 13 }));
    let digits = WriteContent::Base64(text!("//4AAQ=="));
    let written = write_file(&mut harness, "branch/demo-assets", "src/hero.bin", digits)?;
    assert_eq!(written, Ok(FileWrittenOutput { bytes_written: 4 }));

    let read = call::<_, FileContents>(&mut harness, "read_file", &reading("branch/demo-assets", "src/main.rs"))?;
    assert_eq!(read.map(|read| read.content), Ok(text!("fn main() {{}}\n")));
    let range =
        ReadFileInput { offset_bytes: Some(3), max_bytes: Some(4), ..reading("branch/demo-assets", "src/main.rs") };
    let read = call::<_, FileContents>(&mut harness, "read_file", &range)?.expect("the range is read");
    assert_eq!((read.content.as_str(), read.bytes_read, read.total_bytes, read.has_more), ("main", 4, 13, true));
    let encoded =
        ReadFileInput { encoding: Some(FileEncoding::Base64), ..reading("branch/demo-assets", "src/hero.bin") };
    let read = call::<_, FileContents>(&mut harness, "read_file", &encoded)?.expect("the bytes are read");
    assert_eq!(base64::decode(&read.content).as_deref(), Some(&[0xFF, 0xFE, 0x00, 0x01][..]));

    let moved = moves(&mut harness, "branch/demo-assets", before)?;
    let [first, second] = moved.as_slice() else {
        panic!("each write is one commit: {moved:?}");
    };
    assert_eq!(artifact(&mut harness, *first)?.parents, []);
    assert_eq!(artifact(&mut harness, *second)?.parents, [*first]);

    Ok(())
}

#[test]
fn writes_of_one_branch_asked_together_all_land() -> Result<(), Unheard> {
    // Catches two changes made on one commit, the second's append moving the branch to a tree without the first's file:
    // `Files` runs the changes of one file in turn, but those of two files beside each other.
    let mut harness = mounted()?;
    let mount = branch("branch/together");
    let router = harness.root::<Files>();

    let mut asked = Vec::new();
    for at in ["a", "b", "c", "d"] {
        let write = write(&mut harness, &mount, at, at.as_bytes(), Writes::Whole)?;
        asked.push(harness.ask(router, &write)?);
    }
    for asked in asked {
        assert_eq!(answer(&mut harness, asked)?, FileWritten::Written);
    }

    let listed = files(&mut harness, &ListFiles { mount })?;
    assert_eq!(listed, FilesListed::Listed { paths: ["a", "b", "c", "d"].map(path).to_vec() });

    Ok(())
}

#[test]
fn a_commit_another_writer_made_is_read_and_written_onto_at_once() -> Result<(), Unheard> {
    // Catches a head taken from `BranchView` as it last folded: the commit is asked after before the view is told of it.
    let mut harness = mounted()?;
    let mount = branch("branch/shared");
    assert_eq!(put(&mut harness, &mount, "old", b"old")?, FileWritten::Written);

    commit_file(&mut harness, "branch/shared", "new", b"new")?;
    assert_eq!(held(&mut harness, &mount, "new")?.as_deref(), Some(&b"new"[..]));
    commit_file(&mut harness, "branch/shared", "newer", b"newer")?;
    assert_eq!(put(&mut harness, &mount, "own", b"own")?, FileWritten::Written);

    let listed = files(&mut harness, &ListFiles { mount })?;
    assert_eq!(listed, FilesListed::Listed { paths: ["newer", "own"].map(path).to_vec() });

    Ok(())
}

#[test]
fn an_append_adds_to_the_file_and_a_write_that_changes_nothing_commits_nothing() -> Result<(), Unheard> {
    // Catches an append landed as the whole file, one refused for a file not there, and a history grown by commits of
    // the tree it held already.
    let mut harness = mounted()?;
    let mount = branch("branch/log");
    for part in [&b"one "[..], b"two"] {
        let append = write(&mut harness, &mount, "log/parts", part, Writes::Append)?;
        assert_eq!(files(&mut harness, &append)?, FileWritten::Written);
    }
    assert_eq!(held(&mut harness, &mount, "log/parts")?.as_deref(), Some(&b"one two"[..]));

    let before = head(&mut harness)?;
    assert_eq!(put(&mut harness, &mount, "log/parts", b"one two")?, FileWritten::Written);
    assert_eq!(head(&mut harness)?, before);

    // A directory is no file to write over: its files would go with it.
    assert_eq!(put(&mut harness, &mount, "log", b"over")?, FileWritten::Failed);
    assert_eq!(held(&mut harness, &mount, "log/parts")?.as_deref(), Some(&b"one two"[..]));

    Ok(())
}

#[test]
#[allow(clippy::disallowed_methods, reason = "the host's own file, outside the engine")]
fn a_host_file_streams_into_a_branch_as_one_commit() -> Result<(), Unheard> {
    // Catches a commit for each part, a part dropped or landed out of order, and the engine's `write_file` offered
    // without leave to read the host's files.
    let mut harness = mounted()?;
    let scratch = Scratch::new("vfs-host-file");
    let bytes = varied(1_258_291);
    let file = scratch.path("hero.bin");
    fs::write(&file, &bytes).expect("the host's file is written");
    let before = head(&mut harness)?;

    let content = WriteContent::HostPath(Str::from_owned(file.display().to_string()));
    let written = write_file(&mut harness, "branch/assets", "models/hero.bin", content)?;
    assert_eq!(written, Ok(FileWrittenOutput { bytes_written: 1_258_291 }));

    assert_eq!(head(&mut harness)?.value(), before.value() + 1, "the file lands in one entry");
    assert_eq!(moves(&mut harness, "branch/assets", before)?.len(), 1);
    let held = held(&mut harness, &branch("branch/assets"), "models/hero.bin")?;
    assert!(held.as_ref() == Some(&bytes), "the file is held byte for byte");

    Ok(())
}

/// What [`Scoper`] is made from: nothing.
#[derive(Debug, Plain)]
#[kind(name = "bloomery.test.vfs_scoper_config")]
struct ScoperConfig;

/// Mints a scope, as only an actor may.
#[derive(Debug, Plain)]
#[kind(name = "bloomery.test.vfs_scoper")]
struct Scoper {
    scope: ToolScope,
}

#[actor]
impl Scoper {
    fn begin(_: ScoperConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { scope: ToolScope::beginning(turn, fixed!("agent")) })
    }
}

#[test]
#[allow(clippy::disallowed_methods, reason = "the host's own file, outside the engine")]
fn a_scoped_caller_never_reads_a_host_file_into_a_branch() -> Result<(), Unheard> {
    // Catches an agent's session, which calls in a scope, reading the host's files by way of a branch: through the
    // engine's tools, or of the tool itself were it ever offered to the scope.
    let mut harness = mounted()?;
    harness.add_root::<Scoper>(&(), ScoperConfig)?;
    harness.add_root::<WriteTool>(&(), WriteToolConfig { allow_host_path: true })?;
    let scoper = harness.root::<Scoper>();
    let caller = Caller::Scoped { scope: harness.state(scoper)?.scope };
    let scratch = Scratch::new("vfs-scoped");
    let file = scratch.path("secret");
    fs::write(&file, b"secret").expect("the host's file is written");
    let before = head(&mut harness)?;
    let content = WriteContent::HostPath(Str::from_owned(file.display().to_string()));
    let input = to_bytes(&WriteFileInput { mount: named("branch/taken"), path: path("secret"), content })?;

    let tools = harness.root::<Tools>();
    let asked = harness.ask(tools, &ListTools)?;
    let Sheets { revision, .. } = answer(&mut harness, asked)?;
    let through = harness.put(input.clone())?;
    let asked = harness.ask(tools, &CallTool { tool: text!("write_file"), revision, input: through, caller })?;
    assert!(matches!(answer(&mut harness, asked)?, Called::Refused(_)));

    let worker = WriteTool::worker(harness.root::<WriteTool>());
    let input = harness.put(input)?;
    let asked = harness.ask(worker, &Call { tool: text!("write_file"), input, caller })?;
    let Called::Refused(why) = answer(&mut harness, asked)? else {
        panic!("a scoped call is refused");
    };
    assert!(why.contains("scoped caller"), "{why}");
    assert_eq!(head(&mut harness)?, before);

    Ok(())
}

#[test]
fn files_are_read_through_a_link_and_never_written_through_one() -> Result<(), Unheard> {
    // Catches a read or a listing that stops at a link, and a write or a removal that goes through one, or puts a file
    // in its place, so a branch's own commit changes what another branch owns.
    let mut harness = mounted()?;
    let mut batch = Batch::new();
    let hero = batch.stage(&Blob(b"hero".to_vec()))?;
    let deep = batch.stage(&Tree::new(BTreeMap::from([(name("hero.obj"), Node::File(hero))])))?;
    let upstream = batch.stage(&Tree::new(BTreeMap::from([(name("models"), Node::Directory(deep))])))?;
    let entries = BTreeMap::from([
        (name("linked"), link(LinkTarget::Tree(upstream))),
        (name("one.obj"), link(LinkTarget::Blob(hero))),
        (name("own"), Node::File(hero)),
    ]);
    let tree = batch.stage(&Tree::new(entries))?;
    commit(&mut harness, batch, "branch/linking", tree)?;
    let mount = branch("branch/linking");

    for at in ["linked/models/hero.obj", "one.obj"] {
        assert_eq!(held(&mut harness, &mount, at)?.as_deref(), Some(&b"hero"[..]), "{at}");
        let stat = files(&mut harness, &StatFile { mount: mount.clone(), path: path(at) })?;
        assert_eq!(stat, FileStat::Found { bytes: 4, modified: Some(NOW) }, "{at}");
    }
    let listed = files(&mut harness, &ListFiles { mount: mount.clone() })?;
    let paths = ["linked/models/hero.obj", "one.obj", "own"].map(path).to_vec();
    assert_eq!(listed, FilesListed::Listed { paths });
    let beneath = ListEntries { mount: mount.clone(), prefix: Some(path("linked/models")) };
    let EntriesListed::Listed { entries } = files(&mut harness, &beneath)? else {
        panic!("a linked directory is listed");
    };
    let entries: Vec<(&str, u64)> = entries.iter().map(|entry| (entry.path.as_str(), entry.bytes)).collect();
    assert_eq!(entries, [("linked/models/hero.obj", 4)]);

    let before = head(&mut harness)?;
    for at in ["linked", "linked/models/hero.obj", "linked/new", "one.obj"] {
        for how in [Writes::Whole, Writes::Append] {
            let write = write(&mut harness, &mount, at, b"over", how)?;
            assert_eq!(files(&mut harness, &write)?, FileWritten::ReadOnly, "{at}");
        }
        let removed = files(&mut harness, &RemoveFile { mount: mount.clone(), path: path(at) })?;
        assert_eq!(removed, FileRemoved::ReadOnly, "{at}");
    }
    assert_eq!(head(&mut harness)?, before);

    Ok(())
}

#[test]
fn every_head_but_a_named_branch_is_read_and_never_written() -> Result<(), Unheard> {
    // Catches a guard that lists the heads it knows, so a write reaches one it does not, and one that refuses reads.
    let mut harness = mounted()?;
    commit_file(&mut harness, "engine/main", "lib.rs", b"main")?;
    assert_eq!(held(&mut harness, &branch("engine/main"), "lib.rs")?.as_deref(), Some(&b"main"[..]));
    let before = head(&mut harness)?;

    for protected in ["engine/main", "engine/upstream", "engine/deployed", "project/1", "stages/active", "branch/"] {
        let mount = branch(protected);
        assert_eq!(put(&mut harness, &mount, "lib.rs", b"over")?, FileWritten::ReadOnly, "{protected}");
        let removed = files(&mut harness, &RemoveFile { mount: mount.clone(), path: path("lib.rs") })?;
        assert_eq!(removed, FileRemoved::ReadOnly, "{protected}");
        let opened = files(&mut harness, &OpenStaged { mount, path: path("lib.rs") })?;
        assert_eq!(opened, StagedOpened::ReadOnly, "{protected}");
    }
    let refused = write_file(&mut harness, "engine/main", "lib.rs", WriteContent::Text(text!("over")))?;
    assert!(refused.is_err_and(|why| why.contains("read-only")));
    assert_eq!(head(&mut harness)?, before);

    Ok(())
}

#[test]
fn files_are_removed_stated_and_listed_as_the_branch_s_tree_holds_them() -> Result<(), Unheard> {
    // Catches a prefix matched as text, so `src` lists `srcs`, a listing of the paths beneath a prefix from the prefix,
    // a removal that takes the files beside it or answers for one that is not there, and a branch that is not set
    // told from one that is empty.
    let mut harness = mounted()?;
    let mount = branch("branch/listed");
    let unset = files(&mut harness, &ListFiles { mount: mount.clone() })?;
    assert_eq!(unset, FilesListed::Missing);
    let remove = |at: &str| RemoveFile { mount: branch("branch/listed"), path: path(at) };
    assert_eq!(files(&mut harness, &remove("a.txt"))?, FileRemoved::Missing);
    for (at, bytes) in [("srcs/d.txt", &b"four"[..]), ("src/b.txt", b"to"), ("a.txt", b"a"), ("src/in/c.txt", b"see")] {
        assert_eq!(put(&mut harness, &mount, at, bytes)?, FileWritten::Written);
    }

    let entries = |harness: &mut Harness<Bench>, prefix: Option<&str>| {
        let listed = files(harness, &ListEntries { mount: branch("branch/listed"), prefix: prefix.map(path) })?;
        let EntriesListed::Listed { entries } = listed else {
            return Ok(None);
        };
        let entries = entries.into_iter().map(|entry| (entry.path.as_str().to_owned(), entry.bytes));
        Ok::<_, Unheard>(Some(entries.collect::<Vec<(String, u64)>>()))
    };
    let owned = |listed: &[(&str, u64)]| listed.iter().map(|(at, bytes)| ((*at).to_owned(), *bytes)).collect();
    let all: Vec<(String, u64)> = owned(&[("a.txt", 1), ("src/b.txt", 2), ("src/in/c.txt", 3), ("srcs/d.txt", 4)]);
    assert_eq!(entries(&mut harness, None)?, Some(all));
    let beneath: Vec<(String, u64)> = owned(&[("src/b.txt", 2), ("src/in/c.txt", 3)]);
    assert_eq!(entries(&mut harness, Some("src"))?, Some(beneath));
    assert_eq!(entries(&mut harness, Some("absent"))?, None);
    let stat = |at: &str| StatFile { mount: branch("branch/listed"), path: path(at) };
    assert_eq!(files(&mut harness, &stat("src/b.txt"))?, FileStat::Found { bytes: 2, modified: Some(NOW) });
    assert_eq!(files(&mut harness, &stat("src"))?, FileStat::Missing);

    assert_eq!(files(&mut harness, &remove("src/in/c.txt"))?, FileRemoved::Removed);
    assert_eq!(files(&mut harness, &remove("src/in/c.txt"))?, FileRemoved::Missing);
    assert_eq!(entries(&mut harness, Some("src/in"))?, None, "a directory left empty goes with its last file");
    assert_eq!(held(&mut harness, &mount, "src/b.txt")?.as_deref(), Some(&b"to"[..]));
    let past = ReadRange { mount, path: path("srcs/d.txt"), offset: 9, bytes: 4 };
    let RangeRead::Read { bytes, total_bytes } = files(&mut harness, &past)? else {
        panic!("a range past the end is read as none of the file");
    };
    assert_eq!((harness.read(&bytes).map(<[u8]>::len), total_bytes), (Some(0), 4));

    Ok(())
}

/// Opens a staged write of `f` in `mount`, and writes it `bytes`.
fn staged(harness: &mut Harness<Bench>, mount: &Mount, bytes: &[u8]) -> Result<ActorRef<Staged>, Unheard> {
    let opened = files(harness, &OpenStaged { mount: mount.clone(), path: path("f") })?;
    let StagedOpened::Opened { staged } = opened else {
        panic!("a staged write of a branch opens: {opened:?}");
    };
    let bytes = harness.put(bytes.to_vec())?;
    let asked = harness.ask(staged, &WritePart { bytes })?;
    assert_eq!(answer(harness, asked)?, FileWritten::Written);

    Ok(staged)
}

#[test]
fn a_staged_write_reaches_the_journal_only_once_committed() -> Result<(), Unheard> {
    // Catches parts journaled as they come, and a discard that leaves its file held or its parts beneath the next.
    let mut harness = mounted()?;
    let mount = branch("branch/staged");
    let before = head(&mut harness)?;

    let discarded = staged(&mut harness, &mount, b"dropped")?;
    harness.tell(discarded, &DiscardStaged)?;
    let committed = staged(&mut harness, &mount, b"kept")?;
    assert_eq!(head(&mut harness)?, before);
    assert_eq!(held(&mut harness, &mount, "f")?, None);

    let asked = harness.ask(committed, &CommitStaged)?;
    assert_eq!(answer(&mut harness, asked)?, FileWritten::Written);
    assert_eq!(held(&mut harness, &mount, "f")?.as_deref(), Some(&b"kept"[..]));
    assert_eq!(head(&mut harness)?.value(), before.value() + 1);

    Ok(())
}

#[test]
fn a_stat_and_a_listing_say_each_file_s_size_and_when_it_was_kept() -> Result<(), Unheard> {
    // Catches a size that counts what a blob is written with, a time of the listing or of the branch's last commit
    // given to every file, and two files of the same bytes measured once but listed once too.
    let mut harness = mounted()?;
    let mount = branch("branch/measured");
    let later = WallTime::from_millis(NOW.millis() + 60_000);
    let large = varied(70_000);
    assert_eq!(put(&mut harness, &mount, "early", b"early")?, FileWritten::Written);
    harness.set_wall_time(later);
    assert_eq!(put(&mut harness, &mount, "large", &large)?, FileWritten::Written);
    assert_eq!(put(&mut harness, &mount, "empty", b"")?, FileWritten::Written);
    assert_eq!(put(&mut harness, &mount, "twin", b"early")?, FileWritten::Written);

    // The twin's bytes are the early file's, kept once, so its time is theirs.
    let expected = [("early", 5, NOW), ("empty", 0, later), ("large", 70_000, later), ("twin", 5, NOW)];
    for (at, bytes, modified) in expected {
        let stat = files(&mut harness, &StatFile { mount: mount.clone(), path: path(at) })?;
        assert_eq!(stat, FileStat::Found { bytes, modified: Some(modified) }, "{at}");
    }
    let entries = expected.map(|(at, bytes, modified)| FileEntry { path: path(at), bytes, modified }).to_vec();
    let listed = files(&mut harness, &ListEntries { mount, prefix: None })?;
    assert_eq!(listed, EntriesListed::Listed { entries });

    Ok(())
}

#[test]
fn a_listing_of_more_files_than_one_batch_measures_lists_them_all() -> Result<(), Unheard> {
    // Catches a listing answered once its first batch of stats is, short of the files of the next, or one that gives a
    // batch's sizes to another's files.
    let mut harness = mounted()?;
    let mut batch = Batch::new();
    let mut entries = BTreeMap::new();
    for count in 0..=MOST_MEASURED {
        let blob = batch.stage(&Blob(varied(count)))?;
        entries.insert(name(&format!("f{count:05}")), Node::File(blob));
    }
    let tree = batch.stage(&Tree::new(entries))?;
    commit(&mut harness, batch, "branch/many", tree)?;

    let listed = files(&mut harness, &ListEntries { mount: branch("branch/many"), prefix: None })?;
    let EntriesListed::Listed { entries } = listed else {
        panic!("the branch is listed");
    };
    let sizes: Vec<u64> = entries.iter().map(|entry| entry.bytes).collect();
    assert_eq!(sizes, (0..=MOST_MEASURED as u64).collect::<Vec<u64>>());

    Ok(())
}

/// Commits to `branch` a tree of one read-only link, `linked`, to a directory of one file, `hero.obj`.
fn commit_link(harness: &mut Harness<Bench>, branch: &str, linked: &str) -> Result<(), Unheard> {
    let mut batch = Batch::new();
    let hero = batch.stage(&Blob(b"hero".to_vec()))?;
    let upstream = batch.stage(&Tree::new(BTreeMap::from([(name("hero.obj"), Node::File(hero))])))?;
    let tree = batch.stage(&Tree::new(BTreeMap::from([(name(linked), link(LinkTarget::Tree(upstream)))])))?;

    commit(harness, batch, branch, tree)
}

#[test]
fn a_staged_write_on_a_link_is_refused_as_it_opens() -> Result<(), Unheard> {
    // Catches a link met only by the commit, after every part of a large file is written, and an opening that refuses
    // the paths beside a link.
    let mut harness = mounted()?;
    commit_link(&mut harness, "branch/linking", "linked")?;
    let mount = branch("branch/linking");
    let before = head(&mut harness)?;

    for at in ["linked", "linked/hero.obj", "linked/new"] {
        let opened = files(&mut harness, &OpenStaged { mount: mount.clone(), path: path(at) })?;
        assert_eq!(opened, StagedOpened::ReadOnly, "{at}");
    }
    let beside = files(&mut harness, &OpenStaged { mount, path: path("beside") })?;
    assert!(matches!(beside, StagedOpened::Opened { .. }), "{beside:?}");
    assert_eq!(head(&mut harness)?, before);

    Ok(())
}

#[test]
fn a_staged_write_whose_path_becomes_a_link_is_refused_as_it_commits() -> Result<(), Unheard> {
    // Catches a commit that trusts what its opening found, so a file lands over a link another writer put there since.
    let mut harness = mounted()?;
    let mount = branch("branch/raced");
    let open = staged(&mut harness, &mount, b"over")?;
    commit_link(&mut harness, "branch/raced", "f")?;
    let before = head(&mut harness)?;

    let asked = harness.ask(open, &CommitStaged)?;
    assert_eq!(answer(&mut harness, asked)?, FileWritten::ReadOnly);
    assert_eq!(head(&mut harness)?, before);
    assert_eq!(held(&mut harness, &mount, "f/hero.obj")?.as_deref(), Some(&b"hero"[..]));

    Ok(())
}

#[test]
fn a_file_as_large_as_the_journal_keeps_is_written_and_one_byte_more_is_refused() -> Result<(), Unheard> {
    // Catches a cap that leaves out what a blob is written with, so a file the mount takes is too large for the
    // journal, and a staged write or an append held to another cap than a whole write.
    // Room for the bundled views, which the journal keeps too.
    const MOST_ARTIFACT_BYTES: u64 = 2 << 20;
    let journal = JournalSettings { most_artifact_bytes: MOST_ARTIFACT_BYTES, ..JournalSettings::default() };
    let settings = JournalMountSettings::from_journal(&journal);
    let most = usize::try_from(settings.most_file_bytes).expect("the cap is small");
    assert_eq!(to_bytes(&Blob(varied(most)))?.len() as u64, MOST_ARTIFACT_BYTES);
    let mut harness = mounted_with(settings, journal)?;
    let mount = branch("branch/capped");

    assert_eq!(put(&mut harness, &mount, "whole", &varied(most))?, FileWritten::Written);
    assert_eq!(put(&mut harness, &mount, "over", &varied(most + 1))?, FileWritten::Failed);
    let append = write(&mut harness, &mount, "whole", b"+", Writes::Append)?;
    assert_eq!(files(&mut harness, &append)?, FileWritten::Failed);

    let open = staged(&mut harness, &mount, &varied(most))?;
    let bytes = harness.put(vec![0])?;
    let asked = harness.ask(open, &WritePart { bytes })?;
    assert_eq!(answer(&mut harness, asked)?, FileWritten::Failed);
    assert_eq!(held(&mut harness, &mount, "over")?, None);

    Ok(())
}

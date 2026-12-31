//! The file capability's tools, over `Files` and a [`MemoryMount`]: what an agent asks of a mount by its kind's name
//! reaches it, and what it is answered (ADR-0037, ADR-0039).

mod host;
mod mounts;
mod read;
mod write;

use super::*;
use crate::{
    Assets, FileMount, FileRead, Files, FilesConfig, MemoryFile, MemoryMount, MemoryMountConfig, Mount,
    MountCapabilities, ReadFile, RegisterMount, Save,
};
use aethereal_actor::{ActorRef, Answered, Beginning, Fault, ProtocolRef, Root, actor};
use aethereal_data::{Budget, FilePath, Json, Kind, KindName, Plain, Str, fixed, from_bytes, text, to_bytes};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Asked, Bench, Harness, Unheard};
use aethereal_tools::{Call, Caller, Tool, ToolScope, unfit_sheets};
use std::num::NonZeroUsize;

/// A budget for blobs that holds a file at the tools' limit, asked and answered, and less than the file a host path
/// test streams.
const ROOMY: usize = 5 << 18;
/// The most bytes one read of mail, or of an ask's context, may take: the engine's own default.
const READ_LIMIT: usize = 1 << 16;

/// A mount of the test's own: the files of one bucket.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.files.test.tool_bucket")]
struct BucketMount {
    bucket: Str,
}

/// The bucket named `bucket`, as `Files` is asked for it.
fn bucket(bucket: &'static str) -> Mount {
    let Ok(mount) = Mount::of(&BucketMount { bucket: Str::from_static(bucket) }) else {
        panic!("the test's bucket encodes");
    };

    mount
}

/// The mount of the kind `T` whose target is `params`, as an agent names it.
fn named<T: Kind>(params: Option<&str>) -> MountInput {
    MountInput { kind: T::NAME, params: params.map_or_else(Json::empty_object, json) }
}

/// The JSON `text` states.
fn json(text: &str) -> Json {
    let Ok(json) = Json::parse(text, &mut Budget::for_json(text)) else {
        panic!("the text is JSON: {text}");
    };

    json
}

/// The test's path `path`, which conforms.
fn checked(path: &str) -> FilePath {
    let Ok(path) = FilePath::parse(path) else {
        panic!("the test's path conforms");
    };

    path
}

/// An engine with nothing on it.
fn bare() -> Result<Harness<Bench>, Unheard> {
    Harness::bare(Engine::new(NonZeroUsize::MIN, READ_LIMIT, 0, ROOMY, 0).ready())
}

/// Adds `Files` to `harness`, serving the mounts every host has and buckets through `handler`.
fn serve(harness: &mut Harness<Bench>, handler: ProtocolRef<FileMount>) -> Result<(), Unheard> {
    let mut mounts = RegisterMount::built_in(handler);
    mounts.push(RegisterMount::of::<BucketMount>(MountCapabilities::WRITTEN, handler));

    harness.add_root::<Files>(&(), FilesConfig::new(mounts))
}

/// A harness running `Files` over a [`MemoryMount`] that holds `files` from the start, each a mount, a path in it, and
/// its bytes; and the tool `T`, made from `config`.
fn holding<T: Tool + Root>(
    config: T::Config,
    files: Vec<(Mount, &str, &[u8])>,
) -> Result<(Harness<Bench>, ActorRef<T>), Unheard> {
    let mut harness = bare()?;
    let mut held = MemoryMountConfig::default().serving::<BucketMount>(MountCapabilities::WRITTEN);
    for (mount, path, bytes) in files {
        let bytes = harness.put(bytes.to_vec())?;
        held = held.holding(MemoryFile { mount, path: checked(path), bytes });
    }
    harness.add_root::<MemoryMount>(&(), held)?;
    let handler = harness.root::<MemoryMount>().protocol();
    serve(&mut harness, handler)?;
    harness.add_root::<T>(&(), config)?;
    let tool = harness.root::<T>();

    Ok((harness, tool))
}

/// Asks `tool` the call `input`, as `caller` makes it.
fn call<T: Tool, I: Plain>(
    harness: &mut Harness<Bench>,
    tool: ActorRef<T>,
    input: &I,
    caller: Caller,
) -> Result<Asked<Called>, Unheard> {
    let Ok(bytes) = to_bytes(input) else {
        panic!("the test's input encodes");
    };
    let input = harness.put(bytes)?;
    let worker = T::worker(tool);
    let Some(sheet) = T::sheets().into_iter().next() else {
        panic!("the tool has a sheet");
    };

    harness.ask(worker, &Call { tool: sheet.name, input, caller })
}

/// What the call `asked` came to: its output, or why it was refused. Every blocking turn it waits on is run first.
fn outcome<O: Plain>(harness: &mut Harness<Bench>, asked: Asked<Called>) -> Result<Result<O, Str>, Unheard> {
    harness.settle_blocking();
    let output = match harness.answer(asked)? {
        Answered::Yes(Called::Output(output)) => output,
        Answered::Yes(Called::Refused(why)) => return Ok(Err(why)),
        other => panic!("a file tool answers an output or a refusal: {other:?}"),
    };
    let bytes = harness.read(&output).unwrap_or_default();
    let Ok(output) = from_bytes::<O>(bytes, &mut Budget::new(1 << 22)) else {
        panic!("the output is of its sheet's schema");
    };

    Ok(Ok(output))
}

/// Whether `outcome` is a refusal that says `why`.
fn is_refused<O>(outcome: &Result<O, Str>, why: &str) -> bool {
    outcome.as_ref().is_err_and(|refusal| refusal.contains(why))
}

/// The bytes of the file at `path` in `mount`, read through `Files`: none when it is missing.
fn held(harness: &mut Harness<Bench>, mount: Mount, path: &str) -> Result<Option<Vec<u8>>, Unheard> {
    let files = harness.root::<Files>();
    let asked = harness.ask(files, &ReadFile { mount, path: checked(path) })?;
    let found = match harness.answer(asked)? {
        Answered::Yes(FileRead::Read { bytes }) => harness.read(&bytes).map(<[u8]>::to_vec),
        Answered::Yes(FileRead::Missing) => None,
        _ => panic!("the file is read, or missing"),
    };

    Ok(found)
}

/// What [`Scoper`] is made from: nothing.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.test.scoper_config")]
struct ScoperConfig;

/// Mints a scope, as only an actor may.
#[derive(Debug, Plain)]
#[kind(name = "aether.files.test.scoper")]
struct Scoper {
    scope: ToolScope,
}

#[actor]
impl Scoper {
    fn begin(_: ScoperConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { scope: ToolScope::beginning(turn, fixed!("run")) })
    }
}

/// A caller placed in a scope.
fn scoped(harness: &mut Harness<Bench>) -> Result<Caller, Unheard> {
    harness.add_root::<Scoper>(&(), ScoperConfig)?;
    let scoper = harness.root::<Scoper>();
    let scope = harness.state(scoper)?.scope;

    Ok(Caller::Scoped { scope })
}

#[test]
fn every_sheet_is_fit_to_offer() {
    // Catches a flag that fits no field of its input, and a list no limit bounds (ADR-0037). The mounts listed are
    // those the program registered, few and fixed by it.
    let sheets = [ReadTool::sheets(), WriteTool::sheets(), ListMountsTool::sheets()].concat();

    assert_eq!(unfit_sheets(&sheets, &["list_mounts"]), []);
}

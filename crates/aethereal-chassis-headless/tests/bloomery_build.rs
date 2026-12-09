//! The build driver live, over the journal and the WASI root on the native host (ADR-0071): stand-in `analyse`,
//! `emit`, and `link` programs, written here as text, read each input and answer with framed Sabi results, so a build
//! runs, memoizes, fails, and recovers its memo exactly as it would over Sabi's own programs. The last test, ignored
//! unless asked for, builds a crate through Sabi's programs themselves.

#![cfg(not(target_arch = "wasm32"))]
#![allow(
    clippy::disallowed_methods,
    reason = "the tests lay out their journal's directory and read the Sabi toolchain they are pointed at"
)]

use aethereal_actor::Answered;
use aethereal_bloomery_build::sabi::{from_sabi, library_set};
use aethereal_bloomery_build::{
    BaseLayer, BuildCompleted, BuildDriver, BuildDriverSettings, BuildFailed, BuildGraph, BuildRequested, BuildStage,
    CrateDep, CrateNode, CrateType, DepTarget, PrebuiltLibrary, SabiBlob, SabiToolchain, StepCompleted,
};
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Entry, GetHead, HeadIs, Journal, JournalSettings,
    ReadArtifact, ReadEntries, Ref, Seq,
};
use aethereal_bloomery_tree::{Name, Node, Tree, TreePath};
use aethereal_chassis_headless::Headless;
use aethereal_data::{Budget, Kind, KindId, Plain, Str, from_bytes, text, to_bytes};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Host};
use aethereal_wasi::{Wasi, WasiSettings};
use sabi_contracts::{
    AnalyseOutcome, AnalyseResult, Blob as SabiBytes, CrateMetadata, Diagnostics, EmitOutcome, EmitResult, LibrarySet,
    LinkDirectives, LinkOutcome, LinkResult, Module, Object, Ref as SabiRef, UnitIr, citations, frame, reference,
    unframe,
};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs, process};

/// The functions every stand-in program is written over: it opens files beneath the preopened `/`, descriptor 3,
/// reads, writes, finds bytes among bytes, and exits.
const PRELUDE: &str = r#"
  (import "wasi_snapshot_preview1" "path_open"
    (func $path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_read" (func $fd_read (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))

  ;; Opens `len` bytes of path at `path` with `oflags` and `rights`; traps when the open fails.
  (func $open (param $path i32) (param $len i32) (param $oflags i32) (param $rights i64) (result i32)
    (if (call $path_open (i32.const 3) (i32.const 0) (local.get $path) (local.get $len) (local.get $oflags)
          (local.get $rights) (i64.const 0) (i32.const 0) (i32.const 16))
      (then unreachable))
    (i32.load (i32.const 16)))
  (func $reading (param $path i32) (param $len i32) (result i32)
    (call $open (local.get $path) (local.get $len) (i32.const 0) (i64.const 2)))
  (func $creating (param $path i32) (param $len i32) (result i32)
    (call $open (local.get $path) (local.get $len) (i32.const 1) (i64.const 64)))
  ;; Reads until `fd` ends or `len` bytes are read into `buffer`, and answers how many it read.
  (func $read (param $fd i32) (param $buffer i32) (param $len i32) (result i32)
    (local $read i32) (local $got i32)
    (loop $more
      (i32.store (i32.const 0) (i32.add (local.get $buffer) (local.get $read)))
      (i32.store (i32.const 4) (i32.sub (local.get $len) (local.get $read)))
      (if (call $fd_read (local.get $fd) (i32.const 0) (i32.const 1) (i32.const 8)) (then unreachable))
      (local.set $got (i32.load (i32.const 8)))
      (local.set $read (i32.add (local.get $read) (local.get $got)))
      (br_if $more (i32.and (i32.ne (local.get $got) (i32.const 0)) (i32.lt_u (local.get $read) (local.get $len)))))
    (local.get $read))
  (func $write (param $fd i32) (param $buffer i32) (param $len i32)
    (i32.store (i32.const 0) (local.get $buffer))
    (i32.store (i32.const 4) (local.get $len))
    (if (call $fd_write (local.get $fd) (i32.const 0) (i32.const 1) (i32.const 8)) (then unreachable)))
  ;; Whether the `len` bytes at `needle` are among the `length` bytes at `hay`.
  (func $contains (param $hay i32) (param $length i32) (param $needle i32) (param $len i32) (result i32)
    (local $at i32) (local $i i32)
    (block $absent
      (loop $next
        (br_if $absent (i32.gt_u (i32.add (local.get $at) (local.get $len)) (local.get $length)))
        (local.set $i (i32.const 0))
        (block $differs
          (loop $byte
            (if (i32.eq (local.get $i) (local.get $len)) (then (return (i32.const 1))))
            (br_if $differs
              (i32.ne (i32.load8_u (i32.add (local.get $hay) (i32.add (local.get $at) (local.get $i))))
                      (i32.load8_u (i32.add (local.get $needle) (local.get $i)))))
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $byte)))
        (local.set $at (i32.add (local.get $at) (i32.const 1)))
        (br $next)))
    (i32.const 0))
"#;

/// The most bytes of input a stand-in program reads.
const INPUT_BYTES: u32 = 1 << 16;

/// The smallest module there is, which the stand-in `link` answers with.
const LINKED: &[u8] = b"\0asm\x01\0\0\0";

/// What a stand-in program answers an input holding `needle` with: its framed `result`, and the artifacts it stages.
struct Answer {
    needle: Vec<u8>,
    result: Vec<u8>,
    staged: Vec<Vec<u8>>,
}

/// The artifacts an answer stages, each once, as it frames them.
#[derive(Default)]
struct Staging(BTreeMap<sabi_contracts::Digest, Vec<u8>>);

impl Staging {
    /// Frames and stages `value`, and answers with its reference.
    fn stage<K: sabi_contracts::Kind>(&mut self, value: &K) -> SabiRef<K> {
        let Ok(framed) = frame(value) else {
            panic!("a stand-in's artifact frames");
        };
        let staged = reference::<K>(&framed);
        self.0.insert(staged.digest(), framed);
        staged
    }

    /// The answer to an input holding `needle` of `result`, with what this staged.
    fn answer<K: sabi_contracts::Kind>(self, needle: &[u8], result: &K) -> Answer {
        let Ok(result) = frame(result) else {
            panic!("a stand-in's result frames");
        };
        Answer { needle: needle.to_vec(), result, staged: self.0.into_values().collect() }
    }
}

/// A program that reads `/in/input` and answers with the first of `answers` whose needle it holds, exiting 1 when
/// it holds none.
fn program(answers: &[Answer]) -> Vec<u8> {
    let mut data: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut at = 64_u32;
    let mut place = |bytes: &[u8]| {
        let placed = (at, u32::try_from(bytes.len()).unwrap_or(u32::MAX));
        data.push((at, bytes.to_vec()));
        at += placed.1.next_multiple_of(8);
        placed
    };
    let input = place(b"in/input");
    let result = place(b"out/result");
    let mut cases = String::new();
    for answer in answers {
        let needle = place(&answer.needle);
        let framed = place(&answer.result);
        let _ = write!(
            cases,
            "(if (call $contains (global.get $buffer) (local.get $read) (i32.const {}) (i32.const {}))
              (then
                (call $write (call $creating (i32.const {}) (i32.const {})) (i32.const {}) (i32.const {}))",
            needle.0, needle.1, result.0, result.1, framed.0, framed.1,
        );
        for staged in &answer.staged {
            let path = place(format!("out/staged/{}", sabi_contracts::Digest::of(staged)).as_bytes());
            let bytes = place(staged);
            let _ = write!(
                cases,
                "(call $write (call $creating (i32.const {}) (i32.const {})) (i32.const {}) (i32.const {}))",
                path.0, path.1, bytes.0, bytes.1,
            );
        }
        cases.push_str("(return)))\n");
    }
    let buffer = at;
    let pages = (buffer + INPUT_BYTES).div_ceil(1 << 16) + 1;

    let mut text = format!("(module {PRELUDE}\n  (memory (export \"memory\") {pages})\n");
    let _ = writeln!(text, "  (global $buffer i32 (i32.const {buffer}))");
    for (at, bytes) in &data {
        let _ = write!(text, "  (data (i32.const {at}) \"");
        for byte in bytes {
            let _ = write!(text, "\\{byte:02x}");
        }
        text.push_str("\")\n");
    }
    let _ = writeln!(
        text,
        "  (func (export \"_start\") (local $read i32)
          (local.set $read (call $read (call $reading (i32.const {}) (i32.const {})) (global.get $buffer) (i32.const {INPUT_BYTES})))
          {cases}
          (call $proc_exit (i32.const 1)))
        )",
        input.0, input.1,
    );

    match wat::parse_str(&text) {
        Ok(wasm) => wasm,
        Err(error) => panic!("a stand-in program's text parses: {error}"),
    }
}

/// Diagnostics of each rendered text, as rustc writes them, each a JSON item.
fn diagnostics(rendered: &[&str]) -> Diagnostics {
    let items = rendered.iter().map(|text| format!("{{\"rendered\":{}}}", json_string(text))).collect();
    Diagnostics { items }
}

/// `text` as a JSON string.
fn json_string(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars() {
        match character {
            '\n' => quoted.push_str("\\n"),
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            other => quoted.push(other),
        }
    }
    quoted.push('"');
    quoted
}

/// A unit of no code named `name`.
fn unit(name: &str) -> UnitIr {
    UnitIr {
        name: name.to_owned(),
        target: String::from("wasm32-unknown-unknown"),
        cranelift_version: String::new(),
        flags: BTreeMap::new(),
        symbols: Vec::new(),
        functions: Vec::new(),
        data: Vec::new(),
        source_files: Vec::new(),
        source_locations: Vec::new(),
        debug: None,
    }
}

/// `analyse`'s answer to the crate rooted at `root`: compiled as `crate_type` to `units`, linking the libraries at
/// `linked`, warned of `warning`.
fn analysed(root: &str, crate_type: &str, units: &[&str], linked: Vec<u32>, warning: &str) -> Answer {
    let mut staging = Staging::default();
    let empty = staging.stage(&SabiBytes(Vec::new()));
    let result = AnalyseResult {
        diagnostics: staging.stage(&diagnostics(&[warning])),
        outcome: AnalyseOutcome::Compiled {
            metadata: staging.stage(&CrateMetadata(root.as_bytes().to_vec())),
            units: units.iter().map(|name| staging.stage(&unit(name))).collect(),
            link: LinkDirectives {
                exported_symbols: Vec::new(),
                link_args: Vec::new(),
                native_libraries: Vec::new(),
                linker_lints: Vec::new(),
            },
            crate_types: vec![crate_type.to_owned()],
            linked_libraries: linked,
        },
        standard_output: empty,
        standard_error: empty,
        outputs: Vec::new(),
    };

    staging.answer(root.as_bytes(), &result)
}

/// `analyse`'s answer to the crate rooted at `root`: failed, as `error` says.
fn refused(root: &str, error: &str) -> Answer {
    let mut staging = Staging::default();
    let empty = staging.stage(&SabiBytes(Vec::new()));
    let result = AnalyseResult {
        diagnostics: staging.stage(&diagnostics(&[error])),
        outcome: AnalyseOutcome::Failed {},
        standard_output: empty,
        standard_error: empty,
        outputs: Vec::new(),
    };

    staging.answer(root.as_bytes(), &result)
}

/// `emit`'s answer to the unit named `name`: an object of its name.
fn emitted(name: &str) -> Answer {
    let mut staging = Staging::default();
    let object = staging.stage(&Object(name.as_bytes().to_vec()));

    staging.answer(name.as_bytes(), &EmitResult { outcome: EmitOutcome::Emitted { object } })
}

/// `link`'s answer to any input: the smallest module.
fn linked() -> Answer {
    let mut staging = Staging::default();
    let result = LinkResult {
        diagnostics: staging.stage(&diagnostics(&[])),
        outcome: LinkOutcome::Linked { module: staging.stage(&Module(LINKED.to_vec())) },
        standard_output: staging.stage(&SabiBytes(Vec::new())),
    };

    staging.answer(b"", &result)
}

/// The stand-in programs: `lib_a`, rooted at `src/lib.rs`, an rlib of two units; `app`, rooted at `src/app.rs`, a
/// cdylib of two units linking `lib_a`; and `broken`, rooted at `src/broken.rs`, which fails.
struct Programs {
    analyse: Vec<u8>,
    emit: Vec<u8>,
    link: Vec<u8>,
}

impl Programs {
    fn new() -> Self {
        Self {
            analyse: program(&[
                analysed("src/lib.rs", "rlib", &["lib_a.cgu-0", "lib_a.cgu-1"], Vec::new(), "warning: lib_a\n"),
                analysed("src/app.rs", "cdylib", &["app.cgu-0", "app.cgu-1"], vec![0], "warning: app\n"),
                refused("src/broken.rs", "error[E0425]: cannot find value `x` in this scope\n"),
            ]),
            emit: program(&[
                emitted("lib_a.cgu-0"),
                emitted("lib_a.cgu-1"),
                emitted("app.cgu-0"),
                emitted("app.cgu-1"),
            ]),
            link: program(&[linked()]),
        }
    }
}

/// A directory for one test, named for it, removed when dropped: the journal is kept beneath `journal/`.
struct Dir(PathBuf);

impl Dir {
    fn new(test: &str) -> Self {
        let root = env::temp_dir().join(format!("aethereal-bloomery-build-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&root);

        Self(root)
    }

    fn settings(&self) -> JournalSettings {
        JournalSettings {
            root: self.0.join("journal").display().to_string(),
            most_artifact_bytes: 1 << 28,
            most_batch_events: 64,
            most_read_entries: 64,
            ..JournalSettings::default()
        }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A program of the journal, kept in `dir`, the WASI root, and the build driver, built and started.
fn engine(dir: &Dir) -> Result<Harness<Headless>, Unheard> {
    let wasi = WasiSettings { memory_limit_bytes: 4 << 30, ..WasiSettings::default() };
    let driver = BuildDriverSettings { most_concurrent_steps: 4, ..BuildDriverSettings::default() };
    Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 28, blob_bytes: 1 << 30, ..EngineSettings::default() })
            .root_with::<Journal>(dir.settings())
            .root_with::<Wasi>(wasi)
            .root_with::<BuildDriver>(driver),
    )
}

/// The log's head.
fn head(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(asked)? else {
        panic!("the journal answers its head");
    };

    Ok(head)
}

/// Appends `batch` at the head, retrying as the driver appends beside it, and answers with its first entry's position.
fn commit(harness: &mut Harness<Headless>, batch: &Batch) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    loop {
        let expect_head = head(harness)?;
        let bytes = harness.put(to_bytes(batch)?)?;
        let asked = harness.ask(journal, &Append { expect_head, batch: bytes })?;
        let Answered::Yes(appended) = harness.answer(asked)? else {
            panic!("the journal answers every append");
        };
        match appended {
            Appended::Committed { first, .. } => return Ok(first),
            Appended::HeadMoved { .. } => {}
            refused => panic!("the journal commits the batch, not {refused:?}"),
        }
    }
}

/// Every entry of the log.
fn log(harness: &mut Harness<Headless>) -> Result<Vec<Entry>, Unheard> {
    let journal = harness.root::<Journal>();
    let mut entries: Vec<Entry> = Vec::new();
    loop {
        let since = entries.last().map_or(Seq::ZERO, |entry| entry.seq);
        let asked = harness.ask(journal, &ReadEntries { since, limit: 64 })?;
        let Answered::Yes(EntriesRead::Read { entries: page, .. }) = harness.answer(asked)? else {
            panic!("the journal reads its log");
        };
        let bytes = harness.read(&page).map(<[u8]>::to_vec).unwrap_or_default();
        let page = from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 28))?;
        if page.is_empty() {
            return Ok(entries);
        }
        entries.extend(page);
    }
}

/// The events of `K` in `entries`, each with its position and cause.
fn events<K: Kind + Plain>(entries: &[Entry]) -> Vec<(Seq, Cause, K)> {
    entries
        .iter()
        .filter(|entry| entry.kind_id == KindId::of::<K>())
        .filter_map(|entry| {
            let event = from_bytes::<K>(&entry.payload, &mut Budget::new(1 << 28)).ok()?;
            Some((entry.seq, entry.cause, event))
        })
        .collect()
}

/// The artifact `reference` names.
fn artifact<K: Kind + Plain>(harness: &mut Harness<Headless>, reference: Ref<K>) -> Result<K, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &ReadArtifact { digest: reference.digest() })?;
    let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(asked)? else {
        panic!("the journal keeps the artifact");
    };
    let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();

    Ok(from_bytes::<K>(&bytes, &mut Budget::new(1 << 28))?)
}

/// How the build at `build` ended, once it has.
enum Ended {
    Completed(BuildCompleted),
    Failed(BuildFailed),
}

/// How the build at `build` ended, and the steps it ran, once it ends.
fn ended(harness: &mut Harness<Headless>, build: Seq) -> Result<(Ended, Vec<StepCompleted>), Unheard> {
    let (ended, entries) = harness.wait_until(|harness| {
        let entries = log(harness)?;
        let completed = events::<BuildCompleted>(&entries).into_iter().find(|(_, _, event)| event.build == build);
        let failed = events::<BuildFailed>(&entries).into_iter().find(|(_, _, event)| event.build == build);
        let ended = match (completed, failed) {
            (Some((_, _, completed)), _) => Some(Ended::Completed(completed)),
            (None, Some((_, _, failed))) => Some(Ended::Failed(failed)),
            (None, None) => None,
        };

        Ok(ended.map(|ended| (ended, entries)))
    })?;
    let steps = events::<StepCompleted>(&entries)
        .into_iter()
        .filter(|(_, _, step)| step.build == build)
        .map(|(_, _, step)| step)
        .collect();

    Ok((ended, steps))
}

/// How the build at `build` completed, and the steps it ran; panics if it failed.
fn completed(harness: &mut Harness<Headless>, build: Seq) -> Result<(BuildCompleted, Vec<StepCompleted>), Unheard> {
    match ended(harness, build)? {
        (Ended::Completed(completed), steps) => Ok((completed, steps)),
        (Ended::Failed(failed), _) => panic!("the build completes, but it failed: {failed:?}"),
    }
}

/// Stages a tree of `files`, each a path and its bytes, into `batch`.
fn tree(batch: &mut Batch, files: &[(&str, &[u8])]) -> Ref<Tree> {
    // Each directory's entries, by its path; its subdirectories are added as they are staged, deepest first.
    let mut directories: BTreeMap<Vec<String>, BTreeMap<Name, Node>> = BTreeMap::new();
    directories.insert(Vec::new(), BTreeMap::new());
    for (path, bytes) in files {
        let segments: Vec<String> = path.split('/').map(str::to_owned).collect();
        let Some((file, parents)) = segments.split_last() else {
            panic!("{path} has a name");
        };
        for depth in 0..=parents.len() {
            directories.entry(parents[..depth].to_vec()).or_default();
        }
        let Ok(blob) = batch.stage(&Blob(bytes.to_vec())) else {
            panic!("a file stages");
        };
        let entries = directories.entry(parents.to_vec()).or_default();
        entries.insert(name(file), Node::File(blob));
    }
    let mut paths: Vec<Vec<String>> = directories.keys().cloned().collect();
    paths.sort_by_key(|path| Reverse(path.len()));
    for path in paths {
        let Some((last, parent)) = path.split_last() else {
            continue;
        };
        let entries = directories.remove(&path).unwrap_or_default();
        let Ok(staged) = batch.stage(&Tree::new(entries)) else {
            panic!("a directory stages");
        };
        directories.entry(parent.to_vec()).or_default().insert(name(last), Node::Directory(staged));
    }
    let Ok(root) = batch.stage(&Tree::new(directories.remove(&Vec::new()).unwrap_or_default())) else {
        panic!("the tree stages");
    };

    root
}

fn name(text: &str) -> Name {
    let Ok(name) = Name::parse(text) else {
        panic!("{text:?} is a name");
    };
    name
}

fn path(text: &str) -> TreePath {
    let Ok(path) = TreePath::parse(text) else {
        panic!("{text:?} is a path");
    };
    path
}

/// A crate `name` of `crate_type`, its sources beneath the directory of its name, rooted at `root`, depending on each
/// workspace crate of `deps` under its own name.
fn node(name: &'static str, crate_type: CrateType, root: &str, deps: &[&'static str]) -> CrateNode {
    CrateNode {
        name: Str::from_static(name),
        crate_type,
        edition: text!("2021"),
        source_root: Some(path(name)),
        root_file: path(root),
        cfgs: Vec::new(),
        env: Vec::new(),
        deps: deps
            .iter()
            .map(|dep| CrateDep {
                extern_name: Str::from_static(dep),
                target: DepTarget::Workspace(Str::from_static(dep)),
            })
            .collect(),
        extra_args: Vec::new(),
    }
}

/// What a request builds: its target, its programs, its base layer, and its crates.
struct Request<'a> {
    target: &'static str,
    analyse: &'a [u8],
    emit: &'a [u8],
    link: &'a [u8],
    base: BaseLayer,
    base_blobs: Vec<Vec<u8>>,
    crates: Vec<CrateNode>,
    files: Vec<(&'a str, &'a [u8])>,
}

impl<'a> Request<'a> {
    /// `target` of `crates` over `files`, by the stand-in `programs`, against no base.
    fn of(
        programs: &'a Programs,
        target: &'static str,
        crates: Vec<CrateNode>,
        files: Vec<(&'a str, &'a [u8])>,
    ) -> Self {
        let base = BaseLayer {
            triple: text!("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            artifacts: Vec::new(),
        };
        Self {
            target,
            analyse: &programs.analyse,
            emit: &programs.emit,
            link: &programs.link,
            base,
            base_blobs: Vec::new(),
            crates,
            files,
        }
    }

    /// Journals it, and answers with the build's position.
    fn commit(&self, harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
        let mut batch = Batch::new();
        for bytes in &self.base_blobs {
            batch.stage(&Blob(bytes.clone()))?;
        }
        let toolchain = SabiToolchain {
            analyse: batch.stage(&Blob(self.analyse.to_vec()))?,
            emit: batch.stage(&Blob(self.emit.to_vec()))?,
            link: batch.stage(&Blob(self.link.to_vec()))?,
        };
        let graph = BuildGraph { target: Str::from_static(self.target), crates: self.crates.clone() };
        let requested = BuildRequested {
            target: Str::from_static(self.target),
            tree: tree(&mut batch, &self.files),
            toolchain: batch.stage(&toolchain)?,
            base: batch.stage(&self.base)?,
            graph: batch.stage(&graph)?,
        };
        batch.event(&requested, Cause::Seed)?;

        commit(harness, &batch)
    }
}

/// `lib_a`, an rlib, and `app`, a cdylib depending on it, over `app_source` as `app`'s root.
fn two_crates<'a>(programs: &'a Programs, app_source: &'a [u8]) -> Request<'a> {
    Request::of(
        programs,
        "app",
        vec![
            node("lib_a", CrateType::Rlib, "src/lib.rs", &[]),
            node("app", CrateType::Cdylib, "src/app.rs", &["lib_a"]),
        ],
        vec![("lib_a/src/lib.rs", b"pub fn a() {}"), ("app/src/app.rs", app_source)],
    )
}

/// The stage and crate of each of `steps`, sorted.
fn ran(steps: &[StepCompleted]) -> Vec<(BuildStage, String)> {
    let mut ran: Vec<(BuildStage, String)> =
        steps.iter().map(|step| (step.stage, step.crate_name.as_str().to_owned())).collect();
    ran.sort();
    ran
}

#[test]
fn a_crate_and_its_dependency_build_each_unit_emitted_and_the_target_linked() -> Result<(), Unheard> {
    // Catches a dependency's units never emitted or its library never packed, a dependent analysed before the library
    // it names is in its set, a link handed no objects, the build's module not the one link left, and a warning lost
    // on the way to the build's end.
    let dir = Dir::new("builds");
    let programs = Programs::new();
    let mut harness = engine(&dir)?;

    let build = two_crates(&programs, b"pub fn app() {}").commit(&mut harness)?;
    let (completed, steps) = completed(&mut harness, build)?;
    assert_eq!(
        ran(&steps),
        [
            (BuildStage::Analyse, String::from("app")),
            (BuildStage::Analyse, String::from("lib_a")),
            (BuildStage::Emit, String::from("app")),
            (BuildStage::Emit, String::from("app")),
            (BuildStage::Emit, String::from("lib_a")),
            (BuildStage::Emit, String::from("lib_a")),
            (BuildStage::Link, String::from("app")),
        ]
    );
    assert_eq!((completed.ran_steps, completed.cached_steps), (7, 0));
    assert_eq!(completed.diagnostics.as_str(), "warning: lib_a\nwarning: app\n");
    assert_eq!(artifact(&mut harness, completed.wasm)?.0, LINKED);

    Ok(())
}

#[test]
fn an_identical_build_runs_nothing_and_an_edited_crate_runs_only_its_own_steps() -> Result<(), Unheard> {
    // Catches a step's answer not memoized by its module and input, a memo hit that runs the step anyway, and an edit
    // to one crate that runs its dependency's steps again.
    let dir = Dir::new("memoizes");
    let programs = Programs::new();
    let mut harness = engine(&dir)?;
    let first = two_crates(&programs, b"pub fn app() {}").commit(&mut harness)?;
    completed(&mut harness, first)?;

    let again = two_crates(&programs, b"pub fn app() {}").commit(&mut harness)?;
    let (again, steps) = completed(&mut harness, again)?;
    assert_eq!((again.ran_steps, again.cached_steps), (0, 7));
    assert_eq!(ran(&steps), []);
    assert_eq!(artifact(&mut harness, again.wasm)?.0, LINKED);

    let edited = two_crates(&programs, b"pub fn app() { let _ = 1; }").commit(&mut harness)?;
    let (edited, steps) = completed(&mut harness, edited)?;
    // Only `app`'s source changed, so only its analysis runs: the stand-in answers it as before, so its units, and so
    // their emits and the link, are the memo's.
    assert_eq!(ran(&steps), [(BuildStage::Analyse, String::from("app"))]);
    assert_eq!((edited.ran_steps, edited.cached_steps), (1, 6));

    Ok(())
}

#[test]
fn a_crate_that_fails_to_compile_fails_the_build_with_its_diagnostics() -> Result<(), Unheard> {
    // Catches a failed analysis taken as compiled, a build left running when a crate fails, and the error rustc
    // rendered lost on the way to the build's failure.
    let dir = Dir::new("fails");
    let programs = Programs::new();
    let mut harness = engine(&dir)?;

    let crates = vec![node("broken", CrateType::Cdylib, "src/broken.rs", &[])];
    let build = Request::of(&programs, "broken", crates, vec![("broken/src/broken.rs", b"fn f() { x }")])
        .commit(&mut harness)?;
    let (Ended::Failed(failed), _) = ended(&mut harness, build)? else {
        panic!("the build fails");
    };
    assert_eq!(failed.failed_crate.as_str(), "broken");
    assert_eq!(failed.diagnostics.as_str(), "error[E0425]: cannot find value `x` in this scope\n");

    Ok(())
}

#[test]
fn a_restarted_driver_recovers_its_memo_from_the_journal() -> Result<(), Unheard> {
    // Catches a memo kept only in the driver's memory, so a restart runs every step again, and history folded at
    // startup acted on, so a build that ended is run again.
    let dir = Dir::new("restarts");
    let programs = Programs::new();
    {
        let mut harness = engine(&dir)?;
        let build = two_crates(&programs, b"pub fn app() {}").commit(&mut harness)?;
        completed(&mut harness, build)?;
    }

    let mut harness = engine(&dir)?;
    let build = two_crates(&programs, b"pub fn app() {}").commit(&mut harness)?;
    let (completed, steps) = completed(&mut harness, build)?;
    assert_eq!((completed.ran_steps, completed.cached_steps), (0, 7));
    assert_eq!(ran(&steps), []);
    let ends = events::<BuildCompleted>(&log(&mut harness)?).len();
    assert_eq!(ends, 2, "the first build ends once, not again as history is read");

    Ok(())
}

/// Sabi's toolchain at `dir`: its `programs` file of `analyse=`, `emit=`, `link=`, and `libraries=` digests, and the
/// store, `store/<ab>/<digest>`, holding them and every artifact the libraries cite.
struct Toolchain {
    store: PathBuf,
    analyse: Vec<u8>,
    emit: Vec<u8>,
    link: Vec<u8>,
    libraries: sabi_contracts::Digest,
}

impl Toolchain {
    fn at(dir: &Path) -> Self {
        let Ok(programs) = fs::read_to_string(dir.join("programs")) else {
            panic!("the toolchain has a programs file");
        };
        let named: BTreeMap<&str, sabi_contracts::Digest> = programs
            .lines()
            .filter_map(|line| line.split_once('='))
            .filter_map(|(key, value)| Some((key.trim(), sabi_contracts::Digest::from_hex(value.trim())?)))
            .collect();
        let digest = |key: &str| {
            let Some(digest) = named.get(key) else {
                panic!("the programs file names {key}");
            };
            *digest
        };
        let store = dir.join("store");
        let module = |key: &str| match unframe::<Module>(&stored(&store, digest(key))) {
            Ok(module) => module.0,
            Err(error) => panic!("{key} is a module: {error}"),
        };

        Self {
            analyse: module("analyse"),
            emit: module("emit"),
            link: module("link"),
            libraries: digest("libraries"),
            store,
        }
    }

    /// The base layer of every library of the set, each as a set of its own, and the framed artifacts they cite.
    fn base(&self, triple: &str) -> (BaseLayer, Vec<Vec<u8>>) {
        let set = match unframe::<LibrarySet>(&stored(&self.store, self.libraries)) {
            Ok(set) => set,
            Err(error) => panic!("the libraries are a set: {error}"),
        };
        let mut blobs: Vec<Vec<u8>> = Vec::new();
        let mut sysroot = Vec::new();
        for library in set.libraries {
            let crate_name = Str::copy_str(&library.crate_name);
            let Ok(framed) = frame(&library_set(vec![library])) else {
                panic!("a library's set frames");
            };
            sysroot.push(PrebuiltLibrary { crate_name, set: from_sabi(sabi_contracts::Digest::of(&framed)) });
            blobs.push(framed);
        }
        let mut seen = BTreeSet::new();
        let mut stack: Vec<Vec<u8>> = blobs.clone();
        while let Some(framed) = stack.pop() {
            let Ok(cited) = citations(&framed) else {
                panic!("a stored artifact's citations read");
            };
            for digest in cited.iter().map(|cited| cited.digest) {
                if seen.insert(digest) {
                    let bytes = stored(&self.store, digest);
                    stack.push(bytes.clone());
                    blobs.push(bytes);
                }
            }
        }
        let artifacts = blobs
            .iter()
            .map(|framed| SabiBlob {
                sabi_digest: from_sabi(sabi_contracts::Digest::of(framed)),
                blob: Batch::new().stage(&Blob(framed.clone())).unwrap_or_else(|error| panic!("stages: {error}")),
            })
            .collect();
        let base =
            BaseLayer { triple: Str::copy_str(triple), sysroot_libraries: sysroot, libraries: Vec::new(), artifacts };

        (base, blobs)
    }
}

/// The artifact `digest` in `store`.
fn stored(store: &Path, digest: sabi_contracts::Digest) -> Vec<u8> {
    let name = digest.to_string();
    match fs::read(store.join(&name[..2]).join(&name)) {
        Ok(bytes) => bytes,
        Err(error) => panic!("the store holds {name}: {error}"),
    }
}

#[test]
#[ignore = "runs Sabi's own programs, found at `SABI_TOOLCHAIN_DIR`"]
fn sabi_builds_a_core_only_cdylib_to_a_valid_module() -> Result<(), Unheard> {
    // Catches what the stand-ins cannot: an input Sabi's programs refuse, a library set or base it cannot compile
    // against, and a link that leaves no module a runtime would take.
    let Ok(toolchain) = env::var("SABI_TOOLCHAIN_DIR") else {
        panic!("SABI_TOOLCHAIN_DIR names Sabi's toolchain: its `programs` file and its `store`");
    };
    let toolchain = Toolchain::at(Path::new(&toolchain));
    let triple = env::var("SABI_TRIPLE").unwrap_or_else(|_| String::from("wasm32-unknown-unknown"));
    let (base, base_blobs) = toolchain.base(&triple);
    let dir = Dir::new("sabi");
    let mut harness = engine(&dir)?;

    let source: &[u8] = b"#![no_std]\n\
        #[unsafe(no_mangle)]\n\
        pub extern \"C\" fn add(a: i32, b: i32) -> i32 { a.wrapping_add(b) }\n\
        #[panic_handler]\n\
        fn panic(_: &core::panic::PanicInfo<'_>) -> ! { loop {} }\n";
    let request = Request {
        target: "adder",
        analyse: &toolchain.analyse,
        emit: &toolchain.emit,
        link: &toolchain.link,
        base,
        base_blobs,
        crates: vec![node("adder", CrateType::Cdylib, "src/lib.rs", &[])],
        files: vec![("adder/src/lib.rs", source)],
    };
    let build = request.commit(&mut harness)?;
    let (completed, _) = completed(&mut harness, build)?;
    let wasm = artifact(&mut harness, completed.wasm)?.0;
    assert!(wasm.starts_with(LINKED), "the build's output is a module");
    let refused = wasmparser::Validator::new().validate_all(&wasm).err();
    assert!(refused.is_none(), "the module validates: {refused:?}");

    Ok(())
}

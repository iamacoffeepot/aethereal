//! The tree programs on the driver, beside the journal over a vault in memory, every job run inline as it is handed
//! out, every compiler's blocking turn pumped as the test settles, and an executor that replays each run through its
//! program's [`Run`] (ADR-0036, ADR-0064, ADR-0072).

use super::Sample;
use crate::Tree;
use crate::programs::{
    DiffTrees, DiffTreesInput, EditFile, EditFileInput, FileEdit, ListTree, ListTreeInput, ReadFile, ReadFileInput,
};
use crate::samples::path;
use aethereal_actor::{Answered, Cancels, Service, Services, WallTime};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Entry, Journal, JournalSettings, Journaled,
    ReadArtifact, ReadEntries, Ref, Seq, Vault,
};
use aethereal_bloomery_program::{
    CompiledProgramBundle, Declared, Driver, DriverSettings, ExecutionLimits, ExecutionStep, Executor, FaultReason,
    Memoized, Program, ProgramBundleCode, ProgramCompiler, Requested, ResumeInput, Run, SECTION_NAME, StartRequest,
    Step, Suspended, SuspendedRun, Transition, decode, section,
};
use aethereal_data::{Budget, Decode, Digest, Encode, Kind, KindId, Plain, Str, from_bytes, text, to_bytes};
use aethereal_substrate::harness::{Harness, Jobbed, Steps, Unheard, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Inline, Unbuilt};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use std::sync::Arc;

desk!(
    /// A desk that keeps nothing: its jobs are run by the runner the test sets on its engine.
    struct Desk(());
);

/// The journal begun as a host begins it.
impl Bootstrap<Desk> for Journal {
    const SECTION: &'static str = "journal";
    type Settings = JournalSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: JournalSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;

        Ok(())
    }
}

/// The driver begun as a host begins it, handed a compiler over the [`Compiling`] executor.
impl Bootstrap<Desk> for Driver {
    const SECTION: &'static str = "driver";
    type Settings = DriverSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: DriverSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(), Unbuilt> {
        let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
        let compiler = cx.hand(ProgramCompiler::new(Arc::new(Compiling)));
        cx.begin(&(), config.with_compiler(compiler))?;

        Ok(())
    }
}

/// A sample's tree, seeded: the event the batch staging it holds, as every batch holds one.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.tree.programs.seeded")]
struct Seeded {
    root: Ref<Tree>,
}

/// The tree programs, as one bundle declares them.
const PROGRAMS: &[&Declared] = &[
    &Declared::of::<ReadFile>(),
    &Declared::of::<ListTree>(),
    &Declared::of::<EditFile>(),
    &Declared::of::<DiffTrees>(),
];

/// The bundle of the tree programs: a module of version 1 holding the section declaring them, alone.
fn bundle() -> Blob {
    const ROOM: usize = section::room(PROGRAMS);
    const LEN: usize = section::len::<ROOM>(PROGRAMS);
    static SECTION: [u8; LEN] = section::bytes::<LEN, ROOM>(PROGRAMS);
    let name_length = u8::try_from(SECTION_NAME.len()).unwrap_or(u8::MAX);
    let contents = [&[name_length][..], SECTION_NAME.as_bytes(), &SECTION].concat();
    let Ok(size) = u32::try_from(contents.len()) else {
        panic!("a section's size fits 32 bits");
    };
    // The section's size in unsigned LEB128, padded to the 5 bytes a size of any length fits.
    let size = (0..5).map(|group| {
        let low = u8::try_from((size >> (7 * group)) & 0x7f).unwrap_or(0);
        if group < 4 {
            low | 0x80
        } else {
            low
        }
    });

    let module = [b"\0asm\x01\0\0\0".to_vec(), vec![0], size.collect(), contents].concat();

    Blob(module)
}

/// A run suspended: what it was started on, and each answer it was resumed with since.
struct Replay {
    declared: &'static Declared,
    request: StartRequest,
    answers: Vec<ResumeInput>,
}

impl Replay {
    /// Replays the run through a fresh [`Run`], a guest's runner being held on one thread, and answers with its step.
    fn step(self) -> ExecutionStep {
        let mut run = Run::new();
        let mut step = self.declared.start(&mut run, self.request.input_ref, &self.request.input_bytes);
        for answer in &self.answers {
            step = run.resume(answer.clone());
        }

        match step {
            Step::Read(targets) => ExecutionStep::NeedRead { run: SuspendedRun::new(self), targets },
            Step::Effect(call) => ExecutionStep::NeedEffect { run: SuspendedRun::new(self), call },
            Step::Done { result, batch } => ExecutionStep::Done { result, batch },
            Step::Fault(detail) => ExecutionStep::Fault { reason: FaultReason::Failed, detail },
        }
    }
}

impl Suspended for Replay {
    fn resume(mut self: Box<Self>, input: ResumeInput, _: Option<&dyn Cancels>) -> ExecutionStep {
        self.answers.push(input);
        self.step()
    }
}

/// The tree programs' bundle, compiled.
struct Programs;

impl CompiledProgramBundle for Programs {
    fn start(&self, request: StartRequest, _: ExecutionLimits, _: Option<&dyn Cancels>) -> ExecutionStep {
        let Some(&declared) = PROGRAMS.iter().find(|declared| declared.name() == request.name) else {
            return ExecutionStep::Fault { reason: FaultReason::UnknownProgram, detail: text!("no such program") };
        };

        Replay { declared, request, answers: Vec::new() }.step()
    }
}

/// Compiles any bundle as the tree programs' bundle.
struct Compiling;

impl Executor for Compiling {
    fn compile(&self, _: Digest, _: &[u8]) -> Result<ProgramBundleCode, Str> {
        Ok(ProgramBundleCode::new(Programs))
    }
}

/// The journal and the driver on a harness's engine.
struct Engine {
    harness: Harness<Desk>,
    bundle: Ref<Blob>,
}

impl Engine {
    /// An engine whose journal holds the tree programs' bundle and `sample`.
    fn holding(sample: &Sample) -> Result<Self, Unheard> {
        let vault: Arc<dyn Vault> = Arc::new(Memory::default());
        let services = Service::<dyn Vault>::of(vault).added_to(Services::none());
        let journal = JournalSettings {
            most_artifact_bytes: 1 << 16,
            most_batch_events: 64,
            most_read_entries: 64,
            ..JournalSettings::default()
        };
        let program = Desk::program()
            .with_cycle::<()>()
            .root_with::<Journal>(journal)
            .root_with::<Driver>(DriverSettings::default());
        let mut harness = Harness::of(program)?;
        harness.set_wall_time(WallTime::from_millis(1_700_000_000_000));
        Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
        Steps::engine(harness.host()).record_jobs();

        let mut batch = sample.batch.clone();
        let Ok(bundle) = batch.stage(&bundle()) else {
            panic!("the bundle stages");
        };
        assert_eq!(batch.event(&Seeded { root: sample.root }, Cause::Seed), Ok(()));
        let mut engine = Self { harness, bundle };
        engine.commit(&batch)?;

        Ok(engine)
    }

    /// Requests `P` on `input`, seeded, and steps until nothing is left to run: answers with the request's position.
    fn request<P: Program>(&mut self, input: &P::Input) -> Result<Seq, Unheard>
    where
        P::Input: Encode<Journaled>,
    {
        let mut batch = Batch::new();
        let Ok(input) = batch.stage(input) else {
            panic!("an input stages");
        };
        assert_eq!(batch.event(&Requested::for_program::<P>(self.bundle, input), Cause::Seed), Ok(()));
        self.commit(&batch)?;

        Ok(self.log()?.iter().rev().find(|entry| entry.kind_key == Requested::KEY).map_or(Seq::ZERO, |entry| entry.seq))
    }

    /// The result of `P` the request at `request` came to: its own run's, or the one it reused.
    fn result<P: Program>(&mut self, request: Seq) -> Result<P::Result, Unheard>
    where
        P::Result: Decode<Journaled>,
    {
        let mut caused = self.log()?.into_iter().filter(|entry| entry.cause == Cause::Entry(request));
        let result = caused.find_map(|entry| match entry.kind_key {
            key if key == Transition::KEY => event::<Transition>(&entry)?.result_for::<P>(),
            key if key == Memoized::KEY => event::<Memoized>(&entry)?.result_for::<P>(),
            _ => None,
        });
        let Some(result) = result else {
            panic!("the request at {request:?} came to a result, as {:?}", self.log());
        };

        self.artifact(result)
    }

    /// Appends `batch` at the head as it is, which commits, and steps until nothing is left to run.
    fn commit(&mut self, batch: &Batch) -> Result<(), Unheard> {
        let journal = self.harness.root::<Journal>();
        let expect_head = self.log()?.last().map_or(Seq::ZERO, |entry| entry.seq);
        let batch = self.harness.put(to_bytes(batch)?)?;
        let asked = self.harness.ask(journal, &Append { expect_head, batch })?;
        let Answered::Yes(appended) = self.harness.answer(asked)? else {
            panic!("the journal answers every append");
        };
        assert!(matches!(appended, Appended::Committed { .. }), "the batch commits, not {appended:?}");
        self.settle();

        Ok(())
    }

    /// Steps until nothing is left to run, pumping each compiler's blocking turn. A job run inline finishes into the
    /// engine's feed, which only the next step brings: so it settles again until a settle hands out no job.
    fn settle(&mut self) {
        loop {
            self.harness.settle_blocking();
            let jobbed = Steps::engine(self.harness.host()).take_jobbed();
            if !jobbed.iter().any(|jobbed| matches!(jobbed, Jobbed::Started { .. })) {
                return;
            }
        }
    }

    /// Every entry of the log.
    fn log(&mut self) -> Result<Vec<Entry>, Unheard> {
        let journal = self.harness.root::<Journal>();
        let asked = self.harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 64 })?;
        let Answered::Yes(EntriesRead::Read { entries, .. }) = self.harness.answer(asked)? else {
            panic!("the journal reads its log");
        };
        let bytes = self.harness.read(&entries).map(<[u8]>::to_vec).unwrap_or_default();

        Ok(from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 20))?)
    }

    /// The artifact `reference` names, as the journal keeps it.
    fn artifact<K: Kind + Decode<Journaled>>(&mut self, reference: Ref<K>) -> Result<K, Unheard> {
        let journal = self.harness.root::<Journal>();
        let asked = self.harness.ask(journal, &ReadArtifact { digest: reference.digest() })?;
        let Answered::Yes(ArtifactRead::Found { kind_id, payload, .. }) = self.harness.answer(asked)? else {
            panic!("the journal keeps the artifact");
        };
        assert_eq!(kind_id, KindId::of::<K>(), "the artifact is of the kind its reference says");
        let bytes = self.harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
        let Ok(artifact) = decode::<K>(&bytes) else {
            panic!("the artifact reads");
        };

        Ok(artifact)
    }

    /// The events of `K` in the log.
    fn events<K: Kind + Decode<Journaled>>(&mut self) -> Result<Vec<(Seq, K)>, Unheard> {
        let entries = self.log()?;

        Ok(entries.iter().filter_map(|entry| Some((entry.seq, event::<K>(entry)?))).collect())
    }
}

/// The event `entry` holds, when it is a `K`.
fn event<K: Kind + Decode<Journaled>>(entry: &Entry) -> Option<K> {
    if entry.kind_key != K::KEY {
        return None;
    }

    decode::<K>(&entry.payload).ok()
}

#[test]
fn an_edit_commits_a_tree_the_journal_holds_whole_which_later_runs_read() -> Result<(), Unheard> {
    // Catches an edit whose new directories or blob are not staged, which the journal refuses as a dangling reference
    // or the driver as a result citing what it lacks, and an edit's tree that a later run cannot read back.
    let sample = Sample::new();
    let mut engine = Engine::holding(&sample)?;
    let edit = FileEdit::Write { content: text!("today") };
    let request =
        engine.request::<EditFile>(&EditFileInput { tree: sample.root, path: path("docs/notes/today.md"), edit })?;
    let edited = engine.result::<EditFile>(request)?;
    let new_tree: Tree = engine.artifact(edited.new_tree)?;
    assert_eq!(new_tree.len(), 5);

    let request = engine.request::<ReadFile>(&ReadFileInput {
        tree: edited.new_tree,
        path: path("docs/notes/today.md"),
        start_line: None,
        end_line: None,
    })?;
    assert_eq!(engine.result::<ReadFile>(request)?.content, text!("1 | today"));
    let request = engine.request::<DiffTrees>(&DiffTreesInput {
        base: sample.root,
        target: edited.new_tree,
        path: None,
        include_patch: None,
        context_lines: None,
        max_patch_bytes: None,
    })?;
    let paths: Vec<_> = engine.result::<DiffTrees>(request)?.files.iter().map(|file| file.path.clone()).collect();
    assert_eq!(paths, [path("docs/notes"), path("docs/notes/today.md")]);

    Ok(())
}

#[test]
fn a_tree_programs_result_is_reused_for_the_same_input() -> Result<(), Unheard> {
    // Catches a tree program the driver runs again for an input it has a result for, as it would were it declared
    // sampled.
    let sample = Sample::new();
    let mut engine = Engine::holding(&sample)?;
    let input = ListTreeInput {
        tree: sample.root,
        path: Some(path("src")),
        recursive: true,
        max_depth: None,
        glob: None,
        max_entries: None,
    };
    let first = engine.request::<ListTree>(&input)?;
    let again = engine.request::<ListTree>(&input)?;

    assert_eq!(engine.result::<ListTree>(again)?, engine.result::<ListTree>(first)?);
    let reused: Vec<Seq> = engine.events::<Memoized>()?.into_iter().map(|(_, memoized)| memoized.of).collect();
    let [reused] = reused[..] else {
        panic!("one request is reused, of {reused:?}");
    };
    let made = engine.events::<Transition>()?.into_iter().any(|(seq, _)| seq == reused);
    assert!(made, "the reuse names the transition that made the result");

    Ok(())
}

//! The tree programs, each run through [`Run`] over a stock of artifacts kept in memory, as the driver hands a run what
//! the journal holds; and on the driver itself, beside the journal.

mod diff;
mod driver;
mod edit;
mod history;
mod list;
mod read;
mod search;
mod target;

use crate::programs::{ListTreeInput, ReadFileInput, ReadFileOutput, ReadFileResult};
use crate::samples::{name, path};
use crate::{Name, Node, SymlinkTarget, Tree};
use aethereal_bloomery_journal::{Batch, Blob, ErasedRef, Journaled, Ref, StagedArtifact};
use aethereal_bloomery_program::{Program, ResumeInput, Run, Step, decode, verify_output};
use aethereal_data::{Decode, Digest, Encode, Kind, KindId, Str};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// Artifacts by digest, as the plain bytes the journal hands a run, and each round of reads a run asked for.
#[derive(Debug, Default)]
pub struct Stock {
    artifacts: BTreeMap<Digest, Vec<u8>>,
    rounds: Vec<Vec<Digest>>,
}

impl Stock {
    /// A stock holding what `batch` stages.
    pub fn of(batch: &Batch) -> Self {
        let mut stock = Self::default();
        stock.keep(batch);
        stock
    }

    /// Keeps what `batch` stages.
    fn keep(&mut self, batch: &Batch) {
        for artifact in batch.artifacts() {
            self.artifacts.insert(artifact.reference().digest(), artifact.payload().to_vec());
        }
    }

    /// Keeps `tree` as what `reference` names, whatever its digest: a store no hash made, which can hold a cycle.
    pub fn forge(&mut self, reference: Ref<Tree>, tree: &Tree) {
        let mut batch = Batch::new();
        assert!(batch.stage(tree).is_ok(), "a tree stages");
        for artifact in batch.artifacts() {
            self.artifacts.insert(reference.digest(), artifact.payload().to_vec());
        }
    }

    /// Runs `P` on `input` as the driver would, answering each read from the stock, and keeps what the run staged:
    /// its result, or the detail of its fault.
    pub fn run<P>(&mut self, input: &P::Input) -> Result<P::Result, Str>
    where
        P: Program + 'static,
        P::Input: Encode<Journaled> + 'static,
        P::Result: Decode<Journaled> + 'static,
    {
        let mut staged = Batch::new();
        let Ok(input_ref) = staged.stage(input) else {
            panic!("an input stages");
        };
        let [artifact] = staged.artifacts() else {
            panic!("an input stages as one artifact");
        };
        let mut run = Run::new();
        let mut step = run.start::<P>(input_ref.erase(), artifact.payload());
        self.rounds.clear();

        loop {
            step = match step {
                Step::Read(targets) => {
                    let answers = targets.iter().map(|target| self.artifacts.get(&target.digest()).cloned()).collect();
                    self.rounds.push(targets.iter().map(ErasedRef::digest).collect());
                    run.resume(ResumeInput::Artifacts(answers))
                }
                Step::Done { result, batch } => return Ok(self.finished::<P::Result>(result, &batch)),
                Step::Fault(detail) => return Err(detail),
                Step::Effect(call) => panic!("a pure program calls on no effect, not {call:?}"),
            };
        }
    }

    /// The result `result` a run staged last in `batch`, checked as the driver checks it before keeping `batch`.
    fn finished<K: Kind + Decode<Journaled>>(&mut self, result: ErasedRef, batch: &Batch) -> K {
        assert_eq!(verify_output(result, batch, K::KEY, KindId::of::<K>()), Ok(()));
        self.keep(batch);
        for cited in batch.artifacts().iter().flat_map(StagedArtifact::citations) {
            assert!(self.artifacts.contains_key(&cited.digest()), "a staged artifact cites only what is kept");
        }
        let Ok(value) = decode::<K>(&self.artifacts[&result.digest()]) else {
            panic!("a result reads as its kind");
        };
        value
    }

    /// The digests the last run read, round by round.
    pub fn rounds(&self) -> &[Vec<Digest>] {
        &self.rounds
    }
}

/// Builds trees and the blobs they cite into a batch.
pub struct Builder {
    batch: Batch,
}

impl Builder {
    /// Nothing built.
    pub fn new() -> Self {
        Self { batch: Batch::new() }
    }

    /// The blob of `bytes`, staged.
    pub fn blob(&mut self, bytes: &[u8]) -> Ref<Blob> {
        let Ok(blob) = self.batch.stage(&Blob(bytes.to_vec())) else {
            panic!("a blob stages");
        };
        blob
    }

    /// A file of `bytes`, its blob staged.
    pub fn file(&mut self, bytes: &[u8]) -> Node {
        Node::File(self.blob(bytes))
    }

    /// An executable of `bytes`, its blob staged.
    pub fn executable(&mut self, bytes: &[u8]) -> Node {
        Node::Executable(self.blob(bytes))
    }

    /// The directory of `entries`, staged.
    pub fn directory<const N: usize>(&mut self, entries: [(&str, Node); N]) -> Ref<Tree> {
        let entries: BTreeMap<Name, Node> = entries.into_iter().map(|(text, node)| (name(text), node)).collect();
        let Ok(tree) = self.batch.stage(&Tree::new(entries)) else {
            panic!("a tree stages");
        };
        tree
    }

    /// What was built.
    pub fn into_batch(self) -> Batch {
        self.batch
    }
}

/// A read of the whole file at `at` in `tree`.
pub fn reading(tree: Ref<Tree>, at: &str) -> ReadFileInput {
    ReadFileInput { tree, branch: None, path: Some(path(at)), paths: None, mode: None }
}

/// The one file a read of a single path answers with.
pub fn one_file(read: ReadFileResult) -> ReadFileOutput {
    match read {
        ReadFileResult::File(file) => file,
        ReadFileResult::Files(files) => panic!("one path reads one file, not {files:?}"),
    }
}

/// The line-numbered text of a `ReadFileOutput::Text`, panicking for other variants.
pub fn text_content(output: ReadFileOutput) -> Str {
    match output {
        ReadFileOutput::Text { content, .. } => content,
        other => panic!("expected Text output, got {other:?}"),
    }
}

/// A listing of the direct children of the root of `tree`, with nothing else asked.
pub const fn listing(tree: Ref<Tree>) -> ListTreeInput {
    ListTreeInput { tree, branch: None, path: None, recursive: None, max_depth: None, glob: None, max_entries: None }
}

/// The symbolic link to `target`.
pub fn symlink(target: &str) -> Node {
    let Ok(target) = SymlinkTarget::parse(target) else {
        panic!("{target:?} is a link's target");
    };
    Node::Symlink(target)
}

/// A small source tree, its every artifact staged in `batch`:
///
/// ```text
/// README.md          file "readme"
/// docs/guide.md      file "guide"
/// link               symlink to README.md
/// run.sh             executable "run"
/// src/lib.rs         file "lib"
/// src/text/name.rs   file "name"
/// ```
pub struct Sample {
    pub batch: Batch,
    pub root: Ref<Tree>,
    pub docs: Ref<Tree>,
    pub src: Ref<Tree>,
    pub text: Ref<Tree>,
}

impl Sample {
    pub fn new() -> Self {
        let mut built = Builder::new();
        let name = built.file(b"name");
        let text = built.directory([("name.rs", name)]);
        let lib = built.file(b"lib");
        let src = built.directory([("lib.rs", lib), ("text", Node::Directory(text))]);
        let guide = built.file(b"guide");
        let docs = built.directory([("guide.md", guide)]);
        let readme = built.file(b"readme");
        let run = built.executable(b"run");
        let root = built.directory([
            ("README.md", readme),
            ("docs", Node::Directory(docs)),
            ("link", symlink("README.md")),
            ("run.sh", run),
            ("src", Node::Directory(src)),
        ]);

        Self { batch: built.into_batch(), root, docs, src, text }
    }

    /// A stock holding the sample.
    pub fn stock(&self) -> Stock {
        Stock::of(&self.batch)
    }
}

/// The reference a batch gives the blob of `bytes`.
pub fn blob_of(bytes: &[u8]) -> Ref<Blob> {
    Builder::new().blob(bytes)
}

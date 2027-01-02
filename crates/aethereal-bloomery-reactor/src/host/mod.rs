//! The host's side of views and reactors: the executors its host hands in, the root that deploys and runs them over the
//! journal, the runner beneath it that keeps each view, the private blocking view workers and compilers beneath them,
//! and their mail (ADR-0065, §1, §6, ADR-0072).

mod compiler;
mod executor;
use crate::mail;
mod root;
mod runner;
mod settings;
mod snapshot;
#[cfg(test)]
use crate::mail::{
    DescribeReactorBundle, DescribeViewBundle, QueryView, ReactorBundleDescribed, UnwatchView, ViewBundleDescribed,
    ViewQueried, ViewUpdated, ViewWatched, WatchId, WatchView,
};
#[cfg(test)]
use crate::reactors::Reactors;
#[cfg(test)]
mod tests;

use aethereal_actor::{Actor, Guard, Refused, Turn, TurnMode, Utf8};
use aethereal_bloomery_journal::BYTES_PER_WRITTEN;
use aethereal_data::{Budget, DecodeError, Plain, Str, from_bytes};

pub use compiler::{
    CompileReactorBundle, CompileViewBundle, ReactorBundleCompiled, ReactorBundleCompiler, ReactorBundleCompilerConfig,
    ViewBundleCompiled, ViewBundleCompiler, ViewBundleCompilerConfig,
};
pub use executor::{
    CompiledReactorBundle, CompiledViewBundle, InPlaceReactionStep, LiveFold, LiveQuery, LiveSnapshot, LiveView,
    OpenedView, ReactionLimits, ReactorBundleCode, ReactorCompiler, ReactorExecutionStep, ReactorExecutor, ReactorNeed,
    SuspendedReaction, SuspendedReactor, ViewBundleCode, ViewCompiler, ViewExecutor, ViewInstance, ViewLimits,
};
pub use mail::{Advance, Deploy, Retire, Swap, ViewFaulted, ViewReached, ViewSwapped, ViewWarmed};
pub use root::{
    Appending, Asking, AskingView, Compiling, Fetching, Heading, PagingLog, Reaction, ReactionConfig, ReactionFinished,
    ReadingBatch, StartReaction, Unfolded, Unheaded, Unput, ViewFailed, Watching,
};
pub use runner::{
    CompilingView, FetchingView, FoldEntries, FoldingView, LoadingViewSnapshot, OpenView, OpeningView, PagingView,
    QueryBatch, QueryingView, RegisterWatch, RemoveWatch, ResumeArtifacts, ResumeSchema, SavingViewSnapshot,
    SnapshottingView, TakeSnapshot, ViewRunner, ViewRunnerConfig, ViewWorker, ViewWorkerConfig, WorkerFold,
    WorkerOpened, WorkerQueried, WorkerQueryOutcome, WorkerSnapshot,
};
pub use settings::{ReactorSettings, Unfit};
pub use snapshot::{
    LoadViewSnapshot, SaveViewSnapshot, SnapshotLoading, SnapshotSaving, StoredViewSnapshot, ViewSnapshotLoaded,
    ViewSnapshotSaved, ViewSnapshotStore, entry_fingerprint,
};

/// `detail` cut to `most_bytes` on a character's boundary: a slice of the same text, so nothing is copied.
fn cut(detail: Str, most_bytes: usize) -> Str {
    if detail.len() <= most_bytes {
        return detail;
    }

    detail.slice(0..detail.floor_char_boundary(most_bytes))
}

/// The `T` that the plain bytes `bytes` hold, within the budget a value read back from its bytes is allowed.
fn unpack<T: Plain>(bytes: &[u8]) -> Result<T, DecodeError> {
    from_bytes::<T>(bytes, &mut Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN)))
}

/// `text` put as a [`Utf8`] blob, written once into a buffer of the actor's pool.
fn put_text<A: Actor, G: Guard<A>, M: TurnMode>(text: &str, turn: &mut Turn<'_, A, G, M>) -> Result<Utf8, Refused> {
    let (doing, pool) = turn.split();
    let mut buffer = pool.utf8(text.len());
    buffer.push_str(text);

    doing.put_utf8(buffer)
}

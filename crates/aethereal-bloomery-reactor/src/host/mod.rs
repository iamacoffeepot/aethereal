//! The host's side of views and reactors: the executors its host serves, the root that deploys and runs them over the
//! journal, the runner beneath it that keeps each view, their jobs, and their mail (ADR-0065, §1, §6).

mod executor;
mod jobs;
mod mail;
mod root;
mod runner;
mod settings;
mod snapshot;
#[cfg(test)]
mod tests;

use aethereal_actor::{Actor, Refused, Turn, Utf8};
use aethereal_data::Str;

pub use executor::{
    CompiledReactorBundle, CompiledViewBundle, InPlaceReactionStep, LiveFold, LiveQuery, LiveSnapshot, LiveView,
    OpenedView, ReactionLimits, ReactorBundleCode, ReactorExecutionStep, ReactorExecutor, ReactorNeed,
    SuspendedReaction, SuspendedReactor, ViewBundleCode, ViewExecutor, ViewInstance, ViewLimits,
};
pub use jobs::{CompileReactorBundle, CompileViewBundle, ReactorBundleCompiled, ViewBundleCompiled};
pub use mail::{
    Advance, Deploy, DescribeReactorBundle, DescribeViewBundle, QueryView, ReactorBundleDescribed, Retire, Swap,
    ViewBundleDescribed, ViewFaulted, ViewQueried, ViewReached, ViewSwapped, ViewWarmed,
};
pub use root::{
    Appending, Asking, AskingView, Compiling, Fetching, Heading, Outcome, PagingLog, Reaction, ReactionConfig,
    ReactionFinished, Reactors, ReadingArtifact, StartReaction, Unfolded, Unheaded, Unput, ViewFailed,
};
pub use runner::{
    CompilingView, FetchingView, LoadingViewSnapshot, PagingView, SavingViewSnapshot, ViewRunner, ViewRunnerConfig,
};
pub use settings::{ReactorConfig, ReactorSettings, Unfit, ViewConfig, ViewSnapshots};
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

/// `text` put as a [`Utf8`] blob, written once into a buffer of the actor's pool.
fn put_text<A: Actor>(text: &str, turn: &mut Turn<'_, A>) -> Result<Utf8, Refused> {
    let (doing, pool) = turn.split();
    let mut buffer = pool.utf8(text.len());
    buffer.push_str(text);

    doing.put_utf8(buffer)
}

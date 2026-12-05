//! The host's side of views and reactors: the executors its host serves, the root that deploys and runs them over the
//! journal, the runner beneath it that keeps each view, their jobs, and their mail (ADR-0065, §1, §6).

mod executor;
mod jobs;
mod mail;
mod root;
mod runner;
mod settings;
#[cfg(test)]
mod tests;

pub use executor::{
    LiveFold, LiveQuery, LiveView, OpenedView, ReactionLimits, ReactorExecutionStep, ReactorExecutor, ReactorNeed,
    SuspendedReaction, SuspendedReactor, SuspendedViewFold, ViewExecutor, ViewFolded, ViewInstance, ViewLimits,
};
pub use jobs::{
    FoldView, Folded, InstanceQueried, OpenView, Opened, QueryInstance, Reacted, ReactionResumed, Replied,
    ResumeReaction, ResumeViewFold, StartReaction,
};
pub use mail::{
    Advance, Deploy, DescribeReactorBundle, DescribeViewBundle, QueryView, ReactorBundleDescribed, Retire, Swap,
    ViewBundleDescribed, ViewFaulted, ViewQueried, ViewReached, ViewSwapped, ViewWarmed,
};
pub use root::{Appending, Asking, Fetching, Heading, PagingLog, Reacting, Reactors, Unfolded, Unheaded, Unput};
pub use runner::{FetchingView, FoldingView, OpeningView, PagingView, QueryingView, ViewRunner, ViewRunnerConfig};
pub use settings::{ReactorConfig, ReactorSettings, Unfit, ViewConfig};

//! Views and reactors (ADR-0065): shared projections folded from the journal (ADR-0063), and stateless policies that
//! react to it, each a content-addressed WebAssembly module that imports nothing.
//!
//! A view is named by a [`ViewRef`] and a reactor by a [`ReactorRef`], its bundle's `.wasm` bytes as a
//! [`Blob`](aethereal_bloomery_journal::Blob) and its [`ViewName`] or [`ReactorName`] in it; a [`ReactorSet`] artifact, pointed
//! at by a head, is the deployment in force. A [`View`] folds the entries of the kinds it subscribes to into state it
//! answers queries from, reading cited artifacts through its [`ViewEnv`]; a [`Reactor`] runs once for each entry of the
//! kinds it subscribes to, reading, querying the views it declares, staging, and emitting through its [`ReactorEnv`],
//! into one batch its host checks with [`verify_reaction_output`] and commits with a [`ReactorAdvanced`]. The pure
//! fold [`Cursors`] reads those back, from `&Entry` alone, so a restart reacts to nothing twice. A reaction or a fold
//! that fails is recorded as a [`ReactorFault`] or a [`ViewFault`]. Each hands an entry, decoded, to its [`OnFold`] or
//! [`OnReaction`] handler of each item it subscribes to through [`dispatch_fold`] or [`dispatch_reaction`], so neither
//! matches kind keys by hand, and one missing a handler fails to build.
//!
//! An author lists a module's views once with [`views!`], or its reactors with [`reactors!`]. A [`ViewRun`] polls a
//! view's folds on one thread, yielding a [`ViewFoldStep`] each time one waits for a read, and a [`ReactorRun`] polls a
//! reaction, yielding a [`ReactorStep`] each time it waits for a read or a query; a [`ViewGuest`](guest::ViewGuest) or
//! a [`ReactorGuest`](guest::ReactorGuest) drives them from the bytes a host hands in, behind the exports the macros
//! write for WebAssembly, beside the [`VIEW_SECTION_NAME`] or [`REACTOR_SECTION_NAME`] section declaring each. A host
//! reads those back with [`read_view_manifest`] and [`read_reactor_manifest`], and writes and reads a view's
//! queries and answers as they cross its module with [`to_bare`] and [`from_bare`].
//!
//! The crate's core depends on the data, journal, and program crates' vocabulary alone, without the actor runtime, so a
//! view's or a reactor's module builds from them with only `guest`. Its `host` feature, on by default, adds the host's
//! side: the [`Reactors`] root, which deploys views and reactors from their head and runs them over the journal, the
//! [`ViewRunner`] beneath it that keeps each view, and the [`ViewExecutor`] and [`ReactorExecutor`] its host serves
//! their jobs.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
extern crate self as aethereal_bloomery_reactor;
#[cfg(any(test, feature = "guest"))]
extern crate std;

mod contract;
#[cfg(feature = "mail")]
mod depths;
mod event;
mod exchange;
mod fold;
pub mod guest;
#[cfg(all(feature = "host", any(test, feature = "harness")))]
pub mod harness;
#[cfg(feature = "host")]
mod host;
mod inspect;
#[cfg(feature = "mail")]
mod mail;
mod manifest;
mod name;
mod reactor;
#[cfg(feature = "mail")]
mod reactors;
#[cfg(test)]
mod samples;
pub mod section;
mod set;
mod verify;
mod view;
#[cfg(feature = "mail")]
mod watch;
mod wire;

pub use aethereal_bloomery_derive::{reactor, view};
pub use aethereal_bloomery_program::{ErasedReadSlice, ErasedReadSlot, FetchedBatch, ReadBatch, ReadSlice, ReadSlot};
pub use contract::{
    AnyRequest, Artifact, At, ConfigForm, ConfigSpec, Deliverable, DispatchFold, DispatchReaction, Emission,
    EmissionItem, EmissionSet, Event, ListsEmission, ListsView, MovesHead, OnFold, OnReaction, Request, SchemaLookup,
    Subscription, SubscriptionItem, SubscriptionSet, ViewSet, dispatch_fold, dispatch_reaction, matches_subscriptions,
    produced_artifact,
};
pub use event::{
    ReactorAdvanced, ReactorFault, ReactorFaultReason, ReactorRef, ReactorSet, ViewFault, ViewFaultReason, ViewRef,
};
pub use exchange::{from_bare, to_bare};
pub use fold::{Cursors, FoldError};
#[cfg(feature = "host")]
pub use host::{
    Advance, Appending, Asking, AskingView, CompileReactorBundle, CompileViewBundle, CompiledReactorBundle,
    CompiledViewBundle, Compiling, CompilingView, Deploy, Fetching, FetchingView, FoldEntries, FoldingView, Heading,
    InPlaceReactionStep, LiveFold, LiveQuery, LiveSnapshot, LiveView, LoadViewSnapshot, LoadingViewSnapshot, OpenView,
    OpenedView, OpeningView, PagingLog, PagingView, QueryBatch, QueryingView, Reaction, ReactionConfig,
    ReactionFinished, ReactionLimits, ReactorBundleCode, ReactorBundleCompiled, ReactorBundleCompiler,
    ReactorBundleCompilerConfig, ReactorCompiler, ReactorExecutionStep, ReactorExecutor, ReactorNeed, ReactorSettings,
    ReadingBatch, RegisterWatch, RemoveWatch, ResumeArtifacts, ResumeSchema, Retire, SaveViewSnapshot,
    SavingViewSnapshot, SnapshotLoading, SnapshotSaving, SnapshottingView, StartReaction, StoredViewSnapshot,
    SuspendedReaction, SuspendedReactor, Swap, TakeSnapshot, Unfit, Unfolded, Unheaded, Unput, ViewBundleCode,
    ViewBundleCompiled, ViewBundleCompiler, ViewBundleCompilerConfig, ViewCompiler, ViewExecutor, ViewFailed,
    ViewFaulted, ViewInstance, ViewLimits, ViewReached, ViewRunner, ViewRunnerConfig, ViewSnapshotLoaded,
    ViewSnapshotSaved, ViewSnapshotStore, ViewSwapped, ViewWarmed, ViewWorker, ViewWorkerConfig, Watching, WorkerFold,
    WorkerOpened, WorkerQueried, WorkerQueryOutcome, WorkerSnapshot, entry_fingerprint,
};
pub use inspect::{
    ActiveReactionPhase, ActiveReactionStatus, InspectReactors, ReactorRootPhase, ReactorRootStep,
    ReactorRuntimeStatus, ReactorsSnapshot, ViewDeploymentStatus, ViewRuntimeStatus, ViewWarmStatus,
};
#[cfg(feature = "mail")]
pub use mail::{
    AwaitBarrier, AwaitView, BarrierReached, DescribeReactorBundle, DescribeViewBundle, QueryView,
    ReactorBundleDescribed, UnwatchView, ViewAvailable, ViewBundleDescribed, ViewQueried, ViewUpdated, ViewWatched,
    WatchId, WatchView,
};
pub use manifest::{
    ManifestError, REACTOR_SECTION_NAME, ReactorBundleManifest, ReactorManifest, VIEW_SECTION_NAME, ViewBundleManifest,
    ViewManifest, read_reactor_manifest, read_view_manifest,
};
pub use name::{NameError, ReactorName, ViewName};
pub use reactor::{Queries, QueryError, Reactor, ReactorEnv, ReactorRun, Requests};
#[cfg(feature = "mail")]
pub use reactors::{Outcome, ReactorBounds, ReactorConfig, Reactors, ViewConfig, ViewSnapshots};
pub use section::reactor::DeclaredReactor;
pub use section::view::DeclaredView;
pub use set::{
    EdgeKind, PlanStageError, ReactorSetPlan, ResolvedSet, SetError, Topology, TopologyEdge, ValidatedReactorSet,
    ViewFeedEdge, rollback_batch, validate_reactor_set,
};
pub use verify::{ReactionOutputError, verify_reaction_output};
pub use view::{View, ViewEnv, ViewRun};
#[cfg(feature = "mail")]
pub use watch::{ReadBlob, WatchBinding, WatchState, WatchTicket, WatchTurn, Watched};
pub use wire::{
    ReactorResume, ReactorStart, ReactorStep, ViewFoldResume, ViewFoldStep, ViewOpened, ViewQueryCall, ViewQueryReply,
    ViewRestoreReply, ViewSnapshotReply,
};

/// Lists the views a bundle's module holds, checking as it builds that no two share a name (ADR-0065).
///
/// Built for WebAssembly, it writes the `bloomery.views` section declaring each, and the exports a host runs them
/// through: `aethereal_alloc`, `aethereal_view_init`, `aethereal_view_fold`, `aethereal_view_resume`,
/// `aethereal_view_query`, `aethereal_view_snapshot`, and `aethereal_view_restore`, which need the crate's `guest`
/// feature. Built for anything else, it writes nothing more, so a
/// native caller names the views' kinds and runs them directly. A module holds views or reactors or programs, never
/// two of them: each writes its own `aethereal_alloc`.
///
/// ```rust
/// use aethereal_data::Plain;
/// use aethereal_bloomery_journal::Entry;
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::{View, ViewEnv, ViewName};
///
/// #[derive(Plain)]
/// #[kind(name = "example.views.count")]
/// struct Count;
///
/// #[derive(Plain)]
/// #[kind(name = "example.views.counted")]
/// struct Counted(u64);
///
/// #[derive(Default)]
/// struct Entries(u64);
///
/// impl View for Entries {
///     const NAME: ViewName = ViewName::new("count");
///
///     type Subscribes = ();
///     type Query = Count;
///     type Answer = Counted;
///
///     async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
///         self.0 += 1;
///         Ok(())
///     }
///
///     fn query(&self, _: &Count) -> Result<Counted, FaultError> {
///         Ok(Counted(self.0))
///     }
/// }
///
/// aethereal_bloomery_reactor::views!(Entries);
/// ```
///
/// Two views of one name stop the build.
///
/// ```compile_fail
/// use aethereal_data::Plain;
/// use aethereal_bloomery_journal::Entry;
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::{View, ViewEnv, ViewName};
///
/// #[derive(Plain)]
/// #[kind(name = "example.views.count")]
/// struct Count;
///
/// #[derive(Plain)]
/// #[kind(name = "example.views.counted")]
/// struct Counted(u64);
///
/// #[derive(Default)]
/// struct Entries(u64);
///
/// impl View for Entries {
///     const NAME: ViewName = ViewName::new("count");
///
///     type Subscribes = ();
///     type Query = Count;
///     type Answer = Counted;
///
///     async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
///         self.0 += 1;
///         Ok(())
///     }
///
///     fn query(&self, _: &Count) -> Result<Counted, FaultError> {
///         Ok(Counted(self.0))
///     }
/// }
///
/// #[derive(Default)]
/// struct Nothing;
///
/// impl View for Nothing {
///     const NAME: ViewName = ViewName::new("count");
///
///     type Subscribes = ();
///     type Query = Count;
///     type Answer = Counted;
///
///     async fn fold(&mut self, _: &Entry, _: &mut ViewEnv) -> Result<(), FaultError> {
///         Ok(())
///     }
///
///     fn query(&self, _: &Count) -> Result<Counted, FaultError> {
///         Ok(Counted(0))
///     }
/// }
///
/// aethereal_bloomery_reactor::views!(Entries, Nothing);
/// ```
#[macro_export]
macro_rules! views {
    ($($view:ty),+ $(,)?) => {
        const _: () = {
            const VIEWS: &[&$crate::DeclaredView] = &[$(&$crate::DeclaredView::of::<$view>()),+];
            assert!($crate::section::view::distinct(VIEWS), "a bundle's views have distinct names");
        };

        #[cfg(target_family = "wasm")]
        const _: () = {
            const VIEWS: &[&$crate::DeclaredView] = &[$(&$crate::DeclaredView::of::<$view>()),+];
            const ROOM: usize = $crate::section::view::room(VIEWS);
            const LEN: usize = $crate::section::view::len::<ROOM>(VIEWS);
            #[unsafe(link_section = "bloomery.views")]
            #[used]
            static SECTION: [u8; LEN] = $crate::section::view::bytes::<LEN, ROOM>(VIEWS);

            $crate::__view_exports!(VIEWS);
        };
    };
}

/// Lists the reactors a bundle's module holds, checking as it builds that no two share a name (ADR-0065).
///
/// Built for WebAssembly, it writes the `bloomery.reactors` section declaring each, and the exports a host runs them
/// through: `aethereal_alloc`, `aethereal_react_start`, and `aethereal_react_resume`, which need the crate's `guest`
/// feature. Built for anything else, it writes nothing more, so a native caller names the reactors' kinds and runs them
/// directly. A module holds views or reactors or programs, never two of them: each writes its own `aethereal_alloc`.
///
/// ```rust
/// use aethereal_data::Plain;
/// use aethereal_bloomery_journal::Entry;
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::{Event, Reactor, ReactorEnv, ReactorName};
///
/// #[derive(Plain)]
/// #[kind(name = "example.reactors.ping")]
/// struct Ping;
///
/// #[derive(Plain)]
/// #[kind(name = "example.reactors.pong")]
/// struct Pong;
///
/// #[derive(Default)]
/// struct Answer;
///
/// impl Reactor for Answer {
///     const NAME: ReactorName = ReactorName::new("answer");
///
///     type Subscribes = (Event<Ping>,);
///     type Reads = ();
///     type Emits = (Event<Pong>,);
///     type Config = ();
///
///     async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
///         Ok(env.emit(&Pong)?)
///     }
/// }
///
/// aethereal_bloomery_reactor::reactors!(Answer);
/// ```
///
/// Two reactors of one name stop the build.
///
/// ```compile_fail
/// use aethereal_data::Plain;
/// use aethereal_bloomery_journal::Entry;
/// use aethereal_bloomery_program::FaultError;
/// use aethereal_bloomery_reactor::{Event, Reactor, ReactorEnv, ReactorName};
///
/// #[derive(Plain)]
/// #[kind(name = "example.reactors.pong")]
/// struct Pong;
///
/// #[derive(Default)]
/// struct Answer;
///
/// impl Reactor for Answer {
///     const NAME: ReactorName = ReactorName::new("answer");
///
///     type Subscribes = ();
///     type Reads = ();
///     type Emits = (Event<Pong>,);
///     type Config = ();
///
///     async fn react(&self, _: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
///         Ok(env.emit(&Pong)?)
///     }
/// }
///
/// #[derive(Default)]
/// struct Ignore;
///
/// impl Reactor for Ignore {
///     const NAME: ReactorName = ReactorName::new("answer");
///
///     type Subscribes = ();
///     type Reads = ();
///     type Emits = ();
///     type Config = ();
///
///     async fn react(&self, _: &Entry, _: &mut ReactorEnv) -> Result<(), FaultError> {
///         Ok(())
///     }
/// }
///
/// aethereal_bloomery_reactor::reactors!(Answer, Ignore);
/// ```
#[macro_export]
macro_rules! reactors {
    ($($reactor:ty),+ $(,)?) => {
        const _: () = {
            const REACTORS: &[&$crate::DeclaredReactor] = &[$(&$crate::DeclaredReactor::of::<$reactor>()),+];
            assert!($crate::section::reactor::distinct(REACTORS), "a bundle's reactors have distinct names");
        };

        #[cfg(target_family = "wasm")]
        const _: () = {
            const REACTORS: &[&$crate::DeclaredReactor] = &[$(&$crate::DeclaredReactor::of::<$reactor>()),+];
            const ROOM: usize = $crate::section::reactor::room(REACTORS);
            const LEN: usize = $crate::section::reactor::len::<ROOM>(REACTORS);
            #[unsafe(link_section = "bloomery.reactors")]
            #[used]
            static SECTION: [u8; LEN] = $crate::section::reactor::bytes::<LEN, ROOM>(REACTORS);

            $crate::__reactor_exports!(REACTORS);
        };
    };
}

/// The exports a view module's host runs it through, over its views `$views`.
#[cfg(feature = "guest")]
#[doc(hidden)]
#[macro_export]
macro_rules! __view_exports {
    ($views:ident) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn aethereal_alloc(len: u32) -> u32 {
            $crate::guest::view_alloc(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn aethereal_view_init(len: u32) -> u64 {
            $crate::guest::view_init($views, len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn aethereal_view_fold(len: u32) -> u64 {
            $crate::guest::view_fold(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn aethereal_view_resume(len: u32) -> u64 {
            $crate::guest::view_resume(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn aethereal_view_query(len: u32) -> u64 {
            $crate::guest::view_query(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn aethereal_view_snapshot() -> u64 {
            $crate::guest::view_snapshot()
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn aethereal_view_restore(len: u32) -> u64 {
            $crate::guest::view_restore(len)
        }
    };
}

/// Without the `guest` feature, a module has nothing to keep its view in between its exports' calls.
#[cfg(not(feature = "guest"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __view_exports {
    ($views:ident) => {
        compile_error!("a view bundle built for WebAssembly needs `aethereal-bloomery-reactor`'s `guest` feature");
    };
}

/// The exports a reactor module's host runs it through, over its reactors `$reactors`.
#[cfg(feature = "guest")]
#[doc(hidden)]
#[macro_export]
macro_rules! __reactor_exports {
    ($reactors:ident) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn aethereal_alloc(len: u32) -> u32 {
            $crate::guest::reactor_alloc(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn aethereal_react_start(len: u32) -> u64 {
            $crate::guest::react_start($reactors, len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn aethereal_react_resume(len: u32) -> u64 {
            $crate::guest::react_resume(len)
        }
    };
}

/// Without the `guest` feature, a module has nothing to keep its reaction in between its exports' calls.
#[cfg(not(feature = "guest"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __reactor_exports {
    ($reactors:ident) => {
        compile_error!("a reactor bundle built for WebAssembly needs `aethereal-bloomery-reactor`'s `guest` feature");
    };
}

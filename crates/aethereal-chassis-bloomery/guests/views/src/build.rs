//! [`BuildView`]: pure view of Bloomery's Sabi builds (ADR-0071): the toolchain and base layer seeded for them, and
//! every build the journal records, folded by the build crate's own [`BuildProgress`].

use aethereal_bloomery_build::{
    BaseLayer, BuildCompleted, BuildFailed, BuildProgress, BuildRecord, BuildRequested, BuildStatus, SabiToolchain,
    StepCompleted, StepFailed,
};
use aethereal_bloomery_journal::{Entry, Head, HeadMoved, Ref, Seq, Symbol};
use aethereal_bloomery_program::FaultError;
use aethereal_bloomery_reactor::{Event, OnFold, View, ViewEnv, ViewName, dispatch_fold};
use aethereal_data::{Plain, text};
use alloc::vec::Vec;

/// The head pointing at the [`SabiToolchain`] a build requested without naming one is built with.
pub const SABI_TOOLCHAIN: Head<SabiToolchain> = Head::new(Symbol::new("build/toolchain"));

/// The head pointing at the [`BaseLayer`] a build requested without naming one compiles against.
pub const BASE_LAYER: Head<BaseLayer> = Head::new(Symbol::new("build/base"));

/// Query asked of [`BuildView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_query")]
pub enum BuildQuery {
    /// The seeded toolchain and base layer, the active build, every queued one, and the `recent` latest that ended.
    Overview {
        /// The most ended builds answered, latest first.
        recent: u32,
    },
    /// The seeded toolchain and base layer, and the build requested at this position alone, wherever it stands.
    Build(Seq),
}

/// One build as [`BuildView`] answers it: the position of its request, which names it, and what its events told.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_entry")]
pub struct BuildEntry {
    /// The position of its [`BuildRequested`].
    pub build: Seq,
    /// Its request, its step counts, the steps that failed, and how it stands: running, or ended with its linked
    /// module's `.wasm` or its failure, each with its diagnostics.
    pub record: BuildRecord,
}

/// Snapshot answered by [`BuildView`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build_snapshot")]
pub struct BuildSnapshot {
    /// The toolchain [`SABI_TOOLCHAIN`] points at, once seeded.
    pub toolchain: Option<Ref<SabiToolchain>>,
    /// The base layer [`BASE_LAYER`] points at, once seeded.
    pub base: Option<Ref<BaseLayer>>,
    /// The build the driver works on: the earliest requested of those that have not ended.
    pub active: Option<BuildEntry>,
    /// The builds waiting for it, in the order requested.
    pub queued: Vec<BuildEntry>,
    /// The builds that ended, latest first.
    pub ended: Vec<BuildEntry>,
}

/// Pure view folded from [`SABI_TOOLCHAIN`] and [`BASE_LAYER`]'s [`HeadMoved`], and every build's events: its
/// [`BuildRequested`], each [`StepCompleted`] and [`StepFailed`], and its [`BuildCompleted`] or [`BuildFailed`].
///
/// The build driver builds one request at a time, in the order requested, so of the builds that have not ended the
/// earliest is the one it works on and the rest wait behind it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BuildView {
    toolchain: Option<Ref<SabiToolchain>>,
    base: Option<Ref<BaseLayer>>,
    progress: BuildProgress,
}

impl BuildView {
    /// The snapshot `query` asks for, from what is folded so far.
    #[must_use]
    pub fn snapshot(&self, query: &BuildQuery) -> BuildSnapshot {
        let mut snapshot = BuildSnapshot { toolchain: self.toolchain, base: self.base, ..BuildSnapshot::default() };
        match *query {
            BuildQuery::Overview { recent } => {
                for (build, record) in self.progress.unfinished() {
                    snapshot.place(BuildEntry { build, record: record.clone() });
                }
                let recent = usize::try_from(recent).unwrap_or(usize::MAX);
                let ended: Vec<(Seq, &BuildRecord)> =
                    self.progress.builds().filter(|(_, record)| record.status != BuildStatus::Running).collect();
                snapshot.ended = ended
                    .into_iter()
                    .rev()
                    .take(recent)
                    .map(|(build, record)| BuildEntry { build, record: record.clone() })
                    .collect();
            }
            BuildQuery::Build(build) => {
                if let Some(record) = self.progress.build(build) {
                    let is_running = record.status == BuildStatus::Running;
                    let has_earlier_running = self.progress.unfinished().any(|(earlier, _)| earlier < build);
                    let entry = BuildEntry { build, record: record.clone() };

                    // An unfinished build is queued only behind an earlier unfinished one, which the driver works on.
                    if is_running && has_earlier_running {
                        snapshot.queued.push(entry);
                    } else if is_running {
                        snapshot.active = Some(entry);
                    } else {
                        snapshot.ended.push(entry);
                    }
                }
            }
        }

        snapshot
    }

    /// Folds one of a build's events into its progress.
    fn progressed(&mut self, entry: &Entry) -> Result<(), FaultError> {
        self.progress.fold(entry).map_err(|error| FaultError::new(text!("a build's event does not read: {error}")))
    }
}

impl BuildSnapshot {
    /// Places the unfinished `entry`, given in the order requested: active when none is yet, queued behind it after.
    fn place(&mut self, entry: BuildEntry) {
        if self.active.is_none() {
            self.active = Some(entry);
        } else {
            self.queued.push(entry);
        }
    }
}

impl View for BuildView {
    const NAME: ViewName = ViewName::new("bloomery.build");
    const DOC: &'static str = "Tracks Bloomery's seeded Sabi toolchain and base layer, and each build: active, \
                               queued, completed with its module, or failed with its diagnostics.";

    type Subscribes = (
        Event<HeadMoved>,
        Event<BuildRequested>,
        Event<StepCompleted>,
        Event<StepFailed>,
        Event<BuildCompleted>,
        Event<BuildFailed>,
    );
    type Query = BuildQuery;
    type Answer = BuildSnapshot;

    async fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
        dispatch_fold(self, entry, env).await
    }

    fn query(&self, query: &Self::Query) -> Result<Self::Answer, FaultError> {
        Ok(self.snapshot(query))
    }
}

impl OnFold<Event<HeadMoved>> for BuildView {
    async fn on(&mut self, _: &Entry, moved: HeadMoved, _: &mut ViewEnv) -> Result<(), FaultError> {
        if moved.symbol == SABI_TOOLCHAIN.symbol()
            && let Some(toolchain) = moved.to.typed::<SabiToolchain>()
        {
            self.toolchain = Some(toolchain);
        } else if moved.symbol == BASE_LAYER.symbol()
            && let Some(base) = moved.to.typed::<BaseLayer>()
        {
            self.base = Some(base);
        }

        Ok(())
    }
}

impl OnFold<Event<BuildRequested>> for BuildView {
    async fn on(&mut self, entry: &Entry, _: BuildRequested, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.progressed(entry)
    }
}

impl OnFold<Event<StepCompleted>> for BuildView {
    async fn on(&mut self, entry: &Entry, _: StepCompleted, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.progressed(entry)
    }
}

impl OnFold<Event<StepFailed>> for BuildView {
    async fn on(&mut self, entry: &Entry, _: StepFailed, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.progressed(entry)
    }
}

impl OnFold<Event<BuildCompleted>> for BuildView {
    async fn on(&mut self, entry: &Entry, _: BuildCompleted, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.progressed(entry)
    }
}

impl OnFold<Event<BuildFailed>> for BuildView {
    async fn on(&mut self, entry: &Entry, _: BuildFailed, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.progressed(entry)
    }
}

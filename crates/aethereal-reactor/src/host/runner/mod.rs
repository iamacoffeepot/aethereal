//! A view's runner: the actor beneath the reactors' root that keeps one view, folds it as the root moves its barrier,
//! answers its queries on its own partition, and warms and swaps in each new version of it (ADR-0065, §6).

mod version;

use super::executor::{SuspendedViewFold, ViewInstance};
use super::jobs::{Folded, InstanceQueried, Opened};
use super::mail::{
    Advance, Deploy, QueryView, Retire, Swap, ViewFaulted, ViewQueried, ViewReached, ViewSwapped, ViewWarmed,
};
use super::root::Reactors;
use super::settings::ViewConfig;
use crate::{ViewFaultReason, ViewName, ViewRef};
use aethereal_actor::guard::Parent;
use aethereal_actor::{Answered, Beginning, Bytes, Fault, Handle, Held, Later, Level, Turn, actor};
use aethereal_data::{Bound, KindKey, Plain};
use aethereal_journal::{ArtifactRead, EntriesRead, ErasedRef, Journal, Seq};
use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::mem;

/// What a view's runner is made from: its view's name, and what it runs its view within.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "aether.reactor.view_runner_config")]
pub struct ViewRunnerConfig {
    /// The view's name, its key beneath the root.
    pub name: ViewName,
    /// Its batches, fuel, memory, and faults' details.
    pub view: ViewConfig,
}

/// A view's runner, at `/reactors/view/<name>` beneath [`Reactors`] (ADR-0065).
///
/// It owns the view serving as a [`ViewInstance`] resource, and the fold of it suspended at a read as a
/// [`SuspendedViewFold`], each given to the job on the compute runner that steps it and handed back in its answer: no
/// lock holds a view. Told to [`Advance`] by the root, it reads the log up to the entry it is told, keeps those of the
/// kinds the view's manifest subscribes to, folds them in batches of `catchup_batch_size`, reading what a fold cites
/// from the journal, and tells the root it is [`ViewReached`]. It answers each [`QueryView`] from the view serving,
/// the queries that come while a fold or a query is in flight waiting their turn, and
/// [`Unavailable`](ViewQueried::Unavailable) while no view serves.
///
/// Told to [`Deploy`] another version while one serves, it warms the new one beside it from the log's start, the one
/// serving still folding and answering, and once the new one has folded up to the same entry it tells the root it is
/// [`ViewWarmed`], then swaps it in when the root says to [`Swap`], letting the old go, in one turn. A version that
/// fails as it warms is let go and recorded, the one serving staying; one superseded as it warms is let go at once,
/// what its jobs answer later ignored by its generation.
#[derive(Bound)]
#[kind(name = "aether.reactor.view_runner")]
pub struct ViewRunner {
    config: ViewRunnerConfig,
    /// The furthest entry the root has told it to fold.
    target: Seq,
    /// The furthest entry it has told the root it reached.
    reported: Seq,
    /// The version serving.
    live: Slot,
    /// The version warming beside it.
    warming: Slot,
    /// Whether the root has said to swap the version warming in.
    swap: Order,
    /// The queries waiting for the version serving, in the order asked.
    queries: VecDeque<Waiting>,
    /// The generation of the next version.
    next: u64,
}

/// A place for a version of the view.
#[derive(Bound)]
enum Slot {
    Empty,
    Held(Box<Version>),
}

/// Whether the root has said to swap in the version warming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Order {
    Unordered,
    Ordered(ViewRef),
}

/// A query waiting for the version serving.
#[derive(Bound)]
struct Waiting {
    held: Held<ViewQueried>,
    query: Bytes,
}

/// One version of the view: its module, the kinds it folds, and where its instance stands.
#[derive(Bound)]
struct Version {
    view: ViewRef,
    subscribes: Vec<KindKey>,
    /// Its own, so what a job of a version let go answers is told apart from what one of its successor does.
    generation: u64,
    /// The furthest entry it has folded.
    at: Seq,
    stage: Stage,
    /// Whether the root has been told it is warmed.
    warmed: Told,
}

/// Whether the root has been told a version is warmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Told {
    No,
    Yes,
}

/// Where a version's instance stands.
#[derive(Bound)]
enum Stage {
    /// It is being opened.
    Opening,
    /// It is home, with nothing in flight.
    Idle { instance: Handle<ViewInstance> },
    /// It is home while a page of the log is read for it.
    Paging { instance: Handle<ViewInstance> },
    /// A batch up to `through` is being folded into it.
    Folding { through: Seq },
    /// Its fold of a batch up to `through` waits for its reads of `targets`, each answered into its slot.
    Reading { fold: Handle<SuspendedViewFold>, through: Seq, targets: Vec<ErasedRef>, slots: Vec<Read> },
    /// Its fold of a batch up to `through` is resumed with what it read.
    Resuming { through: Seq },
    /// It answers the queries these hold, in order.
    Querying { held: Vec<Held<ViewQueried>> },
    /// It failed, and holds nothing.
    Faulted,
}

/// One read of a fold's round.
#[derive(Bound)]
enum Read {
    Waiting,
    Found(Bytes),
    Missing,
}

/// Which of the runner's versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Live,
    Warming,
}

/// What a runner keeps for the opening of the version `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.reactor.opening_view")]
pub struct OpeningView {
    pub generation: u64,
}

/// What a runner keeps for a read of the log for the version `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.reactor.paging_view")]
pub struct PagingView {
    pub generation: u64,
}

/// What a runner keeps for a fold, or its resumption, of the version `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.reactor.folding_view")]
pub struct FoldingView {
    pub generation: u64,
}

/// What a runner keeps for the `index`th read of the round of a fold of the version `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.reactor.fetching_view")]
pub struct FetchingView {
    pub generation: u64,
    pub index: u32,
}

/// What a runner keeps for a round of queries of the version `generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.reactor.querying_view")]
pub struct QueryingView {
    pub generation: u64,
}

#[actor(parent = Reactors, key = ViewName, depends(Journal))]
impl ViewRunner {
    /// Begins with no view: the root tells it to [`Deploy`] one.
    fn begin(config: ViewRunnerConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self {
            config,
            target: Seq::ZERO,
            reported: Seq::ZERO,
            live: Slot::Empty,
            warming: Slot::Empty,
            swap: Order::Unordered,
            queries: VecDeque::new(),
            next: 0,
        })
    }

    #[request]
    fn query_view(&mut self, query: QueryView, turn: &mut Turn<'_, Self>) -> Result<Later<ViewQueried>, Fault> {
        let (held, later) = turn.hold();
        if query.view != self.config.name || !self.serves() {
            turn.answer(held, &ViewQueried::Unavailable)?;
            return Ok(later);
        }
        self.queries.push_back(Waiting { held, query: query.query });
        self.pump(turn)?;

        Ok(later)
    }

    #[tell]
    fn deploy(&mut self, deploy: Deploy, turn: &mut Turn<'_, Self, Parent>) -> Result<(), Fault> {
        turn.unguarded(|turn| {
            self.deployed(deploy, turn)?;

            self.pump(turn)
        })
    }

    #[tell]
    fn retire(&mut self, Retire: Retire, turn: &mut Turn<'_, Self, Parent>) -> Result<(), Fault> {
        turn.unguarded(|turn| {
            self.release(Role::Warming, turn)?;
            self.release(Role::Live, turn)?;
            self.swap = Order::Unordered;
            for Waiting { held, .. } in mem::take(&mut self.queries) {
                turn.answer(held, &ViewQueried::Unavailable)?;
            }

            self.pump(turn)
        })
    }

    #[tell]
    fn advance(&mut self, Advance { to }: Advance, turn: &mut Turn<'_, Self, Parent>) -> Result<(), Fault> {
        self.target = self.target.max(to);

        turn.unguarded(|turn| self.pump(turn))
    }

    #[tell]
    fn swap(&mut self, Swap { view }: Swap, turn: &mut Turn<'_, Self, Parent>) -> Result<(), Fault> {
        if let Slot::Held(warming) = &self.warming
            && warming.view == view
        {
            self.swap = Order::Ordered(view);
        }

        turn.unguarded(|turn| self.pump(turn))
    }

    #[answer]
    fn opened(
        &mut self,
        (answered, OpeningView { generation }): (Answered<Opened>, OpeningView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.opened_view(generation, answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn paged(
        &mut self,
        (answered, PagingView { generation }): (Answered<EntriesRead>, PagingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.page_read(generation, answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn folded(
        &mut self,
        (answered, FoldingView { generation }): (Answered<Folded>, FoldingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.fold_stepped(generation, answered, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn fetched(
        &mut self,
        (answered, FetchingView { generation, index }): (Answered<ArtifactRead>, FetchingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let read = match answered {
            Answered::Yes(read) => read,
            Answered::No(_) => ArtifactRead::Failed,
        };
        self.artifact_read(generation, index, read, turn)?;

        self.pump(turn)
    }

    #[answer]
    fn queried(
        &mut self,
        (answered, QueryingView { generation }): (Answered<InstanceQueried>, QueryingView),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.answered(generation, answered, turn)?;

        self.pump(turn)
    }
}

impl ViewRunner {
    /// Whether a version serves queries: one is live, and has not failed.
    fn serves(&self) -> bool {
        match &self.live {
            Slot::Held(live) => !matches!(live.stage, Stage::Faulted),
            Slot::Empty => false,
        }
    }

    /// The version `role` names, when one is held.
    fn slot(&mut self, role: Role) -> Option<&mut Version> {
        let slot = match role {
            Role::Live => &mut self.live,
            Role::Warming => &mut self.warming,
        };
        match slot {
            Slot::Held(version) => Some(version),
            Slot::Empty => None,
        }
    }

    /// Which version is of the generation `generation`: none when it has been let go, so what its job answers is
    /// ignored, and any resource the answer hands dropped with it.
    fn role(&self, generation: u64) -> Option<Role> {
        let is = |slot: &Slot| matches!(slot, Slot::Held(version) if version.generation == generation);
        if is(&self.live) {
            return Some(Role::Live);
        }
        if is(&self.warming) {
            return Some(Role::Warming);
        }

        None
    }

    /// Starts the work each version is free for, swaps in the version warming when it is due, and tells the root how
    /// far the view serving has folded.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.work(Role::Live, turn)?;
        self.work(Role::Warming, turn)?;
        self.swap_when_due(turn)?;

        self.report(turn)
    }

    /// Tells the root the view serving has reached its target: once the version serving has folded up to it, or at
    /// once when nothing will, no version serving or warming, or the one serving having failed.
    fn report(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let reached = match &self.live {
            Slot::Held(live) => match live.stage {
                Stage::Faulted => true,
                Stage::Idle { .. } => live.at == self.target,
                _ => false,
            },
            Slot::Empty => matches!(self.warming, Slot::Empty),
        };

        if reached && self.reported < self.target {
            self.reported = self.target;
            let parent = turn.parent();
            turn.to(parent).send(&ViewReached { name: self.config.name, seq: self.target })?;
        }

        Ok(())
    }

    /// The version warming, once it has folded up to the target: made the one serving at once when none is, and
    /// otherwise said to the root to be warmed, and swapped in once the root says so and the one serving has folded up
    /// to the same entry, or failed.
    fn swap_when_due(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let target = self.target;
        let name = self.config.name;
        let Slot::Held(warming) = &mut self.warming else {
            return Ok(());
        };
        let is_idle = matches!(warming.stage, Stage::Idle { .. });
        let is_caught_up = warming.at == target;
        if !(is_idle && is_caught_up) {
            return Ok(());
        }
        let view = warming.view;

        let Slot::Held(live) = &self.live else {
            return self.swapped(turn);
        };

        if warming.warmed == Told::No {
            warming.warmed = Told::Yes;
            let parent = turn.parent();
            turn.to(parent).send(&ViewWarmed { name, view })?;
        }

        // The one serving swaps out only between its own folds and queries, and at the same entry, so no answer is
        // given from a state the root did not see both at.
        let is_ordered = self.swap == Order::Ordered(view);
        let is_settled = match &live.stage {
            Stage::Faulted => true,
            Stage::Idle { .. } => live.at == target,
            _ => false,
        };
        if is_ordered && is_settled {
            return self.swapped(turn);
        }

        Ok(())
    }

    /// Makes the version warming the one serving, letting the one before it go, and tells the root.
    fn swapped(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.release(Role::Live, turn)?;
        self.live = mem::replace(&mut self.warming, Slot::Empty);
        self.swap = Order::Unordered;
        let Slot::Held(live) = &self.live else {
            return Ok(());
        };
        let swapped = ViewSwapped { name: self.config.name, view: live.view, seq: live.at };
        let parent = turn.parent();
        turn.to(parent).send(&swapped)?;

        Ok(())
    }

    /// Lets go of the version `role` names, and of whatever it holds: given and carried by no mail, its instance or
    /// suspended fold is dropped as the turn ends (ADR-0010). The queries a version serving was answering are answered
    /// unavailable.
    fn release(&mut self, role: Role, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let slot = match role {
            Role::Live => &mut self.live,
            Role::Warming => &mut self.warming,
        };
        let Slot::Held(version) = mem::replace(slot, Slot::Empty) else {
            return Ok(());
        };

        drop_stage(version.stage, turn)
    }

    /// The version `role` names failed at `entry`, for `reason`: it holds nothing more, and the root is told. One
    /// warming is let go, the one serving staying; one serving answers nothing more.
    fn fault(
        &mut self,
        role: Role,
        reason: ViewFaultReason,
        entry: Seq,
        detail: &str,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let name = self.config.name;
        let most = usize::try_from(self.config.view.most_fault_detail_bytes).unwrap_or(usize::MAX);
        let Some(version) = self.slot(role) else {
            return Ok(());
        };
        let view = version.view;
        let stage = mem::replace(&mut version.stage, Stage::Faulted);
        drop_stage(stage, turn)?;

        match role {
            Role::Warming => {
                self.warming = Slot::Empty;
                self.swap = Order::Unordered;
            }
            Role::Live => {
                for Waiting { held, .. } in mem::take(&mut self.queries) {
                    turn.answer(held, &ViewQueried::Unavailable)?;
                }
            }
        }

        turn.log(Level::Warn, format_args!("the view {name} failed at entry {}: {detail}", entry.value()));
        let cut = String::from(&detail[..detail.floor_char_boundary(most)]);
        let Ok(detail) = turn.put_utf8_owned(cut) else {
            return Ok(());
        };
        let parent = turn.parent();
        turn.to(parent).send(&ViewFaulted { name, view, entry, reason, detail })?;

        Ok(())
    }
}

/// Lets go of whatever `stage` holds, and answers the queries it was answering unavailable.
fn drop_stage(stage: Stage, turn: &mut Turn<'_, ViewRunner>) -> Result<(), Fault> {
    match stage {
        Stage::Idle { instance } | Stage::Paging { instance } => {
            let _ = turn.give(instance)?;
        }
        Stage::Reading { fold, .. } => {
            let _ = turn.give(fold)?;
        }
        Stage::Querying { held } => {
            for held in held {
                turn.answer(held, &ViewQueried::Unavailable)?;
            }
        }
        Stage::Opening | Stage::Folding { .. } | Stage::Resuming { .. } | Stage::Faulted => {}
    }

    Ok(())
}

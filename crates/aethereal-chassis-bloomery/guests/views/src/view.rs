//! [`GenesisView`]: pure view tracking Bloomery's active [`Release`], `engine/main` commit, deployed
//! [`AgentSet`], deployed [`StageSet`], and each desk's sessions.

use crate::{DeskId, DeskLife, DeskRequested, DeskSessions, MAIN_SOURCE, RELEASE_HEAD, Release};
use aethereal_bloomery_agent::{ACTIVE_AGENTS, AgentSet};
use aethereal_bloomery_journal::{HeadMoved, Ref};
use aethereal_bloomery_llm::{SessionCancelled, SessionFaulted, SessionId};
use aethereal_bloomery_program::{ACTIVE_STAGES, StageSet};
use aethereal_bloomery_reactor::view;
use aethereal_bloomery_tree::Commit;
use aethereal_data::Plain;
use alloc::collections::BTreeMap;

/// Query asked of [`GenesisView`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.genesis_query")]
pub enum GenesisQuery {
    /// Current release and source head, with no desk's sessions.
    Current,
    /// Current release and source head, with the desk's sessions.
    ForDesk(DeskId),
    /// Current release and source head, with the sessions of the desk that asked for the session, if a desk did.
    DeskOf(SessionId),
}

/// Current `bloomery/active_agents` head state tracked by [`GenesisView`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.active_agents_head")]
pub enum ActiveAgentsHead {
    /// No `ACTIVE_AGENTS` head has landed yet.
    #[default]
    Unset,
    /// Active deployed [`AgentSet`] artifact ref.
    At(Ref<AgentSet>),
}

/// Current `stages/active` head state tracked by [`GenesisView`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.active_stages_head")]
pub enum ActiveStagesHead {
    /// No `ACTIVE_STAGES` head has landed yet.
    #[default]
    Unset,
    /// Active deployed [`StageSet`] artifact ref.
    At(Ref<StageSet>),
}

/// Snapshot answered by [`GenesisView`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.genesis_snapshot")]
pub struct GenesisSnapshot {
    /// Active [`Release`] pointed to by [`RELEASE_HEAD`], once genesis has landed.
    pub release: Option<Ref<Release>>,
    /// Current mutable engine source [`Commit`] pointed to by [`MAIN_SOURCE`].
    pub main_source: Option<Ref<Commit>>,
    /// Active deployed [`AgentSet`] pointed to by [`ACTIVE_AGENTS`].
    pub active_agents: ActiveAgentsHead,
    /// Active deployed [`StageSet`] pointed to by [`ACTIVE_STAGES`].
    pub active_stages: ActiveStagesHead,
    /// The sessions of the desk the query named, once that desk has asked for one.
    pub desk: Option<DeskSessions>,
}

/// Pure view folded from [`HeadMoved`], [`DeskRequested`], [`SessionFaulted`], and [`SessionCancelled`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GenesisView {
    release: Option<Ref<Release>>,
    main_source: Option<Ref<Commit>>,
    active_agents: ActiveAgentsHead,
    active_stages: ActiveStagesHead,
    desks: BTreeMap<DeskId, DeskSessions>,
    /// The desk that asked for each desk session.
    owners: BTreeMap<SessionId, DeskId>,
}

impl GenesisView {
    /// Current folded snapshot, with `desk`'s sessions.
    #[must_use]
    pub fn snapshot(&self, desk: Option<&DeskId>) -> GenesisSnapshot {
        GenesisSnapshot {
            release: self.release,
            main_source: self.main_source,
            active_agents: self.active_agents,
            active_stages: self.active_stages,
            desk: desk.and_then(|desk| self.desks.get(desk)).cloned(),
        }
    }

    /// Folds one [`HeadMoved`] event into this view's tracked singleton heads.
    fn apply_head_moved(&mut self, moved: HeadMoved) {
        match moved.symbol {
            sym if sym == RELEASE_HEAD.symbol() => {
                if let Some(reference) = moved.to.typed::<Release>() {
                    self.release = Some(reference);
                }
            }
            sym if sym == MAIN_SOURCE.symbol() => {
                if let Some(reference) = moved.to.typed::<Commit>() {
                    self.main_source = Some(reference);
                }
            }
            sym if sym == ACTIVE_AGENTS.symbol() => {
                if let Some(reference) = moved.to.typed::<AgentSet>() {
                    self.active_agents = ActiveAgentsHead::At(reference);
                }
            }
            sym if sym == ACTIVE_STAGES.symbol() => {
                if let Some(reference) = moved.to.typed::<StageSet>() {
                    self.active_stages = ActiveStagesHead::At(reference);
                }
            }
            _ => {}
        }
    }

    /// Marks `session` ended when it is its desk's latest.
    fn ended(&mut self, session: &SessionId) {
        let Some(sessions) = self.owners.get(session).and_then(|desk| self.desks.get_mut(desk)) else {
            return;
        };

        if sessions.last.id().as_ref() == Ok(session) {
            sessions.life = DeskLife::Ended;
        }
    }
}

#[view(
    name = "bloomery.genesis",
    doc = "Tracks Bloomery's active release, engine/main commit, active agents/stages, and each desk's sessions.",
    query = GenesisQuery,
    answer = GenesisSnapshot,
)]
impl GenesisView {
    #[query]
    fn query(&self, query: &GenesisQuery) -> Result<GenesisSnapshot> {
        match query {
            GenesisQuery::Current => Ok(self.snapshot(None)),
            GenesisQuery::ForDesk(desk) => Ok(self.snapshot(Some(desk))),
            GenesisQuery::DeskOf(session) => Ok(self.snapshot(self.owners.get(session))),
        }
    }

    #[on]
    fn head_moved(&mut self, moved: HeadMoved) -> Result<()> {
        self.apply_head_moved(moved);

        Ok(())
    }

    #[on]
    fn desk_requested(&mut self, requested: DeskRequested) -> Result<()> {
        let session = requested.session;
        let Ok(id) = session.id() else {
            return Ok(());
        };
        self.owners.insert(id, session.desk.clone());
        let fresh = DeskSessions { last: session.clone(), life: DeskLife::Live };
        let Some(sessions) = self.desks.get_mut(&session.desk) else {
            self.desks.insert(session.desk, fresh);
            return Ok(());
        };

        // A request to the desk's latest session, or to an earlier one, leaves what is known of the latest as it is.
        if session.follows(&sessions.last) {
            *sessions = fresh;
        }

        Ok(())
    }

    #[on]
    fn session_faulted(&mut self, faulted: SessionFaulted) -> Result<()> {
        self.ended(&faulted.session);

        Ok(())
    }

    #[on]
    fn session_cancelled(&mut self, cancelled: SessionCancelled) -> Result<()> {
        self.ended(&cancelled.session);

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{ActiveStagesHead, GenesisView};
    use aethereal_bloomery_journal::{Batch, Blob, Head, Ref, Symbol};
    use aethereal_bloomery_program::{ACTIVE_STAGES, StageSet};
    use aethereal_data::FixedStr;
    use alloc::collections::BTreeMap;

    #[test]
    fn genesis_view_folds_active_stages_head_and_ignores_unrelated_or_wrong_kind_moves() {
        // Catches `GenesisView` missing `stages/active` head moves or accepting wrong-kind targets onto `active_stages`.
        let mut view = GenesisView::default();
        assert_eq!(view.snapshot(None).active_stages, ActiveStagesHead::Unset);

        let mut batch = Batch::new();
        let blob_a = batch.stage(&Blob(alloc::vec![1, 2, 3])).expect("stage blob a");
        let blob_b = batch.stage(&Blob(alloc::vec![4, 5, 6])).expect("stage blob b");
        let mut set_a = BTreeMap::new();
        set_a.insert(FixedStr::<64>::try_from("stage-a").expect("key"), blob_a);
        let mut set_b = BTreeMap::new();
        set_b.insert(FixedStr::<64>::try_from("stage-b").expect("key"), blob_b);
        let ref_a: Ref<StageSet> = batch.stage(&StageSet { bundles: set_a }).expect("stage set a");
        let ref_b: Ref<StageSet> = batch.stage(&StageSet { bundles: set_b }).expect("stage set b");

        view.apply_head_moved(ACTIVE_STAGES.move_to(ref_a).into_event());
        assert_eq!(view.snapshot(None).active_stages, ActiveStagesHead::At(ref_a));

        // Wrong kind on `stages/active` must be ignored without clearing the deployed set.
        let wrong_head: Head<Blob> = Head::new(ACTIVE_STAGES.symbol());
        view.apply_head_moved(wrong_head.move_to(blob_a).into_event());
        assert_eq!(view.snapshot(None).active_stages, ActiveStagesHead::At(ref_a));

        // Unrelated head move must leave `active_stages` unchanged.
        let other_head: Head<StageSet> = Head::new(Symbol::new("branch/other"));
        view.apply_head_moved(other_head.move_to(ref_b).into_event());
        assert_eq!(view.snapshot(None).active_stages, ActiveStagesHead::At(ref_a));

        // Subsequent valid move updates `active_stages` to the newest set.
        view.apply_head_moved(ACTIVE_STAGES.move_to(ref_b).into_event());
        assert_eq!(view.snapshot(None).active_stages, ActiveStagesHead::At(ref_b));
    }
}

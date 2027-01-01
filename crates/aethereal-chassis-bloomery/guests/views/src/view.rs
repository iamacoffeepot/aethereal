//! [`GenesisView`]: pure view tracking Bloomery's active [`Release`], `engine/main` commit, and each desk's
//! sessions.

use crate::{DeskId, DeskLife, DeskRequested, DeskSessions, MAIN_SOURCE, RELEASE_HEAD, Release};
use aethereal_bloomery_agent::{ACTIVE_AGENTS, AgentSet};
use aethereal_bloomery_journal::{HeadMoved, Ref};
use aethereal_bloomery_llm::{SessionCancelled, SessionFaulted, SessionId};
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
    /// The sessions of the desk the query named, once that desk has asked for one.
    pub desk: Option<DeskSessions>,
}

/// Pure view folded from [`HeadMoved`], [`DeskRequested`], [`SessionFaulted`], and [`SessionCancelled`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GenesisView {
    release: Option<Ref<Release>>,
    main_source: Option<Ref<Commit>>,
    active_agents: ActiveAgentsHead,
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
            desk: desk.and_then(|desk| self.desks.get(desk)).cloned(),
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
    doc = "Tracks Bloomery's active release, engine/main commit, and each desk's sessions.",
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
            _ => {}
        }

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

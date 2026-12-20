//! [`GenesisView`]: pure view tracking Bloomery's active [`Release`], `engine/main` commit, and each desk's
//! sessions.

use crate::{DeskId, DeskLife, DeskRequested, DeskSessions, MAIN_SOURCE, RELEASE_HEAD, Release};
use aethereal_bloomery_journal::{Entry, HeadMoved, Ref};
use aethereal_bloomery_llm::{SessionCancelled, SessionFaulted, SessionId};
use aethereal_bloomery_program::FaultError;
use aethereal_bloomery_reactor::{Event, OnFold, View, ViewEnv, ViewName, dispatch_fold};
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

/// Snapshot answered by [`GenesisView`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.genesis_snapshot")]
pub struct GenesisSnapshot {
    /// Active [`Release`] pointed to by [`RELEASE_HEAD`], once genesis has landed.
    pub release: Option<Ref<Release>>,
    /// Current mutable engine source [`Commit`] pointed to by [`MAIN_SOURCE`].
    pub main_source: Option<Ref<Commit>>,
    /// The sessions of the desk the query named, once that desk has asked for one.
    pub desk: Option<DeskSessions>,
}

/// Pure view folded from [`HeadMoved`], [`DeskRequested`], [`SessionFaulted`], and [`SessionCancelled`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GenesisView {
    release: Option<Ref<Release>>,
    main_source: Option<Ref<Commit>>,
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

impl View for GenesisView {
    const NAME: ViewName = ViewName::new("bloomery.genesis");
    const DOC: &'static str = "Tracks Bloomery's active release, engine/main commit, and each desk's sessions.";

    type Subscribes = (Event<HeadMoved>, Event<DeskRequested>, Event<SessionFaulted>, Event<SessionCancelled>);
    type Query = GenesisQuery;
    type Answer = GenesisSnapshot;

    async fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
        dispatch_fold(self, entry, env).await
    }

    fn query(&self, query: &Self::Query) -> Result<Self::Answer, FaultError> {
        match query {
            GenesisQuery::Current => Ok(self.snapshot(None)),
            GenesisQuery::ForDesk(desk) => Ok(self.snapshot(Some(desk))),
            GenesisQuery::DeskOf(session) => Ok(self.snapshot(self.owners.get(session))),
        }
    }
}

impl OnFold<Event<HeadMoved>> for GenesisView {
    async fn on(&mut self, _: &Entry, moved: HeadMoved, _: &mut ViewEnv) -> Result<(), FaultError> {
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
            _ => {}
        }

        Ok(())
    }
}

impl OnFold<Event<DeskRequested>> for GenesisView {
    async fn on(&mut self, _: &Entry, requested: DeskRequested, _: &mut ViewEnv) -> Result<(), FaultError> {
        let session = requested.session;
        let Ok(id) = session.id() else {
            return Ok(());
        };
        self.owners.insert(id, session.desk.clone());
        let fresh = DeskSessions { last: session.clone(), life: DeskLife::Live };
        let sessions = self.desks.entry(session.desk.clone()).or_insert_with(|| fresh.clone());

        // A request to the desk's latest session, or to an earlier one, leaves what is known of the latest as it is.
        if session.follows(&sessions.last) {
            *sessions = fresh;
        }

        Ok(())
    }
}

impl OnFold<Event<SessionFaulted>> for GenesisView {
    async fn on(&mut self, _: &Entry, faulted: SessionFaulted, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.ended(&faulted.session);

        Ok(())
    }
}

impl OnFold<Event<SessionCancelled>> for GenesisView {
    async fn on(&mut self, _: &Entry, cancelled: SessionCancelled, _: &mut ViewEnv) -> Result<(), FaultError> {
        self.ended(&cancelled.session);

        Ok(())
    }
}

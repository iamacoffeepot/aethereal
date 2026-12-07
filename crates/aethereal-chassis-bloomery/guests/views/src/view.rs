//! [`GenesisView`]: pure Mobius view tracking Bloomery's active [`Release`], `engine/main` commit, and active desk
//! session identifier.

use crate::{DESK_SESSION_PREFIX, MAIN_SOURCE, RELEASE_HEAD, Release};
use aethereal_data::Plain;
use aethereal_mobius_journal::{Entry, HeadMoved, Ref};
use aethereal_mobius_llm::{SessionCancelled, SessionFaulted, SessionId, SessionOpened};
use aethereal_mobius_program::FaultError;
use aethereal_mobius_reactor::{Event, OnFold, View, ViewEnv, ViewName, dispatch_fold};
use aethereal_mobius_tree::Commit;

/// Query asked of [`GenesisView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.genesis_query")]
pub enum GenesisQuery {
    /// Current release, source head, and desk session state.
    Current,
}

/// Snapshot answered by [`GenesisView`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.genesis_snapshot")]
pub struct GenesisSnapshot {
    /// Active [`Release`] pointed to by [`RELEASE_HEAD`], once genesis has landed.
    pub release: Option<Ref<Release>>,
    /// Current mutable engine source [`Commit`] pointed to by [`MAIN_SOURCE`].
    pub main_source: Option<Ref<Commit>>,
    /// Currently live (non-terminal) Bloomery desk session, if one is open.
    pub active_session: Option<SessionId>,
    /// Most recently opened Bloomery desk session (even if faulted or cancelled), so the UI can inspect its history.
    pub last_session: Option<SessionId>,
    /// Next monotonic suffix (`1`, `2`, …) used when opening a fresh `bloomery-desk-<n>` session.
    pub next_session_number: u64,
}

/// Pure view folded from [`HeadMoved`], [`SessionOpened`], [`SessionFaulted`], and [`SessionCancelled`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenesisView {
    release: Option<Ref<Release>>,
    main_source: Option<Ref<Commit>>,
    active_session: Option<SessionId>,
    last_session: Option<SessionId>,
    next_session_number: u64,
}

impl Default for GenesisView {
    fn default() -> Self {
        Self { release: None, main_source: None, active_session: None, last_session: None, next_session_number: 1 }
    }
}

impl GenesisView {
    /// Current folded snapshot.
    #[must_use]
    pub fn snapshot(&self) -> GenesisSnapshot {
        GenesisSnapshot {
            release: self.release,
            main_source: self.main_source,
            active_session: self.active_session.clone(),
            last_session: self.last_session.clone(),
            next_session_number: self.next_session_number,
        }
    }
}

impl View for GenesisView {
    const NAME: ViewName = ViewName::new("bloomery.genesis");
    const DOC: &'static str = "Tracks Bloomery's active release, engine/main commit, and desk session lifecycle.";

    type Subscribes = (Event<HeadMoved>, Event<SessionOpened>, Event<SessionFaulted>, Event<SessionCancelled>);
    type Query = GenesisQuery;
    type Answer = GenesisSnapshot;

    async fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
        dispatch_fold(self, entry, env).await
    }

    fn query(&self, query: &Self::Query) -> Result<Self::Answer, FaultError> {
        match query {
            GenesisQuery::Current => Ok(self.snapshot()),
        }
    }
}

impl OnFold<Event<HeadMoved>> for GenesisView {
    async fn on(&mut self, _: &Entry, moved: HeadMoved, _: &mut ViewEnv) -> Result<(), FaultError> {
        if moved.symbol == RELEASE_HEAD.symbol()
            && let Some(reference) = moved.to.typed::<Release>()
        {
            self.release = Some(reference);
        } else if moved.symbol == MAIN_SOURCE.symbol()
            && let Some(reference) = moved.to.typed::<Commit>()
        {
            self.main_source = Some(reference);
        }

        Ok(())
    }
}

impl OnFold<Event<SessionOpened>> for GenesisView {
    async fn on(&mut self, _: &Entry, opened: SessionOpened, _: &mut ViewEnv) -> Result<(), FaultError> {
        if let Some(suffix) = opened.session.as_str().strip_prefix(DESK_SESSION_PREFIX) {
            if let Ok(number) = suffix.parse::<u64>() {
                self.next_session_number = self.next_session_number.max(number.saturating_add(1));
            }
            self.active_session = Some(opened.session.clone());
            self.last_session = Some(opened.session);
        }

        Ok(())
    }
}

impl OnFold<Event<SessionFaulted>> for GenesisView {
    async fn on(&mut self, _: &Entry, faulted: SessionFaulted, _: &mut ViewEnv) -> Result<(), FaultError> {
        if self.active_session.as_ref() == Some(&faulted.session) {
            self.active_session = None;
        }

        Ok(())
    }
}

impl OnFold<Event<SessionCancelled>> for GenesisView {
    async fn on(&mut self, _: &Entry, cancelled: SessionCancelled, _: &mut ViewEnv) -> Result<(), FaultError> {
        if self.active_session.as_ref() == Some(&cancelled.session) {
            self.active_session = None;
        }

        Ok(())
    }
}

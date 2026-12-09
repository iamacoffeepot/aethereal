//! [`BranchView`]: pure view of Bloomery's source heads (ADR-0071): `engine/main`, `engine/upstream`,
//! `engine/deployed`, and each named `branch/<name>`, every one with the commit it points at and that commit's tree.

use crate::{BRANCH_PREFIX, DEPLOYED_SOURCE, MAIN_SOURCE, UPSTREAM_SOURCE};
use aethereal_bloomery_journal::{Entry, Head, HeadMoved, Ref, Symbol, SymbolError};
use aethereal_bloomery_llm::SessionId;
use aethereal_bloomery_program::FaultError;
use aethereal_bloomery_reactor::{Event, OnFold, View, ViewEnv, ViewName, dispatch_fold};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_data::{Plain, text};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// The feature branch a desk session edits on: `branch/desk-<session>`, made from `engine/main` as the session opens.
///
/// # Errors
///
/// [`SymbolError`] when the session's identifier holds what a head's symbol cannot: a space, or text past ASCII.
pub fn desk_branch(session: &SessionId) -> Result<Head<Commit>, SymbolError> {
    Symbol::parse(&text!("{BRANCH_PREFIX}desk-{}", session.as_str())).map(Head::new)
}

/// Whether `symbol` names a source head [`BranchView`] follows: one of the engine's three, or a named branch.
#[must_use]
pub fn is_source_head(symbol: Symbol) -> bool {
    let engine = [MAIN_SOURCE, UPSTREAM_SOURCE, DEPLOYED_SOURCE].map(|head| head.symbol());

    engine.contains(&symbol) || symbol.as_str().starts_with(BRANCH_PREFIX)
}

/// One source head: its symbol, the commit it points at, and that commit's tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_head")]
pub struct BranchHead {
    /// The head's symbol: `engine/main`, `engine/upstream`, `engine/deployed`, or `branch/<name>`.
    pub head: Symbol,
    /// The commit it points at.
    pub commit: Ref<Commit>,
    /// The commit's tree.
    pub tree: Ref<Tree>,
}

/// Query asked of [`BranchView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_query")]
pub enum BranchQuery {
    /// Every source head.
    All,
}

/// Snapshot answered by [`BranchView`]: every source head set, in the order of their symbols.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.branch_snapshot")]
pub struct BranchSnapshot {
    /// Each head.
    pub heads: Vec<BranchHead>,
}

impl BranchSnapshot {
    /// The head `head` names, when it is set.
    #[must_use]
    pub fn get(&self, head: Symbol) -> Option<&BranchHead> {
        self.heads.iter().find(|branch| branch.head == head)
    }

    /// Whether `engine/deployed` points at the commit `engine/main` does: the code live is the canonical source.
    #[must_use]
    pub fn deployed_is_main(&self) -> bool {
        let main = self.get(MAIN_SOURCE.symbol()).map(|head| head.commit);
        let deployed = self.get(DEPLOYED_SOURCE.symbol()).map(|head| head.commit);

        main.is_some() && main == deployed
    }
}

/// Pure view folded from each [`HeadMoved`] of a source head ([`is_source_head`]), reading the commit it moved to for
/// its tree.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BranchView {
    heads: BTreeMap<Symbol, BranchHead>,
}

impl View for BranchView {
    const NAME: ViewName = ViewName::new("bloomery.branches");
    const DOC: &'static str = "Tracks Bloomery's source heads: engine/main, engine/upstream, engine/deployed, and \
                               each branch/<name>, with the commit and tree each points at.";

    type Subscribes = (Event<HeadMoved>,);
    type Query = BranchQuery;
    type Answer = BranchSnapshot;

    async fn fold(&mut self, entry: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
        dispatch_fold(self, entry, env).await
    }

    fn query(&self, query: &Self::Query) -> Result<Self::Answer, FaultError> {
        match query {
            BranchQuery::All => Ok(BranchSnapshot { heads: self.heads.values().copied().collect() }),
        }
    }
}

impl OnFold<Event<HeadMoved>> for BranchView {
    async fn on(&mut self, _: &Entry, moved: HeadMoved, env: &mut ViewEnv) -> Result<(), FaultError> {
        if !is_source_head(moved.symbol) {
            return Ok(());
        }
        let Some(commit) = moved.to.typed::<Commit>() else {
            return Ok(());
        };

        let tree = env
            .read(commit)
            .await
            .map_err(|error| FaultError::new(text!("the commit of `{}` does not read: {error:?}", moved.symbol)))?
            .tree;
        self.heads.insert(moved.symbol, BranchHead { head: moved.symbol, commit, tree });

        Ok(())
    }
}

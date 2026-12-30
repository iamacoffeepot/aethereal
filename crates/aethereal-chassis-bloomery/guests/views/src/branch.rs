//! [`BranchView`]: pure view of Bloomery's source heads (ADR-0071): `engine/main`, `engine/upstream`,
//! `engine/deployed`, and each named `branch/<name>`, every one with the commit it points at and that commit's tree.

use crate::{BRANCH_PREFIX, DEPLOYED_SOURCE, MAIN_SOURCE, PROJECT_PREFIX, UPSTREAM_SOURCE};
use aethereal_bloomery_journal::{Head, HeadMoved, Ref, Symbol, SymbolError};
use aethereal_bloomery_llm::SessionId;
use aethereal_bloomery_program::FaultError;
use aethereal_bloomery_reactor::view;
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_data::{Plain, Str, text};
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

/// Whether `symbol` names a source head [`BranchView`] follows: one of the engine's three, a named `branch/*`, or a
/// standalone `project/*` head.
#[must_use]
pub fn is_source_head(symbol: Symbol) -> bool {
    let engine = [MAIN_SOURCE, UPSTREAM_SOURCE, DEPLOYED_SOURCE].map(|head| head.symbol());
    let is_engine = engine.contains(&symbol);
    let is_branch = symbol.as_str().starts_with(BRANCH_PREFIX);
    let is_project = symbol.as_str().starts_with(PROJECT_PREFIX);

    is_engine || is_branch || is_project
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

#[view(
    name = "bloomery.branches",
    doc = "Tracks Bloomery's source branch heads (`engine/main`, `engine/upstream`, and `branch/*`).",
    query = BranchQuery,
    answer = BranchSnapshot,
)]
impl BranchView {
    #[query]
    fn query(&self, query: &BranchQuery) -> Result<BranchSnapshot, FaultError> {
        match query {
            BranchQuery::All => Ok(BranchSnapshot { heads: self.heads.values().copied().collect() }),
        }
    }

    #[on]
    async fn head_moved(&mut self, moved: HeadMoved, _: &Entry, env: &mut ViewEnv) -> Result<(), FaultError> {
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

/// Hidden session slot name holding the immutable [`OwnedBranch`] capability for an agent or Swarm session (ADR-0008).
pub const OWNED_BRANCH_SLOT: &str = "owned_branch";

/// Unforgeable actor-style branch ownership capability bound into an agent session (Bloomery ADR-0008).
///
/// Mirrors `ADR-0001`: every agent owns exactly one branch (`branch`) and never mutates any other branch
/// (`engine/main`, `project/*`, another agent's branch, or arbitrary static branch names). Changes to human-owned or
/// other-agent-owned branches flow strictly through mail (agent coordination or the human Review mailbox).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.owned_branch")]
pub struct OwnedBranch {
    /// The single branch this agent owns and may mutate.
    pub branch: Symbol,
    /// Readable base branch this agent forked from (default diff base when submitting patches to Review).
    pub base: Symbol,
}

impl OwnedBranch {
    /// Constructs an ownership capability for `branch` forked from `base`.
    #[must_use]
    pub const fn new(branch: Symbol, base: Symbol) -> Self {
        Self { branch, base }
    }

    /// Authorizes any branch mutation (`commit_workspace`, `submit_patch`, `merge_branch` target, `link_branch`,
    /// `sync_link`, `unlink_branch`) targeting `target`.
    ///
    /// # Errors
    ///
    /// Returns a refusal naming this agent's owned branch when `target` is immutable or belongs to another owner.
    pub fn check_write(self, target: Symbol) -> Result<(), Str> {
        if target == DEPLOYED_SOURCE.symbol() {
            return Err(Str::from_static(
                "`engine/deployed` moves only via `publish_build`, never direct branch edits",
            ));
        }
        if target == UPSTREAM_SOURCE.symbol() {
            return Err(Str::from_static("`engine/upstream` is immutable release source and cannot be mutated"));
        }
        if target == self.branch {
            return Ok(());
        }
        Err(text!(
            "cannot mutate `{target}`: this agent owns only `{}` (send a patch to Review or message the owning agent instead)",
            self.branch
        ))
    }

    /// Refuses creating an arbitrary unowned branch from inside an agent session.
    ///
    /// # Errors
    ///
    /// Always returns a refusal explaining that each agent owns one branch and separate branches belong to spawned
    /// agents or human actions.
    pub fn refuse_create_branch(self, short_name: &str) -> Result<(), Str> {
        Err(text!(
            "cannot create branch `{short_name}`: this agent owns only `{}` (spawn another agent for a separate branch)",
            self.branch
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::{DEPLOYED_SOURCE, MAIN_SOURCE, OwnedBranch, UPSTREAM_SOURCE};
    use aethereal_bloomery_journal::Symbol;

    fn sym(raw: &str) -> Symbol {
        Symbol::parse(raw).expect("valid test symbol")
    }

    #[test]
    fn owned_branch_allows_only_its_own_branch_and_refuses_every_other_head() {
        // Catches any mutation escaping an agent's single owned branch onto main, project heads, other agents'
        // branches, or arbitrary static branch names (Bloomery ADR-0008).
        let owned = OwnedBranch::new(sym("branch/desk-agent-7"), sym("project/2"));

        assert_eq!(owned.branch, sym("branch/desk-agent-7"));
        assert_eq!(owned.base, sym("project/2"));
        assert!(owned.check_write(sym("branch/desk-agent-7")).is_ok());

        for forbidden in [
            MAIN_SOURCE.symbol(),
            DEPLOYED_SOURCE.symbol(),
            UPSTREAM_SOURCE.symbol(),
            sym("project/2"),
            sym("project/1"),
            sym("branch/desk-agent-8"),
            sym("branch/wren"),
        ] {
            assert!(owned.check_write(forbidden).is_err(), "`{forbidden}` must not be writable");
        }
        assert!(owned.refuse_create_branch("scratch").is_err());
    }
}

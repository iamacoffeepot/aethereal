//! The tables of the scopes a holder holds tools in, each apart from every other and from its global table
//! (ADR-0037).

use crate::{Offered, Table, ToolSheet, Tooling};
use aethereal_actor::{Actor, Beginning, ErasedActorRef, Guard, ProtocolRef, Turn};
use aethereal_data::{Bound, FixedStr, KindId, Plain};
use std::collections::BTreeMap;

/// A table of tools apart from the global one, named by the actor type that minted it and a name of that actor's:
/// only an actor's own turn mints a scope in its namespace, so two actor types that pick the same name never share a
/// scope, and no caller names one it was not handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "aether.tools.tool_scope")]
pub struct ToolScope {
    owner: KindId,
    name: FixedStr<32>,
}

impl ToolScope {
    /// The scope named `name` of the actor whose turn `_turn` is.
    #[must_use]
    pub const fn of<A: Actor, F: Guard<A>>(_turn: &Turn<'_, A, F>, name: FixedStr<32>) -> Self {
        Self { owner: KindId::of::<A>(), name }
    }

    /// The scope named `name` of the actor whose beginning `_turn` is.
    #[must_use]
    pub const fn beginning<A: Actor>(_turn: &Beginning<'_, A>, name: FixedStr<32>) -> Self {
        Self { owner: KindId::of::<A>(), name }
    }

    /// The scope's name within its minting actor's namespace.
    #[must_use]
    pub fn name(&self) -> &str {
        self.name.as_str()
    }
}

/// The scopes that hold a tool, each with its table, by the kind of the actor that minted it and then its name: a
/// scope's entry is made by the first offer it holds, and dropped when its last tool goes, so an empty scope is never
/// kept, and `most_tools` bounds the scopes as it bounds the tools.
#[derive(Bound, Default)]
pub struct ScopedTables {
    scopes: BTreeMap<KindId, BTreeMap<FixedStr<32>, Table>>,
}

impl ScopedTables {
    /// No scopes.
    #[must_use]
    pub const fn new() -> Self {
        Self { scopes: BTreeMap::new() }
    }

    /// Holds all of `sheets` for `worker` in `scope`'s table, or none, with `room` the most tools that table may
    /// hold, and says which. A scope left with no tools is not kept.
    pub fn take(
        &mut self,
        scope: ToolScope,
        sheets: Vec<ToolSheet>,
        worker: ProtocolRef<Tooling>,
        room: usize,
    ) -> Offered {
        let owned = self.scopes.entry(scope.owner).or_default();
        let offered = owned.entry(scope.name).or_default().take(sheets, worker, room);
        self.prune(scope);

        offered
    }

    /// Replaces every tool `worker` holds in `scope`'s table with `sheets`, all or none, with `room` the most tools
    /// that table may hold, and says which. When a sheet is refused or the replacement would exceed `room`, every tool
    /// `worker` held in `scope` before stays. A scope left with no tools is not kept.
    pub fn replace(
        &mut self,
        scope: ToolScope,
        sheets: Vec<ToolSheet>,
        worker: ProtocolRef<Tooling>,
        room: usize,
    ) -> Offered {
        let owned = self.scopes.entry(scope.owner).or_default();
        let offered = owned.entry(scope.name).or_default().replace(sheets, worker, room);
        self.prune(scope);

        offered
    }

    /// Stops holding the tool named `name` in `scope`, when `worker` holds it there; a scope left with none is dropped.
    pub fn withdraw(&mut self, scope: ToolScope, name: &str, worker: ProtocolRef<Tooling>) {
        let Some(table) = self.scopes.get_mut(&scope.owner).and_then(|owned| owned.get_mut(&scope.name)) else {
            return;
        };
        table.withdraw(name, worker);
        self.prune(scope);
    }

    /// Stops holding every tool of a worker that has ended, in every scope, and drops each scope left with none.
    pub fn ended(&mut self, worker: ErasedActorRef) {
        self.scopes.retain(|_, owned| {
            owned.retain(|_, table| {
                table.ended(worker);
                !table.is_empty()
            });
            !owned.is_empty()
        });
    }

    /// The table of `scope`: none when it holds no tool.
    #[must_use]
    pub fn table(&self, scope: ToolScope) -> Option<&Table> {
        self.scopes.get(&scope.owner)?.get(&scope.name)
    }

    /// How many tools every scope holds together.
    #[must_use]
    pub fn tool_count(&self) -> usize {
        self.scopes.values().flat_map(BTreeMap::values).map(Table::len).fold(0, usize::saturating_add)
    }

    /// Drops `scope` when it holds no tool, and its owner's entry when that leaves it none.
    fn prune(&mut self, scope: ToolScope) {
        let Some(owned) = self.scopes.get_mut(&scope.owner) else {
            return;
        };
        if owned.get(&scope.name).is_some_and(Table::is_empty) {
            owned.remove(&scope.name);
        }
        if owned.is_empty() {
            self.scopes.remove(&scope.owner);
        }
    }
}

#[cfg(test)]
mod tests;

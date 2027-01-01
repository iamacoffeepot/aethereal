//! Parent-owned O(1) logical slot bindings and monotonic generation counters beside the actor table (ADR-0076).

use crate::by_actor::ByActor;
use crate::id::child_id;
use aethereal_actor::{Effect, What};
use aethereal_data::ActorId;

/// One live parent-owned logical binding mapping a logical slot id to a concrete target actor id (ADR-0076).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub owner: ActorId,
    pub target: ActorId,
}

/// One table binding or generation update collected from a turn and folded after concrete actor table updates
/// (ADR-0076).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingChange {
    Bind { slot_id: ActorId, owner: ActorId, target: ActorId },
    Unbind { slot_id: ActorId, owner: ActorId },
    AdvanceGeneration { slot_id: ActorId, next_generation: u64 },
    Ended(ActorId),
}

impl BindingChange {
    /// Extracts the binding update an effect carries, or `None` when the effect does not touch bindings.
    #[must_use]
    pub fn from_effect(effect: &Effect) -> Option<Self> {
        let by = effect.by();
        match effect.what() {
            What::Bind { slot, target } => Some(Self::Bind { slot_id: child_id(by, slot), owner: by, target: *target }),
            What::Unbind { slot } => Some(Self::Unbind { slot_id: child_id(by, slot), owner: by }),
            What::Close | What::Failed(_) => Some(Self::Ended(by)),
            _ => None,
        }
    }
}

/// Dedicated single-hop logical binding index and monotonic per-slot generation counters stored beside
/// [`super::Actors`] so logical keys never collide with concrete actor paths and non-replaceable actors pay zero
/// per-seat memory overhead (ADR-0076).
#[derive(Default)]
pub struct Bindings {
    /// Logical `slot_id` -> `(owner, target)`.
    slots: ByActor<Binding>,
    /// Reverse index: concrete `target` -> logical slots currently pointing at it.
    bound_to: ByActor<Vec<ActorId>>,
    /// Reverse index: `owner` -> logical slots currently owned by it.
    owned_by: ByActor<Vec<ActorId>>,
    /// Monotonic next generation number per logical `slot_id`, persisted for the engine's life (never deleted).
    generations: ByActor<u64>,
}

impl Bindings {
    /// Whether zero logical bindings are currently active.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// The concrete target id currently bound to logical slot `slot_id`, if any.
    #[must_use]
    pub fn target(&self, slot_id: ActorId) -> Option<ActorId> {
        if self.slots.is_empty() {
            return None;
        }

        self.slots.get(&slot_id.bits()).map(|binding| binding.target)
    }

    /// The next monotonic generation number to allocate for logical slot `slot_id`.
    #[must_use]
    pub fn next_generation(&self, slot_id: ActorId) -> u64 {
        if self.generations.is_empty() {
            return 0;
        }

        self.generations.get(&slot_id.bits()).copied().unwrap_or(0)
    }

    /// Advances the monotonic next generation counter for logical slot `slot_id` to at least `next_generation`.
    pub fn advance_generation(&mut self, slot_id: ActorId, next_generation: u64) {
        let entry = self.generations.entry(slot_id.bits()).or_insert(0);
        if next_generation > *entry {
            *entry = next_generation;
        }
    }

    /// Binds `slot_id` owned by `owner` to concrete `target`, replacing any previous binding at `slot_id`.
    pub fn bind(&mut self, slot_id: ActorId, owner: ActorId, target: ActorId) {
        if let Some(previous) = self.slots.remove(&slot_id.bits()) {
            remove_slot(&mut self.bound_to, previous.target, slot_id);
            remove_slot(&mut self.owned_by, previous.owner, slot_id);
        }
        self.slots.insert(slot_id.bits(), Binding { owner, target });
        self.bound_to.entry(target.bits()).or_default().push(slot_id);
        self.owned_by.entry(owner.bits()).or_default().push(slot_id);
    }

    /// Clears `slot_id` when it is owned by `owner`.
    pub fn unbind(&mut self, slot_id: ActorId, owner: ActorId) {
        if self.slots.is_empty() {
            return;
        }
        let is_owner = self.slots.get(&slot_id.bits()).is_some_and(|binding| binding.owner == owner);
        if !is_owner {
            return;
        }
        if let Some(removed) = self.slots.remove(&slot_id.bits()) {
            remove_slot(&mut self.bound_to, removed.target, slot_id);
            remove_slot(&mut self.owned_by, removed.owner, slot_id);
        }
    }

    /// Auto-clears every binding targeting `actor` and every binding owned by `actor` when `actor` ends (ADR-0076).
    pub fn clear_ended(&mut self, actor: ActorId) {
        if self.slots.is_empty() {
            return;
        }
        if let Some(targeted) = self.bound_to.remove(&actor.bits()) {
            for slot_id in targeted {
                if let Some(removed) = self.slots.remove(&slot_id.bits()) {
                    remove_slot(&mut self.owned_by, removed.owner, slot_id);
                }
            }
        }
        if let Some(owned) = self.owned_by.remove(&actor.bits()) {
            for slot_id in owned {
                if let Some(removed) = self.slots.remove(&slot_id.bits()) {
                    remove_slot(&mut self.bound_to, removed.target, slot_id);
                }
            }
        }
    }
}

/// Removes `slot_id` from the reverse-index list under `key`, dropping the map entry when empty.
fn remove_slot(index: &mut ByActor<Vec<ActorId>>, key: ActorId, slot_id: ActorId) {
    let Some(list) = index.get_mut(&key.bits()) else {
        return;
    };
    list.retain(|&existing| existing != slot_id);
    if list.is_empty() {
        index.remove(&key.bits());
    }
}

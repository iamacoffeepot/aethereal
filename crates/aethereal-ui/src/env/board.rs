//! Multi-layer offscreen pin table ([`EnvBoard`]) used by [`EnvHost`](super::EnvHost).
//!
//! Keeps pinned screens ordered across the three [`PinLayer`] tiers (`Back`, `Board`, `Top`) matching `CorkBoard`,
//! assigns monotonic `u64` actor slots so unpinning or hot-reloading never collides on slot keys, and produces the
//! ordered `DrawList` submitted to `Renderer`.

use super::EnvPinSpec;
use crate::{PinLayer, PinName, SandboxScreen};
use aethereal_actor::ProtocolRef;
use aethereal_data::{ActorId, ActorPath, Bound, KindName};
use aethereal_render::draw_list::{Area, DrawList, Entry};
use core::ops::Range;

/// One live screen pinned inside an [`EnvBoard`].
#[derive(Debug, Bound)]
pub struct EnvBoardPin {
    pub name: PinName,
    pub kind: KindName,
    pub layer: PinLayer,
    pub slot: u64,
    pub actor: ProtocolRef<SandboxScreen>,
    pub actor_id: ActorId,
    pub path: ActorPath,
}

impl EnvBoardPin {
    /// Returns the plain [`EnvPinSpec`] describing this pinned screen.
    #[must_use]
    pub fn spec(&self) -> EnvPinSpec {
        EnvPinSpec { name: self.name.clone(), kind: self.kind.clone(), layer: self.layer }
    }
}

/// Ordered 3-layer pin table (`Back` < `Board` < `Top`) backing one [`EnvHost`](super::EnvHost).
#[derive(Debug, Default, Bound)]
pub struct EnvBoard {
    pins: Vec<EnvBoardPin>,
    next_slot: u64,
}

impl EnvBoard {
    /// Creates an empty [`EnvBoard`].
    #[must_use]
    pub const fn new() -> Self {
        Self { pins: Vec::new(), next_slot: 0 }
    }

    /// Allocates the next monotonic actor slot key for spawning a pinned screen.
    pub fn allocate_slot(&mut self) -> u64 {
        let slot = self.next_slot;
        self.next_slot += 1;

        slot
    }

    /// Returns `true` if a screen with `name` is currently pinned.
    #[must_use]
    pub fn contains_name(&self, name: &PinName) -> bool {
        self.pins.iter().any(|pin| &pin.name == name)
    }

    /// Finds a live pin by its unique [`PinName`].
    #[must_use]
    pub fn find_by_name(&self, name: &PinName) -> Option<&EnvBoardPin> {
        self.pins.iter().find(|pin| &pin.name == name)
    }

    /// Returns indices of all pinned screens implementing `kind`, in bottom-to-top draw order.
    #[must_use]
    pub fn indices_for_kind(&self, kind: &KindName) -> Vec<usize> {
        self.pins.iter().enumerate().filter_map(|(index, pin)| (&pin.kind == kind).then_some(index)).collect()
    }

    /// All pinned screens in bottom-to-top draw order (`Back`, then `Board`, then `Top`).
    #[must_use]
    pub fn pins(&self) -> &[EnvBoardPin] {
        &self.pins
    }

    /// Plain [`EnvPinSpec`] snapshots in bottom-to-top draw order.
    #[must_use]
    pub fn pin_specs(&self) -> Vec<EnvPinSpec> {
        self.pins.iter().map(EnvBoardPin::spec).collect()
    }

    /// Inserts `pin` at the top of its [`PinLayer`].
    pub fn insert(&mut self, pin: EnvBoardPin) {
        let range = self.layer_range(pin.layer);
        self.pins.insert(range.end, pin);
    }

    /// Replaces the live actor behind `self.pins[index]` in-place, preserving `name`, `kind`, `layer`, and draw order.
    ///
    /// Returns the previously bound actor ref so the caller can send `Unpin`.
    pub fn replace_at(
        &mut self,
        index: usize,
        slot: u64,
        actor: ProtocolRef<SandboxScreen>,
        actor_id: ActorId,
        path: ActorPath,
    ) -> Option<ProtocolRef<SandboxScreen>> {
        let entry = self.pins.get_mut(index)?;
        let old_actor = entry.actor;
        entry.slot = slot;
        entry.actor = actor;
        entry.actor_id = actor_id;
        entry.path = path;

        Some(old_actor)
    }

    /// Removes and returns the pin named `name`, if present.
    pub fn remove_by_name(&mut self, name: &PinName) -> Option<EnvBoardPin> {
        let index = self.pins.iter().position(|pin| &pin.name == name)?;

        Some(self.pins.remove(index))
    }

    /// Removes and returns the pin whose live actor has `actor_id`, if present.
    pub fn remove_by_actor_id(&mut self, actor_id: ActorId) -> Option<EnvBoardPin> {
        let index = self.pins.iter().position(|pin| pin.actor_id == actor_id)?;

        Some(self.pins.remove(index))
    }

    /// Drains all pinned screens and returns their actor refs so the caller can unpin them on shutdown.
    pub fn drain_actors(&mut self) -> Vec<ProtocolRef<SandboxScreen>> {
        self.pins.drain(..).map(|pin| pin.actor).collect()
    }

    /// Builds the layered `DrawList` calling every pinned screen in bottom-to-top order over `Area::WINDOW`.
    #[must_use]
    pub fn draw_list(&self) -> DrawList {
        let entries = self.pins.iter().map(|pin| Entry::call_named(&pin.kind, &pin.slot, Area::WINDOW)).collect();

        DrawList { entries }
    }

    /// Half-open index range in `self.pins` belonging to `layer` (empty at its insertion boundary when absent).
    fn layer_range(&self, layer: PinLayer) -> Range<usize> {
        let start = self.pins.iter().position(|pin| pin.layer >= layer).unwrap_or(self.pins.len());
        let end =
            self.pins[start..].iter().position(|pin| pin.layer > layer).map_or(self.pins.len(), |off| start + off);

        start..end
    }
}

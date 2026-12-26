//! A screen's draws, kept by key (ADR-0056: Draws are kept by widget key): each layer of each widget's draws, what it
//! should be, and what the renderer made of it, from the asks under way to its placement. A layout compares what it
//! drew with what is kept: a layer that is gone is released, a new one is made, a changed one is written or moved, and
//! one changed past what a write can change is made anew. An answer for a layer that has since gone, or been made
//! anew, is let go, and what it made released.

use super::orders::Orders;
use super::pictures::Pictures;
use super::popups::Tipping;
use super::program::Made;
use super::{Screen, Sent, Slot, Target};
use crate::draw::{Binding, Content, Placing as Placed, Shape as TextShape};
use crate::marks::Marks;
use crate::tree::KeyPath;
use aethereal_actor::{Answered, Level, Slept, Time};
use aethereal_data::Plain;
use aethereal_render::Release;
use aethereal_render::draw_list::{Entry, Pointer};
use aethereal_render::instances::{Instanced, InstancesId};
use aethereal_render::placement::{
    Bind, Drawn, Filter, Join, Place, Placed as PlaceAnswered, PlacementId, Resource, Sampling, Wrap,
};
use aethereal_render::text::{
    Clip, CreateText, Layer as TextLayer, MoveText, PlaceText, RewrapText, Run, TextId, TextJoin, TextMade, TextPlaced,
    UpdateText, WriteText,
};
use core::fmt::Debug;
use core::mem;
use core::time::Duration;

/// How long an off-screen layer stays warm on the GPU in dormant state before being retired.
pub const DORMANT_TTL: Duration = Duration::from_secs(5);

/// Maximum number of off-screen dormant state layers kept warm on the GPU per screen; older dormant layers
/// are evicted first when exceeded.
pub const MAX_DORMANT_LAYERS: usize = 256;

/// Whether a dormancy sweep timer is currently armed on a [`Screen`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub(super) enum DormantSweep {
    /// No sweep timer is in flight.
    Idle,
    /// A sweep timer for `epoch` is scheduled to fire at or after `until`.
    Armed { epoch: u64, until: Time },
}

/// Where an allocated layer stands in the viewport residency FSM:
/// absent from `Screen::layers` (`Unallocated`) -> `Active` <-> `Dormant` -> retired (`Unallocated`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub(super) enum Residency {
    /// Inside its culling window (`in_margin`) and listed in `Screen::order`.
    Active,
    /// Outside its culling window (`!in_margin`) while its widget stays in the tree: omitted from `Screen::order`
    /// while its GPU resources remain warm since `since` for instant scroll-back until [`DORMANT_TTL`] or
    /// [`MAX_DORMANT_LAYERS`] evicts it.
    Dormant { since: Time },
}

/// Where a draw is kept: its widget's key path, and its place among the widget's layers.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Plain)]
pub struct DrawKey {
    pub path: KeyPath,
    pub layer: u32,
}

/// The instances of a layer of quads were asked for: the layer, and the number of the making.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.instancing")]
pub struct Instancing {
    key: DrawKey,
    serial: u64,
}

/// The placement of a layer of quads was asked for, over its instances.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.placing")]
pub struct Placing {
    key: DrawKey,
    serial: u64,
    instances: InstancesId,
}

/// A layer's text was asked for.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.texting")]
pub struct Texting {
    key: DrawKey,
    serial: u64,
}

/// A layer's text was made, and its placement asked for.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.text_placing")]
pub struct TextPlacing {
    key: DrawKey,
    serial: u64,
}

/// One layer of a widget's draws: where it is kept, what it should be, and what the renderer made of it.
#[derive(Debug, Clone, PartialEq, Plain)]
pub(super) struct Layer {
    key: DrawKey,
    content: Content,
    stage: Stage,
    residency: Residency,
}

/// What the renderer made of a layer, and what it holds of it: a layer of quads, its instances and its placement,
/// with the records written to them; a text, the text and its placement, with the runs written and where it was
/// placed.
#[derive(Debug, Clone, PartialEq, Plain)]
enum Stage {
    /// Its instances are asked for, holding `written`.
    Instancing { serial: u64, capacity: u32, written: Vec<u8> },
    /// Its placement is asked for.
    Placing { serial: u64, instances: InstancesId, capacity: u32, written: Vec<u8> },
    /// It is drawn by `placement`.
    Quads { instances: InstancesId, placement: PlacementId, capacity: u32, written: Vec<u8> },
    /// Its text is asked for, laid out of `written` with `shaped`.
    Texting { serial: u64, written: Vec<Run>, shaped: TextShape },
    /// Its text is made, and its placement asked for at `placed`.
    TextPlacing { serial: u64, text: TextId, written: Vec<Run>, shaped: TextShape, placed: Placed },
    /// It is drawn by `placement`.
    Text { text: TextId, placement: PlacementId, written: Vec<Run>, shaped: TextShape, placed: Placed },
}

impl Layer {
    /// Where it is kept.
    pub(super) const fn key(&self) -> &DrawKey {
        &self.key
    }

    /// What it should be.
    #[cfg(test)]
    pub(super) const fn content(&self) -> &Content {
        &self.content
    }

    /// Whether this layer is currently active (listed in `Screen::order`).
    pub(super) const fn is_active(&self) -> bool {
        matches!(self.residency, Residency::Active)
    }

    /// Its current viewport residency state.
    #[cfg(test)]
    pub(super) const fn residency(&self) -> Residency {
        self.residency
    }

    /// Whether something of it is still being made, so no list may name it yet.
    pub(super) const fn is_making(&self) -> bool {
        matches!(
            self.stage,
            Stage::Instancing { .. } | Stage::Placing { .. } | Stage::Texting { .. } | Stage::TextPlacing { .. }
        )
    }

    /// Its entry in the screen's list, once it is placed: drawn, and not there to the pointer.
    pub(super) const fn entry(&self) -> Option<Entry> {
        match self.stage {
            Stage::Quads { placement, .. } | Stage::Text { placement, .. } => {
                Some(Entry::Draw { placement, pointer: Pointer::Ignores })
            }
            Stage::Instancing { .. } | Stage::Placing { .. } | Stage::Texting { .. } | Stage::TextPlacing { .. } => {
                None
            }
        }
    }

    /// Whether this active, placed layer can be updated in place with `content` without reallocating or changing the
    /// draw list.
    pub fn can_update_in_place(&self, content: &Content) -> bool {
        self.is_active() && !self.is_making() && self.holds(content)
    }

    /// Updates this layer's content in place and emits any minimal GPU update orders (`WriteInstances` / `MoveText` /
    /// `WriteText` / `UpdateText`).
    pub fn update_in_place(&mut self, content: Content, orders: &mut Orders) {
        self.content = content;
        self.settle(orders);
    }

    /// Releases what the renderer made of it and holds: what an answer still to come makes is released as it comes.
    pub(super) fn release(&self, orders: &mut Orders) {
        match self.stage {
            Stage::Quads { instances, placement, .. } => {
                orders.release(Release::Placement(placement));
                orders.release(Release::Instances(instances));
            }
            Stage::TextPlacing { text, .. } | Stage::Text { text, .. } => orders.release(Release::Text(text)),
            Stage::Instancing { .. } | Stage::Placing { .. } | Stage::Texting { .. } => {}
        }
    }

    /// Whether `content` can be drawn by what is kept: a text of the same shape, or quads of the same binding that fit
    /// the instances.
    fn holds(&self, content: &Content) -> bool {
        match (&self.content, content) {
            (Content::Quads { binding, .. }, Content::Quads { binding: wanted, records }) => {
                let capacity = match self.stage {
                    Stage::Instancing { capacity, .. }
                    | Stage::Placing { capacity, .. }
                    | Stage::Quads { capacity, .. } => capacity,
                    Stage::Texting { .. } | Stage::TextPlacing { .. } | Stage::Text { .. } => 0,
                };
                let fits = records_in(*wanted, records) <= capacity;
                binding == wanted && fits
            }
            (Content::Text { shape, .. }, Content::Text { shape: wanted, .. }) => shape.font == wanted.font,
            (Content::Quads { .. }, Content::Text { .. }) | (Content::Text { .. }, Content::Quads { .. }) => false,
        }
    }

    /// Writes what the renderer holds of it to what it should be, once it is placed: its records, or its text's runs
    /// and where it is placed.
    fn settle(&mut self, orders: &mut Orders) {
        match (&self.content, &mut self.stage) {
            (Content::Quads { binding, records }, Stage::Quads { instances, written, .. }) => {
                if records != written {
                    let shorter = records.len() < written.len();
                    orders.write_instances(*instances, 0, records.clone());
                    if shorter {
                        orders.write_instances(*instances, records_in(*binding, records), Vec::new());
                    }
                    written.clone_from(records);
                }
            }
            (Content::Text { shape, runs, placing }, Stage::Text { text, placement, written, shaped, placed }) => {
                let wrap_changed = !shaped.wrap.same(shape.wrap);
                let size_changed = shaped.size.to_bits() != shape.size.to_bits();
                let align_changed = shaped.align != shape.align;
                let outline_changed = shaped.outline != shape.outline;
                let runs_changed = runs != written;
                if size_changed || align_changed || outline_changed || (wrap_changed && runs_changed) {
                    orders.update_text(UpdateText {
                        text: *text,
                        size: size_changed.then_some(shape.size),
                        runs: runs_changed.then(|| runs.clone()),
                        wrap: wrap_changed.then_some(shape.wrap),
                        align: align_changed.then_some(shape.align),
                        outline: outline_changed.then_some(shape.outline),
                    });
                    *shaped = *shape;
                    if runs_changed {
                        written.clone_from(runs);
                    }
                } else if wrap_changed {
                    orders.rewrap_text(RewrapText { text: *text, wrap: shape.wrap });
                    shaped.wrap = shape.wrap;
                } else if runs_changed {
                    orders.write_text(WriteText { text: *text, runs: runs.clone() });
                    written.clone_from(runs);
                }
                if placing != placed {
                    orders.move_text(moved(*placement, *placing));
                    *placed = *placing;
                }
            }
            _ => {}
        }
    }
}

/// How many records `records`, of `binding`'s, holds.
fn records_in(binding: Binding, records: &[u8]) -> u32 {
    // A record is at most 128 bytes, and a widget draws at most thousands.
    u32::try_from(records.len() / binding.record_bytes() as usize).unwrap_or(u32::MAX)
}

/// Room for `records` records, and for some more besides, so a layer whose records grow a little is written, not made
/// anew.
fn capacity_for(records: u32) -> u32 {
    records.max(1).next_power_of_two()
}

/// A walk up a sorted list, asked after values in ascending order: each value asked after is looked for from where
/// the last one was, so the whole walk compares each item about once. An item is tried for equality first, which for
/// a key path shared with the asker is a pointer check.
struct Ahead<'a, T> {
    sorted: &'a [T],
    next: usize,
}

impl<T: Ord> Ahead<'_, T> {
    /// Whether the list holds `wanted`, which is no less than anything asked after before.
    fn reaches(&mut self, wanted: &T) -> bool {
        while let Some(item) = self.sorted.get(self.next) {
            if item == wanted {
                return true;
            }
            if item > wanted {
                return false;
            }
            self.next += 1;
        }

        false
    }
}

/// Where `key` is among `layers`, sorted by key, or where it would go: tried at `next` and the place after it first,
/// as a layout's draws come in tree order, which is key order for markup places and ascending item keys, and searched
/// for when neither holds it.
fn find_near(layers: &[Layer], next: usize, key: &DrawKey) -> Result<usize, usize> {
    let ahead = layers.get(next..).unwrap_or_default();
    let near = ahead.iter().take(2).position(|layer| layer.key == *key);
    let Some(step) = near else {
        return layers.binary_search_by(|layer| layer.key.cmp(key));
    };

    Ok(next + step)
}

/// How many of `layers` are active and still being made.
pub fn in_making(layers: &[Layer]) -> u32 {
    let making = layers.iter().filter(|layer| layer.is_active() && layer.is_making()).count();
    // A screen keeps at most thousands of layers.
    u32::try_from(making).unwrap_or(u32::MAX)
}

/// Sets each of `fresh`, sorted by key and sharing no key with `layers`, at its place among `layers`, sorted by key:
/// the fresh layers that fall between the same two kept ones go in together, from the last such run back, so the
/// layers behind a run shift once for the whole run, not once for each layer in it.
fn merge(layers: &mut Vec<Layer>, mut fresh: Vec<Layer>) {
    let mut bound = layers.len();
    while let Some(last) = fresh.last() {
        let at = layers[..bound].partition_point(|old| old.key < last.key);
        let after = |before: usize| fresh.partition_point(|new| new.key < layers[before].key);
        let start = at.checked_sub(1).map_or(0, after);
        layers.splice(at..at, fresh.drain(start..));
        bound = at;
    }
}

/// The move that places `placement` as `placing` says, over what was drawn, with its cascaded opacity.
const fn moved(placement: PlacementId, placing: Placed) -> MoveText {
    MoveText {
        placement,
        at: placing.at,
        layer: TextLayer::Over,
        opacity: placing.opacity,
        clip: Clip::To(placing.clip),
    }
}

impl Screen {
    /// Drives the GPU layer residency FSM for this layout at `now`:
    /// - Layers whose keys are in `active_draws` transition to (or remain) [`Residency::Active`].
    /// - Existing layers outside `active_draws` whose widget path is still in `dormant_paths` transition to
    ///   [`Residency::Dormant`] (keeping GPU resources warm for instant scroll-back).
    /// - Layers whose widget left the tree (or dropped a layer index while active) are retired immediately.
    /// - Newly drawn or changed active layers in `drawn` are allocated or updated in place.
    /// - Dormant layers past [`DORMANT_TTL`] or exceeding [`MAX_DORMANT_LAYERS`] (oldest first) are retired, and a
    ///   sweep timer is armed if any dormant layers remain.
    pub(super) fn draw(
        &mut self,
        drawn: Vec<(DrawKey, Content)>,
        order: Vec<Slot>,
        mut active_draws: Vec<DrawKey>,
        mut dormant_paths: Vec<KeyPath>,
        now: Time,
        orders: &mut Orders,
    ) {
        if order != self.order {
            self.order = order;
            self.sent = Sent::Stale;
        }
        // The layers, the active draws and the dormant paths are each sorted, so one walk over all three settles every
        // layer's residency, where a search for each layer compared deep key paths a dozen times over.
        active_draws.sort_unstable();
        dormant_paths.sort_unstable();
        let mut active = Ahead { sorted: &active_draws, next: 0 };
        let mut dormant = Ahead { sorted: &dormant_paths, next: 0 };
        let leaving = self.layers.extract_if(.., |layer| {
            if active.reaches(&layer.key) {
                layer.residency = Residency::Active;
                return false;
            }
            if !dormant.reaches(&layer.key.path) {
                return true;
            }
            if matches!(layer.residency, Residency::Active) {
                layer.residency = Residency::Dormant { since: now };
            }
            false
        });
        self.retired.extend(leaving);

        let (mut next, mut fresh) = (0, Vec::new());
        for (key, content) in drawn {
            let found = find_near(&self.layers, next, &key);
            // A new layer waits in `fresh`, so the kept layer it would go before is still next.
            next = found.map_or_else(|at| at, |at| at + 1);
            match found {
                Ok(at) if self.layers[at].holds(&content) => {
                    let layer = &mut self.layers[at];
                    layer.residency = Residency::Active;
                    layer.content = content;
                    layer.settle(orders);
                }
                Ok(at) => {
                    let layer = self.make(key, content, orders);
                    let replaced = mem::replace(&mut self.layers[at], layer);
                    self.retired.push(replaced);
                    self.sent = Sent::Stale;
                }
                Err(_) => {
                    let layer = self.make(key, content, orders);
                    fresh.push(layer);
                    self.sent = Sent::Stale;
                }
            }
        }
        // A new layer is set among the kept ones in one merge, not inserted at its place one by one: rows entering a
        // view bring hundreds, and each insert shifted every layer behind it. No drawn key is drawn twice, so a key
        // searched for later in the walk is never among the fresh ones.
        fresh.sort_unstable_by(|left, right| left.key.cmp(&right.key));
        merge(&mut self.layers, fresh);
        self.evict_dormant(now);
        self.in_making = in_making(&self.layers);
        self.settle(orders);
        self.arm_dormant_sweep(now, orders);
        self.record_text_orders(orders);
    }

    /// Retires dormant layers that have aged past [`DORMANT_TTL`] at `now`, then evicts the oldest remaining dormant
    /// layers if their count exceeds [`MAX_DORMANT_LAYERS`].
    fn evict_dormant(&mut self, now: Time) {
        let expired = self.layers.extract_if(.., |layer| match layer.residency {
            Residency::Active => false,
            Residency::Dormant { since } => now.saturating_duration_since(since) >= DORMANT_TTL,
        });
        self.retired.extend(expired);

        let mut dormant: Vec<(Time, usize)> = self
            .layers
            .iter()
            .enumerate()
            .filter_map(|(index, layer)| match layer.residency {
                Residency::Active => None,
                Residency::Dormant { since } => Some((since, index)),
            })
            .collect();
        if dormant.len() <= MAX_DORMANT_LAYERS {
            return;
        }
        let excess = dormant.len() - MAX_DORMANT_LAYERS;
        dormant.sort_unstable();
        let mut evict = vec![false; self.layers.len()];
        for &(_, index) in &dormant[..excess] {
            evict[index] = true;
        }
        let mut retained = Vec::with_capacity(self.layers.len() - excess);
        for (index, layer) in self.layers.drain(..).enumerate() {
            if evict[index] {
                self.retired.push(layer);
            } else {
                retained.push(layer);
            }
        }
        self.layers = retained;
    }

    /// Arms a single sleep job for the earliest dormant layer's expiry when dormant layers exist and no sweep is
    /// already armed.
    fn arm_dormant_sweep(&mut self, now: Time, orders: &mut Orders) {
        let earliest = self
            .layers
            .iter()
            .filter_map(|layer| match layer.residency {
                Residency::Active => None,
                Residency::Dormant { since } => Some(since),
            })
            .min();
        let Some(earliest) = earliest else {
            self.dormant_sweep = DormantSweep::Idle;
            return;
        };
        if matches!(self.dormant_sweep, DormantSweep::Armed { .. }) {
            return;
        }
        let deadline = earliest + DORMANT_TTL;
        let delay = deadline.saturating_duration_since(now);
        let epoch = self.serial;
        self.serial += 1;
        self.dormant_sweep = DormantSweep::Armed { epoch, until: deadline };
        orders.sleep(delay, Tipping::DormantLayers { epoch });
    }

    /// Handles the sleep job that sweeps expired dormant GPU layers at `now`, retiring any past [`DORMANT_TTL`] and
    /// re-arming if younger dormant layers remain.
    pub(super) fn sweep_dormant(&mut self, answered: &Answered<Slept>, target_epoch: u64, now: Time) -> Orders {
        let mut orders = Orders::default();
        let armed = matches!(self.dormant_sweep, DormantSweep::Armed { epoch, .. } if epoch == target_epoch);
        if !armed {
            return orders;
        }
        self.dormant_sweep = DormantSweep::Idle;
        if matches!(answered, Answered::No(_)) {
            return orders;
        }
        self.evict_dormant(now);
        self.settle(&mut orders);
        self.arm_dormant_sweep(now, &mut orders);
        self.record_text_orders(&orders);

        orders
    }

    /// Asks for what draws `content`, kept under `key`.
    fn make(&mut self, key: DrawKey, content: Content, orders: &mut Orders) -> Layer {
        let serial = self.serial;
        self.serial += 1;
        let stage = match &content {
            Content::Quads { binding, records } => {
                let capacity = capacity_for(records_in(*binding, records));
                let asked = Instancing { key: key.clone(), serial };
                orders.ask_instances(asked, binding.layout(), capacity, records.clone());
                Stage::Instancing { serial, capacity, written: records.clone() }
            }
            Content::Text { shape, runs, .. } => {
                let text = CreateText {
                    font: shape.font,
                    size: shape.size,
                    runs: runs.clone(),
                    wrap: shape.wrap,
                    align: shape.align,
                    outline: shape.outline,
                };
                orders.ask_text(text, Texting { key: key.clone(), serial });
                Stage::Texting { serial, written: runs.clone(), shaped: *shape }
            }
        };

        Layer { key, content, stage, residency: Residency::Active }
    }

    /// The layer kept under `key`, made by the making numbered `serial`, to write.
    fn making(&mut self, key: &DrawKey, serial: u64) -> Option<&mut Layer> {
        let at = self.layers.binary_search_by(|layer| layer.key.cmp(key)).ok()?;
        let layer = &mut self.layers[at];
        let ours = match layer.stage {
            Stage::Instancing { serial: making, .. }
            | Stage::Placing { serial: making, .. }
            | Stage::Texting { serial: making, .. }
            | Stage::TextPlacing { serial: making, .. } => making == serial,
            Stage::Quads { .. } | Stage::Text { .. } => false,
        };

        ours.then_some(layer)
    }

    /// Drops the layer kept under `key`, which was not made, and logs `why`: what its widget listed is let go, so the
    /// next layout draws it anew and asks for it again.
    fn unmade(&mut self, key: &DrawKey, why: &dyn Debug, orders: &mut Orders) {
        if let Ok(at) = self.layers.binary_search_by(|layer| layer.key.cmp(key)) {
            let gone = self.layers.remove(at);
            let counted = gone.is_active() && gone.is_making();
            if counted {
                self.in_making -= 1;
            }
        }
        self.sent = Sent::Stale;
        if let Some(at) = self.unkept.shape.position(&key.path) {
            self.unkept.listings.forget(at);
        }
        orders.log(Level::Error, format!("the screen's draw at {key:?} was not made: {why:?}"));
        self.settle(orders);
    }

    /// A layer's instances were made or refused: made, its placement is asked for; one that has gone is released.
    pub fn instanced(&mut self, answered: Answered<Instanced>, context: Instancing) -> Orders {
        let mut orders = Orders::default();
        let Instancing { key, serial } = context;
        let target = self.target;
        let made = self.program.made();
        let instances = match answered {
            Answered::Yes(Instanced::Made(instances)) => instances,
            refused => {
                if self.making(&key, serial).is_some() {
                    self.unmade(&key, &refused, &mut orders);
                }
                return orders;
            }
        };
        let (Some(layer), Some(made)) = (self.making(&key, serial), made) else {
            orders.release(Release::Instances(instances));
            return orders;
        };
        let Stage::Instancing { capacity, written, .. } = &layer.stage else {
            return orders;
        };
        let Content::Quads { binding, .. } = layer.content else {
            return orders;
        };
        let stage = Stage::Placing { serial, instances, capacity: *capacity, written: written.clone() };
        layer.stage = stage;
        let place = Place {
            mesh: made.mesh,
            instances: Drawn::Records(instances),
            joins: vec![joined(target, made, binding, (&self.pictures, &self.marks))],
        };
        orders.ask_place(place, Placing { key, serial, instances });

        orders
    }

    /// A layer's placement was made or refused: made, the layer is drawn, written to what it should be now, and the
    /// list sent once nothing is still being made; one that has gone is released, with its instances.
    pub fn placed(&mut self, answered: Answered<PlaceAnswered>, context: Placing) -> Orders {
        let mut orders = Orders::default();
        let Placing { key, serial, instances } = context;
        let placement = match answered {
            Answered::Yes(PlaceAnswered::Made(placement)) => placement,
            refused => {
                orders.release(Release::Instances(instances));
                if self.making(&key, serial).is_some() {
                    self.unmade(&key, &refused, &mut orders);
                }
                return orders;
            }
        };
        let Some(layer) = self.making(&key, serial) else {
            orders.release(Release::Placement(placement));
            orders.release(Release::Instances(instances));
            return orders;
        };
        let Stage::Placing { capacity, written, .. } = &layer.stage else {
            return orders;
        };
        layer.stage = Stage::Quads { instances, placement, capacity: *capacity, written: written.clone() };
        layer.settle(&mut orders);
        if layer.is_active() {
            self.in_making -= 1;
        }
        self.settle(&mut orders);

        orders
    }

    /// A layer's text was made or refused: made, its placement is asked for where it should be now; one that has gone
    /// is released.
    pub fn text_made(&mut self, answered: Answered<TextMade>, context: Texting) -> Orders {
        let mut orders = Orders::default();
        let Texting { key, serial } = context;
        let target = self.target;
        let text = match answered {
            Answered::Yes(TextMade::Made(text)) => text,
            refused => {
                if self.making(&key, serial).is_some() {
                    self.unmade(&key, &refused, &mut orders);
                }
                return orders;
            }
        };
        let Some(layer) = self.making(&key, serial) else {
            orders.release(Release::Text(text));
            return orders;
        };
        let (Content::Text { placing, .. }, Stage::Texting { written, shaped, .. }) = (&layer.content, &layer.stage)
        else {
            return orders;
        };
        let placed = *placing;
        let shaped = *shaped;
        layer.stage = Stage::TextPlacing { serial, text, written: written.clone(), shaped, placed };
        let place = PlaceText {
            text,
            at: placed.at,
            layer: TextLayer::Over,
            opacity: placed.opacity,
            clip: Clip::To(placed.clip),
            joins: vec![TextJoin { frame: target.frame, pass: target.pass }],
        };
        orders.ask_place_text(place, TextPlacing { key, serial });
        self.record_text_orders(&orders);

        orders
    }

    /// A layer's text was placed or refused: placed, the layer is drawn, written and moved to what it should be now,
    /// and the list sent once nothing is still being made. A text that has gone was released with its placements.
    pub fn text_placed(&mut self, answered: Answered<TextPlaced>, context: TextPlacing) -> Orders {
        let mut orders = Orders::default();
        let TextPlacing { key, serial } = context;
        let Some(layer) = self.making(&key, serial) else {
            return orders;
        };
        let Stage::TextPlacing { text, written, shaped, placed, .. } = &layer.stage else {
            return orders;
        };
        let (text, shaped, placed) = (*text, *shaped, *placed);
        let placement = match answered {
            Answered::Yes(TextPlaced::Made(placement)) => placement,
            refused => {
                orders.release(Release::Text(text));
                self.unmade(&key, &refused, &mut orders);
                return orders;
            }
        };
        layer.stage = Stage::Text { text, placement, written: written.clone(), shaped, placed };
        layer.settle(&mut orders);
        if layer.is_active() {
            self.in_making -= 1;
        }
        self.settle(&mut orders);
        self.record_text_orders(&orders);

        orders
    }
}

/// The one pass a layer of quads joins: the screen's, drawn with the fill program, binding the frame's size; or with
/// the library's program, binding the frame's size, the texture its quads sample, and a sampler that blends texels
/// and reads the edge past it; a mark's with the mark program, binding the same, the texture its mark is drawn from,
/// kept in `marks`. A picture's quads sample the texture made of it, kept in `pictures`, or the white pixel
/// when its texture was refused.
fn joined(target: Target, made: Made, binding: Binding, (pictures, marks): (&Pictures, &Marks)) -> Join {
    let frame = Bind { group: 0, binding: 0, to: Resource::Uniforms(made.uniforms) };
    let sampling = Sampling { filter: Filter::Linear, wrap: Wrap::Clamp };
    let sampled = |program, texture| {
        let bindings = vec![
            frame,
            Bind { group: 0, binding: 1, to: Resource::Texture(texture) },
            Bind { group: 0, binding: 2, to: Resource::Sampler(sampling) },
        ];
        (program, bindings)
    };
    let (program, bindings) = match binding {
        Binding::Fill => (made.fills, vec![frame]),
        Binding::White => sampled(made.program, made.white),
        Binding::Texture(texture) => sampled(made.program, texture),
        Binding::Picture(picture) => sampled(made.program, pictures.texture(picture).unwrap_or(made.white)),
        Binding::Mark(svg) => sampled(made.marks, marks.texture(svg).unwrap_or(made.white)),
    };

    Join { frame: target.frame, pass: target.pass, program, bindings }
}

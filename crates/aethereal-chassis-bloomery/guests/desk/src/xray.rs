//! Universal GPU-picking X-ray introspection for [`Desk`](super::Desk) (ADR-0055).
//!
//! Queries [`Renderer::InspectPixel`](aethereal_render::inspect::InspectPixel) at the cursor so X-ray works
//! uniformly across every actor drawn into the window — `Desk`'s own UI widgets, dynamically pinned WASM `Screen`
//! guests on `CorkBoard`, 2D/3D game actors (`Pong`, `Sandbox`, world meshes), and overlays — completely unaffected
//! by post-processing `Does::Effect` passes (motion blur, bloom, tone mapping) or unpicked FX draw passes.

use super::canvas::HoveredInspect;
use super::items::clamp_chip_label;
use super::pins::{Anchor, shown};
use super::{ComposerNode, Desk, DeskNode};
use aethereal_actor::{Answered, Fault, ProtocolRef, Turn, path};
use aethereal_data::{ActorPath, Plain, Str, text};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::Renderer;
use aethereal_render::inspect::{
    DescribeEntry, DescribedElement, DescribedScene, ElementKind, EntryDescribed, EntryDescriber, InspectHit,
    InspectHitKind, InspectPixel, InspectProperty, Inspected,
};
use aethereal_render::pass::{Interface, PassName};
use aethereal_ui::{ItemKey, KeyPath, Segment};

/// Minimum logical cursor move before firing another GPU `InspectPixel` probe while a target is hovered.
const XRAY_HOVER_DEADBAND_PIXELS: f32 = 2.5;

/// Maximum logical distance between a click and the last resolved hover sample to reuse it immediately.
const XRAY_PICK_REUSE_RADIUS_PIXELS: f32 = 3.0;

/// Context carried across an in-flight `Renderer::InspectPixel` ask.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.desk.inspect_pixel")]
pub struct DeskInspectPixel {
    pub at: Vec2,
    pub generation: u64,
}

/// Context carried across an in-flight `EntryDescriber::DescribeEntry` ask to a remote `Screen` or game actor.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.desk.describe_entry")]
pub struct DeskDescribeEntry {
    pub generation: u64,
    pub at: Vec2,
    pub actor: ActorPath,
    pub entry: u32,
    pub pass_label: Str,
    pub origin: Vec2,
    pub layer_count: u32,
    pub pick_immediately: bool,
}

/// Identity of a GPU-picked draw-list entry in a specific actor coordinate frame.
#[derive(Debug, Clone, PartialEq)]
struct XrayTarget {
    actor: ActorPath,
    entry: u32,
    origin: Vec2,
}

impl XrayTarget {
    fn from_hit(hit: &InspectHit) -> Self {
        Self { actor: hit.actor.clone(), entry: hit.entry, origin: hit.origin }
    }
}

/// Action produced by [`XrayRuntime::request_pick`].
enum XrayPickRequest {
    Reuse(Box<HoveredInspect>),
    Dispatch(DeskInspectPixel),
    Queued,
}

/// Action produced by [`XrayRuntime::resolve_inspected_hits`].
enum XrayPixelAction {
    None,
    Describe { describer: ProtocolRef<EntryDescriber>, request: DeskDescribeEntry },
    CommitPick { at: Vec2, hovered: Box<HoveredInspect> },
    PinBackdrop { at: Vec2 },
}

/// Ephemeral runtime state for universal GPU-picking X-ray on [`Desk`].
#[derive(Debug, Default)]
pub struct XrayRuntime {
    pub in_flight: bool,
    pub pending_cursor: Option<Vec2>,
    pub pending_pick: Option<Vec2>,
    pub hovered: Option<HoveredInspect>,
    pub hovered_at: Option<Vec2>,
    pub last_probed_at: Option<Vec2>,
    pub inspect_generation: u64,
    pub describe_generation: u64,
    resolved_target: Option<XrayTarget>,
    pending_describe_target: Option<XrayTarget>,
}

impl XrayRuntime {
    /// Clears live X-ray hover, pending pick, and target tracking state while invalidating in-flight replies.
    fn leave(&mut self) {
        self.inspect_generation = self.inspect_generation.wrapping_add(1);
        self.describe_generation = self.describe_generation.wrapping_add(1);
        self.hovered = None;
        self.hovered_at = None;
        self.last_probed_at = None;
        self.pending_cursor = None;
        self.pending_pick = None;
        self.resolved_target = None;
        self.pending_describe_target = None;
    }

    /// Returns `true` when `at` falls inside the hover deadband around the last probed point for an active target.
    fn should_skip_hover_probe(&self, at: Vec2) -> bool {
        self.hovered.is_some()
            && self.pending_pick.is_none()
            && self.last_probed_at.is_some_and(|prev| (prev - at).length() < XRAY_HOVER_DEADBAND_PIXELS)
    }

    /// Starts one `InspectPixel` probe cycle and returns its generation context.
    fn begin_probe(&mut self, at: Vec2) -> DeskInspectPixel {
        self.inspect_generation = self.inspect_generation.wrapping_add(1);
        let generation = self.inspect_generation;
        self.in_flight = true;
        self.last_probed_at = Some(at);
        DeskInspectPixel { at, generation }
    }

    /// Schedules a hover probe at `at`, returning `Some(ctx)` when a GPU `InspectPixel` should be dispatched now.
    fn request_hover(&mut self, at: Vec2) -> Option<DeskInspectPixel> {
        if self.should_skip_hover_probe(at) {
            return None;
        }
        if self.in_flight {
            self.pending_cursor = Some(at);
            return None;
        }
        Some(self.begin_probe(at))
    }

    /// Resolves a click pick at `at`, reusing a settled hover target nearby or scheduling a fresh probe.
    fn request_pick(&mut self, at: Vec2) -> XrayPickRequest {
        let reusable = !self.in_flight
            && self.pending_describe_target.is_none()
            && self.hovered_at.is_some_and(|prev| (prev - at).length() <= XRAY_PICK_REUSE_RADIUS_PIXELS);
        if reusable {
            if let Some(hovered) = self.hovered.clone() {
                return XrayPickRequest::Reuse(Box::new(hovered));
            }
        }
        self.pending_pick = Some(at);
        if self.in_flight {
            self.pending_cursor = Some(at);
            return XrayPickRequest::Queued;
        }
        XrayPickRequest::Dispatch(self.begin_probe(at))
    }

    /// Drains any queued hover cursor into a fresh probe context when still active and outside the deadband.
    fn take_pending_probe(&mut self) -> Option<DeskInspectPixel> {
        let next_at = self.pending_cursor.take()?;
        if self.should_skip_hover_probe(next_at) {
            return None;
        }
        Some(self.begin_probe(next_at))
    }

    /// Updates hover state from a filtered `InspectPixel` hit stack and returns any follow-up actor action.
    fn resolve_inspected_hits(
        &mut self,
        active: bool,
        ctx: DeskInspectPixel,
        own_path: &ActorPath,
        hits: Option<&[&InspectHit]>,
        describe_own: impl FnOnce(u32) -> EntryDescribed,
    ) -> XrayPixelAction {
        self.in_flight = false;
        if !active || ctx.generation != self.inspect_generation {
            return XrayPixelAction::None;
        }

        let pick_now =
            self.pending_pick.take_if(|pick_at| (*pick_at - ctx.at).length() <= XRAY_PICK_REUSE_RADIUS_PIXELS);
        let Some(filtered) = hits else {
            return XrayPixelAction::None;
        };

        let layer_count = u32::try_from(filtered.len()).unwrap_or(u32::MAX);
        let Some(top) = filtered.first().copied() else {
            self.describe_generation = self.describe_generation.wrapping_add(1);
            self.pending_describe_target = None;
            self.resolved_target = None;
            self.hovered = None;
            self.hovered_at = None;
            return pick_now.map_or(XrayPixelAction::None, |at| XrayPixelAction::PinBackdrop { at });
        };

        let target = XrayTarget::from_hit(top);
        if self.resolved_target.as_ref() == Some(&target) && self.hovered.is_some() {
            if self.pending_describe_target.take().is_some() {
                self.describe_generation = self.describe_generation.wrapping_add(1);
            }
            if let Some(hovered) = self.hovered.as_mut() {
                hovered.layer_count = layer_count;
                self.hovered_at = Some(ctx.at);
                if let Some(pick_at) = pick_now {
                    return XrayPixelAction::CommitPick { at: pick_at, hovered: Box::new(hovered.clone()) };
                }
            }
            return XrayPixelAction::None;
        }

        if top.actor == *own_path {
            self.describe_generation = self.describe_generation.wrapping_add(1);
            self.pending_describe_target = None;
            let described = describe_own(top.entry);
            let hovered = build_described_hover(top, &described, layer_count);
            self.hovered = Some(hovered.clone());
            self.hovered_at = Some(ctx.at);
            self.resolved_target = Some(target);
            return pick_now
                .map_or(XrayPixelAction::None, |at| XrayPixelAction::CommitPick { at, hovered: Box::new(hovered) });
        }

        if let Some(describer) = top.describer {
            let already_describing = self.pending_describe_target.as_ref() == Some(&target) && pick_now.is_none();
            if already_describing {
                return XrayPixelAction::None;
            }
            self.describe_generation = self.describe_generation.wrapping_add(1);
            let describe_generation = self.describe_generation;
            self.pending_describe_target = Some(target);
            let request = DeskDescribeEntry {
                generation: describe_generation,
                at: pick_now.unwrap_or(ctx.at),
                actor: top.actor.clone(),
                entry: top.entry,
                pass_label: top.pass_label.clone(),
                origin: top.origin,
                layer_count,
                pick_immediately: pick_now.is_some(),
            };
            return XrayPixelAction::Describe { describer, request };
        }

        self.describe_generation = self.describe_generation.wrapping_add(1);
        self.pending_describe_target = None;
        let hovered = build_actor_hover(top, layer_count);
        self.hovered = Some(hovered.clone());
        self.hovered_at = Some(ctx.at);
        self.resolved_target = Some(target);
        pick_now.map_or(XrayPixelAction::None, |at| XrayPixelAction::CommitPick { at, hovered: Box::new(hovered) })
    }

    /// Applies an `EntryDescriber::DescribeEntry` reply, returning a pick to commit when requested.
    fn apply_described_entry(
        &mut self,
        active: bool,
        answered: &Answered<EntryDescribed>,
        ctx: &DeskDescribeEntry,
    ) -> Option<(Vec2, HoveredInspect)> {
        let refined = if let Answered::Yes(described) = answered {
            let synth = InspectHit {
                actor: ctx.actor.clone(),
                describer: None,
                entry: ctx.entry,
                pass: PassName::of::<Interface>(),
                pass_label: ctx.pass_label.clone(),
                origin: ctx.origin,
                kind: InspectHitKind::Draw,
                interactive: true,
            };
            build_described_hover(&synth, described, ctx.layer_count)
        } else {
            let synth = InspectHit {
                actor: ctx.actor.clone(),
                describer: None,
                entry: ctx.entry,
                pass: PassName::of::<Interface>(),
                pass_label: ctx.pass_label.clone(),
                origin: ctx.origin,
                kind: InspectHitKind::Draw,
                interactive: false,
            };
            build_actor_hover(&synth, ctx.layer_count)
        };

        if active && ctx.generation == self.describe_generation {
            self.hovered = Some(refined.clone());
            self.hovered_at = Some(ctx.at);
            self.resolved_target = Some(XrayTarget { actor: ctx.actor.clone(), entry: ctx.entry, origin: ctx.origin });
            self.pending_describe_target = None;
        }
        if active && ctx.pick_immediately {
            return Some((ctx.at, refined));
        }

        None
    }
}

impl Desk {
    /// Current GPU-picked hover target for `InspectOverlay`.
    #[must_use]
    pub fn hovered_inspect(&self) -> Option<HoveredInspect> {
        if !self.is_inspect() {
            return None;
        }
        self.xray.hovered.clone()
    }

    /// Clears live X-ray hover and pending pick state (called on pointer leave or exiting inspect mode).
    pub fn xray_leave(&mut self) {
        self.xray.leave();
    }

    /// Cancels X-Ray, Paint, or Pin mode cleanly without attaching any element and restores composer focus.
    pub fn cancel_active_tool(&mut self) {
        self.pen_preview.clear();
        self.tool = super::ToolMode::None;
        self.xray_leave();
        self.settle_focus();
    }

    /// Returns `true` when logical cursor coordinate `at` lands on the `<>` X-Ray toggle or `Cancel` HUD pill.
    #[must_use]
    pub fn is_point_on_inspect_toggle(&self, at: Vec2) -> bool {
        let toggle_paths = [DeskNode::composer(ComposerNode::InspectBtn).path(), DeskNode::XrayCancelBtn.path()];
        toggle_paths
            .iter()
            .any(|node_path| self.ui.laid(node_path).and_then(shown).is_some_and(|rect| point_in_rect(at, rect)))
    }

    /// Schedules a rate-limited GPU `InspectPixel` probe at logical coordinate `at`.
    pub fn xray_hover(&mut self, at: Vec2, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.is_inspect() || self.window.id().is_none() {
            return Ok(());
        }
        if self.is_point_on_inspect_toggle(at) {
            self.xray_leave();
            return Ok(());
        }
        if let Some(ctx) = self.xray.request_hover(at) {
            self.send_inspect_pixel(ctx, turn)?;
        }
        Ok(())
    }

    /// Pins the GPU-picked actor/element under logical coordinate `at`, or exits X-Ray cleanly when clicking `<>`.
    pub fn xray_pick(&mut self, at: Vec2, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_point_on_inspect_toggle(at) {
            self.cancel_active_tool();
            return Ok(());
        }
        if self.window.id().is_none() {
            return Ok(());
        }
        match self.xray.request_pick(at) {
            XrayPickRequest::Reuse(hovered) => self.commit_xray_pick(at, &hovered, turn),
            XrayPickRequest::Dispatch(ctx) => self.send_inspect_pixel(ctx, turn),
            XrayPickRequest::Queued => Ok(()),
        }
    }

    /// Sends one `Renderer::InspectPixel` ask for `ctx`.
    fn send_inspect_pixel(&self, ctx: DeskInspectPixel, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(window) = self.window.id() else {
            return Ok(());
        };
        let scale = self.ui.scale().max(0.001);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let x = (ctx.at.x * scale).max(0.0).floor() as u32;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let y = (ctx.at.y * scale).max(0.0).floor() as u32;
        turn.to(path::<Renderer>(())).ask(&InspectPixel { window, x, y }, &ctx)?;

        Ok(())
    }

    /// Handles the GPU picking stack returned by `Renderer::InspectPixel`.
    pub fn handle_inspected_pixel(
        &mut self,
        answered: &Answered<Inspected>,
        ctx: DeskInspectPixel,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let active = self.is_inspect();
        let own_path = turn.path().clone();
        let filtered: Option<Vec<&InspectHit>> = match answered {
            Answered::Yes(Inspected::Hits(hits)) => {
                Some(hits.iter().filter(|hit| !self.is_own_xray_chrome_hit(&own_path, hit)).collect())
            }
            Answered::Yes(Inspected::Unshown) | Answered::No(_) => None,
        };
        let ui = &self.ui;
        let action = self
            .xray
            .resolve_inspected_hits(active, ctx, &own_path, filtered.as_deref(), |entry| ui.describe_entry(entry));

        match action {
            XrayPixelAction::None => {}
            XrayPixelAction::Describe { describer, request } => {
                turn.to(describer).ask(&DescribeEntry { entry: request.entry }, &request)?;
            }
            XrayPixelAction::CommitPick { at, hovered } => {
                self.commit_xray_pick(at, &hovered, turn)?;
            }
            XrayPixelAction::PinBackdrop { at } => {
                self.pin_backdrop_fallback(at);
            }
        }

        if self.is_inspect() {
            if let Some(next_ctx) = self.xray.take_pending_probe() {
                self.send_inspect_pixel(next_ctx, turn)?;
            }
        }

        Ok(())
    }

    /// Refines a remote `Screen` or scene actor hover target once its `EntryDescriber::DescribeEntry` answers.
    pub fn handle_described_entry(
        &mut self,
        answered: &Answered<EntryDescribed>,
        ctx: &DeskDescribeEntry,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let active = self.is_inspect();
        if let Some((at, refined)) = self.xray.apply_described_entry(active, answered, ctx) {
            self.commit_xray_pick(at, &refined, turn)?;
        }

        Ok(())
    }

    /// Commits a GPU-picked X-ray hover target as a compact composer chip and records a step frame if recording.
    fn commit_xray_pick(&mut self, at: Vec2, hovered: &HoveredInspect, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_own = hovered.actor == *turn.path();
        let anchor = if is_own {
            hovered.element_path.as_deref().and_then(parse_key_path).map_or(Anchor::Loose, Anchor::Node)
        } else {
            Anchor::Loose
        };
        let chip_label = hovered.chip.clone();
        self.pin_hovered_inspect(at, hovered, anchor);
        self.xray_leave();
        if self.recording.active {
            self.record_step_frame(text!("inspect :{chip_label}:"), turn)?;
        }
        Ok(())
    }

    /// Returns `true` when `hit` belongs to `Desk`'s own X-ray / highlight overlay chrome or a stale entry so X-ray
    /// never picks itself or flashes an unresolved `desk#N` box.
    fn is_own_xray_chrome_hit(&self, own_path: &ActorPath, hit: &InspectHit) -> bool {
        if hit.actor != *own_path {
            return false;
        }
        let ignored_paths = [
            DeskNode::InspectOverlay.path(),
            DeskNode::TargetHighlight.path(),
            DeskNode::MarkupCanvas.path(),
            DeskNode::XrayCancelBtn.path(),
            DeskNode::composer(ComposerNode::InspectBtn).path(),
        ];
        if ignored_paths.iter().any(|p| self.ui.hit_entry(p) == Some(hit.entry)) {
            return true;
        }
        match self.ui.describe_entry(hit.entry) {
            EntryDescribed::Element(el) => {
                matches!(
                    el.name.as_deref(),
                    Some("inspect_overlay" | "target_highlight" | "markup_canvas" | "xray_cancel_btn" | "inspect_btn")
                )
            }
            EntryDescribed::Unknown => true,
            EntryDescribed::Scene(_) | EntryDescribed::Child { .. } => false,
        }
    }
}

/// Builds a [`HoveredInspect`] from a bare GPU [`InspectHit`] (works for any 2D/3D game, world, or backdrop actor).
pub fn build_actor_hover(hit: &InspectHit, layer_count: u32) -> HoveredInspect {
    let short = short_actor_segment(&hit.actor);
    let kind = ElementKind::from_pass_label(hit.pass_label.as_str());
    let chip = clamp_chip_label(&format!("{short}#{}", hit.entry), 24);
    let pass_short = short_pass_name(hit.pass_label.as_str());
    HoveredInspect {
        kind,
        title: chip.clone(),
        chip,
        actor: hit.actor.clone(),
        entry: hit.entry,
        pass_label: hit.pass_label.clone(),
        element_path: None,
        world_position: None,
        properties: vec![InspectProperty::text("pass", Str::copy_str(pass_short))],
        rect: None,
        radius: 0.0,
        layer_count,
        source: None,
    }
}

/// Builds a [`HoveredInspect`] by combining a GPU [`InspectHit`] with an actor's [`EntryDescribed`] answer.
pub fn build_described_hover(hit: &InspectHit, described: &EntryDescribed, layer_count: u32) -> HoveredInspect {
    match described {
        EntryDescribed::Element(el) => build_element_hover(hit, el, layer_count),
        EntryDescribed::Scene(scene) => build_scene_hover(hit, scene, layer_count),
        EntryDescribed::Child { path, rect } => {
            let short = short_actor_segment(&hit.actor);
            let shifted = shift_rect(*rect, hit.origin);
            let chip = clamp_chip_label(&format!("{short}/slot#{}", hit.entry), 24);
            HoveredInspect {
                kind: ElementKind::Slot,
                title: chip.clone(),
                chip,
                actor: hit.actor.clone(),
                entry: hit.entry,
                pass_label: hit.pass_label.clone(),
                element_path: Some(path.clone()),
                world_position: None,
                properties: vec![InspectProperty::text("slot", path.clone())],
                rect: Some(shifted),
                radius: 0.0,
                layer_count,
                source: None,
            }
        }
        EntryDescribed::Unknown => build_actor_hover(hit, layer_count),
    }
}

fn build_scene_hover(hit: &InspectHit, scene: &DescribedScene, layer_count: u32) -> HoveredInspect {
    let chip = clamp_chip_label(
        if scene.name.is_empty() {
            scene.id.as_str()
        } else {
            scene.name.as_str()
        },
        24,
    );
    let title = if scene.name.is_empty() {
        scene.id.clone()
    } else {
        scene.name.clone()
    };
    let rect = scene.screen_rect.filter(|r| !r.is_empty()).map(|r| shift_rect(r, hit.origin));
    HoveredInspect {
        kind: scene.kind,
        title,
        chip,
        actor: hit.actor.clone(),
        entry: hit.entry,
        pass_label: hit.pass_label.clone(),
        element_path: Some(scene.id.clone()),
        world_position: scene.world_position,
        properties: scene.properties.clone(),
        rect,
        radius: 0.0,
        layer_count,
        source: None,
    }
}

fn build_element_hover(hit: &InspectHit, el: &DescribedElement, layer_count: u32) -> HoveredInspect {
    let short = short_actor_segment(&hit.actor);
    let chip = el.name.as_deref().map_or_else(
        || {
            if el.text.is_empty() {
                clamp_chip_label(&format!("{short}#{}", hit.entry), 24)
            } else {
                clamp_chip_label(&sanitize_slug(el.text.as_str()), 24)
            }
        },
        |name| clamp_chip_label(name, 24),
    );
    let title = el.name.clone().unwrap_or_else(|| chip.clone());
    let mut properties = Vec::new();
    properties.push(InspectProperty::text("path", el.path.clone()));
    if !el.text.is_empty() {
        properties.push(InspectProperty::text("text", clamp_chip_label(el.text.as_str(), 40)));
    }
    for prop in &el.properties {
        if prop.key.as_str() != "size" {
            properties.push(prop.clone());
        }
    }
    let rect = el.visible.or(el.rect).filter(|r| !r.is_empty()).map(|r| shift_rect(r, hit.origin));

    HoveredInspect {
        kind: el.kind,
        title,
        chip,
        actor: hit.actor.clone(),
        entry: hit.entry,
        pass_label: hit.pass_label.clone(),
        element_path: Some(el.path.clone()),
        world_position: None,
        properties,
        rect,
        radius: el.radius,
        layer_count,
        source: el.source.clone(),
    }
}

/// Returns `true` when `point` lies within `rect` (inclusive of borders).
#[must_use]
pub fn point_in_rect(point: Vec2, rect: Rect2) -> bool {
    point.x >= rect.min.x && point.x <= rect.max.x && point.y >= rect.min.y && point.y <= rect.max.y
}

/// Shifts a rect in actor-local surface pixels by the actor's GPU-picked draw-list `origin`.
fn shift_rect(rect: Rect2, origin: Vec2) -> Rect2 {
    Rect2 { min: rect.min + origin, max: rect.max + origin }
}

/// Parses a `KeyPath::format_str()` string (e.g. `"0/2/#7/1"`) back into a [`KeyPath`].
pub fn parse_key_path(raw: &str) -> Option<KeyPath> {
    if raw.is_empty() {
        return None;
    }
    let mut segments = Vec::new();
    for part in raw.split('/') {
        if let Some(item_str) = part.strip_prefix('#') {
            let key = item_str.parse::<u64>().ok()?;
            segments.push(Segment::Item(ItemKey::new(key)));
        } else {
            let place = part.parse::<u32>().ok()?;
            segments.push(Segment::Place(place));
        }
    }
    Some(KeyPath::of(&segments))
}

/// Extracts the final short identifier segment of an [`ActorPath`] (e.g. `aether.ui.cork_board/bloomery.pong` -> `pong`).
pub fn short_actor_segment(actor: &ActorPath) -> &str {
    let tail = actor.as_str().rsplit('/').next().unwrap_or(actor.as_str());
    tail.rsplit('.').next().unwrap_or(tail)
}

/// Short pass display name (e.g. `aether.render.interface` -> `interface`).
fn short_pass_name(pass_label: &str) -> &str {
    pass_label.rsplit('.').next().unwrap_or(pass_label)
}

/// Turns arbitrary text into a compact chip-friendly token (`a-z0-9_-`).
fn sanitize_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
        if out.len() >= 24 {
            break;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.is_empty() {
        String::from("el")
    } else {
        out
    }
}

impl Desk {
    /// Finds the first draw-list entry in `self.ui` whose `describe_entry` matches `target_path`.
    #[must_use]
    pub fn find_entry_for_path(&self, target_path: &KeyPath) -> Option<u32> {
        let formatted = target_path.format_str();
        for entry in 0_u32..4096 {
            match self.ui.describe_entry(entry) {
                EntryDescribed::Element(el) if el.path == formatted => return Some(entry),
                EntryDescribed::Child { path, .. } if path == formatted => return Some(entry),
                EntryDescribed::Element(_)
                | EntryDescribed::Scene(_)
                | EntryDescribed::Child { .. }
                | EntryDescribed::Unknown => {}
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_actor::{SeatNumber, Seated};
    use aethereal_data::ActorId;
    use aethereal_render::pass::Main;

    fn remote_screen_hit(actor: &'static str, entry: u32, describer_id: u64) -> InspectHit {
        InspectHit {
            actor: ActorPath::new(actor),
            describer: Some(ProtocolRef::found(Seated { id: ActorId::new(describer_id), seat: SeatNumber::new(1) })),
            entry,
            pass: PassName::of::<Interface>(),
            pass_label: Str::from_static("aether.render.interface"),
            origin: Vec2::new(368.0, 68.0),
            kind: InspectHitKind::Hit,
            interactive: true,
        }
    }

    fn element_reply(name: &'static str, rect: Rect2) -> EntryDescribed {
        EntryDescribed::Element(DescribedElement {
            kind: ElementKind::Control,
            path: Str::from_static("0/2/1"),
            name: Some(Str::from_static(name)),
            text: Str::from_static(name),
            rect: Some(rect),
            visible: Some(rect),
            radius: 10.0,
            interactive: true,
            properties: vec![InspectProperty::bool("interactive", true)],
            source: None,
        })
    }

    fn expect_describe(action: XrayPixelAction) -> DeskDescribeEntry {
        match action {
            XrayPixelAction::Describe { request, .. } => request,
            XrayPixelAction::None | XrayPixelAction::CommitPick { .. } | XrayPixelAction::PinBackdrop { .. } => {
                panic!("expected DescribeEntry dispatch")
            }
        }
    }

    #[test]
    fn key_path_round_trips_places_and_items() {
        let original =
            KeyPath::of(&[Segment::Place(0), Segment::Place(3), Segment::Item(ItemKey::new(42)), Segment::Place(1)]);
        let formatted = original.format_str();
        assert_eq!(formatted.as_str(), "0/3/#42/1");
        assert_eq!(parse_key_path(formatted.as_str()), Some(original));
    }

    #[test]
    fn bare_scene_actor_produces_3d_chip_with_actor_path_and_entry() {
        let hit = InspectHit {
            actor: ActorPath::new("aether.ui.cork_board/bloomery.pong"),
            describer: None,
            entry: 3,
            pass: PassName::of::<Main>(),
            pass_label: Str::from_static("aether.render.main"),
            origin: Vec2::new(368.0, 68.0),
            kind: InspectHitKind::Draw,
            interactive: false,
        };
        let hovered = build_actor_hover(&hit, 2);
        assert_eq!(hovered.kind, ElementKind::Scene3d);
        assert_eq!(hovered.kind.badge(), "3D");
        assert_eq!(hovered.chip.as_str(), "pong#3");
        assert_eq!(hovered.actor.as_str(), "aether.ui.cork_board/bloomery.pong");
        assert_eq!(hovered.entry, 3);
        assert_eq!(hovered.layer_count, 2);
        assert!(hovered.rect.is_none());
        assert!(hovered.format_summary().as_str().contains("aether.ui.cork_board/bloomery.pong"));
    }

    #[test]
    fn remote_screen_described_element_shifts_rect_by_origin_and_uses_markup_name() {
        let hit = InspectHit {
            actor: ActorPath::new("aether.ui.cork_board/sabi.cost_card:0"),
            describer: None,
            entry: 12,
            pass: PassName::of::<Interface>(),
            pass_label: Str::from_static("aether.render.interface"),
            origin: Vec2::new(368.0, 68.0),
            kind: InspectHitKind::Hit,
            interactive: true,
        };
        let described = EntryDescribed::Element(DescribedElement {
            kind: ElementKind::Control,
            path: Str::from_static("0/2/1"),
            name: Some(Str::from_static("send_btn")),
            text: Str::from_static("Send"),
            rect: Some(Rect2 { min: Vec2::new(10.0, 20.0), max: Vec2::new(90.0, 48.0) }),
            visible: Some(Rect2 { min: Vec2::new(10.0, 20.0), max: Vec2::new(90.0, 48.0) }),
            radius: 15.0,
            interactive: true,
            properties: vec![InspectProperty::bool("interactive", true)],
            source: None,
        });
        let hovered = build_described_hover(&hit, &described, 3);
        assert_eq!(hovered.kind, ElementKind::Control);
        assert_eq!(hovered.title.as_str(), "send_btn");
        assert_eq!(hovered.chip.as_str(), "send_btn");
        assert_eq!(hovered.rect, Some(Rect2 { min: Vec2::new(378.0, 88.0), max: Vec2::new(458.0, 116.0) }));
        assert!(hovered.format_summary().as_str().contains("entry=#12"));
        assert!(hovered.format_summary().as_str().contains("send_btn"));
    }

    #[test]
    fn described_3d_scene_object_preserves_kind_world_position_and_properties() {
        use aethereal_math::Vec3;

        let hit = InspectHit {
            actor: ActorPath::new("aether.ui.cork_board/world.scene"),
            describer: None,
            entry: 5,
            pass: PassName::of::<Main>(),
            pass_label: Str::from_static("aether.render.main"),
            origin: Vec2::new(100.0, 40.0),
            kind: InspectHitKind::Draw,
            interactive: false,
        };
        let described = EntryDescribed::Scene(DescribedScene {
            id: Str::from_static("mesh/pillar_02"),
            name: Str::from_static("Marble Pillar"),
            kind: ElementKind::Mesh,
            world_position: Some(Vec3::new(3.5, 1.0, -4.25)),
            screen_rect: Some(Rect2 { min: Vec2::new(20.0, 30.0), max: Vec2::new(80.0, 120.0) }),
            properties: vec![InspectProperty::text("material", Str::from_static("travertine"))],
        });
        let hovered = build_described_hover(&hit, &described, 2);
        assert_eq!(hovered.kind, ElementKind::Mesh);
        assert_eq!(hovered.title.as_str(), "Marble Pillar");
        assert_eq!(hovered.world_position, Some(Vec3::new(3.5, 1.0, -4.25)));
        assert_eq!(hovered.rect, Some(Rect2 { min: Vec2::new(120.0, 70.0), max: Vec2::new(180.0, 160.0) }));
        assert_eq!(hovered.properties.len(), 1);
        assert!(hovered.format_summary().as_str().contains("[MESH]"));
        assert!(hovered.format_summary().as_str().contains("world=(3.50,1.00,-4.25)"));
    }

    #[test]
    fn hovering_same_remote_widget_never_flashes_none_rect_or_redispatches_describe() {
        // Catches clobbering a resolved remote widget with a `rect: None` provisional or spamming `DescribeEntry`
        // while moving across pixels of the same `(actor, entry, origin)`.
        let own = ActorPath::new("aether.ui.cork_board/bloomery.desk");
        let hit = remote_screen_hit("aether.ui.cork_board/sabi.cost_card:0", 12, 77);
        let rect_a = Rect2 { min: Vec2::new(10.0, 20.0), max: Vec2::new(140.0, 60.0) };
        let mut rt = XrayRuntime::default();

        let ctx1 = rt.request_hover(Vec2::new(400.0, 100.0)).expect("initial probe dispatches");
        let request =
            expect_describe(rt.resolve_inspected_hits(true, ctx1, &own, Some(&[&hit]), |_| EntryDescribed::Unknown));
        assert!(rt.hovered.is_none(), "pending first DescribeEntry must not flash a rect: None provisional");
        assert!(rt.apply_described_entry(true, &Answered::Yes(element_reply("btn_a", rect_a)), &request).is_none());
        let expected_rect = Some(shift_rect(rect_a, hit.origin));
        assert_eq!(rt.hovered.as_ref().and_then(|h| h.rect), expected_rect);

        // Micro-jitter inside the 2.5px deadband skips GPU probing completely.
        assert!(rt.request_hover(Vec2::new(401.5, 101.0)).is_none());

        // Moving 20px inside the SAME remote widget triggers a probe, hits the same `(actor, entry)`, and keeps
        // the resolved `rect` intact without re-dispatching `DescribeEntry`.
        let ctx2 = rt.request_hover(Vec2::new(420.0, 105.0)).expect("probe beyond deadband dispatches");
        let action = rt.resolve_inspected_hits(true, ctx2, &own, Some(&[&hit, &hit]), |_| EntryDescribed::Unknown);
        assert!(matches!(action, XrayPixelAction::None), "same target must not re-dispatch DescribeEntry");
        let hovered = rt.hovered.as_ref().expect("hovered stays populated");
        assert_eq!(hovered.rect, expected_rect);
        assert_eq!(hovered.layer_count, 2);
    }

    #[test]
    fn continuous_pointer_motion_does_not_drop_in_flight_describe_entry() {
        // Catches `dispatch_inspect_pixel` bumping a shared generation counter and causing in-flight `DescribeEntry`
        // replies to be silently discarded whenever `pending_cursor` triggers the next `InspectPixel`.
        let own = ActorPath::new("aether.ui.cork_board/bloomery.desk");
        let hit_a = remote_screen_hit("aether.ui.cork_board/sabi.cost_card:0", 12, 77);
        let rect_a = Rect2 { min: Vec2::new(10.0, 20.0), max: Vec2::new(140.0, 60.0) };
        let mut rt = XrayRuntime::default();

        let ctx1 = rt.request_hover(Vec2::new(400.0, 100.0)).expect("first probe");
        // Smooth cursor movement arrives while the first `InspectPixel` is still in flight.
        assert!(rt.request_hover(Vec2::new(412.0, 104.0)).is_none());
        assert_eq!(rt.pending_cursor, Some(Vec2::new(412.0, 104.0)));

        let request =
            expect_describe(rt.resolve_inspected_hits(true, ctx1, &own, Some(&[&hit_a]), |_| EntryDescribed::Unknown));
        // Immediately drain `pending_cursor` -> bumps `inspect_generation` while `DescribeEntry` is still in flight!
        let ctx2 = rt.take_pending_probe().expect("queued cursor immediately dispatches next InspectPixel");
        assert_ne!(ctx2.generation, ctx1.generation);
        assert_eq!(request.generation, rt.describe_generation);

        // `DescribeEntry` now answers AFTER `InspectPixel` #2 has already advanced `inspect_generation`.
        assert!(rt.apply_described_entry(true, &Answered::Yes(element_reply("btn_a", rect_a)), &request).is_none());
        let hovered = rt.hovered.as_ref().expect("DescribeEntry reply must be applied, not dropped");
        assert_eq!(hovered.title.as_str(), "btn_a");
        assert_eq!(hovered.rect, Some(shift_rect(rect_a, hit_a.origin)));

        // `InspectPixel` #2 completes on the same widget -> short-circuits cleanly.
        let action = rt.resolve_inspected_hits(true, ctx2, &own, Some(&[&hit_a]), |_| EntryDescribed::Unknown);
        assert!(matches!(action, XrayPixelAction::None));
        assert_eq!(rt.hovered.as_ref().and_then(|h| h.rect), Some(shift_rect(rect_a, hit_a.origin)));
    }

    #[test]
    fn switching_between_remote_widgets_transitions_rect_without_provisional_flash() {
        // Catches snapping to a `rect: None` cursor box between Remote Widget A and Remote Widget B, and verifies
        // stale in-flight `DescribeEntry` replies are rejected if the cursor bounces back before they arrive.
        let own = ActorPath::new("aether.ui.cork_board/bloomery.desk");
        let hit_a = remote_screen_hit("aether.ui.cork_board/sabi.cost_card:0", 12, 77);
        let hit_b = remote_screen_hit("aether.ui.cork_board/sabi.cost_card:0", 19, 77);
        let rect_a = Rect2 { min: Vec2::new(10.0, 20.0), max: Vec2::new(120.0, 56.0) };
        let rect_b = Rect2 { min: Vec2::new(10.0, 80.0), max: Vec2::new(160.0, 120.0) };
        let mut rt = XrayRuntime::default();

        // Settle on Widget A.
        let ctx_a = rt.request_hover(Vec2::new(400.0, 100.0)).expect("probe A");
        let req_a =
            expect_describe(rt.resolve_inspected_hits(true, ctx_a, &own, Some(&[&hit_a]), |_| EntryDescribed::Unknown));
        let _ = rt.apply_described_entry(true, &Answered::Yes(element_reply("btn_a", rect_a)), &req_a);
        let expected_a = Some(shift_rect(rect_a, hit_a.origin));
        assert_eq!(rt.hovered.as_ref().and_then(|h| h.rect), expected_a);

        // Move onto Widget B -> dispatches `DescribeEntry` for B while keeping Widget A's rect cleanly displayed.
        let ctx_b = rt.request_hover(Vec2::new(400.0, 160.0)).expect("probe B");
        let req_b =
            expect_describe(rt.resolve_inspected_hits(true, ctx_b, &own, Some(&[&hit_b]), |_| EntryDescribed::Unknown));
        assert_eq!(
            rt.hovered.as_ref().and_then(|h| h.rect),
            expected_a,
            "previous resolved rect must stay visible until Widget B's DescribeEntry answers"
        );

        // Widget B's DescribeEntry arrives -> transitions straight from rect_a to rect_b with zero rect: None frame.
        let _ = rt.apply_described_entry(true, &Answered::Yes(element_reply("btn_b", rect_b)), &req_b);
        let expected_b = Some(shift_rect(rect_b, hit_b.origin));
        assert_eq!(rt.hovered.as_ref().map(|h| h.title.as_str()), Some("btn_b"));
        assert_eq!(rt.hovered.as_ref().and_then(|h| h.rect), expected_b);

        // Move back to A, start DescribeEntry for A, then immediately bounce back to B before A answers.
        let ctx_back_a = rt.request_hover(Vec2::new(400.0, 100.0)).expect("probe back to A");
        let stale_req_a = expect_describe(
            rt.resolve_inspected_hits(true, ctx_back_a, &own, Some(&[&hit_a]), |_| EntryDescribed::Unknown),
        );
        let ctx_back_b = rt.request_hover(Vec2::new(400.0, 160.0)).expect("probe back to B");
        let action = rt.resolve_inspected_hits(true, ctx_back_b, &own, Some(&[&hit_b]), |_| EntryDescribed::Unknown);
        assert!(matches!(action, XrayPixelAction::None));

        // Stale A reply arrives late -> MUST NOT overwrite B!
        let _ = rt.apply_described_entry(true, &Answered::Yes(element_reply("btn_a", rect_a)), &stale_req_a);
        assert_eq!(rt.hovered.as_ref().map(|h| h.title.as_str()), Some("btn_b"));
        assert_eq!(rt.hovered.as_ref().and_then(|h| h.rect), expected_b);
    }

    #[test]
    fn clicking_during_in_flight_probe_at_different_pixel_waits_for_click_pixel() {
        // Catches a click at pixel B committing the hit of an earlier in-flight hover probe at pixel A.
        let own = ActorPath::new("aether.ui.cork_board/bloomery.desk");
        let hit_a = remote_screen_hit("aether.ui.cork_board/sabi.cost_card:0", 12, 77);
        let hit_b = remote_screen_hit("aether.ui.cork_board/sabi.cost_card:0", 19, 77);
        let rect_b = Rect2 { min: Vec2::new(10.0, 80.0), max: Vec2::new(160.0, 120.0) };
        let mut rt = XrayRuntime::default();

        let ctx_a = rt.request_hover(Vec2::new(400.0, 100.0)).expect("hover probe A");
        assert!(matches!(rt.request_pick(Vec2::new(400.0, 160.0)), XrayPickRequest::Queued));

        // Probe A returns: must NOT consume the pending pick at (400, 160).
        let req_a =
            expect_describe(rt.resolve_inspected_hits(true, ctx_a, &own, Some(&[&hit_a]), |_| EntryDescribed::Unknown));
        assert!(!req_a.pick_immediately, "earlier hover probe must not commit click at a different pixel");
        assert_eq!(rt.pending_pick, Some(Vec2::new(400.0, 160.0)));

        // Queued click pixel B dispatches and commits cleanly when its DescribeEntry returns.
        let ctx_b = rt.take_pending_probe().expect("click pixel B dispatches next");
        let req_b =
            expect_describe(rt.resolve_inspected_hits(true, ctx_b, &own, Some(&[&hit_b]), |_| EntryDescribed::Unknown));
        assert!(req_b.pick_immediately);
        let picked = rt
            .apply_described_entry(true, &Answered::Yes(element_reply("btn_b", rect_b)), &req_b)
            .expect("click pick commits once described");
        assert_eq!(picked.0, Vec2::new(400.0, 160.0));
        assert_eq!(picked.1.title.as_str(), "btn_b");
    }

    #[test]
    fn point_in_rect_checks_inclusive_bounds_and_rejects_outside() {
        let rect = Rect2 { min: Vec2::new(10.0, 20.0), max: Vec2::new(40.0, 50.0) };
        assert!(point_in_rect(Vec2::new(10.0, 20.0), rect));
        assert!(point_in_rect(Vec2::new(25.0, 35.0), rect));
        assert!(point_in_rect(Vec2::new(40.0, 50.0), rect));
        assert!(!point_in_rect(Vec2::new(9.5, 35.0), rect));
        assert!(!point_in_rect(Vec2::new(25.0, 50.5), rect));
    }
}

//! Universal GPU-picking X-ray introspection for [`Desk`](super::Desk) (ADR-0055).
//!
//! Queries [`Renderer::InspectPixel`](aethereal_render::inspect::InspectPixel) at the cursor so X-ray works
//! uniformly across every actor drawn into the window — `Desk`'s own UI widgets, dynamically pinned WASM `Screen`
//! guests on `CorkBoard`, 2D/3D game actors (`Pong`, `Sandbox`, world meshes), and overlays — completely unaffected
//! by post-processing `Does::Effect` passes (motion blur, bloom, tone mapping) or unpicked FX draw passes.

use super::canvas::HoveredInspect;
use super::items::clamp_chip_label;
use super::pins::Anchor;
use super::{Desk, DeskNode};
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_data::{ActorPath, Plain, Str, text};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::Renderer;
use aethereal_render::inspect::{
    DescribeEntry, DescribedElement, DescribedScene, ElementKind, EntryDescribed, InspectHit, InspectHitKind,
    InspectPixel, InspectProperty, Inspected,
};
use aethereal_render::pass::{Interface, PassName};
use aethereal_ui::{ItemKey, KeyPath, Segment};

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

/// Ephemeral runtime state for universal GPU-picking X-ray on [`Desk`].
#[derive(Debug, Default)]
pub struct XrayRuntime {
    pub in_flight: bool,
    pub pending_cursor: Option<Vec2>,
    pub pending_pick: Option<Vec2>,
    pub hovered: Option<HoveredInspect>,
    pub hovered_at: Option<Vec2>,
    pub generation: u64,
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
        self.xray.generation = self.xray.generation.wrapping_add(1);
        self.xray.hovered = None;
        self.xray.hovered_at = None;
        self.xray.pending_cursor = None;
        self.xray.pending_pick = None;
    }

    /// Schedules a rate-limited GPU `InspectPixel` probe at logical coordinate `at`.
    pub fn xray_hover(&mut self, at: Vec2, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.is_inspect() {
            return Ok(());
        }
        if self.xray.in_flight {
            self.xray.pending_cursor = Some(at);
            return Ok(());
        }
        self.dispatch_inspect_pixel(at, turn)
    }

    /// Pins the GPU-picked actor/element under logical coordinate `at`.
    pub fn xray_pick(&mut self, at: Vec2, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let reusable = self.xray.hovered_at.is_some_and(|prev| (prev - at).length() <= 3.0);
        if reusable {
            if let Some(hovered) = self.xray.hovered.clone() {
                self.commit_xray_pick(at, &hovered, turn)?;
                return Ok(());
            }
        }
        self.xray.pending_pick = Some(at);
        if self.xray.in_flight {
            self.xray.pending_cursor = Some(at);
            return Ok(());
        }
        self.dispatch_inspect_pixel(at, turn)
    }

    /// Dispatches one `Renderer::InspectPixel` ask for logical coordinate `at`.
    fn dispatch_inspect_pixel(&mut self, at: Vec2, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(window) = self.window.id() else {
            return Ok(());
        };
        let scale = self.ui.scale().max(0.001);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let x = (at.x * scale).max(0.0).floor() as u32;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let y = (at.y * scale).max(0.0).floor() as u32;
        self.xray.generation = self.xray.generation.wrapping_add(1);
        let generation = self.xray.generation;
        self.xray.in_flight = true;
        let ctx = DeskInspectPixel { at, generation };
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
        self.xray.in_flight = false;
        let pick_now = self.xray.pending_pick.take();

        if let Answered::Yes(Inspected::Hits(hits)) = answered {
            let own_path = turn.path().clone();
            let filtered: Vec<&InspectHit> =
                hits.iter().filter(|hit| !self.is_own_xray_chrome_hit(&own_path, hit)).collect();
            let layer_count = u32::try_from(filtered.len()).unwrap_or(u32::MAX);
            if let Some(top) = filtered.first().copied() {
                if top.actor == own_path {
                    let described = self.ui.describe_entry(top.entry);
                    let hovered = build_described_hover(top, &described, layer_count);
                    self.xray.hovered = Some(hovered.clone());
                    self.xray.hovered_at = Some(ctx.at);
                    if let Some(pick_at) = pick_now {
                        self.commit_xray_pick(pick_at, &hovered, turn)?;
                    }
                } else {
                    let provisional = build_actor_hover(top, layer_count);
                    self.xray.hovered = Some(provisional.clone());
                    self.xray.hovered_at = Some(ctx.at);
                    if let Some(describer) = top.describer {
                        let req = DeskDescribeEntry {
                            generation: ctx.generation,
                            at: pick_now.unwrap_or(ctx.at),
                            actor: top.actor.clone(),
                            entry: top.entry,
                            pass_label: top.pass_label.clone(),
                            origin: top.origin,
                            layer_count,
                            pick_immediately: pick_now.is_some(),
                        };
                        turn.to(describer).ask(&DescribeEntry { entry: top.entry }, &req)?;
                    } else if let Some(pick_at) = pick_now {
                        self.commit_xray_pick(pick_at, &provisional, turn)?;
                    }
                }
            } else {
                self.xray.hovered = None;
                self.xray.hovered_at = None;
                if let Some(pick_at) = pick_now {
                    self.pin_backdrop_fallback(pick_at);
                }
            }
        }

        if self.is_inspect() {
            if let Some(next_at) = self.xray.pending_cursor.take() {
                self.dispatch_inspect_pixel(next_at, turn)?;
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

        if ctx.generation == self.xray.generation {
            self.xray.hovered = Some(refined.clone());
            self.xray.hovered_at = Some(ctx.at);
        }
        if ctx.pick_immediately {
            self.commit_xray_pick(ctx.at, &refined, turn)?;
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

    /// Returns `true` when `hit` belongs to `Desk`'s own X-ray / highlight overlay chrome so X-ray never picks itself.
    fn is_own_xray_chrome_hit(&self, own_path: &ActorPath, hit: &InspectHit) -> bool {
        if hit.actor != *own_path {
            return false;
        }
        let ignored_paths =
            [DeskNode::InspectOverlay.path(), DeskNode::TargetHighlight.path(), DeskNode::MarkupCanvas.path()];
        if ignored_paths.iter().any(|p| self.ui.hit_entry(p) == Some(hit.entry)) {
            return true;
        }
        let EntryDescribed::Element(el) = self.ui.describe_entry(hit.entry) else {
            return false;
        };
        matches!(el.name.as_deref(), Some("inspect_overlay" | "target_highlight" | "markup_canvas"))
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
    }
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
    use aethereal_render::pass::Main;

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
}

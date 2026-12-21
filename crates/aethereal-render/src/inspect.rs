//! Universal GPU pixel inspection, typed element/scene descriptors, and 3D picking helpers (ADR-0055).
//!
//! [`InspectPixel`] queries the renderer for the ordered stack of draw-list entries covering a window pixel across all
//! picked draw passes — including draws that ignore pointer input (`Pointer::Ignores`) — while staying completely
//! unaffected by post-processing [`Does::Effect`](crate::frame::Does::Effect) passes (such as motion blur, bloom, or
//! tone mapping) and draw passes marked [`PassPicking::Skipped`](crate::frame::PassPicking::Skipped).
//!
//! Each [`InspectHit`] names the owning actor's [`ActorPath`], zero-based draw-list `entry`, pass name/label, origin,
//! hit kind, and an optional [`ProtocolRef<EntryDescriber>`] capability. Every `aethereal-ui` `Screen` implements
//! [`EntryDescriber`] automatically, and any 2D/3D game or scene actor may populate a [`ScenePickTable`] and implement
//! [`EntryDescriber`] to return typed [`DescribedScene`] metadata (semantic [`ElementKind`], world position, projected
//! bounds, and structured [`InspectProperty`] key-value pairs).

use crate::pass::PassName;
use aethereal_actor::{ProtocolRef, protocol};
use aethereal_data::{ActorPath, Bound, Plain, Str};
use aethereal_math::{Aabb, Mat4, Ray, Rect2, Vec2, Vec3};
use aethereal_window::WindowId;
use core::fmt::Write as _;
use core::mem;

/// Asks the renderer what drew at `(x, y)` (window surface pixels) of `window` in the next rendered frame, across all
/// picked draw passes (including `Pointer::Ignores` draws), unaffected by post-processing `Does::Effect` passes such
/// as motion blur or bloom (ADR-0055). Answered with [`Inspected`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.inspect_pixel")]
pub struct InspectPixel {
    pub window: WindowId,
    pub x: u32,
    pub y: u32,
}

/// What the renderer answered [`InspectPixel`] with.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "aether.render.inspected")]
pub enum Inspected {
    /// Ordered stack of draw-list entries covering the inspected pixel, topmost first (later passes above earlier
    /// passes; nearest depth first inside depth-tested passes; later calls above earlier calls at equal depth or
    /// without depth).
    Hits(Vec<InspectHit>),
    /// The window was closed, hidden, unknown, or its readback could not be mapped.
    Unshown,
}

/// One draw-list entry covering an inspected pixel, tracing it back to its owning actor and draw list.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "aether.render.inspect_hit")]
pub struct InspectHit {
    /// Full structural path of the actor whose draw list contained this entry.
    pub actor: ActorPath,
    /// Capability to ask this actor [`DescribeEntry`] when it implements [`EntryDescriber`].
    pub describer: Option<ProtocolRef<EntryDescriber>>,
    /// Zero-based index of this entry in `actor`'s last [`DrawList`](crate::draw_list::DrawList).
    pub entry: u32,
    /// The pass that issued this entry (e.g. `Main` or `Interface`).
    pub pass: PassName,
    /// Human-readable kind label of `pass` (e.g. `"aether.render.main"`, `"aether.render.interface"`).
    pub pass_label: Str,
    /// Screen-space origin where `actor`'s own draw list was entered by its caller (excluding internal `Shift`s
    /// opened inside `actor`'s list), in window pixels.
    pub origin: Vec2,
    /// Whether this entry was a `Draw` placement or a `Hit` rectangle.
    pub kind: InspectHitKind,
    /// Whether this entry accepts pointer events (`Pointer != Pointer::Ignores`).
    pub interactive: bool,
}

/// Whether an [`InspectHit`] came from a rendered placement or a hit rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.inspect_hit_kind")]
pub enum InspectHitKind {
    Draw,
    Hit,
}

/// Semantic category of an inspected UI widget or 2D/3D scene object (ADR-0055).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.render.element_kind")]
pub enum ElementKind {
    /// Generic UI widget.
    Widget,
    /// Interactive UI control (button, input, popup trigger, slider).
    Control,
    /// Text or rich-text display element.
    Text,
    /// Layout container or surface panel.
    Container,
    /// Child-actor call slot (`Entry::Call`).
    Slot,
    /// 2D scene entity or sprite.
    Scene2d,
    /// 3D scene entity or world object.
    Scene3d,
    /// 3D mesh or geometry instance.
    Mesh,
    /// Scene camera.
    Camera,
    /// Scene light source.
    Light,
    /// Visual effect, emitter, or particle field.
    Effect,
    /// Unclassified draw-list entry.
    #[default]
    Unknown,
}

impl ElementKind {
    /// Concise uppercase badge label rendered inside structured X-Ray inspector cards.
    #[must_use]
    pub const fn badge(self) -> &'static str {
        match self {
            Self::Widget => "WIDGET",
            Self::Control => "CONTROL",
            Self::Text => "TEXT",
            Self::Container => "PANEL",
            Self::Slot => "SLOT",
            Self::Scene2d => "2D",
            Self::Scene3d => "3D",
            Self::Mesh => "MESH",
            Self::Camera => "CAMERA",
            Self::Light => "LIGHT",
            Self::Effect => "EFFECT",
            Self::Unknown => "ENTRY",
        }
    }

    /// Infers a coarse fallback [`ElementKind`] from a render pass label when the owning actor does not implement
    /// [`EntryDescriber`].
    #[must_use]
    pub fn from_pass_label(pass_label: &str) -> Self {
        let lower = pass_label.to_ascii_lowercase();
        if lower.contains("interface") || lower.contains("ui") {
            Self::Widget
        } else if lower.contains("main") || lower.contains("scene") || lower.contains("world") {
            Self::Scene3d
        } else {
            Self::Unknown
        }
    }
}

/// Typed value carried by one [`InspectProperty`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.render.inspect_value")]
pub enum InspectValue {
    Text(Str),
    Float(f32),
    Int(i64),
    Bool(bool),
    Vec2(Vec2),
    Vec3(Vec3),
    Rect2(Rect2),
}

impl InspectValue {
    /// Compact human-readable representation for inspector rows and prompt summaries.
    #[must_use]
    pub fn format_display(&self) -> String {
        let mut out = String::new();
        match self {
            Self::Text(text) => out.push_str(text.as_str()),
            Self::Float(value) => {
                let _ = write!(out, "{value:.2}");
            }
            Self::Int(value) => {
                let _ = write!(out, "{value}");
            }
            Self::Bool(value) => out.push_str(if *value {
                "true"
            } else {
                "false"
            }),
            Self::Vec2(v) => {
                let _ = write!(out, "({:.1}, {:.1})", v.x, v.y);
            }
            Self::Vec3(v) => {
                let _ = write!(out, "({:.2}, {:.2}, {:.2})", v.x, v.y, v.z);
            }
            Self::Rect2(r) => {
                let _ = write!(out, "{:.0}x{:.0} @ {:.0},{:.0}", r.width(), r.height(), r.min.x, r.min.y);
            }
        }
        out
    }
}

/// One typed key-value property reported by an [`EntryDescriber`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.render.inspect_property")]
pub struct InspectProperty {
    pub key: Str,
    pub value: InspectValue,
}

impl InspectProperty {
    /// Builds a text property with static key.
    #[must_use]
    pub fn text(key: &'static str, value: Str) -> Self {
        Self { key: Str::from_static(key), value: InspectValue::Text(value) }
    }

    /// Builds a floating-point property with static key.
    #[must_use]
    pub const fn float(key: &'static str, value: f32) -> Self {
        Self { key: Str::from_static(key), value: InspectValue::Float(value) }
    }

    /// Builds an integer property with static key.
    #[must_use]
    pub const fn int(key: &'static str, value: i64) -> Self {
        Self { key: Str::from_static(key), value: InspectValue::Int(value) }
    }

    /// Builds a boolean property with static key.
    #[must_use]
    pub const fn bool(key: &'static str, value: bool) -> Self {
        Self { key: Str::from_static(key), value: InspectValue::Bool(value) }
    }

    /// Builds a 2D vector property with static key.
    #[must_use]
    pub const fn vec2(key: &'static str, value: Vec2) -> Self {
        Self { key: Str::from_static(key), value: InspectValue::Vec2(value) }
    }

    /// Builds a 3D vector property with static key.
    #[must_use]
    pub const fn vec3(key: &'static str, value: Vec3) -> Self {
        Self { key: Str::from_static(key), value: InspectValue::Vec3(value) }
    }

    /// Builds a 2D rectangle property with static key.
    #[must_use]
    pub const fn rect2(key: &'static str, value: Rect2) -> Self {
        Self { key: Str::from_static(key), value: InspectValue::Rect2(value) }
    }
}

/// Asks a drawing actor to describe one zero-based entry of its last [`DrawList`](crate::draw_list::DrawList), as
/// returned by [`InspectPixel`]. Answered with [`EntryDescribed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.describe_entry")]
pub struct DescribeEntry {
    pub entry: u32,
}

/// What a drawing actor reports about one of its draw-list entries.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.render.entry_described")]
pub enum EntryDescribed {
    /// A UI widget or named sub-element within this actor's draw list.
    Element(DescribedElement),
    /// A 2D or 3D scene object (mesh, sprite, camera, light, emitter) within this actor's draw list.
    Scene(DescribedScene),
    /// A child-actor call slot (`Entry::Call` / child hit) in this actor's draw list.
    Child {
        /// Structural path of the slot inside the parent actor.
        path: Str,
        /// Slot bounds in the parent actor's coordinates.
        rect: Rect2,
    },
    /// The entry does not map to a known element (stale draw list, shift/keys entry, or out of range).
    Unknown,
}

/// Structured description of one UI element inside a drawing actor's draw list.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.render.described_element")]
pub struct DescribedElement {
    /// Semantic widget category (`Control`, `Text`, `Container`, `Widget`).
    pub kind: ElementKind,
    /// Structural identity within the actor (e.g. a UI `KeyPath` or an entity/part path).
    pub path: Str,
    /// Optional author-declared name (e.g. `name: send_btn` in `view!`).
    pub name: Option<Str>,
    /// Compact readable text content (such as a caption or label), empty when none.
    pub text: Str,
    /// Full unclipped bounding box in the actor's coordinates, when known.
    pub rect: Option<Rect2>,
    /// Visible clipped bounding box in the actor's coordinates, when known.
    pub visible: Option<Rect2>,
    /// Whether this element handles pointer events (`Pointer != Pointer::Ignores`).
    pub interactive: bool,
    /// Typed inspector properties attached by the owning screen or widget.
    pub properties: Vec<InspectProperty>,
}

/// Structured description of one 2D or 3D scene object inside a scene actor's draw list.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.render.described_scene")]
pub struct DescribedScene {
    /// Stable entity or object identifier within the scene actor.
    pub id: Str,
    /// Human-readable display name (e.g. `"hero_mesh"`, `"sun_light"`, `"left_paddle"`).
    pub name: Str,
    /// Semantic object kind (`Mesh`, `Scene3d`, `Scene2d`, `Camera`, `Light`, `Effect`).
    pub kind: ElementKind,
    /// World-space position of the object when known (2D actors may use `z = 0.0`).
    pub world_position: Option<Vec3>,
    /// Projected screen-space bounding box in the actor's coordinates, when known.
    pub screen_rect: Option<Rect2>,
    /// Typed inspector properties (material, velocity, scale, radius, count, etc.).
    pub properties: Vec<InspectProperty>,
}

/// Entry-indexed lookup table helping 2D/3D scene actors implement [`EntryDescriber`] cleanly.
///
/// Clear the table at the start of each frame and call [`ScenePickTable::record`] as draw calls are appended to the
/// actor's [`DrawList`](crate::draw_list::DrawList). Answering [`DescribeEntry`] is then a single O(1) lookup via
/// [`ScenePickTable::describe`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScenePickTable {
    entries: Vec<(u32, DescribedScene)>,
}

impl ScenePickTable {
    /// Creates an empty table.
    #[must_use]
    pub const fn new() -> Self {
        Self { entries: Vec::new() }
    }

    /// Clears all recorded entries before building a new frame's draw list.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Associates draw-list entry index `entry` with `scene`.
    pub fn record(&mut self, entry: u32, scene: DescribedScene) {
        if let Some(existing) = self.entries.iter_mut().find(|(idx, _)| *idx == entry) {
            existing.1 = scene;
        } else {
            self.entries.push((entry, scene));
        }
    }

    /// Resolves draw-list index `entry` into an [`EntryDescribed`] answer for [`EntryDescriber`].
    #[must_use]
    pub fn describe(&self, entry: u32) -> EntryDescribed {
        self.entries
            .iter()
            .find(|(idx, _)| *idx == entry)
            .map_or(EntryDescribed::Unknown, |(_, scene)| EntryDescribed::Scene(scene.clone()))
    }

    /// Number of described draw-list entries currently recorded.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no entries have been recorded yet.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Unprojects a window-space pixel `(0..viewport.x, 0..viewport.y)` (top-left origin) into a world-space [`Ray`] using
/// the inverse of `projection * view`. Returns `None` when `viewport` is degenerate or the ray cannot be unprojected.
#[must_use]
pub fn screen_ray(pixel: Vec2, viewport: Vec2, inverse_view_projection: Mat4) -> Option<Ray> {
    if viewport.x <= 0.0 || viewport.y <= 0.0 {
        return None;
    }
    let ndc_x = (pixel.x / viewport.x).mul_add(2.0, -1.0);
    let ndc_y = (pixel.y / viewport.y).mul_add(-2.0, 1.0);
    Ray::unproject(inverse_view_projection, Vec2::new(ndc_x, ndc_y))
}

/// Intersects `ray` against an axis-aligned world-space [`Aabb`] using the slab method.
///
/// Returns the nearest non-negative distance along `ray` (or `0.0` when `ray.origin` starts inside `bounds`), or `None`
/// when `bounds` is empty or missed.
#[must_use]
pub fn ray_aabb_hit(ray: Ray, bounds: Aabb) -> Option<f32> {
    if bounds.is_empty() {
        return None;
    }
    let axes = [
        (ray.origin.x, ray.direction.x, bounds.min.x, bounds.max.x),
        (ray.origin.y, ray.direction.y, bounds.min.y, bounds.max.y),
        (ray.origin.z, ray.direction.z, bounds.min.z, bounds.max.z),
    ];
    let mut t_min = 0.0_f32;
    let mut t_max = f32::INFINITY;
    for (origin, dir, lo, hi) in axes {
        if dir.abs() <= 1e-8 {
            if origin < lo || origin > hi {
                return None;
            }
            continue;
        }
        let inv = 1.0 / dir;
        let mut t0 = (lo - origin) * inv;
        let mut t1 = (hi - origin) * inv;
        if t0 > t1 {
            mem::swap(&mut t0, &mut t1);
        }
        t_min = t_min.max(t0);
        t_max = t_max.min(t1);
        if t_max < t_min {
            return None;
        }
    }
    Some(t_min)
}

/// Picks the closest world-space [`Aabb`] hit by `ray`, returning `(index, distance, world_point)`.
#[must_use]
pub fn pick_closest_aabb<T>(ray: Ray, candidates: &[(T, Aabb)]) -> Option<(usize, f32, Vec3)> {
    let mut best: Option<(usize, f32)> = None;
    for (index, (_, bounds)) in candidates.iter().enumerate() {
        let Some(distance) = ray_aabb_hit(ray, *bounds) else {
            continue;
        };
        if best.is_none_or(|(_, best_dist)| distance < best_dist) {
            best = Some((index, distance));
        }
    }
    best.map(|(index, distance)| (index, distance, ray.at(distance)))
}

/// Protocol spoken by any drawing actor that can describe its draw-list entries on demand.
#[protocol(DescribeEntry(answers = EntryDescribed))]
pub struct EntryDescriber;

#[cfg(test)]
mod tests {
    use super::*;
    use core::f32::consts::FRAC_PI_2;

    #[test]
    fn scene_pick_table_records_overwrites_and_describes_entries() {
        let mut table = ScenePickTable::new();
        assert!(table.is_empty());

        let mesh = DescribedScene {
            id: Str::from_static("cube_0"),
            name: Str::from_static("Crate"),
            kind: ElementKind::Mesh,
            world_position: Some(Vec3::new(1.0, 2.0, -3.0)),
            screen_rect: None,
            properties: vec![InspectProperty::float("mass", 4.5), InspectProperty::bool("static", false)],
        };
        table.record(7, mesh.clone());
        assert_eq!(table.len(), 1);
        assert_eq!(table.describe(7), EntryDescribed::Scene(mesh));
        assert_eq!(table.describe(99), EntryDescribed::Unknown);

        table.clear();
        assert!(table.is_empty());
        assert_eq!(table.describe(7), EntryDescribed::Unknown);
    }

    #[test]
    fn screen_ray_and_pick_closest_aabb_pick_nearest_3d_box() {
        let view = Mat4::look_at(Vec3::new(0.0, 0.0, 6.0), Vec3::ZERO, Vec3::Y);
        let projection = Mat4::perspective(FRAC_PI_2, 16.0 / 9.0, 0.1, 100.0).expect("valid perspective");
        let inv_vp = (projection * view).inverse().expect("invertible view-projection");

        let viewport = Vec2::new(1280.0, 720.0);
        let ray = screen_ray(Vec2::new(640.0, 360.0), viewport, inv_vp).expect("center ray unprojects");

        let near_box = Aabb::from_half_extents(Vec3::splat(0.5)).translate(Vec3::new(0.0, 0.0, 1.0));
        let far_box = Aabb::from_half_extents(Vec3::splat(0.5)).translate(Vec3::new(0.0, 0.0, -2.0));
        let side_box = Aabb::from_half_extents(Vec3::splat(0.5)).translate(Vec3::new(10.0, 0.0, 0.0));
        let candidates = [("far", far_box), ("near", near_box), ("side", side_box)];

        let (idx, distance, hit_point) = pick_closest_aabb(ray, &candidates).expect("ray hits nearest box");
        assert_eq!(idx, 1, "nearest box along view ray wins over occluded box");
        assert!((hit_point.z - 1.5).abs() < 1e-3, "hit front face of near box: {hit_point:?}");
        assert!(distance > 0.0);
    }
}

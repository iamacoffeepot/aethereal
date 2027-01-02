//! Shared viewer persistence, in-memory bundle loading, and sculpt preview character helpers for Ichor stages.

use aethereal_actor::{ActorRef, Answered, Bytes, Ended, Fault, Held, ProtocolRef, Refused};
use aethereal_bloomery_stage::{PinContext, ProbePinReply, StageRect};
use aethereal_data::{Budget, FilePath, Plain, Str, from_bytes, text, to_bytes};
use aethereal_ichor_asset::{AssetError, AssetSource};
use aethereal_ichor_mesh::{Baking, Detail, Sculpt};
use aethereal_ichor_render::{
    Character, EntityId, Likeness, Material, Medium, Picked, Stage as IchorStage, StorybookMood,
};
use aethereal_ichor_rig::RigSpec;
use aethereal_ichor_sdf::{
    Bone, BoneId, Expression, Form, MaterialId, NodeId, Paint, Parent, RigidPose, SdfNode, Shape, Skeleton, Solid,
};
use aethereal_ichor_viewer::{PickDescription, StageCommand, ViewerState, describe_pick_fields};
use aethereal_lattice::palette::{Opacity, Palette, Theme};
use aethereal_math::{Aabb, Vec2, Vec3};
use aethereal_render::frame::Size;
use aethereal_ui::prelude::*;
use std::collections::BTreeMap;

/// Default studio entity ID for the previewed character or sculpt.
pub(crate) const PREVIEW_ENTITY: EntityId = EntityId(1);

/// Initial offscreen texture size before the first layout pass resizes the stage.
pub(crate) const INITIAL_STAGE_SIZE: Size = Size { width: 64, height: 64 };

/// Default framing bounds used once a character or sculpt enters the stage.
pub(crate) const DEFAULT_BOUNDS: Aabb = Aabb { min: Vec3::new(-0.8, 0.0, -0.8), max: Vec3::new(0.8, 1.8, 0.8) };

/// Default mesh bake detail for interactive studio previews.
pub(crate) const PREVIEW_DETAIL: Detail = Detail { cell_meters: 0.02, halvings: 1 };

/// Inner ADR-0041 deadline for GPU `Stage::Pick` queries during `ProbePin`, leaving margin below
/// `PROBE_PIN_DEADLINE_MILLIS` (150ms) so headless or stalled renderers fall back cleanly to metadata.
pub const PIN_PICK_DEADLINE_MILLIS: u64 = 80;

/// Whether the viewer actor owns a live child [`aethereal_ichor_render::Stage`] (skipped only when no `Renderer` root
/// is present in a headless test harness).
#[derive(Debug, Clone, Copy, PartialEq, Eq, aethereal_data::Bound)]
#[kind(name = "bloomery.ichor.render_stage")]
pub(crate) enum RenderStage {
    Unbound,
    Live(ActorRef<IchorStage>),
}

/// Currently opened file or bundle path inside a viewer stage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ichor.opened_path")]
pub(crate) enum OpenedPath {
    #[default]
    Unopened,
    Open(FilePath),
}

impl OpenedPath {
    /// Returns the opened path when a target has been opened.
    #[must_use]
    pub(crate) const fn as_path(&self) -> Option<&FilePath> {
        match self {
            Self::Unopened => None,
            Self::Open(path) => Some(path),
        }
    }
}

/// Last reported logical center-pane bounding rectangle for a viewer stage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Plain)]
#[kind(name = "bloomery.ichor.viewport_rect")]
pub(crate) enum ViewportRect {
    #[default]
    Unlaid,
    Laid(StageRect),
}

impl ViewportRect {
    /// Converts an optional incoming [`StageRect`] into [`ViewportRect`].
    #[must_use]
    pub(crate) const fn from_option(rect: Option<StageRect>) -> Self {
        match rect {
            Some(rect) => Self::Laid(rect),
            None => Self::Unlaid,
        }
    }
}

/// Whether `PREVIEW_ENTITY` has already been entered on the child [`IchorStage`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ichor.stage_entity")]
pub(crate) enum StageEntity {
    #[default]
    Empty,
    Entered,
}

/// Whether the viewer camera has already been framed to the loaded asset bounds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ichor.camera_framing")]
pub(crate) enum CameraFraming {
    #[default]
    Unframed,
    Framed,
}

/// Retry interval when re-resolving [`aethereal_ichor_mesh::BakerDaemon`] while `Daemons` is restarting or backing off.
pub(crate) const BAKER_RECONNECT_RETRY_NANOS: u64 = 50_000_000;

/// Connection to the shared [`aethereal_ichor_mesh::BakerDaemon`] supervised by `Daemons`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, aethereal_data::Bound)]
#[kind(name = "bloomery.ichor.baker_link")]
pub(crate) enum BakerLink {
    /// Watching the currently bound `BakerDaemon` generation.
    Connected(ProtocolRef<Baking>),
    /// The watched `BakerDaemon` generation ended; re-resolving until a replacement generation starts.
    Reconnecting {
        /// The ended generation, ignored if still briefly visible before `Daemons` unbinds it.
        previous: ProtocolRef<Baking>,
        /// Nanoseconds remaining before the next tick-driven resolution probe.
        retry_in_nanos: u64,
    },
}

impl BakerLink {
    /// Records an ended watched actor, returning `true` when this link matches it and should immediately probe for a
    /// replacement `BakerDaemon`.
    pub(crate) fn handle_ended(&mut self, ended: &Ended) -> bool {
        match *self {
            Self::Connected(current) if ended.actor().id() == current.id() => {
                *self = Self::Reconnecting { previous: current, retry_in_nanos: 0 };
                true
            }
            Self::Connected(_) | Self::Reconnecting { .. } => false,
        }
    }

    /// Whether the `BakerDaemon` it watched ended and none took its place yet, which each `Tick` looks for.
    pub const fn is_reconnecting(&self) -> bool {
        matches!(self, Self::Reconnecting { .. })
    }

    /// Advances the tick retry countdown while reconnecting, returning `true` when it is time to probe `BakerDaemon`.
    pub(crate) fn should_retry_on_tick(&mut self, delta_nanos: u64) -> bool {
        let Self::Reconnecting { previous, retry_in_nanos } = *self else {
            return false;
        };
        if delta_nanos < retry_in_nanos {
            *self = Self::Reconnecting { previous, retry_in_nanos: retry_in_nanos - delta_nanos };
            return false;
        }
        true
    }

    /// Completes reconnection if `candidate` is a fresh `BakerDaemon` generation, returning `Some(baker)` to watch and
    /// forward via `SetBaker`, or resets the retry delay when `BakerDaemon` is still restarting.
    pub(crate) fn finish_probe(&mut self, candidate: Option<ProtocolRef<Baking>>) -> Option<ProtocolRef<Baking>> {
        let Self::Reconnecting { previous, .. } = *self else {
            return None;
        };
        if let Some(next) = candidate {
            if next.id() != previous.id() {
                *self = Self::Connected(next);
                return Some(next);
            }
        }
        *self = Self::Reconnecting { previous, retry_in_nanos: BAKER_RECONNECT_RETRY_NANOS };
        None
    }
}

/// Fault emitted when spawning the child [`IchorStage`] is refused by the engine.
#[derive(Debug, Plain)]
#[kind(name = "bloomery.ichor.stage_refused")]
pub(crate) struct IchorStageRefused {
    pub(crate) why: Str,
}

/// Encodes `why` into an actor [`Fault`].
pub(crate) fn stage_fault(why: Str) -> Fault {
    Fault::new(&IchorStageRefused { why }).unwrap_or_else(Fault::from)
}

/// Transient studio-local viewer preferences persisted outside Git trees via `SaveViewerState`.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.ichor.saved_view")]
pub(crate) struct SavedViewState {
    pub(crate) mood: StorybookMood,
    pub(crate) show_ground: bool,
    pub(crate) paused: bool,
}

impl SavedViewState {
    /// Captures the current mood, ground toggle, and playback pause state from `viewer`.
    #[must_use]
    pub(crate) const fn capture(viewer: &ViewerState) -> Self {
        Self { mood: viewer.mood_preset(), show_ground: viewer.show_ground(), paused: viewer.is_paused() }
    }

    /// Encodes `self` into compact plain bytes for `SaveViewerState`.
    pub(crate) fn encode(&self) -> Option<Vec<u8>> {
        to_bytes(self).ok()
    }

    /// Decodes a previously saved [`SavedViewState`], returning `None` if corrupt or from an incompatible version.
    #[must_use]
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        let mut budget = Budget::new(4096);
        from_bytes(bytes, &mut budget).ok()
    }

    /// Applies restored preferences onto `viewer` and returns the corresponding [`StageCommand`]s to dispatch.
    pub(crate) fn apply(self, viewer: &mut ViewerState) -> Vec<StageCommand> {
        let mut commands = Vec::new();
        if viewer.mood_preset() != self.mood {
            commands.push(viewer.set_mood(self.mood));
        }
        if viewer.show_ground() != self.show_ground {
            commands.push(viewer.toggle_ground());
        }
        if viewer.is_paused() != self.paused {
            commands.push(viewer.toggle_pause());
        }
        commands
    }
}

/// Palette matching Bloomery's current dark or light studio theme.
#[must_use]
pub(crate) fn studio_palette(dark: bool) -> Palette {
    let theme = if dark {
        Theme::Lichen
    } else {
        Theme::Bloom
    };
    Palette::of(theme, Opacity::Solid)
}

/// KeyPath of the [`aethereal_ichor_viewer::Viewport`] part inside `CharacterViewer` and `SculptViewer`.
#[must_use]
pub(crate) fn viewport_key_path() -> KeyPath {
    KeyPath::of(&[Segment::Place(0), Segment::Place(0)])
}

/// Formats normalized viewport coordinates for a dropped `:pin_N:` probe.
#[must_use]
pub(crate) fn format_pin_uv(point: Vec2, size: Size) -> Str {
    let width = (size.width.max(1)) as f32;
    let height = (size.height.max(1)) as f32;
    let u = (point.x / width).clamp(0.0, 1.0);
    let v = (point.y / height).clamp(0.0, 1.0);
    text!("{u:.3}, {v:.3}")
}

/// Human-readable label for a [`StorybookMood`] preset.
#[must_use]
pub(crate) const fn mood_label(mood: StorybookMood) -> &'static str {
    match mood {
        StorybookMood::MorningAtelierPaper => "Morning",
        StorybookMood::GoldenRembrandt => "Golden",
        StorybookMood::MoonlitDream => "Moonlit",
        StorybookMood::CandlelitEmber => "Candlelit",
    }
}

/// In-memory [`AssetSource`] populated from batch-read `Journal` blobs for one character bundle directory.
pub(crate) struct MemAssetSource {
    files: BTreeMap<Str, Vec<u8>>,
}

impl MemAssetSource {
    /// Creates a new source from `(file_name, bytes)` pairs.
    #[must_use]
    pub(crate) fn new(files: BTreeMap<Str, Vec<u8>>) -> Self {
        Self { files }
    }
}

impl AssetSource for MemAssetSource {
    fn read(&self, file_name: &str) -> Result<Option<Vec<u8>>, AssetError> {
        Ok(self.files.get(file_name).cloned())
    }
}

/// Builds a minimal studio [`Character`] wearing `sculpt_file` so standalone `.sculpt` files render live in 3D on an
/// [`IchorStage`].
pub(crate) fn build_sculpt_preview_character(
    sculpt: &Sculpt,
    sculpt_file: Vec<u8>,
    mut put: impl FnMut(Vec<u8>) -> Result<Bytes, Refused>,
) -> Result<Character, Fault> {
    let mut bones = Vec::with_capacity(sculpt.bones.len().max(1));
    if sculpt.bones.is_empty() {
        bones.push(Bone { name: text!("root"), parent: Parent::Root, rest: RigidPose::IDENTITY });
    } else {
        for (index, name) in sculpt.bones.iter().enumerate() {
            let parent = if index == 0 {
                Parent::Root
            } else {
                Parent::Bone(BoneId(0))
            };
            bones.push(Bone { name: name.clone(), parent, rest: RigidPose::IDENTITY });
        }
    }
    let material_count = sculpt.pieces.iter().map(|piece| piece.material.0.saturating_add(1)).max().unwrap_or(1);
    let shape =
        Shape::RoundCone { from: Vec3::ZERO, to: Vec3::ZERO, from_radius_meters: 0.001, to_radius_meters: 0.001 };
    let paint = Paint { material: MaterialId(0), pigment: [0; 4], ink: 0.0 };
    let form = Form {
        skeleton: Skeleton { bones },
        materials: material_count,
        nodes: vec![SdfNode::Shape { shape, paint, bone: BoneId(0) }],
        solids: vec![Solid::new(NodeId(0))],
        ribbons: Vec::new(),
        expressions: sculpt
            .expressions
            .iter()
            .map(|name| Expression { name: name.clone(), changes: Vec::new() })
            .collect(),
        glows: Vec::new(),
    };
    let rig = RigSpec {
        center: BoneId(0),
        mass_kilograms: 5.0,
        legs: Vec::new(),
        gaze: Vec::new(),
        chains: Vec::new(),
        hinges: Vec::new(),
        sways: Vec::new(),
        habits: Vec::new(),
    };
    let materials = (0..material_count)
        .map(|_| Material {
            medium: Medium::Cloth,
            roughness: 0.85,
            cover: 0.0,
            base: Vec3::new(0.86, 0.82, 0.76),
            granulation: 0.45,
            emission: Vec3::ZERO,
            rim: 0.15,
            sway_meters: 0.0,
        })
        .collect();

    let form_bytes = to_bytes(&form).map_err(|_| {
        Fault::new(&IchorStageRefused { why: text!("encode preview form") }).unwrap_or_else(Fault::from)
    })?;
    let rig_bytes = to_bytes(&rig)
        .map_err(|_| Fault::new(&IchorStageRefused { why: text!("encode preview rig") }).unwrap_or_else(Fault::from))?;

    let form_blob = put(form_bytes)
        .map_err(|err| Fault::new(&IchorStageRefused { why: text!("{err}") }).unwrap_or_else(Fault::from))?;
    let rig_blob = put(rig_bytes)
        .map_err(|err| Fault::new(&IchorStageRefused { why: text!("{err}") }).unwrap_or_else(Fault::from))?;
    let sculpt_blob = put(sculpt_file)
        .map_err(|err| Fault::new(&IchorStageRefused { why: text!("{err}") }).unwrap_or_else(Fault::from))?;

    Ok(Character {
        form: form_blob,
        sculpts: vec![sculpt_blob],
        rig: rig_blob,
        materials,
        likeness: Likeness::PLAIN,
        detail: PREVIEW_DETAIL,
    })
}

/// Ask context carried across an in-flight `Stage::Pick` query triggered by `ProbePin`.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.ichor.pin_pick")]
pub struct PinPickCtx {
    pub id: u64,
}

/// Held `ProbePinReply` waiting for the child `Stage::Pick` answer, alongside its fallback metadata context.
#[derive(aethereal_data::Bound)]
#[kind(name = "bloomery.ichor.pending_pin_probe")]
pub struct PendingPinProbe {
    pub id: u64,
    pub held: Held<ProbePinReply>,
    pub fallback: PinContext,
}

/// Formats normalized UV coordinates as `"u, v"`.
#[must_use]
pub fn format_uv(uv: Vec2) -> Str {
    text!("{:.3}, {:.3}", uv.x.clamp(0.0, 1.0), uv.y.clamp(0.0, 1.0))
}

/// Enriches `fallback` with 3D semantic fields from `answered`, returning `fallback` unchanged on miss or failure.
#[must_use]
pub fn apply_pick_to_pin_context(fallback: PinContext, answered: &Answered<Picked>) -> PinContext {
    let Answered::Yes(picked) = answered else {
        return fallback;
    };
    match describe_pick_fields(picked) {
        PickDescription::Miss => fallback,
        PickDescription::Hit { summary, mut fields } => {
            let summary = if fallback.summary.is_empty() {
                summary
            } else {
                text!("{summary} · {}", fallback.summary)
            };
            fields.extend(fallback.fields);
            PinContext { summary, fields }
        }
    }
}

#[cfg(test)]
mod pick_tests {
    use super::*;
    use aethereal_ichor_mesh::PartLabel;
    use aethereal_ichor_render::{EntityHit, GroundHit, GroundSurface, PickedBone};

    fn base_context() -> PinContext {
        PinContext {
            summary: text!("sample · Morning"),
            fields: vec![
                (Str::from_static("asset"), text!("sample")),
                (Str::from_static("mood"), Str::from_static("Morning")),
                (Str::from_static("viewport_uv"), text!("0.500, 0.500")),
                (Str::from_static("bundle_path"), text!("assets/sample")),
            ],
        }
    }

    #[test]
    fn apply_pick_to_pin_context_enriches_entity_and_ground_and_preserves_fallback_on_miss() {
        // Catches dropped fallback metadata fields or broken Miss/No fallback in viewer ProbePin answers.
        let miss = apply_pick_to_pin_context(base_context(), &Answered::Yes(Picked::Miss));
        assert_eq!(miss, base_context());

        let entity = Picked::Entity(EntityHit {
            entity: EntityId(1),
            part: PartLabel::SculptPiece(text!("cape")),
            material: MaterialId(2),
            bone: PickedBone::Weighted { id: BoneId(4), name: text!("spine"), distance_meters: 0.08 },
            world_position_meters: Vec3::new(0.1, 1.2, 0.3),
            distance_meters: 2.5,
        });
        let enriched = apply_pick_to_pin_context(base_context(), &Answered::Yes(entity));
        assert_eq!(enriched.summary, text!("cape · spine · mat 2 · sample · Morning"));
        assert!(enriched.fields.contains(&(Str::from_static("hit_kind"), Str::from_static("entity"))));
        assert!(enriched.fields.contains(&(Str::from_static("part"), text!("cape"))));
        assert!(enriched.fields.contains(&(Str::from_static("bone_name"), text!("spine"))));
        assert!(enriched.fields.contains(&(Str::from_static("bone_id"), text!("4"))));
        assert!(enriched.fields.contains(&(Str::from_static("material_id"), text!("2"))));
        assert!(enriched.fields.contains(&(Str::from_static("asset"), text!("sample"))));
        assert!(enriched.fields.contains(&(Str::from_static("bundle_path"), text!("assets/sample"))));

        let ground = Picked::Ground(GroundHit {
            surface: GroundSurface::TerrainCell { column: 1, row: 2, material: MaterialId(0) },
            world_position_meters: Vec3::new(0.0, 0.0, 1.0),
            world_normal: Vec3::Y,
            distance_meters: 3.0,
        });
        let enriched_ground = apply_pick_to_pin_context(base_context(), &Answered::Yes(ground));
        assert_eq!(enriched_ground.summary, text!("ground (1, 2) · mat 0 · sample · Morning"));
        assert!(enriched_ground.fields.contains(&(Str::from_static("hit_kind"), Str::from_static("ground"))));
        assert!(enriched_ground.fields.contains(&(Str::from_static("ground_cell"), text!("1, 2"))));
        assert!(enriched_ground.fields.contains(&(Str::from_static("world_normal"), text!("0.000, 1.000, 0.000"))));
        assert!(enriched_ground.fields.contains(&(Str::from_static("mood"), Str::from_static("Morning"))));
    }
}

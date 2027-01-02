//! Shared viewer state types, ask contexts, bundle-source adapters, and pin-pick formatting for Ichor stages.

use aethereal_actor::{ActorRef, Answered, Bytes, Ended, Fault, Held, ProtocolRef};
use aethereal_bloomery_stage::{OpenReason, PinContext, ProbePinReply, StageRect, ViewerTargetKind};
use aethereal_data::{Bound, Budget, FilePath, Plain, Str, from_bytes, text, to_bytes};
use aethereal_files::Mount;
use aethereal_ichor_asset::{AssetError, AssetSource};
use aethereal_ichor_mesh::{Baking, Detail};
use aethereal_ichor_render::{EntityId, Medium, Picked, Stage as IchorStage, StorybookMood};
use aethereal_ichor_viewer::{Laying, PickDescription, StageCommand, ViewerState, describe_pick_fields};
use aethereal_lattice::palette::{Opacity, Palette, Theme};
use aethereal_math::{Aabb, Vec2, Vec3};
use aethereal_render::frame::Size;
use aethereal_ui::prelude::*;
use std::collections::BTreeMap;

/// Default studio entity ID for the previewed character, prop, sculpt, or swatch showcase.
pub const PREVIEW_ENTITY: EntityId = EntityId(1);

/// Initial offscreen texture size before the first layout pass resizes the stage.
pub const INITIAL_STAGE_SIZE: Size = Size { width: 64, height: 64 };

/// Default framing bounds used when an asset provides no explicit tighter AABB.
pub const DEFAULT_BOUNDS: Aabb = Aabb { min: Vec3::new(-0.8, 0.0, -0.8), max: Vec3::new(0.8, 1.8, 0.8) };

/// Default mesh bake detail for interactive studio previews.
pub const PREVIEW_DETAIL: Detail = Detail { cell_meters: 0.02, halvings: 1 };

/// Inner ADR-0041 deadline for GPU `Stage::Pick` queries during `ProbePin`, leaving margin below
/// `PROBE_PIN_DEADLINE_MILLIS` (150ms) so headless or stalled renderers fall back cleanly to metadata.
pub const PIN_PICK_DEADLINE_MILLIS: u64 = 80;

/// Retry interval when re-resolving [`aethereal_ichor_mesh::BakerDaemon`] while `Daemons` is restarting or backing off.
pub const BAKER_RECONNECT_RETRY_NANOS: u64 = 50_000_000;

/// Whether the viewer actor owns a live child [`IchorStage`] (unbound only in headless test harnesses without
/// `Renderer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.ichor.render_stage")]
pub enum RenderStage {
    Unbound,
    Live(ActorRef<IchorStage>),
}

/// Currently opened file or bundle path inside a viewer stage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ichor.opened_path")]
pub enum OpenedPath {
    #[default]
    Unopened,
    Open(FilePath),
}

impl OpenedPath {
    /// Returns the opened path when a target has been opened.
    #[must_use]
    pub const fn as_path(&self) -> Option<&FilePath> {
        match self {
            Self::Unopened => None,
            Self::Open(path) => Some(path),
        }
    }
}

/// Last reported logical center-pane bounding rectangle for a viewer stage.
#[derive(Debug, Clone, Copy, Default, PartialEq, Plain)]
#[kind(name = "bloomery.ichor.viewport_rect")]
pub enum ViewportRect {
    #[default]
    Unlaid,
    Laid(StageRect),
}

impl ViewportRect {
    /// Converts an optional incoming [`StageRect`] into [`ViewportRect`].
    #[must_use]
    pub const fn from_option(rect: Option<StageRect>) -> Self {
        match rect {
            Some(rect) => Self::Laid(rect),
            None => Self::Unlaid,
        }
    }
}

/// Whether `PREVIEW_ENTITY` has already been entered on the child [`IchorStage`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ichor.stage_entity")]
pub enum StageEntity {
    #[default]
    Empty,
    Entered,
}

/// Whether the viewer camera has already been framed to the loaded asset bounds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ichor.camera_framing")]
pub enum CameraFraming {
    #[default]
    Unframed,
    Framed,
}

/// Whether the opened asset supplies authored terrain that must not be overwritten by the synthetic studio floor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ichor.authored_ground")]
pub enum AuthoredGround {
    #[default]
    Absent,
    Present,
}

/// Result of dispatching an async load operation to the child [`IchorStage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageDispatch {
    /// A request is in flight to the live child `IchorStage`.
    Pending,
    /// No `IchorStage` is running (headless test harness without `Renderer`).
    Unbound,
}

/// Connection to the shared [`aethereal_ichor_mesh::BakerDaemon`] supervised by `Daemons`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.ichor.baker_link")]
pub enum BakerLink {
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
    pub fn handle_ended(&mut self, ended: &Ended) -> bool {
        match *self {
            Self::Connected(current) if ended.actor().id() == current.id() => {
                *self = Self::Reconnecting { previous: current, retry_in_nanos: 0 };
                true
            }
            Self::Connected(_) | Self::Reconnecting { .. } => false,
        }
    }

    /// Whether the `BakerDaemon` it watched ended and none took its place yet, which each `Tick` looks for.
    #[must_use]
    pub const fn is_reconnecting(&self) -> bool {
        matches!(self, Self::Reconnecting { .. })
    }

    /// Advances the tick retry countdown while reconnecting, returning `true` when it is time to probe `BakerDaemon`.
    pub fn should_retry_on_tick(&mut self, delta_nanos: u64) -> bool {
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
    pub fn finish_probe(&mut self, candidate: Option<ProtocolRef<Baking>>) -> Option<ProtocolRef<Baking>> {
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

/// Where an opened bundle's files live in its mount.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ichor.bundle_place")]
pub enum BundlePlace {
    /// The mount's root, as of a descriptor opened there.
    Root,
    /// Beneath this directory path inside the mount.
    Beneath(FilePath),
}

impl BundlePlace {
    /// Where the bundle `path` opens is: the directory itself, or the one its descriptor is in.
    #[must_use]
    pub fn of(path: &FilePath, kind: ViewerTargetKind) -> Self {
        match kind {
            ViewerTargetKind::Directory => Self::Beneath(path.clone()),
            ViewerTargetKind::File => {
                let parent = path.as_str().rsplit_once('/').and_then(|(parent, _)| FilePath::parse(parent).ok());
                parent.map_or(Self::Root, Self::Beneath)
            }
        }
    }

    /// The prefix its entries are listed by.
    #[must_use]
    pub fn prefix(&self) -> Option<FilePath> {
        match self {
            Self::Root => None,
            Self::Beneath(directory) => Some(directory.clone()),
        }
    }

    /// The path of `entry` within the bundle, or `None` when it lies outside the bundle.
    #[must_use]
    pub fn name_of(&self, entry: &FilePath) -> Option<Str> {
        match self {
            Self::Root => Some(Str::copy_str(entry.as_str())),
            Self::Beneath(directory) => {
                let beneath = entry.as_str().strip_prefix(directory.as_str())?.strip_prefix('/')?;
                Some(Str::copy_str(beneath))
            }
        }
    }
}

/// Ask context for listing the opened bundle's directory via `Files::ListEntries`.
#[derive(Debug, Clone, Plain)]
#[kind(name = "bloomery.ichor.listing_bundle")]
pub struct ListingBundle {
    pub generation: u64,
    pub reason: OpenReason,
    pub mount: Mount,
    pub place: BundlePlace,
}

/// Ask context for reading one file of the opened bundle via `Files::ReadFile`.
#[derive(Debug, Clone, Plain)]
#[kind(name = "bloomery.ichor.reading_bundle_file")]
pub struct ReadingBundleFile {
    pub generation: u64,
    pub reason: OpenReason,
    /// Relative path within the bundle directory, such as `ichor.asset.bin` or `form.bin`.
    pub name: Str,
}

/// Ask context for reading a single standalone file via `Files::ReadFile`.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.ichor.single_file_read")]
pub struct SingleFileRead {
    pub generation: u64,
    pub reason: OpenReason,
}

/// Files read so far for the bundle of the active generation.
#[derive(Default, Bound)]
#[kind(name = "bloomery.ichor.bundle_reads")]
pub struct BundleReads {
    /// How many file reads asked for are not answered yet.
    pub unanswered: u32,
    /// Each file read, keyed by its relative path within the bundle directory.
    pub files: BTreeMap<Str, Bytes>,
}

/// Ask context for `Enter` and `Replace` requests sent to the child [`IchorStage`].
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.ichor.stage_enter")]
pub struct StageEnter {
    pub generation: u64,
    pub reason: OpenReason,
}

/// Ask context for `Leave` requests sent to the child [`IchorStage`].
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.ichor.stage_leave")]
pub struct StageLeave {
    pub generation: u64,
}

/// Unified ask context for `Stage::SetGround` (both synthetic studio floor toggles and authored terrain bundles).
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.ichor.ground_ask")]
pub enum GroundAsk {
    /// Synthetic studio floor toggle triggered by [`ViewerState::toggle_ground`].
    StudioFloor(Laying),
    /// Authored terrain bundle laid by `TerrainViewer` or `SceneViewer`.
    AuthoredTerrain { generation: u64, reason: OpenReason },
}

/// Ask context carried across an in-flight `Stage::Pick` query triggered by `ProbePin`.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.ichor.pin_pick")]
pub struct PinPickCtx {
    pub id: u64,
}

/// Held `ProbePinReply` waiting for the child `Stage::Pick` answer, alongside its fallback metadata context.
#[derive(Bound)]
#[kind(name = "bloomery.ichor.pending_pin_probe")]
pub struct PendingPinProbe {
    pub id: u64,
    pub held: Held<ProbePinReply>,
    pub fallback: PinContext,
}

/// Fault emitted when spawning the child [`IchorStage`] is refused by the engine.
#[derive(Debug, Plain)]
#[kind(name = "bloomery.ichor.stage_refused")]
pub struct IchorStageRefused {
    pub why: Str,
}

/// Encodes `why` into an actor [`Fault`].
pub fn stage_fault(why: Str) -> Fault {
    Fault::new(&IchorStageRefused { why }).unwrap_or_else(Fault::from)
}

/// Transient studio-local viewer preferences persisted outside Git trees via `SaveViewerState`.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.ichor.saved_view")]
pub struct SavedViewState {
    pub mood: StorybookMood,
    pub show_ground: bool,
    pub paused: bool,
}

impl SavedViewState {
    /// Captures the current mood, ground toggle, and playback pause state from `viewer`.
    #[must_use]
    pub const fn capture(viewer: &ViewerState) -> Self {
        Self { mood: viewer.mood_preset(), show_ground: viewer.show_ground(), paused: viewer.is_paused() }
    }

    /// Encodes `self` into compact plain bytes for `SaveViewerState`.
    #[must_use]
    pub fn encode(&self) -> Option<Vec<u8>> {
        to_bytes(self).ok()
    }

    /// Decodes a previously saved [`SavedViewState`], returning `None` if corrupt or from an incompatible version.
    #[must_use]
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut budget = Budget::new(4096);
        from_bytes(bytes, &mut budget).ok()
    }

    /// Applies restored preferences onto `viewer` (respecting active `ViewerControls`) and returns the corresponding
    /// [`StageCommand`]s to dispatch.
    #[must_use]
    pub fn apply(self, viewer: &mut ViewerState) -> Vec<StageCommand> {
        let controls = viewer.controls();
        let mut commands = Vec::new();
        if viewer.mood_preset() != self.mood {
            commands.push(viewer.set_mood(self.mood));
        }
        if controls.shows_ground_toggle() && viewer.show_ground() != self.show_ground {
            commands.push(viewer.toggle_ground());
        }
        if controls.shows_playback() && viewer.is_paused() != self.paused {
            commands.push(viewer.toggle_pause());
        }
        commands
    }
}

/// Palette matching Bloomery's current dark or light studio theme.
#[must_use]
pub fn studio_palette(dark: bool) -> Palette {
    let theme = if dark {
        Theme::Lichen
    } else {
        Theme::Bloom
    };
    Palette::of(theme, Opacity::Solid)
}

/// KeyPath of the [`aethereal_ichor_viewer::Viewport`] part inside every Ichor viewer actor.
#[must_use]
pub fn viewport_key_path() -> KeyPath {
    KeyPath::of(&[Segment::Place(0), Segment::Place(0)])
}

/// Returns `bounds` when non-empty, or [`DEFAULT_BOUNDS`] otherwise.
pub fn effective_bounds(bounds: Aabb) -> Aabb {
    if bounds.is_empty() {
        DEFAULT_BOUNDS
    } else {
        bounds
    }
}

/// Formats normalized viewport coordinates for a dropped `:pin_N:` probe.
#[must_use]
#[expect(clippy::cast_precision_loss, reason = "viewport sides fit comfortably in f32")]
pub fn format_pin_uv(point: Vec2, size: Size) -> Str {
    let width = size.width.max(1) as f32;
    let height = size.height.max(1) as f32;
    let u = (point.x / width).clamp(0.0, 1.0);
    let v = (point.y / height).clamp(0.0, 1.0);
    text!("{u:.3}, {v:.3}")
}

/// Formats normalized UV coordinates as `"u, v"`.
#[must_use]
pub fn format_uv(uv: Vec2) -> Str {
    text!("{:.3}, {:.3}", uv.x.clamp(0.0, 1.0), uv.y.clamp(0.0, 1.0))
}

/// Human-readable label for a [`StorybookMood`] preset.
#[must_use]
pub const fn mood_label(mood: StorybookMood) -> &'static str {
    match mood {
        StorybookMood::MorningAtelierPaper => "Morning",
        StorybookMood::GoldenRembrandt => "Golden",
        StorybookMood::MoonlitDream => "Moonlit",
        StorybookMood::CandlelitEmber => "Candlelit",
    }
}

/// Human-readable label for a material [`Medium`].
#[must_use]
pub const fn medium_label(medium: Medium) -> &'static str {
    match medium {
        Medium::Skin => "Skin",
        Medium::Iris => "Iris",
        Medium::Hair => "Hair",
        Medium::Cloth => "Cloth",
        Medium::Brass => "Brass",
        Medium::Enamel => "Enamel",
        Medium::Stone => "Stone",
        Medium::Bark => "Bark",
        Medium::Foliage => "Foliage",
        Medium::Gloss => "Gloss",
        Medium::Ink => "Ink",
        Medium::Glass => "Glass",
    }
}

/// In-memory [`AssetSource`] populated from batch-read `Files` blobs for one bundle directory.
pub struct MemAssetSource {
    files: BTreeMap<Str, Vec<u8>>,
}

impl MemAssetSource {
    /// Creates a new source from `(file_name, bytes)` pairs.
    #[must_use]
    pub const fn new(files: BTreeMap<Str, Vec<u8>>) -> Self {
        Self { files }
    }
}

impl AssetSource for MemAssetSource {
    fn read(&self, file_name: &str) -> Result<Option<Vec<u8>>, AssetError> {
        Ok(self.files.get(file_name).cloned())
    }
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
    use aethereal_ichor_sdf::{BoneId, MaterialId};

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

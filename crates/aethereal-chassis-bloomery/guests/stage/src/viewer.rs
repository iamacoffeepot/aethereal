//! Actor-routed typed file viewer protocol, matcher newtypes, warm slot keys, and `StageBus` bridge types
//! (Bloomery ADR-0004).
//!
//! Viewers are ordinary `wasm32` `Screen` actors pinned on `Screens` (`PinLayer::Board`) bounded to Desk's center
//! viewport rectangle beneath the `Top`-layer Markup Canvas. This module holds only `#[no_std]`-compatible plain
//! protocol types so both `aethereal-chassis-bloomery` (host `ViewerBridge`) and guest crates (`Desk` and third-party
//! viewer actors packed over `aethereal-bloomery-sabi-base`) share one exact contract.

use crate::colony::{InboxStageActor, LoadInbox, LoadPatch, PatchStageActor};
use crate::{
    PlaybackStage, PublishStageState, StageAction, StageActor, StageControl, StageInputKind, StageManifest,
    StagePlayback, StageRect,
};
use aethereal_actor::{Bytes, ProtocolRef, protocol};
use aethereal_bloomery_journal::{HeadRef, ProjectId, StageId};
use aethereal_bloomery_tree::TreePath;
use aethereal_data::{
    ActorPath, Bound, Budget, Envelope, FilePath, KIND_PREFIX_BYTES, KeyName, Kind, KindId, KindKey, KindName, Plain,
    SchemaNode, SchemaNodes, Str, from_bytes, peek_envelope_kind, peek_kind, split_envelope,
};
use aethereal_files::Mount;
use aethereal_math::Vec2;
use aethereal_ui::PinName;
use core::fmt;

/// Maximum byte length of a validated [`FileExtension`].
pub const MAX_FILE_EXTENSION_BYTES: usize = 32;

/// Maximum byte size accepted for one per-file studio-local viewer state blob (16 KiB).
pub const MAX_VIEWER_STATE_BYTES: usize = 16_384;

/// Deadline in milliseconds for a viewer actor to answer [`ProbePin`] before Desk falls back to a plain 2D pin.
pub const PROBE_PIN_DEADLINE_MILLIS: u32 = 150;

/// Maximum key-value semantic facts retained from a single [`PinContext`] reply.
pub const MAX_PIN_CONTEXT_FIELDS: usize = 16;

/// Maximum UTF-8 byte length retained for [`PinContext::summary`].
pub const MAX_PIN_CONTEXT_SUMMARY_BYTES: usize = 256;

/// Maximum UTF-8 byte length retained for each [`PinContext::fields`] key.
pub const MAX_PIN_CONTEXT_KEY_BYTES: usize = 64;

/// Maximum UTF-8 byte length retained for each [`PinContext::fields`] value.
pub const MAX_PIN_CONTEXT_VALUE_BYTES: usize = 256;

fn clamp_utf8(raw: &str, max_bytes: usize) -> Str {
    let trimmed = raw.trim();
    if trimmed.len() <= max_bytes {
        return Str::copy_str(trimmed);
    }
    let mut end = max_bytes;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    Str::copy_str(&trimmed[..end])
}

/// Maximum byte length of a [`KeyName`] / [`PinName`] in `aethereal-data` (ADR-0008).
const MAX_KEY_NAME_BYTES: usize = 64;

/// Validated lowercase file extension without a leading dot (for example `"sculpt"`, `"wgsl"`, `"svg"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.file_extension")]
pub struct FileExtension(Str);

impl FileExtension {
    /// Parses and normalizes a file extension, trimming an optional single leading `'.'`, lowercasing ASCII letters,
    /// and rejecting empty, over-long, or non-alphanumeric extensions.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.strip_prefix('.').unwrap_or(raw);
        let bytes = trimmed.as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_FILE_EXTENSION_BYTES {
            return None;
        }
        if !bytes.iter().all(u8::is_ascii_alphanumeric) {
            return None;
        }
        let lowered = trimmed.to_ascii_lowercase();
        Some(Self(Str::copy_str(&lowered)))
    }

    /// Extracts and validates the final file extension from `path`, ignoring dotfiles without an extension (such as
    /// `".gitignore"`).
    #[must_use]
    pub fn from_path(path: &TreePath) -> Option<Self> {
        let text = path.as_str();
        let file_name = text.rsplit('/').next()?;
        let (stem, ext) = file_name.rsplit_once('.')?;
        if stem.is_empty() {
            return None;
        }
        Self::parse(ext)
    }

    /// Returns the normalized lowercase extension text without a leading dot.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Display for FileExtension {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Budget in bytes when decoding an embedded [`Envelope`] schema to extract its root type name for UI badges.
const ENVELOPE_SCHEMA_PEEK_BUDGET_BYTES: usize = 64 * 1024;

/// Right-side binary kind badge surfaced in Desk's Files tree and File Stage header for framed / `Envelope` files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.binary_kind_badge")]
pub enum BinaryKindBadge {
    /// Plain text or non-framed binary file with no recognized Aethereal kind header.
    #[default]
    None,
    /// Qualified Aethereal [`KindName`] (for example `ichor.asset.character_manifest`, `ichor.sdf.form`).
    Named(KindName),
    /// Root type name decoded directly from an [`Envelope`]'s embedded schema when its [`KindName`] is not registered.
    SchemaType(Str),
}

impl BinaryKindBadge {
    /// Returns whether this badge carries a displayable binary kind label.
    #[must_use]
    pub const fn is_present(&self) -> bool {
        !matches!(self, Self::None)
    }

    /// Returns the badge text when present.
    #[must_use]
    pub fn label(&self) -> Option<&str> {
        match self {
            Self::None => None,
            Self::Named(kind) => Some(kind.as_str()),
            Self::SchemaType(name) => Some(name.as_str()),
        }
    }
}

/// Peeks the [`KindKey`] of a bare 16-byte framed blob, a `.sculpt` file, or an [`Envelope`]-wrapped blob (ADR-0063),
/// including when `bytes` is a bounded prefix shorter than the full file.
#[must_use]
pub fn peek_blob_kind_key(bytes: &[u8]) -> Option<KindKey> {
    if bytes.len() < KIND_PREFIX_BYTES {
        return None;
    }
    let head = peek_kind(&bytes[..KIND_PREFIX_BYTES]).ok()?;
    if head.key != Envelope::KEY {
        return Some(head.key);
    }
    if head.id != KindId::of::<Envelope>() {
        return None;
    }
    if let Ok(inner) = peek_envelope_kind(bytes) {
        return Some(inner.key);
    }
    let body = bytes.get(KIND_PREFIX_BYTES..)?;
    let schema_length = u32::from_le_bytes(body.get(..4)?.try_into().ok()?) as usize;
    let inner_start = 4_usize.checked_add(schema_length)?.checked_add(4)?;
    let inner_head = body.get(inner_start..inner_start.checked_add(KIND_PREFIX_BYTES)?)?;

    peek_kind(inner_head).ok().map(|inner| inner.key)
}

/// Decodes the root struct or enum name embedded in an [`Envelope`]'s schema bytes, when `bytes` is a valid envelope.
#[must_use]
pub fn peek_envelope_schema_type(bytes: &[u8]) -> Option<Str> {
    let parts = split_envelope(bytes).ok()?;
    let mut budget = Budget::new(ENVELOPE_SCHEMA_PEEK_BUDGET_BYTES);
    let nodes = from_bytes::<SchemaNodes>(parts.schema, &mut budget).ok()?;
    match nodes.root() {
        SchemaNode::Struct { name, .. } | SchemaNode::Enum { name, .. } if !name.is_empty() => Some(name.clone()),
        _ => None,
    }
}

/// Resolves the [`BinaryKindBadge`] for `bytes` against deployed stage inputs, known registered [`KindName`]s, and any
/// embedded [`Envelope`] schema root type name.
#[must_use]
pub fn resolve_binary_kind_badge(bytes: &[u8], stages: &[StageManifest], known_kinds: &[KindName]) -> BinaryKindBadge {
    let Some(kind_key) = peek_blob_kind_key(bytes) else {
        return BinaryKindBadge::None;
    };
    for stage in stages {
        if let StageInputKind::BlobKind(name) = &stage.input {
            if KindKey::name(name) == kind_key {
                return BinaryKindBadge::Named(name.clone());
            }
        }
    }
    for name in known_kinds {
        if KindKey::name(name) == kind_key {
            return BinaryKindBadge::Named(name.clone());
        }
    }
    if let Some(schema_type) = peek_envelope_schema_type(bytes) {
        return BinaryKindBadge::SchemaType(schema_type);
    }
    BinaryKindBadge::None
}

/// Typed center-pane identifier so warm viewer slots stay split-pane ready without protocol changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.pane_id")]
pub struct PaneId(pub u32);

impl PaneId {
    /// The default primary center pane.
    pub const PRIMARY: Self = Self(0);

    /// Returns the numeric pane index.
    #[must_use]
    pub const fn index(self) -> u32 {
        self.0
    }
}

/// Unique host-allocated identifier for one open actor-backed tab (either a file-backed viewer tab or a standalone
/// Stage tab; Bloomery ADR-0003).
///
/// Every open tab owns its own `Screens` actor instance under [`Self::pin_name`], never sharing or sharding state
/// across multiple open tabs of the same stage kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.stage_tab_id")]
pub struct StageTabId(pub u64);

impl StageTabId {
    /// First allocated tab ID.
    pub const FIRST: Self = Self(1);

    /// Returns the next monotonic tab ID.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// Derives the deterministic, collision-free `Screens` [`PinName`] for this tab's actor instance.
    #[must_use]
    pub fn pin_name(self) -> PinName {
        let raw = format!("stage-tab-{}", self.0);
        if let Some(key) = KeyName::parse(&raw) {
            return PinName::of(key);
        }
        PinName::new("stage-tab")
    }
}

/// Deterministic identity of one warm `Screens` viewer actor slot (`(pane, actor_kind)`).
///
/// Switching between two open files of the same viewer type in the same pane reuses the warm actor via [`OpenTarget`]
/// instead of tearing down and recreating GPU pipelines.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.slot_key")]
pub struct ViewerSlotKey {
    pub pane: PaneId,
    pub kind: KindName,
}

impl ViewerSlotKey {
    /// Constructs a warm viewer slot key for `pane` and viewer actor `kind`.
    #[must_use]
    pub const fn new(pane: PaneId, kind: KindName) -> Self {
        Self { pane, kind }
    }

    /// Derives the deterministic, valid `Screens` [`PinName`] (always 1..=64 bytes conforming to [`KeyName`]) for
    /// this warm viewer slot.
    #[must_use]
    pub fn pin_name(&self) -> PinName {
        let prefix = format!("viewer-{}-", self.pane.0);
        let full = format!("{prefix}{}", self.kind.as_str());
        if let Some(key) = KeyName::parse(&full) {
            return PinName::of(key);
        }

        // Long `KindName` values (> 64 bytes with prefix) are truncated deterministically with an 8-byte hex suffix
        // derived from `KindKey::name(&self.kind)` so distinct kinds never collide on the board.
        let hash_bytes = KindKey::name(&self.kind).plain_bytes();
        let suffix = format!(
            "-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            hash_bytes[0],
            hash_bytes[1],
            hash_bytes[2],
            hash_bytes[3],
            hash_bytes[4],
            hash_bytes[5],
            hash_bytes[6],
            hash_bytes[7],
        );
        let available_kind_bytes = MAX_KEY_NAME_BYTES.saturating_sub(prefix.len() + suffix.len());
        let kind_str = self.kind.as_str();
        let clipped_len = available_kind_bytes.min(kind_str.len());
        let clipped = &kind_str[..clipped_len];
        let compact = format!("{prefix}{clipped}{suffix}");
        if let Some(key) = KeyName::parse(&compact) {
            return PinName::of(key);
        }

        PinName::new("viewer-slot")
    }
}

/// Built-in viewers rendered directly inside `Desk` at zero actor-spawn cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.builtin")]
pub enum BuiltinViewer {
    Text,
    Hex,
}

impl BuiltinViewer {
    /// Human-readable label shown in the viewer picker and Settings table.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Hex => "Hex",
        }
    }
}

/// Either an instant built-in `Desk` view or a pinned `wasm32` viewer `Screen` actor.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.kind")]
pub enum ViewerKind {
    Builtin(BuiltinViewer),
    Actor(KindName),
}

impl ViewerKind {
    /// Returns the viewer actor [`KindName`] when this is [`ViewerKind::Actor`].
    #[must_use]
    pub fn actor_kind(&self) -> Option<&KindName> {
        match self {
            Self::Builtin(_) => None,
            Self::Actor(kind) => Some(kind),
        }
    }

    /// Returns whether this viewer renders natively inside `Desk` without pinning a `Screens` actor.
    #[must_use]
    pub const fn is_builtin(&self) -> bool {
        matches!(self, Self::Builtin(_))
    }
}

/// What kind of file or bundle directory a viewer can render.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.matcher")]
pub enum ViewerMatcher {
    /// Any ADR-0063 framed or `Envelope`-wrapped typed blob whose header [`KindKey`] matches.
    Kind(KindKey),
    /// Fallback match on normalized lowercase file extension without leading dot.
    Extension(FileExtension),
    /// Universal fallback match for any self-describing ADR-0063 [`Envelope`](aethereal_data::Envelope) file.
    AnyEnvelope,
}

impl ViewerMatcher {
    /// Specificity tier used when multiple matchers describe one target (`Kind` < `AnyEnvelope` < `Extension`).
    #[must_use]
    pub const fn specificity_rank(&self) -> u8 {
        match self {
            Self::Kind(_) => 0,
            Self::AnyEnvelope => 1,
            Self::Extension(_) => 2,
        }
    }
}

/// Where a registered viewer came from: Studio-wide or scoped to one project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.origin")]
pub enum ViewerOrigin {
    Studio,
    Project(ProjectId),
}

/// Metadata declaring one registered actor viewer.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.spec")]
pub struct ViewerSpec {
    pub actor_kind: KindName,
    pub label: Str,
    pub matchers: Vec<ViewerMatcher>,
    pub supports_probe_pin: bool,
    pub supports_playback: bool,
    pub origin: ViewerOrigin,
}

/// Whether the opened target is one file or a bundle directory of its mount.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.target_kind")]
pub enum ViewerTargetKind {
    /// One file, read with a [`ReadFile`](aethereal_files::ReadFile).
    File,
    /// A directory, whose files are listed with a [`ListEntries`](aethereal_files::ListEntries).
    Directory,
}

/// Why host `ViewerBridge` is asking a pinned viewer actor to read its target.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.open_reason")]
pub enum OpenReason {
    /// Opening a file or bundle for the first time in this viewer tab (or switching targets).
    #[default]
    Initial,
    /// Reloading the already-open file or bundle in place after a branch commit changed its watched content.
    BranchUpdated,
}

/// Sent by host `ViewerBridge` when opening a file/bundle, and again each time its watched content changes on its
/// branch, so the viewer reads the target anew. It names where the target is and carries none of its contents, so a
/// viewer reads any mount [`Files`](aethereal_files::Files) serves.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer.open_target")]
pub struct OpenTarget {
    /// The mount the target is in.
    pub mount: Mount,
    /// Where it is in the mount.
    pub path: FilePath,
    pub kind: ViewerTargetKind,
    /// Whether this is an initial open or an in-place live reload after a branch commit.
    pub reason: OpenReason,
    /// Optional studio-local saved state blob (`ADR-0042` handle) for `(project, path, viewer_kind)`.
    pub saved_state: Option<Bytes>,
}

/// Suspends or resumes rendering in a pinned viewer actor when switching tabs or projects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.set_active")]
pub struct SetViewerActive {
    pub active: bool,
}

/// Updates the viewer actor's logical center-pane bounding rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.viewer.set_rect")]
pub struct SetViewerRect {
    pub rect: Option<StageRect>,
}

/// Optional semantic inspection request sent when the user drops `:pin_N:` over an active viewer viewport.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.viewer.probe_pin")]
pub struct ProbePin {
    /// Logical coordinates relative to the viewer's `Viewport` origin.
    pub point: Vec2,
}

/// Structured semantic context returned by a viewer for a dropped `:pin_N:`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.pin_context")]
pub struct PinContext {
    /// Short human-readable summary shown in the pin tooltip (for example `"head · Glass (10) · wren.head"`).
    pub summary: Str,
    /// Key-value semantic facts forwarded to the agent alongside pin coordinates.
    pub fields: Vec<(Str, Str)>,
}

impl PinContext {
    /// Returns a bounded, whitespace-trimmed copy safe for tooltip rendering and prompt serialization.
    #[must_use]
    pub fn sanitized(&self) -> Self {
        let summary = clamp_utf8(self.summary.as_str(), MAX_PIN_CONTEXT_SUMMARY_BYTES);
        let fields = self
            .fields
            .iter()
            .take(MAX_PIN_CONTEXT_FIELDS)
            .filter_map(|(k, v)| {
                let key = clamp_utf8(k.as_str(), MAX_PIN_CONTEXT_KEY_BYTES);
                let val = clamp_utf8(v.as_str(), MAX_PIN_CONTEXT_VALUE_BYTES);
                (!key.is_empty() && !val.is_empty()).then_some((key, val))
            })
            .collect();
        Self { summary, fields }
    }
}

/// Answer to [`ProbePin`]: `None` when the dropped point hits empty background or the viewer declines semantic data.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.probe_pin_reply")]
pub struct ProbePinReply {
    pub context: Option<PinContext>,
}

impl ProbePinReply {
    /// Empty reply representing empty background, unsupported viewer, or deadline fallback.
    #[must_use]
    pub const fn empty() -> Self {
        Self { context: None }
    }

    /// Returns a bounded copy suitable for forwarding from host `ViewerBridge` back into `Desk`.
    #[must_use]
    pub fn sanitized(&self) -> Self {
        let context = self
            .context
            .as_ref()
            .map(PinContext::sanitized)
            .filter(|ctx| !ctx.summary.is_empty() || !ctx.fields.is_empty());
        Self { context }
    }
}

/// Protocol spoken by every pinned file viewer actor (`OpenTarget`, `SetViewerActive`, `SetViewerRect`, `ProbePin`).
#[protocol(
    OpenTarget,
    SetViewerActive,
    SetViewerRect,
    ProbePin(answers = ProbePinReply),
)]
pub struct ViewerActor;

/// Sent by a pinned viewer actor on startup so [`StageBus`](crate::StageBus) and host `ViewerBridge` can deliver
/// [`ViewerActor`] messages to it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.subscribe_viewer")]
pub struct SubscribeViewer {
    /// The `Screens` [`PinName`] passed to the viewer in `PinConfig::name`.
    pub pin_name: PinName,
}

/// Emitted by a viewer actor (debounced, capped at [`MAX_VIEWER_STATE_BYTES`]) to persist transient studio-local view
/// settings (orbit camera, mood, overlay toggles) outside Git trees and outside the append-only `Journal`.
#[derive(Debug, Clone, Bound)]
#[kind(name = "bloomery.viewer.save_state")]
pub struct SaveViewerState {
    /// The [`OpenTarget::path`] the state is of.
    pub path: FilePath,
    /// Studio-local viewer state payload (`ADR-0042` handle, capped at [`MAX_VIEWER_STATE_BYTES`]).
    pub state: Bytes,
}

/// Dynamically registers viewer specifications from an active guest or viewer pack on [`StageBus`](crate::StageBus).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.offer_viewers")]
pub struct OfferViewers {
    pub specs: Vec<ViewerSpec>,
}

/// Answer to [`OfferViewers`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.viewers_offered")]
pub enum ViewersOffered {
    Accepted { count: u32 },
    Refused(Str),
}

/// Narrow protocol covering the viewer-guest-facing messages on [`StageBus`](crate::StageBus).
///
/// Viewer screen guests declare `#[actor(..., depends(StageBus as ViewerGuest))]` and address [`StageBus`](crate::StageBus)
/// through `path_as::<StageBus, ViewerGuest>(())`, keeping existing pre-compiled `StageGuest` modules ABI-free
/// of viewer protocol additions.
#[protocol(
    SubscribeViewer,
    SaveViewerState,
    OfferViewers(answers = ViewersOffered),
)]
pub struct ViewerGuest;

/// Whether a default viewer association applies to one project or across all of Bloomery Studio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.viewer.default_scope")]
pub enum ViewerDefaultScope {
    Project(ProjectId),
    Studio,
}

/// One configured matcher-to-viewer default entry exposed to `Desk` Settings (`SettingsTab::FileViewers`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.default_entry")]
pub struct ViewerDefaultEntry {
    pub scope: ViewerDefaultScope,
    pub matcher: ViewerMatcher,
    pub viewer: ViewerKind,
}

/// One candidate viewer available in the viewer picker for a given open file.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.candidate")]
pub struct ViewerCandidate {
    pub kind: ViewerKind,
    pub label: Str,
    pub supports_probe_pin: bool,
}

/// Resolution result for one open file target inside a pane.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.resolved_target")]
pub struct ResolvedFileViewer {
    pub pane: PaneId,
    pub stage: StageId,
    pub head: HeadRef,
    pub path: TreePath,
    pub detected_matchers: Vec<ViewerMatcher>,
    pub selected: ViewerKind,
    pub candidates: Vec<ViewerCandidate>,
    pub fault_notice: Option<Str>,
}

/// Currently active `Screens` viewer actor slot driving the center viewport (when [`ViewerKind::Actor`] is selected).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.active_slot")]
pub struct ViewerActiveSlot {
    pub tab_id: StageTabId,
    pub slot: ViewerSlotKey,
    pub pin_name: PinName,
    pub stage: StageId,
    pub path: TreePath,
    pub supports_probe_pin: bool,
}

/// Classification of an open deployed Stage tab on `Screens` (Bloomery ADR-0003, ADR-0006).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.stage_tab_kind")]
pub enum StageTabKind {
    /// Standalone stage (`type Input = ()`, e.g. `Pong`, `Particle Sandbox`).
    #[default]
    Standalone,
    /// Deployed typed `PatchStage` (`type Input = Patch`) reviewing `patch_id`.
    Patch(u64),
    /// Deployed typed `InboxStage` (`type Input = HumanInbox`) displaying `Human`'s mailbox.
    Inbox,
}

/// One open deployed Stage tab (`Pong`, `Particle Sandbox`, `Patch`, `Inbox`, etc.) backed by its own `Screens`
/// actor instance (Bloomery ADR-0003, ADR-0006).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.open_stage_tab")]
pub struct OpenStageTab {
    pub tab_id: StageTabId,
    pub pane: PaneId,
    /// Owning project that created this stage tab (stays strictly inside this project until explicitly moved).
    pub project: StageId,
    pub tab_kind: StageTabKind,
    pub actor_kind: KindName,
    pub pin_name: PinName,
    /// Static manifest label or live title reported by the running stage via [`PublishStageState`].
    pub title: Str,
    /// Live status summary reported via [`PublishStageState`].
    pub summary: Str,
    /// Custom actions reported via [`PublishStageState`].
    pub actions: Vec<StageAction>,
    pub paused: bool,
    pub tick: u64,
    pub active: bool,
    /// Whether this stage declares handling [`StagePlayback`] in `aethereal.declared` (Bloomery ADR-0003 §2.2).
    pub supports_playback: bool,
    pub fault_notice: Option<Str>,
}

/// Read-only viewer registry, defaults, open standalone stage tabs, and active-slot projection pushed from host
/// `ViewerBridge` through [`StageBus`](crate::StageBus) into [`StageHubSnapshot`](crate::StageHubSnapshot).
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.stage_snapshot")]
pub struct StageViewerSnapshot {
    pub revision: u64,
    /// Deployed stages decoded from `StageSet` (`ACTIVE_STAGES`) `bloomery.stages` custom sections (ADR-0009).
    pub stages: Vec<StageManifest>,
    /// Open standalone Stage tabs, each backed by its own `Screens` actor instance (ADR-0009).
    pub open_stages: Vec<OpenStageTab>,
    /// Active foreground standalone Stage tab in the primary pane, if any.
    pub active_stage_tab: Option<StageTabId>,
    pub registered: Vec<ViewerSpec>,
    /// Human-readable [`KindName`] catalog synced from host `ViewerBridge` so Desk displays kind badges and matcher
    /// labels without coupling to domain crates.
    pub known_kinds: Vec<KindName>,
    pub defaults: Vec<ViewerDefaultEntry>,
    pub active_slot: Option<ViewerActiveSlot>,
    pub active_target: Option<ResolvedFileViewer>,
}

impl StageViewerSnapshot {
    /// Returns the `Screens` [`PinName`] of the currently visible actor (either the active standalone stage tab or
    /// the active file viewer slot), if any.
    #[must_use]
    pub fn active_pin(&self) -> Option<&PinName> {
        if let Some(tab_id) = self.active_stage_tab {
            if let Some(tab) = self.open_stages.iter().find(|item| item.tab_id == tab_id) {
                return Some(&tab.pin_name);
            }
        }
        self.active_slot.as_ref().map(|slot| &slot.pin_name)
    }

    /// Returns the currently active standalone Stage tab, if any.
    #[must_use]
    pub fn active_stage(&self) -> Option<&OpenStageTab> {
        let tab_id = self.active_stage_tab?;
        self.open_stages.iter().find(|item| item.tab_id == tab_id)
    }

    /// Returns all deployed standalone stages (`type Input = ()`) ready to launch from Desk's Stages menu.
    pub fn standalone_stages(&self) -> impl Iterator<Item = &StageManifest> {
        self.stages.iter().filter(|stage| stage.is_standalone())
    }
}

/// User and Desk viewer commands forwarded from [`StageBus`](crate::StageBus) to host `ViewerBridge`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.stage_action")]
pub enum StageViewerAction {
    /// Resolves and opens `(stage, head, path)` in `pane` using the 4-tier OS-style default cascade.
    OpenFile { pane: PaneId, stage: StageId, head: HeadRef, path: TreePath },
    /// Explicitly switches the active file in `pane` to `viewer` (updating per-file choice).
    SelectViewer { pane: PaneId, stage: StageId, path: TreePath, viewer: ViewerKind },
    /// Sets a per-project or Studio global default association for `matcher`.
    SetDefault { scope: ViewerDefaultScope, matcher: ViewerMatcher, viewer: ViewerKind },
    /// Clears a previously configured per-project or Studio global default association for `matcher`.
    ClearDefault { scope: ViewerDefaultScope, matcher: ViewerMatcher },
    /// Closes one open file tab in `pane` (closing any warm actor viewer when no open tab still references it).
    CloseFile { pane: PaneId, stage: StageId, path: TreePath },
    /// Suspends the active file viewer in `pane` (for example when switching back to the `Stage` tab) while keeping the
    /// file tab open.
    DeactivatePane { pane: PaneId },
    /// Launches a fresh independent instance of deployed standalone stage `actor_kind` in its own closable tab scoped to `project`.
    OpenStage { pane: PaneId, project: StageId, actor_kind: KindName },
    /// Opens or focuses the deployed typed `PatchStage` (`Input = Patch`) for `patch_id` in `pane` scoped to `project`.
    OpenPatchStage { pane: PaneId, project: StageId, patch_id: u64 },
    /// Opens or focuses the deployed typed `InboxStage` (`Input = HumanInbox`) in `pane` scoped to `project`.
    OpenInboxStage { pane: PaneId, project: StageId },
    /// Moves an open stage tab explicitly to another owning `project`.
    MoveStageTab { tab_id: StageTabId, project: StageId },
    /// Closes every open stage tab owned by `project` (used when deleting a project).
    CloseProjectStageTabs { pane: PaneId, project: StageId },
    /// Focuses an open standalone stage tab in `pane`, suspending any previously active tab with `SetActive(false)`.
    SelectStageTab { pane: PaneId, tab_id: StageTabId },
    /// Closes an open standalone stage tab in `pane`, unpinning its actor instance immediately.
    CloseStageTab { pane: PaneId, tab_id: StageTabId },
    /// Forwards a universal [`StageControl`] command (`TriggerAction`) to one standalone stage tab.
    ControlStageTab { pane: PaneId, tab_id: StageTabId, control: StageControl },
    /// Forwards an opt-in [`StagePlayback`] command (`SetPaused`, `StepFrames`) to one playback-capable stage tab.
    PlaybackStageTab { pane: PaneId, tab_id: StageTabId, playback: StagePlayback },
    /// Registers or refreshes viewer specs from a manifest or bundle (host/test action).
    RegisterSpecs { specs: Vec<ViewerSpec> },
}

/// Sent by host `ViewerBridge` on startup to receive [`StageViewerEvent`] deliveries from [`StageBus`](crate::StageBus).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.subscribe_bridge")]
pub struct SubscribeViewerBridge;

/// Events delivered from [`StageBus`](crate::StageBus) to the host `ViewerBridge` actor.
#[derive(Bound)]
#[kind(name = "bloomery.viewer.bridge_event")]
pub enum StageViewerEvent {
    /// A `Desk` or host command targeting the viewer subsystem.
    Action(StageViewerAction),
    /// A newly pinned viewer actor connected via [`SubscribeViewer`], carrying its live [`ProtocolRef<ViewerActor>`].
    Attached { pin_name: PinName, actor: ProtocolRef<ViewerActor>, path: ActorPath },
    /// A previously attached viewer actor ended.
    Detached { path: ActorPath },
    /// An unbound standalone [`StageActor`] subscribed to [`StageBus`](crate::StageBus) via `SubscribeStage`.
    StageAttached {
        actor: ProtocolRef<StageActor>,
        playback: Option<ProtocolRef<PlaybackStage>>,
        patch_stage: Option<ProtocolRef<PatchStageActor>>,
        inbox_stage: Option<ProtocolRef<InboxStageActor>>,
        path: ActorPath,
    },
    /// An unbound standalone [`StageActor`] reported updated live state via [`PublishStageState`].
    StageStateReported { path: ActorPath, report: PublishStageState },
    /// A previously attached standalone [`StageActor`] ended.
    StageDetached { path: ActorPath },
    /// A viewer actor emitted [`SaveViewerState`], stamped with its authoritative [`ActorPath`].
    SaveState { actor_path: ActorPath, state: SaveViewerState },
    /// A guest dynamically offered [`ViewerSpec`] definitions via [`OfferViewers`].
    Offered { actor_path: ActorPath, specs: Vec<ViewerSpec> },
    /// Desk updated the center viewport rectangle.
    ViewportChanged(Option<StageRect>),
    /// The active project/stage changed in `StageBus`.
    ActiveStageChanged(StageId),
    /// Desk requested semantic pin inspection over the active viewer viewport in `pane`.
    ProbePin { request_id: u64, pane: PaneId, point: Vec2 },
    /// Authoritative [`LoadPatch`] hydration payload for `patch_id` pushed from [`StageBus`](crate::StageBus).
    HydratePatch { patch_id: u64, payload: Box<LoadPatch> },
    /// Authoritative [`LoadInbox`] hydration payload pushed from [`StageBus`](crate::StageBus).
    HydrateInbox { payload: LoadInbox },
    /// Desk toggled Sumi Dark (`true`) vs Washi Light (`false`).
    ThemeChanged(bool),
}

/// Request sent by `Desk` to [`StageBus`](crate::StageBus) when `:pin_N:` is dropped over an active viewer viewport.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "bloomery.viewer.probe_active_pin")]
pub struct ProbeActiveViewerPin {
    pub pane: PaneId,
    /// Logical coordinates relative to the viewer's viewport origin.
    pub point: Vec2,
}

/// Answer sent by host `ViewerBridge` back to [`StageBus`](crate::StageBus) to resolve a held [`ProbeActiveViewerPin`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.probe_result")]
pub struct StageViewerProbeResult {
    pub request_id: u64,
    pub reply: ProbePinReply,
}

/// Authoritative viewer state snapshot pushed from host `ViewerBridge` into [`StageBus`](crate::StageBus).
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.stage_sync")]
pub struct StageViewerSync {
    pub snapshot: StageViewerSnapshot,
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_bloomery_journal::{HeadRef, ProjectId};
    use aethereal_bloomery_tree::TreePath;
    use aethereal_data::{Budget, from_bytes, to_bytes};

    #[test]
    fn file_extension_parse_normalizes_and_rejects_invalid_inputs() {
        // Catches uppercase, leading-dot, empty, over-long, or punctuation-bearing file extensions leaking into
        // `ViewerMatcher::Extension`.
        assert_eq!(FileExtension::parse("SCULPT").as_ref().map(FileExtension::as_str), Some("sculpt"));
        assert_eq!(FileExtension::parse(".Wgsl").as_ref().map(FileExtension::as_str), Some("wgsl"));
        assert_eq!(FileExtension::parse("mp3").as_ref().map(FileExtension::as_str), Some("mp3"));

        assert_eq!(FileExtension::parse(""), None);
        assert_eq!(FileExtension::parse("."), None);
        assert_eq!(FileExtension::parse("..rs"), None);
        assert_eq!(FileExtension::parse("tar.gz"), None);
        assert_eq!(FileExtension::parse("rs/txt"), None);
        assert_eq!(FileExtension::parse(&"a".repeat(MAX_FILE_EXTENSION_BYTES + 1)), None);

        let nested = TreePath::parse("assets/wren/head.SCULPT").expect("valid path");
        assert_eq!(FileExtension::from_path(&nested).as_ref().map(FileExtension::as_str), Some("sculpt"));

        let dotfile = TreePath::parse(".gitignore").expect("valid dotfile path");
        assert_eq!(FileExtension::from_path(&dotfile), None);

        let no_ext = TreePath::parse("assets/wren/README").expect("valid extensionless path");
        assert_eq!(FileExtension::from_path(&no_ext), None);
    }

    #[test]
    fn resolve_binary_kind_badge_identifies_stage_known_and_envelope_schema_kinds() {
        // Catches binary kind badge resolution missing deployed stage inputs, known KindName catalogs, or embedded
        // Envelope schema names, or misidentifying plain UTF-8 text as a binary kind.
        use aethereal_data::{to_envelope_bytes, to_framed_bytes};

        #[derive(Debug, Plain)]
        #[kind(name = "bloomery.test.stage_kind")]
        struct StageInputBlob {
            id: u32,
        }

        #[derive(Debug, Plain)]
        #[kind(name = "bloomery.test.unknown_envelope")]
        struct UnregisteredEnvelopeBlob {
            value: u32,
        }

        let stages = vec![StageManifest {
            actor_kind: KindName::new("bloomery.test.viewer"),
            label: Str::from_static("Test Viewer"),
            input: StageInputKind::BlobKind(StageInputBlob::NAME),
            supports_probe_pin: false,
            supports_playback: false,
        }];
        let known = vec![KindName::new("ichor.asset.character_manifest")];

        let framed = to_framed_bytes(&StageInputBlob { id: 7 }).expect("frame");
        assert_eq!(resolve_binary_kind_badge(&framed, &stages, &known), BinaryKindBadge::Named(StageInputBlob::NAME),);

        let envelope = to_envelope_bytes(&UnregisteredEnvelopeBlob { value: 9 }).expect("envelope");
        assert_eq!(
            resolve_binary_kind_badge(&envelope, &stages, &known),
            BinaryKindBadge::SchemaType(Str::from_static("UnregisteredEnvelopeBlob")),
        );

        assert_eq!(
            resolve_binary_kind_badge(
                b"plain utf8 text file contents
",
                &stages,
                &known
            ),
            BinaryKindBadge::None
        );
    }

    #[test]
    fn viewer_slot_key_pin_name_is_deterministic_valid_and_bounded() {
        // Catches invalid `KeyName` characters, >64-byte pin names, or collisions between panes/long kind names.
        let primary = ViewerSlotKey::new(PaneId::PRIMARY, KindName::new("ichor.viewer.character"));
        assert_eq!(primary.pin_name().key().as_str(), "viewer-0-ichor.viewer.character");

        let split = ViewerSlotKey::new(PaneId(1), KindName::new("ichor.viewer.character"));
        assert_eq!(split.pin_name().key().as_str(), "viewer-1-ichor.viewer.character");
        assert_ne!(primary.pin_name(), split.pin_name());

        let long_a = ViewerSlotKey::new(
            PaneId::PRIMARY,
            KindName::parse("org.example.very.long.namespace.for.custom.bloomery.viewer.alpha").expect("valid kind"),
        );
        let long_b = ViewerSlotKey::new(
            PaneId::PRIMARY,
            KindName::parse("org.example.very.long.namespace.for.custom.bloomery.viewer.beta").expect("valid kind"),
        );
        assert!(long_a.pin_name().key().as_str().len() <= MAX_KEY_NAME_BYTES);
        assert!(long_b.pin_name().key().as_str().len() <= MAX_KEY_NAME_BYTES);
        assert_ne!(long_a.pin_name(), long_b.pin_name());
    }

    #[test]
    fn viewer_protocol_types_round_trip_through_plain_codec() {
        // Catches missing `Plain` wire coverage or schema drift on ADR-0007 viewer protocol structs and enums.
        let action = StageViewerAction::OpenFile {
            pane: PaneId::PRIMARY,
            stage: StageId::Project(ProjectId::new(2)),
            head: HeadRef::Project(ProjectId::new(2)),
            path: TreePath::parse("characters/wren/head.sculpt").expect("valid path"),
        };
        let encoded_action = to_bytes(&action).expect("encode StageViewerAction");
        let decoded_action: StageViewerAction =
            from_bytes(&encoded_action, &mut Budget::new(4096)).expect("decode StageViewerAction");
        assert_eq!(decoded_action, action);

        let reply = ProbePinReply {
            context: Some(PinContext {
                summary: Str::from_static("head · Glass (10) · wren.head"),
                fields: vec![
                    (Str::from_static("bone"), Str::from_static("head")),
                    (Str::from_static("material"), Str::from_static("Glass (10)")),
                ],
            }),
        };
        let encoded_reply = to_bytes(&reply).expect("encode ProbePinReply");
        let decoded_reply: ProbePinReply =
            from_bytes(&encoded_reply, &mut Budget::new(4096)).expect("decode ProbePinReply");
        assert_eq!(decoded_reply, reply);
    }

    #[test]
    fn stage_tab_id_pin_name_is_deterministic_unique_and_valid() {
        let a = StageTabId::FIRST;
        let b = a.next();
        assert_eq!(a.pin_name().key().as_str(), "stage-tab-1");
        assert_eq!(b.pin_name().key().as_str(), "stage-tab-2");
        assert_ne!(a.pin_name(), b.pin_name());
    }
}

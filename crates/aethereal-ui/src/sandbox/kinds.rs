//! Plain requests, replies, protocols, and tool specs for [`UiSandbox`](super::UiSandbox).

use crate::{InspectScreen, PinName, Resize, SandboxAction, SandboxInput, SandboxInputApplied, ScreenInspected, Unpin};
use aethereal_actor::{Bytes, protocol};
use aethereal_data::{ActorPath, Bound, KindName, Plain, Str};
use aethereal_render::Crop;
use aethereal_tools::{Done, ToolImage, ToolSpec};

/// Default offscreen sandbox viewport width in pixels when omitted.
pub const DEFAULT_SANDBOX_WIDTH: u32 = 1280;

/// Default offscreen sandbox viewport height in pixels when omitted.
pub const DEFAULT_SANDBOX_HEIGHT: u32 = 720;

/// Default UI scale factor for an offscreen sandbox when omitted.
pub const DEFAULT_SANDBOX_SCALE: f32 = 1.0;

/// Maximum pixel dimension on either axis for an offscreen sandbox texture.
pub const MAX_SANDBOX_DIMENSION: u32 = 4096;

/// Protocol every screen hosted inside [`UiSandbox`](super::UiSandbox) speaks: standard [`Pinned`](crate::Pinned)
/// lifecycle plus [`InspectScreen`] and [`SandboxInput`], which `#[actor(with(aethereal_ui::screen))]` provides
/// automatically.
#[protocol(
    Resize,
    Unpin,
    InspectScreen(answers = ScreenInspected),
    SandboxInput(answers = SandboxInputApplied),
)]
pub struct SandboxScreen;

/// Protocol [`UiSandbox`](super::UiSandbox) speaks to its tools worker and in-engine callers.
#[protocol(
    OpenUiSandbox(answers = UiSandboxReply),
    InspectUiSandbox(answers = UiSandboxInspectReply),
    DriveUiSandbox(answers = UiSandboxDriveReply),
    CaptureUiSandbox(answers = UiSandboxCaptureReply),
    CloseUiSandbox(answers = UiSandboxReply),
    ListUiSandboxes(answers = UiSandboxList),
)]
pub struct UiSandboxControl;

/// Opens an isolated offscreen UI sandbox running `kind` from `Library`'s current head on a dedicated GPU texture.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.open_ui_sandbox")]
pub struct OpenUiSandbox {
    /// Actor kind name to spawn from `Library`'s current head (e.g. `aether.guest.notes`).
    #[flag(position)]
    pub kind: KindName,
    /// Offscreen texture width in pixels (defaults to 1280; range 1..=4096).
    #[flag(short = 'w')]
    pub width: Option<u32>,
    /// Offscreen texture height in pixels (defaults to 720; range 1..=4096).
    #[flag(short = 'h')]
    pub height: Option<u32>,
    /// UI scale multiplier (defaults to 1.0).
    #[flag(short = 's')]
    pub scale: Option<f32>,
    /// Optional pin name passed in `PinConfig` (defaults to `sandbox-<id>`).
    #[flag(short = 'n')]
    pub name: Option<PinName>,
}

/// Opens an isolated offscreen UI sandbox from an unpromoted `.wasm` module blob without moving any live `Library`
/// head.
#[derive(Debug, Bound)]
#[kind(name = "aether.ui.open_ui_sandbox_blob")]
pub struct OpenUiSandboxBlob {
    pub kind: KindName,
    pub module: Bytes,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub scale: Option<f32>,
    pub name: Option<PinName>,
}

/// Inspects a live offscreen sandbox's laid-out widget tree and deterministic UX/layout audit findings.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.inspect_ui_sandbox")]
pub struct InspectUiSandbox {
    /// Identifier returned by `open_ui_sandbox`.
    #[flag(position)]
    pub sandbox_id: u64,
    /// Optional canonical `KeyPath` string (as returned by X-ray or a prior inspection) to scope the report.
    #[flag(short = 'f')]
    pub focus_path: Option<Str>,
    /// Whether to include non-interactive nodes in the snapshot (defaults to `true`).
    pub include_non_interactive: Option<bool>,
}

/// Sends a synthetic pointer, wheel, or keyboard action to an offscreen sandbox without touching any OS window.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.drive_ui_sandbox")]
pub struct DriveUiSandbox {
    /// Identifier returned by `open_ui_sandbox`.
    pub sandbox_id: u64,
    /// Synthetic interaction to dispatch onto the sandboxed screen.
    pub action: SandboxAction,
}

/// Captures an offscreen sandbox's rendered GPU texture as a PNG image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.capture_ui_sandbox")]
pub struct CaptureUiSandbox {
    /// Identifier returned by `open_ui_sandbox`.
    pub sandbox_id: u64,
    /// Optional crop region in frame pixels; captures the whole texture when omitted.
    pub crop: Option<Crop>,
    /// Maximum pixel length of the PNG's longer side; left at texture size when omitted.
    pub longest: Option<u32>,
}

/// Closes an offscreen sandbox, unpinning its screen and releasing its offscreen GPU frame and texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.close_ui_sandbox")]
pub struct CloseUiSandbox {
    /// Identifier returned by `open_ui_sandbox`.
    #[flag(position)]
    pub sandbox_id: u64,
}

/// Lists all currently open offscreen UI sandboxes and the configured VRAM slot limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.list_ui_sandboxes")]
pub struct ListUiSandboxes;

/// Metadata describing one live offscreen UI sandbox.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.sandbox_info")]
pub struct SandboxInfo {
    pub sandbox_id: u64,
    pub name: PinName,
    pub kind: KindName,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub locked_blob: bool,
    pub actor: ActorPath,
}

/// All currently open offscreen UI sandboxes.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.ui_sandbox_list")]
pub struct UiSandboxList {
    pub max_sandboxes: u32,
    pub sandboxes: Vec<SandboxInfo>,
}

/// Reply to [`OpenUiSandbox`], [`OpenUiSandboxBlob`], or [`CloseUiSandbox`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.ui_sandbox_reply")]
pub enum UiSandboxReply {
    Opened(SandboxInfo),
    Closed,
    Refused(Str),
}

/// Reply to [`InspectUiSandbox`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.ui_sandbox_inspect_reply")]
pub enum UiSandboxInspectReply {
    Inspected(ScreenInspected),
    Refused(Str),
}

/// Reply to [`DriveUiSandbox`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.ui_sandbox_drive_reply")]
pub enum UiSandboxDriveReply {
    Applied(SandboxInputApplied),
    Refused(Str),
}

/// Reply to [`CaptureUiSandbox`].
#[derive(Debug, Bound)]
#[kind(name = "aether.ui.ui_sandbox_capture_reply")]
pub enum UiSandboxCaptureReply {
    Image { png: Bytes, text: Str },
    Refused(Str),
}

impl ToolSpec for OpenUiSandbox {
    const NAME: &'static str = "open_ui_sandbox";
    const DOC: &'static str = "Opens an isolated offscreen UI sandbox running a published guest screen kind on its         own GPU texture without opening an OS window or touching live board screens. Returns the sandbox_id used by         inspect_ui_sandbox, sandbox_input, capture_ui_sandbox, and close_ui_sandbox.";
    type Input = Self;
    type Output = SandboxInfo;
}

impl ToolSpec for InspectUiSandbox {
    const NAME: &'static str = "inspect_ui_sandbox";
    const DOC: &'static str = "Returns the laid-out widget tree (bounds, clip visibility, text, interactivity) and         deterministic UX/layout audit findings (viewport overflow, clipped content, overlapping/zero-size/small hit         targets) for an offscreen UI sandbox. Pass focus_path to scope inspection to an X-ray widget subtree.";
    type Input = Self;
    type Output = ScreenInspected;
}

impl ToolSpec for DriveUiSandbox {
    const NAME: &'static str = "sandbox_input";
    const DOC: &'static str = "Dispatches a synthetic pointer, scroll wheel, or keyboard action directly into an         offscreen UI sandbox without touching any OS window. Returns hit target and focus metadata.";
    type Input = Self;
    type Output = SandboxInputApplied;
}

impl ToolSpec for CaptureUiSandbox {
    const NAME: &'static str = "capture_ui_sandbox";
    const DOC: &'static str = "Reads back the offscreen GPU texture of a UI sandbox and returns it as a PNG image,         optionally cropped to a pixel region and shrunk so its longer side is at most longest pixels.";
    type Input = Self;
    type Output = ToolImage;
}

impl ToolSpec for CloseUiSandbox {
    const NAME: &'static str = "close_ui_sandbox";
    const DOC: &'static str = "Closes an offscreen UI sandbox, unpinning its screen actor and releasing its offscreen         GPU frame and texture immediately.";
    type Input = Self;
    type Output = Done;
}

impl ToolSpec for ListUiSandboxes {
    const NAME: &'static str = "list_ui_sandboxes";
    const DOC: &'static str = "Lists all currently open offscreen UI sandboxes and the active sandbox cap.";
    type Input = Self;
    type Output = UiSandboxList;
}

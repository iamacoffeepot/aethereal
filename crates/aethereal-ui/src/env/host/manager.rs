//! The [`Environments`] root supervisor (Bloomery ADR-0002): manages isolated offscreen Branch Environments
//! (`EnvHost` children), enforces the concurrent VRAM slot budget (`max_envs`), stages unpromoted `.wasm` overlays
//! through `Library::StageBytes` without touching live heads, routes inspection, synthetic driving, resizing,
//! activity transitions, and PNG capture via `aethereal-render`'s [`PngEncoder`].

use super::worker::{
    ApplyEnvOverlay, EnvHost, EnvHostActivityReply, EnvHostConfig, EnvHostOverlayReply, EnvHostPinsReply,
    EnvHostPinsSynced, EnvHostResizeReply, EnvHostSetupReply, HostDriveEnv, HostInspectEnv, HostPinScreen,
    HostResizeEnv, HostSetActivity, HostUnpinScreen, SetupEnvHost, ShutdownEnvHost,
};
use super::{
    AgentDriveTelemetry, CaptureEnv, CloseEnv, DEFAULT_MAX_ENVS, DriveEnv, EnvActivity, EnvBranchId, EnvCaptureReply,
    EnvDriveReply, EnvId, EnvInfo, EnvInspectReply, EnvList, EnvOverlayReply, EnvPinSpec, EnvReply, InspectEnv,
    ListEnvs, MAX_ENV_DIMENSION_PIXELS, OpenEnv, PinEnvScreen, ResizeEnv, SeedMode, SetEnvActivity, StageEnvOverlay,
    UnpinEnvScreen,
};
use aethereal_actor::{ActorRef, Answered, Bytes, Ended, Fault, Held, Reply, Turn, actor, path};
use aethereal_data::{ActorId, Bound, KindName, Plain, Str, text};
use aethereal_library::{BytesStaged, Library, StageBytes};
use aethereal_render::frame::FrameId;
use aethereal_render::readback::{Pixels, ReadBack, Readable};
use aethereal_render::texture::TextureId;
use aethereal_render::{
    Crop, Encode, Encoded, PngEncoder, PngEncoderConfig, Renderer, capture_image, crop_or_whole, is_shown,
    longest_or_frame, unread,
};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use std::collections::{BTreeMap, BTreeSet};

/// Configuration for [`Environments`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.environments_config")]
pub struct EnvironmentsConfig {
    pub max_envs: u32,
}

impl Default for EnvironmentsConfig {
    fn default() -> Self {
        Self { max_envs: DEFAULT_MAX_ENVS }
    }
}

/// Context kept while waiting for an [`EnvHost`] to finish creating its frame and spawning initial pins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_setting_up")]
pub struct EnvSettingUp {
    branch_id: EnvBranchId,
}

/// Context kept while validating a candidate `.wasm` overlay through `Library::StageBytes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_staging_overlay")]
pub struct EnvStagingOverlay {
    call: u64,
}

/// Context kept while applying a validated overlay inside an [`EnvHost`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_applying_overlay")]
pub struct EnvApplyingOverlay {
    call: u64,
}

/// Context kept while forwarding pin or unpin mutations to an [`EnvHost`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_updating_pins")]
pub struct EnvUpdatingPins {
    call: u64,
}

/// Context kept while forwarding a resize request to an [`EnvHost`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_resizing")]
pub struct EnvResizing {
    call: u64,
}

/// Context kept while forwarding an activity transition to an [`EnvHost`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_updating_activity")]
pub struct EnvUpdatingActivity {
    call: u64,
}

/// Context kept while forwarding an inspection call to an [`EnvHost`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_inspecting")]
pub struct EnvInspecting {
    call: u64,
}

/// Context kept while forwarding synthetic input to an [`EnvHost`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_driving")]
pub struct EnvDriving {
    call: u64,
}

/// Context kept while reading back an Environment's offscreen texture from `Renderer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_capture_reading")]
pub struct EnvCaptureReading {
    call: u64,
}

/// Context kept while encoding an Environment capture via [`PngEncoder`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_capture_encoding")]
pub struct EnvCaptureEncoding {
    call: u64,
}

/// Validated metadata for opening one Branch Environment.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.env_open_meta")]
struct OpenMeta {
    branch_id: EnvBranchId,
    label: Str,
    branch: Str,
    seed: SeedMode,
    width_pixels: u32,
    height_pixels: u32,
    scale: f32,
}

/// State of an in-flight `EnvHost::SetupEnvHost` call.
#[derive(Bound)]
struct PendingOpen {
    held: Held<EnvReply>,
    meta: OpenMeta,
    host: ActorRef<EnvHost>,
    host_id: ActorId,
}

/// State of an in-flight `Library::StageBytes` overlay validation.
#[derive(Bound)]
struct PendingOverlayStage {
    held: Held<EnvOverlayReply>,
    branch_id: EnvBranchId,
    kind: KindName,
    wasm_bytes: Bytes,
}

/// State of an in-flight `EnvHost::ApplyEnvOverlay` hot-swap.
#[derive(Bound)]
struct PendingOverlayApply {
    held: Held<EnvOverlayReply>,
    branch_id: EnvBranchId,
}

/// State of an in-flight pin/unpin/resize/activity mutation on one [`EnvHost`].
#[derive(Bound)]
struct PendingMutation {
    held: Held<EnvReply>,
    branch_id: EnvBranchId,
}

/// State of an in-flight `EnvHost::HostDriveEnv` call.
#[derive(Bound)]
struct PendingDrive {
    held: Held<EnvDriveReply>,
    branch_id: EnvBranchId,
}

/// State of an in-flight GPU texture readback for [`CaptureEnv`].
#[derive(Bound)]
struct PendingCapture {
    held: Held<EnvCaptureReply>,
    crop: Crop,
    longest: u32,
}

/// State of an in-flight PNG encode for [`CaptureEnv`].
#[derive(Bound)]
struct PendingEncode {
    held: Held<EnvCaptureReply>,
    text: Str,
}

/// Live Branch Environment record tracked by [`Environments`].
#[derive(Bound)]
struct LiveEnv {
    branch_id: EnvBranchId,
    label: Str,
    branch: Str,
    seed: SeedMode,
    activity: EnvActivity,
    width_pixels: u32,
    height_pixels: u32,
    scale: f32,
    frame: FrameId,
    texture: TextureId,
    pins: Vec<EnvPinSpec>,
    overlay_kinds: Vec<KindName>,
    telemetry: Option<AgentDriveTelemetry>,
    host: ActorRef<EnvHost>,
    host_id: ActorId,
}

impl LiveEnv {
    fn info(&self) -> EnvInfo {
        EnvInfo {
            id: EnvId::Branch(self.branch_id),
            label: self.label.clone(),
            branch: self.branch.clone(),
            seed: self.seed,
            activity: self.activity,
            width_pixels: self.width_pixels,
            height_pixels: self.height_pixels,
            scale: self.scale,
            texture: Some(self.texture),
            frame: Some(self.frame),
            pins: self.pins.clone(),
            overlay_kinds: self.overlay_kinds.clone(),
            telemetry: self.telemetry.clone(),
        }
    }
}

/// Bootstraps [`Environments`] with the default VRAM slot budget; requires no OS window so it works headlessly too.
impl<H: Host> Bootstrap<H> for Environments {
    const SECTION: &'static str = "environments";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), EnvironmentsConfig::default())?;

        Ok(())
    }
}

/// Root supervisor actor owning all offscreen Branch Environments, enforcing the GPU texture cap, staging candidate
/// overlays through `Library::StageBytes`, and serving inspect, drive, resize, activity, and PNG capture calls.
#[derive(Bound)]
#[kind(name = "aether.ui.environments")]
pub struct Environments {
    max_envs: u32,
    envs: BTreeMap<EnvBranchId, LiveEnv>,
    opening: BTreeMap<EnvBranchId, PendingOpen>,
    staging_overlays: BTreeMap<u64, PendingOverlayStage>,
    applying_overlays: BTreeMap<u64, PendingOverlayApply>,
    updating_pins: BTreeMap<u64, PendingMutation>,
    resizing: BTreeMap<u64, PendingMutation>,
    updating_activity: BTreeMap<u64, PendingMutation>,
    inspecting: BTreeMap<u64, Held<EnvInspectReply>>,
    driving: BTreeMap<u64, PendingDrive>,
    capturing: BTreeMap<u64, PendingCapture>,
    encoding: BTreeMap<u64, PendingEncode>,
    next_call: u64,
}

#[actor(depends(Renderer, Library), spawns(EnvHost, PngEncoder))]
impl Environments {
    fn begin(config: EnvironmentsConfig) -> Result<Self, Fault> {
        Ok(Self {
            max_envs: config.max_envs.max(1),
            envs: BTreeMap::new(),
            opening: BTreeMap::new(),
            staging_overlays: BTreeMap::new(),
            applying_overlays: BTreeMap::new(),
            updating_pins: BTreeMap::new(),
            resizing: BTreeMap::new(),
            updating_activity: BTreeMap::new(),
            inspecting: BTreeMap::new(),
            driving: BTreeMap::new(),
            capturing: BTreeMap::new(),
            encoding: BTreeMap::new(),
            next_call: 0,
        })
    }

    /// Opens a new isolated offscreen Branch Environment beneath a dedicated [`EnvHost`].
    #[request]
    fn open_env(&mut self, request: OpenEnv, turn: &mut Turn<'_, Self>) -> Result<Reply<EnvReply>, Fault> {
        if let Err(why) = self.check_capacity() {
            return Ok(Reply::Now(EnvReply::Refused(why)));
        }
        if self.envs.contains_key(&request.branch_id) || self.opening.contains_key(&request.branch_id) {
            return Ok(Reply::Now(EnvReply::Refused(text!(
                "environment branch {} is already open",
                request.branch_id.raw()
            ))));
        }
        if let Err(why) = validate_viewport(request.width_pixels, request.height_pixels, request.scale) {
            return Ok(Reply::Now(EnvReply::Refused(why)));
        }
        if let Err(why) = validate_unique_pins(&request.initial_pins) {
            return Ok(Reply::Now(EnvReply::Refused(why)));
        }

        let branch_id = request.branch_id;
        let raw_key = branch_id.raw();
        let host_config = EnvHostConfig {
            branch_id,
            parent: turn.me().protocol(),
            width_pixels: request.width_pixels,
            height_pixels: request.height_pixels,
            scale: request.scale,
            initial_pins: request.initial_pins,
        };
        let host = match turn.spawn::<EnvHost>(&raw_key, host_config) {
            Ok(host) => host,
            Err(refused) => {
                return Ok(Reply::Now(EnvReply::Refused(text!("could not spawn environment host: {refused:?}"))));
            }
        };

        let meta = OpenMeta {
            branch_id,
            label: request.label,
            branch: request.branch,
            seed: request.seed,
            width_pixels: request.width_pixels,
            height_pixels: request.height_pixels,
            scale: request.scale,
        };
        let (held, later) = turn.hold();
        turn.watch(host);
        turn.to(host).ask(&SetupEnvHost, &EnvSettingUp { branch_id })?;
        self.opening.insert(branch_id, PendingOpen { held, meta, host, host_id: host.id() });

        Ok(Reply::Later(later))
    }

    /// Completes `OpenEnv` once [`EnvHost`] finishes creating its offscreen texture and spawning initial pins.
    #[answer]
    fn host_setup(
        &mut self,
        (answered, EnvSettingUp { branch_id }): (Answered<EnvHostSetupReply>, EnvSettingUp),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingOpen { held, meta, host, host_id }) = self.opening.remove(&branch_id) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(EnvHostSetupReply::Ready { frame, texture, pins }) => {
                let live = LiveEnv {
                    branch_id: meta.branch_id,
                    label: meta.label,
                    branch: meta.branch,
                    seed: meta.seed,
                    activity: EnvActivity::AgentDriving,
                    width_pixels: meta.width_pixels,
                    height_pixels: meta.height_pixels,
                    scale: meta.scale,
                    frame,
                    texture,
                    pins,
                    overlay_kinds: Vec::new(),
                    telemetry: None,
                    host,
                    host_id,
                };
                let info = live.info();
                self.envs.insert(branch_id, live);

                EnvReply::Opened(info)
            }
            Answered::Yes(EnvHostSetupReply::Refused(why)) => EnvReply::Refused(why),
            Answered::No(why) => EnvReply::Refused(text!("environment host did not answer setup: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Validates an unpromoted `.wasm` module blob via `Library::StageBytes` and applies it to one Branch Environment.
    #[request]
    fn stage_overlay(
        &mut self,
        request: StageEnvOverlay,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<EnvOverlayReply>, Fault> {
        let branch_id = match self.resolve_branch_id(request.id) {
            Ok(id) => id,
            Err(why) => return Ok(Reply::Now(EnvOverlayReply::Refused(why))),
        };

        let call = self.allocate_call();
        let (held, later) = turn.hold();
        turn.to(path::<Library>(()))
            .ask(&StageBytes { module: request.wasm_bytes.clone() }, &EnvStagingOverlay { call })?;
        self.staging_overlays
            .insert(call, PendingOverlayStage { held, branch_id, kind: request.kind, wasm_bytes: request.wasm_bytes });

        Ok(Reply::Later(later))
    }

    /// Receives `Library::StageBytes` validation and forwards the overlay to the target [`EnvHost`].
    #[answer]
    fn overlay_staged(
        &mut self,
        (answered, EnvStagingOverlay { call }): (Answered<BytesStaged>, EnvStagingOverlay),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingOverlayStage { held, branch_id, kind, wasm_bytes }) = self.staging_overlays.remove(&call)
        else {
            return Ok(());
        };

        let refused = match answered {
            Answered::Yes(BytesStaged::Staged { kinds }) => {
                if kinds.contains(&kind) {
                    None
                } else {
                    Some(text!("staged module does not make `{kind}` (made: {kinds:?})"))
                }
            }
            Answered::Yes(BytesStaged::Unfit) => Some(text!("staged module was refused by the guests host")),
            Answered::Yes(BytesStaged::MakesNothing) => Some(text!("staged module makes no actor types")),
            Answered::Yes(BytesStaged::Unopened) => Some(text!("library is not open yet")),
            Answered::No(why) => Some(text!("library did not answer StageBytes: {why:?}")),
        };
        if let Some(why) = refused {
            turn.answer(held, &EnvOverlayReply::Refused(why))?;

            return Ok(());
        }

        let Some(host) = self.envs.get(&branch_id).map(|live| live.host) else {
            turn.answer(
                held,
                &EnvOverlayReply::Refused(text!(
                    "environment branch {} closed during overlay staging",
                    branch_id.raw()
                )),
            )?;

            return Ok(());
        };

        let apply_call = self.allocate_call();
        turn.to(host).ask(&ApplyEnvOverlay { kind, wasm_bytes }, &EnvApplyingOverlay { call: apply_call })?;
        self.applying_overlays.insert(apply_call, PendingOverlayApply { held, branch_id });

        Ok(())
    }

    /// Completes `StageEnvOverlay` once [`EnvHost`] has recorded the overlay and hot-swapped any matching pins.
    #[answer]
    fn overlay_applied(
        &mut self,
        (answered, EnvApplyingOverlay { call }): (Answered<EnvHostOverlayReply>, EnvApplyingOverlay),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingOverlayApply { held, branch_id }) = self.applying_overlays.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(EnvHostOverlayReply::Applied { overlay_kinds, reloaded_pins, pins }) => {
                if let Some(live) = self.envs.get_mut(&branch_id) {
                    live.overlay_kinds = overlay_kinds;
                    live.pins = pins;

                    EnvOverlayReply::Staged { info: Box::new(live.info()), reloaded_pins }
                } else {
                    EnvOverlayReply::Refused(text!(
                        "environment branch {} closed before overlay finished",
                        branch_id.raw()
                    ))
                }
            }
            Answered::Yes(EnvHostOverlayReply::Refused(why)) => EnvOverlayReply::Refused(why),
            Answered::No(why) => EnvOverlayReply::Refused(text!("environment host did not answer overlay: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Pins a screen onto one Branch Environment's 3-layer board.
    #[request]
    fn pin_screen(&mut self, request: PinEnvScreen, turn: &mut Turn<'_, Self>) -> Result<Reply<EnvReply>, Fault> {
        let (branch_id, host) = match self.resolve_live_host(request.id) {
            Ok(pair) => pair,
            Err(why) => return Ok(Reply::Now(EnvReply::Refused(why))),
        };

        let call = self.allocate_call();
        let (held, later) = turn.hold();
        turn.to(host).ask(&HostPinScreen { pin: request.pin }, &EnvUpdatingPins { call })?;
        self.updating_pins.insert(call, PendingMutation { held, branch_id });

        Ok(Reply::Later(later))
    }

    /// Unpins one named screen from a Branch Environment's board.
    #[request]
    fn unpin_screen(&mut self, request: UnpinEnvScreen, turn: &mut Turn<'_, Self>) -> Result<Reply<EnvReply>, Fault> {
        let (branch_id, host) = match self.resolve_live_host(request.id) {
            Ok(pair) => pair,
            Err(why) => return Ok(Reply::Now(EnvReply::Refused(why))),
        };

        let call = self.allocate_call();
        let (held, later) = turn.hold();
        turn.to(host).ask(&HostUnpinScreen { name: request.name }, &EnvUpdatingPins { call })?;
        self.updating_pins.insert(call, PendingMutation { held, branch_id });

        Ok(Reply::Later(later))
    }

    /// Completes `PinEnvScreen` or `UnpinEnvScreen` and updates cached `pins` metadata.
    #[answer]
    fn pins_updated(
        &mut self,
        (answered, EnvUpdatingPins { call }): (Answered<EnvHostPinsReply>, EnvUpdatingPins),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingMutation { held, branch_id }) = self.updating_pins.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(EnvHostPinsReply::Updated { pins }) => {
                if let Some(live) = self.envs.get_mut(&branch_id) {
                    live.pins = pins;

                    EnvReply::Updated(live.info())
                } else {
                    EnvReply::Refused(text!("environment branch {} is no longer open", branch_id.raw()))
                }
            }
            Answered::Yes(EnvHostPinsReply::Refused(why)) => EnvReply::Refused(why),
            Answered::No(why) => EnvReply::Refused(text!("environment host did not answer pin mutation: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Resizes a Branch Environment's offscreen viewport and scale.
    #[request]
    fn resize_env(&mut self, request: ResizeEnv, turn: &mut Turn<'_, Self>) -> Result<Reply<EnvReply>, Fault> {
        if let Err(why) = validate_viewport(request.width_pixels, request.height_pixels, request.scale) {
            return Ok(Reply::Now(EnvReply::Refused(why)));
        }
        let (branch_id, host) = match self.resolve_live_host(request.id) {
            Ok(pair) => pair,
            Err(why) => return Ok(Reply::Now(EnvReply::Refused(why))),
        };

        let call = self.allocate_call();
        let (held, later) = turn.hold();
        turn.to(host).ask(
            &HostResizeEnv {
                width_pixels: request.width_pixels,
                height_pixels: request.height_pixels,
                scale: request.scale,
            },
            &EnvResizing { call },
        )?;
        self.resizing.insert(call, PendingMutation { held, branch_id });

        Ok(Reply::Later(later))
    }

    /// Completes `ResizeEnv` and updates the live Environment's dimensions, scale, frame, and texture handles.
    #[answer]
    fn env_resized(
        &mut self,
        (answered, EnvResizing { call }): (Answered<EnvHostResizeReply>, EnvResizing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingMutation { held, branch_id }) = self.resizing.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(EnvHostResizeReply::Resized { frame, texture, width_pixels, height_pixels, scale, pins }) => {
                if let Some(live) = self.envs.get_mut(&branch_id) {
                    live.frame = frame;
                    live.texture = texture;
                    live.width_pixels = width_pixels;
                    live.height_pixels = height_pixels;
                    live.scale = scale;
                    live.pins = pins;

                    EnvReply::Updated(live.info())
                } else {
                    EnvReply::Refused(text!("environment branch {} is no longer open", branch_id.raw()))
                }
            }
            Answered::Yes(EnvHostResizeReply::Refused(why)) => EnvReply::Refused(why),
            Answered::No(why) => EnvReply::Refused(text!("environment host did not answer resize: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Updates a Branch Environment's [`EnvActivity`] for lazy GPU frame ticking.
    #[request]
    fn set_activity(&mut self, request: SetEnvActivity, turn: &mut Turn<'_, Self>) -> Result<Reply<EnvReply>, Fault> {
        let (branch_id, host) = match self.resolve_live_host(request.id) {
            Ok(pair) => pair,
            Err(why) => return Ok(Reply::Now(EnvReply::Refused(why))),
        };

        let call = self.allocate_call();
        let (held, later) = turn.hold();
        turn.to(host).ask(&HostSetActivity { activity: request.activity }, &EnvUpdatingActivity { call })?;
        self.updating_activity.insert(call, PendingMutation { held, branch_id });

        Ok(Reply::Later(later))
    }

    /// Completes `SetEnvActivity` and updates cached `activity` metadata.
    #[answer]
    fn activity_updated(
        &mut self,
        (answered, EnvUpdatingActivity { call }): (Answered<EnvHostActivityReply>, EnvUpdatingActivity),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingMutation { held, branch_id }) = self.updating_activity.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(EnvHostActivityReply::Updated { activity }) => {
                if let Some(live) = self.envs.get_mut(&branch_id) {
                    live.activity = activity;

                    EnvReply::Updated(live.info())
                } else {
                    EnvReply::Refused(text!("environment branch {} is no longer open", branch_id.raw()))
                }
            }
            Answered::Yes(EnvHostActivityReply::Refused(why)) => EnvReply::Refused(why),
            Answered::No(why) => EnvReply::Refused(text!("environment host did not answer activity update: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Inspects a named pinned screen inside one Branch Environment.
    #[request]
    fn inspect_env(&mut self, request: InspectEnv, turn: &mut Turn<'_, Self>) -> Result<Reply<EnvInspectReply>, Fault> {
        let (_, host) = match self.resolve_live_host(request.id) {
            Ok(pair) => pair,
            Err(why) => return Ok(Reply::Now(EnvInspectReply::Refused(why))),
        };

        let call = self.allocate_call();
        let (held, later) = turn.hold();
        turn.to(host).ask(&HostInspectEnv { pin: request.pin, request: request.request }, &EnvInspecting { call })?;
        self.inspecting.insert(call, held);

        Ok(Reply::Later(later))
    }

    /// Relays an inspection reply from [`EnvHost`].
    #[answer]
    fn inspected(
        &mut self,
        (answered, EnvInspecting { call }): (Answered<EnvInspectReply>, EnvInspecting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.inspecting.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(reply) => reply,
            Answered::No(why) => EnvInspectReply::Refused(text!("environment host did not answer inspect: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Drives synthetic input into a named pinned screen inside one Branch Environment.
    #[request]
    fn drive_env(&mut self, request: DriveEnv, turn: &mut Turn<'_, Self>) -> Result<Reply<EnvDriveReply>, Fault> {
        let (branch_id, host) = match self.resolve_live_host(request.id) {
            Ok(pair) => pair,
            Err(why) => return Ok(Reply::Now(EnvDriveReply::Refused(why))),
        };

        let call = self.allocate_call();
        let (held, later) = turn.hold();
        turn.to(host).ask(
            &HostDriveEnv { pin: request.pin, action_label: request.action_label, input: request.input },
            &EnvDriving { call },
        )?;
        self.driving.insert(call, PendingDrive { held, branch_id });

        Ok(Reply::Later(later))
    }

    /// Updates cached [`AgentDriveTelemetry`] and relays the drive reply from [`EnvHost`].
    #[answer]
    fn driven(
        &mut self,
        (answered, EnvDriving { call }): (Answered<EnvDriveReply>, EnvDriving),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingDrive { held, branch_id }) = self.driving.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(EnvDriveReply::Applied { applied, telemetry }) => {
                if let Some(live) = self.envs.get_mut(&branch_id) {
                    live.telemetry = Some(telemetry.clone());
                }

                EnvDriveReply::Applied { applied, telemetry }
            }
            Answered::Yes(EnvDriveReply::Refused(why)) => EnvDriveReply::Refused(why),
            Answered::No(why) => EnvDriveReply::Refused(text!("environment host did not answer drive: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Captures a Branch Environment's offscreen GPU texture as a PNG image.
    #[request]
    fn capture_env(&mut self, request: CaptureEnv, turn: &mut Turn<'_, Self>) -> Result<Reply<EnvCaptureReply>, Fault> {
        let branch_id = match self.resolve_branch_id(request.id) {
            Ok(id) => id,
            Err(why) => return Ok(Reply::Now(EnvCaptureReply::Refused(why))),
        };
        let Some(texture) = self.envs.get(&branch_id).map(|live| live.texture) else {
            return Ok(Reply::Now(EnvCaptureReply::Refused(text!(
                "no environment with branch id {}",
                branch_id.raw()
            ))));
        };

        let longest = longest_or_frame(request.longest);
        if longest == 0 {
            return Ok(Reply::Now(EnvCaptureReply::Refused(text!("`longest` must be at least 1"))));
        }

        let call = self.allocate_call();
        let (held, later) = turn.hold();
        let crop = crop_or_whole(request.crop);
        turn.to(path::<Renderer>(())).ask(&ReadBack { of: Readable::Texture(texture) }, &EnvCaptureReading { call })?;
        self.capturing.insert(call, PendingCapture { held, crop, longest });

        Ok(Reply::Later(later))
    }

    /// Receives GPU texture pixels from `Renderer` and encodes them to PNG off the step thread via [`PngEncoder`].
    #[answer]
    fn pixels_read(
        &mut self,
        (answered, EnvCaptureReading { call }): (Answered<Pixels>, EnvCaptureReading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingCapture { held, crop, longest }) = self.capturing.remove(&call) else {
            return Ok(());
        };

        let (width, height, format, pixels) = match answered {
            Answered::Yes(Pixels::Read { width, height, format, pixels }) => (width, height, format, pixels),
            Answered::Yes(Pixels::Refused(why)) => {
                turn.answer(held, &EnvCaptureReply::Refused(Str::from_static(unread(why))))?;

                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(held, &EnvCaptureReply::Refused(text!("renderer did not answer ReadBack: {why:?}")))?;

                return Ok(());
            }
        };

        if !is_shown(format) {
            turn.answer(held, &EnvCaptureReply::Refused(text!("environment texture format cannot be encoded as PNG")))?;

            return Ok(());
        }

        let region = crop.region(width, height);
        if !region.within(width, height) {
            turn.answer(held, &EnvCaptureReply::Refused(text!("crop is outside environment frame {width}x{height}")))?;

            return Ok(());
        }

        let (sent_width, sent_height) = capture_image::sent_size(region.width, region.height, longest);
        let caption = capture_summary(width, height, crop, sent_width, sent_height);

        let encoder = match turn.spawn::<PngEncoder>(&call, PngEncoderConfig) {
            Ok(encoder) => encoder,
            Err(refused) => {
                turn.answer(held, &EnvCaptureReply::Refused(text!("could not spawn PNG encoder: {refused:?}")))?;

                return Ok(());
            }
        };

        let encode = Encode { pixels, frame_width: width, region, width: sent_width, height: sent_height };
        turn.to(encoder).ask(&encode, &EnvCaptureEncoding { call })?;
        self.encoding.insert(call, PendingEncode { held, text: caption });

        Ok(())
    }

    /// Relays the encoded PNG bytes back to the caller of [`CaptureEnv`].
    #[answer]
    fn encoded(
        &mut self,
        (answered, EnvCaptureEncoding { call }): (Answered<Encoded>, EnvCaptureEncoding),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingEncode { held, text: caption }) = self.encoding.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(Encoded { png }) => EnvCaptureReply::Image { text: caption, png },
            Answered::No(why) => EnvCaptureReply::Refused(text!("PNG encoder did not answer: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Lists all live Branch Environments in ascending [`EnvBranchId`] order along with `max_envs`.
    #[request]
    fn list_envs(&mut self, _: ListEnvs) -> Result<EnvList, Fault> {
        let envs = self.envs.values().map(LiveEnv::info).collect();

        Ok(EnvList { envs, max_envs: self.max_envs })
    }

    /// Closes a Branch Environment, instructing its [`EnvHost`] to unpin all screens and release its GPU frame.
    #[request]
    fn close_env(&mut self, request: CloseEnv, turn: &mut Turn<'_, Self>) -> Result<EnvReply, Fault> {
        let Some(branch_id) = request.id.branch_id() else {
            return Ok(EnvReply::Refused(text!("cannot close the production environment")));
        };
        let Some(live) = self.envs.remove(&branch_id) else {
            return Ok(EnvReply::Refused(text!("no environment with branch id {}", branch_id.raw())));
        };

        turn.to(live.host).send(&ShutdownEnvHost)?;

        Ok(EnvReply::Closed)
    }

    /// Keeps cached `pins` in sync when a pinned screen inside an [`EnvHost`] ends on its own.
    #[tell]
    fn pins_synced(&mut self, synced: EnvHostPinsSynced) -> Result<(), Fault> {
        if let Some(live) = self.envs.get_mut(&synced.branch_id) {
            live.pins = synced.pins;
        }

        Ok(())
    }

    /// Reclaims an Environment slot if its [`EnvHost`] ends unexpectedly.
    #[ended]
    fn host_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ended_id = ended.actor().id();
        let live_id = self.envs.iter().find_map(|(&id, live)| (live.host_id == ended_id).then_some(id));
        if let Some(id) = live_id {
            self.envs.remove(&id);
        }

        let opening_id = self.opening.iter().find_map(|(&id, pending)| (pending.host_id == ended_id).then_some(id));
        if let Some(id) = opening_id
            && let Some(pending) = self.opening.remove(&id)
        {
            turn.answer(pending.held, &EnvReply::Refused(text!("environment host ended during setup")))?;
        }

        Ok(())
    }
}

impl Environments {
    fn check_capacity(&self) -> Result<(), Str> {
        let active = self.envs.len() + self.opening.len();
        if active >= self.max_envs as usize {
            return Err(text!(
                "environment limit reached ({active}/{} active); close an existing environment before opening another",
                self.max_envs
            ));
        }

        Ok(())
    }

    fn resolve_branch_id(&self, id: EnvId) -> Result<EnvBranchId, Str> {
        let Some(branch_id) = id.branch_id() else {
            return Err(text!("production environment is not managed as an offscreen branch host"));
        };
        if !self.envs.contains_key(&branch_id) {
            return Err(text!("no environment with branch id {}", branch_id.raw()));
        }

        Ok(branch_id)
    }

    fn resolve_live_host(&self, id: EnvId) -> Result<(EnvBranchId, ActorRef<EnvHost>), Str> {
        let branch_id = self.resolve_branch_id(id)?;
        let Some(host) = self.envs.get(&branch_id).map(|live| live.host) else {
            return Err(text!("no environment with branch id {}", branch_id.raw()));
        };

        Ok((branch_id, host))
    }

    fn allocate_call(&mut self) -> u64 {
        let call = self.next_call;
        self.next_call += 1;

        call
    }
}

/// Validates offscreen Environment physical pixel dimensions and UI scale.
fn validate_viewport(width_pixels: u32, height_pixels: u32, scale: f32) -> Result<(), Str> {
    let valid_width = (1..=MAX_ENV_DIMENSION_PIXELS).contains(&width_pixels);
    let valid_height = (1..=MAX_ENV_DIMENSION_PIXELS).contains(&height_pixels);
    if !valid_width || !valid_height {
        return Err(text!(
            "environment dimensions {width_pixels}x{height_pixels} out of bounds (1..={MAX_ENV_DIMENSION_PIXELS} pixels)"
        ));
    }

    if !scale.is_finite() || scale <= 0.0 || scale > 8.0 {
        return Err(text!("environment scale {scale} must be finite and within (0.0, 8.0]"));
    }

    Ok(())
}

/// Ensures every initial pin in `OpenEnv` uses a distinct [`PinName`](crate::PinName).
fn validate_unique_pins(pins: &[EnvPinSpec]) -> Result<(), Str> {
    let mut seen = BTreeSet::new();
    for pin in pins {
        if !seen.insert(&pin.name) {
            return Err(text!("duplicate initial pin name `{}`", pin.name));
        }
    }

    Ok(())
}

/// Summary caption returned alongside a captured Environment PNG image.
fn capture_summary(frame_width: u32, frame_height: u32, crop: Crop, sent_width: u32, sent_height: u32) -> Str {
    match crop {
        Crop::Whole => {
            text!("environment {frame_width}x{frame_height}, crop whole, image {sent_width}x{sent_height}")
        }
        Crop::Region { x, y, width, height } => text!(
            "environment {frame_width}x{frame_height}, crop {width}x{height} at {x},{y}, image {sent_width}x{sent_height}"
        ),
    }
}

//! Per-Environment offscreen texture and multi-layer board owner ([`EnvHost`]).
//!
//! Each [`EnvHost`] is a keyed child actor of [`Environments`](super::Environments) (`key = u64`, the raw
//! [`EnvBranchId`]) that owns one dedicated offscreen `Frame::Texture` (`FrameId` + `TextureId`) on `Renderer`, an
//! ordered 3-layer [`EnvBoard`], a per-Environment module overlay map (`BTreeMap<KindName, Bytes>`), lazy GPU
//! activity state (`SetFramePaused` / `RunFrameOnce`), and the latest [`AgentDriveTelemetry`].
//!
//! Because `Renderer` walks every `Frame::Texture` exclusively from its maker actor, isolating each Branch
//! Environment behind its own [`EnvHost`] guarantees zero draw-list cross-bleed across concurrent Environments and
//! `Production`.

use super::{
    AgentDriveTelemetry, EnvActivity, EnvBoard, EnvBoardPin, EnvBranchId, EnvDriveReply, EnvInspectReply, EnvPinSpec,
    Environments,
};
use crate::{
    InspectScreen, PinConfig, PinName, Resize, SandboxAction, SandboxInput, SandboxInputApplied, SandboxScreen,
    ScreenInspected, Unpin, Viewport,
};
use aethereal_actor::{
    Answered, Bytes, Ended, Fault, Held, Origin, ProtocolRef, Refused, Reply, Spawn, Turn, actor, path, protocol,
};
use aethereal_data::{ActorPath, Bound, KindName, PathSegment, Plain, Str, text};
use aethereal_math::Vec2;
use aethereal_render::draw_list::DrawList;
use aethereal_render::frame::{
    Attachment, CreateFrame, DepthUse, Does, Ends, Frame, FrameId, Framed, PassSpec, RunFrameOnce, Scale,
    SetFramePaused, Size, Target, TargetKind, TargetSize, TargetSpec,
};
use aethereal_render::pass::{Interface, Main};
use aethereal_render::shape::Samples;
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_render::{Release, Renderer};
use core::mem;
use std::collections::BTreeMap;

/// Notification from [`EnvHost`] to [`Environments`] when a pinned screen ends unexpectedly.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_host_pins_synced")]
pub struct EnvHostPinsSynced {
    pub branch_id: EnvBranchId,
    pub pins: Vec<EnvPinSpec>,
}

/// Parent notification protocol spoken by [`Environments`] to its [`EnvHost`] children.
#[protocol(EnvHostPinsSynced)]
pub struct EnvHostParent;

/// Configuration handed to a newly spawned [`EnvHost`].
#[derive(Debug, Bound)]
#[kind(name = "aether.ui.env_host_config")]
pub struct EnvHostConfig {
    pub branch_id: EnvBranchId,
    pub parent: ProtocolRef<EnvHostParent>,
    pub width_pixels: u32,
    pub height_pixels: u32,
    pub scale: f32,
    pub initial_pins: Vec<EnvPinSpec>,
}

/// Asks [`EnvHost`] to create its offscreen `Frame::Texture` and spawn its initial pinned screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.setup_env_host")]
pub struct SetupEnvHost;

/// Reply to [`SetupEnvHost`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_host_setup_reply")]
pub enum EnvHostSetupReply {
    Ready { frame: FrameId, texture: TextureId, pins: Vec<EnvPinSpec> },
    Refused(Str),
}

/// Applies an already-validated candidate `.wasm` overlay to `kind` inside one [`EnvHost`], hot-swapping any matching
/// pinned screens in place without touching other Environments or `Library` heads.
#[derive(Debug, Bound)]
#[kind(name = "aether.ui.apply_env_overlay")]
pub struct ApplyEnvOverlay {
    pub kind: KindName,
    pub wasm_bytes: Bytes,
}

/// Reply to [`ApplyEnvOverlay`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_host_overlay_reply")]
pub enum EnvHostOverlayReply {
    Applied { overlay_kinds: Vec<KindName>, reloaded_pins: Vec<PinName>, pins: Vec<EnvPinSpec> },
    Refused(Str),
}

/// Asks [`EnvHost`] to pin one screen onto its 3-layer [`EnvBoard`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.host_pin_screen")]
pub struct HostPinScreen {
    pub pin: EnvPinSpec,
}

/// Asks [`EnvHost`] to unpin one named screen from its [`EnvBoard`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.host_unpin_screen")]
pub struct HostUnpinScreen {
    pub name: PinName,
}

/// Reply to [`HostPinScreen`] and [`HostUnpinScreen`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_host_pins_reply")]
pub enum EnvHostPinsReply {
    Updated { pins: Vec<EnvPinSpec> },
    Refused(Str),
}

/// Asks [`EnvHost`] to resize its offscreen viewport and UI scale.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.ui.host_resize_env")]
pub struct HostResizeEnv {
    pub width_pixels: u32,
    pub height_pixels: u32,
    pub scale: f32,
}

/// Reply to [`HostResizeEnv`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.env_host_resize_reply")]
pub enum EnvHostResizeReply {
    Resized {
        frame: FrameId,
        texture: TextureId,
        width_pixels: u32,
        height_pixels: u32,
        scale: f32,
        pins: Vec<EnvPinSpec>,
    },
    Refused(Str),
}

/// Asks [`EnvHost`] to update its [`EnvActivity`], pausing or resuming its offscreen GPU frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.host_set_activity")]
pub struct HostSetActivity {
    pub activity: EnvActivity,
}

/// Reply to [`HostSetActivity`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_host_activity_reply")]
pub enum EnvHostActivityReply {
    Updated { activity: EnvActivity },
    Refused(Str),
}

/// Asks [`EnvHost`] to forward [`InspectScreen`] to one named pinned screen.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.host_inspect_env")]
pub struct HostInspectEnv {
    pub pin: PinName,
    pub request: InspectScreen,
}

/// Asks [`EnvHost`] to forward [`SandboxInput`] to one named pinned screen and record [`AgentDriveTelemetry`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.host_drive_env")]
pub struct HostDriveEnv {
    pub pin: PinName,
    pub action_label: Str,
    pub input: SandboxInput,
}

/// Tells [`EnvHost`] to unpin all screens, release its offscreen GPU frame, and close itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.shutdown_env_host")]
pub struct ShutdownEnvHost;

/// Context distinguishing initial offscreen frame creation from a physical-dimension resize.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_frame_purpose")]
pub enum EnvFramePurpose {
    Initial,
    Resize,
}

/// Context kept while forwarding `InspectScreen` to a pinned screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_host_inspecting")]
pub struct EnvHostInspecting {
    call: u64,
}

/// Context kept while forwarding `SandboxInput` to a pinned screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.env_host_driving")]
pub struct EnvHostDriving {
    call: u64,
}

/// In-flight `HostDriveEnv` metadata needed to record [`AgentDriveTelemetry`] once the screen answers.
#[derive(Bound)]
struct PendingHostDrive {
    held: Held<EnvDriveReply>,
    action_label: Str,
    input_pointer: Option<Vec2>,
    pressed: bool,
}

/// In-flight offscreen texture recreation for [`HostResizeEnv`].
#[derive(Bound)]
struct PendingHostResize {
    held: Held<EnvHostResizeReply>,
    width_pixels: u32,
    height_pixels: u32,
    scale: f32,
}

/// Live state owned by an initialized [`EnvHost`].
#[derive(Bound)]
struct ReadyHost {
    branch_id: EnvBranchId,
    parent: ProtocolRef<EnvHostParent>,
    frame: FrameId,
    texture: TextureId,
    width_pixels: u32,
    height_pixels: u32,
    scale: f32,
    viewport: Viewport,
    activity: EnvActivity,
    board: EnvBoard,
    overlay: BTreeMap<KindName, Bytes>,
    telemetry: Option<AgentDriveTelemetry>,
    inspecting: BTreeMap<u64, Held<EnvInspectReply>>,
    driving: BTreeMap<u64, PendingHostDrive>,
    resizing: Option<PendingHostResize>,
    next_call: u64,
}

/// Lifecycle state of one [`EnvHost`].
#[derive(Bound)]
enum EnvHostPhase {
    AwaitingSetup { config: EnvHostConfig },
    CreatingFrame { config: EnvHostConfig, held: Held<EnvHostSetupReply> },
    Ready(Box<ReadyHost>),
    Closing,
}

/// Keyed child of [`Environments`] owning one offscreen `Frame::Texture`, a 3-layer [`EnvBoard`], and per-Environment
/// staged module overlays.
#[derive(Bound)]
#[kind(name = "aether.ui.env_host")]
pub struct EnvHost {
    phase: EnvHostPhase,
}

#[actor(parent = Environments, key = u64, depends(Renderer), spawns(SandboxScreen))]
impl EnvHost {
    /// Receives the initial offscreen `Frame::Texture`, spawns all `initial_pins`, and submits the layered `DrawList`.
    fn handle_frame_created(&mut self, answered: Answered<Framed>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let EnvHostPhase::CreatingFrame { config, held } = mem::replace(&mut self.phase, EnvHostPhase::Closing) else {
            if let Answered::Yes(Framed::Texture { frame, .. }) = answered {
                turn.to(path::<Renderer>(())).send(&Release::Frame(frame))?;
            }

            return Ok(());
        };

        let (frame, texture) = match extract_texture_frame(answered) {
            Ok(ids) => ids,
            Err(why) => {
                turn.answer(held, &EnvHostSetupReply::Refused(why))?;
                turn.close();

                return Ok(());
            }
        };

        let viewport = Viewport::window(config.width_pixels, config.height_pixels, config.scale);
        let mut board = EnvBoard::new();
        for spec in config.initial_pins {
            match spawn_board_pin(&mut board, frame, viewport, &spec, Origin::Head, turn) {
                Ok(pin) => {
                    turn.watch(pin.actor);
                    board.insert(pin);
                }
                Err(why) => {
                    for actor in board.drain_actors() {
                        turn.to(actor).send(&Unpin)?;
                    }
                    turn.to(path::<Renderer>(())).send(&DrawList { entries: Vec::new() })?;
                    turn.to(path::<Renderer>(())).send(&Release::Frame(frame))?;
                    turn.answer(held, &EnvHostSetupReply::Refused(why))?;
                    turn.close();

                    return Ok(());
                }
            }
        }

        let pins = board.pin_specs();
        turn.to(path::<Renderer>(())).send(&board.draw_list())?;
        turn.answer(held, &EnvHostSetupReply::Ready { frame, texture, pins })?;

        self.phase = EnvHostPhase::Ready(Box::new(ReadyHost {
            branch_id: config.branch_id,
            parent: config.parent,
            frame,
            texture,
            width_pixels: config.width_pixels,
            height_pixels: config.height_pixels,
            scale: config.scale,
            viewport,
            activity: EnvActivity::AgentDriving,
            board,
            overlay: BTreeMap::new(),
            telemetry: None,
            inspecting: BTreeMap::new(),
            driving: BTreeMap::new(),
            resizing: None,
            next_call: 0,
        }));

        Ok(())
    }

    /// Completes a physical-dimension resize once `Renderer` returns the replacement offscreen `Frame::Texture`.
    fn handle_frame_resized(&mut self, answered: Answered<Framed>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let EnvHostPhase::Ready(ready) = &mut self.phase else {
            if let Answered::Yes(Framed::Texture { frame, .. }) = answered {
                turn.to(path::<Renderer>(())).send(&Release::Frame(frame))?;
            }

            return Ok(());
        };

        let Some(pending) = ready.resizing.take() else {
            if let Answered::Yes(Framed::Texture { frame, .. }) = answered {
                turn.to(path::<Renderer>(())).send(&Release::Frame(frame))?;
            }

            return Ok(());
        };

        let (new_frame, new_texture) = match extract_texture_frame(answered) {
            Ok(ids) => ids,
            Err(why) => {
                turn.answer(pending.held, &EnvHostResizeReply::Refused(why))?;

                return Ok(());
            }
        };

        let new_viewport = Viewport::window(pending.width_pixels, pending.height_pixels, pending.scale);
        let count = ready.board.pins().len();
        let mut replacements: Vec<(usize, u64, ProtocolRef<SandboxScreen>, aethereal_data::ActorId, ActorPath)> =
            Vec::with_capacity(count);

        for index in 0..count {
            let spec = ready.board.pins()[index].spec();
            let origin = match ready.overlay.get(&spec.kind) {
                Some(blob) => Origin::Locked(blob),
                None => Origin::Head,
            };
            match spawn_board_pin(&mut ready.board, new_frame, new_viewport, &spec, origin, turn) {
                Ok(pin) => replacements.push((index, pin.slot, pin.actor, pin.actor_id, pin.path)),
                Err(why) => {
                    for (_, _, actor, _, _) in replacements {
                        turn.to(actor).send(&Unpin)?;
                    }
                    turn.to(path::<Renderer>(())).send(&Release::Frame(new_frame))?;
                    turn.answer(pending.held, &EnvHostResizeReply::Refused(why))?;

                    return Ok(());
                }
            }
        }

        let old_frame = ready.frame;
        for (index, slot, actor, actor_id, path) in replacements {
            turn.watch(actor);
            if let Some(old_actor) = ready.board.replace_at(index, slot, actor, actor_id, path) {
                turn.to(old_actor).send(&Unpin)?;
            }
        }

        ready.frame = new_frame;
        ready.texture = new_texture;
        ready.width_pixels = pending.width_pixels;
        ready.height_pixels = pending.height_pixels;
        ready.scale = pending.scale;
        ready.viewport = new_viewport;

        turn.to(path::<Renderer>(())).send(&ready.board.draw_list())?;
        if ready.activity.is_gpu_paused() {
            turn.to(path::<Renderer>(())).send(&SetFramePaused { frame: new_frame, is_paused: true })?;
            turn.to(path::<Renderer>(())).send(&RunFrameOnce { frame: new_frame })?;
        }
        turn.to(path::<Renderer>(())).send(&Release::Frame(old_frame))?;

        turn.answer(
            pending.held,
            &EnvHostResizeReply::Resized {
                frame: new_frame,
                texture: new_texture,
                width_pixels: ready.width_pixels,
                height_pixels: ready.height_pixels,
                scale: ready.scale,
                pins: ready.board.pin_specs(),
            },
        )?;

        Ok(())
    }

    fn begin(config: EnvHostConfig) -> Result<Self, Fault> {
        Ok(Self { phase: EnvHostPhase::AwaitingSetup { config } })
    }

    /// Creates the offscreen `Frame::Texture` and spawns initial pinned screens once `Renderer` answers.
    #[request]
    fn setup(&mut self, _: SetupEnvHost, turn: &mut Turn<'_, Self>) -> Result<Reply<EnvHostSetupReply>, Fault> {
        let EnvHostPhase::AwaitingSetup { config } = mem::replace(&mut self.phase, EnvHostPhase::Closing) else {
            return Ok(Reply::Now(EnvHostSetupReply::Refused(text!("environment host is already initialized"))));
        };

        let create = offscreen_frame(config.width_pixels, config.height_pixels);
        let (held, later) = turn.hold();
        turn.to(path::<Renderer>(())).ask(&create, &EnvFramePurpose::Initial)?;
        self.phase = EnvHostPhase::CreatingFrame { config, held };

        Ok(Reply::Later(later))
    }

    /// Receives offscreen `Frame::Texture` creation answers for initial setup and physical-dimension resizes.
    #[answer]
    fn framed(
        &mut self,
        (answered, purpose): (Answered<Framed>, EnvFramePurpose),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match purpose {
            EnvFramePurpose::Initial => self.handle_frame_created(answered, turn),
            EnvFramePurpose::Resize => self.handle_frame_resized(answered, turn),
        }
    }

    /// Stores staged candidate `.wasm` bytes in this Environment's overlay map and hot-reloads any matching pinned
    /// screens in-place while preserving layer order.
    #[request]
    fn apply_overlay(
        &mut self,
        request: ApplyEnvOverlay,
        turn: &mut Turn<'_, Self>,
    ) -> Result<EnvHostOverlayReply, Fault> {
        let EnvHostPhase::Ready(ready) = &mut self.phase else {
            return Ok(EnvHostOverlayReply::Refused(text!("environment host is not ready")));
        };

        let matching = ready.board.indices_for_kind(&request.kind);
        let mut replacements: Vec<(usize, u64, ProtocolRef<SandboxScreen>, aethereal_data::ActorId, ActorPath)> =
            Vec::with_capacity(matching.len());

        for index in matching {
            let spec = ready.board.pins()[index].spec();
            match spawn_board_pin(
                &mut ready.board,
                ready.frame,
                ready.viewport,
                &spec,
                Origin::Locked(&request.wasm_bytes),
                turn,
            ) {
                Ok(pin) => {
                    replacements.push((index, pin.slot, pin.actor, pin.actor_id, pin.path));
                }
                Err(why) => {
                    for (_, _, actor, _, _) in replacements {
                        turn.to(actor).send(&Unpin)?;
                    }

                    return Ok(EnvHostOverlayReply::Refused(why));
                }
            }
        }

        let mut reloaded_pins = Vec::with_capacity(replacements.len());
        for (index, slot, actor, actor_id, path) in replacements {
            let pin_name = ready.board.pins()[index].name.clone();
            turn.watch(actor);
            if let Some(old_actor) = ready.board.replace_at(index, slot, actor, actor_id, path) {
                turn.to(old_actor).send(&Unpin)?;
            }
            reloaded_pins.push(pin_name);
        }

        ready.overlay.insert(request.kind, request.wasm_bytes);
        if !reloaded_pins.is_empty() {
            turn.to(path::<Renderer>(())).send(&ready.board.draw_list())?;
            if ready.activity.is_gpu_paused() {
                turn.to(path::<Renderer>(())).send(&RunFrameOnce { frame: ready.frame })?;
            }
        }

        let overlay_kinds = ready.overlay.keys().cloned().collect();
        let pins = ready.board.pin_specs();

        Ok(EnvHostOverlayReply::Applied { overlay_kinds, reloaded_pins, pins })
    }

    /// Pins a screen onto this Environment's 3-layer [`EnvBoard`], spawning from this Environment's overlay when one
    /// is staged for `pin.kind` or `Origin::Head` otherwise.
    #[request]
    fn pin_screen(&mut self, request: HostPinScreen, turn: &mut Turn<'_, Self>) -> Result<EnvHostPinsReply, Fault> {
        let EnvHostPhase::Ready(ready) = &mut self.phase else {
            return Ok(EnvHostPinsReply::Refused(text!("environment host is not ready")));
        };

        if ready.board.contains_name(&request.pin.name) {
            return Ok(EnvHostPinsReply::Refused(text!("a screen named `{}` is already pinned", request.pin.name)));
        }

        let origin = match ready.overlay.get(&request.pin.kind) {
            Some(blob) => Origin::Locked(blob),
            None => Origin::Head,
        };
        let pin = match spawn_board_pin(&mut ready.board, ready.frame, ready.viewport, &request.pin, origin, turn) {
            Ok(pin) => pin,
            Err(why) => return Ok(EnvHostPinsReply::Refused(why)),
        };

        turn.watch(pin.actor);
        ready.board.insert(pin);
        turn.to(path::<Renderer>(())).send(&ready.board.draw_list())?;
        if ready.activity.is_gpu_paused() {
            turn.to(path::<Renderer>(())).send(&RunFrameOnce { frame: ready.frame })?;
        }

        Ok(EnvHostPinsReply::Updated { pins: ready.board.pin_specs() })
    }

    /// Unpins one named screen from this Environment's [`EnvBoard`] and refreshes the `DrawList`.
    #[request]
    fn unpin_screen(&mut self, request: HostUnpinScreen, turn: &mut Turn<'_, Self>) -> Result<EnvHostPinsReply, Fault> {
        let EnvHostPhase::Ready(ready) = &mut self.phase else {
            return Ok(EnvHostPinsReply::Refused(text!("environment host is not ready")));
        };

        let Some(removed) = ready.board.remove_by_name(&request.name) else {
            return Ok(EnvHostPinsReply::Refused(text!("no screen named `{}` is pinned", request.name)));
        };

        turn.to(removed.actor).send(&Unpin)?;
        turn.to(path::<Renderer>(())).send(&ready.board.draw_list())?;
        if ready.activity.is_gpu_paused() {
            turn.to(path::<Renderer>(())).send(&RunFrameOnce { frame: ready.frame })?;
        }

        Ok(EnvHostPinsReply::Updated { pins: ready.board.pin_specs() })
    }

    /// Resizes this Environment: scale-only updates send `Resize` in place; dimension changes allocate a new
    /// offscreen `Frame::Texture`, respawn pinned screens onto it preserving overlays and layer order, and release
    /// the previous frame.
    #[request]
    fn resize(
        &mut self,
        request: HostResizeEnv,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<EnvHostResizeReply>, Fault> {
        let EnvHostPhase::Ready(ready) = &mut self.phase else {
            return Ok(Reply::Now(EnvHostResizeReply::Refused(text!("environment host is not ready"))));
        };

        if ready.resizing.is_some() {
            return Ok(Reply::Now(EnvHostResizeReply::Refused(text!("environment resize is already in progress"))));
        }

        let same_pixels = request.width_pixels == ready.width_pixels && request.height_pixels == ready.height_pixels;
        if same_pixels {
            ready.scale = request.scale;
            ready.viewport = Viewport::window(request.width_pixels, request.height_pixels, request.scale);
            for pin in ready.board.pins() {
                turn.to(pin.actor).send(&Resize { viewport: ready.viewport })?;
            }
            if ready.activity.is_gpu_paused() {
                turn.to(path::<Renderer>(())).send(&RunFrameOnce { frame: ready.frame })?;
            }

            return Ok(Reply::Now(EnvHostResizeReply::Resized {
                frame: ready.frame,
                texture: ready.texture,
                width_pixels: ready.width_pixels,
                height_pixels: ready.height_pixels,
                scale: ready.scale,
                pins: ready.board.pin_specs(),
            }));
        }

        let create = offscreen_frame(request.width_pixels, request.height_pixels);
        let (held, later) = turn.hold();
        turn.to(path::<Renderer>(())).ask(&create, &EnvFramePurpose::Resize)?;
        ready.resizing = Some(PendingHostResize {
            held,
            width_pixels: request.width_pixels,
            height_pixels: request.height_pixels,
            scale: request.scale,
        });

        Ok(Reply::Later(later))
    }

    /// Updates [`EnvActivity`] and toggles `SetFramePaused` on the Environment's offscreen GPU frame.
    #[request]
    fn set_activity(
        &mut self,
        request: HostSetActivity,
        turn: &mut Turn<'_, Self>,
    ) -> Result<EnvHostActivityReply, Fault> {
        let EnvHostPhase::Ready(ready) = &mut self.phase else {
            return Ok(EnvHostActivityReply::Refused(text!("environment host is not ready")));
        };

        ready.activity = request.activity;
        turn.to(path::<Renderer>(()))
            .send(&SetFramePaused { frame: ready.frame, is_paused: request.activity.is_gpu_paused() })?;

        Ok(EnvHostActivityReply::Updated { activity: ready.activity })
    }

    /// Forwards [`InspectScreen`] to the named pinned screen inside this Environment.
    #[request]
    fn inspect(&mut self, request: HostInspectEnv, turn: &mut Turn<'_, Self>) -> Result<Reply<EnvInspectReply>, Fault> {
        let EnvHostPhase::Ready(ready) = &mut self.phase else {
            return Ok(Reply::Now(EnvInspectReply::Refused(text!("environment host is not ready"))));
        };

        let Some(pin) = ready.board.find_by_name(&request.pin) else {
            return Ok(Reply::Now(EnvInspectReply::Refused(text!("no screen named `{}` is pinned", request.pin))));
        };

        let call = ready.next_call;
        ready.next_call += 1;
        let (held, later) = turn.hold();
        turn.to(pin.actor).ask(&request.request, &EnvHostInspecting { call })?;
        ready.inspecting.insert(call, held);

        Ok(Reply::Later(later))
    }

    /// Relays a pinned screen's inspection reply back to [`Environments`].
    #[answer]
    fn inspected(
        &mut self,
        (answered, EnvHostInspecting { call }): (Answered<ScreenInspected>, EnvHostInspecting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let EnvHostPhase::Ready(ready) = &mut self.phase else {
            return Ok(());
        };
        let Some(held) = ready.inspecting.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(snapshot) => EnvInspectReply::Inspected(snapshot),
            Answered::No(why) => EnvInspectReply::Refused(text!("pinned screen did not answer inspect: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Forwards [`SandboxInput`] to the named pinned screen and records [`AgentDriveTelemetry`] once applied.
    #[request]
    fn drive(&mut self, request: HostDriveEnv, turn: &mut Turn<'_, Self>) -> Result<Reply<EnvDriveReply>, Fault> {
        let EnvHostPhase::Ready(ready) = &mut self.phase else {
            return Ok(Reply::Now(EnvDriveReply::Refused(text!("environment host is not ready"))));
        };

        let Some(pin) = ready.board.find_by_name(&request.pin) else {
            return Ok(Reply::Now(EnvDriveReply::Refused(text!("no screen named `{}` is pinned", request.pin))));
        };

        let (input_pointer, pressed) = action_pointer_hint(&request.input.action);
        let call = ready.next_call;
        ready.next_call += 1;
        let (held, later) = turn.hold();
        turn.to(pin.actor).ask(&request.input, &EnvHostDriving { call })?;
        ready
            .driving
            .insert(call, PendingHostDrive { held, action_label: request.action_label, input_pointer, pressed });

        Ok(Reply::Later(later))
    }

    /// Records updated [`AgentDriveTelemetry`] and relays [`SandboxInputApplied`] back to [`Environments`].
    #[answer]
    fn driven(
        &mut self,
        (answered, EnvHostDriving { call }): (Answered<SandboxInputApplied>, EnvHostDriving),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let EnvHostPhase::Ready(ready) = &mut self.phase else {
            return Ok(());
        };
        let Some(pending) = ready.driving.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(applied) => {
                let previous_pointer = ready.telemetry.as_ref().and_then(|last| last.pointer);
                let pointer = applied.hit_point.or(pending.input_pointer).or(previous_pointer);
                let telemetry = AgentDriveTelemetry {
                    pointer,
                    action_label: pending.action_label,
                    pressed: pending.pressed,
                    updated_millis: turn.now().nanos() / 1_000_000,
                };
                ready.telemetry = Some(telemetry.clone());
                if ready.activity.is_gpu_paused() {
                    turn.to(path::<Renderer>(())).send(&RunFrameOnce { frame: ready.frame })?;
                }

                EnvDriveReply::Applied { applied, telemetry }
            }
            Answered::No(why) => EnvDriveReply::Refused(text!("pinned screen did not answer input: {why:?}")),
        };
        turn.answer(pending.held, &reply)?;

        Ok(())
    }

    /// Unpins all screens, clears the `DrawList`, releases the offscreen GPU frame, and closes this host.
    #[tell]
    fn shutdown(&mut self, _: ShutdownEnvHost, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.cleanup_and_close(turn)
    }

    /// Removes any pinned screen that exited or trapped on its own, refreshes the `DrawList`, and notifies
    /// [`Environments`] so `ListEnvs` stays accurate.
    #[ended]
    fn screen_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let EnvHostPhase::Ready(ready) = &mut self.phase else {
            return Ok(());
        };

        if ready.board.remove_by_actor_id(ended.actor().id()).is_some() {
            turn.to(path::<Renderer>(())).send(&ready.board.draw_list())?;
            turn.to(ready.parent)
                .send(&EnvHostPinsSynced { branch_id: ready.branch_id, pins: ready.board.pin_specs() })?;
        }

        Ok(())
    }
}

impl EnvHost {
    /// Releases all GPU resources and answers any pending callers cleanly before closing the host actor.
    fn cleanup_and_close(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let previous = mem::replace(&mut self.phase, EnvHostPhase::Closing);
        match previous {
            EnvHostPhase::CreatingFrame { held, .. } => {
                turn.answer(held, &EnvHostSetupReply::Refused(text!("environment was closed before setup finished")))?;
            }
            EnvHostPhase::Ready(mut ready) => {
                for actor in ready.board.drain_actors() {
                    turn.to(actor).send(&Unpin)?;
                }
                turn.to(path::<Renderer>(())).send(&DrawList { entries: Vec::new() })?;
                turn.to(path::<Renderer>(())).send(&Release::Frame(ready.frame))?;

                for held in ready.inspecting.into_values() {
                    turn.answer(held, &EnvInspectReply::Refused(text!("environment closed")))?;
                }
                for pending in ready.driving.into_values() {
                    turn.answer(pending.held, &EnvDriveReply::Refused(text!("environment closed")))?;
                }
                if let Some(pending) = ready.resizing.take() {
                    turn.answer(pending.held, &EnvHostResizeReply::Refused(text!("environment closed")))?;
                }
            }
            EnvHostPhase::AwaitingSetup { .. } | EnvHostPhase::Closing => {}
        }

        turn.close();

        Ok(())
    }
}

/// Spawns one pinned screen onto `frame` using `origin` and constructs its [`EnvBoardPin`] entry.
fn spawn_board_pin(
    board: &mut EnvBoard,
    frame: FrameId,
    viewport: Viewport,
    spec: &EnvPinSpec,
    origin: Origin<'_>,
    turn: &mut Turn<'_, EnvHost>,
) -> Result<EnvBoardPin, Str> {
    let slot = board.allocate_slot();
    let pin_config = PinConfig { frame: Frame::Texture(frame), viewport, name: spec.name.clone() };
    let path = turn
        .path()
        .child(&PathSegment::new(spec.kind.clone(), &slot))
        .map_err(|_| env_refusal_text(&spec.kind, &Refused::TooDeep))?;
    let actor = turn
        .spawn_named_from::<SandboxScreen>(origin, &spec.kind, &slot, &pin_config)
        .map_err(|refused| env_refusal_text(&spec.kind, &refused))?;

    Ok(EnvBoardPin {
        name: spec.name.clone(),
        kind: spec.kind.clone(),
        layer: spec.layer,
        slot,
        actor,
        actor_id: actor.id(),
        path,
    })
}

/// Extracts `(FrameId, TextureId)` from `Renderer`'s answer to an offscreen `CreateFrame` ask.
fn extract_texture_frame(answered: Answered<Framed>) -> Result<(FrameId, TextureId), Str> {
    match answered {
        Answered::Yes(Framed::Texture { frame, texture }) => Ok((frame, texture)),
        Answered::Yes(Framed::Made(_)) => Err(text!("renderer returned an unexpected frame kind")),
        Answered::Yes(Framed::Refused(why)) => Err(text!("renderer refused offscreen frame: {why:?}")),
        Answered::No(why) => Err(text!("renderer did not answer CreateFrame: {why:?}")),
    }
}

/// Extracts the direct pointer coordinate (when explicitly supplied) and pressed flag from a [`SandboxAction`].
fn action_pointer_hint(action: &SandboxAction) -> (Option<Vec2>, bool) {
    match action {
        SandboxAction::ClickAt { at } => (Some(*at), true),
        SandboxAction::HoverAt { at } | SandboxAction::WheelAt { at, .. } => (Some(*at), false),
        SandboxAction::Drag { to, .. } => (Some(*to), true),
        SandboxAction::ClickPath { .. } | SandboxAction::ClickLabel { .. } => (None, true),
        SandboxAction::HoverPath { .. }
        | SandboxAction::HoverLabel { .. }
        | SandboxAction::Key { .. }
        | SandboxAction::TypeText { .. } => (None, false),
    }
}

/// Builds the offscreen `CreateFrame` spec matching window frames: `Main` (clearing with depth) followed by `Interface`
/// (preserving color, no depth) onto an `Rgba8Srgb` texture of `width_pixels` by `height_pixels`.
fn offscreen_frame(width_pixels: u32, height_pixels: u32) -> CreateFrame {
    let main = PassSpec::of::<Main>(Does::Draw {
        into: vec![Attachment::clear(Target::End)],
        depth: DepthUse::Write(Target::Texture(0)),
        reads: Vec::new(),
    });
    let interface = PassSpec::of::<Interface>(Does::Draw {
        into: vec![Attachment::keep(Target::End)],
        depth: DepthUse::Off,
        reads: Vec::new(),
    });
    let depth = TargetSpec { kind: TargetKind::Depth, size: TargetSize::Scaled(Scale::Full), samples: Samples::One };

    CreateFrame {
        ends: Ends::Texture {
            size: Size { width: width_pixels, height: height_pixels },
            format: TextureFormat::Rgba8Srgb,
        },
        targets: vec![depth],
        passes: vec![main, interface],
    }
}

/// Human-readable refusal when spawning `kind` inside an [`EnvHost`] fails.
fn env_refusal_text(kind: &KindName, refused: &Refused) -> Str {
    match refused {
        Refused::NoHead => text!("no code is published for `{kind}`: publish its module or stage an overlay"),
        Refused::NotMade => text!("the supplied module blob does not make actor kind `{kind}`"),
        Refused::Unplaced => {
            text!(
                "`{kind}` does not stand beneath `EnvHost` keyed by `u64`: declare `#[actor(parent = Anywhere, key = u64, ...)]`"
            )
        }
        Refused::Nonconforming => {
            text!(
                "`{kind}` does not handle the `SandboxScreen` protocol (`Resize`, `Unpin`, `InspectScreen`, `SandboxInput`)"
            )
        }
        Refused::Config => text!("`{kind}` is not configured by `PinConfig` (`aether.ui.pin_config`)"),
        Refused::Missing(root) => text!("`{kind}` depends on missing root `{root}`"),
        Refused::Incompatible(root) => text!("`{kind}` relies on a protocol that live root `{root}` does not keep"),
        Refused::Began(fault) => text!("`{kind}` failed in `begin`: {fault}"),
        other => text!("`{kind}` could not be pinned in an environment: {other:?}"),
    }
}

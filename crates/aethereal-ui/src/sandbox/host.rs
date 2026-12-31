//! Per-sandbox texture owner: one keyed child actor of [`UiSandbox`](super::UiSandbox) that owns a single offscreen
//! `Frame::Texture`, spawns its [`SandboxScreen`] child beneath it, submits a 1-entry `DrawList`, and cleans up all GPU
//! resources when closed or when the sandboxed screen exits.
//!
//! Because `Renderer` walks every `Frame::Texture` exclusively from its maker actor, giving each sandbox its own
//! [`SandboxHost`] guarantees zero draw-list cross-bleed across concurrent sandboxes and the live board.

use super::{SandboxScreen, UiSandbox, UiSandboxDriveReply, UiSandboxInspectReply};
use crate::{InspectScreen, PinConfig, PinName, SandboxInput, SandboxInputApplied, ScreenInspected, Unpin, Viewport};
use aethereal_actor::{Answered, Bytes, Ended, Fault, Held, Origin, ProtocolRef, Refused, Reply, Turn, actor, path};
use aethereal_data::{ActorPath, Bound, KindName, PathSegment, Plain, Str, text};
use aethereal_render::draw_list::{Area, DrawList, Entry};
use aethereal_render::frame::{
    Attachment, CreateFrame, DepthUse, Does, Ends, Frame, FrameId, Framed, PassSpec, Scale, Size, Target, TargetKind,
    TargetSpec,
};
use aethereal_render::pass::{Interface, Main};
use aethereal_render::shape::Samples;
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_render::{Release, Renderer};
use core::mem;
use std::collections::BTreeMap;

/// Where the sandboxed screen's guest code comes from.
#[derive(Debug, Bound)]
#[kind(name = "aether.ui.sandbox_origin")]
pub enum SandboxOrigin {
    /// Spawn from `Library`'s current published head for the kind.
    Head,
    /// Spawn locked to this unpromoted `.wasm` blob without touching live heads.
    Locked(Bytes),
}

/// Configuration handed to a newly spawned [`SandboxHost`].
#[derive(Debug, Bound)]
#[kind(name = "aether.ui.sandbox_host_config")]
pub struct SandboxHostConfig {
    pub kind: KindName,
    pub name: PinName,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub origin: SandboxOrigin,
}

/// Asks [`SandboxHost`] to create its offscreen `Frame::Texture` and spawn its sandboxed screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.setup_sandbox")]
pub struct SetupSandbox;

/// Reply to [`SetupSandbox`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.sandbox_setup_reply")]
pub enum SandboxSetupReply {
    Ready { frame: FrameId, texture: TextureId, actor: ActorPath },
    Refused(Str),
}

/// Tells [`SandboxHost`] to unpin its screen, release its offscreen frame, and close itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.shutdown_sandbox")]
pub struct ShutdownSandbox;

/// Context kept for the host's `CreateFrame` request to `Renderer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.sandbox_frame_creating")]
pub struct FrameCreating;

/// Context kept for forwarding `InspectScreen` to the sandboxed screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.sandbox_host_inspecting")]
pub struct HostInspecting {
    call: u64,
}

/// Context kept for forwarding `SandboxInput` to the sandboxed screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.sandbox_host_driving")]
pub struct HostDriving {
    call: u64,
}

/// Lifecycle state of one [`SandboxHost`].
#[derive(Bound)]
enum HostPhase {
    AwaitingSetup {
        config: SandboxHostConfig,
    },
    CreatingFrame {
        config: SandboxHostConfig,
        held: Held<SandboxSetupReply>,
    },
    Ready {
        frame: FrameId,
        screen: ProtocolRef<SandboxScreen>,
        inspecting: BTreeMap<u64, Held<UiSandboxInspectReply>>,
        driving: BTreeMap<u64, Held<UiSandboxDriveReply>>,
        next_call: u64,
    },
    Closing,
}

/// Keyed child of [`UiSandbox`] owning one offscreen `Frame::Texture` and one [`SandboxScreen`] child.
#[derive(Bound)]
#[kind(name = "aether.ui.sandbox_host")]
pub struct SandboxHost {
    phase: HostPhase,
}

#[actor(parent = UiSandbox, key = u64, depends(Renderer), spawns(SandboxScreen))]
impl SandboxHost {
    fn begin(config: SandboxHostConfig) -> Result<Self, Fault> {
        Ok(Self { phase: HostPhase::AwaitingSetup { config } })
    }

    /// Creates the offscreen texture frame and spawns the sandboxed screen once `Renderer` returns its ids.
    #[request]
    fn setup(&mut self, _: SetupSandbox, turn: &mut Turn<'_, Self>) -> Result<Reply<SandboxSetupReply>, Fault> {
        let HostPhase::AwaitingSetup { config } = mem::replace(&mut self.phase, HostPhase::Closing) else {
            return Ok(Reply::Now(SandboxSetupReply::Refused(text!("sandbox host is already initialized"))));
        };

        let create = offscreen_frame(config.width, config.height);
        let (held, later) = turn.hold();
        turn.to(path::<Renderer>(())).ask(&create, &FrameCreating)?;
        self.phase = HostPhase::CreatingFrame { config, held };

        Ok(Reply::Later(later))
    }

    /// Receives the created offscreen `Frame::Texture`, spawns the sandboxed screen, and submits its draw list.
    #[answer]
    fn frame_created(
        &mut self,
        (answered, _): (Answered<Framed>, FrameCreating),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let HostPhase::CreatingFrame { config, held } = mem::replace(&mut self.phase, HostPhase::Closing) else {
            return Ok(());
        };

        let (frame, texture) = match answered {
            Answered::Yes(Framed::Texture { frame, texture }) => (frame, texture),
            Answered::Yes(Framed::Made(_)) => {
                turn.answer(held, &SandboxSetupReply::Refused(text!("renderer returned an unexpected frame kind")))?;
                turn.close();

                return Ok(());
            }
            Answered::Yes(Framed::Refused(why)) => {
                turn.answer(held, &SandboxSetupReply::Refused(text!("renderer refused offscreen frame: {why:?}")))?;
                turn.close();

                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(held, &SandboxSetupReply::Refused(text!("renderer did not answer CreateFrame: {why:?}")))?;
                turn.close();

                return Ok(());
            }
        };

        let slot = 0_u64;
        let viewport = Viewport::window(config.width, config.height, config.scale);
        let pin_config = PinConfig { frame: Frame::Texture(frame), viewport, name: config.name };
        let origin = match &config.origin {
            SandboxOrigin::Head => Origin::Head,
            SandboxOrigin::Locked(blob) => Origin::Locked(blob),
        };
        let spawned = turn.spawn_named_from::<SandboxScreen>(origin, &config.kind, &slot, &pin_config);
        let screen = match spawned {
            Ok(screen) => screen,
            Err(refused) => {
                turn.to(path::<Renderer>(())).send(&Release::Frame(frame))?;
                let why = sandbox_refusal_text(&config.kind, &refused);
                turn.answer(held, &SandboxSetupReply::Refused(why))?;
                turn.close();

                return Ok(());
            }
        };

        let segment = PathSegment::new(config.kind.clone(), &slot);
        let Ok(actor_path) = turn.path().child(&segment) else {
            turn.to(screen).send(&Unpin)?;
            turn.to(path::<Renderer>(())).send(&Release::Frame(frame))?;
            turn.answer(held, &SandboxSetupReply::Refused(sandbox_refusal_text(&config.kind, &Refused::TooDeep)))?;
            turn.close();

            return Ok(());
        };

        turn.watch(screen);
        let list = DrawList { entries: vec![Entry::call_named(&config.kind, &slot, Area::WINDOW)] };
        turn.to(path::<Renderer>(())).send(&list)?;
        turn.answer(held, &SandboxSetupReply::Ready { frame, texture, actor: actor_path })?;

        self.phase =
            HostPhase::Ready { frame, screen, inspecting: BTreeMap::new(), driving: BTreeMap::new(), next_call: 0 };

        Ok(())
    }

    /// Forwards an inspection request to the sandboxed screen.
    #[request]
    fn inspect(
        &mut self,
        request: InspectScreen,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<UiSandboxInspectReply>, Fault> {
        let HostPhase::Ready { screen, inspecting, next_call, .. } = &mut self.phase else {
            return Ok(Reply::Now(UiSandboxInspectReply::Refused(text!("sandbox is not ready"))));
        };

        let call = *next_call;
        *next_call += 1;
        let (held, later) = turn.hold();
        turn.to(*screen).ask(&request, &HostInspecting { call })?;
        inspecting.insert(call, held);

        Ok(Reply::Later(later))
    }

    /// Relays the sandboxed screen's inspection reply back to [`UiSandbox`].
    #[answer]
    fn inspected(
        &mut self,
        (answered, HostInspecting { call }): (Answered<ScreenInspected>, HostInspecting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let HostPhase::Ready { inspecting, .. } = &mut self.phase else {
            return Ok(());
        };
        let Some(held) = inspecting.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(snapshot) => UiSandboxInspectReply::Inspected(snapshot),
            Answered::No(why) => {
                UiSandboxInspectReply::Refused(text!("sandboxed screen did not answer inspect: {why:?}"))
            }
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Forwards a synthetic sandbox input request to the sandboxed screen.
    #[request]
    fn drive(&mut self, request: SandboxInput, turn: &mut Turn<'_, Self>) -> Result<Reply<UiSandboxDriveReply>, Fault> {
        let HostPhase::Ready { screen, driving, next_call, .. } = &mut self.phase else {
            return Ok(Reply::Now(UiSandboxDriveReply::Refused(text!("sandbox is not ready"))));
        };

        let call = *next_call;
        *next_call += 1;
        let (held, later) = turn.hold();
        turn.to(*screen).ask(&request, &HostDriving { call })?;
        driving.insert(call, held);

        Ok(Reply::Later(later))
    }

    /// Relays the sandboxed screen's input reply back to [`UiSandbox`].
    #[answer]
    fn driven(
        &mut self,
        (answered, HostDriving { call }): (Answered<SandboxInputApplied>, HostDriving),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let HostPhase::Ready { driving, .. } = &mut self.phase else {
            return Ok(());
        };
        let Some(held) = driving.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(applied) => UiSandboxDriveReply::Applied(applied),
            Answered::No(why) => UiSandboxDriveReply::Refused(text!("sandboxed screen did not answer input: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Unpins the screen, clears its draw list, releases the offscreen frame, and closes this host.
    #[tell]
    fn shutdown(&mut self, _: ShutdownSandbox, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.cleanup_and_close(true, turn)
    }

    /// Releases GPU resources and closes this host if the sandboxed screen exits or traps on its own.
    #[ended]
    fn screen_ended(&mut self, _: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.cleanup_and_close(false, turn)
    }
}

impl SandboxHost {
    /// Cleans up pending callers, GPU draw list, and offscreen frame before closing the host actor.
    fn cleanup_and_close(&mut self, unpin_screen: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let previous = mem::replace(&mut self.phase, HostPhase::Closing);
        match previous {
            HostPhase::CreatingFrame { held, .. } => {
                turn.answer(held, &SandboxSetupReply::Refused(text!("sandbox was closed before setup finished")))?;
            }
            HostPhase::Ready { frame, screen, inspecting, driving, .. } => {
                if unpin_screen {
                    turn.to(screen).send(&Unpin)?;
                }
                turn.to(path::<Renderer>(())).send(&DrawList { entries: Vec::new() })?;
                turn.to(path::<Renderer>(())).send(&Release::Frame(frame))?;

                for held in inspecting.into_values() {
                    turn.answer(held, &UiSandboxInspectReply::Refused(text!("sandbox closed")))?;
                }
                for held in driving.into_values() {
                    turn.answer(held, &UiSandboxDriveReply::Refused(text!("sandbox closed")))?;
                }
            }
            HostPhase::AwaitingSetup { .. } | HostPhase::Closing => {}
        }
        turn.close();

        Ok(())
    }
}

/// Builds the offscreen `CreateFrame` spec matching window frames: `Main` (clearing with depth) followed by `Interface`
/// (preserving color, no depth) onto an `Rgba8Srgb` texture of `width` by `height` pixels.
fn offscreen_frame(width: u32, height: u32) -> CreateFrame {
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
    let depth = TargetSpec {
        kind: TargetKind::Depth,
        size: aethereal_render::frame::TargetSize::Scaled(Scale::Full),
        samples: Samples::One,
    };

    CreateFrame {
        ends: Ends::Texture { size: Size { width, height }, format: TextureFormat::Rgba8Srgb },
        targets: vec![depth],
        passes: vec![main, interface],
    }
}

/// Human-readable refusal when spawning `kind` inside a [`SandboxHost`] fails.
fn sandbox_refusal_text(kind: &KindName, refused: &Refused) -> Str {
    match refused {
        Refused::NoHead => text!("no code is published for `{kind}`: publish its module or pass an unpromoted blob"),
        Refused::NotMade => text!("the supplied module blob does not make actor kind `{kind}`"),
        Refused::Unplaced => {
            text!(
                "`{kind}` does not stand beneath `SandboxHost` keyed by `u64`: declare `#[actor(parent = Anywhere, key = u64, ...)]`"
            )
        }
        Refused::Nonconforming => {
            text!(
                "`{kind}` does not handle the `SandboxScreen` protocol (`Resize`, `Unpin`, `InspectScreen`, `SandboxInput`)"
            )
        }
        Refused::Config => text!("`{kind}` is not configured by `PinConfig` (`aether.ui.pin_config`)"),
        Refused::Missing(root) => text!("`{kind}` depends on missing root `{root}`"),
        Refused::Incompatible(root) => {
            text!("`{kind}` relies on a protocol that live root `{root}` does not keep")
        }
        Refused::Began(fault) => text!("`{kind}` failed in `begin`: {fault}"),
        other => text!("`{kind}` could not be opened in a sandbox: {other:?}"),
    }
}

//! The [`UiSandbox`] root actor: enforces the offscreen sandbox VRAM budget, stages unpromoted `.wasm` blobs via
//! `Library::StageBytes`, manages per-sandbox [`SandboxHost`] children, and captures offscreen textures to PNG via
//! `aethereal-render`'s [`PngEncoder`].

use super::{
    CaptureUiSandbox, CloseUiSandbox, DEFAULT_SANDBOX_HEIGHT, DEFAULT_SANDBOX_SCALE, DEFAULT_SANDBOX_WIDTH,
    DriveUiSandbox, InspectUiSandbox, ListUiSandboxes, MAX_SANDBOX_DIMENSION, OpenUiSandbox, OpenUiSandboxBlob,
    SandboxHost, SandboxHostConfig, SandboxInfo, SandboxOrigin, SandboxSetupReply, SetupSandbox, ShutdownSandbox,
    UiSandboxCaptureReply, UiSandboxDriveReply, UiSandboxInspectReply, UiSandboxList, UiSandboxReply, UiSandboxTools,
    UiSandboxToolsConfig,
};
use crate::{InspectScreen, PinName, SandboxInput};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Bytes, Ended, Fault, Held, Level, Reply, Spawn, Turn, actor, path,
};
use aethereal_data::{ActorId, ActorPath, Bound, KeyName, Kind, KindName, Plain, Str, text};
use aethereal_library::{BytesStaged, Library, StageBytes};
use aethereal_render::readback::{Pixels, ReadBack, Readable};
use aethereal_render::texture::TextureId;
use aethereal_render::{
    Crop, Encode, Encoded, PngEncoder, PngEncoderConfig, Renderer, capture_image, crop_or_whole, is_shown,
    longest_or_frame, unread,
};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{Offer, Offered, Tools, Unlisted};
use std::collections::BTreeMap;

/// Default maximum number of concurrent offscreen sandboxes permitted before new opens are refused.
pub const DEFAULT_MAX_SANDBOXES: u32 = 4;

/// Configuration for [`UiSandbox`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.ui_sandbox_config")]
pub struct UiSandboxConfig {
    pub max_sandboxes: u32,
}

impl Default for UiSandboxConfig {
    fn default() -> Self {
        Self { max_sandboxes: DEFAULT_MAX_SANDBOXES }
    }
}

/// Context kept for offering [`UiSandboxTools`] to `Tools`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.sandbox_offering")]
pub struct SandboxOffering;

/// Context kept while staging an unpromoted `.wasm` blob via `Library::StageBytes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.sandbox_staging")]
pub struct StagingContext {
    sandbox_id: u64,
}

/// Context kept while waiting for a [`SandboxHost`] to finish creating its frame and spawning its screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.sandbox_setting_up")]
pub struct SettingUpContext {
    sandbox_id: u64,
}

/// Context kept while forwarding an inspect call to a [`SandboxHost`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.sandbox_inspecting")]
pub struct ManagerInspecting {
    call: u64,
}

/// Context kept while forwarding a synthetic input call to a [`SandboxHost`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.sandbox_driving")]
pub struct ManagerDriving {
    call: u64,
}

/// Context kept while reading back a sandbox's offscreen texture from `Renderer`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.sandbox_reading")]
pub struct CaptureReading {
    call: u64,
}

/// Context kept while encoding a sandbox capture via `PngEncoder`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.sandbox_encoding")]
pub struct CaptureEncoding {
    call: u64,
}

/// Validated viewport and metadata for opening one sandbox.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.sandbox_open_spec")]
struct OpenSpec {
    kind: KindName,
    name: PinName,
    width: u32,
    height: u32,
    scale: f32,
    locked_blob: bool,
}

/// State of an in-flight `Library::StageBytes` call for an unpromoted `.wasm` sandbox.
#[derive(Bound)]
struct PendingStage {
    held: Held<UiSandboxReply>,
    spec: OpenSpec,
    module: Bytes,
}

/// State of an in-flight `SandboxHost::SetupSandbox` call.
#[derive(Bound)]
struct PendingOpen {
    held: Held<UiSandboxReply>,
    spec: OpenSpec,
    host: ActorRef<SandboxHost>,
    host_id: ActorId,
}

/// One live offscreen sandbox tracked by [`UiSandbox`].
#[derive(Bound)]
struct LiveSandbox {
    sandbox_id: u64,
    name: PinName,
    kind: KindName,
    width: u32,
    height: u32,
    scale: f32,
    locked_blob: bool,
    host: ActorRef<SandboxHost>,
    host_id: ActorId,
    texture: TextureId,
    actor: ActorPath,
}

impl LiveSandbox {
    fn info(&self) -> SandboxInfo {
        SandboxInfo {
            sandbox_id: self.sandbox_id,
            name: self.name.clone(),
            kind: self.kind.clone(),
            width: self.width,
            height: self.height,
            scale: self.scale,
            locked_blob: self.locked_blob,
            actor: self.actor.clone(),
        }
    }
}

/// An in-flight GPU texture readback for [`CaptureUiSandbox`].
#[derive(Bound)]
struct PendingCapture {
    held: Held<UiSandboxCaptureReply>,
    crop: Crop,
    longest: u32,
}

/// An in-flight PNG encode for [`CaptureUiSandbox`].
#[derive(Bound)]
struct PendingEncode {
    held: Held<UiSandboxCaptureReply>,
    text: Str,
}

/// Bootstraps [`UiSandbox`] with the default VRAM cap; requires no OS window so it works headlessly too.
impl<H: Host> Bootstrap<H> for UiSandbox {
    const SECTION: &'static str = "ui_sandbox";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), UiSandboxConfig::default())?;

        Ok(())
    }
}

/// Root actor managing isolated offscreen UI sandboxes (`Frame::Texture`), enforcing a VRAM slot cap, and serving
/// sandbox MCP tools through [`UiSandboxTools`].
#[derive(Bound)]
#[kind(name = "aether.ui.ui_sandbox")]
pub struct UiSandbox {
    max_sandboxes: u32,
    sandboxes: BTreeMap<u64, LiveSandbox>,
    staging: BTreeMap<u64, PendingStage>,
    opening: BTreeMap<u64, PendingOpen>,
    inspecting: BTreeMap<u64, Held<UiSandboxInspectReply>>,
    driving: BTreeMap<u64, Held<UiSandboxDriveReply>>,
    capturing: BTreeMap<u64, PendingCapture>,
    encoding: BTreeMap<u64, PendingEncode>,
    next_sandbox_id: u64,
    next_call: u64,
}

#[actor(depends(Renderer, Tools, Library), spawns(SandboxHost, UiSandboxTools, PngEncoder))]
impl UiSandbox {
    fn begin(config: UiSandboxConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let sandbox = turn.me().protocol();
        let Ok(worker) = turn.spawn::<UiSandboxTools>(&(), UiSandboxToolsConfig { sandbox }) else {
            return Err(Fault::new(&Unlisted::Unspawned(Str::copy_str(UiSandboxTools::NAME.as_str())))?);
        };
        let offer = Offer { tools: UiSandboxTools::sheets(), worker: UiSandboxTools::worker(worker) };
        turn.to(path::<Tools>(())).ask(&offer, &SandboxOffering)?;

        Ok(Self {
            max_sandboxes: config.max_sandboxes.max(1),
            sandboxes: BTreeMap::new(),
            staging: BTreeMap::new(),
            opening: BTreeMap::new(),
            inspecting: BTreeMap::new(),
            driving: BTreeMap::new(),
            capturing: BTreeMap::new(),
            encoding: BTreeMap::new(),
            next_sandbox_id: 1,
            next_call: 0,
        })
    }

    /// Logs if `Tools` rejected our tool offer.
    #[answer]
    fn offered(
        &mut self,
        (answered, _): (Answered<Offered>, SandboxOffering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Offered::Yes) => {}
            Answered::Yes(other) => {
                turn.log(Level::Error, format_args!("UiSandbox tools were refused: {other:?}"));
            }
            Answered::No(why) => {
                turn.log(Level::Error, format_args!("Tools did not answer UiSandbox offer: {why:?}"));
            }
        }

        Ok(())
    }

    /// Opens an offscreen sandbox from `Library`'s current published head for `request.kind`.
    #[request]
    fn open_sandbox(
        &mut self,
        request: OpenUiSandbox,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<UiSandboxReply>, Fault> {
        if let Err(why) = self.check_capacity() {
            return Ok(Reply::Now(UiSandboxReply::Refused(why)));
        }

        let sandbox_id = self.allocate_sandbox_id();
        let spec = match validate_open_spec(
            sandbox_id,
            request.kind,
            request.width,
            request.height,
            request.scale,
            request.name,
            false,
        ) {
            Ok(spec) => spec,
            Err(why) => return Ok(Reply::Now(UiSandboxReply::Refused(why))),
        };

        let (held, later) = turn.hold();
        self.spawn_host(sandbox_id, spec, SandboxOrigin::Head, held, turn)?;

        Ok(Reply::Later(later))
    }

    /// Opens an offscreen sandbox from an unpromoted `.wasm` module blob without touching any live head.
    #[request]
    fn open_sandbox_blob(
        &mut self,
        request: OpenUiSandboxBlob,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<UiSandboxReply>, Fault> {
        if let Err(why) = self.check_capacity() {
            return Ok(Reply::Now(UiSandboxReply::Refused(why)));
        }

        let sandbox_id = self.allocate_sandbox_id();
        let spec = match validate_open_spec(
            sandbox_id,
            request.kind,
            request.width,
            request.height,
            request.scale,
            request.name,
            true,
        ) {
            Ok(spec) => spec,
            Err(why) => return Ok(Reply::Now(UiSandboxReply::Refused(why))),
        };

        let (held, later) = turn.hold();
        turn.to(path::<Library>(()))
            .ask(&StageBytes { module: request.module.clone() }, &StagingContext { sandbox_id })?;
        self.staging.insert(sandbox_id, PendingStage { held, spec, module: request.module });

        Ok(Reply::Later(later))
    }

    /// Receives `Library::StageBytes` completion and spawns the locked-blob [`SandboxHost`].
    #[answer]
    fn staged(
        &mut self,
        (answered, StagingContext { sandbox_id }): (Answered<BytesStaged>, StagingContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingStage { held, spec, module }) = self.staging.remove(&sandbox_id) else {
            return Ok(());
        };

        match answered {
            Answered::Yes(BytesStaged::Staged { kinds }) => {
                if !kinds.contains(&spec.kind) {
                    let why = text!("staged module does not make `{}` (made: {:?})", spec.kind, kinds);
                    turn.answer(held, &UiSandboxReply::Refused(why))?;

                    return Ok(());
                }
                self.spawn_host(sandbox_id, spec, SandboxOrigin::Locked(module), held, turn)
            }
            Answered::Yes(BytesStaged::Unfit) => {
                turn.answer(held, &UiSandboxReply::Refused(text!("staged module was refused by the guests host")))?;

                Ok(())
            }
            Answered::Yes(BytesStaged::MakesNothing) => {
                turn.answer(held, &UiSandboxReply::Refused(text!("staged module makes no actor types")))?;

                Ok(())
            }
            Answered::Yes(BytesStaged::Unopened) => {
                turn.answer(held, &UiSandboxReply::Refused(text!("library is not open yet")))?;

                Ok(())
            }
            Answered::No(why) => {
                turn.answer(held, &UiSandboxReply::Refused(text!("library did not answer StageBytes: {why:?}")))?;

                Ok(())
            }
        }
    }

    /// Receives [`SetupSandbox`] completion from [`SandboxHost`] and records the live sandbox.
    #[answer]
    fn host_setup(
        &mut self,
        (answered, SettingUpContext { sandbox_id }): (Answered<SandboxSetupReply>, SettingUpContext),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingOpen { held, spec, host, host_id }) = self.opening.remove(&sandbox_id) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(SandboxSetupReply::Ready { texture, actor, .. }) => {
                let live = LiveSandbox {
                    sandbox_id,
                    name: spec.name,
                    kind: spec.kind,
                    width: spec.width,
                    height: spec.height,
                    scale: spec.scale,
                    locked_blob: spec.locked_blob,
                    host,
                    host_id,
                    texture,
                    actor,
                };
                let info = live.info();
                self.sandboxes.insert(sandbox_id, live);

                UiSandboxReply::Opened(info)
            }
            Answered::Yes(SandboxSetupReply::Refused(why)) => UiSandboxReply::Refused(why),
            Answered::No(why) => UiSandboxReply::Refused(text!("sandbox host did not answer setup: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Inspects a live sandbox's widget tree and deterministic UX findings.
    #[request]
    fn inspect_sandbox(
        &mut self,
        request: InspectUiSandbox,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<UiSandboxInspectReply>, Fault> {
        let Some(host) = self.sandboxes.get(&request.sandbox_id).map(|live| live.host) else {
            return Ok(Reply::Now(UiSandboxInspectReply::Refused(text!(
                "no UI sandbox with id {}",
                request.sandbox_id
            ))));
        };

        let call = self.allocate_call();
        let (held, later) = turn.hold();
        let inspect = InspectScreen {
            focus_path: request.focus_path,
            include_non_interactive: request.include_non_interactive.unwrap_or(true),
        };
        turn.to(host).ask(&inspect, &ManagerInspecting { call })?;
        self.inspecting.insert(call, held);

        Ok(Reply::Later(later))
    }

    /// Relays an inspection reply from [`SandboxHost`].
    #[answer]
    fn inspected(
        &mut self,
        (answered, ManagerInspecting { call }): (Answered<UiSandboxInspectReply>, ManagerInspecting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.inspecting.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(reply) => reply,
            Answered::No(why) => UiSandboxInspectReply::Refused(text!("sandbox host did not answer inspect: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Sends synthetic input into a live sandbox.
    #[request]
    fn drive_sandbox(
        &mut self,
        request: DriveUiSandbox,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<UiSandboxDriveReply>, Fault> {
        let Some(host) = self.sandboxes.get(&request.sandbox_id).map(|live| live.host) else {
            return Ok(Reply::Now(UiSandboxDriveReply::Refused(text!("no UI sandbox with id {}", request.sandbox_id))));
        };

        let call = self.allocate_call();
        let (held, later) = turn.hold();
        let input = SandboxInput { action: request.action };
        turn.to(host).ask(&input, &ManagerDriving { call })?;
        self.driving.insert(call, held);

        Ok(Reply::Later(later))
    }

    /// Relays a synthetic input reply from [`SandboxHost`].
    #[answer]
    fn driven(
        &mut self,
        (answered, ManagerDriving { call }): (Answered<UiSandboxDriveReply>, ManagerDriving),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.driving.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(reply) => reply,
            Answered::No(why) => UiSandboxDriveReply::Refused(text!("sandbox host did not answer input: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Captures a live sandbox's offscreen GPU texture as a PNG image.
    #[request]
    fn capture_sandbox(
        &mut self,
        request: CaptureUiSandbox,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<UiSandboxCaptureReply>, Fault> {
        let Some(texture) = self.sandboxes.get(&request.sandbox_id).map(|live| live.texture) else {
            return Ok(Reply::Now(UiSandboxCaptureReply::Refused(text!(
                "no UI sandbox with id {}",
                request.sandbox_id
            ))));
        };

        let longest = longest_or_frame(request.longest);
        if longest == 0 {
            return Ok(Reply::Now(UiSandboxCaptureReply::Refused(text!("`longest` must be at least 1"))));
        }

        let call = self.allocate_call();
        let (held, later) = turn.hold();
        let crop = crop_or_whole(request.crop);
        turn.to(path::<Renderer>(())).ask(&ReadBack { of: Readable::Texture(texture) }, &CaptureReading { call })?;
        self.capturing.insert(call, PendingCapture { held, crop, longest });

        Ok(Reply::Later(later))
    }

    /// Receives GPU texture pixels from `Renderer` and spawns [`PngEncoder`] off the step thread.
    #[answer]
    fn pixels_read(
        &mut self,
        (answered, CaptureReading { call }): (Answered<Pixels>, CaptureReading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingCapture { held, crop, longest }) = self.capturing.remove(&call) else {
            return Ok(());
        };

        let (width, height, format, pixels) = match answered {
            Answered::Yes(Pixels::Read { width, height, format, pixels }) => (width, height, format, pixels),
            Answered::Yes(Pixels::Refused(why)) => {
                turn.answer(held, &UiSandboxCaptureReply::Refused(Str::from_static(unread(why))))?;

                return Ok(());
            }
            Answered::No(why) => {
                turn.answer(held, &UiSandboxCaptureReply::Refused(text!("renderer did not answer ReadBack: {why:?}")))?;

                return Ok(());
            }
        };

        if !is_shown(format) {
            turn.answer(
                held,
                &UiSandboxCaptureReply::Refused(text!("sandbox texture format cannot be encoded as PNG")),
            )?;

            return Ok(());
        }

        let region = crop.region(width, height);
        if !region.within(width, height) {
            let outside = text!("crop is outside sandbox frame {width}x{height}");
            turn.answer(held, &UiSandboxCaptureReply::Refused(outside))?;

            return Ok(());
        }

        let (sent_width, sent_height) = capture_image::sent_size(region.width, region.height, longest);
        let encode = Encode { pixels, frame_width: width, region, width: sent_width, height: sent_height };
        let Ok(encoder) = turn.spawn::<PngEncoder>(&call, PngEncoderConfig) else {
            turn.answer(held, &UiSandboxCaptureReply::Refused(text!("frame PNG encoder could not start")))?;

            return Ok(());
        };

        turn.to(encoder).ask(&encode, &CaptureEncoding { call })?;
        let text = capture_summary(width, height, crop, sent_width, sent_height);
        self.encoding.insert(call, PendingEncode { held, text });

        Ok(())
    }

    /// Receives the encoded PNG blob from [`PngEncoder`] and answers the caller.
    #[answer]
    fn pixels_encoded(
        &mut self,
        (answered, CaptureEncoding { call }): (Answered<Encoded>, CaptureEncoding),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingEncode { held, text }) = self.encoding.remove(&call) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::Yes(Encoded { png }) => UiSandboxCaptureReply::Image { png, text },
            Answered::No(_) => UiSandboxCaptureReply::Refused(text!("sandbox frame could not be encoded as PNG")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Closes a live sandbox and frees its VRAM slot.
    #[request]
    fn close_sandbox(
        &mut self,
        CloseUiSandbox { sandbox_id }: CloseUiSandbox,
        turn: &mut Turn<'_, Self>,
    ) -> Result<UiSandboxReply, Fault> {
        let Some(live) = self.sandboxes.remove(&sandbox_id) else {
            return Ok(UiSandboxReply::Refused(text!("no UI sandbox with id {sandbox_id}")));
        };

        turn.to(live.host).send(&ShutdownSandbox)?;

        Ok(UiSandboxReply::Closed)
    }

    /// Lists all live offscreen sandboxes in ascending id order.
    #[request]
    fn list_sandboxes(&mut self, _: ListUiSandboxes) -> Result<UiSandboxList, Fault> {
        let sandboxes = self.sandboxes.values().map(LiveSandbox::info).collect();

        Ok(UiSandboxList { max_sandboxes: self.max_sandboxes, sandboxes })
    }

    /// Reclaims a sandbox slot if its [`SandboxHost`] ended unexpectedly (e.g. its screen trapped or closed itself).
    #[ended]
    fn host_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let ended_id = ended.actor().id();
        let live_id = self.sandboxes.iter().find_map(|(&id, live)| (live.host_id == ended_id).then_some(id));
        if let Some(id) = live_id {
            self.sandboxes.remove(&id);
        }

        let opening_id = self.opening.iter().find_map(|(&id, pending)| (pending.host_id == ended_id).then_some(id));
        if let Some(id) = opening_id {
            if let Some(pending) = self.opening.remove(&id) {
                turn.answer(pending.held, &UiSandboxReply::Refused(text!("sandbox host ended during setup")))?;
            }
        }

        Ok(())
    }
}

impl UiSandbox {
    fn check_capacity(&self) -> Result<(), Str> {
        let active = self.sandboxes.len() + self.staging.len() + self.opening.len();
        if active >= self.max_sandboxes as usize {
            return Err(text!(
                "sandbox limit reached ({active}/{} active); close an existing sandbox before opening another",
                self.max_sandboxes
            ));
        }

        Ok(())
    }

    fn allocate_sandbox_id(&mut self) -> u64 {
        let id = self.next_sandbox_id;
        self.next_sandbox_id += 1;

        id
    }

    fn allocate_call(&mut self) -> u64 {
        let call = self.next_call;
        self.next_call += 1;

        call
    }

    fn spawn_host(
        &mut self,
        sandbox_id: u64,
        spec: OpenSpec,
        origin: SandboxOrigin,
        held: Held<UiSandboxReply>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let host_config = SandboxHostConfig {
            kind: spec.kind.clone(),
            name: spec.name.clone(),
            width: spec.width,
            height: spec.height,
            scale: spec.scale,
            origin,
        };
        let host = match turn.spawn::<SandboxHost>(&sandbox_id, host_config) {
            Ok(host) => host,
            Err(refused) => {
                turn.answer(held, &UiSandboxReply::Refused(text!("could not spawn sandbox host: {refused:?}")))?;

                return Ok(());
            }
        };

        turn.watch(host);
        turn.to(host).ask(&SetupSandbox, &SettingUpContext { sandbox_id })?;
        self.opening.insert(sandbox_id, PendingOpen { held, spec, host, host_id: host.id() });

        Ok(())
    }
}

/// Validates requested sandbox dimensions, UI scale, and default pin name.
fn validate_open_spec(
    sandbox_id: u64,
    kind: KindName,
    width: Option<u32>,
    height: Option<u32>,
    scale: Option<f32>,
    name: Option<PinName>,
    locked_blob: bool,
) -> Result<OpenSpec, Str> {
    let width = width.unwrap_or(DEFAULT_SANDBOX_WIDTH);
    let height = height.unwrap_or(DEFAULT_SANDBOX_HEIGHT);
    let scale = scale.unwrap_or(DEFAULT_SANDBOX_SCALE);

    let valid_width = (1..=MAX_SANDBOX_DIMENSION).contains(&width);
    let valid_height = (1..=MAX_SANDBOX_DIMENSION).contains(&height);
    if !valid_width || !valid_height {
        return Err(text!("sandbox dimensions {width}x{height} out of bounds (1..={MAX_SANDBOX_DIMENSION} pixels)"));
    }
    if !scale.is_finite() || scale <= 0.0 || scale > 8.0 {
        return Err(text!("sandbox scale {scale} must be finite and within (0.0, 8.0]"));
    }

    let name = if let Some(name) = name {
        name
    } else {
        let label = format!("sandbox-{sandbox_id}");
        let Some(key) = KeyName::parse(&label) else {
            return Err(text!("invalid generated sandbox name `{label}`"));
        };
        PinName::of(key)
    };

    Ok(OpenSpec { kind, name, width, height, scale, locked_blob })
}

/// Summary caption returned alongside a captured sandbox PNG image.
fn capture_summary(frame_width: u32, frame_height: u32, crop: Crop, sent_width: u32, sent_height: u32) -> Str {
    match crop {
        Crop::Whole => text!("sandbox {frame_width}x{frame_height}, crop whole, image {sent_width}x{sent_height}"),
        Crop::Region { x, y, width, height } => text!(
            "sandbox {frame_width}x{frame_height}, crop {width}x{height} at {x},{y}, image {sent_width}x{sent_height}"
        ),
    }
}

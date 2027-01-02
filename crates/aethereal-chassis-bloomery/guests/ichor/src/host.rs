//! Shared stage lifecycle, baker reconnection, bundle directory reading, viewport driving, and semantic `probe_pin`
//! host shared by all 6 Ichor asset viewers.

use crate::state::{
    AuthoredGround, BakerLink, BundlePlace, BundleReads, CameraFraming, GroundAsk, INITIAL_STAGE_SIZE, ListingBundle,
    OpenedPath, PIN_PICK_DEADLINE_MILLIS, PREVIEW_DETAIL, PREVIEW_ENTITY, PendingPinProbe, PinPickCtx,
    ReadingBundleFile, RenderStage, SavedViewState, StageDispatch, StageEnter, StageEntity, StageLeave, ViewportRect,
    apply_pick_to_pin_context, effective_bounds, format_pin_uv, format_uv, stage_fault, studio_palette,
    viewport_key_path,
};
use aethereal_actor::{
    Actor, Answer, Answered, Beginning, Bytes, Conforms, DependsOn, DependsOnProtocol, Ended, Fault, ListsChild, On,
    Prepare, Receives, Reply, Spawn, Tick, Turn, path, path_as,
};
use aethereal_bloomery_stage::{
    OpenReason, OpenTarget, PinContext, ProbePin, ProbePinReply, Stage as BloomeryStage, StageRect, ViewerActor,
    ViewerGuest, Viewers, stage,
};
use aethereal_data::{Bound, Str, text};
use aethereal_files::{EntriesListed, FileRead, Files, ListEntries, ReadFile};
use aethereal_ichor_mesh::{BakerDaemon, Baking};
use aethereal_ichor_render::{
    BakerSource, Enter, Entered, Grounded, Leave, Left, Look, Material, Output, Pick, Picked, Replace, Replaced,
    SetBaker, SetGround, Stage as IchorStage, StageConfig, StageTarget, StorybookMood, Subject,
};
use aethereal_ichor_sdf::RigidPose;
use aethereal_ichor_viewer::driver::send_with_ground;
use aethereal_ichor_viewer::{
    AssetStatus, Fitting, StageCommand, ViewerControls, ViewerState, Viewport as IchorViewport,
};
use aethereal_lattice::palette::Palette;
use aethereal_math::{Aabb, Vec2};
use aethereal_render::Renderer;
use aethereal_render::frame::Shaped;
use aethereal_render::pass::Interface;
use aethereal_render::texture::TextureFormat;
use aethereal_ui::prelude::*;
use aethereal_ui::screen::Shaping;
use core::mem;
use core::time::Duration;
use std::collections::BTreeMap;

/// Shared state and lifecycle host embedded by every Ichor asset viewer actor.
#[derive(Bound)]
#[kind(name = "bloomery.ichor.stage_host")]
pub struct StageHost {
    pub stage: RenderStage,
    pub baker: BakerLink,
    pub palette: Palette,
    pub active: bool,
    pub dark: bool,
    pub stage_entity: StageEntity,
    pub camera_framing: CameraFraming,
    pub generation: u64,
    pub current_path: OpenedPath,
    pub bundle: BundleReads,
    pub rect: ViewportRect,
    pub bounds: Aabb,
    pub pending_picks: Vec<PendingPinProbe>,
    pub next_pick_id: u64,
}

impl StageHost {
    /// Initializes a [`Screen`], [`IchorViewport`], shared [`BakerDaemon`] watch, child [`IchorStage`], and viewer
    /// subscription for any Ichor stage actor.
    pub fn begin<A, R, B, V, S>(
        config: PinConfig,
        controls: ViewerControls,
        turn: &mut Beginning<'_, A>,
    ) -> Result<(Screen, IchorViewport, Self), Fault>
    where
        A: Actor
            + BloomeryStage
            + Conforms<ViewerActor>
            + Receives<On<Tick>>
            + Receives<On<Prepare>>
            + Receives<Ended>
            + Receives<Answer<Shaped, Shaping>>
            + DependsOn<Renderer, R>
            + DependsOnProtocol<BakerDaemon, Baking, B>
            + DependsOnProtocol<Viewers, ViewerGuest, V>,
        A::Spawns: ListsChild<A, IchorStage, S>,
    {
        let baker = turn
            .found(&path_as::<BakerDaemon, Baking>(()))
            .ok_or_else(|| stage_fault(Str::from_static("BakerDaemon is not running")))?;
        let (ui, viewport, host) = Self::begin_with_baker(config.clone(), controls, baker, turn)?;
        stage::begin_viewer(config.name, turn)?;
        Ok((ui, viewport, host))
    }

    /// Initializes a [`Screen`], [`IchorViewport`], watched baker, and child [`IchorStage`] using an explicit
    /// `Baking` protocol handle.
    pub fn begin_with_baker<A, R, S>(
        config: PinConfig,
        controls: ViewerControls,
        baker: aethereal_actor::ProtocolRef<Baking>,
        turn: &mut Beginning<'_, A>,
    ) -> Result<(Screen, IchorViewport, Self), Fault>
    where
        A: Actor
            + Receives<On<Tick>>
            + Receives<On<Prepare>>
            + Receives<Ended>
            + Receives<Answer<Shaped, Shaping>>
            + DependsOn<Renderer, R>,
        A::Spawns: ListsChild<A, IchorStage, S>,
    {
        turn.subscribe::<Tick>();
        let ui = Screen::begin(Target::of::<Interface>(config.frame), config.viewport, turn)?;
        turn.watch(baker);
        let render_stage = if turn.found(&path::<Renderer>(())).is_some() {
            let spawned = turn
                .spawn::<IchorStage>(
                    &(),
                    StageConfig {
                        target: StageTarget::Texture { size: INITIAL_STAGE_SIZE, format: TextureFormat::Rgba8Srgb },
                        mood: StorybookMood::MorningAtelierPaper,
                        look: Look::default(),
                        baker: BakerSource::At(baker),
                    },
                )
                .map_err(|refused| stage_fault(text!("{refused}")))?;
            RenderStage::Live(spawned)
        } else {
            RenderStage::Unbound
        };

        let mut state = ViewerState::new(PREVIEW_ENTITY);
        state.set_detail(PREVIEW_DETAIL);
        state.set_controls(controls);
        let host = Self {
            stage: render_stage,
            baker: BakerLink::Connected(baker),
            palette: studio_palette(true),
            active: true,
            dark: true,
            stage_entity: StageEntity::Empty,
            camera_framing: CameraFraming::Unframed,
            generation: 0,
            current_path: OpenedPath::Unopened,
            bundle: BundleReads::default(),
            rect: ViewportRect::Unlaid,
            bounds: Aabb::EMPTY,
            pending_picks: Vec::new(),
            next_pick_id: 0,
        };
        Ok((ui, IchorViewport::new(state), host))
    }

    /// Updates theme dark/light palette.
    pub fn on_theme(&mut self, dark: bool) {
        self.dark = dark;
        self.palette = studio_palette(dark);
    }

    /// Records the center-pane bounding rectangle.
    pub const fn on_rect(&mut self, rect: Option<StageRect>) {
        self.rect = ViewportRect::from_option(rect);
    }

    /// Suspends or wakes the child stage when the viewer tab is hidden or shown.
    pub fn on_viewer_active<A>(
        &mut self,
        viewport: &mut IchorViewport,
        active: bool,
        turn: &mut Turn<'_, A>,
    ) -> Result<(), Fault>
    where
        A: Actor + Receives<On<Tick>> + Receives<Answer<Output, Fitting>> + Receives<Answer<Grounded, GroundAsk>>,
    {
        self.active = active;
        if active {
            turn.subscribe::<Tick>();
        }
        let command = viewport.state_mut().set_suspended(!active);
        self.dispatch_command(&command, turn)
    }

    /// Sends one [`StageCommand`] to the live child stage, skipping no-op dispatch when unbound.
    pub fn dispatch_command<A>(&self, command: &StageCommand, turn: &mut Turn<'_, A>) -> Result<(), Fault>
    where
        A: Actor + Receives<Answer<Output, Fitting>> + Receives<Answer<Grounded, GroundAsk>>,
    {
        if let RenderStage::Live(stage_ref) = self.stage {
            send_with_ground(stage_ref, command, GroundAsk::StudioFloor, turn)?;
        }
        Ok(())
    }

    /// Dispatches a viewport toolbar command and persists studio-local view preferences.
    pub fn on_viewport_command<A, V>(
        &self,
        viewport: &IchorViewport,
        command: &StageCommand,
        authored_ground: AuthoredGround,
        turn: &mut Turn<'_, A>,
    ) -> Result<(), Fault>
    where
        A: Actor
            + BloomeryStage
            + Conforms<ViewerActor>
            + DependsOnProtocol<Viewers, ViewerGuest, V>
            + Receives<Answer<Output, Fitting>>
            + Receives<Answer<Grounded, GroundAsk>>,
    {
        let skip_floor = authored_ground == AuthoredGround::Present && matches!(command, StageCommand::Ground { .. });
        if !skip_floor {
            self.dispatch_command(command, turn)?;
        }
        self.persist_view_state(viewport, turn)
    }

    /// Saves current mood, ground toggle, and pause preference via `SaveViewerState`.
    pub fn persist_view_state<A, V>(&self, viewport: &IchorViewport, turn: &mut Turn<'_, A>) -> Result<(), Fault>
    where
        A: Actor + BloomeryStage + Conforms<ViewerActor> + DependsOnProtocol<Viewers, ViewerGuest, V>,
    {
        let Some(path_entry) = self.current_path.as_path() else {
            return Ok(());
        };
        let saved = SavedViewState::capture(viewport.state());
        let Some(raw) = saved.encode() else {
            return Ok(());
        };
        if let Ok(bytes) = turn.put(raw) {
            stage::save_viewer_state(path_entry.clone(), bytes, turn)?;
        }
        Ok(())
    }

    /// Advances baker reconnection, canvas resize detection, and turntable/follow camera on every `Tick`.
    pub fn on_tick<A, B>(
        &mut self,
        ui: &Screen,
        viewport: &mut IchorViewport,
        tick: Tick,
        turn: &mut Turn<'_, A>,
    ) -> Result<(), Fault>
    where
        A: Actor
            + Receives<On<Tick>>
            + Receives<Ended>
            + DependsOnProtocol<BakerDaemon, Baking, B>
            + Receives<Answer<Output, Fitting>>
            + Receives<Answer<Grounded, GroundAsk>>,
    {
        if self.baker.should_retry_on_tick(tick.delta_nanos) {
            self.try_reconnect_baker(turn)?;
        }
        if !self.active {
            // Hidden, it waits for nothing but a baker to come back.
            if !self.baker.is_reconnecting() {
                turn.unsubscribe::<Tick>();
            }
            return Ok(());
        }
        let laid = viewport.laid_out(ui, &viewport_key_path());
        let advanced = viewport.advance(tick.delta_nanos);
        for command in [laid, advanced].into_iter().flatten() {
            self.dispatch_command(&command, turn)?;
        }
        Ok(())
    }

    /// Reconnects when the watched `BakerDaemon` generation ends.
    pub fn on_ended<A, B>(&mut self, ended: &Ended, turn: &mut Turn<'_, A>) -> Result<(), Fault>
    where
        A: Actor + Receives<On<Tick>> + Receives<Ended> + DependsOnProtocol<BakerDaemon, Baking, B>,
    {
        if self.baker.handle_ended(ended) {
            self.try_reconnect_baker(turn)?;
            turn.subscribe::<Tick>();
        }
        Ok(())
    }

    /// Probes for a replacement `BakerDaemon` and forwards it to the child stage via `SetBaker`.
    fn try_reconnect_baker<A, B>(&mut self, turn: &mut Turn<'_, A>) -> Result<(), Fault>
    where
        A: Actor + Receives<Ended> + DependsOnProtocol<BakerDaemon, Baking, B>,
    {
        let candidate = turn.found(&path_as::<BakerDaemon, Baking>(()));
        if let Some(baker) = self.baker.finish_probe(candidate) {
            turn.watch(baker);
            if let RenderStage::Live(stage_ref) = self.stage {
                turn.to(stage_ref).send(&SetBaker { baker })?;
            }
        }
        Ok(())
    }

    /// Begins opening a new target, advancing generation, setting loading status, and restoring saved preferences.
    pub fn begin_open<A>(
        &mut self,
        viewport: &mut IchorViewport,
        open: &OpenTarget,
        authored_ground: AuthoredGround,
        turn: &mut Turn<'_, A>,
    ) -> Result<u64, Fault>
    where
        A: Actor + Receives<Answer<Output, Fitting>> + Receives<Answer<Grounded, GroundAsk>>,
    {
        self.generation = self.generation.saturating_add(1);
        self.current_path = OpenedPath::Open(open.path.clone());
        self.bundle = BundleReads::default();

        match open.reason {
            OpenReason::Initial => {
                viewport.state_mut().set_asset(AssetStatus::Loading);
                if let Some(saved_bytes) = &open.saved_state {
                    let raw = turn.read(saved_bytes).to_vec();
                    if let Some(saved) = SavedViewState::decode(&raw) {
                        let commands = saved.apply(viewport.state_mut());
                        for command in &commands {
                            let skip_floor = authored_ground == AuthoredGround::Present
                                && matches!(command, StageCommand::Ground { .. });
                            if !skip_floor {
                                self.dispatch_command(command, turn)?;
                            }
                        }
                    }
                }
            }
            OpenReason::BranchUpdated => {
                if matches!(viewport.state().asset(), AssetStatus::Empty) {
                    viewport.state_mut().set_asset(AssetStatus::Loading);
                }
            }
        }

        Ok(self.generation)
    }

    /// Starts opening a bundle directory by listing its entries via `Files::ListEntries`.
    pub fn open_bundle<A, F>(
        &mut self,
        viewport: &mut IchorViewport,
        open: OpenTarget,
        authored_ground: AuthoredGround,
        turn: &mut Turn<'_, A>,
    ) -> Result<(), Fault>
    where
        A: Actor
            + DependsOn<Files, F>
            + Receives<Answer<EntriesListed, ListingBundle>>
            + Receives<Answer<Output, Fitting>>
            + Receives<Answer<Grounded, GroundAsk>>,
    {
        let generation = self.begin_open(viewport, &open, authored_ground, turn)?;
        let place = BundlePlace::of(&open.path, open.kind);
        let list = ListEntries { mount: open.mount.clone(), prefix: place.prefix() };
        let listing = ListingBundle { generation, reason: open.reason, mount: open.mount, place };
        turn.to(path::<Files>(())).ask(&list, &listing)?;

        Ok(())
    }

    /// Dispatches parallel `Files::ReadFile` asks for every file inside a listed bundle directory.
    pub fn on_entries_listed<A, F>(
        &mut self,
        viewport: &mut IchorViewport,
        answered: Answered<EntriesListed>,
        ctx: ListingBundle,
        list_error: &'static str,
        empty_error: &'static str,
        turn: &mut Turn<'_, A>,
    ) -> Result<(), Fault>
    where
        A: Actor + DependsOn<Files, F> + Receives<Answer<FileRead, ReadingBundleFile>>,
    {
        let ListingBundle { generation, reason, mount, place } = ctx;
        if generation != self.generation {
            return Ok(());
        }
        let Answered::Yes(EntriesListed::Listed { entries }) = answered else {
            viewport.state_mut().set_asset(AssetStatus::Error { detail: Str::from_static(list_error) });
            return Ok(());
        };

        for entry in entries {
            let Some(name) = place.name_of(&entry.path) else {
                continue;
            };
            let read = ReadFile { mount: mount.clone(), path: entry.path };
            turn.to(path::<Files>(())).ask(&read, &ReadingBundleFile { generation, reason, name })?;
            self.bundle.unanswered += 1;
        }
        if self.bundle.unanswered == 0 {
            viewport.state_mut().set_asset(AssetStatus::MissingFile { detail: Str::from_static(empty_error) });
        }

        Ok(())
    }

    /// Collects one bundle file read, returning `Some((files, reason))` once every file of the active generation has
    /// been answered.
    pub fn collect_bundle_file<A>(
        &mut self,
        answered: Answered<FileRead>,
        ctx: ReadingBundleFile,
        turn: &Turn<'_, A>,
    ) -> Option<(BTreeMap<Str, Vec<u8>>, OpenReason)>
    where
        A: Actor,
    {
        let ReadingBundleFile { generation, reason, name } = ctx;
        if generation != self.generation {
            return None;
        }
        if let Answered::Yes(FileRead::Read { bytes }) = answered {
            self.bundle.files.insert(name, bytes);
        }
        self.bundle.unanswered = self.bundle.unanswered.saturating_sub(1);
        if self.bundle.unanswered > 0 {
            return None;
        }

        let read = mem::take(&mut self.bundle).files;
        let files: BTreeMap<Str, Vec<u8>> =
            read.into_iter().map(|(name, bytes)| (name, turn.read(&bytes).to_vec())).collect();
        Some((files, reason))
    }

    /// Enters or replaces `PREVIEW_ENTITY` on the live child stage, returning whether an async answer is pending.
    pub fn enter_or_replace<A>(
        &self,
        subject: Subject,
        reason: OpenReason,
        turn: &mut Turn<'_, A>,
    ) -> Result<StageDispatch, Fault>
    where
        A: Actor + Receives<Answer<Entered, StageEnter>> + Receives<Answer<Replaced, StageEnter>>,
    {
        let RenderStage::Live(stage_ref) = self.stage else {
            return Ok(StageDispatch::Unbound);
        };
        let ctx = StageEnter { generation: self.generation, reason };
        match self.stage_entity {
            StageEntity::Entered => {
                turn.to(stage_ref).ask(&Replace { entity: PREVIEW_ENTITY, subject }, &ctx)?;
            }
            StageEntity::Empty => {
                turn.to(stage_ref).ask(&Enter { entity: PREVIEW_ENTITY, at: RigidPose::IDENTITY, subject }, &ctx)?;
            }
        }
        Ok(StageDispatch::Pending)
    }

    /// Removes `PREVIEW_ENTITY` from the live child stage if currently entered.
    pub fn leave_entity<A>(&mut self, turn: &mut Turn<'_, A>) -> Result<(), Fault>
    where
        A: Actor + Receives<Answer<Left, StageLeave>>,
    {
        if let RenderStage::Live(stage_ref) = self.stage {
            if self.stage_entity == StageEntity::Entered {
                self.stage_entity = StageEntity::Empty;
                turn.to(stage_ref)
                    .ask(&Leave { entity: PREVIEW_ENTITY }, &StageLeave { generation: self.generation })?;
            }
        }
        Ok(())
    }

    /// Lays authored terrain onto the live child stage via `SetGround`.
    pub fn lay_terrain<A>(
        &self,
        terrain: Bytes,
        materials: Vec<Material>,
        reason: OpenReason,
        turn: &mut Turn<'_, A>,
    ) -> Result<StageDispatch, Fault>
    where
        A: Actor + Receives<Answer<Grounded, GroundAsk>>,
    {
        let RenderStage::Live(stage_ref) = self.stage else {
            return Ok(StageDispatch::Unbound);
        };
        let ctx = GroundAsk::AuthoredTerrain { generation: self.generation, reason };
        turn.to(stage_ref).ask(&SetGround { terrain, materials }, &ctx)?;
        Ok(StageDispatch::Pending)
    }

    /// Applies an `Entered` answer, returning `true` if the load succeeded and should finish.
    pub fn accept_entered(
        &mut self,
        viewport: &mut IchorViewport,
        answered: Answered<Entered>,
        ctx: StageEnter,
    ) -> bool {
        if ctx.generation != self.generation {
            return false;
        }
        match answered {
            Answered::Yes(Entered::Entered(_)) => {
                self.stage_entity = StageEntity::Entered;
                true
            }
            Answered::Yes(Entered::Taken(_)) => {
                self.stage_entity = StageEntity::Entered;
                viewport.state_mut().set_asset(AssetStatus::Loaded);
                false
            }
            Answered::Yes(Entered::Refused(why)) => {
                viewport.state_mut().set_asset(AssetStatus::Error { detail: text!("{why:?}") });
                false
            }
            Answered::No(_) => {
                viewport
                    .state_mut()
                    .set_asset(AssetStatus::Error { detail: Str::from_static("Stage stopped while entering asset") });
                false
            }
        }
    }

    /// Applies a `Replaced` answer, returning `true` if the reload succeeded and should finish.
    pub fn accept_replaced(
        &mut self,
        viewport: &mut IchorViewport,
        answered: Answered<Replaced>,
        ctx: StageEnter,
    ) -> bool {
        if ctx.generation != self.generation {
            return false;
        }
        match answered {
            Answered::Yes(Replaced::Replaced(_)) => true,
            Answered::Yes(Replaced::Refused(why)) => {
                viewport.state_mut().set_asset(AssetStatus::Error { detail: text!("{why:?}") });
                false
            }
            Answered::Yes(Replaced::Absent(_)) | Answered::No(_) => {
                self.stage_entity = StageEntity::Empty;
                viewport
                    .state_mut()
                    .set_asset(AssetStatus::Error { detail: Str::from_static("Preview entity no longer present") });
                false
            }
        }
    }

    /// Applies a `Grounded` answer for either a studio floor toggle or an authored terrain load, returning
    /// `Some(reason)` when an authored terrain load succeeded and should finish.
    pub fn accept_grounded(
        &self,
        viewport: &mut IchorViewport,
        answered: Answered<Grounded>,
        ctx: GroundAsk,
    ) -> Option<OpenReason> {
        match ctx {
            GroundAsk::StudioFloor(laying) => {
                viewport.state_mut().grounded(&answered, laying);
                None
            }
            GroundAsk::AuthoredTerrain { generation, reason } => {
                if generation != self.generation {
                    return None;
                }
                match answered {
                    Answered::Yes(Grounded::Set) => Some(reason),
                    Answered::Yes(Grounded::Refused(why)) => {
                        viewport.state_mut().set_asset(AssetStatus::Error { detail: text!("{why:?}") });
                        None
                    }
                    Answered::No(_) => {
                        viewport.state_mut().set_asset(AssetStatus::Error {
                            detail: Str::from_static("Stage stopped while laying terrain"),
                        });
                        None
                    }
                }
            }
        }
    }

    /// Marks the asset loaded and frames the camera on initial load or when unframed, dispatching opening commands.
    pub fn finish_load<A>(
        &mut self,
        viewport: &mut IchorViewport,
        reason: OpenReason,
        bounds: Aabb,
        authored_ground: AuthoredGround,
        turn: &mut Turn<'_, A>,
    ) -> Result<(), Fault>
    where
        A: Actor + Receives<Answer<Output, Fitting>> + Receives<Answer<Grounded, GroundAsk>>,
    {
        let state = viewport.state_mut();
        state.set_asset(AssetStatus::Loaded);
        if reason == OpenReason::Initial || self.camera_framing == CameraFraming::Unframed {
            let _: StageCommand = state.frame(effective_bounds(bounds));
            self.camera_framing = CameraFraming::Framed;
            let opening = state.opening();
            for command in &opening {
                let skip_floor =
                    authored_ground == AuthoredGround::Present && matches!(command, StageCommand::Ground { .. });
                if !skip_floor {
                    self.dispatch_command(command, turn)?;
                }
            }
        }
        Ok(())
    }

    /// Formats the normalized UV label for a `ProbePin` point inside `viewport`.
    #[must_use]
    pub fn pin_uv_label(&self, viewport: &IchorViewport, point: Vec2) -> (Option<Vec2>, Str) {
        let canvas_uv = viewport.canvas_uv_at(point);
        let label = canvas_uv.map_or_else(|| format_pin_uv(point, viewport.state().canvas_size()), format_uv);
        (canvas_uv, label)
    }

    /// Dispatches an async 80ms-deadlined `Stage::Pick` when a live active stage canvas was clicked, or replies
    /// immediately with `fallback`.
    pub fn probe_pin<A>(
        &mut self,
        canvas_uv: Option<Vec2>,
        fallback: PinContext,
        turn: &mut Turn<'_, A>,
    ) -> Result<Reply<ProbePinReply>, Fault>
    where
        A: Actor + Receives<Answer<Picked, PinPickCtx>>,
    {
        if let (Some(uv), RenderStage::Live(stage_ref)) = (canvas_uv, self.stage) {
            if self.active {
                let id = self.next_pick_id;
                self.next_pick_id = self.next_pick_id.saturating_add(1);
                let (held, later) = turn.hold();
                self.pending_picks.push(PendingPinProbe { id, held, fallback });
                let due = turn.now() + Duration::from_millis(PIN_PICK_DEADLINE_MILLIS);
                turn.to(stage_ref).within(due).ask(&Pick { uv }, &PinPickCtx { id })?;
                return Ok(Reply::Later(later));
            }
        }

        Ok(Reply::Now(ProbePinReply { context: Some(fallback) }))
    }

    /// Completes a pending `ProbePin` reply by merging `answered` into the held fallback context (with an optional
    /// viewer-specific enricher hook).
    pub fn on_picked_with<A>(
        &mut self,
        answered: Answered<Picked>,
        ctx: PinPickCtx,
        enrich: impl FnOnce(&Picked, &mut PinContext),
        turn: &mut Turn<'_, A>,
    ) -> Result<(), Fault>
    where
        A: Actor,
    {
        let Some(place) = self.pending_picks.iter().position(|pending| pending.id == ctx.id) else {
            return Ok(());
        };
        let pending = self.pending_picks.remove(place);
        let mut context = apply_pick_to_pin_context(pending.fallback, &answered);
        if let Answered::Yes(ref picked) = answered {
            enrich(picked, &mut context);
        }
        turn.answer(pending.held, &ProbePinReply { context: Some(context) })?;
        Ok(())
    }

    /// Completes a pending `ProbePin` reply using canonical `describe_pick_fields` enrichment.
    pub fn on_picked<A>(
        &mut self,
        answered: Answered<Picked>,
        ctx: PinPickCtx,
        turn: &mut Turn<'_, A>,
    ) -> Result<(), Fault>
    where
        A: Actor,
    {
        self.on_picked_with(answered, ctx, |_, _| {}, turn)
    }

    /// Handles a `ProbePin` request cleanly when the caller supplies the fallback builder.
    pub fn handle_probe_pin<A>(
        &mut self,
        viewport: &IchorViewport,
        probe: ProbePin,
        build_fallback: impl FnOnce(Str) -> PinContext,
        turn: &mut Turn<'_, A>,
    ) -> Result<Reply<ProbePinReply>, Fault>
    where
        A: Actor + Receives<Answer<Picked, PinPickCtx>>,
    {
        let (canvas_uv, uv_label) = self.pin_uv_label(viewport, probe.point);
        let fallback = build_fallback(uv_label);
        self.probe_pin(canvas_uv, fallback, turn)
    }
}

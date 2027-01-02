//! Interactive 3D Ichor Character bundle viewer stage (`CharacterManifest`, ICDR-0009).

use crate::state::{
    BakerLink, CameraFraming, DEFAULT_BOUNDS, INITIAL_STAGE_SIZE, MemAssetSource, OpenedPath, PIN_PICK_DEADLINE_MILLIS,
    PREVIEW_DETAIL, PREVIEW_ENTITY, PendingPinProbe, PinPickCtx, RenderStage, SavedViewState, StageEntity,
    ViewportRect, apply_pick_to_pin_context, format_pin_uv, format_uv, mood_label, stage_fault, studio_palette,
    viewport_key_path,
};
use aethereal_actor::{
    Answered, Anywhere, Beginning, Bytes, Ended, Fault, Portability, Reply, Tick, Turn, Upgrades, actor, path, path_as,
};
use aethereal_bloomery_stage::{
    OpenReason, OpenTarget, PinContext, ProbePin, ProbePinReply, StageRect, ViewerTargetKind, stage,
};
use aethereal_data::{Bound, FilePath, Plain, Str, text};
use aethereal_files::{EntriesListed, FileRead, Files, ListEntries, Mount, ReadFile};
use aethereal_ichor_asset::{
    AssetManifest, CharacterManifest, MANIFEST_FILE, RigBinding, decode_manifest, load_character,
};
use aethereal_ichor_mesh::{BakerDaemon, Baking};
use aethereal_ichor_render::{
    BakerSource, Enter, Entered, Grounded, Look, Output, Pick, Picked, Replace, Replaced, SetBaker,
    Stage as IchorStage, StageConfig, StageTarget, StorybookMood,
};
use aethereal_ichor_sdf::RigidPose;
use aethereal_ichor_viewer::driver::send as send_stage_command;
use aethereal_ichor_viewer::{
    AssetStatus, Fitting, Laying, StageCommand, ViewerState, Viewport as IchorViewport,
    ViewportProps as IchorViewportProps,
};
use aethereal_lattice::palette::Palette;
use aethereal_render::Renderer;
use aethereal_render::pass::Interface;
use aethereal_render::texture::TextureFormat;
use aethereal_ui::prelude::*;
use core::mem;
use core::time::Duration;
use std::collections::BTreeMap;

/// Where an opened bundle's files are in its mount.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ichor.bundle_place")]
enum BundlePlace {
    /// The mount's root, as of a descriptor opened there.
    Root,
    Beneath(FilePath),
}

impl BundlePlace {
    /// Where the bundle `path` opens is: the directory itself, or the one its descriptor is in.
    fn of(path: &FilePath, kind: ViewerTargetKind) -> Self {
        match kind {
            ViewerTargetKind::Directory => Self::Beneath(path.clone()),
            ViewerTargetKind::File => {
                let parent = path.as_str().rsplit_once('/').and_then(|(parent, _)| FilePath::parse(parent).ok());
                parent.map_or(Self::Root, Self::Beneath)
            }
        }
    }

    /// The prefix its entries are listed by.
    fn prefix(&self) -> Option<FilePath> {
        match self {
            Self::Root => None,
            Self::Beneath(directory) => Some(directory.clone()),
        }
    }

    /// The path of `entry` within the bundle, or none when it is not in it.
    fn name_of(&self, entry: &FilePath) -> Option<Str> {
        match self {
            Self::Root => Some(Str::copy_str(entry.as_str())),
            Self::Beneath(directory) => {
                let beneath = entry.as_str().strip_prefix(directory.as_str())?.strip_prefix('/')?;
                Some(Str::copy_str(beneath))
            }
        }
    }
}

/// Ask context for the listing of the opened bundle's directory.
#[derive(Debug, Clone, Plain)]
#[kind(name = "bloomery.ichor.listing_bundle")]
pub struct ListingBundle {
    generation: u64,
    reason: OpenReason,
    mount: Mount,
    place: BundlePlace,
}

/// Ask context for the read of one file of the opened bundle.
#[derive(Debug, Clone, Plain)]
#[kind(name = "bloomery.ichor.reading_bundle_file")]
pub struct ReadingBundleFile {
    generation: u64,
    reason: OpenReason,
    /// The file's path within the bundle directory, such as `ichor.asset.bin` or `form.bin`.
    name: Str,
}

/// The files read so far of the bundle of the current generation.
#[derive(Default, Bound)]
#[kind(name = "bloomery.ichor.bundle_reads")]
struct BundleReads {
    /// How many files asked for are not answered yet.
    unanswered: u32,
    /// Each file read, by its path within the bundle directory.
    files: BTreeMap<Str, Bytes>,
}

/// Ask context for `Enter` and `Replace` requests sent to the child [`IchorStage`].
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.ichor.character_enter")]
pub struct CharacterEnter {
    generation: u64,
    reason: OpenReason,
}

/// Interactive 3D viewer for Ichor character bundles (`ichor.asset.bin` holding a `CharacterManifest` `Envelope`).
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "bloomery.ichor.character_viewer")]
pub struct CharacterViewer {
    #[upgrade(required)]
    ui: Screen,
    #[upgrade(required)]
    viewport: IchorViewport,
    #[upgrade(required)]
    stage: RenderStage,
    #[upgrade(required)]
    baker: BakerLink,
    #[upgrade(required)]
    palette: Palette,
    active: bool,
    dark: bool,
    stage_entity: StageEntity,
    camera_framing: CameraFraming,
    generation: u64,
    current_path: OpenedPath,
    bundle: BundleReads,
    asset_name: Str,
    rig_family: Str,
    rect: ViewportRect,
    pending_picks: Vec<PendingPinProbe>,
    next_pick_id: u64,
}

aethereal_ui::style! {
    character_root { width: fill, height: fill }
}

aethereal_ui::view! { CharacterViewer, ui,
    Column { style: character_root,
        self.viewport: IchorViewport { palette: self.palette, out => self.on_viewport_command() }
    }
}

impl Controls for CharacterViewer {}

#[aethereal_ui::events]
impl CharacterViewer {
    fn on_viewport_command(&mut self, turn: &mut Turn<'_, Self>, command: StageCommand) -> Result<(), Fault> {
        self.dispatch_stage_command(&command, turn)?;
        self.persist_view_state(turn)
    }
}

impl CharacterViewer {
    /// Returns the viewer's current interactive [`ViewerState`] (camera, mood, lighting, playback, asset status).
    #[must_use]
    pub const fn viewer_state(&self) -> &ViewerState {
        self.viewport.state()
    }

    /// Returns the viewer's underlying [`Screen`] for hit-testing and layout inspection.
    #[must_use]
    pub const fn screen(&self) -> &Screen {
        &self.ui
    }

    fn dispatch_stage_command(&self, command: &StageCommand, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let RenderStage::Live(stage_ref) = self.stage {
            send_stage_command(stage_ref, command, turn)?;
        }
        Ok(())
    }

    fn try_reconnect_baker(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let candidate = turn.found(&path_as::<BakerDaemon, Baking>(()));
        if let Some(baker) = self.baker.finish_probe(candidate) {
            turn.watch(baker);
            if let RenderStage::Live(stage_ref) = self.stage {
                turn.to(stage_ref).send(&SetBaker { baker })?;
            }
            return Ok(());
        }
        Ok(())
    }

    fn persist_view_state(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(path_entry) = self.current_path.as_path() else {
            return Ok(());
        };
        let saved = SavedViewState::capture(self.viewport.state());
        let Some(raw) = saved.encode() else {
            return Ok(());
        };
        if let Ok(bytes) = turn.put(raw) {
            stage::save_viewer_state(path_entry.clone(), bytes, turn)?;
        }
        Ok(())
    }
}

#[aethereal_bloomery_stage::stage(
    label = "Character",
    input = CharacterManifest,
    probe_pin,
    bundle = false
)]
#[actor(
    parent = Anywhere,
    key = u64,
    with(aethereal_ui::screen),
    depends(Files, BakerDaemon as Baking),
    spawns(IchorStage)
)]
impl CharacterViewer {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.subscribe::<Tick>();
        let ui = Screen::begin(Target::of::<Interface>(config.frame), config.viewport, turn)?;
        let baker = turn
            .found(&path_as::<BakerDaemon, Baking>(()))
            .ok_or_else(|| stage_fault(Str::from_static("BakerDaemon is not running")))?;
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
        let viewer = Self {
            ui,
            viewport: IchorViewport::new(state),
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
            asset_name: Str::empty(),
            rig_family: Str::empty(),
            rect: ViewportRect::Unlaid,
            pending_picks: Vec::new(),
            next_pick_id: 0,
        };
        stage::begin_viewer(config.name, turn)?;
        Ok(viewer)
    }

    #[stage]
    fn summary(&self) -> Str {
        if self.asset_name.is_empty() {
            Str::from_static("Character bundle")
        } else {
            self.asset_name.clone()
        }
    }

    #[stage]
    fn active(&self) -> bool {
        self.active
    }

    #[stage]
    fn on_theme(&mut self, dark: bool) {
        self.dark = dark;
        self.palette = studio_palette(dark);
    }

    #[stage]
    fn on_rect(&mut self, rect: Option<StageRect>) {
        self.rect = ViewportRect::from_option(rect);
    }

    #[stage]
    fn on_viewer_active(&mut self, active: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.active = active;
        if active {
            turn.subscribe::<Tick>();
        }
        let command = self.viewport.state_mut().set_suspended(!active);
        self.dispatch_stage_command(&command, turn)
    }

    #[stage]
    fn on_open(&mut self, open: OpenTarget, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.generation = self.generation.saturating_add(1);
        self.current_path = OpenedPath::Open(open.path.clone());
        self.bundle = BundleReads::default();

        match open.reason {
            OpenReason::Initial => {
                self.viewport.state_mut().set_asset(AssetStatus::Loading);
                if let Some(saved_bytes) = open.saved_state {
                    let raw = turn.read(&saved_bytes).to_vec();
                    if let Some(saved) = SavedViewState::decode(&raw) {
                        let commands = saved.apply(self.viewport.state_mut());
                        for command in &commands {
                            self.dispatch_stage_command(command, turn)?;
                        }
                    }
                }
            }
            OpenReason::BranchUpdated => {
                if matches!(self.viewport.state().asset(), AssetStatus::Empty) {
                    self.viewport.state_mut().set_asset(AssetStatus::Loading);
                }
            }
        }

        let place = BundlePlace::of(&open.path, open.kind);
        let list = ListEntries { mount: open.mount.clone(), prefix: place.prefix() };
        let listing = ListingBundle { generation: self.generation, reason: open.reason, mount: open.mount, place };
        turn.to(path::<Files>(())).ask(&list, &listing)?;
        Ok(())
    }

    #[stage]
    fn on_probe_pin(&mut self, probe: ProbePin, turn: &mut Turn<'_, Self>) -> Result<Reply<ProbePinReply>, Fault> {
        let name = if self.asset_name.is_empty() {
            self.current_path.as_path().map_or_else(|| Str::from_static("character"), |p| Str::copy_str(p.as_str()))
        } else {
            self.asset_name.clone()
        };
        let mood = mood_label(self.viewport.state().mood_preset());
        let canvas_uv = self.viewport.canvas_uv_at(probe.point);
        let uv = canvas_uv.map_or_else(|| format_pin_uv(probe.point, self.viewport.state().canvas_size()), format_uv);
        let summary = if self.rig_family.is_empty() {
            text!("{name} · {mood}")
        } else {
            text!("{name} · {} · {mood}", self.rig_family)
        };
        let mut fields = vec![
            (Str::from_static("asset"), name),
            (Str::from_static("mood"), Str::from_static(mood)),
            (Str::from_static("viewport_uv"), uv),
        ];
        if !self.rig_family.is_empty() {
            fields.push((Str::from_static("rig_family"), self.rig_family.clone()));
        }
        if let Some(path_entry) = self.current_path.as_path() {
            fields.push((Str::from_static("bundle_path"), Str::copy_str(path_entry.as_str())));
        }
        let status_detail = self.viewport.state().asset().detail();
        if !status_detail.is_empty() {
            fields.push((Str::from_static("status"), status_detail));
        }
        let fallback = PinContext { summary, fields };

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

    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
        let laid = self.viewport.laid_out(&self.ui, &viewport_key_path());
        let advanced = self.viewport.advance(tick.delta_nanos);
        for command in [laid, advanced].into_iter().flatten() {
            self.dispatch_stage_command(&command, turn)?;
        }
        Ok(())
    }

    #[answer]
    fn on_entries_listed(
        &mut self,
        (answered, ctx): (Answered<EntriesListed>, ListingBundle),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let ListingBundle { generation, reason, mount, place } = ctx;
        if generation != self.generation {
            return Ok(());
        }
        let Answered::Yes(EntriesListed::Listed { entries }) = answered else {
            self.viewport
                .state_mut()
                .set_asset(AssetStatus::Error { detail: Str::from_static("Character bundle could not be listed") });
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
            self.viewport
                .state_mut()
                .set_asset(AssetStatus::MissingFile { detail: Str::from_static("Empty character bundle directory") });
        }
        Ok(())
    }

    /// Keeps one file of the bundle, and loads the character once every file asked for is answered. A file that was not
    /// read is left out, so loading names it if the character needs it.
    #[answer]
    fn on_file_read(
        &mut self,
        (answered, ctx): (Answered<FileRead>, ReadingBundleFile),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let ReadingBundleFile { generation, reason, name } = ctx;
        if generation != self.generation {
            return Ok(());
        }
        if let Answered::Yes(FileRead::Read { bytes }) = answered {
            self.bundle.files.insert(name, bytes);
        }
        self.bundle.unanswered = self.bundle.unanswered.saturating_sub(1);
        if self.bundle.unanswered > 0 {
            return Ok(());
        }

        let read = mem::take(&mut self.bundle).files;
        let files: BTreeMap<Str, Vec<u8>> =
            read.into_iter().map(|(name, bytes)| (name, turn.read(&bytes).to_vec())).collect();
        self.load_bundle(files, reason, turn)
    }

    #[answer]
    fn on_entered(
        &mut self,
        (answered, ctx): (Answered<Entered>, CharacterEnter),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx.generation != self.generation {
            return Ok(());
        }
        match answered {
            Answered::Yes(Entered::Entered(_)) => {
                self.stage_entity = StageEntity::Entered;
                self.finish_character_load(ctx.reason, turn)?;
            }
            Answered::Yes(Entered::Taken(_)) => {
                self.stage_entity = StageEntity::Entered;
                self.viewport.state_mut().set_asset(AssetStatus::Loaded);
            }
            Answered::Yes(Entered::Refused(why)) => {
                self.viewport.state_mut().set_asset(AssetStatus::Error { detail: text!("{why:?}") });
            }
            Answered::No(_) => {
                self.viewport.state_mut().set_asset(AssetStatus::Error {
                    detail: Str::from_static("Stage stopped while entering character"),
                });
            }
        }
        Ok(())
    }

    #[answer]
    fn on_replaced(
        &mut self,
        (answered, ctx): (Answered<Replaced>, CharacterEnter),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx.generation != self.generation {
            return Ok(());
        }
        match answered {
            Answered::Yes(Replaced::Replaced(_)) => {
                self.finish_character_load(ctx.reason, turn)?;
            }
            Answered::Yes(Replaced::Refused(why)) => {
                self.viewport.state_mut().set_asset(AssetStatus::Error { detail: text!("{why:?}") });
            }
            Answered::Yes(Replaced::Absent(_)) | Answered::No(_) => {
                self.stage_entity = StageEntity::Empty;
                self.viewport
                    .state_mut()
                    .set_asset(AssetStatus::Error { detail: Str::from_static("Character entity no longer present") });
            }
        }
        Ok(())
    }

    #[answer]
    fn on_fitted(&mut self, (answered, fitting): (Answered<Output>, Fitting)) -> Result<(), Fault> {
        self.viewport.state_mut().fitted(&answered, fitting);
        Ok(())
    }

    #[answer]
    fn on_grounded(&mut self, (answered, laying): (Answered<Grounded>, Laying)) -> Result<(), Fault> {
        self.viewport.state_mut().grounded(&answered, laying);
        Ok(())
    }

    #[answer]
    fn on_picked(
        &mut self,
        (answered, ctx): (Answered<Picked>, PinPickCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(place) = self.pending_picks.iter().position(|pending| pending.id == ctx.id) else {
            return Ok(());
        };
        let pending = self.pending_picks.remove(place);
        let context = apply_pick_to_pin_context(pending.fallback, &answered);
        turn.answer(pending.held, &ProbePinReply { context: Some(context) })?;
        Ok(())
    }

    #[ended]
    fn on_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.baker.handle_ended(&ended) {
            self.try_reconnect_baker(turn)?;
            turn.subscribe::<Tick>();
        }
        Ok(())
    }
}

impl CharacterViewer {
    /// Loads the character `files` hold, each by its path within the bundle, and enters or replaces it on the stage.
    fn load_bundle(
        &mut self,
        files: BTreeMap<Str, Vec<u8>>,
        reason: OpenReason,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(manifest_bytes) = files.get(MANIFEST_FILE) {
            if let Ok(AssetManifest { name, rig_family, .. }) = decode_manifest(manifest_bytes) {
                self.asset_name = name;
                self.rig_family = match rig_family {
                    RigBinding::Unrigged => Str::empty(),
                    RigBinding::Family(family) => text!("{family:?}"),
                };
            }
        }

        let source = MemAssetSource::new(files);
        let detail = self.viewport.state().detail();
        let character = match load_character(&source, detail, |bytes| turn.put(bytes)) {
            Ok(character) => character,
            Err(err) => {
                self.viewport.state_mut().set_asset(AssetStatus::from(&err));
                return Ok(());
            }
        };

        match self.stage {
            RenderStage::Live(stage_ref) => match self.stage_entity {
                StageEntity::Entered => {
                    turn.to(stage_ref).ask(
                        &Replace { entity: PREVIEW_ENTITY, character },
                        &CharacterEnter { generation: self.generation, reason },
                    )?;
                }
                StageEntity::Empty => {
                    turn.to(stage_ref).ask(
                        &Enter { entity: PREVIEW_ENTITY, at: RigidPose::IDENTITY, character },
                        &CharacterEnter { generation: self.generation, reason },
                    )?;
                }
            },
            RenderStage::Unbound => {
                self.finish_character_load(reason, turn)?;
            }
        }
        Ok(())
    }

    fn finish_character_load(&mut self, reason: OpenReason, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let state = self.viewport.state_mut();
        state.set_asset(AssetStatus::Loaded);
        if reason == OpenReason::Initial || self.camera_framing == CameraFraming::Unframed {
            let _: StageCommand = state.frame(DEFAULT_BOUNDS);
            self.camera_framing = CameraFraming::Framed;
            let opening = state.opening();
            for command in &opening {
                self.dispatch_stage_command(command, turn)?;
            }
        }
        Ok(())
    }
}

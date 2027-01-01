//! Interactive 3D Ichor Sculpt viewer stage (`input = SculptContents`, ADR-0009).

use crate::state::{
    BakerLink, DEFAULT_BOUNDS, INITIAL_STAGE_SIZE, PREVIEW_DETAIL, PREVIEW_ENTITY, RenderStage, SavedViewState,
    build_sculpt_preview_character, format_pin_uv, mood_label, stage_fault, studio_palette, viewport_key_path,
};
use aethereal_actor::{
    Answered, Anywhere, Beginning, Ended, Fault, Portability, Reply, Tick, Turn, Upgrades, actor, path, path_as,
};
use aethereal_bloomery_stage::{OpenTarget, PinContext, ProbePin, ProbePinReply, StageRect, ViewerTargetKind, stage};
use aethereal_data::{Bound, Budget, FilePath, Plain, Str, from_envelope_bytes, text};
use aethereal_files::{FileRead, Files, ReadFile};
use aethereal_ichor_mesh::{BakerDaemon, Baking, Sculpt, SculptContents};
use aethereal_ichor_render::{
    BakerSource, Enter, Entered, Grounded, Look, Output, Replace, Replaced, SetBaker, Stage as IchorStage, StageConfig,
    StageTarget, StorybookMood,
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

/// Ask context tracking an in-flight sculpt file read from [`Files`].
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.ichor.sculpt_read")]
pub struct SculptReadCtx {
    generation: u64,
}

/// Ask context for `Enter` and `Replace` requests sent to the child [`IchorStage`].
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "bloomery.ichor.sculpt_enter")]
pub struct SculptEnter {
    generation: u64,
}

/// Summary metadata extracted from a loaded [`Sculpt`] or framed [`SculptContents`] header.
#[derive(Debug, Clone, Default, Plain)]
#[kind(name = "bloomery.ichor.sculpt_summary")]
struct SculptMeta {
    pieces: u32,
    vertices: u32,
    bones: u32,
    expressions: u32,
    first_piece: Str,
}

/// Interactive 3D viewer for Ichor sculpt files (`ichor.mesh.sculpt_contents`).
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "bloomery.ichor.sculpt_viewer")]
pub struct SculptViewer {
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
    entity_entered: bool,
    generation: u64,
    current_path: Option<FilePath>,
    meta: SculptMeta,
    rect: Option<StageRect>,
}

aethereal_ui::style! {
    sculpt_root { width: fill, height: fill }
}

aethereal_ui::view! { SculptViewer, ui,
    Column { style: sculpt_root,
        self.viewport: IchorViewport { palette: self.palette, out => self.on_viewport_command() }
    }
}

impl Controls for SculptViewer {}

#[aethereal_ui::events]
impl SculptViewer {
    fn on_viewport_command(&mut self, turn: &mut Turn<'_, Self>, command: StageCommand) -> Result<(), Fault> {
        self.dispatch_stage_command(&command, turn)?;
        self.persist_view_state(turn)
    }
}

impl SculptViewer {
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
        let Some(ref path_entry) = self.current_path else {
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

    fn finish_sculpt_load(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let state = self.viewport.state_mut();
        state.set_asset(AssetStatus::Loaded);
        let _: StageCommand = state.frame(DEFAULT_BOUNDS);
        let opening = state.opening();
        for command in &opening {
            self.dispatch_stage_command(command, turn)?;
        }
        Ok(())
    }
}

#[aethereal_bloomery_stage::stage(
    label = "Sculpt",
    input = SculptContents,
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
impl SculptViewer {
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
            entity_entered: false,
            generation: 0,
            current_path: None,
            meta: SculptMeta::default(),
            rect: None,
        };
        stage::begin_viewer(config.name, turn)?;
        Ok(viewer)
    }

    #[stage]
    fn summary(&self) -> Str {
        if self.meta.pieces == 0 {
            Str::from_static("Sculpt")
        } else {
            text!("{} pieces · {} verts", self.meta.pieces, self.meta.vertices)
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
        self.rect = rect;
    }

    #[stage]
    fn on_viewer_active(&mut self, active: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.active = active;
        let command = self.viewport.state_mut().set_suspended(!active);
        self.dispatch_stage_command(&command, turn)
    }

    #[stage]
    fn on_open(&mut self, open: OpenTarget, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.generation = self.generation.saturating_add(1);
        self.current_path = Some(open.path.clone());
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

        if open.kind != ViewerTargetKind::File {
            self.viewport
                .state_mut()
                .set_asset(AssetStatus::Error { detail: Str::from_static("Sculpt viewer expects a sculpt file") });
            return Ok(());
        }
        let read = ReadFile { mount: open.mount, path: open.path };
        turn.to(path::<Files>(())).ask(&read, &SculptReadCtx { generation: self.generation })?;
        Ok(())
    }

    #[stage]
    fn on_probe_pin(&mut self, probe: ProbePin, _turn: &mut Turn<'_, Self>) -> Result<Reply<ProbePinReply>, Fault> {
        let label = if self.meta.first_piece.is_empty() {
            self.current_path.as_ref().map_or_else(|| Str::from_static("sculpt"), |p| Str::copy_str(p.as_str()))
        } else {
            self.meta.first_piece.clone()
        };
        let mood = mood_label(self.viewport.state().mood_preset());
        let uv = format_pin_uv(probe.point, self.viewport.state().canvas_size());
        let summary = text!("{label} · {} pieces · {} verts", self.meta.pieces, self.meta.vertices);
        let mut fields = vec![
            (Str::from_static("pieces"), text!("{}", self.meta.pieces)),
            (Str::from_static("vertices"), text!("{}", self.meta.vertices)),
            (Str::from_static("bones"), text!("{}", self.meta.bones)),
            (Str::from_static("expressions"), text!("{}", self.meta.expressions)),
            (Str::from_static("mood"), Str::from_static(mood)),
            (Str::from_static("viewport_uv"), uv),
        ];
        if let Some(ref path_entry) = self.current_path {
            fields.push((Str::from_static("file_path"), Str::copy_str(path_entry.as_str())));
        }
        let status_detail = self.viewport.state().asset().detail();
        if !status_detail.is_empty() {
            fields.push((Str::from_static("status"), status_detail));
        }
        Ok(Reply::Now(ProbePinReply { context: Some(PinContext { summary, fields }) }))
    }

    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.baker.should_retry_on_tick(tick.delta_nanos) {
            self.try_reconnect_baker(turn)?;
        }
        if !self.active {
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
    fn on_file_read(
        &mut self,
        (answered, ctx): (Answered<FileRead>, SculptReadCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx.generation != self.generation {
            return Ok(());
        }
        let Answered::Yes(FileRead::Read { bytes }) = answered else {
            self.viewport
                .state_mut()
                .set_asset(AssetStatus::Error { detail: Str::from_static("Sculpt file could not be read") });
            return Ok(());
        };
        let bytes = turn.read(&bytes).to_vec();

        // Support both full `.sculpt` mesh files (`Sculpt::to_file`) and standalone `Envelope<SculptContents>` blobs.
        if let Ok(sculpt) = Sculpt::from_file(&bytes) {
            let vertices: u32 = sculpt.pieces.iter().map(|piece| piece.vertices.len() as u32).sum();
            let first_piece = sculpt.pieces.first().map_or_else(Str::empty, |piece| piece.name.clone());
            self.meta = SculptMeta {
                pieces: sculpt.pieces.len() as u32,
                vertices,
                bones: sculpt.bones.len() as u32,
                expressions: sculpt.expressions.len() as u32,
                first_piece,
            };
            let character = build_sculpt_preview_character(&sculpt, bytes, |data| turn.put(data))?;
            match self.stage {
                RenderStage::Live(stage_ref) => {
                    if self.entity_entered {
                        turn.to(stage_ref).ask(
                            &Replace { entity: PREVIEW_ENTITY, character },
                            &SculptEnter { generation: ctx.generation },
                        )?;
                    } else {
                        turn.to(stage_ref).ask(
                            &Enter { entity: PREVIEW_ENTITY, at: RigidPose::IDENTITY, character },
                            &SculptEnter { generation: ctx.generation },
                        )?;
                    }
                }
                RenderStage::Unbound => {
                    self.viewport.state_mut().set_asset(AssetStatus::Loaded);
                }
            }
            return Ok(());
        }

        let mut contents_budget = Budget::new(8 * 1024 * 1024);
        if let Ok(contents) = from_envelope_bytes::<SculptContents>(&bytes, &mut contents_budget) {
            let vertices: u32 = contents.pieces.iter().map(|piece| piece.vertices).sum();
            let first_piece = contents.pieces.first().map_or_else(Str::empty, |piece| piece.name.clone());
            self.meta = SculptMeta {
                pieces: contents.pieces.len() as u32,
                vertices,
                bones: contents.bones.len() as u32,
                expressions: contents.expressions.len() as u32,
                first_piece,
            };
            self.viewport.state_mut().set_asset(AssetStatus::Loaded);
            return Ok(());
        }

        self.viewport
            .state_mut()
            .set_asset(AssetStatus::Error { detail: Str::from_static("Unrecognized sculpt file format") });
        Ok(())
    }

    #[answer]
    fn on_entered(
        &mut self,
        (answered, ctx): (Answered<Entered>, SculptEnter),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx.generation != self.generation {
            return Ok(());
        }
        match answered {
            Answered::Yes(Entered::Entered(_)) => {
                self.entity_entered = true;
                self.finish_sculpt_load(turn)?;
            }
            Answered::Yes(Entered::Taken(_)) => {
                self.entity_entered = true;
                self.viewport.state_mut().set_asset(AssetStatus::Loaded);
            }
            Answered::Yes(Entered::Refused(why)) => {
                self.viewport.state_mut().set_asset(AssetStatus::Error { detail: text!("{why:?}") });
            }
            Answered::No(_) => {
                self.viewport
                    .state_mut()
                    .set_asset(AssetStatus::Error { detail: Str::from_static("Stage stopped while entering sculpt") });
            }
        }
        Ok(())
    }

    #[answer]
    fn on_replaced(
        &mut self,
        (answered, ctx): (Answered<Replaced>, SculptEnter),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx.generation != self.generation {
            return Ok(());
        }
        match answered {
            Answered::Yes(Replaced::Replaced(_)) => {
                self.finish_sculpt_load(turn)?;
            }
            Answered::Yes(Replaced::Refused(why)) => {
                self.viewport.state_mut().set_asset(AssetStatus::Error { detail: text!("{why:?}") });
            }
            Answered::Yes(Replaced::Absent(_)) | Answered::No(_) => {
                self.entity_entered = false;
                self.viewport
                    .state_mut()
                    .set_asset(AssetStatus::Error { detail: Str::from_static("Sculpt entity no longer present") });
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

    #[ended]
    fn on_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.baker.handle_ended(&ended) {
            self.try_reconnect_baker(turn)?;
        }
        Ok(())
    }
}

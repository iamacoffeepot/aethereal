//! Interactive 3D Ichor Sculpt viewer stage (`input = SculptContents`, ADR-0009), rendered as a static
//! `Costume::Prop` without a dummy rig.

use crate::host::StageHost;
use crate::state::{AuthoredGround, GroundAsk, PinPickCtx, SingleFileRead, StageDispatch, StageEnter, mood_label};
use aethereal_actor::{
    Answered, Anywhere, Beginning, Ended, Fault, Portability, Reply, Tick, Turn, Upgrades, actor, path,
};
use aethereal_bloomery_stage::{OpenTarget, PinContext, ProbePin, ProbePinReply, StageRect, ViewerTargetKind};
use aethereal_data::{Bound, Budget, Plain, Str, from_envelope_bytes, text};
use aethereal_files::{FileRead, Files, ReadFile};
use aethereal_ichor_asset::{prop_from_sculpt, sculpt_bounds};
use aethereal_ichor_mesh::{BakerDaemon, Baking, Sculpt, SculptContents};
use aethereal_ichor_render::{Entered, Grounded, Output, Picked, Replaced, Stage as IchorStage, Subject};
use aethereal_ichor_viewer::{
    AssetStatus, Fitting, StageCommand, ViewerControls, ViewerState, Viewport as IchorViewport,
    ViewportProps as IchorViewportProps,
};
use aethereal_math::Aabb;
use aethereal_ui::prelude::*;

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

/// Interactive 3D viewer for standalone Ichor sculpt files (`ichor.mesh.sculpt_contents`).
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "bloomery.ichor.sculpt_viewer")]
pub struct SculptViewer {
    #[upgrade(required)]
    ui: Screen,
    #[upgrade(required)]
    viewport: IchorViewport,
    #[upgrade(required)]
    host: StageHost,
    meta: SculptMeta,
}

aethereal_ui::style! {
    sculpt_root { width: fill, height: fill }
}

aethereal_ui::view! { SculptViewer, ui,
    Column { style: sculpt_root,
        self.viewport: IchorViewport { palette: self.host.palette, out => self.on_viewport_command() }
    }
}

impl Controls for SculptViewer {}

#[aethereal_ui::events]
impl SculptViewer {
    fn on_viewport_command(&mut self, turn: &mut Turn<'_, Self>, command: StageCommand) -> Result<(), Fault> {
        self.host.on_viewport_command(&self.viewport, &command, AuthoredGround::Absent, turn)
    }
}

impl SculptViewer {
    /// Returns the viewer's current interactive [`ViewerState`].
    #[must_use]
    pub const fn viewer_state(&self) -> &ViewerState {
        self.viewport.state()
    }

    /// Returns the viewer's underlying [`Screen`] for hit-testing and layout inspection.
    #[must_use]
    pub const fn screen(&self) -> &Screen {
        &self.ui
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
        let (ui, viewport, host) = StageHost::begin(config, ViewerControls::Static, turn)?;
        Ok(Self { ui, viewport, host, meta: SculptMeta::default() })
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
        self.host.active
    }

    #[stage]
    fn on_theme(&mut self, dark: bool) {
        self.host.on_theme(dark);
    }

    #[stage]
    fn on_rect(&mut self, rect: Option<StageRect>) {
        self.host.on_rect(rect);
    }

    #[stage]
    fn on_viewer_active(&mut self, active: bool, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.host.on_viewer_active(&mut self.viewport, active, turn)
    }

    #[stage]
    fn on_open(&mut self, open: OpenTarget, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let generation = self.host.begin_open(&mut self.viewport, &open, AuthoredGround::Absent, turn)?;
        if open.kind != ViewerTargetKind::File {
            self.viewport
                .state_mut()
                .set_asset(AssetStatus::Error { detail: Str::from_static("Sculpt viewer expects a sculpt file") });
            return Ok(());
        }
        let read = ReadFile { mount: open.mount, path: open.path };
        turn.to(path::<Files>(())).ask(&read, &SingleFileRead { generation, reason: open.reason })?;
        Ok(())
    }

    #[stage]
    fn on_probe_pin(&mut self, probe: ProbePin, turn: &mut Turn<'_, Self>) -> Result<Reply<ProbePinReply>, Fault> {
        let label = if self.meta.first_piece.is_empty() {
            self.host.current_path.as_path().map_or_else(|| Str::from_static("sculpt"), |p| Str::copy_str(p.as_str()))
        } else {
            self.meta.first_piece.clone()
        };
        let meta = self.meta.clone();
        let mood = mood_label(self.viewport.state().mood_preset());
        let file_path = self.host.current_path.as_path().map(|p| Str::copy_str(p.as_str()));
        let status_detail = self.viewport.state().asset().detail();

        self.host.handle_probe_pin(
            &self.viewport,
            probe,
            |uv| {
                let summary = text!("{label} · {} pieces · {} verts", meta.pieces, meta.vertices);
                let mut fields = vec![
                    (Str::from_static("pieces"), text!("{}", meta.pieces)),
                    (Str::from_static("vertices"), text!("{}", meta.vertices)),
                    (Str::from_static("bones"), text!("{}", meta.bones)),
                    (Str::from_static("expressions"), text!("{}", meta.expressions)),
                    (Str::from_static("mood"), Str::from_static(mood)),
                    (Str::from_static("viewport_uv"), uv),
                ];
                if let Some(path_entry) = file_path {
                    fields.push((Str::from_static("file_path"), path_entry));
                }
                if !status_detail.is_empty() {
                    fields.push((Str::from_static("status"), status_detail));
                }
                PinContext { summary, fields }
            },
            turn,
        )
    }

    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.host.on_tick(&self.ui, &mut self.viewport, tick, turn)
    }

    #[answer]
    fn on_file_read(
        &mut self,
        (answered, ctx): (Answered<FileRead>, SingleFileRead),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if ctx.generation != self.host.generation {
            return Ok(());
        }
        let bytes = match answered {
            Answered::Yes(FileRead::Read { bytes }) => bytes,
            Answered::Yes(FileRead::Missing) => {
                self.viewport
                    .state_mut()
                    .set_asset(AssetStatus::MissingFile { detail: Str::from_static("Sculpt file is missing") });
                return Ok(());
            }
            Answered::Yes(_) | Answered::No(_) => {
                self.viewport
                    .state_mut()
                    .set_asset(AssetStatus::Error { detail: Str::from_static("Sculpt file could not be read") });
                return Ok(());
            }
        };
        let bytes = turn.read(&bytes).to_vec();

        if let Ok(sculpt) = Sculpt::from_file(&bytes) {
            let vertices: u32 =
                sculpt.pieces.iter().map(|piece| u32::try_from(piece.vertices.len()).unwrap_or(u32::MAX)).sum();
            let first_piece = sculpt.pieces.first().map_or_else(Str::empty, |piece| piece.name.clone());
            let bounds = sculpt_bounds(core::slice::from_ref(&sculpt));
            self.meta = SculptMeta {
                pieces: u32::try_from(sculpt.pieces.len()).unwrap_or(u32::MAX),
                vertices,
                bones: u32::try_from(sculpt.bones.len()).unwrap_or(u32::MAX),
                expressions: u32::try_from(sculpt.expressions.len()).unwrap_or(u32::MAX),
                first_piece,
            };
            self.host.bounds = bounds;
            let detail = self.viewport.state().detail();
            let prop = match prop_from_sculpt(&sculpt, bytes, detail, |data| turn.put(data)) {
                Ok(prop) => prop,
                Err(err) => {
                    self.viewport.state_mut().set_asset(AssetStatus::from(&err));
                    return Ok(());
                }
            };
            let dispatch = self.host.enter_or_replace(Subject::from(prop), ctx.reason, turn)?;
            if dispatch == StageDispatch::Unbound {
                self.host.finish_load(&mut self.viewport, ctx.reason, bounds, AuthoredGround::Absent, turn)?;
            }
            return Ok(());
        }

        let mut contents_budget = Budget::new(8 * 1024 * 1024);
        if let Ok(contents) = from_envelope_bytes::<SculptContents>(&bytes, &mut contents_budget) {
            let vertices: u32 = contents.pieces.iter().map(|piece| piece.vertices).sum();
            let first_piece = contents.pieces.first().map_or_else(Str::empty, |piece| piece.name.clone());
            self.meta = SculptMeta {
                pieces: u32::try_from(contents.pieces.len()).unwrap_or(u32::MAX),
                vertices,
                bones: u32::try_from(contents.bones.len()).unwrap_or(u32::MAX),
                expressions: u32::try_from(contents.expressions.len()).unwrap_or(u32::MAX),
                first_piece,
            };
            self.host.bounds = Aabb::EMPTY;
            self.host.finish_load(&mut self.viewport, ctx.reason, Aabb::EMPTY, AuthoredGround::Absent, turn)?;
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
        (answered, ctx): (Answered<Entered>, StageEnter),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.host.accept_entered(&mut self.viewport, answered, ctx) {
            self.host.finish_load(&mut self.viewport, ctx.reason, self.host.bounds, AuthoredGround::Absent, turn)?;
        }
        Ok(())
    }

    #[answer]
    fn on_replaced(
        &mut self,
        (answered, ctx): (Answered<Replaced>, StageEnter),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.host.accept_replaced(&mut self.viewport, answered, ctx) {
            self.host.finish_load(&mut self.viewport, ctx.reason, self.host.bounds, AuthoredGround::Absent, turn)?;
        }
        Ok(())
    }

    #[answer]
    fn on_fitted(&mut self, (answered, fitting): (Answered<Output>, Fitting)) -> Result<(), Fault> {
        self.viewport.state_mut().fitted(&answered, fitting);
        Ok(())
    }

    #[answer]
    fn on_grounded(&mut self, (answered, ctx): (Answered<Grounded>, GroundAsk)) -> Result<(), Fault> {
        let _ = self.host.accept_grounded(&mut self.viewport, answered, ctx);
        Ok(())
    }

    #[answer]
    fn on_picked(
        &mut self,
        (answered, ctx): (Answered<Picked>, PinPickCtx),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.host.on_picked(answered, ctx, turn)
    }

    #[ended]
    fn on_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.host.on_ended(&ended, turn)
    }
}

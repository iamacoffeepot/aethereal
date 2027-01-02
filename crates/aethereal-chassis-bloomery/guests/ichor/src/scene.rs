//! Interactive 3D Ichor Scene bundle viewer stage (`SceneManifest`, ICDR-0009), combining optional authored terrain
//! and an optional character or prop subject in one [`IchorStage`].

use crate::host::StageHost;
use crate::state::{
    AuthoredGround, DEFAULT_BOUNDS, GroundAsk, ListingBundle, MemAssetSource, PinPickCtx, ReadingBundleFile,
    StageDispatch, StageEnter, StageLeave, mood_label,
};
use aethereal_actor::{Answered, Anywhere, Beginning, Ended, Fault, Portability, Reply, Tick, Turn, Upgrades, actor};
use aethereal_bloomery_stage::{OpenReason, OpenTarget, PinContext, ProbePin, ProbePinReply, StageRect};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_files::{EntriesListed, FileRead, Files};
use aethereal_ichor_asset::{
    AssetManifest, MANIFEST_FILE, SceneManifest, SceneSubject, SceneTerrain, decode_manifest, load_scene,
};
use aethereal_ichor_mesh::{BakerDaemon, Baking};
use aethereal_ichor_render::{Entered, Grounded, Left, Output, Picked, Replaced, Stage as IchorStage, Subject};
use aethereal_ichor_viewer::{
    AssetStatus, Fitting, StageCommand, ViewerControls, ViewerState, Viewport as IchorViewport,
    ViewportProps as IchorViewportProps,
};
use aethereal_math::Aabb;
use aethereal_ui::prelude::*;
use std::collections::BTreeMap;

/// Kind of entity subject active inside a loaded scene bundle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.ichor.scene_subject_kind")]
enum SceneSubjectKind {
    #[default]
    Empty,
    Character,
    Prop,
}

impl SceneSubjectKind {
    const fn label(self) -> &'static str {
        match self {
            Self::Empty => "none",
            Self::Character => "character",
            Self::Prop => "prop",
        }
    }
}

/// Metadata extracted from a loaded [`SceneManifest`] bundle.
#[derive(Debug, Clone, Default, Plain)]
#[kind(name = "bloomery.ichor.scene_meta")]
struct SceneMeta {
    asset_name: Str,
    authored_ground: AuthoredGround,
    subject_kind: SceneSubjectKind,
    pending_stage_loads: u8,
}

/// Interactive 3D viewer for Ichor scene bundles (`ichor.asset.bin` holding a `SceneManifest` `Envelope`).
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "bloomery.ichor.scene_viewer")]
pub struct SceneViewer {
    #[upgrade(required)]
    ui: Screen,
    #[upgrade(required)]
    viewport: IchorViewport,
    #[upgrade(required)]
    host: StageHost,
    meta: SceneMeta,
}

aethereal_ui::style! {
    scene_root { width: fill, height: fill }
}

aethereal_ui::view! { SceneViewer, ui,
    Column { style: scene_root,
        self.viewport: IchorViewport { palette: self.host.palette, out => self.on_viewport_command() }
    }
}

impl Controls for SceneViewer {}

#[aethereal_ui::events]
impl SceneViewer {
    fn on_viewport_command(&mut self, turn: &mut Turn<'_, Self>, command: StageCommand) -> Result<(), Fault> {
        self.host.on_viewport_command(&self.viewport, &command, self.meta.authored_ground, turn)
    }
}

impl SceneViewer {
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

    fn complete_one_load(&mut self, reason: OpenReason, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.meta.pending_stage_loads = self.meta.pending_stage_loads.saturating_sub(1);
        if self.meta.pending_stage_loads == 0 {
            self.host.finish_load(&mut self.viewport, reason, self.host.bounds, self.meta.authored_ground, turn)?;
        }
        Ok(())
    }

    fn load_bundle(
        &mut self,
        files: BTreeMap<Str, Vec<u8>>,
        reason: OpenReason,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(manifest_bytes) = files.get(MANIFEST_FILE) {
            if let Ok(AssetManifest { name, .. }) = decode_manifest(manifest_bytes) {
                self.meta.asset_name = name;
            }
        }

        let source = MemAssetSource::new(files);
        let detail = self.viewport.state().detail();
        let loaded = match load_scene(&source, detail, |bytes| turn.put(bytes)) {
            Ok(loaded) => loaded,
            Err(err) => {
                self.viewport.state_mut().set_asset(AssetStatus::from(&err));
                return Ok(());
            }
        };

        let mut pending: u8 = 0;
        let mut bounds = Aabb::EMPTY;

        match loaded.terrain {
            SceneTerrain::Present(terrain) => {
                self.meta.authored_ground = AuthoredGround::Present;
                bounds = terrain.bounds();
                let dispatch = self.host.lay_terrain(terrain.terrain_bytes, terrain.materials, reason, turn)?;
                if dispatch == StageDispatch::Pending {
                    pending += 1;
                }
            }
            SceneTerrain::Absent => {
                self.meta.authored_ground = AuthoredGround::Absent;
            }
        }

        match loaded.subject {
            SceneSubject::Character(character) => {
                self.meta.subject_kind = SceneSubjectKind::Character;
                self.viewport.state_mut().set_controls(ViewerControls::Character);
                bounds = if bounds.is_empty() {
                    DEFAULT_BOUNDS
                } else {
                    bounds.union(DEFAULT_BOUNDS)
                };
                let dispatch = self.host.enter_or_replace(Subject::Character(character), reason, turn)?;
                if dispatch == StageDispatch::Pending {
                    pending += 1;
                }
            }
            SceneSubject::Prop(prop) => {
                self.meta.subject_kind = SceneSubjectKind::Prop;
                let controls = if self.meta.authored_ground == AuthoredGround::Present {
                    ViewerControls::Terrain
                } else {
                    ViewerControls::Static
                };
                self.viewport.state_mut().set_controls(controls);
                bounds = if bounds.is_empty() {
                    DEFAULT_BOUNDS
                } else {
                    bounds.union(DEFAULT_BOUNDS)
                };
                let dispatch = self.host.enter_or_replace(Subject::Prop(prop), reason, turn)?;
                if dispatch == StageDispatch::Pending {
                    pending += 1;
                }
            }
            SceneSubject::Empty => {
                self.meta.subject_kind = SceneSubjectKind::Empty;
                self.viewport.state_mut().set_controls(ViewerControls::Terrain);
                self.host.leave_entity(turn)?;
            }
        }

        self.host.bounds = bounds;
        self.meta.pending_stage_loads = pending;
        if pending == 0 {
            self.host.finish_load(&mut self.viewport, reason, self.host.bounds, self.meta.authored_ground, turn)?;
        }
        Ok(())
    }
}

#[aethereal_bloomery_stage::stage(
    label = "Scene",
    input = SceneManifest,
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
impl SceneViewer {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let (ui, viewport, host) = StageHost::begin(config, ViewerControls::Character, turn)?;
        Ok(Self { ui, viewport, host, meta: SceneMeta::default() })
    }

    #[stage]
    fn summary(&self) -> Str {
        if self.meta.asset_name.is_empty() {
            Str::from_static("Scene bundle")
        } else {
            self.meta.asset_name.clone()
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
        self.host.open_bundle(&mut self.viewport, open, self.meta.authored_ground, turn)
    }

    #[stage]
    fn on_probe_pin(&mut self, probe: ProbePin, turn: &mut Turn<'_, Self>) -> Result<Reply<ProbePinReply>, Fault> {
        let name = if self.meta.asset_name.is_empty() {
            self.host.current_path.as_path().map_or_else(|| Str::from_static("scene"), |p| Str::copy_str(p.as_str()))
        } else {
            self.meta.asset_name.clone()
        };
        let meta = self.meta.clone();
        let mood = mood_label(self.viewport.state().mood_preset());
        let bundle_path = self.host.current_path.as_path().map(|p| Str::copy_str(p.as_str()));
        let status_detail = self.viewport.state().asset().detail();
        let terrain_label = match meta.authored_ground {
            AuthoredGround::Present => "present",
            AuthoredGround::Absent => "absent",
        };

        self.host.handle_probe_pin(
            &self.viewport,
            probe,
            |uv| {
                let summary = text!("{name} · {mood}");
                let mut fields = vec![
                    (Str::from_static("asset"), name),
                    (Str::from_static("terrain"), Str::from_static(terrain_label)),
                    (Str::from_static("subject"), Str::from_static(meta.subject_kind.label())),
                    (Str::from_static("mood"), Str::from_static(mood)),
                    (Str::from_static("viewport_uv"), uv),
                ];
                if let Some(path_entry) = bundle_path {
                    fields.push((Str::from_static("bundle_path"), path_entry));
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
    fn on_entries_listed(
        &mut self,
        (answered, ctx): (Answered<EntriesListed>, ListingBundle),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.host.on_entries_listed(
            &mut self.viewport,
            answered,
            ctx,
            "Scene bundle could not be listed",
            "Empty scene bundle directory",
            turn,
        )
    }

    #[answer]
    fn on_file_read(
        &mut self,
        (answered, ctx): (Answered<FileRead>, ReadingBundleFile),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some((files, reason)) = self.host.collect_bundle_file(answered, ctx, turn) {
            self.load_bundle(files, reason, turn)?;
        }
        Ok(())
    }

    #[answer]
    fn on_entered(
        &mut self,
        (answered, ctx): (Answered<Entered>, StageEnter),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.host.accept_entered(&mut self.viewport, answered, ctx) {
            self.complete_one_load(ctx.reason, turn)?;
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
            self.complete_one_load(ctx.reason, turn)?;
        }
        Ok(())
    }

    #[answer]
    fn on_left(&mut self, _answered: (Answered<Left>, StageLeave)) -> Result<(), Fault> {
        Ok(())
    }

    #[answer]
    fn on_fitted(&mut self, (answered, fitting): (Answered<Output>, Fitting)) -> Result<(), Fault> {
        self.viewport.state_mut().fitted(&answered, fitting);
        Ok(())
    }

    #[answer]
    fn on_grounded(
        &mut self,
        (answered, ctx): (Answered<Grounded>, GroundAsk),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(reason) = self.host.accept_grounded(&mut self.viewport, answered, ctx) {
            self.complete_one_load(reason, turn)?;
        }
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

//! Interactive 3D Ichor Terrain bundle viewer stage (`TerrainManifest`, ICDR-0009).

use crate::host::StageHost;
use crate::state::{
    AuthoredGround, GroundAsk, ListingBundle, MemAssetSource, PinPickCtx, ReadingBundleFile, StageDispatch, mood_label,
};
use aethereal_actor::{Answered, Anywhere, Beginning, Ended, Fault, Portability, Reply, Tick, Turn, Upgrades, actor};
use aethereal_bloomery_stage::{OpenReason, OpenTarget, PinContext, ProbePin, ProbePinReply, StageRect};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_files::{EntriesListed, FileRead, Files};
use aethereal_ichor_asset::{AssetManifest, MANIFEST_FILE, TerrainManifest, decode_manifest, load_terrain};
use aethereal_ichor_mesh::{BakerDaemon, Baking};
use aethereal_ichor_render::{Grounded, Output, Picked, Stage as IchorStage};
use aethereal_ichor_viewer::{
    AssetStatus, Fitting, StageCommand, ViewerControls, ViewerState, Viewport as IchorViewport,
    ViewportProps as IchorViewportProps,
};
use aethereal_ui::prelude::*;
use std::collections::BTreeMap;

/// Metadata extracted from a loaded [`TerrainManifest`] bundle.
#[derive(Debug, Clone, Default, Plain)]
#[kind(name = "bloomery.ichor.terrain_meta")]
struct TerrainMeta {
    asset_name: Str,
    columns: u32,
    rows: u32,
    cell_meters: f32,
    material_count: u32,
}

/// Interactive 3D viewer for Ichor heightfield terrain bundles (`ichor.asset.bin` holding a `TerrainManifest`
/// `Envelope`).
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "bloomery.ichor.terrain_viewer")]
pub struct TerrainViewer {
    #[upgrade(required)]
    ui: Screen,
    #[upgrade(required)]
    viewport: IchorViewport,
    #[upgrade(required)]
    host: StageHost,
    meta: TerrainMeta,
}

aethereal_ui::style! {
    terrain_root { width: fill, height: fill }
}

aethereal_ui::view! { TerrainViewer, ui,
    Column { style: terrain_root,
        self.viewport: IchorViewport { palette: self.host.palette, out => self.on_viewport_command() }
    }
}

impl Controls for TerrainViewer {}

#[aethereal_ui::events]
impl TerrainViewer {
    fn on_viewport_command(&mut self, turn: &mut Turn<'_, Self>, command: StageCommand) -> Result<(), Fault> {
        self.host.on_viewport_command(&self.viewport, &command, AuthoredGround::Present, turn)
    }
}

impl TerrainViewer {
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
        let loaded = match load_terrain(&source, |bytes| turn.put(bytes)) {
            Ok(loaded) => loaded,
            Err(err) => {
                self.viewport.state_mut().set_asset(AssetStatus::from(&err));
                return Ok(());
            }
        };

        let columns = loaded.terrain.columns;
        let rows =
            u32::try_from(loaded.terrain.heights_meters.len()).unwrap_or(u32::MAX).checked_div(columns).unwrap_or(0);
        let bounds = loaded.bounds();
        self.meta.columns = columns;
        self.meta.rows = rows;
        self.meta.cell_meters = loaded.terrain.cell_meters;
        self.meta.material_count = u32::try_from(loaded.materials.len()).unwrap_or(u32::MAX);
        self.host.bounds = bounds;

        let dispatch = self.host.lay_terrain(loaded.terrain_bytes, loaded.materials, reason, turn)?;
        if dispatch == StageDispatch::Unbound {
            self.host.finish_load(&mut self.viewport, reason, bounds, AuthoredGround::Present, turn)?;
        }
        Ok(())
    }
}

#[aethereal_bloomery_stage::stage(
    label = "Terrain",
    input = TerrainManifest,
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
impl TerrainViewer {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let (ui, viewport, host) = StageHost::begin(config, ViewerControls::Terrain, turn)?;
        Ok(Self { ui, viewport, host, meta: TerrainMeta::default() })
    }

    #[stage]
    fn summary(&self) -> Str {
        if self.meta.asset_name.is_empty() {
            Str::from_static("Terrain bundle")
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
        self.host.open_bundle(&mut self.viewport, open, AuthoredGround::Present, turn)
    }

    #[stage]
    fn on_probe_pin(&mut self, probe: ProbePin, turn: &mut Turn<'_, Self>) -> Result<Reply<ProbePinReply>, Fault> {
        let name = if self.meta.asset_name.is_empty() {
            self.host.current_path.as_path().map_or_else(|| Str::from_static("terrain"), |p| Str::copy_str(p.as_str()))
        } else {
            self.meta.asset_name.clone()
        };
        let meta = self.meta.clone();
        let mood = mood_label(self.viewport.state().mood_preset());
        let bundle_path = self.host.current_path.as_path().map(|p| Str::copy_str(p.as_str()));
        let status_detail = self.viewport.state().asset().detail();

        self.host.handle_probe_pin(
            &self.viewport,
            probe,
            |uv| {
                let summary = text!("{name} · {}x{} · {mood}", meta.columns, meta.rows);
                let mut fields = vec![
                    (Str::from_static("asset"), name),
                    (Str::from_static("grid"), text!("{}x{}", meta.columns, meta.rows)),
                    (Str::from_static("cell_meters"), text!("{:.2}", meta.cell_meters)),
                    (Str::from_static("materials"), text!("{}", meta.material_count)),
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
            "Terrain bundle could not be listed",
            "Empty terrain bundle directory",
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
            self.host.finish_load(&mut self.viewport, reason, self.host.bounds, AuthoredGround::Present, turn)?;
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

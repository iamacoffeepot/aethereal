//! Interactive 3D Ichor Character bundle viewer stage (`CharacterManifest`, ICDR-0009).

use crate::host::StageHost;
use crate::state::{
    AuthoredGround, DEFAULT_BOUNDS, GroundAsk, ListingBundle, MemAssetSource, PinPickCtx, ReadingBundleFile,
    StageDispatch, StageEnter, mood_label,
};
use aethereal_actor::{Answered, Anywhere, Beginning, Ended, Fault, Portability, Reply, Tick, Turn, Upgrades, actor};
use aethereal_bloomery_stage::{OpenReason, OpenTarget, PinContext, ProbePin, ProbePinReply, StageRect};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_files::{EntriesListed, FileRead, Files};
use aethereal_ichor_asset::{
    AssetManifest, CharacterManifest, MANIFEST_FILE, RigBinding, decode_manifest, load_character,
};
use aethereal_ichor_mesh::{BakerDaemon, Baking};
use aethereal_ichor_render::{Entered, Grounded, Output, Picked, Replaced, Stage as IchorStage, Subject};
use aethereal_ichor_viewer::{
    AssetStatus, Fitting, StageCommand, ViewerControls, ViewerState, Viewport as IchorViewport,
    ViewportProps as IchorViewportProps,
};
use aethereal_ui::prelude::*;
use std::collections::BTreeMap;

/// Metadata extracted from a loaded [`CharacterManifest`].
#[derive(Debug, Clone, Default, Plain)]
#[kind(name = "bloomery.ichor.character_meta")]
struct CharacterMeta {
    asset_name: Str,
    rig_family: Str,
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
    host: StageHost,
    meta: CharacterMeta,
}

aethereal_ui::style! {
    character_root { width: fill, height: fill }
}

aethereal_ui::view! { CharacterViewer, ui,
    Column { style: character_root,
        self.viewport: IchorViewport { palette: self.host.palette, out => self.on_viewport_command() }
    }
}

impl Controls for CharacterViewer {}

#[aethereal_ui::events]
impl CharacterViewer {
    fn on_viewport_command(&mut self, turn: &mut Turn<'_, Self>, command: StageCommand) -> Result<(), Fault> {
        self.host.on_viewport_command(&self.viewport, &command, AuthoredGround::Absent, turn)
    }
}

impl CharacterViewer {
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
            if let Ok(AssetManifest { name, rig_family, .. }) = decode_manifest(manifest_bytes) {
                self.meta.asset_name = name;
                self.meta.rig_family = match rig_family {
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

        let dispatch = self.host.enter_or_replace(Subject::from(character), reason, turn)?;
        if dispatch == StageDispatch::Unbound {
            self.host.finish_load(&mut self.viewport, reason, DEFAULT_BOUNDS, AuthoredGround::Absent, turn)?;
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
        let (ui, viewport, host) = StageHost::begin(config, ViewerControls::Character, turn)?;
        Ok(Self { ui, viewport, host, meta: CharacterMeta::default() })
    }

    #[stage]
    fn summary(&self) -> Str {
        if self.meta.asset_name.is_empty() {
            Str::from_static("Character bundle")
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
        self.host.open_bundle(&mut self.viewport, open, AuthoredGround::Absent, turn)
    }

    #[stage]
    fn on_probe_pin(&mut self, probe: ProbePin, turn: &mut Turn<'_, Self>) -> Result<Reply<ProbePinReply>, Fault> {
        let name = if self.meta.asset_name.is_empty() {
            self.host
                .current_path
                .as_path()
                .map_or_else(|| Str::from_static("character"), |p| Str::copy_str(p.as_str()))
        } else {
            self.meta.asset_name.clone()
        };
        let rig_family = self.meta.rig_family.clone();
        let mood = mood_label(self.viewport.state().mood_preset());
        let bundle_path = self.host.current_path.as_path().map(|p| Str::copy_str(p.as_str()));
        let status_detail = self.viewport.state().asset().detail();

        self.host.handle_probe_pin(
            &self.viewport,
            probe,
            |uv| {
                let summary = if rig_family.is_empty() {
                    text!("{name} · {mood}")
                } else {
                    text!("{name} · {rig_family} · {mood}")
                };
                let mut fields = vec![
                    (Str::from_static("asset"), name),
                    (Str::from_static("mood"), Str::from_static(mood)),
                    (Str::from_static("viewport_uv"), uv),
                ];
                if !rig_family.is_empty() {
                    fields.push((Str::from_static("rig_family"), rig_family));
                }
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
            "Character bundle could not be listed",
            "Empty character bundle directory",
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
            self.host.finish_load(&mut self.viewport, ctx.reason, DEFAULT_BOUNDS, AuthoredGround::Absent, turn)?;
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
            self.host.finish_load(&mut self.viewport, ctx.reason, DEFAULT_BOUNDS, AuthoredGround::Absent, turn)?;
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

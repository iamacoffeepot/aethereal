//! What owns a picture (ICDR-0001, ICDR-0004).

#[cfg(feature = "host")]
mod bootstrap;
mod run;
mod state;
mod target;

pub use run::{Block, picked};
#[cfg(test)]
pub use run::{Effects, air_block, main_frame};
pub use state::Scene;
pub use state::Studio;
pub use target::{Output, OutputTexture, Resize, Screen, StageTarget};

use crate::performer::{Footprint, GroundLaid, Performed, Restaged};
use crate::pick::{Pick, Picked};
use crate::{
    Direct, Enter, Entered, EntityLights, Grounded, Leave, Left, Look, Mount, Performer, Replace, Replaced, Restyle,
    Restyled, SetGround, SetMood, SetSuspended, SetTimeScale, SetWind, Share, Shared, StepStage, StorybookMood,
};
use aethereal_actor::{
    Answered, Anywhere, Beginning, Ended, Fault, Portability, Prepare, ProtocolRef, Reply, Tick, Turn, Upgrades, actor,
};
use aethereal_data::{Bound, Plain};
use aethereal_ichor_mesh::{Baker, BakerConfig, Baking};
use aethereal_render::Renderer;
use aethereal_render::effect::Effected;
use aethereal_render::frame::{Framed, Shaped, Size};
use aethereal_render::program::Programmed;
use aethereal_render::readback::TargetPixels;
use aethereal_render::storage::Stored;
use aethereal_render::texture::TextureFormat;
use aethereal_render::uniforms::Uniformed;
use aethereal_window::{Event, Window};
use state::{Act, Clock, Gating, Showing};

/// What [`Stage`] begins with.
#[derive(Debug, Clone, Copy, PartialEq, Bound)]
#[kind(name = "ichor.render.stage_config")]
pub struct StageConfig {
    /// Where its picture is drawn.
    pub target: StageTarget,
    /// The mood it opens in.
    pub mood: StorybookMood,
    /// Where it is first seen from. A stage given a bad one does not begin.
    pub look: Look,
    /// Who bakes its forms and its ground.
    pub baker: BakerSource,
}

/// Which [`Baker`] a [`Stage`] asks for its meshes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "ichor.render.baker_source")]
pub enum BakerSource {
    /// One of its own, which it stands up beneath itself and which ends with it. A host with one thread wants
    /// [`Pace::EachTick`](aethereal_ichor_mesh::Pace::EachTick).
    Owned(BakerConfig),
    /// One that stands already, such as a program's root or one that several stages share.
    At(ProtocolRef<Baking>),
}

impl Default for BakerSource {
    fn default() -> Self {
        Self::Owned(BakerConfig::default())
    }
}

/// Told to [`Stage`] (and forwarded to its performers): switches which baker bakes future forms and grounds without
/// tearing down the stage, its camera, or its performers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "ichor.render.set_baker")]
pub struct SetBaker {
    /// The new baker speaking [`Baking`].
    pub baker: ProtocolRef<Baking>,
}

/// Told to [`Stage`]: closes it, with every performer and the baker it stood up for itself. One that it was handed
/// ([`BakerSource::At`]) goes on. The renderer lets go of all they drew with, the texture among it, and what was asked
/// and not answered yet is answered that the stage ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.close")]
pub struct Close;

/// Told by a stage to itself as it begins beneath a parent: to watch it, once whatever began in the same step stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.watch_parent")]
pub struct WatchParent;

/// Owns a picture, a window's or a texture's: its frames and programs, its mood, its camera, its lights, and its time.
/// Each entity, and the ground, is drawn by a [`Performer`] it calls.
///
/// It is a root, or any actor's child, one beneath each, and is asked through a reference held, as it stands in no one
/// place. In a texture it draws wherever it stands, as a texture frame is drawn from its maker's list (ADR-0055). On a
/// window it is drawn only where the program's root list or its parent's list calls it.
///
/// It stands until it is told to [`Close`], and a child closes as well once its parent has ended, however that came
/// about: an actor that spawns one owes it nothing as it closes.
#[derive(Bound, Portability, Upgrades)]
#[kind(name = "ichor.render.stage")]
pub struct Stage {
    #[upgrade(required)]
    target: StageTarget,
    #[upgrade(required)]
    baker: ProtocolRef<Baking>,
    #[upgrade(required)]
    pub scene: Scene,
    #[upgrade(required)]
    pub clock: Clock,
    #[upgrade(required)]
    showing: Showing,
    #[upgrade(required)]
    gating: Gating,
    #[upgrade(required)]
    act: Act,
}

/// What the stage asked the renderer for as it was set up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.fixture")]
pub enum Fixture {
    Scene,
    Lights,
    Air,
    Across,
    Down,
    AcrossWide,
    DownWide,
    MainFrame,
    /// The main frame at another size.
    ResizedFrame,
    /// The colour format of what the main frame ends on.
    EndFormat,
    InkedEffect,
    GlareEffect,
    SoftenEffect,
    GlowEffect,
    HaloEffect,
    ComposeEffect,
    CastsProgram,
    CensusProgram,
    CensusSheetsProgram,
    SurfacesProgram,
    SurfacesSheetsProgram,
    VeilsProgram,
}

/// Which performance the stage asked for, by the number it gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.awaiting")]
pub struct Awaiting {
    number: u64,
}

/// Which performer the stage asked to move to another frame, by its key, and in which round of asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.rehanging")]
pub struct Rehanging {
    round: u64,
    key: u64,
}

/// Which GPU target of a [`Pick`] readback is being answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.pick_target")]
pub enum PickTarget {
    Census,
    Depth,
}

/// Ask context for `Renderer::ReadFrameTarget` during a [`Pick`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.picking_target")]
pub struct PickingTarget {
    pub id: u64,
    pub target: PickTarget,
}

/// Ask context for `Performer::EnrichPick` during a [`Pick`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.picking_enrich")]
pub struct PickingEnrich {
    pub id: u64,
}

/// Ask context for `Performer::restyle` during a [`Restyle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.restyling")]
pub struct Restyling {
    pub id: u64,
}

/// What a program begins its [`Stage`] by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.stage_settings")]
#[settings]
pub struct StageSettings {
    /// Where the stage's picture is drawn.
    pub opens: Opens,
}

/// Where a program's [`Stage`] opens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.opens")]
pub enum Opens {
    /// On the first window the program opened.
    #[default]
    FirstWindow,
    /// Into a texture of its own, as [`StageTarget::Texture`].
    Offscreen { size: Size, format: TextureFormat },
}

#[actor(parent = Anywhere, depends(Renderer, Window), spawns(Baker, Performer))]
impl Stage {
    fn begin(config: StageConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(&config, turn)
    }

    #[tell]
    fn event(&mut self, event: Event, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_event(&event, turn)
    }

    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_tick(&tick, turn)
    }

    #[on]
    fn prepare(&mut self, _: Prepare, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_prepare(turn)
    }

    #[request]
    fn enter(&mut self, enter: Enter, turn: &mut Turn<'_, Self>) -> Result<Reply<Entered>, Fault> {
        self.handle_enter(enter, turn)
    }

    #[request]
    fn replace(&mut self, replace: Replace, turn: &mut Turn<'_, Self>) -> Result<Reply<Replaced>, Fault> {
        self.handle_replace(replace, turn)
    }

    #[request]
    fn restyle(&mut self, restyle: Restyle, turn: &mut Turn<'_, Self>) -> Result<Reply<Restyled>, Fault> {
        self.handle_restyle(restyle, turn)
    }

    #[request]
    fn leave(&mut self, leave: Leave, turn: &mut Turn<'_, Self>) -> Result<Reply<Left>, Fault> {
        self.handle_leave(leave, turn)
    }

    #[request]
    fn set_ground(&mut self, ground: SetGround, turn: &mut Turn<'_, Self>) -> Result<Reply<Grounded>, Fault> {
        self.handle_set_ground(ground, turn)
    }

    #[request]
    fn share(&mut self, _: Share, turn: &mut Turn<'_, Self>) -> Result<Reply<Shared>, Fault> {
        self.handle_share(turn)
    }

    #[request]
    fn output_texture(&mut self, _: OutputTexture, turn: &mut Turn<'_, Self>) -> Result<Reply<Output>, Fault> {
        self.handle_output_texture(turn)
    }

    #[request]
    fn resize(&mut self, resize: Resize, turn: &mut Turn<'_, Self>) -> Result<Reply<Output>, Fault> {
        self.handle_resize(resize, turn)
    }

    #[request]
    fn pick(&mut self, pick: Pick, turn: &mut Turn<'_, Self>) -> Result<Reply<Picked>, Fault> {
        self.handle_pick(pick, turn)
    }

    #[tell]
    fn direct(&mut self, direct: Direct, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_direct(direct, turn)
    }

    #[tell]
    fn set_mood(&mut self, set: SetMood) -> Result<(), Fault> {
        self.handle_set_mood(set);

        Ok(())
    }

    #[tell]
    fn set_wind(&mut self, set: SetWind, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_set_wind(set, turn);

        Ok(())
    }

    #[tell]
    fn set_time_scale(&mut self, set: SetTimeScale, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_set_time_scale(set, turn);

        Ok(())
    }

    #[tell]
    fn step_stage(&mut self, step: StepStage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_step_stage(step, turn);

        Ok(())
    }

    #[tell]
    fn set_suspended(&mut self, set: SetSuspended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_set_suspended(set, turn)
    }

    #[tell]
    fn set_baker(&mut self, set: SetBaker, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_set_baker(set, turn)
    }

    #[tell]
    fn watch_parent(&mut self, _: WatchParent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(parent) = turn.parent() {
            turn.watch(parent);
        }

        Ok(())
    }

    #[tell]
    fn close(&mut self, _: Close, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stand_down(turn)
    }

    #[tell]
    fn mount(&mut self, mount: Mount, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_mount(mount, turn);

        Ok(())
    }

    #[tell]
    fn look(&mut self, look: Look, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_look(look, turn)
    }

    #[tell]
    fn lights(&mut self, lights: EntityLights) -> Result<(), Fault> {
        self.handle_lights(lights);

        Ok(())
    }

    #[tell]
    fn footprint(&mut self, footprint: Footprint) -> Result<(), Fault> {
        self.handle_footprint(footprint);

        Ok(())
    }

    #[tell]
    fn ground_laid(&mut self, laid: GroundLaid, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_ground_laid(laid, turn)
    }

    /// The parent ended, as nobody else is watched.
    #[ended]
    fn ended(&mut self, _: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stand_down(turn)
    }

    #[answer]
    fn performed(&mut self, mail: (Answered<Performed>, Awaiting), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_performed(mail, turn)
    }

    #[answer]
    fn restaged(&mut self, mail: (Answered<Restaged>, Rehanging), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_restaged(mail, turn)
    }

    #[answer]
    fn shaped(&mut self, mail: (Answered<Shaped>, Fixture), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_shaped(mail, turn)
    }

    #[answer]
    fn uniformed(&mut self, mail: (Answered<Uniformed>, Fixture), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_uniformed(mail, turn)
    }

    #[answer]
    fn stored(&mut self, mail: (Answered<Stored>, Fixture), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_stored(mail, turn)
    }

    #[answer]
    fn effected(&mut self, mail: (Answered<Effected>, Fixture), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_effected(mail, turn)
    }

    #[answer]
    fn programmed(&mut self, mail: (Answered<Programmed>, Fixture), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_programmed(mail, turn)
    }

    #[answer]
    fn framed(&mut self, mail: (Answered<Framed>, Fixture), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_framed(mail, turn)
    }

    #[answer]
    fn target_pixels(
        &mut self,
        mail: (Answered<TargetPixels>, PickingTarget),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_target_pixels(mail, turn)
    }

    #[answer]
    fn pick_enriched(
        &mut self,
        mail: (Answered<Picked>, PickingEnrich),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_pick_enriched(mail, turn)
    }

    #[answer]
    fn restyled(&mut self, mail: (Answered<Restyled>, Restyling), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_restyled(mail, turn)
    }
}

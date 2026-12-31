//! What runs a performer.

mod fineness;
mod fitting;
mod lens;
mod part;
mod restaging;

pub use lens::Lens;
pub use part::MOST_ADVANCED_NANOS;

use super::state::{Act, Fitting, Hanging, Next, Sewn, Stitch, Underfoot, Wardrobe};
use super::{
    Advance, Floor, Footprint, GroundLaid, Perform, Performed, Performer, PerformerConfig, Piece, Role, Sewing, Vantage,
};
use crate::{CharacterRefused, EntityLights};
use aethereal_actor::{Answered, Beginning, Bytes, Fault, Level, Reply, Turn, path};
use aethereal_ichor_mesh::{BakeRefused, Baked};
use aethereal_ichor_rig::{Footing, Ground, Intent};
use aethereal_ichor_sdf::{Heights, Terrain};
use aethereal_math::Vec3;
use aethereal_render::Renderer;
use aethereal_render::mesh::Meshed;
use aethereal_render::placement::Placed;
use aethereal_render::storage::Stored;
use aethereal_render::uniforms::Uniformed;
use core::fmt::Debug;
use core::mem;
use part::{Baking, read, terrain};

impl Ground for Underfoot {
    fn under(&self, foot: Vec3) -> Footing {
        match self {
            Self::Level => Footing::On { height_meters: 0.0, normal: Vec3::Y },
            Self::Terrain(heights) => heights.under(foot),
        }
    }
}

impl Floor {
    /// The ground its bytes hold. They were baked, so they are a terrain, and level ground stands in for none.
    fn read(&self, document: impl FnOnce(&Bytes) -> Option<Terrain>) -> Underfoot {
        match self {
            Self::Level => Underfoot::Level,
            Self::Terrain(terrain) => {
                let heights = document(terrain).and_then(|terrain| Heights::new(&terrain).ok());
                heights.map_or(Underfoot::Level, Underfoot::Terrain)
            }
        }
    }
}

impl Performer {
    pub fn handle_begin(config: &PerformerConfig, turn: &mut Beginning<'_, Self>) -> Self {
        turn.watch(turn.parent());
        let underfoot = config.floor.read(|terrain| read(turn.read(terrain)));

        Self {
            role: config.role,
            studio: config.studio,
            baker: config.baker,
            underfoot,
            vantage: config.vantage,
            intent: Intent::REST,
            spare_nanos: 0,
            act: Act::Offstage,
            next: Next::Nothing,
            hanging: Hanging::Settled,
            fittings: 0,
        }
    }

    pub fn handle_perform(&mut self, perform: Perform, turn: &mut Turn<'_, Self>) -> Result<Reply<Performed>, Fault> {
        self.supersede(turn)?;
        let terrain = terrain(&perform.costume);
        let (part, materials, likeness, baking) = match perform.costume.read(self.role, turn) {
            Ok(read) => read,
            Err(refused) => return Ok(Reply::Now(Performed::Refused(refused))),
        };

        let number = self.number();
        let sewing = Sewing { number, what: Piece::Bake };
        match baking {
            Baking::Form(bake) => turn.to(self.baker).ask(&bake, &sewing)?,
            Baking::Ground(bake) => turn.to(self.baker).ask(&bake, &sewing)?,
        };
        let (held, later) = turn.hold();
        self.next = Next::Fitting(Box::new(Fitting {
            number,
            held,
            part,
            materials,
            likeness,
            terrain: terrain.into_iter().collect(),
            stitch: Stitch::Baking,
            wardrobe: Wardrobe::default(),
        }));

        Ok(Reply::Later(later))
    }

    /// The number of the next fitting, or of the next move to another frame.
    pub const fn number(&mut self) -> u64 {
        let number = self.fittings;
        self.fittings += 1;
        number
    }

    /// Lets go of what was being made, for something newer. A bake still under way is interrupted by the next one asked
    /// for, and what the renderer has yet to answer is released as it comes.
    fn supersede(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drop_fitting(CharacterRefused::Superseded, turn)
    }

    fn drop_fitting(&mut self, why: CharacterRefused, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Next::Fitting(fitting) = mem::replace(&mut self.next, Next::Nothing) {
            fitting.wardrobe.release(turn)?;
            turn.answer(fitting.held, &Performed::Refused(why))?;
        }

        self.tell_restaged(turn)
    }

    pub fn handle_direct(&mut self, intent: Intent) {
        self.intent = intent;
    }

    pub fn handle_vantage(&mut self, vantage: Vantage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.vantage = vantage;
        self.refine(turn)
    }

    /// Swaps in what is ready, steps the rig, and writes the pose, all in one turn, so that nothing is drawn half
    /// changed (ICDR-0001). None of it waits for time to pass, so who enters a paused stage is seen at once. When no
    /// time passes and nothing is ready to swap, nothing is written so a paused stage stays idle. What is ready in the
    /// stage's next frame waits for that one.
    pub fn handle_advance(&mut self, advance: Advance, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_settled = matches!(self.hanging, Hanging::Settled);
        match mem::replace(&mut self.next, Next::Nothing) {
            Next::Fitting(fitting) if is_settled && fitting.stitch == Stitch::Ready => {
                self.swap(*fitting, advance, turn)
            }
            next => {
                self.next = next;
                if advance.delta_nanos == 0 {
                    return Ok(());
                }
                self.step(advance);
                self.show(turn)
            }
        }
    }

    /// Swaps in `fitting`, and moves what is drawn then on by `advance`.
    pub fn swap(&mut self, fitting: Fitting, advance: Advance, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Fitting { held, mut part, wardrobe, terrain, .. } = fitting;
        let followed = match &self.act {
            Act::On { part: last, .. } => part.follow(last),
            Act::Offstage => Ok(()),
        };
        if let Err(refused) = followed {
            wardrobe.release(turn)?;
            turn.answer(held, &Performed::Refused(refused))?;
            self.step(advance);
            return self.show(turn);
        }
        // New soles may be of another length, and a new rig was given no ground.
        part.replant(&self.underfoot);

        let drawn = wardrobe.list();
        let last = mem::replace(&mut self.act, Act::On { part, wardrobe });
        self.step(advance);
        self.show(turn)?;
        turn.to(path::<Renderer>(())).send(&drawn)?;
        if let Act::On { wardrobe, .. } = last {
            wardrobe.release(turn)?;
        }
        for terrain in terrain {
            turn.to(turn.parent()).send(&GroundLaid { terrain })?;
        }
        turn.answer(held, &Performed::Drawn)?;

        Ok(())
    }

    /// Runs the whole steps that have passed. What is not drawn is not stepped.
    fn step(&mut self, advance: Advance) {
        if let Act::On { part, .. } = &mut self.act {
            let nanos = self.spare_nanos.saturating_add(advance.delta_nanos);
            self.spare_nanos = part.step(nanos, &self.intent, &self.underfoot);
        }
    }

    /// Updates each part's level of detail for the current vantage without re-writing an unchanged pose.
    fn refine(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Act::On { part, wardrobe } = &mut self.act else {
            return Ok(());
        };
        let posed = part.pose(self.spare_nanos);

        wardrobe.refine(&posed, &self.vantage, turn)
    }

    /// Writes the pose, and tells the stage what of it lights and shades others.
    fn show(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Act::On { part, wardrobe } = &mut self.act else {
            return Ok(());
        };
        let posed = part.pose(self.spare_nanos);
        wardrobe.write(&posed, turn)?;
        wardrobe.refine(&posed, &self.vantage, turn)?;
        if let Role::Entity { entity, .. } = self.role {
            let lights = EntityLights { entity, lights: part.lights(&posed) };
            let footprint = Footprint { entity, bounds: wardrobe.bounds(&posed), soles: posed.contacts };
            turn.to(turn.parent()).send(&lights)?.send(&footprint)?;
        }

        Ok(())
    }

    /// The ground was swapped: every foot is set on the new one at once, whether or not this `Tick`'s `Advance` was
    /// handled yet.
    pub fn handle_floor(&mut self, floor: &Floor, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.underfoot = floor.read(|terrain| read(turn.read(terrain)));
        if let Act::On { part, .. } = &mut self.act {
            part.replant(&self.underfoot);
        }

        self.show(turn)
    }

    pub fn handle_baked(
        &mut self,
        (answered, Sewing { number, .. }): (Answered<Baked>, Sewing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Next::Fitting(fitting) = &mut self.next else {
            return Ok(());
        };
        if fitting.number != number {
            return Ok(());
        }
        match answered {
            Answered::Yes(Baked::Made(baked)) => match fitting.sew(baked, self.role, turn)? {
                Ok(()) => Ok(()),
                Err(refused) => {
                    turn.log(Level::Error, format_args!("a form is not drawn: {refused}"));
                    self.drop_fitting(CharacterRefused::Renderer, turn)
                }
            },
            Answered::Yes(Baked::Refused(why)) => self.drop_fitting(CharacterRefused::Bake(why), turn),
            Answered::No(_) => self.drop_fitting(CharacterRefused::Bake(BakeRefused::Interrupted), turn),
        }
    }

    pub fn handle_meshed(
        &mut self,
        (answered, sewing): (Answered<Meshed>, Sewing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Meshed::Made(id)) => self.sewn(sewing, Sewn::Mesh(id), turn),
            refused => self.unsewn(sewing, &refused, turn),
        }
    }

    pub fn handle_stored(
        &mut self,
        (answered, sewing): (Answered<Stored>, Sewing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Stored::Made(id)) => self.sewn(sewing, Sewn::Storage(id), turn),
            refused => self.unsewn(sewing, &refused, turn),
        }
    }

    pub fn handle_uniformed(
        &mut self,
        (answered, sewing): (Answered<Uniformed>, Sewing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Uniformed::Made(id)) => self.sewn(sewing, Sewn::Uniforms(id), turn),
            refused => self.unsewn(sewing, &refused, turn),
        }
    }

    pub fn handle_placed(
        &mut self,
        (answered, sewing): (Answered<Placed>, Sewing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Placed::Made(id)) => self.sewn(sewing, Sewn::Placement(id), turn),
            refused => self.unsewn(sewing, &refused, turn),
        }
    }

    /// Keeps what the renderer made for the fitting or the move under way, and lets go of what it made for one that is
    /// no more.
    fn sewn(&mut self, sewing: Sewing, sewn: Sewn, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let studio = self.placing_studio();
        match (&mut self.next, &mut self.hanging) {
            (Next::Fitting(fitting), _) if fitting.number == sewing.number => {
                fitting.keep(sewing.what, sewn, &studio, turn)?;
            }
            (_, Hanging::Moving(moving)) if moving.number == sewing.number => moving.keep(sewing.what, sewn),
            _ => {
                turn.to(path::<Renderer>(())).send(&sewn.release())?;
            }
        }

        self.tell_restaged(turn)
    }

    fn unsewn(&mut self, sewing: Sewing, why: &impl Debug, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.log(Level::Error, format_args!("{:?} was not made: {why:?}", sewing.what));
        match (&self.next, &self.hanging) {
            (Next::Fitting(fitting), _) if fitting.number == sewing.number => {
                self.drop_fitting(CharacterRefused::Renderer, turn)
            }
            (_, Hanging::Moving(moving)) if moving.number == sewing.number => self.strike(turn),
            _ => Ok(()),
        }
    }
}

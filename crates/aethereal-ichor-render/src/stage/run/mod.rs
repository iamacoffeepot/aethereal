//! What runs the stage.

mod block;
mod clock;
mod making;
mod resizing;
mod scene;

pub use block::Block;
pub use making::picked;
#[cfg(test)]
pub use making::{Effects, main_frame};
#[cfg(test)]
pub use scene::air_block;

use super::state::{
    Act, Asker, Clock, Company, Gating, Laying, Made, Order, Owed, PendingPick, PendingRestyle, PickPhase, Resizing,
    Scene, Showing, Standing, Step, Studio,
};
use super::target::Screen;
use super::{
    Awaiting, BakerSource, Fixture, Output, PickTarget, PickingEnrich, PickingTarget, Restyling, SetBaker, Stage,
    StageConfig, StageTarget, WatchParent,
};
use crate::performer::{
    Advance, Costume, EnrichPick, Exit, Floor, Footprint, GroundLaid, MOST_ADVANCED_NANOS, Perform, Performed,
    PerformerConfig, Role, Vantage,
};
use crate::pick::{CensusPixel, Pick, Picked, decode_census_word, unproject_depth, uv_to_pixel};
use crate::{
    CharacterRefused, Direct, Enter, Entered, EntityId, EntityLights, Grounded, Leave, Left, Look, Mount, Performer,
    Replace, Replaced, Restyle, RestyleTarget, Restyled, SceneBindings, SetGround, SetMood, SetSuspended, SetTimeScale,
    SetWind, Shared, StepStage, Subject, shaders,
};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Fault, Held, Level, Prepare, ProtocolRef, Reply, Spawn, Tick, Turn, child, path,
};
use aethereal_data::{Plain, Str, text};
use aethereal_ichor_mesh::{self as mesh, Baker, Baking};
use aethereal_ichor_rig::{Gaze, Intent};
use aethereal_math::Vec2;
use aethereal_render::Renderer;
use aethereal_render::draw_list::{Area, DrawList, Entry};
use aethereal_render::effect::Effected;
use aethereal_render::frame::{FrameId, Framed, RunFrameOnce, SetFramePaused, Shaped, TargetKind};
use aethereal_render::program::Programmed;
use aethereal_render::readback::{ReadFrameTarget, Region, TargetPixels};
use aethereal_render::storage::{Stored, WriteStorage};
use aethereal_render::uniforms::{Uniformed, WriteUniforms};
use aethereal_window::{Event, Subscribe, Window};
use core::fmt::Debug;
use core::mem;
use making::compose;

/// Why a stage does not begin: it was given a camera that sees nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.no_look")]
pub struct NoLook;

/// Why a stage does not begin: its own baker was not stood up.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.no_baker")]
pub struct NoBaker {
    /// What refused it.
    pub why: Str,
}

/// The ground's own key among the performers. An entity's is the count of those before it, from 1.
pub const GROUND: u64 = 0;

impl Asker {
    /// Answers with what came of it.
    fn answer(self, performed: Performed, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
        match (self, performed) {
            (Self::Enter(entity, held), Performed::Drawn) => turn.answer(held, &Entered::Entered(entity))?,
            (Self::Enter(_, held), Performed::Refused(why)) => turn.answer(held, &Entered::Refused(why))?,
            (Self::Replace(entity, held), Performed::Drawn) => turn.answer(held, &Replaced::Replaced(entity))?,
            (Self::Replace(_, held), Performed::Refused(why)) => turn.answer(held, &Replaced::Refused(why))?,
            (Self::Ground(held), Performed::Drawn) => turn.answer(held, &Grounded::Set)?,
            (Self::Ground(held), Performed::Refused(why)) => turn.answer(held, &Grounded::Refused(why.into()))?,
        }
        Ok(())
    }
}

impl BakerSource {
    /// The baker it says, stood up beneath the stage where it is to be the stage's own.
    fn stand(self, turn: &mut Beginning<'_, Stage>) -> Result<ProtocolRef<Baking>, Fault> {
        let config = match self {
            Self::At(baker) => return Ok(baker),
            Self::Owned(config) => config,
        };

        match turn.spawn::<Baker>(&(), config) {
            Ok(baker) => Ok(baker.protocol()),
            Err(refused) => Err(Fault::new(&NoBaker { why: text!("{refused}") })?),
        }
    }
}

impl Company {
    fn standing(&self, entity: EntityId) -> Option<&Standing> {
        self.entities.iter().find(|standing| standing.entity == entity)
    }

    /// Asks `performer` for `costume`, and owes `to` what comes of it.
    fn ask(
        &mut self,
        (key, performer): (u64, ActorRef<Performer>),
        costume: Costume,
        to: Asker,
        turn: &mut Turn<'_, Stage>,
    ) -> Result<(), Fault> {
        let number = self.next_number;
        self.next_number += 1;
        turn.to(performer).ask(&Perform { costume }, &Awaiting { number })?;
        self.owed.push(Owed { number, key, to });

        Ok(())
    }

    /// Lists the ground, then every entity, each drawn where it is called.
    fn list(&self, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
        let ground = matches!(self.ground, Laying::Laid(_)).then_some(GROUND);
        let keys = ground.into_iter().chain(self.entities.iter().map(|standing| standing.key));
        let entries = keys.map(|key| Entry::call(child::<Performer>(key), Area::WINDOW)).collect();
        turn.to(path::<Renderer>(())).send(&DrawList { entries })?;

        Ok(())
    }

    /// Moves the ground's performer and every entity's on by `nanos`.
    fn advance(&self, delta_nanos: u64, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
        if let Laying::Laid(ground) = self.ground {
            turn.to(ground).send(&Advance { delta_nanos })?;
        }
        for standing in &self.entities {
            turn.to(standing.performer).send(&Advance { delta_nanos })?;
        }

        Ok(())
    }

    fn enter(
        &mut self,
        enter: Enter,
        held: Held<Entered>,
        vantage: Vantage,
        turn: &mut Turn<'_, Stage>,
    ) -> Result<(), Fault> {
        let Enter { entity, at, subject } = enter;
        if entity == EntityId(0) || self.standing(entity).is_some() {
            turn.answer(held, &Entered::Taken(entity))?;
            return Ok(());
        }
        let key = self.next_key;
        self.next_key += 1;
        let role = Role::Entity { entity, at };
        let config =
            PerformerConfig { role, studio: self.studio, baker: self.baker, floor: self.floor.clone(), vantage };
        let Ok(performer) = turn.spawn::<Performer>(&key, config) else {
            turn.answer(held, &Entered::Refused(CharacterRefused::Renderer))?;
            return Ok(());
        };
        self.entities.push(Standing { entity, key, performer, is_drawn: false });
        self.restage((key, performer), turn)?;
        self.list(turn)?;
        let costume = subject_costume(subject);
        self.ask((key, performer), costume, Asker::Enter(entity, held), turn)
    }

    fn replace(&mut self, replace: Replace, held: Held<Replaced>, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
        let Replace { entity, subject } = replace;
        let Some(&Standing { key, performer, .. }) = self.standing(entity) else {
            turn.answer(held, &Replaced::Absent(entity))?;
            return Ok(());
        };
        let costume = subject_costume(subject);
        self.ask((key, performer), costume, Asker::Replace(entity, held), turn)
    }

    fn restyle(&mut self, restyle: Restyle, held: Held<Restyled>, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
        let performer = match restyle.target {
            RestyleTarget::Entity(entity) => self.standing(entity).map(|standing| standing.performer),
            RestyleTarget::Ground => match self.ground {
                Laying::Laid(performer) => Some(performer),
                Laying::Bare => None,
            },
        };
        let Some(performer) = performer else {
            turn.answer(held, &Restyled::MissingTarget)?;
            return Ok(());
        };
        let id = self.next_number;
        self.next_number += 1;
        self.restyling.push(PendingRestyle { id, held });
        turn.to(performer).ask(&restyle.change, &Restyling { id })?;

        Ok(())
    }

    fn set_ground(
        &mut self,
        set: SetGround,
        held: Held<Grounded>,
        vantage: Vantage,
        turn: &mut Turn<'_, Stage>,
    ) -> Result<(), Fault> {
        let performer = match self.ground {
            Laying::Laid(performer) => performer,
            Laying::Bare => {
                let config = PerformerConfig {
                    role: Role::Ground,
                    studio: self.studio,
                    baker: self.baker,
                    floor: Floor::Level,
                    vantage,
                };
                let Ok(performer) = turn.spawn::<Performer>(&GROUND, config) else {
                    turn.answer(held, &Grounded::Refused(CharacterRefused::Renderer.into()))?;
                    return Ok(());
                };
                self.ground = Laying::Laid(performer);
                self.restage((GROUND, performer), turn)?;
                self.list(turn)?;
                performer
            }
        };
        let costume = Costume::Ground { terrain: set.terrain, materials: set.materials };
        self.ask((GROUND, performer), costume, Asker::Ground(held), turn)
    }

    /// Takes the performer `key` out of the list and ends it, and tells whoever still waits on it that it was
    /// superseded.
    fn remove(&mut self, key: u64, scene: &mut Scene, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
        for standing in self.entities.extract_if(.., |standing| standing.key == key) {
            scene.forget(standing.entity);
            turn.to(standing.performer).send(&Exit)?;
        }
        self.resizing.forget(key);
        self.list(turn)?;
        for owed in self.owed.extract_if(.., |owed| owed.key == key) {
            owed.to.answer(Performed::Refused(CharacterRefused::Superseded), turn)?;
        }

        Ok(())
    }

    fn leave(
        &mut self,
        entity: EntityId,
        held: Held<Left>,
        scene: &mut Scene,
        turn: &mut Turn<'_, Stage>,
    ) -> Result<(), Fault> {
        let Some(&Standing { key, .. }) = self.standing(entity) else {
            turn.answer(held, &Left::Absent(entity))?;
            return Ok(());
        };
        self.remove(key, scene, turn)?;

        turn.answer(held, &Left::Left(entity))?;

        Ok(())
    }

    fn direct(&self, direct: &Direct, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
        match self.standing(direct.entity) {
            Some(standing) => {
                turn.to(standing.performer).send(&direct.intent)?;
            }
            None => turn.log(Level::Warn, format_args!("an intent for no entity: {:?}", direct.entity)),
        }

        Ok(())
    }

    fn performed(
        &mut self,
        number: u64,
        performed: Performed,
        scene: &mut Scene,
        turn: &mut Turn<'_, Stage>,
    ) -> Result<(), Fault> {
        let Some(place) = self.owed.iter().position(|owed| owed.number == number) else {
            return Ok(());
        };
        let Owed { key, to, .. } = self.owed.remove(place);
        let standing = self.entities.iter_mut().find(|standing| standing.key == key);
        let was_drawn = match standing {
            Some(standing) => {
                standing.is_drawn |= performed == Performed::Drawn;
                standing.is_drawn
            }
            None => true,
        };

        // One superseded has a newer in its place. Any other never drawn is gone before its asker hears, so that the
        // number may be entered again at once.
        let is_superseded = performed == Performed::Refused(CharacterRefused::Superseded);
        if !was_drawn && !is_superseded {
            self.remove(key, scene, turn)?;
        }

        to.answer(performed, turn)
    }

    /// Whether the performance `number` is still waited on: one whose performer was removed is not.
    fn owes(&self, number: u64) -> bool {
        self.owed.iter().any(|owed| owed.number == number)
    }

    /// The offscreen frame of a resize that is being hung, if any.
    fn next_frame(&self) -> Option<FrameId> {
        match &self.resizing {
            Resizing::Settled => None,
            Resizing::Moving(rebuild) => match rebuild.step {
                Step::Framing => None,
                Step::Hanging { screen, .. } => screen.offscreen(),
            },
        }
    }

    /// Leaves its textures' frames out of each `Render`, or has them run again: that of the shadow, that of the picture,
    /// and one of another size that is being made ready. The renderer runs a frame whether or not anything of it changed.
    fn pause(&self, is_paused: bool, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
        let frames = [self.studio.screen.offscreen(), self.next_frame()];
        for frame in frames.into_iter().flatten() {
            turn.to(path::<Renderer>(())).send(&SetFramePaused { frame, is_paused })?;
        }

        Ok(())
    }

    /// Leaves the unswapped resize frame out of `Render` while the stage is suspended or still.
    pub fn pause_next(&self, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
        if let Some(frame) = self.next_frame() {
            turn.to(path::<Renderer>(())).send(&SetFramePaused { frame, is_paused: true })?;
        }

        Ok(())
    }

    /// Arms the shadow and offscreen picture frames to draw once on the next executed `Render`, then pause themselves,
    /// while holding any unswapped resize frame paused until it swaps in.
    fn run_once(&self, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
        if let Some(frame) = self.studio.screen.offscreen() {
            turn.to(path::<Renderer>(())).send(&RunFrameOnce { frame })?;
        }

        self.pause_next(turn)
    }

    const fn bindings(&self) -> SceneBindings {
        let Studio { screen, scene, lights, air, .. } = self.studio;
        SceneBindings { frame: screen.frame(), scene, lights, air }
    }
}

/// Converts an entity [`Subject`] into the performer [`Costume`] it wears.
fn subject_costume(subject: Subject) -> Costume {
    match subject {
        Subject::Character(character) => Costume::Character(character),
        Subject::Prop(prop) => Costume::Prop(prop),
    }
}

/// Whether everything `intent` says is a finite number.
fn is_finite(intent: &Intent) -> bool {
    let at = match intent.gaze {
        Gaze::Ahead => [0.0; 3],
        Gaze::At(at) => at.to_array(),
    };
    let parts = [intent.velocity.to_array(), intent.facing.to_array(), at];
    parts.as_flattened().iter().all(|part| part.is_finite())
        && intent.expressions.iter().all(|wanted| wanted.weight.is_finite())
}

impl Stage {
    pub fn handle_begin(config: &StageConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        if !config.look.is_sound() {
            return Err(Fault::new(&NoLook)?);
        }
        turn.subscribe::<Tick>();
        turn.subscribe::<Prepare>();
        // A root has none, and stands as long as its program does. One that is beginning too is not in the engine's table
        // yet, and a watch asked now would show it as ended.
        if turn.parent().is_some() {
            turn.to(turn.me()).send(&WatchParent)?;
        }

        let mut scene = Scene::new(config.mood, config.look);
        match config.target {
            StageTarget::Window(window) => {
                turn.to(path::<Window>(window)).send(&Subscribe)?;
            }
            StageTarget::Texture { size, .. } => scene.resize(size.width, size.height),
        }
        let baker = config.baker.stand(turn)?;
        let rigging = Self::ask_fixtures(config.target, turn)?;

        Ok(Self {
            target: config.target,
            baker,
            scene,
            clock: Clock::RUNNING,
            showing: Showing::Shown,
            gating: Gating::Running,
            act: Act::Making { rigging, orders: Vec::new() },
        })
    }

    /// Who bakes for it.
    #[cfg(test)]
    #[must_use]
    pub const fn baker(&self) -> ProtocolRef<Baking> {
        self.baker
    }

    /// Live child ground performer reference, for tests.
    #[cfg(test)]
    #[must_use]
    pub fn ground_performer(&self) -> Option<ActorRef<Performer>> {
        let Act::Standing(company) = &self.act else {
            return None;
        };
        match company.ground {
            Laying::Bare => None,
            Laying::Laid(performer) => Some(performer),
        }
    }

    /// Live child entity performer reference, for tests.
    #[cfg(test)]
    #[must_use]
    pub fn entity_performer(&self, entity: EntityId) -> Option<ActorRef<Performer>> {
        let Act::Standing(company) = &self.act else {
            return None;
        };
        company.standing(entity).map(|standing| standing.performer)
    }

    /// Switches which baker bakes future forms and grounds, forwarding to every active performer and closing an owned
    /// child baker when no longer used.
    pub fn handle_set_baker(&mut self, set: SetBaker, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.baker = set.baker;
        if let Act::Standing(company) = &mut self.act {
            company.baker = set.baker;
            for (_, performer) in company.performers() {
                turn.to(performer).send(&set)?;
            }
        }
        if let Some(own) = turn.child::<Baker>(turn.me(), &()) {
            if own.id() != set.baker.id() {
                turn.to(own).send(&mesh::Close)?;
            }
        }

        Ok(())
    }

    /// Closes, with all that it stood up beneath itself: an actor's end is its own, and none of them would hear of this
    /// one's but by mail or by watching it (ADR-0009). They are told, so that all of it is over in one chain.
    pub fn stand_down(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Act::Standing(company) = &self.act {
            for (_, performer) in company.performers() {
                turn.to(performer).send(&Exit)?;
            }
        }

        // One that it was handed stands elsewhere, and is not its own to close.
        let own = turn.child::<Baker>(turn.me(), &());
        if let Some(baker) = own {
            turn.to(baker).send(&mesh::Close)?;
        }
        turn.close();

        Ok(())
    }

    /// Whether the stage's time is running or its mood is still turning.
    const fn is_active(&self) -> bool {
        self.clock.scale > 0.0 || self.scene.mood.is_turning()
    }

    /// Whether the renderer's offscreen frames are running continuously.
    pub const fn is_gating_running(&self) -> bool {
        matches!(self.gating, Gating::Running)
    }

    /// Marks the stage as having changes to draw on the next `Prepare` while its frames are resting.
    pub const fn mark_dirty(&mut self) {
        if matches!(self.gating, Gating::Still) {
            self.gating = Gating::Dirty;
        }
    }

    /// Rests, or wakes. What is asked for meanwhile is paused as it is made.
    pub fn handle_set_suspended(&mut self, set: SetSuspended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if set.suspended {
            self.showing = Showing::Suspended;
            self.gating = Gating::Dirty;
            if let Act::Standing(company) = &self.act {
                company.pause(true, turn)?;
            }

            return Ok(());
        }

        self.showing = Showing::Shown;
        let is_active = self.is_active();
        if let Act::Standing(company) = &self.act {
            if is_active {
                company.pause(false, turn)?;
                self.gating = Gating::Running;
            } else {
                self.gating = Gating::Dirty;
            }
        } else {
            self.gating = Gating::Dirty;
        }

        Ok(())
    }

    pub fn handle_event(&mut self, event: &Event, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let last = self.scene.vantage();
        if let Event::Resized(surface) = event {
            let previous = (self.scene.width, self.scene.height);
            self.scene.resize(surface.width, surface.height);
            if (self.scene.width, self.scene.height) != previous {
                self.mark_dirty();
            }
        }

        self.tell_vantage(last, turn)
    }

    /// Tells every entity where it is seen from, when that is no longer `last`.
    pub fn tell_vantage(&self, last: Vantage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let vantage = self.scene.vantage();
        let Act::Standing(company) = &self.act else {
            return Ok(());
        };
        if vantage != last {
            for standing in &company.entities {
                turn.to(standing.performer).send(&vantage)?;
            }
        }

        Ok(())
    }

    /// Moves the stage's time on, and every performer with it, on the chain that `Prepare` waits for. They are told
    /// even when none passes: what is ready is swapped in, and is drawn as finely as it is now seen. A new main frame is
    /// swapped in before they are told, paused or not, so that they pose for the size it is seen at. On a stage that is
    /// suspended nothing passes, and nobody is told.
    pub fn handle_tick(&mut self, tick: &Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.showing == Showing::Suspended {
            return Ok(());
        }

        let passed = self.clock.pass(tick.delta_nanos);
        let mut owed = self.clock.settle();
        self.scene.dim(tick.delta_nanos);
        self.scene.pass(passed.saturating_add(owed));
        if owed > 0 {
            self.mark_dirty();
        }
        self.swap_resized(turn)?;

        let Act::Standing(company) = &self.act else {
            return Ok(());
        };
        if passed > 0 {
            company.advance(passed, turn)?;
        } else if owed == 0 && !company.owed.is_empty() {
            company.advance(0, turn)?;
        }
        // A performer lets go of what is past its most, as a stall is. A step was chosen, so all of it is run.
        while owed > 0 {
            let part = owed.min(MOST_ADVANCED_NANOS);
            company.advance(part, turn)?;
            owed -= part;
        }

        Ok(())
    }

    pub fn handle_set_time_scale(&mut self, set: SetTimeScale, turn: &mut Turn<'_, Self>) {
        if set.is_sound() {
            self.clock.scale = set.scale;
        } else {
            turn.log(Level::Warn, format_args!("a time scale that is negative or not finite: {}", set.scale));
        }
    }

    /// Owes the step until the next `Tick`. What is told between two stages is on no chain that `Prepare` waits for, so
    /// performers told at once could pose in a frame lit and shaded by where they last stood.
    pub fn handle_step_stage(&mut self, step: StepStage, turn: &mut Turn<'_, Self>) {
        if !self.clock.owe(step.delta_nanos) {
            turn.log(Level::Warn, format_args!("a step too long for one frame: {} nanoseconds", step.delta_nanos));
        }
    }

    /// Writes what the frame is seen and lit by. Everything `Tick` set off has run, so the lights and the soles are
    /// those of the poses that are drawn. A stage that is suspended, or one whose clock is stopped and nothing has
    /// changed since its last prepared frame, writes nothing so it gives the renderer no cause to draw.
    pub fn handle_prepare(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.showing == Showing::Suspended {
            return Ok(());
        }

        let is_active = self.is_active();
        if !is_active && self.gating == Gating::Still {
            return Ok(());
        }

        let Act::Standing(company) = &self.act else {
            return Ok(());
        };
        let Studio { scene, lights, air, encodes, .. } = company.studio;
        let (block, lit) = (turn.put(self.scene.block(encodes)), turn.put(self.scene.lights_block()));
        let blown = turn.put(self.scene.air_block());
        let (Ok(block), Ok(lit), Ok(blown)) = (block, lit, blown) else {
            turn.log(Level::Warn, "no room for a frame's light: it is lit as the last was");
            return Ok(());
        };
        turn.to(path::<Renderer>(()))
            .send(&WriteUniforms { uniforms: scene, first: 0, bytes: block })?
            .send(&WriteStorage { storage: lights, first: 0, bytes: lit })?
            .send(&WriteUniforms { uniforms: air, first: 0, bytes: blown })?;

        if is_active {
            if self.gating != Gating::Running {
                company.pause(false, turn)?;
                self.gating = Gating::Running;
            }
        } else {
            company.run_once(turn)?;
            self.gating = Gating::Still;
        }

        Ok(())
    }

    pub fn handle_enter(&mut self, enter: Enter, turn: &mut Turn<'_, Self>) -> Result<Reply<Entered>, Fault> {
        let (held, later) = turn.hold();
        self.order(Order::Enter(enter, held), turn)?;

        Ok(Reply::Later(later))
    }

    pub fn handle_replace(&mut self, replace: Replace, turn: &mut Turn<'_, Self>) -> Result<Reply<Replaced>, Fault> {
        let (held, later) = turn.hold();
        self.order(Order::Replace(replace, held), turn)?;

        Ok(Reply::Later(later))
    }

    pub fn handle_restyle(&mut self, restyle: Restyle, turn: &mut Turn<'_, Self>) -> Result<Reply<Restyled>, Fault> {
        let (held, later) = turn.hold();
        self.order(Order::Restyle(Box::new(restyle), held), turn)?;

        Ok(Reply::Later(later))
    }

    pub fn handle_leave(&mut self, leave: Leave, turn: &mut Turn<'_, Self>) -> Result<Reply<Left>, Fault> {
        let (held, later) = turn.hold();
        self.order(Order::Leave(leave, held), turn)?;

        Ok(Reply::Later(later))
    }

    pub fn handle_set_ground(
        &mut self,
        ground: SetGround,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Grounded>, Fault> {
        let (held, later) = turn.hold();
        self.order(Order::Ground(ground, held), turn)?;

        Ok(Reply::Later(later))
    }

    pub fn handle_share(&mut self, turn: &mut Turn<'_, Self>) -> Result<Reply<Shared>, Fault> {
        let (held, later) = turn.hold();
        self.order(Order::Share(held), turn)?;

        Ok(Reply::Later(later))
    }

    pub fn handle_output_texture(&mut self, turn: &mut Turn<'_, Self>) -> Result<Reply<Output>, Fault> {
        let (held, later) = turn.hold();
        self.order(Order::Output(held), turn)?;

        Ok(Reply::Later(later))
    }

    pub fn handle_direct(&mut self, direct: Direct, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !is_finite(&direct.intent) {
            turn.log(Level::Warn, format_args!("an intent with a number that is not finite: {:?}", direct.entity));
            return Ok(());
        }

        self.order(Order::Direct(direct), turn)
    }

    /// Does what `order` asks, or keeps it until the frames are made.
    pub fn order(&mut self, order: Order, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let company = match &mut self.act {
            Act::Making { orders, .. } => {
                orders.push(order);
                return Ok(());
            }
            Act::Standing(company) => company,
            Act::Dark => return refuse(order, turn),
        };
        match order {
            Order::Enter(enter, held) => company.enter(enter, held, self.scene.vantage(), turn),
            Order::Replace(replace, held) => company.replace(replace, held, turn),
            Order::Restyle(restyle, held) => company.restyle(*restyle, held, turn),
            Order::Leave(Leave { entity }, held) => {
                let had = company.standing(entity).is_some();
                company.leave(entity, held, &mut self.scene, turn)?;
                if had {
                    self.mark_dirty();
                }

                Ok(())
            }
            Order::Ground(ground, held) => company.set_ground(ground, held, self.scene.vantage(), turn),
            Order::Share(held) => Ok(turn.answer(held, &Shared::Shared(company.bindings()))?),
            Order::Output(held) => Ok(turn.answer(held, &company.studio.screen.output())?),
            Order::Resize(size, held) => company.resize(size, held, self.target, turn),
            Order::Direct(direct) => {
                let had = company.standing(direct.entity).is_some();
                company.direct(&direct, turn)?;
                if had {
                    self.mark_dirty();
                }

                Ok(())
            }
        }
    }

    pub fn handle_set_mood(&mut self, set: SetMood) {
        self.scene.turn_to(set);
        self.mark_dirty();
    }

    pub fn handle_set_wind(&mut self, set: SetWind, turn: &mut Turn<'_, Self>) {
        if set.wind.is_sound() {
            self.scene.wind = set.wind;
            self.mark_dirty();
        } else {
            turn.log(Level::Warn, format_args!("a wind with a number out of its range: {:?}", set.wind));
        }
    }

    pub fn handle_mount(&mut self, mount: Mount, turn: &mut Turn<'_, Self>) {
        if mount.is_sound() {
            self.scene.mount = mount;
            self.mark_dirty();
        } else {
            turn.log(Level::Warn, "a mount with no size: the picture lies as it did");
        }
    }

    pub fn handle_look(&mut self, look: Look, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let last = self.scene.vantage();
        if look.is_sound() {
            if look != self.scene.look {
                self.scene.see(look);
                self.mark_dirty();
            }
        } else {
            turn.log(Level::Warn, format_args!("a look that sees nothing: {look:?}"));
        }

        self.tell_vantage(last, turn)
    }

    /// Whether `entity` stands: what a performer told as it was removed comes after it is forgotten.
    fn has(&self, entity: EntityId) -> bool {
        matches!(&self.act, Act::Standing(company) if company.standing(entity).is_some())
    }

    pub fn handle_lights(&mut self, lights: EntityLights) {
        if self.has(lights.entity) {
            self.scene.light(lights);
            self.mark_dirty();
        }
    }

    pub fn handle_footprint(&mut self, footprint: Footprint) {
        if self.has(footprint.entity) {
            self.scene.stand(footprint);
            self.mark_dirty();
        }
    }

    /// The ground was swapped in, in the `Tick` this turn is on the chain of. Every performer replants on that chain
    /// too, so no `Render` draws the new ground under feet posed on the old.
    pub fn handle_ground_laid(&mut self, laid: GroundLaid, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Act::Standing(company) = &mut self.act else {
            return Ok(());
        };
        company.floor = Floor::Terrain(laid.terrain);
        for standing in &company.entities {
            turn.to(standing.performer).send(&company.floor)?;
        }
        self.mark_dirty();

        Ok(())
    }

    pub fn handle_performed(
        &mut self,
        (answered, Awaiting { number }): (Answered<Performed>, Awaiting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let is_owed = matches!(&self.act, Act::Standing(company) if company.owes(number));
        if !is_owed {
            return Ok(());
        }

        let performed = match answered {
            Answered::Yes(performed) => performed,
            Answered::No(why) => {
                turn.log(Level::Error, format_args!("a performer did not answer: {why:?}"));
                Performed::Refused(CharacterRefused::Renderer)
            }
        };
        let Act::Standing(company) = &mut self.act else {
            return Ok(());
        };

        company.performed(number, performed, &mut self.scene, turn)?;
        if performed == Performed::Drawn {
            self.mark_dirty();
        }

        Ok(())
    }

    pub fn handle_shaped(
        &mut self,
        (answered, fixture): (Answered<Shaped>, Fixture),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let colour = match &answered {
            Answered::Yes(Shaped::Shape(shape)) => shape.colour(),
            Answered::Yes(_) | Answered::No(_) => None,
        };
        let Some(colour) = colour else {
            return self.darken(fixture, &answered, turn);
        };
        let Ok(wgsl) = turn.put(Vec::from(shaders::COMPOSE)) else {
            return self.darken(Fixture::ComposeEffect, &"no room for its shader", turn);
        };
        turn.to(path::<Renderer>(())).ask(&compose(wgsl, colour), &Fixture::ComposeEffect)?;

        self.made(fixture, Made::Format(colour), turn)
    }

    pub fn handle_uniformed(
        &mut self,
        (answered, fixture): (Answered<Uniformed>, Fixture),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Uniformed::Made(id)) => self.made(fixture, Made::Uniforms(id), turn),
            refused => self.darken(fixture, &refused, turn),
        }
    }

    pub fn handle_stored(
        &mut self,
        (answered, fixture): (Answered<Stored>, Fixture),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Stored::Made(id)) => self.made(fixture, Made::Storage(id), turn),
            refused => self.darken(fixture, &refused, turn),
        }
    }

    pub fn handle_effected(
        &mut self,
        (answered, fixture): (Answered<Effected>, Fixture),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Effected::Made(effect)) => self.made(fixture, Made::Effect(effect), turn),
            refused => self.darken(fixture, &refused, turn),
        }
    }

    pub fn handle_programmed(
        &mut self,
        (answered, fixture): (Answered<Programmed>, Fixture),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Programmed::Made(id)) => self.made(fixture, Made::Program(id), turn),
            refused => self.darken(fixture, &refused, turn),
        }
    }

    pub fn handle_framed(
        &mut self,
        (answered, fixture): (Answered<Framed>, Fixture),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match (fixture, self.target, answered) {
            (Fixture::ResizedFrame, _, answered) => self.framed_again(answered, turn),
            (_, _, Answered::Yes(Framed::Texture { frame, texture })) => {
                self.stand(Screen::Texture { frame, texture }, turn)
            }
            (_, StageTarget::Window(window), Answered::Yes(Framed::Made(_))) => {
                self.stand(Screen::Window(window), turn)
            }
            (_, _, refused) => self.darken(fixture, &refused, turn),
        }
    }

    /// Keeps a fixture made, and asks for the main frame once it was the last that needs.
    fn made(&mut self, fixture: Fixture, made: Made, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Act::Making { rigging, .. } = &mut self.act else {
            return Ok(());
        };
        rigging.add(fixture, made);
        if !rigging.is_ready_for_main() {
            return Ok(());
        }

        match rigging.main_frame(self.target) {
            Some(Ok((frame, pick_targets))) => {
                rigging.pick_targets = pick_targets;
                turn.to(path::<Renderer>(())).ask(&frame, &Fixture::MainFrame)?;
                Ok(())
            }
            unbuilt => self.darken(Fixture::MainFrame, &unbuilt, turn),
        }
    }

    /// The last of the frames is made: does all that was asked while they were not.
    fn stand(&mut self, screen: Screen, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Act::Making { rigging, orders } = mem::replace(&mut self.act, Act::Dark) else {
            return Ok(());
        };
        let Some(studio) = rigging.studio(screen) else {
            self.act = Act::Making { rigging, orders };
            return self.darken(Fixture::MainFrame, &"a fixture is missing", turn);
        };
        let pick_targets = rigging.pick_targets;
        let company = Company {
            studio,
            baker: self.baker,
            rigging,
            resizing: Resizing::Settled,
            floor: Floor::Level,
            ground: Laying::Bare,
            entities: Vec::new(),
            owed: Vec::new(),
            pick_targets,
            picks: Vec::new(),
            restyling: Vec::new(),
            next_key: GROUND + 1,
            next_number: 0,
        };
        if self.showing == Showing::Suspended {
            company.pause(true, turn)?;
            self.gating = Gating::Dirty;
        } else {
            self.gating = Gating::Running;
        }
        self.act = Act::Standing(Box::new(company));
        for order in orders {
            self.order(order, turn)?;
        }

        Ok(())
    }

    fn darken(&mut self, fixture: Fixture, why: &impl Debug, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.log(Level::Error, format_args!("the stage stays dark: {fixture:?} was not made: {why:?}"));
        let Act::Making { orders, .. } = mem::replace(&mut self.act, Act::Dark) else {
            return Ok(());
        };
        for order in orders {
            refuse(order, turn)?;
        }

        Ok(())
    }

    /// Reads 1x1 `census` and `near` depth pixels from the active main frame via ADR-0048 `ReadFrameTarget`,
    /// arming a paused offscreen frame with `RunFrameOnce` so inline captures never stall.
    #[expect(clippy::cast_precision_loss, reason = "viewport dimensions fit comfortably in f32")]
    pub fn handle_pick(&mut self, Pick { uv }: Pick, turn: &mut Turn<'_, Self>) -> Result<Reply<Picked>, Fault> {
        if self.showing == Showing::Suspended {
            return Ok(Reply::Now(Picked::Miss));
        }
        let Some((x, y)) = uv_to_pixel(uv, self.scene.width, self.scene.height) else {
            return Ok(Reply::Now(Picked::Miss));
        };
        let Some(inverse_view_projection) = self.scene.clip_from_world().inverse() else {
            return Ok(Reply::Now(Picked::Miss));
        };
        let eye_meters = self.scene.look.eye.translation;
        let pixel_uv =
            Vec2::new((x as f32 + 0.5) / self.scene.width as f32, (y as f32 + 0.5) / self.scene.height as f32);
        let is_running = self.is_gating_running();
        let Act::Standing(company) = &mut self.act else {
            return Ok(Reply::Now(Picked::Miss));
        };

        let id = company.next_number;
        company.next_number += 1;
        let (held, later) = turn.hold();
        let frame = company.studio.screen.frame();
        let region = Region { x, y, width: 1, height: 1 };
        let census_read = ReadFrameTarget { frame, target: company.pick_targets.census, region };
        let depth_read = ReadFrameTarget { frame, target: company.pick_targets.near, region };
        turn.to(path::<Renderer>(()))
            .ask(&census_read, &PickingTarget { id, target: PickTarget::Census })?
            .ask(&depth_read, &PickingTarget { id, target: PickTarget::Depth })?;
        if !is_running {
            company.run_once(turn)?;
        }

        company.picks.push(PendingPick {
            id,
            held,
            pixel_uv,
            inverse_view_projection,
            eye_meters,
            phase: PickPhase::ReadingBoth,
        });

        Ok(Reply::Later(later))
    }

    /// Combines arriving `census` and `near` depth 1x1 readbacks and dispatches `EnrichPick` to the hit performer.
    pub fn handle_target_pixels(
        &mut self,
        (answered, PickingTarget { id, target }): (Answered<TargetPixels>, PickingTarget),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Act::Standing(company) = &mut self.act else {
            return Ok(());
        };
        let Some(place) = company.picks.iter().position(|pick| pick.id == id) else {
            return Ok(());
        };

        let decoded_value = match (target, answered) {
            (PickTarget::Census, Answered::Yes(TargetPixels::Read { kind: TargetKind::Uint, pixels, .. })) => {
                let bytes = turn.read(&pixels);
                bytes.first_chunk::<4>().map(|chunk| (u32::from_le_bytes(*chunk), 0.0_f32))
            }
            (PickTarget::Depth, Answered::Yes(TargetPixels::Read { kind: TargetKind::Depth, pixels, .. })) => {
                let bytes = turn.read(&pixels);
                bytes.first_chunk::<4>().map(|chunk| (0_u32, f32::from_le_bytes(*chunk)))
            }
            _ => None,
        };
        let Some((word_value, depth_value)) = decoded_value else {
            let pick = company.picks.remove(place);
            turn.answer(pick.held, &Picked::Miss)?;
            return Ok(());
        };

        let ready = match (target, company.picks[place].phase) {
            (PickTarget::Census, PickPhase::ReadingBoth) => {
                if word_value == 0 {
                    let pick = company.picks.remove(place);
                    turn.answer(pick.held, &Picked::Miss)?;
                    return Ok(());
                }
                company.picks[place].phase = PickPhase::HaveCensus { word: word_value };
                None
            }
            (PickTarget::Depth, PickPhase::ReadingBoth) => {
                company.picks[place].phase = PickPhase::HaveDepth { depth_ndc: depth_value };
                None
            }
            (PickTarget::Census, PickPhase::HaveDepth { depth_ndc }) => Some((word_value, depth_ndc)),
            (PickTarget::Depth, PickPhase::HaveCensus { word }) => Some((word, depth_value)),
            _ => None,
        };

        let Some((census_word, depth_ndc)) = ready else {
            return Ok(());
        };
        let (pixel_uv, inverse_vp, eye_meters) = {
            let pick = &company.picks[place];
            (pick.pixel_uv, pick.inverse_view_projection, pick.eye_meters)
        };
        let unprojected = unproject_depth(pixel_uv, depth_ndc, inverse_vp, eye_meters);
        let Some((world_position_meters, distance_meters)) = unprojected else {
            let pick = company.picks.remove(place);
            turn.answer(pick.held, &Picked::Miss)?;
            return Ok(());
        };

        let target_performer = match decode_census_word(census_word) {
            CensusPixel::Miss => None,
            CensusPixel::Ground { material } => match company.ground {
                Laying::Laid(performer) => Some((performer, material)),
                Laying::Bare => None,
            },
            CensusPixel::Entity { entity, material } => {
                company.standing(entity).map(|standing| (standing.performer, material))
            }
        };
        let Some((performer, material)) = target_performer else {
            let pick = company.picks.remove(place);
            turn.answer(pick.held, &Picked::Miss)?;
            return Ok(());
        };

        company.picks[place].phase = PickPhase::Enriching;
        turn.to(performer)
            .ask(&EnrichPick { world_position_meters, distance_meters, material }, &PickingEnrich { id })?;

        Ok(())
    }

    /// Forwards the hit performer's enriched [`Picked`] answer back to the caller.
    pub fn handle_pick_enriched(
        &mut self,
        (answered, PickingEnrich { id }): (Answered<Picked>, PickingEnrich),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Act::Standing(company) = &mut self.act else {
            return Ok(());
        };
        let Some(place) = company.picks.iter().position(|pick| pick.id == id) else {
            return Ok(());
        };
        let pick = company.picks.remove(place);
        let reply = match answered {
            Answered::Yes(picked) => picked,
            Answered::No(_) => Picked::Miss,
        };
        turn.answer(pick.held, &reply)?;

        Ok(())
    }

    /// Completes an in-flight [`Restyle`] request and wakes a paused stage when the slot change was applied.
    pub fn handle_restyled(
        &mut self,
        (answered, Restyling { id }): (Answered<Restyled>, Restyling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Act::Standing(company) = &mut self.act else {
            return Ok(());
        };
        let Some(place) = company.restyling.iter().position(|pending| pending.id == id) else {
            return Ok(());
        };
        let pending = company.restyling.remove(place);
        let reply = match answered {
            Answered::Yes(restyled) => restyled,
            Answered::No(_) => Restyled::MissingTarget,
        };
        if reply == Restyled::Applied {
            self.mark_dirty();
        }
        turn.answer(pending.held, &reply)?;

        Ok(())
    }
}

/// Answers what was asked of a stage that has no frames.
fn refuse(order: Order, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
    match order {
        Order::Enter(_, held) => turn.answer(held, &Entered::Refused(CharacterRefused::Renderer))?,
        Order::Replace(Replace { entity, .. }, held) => turn.answer(held, &Replaced::Absent(entity))?,
        Order::Restyle(_, held) => turn.answer(held, &Restyled::Refused(CharacterRefused::Renderer))?,
        Order::Leave(Leave { entity }, held) => turn.answer(held, &Left::Absent(entity))?,
        Order::Ground(_, held) => turn.answer(held, &Grounded::Refused(CharacterRefused::Renderer.into()))?,
        Order::Share(held) => turn.answer(held, &Shared::Renderer)?,
        Order::Output(held) | Order::Resize(_, held) => turn.answer(held, &Output::Renderer)?,
        Order::Direct(_) => {}
    }

    Ok(())
}

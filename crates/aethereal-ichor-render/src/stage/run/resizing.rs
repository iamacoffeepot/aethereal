//! A stage's texture at another size (ICDR-0004): its main frame, and every target of it, is made again beside the one
//! that is drawn, each performer places what it draws in both, and they are swapped at a `Tick`.

use super::GROUND;
use crate::Performer;
use crate::performer::{Cue, Restage, Restaged};
use crate::stage::state::{Act, Company, Laying, Order, Rebuild, Resizing, Showing, Step, Wanted};
use crate::stage::target::Screen;
use crate::stage::{Fixture, Output, Rehanging, Resize, Stage, StageTarget};
use aethereal_actor::{ActorRef, Answered, Fault, Held, Level, Reply, Turn, path};
use aethereal_render::frame::{Framed, Size};
use aethereal_render::{Release, Renderer};
use core::mem;

impl StageTarget {
    /// The same target at `size`: a window is of its own.
    const fn sized(self, size: Size) -> Self {
        match self {
            Self::Window(_) => self,
            Self::Texture { format, .. } => Self::Texture { size, format },
        }
    }
}

impl Rebuild {
    /// Takes `size` as the last wanted, in place of any that waited.
    fn want(&mut self, size: Size, held: Held<Output>) {
        let mut askers = match mem::replace(&mut self.next, Wanted::Nothing) {
            Wanted::Nothing => Vec::new(),
            Wanted::Size { askers, .. } => askers,
        };
        askers.push(held);
        if size == self.size {
            self.askers.append(&mut askers);
        } else {
            self.next = Wanted::Size { size, askers };
        }
    }
}

impl Resizing {
    /// No longer waits for the performer `key`.
    pub fn forget(&mut self, key: u64) {
        if let Self::Moving(rebuild) = self {
            if let Step::Hanging { awaited, .. } = &mut rebuild.step {
                awaited.retain(|held| *held != key);
            }
        }
    }

    fn is_in_round(&self, asked: u64) -> bool {
        match self {
            Self::Settled => false,
            Self::Moving(rebuild) => matches!(rebuild.step, Step::Hanging { round, .. } if round == asked),
        }
    }

    fn is_ready(&self) -> bool {
        match self {
            Self::Settled => false,
            Self::Moving(rebuild) => matches!(&rebuild.step, Step::Hanging { awaited, .. } if awaited.is_empty()),
        }
    }
}

/// Answers each of `askers` with `output`.
fn answer_all(askers: Vec<Held<Output>>, output: Output, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
    for held in askers {
        turn.answer(held, &output)?;
    }

    Ok(())
}

/// Lets go of the frame of `screen`, and of the texture with it. A window's stays, as the renderer replaces it itself.
fn release(screen: Screen, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
    if let Some(frame) = screen.offscreen() {
        turn.to(path::<Renderer>(())).send(&Release::Frame(frame))?;
    }

    Ok(())
}

impl Company {
    /// Every performer with its key, the ground's first.
    pub fn performers(&self) -> Vec<(u64, ActorRef<Performer>)> {
        let ground = match self.ground {
            Laying::Bare => None,
            Laying::Laid(performer) => Some((GROUND, performer)),
        };
        ground.into_iter().chain(self.entities.iter().map(|standing| (standing.key, standing.performer))).collect()
    }

    fn cue(&self, cue: Cue, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
        for (_, performer) in self.performers() {
            turn.to(performer).send(&cue)?;
        }

        Ok(())
    }

    /// Makes the picture `size`, which is `target`'s now, or has it wait for the size that is being made.
    pub fn resize(
        &mut self,
        size: Size,
        held: Held<Output>,
        target: StageTarget,
        turn: &mut Turn<'_, Stage>,
    ) -> Result<(), Fault> {
        match &mut self.resizing {
            Resizing::Settled => self.rebuild(size, vec![held], target, turn),
            Resizing::Moving(rebuild) => {
                rebuild.want(size, held);
                Ok(())
            }
        }
    }

    /// Asks for the main frame at `size`, unless `target` is of that size already.
    fn rebuild(
        &mut self,
        size: Size,
        askers: Vec<Held<Output>>,
        target: StageTarget,
        turn: &mut Turn<'_, Stage>,
    ) -> Result<(), Fault> {
        let sized = target.sized(size);
        if sized == target {
            return answer_all(askers, self.studio.screen.output(), turn);
        }

        match self.rigging.main_frame(sized) {
            Some(Ok((frame, pick_targets))) => {
                self.pick_targets = pick_targets;
                turn.to(path::<Renderer>(())).ask(&frame, &Fixture::ResizedFrame)?;
                let (step, next) = (Step::Framing, Wanted::Nothing);
                self.resizing = Resizing::Moving(Box::new(Rebuild { size, askers, step, next }));
                Ok(())
            }
            unbuilt => {
                turn.log(Level::Error, format_args!("the stage stays its size: no frame of {size:?}: {unbuilt:?}"));
                answer_all(askers, Output::Renderer, turn)
            }
        }
    }

    /// Goes on to the size that was asked for since, if any was.
    fn go_on(&mut self, next: Wanted, target: StageTarget, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
        match next {
            Wanted::Nothing => Ok(()),
            Wanted::Size { size, askers } => self.rebuild(size, askers, target, turn),
        }
    }

    /// The renderer answered for the frame asked for by [`rebuild`](Self::rebuild).
    fn framed_again(
        &mut self,
        answered: Answered<Framed>,
        target: StageTarget,
        turn: &mut Turn<'_, Stage>,
    ) -> Result<(), Fault> {
        let Resizing::Moving(mut rebuild) = mem::replace(&mut self.resizing, Resizing::Settled) else {
            return Ok(());
        };
        let screen = match answered {
            Answered::Yes(Framed::Texture { frame, texture }) => Screen::Texture { frame, texture },
            refused => {
                turn.log(Level::Warn, format_args!("the stage stays its size: {:?}: {refused:?}", rebuild.size));
                answer_all(rebuild.askers, Output::Renderer, turn)?;
                return self.go_on(rebuild.next, target, turn);
            }
        };

        // Another size is wanted already, so nobody is drawn at this one: its askers wait for the other's texture.
        if let Wanted::Size { size, askers } = rebuild.next {
            release(screen, turn)?;
            rebuild.askers.extend(askers);
            return self.rebuild(size, rebuild.askers, target, turn);
        }

        let round = self.next_number;
        self.next_number += 1;
        rebuild.step = Step::Hanging { screen, round, awaited: Vec::new() };
        self.resizing = Resizing::Moving(rebuild);
        for performer in self.performers() {
            self.restage(performer, turn)?;
        }

        Ok(())
    }

    /// Asks `performer` to place what it draws in the new main frame, when there is one to be swapped in: one just
    /// called as well as those who stood.
    pub fn restage(
        &mut self,
        (key, performer): (u64, ActorRef<Performer>),
        turn: &mut Turn<'_, Stage>,
    ) -> Result<(), Fault> {
        let Resizing::Moving(rebuild) = &mut self.resizing else {
            return Ok(());
        };
        if let Step::Hanging { screen, round, awaited } = &mut rebuild.step {
            turn.to(performer).ask(&Restage { screen: *screen }, &Rehanging { round: *round, key })?;
            awaited.push(key);
        }

        Ok(())
    }

    /// Gives up the new main frame, which a performer could not be placed in.
    fn strike(&mut self, target: StageTarget, turn: &mut Turn<'_, Stage>) -> Result<(), Fault> {
        let Resizing::Moving(rebuild) = mem::replace(&mut self.resizing, Resizing::Settled) else {
            return Ok(());
        };
        self.cue(Cue::Strike, turn)?;
        if let Step::Hanging { screen, .. } = rebuild.step {
            release(screen, turn)?;
        }
        answer_all(rebuild.askers, Output::Renderer, turn)?;

        self.go_on(rebuild.next, target, turn)
    }
}

impl Stage {
    pub fn handle_resize(
        &mut self,
        Resize { size }: Resize,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Output>, Fault> {
        if let StageTarget::Window(window) = self.target {
            return Ok(Reply::Now(Output::Window(window)));
        }
        if size.width == 0 || size.height == 0 {
            return Ok(Reply::Now(Output::Renderer));
        }
        let (held, later) = turn.hold();
        self.order(Order::Resize(size, held), turn)?;

        Ok(Reply::Later(later))
    }

    pub fn framed_again(&mut self, answered: Answered<Framed>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let is_resting = self.showing == Showing::Suspended || !self.is_gating_running();
        let Act::Standing(company) = &mut self.act else {
            return Ok(());
        };
        company.framed_again(answered, self.target, turn)?;
        if is_resting {
            company.pause_next(turn)?;
        }

        Ok(())
    }

    pub fn handle_restaged(
        &mut self,
        (answered, Rehanging { round, key }): (Answered<Restaged>, Rehanging),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Act::Standing(company) = &mut self.act else {
            return Ok(());
        };
        if !company.resizing.is_in_round(round) {
            return Ok(());
        }

        match answered {
            Answered::Yes(Restaged::Ready) => company.resizing.forget(key),
            Answered::Yes(Restaged::Refused) => company.strike(self.target, turn)?,
            // One that ended draws nothing in either frame, and holds nobody up.
            Answered::No(why) => {
                turn.log(Level::Warn, format_args!("a performer did not move to the new frame: {why:?}"));
                company.resizing.forget(key);
            }
        }

        Ok(())
    }

    /// Swaps in the new main frame, once every performer has placed what it draws there. It is done at a `Tick`, as
    /// `Render` begins only once all that `Tick` set off has run (ADR-0020): no frame falls between the performers'
    /// lists, the last frame's release, and the camera of the new size.
    pub fn swap_resized(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Act::Standing(company) = &mut self.act else {
            return Ok(());
        };
        if !company.resizing.is_ready() {
            return Ok(());
        }
        let Resizing::Moving(rebuild) = mem::replace(&mut company.resizing, Resizing::Settled) else {
            return Ok(());
        };
        let Rebuild { size, askers, step: Step::Hanging { screen, .. }, next } = *rebuild else {
            return Ok(());
        };

        company.cue(Cue::Swap, turn)?;
        let last = mem::replace(&mut company.studio.screen, screen);
        release(last, turn)?;
        let vantage = self.scene.vantage();
        self.scene.resize(size.width, size.height);
        self.target = self.target.sized(size);
        answer_all(askers, screen.output(), turn)?;
        company.go_on(next, self.target, turn)?;
        self.mark_dirty();

        self.tell_vantage(vantage, turn)
    }
}

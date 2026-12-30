//! How a performer moves to another frame: a placement joins the frame it was made for (ADR-0023), so all of them are
//! made again beside those that are drawn, and stand in their place in one turn (ICDR-0004).

use crate::performer::state::{Act, Hanging, Moving, Next, Sewn, Stitch, Telling};
use crate::performer::{Advance, Cue, Performer, Piece, Restage, Restaged, Sewing};
use crate::stage::Studio;
use aethereal_actor::{Fault, Reply, Turn, path};
use aethereal_render::Renderer;
use core::mem;

impl Moving {
    pub fn keep(&mut self, piece: Piece, sewn: Sewn) {
        self.placed.push((piece, sewn));
        self.left = self.left.saturating_sub(1);
    }
}

impl Performer {
    /// The studio whose frames a placement made now joins: the next, while it moves there.
    #[must_use]
    pub const fn placing_studio(&self) -> Studio {
        match &self.hanging {
            Hanging::Settled => self.studio,
            Hanging::Moving(moving) => Studio { screen: moving.screen, ..self.studio },
        }
    }

    pub fn handle_restage(
        &mut self,
        Restage { screen }: Restage,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Restaged>, Fault> {
        self.strike(turn)?;
        let number = self.number();
        let studio = Studio { screen, ..self.studio };
        let places = match &self.act {
            Act::On { wardrobe, .. } => wardrobe.places(&studio),
            Act::Offstage => Vec::new(),
        };
        for (what, place) in &places {
            turn.to(path::<Renderer>(())).ask(place, &Sewing { number, what: *what })?;
        }

        let (held, later) = turn.hold();
        let left = u32::try_from(places.len()).unwrap_or(u32::MAX);
        let telling = Telling::Owed(held);
        self.hanging = Hanging::Moving(Box::new(Moving { number, screen, left, placed: Vec::new(), telling }));
        self.place_fitting_again(turn)?;
        self.tell_restaged(turn)?;

        Ok(Reply::Later(later))
    }

    /// Places what is being made in the frame that placements join now.
    fn place_fitting_again(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let (number, studio) = (self.number(), self.placing_studio());
        match &mut self.next {
            Next::Fitting(fitting) => fitting.place_again(number, &studio, turn),
            Next::Nothing => Ok(()),
        }
    }

    /// Tells the stage once all is placed in the next frame. What is being made and was asked to be placed there is
    /// waited for too, so that it is swapped in with the frame: were it not, a stage resized at every `Tick` would
    /// have it placed again each time, and never drawn.
    pub fn tell_restaged(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Hanging::Moving(moving) = &mut self.hanging else {
            return Ok(());
        };
        let is_placing = match &self.next {
            Next::Fitting(fitting) => matches!(fitting.stitch, Stitch::Placing { .. }),
            Next::Nothing => false,
        };
        if is_placing || moving.left > 0 {
            return Ok(());
        }
        if let Telling::Owed(held) = mem::replace(&mut moving.telling, Telling::Told) {
            turn.answer(held, &Restaged::Ready)?;
        }

        Ok(())
    }

    pub fn handle_cue(&mut self, cue: Cue, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match cue {
            Cue::Swap => self.move_over(turn),
            Cue::Strike => self.strike(turn),
        }
    }

    /// Draws all in the next frame in place of the last, with what is ready to be swapped in.
    fn move_over(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Hanging::Moving(moving) = mem::replace(&mut self.hanging, Hanging::Settled) else {
            return Ok(());
        };
        self.studio.screen = moving.screen;
        if let Act::On { wardrobe, .. } = &mut self.act {
            let last = wardrobe.unplace();
            wardrobe.pieces.extend(moving.placed);
            turn.to(path::<Renderer>(())).send(&wardrobe.list())?;
            for placed in last {
                turn.to(path::<Renderer>(())).send(&placed.release())?;
            }
        }

        // The stage tells how much time passed right after.
        let still = Advance { delta_nanos: 0 };
        match mem::replace(&mut self.next, Next::Nothing) {
            Next::Fitting(fitting) if fitting.stitch == Stitch::Ready => self.swap(*fitting, still, turn),
            next => {
                self.next = next;
                Ok(())
            }
        }
    }

    /// Gives up the next frame, if it was moving there: what was placed in it is released, and what the renderer has
    /// yet to answer is as it comes.
    pub fn strike(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Hanging::Moving(moving) = mem::replace(&mut self.hanging, Hanging::Settled) else {
            return Ok(());
        };
        for (_, placed) in &moving.placed {
            turn.to(path::<Renderer>(())).send(&placed.release())?;
        }
        if let Telling::Owed(held) = moving.telling {
            turn.answer(held, &Restaged::Refused)?;
        }

        self.place_fitting_again(turn)
    }
}

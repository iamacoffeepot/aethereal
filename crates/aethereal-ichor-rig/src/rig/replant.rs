use super::Rig;
use super::gait::lifted;
use super::step::let_go;
use crate::figure::{Figure, Moment};
use crate::foot::{Aim, Foot, Print, SoleShape};
use crate::{Footing, Ground};
use aethereal_math::Vec3;

impl Rig {
    /// Stands it on ground that has changed beneath it, in both of the steps [`Self::pose`] draws between. No time
    /// passes, and nothing it does is made faster or slower by it.
    ///
    /// A character without legs is not moved, and neither is one whose soles already lie on `ground`.
    pub fn replant<G: Ground>(&mut self, ground: &G) {
        if self.figure.legs.is_empty() {
            return;
        }

        let speed = self.travel.velocity.length();
        let last = self.now.place.y;
        self.before = replanted(&self.figure, &self.before, speed, ground);
        self.now = replanted(&self.figure, &self.now, speed, ground);
        self.height.value += self.now.place.y - last;
        self.down.value = self.now.down_meters;
    }
}

/// `moment` with its feet on `ground`, and its body as much higher or lower as the ground beneath it.
fn replanted<G: Ground>(figure: &Figure, moment: &Moment, speed: f32, ground: &G) -> Moment {
    let floor = ground.under(moment.place);
    let climbed = match (moment.floor, floor) {
        (Footing::On { height_meters: from, .. }, Footing::On { height_meters: to, .. }) => to - from,
        (Footing::Air, _) | (_, Footing::Air) => 0.0,
    };
    let offset = Vec3::Y * climbed;

    let mut standing = 0;
    let mut kept = 0;
    let mut replanted = Moment { place: moment.place + offset, floor, ..moment.clone() };
    for (foot, leg) in replanted.feet.iter_mut().zip(&figure.legs) {
        if let Some(last) = foot.print().copied() {
            let print = Print::on(ground, &leg.sole, last.ball, last.heading);
            standing += 1;
            kept += usize::from(print == Some(last));
            *foot = print.map_or_else(|| lifted(foot, leg, speed), |print| foot.onto(print));
        } else if let Foot::Swinging(swing) = foot {
            let mut cleared = swing.cleared(ground, &leg.sole, offset);
            cleared.aim = aimed(swing.aim, ground, &leg.sole, offset);
            *swing = cleared;
        }
    }
    let lies = standing > 0 && kept == standing;
    if lies {
        replanted = moment.clone();
    } else {
        replanted.down_meters = figure.reaching(&replanted.stance(figure));
    }
    let_go(figure, &mut replanted, speed);
    replanted
}

/// Where a foot in the air was going, on `ground`.
fn aimed<G: Ground>(aim: Aim, ground: &G, shape: &SoleShape, offset: Vec3) -> Aim {
    match aim {
        Aim::Unset => Aim::Unset,
        Aim::Ground(print) | Aim::Air(print) => {
            let hanging = Print { ball: print.ball + offset, sole: print.sole.moved(offset), ..print };
            Print::on(ground, shape, print.ball, print.heading).map_or(Aim::Air(hanging), Aim::Ground)
        }
    }
}

use super::gait::lifted_from;
use super::step::let_go;
use super::{Rig, facing, home, shown};
use crate::easing::{Drifting, Eased};
use crate::figure::{Figure, LegShape, Moment, RestBone, Role};
use crate::foot::{Aim, Foot, Print, Sole};
use crate::ground::Plane;
use crate::habit::Playing;
use crate::strand::Bead;
use crate::turn::vector_of;
use crate::{RigRefused, RigSpec, STEP_SECONDS};
use aethereal_data::Str;
use aethereal_ichor_sdf::{Form, Parent, RigidPose};
use aethereal_math::{Quat, Vec3};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// What a new form's parts were in the old one, each by its name.
struct Matches {
    bones: Vec<Option<usize>>,
    legs: Vec<Option<usize>>,
    expressions: Vec<Option<usize>>,
    /// For each of the new figure's strands, the old one of a chain all of whose bones match.
    strands: Vec<Option<usize>>,
}

impl Rig {
    /// The same character moved onto another form and spec, from `was`, the form it stands in now.
    ///
    /// What moves goes on as it did, and what the new proportions change eases in. [`Self::replant`] stands its new soles
    /// on the ground. It refuses nothing that [`Self::new`] accepts.
    pub fn refitted(&self, was: &Form, form: &Form, spec: &RigSpec) -> Result<Self, RigRefused> {
        let at = RigidPose { rotation: self.now.facing, translation: self.now.place };
        let mut rig = Self::new(form, spec, at)?;
        let matches = Matches::new(&self.figure, was, &rig.figure, form, spec);

        rig.travel = self.travel;
        rig.height = self.height;
        rig.heading = self.heading;
        rig.lean = self.lean;
        rig.down = self.down;
        rig.give = self.give;
        rig.rise = self.rise;
        rig.gait = self.gait;
        if rig.figure.legs.is_empty() == self.figure.legs.is_empty() {
            rig.upright = self.upright;
        }
        for habit in &mut rig.habits {
            let old = matches.expressions[usize::from(habit.expression().0)];
            let last = self.habits.iter().find(|last| old == Some(usize::from(last.expression().0)));
            *habit = last.map_or(*habit, |last| habit.resumed(last));
        }
        self.hand_over_weights(&mut rig, &matches);

        self.hand_over_turns(&mut rig, &matches);
        rig.before = self.refitted_moment(&self.before, &rig, &matches);
        rig.now = self.refitted_moment(&self.now, &rig, &matches);
        rig.now.weights = shown(&rig.weights, &rig.habits);
        self.hand_over_height(&mut rig, &matches);
        self.hand_over_feet(&mut rig);

        let moves = rig.figure.moves_as_they_are(&rig.now.stance(&rig.figure));
        for ((bead, strand), old) in rig.beads.iter_mut().zip(&rig.figure.strands).zip(&matches.strands) {
            let velocity = old.map_or(self.travel.velocity, |old| self.beads[old].velocity);
            *bead = Bead::hung(strand, moves[usize::from(strand.bone.0)].rotation, velocity);
        }
        Ok(rig)
    }

    /// Gives `rig` how much of each expression showed: what its habits do not play now is what is left to ease.
    fn hand_over_weights(&self, rig: &mut Self, matches: &Matches) {
        for (place, (weight, old)) in rig.weights.iter_mut().zip(&matches.expressions).enumerate() {
            let Some(old) = *old else {
                continue;
            };
            let last = self.weights[old];
            let left = played(&self.habits, old) - played(&rig.habits, place);
            *weight = Eased { value: last.value + left, rate: last.rate };
        }
    }

    /// Gives `rig` each look and each stride a matched bone follows, and as what is left over each matched bone's turn that nothing gives
    /// it now.
    fn hand_over_turns(&self, rig: &mut Self, matches: &Matches) {
        let mut followed = Vec::with_capacity(rig.gaze.len());
        for glance in &mut rig.gaze {
            let bone = matches.bones[usize::from(glance.bone.0)];
            if let Some(old) = self.gaze.iter().find(|old| bone == Some(usize::from(old.bone.0))) {
                glance.turned = old.turned;
                followed.push(glance.bone);
            }
        }

        let mut swayed = Vec::with_capacity(rig.sways.len());
        for swaying in &mut rig.sways {
            let bone = matches.bones[usize::from(swaying.bone().0)];
            if let Some(old) = self.sways.iter().find(|old| bone == Some(usize::from(old.bone().0))) {
                swaying.turned = old.turned;
                swayed.push(swaying.bone());
            }
        }

        let given = rig.given_turns();
        let turns = [&self.before, &self.now].map(|moment| self.turns_of(moment));
        let was_center = matches.bones[usize::from(rig.figure.center.0)];
        for (index, bone) in rig.figure.bones.iter().enumerate() {
            let (Some(old), Role::Turned) = (matches.bones[index], bone.role) else {
                continue;
            };
            let leaned = usize::from(self.figure.center.0) == old;
            let leans = usize::from(rig.figure.center.0) == index;
            let looked = self.gaze.iter().any(|glance| usize::from(glance.bone.0) == old);
            let looks = followed.iter().any(|glance| usize::from(glance.0) == index);
            let strode = self.sways.iter().any(|swaying| usize::from(swaying.bone().0) == old);
            let strides = swayed.iter().any(|bone| usize::from(bone.0) == index);
            let alike = leaned == leans && looked == looks && strode == strides && (!leans || was_center == Some(old));
            let free = self.figure.bones[old].role == Role::Turned;
            rig.left_over[index] = if alike && free {
                self.left_over[old]
            } else {
                Drifting {
                    at: vector_of(turns[1][old] * given[index].conjugate()),
                    rate: vector_of(turns[1][old] * turns[0][old].conjugate()) / STEP_SECONDS,
                }
            };
        }
    }

    /// Every bone's turn from rest in its parent's at `moment`, those of legs and strands among them.
    fn turns_of(&self, moment: &Moment) -> Vec<Quat> {
        let moves = self.figure.moves_as_they_are(&moment.stance(&self.figure));
        let turned = |(bone, own): (&RestBone, &RigidPose)| {
            let parent = match bone.parent {
                Parent::Root => moment.facing,
                Parent::Bone(parent) => moves[usize::from(parent.0)].rotation,
            };
            (parent.conjugate() * own.rotation).normalize()
        };
        self.figure.bones.iter().zip(&moves).map(turned).collect()
    }

    /// `moment` of this rig as `rig` has it, whose bones are `matches` of this one's.
    fn refitted_moment(&self, moment: &Moment, rig: &Self, matches: &Matches) -> Moment {
        let turns = self.turns_of(moment);
        let turned = rig.figure.bones.iter().zip(&matches.bones).map(|(bone, old)| {
            let old = match bone.role {
                Role::Turned => *old,
                Role::Strand(strand) => matches.strands[usize::from(strand)].and(*old),
                Role::Leg(_) | Role::Carried | Role::Hinged(_) => None,
            };
            old.map_or(Quat::IDENTITY, |old| turns[old])
        });
        let feet = rig.figure.legs.iter().zip(&matches.legs).map(|(leg, old)| {
            old.map_or_else(|| self.newly_stood(moment, leg), |old| refitted_foot(moment.feet[old], leg))
        });
        let weights = matches.expressions.iter().map(|old| old.map_or(0.0, |old| moment.weights[old]));
        Moment {
            place: moment.place,
            facing: moment.facing,
            down_meters: moment.down_meters,
            give: moment.give,
            turns: turned.collect(),
            feet: feet.collect(),
            weights: weights.collect(),
            floor: moment.floor,
        }
    }

    /// A leg that is new, standing under the body.
    fn newly_stood(&self, moment: &Moment, leg: &LegShape) -> Foot {
        let heading = self.heading.value;
        let at = home(leg.sole.ball, moment.place, heading);
        let level = Plane::level(moment.place.y);
        let print = Print::on(&level, &leg.sole, at, facing(heading) * leg.sole.ahead);
        let hanging = Sole { hinge: at, laid: leg.sole.laid(Vec3::Y, Vec3::Z), rear_pitch: 0.0, fore_pitch: 0.0 };
        print.map_or_else(|| lifted_from(hanging, leg), |print| Foot::Planted { print })
    }

    /// Keeps the center where it was in the world, in both steps, and gives `rig` the difference to ease away.
    fn hand_over_height(&self, rig: &mut Self, matches: &Matches) {
        let Some(old) = matches.bones[usize::from(rig.figure.center.0)] else {
            return;
        };
        let height = |of: &Self, bone: usize| of.now.stance(&of.figure).body().apply(of.figure.bones[bone].joint).y;
        let goal = height(self, old);
        let difference = goal - height(rig, usize::from(rig.figure.center.0));
        rig.rise.value += difference;
        rig.now.place += Vec3::Y * difference;
        rig.before.place += Vec3::Y * difference;
    }

    /// Lets go of each foot of `rig` that its new leg does not reach, in both steps.
    fn hand_over_feet(&self, rig: &mut Self) {
        let speed = self.travel.velocity.length();
        for moment in [&mut rig.before, &mut rig.now] {
            let_go(&rig.figure, moment, speed);
        }
    }
}

/// How much `habits` play of the expression at `place`.
fn played(habits: &[Playing], place: usize) -> f32 {
    habits.iter().filter(|habit| usize::from(habit.expression().0) == place).map(Playing::weight).sum()
}

impl Matches {
    fn new(old: &Figure, was: &Form, new: &Figure, form: &Form, spec: &RigSpec) -> Self {
        let names = |form: &Form| -> Vec<Str> { form.skeleton.bones.iter().map(|bone| bone.name.clone()).collect() };
        let bones = matched(&names(was), &names(form), old.bones.len());
        let expressions = matched(&old.expressions, &new.expressions, old.expressions.len());
        let leg = |leg: &LegShape| {
            let ankle = bones[usize::from(leg.ankle.0)];
            old.legs.iter().position(|old| Some(usize::from(old.ankle.0)) == ankle)
        };
        let legs = new.legs.iter().map(leg).collect();

        let mut strands = Vec::with_capacity(new.strands.len());
        for chain in &spec.chains {
            let places: Option<Vec<usize>> = chain.bones.iter().map(|bone| bones[usize::from(bone.0)]).collect();
            let first = places.as_deref().and_then(|places| same_chain(old, places));
            strands.extend((0..chain.bones.len().saturating_sub(1)).map(|place| first.map(|first| first + place)));
        }
        Self { bones, legs, expressions, strands }
    }
}

/// The first of the old figure's strands that hang as `bones`, when those are all of one chain in its order.
fn same_chain(old: &Figure, bones: &[usize]) -> Option<usize> {
    let (root, rest) = bones.split_first()?;
    let Role::Strand(first) = old.bones[*rest.first()?].role else {
        return None;
    };
    let first = usize::from(first);
    let rooted = old.bones[*root].role == Role::Carried;
    let named = |strand: usize| old.strands.get(strand).map(|strand| usize::from(strand.bone.0));
    let ordered = rest.iter().enumerate().all(|(place, bone)| named(first + place) == Some(*bone));
    // A chain that went on past these bones was a longer one.
    let ended = named(first + rest.len()).is_none_or(|next| {
        let last = rest[rest.len() - 1];
        match old.bones[next].parent {
            Parent::Root => true,
            Parent::Bone(parent) => usize::from(parent.0) != last,
        }
    });
    (rooted && ordered && ended).then_some(first)
}

/// The place among `old` names, of which `most` count, of each of `new`.
fn matched(old: &[Str], new: &[Str], most: usize) -> Vec<Option<usize>> {
    let places: BTreeMap<&Str, usize> = old.iter().take(most).zip(0..).collect();
    new.iter().map(|name| places.get(name).copied()).collect()
}

/// A foot in a new sole, its ball where the old one's was and on ground that faces as it did.
fn refitted_foot(foot: Foot, leg: &LegShape) -> Foot {
    let again = |print: Print, up: Vec3| {
        let ground = Plane { point: print.ball, normal: up };
        Print::on(&ground, &leg.sole, print.ball, print.heading).unwrap_or(print)
    };
    match foot {
        Foot::Planted { print } | Foot::Rolling { print, .. } | Foot::Landing { print, .. } => {
            foot.onto(again(print, print.normal))
        }
        Foot::Swinging(mut swing) => {
            swing.aim = match swing.aim {
                Aim::Unset => Aim::Unset,
                Aim::Ground(print) => Aim::Ground(again(print, print.normal)),
                Aim::Air(print) => Aim::Air(again(print, print.normal)),
            };
            Foot::Swinging(swing)
        }
    }
}

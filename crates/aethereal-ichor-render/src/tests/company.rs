//! Who is drawn, when, and on what ground.

use super::figure;
use crate::desk::Studio;
use crate::performer::{Floor, Footprint, GroundLaid};
use crate::{CharacterRefused, Entered, EntityId, Grounded, Leave, Left, Medium, Replace, Replaced, Stage};
use aethereal_actor::{Answered, Render};
use aethereal_data::{Kind, KindId};
use aethereal_math::Vec3;
use aethereal_render::Release;
use aethereal_render::draw_list::DrawList;
use aethereal_render::storage::WriteStorage;
use aethereal_substrate::harness::Unheard;
use aethereal_substrate::harness::{Handed, Turned};
use core::time::Duration;

/// A frame at 144 hertz.
const SWIFT: Duration = Duration::from_nanos(6_944_444);

/// Whether the turn was handed a `K`.
fn is_of<K: Kind>(turned: &Turned) -> bool {
    matches!(&turned.handed, Handed::Mail(mail) if mail.kind() == KindId::of::<K>())
}

fn places<K: Kind>(turns: &[Turned]) -> Vec<usize> {
    turns.iter().enumerate().filter(|(_, turned)| is_of::<K>(turned)).map(|(at, _)| at).collect()
}

/// How far the soles of whoever stands are from a slope of `rise`, at the most, as the stage was last told.
fn off_ground(studio: &mut Studio, rise: f32) -> Result<Option<f32>, Unheard> {
    let soles = studio.stage()?.scene.footprints.iter().flat_map(|told: &Footprint| &told.soles);
    let off = soles.flat_map(|sole| [sole.heel, sole.toe]).map(|at| at.x.mul_add(-rise, at.y).abs());
    Ok(off.reduce(f32::max))
}

#[test]
fn the_first_frame_of_an_entity_on_a_slope_has_its_soles_on_it() -> Result<(), Unheard> {
    // Catches a rig drawn at rest over the level plane until its first whole step, which at 144 hertz is a frame late.
    let mut studio = Studio::open()?;
    let laid = studio.lay(&figure::slope(0.2), &figure::plain(Medium::Stone))?;
    assert_eq!(laid, Answered::Yes(Grounded::Set));
    let woman = studio.character(&figure::woman(), &figure::walker(), &figure::materials())?;
    let _asked = studio.ask_to_enter(1, Vec3::new(1.0, 0.0, 0.0), 0.0, woman)?;
    let mut frames = 0;
    for _ in 0..12 {
        studio.cycle(SWIFT);
        if let Some(off) = off_ground(&mut studio, 0.2)? {
            frames += 1;
            assert!(off < 0.0005, "frame {frames}: {off} metres off");
        }
    }
    assert!(frames > 4, "she was drawn for {frames}");

    Ok(())
}

#[test]
fn no_frame_draws_new_ground_under_old_feet() -> Result<(), Unheard> {
    // Catches performers told of a new ground a step late: a frame between the swap and their planting shows feet in it.
    let mut studio = Studio::open()?;
    studio.lay(&figure::slope(0.0), &figure::plain(Medium::Stone))?;
    let woman = studio.character(&figure::woman(), &figure::walker(), &figure::materials())?;
    studio.enter(1, Vec3::new(1.0, 0.0, 0.0), woman)?;
    drop(studio.turned());
    studio.lay(&figure::slope(0.2), &figure::plain(Medium::Stone))?;

    let turns = studio.turned();
    let (swapped, planted) = (places::<GroundLaid>(&turns), places::<Floor>(&turns));
    assert_eq!(swapped.len(), 1);
    let [told] = planted[..] else {
        panic!("her performer was told once: {planted:?}");
    };
    // The list that draws the new ground and the pose that stands on it are both the renderer's before its next frame.
    let list = places::<DrawList>(&turns)[0];
    let wrote = places::<WriteStorage>(&turns).into_iter().find(|at| *at > told);
    let until = wrote.unwrap_or_else(|| panic!("the pose is written"));
    let (from, until) = (list.min(swapped[0]), until.max(list));
    let between = places::<Render>(&turns).into_iter().filter(|at| (from..until).contains(at)).count();
    assert_eq!(between, 0);

    assert!(off_ground(&mut studio, 0.2)? < Some(0.0005));

    Ok(())
}

#[test]
fn no_frame_falls_inside_a_swap() -> Result<(), Unheard> {
    // Catches a character's old meshes let go of in one step and its new list sent in another: a frame of nothing, or of
    // a new body in an old pose.
    let mut studio = Studio::open()?;
    let ball = studio.character(&figure::ball(0.2), &figure::still(), &figure::plain(Medium::Stone))?;
    let block = figure::slab(Vec3::splat(0.2), 0.5);
    let block = studio.character(&block, &figure::still(), &figure::plain(Medium::Stone))?;
    studio.enter(1, Vec3::Y, ball)?;
    drop(studio.turned());
    assert_eq!(studio.replace(1, block)?, Answered::Yes(Replaced::Replaced(EntityId(1))));

    let turns = studio.turned();
    let (drawn_at, freed_at) = (places::<DrawList>(&turns), places::<Release>(&turns));
    let ([drawn], [first, .., last]) = (&drawn_at[..], &freed_at[..]) else {
        panic!("one list, and the ball let go of: {drawn_at:?} {freed_at:?}");
    };
    assert!(drawn < first, "the new is drawn before the old is let go of");
    let posed = places::<WriteStorage>(&turns).into_iter().rfind(|at| at < drawn);
    let posed = posed.unwrap_or_else(|| panic!("its pose is written before it is drawn"));
    let frames = places::<Render>(&turns).into_iter().filter(|at| (posed..*last).contains(at)).count();
    assert_eq!(frames, 0);

    Ok(())
}

#[test]
fn a_number_is_one_entitys_until_it_leaves() -> Result<(), Unheard> {
    // Catches a number taken twice, one still taken after its entity left or was refused, and an answer never sent.
    let mut studio = Studio::open()?;
    let stage = studio.harness.root::<Stage>();
    let ball = studio.character(&figure::ball(0.2), &figure::still(), &figure::plain(Medium::Stone))?;
    let bare = crate::Character { materials: Vec::new(), ..ball.clone() };
    let one = EntityId(1);

    let refused = CharacterRefused::Materials { given: 0, named: 1 };
    assert_eq!(studio.enter(1, Vec3::Y, bare)?, Answered::Yes(Entered::Refused(refused)));
    assert_eq!(studio.enter(1, Vec3::Y, ball.clone())?, Answered::Yes(Entered::Entered(one)));
    assert_eq!(studio.enter(1, Vec3::Y, ball.clone())?, Answered::Yes(Entered::Taken(one)));
    assert_eq!(studio.enter(0, Vec3::Y, ball.clone())?, Answered::Yes(Entered::Taken(EntityId(0))));
    assert_eq!(studio.replace(2, ball.clone())?, Answered::Yes(Replaced::Absent(EntityId(2))));

    let block =
        studio.character(&figure::slab(Vec3::splat(0.2), 0.5), &figure::still(), &figure::plain(Medium::Stone))?;
    let first = studio.harness.ask(stage, &Replace::character(one, block))?;
    let second = studio.harness.ask(stage, &Replace::character(one, ball.clone()))?;
    assert_eq!(studio.hear(first)?, Answered::Yes(Replaced::Refused(CharacterRefused::Superseded)));
    assert_eq!(studio.hear(second)?, Answered::Yes(Replaced::Replaced(one)));

    let left = studio.harness.ask(stage, &Leave { entity: one })?;
    assert_eq!(studio.hear(left)?, Answered::Yes(Left::Left(one)));
    let absent = studio.harness.ask(stage, &Leave { entity: one })?;
    assert_eq!(studio.hear(absent)?, Answered::Yes(Left::Absent(one)));
    assert_eq!(studio.enter(1, Vec3::Y, ball)?, Answered::Yes(Entered::Entered(one)));

    Ok(())
}

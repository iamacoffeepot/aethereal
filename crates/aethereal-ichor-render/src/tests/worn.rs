//! That what a character wears is drawn, moves with it, and is as fine as it has to be.

use super::figure;
use crate::desk::{HEIGHT, Studio, WIDTH, draws, pixel};
use crate::passes::{Casts, Census, Surfaces};
use crate::performer::Vantage;
use crate::{Character, CharacterRefused, Entered, EntityId, Look, Medium};
use aethereal_actor::{Actors, Answered};
use aethereal_data::{Decode, Kind, Str, text};
use aethereal_ichor_mesh::{
    BakeRefused, Layer, Level, Moved, NO_FLOW, Piece, Run, Sculpt, SculptRefused, SculptVertex, pack_direction,
};
use aethereal_ichor_rig::{Intent, Wanted};
use aethereal_ichor_sdf::{Expression, ExpressionId, Form, MaterialId, RigidPose};
use aethereal_math::{Quat, Vec3};
use aethereal_render::bundle::{BundleDrawn, BundlePlace, BundleStep, CreateBundle};
use aethereal_render::pass::PassName;
use aethereal_substrate::harness::{Handed, Turned, Unheard};
use core::time::Duration;

/// How far the expression of a [`placard`] lifts it.
const RISE: Vec3 = Vec3::new(0.0, 0.5, 0.0);

/// A dark sheet a metre wide and 0.2 tall about the origin, moved by `bone`. Its coarser level has only the half on
/// the left of whoever sees it, so that a picture tells which is drawn: it says that it is 3 mm off.
fn placard(bone: Str) -> Sculpt {
    let corner = |x: f32, y: f32| SculptVertex {
        position: Vec3::new(x, y, 0.0),
        normal: pack_direction(Vec3::Z),
        mass_normal: pack_direction(Vec3::Z),
        flow: NO_FLOW,
        bones: [0; 4],
        weights: [u16::MAX, 0, 0, 0],
        paint: [40, 128, 128, 255],
        line: [0, 0, 128, 128],
        wash: [128, 0, 0, 0],
    };
    let vertices: Vec<_> = [-0.5, 0.0, 0.5].into_iter().flat_map(|x| [corner(x, -0.1), corner(x, 0.1)]).collect();
    let lifted = |vertex: &SculptVertex| Moved { position: vertex.position + RISE, normal: vertex.normal };
    let half = vec![0, 2, 1, 1, 2, 3];
    // The other half comes first, so that the coarser level is not what the finer one begins with.
    let whole = [2, 4, 3, 3, 4, 5].into_iter().chain(half.iter().copied()).collect();
    let piece = Piece {
        name: text!("placard"),
        layer: Layer::Sheet,
        material: MaterialId(0),
        fineness: 12,
        levels: vec![
            Level { error_meters: 0.0, vertices: 6, indices: whole },
            Level { error_meters: 0.003, vertices: 4, indices: half },
        ],
        runs: vec![Run { expression: ExpressionId(0), first_vertex: 0, vertices: 6 }],
        moves: vertices.iter().map(lifted).collect(),
        vertices,
    };

    Sculpt { bones: vec![bone], expressions: vec![text!("lift")], pieces: vec![piece] }
}

/// A bead of a form that wears a [`placard`] on `bone`.
fn wearer(studio: &mut Studio, bone: Str) -> Result<Character, Unheard> {
    let lift = Expression { name: text!("lift"), changes: Vec::new() };
    let form = Form { expressions: vec![lift], ..figure::ball(0.02) };
    let character = studio.character(&form, &figure::still(), &figure::plain(Medium::Stone))?;
    let file = placard(bone).to_file().unwrap_or_else(|refused| panic!("a placard is kept: {refused:?}"));
    Ok(Character { sculpts: vec![studio.harness.put(file)?], ..character })
}

/// Which of `places` are dark, seen from `look`.
fn dark(studio: &mut Studio, look: Look, places: &[Vec3]) -> Result<Vec<bool>, Unheard> {
    studio.see_from(look)?;
    studio.pass(Duration::from_millis(50));
    let picture = studio.picture()?;
    Ok(places.iter().map(|at| picture.about(pixel(&look, *at)).y < 120.0).collect())
}

/// What the turn was handed, if that is a `K`.
fn handed<K: Kind + Decode<Actors>>(turned: &Turned) -> Option<K> {
    let Handed::Mail(mail) = &turned.handed else {
        return None;
    };
    mail.read().unwrap_or_else(|error| panic!("mail is read as its kind: {error:?}"))
}

fn from_afar(meters: f32) -> Look {
    let eye = RigidPose { rotation: Quat::IDENTITY, translation: Vec3::new(0.0, 1.0, meters) };
    Look { eye, ..Look::default() }
}

#[test]
fn a_sculpt_stands_with_its_bone_and_moves_with_its_expression() -> Result<(), Unheard> {
    // Catches a sculpt drawn where it was made and not where its wearer stands, and one whose expression is the
    // form's own, which moves nothing of the form.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let character = wearer(&mut studio, text!("root"))?;
    let at = Vec3::new(0.0, 0.8, 0.0);
    studio.enter(1, at, character)?;
    let places = [at + Vec3::X * 0.3, at + RISE + Vec3::X * 0.3];
    assert_eq!(dark(&mut studio, Look::default(), &places)?, [true, false]);

    let wanted = vec![Wanted { expression: text!("lift"), weight: 1.0 }];
    studio.direct(1, Intent { expressions: wanted, ..Intent::REST })?;
    for _ in 0..60 {
        studio.pass(Duration::from_millis(50));
    }

    assert_eq!(dark(&mut studio, Look::default(), &places)?, [false, true]);

    Ok(())
}

#[test]
fn a_sculpt_is_drawn_as_finely_as_half_a_pixel_asks() -> Result<(), Unheard> {
    // Catches a level chosen once, as its wearer enters, one that never comes back, and an indirect record that draws
    // nothing. A pixel is 0.8 mm on what is a metre away, so 3 mm are half of one from 7.5 metres, and less within 6.
    if !draws() {
        return Ok(());
    }
    let mut studio = Studio::open()?;
    let character = wearer(&mut studio, text!("root"))?;
    studio.enter(1, Vec3::Y, character)?;
    let halves = [Vec3::new(-0.3, 1.0, 0.0), Vec3::new(0.3, 1.0, 0.0)];
    let mut seen = Vec::new();
    for meters in [4.65, 7.0, 8.0, 7.0, 5.5] {
        seen.push(dark(&mut studio, from_afar(meters), &halves)?);
    }
    assert_eq!(seen, [[true, true], [true, true], [true, false], [true, false], [true, true]]);

    Ok(())
}

#[test]
fn a_window_made_smaller_draws_a_sculpt_coarser() -> Result<(), Unheard> {
    // Catches a performer never told that its pixels grew: only a new look would then change a level.
    let mut studio = Studio::open()?;
    let character = wearer(&mut studio, text!("root"))?;
    studio.enter(1, Vec3::Y, character)?;
    studio.see_from(from_afar(4.65))?;
    studio.pass(Duration::from_millis(50));
    drop(studio.turned());

    studio.resize(WIDTH / 4, HEIGHT / 4);
    studio.pass(Duration::from_millis(50));
    studio.pass(Duration::from_millis(50));
    let turns = studio.turned();
    let told: Vec<Vantage> = turns.iter().filter_map(handed).collect();
    let [vantage] = told[..] else {
        panic!("its performer is told once: {told:?}");
    };
    let is_larger = vantage.pixel_ratio > 0.003;
    assert!(is_larger, "a pixel is four times as wide as it was: {vantage:?}");

    Ok(())
}

#[test]
fn what_casts_of_a_sculpt_is_drawn_by_the_second_of_its_records() -> Result<(), Unheard> {
    // Catches a shadow drawn as finely as what is seen, which no picture shows and which costs the frame its time.
    let mut studio = Studio::open()?;
    let character = wearer(&mut studio, text!("root"))?;
    studio.enter(1, Vec3::Y, character)?;
    let turns = studio.turned();
    let mut drawn: Vec<(u64, Vec<PassName>)> = Vec::new();
    // The bundle of what it is drawn from holds blobs, which a record does not keep: only the one that places it reads.
    let placing = turns.iter().filter_map(|turned| turned.read::<CreateBundle>().ok());
    for step in placing.flat_map(|bundle| bundle.steps) {
        if let BundleStep::Place(BundlePlace { instances: BundleDrawn::Indirect { at, .. }, joins, .. }) = step {
            drawn.push((at, joins.into_iter().map(|join| join.pass).collect()));
        }
    }
    drawn.sort_by_key(|(at, _)| *at);
    let seen = vec![PassName::of::<Census>(), PassName::of::<Surfaces>()];
    // A record is five words, and the second begins where the first ends.
    assert_eq!(drawn, [(0, seen), (20, vec![PassName::of::<Casts>()])]);

    Ok(())
}

#[test]
fn a_sculpt_for_other_bones_is_refused_by_name() -> Result<(), Unheard> {
    // Catches a head hung on whichever bone has its number, and a refusal that leaves its number taken.
    let mut studio = Studio::open()?;
    let stranger = wearer(&mut studio, text!("tail"))?;
    let fits = wearer(&mut studio, text!("root"))?;
    let why = SculptRefused::Bone { bone: 0 };
    let refused = CharacterRefused::Bake(BakeRefused::Sculpt { sculpt: 0, why });
    assert_eq!(studio.enter(1, Vec3::Y, stranger)?, Answered::Yes(Entered::Refused(refused)));
    assert_eq!(studio.enter(1, Vec3::Y, fits)?, Answered::Yes(Entered::Entered(EntityId(1))));

    Ok(())
}

//! That a face moves whole.

use super::figure;
use crate::desk::{Studio, draws, pixel};
use crate::{Look, Material, Medium};
use aethereal_data::text;
use aethereal_ichor_rig::{Intent, Wanted};
use aethereal_ichor_sdf::{Expression, Form, NodeChange, NodeId};
use aethereal_math::Vec3;
use aethereal_substrate::harness::Unheard;
use core::time::Duration;

const RISE: Vec3 = Vec3::new(0.0, 0.03, 0.0);

/// Stone that is told from pale paper wherever it is lit.
fn dark() -> [Material; 1] {
    [Material { base: Vec3::splat(0.05), ..figure::plain(Medium::Stone)[0] }]
}

fn places() -> Vec<Vec3> {
    let rows = [0.4, 0.8, 1.2].into_iter();
    rows.flat_map(|up| [-0.45, -0.15, 0.15, 0.45].map(|aside| Vec3::new(aside, up, 0.0))).collect()
}

fn raised(node: u32, at: Vec3) -> NodeChange {
    NodeChange { node: NodeId(node), to: figure::small_egg(at + RISE) }
}

/// Plays all of `expressions` on twelve balls, and answers which of them rose.
fn risen(expressions: Vec<Expression>) -> Result<Vec<bool>, Unheard> {
    let wanted = expressions.iter().map(|expression| Wanted { expression: expression.name.clone(), weight: 1.0 });
    let intent = Intent { expressions: wanted.collect(), ..Intent::REST };
    let form = Form { expressions, ..figure::eggs(&places()) };
    let mut studio = Studio::open()?;
    let balls = studio.character(&form, &figure::still(), &dark())?;
    studio.enter(1, Vec3::ZERO, balls)?;
    let before = studio.picture()?;
    studio.direct(1, intent)?;
    for _ in 0..60 {
        studio.pass(Duration::from_millis(50));
    }
    let after = studio.picture()?;

    // Just over each ball as it was, and well inside it as it is to be.
    let look = Look::default();
    let crowns = places().into_iter().map(|at| pixel(&look, at + RISE * 0.5 + Vec3::Y * 0.06));
    Ok(crowns.map(|(column, row)| before.at(column, row)[2].abs_diff(after.at(column, row)[2]) > 20).collect())
}

#[test]
fn an_expression_moves_every_solid_it_names() -> Result<(), Unheard> {
    // Catches a blink of a face of many parts that moves some of them and leaves the rest.
    if !draws() {
        return Ok(());
    }
    let changes = (0..).zip(places()).map(|(node, at)| raised(node, at)).collect();
    assert_eq!(risen(vec![Expression { name: text!("up"), changes }])?, [true; 12]);

    Ok(())
}

#[test]
fn every_expression_wanted_shows_at_once() -> Result<(), Unheard> {
    // Catches a bound on how many show, past which a brow or a breath stops as something else is said.
    if !draws() {
        return Ok(());
    }
    let one = |(node, at)| Expression { name: text!("up {node}"), changes: vec![raised(node, at)] };
    assert_eq!(risen((0..).zip(places()).map(one).collect())?, [true; 12]);

    Ok(())
}

#[test]
fn half_of_an_expression_moves_half_of_the_way() -> Result<(), Unheard> {
    // Catches an expression shown whole however little of it is asked for, so that a breath swells at once.
    if !draws() {
        return Ok(());
    }
    let (at, rise) = (Vec3::Y, Vec3::Y * 0.08);
    let changes = vec![NodeChange { node: NodeId(0), to: figure::small_egg(at + rise) }];
    let form = Form { expressions: vec![Expression { name: text!("up"), changes }], ..figure::eggs(&[at]) };
    let mut studio = Studio::open()?;
    let ball = studio.character(&form, &figure::still(), &dark())?;
    studio.enter(1, Vec3::ZERO, ball)?;
    let before = studio.picture()?;
    let wanted = vec![Wanted { expression: text!("up"), weight: 0.5 }];
    studio.direct(1, Intent { expressions: wanted, ..Intent::REST })?;
    for _ in 0..60 {
        studio.pass(Duration::from_millis(50));
    }
    let after = studio.picture()?;

    let crown = at + Vec3::Y * 0.06;
    let covers = |part: f32| {
        let (column, row) = pixel(&Look::default(), crown + rise * part);
        before.at(column, row)[2].abs_diff(after.at(column, row)[2]) > 20
    };

    assert_eq!((covers(0.25), covers(0.75)), (true, false), "a quarter and three quarters of the way up");

    Ok(())
}

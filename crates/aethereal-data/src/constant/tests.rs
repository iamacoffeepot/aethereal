//! The constant writers checked against the codec that writes the same values at run time.

use super::schema;
use crate::{Kind, KindName, Plain, Schema, SchemaNodes, Shape, to_bytes};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// A point, which the shape below holds in several places, so its node is shared.
#[derive(Plain)]
#[kind(name = "aether.test.point")]
struct Point {
    x: f32,
    y: f32,
}

/// A mark, of each kind of variant.
#[derive(Plain)]
enum Mark {
    Bare,
    At(Point, u8),
    Named { point: Point, label: String },
}

/// A value of every shape a schema has but a JSON value, some held twice and some nested in others.
#[derive(Plain)]
struct Everything {
    on: bool,
    count: i64,
    ratio: f64,
    label: String,
    bytes: Vec<u8>,
    maybe: Option<Point>,
    points: Vec<Point>,
    corners: [Point; 4],
    marks: BTreeMap<String, Mark>,
    pair: (u8, Point),
    again: Point,
}

/// Every shape a schema has, a JSON value and links of each sort among them, which no plain type here holds.
const EVERYTHING: &Shape = &Shape::Tuple {
    elements: &[
        Everything::SHAPE,
        Shape::Json,
        Shape::Link { written: &Point::SHAPE, kind: Some(Point::KEY) },
        Shape::Link { written: &Point::SHAPE, kind: None },
    ],
};
const ROOM: usize = schema::shapes(EVERYTHING);
const LEN: usize = schema::write::<ROOM>(&mut [], 0, EVERYTHING);
const WRITTEN: [u8; LEN] = {
    let mut out = [0; LEN];
    let _ = schema::write::<ROOM>(&mut out, 0, EVERYTHING);

    out
};

#[test]
fn a_schema_written_in_a_constant_is_the_flat_schema_its_shape_makes() {
    // Catches the constant writer and `SchemaNodes::of` drifting apart: a shape given a node when one equal to it has
    // one, children written in another order, or a selector numbered otherwise than the case it stands for, so a
    // section's reader refuses it, or reads a schema other than the type's.
    assert_eq!(to_bytes(&SchemaNodes::of(EVERYTHING)), Ok(WRITTEN.to_vec()));
}

#[test]
fn text_and_counts_are_written_as_the_codec_writes_them() {
    // Catches a constant writer of text or a count in another width or byte order than the codec's, so a section's
    // plain type does not read back what the constant wrote.
    const NAME: &str = KindName::of::<Point>().as_str();
    const LEN: usize = super::text(&mut [], 0, NAME);
    const WRITTEN: [u8; LEN] = {
        let mut out = [0; LEN];
        let _ = super::text(&mut out, 0, NAME);

        out
    };
    assert_eq!(to_bytes(&String::from(NAME)), Ok(WRITTEN.to_vec()));
}

#[test]
fn a_writer_short_of_room_writes_nothing_but_says_how_far_it_reaches() {
    // Catches a writer that writes past what `out` holds, or answers with where it stopped rather than where its value
    // ends, so the length a section is sized by comes out short.
    let mut out = [0; 3];
    assert_eq!(super::put(&mut out, 1, &[1, 2, 3]), 4);
    assert_eq!(out, [0; 3]);
}

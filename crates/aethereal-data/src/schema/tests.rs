//! The schema's tests: where a shape holds a reference.

use super::*;

/// A reference, written as an id.
const REFERENCE: Shape = Shape::Reference { written: &Shape::Integer(Integer::U64), protocol: &[] };

/// A number.
const NUMBER: Shape = Shape::Integer(Integer::U64);

/// Fields of plain values, the reference last.
const FIELDS: &[Field] = &[Field { name: "n", shape: NUMBER }, Field { name: "to", shape: REFERENCE }];

/// A variant that holds a number alone.
const PLAIN: Variant =
    Variant { name: "Plain", selector: 0, fields: Fields::Named(&[Field { name: "n", shape: NUMBER }]) };

/// An enum whose last variant alone holds a reference, among named fields.
const NAMED: Shape = Shape::Enum {
    name: "Named",
    variants: &[PLAIN, Variant { name: "Holding", selector: 1, fields: Fields::Named(FIELDS) }],
};

/// An enum whose last variant alone holds a reference, among positional fields.
const UNNAMED: Shape = Shape::Enum {
    name: "Unnamed",
    variants: &[PLAIN, Variant { name: "Holding", selector: 1, fields: Fields::Unnamed(&[NUMBER, REFERENCE]) }],
};

/// An enum that holds no reference.
const NONE: Shape = Shape::Enum {
    name: "None",
    variants: &[PLAIN, Variant { name: "Empty", selector: 1, fields: Fields::Unnamed(&[]) }],
};

#[test]
fn a_reference_is_found_however_deep_a_shape_holds_it() {
    // Catches a part of a shape the walk does not look into: a value of it would be read as holding no reference, and
    // a reference in it refused, so every piece of mail of its kind that holds one would not read (ADR-0054).
    let holding = [
        REFERENCE,
        Shape::Option(&REFERENCE),
        Shape::Sequence(&REFERENCE),
        Shape::Array { element: &REFERENCE, length: 2 },
        Shape::Map { key: &NUMBER, value: &REFERENCE },
        Shape::Struct { name: "Holder", fields: FIELDS },
        Shape::Tuple { elements: &[NUMBER, REFERENCE] },
        NAMED,
        UNNAMED,
        Shape::Link { written: &REFERENCE, kind: None },
    ];
    let plain = [
        Shape::Struct { name: "Plain", fields: &[Field { name: "n", shape: NUMBER }] },
        Shape::Option(&Shape::Sequence(&NUMBER)),
        NONE,
        Shape::Link { written: &NUMBER, kind: None },
    ];

    assert!(holding.iter().all(Shape::holds_reference));
    assert!(!plain.iter().any(Shape::holds_reference));
}

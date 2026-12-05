//! Tests for checking bytes against a schema.

#[cfg(feature = "json")]
use crate::json::rows::rows;
use crate::schema::DEPTH_LIMIT;
use crate::{
    Budget, DecodeError, Integer, Plain, Schema, SchemaFault, SchemaNode, SchemaNodes, Shape, from_bytes, to_bytes,
};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

#[derive(Debug, Clone, PartialEq, Plain)]
struct Unit;

#[derive(Debug, Clone, PartialEq, Plain)]
struct Pair(u16, bool);

#[derive(Debug, Clone, PartialEq, Plain)]
enum Choice {
    Empty,
    Positional(u8, String),
    #[plain(selector = 9)]
    Named {
        flag: bool,
        list: Vec<u32>,
    },
}

/// Every shape the vocabulary has but a JSON value, which has rules of its own, and a reference to an actor, which no
/// plain type of this crate holds.
#[derive(Debug, Clone, PartialEq, Plain)]
struct Varied {
    flag: bool,
    small: u8,
    medium: u16,
    word: u32,
    wide: u64,
    tiny: i8,
    short: i16,
    signed: i32,
    long: i64,
    single: f32,
    double: f64,
    text: String,
    bytes: Vec<u8>,
    maybe: Option<Vec<u8>>,
    absent: Option<String>,
    flags: Vec<bool>,
    numbers: Vec<u32>,
    fixed: [u16; 3],
    digest: [u8; 4],
    pairs: [Pair; 2],
    names: BTreeMap<String, u32>,
    signs: BTreeSet<i32>,
    blobs: BTreeSet<[u8; 2]>,
    keyed: BTreeMap<Vec<u8>, Choice>,
    tuple: (u8, String, bool),
    unit: Unit,
    choices: Vec<Choice>,
    nested: Vec<Vec<Option<Pair>>>,
}

/// A value of every shape, its collections holding more than one element.
fn varied() -> Varied {
    Varied {
        flag: true,
        small: 0xab,
        medium: 0x1234,
        word: 7,
        wide: u64::MAX,
        tiny: -3,
        short: -300,
        signed: -70_000,
        long: i64::MIN,
        single: 1.5,
        double: -0.25,
        text: String::from("héllo"),
        bytes: vec![0, 1, 0xff],
        maybe: Some(Vec::new()),
        absent: None,
        flags: vec![true, false, true],
        numbers: vec![1, 2, 3, 4],
        fixed: [1, 2, 3],
        digest: [9, 8, 7, 6],
        pairs: [Pair(1, false), Pair(2, true)],
        names: BTreeMap::from([(String::from("a"), 1), (String::from("b"), 2)]),
        signs: BTreeSet::from([-5, -1, 0, 4]),
        blobs: BTreeSet::from([[0, 1], [1, 0]]),
        keyed: BTreeMap::from([
            (vec![], Choice::Empty),
            (vec![1], Choice::Positional(3, String::from("x"))),
            (vec![1, 0], Choice::Named { flag: false, list: vec![5] }),
        ]),
        tuple: (1, String::from("two"), true),
        unit: Unit,
        choices: vec![Choice::Empty, Choice::Named { flag: true, list: vec![] }],
        nested: vec![vec![], vec![None, Some(Pair(4, true))]],
    }
}

/// What checking `bytes` against `T`'s schema, within a roomy budget, answers.
fn validated<T: Schema>(bytes: &[u8]) -> Result<(), DecodeError> {
    SchemaNodes::of(&T::SHAPE).validate_bytes(bytes, &mut Budget::new(1 << 20))
}

/// `value`'s plain bytes.
fn bytes_of<T: Plain>(value: &T) -> Vec<u8> {
    to_bytes(value).unwrap_or_default()
}

#[test]
fn a_value_of_every_shape_is_one() {
    // Catches a shape whose walk takes another number of bytes than its writer wrote, so a value is refused or its
    // neighbour is read from the wrong place.
    assert_eq!(validated::<Varied>(&bytes_of(&varied())), Ok(()));
    assert_eq!(validated::<Varied>(&bytes_of(&Varied { choices: Vec::new(), ..varied() })), Ok(()));
}

#[cfg(feature = "json")]
#[test]
fn every_json_row_is_one() {
    // Catches a shape the JSON walk reads that this walk refuses or reads to another length, JSON values included.
    for row in rows() {
        assert_eq!(row.schema.validate_bytes(&row.bytes, &mut Budget::new(1 << 20)), Ok(()), "row {}", row.json);
    }
}

#[test]
fn a_reference_is_checked_as_what_it_is_written_as() {
    // Catches a reference stepped over without reading what it is written as, so its bytes are not taken.
    let schema = SchemaNodes::of(&Shape::Reference { written: &Shape::Integer(Integer::U64), protocol: &[] });
    assert_eq!(schema.validate_bytes(&[0; 8], &mut Budget::new(16)), Ok(()));
    assert_eq!(schema.validate_bytes(&[0; 7], &mut Budget::new(16)), Err(DecodeError::UnexpectedEnd));
}

#[test]
fn it_refuses_what_a_decode_refuses_and_nothing_else() {
    // Catches a rule the walk checks differently from the decoders, found by changing each byte of a value of every
    // shape in turn: a count, a marker, a selector, a key out of order, or text that is not UTF-8.
    let bytes = bytes_of(&varied());
    for position in 0..bytes.len() {
        for replacement in [0x00, 0x01, 0x02, 0x80, 0xff] {
            let mut changed = bytes.clone();
            changed[position] = replacement;
            let decoded = from_bytes::<Varied>(&changed, &mut Budget::new(1 << 20)).map(|_| ());
            assert_eq!(validated::<Varied>(&changed).is_ok(), decoded.is_ok(), "byte {position} as {replacement}");
        }
    }
}

#[test]
fn truncated_or_trailing_bytes_are_refused() {
    // Catches a walk that stops at the end of its input as if the value ended there, or leaves bytes after it.
    let bytes = bytes_of(&varied());
    for length in 0..bytes.len() {
        assert!(validated::<Varied>(&bytes[..length]).is_err(), "the first {length} bytes");
    }
    let mut trailing = bytes;
    trailing.push(0);
    assert_eq!(validated::<Varied>(&trailing), Err(DecodeError::TrailingBytes { count: 1 }));
}

#[test]
fn each_rule_is_refused_as_a_decode_refuses_it() {
    // Catches a rule checked with another refusal than a decoder's, so a writer is told the wrong reason.
    assert_eq!(validated::<bool>(&[2]), Err(DecodeError::InvalidBoolean(2)));
    assert_eq!(validated::<Option<u8>>(&[2]), Err(DecodeError::InvalidOption(2)));
    assert_eq!(validated::<String>(&[2, 0, 0, 0, 0xc3, 0x28]), Err(DecodeError::InvalidUtf8));
    let bad_key = [1, 0, 0, 0, 1, 0, 0, 0, 0xff, 0, 0, 0, 0];
    assert_eq!(validated::<BTreeMap<String, u32>>(&bad_key), Err(DecodeError::InvalidUtf8));
    let mut unknown = bytes_of(&Choice::Empty);
    unknown[0] = 5;
    assert_eq!(
        validated::<Choice>(&unknown),
        Err(DecodeError::InvalidSelector { name: "named by a schema", selector: 5 })
    );
}

#[test]
fn keys_out_of_order_or_repeated_are_refused() {
    // Catches keys compared by their bytes where they are ordered by value (a negative integer's bytes sort after a
    // positive one's), and a repeated key taken as following the one before it.
    let mut descending = Vec::new();
    descending.extend_from_slice(&2_u32.to_le_bytes());
    descending.extend_from_slice(&0_i32.to_le_bytes());
    descending.extend_from_slice(&(-1_i32).to_le_bytes());
    assert_eq!(validated::<BTreeSet<i32>>(&descending), Err(DecodeError::KeyOrder));
    assert_eq!(validated::<BTreeSet<i32>>(&bytes_of(&BTreeSet::from([-1_i32, 0]))), Ok(()));

    let mut repeated = Vec::new();
    repeated.extend_from_slice(&2_u32.to_le_bytes());
    for _ in 0..2 {
        repeated.extend_from_slice(&bytes_of(&String::from("k")));
        repeated.push(1);
    }
    assert_eq!(validated::<BTreeMap<String, u8>>(&repeated), Err(DecodeError::KeyOrder));
}

#[test]
fn the_budget_bounds_the_walk_whatever_a_count_claims() {
    // Catches a run of values that take no bytes walked or stepped over for nothing, so four bytes of count make the
    // walk do four billion steps, and a walk that charges nothing for its steps.
    let mut empties = Vec::new();
    empties.extend_from_slice(&u32::MAX.to_le_bytes());
    let schema = SchemaNodes::of(&<Vec<Unit> as Schema>::SHAPE);
    assert!(matches!(schema.validate_bytes(&empties, &mut Budget::new(1024)), Err(DecodeError::BudgetExceeded { .. })));

    let flags = bytes_of(&vec![true; 8]);
    let schema = SchemaNodes::of(&<Vec<bool> as Schema>::SHAPE);
    assert!(matches!(schema.validate_bytes(&flags, &mut Budget::new(8)), Err(DecodeError::BudgetExceeded { .. })));
    assert_eq!(schema.validate_bytes(&flags, &mut Budget::new(64)), Ok(()));
}

#[test]
fn a_schema_deeper_than_a_walk_follows_is_refused_where_it_is_walked() {
    // Catches a walk that follows a schema arriving as bytes as deep as it nests, past the depth every walk holds to.
    let mut nodes = vec![SchemaNode::Boolean];
    let deepest = DEPTH_LIMIT + 1;
    for index in 0..deepest {
        nodes.push(SchemaNode::Option(index));
    }
    let Ok(schema) = from_bytes::<SchemaNodes>(&bytes_of(&nodes), &mut Budget::new(1 << 20)) else {
        panic!("the deep schema reads");
    };
    let mut present = vec![1; deepest as usize];
    present.push(1);
    assert!(matches!(
        schema.validate_bytes(&present, &mut Budget::new(1 << 20)),
        Err(DecodeError::InvalidSchema { fault: SchemaFault::TooDeep, .. })
    ));
    assert_eq!(schema.validate_bytes(&[0], &mut Budget::new(16)), Ok(()));
}

#[test]
fn a_malformed_schema_never_reaches_the_walk() {
    // Catches a node list the walk would follow forward or round in a cycle: refused as a schema is read, before any
    // bytes are checked against it.
    let forward = vec![SchemaNode::Option(1), SchemaNode::Boolean];
    assert_eq!(
        from_bytes::<SchemaNodes>(&bytes_of(&forward), &mut Budget::new(1024)),
        Err(DecodeError::InvalidSchema { node: 0, fault: SchemaFault::ForwardReference })
    );
    let bad_key = vec![SchemaNode::Boolean, SchemaNode::Set(0)];
    assert_eq!(
        from_bytes::<SchemaNodes>(&bytes_of(&bad_key), &mut Budget::new(1024)),
        Err(DecodeError::InvalidSchema { node: 1, fault: SchemaFault::KeyShape })
    );
}

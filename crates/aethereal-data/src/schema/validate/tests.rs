//! Tests for checking bytes against a schema.

#[cfg(feature = "json")]
use crate::json::rows::rows;
use crate::kind::samples::{LinkTo, Named, NoteOn, Path, Unkeyed};
use crate::schema::DEPTH_LIMIT;
use crate::{
    Budget, DecodeError, Integer, Key, Kind, KindKey, Plain, Schema, SchemaFault, SchemaNode, SchemaNodes, Shape,
    from_bytes, to_bytes,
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

/// A key that is a struct of one link.
#[derive(Plain, Key)]
struct Wrapped(LinkTo<NoteOn>);

/// An enum whose variants hold links among other fields, named and not.
#[derive(Plain)]
enum Choosing {
    Nothing,
    Holding(u8, LinkTo<Path>),
    Named { to: LinkTo<NoteOn> },
}

/// Links in every place a value can hold one, among values that hold none.
#[derive(Plain)]
struct Linking {
    count: u32,
    one: LinkTo<NoteOn>,
    fixed: [LinkTo<Path>; 2],
    many: Vec<LinkTo<NoteOn>>,
    maybe: Option<LinkTo<Path>>,
    absent: Option<LinkTo<Path>>,
    set: BTreeSet<LinkTo<NoteOn>>,
    map: BTreeMap<LinkTo<NoteOn>, LinkTo<Path>>,
    keyed: BTreeMap<Wrapped, u8>,
    choices: Vec<Choosing>,
    erased: Unkeyed<Named>,
    nested: Unkeyed<LinkTo<Path>>,
    pair: (u8, LinkTo<Path>),
}

/// A link to `K` written as four bytes, each `byte`.
const fn to<K>(byte: u8) -> LinkTo<K> {
    LinkTo::new([byte; 4])
}

/// A value holding a link in every place, each written as other bytes.
fn linking() -> Linking {
    Linking {
        count: 7,
        one: to(1),
        fixed: [to(2), to(3)],
        many: vec![to(4), to(5)],
        maybe: Some(to(6)),
        absent: None,
        set: BTreeSet::from([to(8), to(7)]),
        map: BTreeMap::from([(to(10), to(11)), (to(9), to(12))]),
        keyed: BTreeMap::from([(Wrapped(to(14)), 1), (Wrapped(to(13)), 2)]),
        choices: vec![Choosing::Holding(0, to(15)), Choosing::Nothing, Choosing::Named { to: to(16) }],
        erased: Unkeyed(Named { kind: Path::KEY, bytes: [17; 4] }),
        nested: Unkeyed(to(18)),
        pair: (0, to(19)),
    }
}

/// One link as a walk hands it over: the kind it names and its bytes.
type Visited = (Option<KindKey>, Vec<u8>);

/// The link to `K` written as four bytes, each `byte`, as a walk hands it over.
fn link<K: Kind>(byte: u8) -> Visited {
    (Some(K::KEY), vec![byte; 4])
}

/// What checking `bytes` against `T`'s schema hands over, in order, or its refusal.
fn links_of<T: Schema>(bytes: &[u8]) -> Result<Vec<Visited>, DecodeError> {
    let mut seen = Vec::new();
    SchemaNodes::of(&T::SHAPE).validate_links(bytes, &mut Budget::new(1 << 20), |kind, link| {
        seen.push((kind, link.to_vec()));
        Ok::<(), DecodeError>(())
    })?;

    Ok(seen)
}

#[test]
fn every_link_is_handed_over_in_the_order_its_bytes_lie() {
    // Catches a link passed over in a run stepped over at once by its width (an array, a struct, or a tuple of links,
    // a sequence of them), a set's element or a map's key read without its link, a value read before its key, an
    // option or a variant whose links are dropped, and a link that names its kind handed over with another's bytes.
    let erased = bytes_of(&Named { kind: Path::KEY, bytes: [17; 4] });
    let expected = vec![
        link::<NoteOn>(1),
        link::<Path>(2),
        link::<Path>(3),
        link::<NoteOn>(4),
        link::<NoteOn>(5),
        link::<Path>(6),
        link::<NoteOn>(7),
        link::<NoteOn>(8),
        link::<NoteOn>(9),
        link::<Path>(12),
        link::<NoteOn>(10),
        link::<Path>(11),
        link::<NoteOn>(13),
        link::<NoteOn>(14),
        link::<Path>(15),
        link::<NoteOn>(16),
        (None, erased),
        link::<Path>(18),
        (None, vec![18; 4]),
        link::<Path>(19),
    ];
    assert_eq!(links_of::<Linking>(&bytes_of(&linking())), Ok(expected));
}

#[test]
fn links_alone_in_a_run_are_each_handed_over() {
    // Catches the fixed-width step: a value of links alone is the run most likely to be stepped over at once.
    assert_eq!(
        links_of::<[LinkTo<NoteOn>; 3]>(&bytes_of(&[to::<NoteOn>(1), to(2), to(3)])),
        Ok(vec![link::<NoteOn>(1), link::<NoteOn>(2), link::<NoteOn>(3)])
    );
    assert_eq!(
        links_of::<Vec<LinkTo<Path>>>(&bytes_of(&vec![to::<Path>(1), to(2)])),
        Ok(vec![link::<Path>(1), link::<Path>(2)])
    );
}

#[test]
fn links_are_checked_as_validate_bytes_checks_them() {
    // Catches a walk that hands links over and accepts other bytes than the walk that steps over them, found by
    // changing each byte of a value holding links in every place. A refusal's reason may differ: a run of links read
    // one by one meets the end of its input where a run stepped over at once is refused its budget first.
    let bytes = bytes_of(&linking());
    for position in 0..bytes.len() {
        for replacement in [0x00, 0x01, 0x02, 0x80, 0xff] {
            let mut changed = bytes.clone();
            changed[position] = replacement;
            let checked = validated::<Linking>(&changed).is_ok();
            assert_eq!(links_of::<Linking>(&changed).is_ok(), checked, "byte {position} as {replacement}");
        }
    }
    let mut trailing = bytes;
    trailing.push(0);
    assert_eq!(links_of::<Linking>(&trailing), Err(DecodeError::TrailingBytes { count: 1 }));
}

#[test]
fn a_link_refused_by_the_visitor_stops_the_walk() {
    // Catches a walk that goes on past a link its visitor refused, or answers with a refusal of its own instead.
    #[derive(Debug, PartialEq)]
    enum Refusal {
        Decode(DecodeError),
        Link(u32),
    }
    impl From<DecodeError> for Refusal {
        fn from(error: DecodeError) -> Self {
            Self::Decode(error)
        }
    }

    let bytes = bytes_of(&linking());
    let schema = SchemaNodes::of(&Linking::SHAPE);
    let mut seen = 0;
    let refused = schema.validate_links(&bytes, &mut Budget::new(1 << 20), |_, _| {
        seen += 1;
        if seen == 3 {
            Err(Refusal::Link(seen))
        } else {
            Ok(())
        }
    });
    assert_eq!(refused, Err(Refusal::Link(3)));
    assert_eq!(seen, 3);
    let short = schema.validate_links(&bytes[..bytes.len() - 1], &mut Budget::new(1 << 20), |_, _| Ok(()));
    assert_eq!(short, Err(Refusal::Decode(DecodeError::UnexpectedEnd)));
}

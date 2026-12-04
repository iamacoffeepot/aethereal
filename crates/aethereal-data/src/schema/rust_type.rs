//! Concrete Rust type metadata recorded beside [`Shape`](crate::Shape) for tools and in-process compilers such as
//! Quine (ADR-0066).
//!
//! Wire schemas (ADR-0003) deliberately erase Rust-only distinctions that share one byte layout: eight Rust types share
//! `Shape::String`, `Vec` and `VecDeque` share `Shape::Sequence`, `BTreeMap` and `HashMap` share `Shape::Map`, and
//! typed references such as `ActorRef<T>` erase `T`. Recording [`RustType`] alongside [`Shape`](crate::Shape)—strictly
//! outside [`KindId`](crate::KindId) hashing and never written on the wire—lets a compiler resolve exact Rust types
//! directly from compiled definitions with zero hand-maintained mirrors.

use crate::{Kind, KindId, KindName, Shape};
use core::any;
use core::fmt;

/// A deferred [`core::any::type_name`] handle usable in `const` contexts (ADR-0066).
///
/// Equality compares the resolved type-name strings rather than function-pointer addresses, so comparisons are
/// deterministic across compilation units.
#[derive(Clone, Copy)]
pub struct TypeName(fn() -> &'static str);

impl TypeName {
    /// Captures the Rust type name of `T` as a `const` handle.
    #[must_use]
    pub const fn of<T: ?Sized>() -> Self {
        Self(any::type_name::<T>)
    }

    /// Resolves the captured Rust type name (as [`core::any::type_name`] returns it).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        (self.0)()
    }
}

impl PartialEq for TypeName {
    fn eq(&self, other: &Self) -> bool {
        self.as_str() == other.as_str()
    }
}

impl Eq for TypeName {}

impl fmt::Debug for TypeName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl fmt::Display for TypeName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Concrete Rust type of a [`Schema`](crate::Schema) value, recorded alongside [`Shape`](crate::Shape) (ADR-0066).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RustType {
    /// The wire [`Shape`](crate::Shape) already uniquely identifies the Rust type (`bool`, integers, floats, `()`).
    Shape,
    /// `char` (wire `Integer::U32`).
    Char,
    /// `alloc::string::String`.
    String,
    /// [`Str`](crate::Str).
    Str,
    /// [`FilePath`](crate::FilePath).
    FilePath,
    /// [`ActorPath`](crate::ActorPath).
    ActorPath,
    /// [`KindName`](crate::KindName).
    KindName,
    /// [`KeyName`](crate::KeyName).
    KeyName,
    /// [`BoundedStr`](crate::BoundedStr) with its compile-time byte cap.
    BoundedStr {
        /// Maximum UTF-8 byte length.
        max_bytes: usize,
    },
    /// [`FixedStr`](crate::FixedStr) with its compile-time byte cap.
    FixedStr {
        /// Maximum UTF-8 byte length.
        max_bytes: usize,
    },
    /// `Json` (enabled with `aethereal-data`'s `json` feature).
    Json,
    /// `core::time::Duration`.
    Duration,
    /// `alloc::vec::Vec<T>`.
    Vec(&'static Self),
    /// `alloc::collections::VecDeque<T>`.
    VecDeque(&'static Self),
    /// `alloc::collections::BTreeSet<T>`.
    BTreeSet(&'static Self),
    /// `std::collections::HashSet<T>`.
    HashSet(&'static Self),
    /// `alloc::collections::BTreeMap<K, V>`.
    BTreeMap {
        /// Key Rust type.
        key: &'static Self,
        /// Value Rust type.
        value: &'static Self,
    },
    /// `std::collections::HashMap<K, V>`.
    HashMap {
        /// Key Rust type.
        key: &'static Self,
        /// Value Rust type.
        value: &'static Self,
    },
    /// `core::option::Option<T>`.
    Option(&'static Self),
    /// `core::result::Result<T, E>`.
    Result {
        /// `Ok` variant Rust type.
        ok: &'static Self,
        /// `Err` variant Rust type.
        err: &'static Self,
    },
    /// `alloc::boxed::Box<T>`.
    Box(&'static Self),
    /// Fixed-length Rust array `[T; length]`.
    Array {
        /// Element Rust type.
        element: &'static Self,
        /// Compile-time element count.
        length: usize,
    },
    /// Rust tuple `(T0, T1, ...)`.
    Tuple(&'static [&'static Self]),
    /// Named struct with exact Rust type metadata per field.
    Struct {
        /// Full Rust type name of the struct.
        type_name: TypeName,
        /// Declared fields in wire order.
        fields: &'static [FieldType],
    },
    /// Named enum with exact Rust type metadata per variant.
    Enum {
        /// Full Rust type name of the enum.
        type_name: TypeName,
        /// Declared variants with their wire selectors.
        variants: &'static [VariantType],
    },
    /// Framework or opaque Rust type (such as `ActorRef<T>`, `ProtocolRef<P>`, `ErasedActorRef`, `Bytes`, `Utf8`,
    /// `Handle<R>`, `Given<R>`, `Held<A>`, `JobId`, or `Subscribers<P>`), carrying its full Rust type name and
    /// optional primary generic target type name.
    Named {
        /// Full Rust type name of the wrapper or opaque type.
        type_name: TypeName,
        /// Primary generic target type name when parameterized (e.g., `T` in `ActorRef<T>`, `P` in `ProtocolRef<P>`,
        /// `R` in `Handle<R>` / `Given<R>`, `A` in `Held<A>`).
        target: Option<TypeName>,
    },
}

/// One field's concrete Rust type inside [`RustType::Struct`] or [`VariantFields::Named`] (ADR-0066).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldType {
    /// Field name (or positional index `"0"`, `"1"`, ... for tuple structs).
    pub name: &'static str,
    /// Field's concrete Rust type metadata.
    pub rust_type: &'static RustType,
}

/// One enum variant's concrete Rust type metadata inside [`RustType::Enum`] (ADR-0066).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VariantType {
    /// Variant name.
    pub name: &'static str,
    /// Declared wire selector (ADR-0002).
    pub selector: u32,
    /// Variant payload fields.
    pub fields: VariantFields,
}

/// Payload fields of one [`VariantType`] (ADR-0066).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VariantFields {
    /// Named struct-variant fields, in declared order.
    Named(&'static [FieldType]),
    /// Positional tuple-variant fields (empty slice for unit variants).
    Unnamed(&'static [&'static RustType]),
}

/// Compile-time description of one [`Kind`]: its wire identity, wire [`Shape`], concrete [`RustType`] tree, and full
/// Rust [`TypeName`] (ADR-0066).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KindDescription {
    /// Wire kind name (`K::NAME`).
    pub name: KindName,
    /// Wire kind id (`KindId::of::<K>()`).
    pub id: KindId,
    /// Wire schema (`&K::SHAPE`).
    pub shape: &'static Shape,
    /// Concrete Rust type tree (`&K::RUST_TYPE`), never hashed into `id`.
    pub rust_type: &'static RustType,
    /// Full Rust type name (`TypeName::of::<K>()`).
    pub type_name: TypeName,
}

impl KindDescription {
    /// Builds the description of the kind `K` at compile time.
    #[must_use]
    pub const fn of<K: Kind>() -> Self {
        Self {
            name: K::NAME,
            id: KindId::of::<K>(),
            shape: &K::SHAPE,
            rust_type: &K::RUST_TYPE,
            type_name: TypeName::of::<K>(),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ActorPath, BoundedStr, FilePath, FixedStr, KeyName, Kind, KindId, KindName, Plain, Schema, Str};
    use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
    use alloc::string::String;
    use alloc::vec::Vec;
    use core::num::NonZeroU32;
    use core::time::Duration;
    #[cfg(feature = "std")]
    use std::collections::{HashMap, HashSet};

    #[derive(Plain)]
    #[kind(name = "test.quine.all_strings")]
    struct AllStrings {
        a: Str,
        b: String,
        c: FilePath,
        d: ActorPath,
        e: KindName,
        f: KeyName,
        g: BoundedStr<64>,
        h: FixedStr<32>,
    }

    #[derive(Plain)]
    #[kind(name = "test.quine.all_collections")]
    struct AllCollections {
        vec: Vec<u32>,
        deque: VecDeque<u32>,
        btree: BTreeMap<u32, Str>,
        bset: BTreeSet<u32>,
        ch: char,
        nz: NonZeroU32,
        dur: Duration,
        arr: [u16; 4],
        pair: (u32, Str),
        opt: Option<FilePath>,
        res: Result<u32, Str>,
    }

    #[cfg(feature = "std")]
    #[derive(Plain)]
    #[kind(name = "test.quine.std_collections")]
    struct StdCollections {
        hash: HashMap<u32, Str>,
        hset: HashSet<u32>,
    }

    #[derive(Plain)]
    #[kind(name = "test.quine.data_enum")]
    enum SampleEnum {
        Unit,
        Tuple(FilePath, u32),
        Named { label: Str, items: Vec<u16> },
    }

    #[derive(Plain)]
    #[kind(name = "test.quine.wire_same")]
    struct WireA {
        text: Str,
    }

    #[derive(Plain)]
    #[kind(name = "test.quine.wire_same")]
    struct WireB {
        text: FilePath,
    }

    #[test]
    fn distinguishes_all_string_shaped_rust_types() {
        let RustType::Struct { type_name, fields } = AllStrings::RUST_TYPE else {
            panic!("expected RustType::Struct");
        };
        assert!(type_name.as_str().ends_with("AllStrings"));
        assert_eq!(fields.len(), 8);
        assert_eq!(*fields[0].rust_type, RustType::Str);
        assert_eq!(*fields[1].rust_type, RustType::String);
        assert_eq!(*fields[2].rust_type, RustType::FilePath);
        assert_eq!(*fields[3].rust_type, RustType::ActorPath);
        assert_eq!(*fields[4].rust_type, RustType::KindName);
        assert_eq!(*fields[5].rust_type, RustType::KeyName);
        assert_eq!(*fields[6].rust_type, RustType::BoundedStr { max_bytes: 64 });
        assert_eq!(*fields[7].rust_type, RustType::FixedStr { max_bytes: 32 });
    }

    #[test]
    fn distinguishes_collections_scalars_and_data_enums() {
        let RustType::Struct { fields, .. } = AllCollections::RUST_TYPE else {
            panic!("expected RustType::Struct");
        };
        assert_eq!(*fields[0].rust_type, RustType::Vec(&RustType::Shape));
        assert_eq!(*fields[1].rust_type, RustType::VecDeque(&RustType::Shape));
        assert_eq!(*fields[2].rust_type, RustType::BTreeMap { key: &RustType::Shape, value: &RustType::Str });
        assert_eq!(*fields[3].rust_type, RustType::BTreeSet(&RustType::Shape));
        assert_eq!(*fields[4].rust_type, RustType::Char);
        assert!(matches!(
            *fields[5].rust_type,
            RustType::Named { type_name, target: None } if type_name.as_str().contains("NonZero")
        ));
        assert_eq!(*fields[6].rust_type, RustType::Duration);
        assert_eq!(*fields[7].rust_type, RustType::Array { element: &RustType::Shape, length: 4 });
        assert_eq!(*fields[8].rust_type, RustType::Tuple(&[&RustType::Shape, &RustType::Str]));
        assert_eq!(*fields[9].rust_type, RustType::Option(&RustType::FilePath));
        assert_eq!(*fields[10].rust_type, RustType::Result { ok: &RustType::Shape, err: &RustType::Str });

        #[cfg(feature = "std")]
        {
            let RustType::Struct { fields: std_fields, .. } = StdCollections::RUST_TYPE else {
                panic!("expected StdCollections RustType::Struct");
            };
            assert_eq!(*std_fields[0].rust_type, RustType::HashMap { key: &RustType::Shape, value: &RustType::Str });
            assert_eq!(*std_fields[1].rust_type, RustType::HashSet(&RustType::Shape));
        }

        let RustType::Enum { type_name, variants } = SampleEnum::RUST_TYPE else {
            panic!("expected RustType::Enum");
        };
        assert!(type_name.as_str().ends_with("SampleEnum"));
        assert_eq!(variants.len(), 3);
        assert_eq!(variants[0].fields, VariantFields::Unnamed(&[]));
        assert_eq!(variants[1].fields, VariantFields::Unnamed(&[&RustType::FilePath, &RustType::Shape]));
        let VariantFields::Named(named) = variants[2].fields else {
            panic!("expected named variant fields");
        };
        assert_eq!(named[0].name, "label");
        assert_eq!(*named[0].rust_type, RustType::Str);
        assert_eq!(named[1].name, "items");
        assert_eq!(*named[1].rust_type, RustType::Vec(&RustType::Shape));
    }

    #[test]
    fn rust_type_metadata_never_changes_kind_id() {
        // WireA (Str) and WireB (FilePath) share identical wire shape and name, so KindId MUST match,
        // while RustType distinguishes them cleanly.
        assert_eq!(KindId::of::<WireA>(), KindId::of::<WireB>());
        assert_eq!(Str::SHAPE, FilePath::SHAPE);
        assert_ne!(WireA::RUST_TYPE, WireB::RUST_TYPE);

        let desc = KindDescription::of::<WireB>();
        assert_eq!(desc.name, WireB::NAME);
        assert_eq!(desc.id, KindId::of::<WireB>());
        assert_eq!(*desc.shape, WireB::SHAPE);
        assert_eq!(*desc.rust_type, WireB::RUST_TYPE);
        assert!(desc.type_name.as_str().ends_with("WireB"));
    }
}

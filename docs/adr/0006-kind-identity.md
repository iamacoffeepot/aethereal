# ADR-0006: Kind identity

- **Status:** Accepted
- **Date:** 2026-10-11

## Context

Mail is bytes, and ADR-0002's bytes do not say what they are. Whatever carries a piece of mail also carries a statement of what it is, small enough to ride on every piece and exact enough that a receiver never reads the bytes as something else. A **kind** is plain data (ADR-0004, `Plain`) given a name, and a **kind id** is that statement.

Three things could decide whether two kinds are the same kind: the name, the bytes the value is written as, and the names inside its schema (ADR-0003, `Shape`). ADR-0003 left open which of them count.

The engine also loads guests it did not build and does not trust. A guest states its kinds itself, so an id is a claim made by its sender, and the engine has to be able to check it.

## Decision

**A kind is a described type with a name.**

```rust
pub trait Kind: Schema {
    const NAME: KindName;
    /// What a reference names the kind by: its id, unless its name stands for it alone.
    const KEY: KindKey = KindKey::id(KindId::of::<Self>());
}

#[derive(Plain)]
#[kind(name = "aether.audio.note_on")]
struct NoteOn { pitch: u8, velocity: u8 }
```

The name is all an author writes. A kind is declared by `#[kind("…")]` or `#[kind(name = "…")]` on its `Plain` or `Bound` derive (and equivalently on `#[aethereal_data::kind("…", …)]`), keeping the explicit wire literal mandatory so `KindId`s never drift, and the derive writes the implementation beside the schema and the codec:

```rust
impl Kind for NoteOn {
    const NAME: KindName = KindName::new("aether.audio.note_on");
    const KEY: KindKey = KindKey::name(Self::NAME);
}
```

For a type with no parameters, the derive keys the kind by its name (below). It bounds neither the schema nor the kind on its fields' types: a field whose type is not `Schema` is refused at that field's shape, and a bound would leave a kind that reaches itself through a reference unprovable. A type with parameters keeps its bounds, and is keyed by its id.

The attribute holds the name and nothing else. A second `kind`, any other key, a name that is not a string literal, and a `kind` with no name are each a compile error, and so is a `kind` on a field or a variant. Whether the name conforms is decided by `KindName::new` and not by the derive, and for a type with no parameters the derive also computes the kind's id in a constant of its own, so a name that does not conform stops the build where the kind is defined, even where nothing uses the kind.

A type whose `Schema` is written by hand writes its `impl Kind` by hand too, as a type whose schema is written by hand writes its codec by hand. The longhand states the name and leaves `KEY` to its default. It stands where the derive does not, and is not a second way to declare a kind.

A kind does not state where it may go. The types of its fields decide that (ADR-0004): a kind of plain fields crosses every boundary, and a kind holding a value bound to its own actor is a kind that no send accepts. Mail is the door between actors, and requires of the kind it carries the codec for that boundary.

**A name is a `KindName`, and every `KindName` conforms.** A name is one or more segments separated by `.`. A segment is a lowercase ASCII letter followed by any number of lowercase ASCII letters, digits, and `_`.

```rust
pub struct KindName(..);                                // its text is private

impl KindName {
    pub const fn new(name: &'static str) -> Self { .. }
}
```

`new` is for constants: a name that does not conform stops the build of whatever uses the kind. A name that arrives at run time arrives as bytes. `KindName` is plain data with the shape of a string, and its decoder refuses text that does not conform with `DecodeError::InvalidKindName`, as ADR-0004's decoders do for the rules a type adds beyond its shape.

A `KindName` can be compared, printed, and sent. It does not hand out its text as a string, so code that holds one has nothing to split, match a prefix of, or build another name from. A name says which kind this is and carries no other meaning.

**A name stands for one kind, and is never given to another.** A kind keeps its name through every change to its layout, and a name once used is not used again for a different kind. A kind of a type with no parameters is **named**: its name stands for it alone, in every build. A generic type has one name for every type it is used at, `aether.http.stack.request` for each `Request<A, C>`, so its name stands for the generic type, and a kind of it is not named.

**A kind's id is computed from its name and its layout, and from nothing else.** The **layout** of a schema is the schema with every name inside it removed: field names, variant names, and the names of the structs and enums it is built from. Two schemas with the same layout are written as the same bytes.

So two kinds are the same kind when they have the same name and the same layout:

| Change | Same kind? |
|---|---|
| A field or a variant is renamed | yes |
| A struct or enum inside it is renamed | yes |
| A field is added, removed, reordered, or changes type | no |
| A variant's selector changes | no |
| The kind is renamed | no |

Two programs built from different versions of a kind therefore disagree on its id exactly when they could disagree on its bytes. The older one sees a kind it does not know, and never reads a `u32` as an `f32`.

**The id is 64 bits, and its value is private.**

```rust
#[derive(Debug, Clone, Copy, Hash, Plain, Key)]
pub struct KindId(u64);

impl KindId {
    pub const fn of<K: Kind>() -> Self { .. }
    pub fn from_description(name: &KindName, schema: &SchemaNodes) -> Self { .. }
}
```

`KindId::of::<K>()` is evaluated at compile time. `from_description` computes the same id from a name and a schema that arrived as bytes. Both go through one function that turns a name and a layout hash into an id, and nothing else computes one, so an id cannot be written by hand. A `KindId` is plain data, and one that was decoded is a claim like any other.

**The hash is FNV-1a, 64 bits,** over bytes this ADR states, so that a codec in any language computes the same id. Its offset basis is `0xcbf29ce484222325` and its prime is `0x100000001b3`.

A shape's **layout hash** is the hash of one tag byte followed by the shape's parts. A child shape appears as its own layout hash, eight bytes little-endian. A count, a length, and a selector are each an unsigned 32-bit integer, little-endian, as in ADR-0002.

| Shape | Tag | Then |
|---|---|---|
| Boolean | `0` | |
| Integer | `1` | one byte: `0` to `7` for U8, U16, U32, U64, I8, I16, I32, I64 |
| Float | `2` | one byte: `0` for F32, `1` for F64 |
| String | `3` | |
| Bytes | `4` | |
| Option | `5` | the value's layout hash |
| Sequence | `6` | the element's layout hash |
| Array | `7` | the element's layout hash, then the length |
| Map | `8` | the key's layout hash, then the value's |
| Struct | `9` | the field count, then each field's layout hash in declared order |
| Tuple | `10` | the element count, then each element's layout hash in order |
| Enum | `11` | the variant count, then for each variant in declared order: its selector, its field count, and each field's layout hash |

`Json` was added by ADR-0038 with the tag `12` and nothing after it, so it never hashes as String does.

A set (`Shape::Set`) has the tag `14`, then the layout hash of its element shape.

A reference (ADR-0016) has the tag `13`, then the kinds its protocol names, as a **set**: their count, then for each kind, ascending by its key, its key and the key of what it is answered with, or eight zero bytes for a kind that is told. A handler answers with one kind or none (ADR-0059), so a kind has one answer. A kind a named protocol lists twice is written once, with the answer of its first entry. A reference is always written as the same sixteen bytes, and a tuple of tells is the set with no answers, so neither is written.

A link to content (`Shape::Link`, ADR-0003, ADR-0063) has the tag `15`, then the layout hash of what it is written as, then the kind it links to: one byte `0` for a link that names no kind, or one byte `1` and the kind's key. Its kind is hashed so two kinds that differ only in what their links name are two kinds, and its marker so a link that names no kind never hashes as one that does.

**A reference or a link names each kind by its key.** A named kind's key is the hash of its name's UTF-8 bytes, and does not depend on its layout. Any other kind's key is its id. So a kind's id depends on another kind's layout only through the generic kinds its references name: `aether.window.pointed` holds, for a release, a reference to the actor it was over, which hears `aether.window.pointed`, and the reference names it by its name, so it is hashed as every kind is. A generic kind that reaches itself through references or links that name only generic kinds would need its own id to compute it, and does not build; a named kind that links to itself, as a commit links to its parents, builds.

Whether a struct's or a variant's fields are named or unnamed is a matter of names, and does not appear.

**A kind has one layout in every build of its crate.** Its layout is part of its id, and a guest built without a feature names the kind of the host built with it: a root it lists in its `depends`, a kind it sends. So no field or variant of a type that derives `Plain` or `Bound`, or declares a `#[kind]`, is behind a `#[cfg]` or a `#[cfg_attr]`, and no two types, each behind a feature, declare one name. An actor's state is such a type. What a feature keeps out of a build is a whole item that is no kind: a derive such as `Bootstrap`, a handler that calls what only a host has, or a resource an actor holds in a `Handle`, whose layout is its ticket whatever it holds. A build without the feature writes no stand-in for such a resource: the type is declared once, `#[aethereal_data::kind(erase(without = "host"))]` (with its `name = "…"` when it has one), and the attribute writes it twice, as written for a build with the feature and erased for one without, where each `Handle<T>` and `Given<T>` holds `aethereal_actor::Erased`, an empty enum, and each `Held<K>` and `ActorRef<T>` holds `()`, which leaves every layout as it was, as a handle is laid out as its ticket and a held request and a reference as their seats, whatever they name. It erases nothing else: a `ProtocolRef` or `Subscribers` names kinds every build has, and keeps them. The feature is named, and a bare `erase` does not build, as which build is the erased one is the reader's to see; a kind it finds nothing to erase in does not build either. The kind is computed in each build from its own copy, so a test of a pinned id run in both builds proves the two layouts one. The attribute is always written by its path: imported, its name would be ambiguous with the `#[kind]` helper of `Bound` and `Plain`, which rustc refuses (E0659). What the erased copy no longer names, such as an import of a host-only type, is a whole item, and is gated as one. `xtask`'s suite reads every declaration in the workspace and fails on a gated field or variant, and on a name declared twice.

**A kind id is the hash of the name's UTF-8 bytes followed by the layout hash of its schema,** eight bytes little-endian.

A layout hash is built from its children's hashes for one reason: it costs one step per node in both forms of a schema. A `Shape` is walked as the tree it is. A `SchemaNodes` shares equal shapes between parents, and is hashed node by node in the order it is stored, without unfolding the sharing, so a received schema cannot make the engine do work out of proportion to its size.

**An id is a claim, and whatever admits kinds checks it.** A registry of kinds holds the name and schema behind each id. It computes the id from the name and schema it was given, never taking the sender's word for it. A second description arriving under an id already held is accepted when it has the same name and the same layout, and is refused otherwise. For that test:

```rust
impl SchemaNodes {
    pub fn same_layout(&self, other: &Self) -> bool { .. }
}
```

It compares the two schemas shape by shape, ignoring names, and does not compare hashes. It gives each node of both schemas a number for its layout, the same number for the same layout, and asks whether the two roots got the same one, so its work is in proportion to the two schemas' sizes however their nodes are shared. FNV-1a is not hard to collide on purpose. With this check a collision is a refused load, and is never mail delivered as the wrong kind.

**A reference's layout does not say which layout of a named kind it was proven for, and its decode does.** A reference names a named kind by its name, which keeps a kind that holds a reference to itself hashable, so a reference proven for one layout of the kind has the same layout as one proven for another. A protocol reference decoded in the engine is proven again against its target, read with the decoder's full kind ids, their layouts included, and fails its decode when the target does not keep them (ADR-0054). A description says whether its kind is named, and a reference in a received schema names each of its protocol's kinds by its key. When a publish may change the layout under a name is ADR-0054's.

## Consequences

- Renaming a field is free. Any change to the bytes makes a new kind, and so does renaming the kind.
- Mail of a kind's old layout is not readable as its new one, whether it is in flight or stored. What stores mail across versions decides what it does about that.
- An id says nothing about what sort of id it is. A reader learns that from the schema of the value that holds it, where a `KindId` is a struct of that name.
- **Changing how an id is computed changes every id.** While nothing stores ids, that costs a rebuild. Once a piece stores them, it forks whatever was stored. Reserving bits of the id for another purpose is such a change, and the last cheap moment for one is before the first piece that stores ids.
- A name does not determine an id by itself. A generic type that implements `Kind` has one name and an id for each layout it is used at, and two builds of one kind with different layouts share a name. Guests built with two layouts of a named kind can run in one engine, and their mail of it has two ids.
- Changing what a name may be written as changes which programs build, and never an id: an id is computed from the name's bytes, whatever the rule that admitted them.
- `KindName::new` called outside a constant with text that does not conform panics. Nothing needs to call it there: a kind's name is a constant, and a received name is decoded.
- A schema's layout may differ where the bytes agree: a struct and a tuple of the same fields are different layouts, and so are an enum's variants declared in another order with the same selectors. The id is never the same where the bytes could differ.
- A 64-bit id written as JSON is subject to whatever the JSON mapping decides for 64-bit integers.
- A kind may reach itself through the references it holds, and a message may introduce a peer that takes the same message. A generic kind may not reach itself through generic kinds alone.
- A kind holding a reference keeps its id when a named kind of its protocol changes its layout, and takes another when the kinds its protocol names change. Two builds that each hold one layout of a named kind agree on the kinds that refer to it, and disagree on its own mail, whose id names its layout. A reference between them fails its proof where the other decodes it (ADR-0054), so neither takes it for its own, and a send of the other's mail goes unhandled, never read as something else.
- A kind's id is computed from its own schema and the keys its references name, never from a graph of kinds.

## Alternatives considered

- **The name alone.** An id that survives every change to the kind, so two versions of a kind share an id and disagree about its bytes. The disagreement is found by a decoder, when it is found at all.
- **The name and the full schema, names included.** Renaming a field would cut two peers apart though their bytes agree.
- **A bare string for the name.** One type fewer. Nothing would then check a name, and a string invites uses a name does not have: parsing it for a namespace, matching on a prefix, building one at run time.
- **An id written into the trait as a constant.** `K::ID` reads well, and an implementation written by hand could then state an id that is not its kind's.
- **An attribute macro that writes a kind's derives from flags.** The earlier engine's did: `copy`, `eq`, `bound`, and others each turned into derives the kind carried. The codec derive already is the stack a kind needs, and the standard derives are each type's own needs, which flags on the kind would only restate. That vocabulary was also never total, so the longhand lived on beside it and there were two ways to declare a kind.
- **A cryptographic hash, or a wider id.** Collisions could not be made on purpose. The id rides on every piece of mail, such a hash is not computable in a constant, and the registry's check gives the same safety for 64 bits.
- **Bits of the id reserved to say what sort of id it is.** The earlier engine did this so that an id met with no type beside it could still be recognised. Here every id has a type and a schema beside it.
- **A prefix on the hashed bytes for each sort of id.** It keeps the id spaces of different types apart, and the types already do.
- **Small numbers handed out by each engine as kinds are met.** Dense, fast to index, and unknown until two engines have spoken, so no id could be a constant and every connection would begin by agreeing on them.
- **Hashing the encoded bytes of a flat, nameless schema.** One definition for both forms, and building the shared flat form in a constant needs allocation a constant does not have.
- **No kind may reach itself through references,** and the one that does holds an `ErasedActorRef` its receiver casts. The hash stays a tree. A message that introduces a peer taking the same message, a relay, gossip, a ring, could then never hold a typed reference, and each such design would be bent around the rule.
- **A reference naming every kind by its id, and a kind that reaches itself hashed with its cycle.** A kind holding a reference changes its id whenever a kind its references reach changes its layout, so two builds disagree on it exactly when its proof could differ. A kind in a loop needs its own id to compute it, so each strongly connected component of kinds is hashed as a unit, in a constant: a static node for each kind reached through a raw pointer, an order of members in which a tie stops the build, caps on the graph, and a description that carries its whole cycle. The proof of a reference where it is decoded (ADR-0054) already keeps it sound across a changed kind, and a reference that keys a named kind by its name needs none of it.
- **A generic kind named with its parameters, so that every kind is named.** A generic type's parameters need not be kinds: `Request<A, C>`'s `A` is whatever the layers attached. A name built from them would be built from their layouts, which is what its id already is.

# ADR-0063: The journal

- **Status:** Proposed
- **Date:** 2026-12-03

## Context

The hub needs a single durable ledger of typed events and content-addressed artifacts that survives restarts and rebuilds, supports pure replayable folds, gives mutable named pointers full history and rollback, and keeps historical records readable as Rust types evolve.

Neither storage capability on `main` fills that role:

- **`Files`** (ADR-0032, ADR-0039: `Files`, `Mount::save()`, `ReadFile`, `WriteFile`, `Writes::Append`) reads and writes individual files by checked path, with no cross-file atomic transactions, no referential integrity between records and blobs, and no indexed queries.
- **`Store`** (ADR-0039, ADR-0040: `Store`, `Stockroom`, `CheckIn`, `Launch`, `Place`) is an LRU-pruned binary launcher that reads host filesystem paths, evicts unpinned entries to a byte budget, and by design never returns an entry's bytes.

What is already decided and leaned on here:

- **Plain data and boundaries** (ADR-0002, ADR-0004: `Plain`, `Boundary`, `Encode`, `Decode`, `Writer`, `Reader`, `Bare`, `Key`). A type has one byte layout across every boundary; `Writer<'_, B>` passes `B::WriterOffers<'a>` down through every nested struct, enum, container, and `Box`.
- **Kind identity and schemas** (ADR-0003, ADR-0006, ADR-0054: `Kind`, `KindName`, `KindKey`, `KindId`, `KindId::plain_bytes`, `Schema`, `SchemaNodes`, `NamedSchema`, `NamedFields`, `FieldBytes`). For a named kind, `KindKey` hashes `KindName` alone (invariant across layout changes), while `KindId` is 8 bytes hashing `(KindName, shape_layout)` (changes when fields change). `NamedFields` projects fields by name from bytes given the `SchemaNodes` they were written with.
- **Content hashes** (ADR-0014, ADR-0039: `aethereal_data::Digest`). One 32-byte BLAKE3 hash type (`Digest::of`, `from_bytes`, `bytes`, `from_hex`, lowercase hex `Display`) shared across blobs, binaries, and durable artifacts.
- **Actor mail boundaries and strings** (ADR-0014, ADR-0042, ADR-0062: `Actors`, `Within`, `ActorsWriter`, `WithinWriter`, `Bytes`, `Utf8`, `FixedStr`). `Vec<u8>` and unbounded `String` do not cross `Actors` mail directly; bulk bytes travel as `Bytes`, bulk UTF-8 as `Utf8`, and short bounded names as `FixedStr<N>`.
- **Host services and jobs** (ADR-0018, ADR-0029, ADR-0034: `Job`, `Running::service`, `Bootstrapping`). Every capability crate compiles for `wasm32-unknown-unknown` as a host; blocking OS and disk I/O lives behind a host service trait implemented by the native chassis (`aethereal-chassis-headless`), as `Stockroom` does for `Store` and `Launcher` does for `Processes`.
- **Wall-clock time and push notifications** (ADR-0001, ADR-0013: `Subscribers`, host wall clock). Actors never call `Instant::now()` or `SystemTime::now()`, and the hub runs no tick loop: sockets and commits wake waiters directly.

## Decision

**A new capability crate, `aethereal-bloomery-journal`, provides one append-only, single-writer ledger of typed events, content-addressed artifacts, self-describing schemas, and mutable typed heads (`Head<K>`), backed by a native host service (`Vault`) storing a SQLite WAL database beside a disk `blobs/` directory. Every citation—including head moves—is collected automatically through a `Journaled` encoding boundary and verified atomically on append, with zero special-cased event shapes in the journal. One hub hosts one mono-project journal; subprojects and domains live as separate `Head` namespaces within it.**

### 1. Crate scope and domain neutrality

- **`aethereal-bloomery-journal` is one `#![no_std]` + `alloc` capability crate** (with `std` enabled for the actor root and host service trait as sibling capability crates do), building cleanly for `wasm32-unknown-unknown` as both host and guest.
- **It owns only ledger primitives:** `Ref<K>`, `ErasedRef`, `Journaled`/`Cite`, `Blob`, `Text`, `Symbol`, `Head<K>`, `Move<K>`, `HeadMoved`, `Seq`, `Cause`, `Entry`, `Batch`, pure `Heads` and `Causes` folds, the `Journal` singleton root actor, its jobs, and the `Vault` host service trait.
- **It knows nothing of higher layers:** directory trees, workspace runs, programs, reactors, and execution receipts live in their own crates and use `Journal` as a plain client.
- **No direct file or SQLite I/O lives in `aethereal-bloomery-journal`.** The native implementation lives in `aethereal-chassis-headless` behind `Vault` (ADR-0034), paralleling `Store` and `Stockroom` (ADR-0039). `Store` remains separate and untouched for now.

### 2. Artifact framing, `Ref<K>`, `ErasedRef`, and the `Journaled` boundary

Every durable artifact is stored in `<root>/blobs/<2-hex>/<64-hex>` as:

```text
[KindKey (8 bytes, little-endian)][KindId (8 bytes, little-endian)][Plain payload bytes]
```

Its address is `Digest::of(framed_bytes)`.

- **The frame is `aethereal-data`'s, one for every typed blob that is kept** (`frame_bytes`, `to_framed_bytes`, `peek_kind`, `unframe_bytes`, `unframe_kind`, `from_framed_bytes`, `framed_digest`, `verify_framed`, over `KIND_PREFIX_BYTES` and `KindHead`). An asset's slot is the same bytes (ICDR-0009). `framed_digest` is the digest that names an artifact, and `verify_framed` checks that digest before the frame, so a `VerifyError` tells bytes that were changed (`DigestMismatch`) from bytes that are not of the kind expected (`Frame`). The journal owns only `BYTES_PER_WRITTEN`, its factor for the budget a value is read back within.
- **Standalone self-describing blobs (`Envelope`, `aether.data.envelope`):** `frame` assumes either a shared build layout (wire/ephemeral blobs) or a sidecar `schemas` table (journaled artifacts and entries). Standalone files persisted on disk or on repository branches have neither and must survive layout evolution on their own. `aethereal-data` provides `Envelope { schema: Vec<u8>, inner: Vec<u8> }`, framed by the same `to_framed_bytes` format with no custom binary container: `schema` holds raw `Plain`-encoded `SchemaNodes` bytes (so appending future `SchemaNode` variants never changes `Envelope`'s `KindId`) and `inner` holds the standard 16-byte framed blob. `split_envelope` and `peek_envelope_kind` peel `Envelope` in place with zero heap allocation or payload copying; `to_envelope_bytes` and `wrap_in_envelope` (which validates `unframe_kind::<K>` first) build one; `from_envelope_bytes` takes an O(1) fast path straight to `from_bytes` without touching `schema` when the inner `KindId` matches `KindId::of::<K>()`, and decodes `SchemaNodes` + projects through `Migrate<Bare>` when `KindKey` matches under a prior `KindId`; and `envelope_to_json` (under `feature = "json"`) renders any envelope to `Json` from its embedded schema alone without the inner Rust type. Use `frame` for journal, wire, and ephemeral blobs; use `Envelope` for standalone persisted files on disk or branches that must survive layout evolution.
- **A reader tells three failures apart** (`FrameError`): `Truncated`, a blob shorter than its head; `WrongKind`, another `KindKey`, so another kind altogether; and `OutdatedLayout`, the same `KindKey` under another `KindId`, so the kind expected as another build laid it out, to be made again from its source or read by its fields' names under the schema it was written with (ADR-0054). A payload that does not decode is `Decode`. A kind that is not named is keyed by its id (ADR-0006), so another layout of one is `WrongKind`.
- **Fixed 16-byte prefix, `KindKey` then `KindId`:** ADR-0006's computation of both is committed as a stable invariant (pinned by tripwires). The key says which kind a blob holds whatever its layout, which the id alone cannot: an id that differs may be another kind or another layout. The id binds both `KindName` and exact layout cryptographically into `Digest`: two kinds whose `Plain` payloads happen to match (for example two single-field `u32` structs) produce distinct digests and files, there is zero variable-length prefix parsing or sentinel-byte ambiguity, and any reader—including a WASM guest with no SQLite access—verifies both digest and kind directly from the framed bytes.
- **Typed and erased references:**

```rust
/// Typed reference to a stored artifact of kind `K` (32 bytes on wire).
pub struct Ref<K> {
    digest: Digest,
    _kind: PhantomData<fn() -> K>,
}

/// Type-erased reference (48 bytes on wire): from `Ref::<K>::erase()`, `Batch::stage_erased`,
/// or `ErasedRef::from_parts(kind_key, kind_id, digest)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ErasedRef {
    kind_key: KindKey, // name-only hash (ADR-0006): stable across layout edits
    kind_id: KindId,   // name + layout hash (ADR-0006): exact layout check
    digest: Digest,
}
```

- **Both are links in their schemas (ADR-0003):** `impl<K: Kind> Schema for Ref<K>` is `Shape::Link { written: &Digest::SHAPE, kind: Some(K::KEY) }`, and `ErasedRef`'s schema is `Shape::Link { written, kind: None }` around its three-field struct. Neither changes a byte: a `Ref<K>` is still its 32-byte digest and an `ErasedRef` its 48 bytes. What changes is what a schema says. A kind that holds a `Ref<Blob>` and one that holds a `Ref<Text>` in its place are two layouts and two `KindId`s (ADR-0006), where both were once laid out as a bare digest; and a reference is told from other bytes by a writer that has the schema alone, which is what lets `Batch::stage_erased` check citations (Section 4). The link names its target by `K::KEY`, never by `K`'s shape, so a named kind that holds references to its own kind (a commit to its parents, a tree to its subtrees) is a finite schema with an id; a kind keyed by its id cannot, as ADR-0006 states. Every kind that holds a `Ref<K>` or an `ErasedRef`, `HeadMoved` among them, took a new `KindId` when they became links, so heads and artifacts recorded under the old ids are not read under the new.
- **`ErasedRef::from_parts` is public:** a reader without `K`'s Rust type that holds a digest apart from its kind (a `Ref<K>` field's digest read back by schema, paired with the kind a session slot declares, ADR-0069) names the artifact directly rather than forging the 48 bytes and decoding them. It grants nothing a decode of those bytes did not: no reference is trusted for what it claims, since `Batch::stage_erased` holds citations to the bytes that hold them, `Journal::append` refuses a citation of an artifact not kept or kept as another kind (`DanglingRef`, `KindMismatch`), and `ErasedRef::typed::<K>()` checks key and id before a reader takes it as a `Ref<K>`.
- **Why `ErasedRef` carries both `kind_key` and `kind_id`:** `Journal::append` checks `kind_id` for exact layout integrity, while pure folds (`Heads`, views) have no SQLite access and need `kind_key` to group heads and records by logical `KindName` across layout evolutions (Section 5).
- **The `Journaled` boundary collects every citation in one encode pass:**

```rust
pub struct Journaled;

impl Boundary for Journaled {
    type WriterOffers<'a> = Citations<'a>;
    type ReaderOffers<'a> = ();
}

pub trait Cite {
    fn cite(&mut self, reference: ErasedRef);
}

impl Cite for Citations<'_> { /* records reference */ }
impl Cite for () { fn cite(&mut self, _: ErasedRef) {} }                             // Bare -> still Plain
impl Cite for aethereal_actor::ActorsWriter<'_> { fn cite(&mut self, _: ErasedRef) {} }
impl Cite for aethereal_actor::WithinWriter<'_> { fn cite(&mut self, _: ErasedRef) {} }
```

  Both `Ref<K>` and `ErasedRef` implement `Encode<B> where for<'a> B::WriterOffers<'a>: Cite` and call `out.offers().cite(...)` during encoding. Because `#[derive(Plain)]` generates `Encode<B>` generic over `B: Boundary`, every `Ref<K>` and `ErasedRef` at any nesting depth (`Vec`, `Option`, `BTreeMap`, `Box`, structs, enums) reports itself automatically at `Journaled`—with **zero changes to `aethereal-data` or `aethereal-actor`**.
- **`Journaled` forbids `String` at compile time, as `Actors` does (ADR-0062 §5):** a byte vector is an element there, for a `Blob`'s bytes, but `String` states no `Encode`, `Decode`, or `Element` at `Journaled`, so an event or an artifact that holds a `String`, an `Option<String>`, or a `Vec<String>` fails to compile where it is staged or appended, held by `compile_fail` doctests on `Journaled`. A journaled value is immutable once written and is cloned into many folds, views, and reactors, so its text is a `Str`, a `BoundedStr<N>`, or a `FixedStr<N>`: `Str` encodes as `Shape::String`, identically to `String`, so no `KindId` and no stored byte changed when the journal's kinds moved to it.
- **Leaf artifact kinds (`Blob`, `Text`):** `Vec<u8>` and `Str` are `Plain` but not `Kind`, and `aethereal_actor::Bytes` / `Utf8` are ephemeral in-RAM engine handles (ADR-0014, ADR-0062). `aethereal-bloomery-journal` defines two thin `#[kind]` types—`Blob(Vec<u8>)` (`bloomery.journal.blob`) and `Text(Str)` (`bloomery.journal.text`)—so raw bytes and UTF-8 text can be cited as `Ref<Blob>` and `Ref<Text>`. Across `Journal` actor mail, raw payloads still travel zero-copy as `Bytes` and `Utf8`.

### 3. Symbols and mutable heads

```rust
/// Validated name for a mutable head: 1..=128 ASCII graphic bytes (`0x21..=0x7E`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Symbol(FixedStr<128>);

/// Typed identity of a mutable head slot (not stored, not registered).
pub struct Head<K> {
    symbol: Symbol,
    _kind: PhantomData<fn() -> K>,
}

/// Uncommitted intent to move `Head<K>` to an immutable `Ref<K>`.
pub struct Move<K> { /* private fields */ }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal.head_moved")]
pub struct HeadMoved {
    pub symbol: Symbol,
    pub to: ErasedRef,
}
```

- **`Symbol` wraps `FixedStr<128>` (ADR-0062):** `Copy`, stack-only, zero heap allocation, valid across `Actors` mail. A symbol is 1..=128 ASCII graphic bytes, `0x21..=0x7E` (`u8::is_ascii_graphic`): no space, no control character, and no non-ASCII text, so one name has exactly one spelling, with no Unicode normalization or look-alike characters to reason about. `Symbol::new(&'static str)` validates at compile time (`const fn`) by a plain byte loop, and `Symbol::parse` / `Decode` refuse empty, overlong (> 128 bytes), or non-graphic bytes without repair. Equality and ordering are exact case-sensitive bytes; punctuation (`/`, `.`, `-`) has no filesystem semantics.
- **Heads need no registration, deletion, or separate table:** a head comes into existence on its first `HeadMoved` entry. Different target kinds may share the same `Symbol` independently. Moving a head back to an earlier `Ref<K>` is a normal append; nothing is ever mutated or invalidated.
- **`Move<K>::into_event(self) -> HeadMoved`** is the sole typed construction path from `Head<K>::move_to(Ref<K>)`. Because `HeadMoved::to` is an `ErasedRef`, it emits a citation through `Cite` like any other event: **`Journal::append` recognizes zero special event shapes.**

### 4. Entry envelope, causality, and atomic append

```rust
/// Dense 1-based log position (`Seq(0)` is an empty log).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Key)]
pub struct Seq(u64);

/// What caused an entry (no nullable `Option<Seq>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain, Key)]
pub enum Cause {
    /// Entered from outside the ledger (operator, engine, or external trigger).
    Seed,
    /// Caused by an already-committed entry (`1 <= seq <= expect_head`).
    Entry(Seq),
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Entry {
    pub seq: Seq,
    pub kind_key: KindKey,
    pub kind_id: KindId,
    pub cause: Cause,
    pub recorded_at_millis: u64, // from host wall clock; pure folds never read it
    pub payload: Vec<u8>,
    pub citations: Vec<ErasedRef>,
}
```

- **Strict causal ordering:** every `Cause::Entry(s)` in a batch must reference an already-committed entry `1 <= s <= expect_head` (no intra-batch relative offsets).
- **ADR-0042 mail boundary:** `Entry` stays pure `no_std` `Plain` (carrying `payload: Vec<u8>`) so pure folds and WASM guests work on `&Entry` directly. Over `Actors` mail to and from `Journal`, `Append` batches and `ReadEntries` pages travel packed inside a single `aethereal_actor::Bytes` blob, while large staged artifacts travel as their own `Bytes` / `Utf8` handles.
- **No bare-digest bypass:** `Batch` builds every event and artifact through `Journaled` encoding so its `(KindKey, KindId, KindName, SchemaNodes, payload, citations)` are captured together from the Rust type, or, for an artifact whose Rust type the writer was not built with, checks what it is handed: `Batch::stage_erased(schema: KindSchema, payload: Vec<u8>, citations: Vec<ErasedRef>) -> Result<ErasedRef, StageErasedError>` refuses a `KindSchema` that is not `is_consistent()` (`InconsistentSchema`), one that differs from the schema the batch already keeps for its `KindId` (`ConflictingSchema`), and a payload that is not exactly one value of its schema by `SchemaNodes::validate_bytes` (ADR-0003, `Payload`), leaving the batch as it was. Either way the batch computes every digest itself, `framed_digest(kind_key, kind_id, &payload)`, so an artifact staged erased is named exactly as the same value staged from its Rust type is, and there is no way to add a digest, or bytes not of their kind's layout. It also holds an erased artifact's `citations` to its bytes: it walks `payload` by its schema with `SchemaNodes::validate_links` (ADR-0003), and for each link, in the order its bytes hold them, takes the next citation and refuses it unless it is that reference, a `Ref<K>`'s link (`kind: Some(key)`) by `citation.kind_key() == key` and the digest its 32 bytes hold, and an `ErasedRef`'s link (`kind: None`) by equality with the 48 bytes' key, id, and digest; a citation left over after the walk is refused too. A citation missing, extra, out of order, of another digest, kind, or layout is `StageErasedError::Citations { position }`, the first place they part, and the batch is left as it was. So an artifact staged erased cites exactly what the same value staged from its Rust type cites, as `Journaled` collects it in encode order. A `Ref<K>`'s link names only `K`'s key, so its citation's `kind_id` is not checked there; `Append` holds every citation as it holds any artifact's, each kept or staged in the batch and of the kind it is cited as (`DanglingRef`, `KindMismatch`). Events are only ever written from their Rust type: no erased event exists.

### 5. Self-describing schemas and layout evolution

- **First-seen schema capture:** every `Append` and `Stage` carries the `KindName` and `SchemaNodes` of each kind it writes; the `Vault` records `(kind_id, kind_key, kind_name, schema_bytes)` once per unseen `KindId` (`INSERT OR IGNORE INTO schemas`).
- **No schema cemetery:**
  - Any historical entry or artifact remains permanently decodable to JSON using its stored `SchemaNodes` (`aethereal_data::to_json`, ADR-0007), even after the original Rust struct has been reshaped or deleted from the repository.
  - When a kind's fields evolve while keeping the same `KindName`, its `KindKey` stays constant and its `KindId` changes. Readers and views match logical kinds by `KindKey`: exact `entry.kind_id == KindId::of::<K>()` takes the fast direct `Plain` decode, while an older `KindId` projects field-by-field through `NamedSchema` and `NamedFields` (ADR-0054) using `ReadSchema`.
- **Heads survive layout evolution:** `Heads` keys bindings by `(KindKey, Symbol)` and returns an explicit enum instead of `Option<Ref<K>>`:

```rust
pub enum HeadBinding<K> {
    /// No move has been recorded for `(K::KEY, symbol)` up to the fold's cursor.
    Unset,
    /// Current binding matches `KindId::of::<K>()` and decodes directly as `K`.
    Current(Ref<K>),
    /// Current binding has the same `KindKey` under an older `KindId`; decode via `ReadSchema` + `NamedFields`.
    PriorLayout(ErasedRef),
}
```

### 6. Pure folds (`Heads`, `Causes`)

- **`Heads`** maintains a private `cursor: Seq` (starting at `Seq(0)`) and `BTreeMap<(KindKey, Symbol), ErasedRef>`.
- **`Causes`** maintains a private `cursor: Seq` and `BTreeMap<Seq, Vec<(Seq, KindKey, KindId)>>` indexing every entry caused by a parent `Seq`.
- Both folds are `#![no_std]`, read `&Entry` alone (never `recorded_at_millis`, never the store, never a clock), and require exact contiguous progression `entry.seq == cursor + 1`. A gap, duplicate, backwards sequence, or malformed `HeadMoved` payload returns a structured `FoldError` with neither cursor nor state modified.

### 7. `Journal` root actor, `Vault` host service, and on-disk storage

```text
Journal          singleton root, asked at path::<Journal>(()); native hosts only
  └─ Vault       host service trait (ADR-0034), implemented in aethereal-chassis-headless
```

- **Lifecycle and concurrency:** Mirrors `Store` (ADR-0039): `Phase::Opening { asks }` holds incoming asks until the opening job loads the current head `Seq`, then enters `Phase::Open` (named `Phase`, as `Stage` is the request that stages an artifact). Writes (`Append`) serialize one at a time on a single write lane; reads (`ReadEntries`, `ReadArtifact`, `StatArtifact`, `ReadArtifactCitations`, `ReadSchema`) and `Stage` run concurrently against SQLite WAL and immutable blob files.
- **Actor protocol:** every kind crosses `Actors` mail as ADR-0042 and ADR-0062 require: bytes as `Bytes`, text as `Utf8`, and a `Batch`, a page of entries, or an artifact's citations packed as plain data into one `Bytes`.
  - `GetHead` → `HeadIs { head: Seq }` *(answered immediately from the root's cached head, zero I/O)*
  - `Stage { payload: StagePayload }` (where `StagePayload` is `Bytes(Bytes)` or `Utf8(Utf8)`) → `Staged::{Stored { reference: ErasedRef, fresh }, TooLarge, Failed}`. Raw bytes are kept as a `Blob` and text as a `Text`: **a staged artifact is always a leaf**, because a payload staged as raw bytes is never walked through `Journaled`, so one of a kind that holds references would be kept with citations no append verified. An artifact that cites travels inline in an `Append`'s batch. **`Vault` prepends the kind's `KindKey` and `KindId` (`frame_bytes`) and computes `Digest::of(framed)`**—callers never supply a pre-framed digest, so forged prefixes are impossible. The answer's `ErasedRef` is typed back with `ErasedRef::typed::<K>()`, which checks its key and id.
  - `Append { expect_head: Seq, batch: Bytes }` → `Appended::{Committed { first, head }, HeadMoved { actual }, DanglingRef { target }, KindMismatch { target, actual }, InvalidCause { seq }, TooLarge, Malformed, Failed}`. The batch is checked before the vault sees it: `TooLarge` past `most_batch_events` or an artifact past `most_artifact_bytes` (bounds first); `Malformed` when its bytes do not decode as a `Batch`, it holds no event, an artifact's digest is not the address of its own framed bytes, or a kind it writes has no `KindSchema` in it whose `KindId::from_description` and key match. On `Committed`, the root updates its cached head and tells every listener (`Subscribers`) `Advanced { head: Seq }`—no polling loop.
  - `ReadEntries { since: Seq, limit: u32 }` → `EntriesRead::{Read { entries: Bytes, head: Seq }, Failed}`, reading at most `min(limit, most_read_entries)` entries. The root keeps a bounded contiguous in-memory tail cache (up to 4,096 recent entries / 8 MiB) populated on commit so live followers (`ReadEntries` within the cached tail or at `head`) answer inline on the actor turn without dispatching a `Page` job; cold historical reads fall back to `Vault::read_entries`.
  - `ReadArtifact { digest: Digest }` → `ArtifactRead::{Found { kind_key, kind_id, payload: Bytes }, Missing, Corrupt, Failed}`. **The journal's job re-verifies `Digest::of(file_bytes) == digest` and the leading 16-byte `KindKey` and `KindId` with `verify_framed` on every read**, whatever `Vault` serves it, returning `Corrupt` on tampering or bit-rot.
  - `StatArtifact { digest: Digest }` → `ArtifactStat::{Found { kind_key, kind_id, payload_bytes, recorded_at_millis }, Missing, Failed}`, and `StatArtifacts { digests: Vec<Digest> }` → `ArtifactsStat::{Read { items: Vec<ArtifactStat> }, Failed}`, one item for each digest in the order asked: what the journal recorded of an artifact as it kept it, for a reader that needs its size, its kind, or its time and not its bytes. `payload_bytes` counts the plain bytes a `ReadArtifact` answers, without the 16 bytes of its frame, and a record of fewer than those is `Failed`. `recorded_at_millis` is when the journal first kept the artifact: kept again, it says the same. **No byte of the artifact is read, so none is verified:** a stat finds an artifact whose bytes rotted, and only a read of it says `Corrupt`. `Blob::byte_len_from_payload_bytes` takes the count a `Blob`'s bytes are written after off `payload_bytes`, so the layout of a `Blob` is known in its own crate alone.
  - `ReadArtifactCitations { digest: Digest }` → `ArtifactCitationsRead::{Found { citations: Bytes }, Missing, Failed}`, `citations` a `Vec<ErasedRef>` packed as plain data: what the artifact cites, in the order its bytes hold the references, as the append that kept it held them (Section 4). A leaf, and every artifact `Stage` keeps, is `Found` with none; `Missing` is no artifact of that digest. A reader walks the graph of artifacts with it, hop by hop, without reading an artifact's payload or holding its kind's Rust type or schema. It is an ask of its own rather than a field of `ArtifactRead`, so the typed read of an artifact, and every surface built on it, carries its payload alone. The citations cross as a blob, as a page of entries does, because an artifact's count of them is bounded only by `most_artifact_bytes`, not by what one mail may hold.
  - `ReadSchema { kind_id: KindId }` → `SchemaRead::{Found(KindSchema), Missing, Failed}` (`KindName` and `SchemaNodes` cross mail as they are).
  - `Listen` (told, guarded `Speaks<(Advanced,)>`) adds the sender to the listeners, watched so it leaves when it ends.
- **An appender's `Lane<C = ()>`:** an actor that appends keeps the crate's `Lane` in its state, generic over `C`, what each append is for, which the actor goes on with once it lands (`()` when nothing waits on it). It is pure, with no I/O and no `Turn`: the actor puts each batch as `Bytes` and `push`es it with its `C`; `next_append` hands out the next `Append`, at the highest head the journal has said, only when none is out; and `landed` takes the `Appended` and answers `Landed::{Committed { commit, first }, Retried, Refused { commit, appended }, Unasked}`. A `HeadMoved` raises the lane's head and puts the same batch back at the front, so another actor's append beside it delays an append and never reorders or drops it. The lane's head, raised by `advanced` from `HeadIs`, `Advanced`, and each page read, is the one head its actor keeps: what it follows the log up to and what it appends at. The batch is put once, when it is queued, so a retry sends the blob already put, and a batch the engine has no room for is met by the actor as it queues it, never left out with nothing sent. Every driver that appends (the program driver, the reactors, the ACP peer driver, and the build driver) keeps one, so the order and retry of appends are written once.
- **A reader's `Follower`:** an actor that folds the log keeps the crate's `Follower` in its state, which owns where it is in the log, the read it has out, the page it holds, the schemas it has read, and where the log's history ends. It is pure, as `Lane` is. The actor tells the journal `Listen` and asks it `GetHead` as it begins, and that head is where history ends: `Followed::is_live` is whether an entry came after it, and `is_caught_up` whether all of it is folded. From then on `next_read` hands out the one `NextRead::{Head, Entries, Schema}` to send, `head_is`, `entries_read`, and `schema_read` take what the journal answered, and `fold` hands over each entry held with the schemas read so far.
  - **Order:** every entry is folded once, in the log's order. When a fold answers `DispatchOutcome::NeedsSchema`, which `Entry::dispatch` does only for an entry of a kind it handles written under another `KindId` than the present type's, that entry and every one after it stay in the follower until the journal answers the schema, though the later ones could be read at once: a removal folded ahead of what it removes leaves a state the log never held. Each prior layout's schema is asked for once.
  - **What cannot be read:** an entry whose schema the journal keeps none of (`SchemaRead::Missing`), or whose payload does not read as its kind, never will be: `fold` goes past it and answers it as a `PassedOver`, which the actor logs. A read the journal could not do, or a page that is not the entries after the cursor, answers an `Unfollowed`, which the actor logs; the follower keeps its place and asks again only once the log moves on (`advanced`) or its actor asks it to (`check`), so a read that always fails is never asked in a loop.
  - **Bound:** one read is out at a time, and the next page is asked for only once the last is folded, so a follower holds at most one page, of 64 entries.
  - **Who keeps one:** the Git bridge, the queue bridge, and the swarm director, which fold events by `Entry::dispatch`. The program driver, the reactors, the ACP peer driver, and the build driver append too, so they read the log up to the one head their `Lane` keeps, and their folds read the present layout alone, so nothing they fold waits on a schema.
- **Settings (`JournalSettings`, ADR-0028):** `root` (directory path, the host's alone), `sync` (`JournalSync::{Normal, Full}`, defaulting to `Normal`), `most_artifact_bytes` (an artifact's plain bytes, staged or appended), `most_batch_events`, `most_read_entries`; the root is made from `JournalConfig`, the three bounds.
- **`Vault` (ADR-0034):** `open`, `stage`, `append`, `read_entries`, `read_artifact`, `read_artifacts`, `stat_artifact`, `stat_artifacts`, `read_artifact_citations`, and `read_schema`, each returning a `VaultFuture` (completed inline without heap allocation for in-memory vaults or immediate refusals, or a boxed `Send` future for off-thread I/O); `append` checks `expect_head`, then citations, then causes, in that order, and commits or refuses whole. `append` keeps each artifact's citations with it, in wire order, when it first keeps the artifact: an artifact already kept, by a staging or an earlier append, is named by the same bytes and so cites the same, and is kept as it was, with no citation kept twice. `read_artifact_citations(digest)` answers `Found::Missing` when no artifact of `digest` is kept and `Found::Found(Vec::new())` for one that cites nothing. `stat_artifact` and `stat_artifacts` answer a `StoredStat` of the framed size and the time recorded, and read no artifact's bytes. Every append is run by one `Commit` job at a time, and the reads and stagings by jobs beside it.
- **Native on-disk layout (`aethereal-chassis-headless`):**

```text
<root>/
  journal.lock           # exclusive advisory lock (refuses a second writer on the same root)
  journal.sqlite         # SQLite WAL, synchronous = NORMAL (default) or FULL (`JournalSync::Full`)
  blobs/<2-hex>/<64-hex> # [8-byte KindKey][8-byte KindId][Plain payload] for framed artifacts > 8 KiB
```

  SQLite tables:
  - `entries(seq INTEGER PRIMARY KEY, kind_key BLOB NOT NULL, kind_id BLOB NOT NULL, cause_seq INTEGER, recorded_at_millis INTEGER NOT NULL, payload BLOB NOT NULL)` with indexes on `(kind_key, seq)`, `(kind_id, seq)`, and `(cause_seq, seq)`.
  - `entry_citations(seq INTEGER NOT NULL, ordinal INTEGER NOT NULL, kind_key BLOB NOT NULL, kind_id BLOB NOT NULL, digest BLOB NOT NULL, PRIMARY KEY (seq, ordinal))`.
  - `artifacts(digest BLOB PRIMARY KEY, kind_key BLOB NOT NULL, kind_id BLOB NOT NULL, size_bytes INTEGER NOT NULL, recorded_at_millis INTEGER NOT NULL)`.
  - `artifact_citations(artifact_digest BLOB NOT NULL, ordinal INTEGER NOT NULL, kind_key BLOB NOT NULL, kind_id BLOB NOT NULL, digest BLOB NOT NULL, PRIMARY KEY (artifact_digest, ordinal))`: what each artifact cites, in wire order, as `entry_citations` holds an entry's; an artifact that cites nothing has no rows, and is told from one not kept by its row in `artifacts`.
  - `artifact_blobs(digest BLOB PRIMARY KEY, data BLOB NOT NULL)` storing framed bytes inline for artifacts `<= 8 KiB` so small artifacts commit inside the single SQLite transaction without per-artifact file creation, rename, or extra directory fsyncs.
  - `schemas(kind_id BLOB PRIMARY KEY, kind_key BLOB NOT NULL, kind_name TEXT NOT NULL, schema_bytes BLOB NOT NULL)`.

- **Write ordering, durability modes, and crash atomicity:**
  1. For any artifact whose framed size exceeds `8 KiB`, write its file into `<root>/blobs/` (temp sibling + atomic `rename`, with per-file `sync_all` and parent directory sync under `JournalSync::Full`; no-op if the digest file already exists). Small artifacts (`<= 8 KiB`) skip the filesystem entirely and are inserted into `artifact_blobs` inside step 2.
  2. Inside one `BEGIN IMMEDIATE` SQLite transaction: verify `head == expect_head` (else roll back and return `HeadMoved { actual }`); `INSERT OR IGNORE` unseen `schemas`, `artifacts`, and inline `artifact_blobs`, and insert the `artifact_citations` of each artifact whose `artifacts` row was new; verify every `Cite`d `ErasedRef` exists in `artifacts` with matching `kind_id` (`DanglingRef` / `KindMismatch`); verify every `Cause::Entry(s)` satisfies `1 <= s <= expect_head` (`InvalidCause`); insert `entries` and `entry_citations`; `COMMIT`.
  - Reads join `artifacts` with `LEFT JOIN artifact_blobs` and fall back to `<root>/blobs/` whenever `data IS NULL`, with `verify_framed` run identically on both tiers.
  - Stats read the `artifacts` row alone, neither `artifact_blobs` nor `blobs/`, a batch of them in one read transaction, so a stat costs the same whatever the artifact's size.
  - Under `JournalSync::Normal` (the default), WAL commits survive process crashes without per-commit `fdatasync` stalls; under `JournalSync::Full`, SQLite WAL commits and spilled blob files fsync before returning for power-loss durability.
  - Any rollback leaves SQLite untouched; an unreferenced immutable blob file left in `blobs/` is harmless and idempotent on retry.
- **Append-only by design:** the journal never deletes, rewrites, compacts, or prunes entries or blobs in this ADR. If retention GC is ever added later, live `Heads`, `entry_citations`, and `artifact_citations` already define the exact reachable set.

## Consequences

- **Positive:**
  - One uniform, domain-agnostic ledger for builds, workflows, tickets, and shared hub state, with zero bespoke per-feature persistence roots.
  - Zero changes to `aethereal-data` or `aethereal-actor` beyond the unified `Digest` type and the typed-blob frame.
  - Zero special-cased event decoding in `Journal::append`; `HeadMoved` and future receipt kinds validate through `Cite` identically.
  - Historical entries stay self-describing forever and heads survive struct field evolution without forcing `v1`/`v2` kind-name churn.
  - `aethereal-bloomery-journal` compiles for `wasm32-unknown-unknown` (host and guest) and tests cleanly in memory via an in-memory `Vault` fake.
- **Negative / Costs:**
  - `aethereal-chassis-headless` gains a native `rusqlite` dependency (behind `#[cfg(not(target_arch = "wasm32"))]`, beside `wasmtime` and `libc`).
  - `Journal` is a native-host-only root (like `Store` and `Processes`): the headless host and the desktop bootstrap it through one `bootstrap_journal` (ADR-0029), so a standalone desktop application such as Bloomery keeps a journal of its own; a browser app accesses the hub's journal over `aethereal-link`.
  - `aethereal-store` and `aethereal-bloomery-journal` coexist temporarily until engine launching and guest module placement migrate onto `Journal` (or `Store` is retired).
  - **Two-tier artifact storage tradeoff:** artifacts `<= 8 KiB` live inside `journal.sqlite` (`artifact_blobs`) rather than as standalone files under `blobs/`, so inspecting raw artifacts directly on disk must check both `artifact_blobs` and `blobs/`. This is accepted for the ~4× (`Full`) to ~20× (`Normal`) reduction in small-artifact append latency.
  - **Artifact citations are kept from when `artifact_citations` entered:** the table is made unless it is there, but nothing walks the artifacts a journal kept before it, so in such a journal one of those artifacts that cites reads as citing nothing. Appending such an artifact again does not mend it, as an artifact already kept is kept as it was. Backfilling would walk each by its recorded schema with `SchemaNodes::validate_links`; it is left out, and a journal written before the table whose earlier artifacts are walked is started afresh.
  - **A journal whose artifacts were framed with the `KindId` alone is started afresh.** Their addresses are digests of other bytes, so none of them verifies, and nothing converts them.
- **Follow-on work:**
  1. Implement `aethereal-bloomery-journal` vocabulary, `Journaled` boundary, pure folds (`Heads`, `Causes`), `Journal` root actor, `Vault` trait, and in-memory harness tests.
  2. Implement the native SQLite + disk `blobs/` `Vault` in `aethereal-chassis-headless`.
  3. Build higher layers on top of `Journal` in their own ADRs: airgapped `Workspace` execution over `Tree`s, `Driver`/`Programs`/`Reactors`, and `aethereal-link` view/head subscriptions.

## Alternatives considered

- **Layer `Journal` on `aethereal-files`:** SQLite requires advisory locks, WAL sidecar files, and atomic multi-table transactions that `Files`'s whole-file `ReadFile`/`WriteFile` seam cannot express; a framed append-file log on `Files` would give up indexed queries and proven WAL crash recovery.
- **Layer `Journal` on `aethereal-store`:** `Store` is an LRU-evicting binary launcher that accepts host paths and deliberately never returns bytes—the opposite of an immutable, readable, citation-verified artifact store.
- **Add a `Cites` derive trait to `aethereal-data`:** Unnecessary; `aethereal-data`'s `Boundary` + `WriterOffers` already walks every field at every nesting depth during `Encode`.
- **Recognize `HeadMoved` as a special case in `Journal::append` with a bare `Digest`:** Replaced by `ErasedRef`, which emits `Cite` directly and handles `HeadMoved` and future receipt kinds through one uniform path.
- **Prefix disk blobs with variable-length `KindName` instead of the fixed 16-byte `KindKey` and `KindId`:** Committing to ADR-0006's stability of both yields fixed 16-byte headers that bind the layout, with zero string framing, while the `schemas` table preserves full `(KindName, SchemaNodes)` self-description.
- **Prefix with the 8-byte `KindId` alone:** Eight bytes fewer to an artifact, and a reader with only the bytes could not tell another kind from an older layout of its own, so it could not say whether to rebuild the blob or refuse it.
- **Key `Heads` by `(KindId, Symbol)`:** Would silently orphan existing heads whenever a kind adds or reshapes a field; keying by `(KindKey, Symbol)` with `HeadBinding::{Unset, Current, PriorLayout}` keeps heads intact across layout evolution.
- **Support multiple independent journal units per engine from day one:** Adds per-unit blob silos, cross-unit routing, and per-unit storage plumbing on every caller; one mono-project journal with `Head` namespaces per subproject is strictly simpler and preserves one total order.

## Amendment: Native `Vault` & `Boot<H>` Relocation

`JournalDirectory`, `rusqlite`, and `NativeJournal` (`impl<H: Serves<Service<dyn Vault>>> Boot<H>`) now live in `aethereal-chassis-bloomery::host::journal` rather than `aethereal-chassis-headless` (using `aethereal-substrate::Boot` / `Program::root_by`, ADR-0029) so `aethereal-chassis-headless` and `aethereal-chassis-desktop` carry zero Bloomery or SQLite dependencies.

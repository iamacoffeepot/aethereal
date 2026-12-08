# ADR-0062: Pooled and shared strings

- **Status:** Accepted
- **Date:** 2026-12-03

## Context

ADR-0042 (`Bytes`, `Pool`, `Buffer`, `BufferGroup`, `Spares`) ended transient `Vec<u8>` churn between actors through two enforcing rules: `Vec<u8>` does not implement `Element<Actors>` (so putting a byte vector in mail fails to compile and names `Bytes`), and every actor recycles the buffers its blobs were built in through its own non-atomic `Spares` pool (`Turn::split`, `Pool::buffer`, `Blobs::sweep` of ADR-0014).

`String` was left crossing `Actors` (ADR-0042: `impl<B: Boundary> Element<B> for String`), and retained UI and render values still store and clone owned `String`s everywhere:

- A static literal in `view!` (`Text { "Hide chat" }`, ADR-0056) allocates a `String` when the tree is built (`aethereal-ui-macros` `markup::text`), allocates a second `String` inside `Text::runs` (`Run::new`, ADR-0052) to measure, and allocates a third `String` to draw.
- Formatted readouts in `view!` (`Text { "Gold: {self.gold}" }`) emit `std::format!`, allocating on the global heap every `Prepare`.
- Syntax-highlighted Markdown code blocks allocate one `String` per token (~300 allocations for a 50-line block), even though every token is a slice of one code block.
- Large UTF-8 payloads crossing actors (file reads, chat replies, SVG documents for `CreateMark` of ADR-0061, tool JSON) either bypass `Spares` as `String` or cross as raw `Bytes` and pay repeated O(n) `core::str::from_utf8` scans and error handling at every hop under `#![forbid(unsafe_code)]`.
- Constructors taking `&str` or `impl Into<String>` (`Text::new`, `Run::new`) allow silent double allocations (`let s = f(x); Text::new(&s);`) that compile cleanly and pass review unless caught by eye.

Prompting or style guidance alone cannot keep string allocations disciplined. The type boundaries themselves should make the optimal path the shortest code that compiles, and make wasteful or unvalidated string patterns fail to compile.

## Decision

Strings in Aethereal are split across the two lifetimes actors actually have: **turn-scoped pooled buffers and blobs** (where `&mut Turn` and `Pool` exist) and **retained immutable values** (where pure `view(&self) -> Tree` has no `&mut Turn`). `String` stays the mutable buffer type for editing (`TextInput`), parsers while accumulating text, and host/OS adapters.

### 1. Naming symmetry with ADR-0042

| Role | Bytes (ADR-0042) | Strings (this ADR) | Crate |
|---|---|---|---|
| Pooled turn scratch buffer | `Buffer<'a>` (`Pool::buffer`) | `Utf8Buffer<'a>` (`Pool::utf8`) | `aethereal-actor` |
| Pooled multi-buffer guard | `BufferGroup<'a, N>` (`Pool::buffers`) | `Utf8BufferGroup<'a, N>` (`Pool::utf8s`) | `aethereal-actor` |
| Immutable engine blob handle | `Bytes` (`Doing::put`, `Doing::read`) | `Utf8` (`Doing::put_utf8`, `Doing::read_utf8`) | `aethereal-actor` |
| Fixed-capacity inline value | `[u8; N]` | `FixedStr<const N: usize>` | `aethereal-data` |
| Retained sliceable immutable text | — | `Str` | `aethereal-data` |
| Bounded text past 32 bytes, checked where made and read | — | `BoundedStr<const N: usize>` | `aethereal-data` |
| Retained growable / chunked text (`Within` + `Bare` + `view!`) | — | `Rope` | `aethereal-data` |

### 2. Turn-pooled UTF-8 buffers and `Utf8` blobs (`aethereal-actor`)

- **`Utf8Buffer<'a>` reuses each actor's existing `Spares` pool** (ADR-0042: `Pool`, `most_kept_bytes`). Taking a buffer calls `String::from_utf8(spares.take(room))` on an already-emptied `Vec<u8>` — O(1), zero-cost, and `#![forbid(unsafe_code)]`. No second pool or budget setting is introduced.
- **`Utf8Buffer<'a>` supports in-place manipulation** (`push_str`, `push`, `clear`, `trim_in_place`, `make_ascii_lowercase`, `core::fmt::Write`, `Deref<Target = str>`). Dropped unput, its `String::into_bytes()` returns immediately to `Spares`; put via `Doing::put_utf8`, its buffer returns to the maker actor's `Spares` once the blob is freed at `Blobs::sweep`. Because `Utf8Buffer<'a>` borrows `Pool<'a>`, it cannot escape the turn into actor state.
- **`Utf8` is a UTF-8-proven blob handle sharing the same `Blobs` store as `Bytes`.** `Blobs` stores `enum Stored { Bytes(Vec<u8>), Text(String) }`. `Doing::put_utf8(buf: Utf8Buffer<'_>) -> Result<Utf8, Refused>` moves the buffer with zero copy, and takes nothing else, so `put_utf8("literal")` and `put_utf8(String::new())` fail to compile; a refused put leaves the text in the buffer, which goes back to `Spares` as it drops. A slot of a `Utf8BufferGroup` is put through `Utf8BufferGroup::take(index) -> Utf8Buffer<'_>`, which goes back the same way. A `String` made outside the pool (by the OS or a library) is put with the explicit `Doing::put_utf8_owned(String)`, which takes no `&str` and stays visible in review; `Doing::read_utf8(&self, text: &Utf8) -> &str` returns `&str` in O(1) time, infallibly, with zero UTF-8 re-validation and zero `unsafe`. `Utf8` is not hashed on creation (lazy BLAKE3 only when asked, identical to `Bytes` of ADR-0014). Downward conversion to raw bytes (`&[u8]`) is zero-copy.
- **Guest `Spares`:** Single-threaded WASM guests keep one local `Spares` in linear memory for all their actors (`Keeps::Claimed(&mut Spares)`, capped at the engine's default `most_kept_bytes`), so guest actors recycle `Buffer` and `Utf8Buffer` allocations across turns as native actors do. A blob a guest puts is copied out by its host, so the buffer it was built in goes straight back to the guest's `Spares` after the copy.
- **`Utf8` across the guest boundary:** a guest puts text through its own host import, `aethereal_put_utf8`, and the host checks it is UTF-8 once as it copies it out (a guest is untrusted) and stores `Stored::Text`; a guest's copy of a blob is checked once as it is copied in and cached as text when it is UTF-8, as no safe code takes bytes as text unchecked. A `Utf8` decoded from mail is a pin like `Bytes`, so a guest can forge one over a blob of bytes; `read_utf8` of such a blob reads its longest UTF-8 prefix rather than failing, keeping the read infallible.

### 3. Fixed-capacity inline strings (`FixedStr<const N: usize>` in `aethereal-data`)

- Stack-only `[u8; N]` + `len: u8`, `Copy`, `#![forbid(unsafe_code)]`, `Deref<Target = str>`, implementing `Plain` with `Shape::String` (wire-compatible with `String` under ADR-0002 / ADR-0004).
- Used for short bounded labels, identifiers, key names, language tags, and enum-like strings that cross `Actors` without needing a blob put. Refuses inputs longer than `N` bytes explicitly at construction rather than silently truncating.
- **Only for `N <= 32`.** A `FixedStr<N>` is `N + 1` bytes wherever it is held, whatever its text: every value is zero-filled whole when made, moved whole, and sized whole into every enum variant and `Result` that holds it. At `N <= 32` it is no larger than a `Str` (32 bytes) and is `Copy`, so it is the compact choice. Past 32 it costs bytes for nothing the text uses: before this rule `aethereal-tcp`'s `HostName` was a `FixedStr<255>`, so `tcp::Connect` was 268 bytes and `http::Peer` 260 bytes for a host name of 9, and the two crates carried a `clippy::large_enum_variant` allow (`Peer`) and a `clippy::result_large_err` allow (`router`) to hold them. A bound past 32 bytes is a `BoundedStr<N>` (§4).

### 4. Retained sliceable strings (`Str` in `aethereal-data`)

For pure `view(&self) -> Tree` (ADR-0056), `Run` (ADR-0052), `Text`, and parsed `Markdown` IR (which outlive a single turn and must be `'static` and `Clone` without holding `&mut Turn`):

```rust
/// Immutable, `'static`, O(1)-clone, zero-copy-sliceable UTF-8 string (32 bytes, `#![forbid(unsafe_code)]`).
#[derive(Clone)]
pub struct Str(Repr);

enum Repr {
    Static(&'static str),
    Inline(FixedStr<30>), // { len: u8, bytes: [u8; 30] }
    Shared(Arc<str>),
    Sliced { buf: Arc<str>, start: u32, end: u32 },
}
```

- **Layout:** `Str` is 32 bytes on 64-bit targets, and `Option<Str>` is also 32 bytes (the variant tag has spare values). `Inline` holds up to `Str::INLINE_MAX` = 30 bytes, the room beside the tag; `Shared` holds a whole buffer without offsets, so whole strings are not capped at 4 GiB by `Sliced`'s `u32` ends. A slice whose ends do not fit a `u32` is copied out rather than refused.

- **Wire compatibility:** `Str` implements `Plain` with `Shape::String`, encoding identically to `String` (mirroring `KeyPath`'s `Shared(Arc<[Segment]>)` in `aethereal-ui`).
- **Deliberately asymmetric constructors (no `From<String>`, no `From<&str>`):**
  - `Str::from_static(&'static str)` — `const fn`, 0 allocations.
  - `Str::from_args(core::fmt::Arguments<'_>)` — writes into the 30-byte `Inline` stack buffer first, spilling to `Arc<str>` only past 30 bytes (0 heap allocations for counters, timestamps, short readouts, and tags).
  - `Str::from_fixed<const N: usize>(FixedStr<N>)` — stack-only when `<= 30` bytes.
  - `Utf8Buffer::into_str(self) -> Str` (in `aethereal-actor`, which sits above `aethereal-data`, so `Str` cannot name a pool type) — copies `<= 30` bytes inline with 0 heap allocations; copies longer text once into a `Shared` `Arc<str>`. Either way the `Vec<u8>` goes straight back to `Spares` as the buffer drops, warm for the next turn: an `Arc<str>` keeps its counts in front of its text, so it can never adopt a `String`'s allocation, and `Arc::from(String)` would copy just the same and then free the buffer.
  - Explicit boundary escape hatches: `Str::from_owned(String)` and `Str::copy_str(&str)` (verbosely named so `String` crossings are visible in code review).
  - Literal sugar, `aethereal_data::text!` and `aethereal_data::fixed!` (also `aethereal_ui::text!` and the UI prelude): `text!("Equip")` is `Str::from_static("Equip")`, still a `const` expression, and `text!("{n}ms")` or `text!("{}ms", n)` is `Str::from_args(format_args!(…))`; `fixed!("content-type")` is `const { FixedStr::from_static("content-type") }`, its `N` inferred from its place and an overlong literal a build error. Both read their first token at compile time and refuse anything but a string literal, so neither is a way around the asymmetry above: a runtime `&str` or `String` still crosses only through `from_owned` / `copy_str` / `FixedStr::try_from_str`. Each is a proc macro called through a `macro_rules!` that hands it `$crate`, so a crate reaching it through `aethereal-ui` alone needs no `aethereal-data` dependency of its own.
- **Zero-allocation manipulation chains directly on `Str`:**
  - `trim()`, `slice(range)`, `split_once(pat)` return `Str` sub-slices pointing into the same `Static` / `Inline` / `Shared` / `Sliced` backing (0 allocations).
  - `to_ascii_lowercase()` returns `self` unchanged if already lowercase (0 allocations), writes to `Inline` if `<= 30` bytes (0 heap allocations), mutates in place if sole owner (`Arc::strong_count == 1`), and allocates a new `Arc<str>` only when mutating a shared string longer than 30 bytes.
- **Lowering to standard Rust APIs:** `Str` implements `Deref<Target = str>` and `AsRef<str>`, so passing `&s` to any Rust API expecting `&str` is zero-cost.
- **Bounded text past 32 bytes, `BoundedStr<const N: usize>(Str)`:** a `Str` no longer than `N` bytes, refused whole (`TooLong`) where it is made (`BoundedStr::new(Str)`, `BoundedStr::try_from_str(&str)`) and where it is decoded (the count is read and refused past `N` before a byte is taken, and text past `Str::INLINE_MAX` is charged to the budget before it is copied, as for `Str`). It is 32 bytes whatever `N` is, encodes as `Shape::String`, and has no `From<&str>` nor `From<String>`. A literal is `bounded!("content-type")` (`const { BoundedStr::from_static(…) }`, its `N` inferred from its place and an overlong literal a build error, as `fixed!` is). A crate names each bound it owns as an alias (`type HeaderName = BoundedStr<64>`, `type HostName = BoundedStr<255>`); a type with rules past its length wraps one (`SocketPath { path: BoundedStr<{ SocketPath::MOST_BYTES }> }`, which checks the path is absolute and holds no zero byte again where it is dialed).

### 4a. Retained growable and chunked text (`Rope` in `aethereal-data`)

`Str` is immutable and fixed-length, so streaming replies, logs, transcripts, large files, and diffs cannot append incoming `Str` chunks to a `Str` without O(L²) copying; falling back to `String` re-introduces O(L) copies whenever pure `view(&self) -> Tree` clones or hands text to `Text` (`Str::copy_str`).

`Rope` (24 bytes on 64-bit targets, `#![no_std]`, `#![forbid(unsafe_code)]`) fills this role:

- **Layout:** `Option<Arc<Vec<Chunk>>>` of frozen shared `Str` chunks (each storing cumulative `end_bytes` and `end_newlines`) plus a bounded coalescing `Option<Arc<String>>` tail (`< 2048` bytes).
- **Amortized O(1) append:** `Rope::push(Str)` retains large incoming chunks (`>= 512` bytes) with zero byte copies and coalesces tiny streamed tokens into the bounded tail before freezing at 2048 bytes, keeping chunk count strictly bounded.
- **O(1) clone into `view!`:** Cloning copies at most two `Arc` pointers (zero heap allocations, zero byte copies).
- **O(log N) line and byte slicing:** `line(i)`, `lines(range)`, `slice(range)`, `line_start(byte)`, `insert(at, Str)`, and `remove(range)` index chunk prefix sums via binary search and slice boundary chunks with zero-copy `Str::slice`, never flattening the whole rope.
- **UI integration (`aethereal-ui`):** `markdown::Document` is backed by `Rope` (adding `Document::push(Str)` and `Document::rope()`, flattening only the active last block for `pulldown_cmark`), and `widgets::RopeText` renders a `Rope` as one `Run` per chunk with zero flattening.
- **Boundaries (`Bare` + `Within` only):** `Rope` implements `Plain` with `Shape::String` (streaming chunks directly to `Writer` without flattening, wire-compatible with `Str` and `String`) and `Element<Within>` for actor state and hot-reload. It does **not** cross `Actors` mail or `Journaled` (held by `compile_fail` doctests beside `String`): large text crossing `Actors` goes into a pooled `Utf8Buffer` via `Utf8Buffer::push_rope` and crosses as a 16-byte `Utf8` blob pin.

Measured in `aethereal-ui`'s `rope_strings` example (x86-64 Linux, release, best of 5 runs; `size_of::<Rope>() == 24 B`):

| Workload | Before | After (`Rope`) | Delta |
|---|---|---|---|
| Stream 6.3 KB (127 `Str` chunks) + 60 view clones (vs `Str` rebuild per chunk) | 254 allocs / 815 KB / 36.4 µs | 34 allocs / 31.7 KB / 11.5 µs | −87% allocs, −96% bytes, 3.2× faster |
| Stream 6.3 KB (127 `Str` chunks) + 60 view clones (vs `String` + `Str::copy_str`) | 87 allocs / 454 KB / 13.8 µs | 34 allocs / 31.7 KB / 11.5 µs | −61% allocs, −93% bytes, 1.2× faster |
| Stream 6.3 KB Markdown (127 chunks) + 60 rendered/raw view frames | 40,748 allocs / 11.39 MB / 4,061.4 µs | 3,088 allocs / 2.89 MB / 322.7 µs | −92% allocs, −75% bytes, 12.6× faster |
| Slice 50-line window at line 5,000 of 10k-line (699 KB) file × 60 | 480 allocs / 737 KB / 5,040.3 µs | 120 allocs / 15.8 KB / 308.5 µs | −75% allocs, −98% bytes, 16.3× faster |
| 100 mid-buffer inserts in 20 KB draft + 60 view snapshots | 62 allocs / 1,267 KB / 28.7 µs | 177 allocs / 32.0 KB / 17.5 µs | −97% bytes, 1.6× faster |

### 5. Compile-time enforcement across boundaries

- **UI and render boundaries take `Str` directly** (`Text::new(Str)`, `Run::new(Str, Colour)`, `Body::Code { language: Str, code: Str }`), never `impl Into<String>` or `&str`. Double-allocating patterns such as `let s = x.to_lowercase(); Text::new(&s);` fail to compile; `Text::new(language.clone())` is both the shortest compiling expression and zero-allocation.
- **`view!` lowers literals and interpolations directly to `Str`:** `Text { "Hide chat" }` compiles to `Str::from_static("Hide chat")` (0 allocations); `Text { "Gold: {self.gold}" }` compiles to `Str::from_args(format_args!("Gold: {}", self.gold))` (0 heap allocations up to 30 bytes). A field's literal reads its braces the same way: `Tab { title: "Tab {index}" }` compiles to `<_ as Template>::template(format_args!(…))`, implemented by `Str` (`from_args`) and `String` (formatted to the heap) and by nothing else, so a `&'static str` field cannot be handed text made at runtime; a literal with no holes still goes through `Literal`, its doubled braces made single.
- **Syntax highlighting slices one shared buffer:** a code block's `Str` is sliced into `Run { text: code.slice(token.range), .. }` with zero per-token heap allocations.
- **Inter-actor mail boundary (`Actors`) and the journal (`Journaled`):** `String` states `Encode`, `Decode`, and `Element` at each boundary that may hold it, in the crate that owns that boundary, as a byte is an element at each (ADR-0042): at `Bare` in `aethereal-data` and at `Within` in `aethereal-actor`. It states none at `Actors`, so a kind that holds a `String`, an `Option<String>`, a `Vec<String>`, or a `BTreeMap<String, _>` is not mail and fails to compile where it is sent, and `Fault::new` and `Fault::read` take only a reason that crosses `Actors`, so a fault is no way around it. It states none at `Journaled` either (ADR-0063): an event or an artifact is immutable once written and is read back by many folds, views, and reactors, so its text is retained immutable text, as mail's is, and a kind that holds a `String` fails to compile where it is staged or appended. `compile_fail` doctests on each boundary hold both locks. `String` remains valid in actor state, settings, frames to another engine, and mutable editors. A type held as text with a codec of its own (`ActorPath`, `KindName`, `FilePath`, `Json`) reads its text at any boundary through `aethereal_data::read_text`, which borrows it from the input and charges the budget, rather than through `String`. Text in mail is one of three types, chosen by its bound and its size:

  | Text in mail | Type | Size held | Heap |
  |---|---|---|---|
  | A bounded token of at most 32 bytes: a label, a tag, a key name | `FixedStr<N>`, `N <= 32` | `N + 1` bytes, `Copy` | never |
  | Structured `Plain` text bounded past 32 bytes, or not bounded but short in practice: a header's name and value, a host's name, a socket's path, a route's pattern, a request's path, query, and credentials (ADR-0035 `Head`, which pure layers take and give back with no `&mut Turn`), ADR-0037 JSON tool inputs, retained UI text | `Str`, or `BoundedStr<N>` when the protocol bounds it | 32 bytes | none up to 30 bytes; one `Arc<str>` past that, shared by every clone and slice |
  | A large opaque payload: an SVG, a file, an HTTP body, a log, a transcript | `Utf8` (or `Bytes`) | 16 bytes (`BlobId` pin) | the blob, recycled through `Spares` |

  `Str` is the default for text in a `Plain` kind: it keeps a kind `Plain` (a `Utf8` needs a turn to read), it is 32 bytes whatever its text, and nearly every name, header, and value is 30 bytes or less, so it allocates nothing. Measured in `aethereal-chassis-headless`'s `http_strings` example, moving `aethereal-http`'s and `aethereal-tcp`'s names from `FixedStr<45..255>` to `BoundedStr<N>` and every `String` of an HTTP head to `Str`:

  | Measured (x86-64 Linux, glibc, release) | `FixedStr<45..255>` names, `String` head | `BoundedStr<N>` names, `Str` head |
  |---|---|---|
  | `size_of` `Header` / `HostName` / `SocketPath` | 96 / 256 / 108 B | 64 / 32 / 32 B |
  | `size_of` `http::Peer` / `tcp::Connect` / `tcp::ConnectUnix` | 260 / 268 / 116 B | 40 / 48 / 40 B |
  | Loopback round trip, client to stack (6 request headers, 4 response headers, JSON body): heap allocations a request | 216.9 | 158.9 (−27%) |
  | … bytes allocated a request | 27,603 / 37,269 / 64,322 (three modes, by buffer growth) | each mode 3,251 less |
  | … time a request | 88–95 µs | 89–99 µs (no change past noise) |
  | `ReplyHead` of 8 headers, decoded and encoded: allocations / bytes | 10 / 1,277 B | 3 / 816 B |
  | … time | 546–565 ns | 708–766 ns |
  | `Connect` and `ConnectUnix`, encoded and decoded: allocations / time | 0 / 77–91 ns | 0 / 55–57 ns |

  The allocations and bytes fall wherever text is decoded or made, and a value 32 bytes wide moves and clones in a fraction of the time (eight `Str`s clone and drop in 37 ns, eight `String`s in 144 ns). Decoding is not faster: copying short text inline costs about what glibc's thread-cached `malloc` and a copy cost (≈10 ns for 12 bytes either way), and a decoded `ReplyHead` is a third slower, its 64-byte headers and its one text past 30 bytes copied into an `Arc<str>` (≈15 ns against ≈12 ns for a `String`). What `Str` buys is no heap traffic for short text (no fragmentation, nothing for a slower allocator, such as a guest's, to serve) and compact, cheaply cloned mail, not a faster decode.

### 6. Rollout order

1. **Stage 1 (`aethereal-data`):** `FixedStr<N>` and `Str` (with `Str::INLINE_MAX`) with `Plain` codecs, zero-alloc chains, and unit tests.
2. **Stage 2 (`aethereal-actor`):** `Utf8Buffer<'a>`, `Utf8BufferGroup<'a, N>`, `Utf8`, `Blobs` `Stored::Text(String)`, `Pool::utf8`, `Doing::put_utf8` / `Doing::read_utf8`, `Utf8Buffer::into_str`, and guest local `Spares`.
3. **Stage 3 (`aethereal-render`, `aethereal-ui`, `aethereal-ui-macros`):** migrate `Run`, `Text`, `Markdown` (including zero-alloc syntax-highlight slicing), `CreateMark { svg: Utf8 }`, and `view!` macro lowering.
4. **Stage 4 (`aethereal-lattice`, `aethereal-overlay`, `aethereal-chassis-bloomery`):** update callers to `Str`.
5. **Stage 5 (actor mail boundary lock):** migrate remaining inter-actor `String` mail fields to `FixedStr<N>`, `Str` / `BoundedStr<N>`, or `Utf8` per subsystem, as §5's table says, then remove `String` from `Actors` codecs. `aethereal-http` and `aethereal-tcp` are migrated: none of their kinds holds a `String` or a `FixedStr` past 32 bytes.

All five stages are complete: every inter-actor kind is migrated, and `String` is locked off `Actors` mail as §5 states, held there by `compile_fail` doctests beside those of `Vec<u8>`. The Bloomery crates followed: their events and artifacts (`Text`, `Fault`, `ViewFault`, `ReactorFault`, the manifests' `doc`) and the faults their modules yield hold `Str`, and `String` is locked off `Journaled` as §5 states.

## Consequences

- **Static UI text and short dynamic labels stop touching the heap:** `Text { "Hide chat" }` drops from 3 heap allocations per layout/draw to 0; short readouts (`"2m ago"`, `"6.9 ms"`, `"rust"`) stay on the stack; syntax-highlighted blocks drop from hundreds of per-token `String`s to 1 shared buffer.
- **Inter-actor UTF-8 payloads recycle buffers through `Spares`:** large text payloads cross actors with zero copies, zero page-fault churn in steady state, and zero repeated UTF-8 scans.
- **Agents cannot silently slip back into `String` churn:** `Text::new(&s)` and `String` in `Actors` mail become compile errors rather than style-review nits.
- **Small `#![forbid(unsafe_code)]` cost on `Inline` reads:** `Inline::as_str()` validates at most 30 bytes via `core::str::from_utf8` (~5 ns, branch-predicted, no `unsafe`).
- **Two `Arc` string allocations still exist at the UI boundary:** retained UI text longer than 30 bytes that originates outside `Str` is allocated once into `Arc<str>` (and never re-allocated when cloned or sliced).
- **Stage 5 migration touches existing mail kinds** across `overlay`, `sessions`, `link`, `hub`, `tools`, `render`, `http`, and `ui`, so it is explicitly deferred until Stages 1–4 prove the ergonomics.

## Alternatives considered

- **Pass raw `Bytes` for text and validate with `core::str::from_utf8` on every read.** Reuses `Bytes` with zero new types, but forces O(n) UTF-8 scanning and `Utf8Error` handling in every downstream actor and hides text vs binary intent in schemas.
- **Use `Utf8` blobs inside `aethereal-ui`'s `Tree` directly.** `view(&self) -> Tree` is pure and holds no `&mut Turn` / `&mut Pool`, so `view!` cannot call `put_utf8` or `read_utf8`; retained widgets still need a `'static` value type (`Str`).
- **A per-frame bump arena for UI strings.** Forces `'frame` lifetimes onto every `Node`, `Tree`, `Widget`, and `Memos` entry, conflicting with cross-frame tree diffing and memoization (ADR-0056).
- **Implement `From<String>` and `From<&str>` on `Str`.** Recreates the silent allocation backdoor (`format!(...).into()`, `s.to_lowercase().into()`) that this ADR exists to close.
- **2-variant `Str` (`Static` | `Sliced(Arc<str>)`, 16 bytes, no `Inline`).** Avoids the 30-byte UTF-8 check on `as_str()`, at the cost of heap-allocating every short formatted readout (`"2m ago"`, `"48 chars"`, `"rust"`) in live 144 Hz UIs.
- **`FixedStr<N>` for every bounded name, whatever `N`.** Holds the text with no heap at all, but every value is `N + 1` bytes made, zeroed, and moved whole: a 255-byte host name made `tcp::Connect` 268 bytes and `http::Peer` 260, and forced `large_enum_variant` and `result_large_err` allows onto the types that held them. A `BoundedStr<N>` keeps the bound, checked as strictly, in 32 bytes.
- **Add an external small-string crate (`smol_str`, `compact_str`, `ecow`).** None integrates `Plain` wire codecs (`Shape::String`), zero-copy `Sliced` token ranges, asymmetric constructors without `From<&str>`, and `#![forbid(unsafe_code)]` together.

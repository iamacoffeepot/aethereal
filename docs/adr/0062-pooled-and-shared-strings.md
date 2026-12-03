# ADR-0062: Pooled and shared strings

- **Status:** Proposed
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

### 2. Turn-pooled UTF-8 buffers and `Utf8` blobs (`aethereal-actor`)

- **`Utf8Buffer<'a>` reuses each actor's existing `Spares` pool** (ADR-0042: `Pool`, `most_kept_bytes`). Taking a buffer calls `String::from_utf8(spares.take(room))` on an already-emptied `Vec<u8>` — O(1), zero-cost, and `#![forbid(unsafe_code)]`. No second pool or budget setting is introduced.
- **`Utf8Buffer<'a>` supports in-place manipulation** (`push_str`, `push`, `clear`, `trim_in_place`, `make_ascii_lowercase`, `core::fmt::Write`, `Deref<Target = str>`). Dropped unput, its `String::into_bytes()` returns immediately to `Spares`; put via `Doing::put_utf8`, its buffer returns to the maker actor's `Spares` once the blob is freed at `Blobs::sweep`. Because `Utf8Buffer<'a>` borrows `Pool<'a>`, it cannot escape the turn into actor state.
- **`Utf8` is a UTF-8-proven blob handle sharing the same `Blobs` store as `Bytes`.** `Blobs` stores `enum Stored { Bytes(Vec<u8>), Text(String) }`. `Doing::put_utf8(buf: Utf8Buffer<'_>) -> Result<Utf8, Refused>` moves the buffer with zero copy, and takes nothing else, so `put_utf8("literal")` and `put_utf8(String::new())` fail to compile; a refused put leaves the text in the buffer, which goes back to `Spares` as it drops. A slot of a `Utf8BufferGroup` is put through `Utf8BufferGroup::take(index) -> Utf8Buffer<'_>`, which goes back the same way. A `String` made outside the pool (by the OS or a library) is put with the explicit `Doing::put_utf8_owned(String)`, which takes no `&str` and stays visible in review; `Doing::read_utf8(&self, text: &Utf8) -> &str` returns `&str` in O(1) time, infallibly, with zero UTF-8 re-validation and zero `unsafe`. `Utf8` is not hashed on creation (lazy BLAKE3 only when asked, identical to `Bytes` of ADR-0014). Downward conversion to raw bytes (`&[u8]`) is zero-copy.
- **Guest `Spares`:** Single-threaded WASM guests keep one local `Spares` in linear memory for all their actors (`Keeps::Claimed(&mut Spares)`, capped at the engine's default `most_kept_bytes`), so guest actors recycle `Buffer` and `Utf8Buffer` allocations across turns as native actors do. A blob a guest puts is copied out by its host, so the buffer it was built in goes straight back to the guest's `Spares` after the copy.
- **`Utf8` across the guest boundary:** a guest puts text through its own host import, `aethereal_put_utf8`, and the host checks it is UTF-8 once as it copies it out (a guest is untrusted) and stores `Stored::Text`; a guest's copy of a blob is checked once as it is copied in and cached as text when it is UTF-8, as no safe code takes bytes as text unchecked. A `Utf8` decoded from mail is a pin like `Bytes`, so a guest can forge one over a blob of bytes; `read_utf8` of such a blob reads its longest UTF-8 prefix rather than failing, keeping the read infallible.

### 3. Fixed-capacity inline strings (`FixedStr<const N: usize>` in `aethereal-data`)

- Stack-only `[u8; N]` + `len: u8`, `Copy`, `#![forbid(unsafe_code)]`, `Deref<Target = str>`, implementing `Plain` with `Shape::String` (wire-compatible with `String` under ADR-0002 / ADR-0004).
- Used for short bounded labels, identifiers, key names, language tags, and enum-like strings that cross `Actors` without needing a blob put. Refuses inputs longer than `N` bytes explicitly at construction rather than silently truncating.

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

### 5. Compile-time enforcement across boundaries

- **UI and render boundaries take `Str` directly** (`Text::new(Str)`, `Run::new(Str, Colour)`, `Body::Code { language: Str, code: Str }`), never `impl Into<String>` or `&str`. Double-allocating patterns such as `let s = x.to_lowercase(); Text::new(&s);` fail to compile; `Text::new(language.clone())` is both the shortest compiling expression and zero-allocation.
- **`view!` lowers literals and interpolations directly to `Str`:** `Text { "Hide chat" }` compiles to `Str::from_static("Hide chat")` (0 allocations); `Text { "Gold: {self.gold}" }` compiles to `Str::from_args(format_args!("Gold: {}", self.gold))` (0 heap allocations up to 30 bytes). A field's literal reads its braces the same way: `Tab { title: "Tab {index}" }` compiles to `<_ as Template>::template(format_args!(…))`, implemented by `Str` (`from_args`) and `String` (formatted to the heap) and by nothing else, so a `&'static str` field cannot be handed text made at runtime; a literal with no holes still goes through `Literal`, its doubled braces made single.
- **Syntax highlighting slices one shared buffer:** a code block's `Str` is sliced into `Run { text: code.slice(token.range), .. }` with zero per-token heap allocations.
- **Inter-actor mail boundary (`Actors`):** once existing mail kinds are migrated, `String` is restricted to `Bare` and `Within` (removing `Element<Actors>` / `Codec<Actors>` for `String`, matching `Vec<u8>` in ADR-0042). Unbounded text crossing `Actors` must be `Utf8`, and short bounded names must be `FixedStr<N>`. `String` remains valid in actor state, settings (`Bare`/`Within`), and mutable editors.

### 6. Rollout order

1. **Stage 1 (`aethereal-data`):** `FixedStr<N>` and `Str` (with `Str::INLINE_MAX`) with `Plain` codecs, zero-alloc chains, and unit tests.
2. **Stage 2 (`aethereal-actor`):** `Utf8Buffer<'a>`, `Utf8BufferGroup<'a, N>`, `Utf8`, `Blobs` `Stored::Text(String)`, `Pool::utf8`, `Doing::put_utf8` / `Doing::read_utf8`, `Utf8Buffer::into_str`, and guest local `Spares`.
3. **Stage 3 (`aethereal-render`, `aethereal-ui`, `aethereal-ui-macros`):** migrate `Run`, `Text`, `Markdown` (including zero-alloc syntax-highlight slicing), `CreateMark { svg: Utf8 }`, and `view!` macro lowering.
4. **Stage 4 (`aethereal-lattice`, `aethereal-overlay`, `aethereal-chassis-bloomery`):** update callers to `Str`.
5. **Stage 5 (actor mail boundary lock):** migrate remaining inter-actor `String` mail fields to `Utf8` or `FixedStr<N>` per subsystem, then remove `String` from `Actors` codecs.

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
- **Add an external small-string crate (`smol_str`, `compact_str`, `ecow`).** None integrates `Plain` wire codecs (`Shape::String`), zero-copy `Sliced` token ranges, asymmetric constructors without `From<&str>`, and `#![forbid(unsafe_code)]` together.

# ADR-0066: Quine — an in-process compiler for the Aethereal Rust subset

- **Status:** Proposed
- **Date:** 2026-12-04

*(Numbered `0066` to leave `0065` open for Reactors as cited in ADR-0064.)*

## Context

Aethereal executes user- and agent-authored code in WebAssembly sandboxes across two substrates: long-lived stateful **guest actors** loaded through `Guests` and `Library` (ADR-0015, ADR-0054) and off-step stateless **programs** executed by `Driver` and `Executor` against `Journal` (ADR-0063, ADR-0064). Today, producing either `.wasm` artifact requires an external Rust toolchain (`cargo`, `rustc`, `wasm32-unknown-unknown` sysroot, and for agent sessions, a container backend; ADR-0057).

That dependency creates three structural bottlenecks:

- **No zero-toolchain or browser authoring:** A browser host (ADR-0001) cannot run `rustc` or Docker, and an engine running without a container backend cannot compile live code written by a user or an LLM API.
- **Seconds-scale feedback loops and heavy artifacts:** Incremental `cargo rustc` rebuilds take seconds and produce hundreds of kilobytes of `.wasm` (plus ~1 s Wasmtime Cranelift compile time on load), blocking interactive editing and tight LLM compile-check-repair loops.
- **Scripting languages split the ecosystem:** Embedding a separate dynamic scripting language (JavaScript, Lua, Rhai, Rune) introduces a permanent two-language boundary, runtime type errors, FFI boxing/serialization overhead, and a rewrite cliff when a prototype graduates to native Rust.

At the same time, Aethereal's existing architecture already enforces every invariant that makes compiling a Rust subset directly to WebAssembly small and fast:

- **Packed little-endian wire data** (ADR-0002: `Plain`, `Encode`, `Decode`) matches WebAssembly linear memory directly, with no padding or reflection runtime.
- **Self-describing schemas and content-addressed kind identity** (ADR-0003, ADR-0006: `SchemaNodes`, `KindName`, `KindId::from_description`) decouple wire identity from the compiler that emitted the `.wasm`.
- **Single-threaded, turn-based guest actors** (ADR-0009, ADR-0015, ADR-0054: `Guests`, `Guests::compile`, `Guests::commit`, `CompiledCode`, `Unfit`, `aethereal.declared`, `aethereal_inbox`..`aethereal_reread`, `aethereal_upgrade`, `aethereal_take_over`, `Origin::Head`) eliminate threads, shared memory, ambient I/O, and `async` state machines inside handlers.
- **One-block actor syntax and typed guards** (ADR-0058, ADR-0059: `#[actor]`, `#[protocol]`, `#[tell]`, `#[request]`, `#[answer]`, `#[on]`, `#[ended]`, `#[refused]`, `depends`, `spawns`, `with`, `Turn`, `Beginning`, `Ending`, `Later`, `Reply`, `Held`).
- **Off-step compute jobs and file-backed module publishing** (ADR-0018: `Job`, `Runner::Compute`, `Running`, `CompileCode`, `CodeCompiled`, `Turn::run`; ADR-0054: `Library`, `PublishModules`, `ModulesPublished`, `Unloaded`, `LibraryTool`).
- **Wire strings locked to `Str` and `Utf8`** (ADR-0062: `Str`, `Utf8`, `Bytes`, `text!`; `String` disallowed on `Actors` mail).
- **Zero-import, three-export programs** (ADR-0064: `Program`, `Mode::Pure`, `Mode::Sampled`, `BundleManifest`, `aethereal.programs`, `aethereal_alloc`, `aethereal_start`, `aethereal_resume`).

Because WebAssembly itself is a typed stack machine with structured control flow and the host runtime (Wasmtime's Cranelift on native, browser JIT on `wasm32`) performs native register allocation and optimization on load, an in-process compiler for the Aethereal Rust subset needs neither LLVM nor `rustc`.

## Decision

**Introduce `aethereal-quine-runtime` (compiled once by `rustc` into an embedded `quine_runtime.wasm` shell wrapping `aethereal-actor::guest`), `aethereal-quine` (pure Rust, `#![forbid(unsafe_code)]`, `wasm32`-clean), and `aethereal-quine-macros` (`quine!`): an in-process compiler for the everyday imperative Aethereal Rust subset (free functions, inherent `impl`s, data enums, tuples, `Str`/`Vec`/`BTreeMap`, and non-escaping borrowed parameters—without user traits, user generics, lifetimes, `unsafe`, or `async`). Quine emits only user logic and wire schemas and appends them onto the pre-compiled `quine_runtime.wasm` shell, producing standalone `.wasm` modules whose guest ABI, allocator, and library behavior agree with `rustc` by construction, while `quine!` passes the exact user tokens through to `rustc`. Compilation runs off the step thread as a generic `Runner::Compute` `Job` (`CompileQuine` / `CompileQuineGuest`) and integrates into `Library` for `.rs` files in `Files::Code`, introducing no new root actor and no new runtime.**

### 1. Crate layout and two-host compliance (ADR-0001)

- **`crates/aethereal-quine/runtime`** (package `aethereal-quine-runtime`, compiled once to `wasm32-unknown-unknown` at engine build time via `aethereal-guest-build`, built with `opt-level = "z"` and stripped):
  - Wraps `aethereal-actor::guest` directly (`MADE`, `Lodged`, `Runs`, all 15 exports, all 28 host imports, `records.rs`, `Spares`, `Blobs`/`Utf8`, `Held`/`Later`/`Reply`, and `SchemaNodes` cross-version schema evolution) with a `QuineActor` dispatcher that calls into Quine-emitted handler functions via the WASM indirect function table.
  - Exports runtime helpers compiled by `rustc` for `Str`, `Vec<T>`, `BTreeMap<K, V>`, `text!` / `core::fmt` formatting, math, and (in Slice 5) `aethereal_ui::Tree` builders.
  - Embedded as bytes inside `aethereal-quine` so runtime compilation requires **zero toolchain** on both desktop/headless and browser hosts.
- **`crates/aethereal-quine`** (`#![forbid(unsafe_code)]`, builds cleanly on both native and `wasm32-unknown-unknown`, zero OS/filesystem/network I/O):
  - **Core (always enabled):**
    - Parses the `quine! { ... }` subset with `syn` (`default-features = false, features = ["parsing", "full"]`, with `proc-macro2` `span-locations` enabled for real line/column spans), typechecks and lowers to a small typed Core IR, builds `SchemaNodes` / `KindId::from_description` / `aethereal.declared` (and later `aethereal.programs`), emits user handler functions exhaustively via `wasm-encoder`, and splices them onto `quine_runtime.wasm` using `wasmparser` + `wasm-encoder`.
    - Public entry points: `compile_actor(source: &str, catalog: &KindCatalog) -> Result<CompiledActor, Vec<Diagnostic>>` (and `compile_program` in Slice 4), where `KindCatalog` registers known external engine kinds (`aethereal_files::*`, `aethereal_journal::*`, etc.) without filesystem I/O.
    - Exports `Plain` diagnostic types (`Diagnostic`, `Span`, `ErrorCode`) using `Str` (ADR-0062).
  - **`actor` feature (default-on on host; mirrors `aethereal-journal`'s `actor` feature):**
    - Depends on `aethereal-actor` and defines two stateless `Runner::Compute` `Job`s (ADR-0018): `CompileQuine` and `CompileQuineGuest`.
- **`crates/aethereal-quine-macros`** (proc-macro crate):
  - Exports `quine! { ... }`.
  - **Token pass-through (single definition of Rust):** `quine!` never re-prints statements or expressions from Quine's AST. It forwards every function body's original `TokenStream` (preserving exact user `Span`s) straight to `rustc`, adding only `#[derive(Plain)]` / `#[derive(Bound)]` on structs/enums and rewriting outer signature sugar (`Turn` → `Turn<'_, Self>`, `Turn<Guard>` → `Turn<'_, Self, Guard>`, `Beginning` → `Beginning<'_, Self>`, `Ending` → `Ending<'_, Self>`, stripping guest-only `upgrade = ...` from `#[actor]`).
  - Runs `aethereal-quine`'s frontend validation at macro-expansion time so a `quine!` block **cannot silently drift** into constructs that `rustc` accepts but Quine rejects.

### 2. Source envelope and zero-dead-token syntax

Every Quine source file wraps its declarations in `quine! { ... }`, with explicit `#[kind(name = "...")]` on every wire kind (matching `aethereal-data-derive` verbatim):

```rust
quine! {
    #[kind(name = "bloomery.counter.init")]
    pub struct Init {
        pub start: i64,
        pub label: Str,
    }

    #[kind(name = "bloomery.counter.increment")]
    pub struct Increment {
        pub by: i64,
    }

    #[kind(name = "bloomery.counter.read")]
    pub struct Read;

    #[kind(name = "bloomery.counter.snapshot")]
    pub struct Snapshot {
        pub total: i64,
        pub label: Str,
        pub history: Vec<i64>,
    }

    // Internal helper enum (not a top-level wire kind; needs no #[kind])
    pub enum Mode {
        Paused,
        Active { scale: i64 },
    }

    #[protocol(Snapshot)]
    pub struct Snapshots;

    #[kind(name = "bloomery.counter.actor")]
    pub struct Counter {
        total: i64,
        label: Str,
        mode: Mode,
        history: Vec<i64>,
    }

    #[actor(parent = Anywhere, upgrade = Now)]
    impl Counter {
        fn begin(cfg: Init) -> Result<Self, Fault> {
            Ok(Self {
                total: cfg.start,
                label: cfg.label,
                mode: Mode::Active { scale: 1 },
                history: Vec::new(),
            })
        }

        #[tell]
        fn inc(&mut self, msg: Increment, turn: &mut Turn) -> Result<(), Fault> {
            let delta = match self.mode {
                Mode::Paused => 0,
                Mode::Active { scale } => msg.by * scale,
            };
            self.total += delta;
            self.history.push(self.total);
            turn.log(Level::Info, text!("{}: {}", self.label, self.total));
            Ok(())
        }

        #[request]
        fn read(&mut self, _: Read) -> Result<Snapshot, Fault> {
            Ok(Snapshot {
                total: self.total,
                label: self.label.clone(),
                history: self.history.clone(),
            })
        }
    }
}
```

Syntax rules:

- **Explicit subset boundary:** Requiring `quine! { ... }` makes the Quine boundary visible in every file with zero hidden arguments or magic prefixing.
- **Explicit, greppable wire names:** Every top-level wire kind (actor, config, mail message, protocol kind, or program input/output) declares `#[kind(name = "...")]` explicitly, matching `aethereal-data-derive` verbatim so every wire name is directly greppable across the codebase. Helper structs and enums used only as fields inside another type need no `#[kind]`. Under `rustc`, `quine!` adds `#[derive(Debug, Clone, PartialEq, Eq, Plain)]` for plain data and `#[derive(Debug, Bound)]` for actor structs holding handles or references.
- **Zero-dead-token rule:** Every symbol and token in Quine must carry real semantics in the language:
  - Because Quine has no user-level lifetimes and `Self` is always the enclosing actor inside `impl Name`, explicit lifetimes (`'a`, `'_`) are disallowed inside `quine!`, and turn parameters omit redundant `'_, Self` ceremony: `&mut Beginning`, `&mut Ending`, `&mut Turn`, and `&mut Turn<Guard>`.
  - `&` and `&mut` remain meaningful (`&self` vs `&mut self`, `&msg` borrow vs move, `for x in &vec` non-consuming iteration).
  - Under `rustc`, `quine!` expands `Turn` to `Turn<'_, Self>`, `Turn<Guard>` to `Turn<'_, Self, Guard>`, `Beginning` to `Beginning<'_, Self>`, and `Ending` to `Ending<'_, Self>`.
- **ADR-0059 actor parity:** `#[actor(...)]` accepts `parent = Top | Anywhere | ParentType` (default `Top`), `key = KeyType` (default `()`), `depends(...)`, `spawns(...)`, and `upgrade = Now | Later` (default `Now`, ADR-0054; stripped when expanding for native `rustc`). Handlers use the exact ADR-0059 role attributes (`#[tell]`, `#[request]`, `#[answer]`, `#[on]`, `#[ended]`, `#[refused]`), optional `fn end`, and ordinary `&self` / `&mut self` helper methods. Named protocols use `#[protocol(...)]` verbatim.
- **External kinds via `use` + generated `KindCatalog` (zero hand-kept mirrors):** Actors may `use` registered engine kinds and actor types (e.g., `use aethereal_files::{Files, ReadFile};`). Under `rustc`, `use` items pass through untouched; under Quine, they resolve against a host-supplied `KindCatalog` populated via `register_kind::<K>()` and `register_actor::<A>()` with zero filesystem I/O. To close the three gaps between wire schemas and Rust types without maintaining duplicate mirrors:
  1. *Transitive handler descriptions (`aethereal-actor`):* Add a generated described-kind list beside `HANDLERS` on the `HandledList` / `Kinds` tuple traits so `register_actor::<A>()` automatically pulls in the actor, `A::Config`, and every handled message and answer kind recursively.
  2. *Field Rust-type metadata (`aethereal-data-derive`):* Record each field's concrete Rust type alongside `Shape` (outside `KindId::from_description`'s hash, so zero wire-id changes), distinguishing string-shaped types (`Str`, `String`, `FilePath`, `ActorPath`, `KindName`, `KeyName`, `BoundedStr`, `FixedStr`), collection types (`Vec` vs `VecDeque`, `BTreeMap` vs `HashMap`), and typed references (`ActorRef<T>`, `Handle<R>`, `Given<R>`).
  3. *Real Rust-path indexing & completeness check:* Record `core::any::type_name::<K>()` at registration time; index `KindCatalog` by Rust path (`crate_name::TypeName`), wire `KindName`, and `KindId`; resolve `use` imports by real crate + type name (refusing ambiguous duplicates); import full nested/collection/enum schemas (not just scalars); and validate at build/test time that every `KindId` referenced by any registered declaration resolves.

### 3. v1 language subset and deliberate exclusions

Informed by an AST survey of existing Aethereal guests (813 functions / 7,471 lines) and repo-wide `#[actor]` blocks (812 functions / 7,166 lines), Quine targets the everyday imperative Rust subset—covering **82% of unconstrained actor blocks** (and >95% of code authored for Quine) while excluding the expensive parts of `rustc` (lifetimes, user traits, user generics, returned borrows, `unsafe`, `async`):

- **Top-level items:** `use` imports (resolved via `KindCatalog`), `struct` (named, tuple, unit), `enum` (unit, tuple, and struct data-carrying variants), `#[protocol(...)]`, free functions (`fn foo(...)`), inherent `impl Type { ... }` blocks, and `#[actor(...)] impl Actor { ... }` blocks.
- **Types (built-in generics only):** `bool`, `i8..i64`, `u8..u64`, `f32`, `f64`, `()`, tuples `(A, B, ...)`, structs, data-carrying enums, `Str` (ADR-0062 wire string), local mutable `String` (allowed inside actors per ADR-0062; rejected on wire kinds), `Bytes`, `Utf8` (ADR-0042, ADR-0062), `Vec<T>`, `VecDeque<T>`, `BTreeMap<K, V>`, `BTreeSet<T>`, `Option<T>`, `Result<T, E>`, `ActorRef<T>`, `ProtocolRef<P>`, `ErasedActorRef`, `Held<A>`, `Later<A>`, `Reply<A>`, `Answered<R>`, `Ended`, `Fault`, `Level`. `HashMap` is omitted (0 calls across all surveyed guests).
- **Non-escaping borrowed parameters (zero lifetimes):** Functions and methods may take `&T`, `&mut T`, `&str`, and `&[T]` as parameters and borrow values locally (`&msg`, `for x in &vec`), but references may never be stored in structs/enums or returned from functions. Ownership is checked by a simple use-after-move and active-borrow pass with no lifetime solver; every accepted program is valid Rust.
- **Control flow & bindings:** `let` / `let mut`, struct/enum/tuple destructuring, `if` / `else if` / `else` (statement and expression), exhaustive `match` (data-carrying enums, tuples, integers, bools, `Option`, `Result`, `_`), `for i in a..b`, `for i in a..=b`, `for x in &vec`, `while`, `loop`, `break`, `continue`, `return`, `?` on `Result<_, Fault>` and `Option<_>`.
- **Operations & runtime-backed library methods (derived from MIR call survey of real guests):**
  - *Formatting (top dependency):* `text!("...", ...)` (`Str::from_args`) and `format!("...", ...)` backed by `quine_runtime.wasm`'s `core::fmt` (covering `String`, `&str`, `Str`, `f32`/`f64`, `u32`/`u64`/`i32`/`i64`/`usize`, `bool`).
  - *`Option` & `Result` (outweigh maps 10:1):* `?`, `unwrap_or`, `unwrap_or_default`, `flatten`, `map_or`, `is_some`/`is_none`, `is_ok`/`is_err`.
  - *Strings (`Str`, `String`, `&str`):* `from_static`, `copy_str`, `from_owned`, `as_str`, `empty`, `new`, `push`, `push_str`, `clear`, `len`, `is_empty`, `trim`, `parse`, `split_once`, `starts_with`, `ends_with`, `strip_prefix`, `eq_ignore_ascii_case`, `to_ascii_lowercase`, `to_owned`, `clone`, `==`/`!=`.
  - *Collections (`Vec<T>`, `&[T]`, `VecDeque<T>`, `BTreeMap<K, V>`):* `vec!`, `new`, `with_capacity`, `push`, `pop`, `push_back`, `pop_front`, `front`, `back`, `len`, `is_empty`, `clear`, `get`, `first`, `last`, `contains`, `remove`, `extend`, `sort_unstable`, `join`, `insert`, `get_mut`, bounds-checked `v[i]`.
  - *Float math (`f32`/`f64`):* Routed through `quine_runtime.wasm` (Rust `std` `f32`/`f64` on `wasm32-unknown-unknown`): `min`, `max`, `clamp`, `abs`, `mul_add`, `round`, `floor`, `ceil`, `trunc`, `sqrt`, `sin`, `cos`, `hypot`, `exp`, `log2`.
  - *Actor turns:* `Turn` methods (`to(...).send(&m)?`, `.ask(&req, &ctx)?`, `from()`, `hold()`, `answer(held, &a)?`, `spawn`, `spawn_named`, `subscribe`, `log`, `close`, `put`/`read` blobs).
- **Deliberately excluded from v1 (stays in `rustc`, or optional later slice):** User-defined traits and generics, lifetimes, returned borrows, arbitrary proc-macros, `async`/`await`, `unsafe`, `Box`/`Rc`/`Arc`, `HashMap`, float `%`, and external crates. Direct-argument inline closures and ~15 common iterator adapters (`map`, `filter`, `any`, `all`, `find`, `collect`, etc.) are deferred as an optional follow-on slice once real Quine authoring shows which ones are missed. Because Quine and `rustc` emit identical wire schemas and guest ABIs, any actor that outgrows Quine graduates to `rustc` with zero protocol changes and live state migration.

### 4. Exact Rust semantic equivalence and differential verification gate

**Core invariant: any program accepted by `quine! { ... }` must produce identical observable results (reply bytes, state bytes, log lines, and fault/success status) under `rustc` and Quine, and any invalid program must be rejected at compile time with a non-zero source span by both.**

To enforce this mechanically rather than by convention:

1. **Single syntax & token definition (`rustc` is the oracle):** Because `quine!` passes function bodies' original `TokenStream` through verbatim to `rustc`, there is no second Rust-to-Rust re-printer that can diverge.
2. **Runtime & library equivalence by construction:** Because `quine_runtime.wasm` is compiled by `rustc` from real `aethereal-actor::guest`, `aethereal-data`, `alloc`, and `core::fmt`, both paths execute the exact same guest runtime, allocator (`Spares`), `records.rs` codecs, `Str`/`Vec`/`BTreeMap` operations, formatting, and schema evolution.
3. **Tiny typed Core IR + exact operational semantics locked to Rust:**
   - *Core IR:* Frontend lowers `syn` into a small typed Core IR (~15 expression forms, ~8 statement forms). Every IR node has one exact semantic rule.
   - *Integer literals & widths:* Untyped integer literals default to `i32` (matching Rust). Every literal is range-checked at compile time against its inferred/annotated integer type (e.g., `let x: u8 = 300;` is a compile error). Sub-32-bit values (`i8`, `u8`, `i16`, `u16`) are properly sign-/zero-extended and range-checked on every operation and cast.
   - *Overflow, division, and shifts trap in both builds:* Standard integer `+`, `-`, `*`, unary `-`, `/`, `%`, and shifts emit explicit overflow / zero / `MIN / -1` / shift-width checks that trap (`unreachable`, surfaced by the engine as an actor `Fault`), matching `rustc` with `overflow-checks = true`. Wrapping arithmetic is explicit via `wrapping_add` / `wrapping_sub` / `wrapping_mul`.
   - *Short-circuiting booleans:* `&&` and `||` lower to structured WASM `if`/`else` blocks so the right-hand operand is never evaluated when the left-hand operand determines the outcome.
   - *Floats (`f32`/`f64`):* Unsupported operators (such as `%` on floats) are rejected at compile time. Float methods whose Rust semantics differ from raw WASM opcodes—notably `round` (Rust ties away from zero vs WASM `nearest` ties to even) and `min`/`max` (Rust prefers non-NaN vs WASM NaN propagation)—along with transcendental ops (`mul_add`, `sin`, `cos`, `hypot`, `exp`, `log2`) route through `quine_runtime.wasm` (Rust `std` on `wasm32-unknown-unknown`), guaranteeing exact bit-for-bit parity with `rustc --target wasm32-unknown-unknown` (note that native `rustc` delegates transcendentals to the host platform's libm, while `round`/`min`/`max` match bit-for-bit on both targets).
   - *Control flow:* `return` in `begin`, `end`, free functions, and every handler branches through a structured result block/epilogue so early returns from arbitrary nesting depth always commit replies and clean up identically to Rust.
   - *Ownership & non-escaping borrows:* Quine enforces move/copy rules on non-`Copy` types (`Str`, `Vec<T>`, `BTreeMap`, structs containing them) and forbids storing or returning references so Quine never accepts code that `rustc` rejects.
4. **Reject-by-default checker, exhaustive emitter, and WASM validation:**
   - Every operator, operand type, pattern, and method call is validated explicitly by the checker; unvalidated constructs fail with a non-zero `Span` (powered by `proc-macro2`'s `span-locations`).
   - The WASM emitter matches exhaustively over the Core IR with **zero `_ => {}` wildcard fallthroughs**, so adding an IR node without WASM codegen is a compile error in `aethereal-quine`.
   - Debug and test builds run `wasmparser::Validator` on every emitted `.wasm` module before returning it, and emit a WASM `name` section for user functions so traps report readable handler names (e.g., `Counter::inc`).
5. **Three-tier differential CI gate (`cargo xtask check` + `cargo fuzz`):**
   - *Tier A — Curated edge-case matrix:* Early `return` from `if`/`match`/`loop`, short-circuit `&&`/`||` guarding `/ 0`, untyped literals (`i32`), every integer width's boundary values and overflow traps, `MIN / -1`, shifts `>= width`, float NaN/`-0.0`/`min`/`max`, data-enum/tuple destructuring, borrowed params, nested loops with `break`/`continue`, `Str`/`Vec`/`BTreeMap` mutations, log-buffer stress, and actor-slot spawn/drop/respawn reuse.
   - *Tier B — Grammar-driven differential generator / fuzzer:* Generates valid random Core IR programs and stateful actors inside the Quine subset, runs each through **both** native `rustc` (`add_root`) and Quine `.wasm` (`add_root_from`) in the real engine harness (with `overflow-checks = true`), and asserts bit-for-bit identical reply bytes, state bytes, log lines, and fault status.
   - *Tier C — Negative compile-error parity & zero silent skips:* Verifies invalid programs (`true + false`, `1 && 2`, `let x: u8 = 300`, `f % 2.0`, explicit `'a`, escaping `&T`, missing `#[kind]`, non-exhaustive `match`) are rejected with non-zero spans by both compilers. No test may silently return `Ok` when a fixture or environment variable is absent.

### 5. Structured diagnostics

Errors must be actionable for both humans in UI editors and automated LLM repair loops. Every parse, subset, type, exhaustiveness, or ABI error is returned as a `Plain` `Diagnostic`:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.quine.span")]
pub struct Span {
    pub start: u32,
    pub end: u32,
    pub line: u32,
    pub column: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.quine.diagnostic")]
pub struct Diagnostic {
    pub span: Span,
    pub code: Str,
    pub message: Str,
    pub hint: Option<Str>,
}
```

### 6. Pre-compiled `quine_runtime.wasm` splice architecture

Rather than hand-emitting ~1,000 lines of `records.rs` runtime, a custom WASM heap allocator, and re-implemented string/collection/formatting libraries in raw WASM opcodes, Quine appends user code onto a pre-compiled `rustc` runtime shell:

- **Pre-compiled runtime shell (`crates/aethereal-quine/runtime`, package `aethereal-quine-runtime`):**
  - Built once to `wasm32-unknown-unknown` at engine build time (`opt-level = "z"`, `lto = "fat"`, `panic = "abort"`, stripped) via `aethereal-guest-build` and embedded into `aethereal-quine`.
  - Uses `aethereal-actor::guest` directly (`MADE`, `Lodged`, `Runs`, all 15 exports, all 28 host imports, `records.rs`, `Spares`, `Blobs`/`Utf8`, `Held`/`Later`/`Reply`, and `SchemaNodes` cross-version schema evolution), exposing fixed-index runtime helpers for `Str`, `String`, `text!` / `core::fmt`, `std` float math, and type-erased generic collection primitives (`Vec<T>`/`VecDeque<T>` via `(ptr, len, cap, elem_size, elem_align)` + drop/clone glue; `BTreeMap<K, V>` via `(key_size, val_size, cmp_table_idx, drop_k_idx, drop_v_idx)`).
  - Calls into Quine-emitted actor entry points (`begin`, `turn`, `end`, `encode_state`, `decode_state`, `upgrade_policy`) through reserved slots in the WASM indirect function table (`call_indirect`).
- **Zero-linker section splicing (`wasmparser` + `wasm-encoder`):**
  - Quine copies `quine_runtime.wasm`'s `Type`, `Import`, `Function`, `Memory`, `Global`, `Export`, `Code`, and `Data` sections verbatim so runtime function indices `0..N` never move and zero runtime instructions are rewritten.
  - Quine appends user handler/helper functions at indices `N..N+K` (calling runtime helpers at fixed indices `0..N` via direct WASM `call`), bumps `__indirect_function_table` `min`/`max` and appends an `Elem` entry binding the new slots, wires the WASM `Start` function to register the user dispatcher, appends user string literals as a **WASM passive `Data` segment** (plus `DataCount` section) copied into `quine_rt_alloc` via `memory.init` (zero collision with LLVM's `__heap_base` / `dlmalloc`), and writes the `aethereal.declared` (and optional `name`) custom section.
  - The output is **one completely standard, self-contained `.wasm` module** — `Guests`, `Library`, `Driver`, and `Journal` need zero changes, and archived `.wasm` blobs stay self-contained forever even as `quine_runtime.wasm` evolves.
- **ADR-0002 codecs and hot upgrade:** Fixed-width `Plain` types use direct WASM `load`/`store`/`memory.copy` at ADR-0002 offsets; types containing `Str`, `Vec<T>`, `BTreeMap<K, V>`, or data-carrying enums call runtime-backed ADR-0002 encode/decode helpers. `aethereal-actor::guest`'s real `aethereal_upgrade` / `aethereal_take_over` drives live migration bidirectionally between Quine `.wasm` and `rustc` `.wasm`.

### 7. Engine integration: generic `Job` and `Library`

Quine introduces **no new root actor** and **no new host service**.

1. **Generic `Runner::Compute` `Job`s (`aethereal-quine` `actor` feature, ADR-0018):**
   - `CompileQuine { source: Utf8, target: Target } -> QuineCompiled` (`Compiled { wasm: Bytes }` | `Errors { diagnostics: Bytes }`): usable by any native actor (editor, tool, test, `Driver` caller) to compile or syntax/type-check Quine source off the step thread without touching `Library` or disk.
   - `CompileQuineGuest { source: Utf8 } -> QuineGuestCompiled` (`Compiled { wasm: Bytes, compiled: Given<CompiledCode> }` | `Errors { diagnostics: Bytes }` | `Unfit { why: Unfit }`): runs `aethereal_quine::compile_actor` and `Running::compile_code` in a single `Runner::Compute` hop.
2. **File-backed `Library` integration (`aethereal-library`, ADR-0054):**
   - `Files::Code` remains the single source of truth for published guest modules; `Library` gains no duplicate in-memory publish mail.
   - When `Library` reads a module from `Namespace::Code` (on startup or `PublishModules`), it dispatches by magic bytes: `\0asm` uses `CompileCode` as today; UTF-8 Quine source (`.rs`) uses `CompileQuineGuest`. Once compiled, commitment (`commit_code`), head movement, reliance checks, and live hot-upgrades proceed identically to `rustc`-compiled `.wasm`.
   - `ModulesPublished` gains `CompileFailed { path: FilePath, diagnostics: Bytes }`, mirroring `ModulesPublished::Dependents { holders: Bytes }` and keeping `Unloaded` untouched as `Plain + Copy`. `LibraryTool` formats those diagnostics on `publish` failures.

### 8. Forward compatibility: Programs, Views, and Reactors

- **Programs (ADR-0064, Slice 4):** `#[program(name = "...", mode = Pure | Sampled)]` inside `quine!` splices onto a dedicated smaller `quine_program_runtime.wasm` wrapping `aethereal-program::guest` (`Guest`, 3 exports `aethereal_alloc`/`aethereal_start`/`aethereal_resume`, 0 host imports) and writes `aethereal.programs`, lowering `env.read(...)` into a resumable `Step::NeedRead` / `ResumeInput::ReadReply` state machine. Under `rustc`, `quine!` expands to `impl Program` + `aethereal_program::bundle!(...)` (inserting `.await` on `env.read(...)` so Quine carries no dead `async`/`await` syntax). Once Programs land, Quine itself can also ship as a `Pure` Program bundle in `Driver` (`Ref<QuineSource>` → `Ref<Blob>`), giving guest actors and Reactors content-addressed compilation with `Journal` provenance and `Memo` caching without adding a root actor.
- **Views (ADR-0056, Slice 5):** Because `aethereal-ui-macros`'s `view/emit.rs` emits `rustc` trait-overloading tricks (`Method::call`, `PartMethod::call`, `<Screen as __ScreenEventArgs>`, `screen!`), Quine does **not** run `view/emit.rs`. Instead, `aethereal-ui-macros`'s pure `parse` and `check` AST is extracted into a shared library crate: under `rustc`, `quine!` passes `view!`/`style!`/`part!` untouched to `aethereal-ui-macros`; under Quine, Quine lowers the shared UI AST directly into calls into `quine_runtime.wasm`'s `aethereal_ui::Tree` builders and plain `match` dispatch.
- **Reactors (ADR-0065, Slice 5):** Adopts ADR-0065's declared shape once accepted.

## Consequences

- **Zero-toolchain, ~0.45 s live authoring on both hosts:** Proof-of-splice measurements on a prototype stripped `opt-level = "z"` runtime wrapping `aethereal-actor::guest`, `core::fmt`, `Str`/`String`/`Vec`/`VecDeque`/`BTreeMap`, and float math measured **259.4 KiB** (`232.9 KiB` WASM `Code`), **90 µs** splice time, and **~442 ms** Wasmtime Cranelift compile time (off the step thread via `Runner::Compute`, 4–9× faster than incremental `cargo rustc`, zero Docker, works in browsers). Later optimizations—post-splice WASM function tree-shaking (stripping unused `ui`/`math`/map helpers), Wasmtime's Winch baseline compiler, or multi-module runtime sharing—all drop load time further without changing Quine's syntax or Core IR.
- **Runtime & stdlib parity by construction:** Wrapping `aethereal-actor::guest`, `Spares`, `Str`, `Vec`, `BTreeMap`, `core::fmt`, and math inside `quine_runtime.wasm` eliminates hand-copied `records.rs` offsets, custom WASM allocators, and stdlib re-implementations.
- **Single typed language with mechanical parity:** Passing tokens through to `rustc`, lowering through a small Core IR with exhaustive emission, locking operational semantics (overflow traps, short-circuiting, `i32` defaults, narrow-int checks, non-escaping borrows, early returns), and gating CI on 3-tier differential tests prevents silent semantic drift between native Rust and Quine `.wasm`.
- **Zero runtime fragmentation:** `Guests` (Wasmtime / browser) and `Driver` (`Executor`) remain unchanged; `Library` and `LibraryTool` gain `.rs` support with no new root actor.
- **Permanent ownership of a subset compiler:** Because Quine becomes the primary way guests are authored, keeping the subset sharply bounded (no user traits/generics, no lifetimes, no returned borrows, no `unsafe`/`async`) and maintaining the differential test gate are ongoing commitments.

## Alternatives considered

- **JavaScript / QuickJS / Lua / Rhai scripting tier:** Adds a second language, runtime type errors, FFI serialization overhead, and a permanent rewrite cliff to Rust.
- **Running `rustc` / `cargo` in a Docker container (ADR-0057) for all live edits:** Requires a container backend, cannot run in browsers, and takes seconds per edit.
- **Hand-emitting the 15 guest exports, `records.rs` codecs, heap allocator, and `Str`/`Vec`/`fmt` helpers in raw WASM opcodes:** Produces tiny ~2.3 KiB modules (~6 ms load), but duplicates ~1,000+ lines of `aethereal-actor::guest` plus stdlib formatting/collections/allocators in error-prone hand-assembled WASM; splicing onto a pre-compiled `quine_runtime.wasm` shell trades ~440 ms off-step load time for parity by construction and zero hand-written allocator bugs.
- **Dynamic multi-module runtime import (`quine_rt`) in v1:** Avoids re-compiling the runtime on each edit (~5 ms load), but breaks self-contained `.wasm` blobs in `Journal`/`Files::Code` and requires multi-module linking in `Guests`; kept as a clean future optimization if needed.
- **Binding an implicit prefix on `quine!("prefix", { ... })`:** Saves a few characters per struct at the cost of hiding full wire kind names from `grep` and adding a magic prefix rule; explicit `#[kind(name = "...")]` matches `aethereal-data-derive` verbatim and lets helper structs omit `#[kind]` cleanly.
- **Allowing bare unwrapped `.rs` files without `quine! { ... }`:** Blurs the boundary between full Rust and the Quine subset and loses compile-time subset checking under `rustc`.
- **Re-printing Rust statements/expressions from Quine's AST in `quine!`:** Creates a third language definition that drifts from both `rustc` and `emit.rs` and destroys source spans; token pass-through makes `rustc` the single definition of Rust semantics.
- **Keeping `Turn<'_, Self, Guard>` lifetimes verbatim inside `quine!`:** Introduces dead tokens (`'_`, `Self`) that carry no meaning in a language without user-level lifetimes.
- **Wrapping integer arithmetic by default in WASM:** Diverges silently from debug `rustc` panics; trapping on overflow in Quine (with explicit `wrapping_*` methods) guarantees identical behavior in both builds.
- **Adding a dedicated `Quine` root actor:** Adds unnecessary topology, `depends(Quine)` wiring, and mailbox serialization for stateless pure CPU work that fits `Runner::Compute` `Job`s (ADR-0018) directly.
- **Carrying compile diagnostics inside `Unloaded`:** `Bytes` is `Bound`, which would strip `Plain + Copy` from `Unloaded`; a sibling `ModulesPublished::CompileFailed { path, diagnostics: Bytes }` variant preserves `Unloaded` and matches `ModulesPublished::Dependents { holders: Bytes }`.

## Phased delivery

Each slice enters `main` in final shape, compiles cleanly on both native and `wasm32-unknown-unknown`, and passes `cargo xtask check` (ADR-0001):

1. **Slice 1 — Pre-compiled `quine_runtime.wasm` splice, generated `KindCatalog`, Core IR compiler, token-passthrough macro, and differential gate (`aethereal-data-derive`, `aethereal-actor`, `aethereal-quine-runtime`, `aethereal-quine`, `aethereal-quine-macros`):** Embedded `quine_runtime.wasm` wrapping `aethereal-actor::guest` (with dynamic actor registration seam + passive `Data` / `memory.init` splicing); generated Rust-type field metadata (outside `KindId` hash), transitive handler kind descriptions, and `type_name`-indexed `KindCatalog` with completeness validation; free functions, inherent `impl` blocks, full ADR-0059 actor syntax with zero-dead-token `Turn`/`Beginning`/`Ending`, data-carrying enums, tuples, `Option`/`Result`/`?`, non-escaping borrowed parameters, `quine!` token pass-through + subset enforcement, real `Span` `Diagnostic`s, `wasmparser` validation + WASM `name` section, 3-tier differential test gate, and non-skippable bidirectional Quine ↔ `rustc` live migration tests.
2. **Slice 2 — Runtime-backed `Str`, `String`, `Vec<T>`, `VecDeque<T>`, `BTreeMap<K, V>`, `text!`, and `std` float math:** Type-erased `Vec`/`VecDeque`/`BTreeMap` runtime primitives + surveyed string/formatting/math exports in `quine_runtime.wasm` wired into Quine's typechecker and Core IR, `for x in &vec`, differential tests across heap/collection/float mutations, and bidirectional migration tests with `Str`/`Vec`/`BTreeMap` state.
3. **Slice 3 — Engine integration (`CompileQuine` `Job` + `Library` / `LibraryTool`):** `actor` feature with `CompileQuine` and `CompileQuineGuest` `Runner::Compute` `Job`s; `Library` compiles `.rs` in `Files::Code` (startup and `PublishModules`); `ModulesPublished::CompileFailed` and `LibraryTool` diagnostic formatting; headless and browser-target verification.
4. **Slice 4 — ADR-0064 Programs:** Dedicated `quine_program_runtime.wasm` wrapping `aethereal-program::guest`, `#[program]` frontend, `aethereal.programs` manifest, `env.read` yield lowering, `Driver`/`WasmExecutor`/`Journal` integration tests, differential tests against native `Program::run`, and optional `Pure` self-hosted compiler bundle.
5. **Slice 5 — Views (ADR-0056), Reactors (ADR-0065), and optional iterator adapters:** Extract shared `aethereal-ui-macros` `parse`/`check` crate, lower `view!`/`style!`/`part!` directly to `quine_runtime.wasm`'s `aethereal_ui::Tree` builders, add Reactor target once ADR-0065 lands, and add inline-closure iterator adapters if real Quine authoring misses them.

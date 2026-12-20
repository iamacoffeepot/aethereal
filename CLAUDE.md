# CLAUDE.md

Guidance for Claude Code working in this repository. The code wins where this file and the code disagree.

## Status

Pre-1.0 Rust project (edition 2024). A game engine: a thin native or browser **chassis** (the `Host` trait) owns I/O, GPU, and audio and runs **actors**, which communicate only by **mail**. The repository is built one piece at a time, lowest layer first, and holds only what has entered so far — read the tree, do not assume a crate exists.

Load-bearing design is recorded as ADRs in `docs/adr/NNNN-title.md` (start one from `docs/adr/TEMPLATE.md`). Read the cited ADR before changing what it governs, and edit ADRs directly in place without adding `Amended:` header lines.

## Entry rules (ADR-0001)

- A piece enters only in its final shape, with its reasons in ADR text here. Nothing is carried in to be reworked later, and a reference to another repository's issue or ADR is not a reason.
- Every crate builds for `wasm32-unknown-unknown` **as a host** (a browser chassis), unless it is a native chassis crate that says so.
- Guest-only code is selected by a feature or custom cfg, never `target_arch = "wasm32"`.
- Nothing outside the guest-runtime seam names a wasm runtime's types.
- Nothing blocks, sleeps, or spawns a thread; the scheduler is complete in its single-threaded pumped mode.
- Time and devices are handed in by the chassis (the `Host` trait): no `Instant::now()`, no `block_on`.

## Public repository

Every commit is public. No personal names, no absolute home paths, no host, mount, or drive details, and no secrets in code, docs, commit messages, or pull requests. The README describes mechanism.

## Workflow

- **Design** is worked in chat with the owner, on code shapes. A decision that is load-bearing becomes an ADR, reviewed as a pull request.
- **Branches**: `type/short-slug` (`feat/data-layer`, `docs/adr-guest-runtime`).
- **Commits and PR titles** follow Conventional Commits (`type(scope): subject`), checked by `Lint title`. `main` squash-merges with the PR title as the commit subject.
- **PRs** are small: one piece or one concept each. `main` changes only through a pull request; `CI pass` is the verdict to wait on. Claude does not merge without the owner's authorization.

## Commands

- Everything CI runs, in one list: `cargo xtask check` (one job: `cargo xtask check fmt | clippy | browser | test`; `check test -p <package>...` tests those packages alone)
- The tests a change can fail: `cargo xtask affected` (diffed against `--base <ref>`, the merge base with `origin/main` by default); `--run` runs them as a pull request's CI does. A pull request tests only the packages its change selects; a push to `main` tests everything
- Browser example: `cargo xtask example <example>` builds its page into its `pkg/`; `--serve` also serves it on localhost (`--port <port>`, 0 for any)
- Build: `cargo build`
- Test: `cargo nextest run --workspace --all-features` (single test: `cargo nextest run <name>`), then `cargo test --workspace --all-features --doc` for the doctests, which nextest does not run
- Lint: `cargo clippy --workspace --all-targets --all-features -- -D warnings`
- Browser-chassis lint: `cargo clippy --workspace --all-features --target wasm32-unknown-unknown -- -D warnings`
- Format & AST style gates: `cargo xtask check fmt` (`rustfmt`, attribute width, and AST style gates against `xtask/style-baseline.toml`); `cargo xtask style-breath [<path>]` reports missing subject-lifecycle paragraph breaths

## Code rules

- **Tests earn their place.** Before writing a test, name the plausible bug it catches. Do not test code this repository does not own (std, the compiler, serde, third-party crates) or what a derive emits. A flat assertion against a fixed value is kept only when the value is computed (a hash, a byte layout) and carries a `// Tripwire:` comment naming the invariant.
- **Tests are written in typed values.** A test never drives an actor with a string it parses (`"spawn 2 up hello"`, `"ask 3 5"`) or a number that selects a behaviour: no made-up scripting language, however small. What a test tells an actor to do is a typed order or a builder over one, so a reader can follow it and a mistake does not compile. Text in a test is only ever data under test.
- **Tests do not flake.** A test states the time it reasons about, handing the engine or a chassis's timer its times, and never asserts on how fast the machine runs: on real time only a lower bound holds (it slept at least its time), never an upper bound or a gap between two events. A test waits on what causes the effect it asserts, a step or a chain finishing; what only a real thread brings is waited for with `waiting::until` and its budget, then asserted, so a run that never gets there fails naming where it stood. Never a sleep, a fixed count of tries, or a deadline loop of its own. A flaky test is a defect fixed at its cause in a `flake(scope):` pull request, never retried away.
- **Tests observe through records and typed mail, never shared state.** What the engine did is read from what it records and the harness reads (`take_turned`, `take_jobbed`, the log, an actor's state), and the engine records what a test needs that it does not yet, at no cost when it does not record. What an actor saw it keeps in its own state, read from there or asked for with typed mail. What a chassis's job or thread produced is the answer its asker receives. No static or shared lock, atomic, cell, or channel in test code, test guests, or fixtures to watch behaviour, whatever a comment says why. A fake a test hands through a `Send` and `Sync` seam (a clock, a timer, a runner, a waker) keeps its own machinery as the seam needs; it reports only when the seam itself is the subject and nothing recorded or answered can show it, and it says so.
- **No nullable state.** `Option` is the return of a lookup that can miss, or a value fixed when its owner is built and never changed. State that changes is an enum with named cases: never a `None` meaning "not yet", "already used", or "the other behaviour", and no `.take()` state machines.
- **Fallible returns an error; infallible does not.** A failure the caller can meet is a returned error, never a panic.
- **Recursion**: prefer an explicit work stack in any algorithm whose depth follows its input. Recursive code over user-controlled or geometric data enforces a depth cap that returns an error.
- **No section-divider banner comments** (`// ----------`). Use a plain comment or split the module. Enforced at edit time by `.claude/hooks/check-no-divider-comments.sh`.
- **Naming**: spell units out (`millis`, `nanos`, `bytes`), never `ms` / `ns` / `kb`. Do not encode a value's Rust type in its name.
- **Visibility**: use strictly `pub` or private — avoid `pub(crate)`, `pub(super)`, and `pub(in ...)` (`xtask` enforces this with a shrinking legacy baseline). Private modules cap `pub` items cleanly, and child modules already see private items in their parent.
- **Sibling spacing and subject-lifecycle breathing**: always leave one blank line between sibling items/methods (`xtask` enforces zero glued items). Inside a function body, group statements that construct, mutate, or consume one subject (or a tight pair feeding one loop) together with no blank lines, and insert one blank line ("breath") once that subject finishes before starting the next subject or final return.
- **Call heads and chains**: keep the main clause (`let out = receiver.verb(what)`) intact on one line — let struct/call parameters wrap vertically rather than splitting `=` or `receiver.method`, and bind multi-field `.await` request structs above `env.call_typed(&request).await?`. Keep iterator pipelines vertically aligned; write heavy `Option`/`Result` fallbacks with lambdas step-by-step instead of cramming nested calls onto one line.
- **Simple guards**: avoid `if let ... && ...` / `while let ... && ...` let-chains and multi-line `let ... else` destructuring (`xtask` enforces both) — extract first or use a small helper/`match` so guards stay single-line.
- **Conditions**: simplify the boolean logic first; a K-map or the laws of boolean algebra often collapses a condition. A simple condition (one comparison, one predicate call, or a `bool`) is written inline in the `if`, never bound to a `let` only to name it. A compound condition binds each part with `let` and combines the names. When the reason for a branch is not obvious, a comment says why, above the condition's statements: its `let`s, or the `if` itself. The comment, any `let`s, and the `if` are one paragraph, set apart by a blank line, so the block reads as one unit of the function's data flow. No call unwrapped or converted inside a condition, no closure inside one, no negated field-by-field chain.
- **Arguments and results**: no `if` or `match` inside call or macro arguments, and none wrapped directly (`Ok(match …)`); bind it first.
- **No reaching through another type's fields**: the owning type gets a named method.
- **Printed output is an interface**: a printed `key=value` value stays one token and a status goes before the key.
- **Module structure**: break a crate into submodules by concept, tests beside the code they exercise, so the file listing reads as the design. A new sibling mirrors the shape of its siblings unless it honestly does not fit.
- **Reuse before reinventing**: before writing a helper, constant, widget, or algorithm, look for it in std and the shared crates (`aethereal-ui`, `aethereal-math`, `aethereal-data`, the crate that owns the work). A crate that lacks what the work needs is a gap to name, not to work around silently. If the gap blocks the work, stop and ask the owner whether to fill it in the shared crate first. If it does not, carry on, and list each case in the report and the pull request body under **Reinvented or library gaps**: where, what it duplicates or what the shared crate lacks, and whether it belongs there. Reinventing is never unannounced, and it is right only when one of these holds, which the listing names:
  - **One user**: nothing else needs it yet, so a shared shape would be a guess. It stays local until a second user appears, and is moved then.
  - **Different meaning**: the shared version answers a different question (another rounding, another bound, another order), and taking this one in would bend its meaning for its other users.
  - **Tangled dependency**: depending on the crate that has it would add an edge the graph should not have: one pointing the wrong way (a shared crate depending on its user, a `no_std` crate on `std`), one closing a cycle, one coupling crates that are kept apart, or a heavy crate pulled in for a few lines. The listing also says whether the piece could instead move down into a crate both sides already depend on.
  - **Test oracle**: a test writes its own plain version to check the real one against.

  Never right: copying another crate's private value, re-deriving what a crate already computes and could hand over, or duplicating a public function that does the same thing.
- **Text is ADR-0062's types.** Immutable text, mail (`Actors`), and journaled data (`Journaled`) are `Str`, `BoundedStr<N>`, or `FixedStr<N>`, never `String` or `Rope`; both boundaries refuse `String` and `Rope` at compile time. Retained text that **grows, streams, or is sliced by line** inside actor state (`Within`) or shared into pure `view!` (streaming replies, logs, transcripts, diffs, large raw text) is **`Rope`** (or `aethereal_ui::markdown::Document`, which is backed by `Rope`, rendered in raw mode via `RopeText`), never a `String` paired with `Str::copy_str` per chunk/frame, never a rebuilt `Str` per chunk, and never a duplicate `live_stream: String` beside a `Document`. To send a large `Rope` across `Actors`, stream it into a pooled `Utf8Buffer` with `Utf8Buffer::push_rope` and put it as a `Utf8` blob. A literal or `&'static str` is `text!("…")`, `bounded!("…")`, `fixed!("…")`, or `Str::from_static(…)`, never `Str::copy_str("…")` or `String::from("…")`. Formatted text is `text!("{…}")` (`Str::from_args`, inline with no heap up to 30 bytes), never `Str::from_owned(format!(…))`. Cut and reshape a `Str` in place (`slice`, `trim`, `split_once`, `to_ascii_lowercase`) rather than round-tripping through `String`. A boundary that keeps text takes `Str` (or `Rope` for growable/chunked text), never `impl Into<String>` or `&str` (`FaultError::new(text!("…"))`). `Str::copy_str` and `Str::from_owned` are for text made at runtime outside `Str`; `String` is only for small local mutable scratch buffers, single-line editors, and host/OS adapters.
- **A kind has one layout in every build** (ADR-0006): its layout is part of its id, so no field or variant of a `Plain` or `Bound` type, or of a `#[kind]`, an actor's state among them, is behind a `#[cfg]` or `#[cfg_attr]`, and no two feature-gated types share one `#[kind(name = "…")]`. A feature gates only whole items that are not kinds: `Bootstrap`, host-only handlers, and the resource payloads behind a `Handle<T>`. `xtask`'s suite enforces both. A kind holding a `Handle`, `Given`, `Held`, or `ActorRef` of a type only `host` has is written `#[aethereal_data::kind(name = "…", erase(without = "host"))]`, always path-qualified (an imported `kind` is ambiguous with the derive helper, E0659), and its actor block `#[actor(…, run(with = "host"))]`, so a guest depends on it and addresses it as a marker, never spawns it; its handlers call `handle_` methods in a gated `impl`, a handler naming a host-only kind carries exactly `#[cfg(feature = "host")]`, and imports only the erased copy drops are gated as whole items. No guest stand-in types (ADR-0006, ADR-0059).
- **Streams** go through `aethereal-actor`'s stream library (ADR-0017): a protocol implements `Stream`, the asker opens through `Streams`, and the receiver serves through `Serving`. Never a hand-written part, credit, stop, or stream-number kind.
- **Locks and atomics** each say why one-mail-at-a-time does not already cover them.

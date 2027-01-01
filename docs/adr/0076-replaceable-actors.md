# ADR-0076: Replaceable Actors

- **Status:** Accepted
- **Date:** 2026-12-31

## Context

ADR-0008 makes every concrete actor path one-shot: once a parent spawns a child at a `PathSegment`, that path and its `ActorId` are permanently retired in the parent's `Made` set and may never be reused after the child ends. That invariant keeps logs unambiguous by path, ensures stale `ActorRef` values never silently route to a newcomer, and keeps `ActorTable` free of tombstone growth.

Long-lived supervised services (such as daemons beneath `Daemons` in ADR-0075, or per-world/per-project workers) need to survive crashes, explicit restarts, and forced termination while remaining reachable under a stable logical address (`path::<Baker>(())`, `path::<WorldSim>(key)`, `#[actor(depends(Baker))]`, `turn.child`, `turn.found`, `turn.to`, `turn.watch`) without forcing every consumer to discover generation numbers or route through a proxy actor.

We need an opt-in mechanism that allows a parent to replace an ended child at a stable logical slot across arbitrarily many generations while preserving ADR-0008 structurally for every concrete actor life.

## Decision

### 1. Opt-in `replaceable` actor mode

An actor opts in via `#[actor(parent = P, replaceable)]` (singleton logical slot, `Key = ()`) or `#[actor(parent = P, key = K, replaceable)]` (keyed logical slot, `K: TypedKey`), working identically for native and WASM guest actors.

- `replaceable` requires a non-`Top` parent (`parent != Top`): a root has no parent actor to own a logical binding, so `#[actor(replaceable)]` and `#[actor(parent = Top, replaceable)]` fail at compile time, and `Root` holds only for `Permanent` types (`ChildOf<Life = Permanent>`).
- `ChildOf` records `type Life` (`Permanent` or `Replaceable`) and `const REPLACEABLE: bool = false` (set to `true` by `#[actor(..., replaceable)]`).
- `Declared` and guest `aethereal.declared` metadata (`section::Made` and `section::Segment`) carry `replaceable: bool` (`Declared::is_replaceable()`).

### 2. Structural ADR-0008 preservation via `Generation<K>`

Every concrete life of a replaceable actor spawns as a normal one-shot instanced child under a monotonic generation key (`Generation<K>` in `aethereal-data`), leaving `ActorPath` grammar and `Made` retirement untouched:

- Singleton logical slot (`K = ()`): concrete keys are `"0"`, `"1"`, `"2"`, … (`.../baker:0`, `.../baker:1`).
- Keyed logical slot (`K: TypedKey`): concrete keys are `"<key>.0"`, `"<key>.1"`, … (`.../world_sim:overworld.0`, `.../world_sim:overworld.1`), decoded via `rsplit_once('.')` with canonical decimal `u64` (no leading zeros) and checked against `KeyName`'s 64-byte limit (`Refused::KeyTooLong` on overflow).
- `ActorTable` persists monotonic per-slot generation counters (`Table::next_generation`) beside its `Bindings` map, keeping `Made` zero-overhead per seat; entries in `Made` are never deleted and concrete paths are never reused.
- Because each generation lives at its own concrete path (`.../baker:0`, `.../baker:1`), descendant subtrees (`.../baker:0/cache` vs `.../baker:1/cache`) are naturally isolated with zero `KeyTaken` collision across restarts.
- Inside a replaceable actor, `Turn::key()`, `Beginning::key()`, and `Ending::key()` strip the generation suffix via `Generation<Me::Key>` and return the logical `Option<Me::Key>`, while `Turn::generation()`, `Beginning::generation()`, and `Ending::generation()` return `Some(generation)` (`None` for permanent actors).

### 3. Parent-owned O(1) logical bindings in `ActorTable`

`ActorTable` keeps logical bindings in a dedicated `bindings` map beside `actors` (with `bound_to` and `owned_bindings` reverse indices), folded from `What::Bind { slot: PathSegment, target: ActorId }` and `What::Unbind { slot: PathSegment }`:

- **No namespace collision:** Because `bindings` is stored apart from `actors`, a logical keyed slot `WorldKey("foo.0")` never collides with a concrete generation path `:foo.0` from `WorldKey("foo")` generation 0.
- **Strictly 1-hop:** `What::Bind` binds `slot_id = child_id(owner, &slot)` only to a live concrete `target` in `actors` (never chaining binding-to-binding). `What::Unbind` verifies `binding.owner == effect.by()`.
- **Auto-cleared on end:** Whenever any actor ends (`What::Close`, `What::Failed`, or forced `What::Terminate`), `ActorTable` clears all bindings targeting it and all bindings owned by it.
- **At most one live generation per slot:** Spawning a replaceable child (`spawn`, `spawn_from`, `spawn_named*`, `spawn_named_raw*`) checks whether `slot_id` is currently bound (in `Table::child_binding` or earlier in the same turn/step). If live, the spawn refuses with `Refused::KeyTaken`. Otherwise it allocates the next monotonic generation, spawns the concrete child via `What::SpawnInstanced`, and emits `What::Bind { slot, target }`.

### 4. Zero new consumer lookup verbs and reliance tracking

Consumers address replaceable actors with the exact same verbs they use for permanent actors:

- `Table` adds binding-aware lookup methods (`resolve_binding`, `reach_binding`, `reach_child_binding`, `found_binding`, `holds_protocol_binding`, `child_binding`, `next_generation`), with matching host callouts for WASM guests. Non-replaceable lookups (`reach`, `reach_child`) read only `actors`.
- Untyped `Table::resolve(&ActorPath)` checks `actors` first, then `bindings`, so both concrete paths (`.../baker:0`) and logical paths (`.../baker`) resolve cleanly.
- `Path<L>`, `ProtocolPath<L, P>`, `Child<D>`, `turn.to`, `turn.found`, `turn.watch`, and `turn.child` dispatch to the binding lookup whenever `REPLACEABLE` is `true`.
- `Declared::missing` / `Seat::reaching` and `HolderSet::rely_depends` / `hold_depends` read `TypeSegment::replaceable` and resolve through the binding table, recording `What::Relied` and `What::Holding` on the bound target's concrete `ActorId`.

### 5. No `PathTo` traversal through a replaceable ancestor

`PathTo` and `Rooted` require every ancestor `T::Parent` to implement `PathParent`, which holds only for `Top` and `ChildOf<Life = Permanent>`. A replaceable actor implements `PathTo` and `Rooted` itself — so `path::<Baker>(())`, `path::<WorldSim>(key)`, and `#[actor(depends(Baker))]` all work — while any descendant of a replaceable actor does not implement `PathTo` (`path::<Cache>(())` is a compile error) and is reached in O(1) from a live parent reference via `turn.child(actor_ref, &key)`.

## Consequences

- **Positive:** Supervised actors can stop, crash, be force-terminated, and respawn behind stable typed paths with zero proxy actors, zero consumer API changes, full WASM guest parity, and strict ADR-0008 concrete path permanence.
- **Positive:** `What::Bind` and `What::Unbind` provide a clean table primitive reusable by other parent-owned logical slots.
- **Negative:** Extending `section::Made`, `section::Segment`, `Refused::KeyTooLong`, and guest table callouts bumps `GUEST_ABI_HASH`, requiring guest WASM modules to rebuild against the updated ABI.
- **Neutral:** Children of a replaceable actor cannot be named with a static `Path<C>` from root; callers obtain a live `ActorRef<P>` (via `turn.found` or a message) and call `turn.child(parent_ref, &key)`.

## Alternatives considered

- **Deleting retired paths from `Made` and reusing concrete paths.** Violates ADR-0008: logs become ambiguous by path and external paths silently alias newcomers.
- **Routing through a permanent proxy actor per service.** Adds an extra mail hop on every message and forces every service protocol to be mirrored or forwarded by a shim.
- **Allowing `PathTo` to traverse through replaceable ancestors by dynamically walking bindings per segment.** Turns every typed path lookup into a multi-hop segment walk and makes a static path silently jump across distinct generations mid-flight.

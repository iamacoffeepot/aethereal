# ADR-0022: Topology: where actors may stand, and typed paths to them

- **Status:** Accepted
- **Date:** 2026-10-20

## Context

An actor's type declares what it handles: the kinds of mail it takes, the stages it subscribes to, the endings of the actors it watches, the answers to what it asks and to the jobs it runs (ADR-0013; ADR-0018; ADR-0020). It declares nothing of where actors stand. Any actor may spawn a child of any type (`Turn::spawn::<C>` has no bound), and the chassis may make a root of any type.

So nothing typed reaches an actor the asker did not make or was not handed. An actor comes to hold a reference in three ways (ADR-0008): it is handed one in mail, it is told the sender of mail, or it resolves a path and is answered with an `ErasedActorRef`. An erased reference casts at runtime only to a tuple protocol, and asking needs a named protocol, which only a typed `ActorRef<R>` converts to (ADR-0016: `ActorRef::protocol`; ADR-0017). So an actor cannot ask a root it was not handed: the renderer (ADR-0021) cannot be asked for a mesh. And reaching a child of another actor means writing its path out of names and casting what it resolves to.

Yet much of a program's tree is fixed by its types. A singleton root is the one actor of its type at its name, and a singleton beneath it is the one actor of its type there (ADR-0008). Its path, and so its id, follow from types alone; an instanced actor's follow from its types and keys.

The earlier engine declared placement on types, `Root` and `ChildOf<P>` (its ADR-0166), resolved singletons by type from a scope, `ctx.actor::<ComponentHost>().actor::<Camera>()` (its ADR-0098), declared a dependency on a root and refused a spawn before `init` when it was not live (its ADR-0230: `depends(R)`), and had a spawner declare the children it spawns (`#[actor(spawns(..))]`).

## Decision

### Where an actor may stand is declared on its type, once: `ChildOf`

```rust
impl ChildOf for Host   { type Parent = Top; }            // a root
impl ChildOf for Camera { type Parent = Host; }           // directly beneath a Host
impl ChildOf for Lens   { type Parent = Camera; }
impl ChildOf for Fib    { type Parent = Recursive; }      // a root, or beneath a Fib
impl ChildOf for Timer  { type Parent = Anywhere; }       // beneath any actor, or a root: a library's
```

- **`ChildOf` names the one place a type may stand, as its `Parent`:** `Top`, one type, `Recursive` (the top, or beneath its own type), or `Anywhere` (beneath any actor, or the top). A type declares it once, with its `Key`; a second `impl ChildOf` does not build. A type may be addressed with no more than it and its `Takes` (ADR-0059: a marker). An actor's `#[actor]` block writes it from its `parent = P` argument, `Top` when that is left out (ADR-0059).
- **A type stands beneath one type, or anywhere.** A type that may stand beneath either of two types declares `Anywhere`, or is two types. A choice of two spawner types cannot be checked where it is declared: the two impls that would admit each overlap when the two are one type, and Rust refuses them (E0119); an index to tell them apart has no call to be inferred at. A check made as a constant instead is not seen by `cargo check` or an editor, nor for a type no build makes. **This is a limit to revisit**, as `Recursive` and `Anywhere` at the top are: what the tests and benches need today.
- **`Root` is a type whose `Parent` is at the top: `Top`, `Recursive`, or `Anywhere`.** It is not declared: it follows from `ChildOf`. `Engine::add_root` and `add_root_from` build only for a `Root`. A root is a singleton or instanced like any other actor (ADR-0008), so a root keyed by `round` is `path::<A>(round)`: its key is its path's first.
- It says nothing of whether an actor is live. It is a permission, which spawning uses and reaching relies on.
- A guest's section carries it, as it carries the rest of its type's declaration (ADR-0015).
- **This departs from the earlier engine**, whose `ChildOf<P>` took the parent as a type parameter, so a type could declare it many times and no path could follow. Here the parent is an associated type, declared once, so a type has one path and the engine can fill it in (below).

### A turn spawns only what may stand beneath its actor's type

- `turn.spawn` and `turn.spawn_from` build only when **`C`'s `Parent` admits the spawning actor's type** (`C::Parent: PlacesBeneath<Me, C>`): the type itself, `C` itself for `Recursive`, or any type for `Anywhere`. The turn is typed by its actor, so the check is made at the call, against where `C` declares it stands: a spawn sends no mail. Where a type may stand is the one fact, and the spawn is checked against it.
- **A spawn builds only when `C` is in the spawner's `spawns`** (ADR-0059), the list of the types it spawns, found with `Lists`. The program walks `spawns` from each root as it is built, and checks that every type it reaches depends only on roots the program has.
- **`C` is named where the child goes**: `let unit: ActorRef<Unit> = turn.spawn(&7, config)?`, or the field the reference is kept in, or at the call when the reference is not kept, `turn.spawn::<Unit>(&7, config)`. **A child is named, not inferred**: `spawns` lists the types a spawner may make, and the call names which one, with nothing padded.
- A closing turn has no `spawn`: it spawns nothing.
- Each type's declaration holds who may spawn it, as its `Parent` says: no one for `Top`, anyone for `Anywhere`, its own type for `Recursive`, and the one type otherwise (`Spawner`). A guest's section holds it with the rest of the type's declaration, and a guest's host checks a guest's spawns against the child type's: a guest that spawns a child that does not stand beneath its spawner's type has broken its declaration, and its host fails the turn that did, as for a send past it (ADR-0013); a child of other code it asked for in a call out is not begun.
- So any actor may spawn a type that stands `Anywhere`, as any may hold one.

### A typed path: the actor named by its type, its ancestors filled in

```rust
path::<Renderer>(())                  // the root Renderer
path::<Lens>(())                      // the Lens beneath the Camera beneath the Host
path::<Squad>((3, Name("scout")))     // World, then Army 3, then Hud, then the Squad "scout"
path::<Banner>(3)                     // the Banner beneath Army 3: one key, alone
```

- **A path is named by its last type alone.** The engine fills in the rest from each type's `Parent`, up to a root: `path::<Lens>` is the path `Host`, `Camera`, `Lens`. It builds only when every type on the way has one type as its `Parent`, or `Top` at the root; a type that is `Recursive` or `Anywhere` has no one path, and is reached from a reference held (below). A path is at most as deep as any path (ADR-0008: 32 segments), and takes at most eight keys. **The refusal says why:** `ChildOf` carries `#[diagnostic::on_unimplemented]`, so `path::<Timer>` reads "`Anywhere` is not one actor type that declares where it stands", noting that a type that is `Recursive` or `Anywhere` has no one path and is reached from a reference held. It names the parent that is not one place, as the bound unmet is the parent's.
- **Its keys are its keyed segments' keys, root first, and nothing for a singleton.** One key is passed alone and several as a tuple; a path of singletons takes `()`. The path's type says what its keys are: a key missing, extra, of the wrong type, or in the wrong place does not build.
- **`path::<L>(keys)` answers a `Path<L>`**, which holds the path its names and keys spell: no id, as only the engine computes one (ADR-0008: `root_id`, `child_id`), and `path` runs in the actor's code, a guest's among it. The actor never handles an id or a seat.
- **`turn.to` and `watch` take a typed path wherever they take a reference**, several at once excepted: a send to many writes its bytes once for references, which need no lookup. Where the target is made (`turn.to`, ADR-0016) or the watch is asked, the table resolves the path, once for every send and ask that chains on the target, making its id as it does when it seats each actor, and **the actor there must match `L`'s [`KindKey`](ADR-0006)** (`Kind::KEY`: name-based for named non-generic actors, and state `KindId`-based for generic actors). Resolving by `KindKey` decouples cross-actor addressing from an actor's private state fields, so adding private fields or new handlers to a root never breaks pre-compiled guest modules whose wire messages did not change; protocol safety is enforced by frozen protocol reliances (`Relying`, ADR-0016, ADR-0054) checked at spawn time and in `turn.found` (below). An actor's own state serialization and hot-reload state migration (`take_over`, ADR-0054) still use exact state `KindId` (`Declared::id()`).
- **A typed path may be narrowed to a protocol `P` that `L` conforms to: `path::<L>(keys).protocol::<P>()` answers a `ProtocolPath<L, P>`.** `turn.to`, `watch`, and `turn.found` take a `ProtocolPath<L, P>` beside `Path<L>`, where `turn.found` answers `Option<ProtocolRef<P>>` (checking both `L::KEY` and `P::RELYING`). A narrowed path accepts only kinds listed by `P`, checked at compile time alongside `L`'s guard.
- A typed path names a place, not an actor that is live. Mail sent to one that holds no live actor is dropped, and an ask is answered `Unanswered::Ended`, as for a reference to an actor that has ended (ADR-0008, ADR-0017). A watch at one is shown the ending at once, `How::Earlier`.
- **The table answers a path in one read, `Table::reach(path, key)`:** the actor there and its seat when it is live and its declaration's `key()` equals `key`, and otherwise the place's id in `SeatNumber::NOWHERE`, a seat no actor sits in. Mail to that seat goes through the engine's way for mail to an actor that has gone, which drops it, answers a request `Ended`, and shows a watch the ending, so an empty place needs nothing of its own. A guest's table holds no other actor's type, so its host answers the read in one call out, the key check with it, and answers protocol reliance checks with `Table::keeps` (`aethereal_keeps`).

### What a turn may say at a typed path is checked at the call, and the path's root is a dependency

```rust
#[actor(depends(Renderer))]   // the types the actor reaches by typed path, whose roots are derived (ADR-0059)
impl Simulator { .. }

// in the Renderer's block: a request whose return type says what asking a Renderer for a mesh gets
#[request]
fn create_mesh(&mut self, create: CreateMesh, turn: &mut Turn<'_, Self>) -> Result<Meshed, Fault> { .. }

turn.to(path::<Renderer>(())).ask(&CreateMesh { .. }, &Made::Ground)?.ask(&CreateTexture { .. }, &Made::Sky)?;
turn.to(path::<Renderer>(())).send(&Release::Mesh(mesh))?;
```

- **An ask at a typed path reads its answer from the path's type `L`**: it says what it answers each kind it can be asked with `Carries<K>`, as a named protocol does (ADR-0016), which its `#[actor]` block writes from the return type of its request's handler (ADR-0059). An ask is answered with one kind, so it builds only when the asker handles that kind with the context it passes. A type carries only the kinds it can be asked, one by one, so no list of its kinds is kept beside `Handles`. A kind a type does not carry cannot be asked of it at a typed path.
- **An actor's type carries kinds, as a named protocol does (ADR-0016)**, for the asks made of it by its type. Named protocols are for asking any actor that handles a set of kinds, through a `ProtocolRef`.
- **A send at a typed path builds only when `L` handles `K`**, the counterpart of an ask. Both are checked at the call, as every send is (ADR-0059).
- **The dependency is declared once, as a type, and its root is derived.** `depends(T)` takes any actor type, and a typed path follows its `ChildOf` chain up to exactly one root type: `path::<Lens>(())` runs `Host`, then `Camera`, then `Lens`, so `depends(Lens)` has the root `Host`. `turn.to(path::<L>(keys))`, `watch` at one, and `turn.found(&path::<L>(keys))` build when `L`'s root is the root of something the actor depends on, and the diagnostic names it: "`Simulator` reaches `Lens` beneath `Host`, the root of nothing it depends on". A type's declaration holds its `depends`, which the spawn's check and the setup's check below read, and a guest's host checks a guest's sends at a path against it.
- **An actor is asked through a reference to it as at its typed path**, by the same rule: `turn.to(reference).ask(..)` on an `ActorRef<L>` builds when `L` carries `K` with one answer and the asker handles it. The rule is written once, on the asked type: `AnswersByType<K>` is the one kind `L` answers `K` with, read from its `Carries<K>`. Only where the ask goes differs, as a send's does: the reference proved its actor's type when it was made. So it names no place a spawn checks, needs no root in `depends`, and needs no root made before, and it reaches a type that stands `Anywhere` or `Recursive`, which has no path and is reached only from a reference held.

**A spawn is refused, before the child's `begin` runs, when a chain in its `depends` with no keyed segment holds no live actor matching its `KindKey` and frozen protocol reliances.**

- The refusal is `Refused::Missing(KindName)` when no live actor matching the segment's `KindKey` stands at the path, and `Refused::Incompatible(KindName)` when a live actor with matching `KindKey` stands there but its declaration does not keep every frozen reliance (`Relying`, ADR-0016, ADR-0054: `Declared::keeps_all`). Both name the path's type `L`.
- **What each dependency freezes:** a concrete `depends(L)` freezes `L::RELYING`, the target's public `#[tell]` and `#[request]` handlers (each message `KindId` and optional answer `KindId`); a narrowed `depends(L: P)` freezes only `P::RELYING`, proven at compile time via `L: Conforms<P>`, so unrelated handlers evolving or being removed on `L` never break callers narrowed to `P`. A narrowed `depends(L: P)` admits only `ProtocolPath<L, P>`, never un-narrowed `Path<L>`.
- It is checked for every chain with no keyed segment, as `Declared::missing` checks a path of singletons. Only a keyed actor could exist and may not: its place is filled and emptied as the program runs, so a chain with a keyed segment is not checked at the spawn. `turn.to` at a path into it stays allowed, and an empty place drops a tell and answers an ask as gone; `turn.found` answers `Option`, for code that needs to know.
- The check reads the child's `depends`, which covers its `begin`, every handler, and its `end`.
- **A root is checked as it is made** (`Engine::add_root`, beside its check of stages). So the chassis makes a root before any root that reaches it.
- **An actor counts as live for the children its own `begin` spawns**, though it is not yet in the table: a root whose `begin` spawns a helper that reaches it back is not refused.
- **When a child would be refused for both, `Unstaged` is the refusal**: stages are checked first.
- **The check covers one level.** A root whose `begin` spawns a child that reaches a root made later has that child refused, and its `begin` decides what that means; one that fails is refused with `Refused::Began` and its fault, not `Missing`.
- A path checked at a spawn may hold no live actor later, when its actor ends. Nothing about a send to it changes: it is dropped, and an ask answered `Ended`.
- **A host's first roots are also checked as the program is built.** `Engine::new` hands out a `Setup<S>`, whose `S` lists the roots made so far, `()` and then `(R, S)`; `Setup::add_root` makes one and adds it to the list, and `ready()` hands out the `Engine`, building only when the list holds the root of every type each root depends on, and of every type the walk from each root through `spawns` reaches, and each root is made after every singleton root type in its `depends` (ADR-0059). A path whose types cannot fit the program is a topology mismatch, and does not build. So a chassis whose root depends on one it lacks, or on one made after it, fails `cargo check`, and the error names the root missing. A root's `begin` may reach any root it depends on, by `turn.to` or by `found`, so the order covers both.
  - **The check is at `ready()`, not at each `add_root`**: a set's membership is proven through an index the compiler infers, which needs a type parameter of its own, and `add_root::<R>` names its root with a turbofish, which would have to name the index too (`add_root::<R, _>`). `ready` has no turbofish, so it carries the index.
  - **It proves that each root type is there, and the order of the singleton roots.** An instanced root type counts as there through its `add_roots` entry, as the list holds it as one entry whatever keys it makes it under. The order reads `depends`, a property of the type that covers its `begin`, every handler, and its `end` alike. A chain beneath a root with no keyed segment is checked at each spawn that depends on it, as above.
  - Each `add_root` changes the setup's type, so roots of one instanced type made in a loop are made by `add_roots`, one entry in the list for them all.
  - `ActorKey` gains `Keying`, `Singleton` or `Instanced`, `KEYED` as a type, which the check reads.
  - The check as each root is made stays, for a root made once the engine runs, a child spawned in a turn, and a guest's section, none of which a setup's types see.
- **Roots may be added between steps while the program runs**, as `add_root` allows today; the check reads the table as it stands, and nothing here needs the set of roots to be fixed.
- **An actor moved onto a newer blob of its kind (ADR-0009) is checked against the new blob's declaration** as a child of it would be, and the move is refused when that would be.
- The check reads the table a spawn's turn reads, as it reads which stages run (`Table::runs_stage`), through the read a send at a path makes, `Table::reach`: a place is live when it answers a seat. It is answered natively from the table and for a guest in a call out (ADR-0015). It runs for every child, whatever its code, as the check of stages does.
- **A guest's turn checks a child before it asks its host to begin it**, as it checks its stages, so no host refuses a guest's spawn for a path. `Refused::Missing` and `Refused::Incompatible` each cross the call out that answers a guest's spawn (`records::refusal`) as codes of their own, without the name, as `Unstaged` crosses without its stage. Nothing would read the name.
- **A type in a declaration's `depends` holds its `KindKey` and frozen `Relying` slice beside its name**, in a guest's section as natively, and each `section::Made` carries its validated `KindKey` (either `KindKey::name(&name)` or `KindKey::id(id)`), so spawn-time and lookup checks match `KindKey` plus protocol conformance rather than private state `KindId`.
- A guest's module that skipped the check makes an actor whose sends to a path that holds nothing are dropped, as for one whose actor ended; its host checks nothing more.

### `turn.parent()` and `turn.child`: reaching what is not static

- **A turn is typed by its actor's type**, `Turn<'_, Self, G>`, `Beginning<'_, Self>`, `Ending<'_, Self>` (ADR-0058, ADR-0059), so what a turn offers can be read from where its actor's type stands. A turn not typed by its actor would name no actor: nothing in a handler's signature would lead to its type's `Parent`. Every handler, `begin`, and `end` names `Self` in its turn, and a helper that takes a turn takes its actor's type as a parameter.
- **`turn.parent()`** is the actor directly above, inferred from `Self::Parent` (`Parented`): an `ActorRef<P>` when it is the one type `P`; an `Option<ActorRef<Self>>` when it is `Recursive`, none for a root; and an `Option<ErasedActorRef>` when it is `Anywhere`, none for a root, as which it stands beneath is a fact of the run. A root's type has no `parent()`: it does not build. **A `Recursive` type's parent is typed, not erased**: it is of its own type when it has one. It is the actor that spawned this one, live or not, as a reference is valid while it exists (ADR-0008): mail to one that has ended is dropped. `turn.to(turn.parent()).send(&mail)` sends to the parent where it is typed, and is checked as the program is built.
- **`turn.child(parent, &key)`** finds a child by its type beneath a reference held: `let unit: Option<ActorRef<Unit>> = turn.child(army, &7)`. It builds only when the child's `Parent` admits the parent's type: an `ActorRef<P>` whose type `C` may stand beneath, or an `ErasedActorRef` for a `C` that stands `Anywhere` (`ParentOf<C>`). The child's id is made from the parent's and the child's segment, and the answer is the reference when the table holds a live actor there of `C`'s kind, and nothing otherwise. `C` is named where the reference goes, or at the call, `turn.child::<Unit>(army, &7)`, as for a spawn. A turn looks beneath its own actor with `turn.me()`, an `ActorRef<Self>`: the turn is typed by its actor, so the reference to it is typed too. It names where its actor stands with `turn.path()`, the `ActorPath` the engine resolves it by and names its log lines by: what an actor hands out to say which actor it is, to a person or a tool, as a reference cannot be read back into a place.
- A child is found while it is live, whether or not its parent is: a child outlives its parent (ADR-0009).
- Both see what a resolve sees (ADR-0011): the table as the step began, and in a fused turn's run what that run stood up and ended (ADR-0013). A child this turn stood up is found, as `child::<C>` finds it. The same holds for a typed path.
- A guest reads each in one call out. For `turn.child` the host is handed the parent, the child's segment, and its kind, `Table::reach_child`, and answers with the child and its seat when one of the kind is live there, as `Table::reach` answers for a path. A child of the turn's own actor its host does not hold takes a second call, for the id to look it up among those the turn stood up. The host does not answer with the kind for the guest to compare: it compares, as it does for a path.

### `parent` and `child`: places named from where the sender stands

```rust
turn.to(parent()).send(&Pong { n })?;                 // an Anywhere type: whoever stands above, if it takes (Pong,)
turn.to(child::<Unit>(7)).send(&order)?;              // the Unit under 7 beneath the sender, if it made one
turn.to(child::<(Unit, Squad)>((7, 2))).send(&order)?; // the Squad under 2 beneath that Unit, if one is live there
```

- **`parent::<P>()` and `child::<D>(keys)` are targets a turn's `to` takes, named from where the sender stands**, as `path::<L>(keys)` is named from the root. Each is found when the target is made (ADR-0016) and checked by what it names, and a place that does not hold it is as an empty place: mail to it is dropped, as at a typed path.
- **`parent::<P>()` names the actor above by what it takes, a protocol `P`**, and builds only for a type that may stand `Anywhere`, whose parent's type is a fact of the run: the guest that stands beneath a host's actor cannot name the host's type at all. It reaches the parent when its type lists every kind of `P`, as `turn.cast::<P>` finds, and is checked at its call as a send through a protocol reference is: `K` is one of `P`'s kinds. A type that stands beneath one type, or its own, sends through `turn.parent()`, so each has one way to its parent. Nothing is checked at each send, and nothing stops the engine when the parent does not list the kinds: a parent that does not take `P` receives nothing, as a path whose actor is of another type.
- **`child::<D>(keys)` names a place beneath the sender by its types**: one type for a child of its own, or a tuple of up to eight for a place beneath one, each type of which must stand beneath the one before, and the first beneath the sender's (`PlacesBeneath`, `Descent`). Its keys are a typed path's: those of its keyed segments, `()` for none, a key alone for one, a tuple for several. A send to it is checked at its call as one to an actor of its last type `L` is, and needs nothing in `depends`, as it names a place beneath the sender. A child of the sender's own is found among the children it made, in this step or before, live or not, when it is of its type: a child an earlier turn of the step stood up is found, and a child just spawned is sent to through the reference `spawn` answers. A place deeper is found as a typed path is, the sender's path with its segments after it, live in the table as the step began, in one read. **It names the way down, where a typed path names only its last type** (above): the types between the sender and the last are not found from the last's `Parent`, as the sender is not a type a trait can stop at. One impl for a type whose parent is the sender's and another for one whose parent's chain reaches it overlap, and a tuple names the way down, checked a step at a time, as `path::<(Host, Camera, Lens)>` would have, which a path from the root does not need.

### References

**A fourth way to reach an actor, beside the three of ADR-0008, is a typed path, named by the type of its last segment.** It is not a reference the actor holds: the engine finds the actor there as each target is made of it (ADR-0016). It reaches the same actor a resolve of its path would, through the types that path is made of, which a resolve's cast cannot give (ADR-0016).

## Consequences

- An actor reaches a root, or any actor beneath it whose place its types and keys name, by its type alone, at any depth a path may have, with nothing handed down through configs, and asks it through the protocol it declares.
- A spawn that cannot reach a root it depends on is refused where it is asked, before any of the child's code runs, and names what is missing.
- A type's declaration holds where it may stand, who may spawn it, the types it spawns, and the types it depends on: the tree's shape, as types. What lists every declaration, so a tool can walk them, is left until a tool needs it: native declarations are constants of their types today, and a guest's are its section.
- **What it costs the code today:**
  - every type made as a root or spawned declares `ChildOf`: one line for each of the types behind today's ~120 `add_root` calls and 81 spawn sites;
  - every spawn names its child's type where its reference goes, or at the call.
  
  The change is mechanical, and a site that is missed does not build.
- A type a guest reaches at a typed path must build in the guest: its name, its declaration of where it stands, and the protocol it is asked through. A root whose host state lives in resources (ADR-0010) builds there. Whether a root whose handlers' code cannot build in a guest is reachable from one is left until a guest needs one.
- A child is sent to through `child::<D>(keys)` (above), never by name: there is no `To` (ADR-0013).
- A send at a typed path costs the table's resolve of it, which hashes each of its segments, and a read of its actor's kind; a spawn's check is one pass over a declaration it already reads for stages; `turn.child` and `turn.parent` are one table read.

## Alternatives considered

- **`add_root` answers an `ActorRef<A>`, and the chassis hands it to the roots that use it, in their configs.** Explicit, and needs nothing new. Every actor beneath a root that reaches it would be handed the reference through each config on the way down, and nothing would refuse a spawn whose root is missing.
- **The dependency read from each send at a typed path,** declared beside it as `Asks<Path<L>, K, C>` or `Tells<Path<L>, K>`. Each restates the target, kind, and context its call states, and cannot be derived from the body (ADR-0059); one list of root types says what the program must hold.
- **A protocol named for each actor asked at a typed path, `impl Asked for Renderer { type Protocol = Rendering; }`.** A type made only to say what the actor answers, which `Carries` on the actor's own type says beside its handler.
- **A capability: a protocol named with the name of the root that answers it.** Gave a guest something to name that holds no host state. A root's type and key name it, so its type is what to name, and `Root` checks at build time what a capability's name could not.
- **`ChildOf<P>` with the parent as a type parameter, declared once for each type a type may stand beneath, as the earlier engine did.** A type with several gives no path to fill in, and no typed parent; `Anywhere` as one `Parent` says the places, without the check, and the one declaration is what lets a path be named by its last type. It also let the parent's crate place a library's type beneath its own; here, the library says where its type may stand, `Anywhere` when any actor may hold one.
- **A tuple of types as a parent, `type Parent = (Army, Fort)`, any of which a type may stand beneath.** Not checkable where it is declared (above); kept as the first thing to revisit when a type needs it.
- **A path named by every type in it, `path::<(Host, Camera, Lens)>()`.** The tuple restates what the types' `Parent`s say.
- **Two verbs, `path` for a path of singletons and one with a suffix for a path with a key.** Rust does not choose a function by how many arguments it is given; one verb that takes `()` for no keys is the one way to name a path.
- **A key only on the last segment, with a keyed segment above it reached by `turn.child`.** An actor beneath an instanced one would need a reference to its parent held first, though its place is named by types and keys alone.
- **Paths by chaining, `root::<Host>().child::<Camera>()`.** One call per segment, for what the types already say.
- **The receiver named by a turbofish on the send, `ask_to::<Renderer>(..)`.** Rust has every type parameter named once one is, and the index a send's declaration is found at is inferred, so the call would be `ask_to::<Renderer, _, _, _, _>`. A typed path is the receiver as a value.
- **The receiver named by a turbofish on the target, `turn.to::<Renderer>(())`.** `to` would take keys where it takes a reference, and a path's keys may be any type, a key alone among them, so a reference passed to it would not say which type it reaches, and `turn.to(army)` would not infer. A verb of its own for a path, `turn.at::<Renderer>(())`, would be a second way to name what `turn.to(path::<Renderer>(()))` names.
- **Placement left undeclared, with the table's check of a child's kind alone.** Sound at runtime, but nothing at build time would say where an actor may stand, and no path could be checked or reached from types.
- **The set of roots as a type, so a path's actor is known to exist at build time.** Every chassis would build its engine from a typed list of roots, for a check the spawn already makes at boot.
- **Another name, `At`, `Site`, or `Spot`.** A path is a root segment and the child segments beneath it (ADR-0008); this is one, spelled with types where `ActorPath` is spelled with names, and both fold to the same id.

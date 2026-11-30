# ADR-0054: A running guest moves onto its kind's new code

- **Status:** Proposed
- **Date:** 2026-11-10

## Context

A program cannot change a guest's code while it runs. A screen, a tool, or a game rule written as a guest is changed by building the program again and starting it over, which loses everything its actors held. The owner wants a guest's behaviour to be changed live, by publishing new code for it, with no scripting language beside Rust: the module is the script.

What is already decided:

- **A library says which blob a kind is** (ADR-0009). A library is a root; it registers a namespace once, and the kinds named under it are its own. It moves a kind's **head** with the effect `What::Publish { kind, blob }`, refused for a blob that does not make the kind. Everyone else reads the heads as a view folded from `Publish` (ADR-0011), and an actor spawns with the head the view shows it.
- **Nothing moves a running actor** (ADR-0009). An actor stays on the blob it was made from, sees that a head moved in a turn of its own, and chooses whether and when to move. How it moves was left to a later ADR. ADR-0009 also rejected moving every running actor when its kind's blob changes, because an actor's code would then change under it at a moment it did not choose.
- **An actor is a kind, and its state crosses `Within`** (ADR-0009, ADR-0004). The engine can take any actor's state out by encoding it and put it back by decoding it, and does so for a child seated in another part (ADR-0015: a state taken out is a `Written`, its bytes and a pin on each blob it refers to, ADR-0014). Handles cross `Within` too, so a state taken out keeps its resources (ADR-0010).
- **Two kinds are the same kind when they have the same name and the same layout** (ADR-0006: `KindId`, `same_layout`). A layout ignores every name inside the schema.
- **A guest's module declares what it makes** in its section `aethereal.declared`: for each actor type, its name, its kind's id, its key, its config's kind, what it handles, and the root types it depends on (ADR-0015, ADR-0013: `Declared`; ADR-0059). The `guest!` macro writes the section. A guest runs a whole batch of turns in one call, and the call hands back where each turn ended and how the batch ended (ADR-0015).
- **ADR-0015 left open how the engine takes a guest actor's state out to replace its code.**
- **A program's roots are its list, and a running engine gains no root** (ADR-0008, ADR-0029). A guest loaded later is mail to a root the list stood up.
- **`Files` reads named namespaces by checked path** (ADR-0032: `Files`, `Namespace`, `FilePath`, `Load`). `Namespace` is an enum the engine fixes; each host's storage roots it: a directory natively, a URL relative to the page in a browser.
- **A tool is written in the crate it belongs to, and a program lists it** (ADR-0037: `Tool`, `Toolbox`). An actor's log is read with `actor_logs` (ADR-0044: `Log`).
- **Two actors of one kind can run different blobs at once**, and mail of a kind whose layout changed has another id, so it goes unhandled and is never read as something else (ADR-0009, ADR-0006).
- **A reference proves what it reaches when it is made** (ADR-0016: `ProtocolRef`, `turn.cast`; ADR-0058: `Sender::speaking`), **and it is sixteen bytes that copy freely,** in mail, in states, and in the contexts the engine keeps for requests (ADR-0017). A guest moved onto code that no longer handles a kind a reference to it was proven for leaves that reference proving what is not true: mail sent through it goes unhandled, and a request through it is answered `Unreadable` (ADR-0017).
- **A reference's layout names each kind with no parameters by its name** (ADR-0006, ADR-0016), so that a kind holding a reference to itself can be hashed. The layout therefore does not say which layout of a named kind the reference was proven for.
- **A native actor's kinds and protocols are the program's own.** They change only when the program is built again and started over, so what a native actor was proven to take holds for the life of the process.
- **A kind one guest module defines can be used by another module,** whose actors hold references proven for it and send it. A module published alone that changes such a kind leaves the other module's references proving what its new code does not take, and its senders writing a layout the new code does not read.
- **A guest is built where its agent works,** in a session's container (ADR-0057), and reaches the hub's store with `check_in` (ADR-0039: `check_in`). An engine reads `Code` on its own host, and nothing carried a stored module there.

## Decision

**A program's code is held by one stock root, `Library`. It reads guest modules through `Files` from a new namespace, `Code`, and publishes them in groups: the modules a program starts with, the modules a system ships, or the modules a `publish` names while the program runs. A publish moves the head of every kind its group makes. A protocol reference is proven where it is decoded, as where it is made, and each proof of a reference to a guest relies on the guest for what it proved, held by the actor that proved or decoded it until that actor ends. A publish is refused while a guest behind a head it moves is relied on, for a kind the group drops, by a live holder outside the group. Between steps, the guests behind the heads a publish moved move together or not at all. The group stays on its old code while a guest's new code does not keep what the guest is relied on for, while one of them answers that it moves later, and while mail, an answer, or an ask's context its new code does not read is still on its way to one of them. When it moves, each guest's old state is read by field name into a portable form of its new state, its new code builds itself from that, every reference the new state holds is checked against its target's new code, and every handle the old state held that nothing still holds is released. A move that fails leaves every guest of the group on its old code, untouched.**

```
publish { paths } ──> Library ── Files: Code/<path> for each ──> blobs ── load_code
  ── turn.publish(&publisher, &blobs) ── a guest it moves relied on, for a kind it drops, by a holder outside it? ──> Refused::Dependents
                                      └─> Publish { kind, blob } for each kind, under one number ──> heads view
between steps, the guests behind the heads that publish moved, as one group:
  relied on for a kind the new code does not keep? ──> parked
  upgrade(&self), each: any Later ──> look again after the next step
  mail, an answer, or an ask's context the new code does not read, on its way to one? ──> a step on the old code, look again
                                                                                         (past most_flush_steps: parked)
  each state taken out (Written, old schema) ──> new code: same layout? taken as is
                                               : else Portable<New> by field name, nested types too ──> take_over
    then every reference in each new state, checked as a cast is, against the code once the group has moved
    ├─> every one Ok, every reference passes: the group moves, each holder set is rebuilt, unheld handles are released
    └─> any Err: every state put back, the group parked
```

### Libraries

- **`Library` is a singleton root in a crate of its own, `aethereal-library`, and a program has one.** It reads through `Files` and serves tools, so it stands beside the capabilities, not in `aethereal-substrate`. It holds every kind's head and has no children. A program lists it after `Files`, with nothing to set:

  ```rust
  .root::<Files>()
  .root::<Library>()
  ```

- **The right to publish is a handle, `Publisher`, and only the chassis makes one.** It makes it once as the program starts and hands it to `Library` as it bootstraps, as it hands other roots their handles (ADR-0029, ADR-0010). `Publish` is asked with it for a group of blobs, `turn.publish(&self.publisher, &blobs)`, which answers the number the engine gives the publish or why it refused it, and the heads view is folded only from what it publishes. A group in which two modules make one kind is refused, `Refused::Twice`, since neither can be chosen over the other. The engine keeps no record of which actor is the library: the handle is the right, so no other actor changes which code a kind runs, and one program has one library because there is one handle.
- **As it begins, `Library` lists `Code` through `Files`, reads every module there, takes each in as code, and publishes them as one group.** A turn takes a blob in as code with `turn.load_code(&blob)`, which answers the kinds its types make. Natively `Files` lists the directory; in a browser it reads a manifest of the modules, written when the page is built (ADR-0032). The reads are mail, answered in later steps, so what keeps `Code` from being published stops the program as it starts, as a refused tool offer does (ADR-0037), logged as the library's naming the modules: two modules that make one kind, since neither can be chosen over the other, a module the guest host refuses (ADR-0015), and a listing or a read that fails. A program with no `Code` publishes nothing from it.
- **A system that owns guests ships their modules and registers them with `Library` by message,** as a tool is offered to its holder (ADR-0037). It builds them into its own code with `include_bytes!`, puts each as a blob, and asks `Defaults { modules }`, answered `Defaulted`. A default fills only a kind that has no head, and never replaces code that has one, whether `Code` made it or a publish since; `Defaulted::Taken` names the kinds it published and the kinds it kept. A publish moves every kind its modules make, so a default module that makes a kind with a head is kept whole: none of its kinds is published from it, and one with no head is left with none, logged as the library's. A library still publishing `Code` holds the ask until it has, so `Code` always comes first. The modules are taken all or none, as one group: one the guest host refuses, or two that make one kind, takes none. The program's own modules are then the code a program runs with nothing in `Code`, and a module in `Code` replaces one of them for a build.
- **While it runs, `Library` publishes the modules of `Code` a caller names, as one group, `PublishModules { paths }`,** answered `ModulesPublished`: each kind with the number of the publish, or why it was refused. What can be published is what `Code` holds, which no actor writes; the right to publish any other blob stays with the handle. The number is the one `turn.publish` answered: the engine's, under which the heads view folds the publish. The library keeps no count of its own.
- **`Namespace` gains `Code`:** read-only, the guest modules a program runs. Natively its root is a setting of `Files`, `code`, beside `assets`; in a browser it is fetched relative to the page, as `Assets` is. A module is built where `Code` points, or, for an engine the hub spawns, checked into the hub's store and placed in that engine's own `Code` by the hub (ADR-0040: `place_modules`), so a rebuild is a new file to publish.
- **A spawn names a library's kind and takes its head.** `turn.spawn_from` takes an `Origin`: `Origin::Head`, the head the view shows for the child's kind, refused with `Refused::NoHead` when the kind has none; or `Origin::Blob(&code)`, a blob the parent holds, for code no library publishes (tests, the chassis). It is not called `Source`, which is the resource a host brings mail in through (ADR-0010). A parent of a library's kind holds none of its code, so updating that kind is one `Publish` for every parent that makes it. A parent that names no type spawns by the kind's name under a protocol (ADR-0059: `turn.spawn_named`).

### A reference is proven where it is decoded

- **A `ProtocolRef<P>` decoded in the engine is checked against the actor table,** whether at `Actors`, from mail, or at `Within`, from a state or a context (ADR-0004). Its id and seat are read as every reference's are (ADR-0008), and then:
  - **Its target is live:** the target's declared type must keep every kind of `P`, with the answers `P` carries for it, read with the decoder's full kind ids, their layouts included, as a cast checks them (ADR-0016).
  - **The check fails:** the decode fails. The mail is unreadable to its receiver, as mail that does not read is, and a request is answered `Unreadable` (ADR-0017).
  - **Its target has ended:** it decodes as a reference to an ended actor, as any reference whose target has ended does (ADR-0008).
- **A decode of a reference to a guest records what the guest is relied on for,** with the decoding actor as its holder (below). A reference to a native actor records nothing, as no proof of one does.
- **Every decode is covered:** mail, a state read for `take_over`, and an ask's context as its answer arrives (ADR-0017). Each is a place a reference enters an actor that did not itself prove it.
- **For a guest receiver, its host proves the references in a message as it delivers it, before the handler runs.** A guest decodes its mail in its own memory, where its host does not see the decode. The host finds each reference by the kind's schema, which names each reference's protocol (ADR-0016), as the check of a moving guest's new state already finds them (below), so the guest makes no call out for each reference.
- **A proof at decode costs one lookup in the table for each reference,** and only for kinds that carry references. A kind of plain fields is decoded as before.
- **This is why a reference keys a named kind by its name in its layout and still cannot be taken for another layout of it** (ADR-0006). The name key keeps a kind that contains itself hashable, and the decode supplies the check of layout the key leaves out. A guest built with another layout of a named kind therefore cannot misread it: direct mail of the kind has another id, and a reference to an actor that takes it fails its proof where it is decoded.
- **A name still stands for one kind, and a namespace is never given to another** (ADR-0006). Nothing checks that as a module is put: the decode keeps a reference sound across layouts, and keeping a name to one kind is its author's.
- **A cast, a spawn by name, a decode, and the move check ask one question:** whether the target's type keeps each kind with the answers the proof allows (`kept_by`). A cast checks the answers as well as the kinds, as ADR-0016 says, and a spawn by name refuses with `Refused::Nonconforming` a head that fails the same check (ADR-0059).
- **A reference in flight can fail to decode, and that is accepted.** An actor proves a reference, mails it, and ends, and its reliances end with it. If the target then moves off the kind before the receiver decodes the mail, the decode fails and the mail is unreadable. No live actor ever holds a reference that lies. A delay before releasing an ended holder's reliances would not close the window, since mail can sit queued for many steps.

### What a running guest is relied on for

- **Every proof made at run time relies on its target, when the target is a guest, for what it proved, and the actor that made the proof holds the reliance.** The proofs are a cast (ADR-0016: `turn.cast`), a guard proving a sender (ADR-0058: `Sender::speaking`, and its guest host's `aethereal_sent_lists`), a spawn by name (ADR-0059: `turn.spawn_named`), and a decode (above). A **reliance** is a kind of the protocol and the answers the proof allows for it (ADR-0016: `Carries`). Its **holder** is the actor that proved or decoded the reference, native or guest. A native target never moves, so a proof against one records nothing.
- **On the target, each reliance carries a count of its live holders.** The target's entry in the table keeps its reliances, each with its count.
- **On the holder's seat, a set of the (target, reliance) pairs it holds.** A proof the holder has made before checks the holder's own set and writes nothing.
- **The table keeps a copy of each holder's set beside the holder's entry,** folded under the holder's id from a `What::Holding` asked beside each `Relied`, and let go of with the entry as the holder ends. A check that cannot reach the holder's seat reads it, as the step began, to name a holder: a move whose new code does not keep a reliance, and a publish's check of the holders in its group (below). It is an effect of its own, not a second record of `Relied`, so every view keeps one record of each effect.
- **A new reliance adds to the holder's set and emits `What::Relied`,** which increments the count on the target. A turn writes nothing to the table, so the increment is an effect, folded under the target's id once the step's turns are done.
- **A holder's end emits one `What::Unrelied` for each entry of its set,** folded under the target's id, as `Relied` is, so the two meet in one part of the sharded fold (ADR-0011). It decrements the count, and a count of zero releases the reliance. The end emits them with its closing turn, which every ending runs through, and a turn that fails keeps the reliances it took though it drops what else it asked, so its set and the counts never disagree.
- **A holder's set drops what it holds of targets that have ended, as it grows.** A target that ends lets go of its counts with its entry, but each holder's set keeps an entry for it, so a long-lived holder of many short-lived guests would grow without bound. Once the set has doubled in size since it was last pruned, the holder's own turn prunes it as it adds an entry: it looks up each entry's target in the table as the step began, as a cast reads any target, and drops each entry whose target has ended. A child the turn stood up, which the table does not hold yet, has not ended. Each target it drops is asked as a `What::Unholding`, folded under the holder's id, so the table's copy drops it too. The target's counts are left as they are: an ended target has no entry to count on. A pruning costs in proportion to the set and comes once per doubling, so each entry added pays a constant share, and a proof that finds itself held never prunes.
- **A moved guest's holder set is rebuilt** from the walk over its new state (below) and over each of its `Waiting` contexts that survives the move, read with the context schema its declaration carries: a reference it no longer holds decrements its target's count, and a new one increments it. A reference held only in a pending context stays in the set, so its reliance is not released while the guest still holds it.
- **The counts are exact at all times.** What a target keeps is bounded by its live holders, and what a holder keeps by twice what its last pruning kept; neither needs a setting, and the target's entry holds a count, not a set of its holders.
- **A proof made at build time writes none.** `reference.protocol()` needs the actor's type, which only the module that defines it names, and that module's guests move with it. `narrow` proves less than the reference it narrows, already relied on.

### Who a publish waits on

- **A group drops a kind when a type it replaces handled the kind and the type's new code does not,** or answers it with a kind the old code did not answer it with. The types a group replaces are those the running guests of its kinds run, as the table stood when the step began.
- **A publish is refused while a guest behind a head it moves is relied on, for a kind the group drops, by a live holder outside the group,** with `Refused::Dependents`, naming each such holder and the kinds. Such a holder holds a reference proven for that kind, in its state, in an answer's stored context, or in mail on its way, and no move of the group alone could prove it again. Every holder made its own proof, by a cast, a guard, a spawn, or a decode, so a holder that received the reference in mail is a holder like one that cast it. The check reads the table as the step began, with each count exact as the fold between steps left it: the holders inside the moving group, found in the table's copies of the sets of the group's own guests, are tallied against the target's count, so the check costs in proportion to the size of the group, and a count above the tally is a holder outside it. The table's copies of the holders' sets are scanned only to name the blocking holders, on a refusal. The remedy is a publish that names the holders' modules too, built against the new kinds. A module's own guests are always in its group, so a module whose guests no other module's actors rely on publishes alone. A native holder is never in a group: its kinds move only with a rebuild, so the group's new code keeps what a native relies on, or the publish is refused until the native ends.

### Moving a group

- **Every type a guest's module makes implements `Upgrades`, and `guest!` requires it,** so a guest that does not say how it moves does not build. A native actor does not implement it: a native kind's code is the program's own (ADR-0009: `Code::Linked`) and moves only with a rebuild.

  ```rust
  pub trait Upgrades: Actor + Portability {
      /// Asked between steps while this actor is behind its kind's head, with the rest of its group.
      fn upgrade(&self) -> Upgrade;

      /// Builds this version's state from the state the actor had. Called only when the layouts differ.
      fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
          Err(TakeOverError::Unwritten)
      }
  }

  pub enum Upgrade { Now, Later }
  ```

- **An actor is behind when the blob it runs is not its kind's head.** The engine knows both, so nothing is kept in the actor, and nothing is sent to it.
- **A publish's group is the running guests behind the heads it moved.** They move together, between steps, where the engine holds every part: a group's guests stand in many parts, and moving one before another would leave the moved one sending what the others' code does not read. A guest behind a head that a later publish moves again joins that publish's group, and moves to the head as it then stands, never to a version in between.
- **Between steps, the engine looks at each group that is behind, in order, and each check is a reason to stay:**
  1. **What each guest is relied on for.** Each guest's new code must keep each reliance on it (`kept_by`). A reliance on a kind the group drops whose holders are all guests of the group is left out: they move too, and the references they hold are checked as they move. Any other reliance a guest's new code does not keep, which a holder outside the group took since the publish was checked, parks the group, naming the guest, the kind, and the holder.
  2. **Asking.** Each guest is asked in a call of its own into its instance, which calls `upgrade`. It takes `&self`, so deciding changes nothing. One answer of `Later` holds the group, which is asked again after the next step.
  3. **Flushing.** Mail queued for a guest of the group of a kind its new code does not handle, or an answer a guest awaits of a kind its new code does not handle, would be dropped by the move, though the reference it came through proved it would be read. So would an ask a guest has in `Waiting` whose context the new code could not be handed with its answer: for each pending ask, the engine compares the context kind the old and the new declarations name for its answer, and the group waits when the new code has no handler for that answer, or when the context kind changed. The group waits, its old code takes them in the next step, and the engine looks again. Once every guest answers `Now`, those kinds are sent only by the group's own old code, so the wait ends unless the guests keep sending them to one another: a group that has waited `most_flush_steps` steps (a setting of the engine, 64 by default), on mail or on asks, is parked.
  4. **Moving.**
- **The engine takes each guest's state out at `Within`, as for a child seated in another part, with the schema of its kind as the old module declares it.** `aethereal.declared` gains each actor type's state schema, its names included (ADR-0004: `SchemaNodes`), which `Declared` reads.
- **The declaration of a handler for an answer names its context's kind id beside its answer kind, and carries the context's schema,** as the declaration carries the state's schema: in `Role::Answer` or beside it, and, for a guest, in `aethereal.declared`. An actor has at most one handler for each answer kind (ADR-0017), so the context kind is static and per handler, read from the declarations of the old and the new code, and `Asking` stores nothing new. The flush compares the context kinds, and the walk at a move reads each surviving `Waiting` context with its schema, beside the new state, to find the references and the handles it holds.
- **Each state goes into an instance of the new blob in its part,** made there if the part has none (ADR-0015). Its children stay where they stand, each on its own blob and its own kind's head.
- **When the old and new kinds have the same id, the state is taken in as it is.** Same name and same layout mean the same bytes (ADR-0006), so `take_over` is not called.
- **When the layouts differ, the new code is handed its portable form.** `#[derive(Portability)]` on the state type writes a struct with the same field names, each an `Option` of the field's type, and links the two through a trait. `Portable<T>` is an alias over that link, so inside an impl for `Hud`, `Portable<Self>` is the generated struct and its fields are plain field accesses. `Upgrades` requires `Portability`.

  ```rust
  pub trait Portability {
      type Form;
      fn read(old: &OldState<'_>) -> Result<Self::Form, TakeOverError>;   // by field name, with the old schema
  }

  pub type Portable<T> = <T as Portability>::Form;

  // what `#[derive(Portability)]` writes for v2's `Hud`
  pub struct PortableHud {
      pub save: Option<Save>,
      pub health: Option<f32>,
      pub show_cooldowns: Option<bool>,
  }

  impl Portability for Hud {
      type Form = PortableHud;
      fn read(old: &OldState<'_>) -> Result<PortableHud, TakeOverError> { .. }
  }

  // written by hand, in `impl Upgrades for Hud`
  fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
      let Some(save) = old.save else { return Err(TakeOverError::missing("save")) };
      let health = old.health.unwrap_or(100.0);

      Ok(Hud { save, health, show_cooldowns: old.show_cooldowns.unwrap_or(false) })
  }
  ```

  - **Each field is filled by name from the old state,** read with the old schema: a field the old state has, of the same layout, is `Some`. A field it lacks is `None`: it is new, and the code gives it a value or works it out from the others. A field the old state has that the new one lacks is dropped with the old state's bytes, and a reference in it with them.
  - **`Portability` is recursive.** A nested struct or enum is matched field by field, by name, as the state is: a field it has of the same layout is carried, and a field it lacks is new, given its value by `take_over` as a new field of the state is. Adding a field to a nested type takes only that value, and the rest of the nested value is carried.
  - **A field the old state has with another layout reads as `TakeOverError::Mismatch { field }`,** and a `take_over` that does not handle it fails the move with it. A default would quietly throw its value away.
  - **`take_over` can read the old value of a field the new state dropped, or one whose type changed, by name,** as a dynamic value typed by the old schema, since the new code does not have the old type. A rename stays an explicit decision, and its old value is not lost.
  - **Every field is an `Option`, with no required fields.** A required field could never be safely added or removed while an older version may still run; protobuf dropped `required` in proto3 for that reason. A field that must be present is checked in `take_over`, which can refuse.
  - The portable form is built by the schema walk of ADR-0007, without the old Rust type, so a version takes over from any earlier one, however many versions it skips, and an older version takes over from a newer one when a head is moved back. It is read within the engine's read limit, and the handles in it are the ones the `Written` holds.
- **The move releases every handle the old state held that neither the new state nor the guest's surviving `Waiting` contexts hold.** The walk that rebuilds the holder set collects the handles in each surviving context, read with its schema, and they are kept with the new state's. A handle in a dropped field, or one `take_over` did not carry over, is let go of as the guest moves, and its resource does not stay with the actor until it closes (ADR-0010).
- **A field whose layout differs only in the protocols of the references it holds is read, not refused as a `Mismatch`.** One declaration of a kind changes as the code changes, and one publish takes every module that uses it. A guest `InventoryScreen` that holds `model: ProtocolRef<Inventory>` keeps the same field in its code while `Inventory`'s kinds change, and the field's layout, which names them (ADR-0016), changes with them. Its portable form has the field's own type.
- **Every reference each guest of the group will hold is checked before the group moves.** Once a guest's new state is built, by `take_over` or taken in as it is, the engine finds each reference in it by its schema, which names the reference's protocol (ADR-0016), and checks it as a cast is checked, against its target's code once the group has moved. The author writes nothing for it. So is each reference in each of the guest's `Waiting` contexts that survives the move, read with the context's schema. A reference that fails the check fails the move, `TakeOverError::Unproven`, naming the field or the ask: the modules were built against kinds that disagree. The same walk rebuilds the guest's holder set as the group moves (above). A native actor never moves, so only guests' states are checked.
- **`take_over` runs in a call of its own into the new code's instance, as a `begin` does.** It takes no turn, so it logs nothing itself; the move's lines are logged as the actor's. **Each move logs the fields that were absent,** at `Info`: `moved to publish 12; absent: show_cooldowns`. A field that should never be absent showing there says something went wrong even where a default covered it.
- **The group moves only when every guest's `take_over` and every check of its references succeed.** `take_over`'s `Err`, a trap in it, an unwritten `take_over` for a changed layout, or a reference that fails its check puts every state taken out back into its old instance, and every guest of the group runs on its old code. The error is logged at `Error` as the guest's, with its reason. The group is **parked**: none of its guests is asked again until one of its heads moves again, since the same code would fail again against nearly the same states. The remedy is another publish.
- **Moving is not ending.** `end` is not run, and each guest's path, its watchers, and its references are unchanged. Every reliance a live holder holds is kept by the guest's new code, so a guest that moved still takes everything a live holder relies on it for.
- **A trap in `take_over` ends the new code's instance as a trap in a turn does** (ADR-0015): each actor already living in it ends, and the instance is dropped. The group stays on its old code, parked. **An actor of a dropped instance runs nothing more.** Its host numbers each instance it makes, and an actor runs only in the instance it lives in: when its part's instance of its code is gone, or is another made since, as a later move or spawn made it again, its later turns fail, and it runs no closing turn, as ADR-0015 holds of an actor whose instance a trap dropped.

### Moving between steps

A step's turns read what the engine holds as the step began, and its changes are folded once its turns are done (ADR-0011). A move is such a change, made where the engine already folds and seats.

- **The table learns each guest's new type as its group moves,** so every turn of a step reads each guest on one version of its code, and each batch runs wholly on one version. Nothing moves an actor during a turn or a batch, and nothing an actor does in a turn arranges a move.
- **Each guest's seat, which its part keeps and the plan reads between steps, takes its new type as it moves,** so the plan weighs its next turns by the code it now runs.
- **Fusing is unchanged.** Whether a send fuses depends on parts, seats, and lives, not on types (ADR-0013), so a moved guest fuses into and out of its part as any other.

### Seeing a publish

- **Each publish is numbered by the engine, once, as it is asked,** and the number is the heads' it moved: `turn.publish` answers with it, and `Publish` carries it into the heads view, which takes it as it folds and counts nothing itself. Every publish of a step is asked by the one actor that holds the publisher, so the number is the view's last as the step began, on by each publish asked before it in the step.
- **The heads view records what became of each group.** Each look between steps is folded into it: a group that moved counts on its publish, with the fields its guests' old states lacked; a group held by `Later`, by mail still on its way, or by an ask still waiting counts one more step, with the guest it waits for; a parked group records why, with the guest, the kind, and the holder that relies on it, or the guest whose `take_over` failed. A group is kept until it moves, or a later publish takes its guests. A turn reads it as the step began with `turn.moves()`, as it reads the log (ADR-0044).
- **`aethereal-library` serves two tools, and no other,** behind its `tools` feature. It serves no spawn tool: a guest is spawned by the actor that owns it, from its kind's head.
  - **`publish { paths }`** asks `Library` to publish the modules at `Code/<path>`, as one group, moving the heads of kinds other modules made before, and answers as soon as the library has: each module's hash, and each kind it makes with the number of the publish, or the holders and kinds that refused it. It has no wait: what became of the guests is read when it is wanted, with `upgrades`.
  - **`upgrades {}`** reads the heads view as the step began: each kind's head, with the number of the publish that made it, and each group that has not moved, waiting with the guest it waits for and how many steps, or parked with why. Read under the number a publish answered, it is that publish's record:

    ```
    publish 12 · ichor.ui.hud → 3f9a…, ichor.game.inventory → 81c2…
      waiting   39 guests   ichor.ui.hud:inventory answered Later, 3 steps
    publish 12 · moved 39 guests   absent: show_cooldowns (38)
    publish 13 · parked   ichor.ui.hud:party is relied on for ichor.ui.set_items by ichor.game.party; 5d07… does not handle it
    ```

- **Each move and each failure is in each guest's log,** tagged with the publish number, so `actor_logs` and the dev overlay's console show them as they happen (ADR-0044, ADR-0053).

## Consequences

- **A guest's behaviour can be changed while the program runs,** by building its modules and calling `publish`. Its guests keep their state and move together once each is ready, and `upgrades` says who moved, who the group waits for, and why a group parked.
- **No live actor holds a reference that lies.** A reference is proven where it is made and again wherever it is decoded, and a guest moves only onto code that keeps every kind a live holder relies on it for. A reference in mail whose holder has ended can fail its decode, and that mail is then unreadable, never misread.
- **A change to a kind is published with the modules of the live actors that rely on it.** A module whose guests no other module's actors rely on publishes alone, and a module that only links a changed kind is no dependent.
- **A group moves at the pace of its slowest guest.** One guest that answers `Later` holds the whole group, and a group whose guests keep mailing one another a kind they drop, or keep an ask waiting whose context the new code does not take, parks after `most_flush_steps`.
- **A move waits for the end of a step,** and moves wait for the thread between steps, where parts are not run side by side.
- **Each reliance costs a count on its target, an entry in each holder's seat, and its copy in the table,** written as the holder first proves it, and released as the holder ends or, once its target has ended, as the holder's set is next pruned, so what is kept is bounded by the live holders and, on each holder, by twice what its last pruning kept.
- **Each decode of a reference costs one lookup in the table,** paid only by kinds that carry references.
- **The browser chassis's guest host, when it comes, proves references at delivery too,** and needs no custom section read for kinds.
- **A program has one library** (ADR-0009). One library holds every kind's head, rather than a library for each namespace, each the only one that could publish its kinds, so no namespace is registered, and a program lists no module: what is in `Code` runs, and its systems' own modules run for the kinds `Code` does not make.
- **Nothing moves a running actor without asking it** (ADR-0009). Each guest of a group chooses whether it moves now, and none is moved during a turn or a batch. The engine asks between steps, so no actor watches the heads, and none can forget to.
- **This decides what ADR-0015 left open:** a guest's state is taken out to replace its code as it is taken out for another part, and put back when the move fails.
- **A native actor never moves.** A screen meant to change live is written as a guest. ichor's actors are native today; one of its screens changes live once it is a guest.
- **Every guest type writes `upgrade`,** a few lines when it has nothing to wait for. `take_over` is written only when a version changes the state's layout.
- **The declarations of replaced code are kept for the life of the process.** ADR-0015 names guest types by pointers never freed, and left a registry that frees them "until code is put again and again as a program runs". A publish now does that. A declaration is small beside the compiled code, which goes with the last blob of its bytes; whether the declarations a long session of publishing leaves behind need a registry is decided once they are measured.
- **`aethereal.declared` grows by each type's state schema and each answer handler's context kind and schema,** read once when a module is put.
- **`turn.spawn_from` takes an `Origin`,** and every caller names `Origin::Blob` or `Origin::Head`.
- **`Files` gains `Code`, and each host's settings gain its root.**
- **Two versions of one kind can run at once** while a group waits or is parked, and so can guests built with two layouts of one named kind. Mail between them is safe, as ADR-0009 already holds: a changed kind is another id, and a reference proven for one layout fails its proof where the other decodes it.

Follow-on work, in order. First, the code on main that this design undoes: #669's `aethereal.kinds` section and its definition-site statics, fat LTO for guests, `ProgramKinds`, and `Unfit::OtherLayout`. Then: a cast's check of each kind's answers beside the kind, `kept_by`, shared by the spawn by name; reliances kept per holder, with each count on the target, each holder's set on its seat, and `What::Unrelied` at a holder's end, in place of reliances that only grow; the proof of a `ProtocolRef<P>` at its decode, with its reliance, and a guest host's proof of a message's references at delivery; each answer handler's context kind and schema in its declaration; `turn.publish` over a group with `Refused::Dependents` from reliances, which #675 (open) sources from the kinds modules were built with and is switched to reliances; moving groups between steps, with the reliance check, the ask, and the flush, which waits on pending asks; the check of every reference in a moving guest's new state, with `TakeOverError::Unproven`, its holder set rebuilt from it, and the release of the handles nothing holds; a recursive `Portability`, and `take_over`'s read of an old field by name; `PublishModules` and `publish { paths }`; and `upgrades` by group.

## Alternatives considered

- **The engine moves every running actor of a kind when its head moves.** A publish reaches every actor at once. An actor's code would change under it at a moment it did not choose, which ADR-0009 rejected, and an actor in the middle of a save would be moved mid-save.
- **A message that the code changed, and `turn.upgrade()` when the actor is ready.** The actor then has to remember it owes a move, a second place to keep the same fact. Asking each guest of a group decides in one place, before anything runs.
- **Each guest moved alone, before a batch of its own,** on the worker that runs its part. Its mail would be handled in the step it was sent for. A group's guests stand in many parts: a guest moved before the others would send what their old code does not read, and the references it holds would be checked against code that had not moved.
- **A token handed with the message and spent to move.** A type checks that only an actor owed a move can move. The token must be kept in the actor's state, and Rust cannot forbid dropping it, so the engine would have to catch a dropped one; the engine already knows whether an actor is behind.
- **Moving an actor that does not answer.** A default would hide how each actor moves. `guest!` requires the answer, so every guest's behaviour is written down.
- **A typed copy of the previous state, `take_over(old: HudV1)`.** Checked fields, but every version carries a copy of the last one's type, a conversion is written for each pair of versions, and an actor that skipped a version cannot be read.
- **Carrying fields by name with no code.** Nothing to write. A renamed field would silently become its default, which papers over exactly the change that needs a decision.
- **Fields marked `#[new]`, the rest required.** A missing old field would then be an error, not a default. A mark could never come off while any older actor may run, the way `required` could never leave a protobuf message.
- **A field of another layout read as absent.** The move succeeds, and the field's real value is replaced by a default no one chose.
- **A failed `take_over` retried every step.** The same code fails again against nearly the same state, and the log fills with it.
- **A failed move ends the actor, or begins it again.** A bug in the new version would end actors that work on the old one, or lose their state with no one deciding to lose it; the engine does not keep a config to begin one again.
- **Moving the guests of a group that can move, and parking the rest.** Each guest moves as soon as it can. A guest that moved would send what one left behind does not read, and the references it holds would be checked against code that never moved.
- **Promises declared on the type, `#[actor(implements(P))]`,** checked where the module is built and kept in its declaration, with moves held to them. Nothing is written at run time. A guest would keep every protocol it ever declared, whether or not anything proved a reference for it, and a cast would need the declaration, which no native type writes.
- **Refusing a publish while guests of its kinds run on code it would break.** A kind that running guests use could then not change until they closed, and the code a fix needs would wait on the guests it is meant to move. The head moves; its guests stay behind until their new code takes what they are relied on for.
- **Kinds a guest defines kept to its module,** with modules talking only in kinds the program defines. No module would depend on another, and no publish would name more than one. Two modules could share a vocabulary only through a native one.
- **The parent spawns the new version in the old one's place, with the old one's state.** The new guest has a new identity, so every reference to the old one ends with it, and each holder must learn of the new one and prove it again. A group that moves keeps every guest's identity, so every reference to it stays.
- **The engine reading old mail as the new kind, by field name.** A proof would then mean that a guest takes something convertible to what it was proven for, and a field the new layout adds would hold a default no one chose.
- **An adapter actor that takes the old kinds and sends the new.** The references proven for the old kinds point at the guest, not at the adapter.
- **Reliances counted by the copies of a reference.** Each reliance would end with the last reference proven for it. A reference is `Copy`, and its copies travel in mail, states, and stored contexts, so knowing the last is gone means counting through all of them. Kept by holder, with each copy proven again where it is decoded, a reliance needs no count of copies: a copy in mail is held by whoever decodes it.
- **Reliances that only grow while a guest runs.** Nothing is released, so nothing is counted. A guest relied on once for a kind could not move off it while it ran, though every holder had ended, and a publish would be refused for dependents long gone.
- **Each module lists every kind it was built with, and a publish is refused while a module built with a kind the group drops has guests running.** A section of the module, `aethereal.kinds`, written by a static at each kind's definition and joined by the linker; guests linked with fat LTO so that the kinds of every crate they link reach the section; the kinds a module was built with taken as the section's together with every kind its `aethereal.declared` names; and a module built with another layout of a named kind the program holds refused as it is put, `Unfit::OtherLayout`, against the kinds gathered from the program's native types. A shared kinds crate puts every kind in every module that links it, so a module that never touches a changed kind is refused as a dependent. Fat LTO slows the rebuild in the live-reload loop. A generic kind, and a kind whose `Kind` is written by hand, write no static, and are missed.
- **References allowed to go stale.** The invariant is relaxed: a publish never waits on holders, and a reference whose target moved off its kind surfaces as `Unreadable` when it is used. Proving at decode and releasing reliances with their holders already remove the false dependents and the fossilized guests that motivate it; what stays blocked is only a kind a live holder relies on, which is exactly where staleness breaks something. It turns a refusal at the publish, naming the holder and the kind, into a failure at an arbitrary later moment. An ended reference differs: it names an actor that is gone, and never lies about what a live one takes. Once references can lie, no `ProtocolRef<P>` can be trusted to mean `P` (ADR-0016).
- **Moving a group while mail of a kind it drops is on its way to it.** The new code could not read it, though the reference it was sent through proved it would be.
- **An effect that registers the library, and `Publish` taken from the registered root alone.** The engine would remember one actor as special. A handle carries the right the way every other right is carried, and a program cannot make a second.
- **The engine reads `Code` and serves the tools itself.** No actor holds the right. The core would then do file I/O and name the tool machinery, and the tools must be actors anyway, so one would need the right regardless.
- **A library for each namespace, listing its modules,** as ADR-0009 had it. Ownership by namespace guards libraries in one program from one another, which one library cannot need, and every program would list its namespaces and modules, changing its settings for each new module.
- **A default that replaces what `Code` holds, or the first publish of a kind wins.** A system's module would then take a kind from the module the program was built with, or whichever was asked first would, and which code runs would depend on the order roots begin. A default fills only a kind with no head, and waits for `Code`.
- **Defaults listed in the library's settings, or handed it by the chassis.** Every program would list each system's modules where it lists the library. A system that owns guests knows its modules, so it asks for them as a toolbox offers its tools, and a program that lists the system has them.
- **A publish that waits for its guests to settle,** answering once its group has moved or parked, or when a wait ends. A call that waits either polls the heads view, looking again every few milliseconds, or needs the engine to raise an event as a group settles, which nothing else reads. What it would answer is already in the heads view, kept as each group is looked at, so it is there to query when it is wanted: `publish` answers at once, and `upgrades` reads the moves.
- **A `spawn` tool beside `publish`.** An agent could stand up a guest no actor owns, which nothing would end or reach by a typed path. A guest is spawned by the actor that owns it, from its kind's head.
- **A parent ships its children's code.** Updating a child means rebuilding or re-handing every parent that makes it. A library's head lets a parent name only the kind.
- **An engine that reads modules from the hub's store over its link.** How a blob crosses to another engine is not decided (ADR-0014), and an engine reads its own `Code` through `Files`, as it reads `Assets`, natively and in a browser. The hub places a stored module where that engine's `Files` reads it (ADR-0040).
- **A scripting language beside Rust.** A second language, runtime, and set of bindings, for what a module already does once it can be replaced live.

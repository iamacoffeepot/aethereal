# Bloomery ADR-0005: Programmable `#[agent]` Actors, `bloomery.agents` WASM Section & Colony Runtime

- **Status:** Accepted
- **Date:** 2026-12-31
- **Scope:** Bloomery (`aethereal-bloomery-derive`, `aethereal-bloomery-agent`, `aethereal-bloomery-agents`, `aethereal-bloomery-journal`, `aethereal-tools`, `aethereal-bloomery-acp`, `aethereal-chassis-bloomery`)
- **Depends on:** ADR-0001, ADR-0006, ADR-0008, ADR-0015, ADR-0017, ADR-0037, ADR-0054, ADR-0059, ADR-0062, ADR-0063, ADR-0068, ADR-0069, ADR-0070, ADR-0071, ADR-0075, ADR-0076, Bloomery ADR-0001, Bloomery ADR-0003

## 1. Context

Bloomery previously treated LLM sessions as passive chat threads orchestrated either manually or by a hardcoded DAG runner (`Swarm`). That model hits two fundamental walls:

1. **Every trigger wakes an LLM:** Simple mechanical reactions (filtering flaky build errors, debouncing rapid `HeadMoved` bursts, checking a GPU frame-time budget, validating skin weights) should execute as deterministic `0`-token Rust code and only wake an LLM cortex when judgment is genuinely needed.
2. **Rigid coordination graphs:** Hardcoded swarm topologies cannot let agents author new specialist archetypes, tailor their own reflexes, expose typed tools to peer agents, or coordinate organically across background work.

Aethereal already provides hot-reloadable WebAssembly guest actors compiled via Sabi (Bloomery ADR-0001), hierarchical actor addressing and supervision (`ActorPath`, ADR-0008; forced subtree termination `turn.terminate_child`, ADR-0075), opt-in `replaceable` logical bindings (`Generation<K>`, ADR-0076), and peer ACP sessions over the Journal (ADR-0070). Every agent in Bloomery is therefore a real, programmable, replaceable Rust actor wrapping a durable LLM session—reusing Aethereal's native actor tree rather than duplicating a parallel flat roster or bespoke address enum.

## 2. Decision

### 2.1 `#[agent(...)]`, Replaceable Actors (ADR-0076), `bloomery.agents` & `AgentSet`
Mirroring `#[stage(...)]` and `bloomery.stages` (Bloomery ADR-0003):
- `#[agent(...)]` lives directly inside the existing `aethereal-bloomery-derive` proc-macro crate (no additional proc-macro crate).
- `aethereal-bloomery-agent` defines the `Agent` trait, the inbound/outbound protocols (`AgentActor` and `AgentGuest`), colony vocabulary (`AgentMail`, `MailPayload`, `PatchProposal`, `PatchVerified`, `CompactionPolicy`, `TurnDone`, `AgentLifetime`, `AgentStatus`, `CodeSource`), and `agents!(...)`—reusing `ActorPath` from `aethereal-data`, `AgentId`, `AgentSessionId`, `HeadRef`, `ProjectId`, and `StageId` from `aethereal-bloomery-journal`, and `read_wasm_section` from `aethereal-bloomery-program`.
- **Replaceable by default (ADR-0076):** Every `#[agent]` actor opts into ADR-0076 `replaceable` mode (`#[actor(parent = Anywhere, key = ..., replaceable)]`, injected cleanly by `#[agent]` alongside `with(aethereal_bloomery_agent::agent)` and `spawns(AgentActor)`). Behind the scenes, Aethereal spawns each concrete actor life at a monotonic `Generation<K>` path (`.../human:0`, `.../human:1` for singletons; `.../default_agent:1.0`, `.../default_agent:1.1` for keyed agents) and maintains a parent-owned O(1) logical binding in `ActorTable` (`What::Bind` / `What::Unbind`). Every agent—including `HumanActor`—thus retains one stable logical `ActorPath` across crashes, restarts, and `Origin::Head` <-> `Origin::Locked` hot-swaps with zero manual spawn-slot counter rotation.
- Single-agent crates stack `#[agent(label = "Watchdog", on = [HeadMoved], prompt = "...")]` directly above `#[actor(...)]` on one unified `impl` block—automatically injecting `replaceable`, `with(aethereal_bloomery_agent::agent)`, and `spawns(AgentActor)`, generating `impl Agent`, and expanding `agents!(...)` (subsuming `aethereal_actor::guest!(...)`). Multi-agent crates pass `bundle = false` and write one crate-root `agents!(Watchdog, BuildMedic, DefaultAgent; helpers: ...);`.
- **Self-describing `bloomery.agents` WASM section:** Compiled agent `.wasm` modules embed a `bloomery.agents` WebAssembly custom section whose `AgentManifest` records each exported agent's `actor_kind`, `label`, `default_prompt`, subscribed event `KindKey`s (`on = [...]`), and compile-time source location metadata (`crate_name` / `crate_dir` and `source_file`, captured automatically by `#[agent]` via `env!("CARGO_PKG_NAME")` and `file!()`). The host cross-checks every declared agent against `aethereal.declared` (verifying `Declared::is_replaceable()` and discovering live offered tools via `aethereal-tools` `ToolSheet` / `ProtocolRef<Tooling>`)—eliminating hardcoded archetype-to-file lookup tables in both the host bridge and reactors.
- Deployed agent bundles live at Journal head `ACTIVE_AGENTS` (`agents/active`) as a content-addressed `AgentSet`:
```rust
#[kind(name = "bloomery.agent_set")]
pub struct AgentSet {
    pub bundles: BTreeMap<FixedStr<64>, Ref<Blob>>,
}
```
- General/prompt-only agents run the real compiled `DefaultAgent` `#[agent]` guest WASM actor (`crates/aethereal-bloomery-agents/src/default_agent.rs`, declared alongside `HumanActor` and `BuildMedic` in `aethereal_bloomery_agent::agents!`), which forwards `on_mail` directly to its LLM session and can be self-edited or specialized on a `codeBranch` at any time.

### 2.2 Real Aethereal Supervision Hierarchy & Uniform `ActorPath` Addressing
Aethereal's native actor tree *is* the Bloomery colony tree:
- **Parent-owned child spawning:** Top-level colony agents (including `HumanActor`) are spawned beneath the permanent colony supervisor actor, and any `#[agent]` actor spawns its own child `#[agent]` actors directly beneath itself via `spawns(AgentActor)` and `turn.spawn_named::<AgentActor>` / `turn.spawn_named_from::<AgentActor>`. Parent/child relationships, supervision depth, and cascading subtree teardown (`turn.terminate_child` per ADR-0075, or graceful child close) come directly from Aethereal's actor table rather than a duplicate host `AgentRoster` tree.
- **Upgrade vs. locked swap semantics (ADR-0076 §2, §5):**
  - **`Origin::Head` (`Library::PublishBytes`):** Upgrades live replaceable agents **in place** via `Upgrades::upgrade` and `Upgrades::take_over`—preserving the actor's concrete `ActorId`, durable Rust state, and every live child subtree beneath it untouched. If migration fails, the group stays parked on its previous code with zero disruption.
  - **`Origin::Locked` (branch preview on a `codeBranch`):** Stops or terminates the current concrete generation (auto-unbinding the logical slot and cleanly resetting ephemeral child generations beneath that concrete generation) and respawns the candidate `.wasm` at the same logical slot (`Generation<K>` incremented). Persistent children whose durable Journal records survive are re-reconciled beneath the new concrete parent generation. If staging, manifest validation, or `begin()` fails, the previous live actor remains intact (or the last-known-good blob immediately respawns at the same logical slot).
  - **Addressing across replaceable boundaries (ADR-0076 §5):** Because static `PathTo` does not traverse through a replaceable ancestor, callers address live agents either by logical `ActorPath` (resolved through `Table::resolve` for direct children of permanent parents and segment-by-segment binding resolution for deeper paths) or in O(1) beneath a held parent reference via `turn.child(parent_ref, &key)`.
- **Uniform `ActorPath` addressing (no flat `Recipient` enum):** Every colony message (`AgentMail`, `SendMail`, `HumanInbox` entries, and tool calls) addresses targets uniformly by typed `ActorPath`—retiring the flat `Recipient { Agent(AgentId), Human }` special case. `HumanActor` lives at its ordinary logical `ActorPath` beneath the colony root (e.g., `.../human`) and can spawn its own specialist sub-actors beneath itself (e.g., `.../human/patch-gate`, `.../human/triage`) addressed through the exact same `ActorPath` mechanism.
- **Concise LLM path rendering:** At LLM prompt and tool-schema boundaries, canonical `ActorPath` values render as compact colony-relative logical paths with the constant supervisor prefix and concrete generation suffixes stripped (e.g., `human`, `human/patch-gate`, `default_agent:1`, `default_agent:1/build_medic:2`), and parse back into typed `ActorPath` strictly at ingress—never using display labels for routing and never encoding internal IDs as ad-hoc strings.
- **Scoped role of `AgentId`:** `ActorPath` is the sole primary colony identity, hierarchy, and routing address. `AgentId` (`aethereal-bloomery-journal`) is strictly secondary durable metadata used for Journal ACP session timelines (`AgentSessionId`), `HeadRef::DeskAgent`, and Desk UI persistence/sorting—never for colony routing or parent/child supervision.

### 2.3 Standard `&mut Turn<'_, Self>` Session-Wrapping API & Event Subscriptions
Following `aethereal_bloomery_stage::stage` (Bloomery ADR-0003), `#[agent]` handlers take the standard Aethereal `&mut Turn<'_, Self>` (and `&mut Beginning<'_, Self>`) rather than inventing a parallel wrapper context. `with(aethereal_bloomery_agent::agent)` wires `AgentActor` inbound dispatch and the `AgentBus: AgentGuest` dependency automatically.

Every `#[agent]` actor is paired with one durable `AgentSessionId` driven by `AcpSessions` (ADR-0070) over the Journal. Ergonomic free helpers in `aethereal_bloomery_agent::agent` operate directly on `&mut Turn<'_, A>`:
- **Own LLM session & lifecycle control (actor-owned policy):**
  - `agent::prompt(turn, text)` / `agent::prompt_with(turn, prompt)` — appends `UserPrompted` to this agent's own ACP session (waking or queuing a cortex turn).
  - `agent::interrupt(turn)` — cancels the active LLM turn.
  - `agent::compact(turn)` / `agent::hibernate(turn)` — triggers transcript compaction or idles the ACP process while keeping the Rust actor resident at `0` tokens, letting each actor own its own compaction and idle policy rather than hardcoding a single host timer policy.
  - `agent::schedule_after(turn, delay_millis, token)` — schedules a delayed non-blocking self-wakeup for debouncing event bursts, periodic checks, or actor-owned idle/auto-archive countdowns at `0` tokens.
  - `agent::set_code_source(turn, source)` — switches this agent's live `#[agent]` code source (`CodeSource::Inherit` or `CodeSource::Branch(HeadRef)`).
- **Colony messaging & native child supervision:**
  - `agent::send_mail(turn, target_path, mail)` — sends async mail (`MailPayload::Message` or `MailPayload::PatchProposal(PatchProposal)` plus optional typed ADR-0063 data links) to any `ActorPath` in the colony (peer, parent, child, `.../human`, or `self`).
  - `agent::verify_patch(turn, request_id, sender, proposal)` — asks the host runtime (`AgentGuest::VerifyPatchProposal`) to execute pure host verification mechanics (cached or triggered Sabi `(head_tree, crate)` build, unified diff vs base, merge-cleanliness check, Sabi Cost/Attention evaluation, and `Patch` artifact staging) and return typed `PatchVerified` to the requesting reviewer actor via `on_patch_verified`.
  - Native `turn.spawn_named::<AgentActor>` / `turn.spawn_named_from::<AgentActor>` (wrapped by `agent::spawn_child`) spawns a child `#[agent]` directly beneath the caller in Aethereal's supervision tree, bounded by the host's hard `max_depth` safety ceiling.
  - `turn.close()` / `turn.terminate_child(child)` — graceful self-close or parent-owned cascading termination of a child subtree.
- **Subscribed `on = [...]` journal events delivered live:** Every event `KindKey` declared in `#[agent(on = [HeadMoved, BuildCompleted, ...])]` and embedded in `bloomery.agents` is actively subscribed by the colony bridge against `Journal` and delivered to matching live `#[agent]` actors as typed `0`-token event notifications—so watchers like `BuildMedic` react to real journal commits and builds without host-side bespoke event plumbing.
- **Optional lifecycle hooks on `Agent`** (all defaulted):
  - `on_mail(&mut self, mail: AgentMail, turn: &mut Turn<'_, Self>)` — handles incoming mail from any `ActorPath` (`DefaultAgent` forwards straight to `agent::prompt_with`).
  - `on_event(&mut self, event: AgentEvent, turn: &mut Turn<'_, Self>)` — handles subscribed `on = [...]` journal/stage events at `0` tokens; calls `agent::prompt` only if reasoning is needed.
  - `on_turn_done(&mut self, done: TurnDone, turn: &mut Turn<'_, Self>)` — fires when this agent's own LLM turn finishes, carrying `TurnOutcome`, `context_tokens`, and `context_limit_tokens` so Rust code can verify results, send a `PatchProposal` mail to a reviewer `ActorPath`, call `agent::compact` when crossing its compaction threshold, or arm an idle hibernation timer via `agent::schedule_after`.
  - `on_patch_verified(&mut self, verified: PatchVerified, turn: &mut Turn<'_, Self>)` — delivers the host's typed `PatchVerificationOutcome` (`Verified` or `CompileFailed`) back to any reviewer actor that called `agent::verify_patch`.
  - `on_timer(&mut self, token: TimerToken, turn: &mut Turn<'_, Self>)` — handles delayed self-wakeups (such as `DefaultAgent`'s actor-owned idle hibernation timer calling `agent::hibernate`).
  - `on_control(&mut self, control: AgentControl, turn: &mut Turn<'_, Self>)` — handles pause, resume, stop-turn, and archive directives.
- **Durable actor state vs. compacted transcript:** Because every `#[agent]` is a journaled Aethereal actor with `Upgrades::take_over`, its Rust struct fields (budgets, failure counters, inbox state, cached findings) persist across live upgrades, restarts, and LLM transcript compaction untouched.

### 2.4 Self-Messaging Semantics
Agents can message themselves along three non-blocking paths (blocking `ask(self)` is forbidden to prevent actor deadlock):
1. **Rust actor -> own LLM session:** `agent::prompt(turn, ...)` wakes the agent's own cortex from `on_event`, `on_timer`, or `on_turn_done` (bounded by the host safety circuit breaker).
2. **LLM session -> own Rust actor:** calling a session-local `#[tool]` (or `call_agent_tool` / `send_mail` targeting `self`) routes directly into the actor's `Tooling` handler or mailbox so the LLM can update its own durable Rust struct state or leave itself a deferred note.
3. **Rust actor -> own Rust actor:** standard Aethereal async `tell` or `agent::schedule_after(turn, delay_millis, token)` enqueues onto a subsequent turn with zero re-entrancy.

### 2.5 Actor Sovereignty: Session-Local vs. Colony-Shared `#[tool]`s & Minimal Host Toolset
Agents reuse the existing **`aethereal-tools`** infrastructure (`#[tools]` / `#[tool]`, `#[derive(ToolSpec)]`, `ToolSheet`, `ProtocolRef<Tooling>`)—zero new tool macro or schema engine. Stacking `#[agent(...)]`, `#[tools]`, and `#[actor(...)]` on one unified `impl` block exposes `tool_sheets()` and injects the `Tooling` handler automatically, offering tools split cleanly into two visibility tiers:
- **Session-local tools (default for unmarked `#[tool]` methods):** Partitioned automatically by `agent::offer_tools` into `session_tools`, projected directly into this agent's own ACP `ToolScope` via `Mcp::OfferScoped` (pointing straight at the live `#[agent]` actor's `Tooling` worker), and dynamically replaced on hot-reload; never exposed in peer `describe_agent` or callable via `call_agent_tool`.
  - **Outgoing colony actions belong to the actor:** Outgoing capabilities—such as `send_mail`, `send_patch`, `spawn_child`, `terminate_child`, `set_code_source`, and `set_compaction_policy`—are ordinary session-local `#[tool]` methods implemented in `DefaultAgent` (or any custom `#[agent]`) over `AgentGuest` and native `Turn` APIs, guarded by `Caller` authorization (`Caller::Owner`, `own_scope`, or `parent_scope`). An agent author can inspect, restrict, rate-limit, wrap, or disable its own LLM's ability to send mail, propose patches, spawn children, or tune compaction/idle timers purely in Rust without modifying host code.
- **Colony-shared tools (`#[agent(shared)]` -> `Agent::SHARED_TOOLS`):** Partitioned automatically by `agent::offer_tools` into `colony_tools` and exposed to colony peers through `describe_agent` and `call_agent_tool` (still carrying unforgeable `Caller` identity for fine-grained guards).
- **Rust actors** invoke agent handlers with full static typing via `turn.to(...).ask(...)` or `Tooling`; pure Rust handlers execute at `0` LLM tokens.
- **Minimal fixed host discovery & RPC toolset:** Because outgoing `send_mail` and `spawn_child` live as session-local actor `#[tool]`s rather than host shortcuts, the fixed host colony toolset projected through `AcpSessions` / `Mcp` (ADR-0070) shrinks to strictly three read/dispatch primitives (mirroring `list_stage_tools` / `call_stage_tool`):
  - `list_agents`: discover live agents in scope by logical `ActorPath` (filtering by parent path prefix or optional typed archetype `KindName`).
  - `describe_agent`: inspect one agent by logical `ActorPath` (defaulting to `self`) and retrieve its live `crate_name`, `source_file`, `code_source`, status, and colony-shared `ToolSheet`s.
  - `call_agent_tool`: invoke any offered colony-shared `Tooling` tool on a target `ActorPath` (including `self`) and receive its structured result.

### 2.6 Lifetime, Provider Lock & Actor-Owned Compaction / Idle Policy
- **`AgentLifetime::Persistent` vs. `AgentLifetime::Ephemeral`:**
  - Persistent agents remain in the colony tree, stay subscribed to `on = [...]` events, and restore cleanly on boot under their stable logical `ActorPath`.
  - Ephemeral agents (the default for agent-spawned one-off workers) transition to `Done` on completion and enter an auto-archive countdown (`auto_archive_seconds` in Settings, e.g. `5m`, `15m`, `1h`, or `Manual`). Selecting/viewing a `Done` ephemeral agent **resets and holds its timer** until released; users can promote any ephemeral agent to `Persistent` (`Keep`).
- **Provider locked at creation:** Each agent binds its LLM provider (e.g. Claude, Gemini) at creation and keeps it for its lifetime (avoiding cross-provider transcript migration). Users change only **Model** and **Effort** within that provider.
- **Actor-owned policy beneath host ceilings:** Default per-`(provider, model)` `CompactionPolicy` thresholds (`compact_after_tokens`, `idle_hibernate_seconds`, `compact_before_hibernate`) are delivered to each live `#[agent]` actor on `AgentIdentity` (and refreshed on settings/model changes), while `TurnDone` carries `context_tokens` and `context_limit_tokens`. `DefaultAgent::on_turn_done` and `DefaultAgent::on_timer` decide in Rust when to invoke `agent::compact`, `agent::schedule_after`, and `agent::hibernate` (with runtime overrides via session-local `set_compaction_policy`), while `AgentBridge` executes those intents and enforces only hard runaway ceilings (`max_depth` and `CircuitBreaker`).

### 2.7 Nearest-Ancestor `codeBranch` Inheritance & Monotonic Promotion
Each agent has two distinct branch concepts:
- **App working branch (`OwnedBranch`, Bloomery ADR-0001):** Isolated branch for edits to the user's application or repository.
- **Agent code source (`CodeSource::Inherit` | `CodeSource::Branch(HeadRef)`):** Isolated `codeBranch` holding local overrides to `#[agent]` Rust code.
  - **Inheritance rule:** An agent with `CodeSource::Inherit` inherits the `codeBranch` of its **nearest persistent ancestor** in the `ActorPath` supervision chain that has `CodeSource::Branch(_)`, or `engine/main` if none does. Ephemeral agents strictly inherit and never start nested `codeBranch` chains.
  - **Zero-duplication compilation:** Because Sabi build outputs are content-addressed by `(tree_hash, crate)` digest (Bloomery ADR-0001), all agents sharing an ancestor's `codeBranch` (or `engine/main`) compile once and share one `.wasm` blob.
  - **Monotonic promotion invariant:** Promoting a `codeBranch` **always** targets the **nearest code-owning ancestor** (or sends a typed `Patch` mail to `HumanActor`'s `ActorPath` targeting `engine/main` if no ancestor owns a `codeBranch`), then resets the child to `CodeSource::Inherit`. Skipping over a code-owning parent straight to `engine/main` is forbidden because it would cause grandchildren to regress onto the parent's stale branch.

### 2.8 Hard Host Safety Ceilings, Cascades & Failure Isolation
While actors own their internal coordination and lifecycle policies, the host enforces hard safety ceilings:
- **Self-edit compile failure rollback:** If an agent edits its own `#[agent]` file on its `codeBranch` and Sabi compilation or `bloomery.agents` / `aethereal.declared` validation fails, the host keeps the **last-known-good `.wasm`** intact, transitions the agent to `Error`, and sends a typed `CompileError` mail to `HumanActor`'s `ActorPath` without affecting siblings or parents.
- **Spawn depth guardrail (`max_depth`):** Configurable maximum supervision depth (default `4`, well within `ActorPath::MAX_DEPTH = 32`) prevents runaway recursive spawning.
- **Autonomous turn circuit breaker:** Consecutive autonomous agent-to-agent turns without human input are bounded by a configurable hard cap; hitting the cap pauses the participating subtree and sends a `CircuitBreaker` mail to `HumanActor`'s `ActorPath`.
- **Native subtree cascades:**
  - **Pause / Stop** on a parent cascades to active descendants (emergency brake for a subtree).
  - **A pause is the colony's to lift.** It stands until the agent is resumed, woken, or archived: what the agent reports of work it did before the pause reached it does not replace `Paused`, and an actor that comes to stand at a paused agent's path (a first spawn, a new generation, a nested child) is told of the pause, since a control sent while no actor stood there reached nobody.
  - **Force teardown / Archive** uses Aethereal's parent-owned supervision tree (`turn.terminate_child` for hard teardown, cascading `AgentControl::Archive` for graceful archival), archiving a persistent parent and its subtree together (restoring unarchives cleanly, or individual children can be restored as persistent agents).

### 2.9 Self-Editing `#[agent]` Loop
Every spawned chat agent executes as a real compiled, replaceable `#[agent]` guest WASM actor wrapping its durable ACP session, giving agents a closed-loop path to evolve their own Rust reflexes and offered tools safely:
- **Real compiled `DefaultAgent` baseline:** Fresh chat agents start on the editable `DefaultAgent` actor in `crates/aethereal-bloomery-agents/src/default_agent.rs`, compiled and exported alongside `HumanActor` and `BuildMedic` via `aethereal_bloomery_agent::agents!` into the bundled `aethereal-bloomery-agents` guest `.wasm` module. There is no special-case non-WASM chat wrapper path to outgrow before self-editing begins.
- **Manifest-driven self-identity prompt injection:** Every ACP session receives a structured context header populated directly from the agent's live `ActorPath`, effective `codeBranch`, and the `crate_dir` / `source_file` embedded in its `bloomery.agents` `AgentManifest`:
  ```text
  [Self: path=<colony-relative-path>, parent=<parent-path>, crate=<crate_name>, file=<source_file>, code_source=<code_source>, branch=<branch>]
  ```
  This grounds any built-in or user-authored agent in its exact Rust crate, source file, logical path, and working/`codeBranch` with zero hardcoded path tables or exploratory filesystem scans.
- **Pure `build` program keyed by `(tree_hash, crate)` in `Journal`:** A general `build` program (`bloomery.build.build`) applies optional inline edits, commits onto the agent's owned branch, and queries `BuildView` (`BuildQuery::CompletedForTree`) for an existing passing `(tree_hash, crate)` build—returning an instant `cached: true` hit in `0`ms (including after branch reverts) without re-emitting `BuildRequested`, or compiling via Sabi when absent.
- **Actor-owned `SetCodeSource` & reactive `(tree_hash, crate)` hot-reload:** Every `#[agent]` owns its own code-source control through `AgentGuest::SetCodeSource { source: CodeSource }` (`Inherit` or `Branch(HeadRef)`) and receives authoritative `AgentIdentity { path, own_scope, supervision }` over `AgentActor`:
  - `DefaultAgent` exposes session-local `#[tool]` methods (`set_code_source`, `send_mail`, `spawn_child`, `terminate_child`) projected directly into its own ACP `ToolScope` via `OfferScoped`, enforcing a defense-in-depth `Caller` guard in Rust (`Caller::Owner`, `own_scope`, or `parent_scope` only; peer scopes refused).
  - The colony runtime spawns replaceable `#[agent]` WASM instances on `Origin::Head` for `CodeSource::Inherit` when agents are created or `ACTIVE_AGENTS` publishes (upgrading in place without disturbing children), and watches `Journal` (`HeadMoved`, `BuildRequested`, `BuildCompleted`) plus `AgentBusEvent::CodeSourceChanged` to reactively validate `bloomery.agents`, stage via `Library::StageBytes`, and swap `Origin::Locked` generations at the same logical `ActorPath` per `(tree_hash, crate)`—covering branch advances, reverts, and switches back to `Inherit` without touching `engine/main` or `ACTIVE_AGENTS`.
  - On manifest validation failure, staging refusal, or `begin()` failure, the previous live `.wasm` actor remains intact (or the last-known-good blob respawns at the same logical slot) and the diagnostic is logged.
  - Once verified on its `codeBranch`, the agent promotes upstream by sending a typed `Patch` mail to its nearest code-owning ancestor or to `HumanActor`'s `ActorPath` (Bloomery ADR-0006), preserving the monotonic promotion invariant (Section 2.7).

## 3. Consequences

- Mechanical watchers, debouncers, and verifiers run at `0` LLM tokens as hot-reloadable replaceable Rust actors and wake an LLM only when needed.
- Reusing Aethereal's native `ActorPath` hierarchy, ADR-0076 `replaceable` bindings, and ADR-0075 `terminate_child` eliminates duplicate flat `Recipient` enums, manual `next_spawn_slot` rotation, and parallel host `AgentRoster` tree bookkeeping.
- Putting outgoing `send_mail`, `spawn_child`, and `set_code_source` on session-local actor `#[tool]`s respects actor sovereignty: agents can tailor or gate their own capabilities in Rust while the host provides only minimal discovery/dispatch (`list_agents`, `describe_agent`, `call_agent_tool`) and hard safety ceilings.
- Embedding source crate/file metadata in `bloomery.agents` `AgentManifest` and actively routing subscribed `on = [...]` journal events makes user-authored agent crates true first-class peers of built-in starter agents.
- Nearest-ancestor `codeBranch` inheritance eliminates "fork vs. template vs. version" configuration sprawl while guaranteeing monotonic, regression-free promotion.
- Because `#[agent]` uses standard `&mut Turn<'_, Self>`, agent actors compose naturally with all existing Aethereal actors, timers, and services.

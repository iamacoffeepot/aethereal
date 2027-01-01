# Bloomery ADR-0005: Programmable `#[agent]` Actors, `bloomery.agents` WASM Section & Colony Runtime

- **Status:** Accepted
- **Date:** 2026-12-30
- **Scope:** Bloomery (`aethereal-bloomery-derive`, `aethereal-bloomery-agent`, `aethereal-bloomery-journal`, `aethereal-tools`, `aethereal-bloomery-acp`, `aethereal-chassis-bloomery`)
- **Depends on:** ADR-0001, ADR-0006, ADR-0015, ADR-0017, ADR-0037, ADR-0054, ADR-0059, ADR-0062, ADR-0063, ADR-0068, ADR-0069, ADR-0070, ADR-0071, Bloomery ADR-0001, Bloomery ADR-0003

## 1. Context

Bloomery previously treated LLM sessions as passive chat threads orchestrated either manually or by a hardcoded DAG runner (`Swarm`). That model hits two fundamental walls:

1. **Every trigger wakes an LLM:** Simple mechanical reactions (filtering flaky build errors, debouncing rapid `HeadMoved` bursts, checking a GPU frame-time budget, validating skin weights) should execute as deterministic `0`-token Rust code and only wake an LLM cortex when judgment is genuinely needed.
2. **Rigid coordination graphs:** Hardcoded swarm topologies cannot let agents author new specialist archetypes, tailor their own reflexes, expose typed tools to peer agents, or coordinate organically across background work.

Because Aethereal already compiles hot-reloadable WebAssembly guest actors via Sabi (Bloomery ADR-0001) and runs peer ACP sessions against the Journal (ADR-0070), every agent in Bloomery can itself be a real, programmable Rust actor wrapping a durable LLM session.

## 2. Decision

### 2.1 `#[agent(...)]`, `bloomery.agents` WASM Section & `AgentSet`
Mirroring `#[stage(...)]` and `bloomery.stages` (Bloomery ADR-0003):
- `#[agent(...)]` lives directly inside the existing `aethereal-bloomery-derive` proc-macro crate (no additional proc-macro crate).
- `aethereal-bloomery-agent` defines the `Agent` trait, the inbound/outbound protocols (`AgentActor` and `AgentGuest`), colony vocabulary (`Recipient`, `AgentMail`, `TurnDone`, `AgentLifetime`, `AgentStatus`), and `agents!(...)`—reusing `AgentId`, `AgentSessionId`, `HeadRef`, `ProjectId`, and `StageId` directly from `aethereal-bloomery-journal` and `read_wasm_section` from `aethereal-bloomery-program`.
- Single-agent crates stack `#[agent(label = "Watchdog", on = [HeadMoved], prompt = "...")]` directly above `#[actor(...)]` on one unified `impl` block—automatically injecting `with(aethereal_bloomery_agent::agent)`, generating `impl Agent`, and expanding `agents!(...)` (subsuming `aethereal_actor::guest!(...)`). Multi-agent crates pass `bundle = false` and write one crate-root `agents!(Watchdog, BuildMedic; helpers: ...);`.
- Compiled agent `.wasm` modules embed a `bloomery.agents` WebAssembly custom section listing exported agent archetypes, labels, subscribed event `KindKey`s, and default prompt metadata. The host cross-checks every declared agent against `aethereal.declared` (and discovers live offered tools via `aethereal-tools` `ToolSheet` / `ProtocolRef<Tooling>`).
- Deployed agent bundles live at Journal head `ACTIVE_AGENTS` (`agents/active`) as a content-addressed `AgentSet`:
```rust
#[kind(name = "bloomery.agent_set")]
pub struct AgentSet {
    pub bundles: BTreeMap<FixedStr<64>, Ref<Blob>>,
}
```
- General/prompt-only agents run the real compiled `DefaultAgent` `#[agent]` guest WASM actor (`crates/aethereal-bloomery-agents/src/default_agent.rs`, declared alongside `HumanActor` and `BuildMedic` in `aethereal_bloomery_agent::agents!`), which forwards `on_mail` directly to its LLM session and can be self-edited or specialized on a `codeBranch` at any time.

### 2.2 Standard `&mut Turn<'_, Self>` Session-Wrapping API (No Custom Context Wrapper)
Following `aethereal_bloomery_stage::stage` (Bloomery ADR-0003), `#[agent]` handlers take the standard Aethereal `&mut Turn<'_, Self>` (and `&mut Beginning<'_, Self>`) rather than inventing a parallel wrapper context. `with(aethereal_bloomery_agent::agent)` wires `AgentActor` inbound dispatch and the `AgentBus: AgentGuest` dependency automatically.

Every `#[agent]` actor is paired with one durable `AgentSessionId` driven by `AcpSessions` (ADR-0070) over the Journal. Ergonomic free helpers in `aethereal_bloomery_agent::agent` operate directly on `&mut Turn<'_, A>`:
- **Own LLM session control:**
  - `agent::prompt(turn, text)` / `agent::prompt_with(turn, prompt)` — appends `UserPrompted` to this agent's own ACP session (waking or queuing a cortex turn).
  - `agent::interrupt(turn)` — cancels the active LLM turn.
  - `agent::compact(turn)` / `agent::hibernate(turn)` — triggers transcript compaction or idles the ACP process while keeping the Rust actor resident at `0` tokens.
- **Colony messaging & supervision:**
  - `agent::send_mail(turn, recipient, mail)` — sends async mail (`Recipient::Agent(AgentId)` or `Recipient::Human`) with optional typed data links (`Patch`, `Ref<Blob>`, etc.).
  - `agent::spawn(turn, spec)` — spawns a child agent (`AgentLifetime::Ephemeral` or `AgentLifetime::Persistent`), bounded by `max_depth`.
  - `agent::schedule_after(turn, delay_millis, token)` — schedules a delayed non-blocking self-wakeup for debouncing event bursts or periodic checks at `0` tokens.
- **Optional lifecycle hooks on `Agent`** (all defaulted):
  - `on_mail(&mut self, mail: AgentMail, turn: &mut Turn<'_, Self>)` — handles incoming mail from `Human` (Chat) or another agent (`DefaultAgent` forwards straight to `agent::prompt`).
  - `on_event(&mut self, event: E, turn: &mut Turn<'_, Self>)` — handles subscribed journal/stage events at `0` tokens; calls `agent::prompt` only if reasoning is needed.
  - `on_turn_done(&mut self, done: TurnDone, turn: &mut Turn<'_, Self>)` — fires when this agent's own LLM turn finishes, letting Rust code verify results, forward a `Patch` to `Human`, or kick off a follow-up step.
  - `on_timer(&mut self, token: TimerToken, turn: &mut Turn<'_, Self>)` — handles delayed self-wakeups.
- **Durable actor state vs. compacted transcript:** Because every `#[agent]` is a journaled Aethereal actor, its Rust struct fields (budgets, failure counters, cached findings) persist across restarts and LLM transcript compaction untouched.

### 2.3 Self-Messaging Semantics
Agents can message themselves along three non-blocking paths (blocking `ask(self)` is forbidden to prevent actor deadlock):
1. **Rust actor -> own LLM session:** `agent::prompt(turn, ...)` wakes the agent's own cortex from `on_event`, `on_timer`, or `on_turn_done` (bounded by the turn circuit breaker).
2. **LLM session -> own Rust actor:** calling `call_agent_tool(self, ...)` or `send_mail(self, ...)` routes back through `AgentBus` into the actor's mailbox so the LLM can update its own durable Rust struct state or leave itself a deferred note.
3. **Rust actor -> own Rust actor:** standard Aethereal async `tell` or `agent::schedule_after(turn, delay_millis, token)` enqueues onto a subsequent turn with zero re-entrancy.

### 2.4 Agent-Offered Tools (Reusing `aethereal-tools`) & Fixed LLM Colony Toolset
- Agents reuse the existing **`aethereal-tools`** infrastructure (`#[tools]` / `#[tool]`, `#[derive(ToolSpec)]`, `ToolSheet`, `ProtocolRef<Tooling>`)—zero new tool macro or schema engine. Stacking `#[agent(...)]`, `#[tools]`, and `#[actor(...)]` on one unified `impl` block exposes `tool_sheets()` and injects the `Tooling` handler automatically, offering tools to `AgentBus` split cleanly between:
  - **Session-local tools (default for unmarked `#[tool]` methods):** Partitioned automatically by `agent::offer_tools` into `session_tools`, projected directly into this agent's own ACP `ToolScope` via `Mcp::OfferScoped` (pointing straight at the live `#[agent]` actor's `Tooling` worker), and dynamically replaced on hot-reload; never exposed in peer `describe_agent` or callable via `call_agent_tool`.
  - **Colony-shared tools (`#[agent(shared)]` -> `Agent::SHARED_TOOLS`):** Partitioned automatically by `agent::offer_tools` into `colony_tools` and exposed to peers through `describe_agent` and `call_agent_tool` (still carrying unforgeable `Caller` identity for fine-grained guards).
- **Rust actors** invoke agent handlers with full static typing via `turn.to(...).ask(...)` or `Tooling`; pure Rust handlers execute at `0` LLM tokens.
- **LLM cortices** avoid dynamic tool-schema explosion by receiving one small, fixed set of colony tools through `AcpSessions` / `Mcp` (ADR-0070, mirroring `list_stage_tools` / `call_stage_tool`):
  - `list_agents` / `describe_agent`: discover live agents in scope (by `AgentId`, hierarchy, or optional typed archetype role) and inspect their offered `ToolSheet`s.
  - `call_agent_tool`: invoke any offered `Tooling` tool on a target `AgentId` (including `self`) and receive its structured result.
  - `send_mail`: send async prose and/or typed data links to any `AgentId` or `Recipient::Human`.
  - `spawn_agent`: spawn an `Ephemeral` or `Persistent` child agent under the caller.
- **Typed addressing:** Internal references strictly use typed `AgentId(u64)` and `Recipient` enums (never display names), so renaming an agent in the UI never breaks routing or tool calls.

### 2.5 Lifetime, Provider Lock & Per-Model Compaction Policy
- **`AgentLifetime::Persistent` vs. `AgentLifetime::Ephemeral`:**
  - Persistent agents remain in the tree, stay subscribed to events, and restore cleanly on boot.
  - Ephemeral agents (the default for agent-spawned one-off workers) transition to `Done` on completion and enter a configurable auto-archive countdown (`auto_archive_seconds` in Settings, e.g. `5m`, `15m`, `1h`, or `Manual`). Selecting/viewing a `Done` ephemeral agent **resets and holds its timer** until released; users can promote any ephemeral agent to `Persistent` (`Keep`).
- **Provider locked at creation:** Each agent binds its LLM provider (e.g. Claude, Gemini) at creation and keeps it for its lifetime (avoiding cross-provider transcript migration). Users change only **Model** and **Effort** within that provider.
- **Per-model / per-provider compaction & idle TTL:** Context compaction thresholds and idle hibernation timeouts are configured per `(provider, model)` in Settings so differing prompt-cache TTLs and pricing curves are respected without thrashing provider caches.

### 2.6 Nearest-Ancestor `codeBranch` Inheritance & Monotonic Promotion
Each agent has two distinct branch concepts:
- **App working branch (`OwnedBranch`, Bloomery ADR-0001):** Isolated branch for edits to the user's application or repository.
- **Optional `codeBranch` (`Option<HeadRef>`):** Isolated branch holding local overrides to `#[agent]` Rust code.
  - **Inheritance rule:** An agent without its own `codeBranch` inherits the `codeBranch` of its **nearest persistent ancestor** that has one, or `engine/main` if none does. Ephemeral agents strictly inherit and never start nested `codeBranch` chains.
  - **Zero-duplication compilation:** Because Sabi build outputs are content-addressed by tree + crate target digest (Bloomery ADR-0001), all agents sharing an ancestor's `codeBranch` (or `engine/main`) compile once and share one `.wasm` blob.
  - **Monotonic promotion invariant:** Promoting a `codeBranch` **always** merges into the **nearest code-owning ancestor** (or emits a typed `Patch` to `Human`'s `Inbox` targeting `engine/main` if no ancestor owns a `codeBranch`), then clears the child's local override. Skipping over a code-owning parent straight to `engine/main` is forbidden because it would cause grandchildren to regress onto the parent's stale branch.

### 2.7 Safety, Cascade & Failure Isolation
- **Self-edit compile failure rollback:** If an agent edits its own `#[agent]` file on its `codeBranch` and Sabi compilation fails, the host keeps the **last-known-good `.wasm`** intact (or halts its reflex cleanly), transitions the agent to `Error`, and sends a typed `CompileError` to `Human`'s `Inbox` without affecting siblings or parents.
- **Spawn depth guardrail (`max_depth`):** Configurable maximum supervision depth (default `4`) prevents runaway recursive spawning.
- **Autonomous turn circuit breaker:** Consecutive autonomous agent-to-agent turns without human input are bounded by a configurable budget; hitting the cap pauses the participating subtree and sends a `CircuitBreaker` notice to `Human`'s `Inbox`.
- **Subtree cascades:**
  - **Pause / Stop** on a parent cascades to all active children (emergency brake for a subtree).
  - **Archive** on a persistent parent archives its entire subtree together (restoring unarchives cleanly, or individual children can be restored as persistent agents).

### 2.8 Self-Editing `#[agent]` Loop
Every spawned chat agent executes as a real compiled `#[agent]` guest WASM actor wrapping its durable ACP session, giving agents a closed-loop path to evolve their own Rust reflexes and offered tools safely:
- **Real compiled `DefaultAgent` baseline:** Fresh chat agents start on the editable `DefaultAgent` actor in `crates/aethereal-bloomery-agents/src/default_agent.rs`, compiled and exported alongside `HumanActor` and `BuildMedic` via `aethereal_bloomery_agent::agents!` into the bundled `aethereal-bloomery-agents` guest `.wasm` module. There is no special-case non-WASM chat wrapper path to outgrow before self-editing begins.
- **Self-identity prompt injection:** Every ACP session receives an explicit structured context block alongside `CORE_SYSTEM_PROMPT`:
  ```text
  [Self: agent_id=<id>, archetype=<archetype>, crate=<crate>, file=<workspace-relative-path>, code_branch=<branch>]
  ```
  This grounds the agent in its exact Rust crate, source file, and working/`codeBranch` without guesswork or exploratory filesystem scans.
- **Pure `build` program keyed by `(tree_hash, crate)` in `Journal`:** A general `build` program (`bloomery.build.build`) applies optional inline edits, commits onto the agent's owned branch, and queries `BuildView` (`BuildQuery::CompletedForTree`) for an existing passing `(tree_hash, crate)` build—returning an instant `cached: true` hit in `0`ms (including after branch reverts) without re-emitting `BuildRequested`, or compiling via Sabi when absent.
- **Actor-owned `SetCodeSource` & reactive `(tree_hash, crate)` hot-reload (zero bespoke host ACP self-control tools):** Rather than adding privileged host ACP tools, the fixed colony toolset stays strictly five tools (`list_agents`, `describe_agent`, `call_agent_tool`, `send_mail`, `spawn_agent`). Every `#[agent]` owns its own code-source control through `AgentGuest::SetCodeSource { source: CodeSource }` (`Inherit` or `Branch(HeadRef)`) and receives authoritative `AgentIdentity { agent_id, own_scope, parent_scope }` over `AgentActor`:
  - `DefaultAgent` exposes `#[tool] fn set_code_source` as a session-local tool projected directly into its own ACP `ToolScope` via `OfferScoped`, enforcing a defense-in-depth `Caller` guard in Rust (`Caller::Owner`, `own_scope`, or `parent_scope` only; peer scopes refused).
  - `AgentBridge` automatically spawns live `#[agent]` WASM instances (`Origin::Head` for `Inherit`) when agents are created or `ACTIVE_AGENTS` publishes, and watches `Journal` (`HeadMoved`, `BuildRequested`, `BuildCompleted`) plus `AgentBusEvent::CodeSourceChanged` to reactively validate `bloomery.agents`, stage via `Library::StageBytes`, and swap locked `Origin::Locked` instances per `(tree_hash, crate)`—covering branch advances, reverts, and switches back to `Inherit` without touching `engine/main` or `ACTIVE_AGENTS`.
  - On manifest validation failure, staging refusal, or spawn failure, the host keeps the previous live `.wasm` actor completely intact and logs the diagnostic.
  - Once verified on its `codeBranch`, the agent promotes upstream by submitting a typed `Patch` to `Human`’s `Inbox` (Bloomery ADR-0006), preserving the monotonic promotion invariant (Section 2.6).

## 3. Consequences

- Mechanical watchers, debouncers, and verifiers run at `0` LLM tokens as hot-reloadable Rust actors and wake an LLM only when needed.
- Zero bespoke tool macro or MCP glue: reusing `aethereal-tools` (`#[tools]` / `#[tool]` / `Tooling`) serves both typed Rust callers and LLM cortices through one fixed colony toolset.
- Nearest-ancestor `codeBranch` inheritance eliminates "fork vs. template vs. version" configuration sprawl while guaranteeing monotonic, regression-free promotion.
- Because `#[agent]` uses standard `&mut Turn<'_, Self>`, agent actors compose naturally with all existing Aethereal actors, timers, and services.

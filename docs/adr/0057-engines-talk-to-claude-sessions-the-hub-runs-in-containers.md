# ADR-0057: Engines talk to Claude sessions the hub runs in containers

- **Status:** Accepted
- **Date:** 2026-11-13

## Context

The hub's tools name who calls them, the owner or a session numbered by the stack that let it in (ADR-0035, ADR-0037: `Caller`). A session works on its own account, so what it may reach of the hub's engines and store is the hub's to say. The hub itself runs no sessions: its one stack, `LocalStack`, is the owner's.

## Decision

**A call of the hub's tools names its caller, and a session reaches only the engines it started, those the owner granted it, and the files it put in its drop box.**

### Trusted and untrusted engines

- **An engine the owner starts is trusted.** An engine a session spawns or mints a token for is untrusted. The hub decides when the engine links, from who asked for its token or its spawn, and records it on the engine's `Engine` actor. The engine never says what it is.
- **Trust is the hub's to decide.** `Engines` keeps who asked for each token and each spawn beside it, and answers the `Engine` that takes it whether its engine is trusted (`TokenFor::External { trust }`, `TokenFor::Spawned { trust }`), which the `Engine` keeps; `list_engines` shows each engine's `trust`.
- **A session reaches the engines it started and any trusted engine the owner explicitly granted it.** The hub's `Engines` root keeps an in-memory set of granted session ids on each live `Trusted` engine (dropped when the engine ends). The owner grants or revokes access through the owner-only hub tools `grant_engine` and `revoke_engine`. Before a session's `describe_engine`, `call_tool`, `place_modules`, or `terminate_engine` reaches an engine, `EngineTools` asks `Engines` for `AccessOf { engine, caller }` (answered `EngineAccess::{Full, Granted, Denied}`):
  - `Full` (the session started that untrusted engine) allows all four operations.
  - `Granted` (the owner granted the session access to that trusted engine) allows `describe_engine`, `call_tool`, and `place_modules`, while refusing `terminate_engine` (`only the owner may terminate it`). Tool calls carry `Caller::Session { session }` down the link (`Down::Call` -> `CallTool` -> `Call`), so a tool on the engine that is the owner's alone refuses the session directly.
  - `Denied` refuses the call the same whether the engine is the owner's, another session's, or not linked, so a refusal never tells a session which engines the owner runs.
  A session's `list_engines` shows the engines it started plus the trusted engines granted to it, with `granted` cleared on returned listings so a granted session never learns which other sessions share access; exited engines remain filtered to the session's own spawns. `mint_token` and `spawn_engine` stay a session's, as what they start is its own. The owner's calls reach every engine unasked, and the owner's `list_engines` includes each engine's `granted` sessions.
  - **Only its own, not any untrusted engine,** because the trust already names the session that started each engine, and sessions are separate tasks: one session's engine runs code that session is midway through testing, and another session that drove it, captured it, or terminated it would act on work it does not know, the pipeline of sessions the session tools are refused for.
  - **The owner's engines are hidden from a session's list, not only refused,** because a session can do nothing with an engine it cannot reach, and what the list shows of one, its name and tools, and of an owner's spawn that ended, its stderr, is the owner's.
- **Why:** a work engine runs code a session has just written, its link included. Only the hub's check holds against code the engine runs.

### A session's drop box

- **A session checks in only what it put in its drop box.** A path on the hub's machine is not a session's to name, so the store keeps one directory for each session, its drop box, beside its entries as `drops/<n>`. Called by a session, `check_in` takes a path under `/session/drop` alone, where the session sees its box, and refuses any other, or one that climbs out of it, before the store is asked; the store's `CheckInDropped` names the session and one plain file name, never a path. The stockroom opens that name in that session's box without following a link (`O_NOFOLLOW`) and without waiting on a pipe (`O_NONBLOCK`), and copies it only when what it opened is itself a regular file.

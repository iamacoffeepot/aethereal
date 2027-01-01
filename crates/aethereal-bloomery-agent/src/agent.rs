//! Inbound agent protocol ([`AgentActor`]), outbound colony protocol ([`AgentGuest`] on [`AgentBus`]), the [`Agent`]
//! lifecycle trait, ergonomic `&mut Turn` / `Mailing` helpers, multi-hop logical [`ActorPath`] resolution
//! ([`resolve_logical_path`]), and [`DefaultAgent`] (Bloomery ADR-0005).
//!
//! Together with [`AgentGuest`], this forms the bidirectional agent contract:
//! - Outbound (`agent -> AgentBus`): `path_as::<AgentBus, AgentGuest>(())`
//! - Inbound (`AgentBus` -> `agent`): [`AgentActor`] (`AgentMail`, `AgentEvent`, `TurnDone`, `AgentTimer`,
//!   `AgentControl`, `AgentIdentity`)
//!
//! Single-agent crates stack `#[agent(label = "...", prompt = "...", on = [...])]` directly above `#[actor(...)]`
//! (and optionally `#[tools]` from `aethereal-tools` on the same `impl` block), call [`begin`] in `fn begin`, and
//! interact with their own LLM session and peer colony actors uniformly through typed [`ActorPath`] addresses.

pub use crate::agent_depends as depends;
pub use crate::agent_handles as handles;
use alloc::boxed::Box;

use crate::{
    AgentControl, AgentEvent, AgentIdentity, AgentKeyed, AgentMail, AgentStateRestore, AgentStatus, AgentTimer,
    CodeSource, PatchProposal, PatchVerified, PromptRequest, SpawnAgentSpec, TimerToken, TurnDone, colony_supervisor,
    logical_actor_path, parse_relative_path, strip_generation_segment,
};
use aethereal_actor::{
    Actor, Anywhere, Beginning, Bytes, ChildOf, Conforms, DependsOnProtocol, Ended, ErasedActorRef, Fault, Guard,
    Level, Mailing, Portability, ProtocolRef, Speaks, Subscribers, SyncTurn, Turn, Upgrades, actor, path_as, protocol,
};
use aethereal_data::{ActorId, ActorKey, ActorPath, Bound, Keyed, Kind, KindKey, Plain, Str, text, to_envelope_bytes};
use aethereal_tools::{Offered, Table, ToolSheet, Tooling};
use std::collections::BTreeMap;
use std::vec::Vec;

/// Maximum number of live tools one agent may offer simultaneously through [`OfferAgentTools`].
pub const MAX_AGENT_TOOLS_PER_AGENT: usize = 64;

/// Maximum serialized ADR-0063 envelope size in bytes accepted by [`AgentBus`] for one persisted agent state
/// checkpoint (`SaveAgentState`).
pub const MAX_AGENT_STATE_BYTES: usize = 256 * 1024;

/// Fixed colony discovery/dispatch tool names reserved across ACP / MCP that no agent may shadow (Bloomery ADR-0005
/// §2.5). Outgoing actor capabilities (`send_mail`, `spawn_child`, `terminate_child`, `set_code_source`) are ordinary
/// session-local `#[tool]` methods owned by each `#[agent]`.
pub const RESERVED_AGENT_TOOL_NAMES: &[&str] = &["list_agents", "describe_agent", "call_agent_tool"];

/// Frozen host-to-agent inbound protocol pairing with [`AgentGuest`] (Bloomery ADR-0005).
///
/// Every agent registering with [`AgentBus`] must conform to `AgentActor`: handling [`AgentMail`], [`AgentEvent`],
/// [`TurnDone`], [`AgentTimer`], [`AgentControl`], and [`AgentIdentity`]. [`AgentBus`]'s [`RegisterAgent`] handler
/// enforces this contract at compile time via `Speaks<AgentActor>`.
///
/// An actor that omits [`AgentControl`] fails to compile when registering with [`AgentBus`]:
///
/// ```compile_fail,E0277
/// use aethereal_actor::{Beginning, Fault, actor, path_as};
/// use aethereal_bloomery_agent::{
///     AgentBus, AgentEvent, AgentGuest, AgentKeyed, AgentMail, AgentTimer, RegisterAgent, TurnDone,
/// };
/// use aethereal_data::{Plain, Str};
///
/// #[derive(Plain)]
/// #[kind(name = "bloomery.doc.incomplete_agent")]
/// struct IncompleteAgent;
///
/// #[actor(depends(AgentBus as AgentGuest))]
/// impl IncompleteAgent {
///     fn begin(agent: Self, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
///         turn.to(path_as::<AgentBus, AgentGuest>(())).send(&RegisterAgent {
///             label: Str::from_static("Incomplete"),
///             default_prompt: Str::empty(),
///             subscriptions: Vec::new(),
///             keyed: AgentKeyed::Singleton,
///         })?;
///         Ok(agent)
///     }
///
///     #[tell]
///     fn on_mail(&mut self, _: AgentMail) -> Result<(), Fault> {
///         Ok(())
///     }
///
///     #[tell]
///     fn on_event(&mut self, _: AgentEvent) -> Result<(), Fault> {
///         Ok(())
///     }
///
///     #[tell]
///     fn on_turn_done(&mut self, _: TurnDone) -> Result<(), Fault> {
///         Ok(())
///     }
///
///     #[tell]
///     fn on_timer(&mut self, _: AgentTimer) -> Result<(), Fault> {
///         Ok(())
///     }
/// }
/// ```
#[protocol(AgentMail, AgentEvent, TurnDone, AgentTimer, AgentControl, AgentIdentity, PatchVerified, AgentStateRestore)]
pub struct AgentActor;

/// Lifecycle and reflex contract implemented by every programmable Bloomery `#[agent]` actor (Bloomery ADR-0005 §2.3).
///
/// All handlers take standard Aethereal `&mut Turn<'_, Self>` rather than a custom wrapper context so agent actors
/// compose naturally with existing actors, tools, and services. Every hook is defaulted; minimal agents only declare
/// [`LABEL`](Self::LABEL) and override the hooks they need.
pub trait Agent: Actor<Mode = SyncTurn> {
    /// Static display label embedded into `bloomery.agents` and shown in the Colony tree.
    const LABEL: &'static str;

    /// Default system or bootstrap prompt metadata embedded into `bloomery.agents`.
    const DEFAULT_PROMPT: &'static str = "";

    /// Journal or stage event [`KindKey`]s this agent subscribes to at `0` LLM tokens.
    const SUBSCRIPTIONS: &'static [KindKey] = &[];

    /// Tool names marked `#[agent(shared)]` and offered to colony peers via `describe_agent` / `call_agent_tool`.
    /// All other `#[tool]` methods default to session-local (`session_tools`) projected into this agent's own ACP
    /// `ToolScope`.
    const SHARED_TOOLS: &'static [&'static str] = &[];

    /// Cargo package name defining this agent (`env!("CARGO_PKG_NAME")`, embedded in `bloomery.agents`).
    const CRATE_NAME: &'static str = "";

    /// Rust source file defining this agent (`file!()`, embedded in `bloomery.agents`).
    const SOURCE_FILE: &'static str = "";

    /// Handles incoming mail from another agent or `HumanActor`.
    fn on_mail(&mut self, _mail: AgentMail, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }

    /// Handles a subscribed `on = [...]` journal or stage event at `0` LLM tokens (Bloomery ADR-0005 §2.3).
    fn on_event(&mut self, _event: AgentEvent, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }

    /// Fires when this agent's own LLM cortex turn completes.
    fn on_turn_done(&mut self, _done: TurnDone, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }

    /// Handles a delayed non-blocking self-wakeup scheduled through [`schedule_after`].
    fn on_timer(&mut self, _token: TimerToken, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }

    /// Handles host lifecycle control commands (`Pause`, `Resume`, `StopTurn`, `Archive`, `Wake`).
    fn on_control(&mut self, _control: AgentControl, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }

    /// Receives authoritative host-assigned colony identity and unforgeable `aethereal-tools` scopes for this agent
    /// and its direct supervising parent (Bloomery ADR-0005 §2.9).
    fn on_identity(&mut self, _identity: AgentIdentity, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }

    /// Receives host verification results for a [`PatchProposal`] previously requested through [`verify_patch`]
    /// (Bloomery ADR-0006 §2.3).
    fn on_patch_verified(&mut self, _verified: PatchVerified, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }

    /// Restores durable actor state from the latest persisted ADR-0063 envelope checkpoint on cold start (full
    /// Bloomery app restart or same-slot code swap) (Bloomery ADR-0005).
    fn on_restore_state(&mut self, _restore: AgentStateRestore, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Ok(())
    }
}

/// Sent by an `#[agent]` actor from `begin` to register with [`AgentBus`] over [`AgentGuest`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.register")]
pub struct RegisterAgent {
    /// Static display label declared by `Agent::LABEL`.
    pub label: Str,
    /// Default prompt metadata declared by `Agent::DEFAULT_PROMPT`.
    pub default_prompt: Str,
    /// Event [`KindKey`]s subscribed by `Agent::SUBSCRIPTIONS`.
    pub subscriptions: Vec<KindKey>,
    /// Whether this replaceable actor is a singleton (`HumanActor`) or keyed/instanced (`DefaultAgent`, `BuildMedic`).
    pub keyed: AgentKeyed,
}

/// Appends a [`PromptRequest`] as `UserPrompted` to the calling agent's own ACP session.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.prompt_self")]
pub struct PromptSelf {
    /// Prompt text and optional typed data links.
    pub request: PromptRequest,
}

/// Cancels any active LLM turn on the calling agent's own ACP session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.interrupt_self")]
pub struct InterruptSelf;

/// Triggers transcript compaction on the calling agent's own ACP session while leaving actor state untouched.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.compact_self")]
pub struct CompactSelf;

/// Idles the calling agent's ACP subprocess while keeping the Rust actor resident at `0` tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.hibernate_self")]
pub struct HibernateSelf;

/// Sends asynchronous colony mail uniformly to any logical or concrete [`ActorPath`] (Bloomery ADR-0005 §2.2).
///
/// [`AgentBus`] resolves `to` across any depth of ADR-0076 replaceable ancestors via [`resolve_logical_path`] and
/// delivers `mail` directly to the live target [`AgentActor`] (including `HumanActor` at `.../human`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.send_mail")]
pub struct SendMail {
    /// Target logical or concrete [`ActorPath`] in the colony tree (peer, parent, child, `.../human`, or self).
    pub to: ActorPath,
    /// Message body and optional typed ADR-0063 data links.
    pub mail: AgentMail,
}

/// Registers or atomically replaces the live `aethereal-tools` [`ToolSheet`]s offered by the calling agent, split
/// cleanly between session-local tools (private to this agent's own ACP `ToolScope`) and colony-shared tools (visible
/// to peers via `describe_agent` / `call_agent_tool`).
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.agent.offer_tools")]
pub struct OfferAgentTools {
    /// Session-local tools offered strictly into this agent's own ACP `ToolScope` via `OfferScoped`.
    pub session_tools: Vec<ToolSheet>,
    /// Colony-shared tools visible to peer agents via `describe_agent` and `call_agent_tool`.
    pub colony_tools: Vec<ToolSheet>,
    /// Live [`Tooling`] protocol endpoint serving tool calls for this agent.
    pub worker: ProtocolRef<Tooling>,
}

/// Explicitly withdraws all live tools currently offered by the calling agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.withdraw_tools")]
pub struct WithdrawAgentTools;

/// Requests spawning a child agent under the calling agent (bounded by host `max_depth`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.spawn_child")]
pub struct SpawnChild {
    /// Child archetype, label, lifetime, and optional initial prompt.
    pub spec: SpawnAgentSpec,
}

/// Schedules a delayed non-blocking [`AgentTimer`] self-wakeup after `delay_millis`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.schedule_self")]
pub struct ScheduleSelf {
    /// Non-blocking delay before the host delivers [`AgentTimer`] in milliseconds.
    pub delay_millis: u64,
    /// Caller-supplied correlation token echoed back in [`AgentTimer`].
    pub token: TimerToken,
}

/// Reports a status transition and short detail string for the calling agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.report_status")]
pub struct ReportStatus {
    /// Current execution status.
    pub status: AgentStatus,
    /// Short optional status detail.
    pub detail: Str,
}

/// Requests transitioning the calling agent's live `#[agent]` code source (`Inherit` or `Branch(head)`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.set_code_source")]
pub struct SetCodeSource {
    /// Desired code source (`CodeSource::Inherit` or `CodeSource::Branch(HeadRef)`).
    pub source: CodeSource,
}

/// Requests host-side verification of a received [`PatchProposal`] (checking or running Sabi `(tree, crate)` build,
/// computing unified diff & merge cleanliness, evaluating Sabi cost/attention evidence, and staging the enriched
/// `Patch` artifact in `Journal`), delivering [`PatchVerified`] back to the requesting actor (Bloomery ADR-0006 §2.3).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.verify_patch_proposal")]
pub struct VerifyPatchProposal {
    /// Caller-chosen correlation identifier echoed back in [`PatchVerified`].
    pub request_id: u64,
    /// Logical [`ActorPath`] of the authoring agent that sent `proposal`.
    pub sender: ActorPath,
    /// Typed patch proposal to verify.
    pub proposal: PatchProposal,
}

/// Fault reason returned when [`save_state`] cannot stage its envelope blob on the host seat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.state_save_unput")]
pub struct StateSaveUnput;

/// Persists an opaque ADR-0063 [`Envelope`](aethereal_data::Envelope) checkpoint of the calling `#[agent]` actor's
/// durable state to the host `Journal` so it survives full Bloomery restarts (Bloomery ADR-0005).
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.agent.save_state")]
pub struct SaveAgentState {
    /// Self-describing ADR-0063 envelope bytes encoding the actor's durable state.
    pub state_envelope: Bytes,
}

/// Narrow protocol covering the guest-facing messages on [`AgentBus`] (Bloomery ADR-0005).
///
/// Guest `#[agent]` crates declare `depends(AgentBus as AgentGuest)` (injected automatically by `with(agent)`) and
/// address [`AgentBus`] through `path_as::<AgentBus, AgentGuest>(())`. Only `AgentGuest`'s reliances are
/// frozen into compiled `.wasm` modules so host colony runtime handlers on [`AgentBus`] can evolve without breaking
/// pre-compiled agent bundles.
#[protocol(
    RegisterAgent,
    PromptSelf,
    InterruptSelf,
    CompactSelf,
    HibernateSelf,
    SendMail,
    OfferAgentTools,
    WithdrawAgentTools,
    SpawnChild,
    ScheduleSelf,
    ReportStatus,
    SetCodeSource,
    VerifyPatchProposal,
    SaveAgentState
)]
pub struct AgentGuest;

/// Registers the calling [`Agent`] with [`AgentBus`] over [`AgentGuest`].
pub fn begin<'a, A, M, I>(turn: &mut M) -> Result<(), Fault>
where
    A: Agent + ChildOf + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    let keyed = match <A::Key as ActorKey>::KEYED {
        Keyed::Singleton => AgentKeyed::Singleton,
        Keyed::Instanced => AgentKeyed::Instanced,
    };
    turn.toward(bus).send(&RegisterAgent {
        label: Str::from_static(A::LABEL),
        default_prompt: Str::from_static(A::DEFAULT_PROMPT),
        subscriptions: A::SUBSCRIPTIONS.to_vec(),
        keyed,
    })?;
    Ok(())
}

/// Appends plain prompt `text` to the calling agent's own ACP session, waking or queuing a cortex turn.
pub fn prompt<'a, A, M, I>(turn: &mut M, text: Str) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    prompt_with(turn, PromptRequest::new(text))
}

/// Appends a structured [`PromptRequest`] (prose plus typed data links) to the calling agent's own ACP session.
pub fn prompt_with<'a, A, M, I>(turn: &mut M, request: PromptRequest) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&PromptSelf { request })?;
    Ok(())
}

/// Cancels any active LLM turn on the calling agent's own ACP session.
pub fn interrupt<'a, A, M, I>(turn: &mut M) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&InterruptSelf)?;
    Ok(())
}

/// Requests transcript compaction for the calling agent's own ACP session.
pub fn compact<'a, A, M, I>(turn: &mut M) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&CompactSelf)?;
    Ok(())
}

/// Idles the calling agent's ACP subprocess while keeping the Rust actor resident at `0` tokens.
pub fn hibernate<'a, A, M, I>(turn: &mut M) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&HibernateSelf)?;
    Ok(())
}

/// Sends asynchronous mail uniformly to any logical or concrete [`ActorPath`] in the colony (including `.../human`)
/// (Bloomery ADR-0005 §2.2).
pub fn send_mail<'a, A, M, I>(turn: &mut M, to: ActorPath, mail: AgentMail) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&SendMail { to, mail })?;
    Ok(())
}

/// Spawns a child agent (`Ephemeral` or `Persistent`) under the calling agent, bounded by host `max_depth`.
pub fn spawn<'a, A, M, I>(turn: &mut M, spec: SpawnAgentSpec) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&SpawnChild { spec })?;
    Ok(())
}

/// Forcefully terminates a direct child actor (and its entire subtree) via Aethereal's native `turn.terminate_child`
/// (ADR-0075), triggering cascading teardown and ADR-0076 logical binding auto-unbind.
///
/// Returns `true` when `child` is a live direct child of the calling actor and termination was staged.
pub fn terminate_child<A: Agent, From: Guard<A>>(
    turn: &mut Turn<'_, A, From>,
    child: impl Into<ErasedActorRef>,
) -> bool {
    turn.terminate_child(child)
}

/// Schedules a delayed non-blocking [`AgentTimer`] self-wakeup after `delay_millis`.
pub fn schedule_after<'a, A, M, I>(turn: &mut M, delay_millis: u64, token: TimerToken) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&ScheduleSelf { delay_millis, token })?;
    Ok(())
}

/// Offers `tools` to [`AgentBus`], automatically partitioning them by [`Agent::SHARED_TOOLS`]: tools marked
/// `#[agent(shared)]` go into `colony_tools` (visible to peers via `describe_agent` / `call_agent_tool`), and all
/// unmarked tools default to `session_tools` (strictly projected into this agent's own ACP `ToolScope` via
/// `OfferScoped`).
pub fn offer_tools<'a, A, M, I>(turn: &mut M, tools: Vec<ToolSheet>, worker: ProtocolRef<Tooling>) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let mut session_tools = Vec::new();
    let mut colony_tools = Vec::new();
    for sheet in tools {
        if A::SHARED_TOOLS.contains(&sheet.name.as_str()) {
            colony_tools.push(sheet);
        } else {
            session_tools.push(sheet);
        }
    }
    offer_split_tools(turn, session_tools, colony_tools, worker)
}

/// Explicitly offers pre-split `session_tools` and `colony_tools` to [`AgentBus`].
pub fn offer_split_tools<'a, A, M, I>(
    turn: &mut M,
    session_tools: Vec<ToolSheet>,
    colony_tools: Vec<ToolSheet>,
    worker: ProtocolRef<Tooling>,
) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&OfferAgentTools { session_tools, colony_tools, worker })?;
    Ok(())
}

/// Offers `tools` strictly to this agent's own ACP session (`OfferScoped` into its own `ToolScope`; hidden from peers).
pub fn offer_session_tools<'a, A, M, I>(
    turn: &mut M,
    tools: Vec<ToolSheet>,
    worker: ProtocolRef<Tooling>,
) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    offer_split_tools(turn, tools, Vec::new(), worker)
}

/// Offers `tools` to peer agents in the colony via `describe_agent` and `call_agent_tool`.
pub fn offer_colony_tools<'a, A, M, I>(
    turn: &mut M,
    tools: Vec<ToolSheet>,
    worker: ProtocolRef<Tooling>,
) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    offer_split_tools(turn, Vec::new(), tools, worker)
}

/// Withdraws all live tools currently offered by the calling agent on [`AgentBus`].
pub fn withdraw_tools<'a, A, M, I>(turn: &mut M) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&WithdrawAgentTools)?;
    Ok(())
}

/// Reports a live [`AgentStatus`] update and short detail string to [`AgentBus`].
pub fn report_status<'a, A, M, I>(turn: &mut M, status: AgentStatus, detail: Str) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&ReportStatus { status, detail })?;
    Ok(())
}

/// Requests transitioning the calling agent's live `#[agent]` code source (`Inherit` or `Branch(head)`) over
/// [`AgentGuest`] (Bloomery ADR-0005 §2.9).
pub fn set_code_source<'a, A, M, I>(turn: &mut M, source: CodeSource) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&SetCodeSource { source })?;
    Ok(())
}

/// Requests host-side verification of a received [`PatchProposal`] over [`AgentGuest`] (Bloomery ADR-0006 §2.3).
///
/// The host verifies the `(tree, crate)` Sabi build, computes unified diff and Sabi evidence, stages the enriched
/// `Patch` artifact in `Journal`, and delivers [`PatchVerified`] back to this actor's `on_patch_verified` hook.
pub fn verify_patch<'a, A, M, I>(
    turn: &mut M,
    request_id: u64,
    sender: ActorPath,
    proposal: PatchProposal,
) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&VerifyPatchProposal { request_id, sender, proposal })?;
    Ok(())
}

/// Persists an opaque ADR-0063 [`Envelope`](aethereal_data::Envelope) checkpoint of `state` over [`AgentGuest`] so the
/// host restores it via [`Agent::on_restore_state`] across full Bloomery restarts (Bloomery ADR-0005).
pub fn save_state<A, From, I, S>(turn: &mut Turn<'_, A, From>, state: &S) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    From: Guard<A>,
    S: Plain + Kind,
{
    let raw = to_envelope_bytes(state)?;
    let Ok(state_envelope) = turn.put(raw) else {
        return Err(Fault::bare::<StateSaveUnput>());
    };
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.to(bus).send(&SaveAgentState { state_envelope })?;
    Ok(())
}

/// Resolves a potentially multi-hop logical (or concrete) [`ActorPath`] across any number of ADR-0076 replaceable
/// ancestors by walking segment by segment through `turn.resolve` and `turn.path_of` (Bloomery ADR-0005 §2.2).
///
/// For example, `<supervisor>/bloomery.agents.default_agent:1/bloomery.agents.build_medic:2` resolves:
/// 1. `<supervisor>` -> concrete `<supervisor>`
/// 2. `<supervisor>/bloomery.agents.default_agent:1` -> binding resolves to `<supervisor>/bloomery.agents.default_agent:1.0`
/// 3. `<supervisor>/bloomery.agents.default_agent:1.0/bloomery.agents.build_medic:2` -> binding resolves to
///    `<supervisor>/bloomery.agents.default_agent:1.0/bloomery.agents.build_medic:2.0`
#[must_use]
pub fn resolve_logical_path<Me, From: Guard<Me>>(
    turn: &Turn<'_, Me, From>,
    path: &ActorPath,
) -> Option<ErasedActorRef> {
    if let Some(direct) = turn.resolve(path) {
        return Some(direct);
    }
    let mut segments = path.segments();
    let first = segments.next()?;
    let mut current = turn.resolve(&ActorPath::from_root(&first))?;
    for segment in segments {
        let concrete_parent = turn.path_of(current)?;
        let candidate = concrete_parent.child(&segment).ok()?;
        current = turn.resolve(&candidate)?;
    }
    Some(current)
}

/// Dispatches [`AgentMail`] to [`Agent::on_mail`]. Invoked by [`crate::agents!`].
#[doc(hidden)]
pub fn __handle_mail<A: Agent>(agent: &mut A, mail: AgentMail, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
    agent.on_mail(mail, turn)
}

/// Dispatches [`AgentEvent`] to [`Agent::on_event`]. Invoked by [`crate::agents!`].
#[doc(hidden)]
pub fn __handle_event<A: Agent>(agent: &mut A, event: AgentEvent, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
    agent.on_event(event, turn)
}

/// Dispatches [`TurnDone`] to [`Agent::on_turn_done`]. Invoked by [`crate::agents!`].
#[doc(hidden)]
pub fn __handle_turn_done<A: Agent>(agent: &mut A, done: TurnDone, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
    agent.on_turn_done(done, turn)
}

/// Dispatches [`AgentTimer`] to [`Agent::on_timer`]. Invoked by [`crate::agents!`].
#[doc(hidden)]
pub fn __handle_timer<A: Agent>(agent: &mut A, timer: AgentTimer, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
    agent.on_timer(timer.token, turn)
}

/// Dispatches [`AgentControl`] to [`Agent::on_control`]. Invoked by [`crate::agents!`].
#[doc(hidden)]
pub fn __handle_control<A: Agent>(agent: &mut A, control: AgentControl, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
    agent.on_control(control, turn)
}

/// Dispatches [`AgentIdentity`] to [`Agent::on_identity`]. Invoked by [`crate::agents!`].
#[doc(hidden)]
pub fn __handle_identity<A: Agent>(
    agent: &mut A,
    identity: AgentIdentity,
    turn: &mut Turn<'_, A>,
) -> Result<(), Fault> {
    agent.on_identity(identity, turn)
}

/// Dispatches [`PatchVerified`] to [`Agent::on_patch_verified`]. Invoked by [`crate::agents!`].
#[doc(hidden)]
pub fn __handle_patch_verified<A: Agent>(
    agent: &mut A,
    verified: PatchVerified,
    turn: &mut Turn<'_, A>,
) -> Result<(), Fault> {
    agent.on_patch_verified(verified, turn)
}

/// Dispatches [`AgentStateRestore`] to [`Agent::on_restore_state`]. Invoked by [`crate::agents!`].
#[doc(hidden)]
pub fn __handle_restore_state<A: Agent>(
    agent: &mut A,
    restore: AgentStateRestore,
    turn: &mut Turn<'_, A>,
) -> Result<(), Fault> {
    agent.on_restore_state(restore, turn)
}

/// Configuration for [`DefaultAgent`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.default_config")]
pub struct DefaultAgentConfig;

/// Built-in stub actor for prompt-only agents with no custom Rust file (Bloomery ADR-0005 §2.1).
///
/// Forwards every incoming [`AgentMail`] straight to its own LLM session via [`prompt_with`], and cancels active turns
/// on [`AgentControl::StopTurn`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Portability, Upgrades)]
#[kind(name = "bloomery.agent.default")]
pub struct DefaultAgent {
    paused: bool,
}

impl Agent for DefaultAgent {
    const LABEL: &'static str = "Agent";
    const CRATE_NAME: &'static str = env!("CARGO_PKG_NAME");
    const SOURCE_FILE: &'static str = file!();

    fn on_mail(&mut self, mail: AgentMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.paused {
            return Ok(());
        }
        prompt_with(turn, PromptRequest { text: mail.body, attachments: mail.attachments })
    }

    fn on_control(&mut self, control: AgentControl, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match control {
            AgentControl::Pause => {
                self.paused = true;
                interrupt(turn)?;
                report_status(turn, AgentStatus::Paused, Str::empty())
            }
            AgentControl::Resume | AgentControl::Wake => {
                self.paused = false;
                report_status(turn, AgentStatus::Resting, Str::empty())
            }
            AgentControl::StopTurn => interrupt(turn),
            AgentControl::Archive => {
                self.paused = true;
                interrupt(turn)?;
                turn.close();
                Ok(())
            }
        }
    }
}

#[actor(parent = Anywhere, key = u64, replaceable, spawns(AgentActor), with(crate::agent))]
impl DefaultAgent {
    fn begin(_: DefaultAgentConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        begin(turn)?;
        Ok(Self { paused: false })
    }
}

crate::impl_agent_handlers!(DefaultAgent);

/// Configuration for [`AgentBus`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.bus_config")]
pub struct AgentBusConfig;

/// Host-to-bus command delivering [`AgentMail`] to any logical or concrete [`ActorPath`] via [`resolve_logical_path`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.deliver_mail")]
pub struct DeliverMail {
    /// Target logical or concrete [`ActorPath`].
    pub to: ActorPath,
    /// Mail payload to deliver.
    pub mail: AgentMail,
}

/// Host-to-bus command delivering a subscribed [`AgentEvent`] directly to one target [`ActorPath`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.deliver_event")]
pub struct DeliverEvent {
    /// Target logical or concrete [`ActorPath`].
    pub target: ActorPath,
    /// Subscribed journal or stage event notification.
    pub event: AgentEvent,
}

/// Host-to-bus command fanning out a journal or stage [`AgentEvent`] at `0` LLM tokens to every live registered
/// `#[agent]` whose declared `on = [...]` subscriptions contain `event.kind_key` (Bloomery ADR-0005 §2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.broadcast_event")]
pub struct BroadcastEvent {
    /// Subscribed journal or stage event notification.
    pub event: AgentEvent,
}

/// Host-to-bus command delivering [`TurnDone`] to a live agent actor at `target`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.deliver_turn_done")]
pub struct DeliverTurnDone {
    /// Target logical or concrete [`ActorPath`].
    pub target: ActorPath,
    /// Completed turn notification.
    pub done: TurnDone,
}

/// Host-to-bus command delivering [`AgentTimer`] to a live agent actor at `target`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.deliver_timer")]
pub struct DeliverTimer {
    /// Target logical or concrete [`ActorPath`].
    pub target: ActorPath,
    /// Correlation token from the scheduled timer.
    pub token: TimerToken,
}

/// Host-to-bus command delivering [`AgentControl`] to a live agent actor at `target`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.deliver_control")]
pub struct DeliverControl {
    /// Target logical or concrete [`ActorPath`].
    pub target: ActorPath,
    /// Control action to execute.
    pub control: AgentControl,
}

/// Host-to-bus command delivering authoritative [`AgentIdentity`] (and unforgeable `ToolScope`s) to a live agent
/// actor at `target`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.deliver_identity")]
pub struct DeliverIdentity {
    /// Target logical or concrete [`ActorPath`].
    pub target: ActorPath,
    /// Authoritative colony identity and unforgeable session scopes.
    pub identity: AgentIdentity,
}

/// Host-to-bus command delivering a [`PatchVerified`] outcome back to the requesting reviewer `#[agent]` actor.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.deliver_patch_verified")]
pub struct DeliverPatchVerified {
    /// Target logical or concrete [`ActorPath`] of the requesting reviewer actor.
    pub target: ActorPath,
    /// Verification outcome payload.
    pub verified: PatchVerified,
}

/// Host-to-bus command delivering a persisted [`AgentStateRestore`] checkpoint to a live `#[agent]` actor at `target`.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.agent.deliver_state_restore")]
pub struct DeliverStateRestore {
    /// Target logical, concrete, or colony-relative [`ActorPath`].
    pub target: ActorPath,
    /// Persisted ADR-0063 envelope checkpoint to restore.
    pub restore: AgentStateRestore,
}

/// Subscribes a host colony bridge actor to live [`AgentBusEvent`] notifications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.subscribe_bridge")]
pub struct SubscribeColonyBridge;

/// Queries the live tools offered by the agent at logical or concrete [`ActorPath`] `target` on [`AgentBus`].
/// Answered with [`AgentToolsSnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.read_tools")]
pub struct ReadAgentTools {
    /// Target logical or concrete [`ActorPath`].
    pub target: ActorPath,
}

/// Live [`Tooling`] protocol endpoint state for an agent's offered tools on [`AgentBus`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.agent.tools_endpoint")]
pub enum ToolsEndpoint {
    /// Agent currently offers no tools (never offered or explicitly withdrawn).
    #[default]
    Withdrawn,
    /// Agent actively serves tool calls through this [`Tooling`] protocol endpoint.
    Offered(ProtocolRef<Tooling>),
}

impl ToolsEndpoint {
    /// Live [`Tooling`] protocol endpoint when [`Self::Offered`].
    #[must_use]
    pub const fn worker(self) -> Option<ProtocolRef<Tooling>> {
        match self {
            Self::Withdrawn => None,
            Self::Offered(worker) => Some(worker),
        }
    }
}

/// Live snapshot of tools offered by one agent on [`AgentBus`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.agent.tools_snapshot")]
pub struct AgentToolsSnapshot {
    /// Monotonically increasing offer revision (`0` when no tools have been offered).
    pub revision: u64,
    /// Session-local tool sheets offered strictly to this agent's own ACP session.
    pub session_tools: Vec<ToolSheet>,
    /// Colony-shared tool sheets visible to peer agents.
    pub colony_tools: Vec<ToolSheet>,
    /// Live [`Tooling`] worker endpoint state (`Offered` or `Withdrawn`).
    pub worker: ToolsEndpoint,
}

/// Outbound colony events emitted by [`AgentBus`] to subscribed host bridges.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.agent.bus_event")]
pub enum AgentBusEvent {
    /// An agent actor registered with [`AgentBus`].
    Registered {
        /// Logical colony [`ActorPath`] (generation-stripped across ADR-0076 replaceable ancestors).
        actor: ActorPath,
        /// Concrete spawned [`ActorPath`] (including generation suffix).
        concrete: ActorPath,
        label: Str,
        default_prompt: Str,
        subscriptions: Vec<KindKey>,
    },
    /// An agent requested a prompt turn on its own ACP session.
    PromptRequested { actor: ActorPath, request: PromptRequest },
    /// An agent requested interrupting its active LLM turn.
    InterruptRequested { actor: ActorPath },
    /// An agent requested compacting its own ACP session transcript.
    CompactRequested { actor: ActorPath },
    /// An agent requested hibernating its own ACP subprocess.
    HibernateRequested { actor: ActorPath },
    /// An agent sent mail uniformly to a target logical or concrete [`ActorPath`].
    MailSent { actor: ActorPath, to: ActorPath, mail: AgentMail },
    /// An agent's live offered tools changed (or were withdrawn).
    ToolsChanged {
        /// Logical colony [`ActorPath`].
        actor: ActorPath,
        /// Concrete spawned [`ActorPath`] of the instance whose tools changed.
        concrete: ActorPath,
        revision: u64,
        session_tools: Vec<ToolSheet>,
        colony_tools: Vec<ToolSheet>,
        worker: ToolsEndpoint,
    },
    /// An agent's tool offer was refused during validation.
    ToolsRefused { actor: ActorPath, reason: Str },
    /// An agent requested spawning a child agent.
    SpawnRequested { actor: ActorPath, spec: SpawnAgentSpec },
    /// An agent scheduled a delayed self-wakeup timer.
    TimerScheduled { actor: ActorPath, delay_millis: u64, token: TimerToken },
    /// An agent reported a status update.
    StatusReported { actor: ActorPath, status: AgentStatus, detail: Str },
    /// An agent requested changing its live code source (`Inherit` or `Branch(head)`).
    CodeSourceChanged { actor: ActorPath, source: CodeSource },
    /// A reviewer agent requested host verification of a received [`PatchProposal`].
    VerifyPatchRequested { actor: ActorPath, request_id: u64, sender: ActorPath, proposal: Box<PatchProposal> },
    /// An agent persisted an opaque ADR-0063 envelope checkpoint of its durable state.
    StateSaved { actor: ActorPath, state_envelope: Bytes },
    /// A registered concrete agent actor instance terminated and was cleaned up.
    Unregistered { actor: ActorPath, concrete: ActorPath },
}

type ColonyBridgeHearing = (AgentBusEvent,);

#[derive(Bound)]
#[kind(name = "bloomery.agent.registered_entry")]
struct RegisteredAgent {
    actor: ProtocolRef<AgentActor>,
    concrete_path: ActorPath,
    logical_path: ActorPath,
    label: Str,
    subscriptions: Vec<KindKey>,
    status: AgentStatus,
}

#[derive(Bound)]
#[kind(name = "bloomery.agent.tools_entry")]
struct OfferedTools {
    revision: u64,
    session_tools: Vec<ToolSheet>,
    colony_tools: Vec<ToolSheet>,
    worker: ProtocolRef<Tooling>,
}

/// Root colony bus coordinating live `#[agent]` actors, offered [`Tooling`] workers, event fanout, uniform logical
/// [`ActorPath`] mail routing, and host bridges (Bloomery ADR-0005, ADR-0006).
///
/// Guest `#[agent]` actors depend only on the narrow [`AgentGuest`] protocol on `AgentBus`. `AgentBus` owns zero
/// mailbox state — mail addressed to `HumanActor`'s logical [`ActorPath`] delivers directly to live `HumanActor`.
#[derive(Bound)]
#[kind(name = "bloomery.agent.bus")]
pub struct AgentBus {
    agents: Subscribers<AgentActor>,
    bridges: Subscribers<ColonyBridgeHearing>,
    registered: Vec<RegisteredAgent>,
    offered_tools: BTreeMap<ActorPath, OfferedTools>,
    next_tools_revision: u64,
}

impl AgentBus {
    fn paths_for_actor_id(&self, actor_id: ActorId) -> Option<(ActorPath, ActorPath)> {
        self.registered
            .iter()
            .find(|entry| entry.actor.id() == actor_id)
            .map(|entry| (entry.logical_path.clone(), entry.concrete_path.clone()))
    }

    fn resolve_agent(&self, turn: &mut Turn<'_, Self>, target: &ActorPath) -> Option<ProtocolRef<AgentActor>> {
        self.resolve_agent_with_path(turn, target).map(|(actor, _)| actor)
    }

    fn resolve_agent_with_path(
        &self,
        turn: &mut Turn<'_, Self>,
        target: &ActorPath,
    ) -> Option<(ProtocolRef<AgentActor>, ActorPath)> {
        if let Some(erased) = resolve_logical_path(turn, target) {
            if let Some(entry) = self.registered.iter().rev().find(|entry| entry.actor.id() == erased.id()) {
                return Some((entry.actor, entry.logical_path.clone()));
            }
            if let Some(casted) = turn.cast::<AgentActor>(erased) {
                let logical = turn.path_of(erased).map_or_else(|| target.clone(), |path| logical_actor_path(&path));
                return Some((casted, logical));
            }
        }
        if let Some(entry) =
            self.registered.iter().rev().find(|entry| entry.concrete_path == *target || entry.logical_path == *target)
        {
            return Some((entry.actor, entry.logical_path.clone()));
        }
        self.resolve_relative_agent(turn, target)
    }

    fn resolve_relative_agent(
        &self,
        turn: &mut Turn<'_, Self>,
        target: &ActorPath,
    ) -> Option<(ProtocolRef<AgentActor>, ActorPath)> {
        let mut checked_supervisors: Vec<ActorPath> = Vec::new();
        for entry in self.registered.iter().rev() {
            let supervisor = colony_supervisor(&entry.logical_path);
            if !entry.logical_path.is_beneath(&supervisor) || checked_supervisors.contains(&supervisor) {
                continue;
            }
            checked_supervisors.push(supervisor.clone());
            let Ok(expanded) = parse_relative_path(&supervisor, target.as_str()) else {
                continue;
            };
            if let Some(matched) = self
                .registered
                .iter()
                .rev()
                .find(|candidate| candidate.logical_path == expanded || candidate.concrete_path == expanded)
            {
                return Some((matched.actor, matched.logical_path.clone()));
            }
            if let Some(erased) = resolve_logical_path(turn, &expanded) {
                if let Some(matched) =
                    self.registered.iter().rev().find(|candidate| candidate.actor.id() == erased.id())
                {
                    return Some((matched.actor, matched.logical_path.clone()));
                }
                if let Some(casted) = turn.cast::<AgentActor>(erased) {
                    return Some((casted, expanded));
                }
            }
        }
        None
    }

    fn concrete_path_for(&self, turn: &Turn<'_, Self>, target: &ActorPath) -> Option<ActorPath> {
        if let Some(erased) = resolve_logical_path(turn, target)
            && let Some(path) = turn.path_of(erased)
        {
            return Some(path);
        }
        if let Some(entry) =
            self.registered.iter().rev().find(|entry| entry.concrete_path == *target || entry.logical_path == *target)
        {
            return Some(entry.concrete_path.clone());
        }
        let mut checked_supervisors: Vec<ActorPath> = Vec::new();
        for entry in self.registered.iter().rev() {
            let supervisor = colony_supervisor(&entry.logical_path);
            if !entry.logical_path.is_beneath(&supervisor) || checked_supervisors.contains(&supervisor) {
                continue;
            }
            checked_supervisors.push(supervisor.clone());
            let Ok(expanded) = parse_relative_path(&supervisor, target.as_str()) else {
                continue;
            };
            if let Some(matched) = self
                .registered
                .iter()
                .rev()
                .find(|candidate| candidate.logical_path == expanded || candidate.concrete_path == expanded)
            {
                return Some(matched.concrete_path.clone());
            }
            if let Some(erased) = resolve_logical_path(turn, &expanded)
                && let Some(path) = turn.path_of(erased)
            {
                return Some(path);
            }
        }
        None
    }

    fn emit_bridge(&self, event: &AgentBusEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.bridges.references().is_empty() {
            turn.to(&self.bridges).send(event)?;
        }
        Ok(())
    }

    fn sender_paths(&self, turn: &Turn<'_, Self>) -> Option<(ActorPath, ActorPath)> {
        if let Some(found) = self.paths_for_actor_id(turn.from().id()) {
            return Some(found);
        }
        let concrete = turn.path_of(*turn.from())?;
        Some((concrete.clone(), concrete))
    }

    fn logical_path_for(&self, concrete: &ActorPath, keyed: AgentKeyed) -> ActorPath {
        let logical_last = strip_generation_segment(&concrete.last(), keyed);
        match concrete.parent() {
            Some(parent_concrete) => {
                let parent_logical = self
                    .registered
                    .iter()
                    .rev()
                    .find(|entry| entry.concrete_path == parent_concrete)
                    .map_or(parent_concrete, |entry| entry.logical_path.clone());
                parent_logical.child(&logical_last).unwrap_or_else(|_| concrete.clone())
            }
            None => ActorPath::from_root(&logical_last),
        }
    }
}

#[actor]
impl AgentBus {
    fn begin(_: AgentBusConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self {
            agents: Subscribers::new(),
            bridges: Subscribers::new(),
            registered: Vec::new(),
            offered_tools: BTreeMap::new(),
            next_tools_revision: 0,
        })
    }

    #[tell]
    fn register_agent(
        &mut self,
        register: RegisterAgent,
        turn: &mut Turn<'_, Self, Speaks<AgentActor>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.agents.subscribe(turn, who);
        let Some(concrete_path) = turn.path_of(who.into()) else {
            return Ok(());
        };
        let logical_path = self.logical_path_for(&concrete_path, register.keyed);
        self.registered.retain(|entry| entry.actor.id() != who.id() && entry.concrete_path != concrete_path);
        self.registered.push(RegisteredAgent {
            actor: who,
            concrete_path: concrete_path.clone(),
            logical_path: logical_path.clone(),
            label: register.label.clone(),
            subscriptions: register.subscriptions.clone(),
            status: AgentStatus::Resting,
        });
        if !self.bridges.references().is_empty() {
            turn.to(&self.bridges).send(&AgentBusEvent::Registered {
                actor: logical_path,
                concrete: concrete_path,
                label: register.label,
                default_prompt: register.default_prompt,
                subscriptions: register.subscriptions,
            })?;
        }
        Ok(())
    }

    #[tell]
    fn prompt_self(&mut self, prompt: PromptSelf, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((logical_path, concrete_path)) = self.sender_paths(turn) else {
            return Ok(());
        };
        if let Some(entry) = self.registered.iter_mut().find(|entry| entry.concrete_path == concrete_path) {
            entry.status = AgentStatus::Thinking;
        }
        self.emit_bridge(&AgentBusEvent::PromptRequested { actor: logical_path, request: prompt.request }, turn)
    }

    #[tell]
    fn interrupt_self(&mut self, _: InterruptSelf, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((logical_path, _)) = self.sender_paths(turn) else {
            return Ok(());
        };
        self.emit_bridge(&AgentBusEvent::InterruptRequested { actor: logical_path }, turn)
    }

    #[tell]
    fn compact_self(&mut self, _: CompactSelf, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((logical_path, _)) = self.sender_paths(turn) else {
            return Ok(());
        };
        self.emit_bridge(&AgentBusEvent::CompactRequested { actor: logical_path }, turn)
    }

    #[tell]
    fn hibernate_self(&mut self, _: HibernateSelf, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((logical_path, concrete_path)) = self.sender_paths(turn) else {
            return Ok(());
        };
        if let Some(entry) = self.registered.iter_mut().find(|entry| entry.concrete_path == concrete_path) {
            entry.status = AgentStatus::Resting;
        }
        self.emit_bridge(&AgentBusEvent::HibernateRequested { actor: logical_path }, turn)
    }

    #[tell]
    fn send_mail(&mut self, send: SendMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((logical_path, _)) = self.sender_paths(turn) else {
            return Ok(());
        };
        let mut mail = send.mail;
        mail.sender = logical_path.clone();
        let resolved_to = if let Some((actor, canonical_logical)) = self.resolve_agent_with_path(turn, &send.to) {
            turn.to(actor).send(&mail)?;
            canonical_logical
        } else {
            turn.log(
                Level::Warn,
                format_args!("AgentBus dropped mail from `{logical_path}` to unresolved target `{}`", send.to),
            );
            send.to
        };
        self.emit_bridge(&AgentBusEvent::MailSent { actor: logical_path, to: resolved_to, mail }, turn)
    }

    #[tell]
    fn offer_agent_tools(&mut self, offer: OfferAgentTools, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((logical_path, concrete_path)) = self.sender_paths(turn) else {
            return Ok(());
        };
        if let Err(reason) = validate_agent_tools(&offer.session_tools, &offer.colony_tools, offer.worker) {
            return self.emit_bridge(&AgentBusEvent::ToolsRefused { actor: logical_path, reason }, turn);
        }

        self.next_tools_revision = self.next_tools_revision.saturating_add(1);
        let revision = self.next_tools_revision;
        let session_tools = offer.session_tools;
        let colony_tools = offer.colony_tools;
        let worker = offer.worker;
        self.offered_tools.insert(
            concrete_path.clone(),
            OfferedTools { revision, session_tools: session_tools.clone(), colony_tools: colony_tools.clone(), worker },
        );
        self.emit_bridge(
            &AgentBusEvent::ToolsChanged {
                actor: logical_path,
                concrete: concrete_path,
                revision,
                session_tools,
                colony_tools,
                worker: ToolsEndpoint::Offered(worker),
            },
            turn,
        )
    }

    #[tell]
    fn withdraw_agent_tools(&mut self, _: WithdrawAgentTools, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((logical_path, concrete_path)) = self.sender_paths(turn) else {
            return Ok(());
        };
        if self.offered_tools.remove(&concrete_path).is_none() {
            return Ok(());
        }
        self.next_tools_revision = self.next_tools_revision.saturating_add(1);
        let revision = self.next_tools_revision;
        self.emit_bridge(
            &AgentBusEvent::ToolsChanged {
                actor: logical_path,
                concrete: concrete_path,
                revision,
                session_tools: Vec::new(),
                colony_tools: Vec::new(),
                worker: ToolsEndpoint::Withdrawn,
            },
            turn,
        )
    }

    #[tell]
    fn spawn_child(&mut self, spawn_req: SpawnChild, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((logical_path, _)) = self.sender_paths(turn) else {
            return Ok(());
        };
        self.emit_bridge(&AgentBusEvent::SpawnRequested { actor: logical_path, spec: spawn_req.spec }, turn)
    }

    #[tell]
    fn schedule_self(&mut self, sched: ScheduleSelf, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((logical_path, _)) = self.sender_paths(turn) else {
            return Ok(());
        };
        self.emit_bridge(
            &AgentBusEvent::TimerScheduled {
                actor: logical_path,
                delay_millis: sched.delay_millis,
                token: sched.token,
            },
            turn,
        )
    }

    #[tell]
    fn report_status(&mut self, report: ReportStatus, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((logical_path, concrete_path)) = self.sender_paths(turn) else {
            return Ok(());
        };
        if let Some(entry) = self.registered.iter_mut().find(|entry| entry.concrete_path == concrete_path) {
            entry.status = report.status;
        }
        self.emit_bridge(
            &AgentBusEvent::StatusReported { actor: logical_path, status: report.status, detail: report.detail },
            turn,
        )
    }

    #[tell]
    fn set_code_source(&mut self, set: SetCodeSource, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((logical_path, _)) = self.sender_paths(turn) else {
            return Ok(());
        };
        self.emit_bridge(&AgentBusEvent::CodeSourceChanged { actor: logical_path, source: set.source }, turn)
    }

    #[tell]
    fn verify_patch_proposal(&mut self, verify: VerifyPatchProposal, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((logical_path, _)) = self.sender_paths(turn) else {
            return Ok(());
        };
        self.emit_bridge(
            &AgentBusEvent::VerifyPatchRequested {
                actor: logical_path,
                request_id: verify.request_id,
                sender: verify.sender,
                proposal: Box::new(verify.proposal),
            },
            turn,
        )
    }

    #[tell]
    fn save_state(&mut self, save: SaveAgentState, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((logical_path, _)) = self.sender_paths(turn) else {
            return Ok(());
        };
        let len = turn.read(&save.state_envelope).len();
        if len == 0 || len > MAX_AGENT_STATE_BYTES {
            turn.log(
                Level::Warn,
                format_args!("AgentBus ignored state checkpoint from `{logical_path}` ({len} bytes)"),
            );
            return Ok(());
        }
        self.emit_bridge(&AgentBusEvent::StateSaved { actor: logical_path, state_envelope: save.state_envelope }, turn)
    }

    #[tell]
    fn deliver_mail(&mut self, deliver: DeliverMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.resolve_agent(turn, &deliver.to) {
            turn.to(actor).send(&deliver.mail)?;
        } else {
            turn.log(
                Level::Warn,
                format_args!(
                    "AgentBus dropped host-delivered mail from `{}` to unresolved target `{}`",
                    deliver.mail.sender, deliver.to,
                ),
            );
        }
        Ok(())
    }

    #[tell]
    fn deliver_event(&mut self, deliver: DeliverEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.resolve_agent(turn, &deliver.target) {
            turn.to(actor).send(&deliver.event)?;
        }
        Ok(())
    }

    #[tell]
    fn broadcast_event(&mut self, broadcast: BroadcastEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for entry in &self.registered {
            if entry.subscriptions.contains(&broadcast.event.kind_key) {
                turn.to(entry.actor).send(&broadcast.event)?;
            }
        }
        Ok(())
    }

    #[tell]
    fn deliver_turn_done(&mut self, deliver: DeliverTurnDone, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.resolve_agent(turn, &deliver.target) {
            turn.to(actor).send(&deliver.done)?;
        }
        Ok(())
    }

    #[tell]
    fn deliver_timer(&mut self, deliver: DeliverTimer, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.resolve_agent(turn, &deliver.target) {
            turn.to(actor).send(&AgentTimer { token: deliver.token })?;
        }
        Ok(())
    }

    #[tell]
    fn deliver_control(&mut self, deliver: DeliverControl, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.resolve_agent(turn, &deliver.target) {
            turn.to(actor).send(&deliver.control)?;
        }
        Ok(())
    }

    #[tell]
    fn deliver_identity(&mut self, deliver: DeliverIdentity, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.resolve_agent(turn, &deliver.target) {
            turn.to(actor).send(&deliver.identity)?;
        }
        Ok(())
    }

    #[tell]
    fn deliver_patch_verified(
        &mut self,
        deliver: DeliverPatchVerified,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(actor) = self.resolve_agent(turn, &deliver.target) {
            turn.to(actor).send(&deliver.verified)?;
        }
        Ok(())
    }

    #[tell]
    fn deliver_state_restore(&mut self, deliver: DeliverStateRestore, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.resolve_agent(turn, &deliver.target) {
            turn.to(actor).send(&deliver.restore)?;
        }
        Ok(())
    }

    #[tell]
    fn subscribe_colony_bridge(
        &mut self,
        _: SubscribeColonyBridge,
        turn: &mut Turn<'_, Self, Speaks<ColonyBridgeHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.bridges.subscribe(turn, who);
        Ok(())
    }

    #[request]
    fn read_agent_tools(
        &mut self,
        query: ReadAgentTools,
        turn: &mut Turn<'_, Self>,
    ) -> Result<AgentToolsSnapshot, Fault> {
        let Some(concrete_path) = self.concrete_path_for(turn, &query.target) else {
            return Ok(AgentToolsSnapshot::default());
        };
        let Some(entry) = self.offered_tools.get(&concrete_path) else {
            return Ok(AgentToolsSnapshot::default());
        };
        Ok(AgentToolsSnapshot {
            revision: entry.revision,
            session_tools: entry.session_tools.clone(),
            colony_tools: entry.colony_tools.clone(),
            worker: ToolsEndpoint::Offered(entry.worker),
        })
    }

    #[ended]
    fn actor_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let _ = self.agents.ended(&ended);
        let _ = self.bridges.ended(&ended);
        let Some(pos) = self.registered.iter().position(|entry| entry.actor.id() == ended.actor().id()) else {
            return Ok(());
        };
        let removed = self.registered.remove(pos);
        let had_tools = self.offered_tools.remove(&removed.concrete_path).is_some();
        let newer_live_has_tools = self.registered.iter().any(|entry| {
            entry.logical_path == removed.logical_path && self.offered_tools.contains_key(&entry.concrete_path)
        });
        if had_tools && !newer_live_has_tools {
            self.next_tools_revision = self.next_tools_revision.saturating_add(1);
            let revision = self.next_tools_revision;
            self.emit_bridge(
                &AgentBusEvent::ToolsChanged {
                    actor: removed.logical_path.clone(),
                    concrete: removed.concrete_path.clone(),
                    revision,
                    session_tools: Vec::new(),
                    colony_tools: Vec::new(),
                    worker: ToolsEndpoint::Withdrawn,
                },
                turn,
            )?;
        }
        self.emit_bridge(
            &AgentBusEvent::Unregistered { actor: removed.logical_path, concrete: removed.concrete_path },
            turn,
        )
    }
}

/// Validates an [`OfferAgentTools`] payload through `aethereal_tools::Table` so agent tool schemas and names follow
/// the exact same rules as `Mcp` and `Tools`.
fn validate_agent_tools(
    session_tools: &[ToolSheet],
    colony_tools: &[ToolSheet],
    worker: ProtocolRef<Tooling>,
) -> Result<(), Str> {
    if session_tools.is_empty() && colony_tools.is_empty() {
        return Err(Str::from_static("at least one tool sheet is required; use WithdrawAgentTools to clear"));
    }
    let mut combined = Vec::with_capacity(session_tools.len().saturating_add(colony_tools.len()));
    for sheet in session_tools.iter().chain(colony_tools.iter()) {
        if RESERVED_AGENT_TOOL_NAMES.contains(&sheet.name.as_str()) {
            return Err(text!("tool name `{}` is reserved for the fixed colony toolset", sheet.name));
        }
        combined.push(sheet.clone());
    }

    let mut table = Table::new();
    match table.take(combined, worker, MAX_AGENT_TOOLS_PER_AGENT) {
        Offered::Yes => Ok(()),
        Offered::Taken => Err(Str::from_static("duplicate tool name in agent tool offer")),
        Offered::BadName => Err(Str::from_static("invalid tool name in agent tool offer")),
        Offered::NotAnObject => Err(Str::from_static("agent tool input schema must describe a JSON object")),
        Offered::BadFlags => Err(Str::from_static("agent tool flags do not match its input schema")),
        Offered::Full => Err(text!("agent exceeded the limit of {MAX_AGENT_TOOLS_PER_AGENT} tools")),
        Offered::Unwritable => Err(Str::from_static("agent tool schema could not be written as JSON Schema")),
    }
}

#[cfg(feature = "host")]
impl<H: aethereal_substrate::Host> aethereal_substrate::Bootstrap<H> for AgentBus {
    const SECTION: &'static str = "agent_bus";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut aethereal_substrate::Bootstrapping<'_, H, Self>,
    ) -> Result<(), aethereal_substrate::Unbuilt> {
        cx.begin(&(), AgentBusConfig)?;
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::{AgentId, AgentLifetime, DefaultAgent, DefaultAgentConfig};
    use aethereal_actor::{ActorRef, Answered, Reply, path};
    use aethereal_bloomery_journal::{AgentSessionId, Batch, Blob, Seq};
    use aethereal_data::{Budget, Kind, PathSegment, from_bytes, to_bytes};
    use aethereal_substrate::Engine;
    use aethereal_substrate::harness::{Bench, Harness, Unheard};
    use aethereal_tools::{Call, Called, Caller, ToolSpec, tools};
    use core::num::NonZeroUsize;
    use std::format;

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.sample_event")]
    struct SampleBuildEvent {
        failed: bool,
    }

    /// Resets the watchdog's error budget.
    #[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
    #[kind(name = "bloomery.agent.test.reset_in")]
    #[tool(name = "reset_budget", output = ResetOut)]
    struct ResetIn {
        /// New budget ceiling to apply.
        budget: u32,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.reset_out")]
    struct ResetOut {
        previous: u32,
        current: u32,
    }

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.watchdog_cfg")]
    struct WatchdogCfg {
        budget: u32,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.spawn_sub_watchdog")]
    struct SpawnSubWatchdog {
        key: u64,
        budget: u32,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.send_to_path")]
    struct SendToPath {
        to: ActorPath,
        body: Str,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.sub_watchdog")]
    struct SubWatchdog {
        budget: u32,
        mail_seen: u32,
        events_seen: u32,
    }

    #[crate::agent(
        crate = crate,
        label = "SubWatchdog",
        on = [SampleBuildEvent],
        bundle = false,
    )]
    #[actor(parent = Anywhere, key = u64)]
    impl SubWatchdog {
        fn begin(cfg: WatchdogCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            begin(turn)?;
            Ok(Self { budget: cfg.budget, mail_seen: 0, events_seen: 0 })
        }

        #[agent]
        fn on_mail(&mut self, mail: AgentMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.mail_seen += 1;
            if mail.body.as_str().starts_with("hop:") {
                report_status(turn, AgentStatus::Reflex, mail.body)?;
            }
            Ok(())
        }

        #[agent]
        fn on_event(&mut self, event: AgentEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.events_seen += 1;
            if event.is_kind::<SampleBuildEvent>() {
                report_status(turn, AgentStatus::Reflex, text!("sub_event:{}", event.seq.value()))?;
            }
            Ok(())
        }
    }

    crate::impl_agent_handlers!(SubWatchdog);

    #[derive(Debug, Clone, PartialEq, Eq, Plain, aethereal_data::Migrate)]
    #[kind(name = "bloomery.agent.test.watchdog_state")]
    struct WatchdogSavedState {
        budget: u32,
        mail_seen: u32,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.save_checkpoint")]
    struct SaveCheckpoint;

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.watchdog")]
    struct Watchdog {
        budget: u32,
        mail_seen: u32,
        events_seen: u32,
        turns_done: u32,
        timers_fired: u32,
        paused: bool,
    }

    #[crate::agent(
        crate = crate,
        label = "Watchdog",
        prompt = "Monitor build health and escalate regressions.",
        on = [SampleBuildEvent],
    )]
    #[tools]
    #[actor(parent = Anywhere, key = u64, spawns(SubWatchdog))]
    impl Watchdog {
        fn begin(cfg: WatchdogCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            begin(turn)?;
            offer_tools(turn, Self::tool_sheets(), turn.me().protocol())?;
            Ok(Self { budget: cfg.budget, mail_seen: 0, events_seen: 0, turns_done: 0, timers_fired: 0, paused: false })
        }

        /// Resets this watchdog's error budget and returns the previous and updated values.
        #[agent(shared)]
        #[tool(spec)]
        fn reset_budget(&mut self, input: ResetIn) -> ResetOut {
            let previous = self.budget;
            self.budget = input.budget;
            ResetOut { previous, current: self.budget }
        }

        /// Session-local helper verifying unmarked `#[tool]` methods stay out of `SHARED_TOOLS`.
        #[tool]
        fn local_scratch(&self) -> u32 {
            self.budget
        }

        #[tell]
        fn spawn_sub(&mut self, req: SpawnSubWatchdog, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let _ = turn.spawn::<SubWatchdog>(&req.key, WatchdogCfg { budget: req.budget });
            Ok(())
        }

        #[tell]
        fn send_to_path(&mut self, req: SendToPath, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            send_mail(turn, req.to, AgentMail::new(turn.path().clone(), req.body))
        }

        #[tell]
        fn save_checkpoint(&mut self, _: SaveCheckpoint, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            save_state(turn, &WatchdogSavedState { budget: self.budget, mail_seen: self.mail_seen })
        }

        #[agent]
        fn on_restore_state(&mut self, restore: AgentStateRestore, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let raw = turn.read(&restore.state_envelope);
            if let Ok(saved) = aethereal_data::from_envelope_bytes::<WatchdogSavedState>(
                raw,
                &mut aethereal_data::Budget::new(MAX_AGENT_STATE_BYTES),
            ) {
                self.budget = saved.budget;
                self.mail_seen = saved.mail_seen;
            }
            Ok(())
        }

        #[agent]
        fn on_mail(&mut self, mail: AgentMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.mail_seen += 1;
            if mail.body.as_str() == "wake" {
                prompt(turn, Str::from_static("Inspect latest failure"))?;
                schedule_after(turn, 500, TimerToken::new(9))?;
            } else if mail.body.as_str().starts_with("hop:") {
                report_status(turn, AgentStatus::Reflex, mail.body)?;
            }
            Ok(())
        }

        #[agent]
        fn on_event(&mut self, event: AgentEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.events_seen += 1;
            if event.is_kind::<SampleBuildEvent>() {
                report_status(turn, AgentStatus::Reflex, text!("event:{}", event.seq.value()))?;
            }
            Ok(())
        }

        #[agent]
        fn on_turn_done(&mut self, done: TurnDone, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.turns_done += 1;
            if done.succeeded() {
                let target = crate::colony_human_path(turn.path());
                send_mail(turn, target, AgentMail::new(turn.path().clone(), done.summary))?;
            }
            Ok(())
        }

        #[agent]
        fn on_timer(&mut self, token: TimerToken, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.timers_fired += 1;
            report_status(turn, AgentStatus::Reflex, text!("timer {}", token.raw()))?;
            Ok(())
        }

        #[agent]
        fn on_control(&mut self, control: AgentControl, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            if matches!(control, AgentControl::Pause) {
                self.paused = true;
                interrupt(turn)?;
            }
            Ok(())
        }
    }

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.probe_cfg")]
    struct ProbeCfg;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.spawn_watchdog")]
    struct SpawnWatchdog {
        key: u64,
        budget: u32,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.spawn_default")]
    struct SpawnDefault {
        key: u64,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.call_reset")]
    struct CallReset {
        target: ActorPath,
        budget: u32,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.read_events")]
    struct ReadEvents;

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.events_out")]
    struct EventsOut {
        events: Vec<Str>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.probe_err")]
    struct ProbeErr(Str);

    #[derive(Bound)]
    #[kind(name = "bloomery.agent.test.pending_call")]
    enum PendingToolCall {
        Idle,
        Waiting { held: aethereal_actor::Held<ResetOut>, budget: u32 },
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agents.default_agent")]
    struct FakeDefaultStarter {
        received: Vec<Str>,
    }

    #[crate::agent(crate = crate, label = "DefaultStarter", bundle = false)]
    #[actor(parent = Anywhere, key = u64)]
    impl FakeDefaultStarter {
        fn begin(_: ProbeCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            begin(turn)?;
            Ok(Self { received: Vec::new() })
        }

        #[agent]
        fn on_mail(&mut self, mail: AgentMail, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.received.push(mail.body);
            Ok(())
        }
    }

    crate::impl_agent_handlers!(FakeDefaultStarter);

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agents.human")]
    struct StarterHuman {
        received: Vec<Str>,
    }

    #[crate::agent(crate = crate, label = "StarterHuman", bundle = false)]
    #[actor(parent = Anywhere)]
    impl StarterHuman {
        fn begin(_: ProbeCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            begin(turn)?;
            Ok(Self { received: Vec::new() })
        }

        #[agent]
        fn on_mail(&mut self, mail: AgentMail, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.received.push(mail.body);
            Ok(())
        }
    }

    crate::impl_agent_handlers!(StarterHuman);

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.spawn_starter_human")]
    struct SpawnStarterHuman;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.spawn_starter_default")]
    struct SpawnStarterDefault {
        key: u64,
    }

    #[derive(Bound)]
    #[kind(name = "bloomery.agent.test.probe")]
    struct ColonyProbe {
        events: Vec<Str>,
        saved_envelopes: Vec<(ActorPath, Bytes)>,
        pending_tool: PendingToolCall,
        watchdogs: Vec<ActorRef<Watchdog>>,
        defaults: Vec<ActorRef<DefaultAgent>>,
        starter_humans: Vec<ActorRef<StarterHuman>>,
        starter_defaults: Vec<ActorRef<FakeDefaultStarter>>,
    }

    #[actor(spawns(Watchdog, DefaultAgent, StarterHuman, FakeDefaultStarter), depends(AgentBus))]
    impl ColonyProbe {
        fn begin(_: ProbeCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(path::<AgentBus>(())).send(&SubscribeColonyBridge)?;
            Ok(Self {
                events: Vec::new(),
                saved_envelopes: Vec::new(),
                pending_tool: PendingToolCall::Idle,
                watchdogs: Vec::new(),
                defaults: Vec::new(),
                starter_humans: Vec::new(),
                starter_defaults: Vec::new(),
            })
        }

        #[tell]
        fn on_bus_event(&mut self, event: AgentBusEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let tag = match event {
                AgentBusEvent::Registered { label, .. } => text!("registered:{label}"),
                AgentBusEvent::PromptRequested { request, .. } => text!("prompt:{}", request.text),
                AgentBusEvent::InterruptRequested { .. } => Str::from_static("interrupt"),
                AgentBusEvent::CompactRequested { .. } => Str::from_static("compact"),
                AgentBusEvent::HibernateRequested { .. } => Str::from_static("hibernate"),
                AgentBusEvent::MailSent { to, mail, .. } => text!("mail:{to}:{}", mail.body),
                AgentBusEvent::ToolsChanged { session_tools, colony_tools, .. } => {
                    text!("tools:{}:{}", session_tools.len(), colony_tools.len())
                }
                AgentBusEvent::CodeSourceChanged { source, .. } => text!("code_source:{source:?}"),
                AgentBusEvent::ToolsRefused { reason, .. } => text!("tools_refused:{reason}"),
                AgentBusEvent::SpawnRequested { spec, .. } => text!("spawn:{}", spec.label),
                AgentBusEvent::TimerScheduled { delay_millis, token, .. } => {
                    text!("timer:{delay_millis}:{}", token.raw())
                }
                AgentBusEvent::StatusReported { status, detail, .. } => text!("status:{}:{detail}", status.label()),
                AgentBusEvent::StateSaved { actor, state_envelope } => {
                    let len = turn.read(&state_envelope).len();
                    self.saved_envelopes.push((actor, state_envelope));
                    text!("state_saved:{len}")
                }
                AgentBusEvent::VerifyPatchRequested { .. } | AgentBusEvent::Unregistered { .. } => {
                    Str::from_static("unregistered")
                }
            };
            self.events.push(tag);
            Ok(())
        }

        #[tell]
        fn spawn_watchdog(&mut self, req: SpawnWatchdog, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let Ok(actor) = turn.spawn::<Watchdog>(&req.key, WatchdogCfg { budget: req.budget }) else {
                return Err(Fault::new(&ProbeErr(Str::from_static("failed to spawn Watchdog")))?);
            };
            self.watchdogs.push(actor);
            Ok(())
        }

        #[tell]
        fn spawn_default(&mut self, req: SpawnDefault, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let Ok(actor) = turn.spawn::<DefaultAgent>(&req.key, DefaultAgentConfig) else {
                return Err(Fault::new(&ProbeErr(Str::from_static("failed to spawn DefaultAgent")))?);
            };
            self.defaults.push(actor);
            Ok(())
        }

        #[tell]
        fn spawn_starter_human(&mut self, _: SpawnStarterHuman, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let Ok(actor) = turn.spawn::<StarterHuman>(&(), ProbeCfg) else {
                return Err(Fault::new(&ProbeErr(Str::from_static("failed to spawn StarterHuman")))?);
            };
            self.starter_humans.push(actor);
            Ok(())
        }

        #[tell]
        fn spawn_starter_default(&mut self, req: SpawnStarterDefault, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let Ok(actor) = turn.spawn::<FakeDefaultStarter>(&req.key, ProbeCfg) else {
                return Err(Fault::new(&ProbeErr(Str::from_static("failed to spawn FakeDefaultStarter")))?);
            };
            self.starter_defaults.push(actor);
            Ok(())
        }

        #[request]
        fn call_reset(&mut self, req: CallReset, turn: &mut Turn<'_, Self>) -> Result<Reply<ResetOut>, Fault> {
            let (held, later) = turn.hold();
            self.pending_tool = PendingToolCall::Waiting { held, budget: req.budget };
            turn.to(path::<AgentBus>(())).ask_bare(&ReadAgentTools { target: req.target })?;
            Ok(Reply::Later(later))
        }

        #[answer]
        fn got_tools(
            &mut self,
            answered: Answered<AgentToolsSnapshot>,
            turn: &mut Turn<'_, Self>,
        ) -> Result<(), Fault> {
            let Answered::Yes(snapshot) = answered else {
                return Err(Fault::new(&ProbeErr(Str::from_static("ReadAgentTools ask failed")))?);
            };
            let ToolsEndpoint::Offered(worker) = snapshot.worker else {
                return Err(Fault::new(&ProbeErr(Str::from_static("watchdog did not offer tools")))?);
            };
            let PendingToolCall::Waiting { budget, .. } = &self.pending_tool else {
                return Ok(());
            };
            let bytes = to_bytes(&ResetIn { budget: *budget })?;
            let Ok(input) = turn.put(bytes) else {
                return Err(Fault::new(&ProbeErr(Str::from_static("put tool input failed")))?);
            };
            turn.to(worker).ask_bare(&Call { tool: Str::from_static("reset_budget"), input, caller: Caller::Owner })?;
            Ok(())
        }

        #[answer]
        fn got_called(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let PendingToolCall::Waiting { held, .. } =
                core::mem::replace(&mut self.pending_tool, PendingToolCall::Idle)
            else {
                return Ok(());
            };
            let Answered::Yes(Called::Output(bytes)) = answered else {
                return Err(Fault::new(&ProbeErr(Str::from_static("tool call did not return Output")))?);
            };
            let raw = turn.read(&bytes);
            let out: ResetOut = from_bytes(raw, &mut Budget::new(4096))?;
            turn.answer(held, &out)?;
            Ok(())
        }

        #[request]
        fn read_events(&mut self, _: ReadEvents) -> Result<EventsOut, Fault> {
            Ok(EventsOut { events: self.events.clone() })
        }
    }

    #[test]
    fn stacked_agent_tools_bus_roundtrip_and_multi_hop_logical_routing() -> Result<(), Unheard> {
        // Catches broken `#[agent]` + `#[tools]` + `#[actor]` stacking, `AgentGuest`/`AgentActor` wiring,
        // `AgentEvent` subscription broadcast, or multi-hop logical `ActorPath` mail routing across replaceable
        // ancestors (Bloomery ADR-0005).
        assert_eq!(Watchdog::LABEL, "Watchdog");
        assert_eq!(Watchdog::DEFAULT_PROMPT, "Monitor build health and escalate regressions.");
        assert_eq!(Watchdog::SUBSCRIPTIONS, &[SampleBuildEvent::KEY]);
        assert_eq!(Watchdog::SHARED_TOOLS, &["reset_budget"]);
        assert_eq!(Watchdog::CRATE_NAME, "aethereal-bloomery-agent");
        assert_eq!(Watchdog::SOURCE_FILE, file!());

        let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
            .with_cycle::<()>()
            .add_root::<AgentBus>(&(), AgentBusConfig)?
            .add_root::<ColonyProbe>(&(), ProbeCfg)?
            .ready();
        let mut harness = Harness::<Bench>::bare(engine)?;
        harness.settle();
        let bus = harness.root::<AgentBus>();
        let probe = harness.root::<ColonyProbe>();

        let probe_root = ActorPath::from_root(&PathSegment::new(ColonyProbe::NAME, &()));
        let human_logical = crate::colony_human_path(&probe_root);
        let parent_logical = probe_root.child(&PathSegment::new(Watchdog::NAME, &1_u64)).expect("parent logical");
        let child_logical = parent_logical.child(&PathSegment::new(SubWatchdog::NAME, &2_u64)).expect("child logical");
        let default_logical = probe_root.child(&PathSegment::new(DefaultAgent::NAME, &2_u64)).expect("default logical");

        harness.tell(probe, &SpawnWatchdog { key: 1, budget: 3 })?;
        harness.settle();

        let asked_reset = harness.ask(probe, &CallReset { target: parent_logical.clone(), budget: 10 })?;
        let reset = match harness.answer(asked_reset)? {
            Answered::Yes(reset) => reset,
            Answered::No(reason) => panic!("CallReset did not reply: {reason:?}"),
        };
        assert_eq!(reset, ResetOut { previous: 3, current: 10 });

        harness.tell(
            bus,
            &DeliverMail {
                to: parent_logical.clone(),
                mail: AgentMail::new(human_logical.clone(), Str::from_static("wake")),
            },
        )?;
        harness.tell(
            bus,
            &DeliverTurnDone {
                target: parent_logical.clone(),
                done: TurnDone::completed(
                    AgentSessionId::new(AgentId::new(11), 1),
                    Str::from_static("Build green after retry"),
                ),
            },
        )?;
        harness.tell(bus, &DeliverTimer { target: parent_logical.clone(), token: TimerToken::new(9) })?;
        harness.tell(bus, &DeliverControl { target: parent_logical.clone(), control: AgentControl::Pause })?;
        harness.settle();

        let parent_watchdog = harness.state(probe)?.watchdogs[0];
        harness.tell(parent_watchdog, &SpawnSubWatchdog { key: 2, budget: 5 })?;
        harness.settle();

        harness
            .tell(parent_watchdog, &SendToPath { to: child_logical.clone(), body: Str::from_static("hop:hello") })?;
        harness.settle();

        let mut batch = Batch::new();
        let payload = batch.stage(&Blob(b"event-payload".to_vec())).expect("stage payload");
        harness
            .tell(bus, &BroadcastEvent { event: AgentEvent::for_kind::<SampleBuildEvent>(Seq::new(42), payload) })?;
        harness.settle();

        let asked_events = harness.ask(probe, &ReadEvents)?;
        let Answered::Yes(recorded) = harness.answer(asked_events)? else {
            panic!("ReadEvents did not reply");
        };
        assert!(recorded.events.iter().any(|e| e.as_str() == "registered:Watchdog"));
        assert!(recorded.events.iter().any(|e| e.as_str() == "tools:1:1"));
        assert!(recorded.events.iter().any(|e| e.as_str() == "prompt:Inspect latest failure"));
        assert!(recorded.events.iter().any(|e| e.as_str() == "timer:500:9"));
        assert!(recorded.events.iter().any(|e| e.as_str() == "status:Reflex:timer 9"));
        assert!(recorded.events.iter().any(|e| e.as_str() == "status:Reflex:hop:hello"));
        assert!(recorded.events.iter().any(|e| e.as_str() == "status:Reflex:event:42"));
        assert!(recorded.events.iter().any(|e| e.as_str() == "status:Reflex:sub_event:42"));
        assert!(recorded.events.iter().any(|e| e.as_str() == "interrupt"));
        assert!(
            recorded.events.iter().any(|e| e.as_str() == format!("mail:{human_logical}:Build green after retry")),
            "Watchdog on_turn_done must address human by logical ActorPath: {:?}",
            recorded.events
        );

        harness.tell(probe, &SpawnDefault { key: 2 })?;
        harness.settle();
        harness.tell(
            bus,
            &DeliverMail { to: default_logical, mail: AgentMail::new(human_logical, Str::from_static("hello cortex")) },
        )?;
        harness.settle();

        let asked_after = harness.ask(probe, &ReadEvents)?;
        let Answered::Yes(after_default) = harness.answer(asked_after)? else {
            panic!("ReadEvents after DefaultAgent did not reply");
        };
        assert!(after_default.events.iter().any(|e| e.as_str() == "prompt:hello cortex"));

        let spec = SpawnAgentSpec::ephemeral(Watchdog::NAME, Str::from_static("Helper"))
            .with_prompt(Str::from_static("Check shader"));
        assert_eq!(spec.lifetime, AgentLifetime::Ephemeral);
        assert_eq!(spec.initial_prompt.as_str(), Some("Check shader"));
        Ok(())
    }

    #[test]
    fn agent_bus_resolves_colony_relative_paths_and_roundtrips_state_checkpoints() -> Result<(), Unheard> {
        // Catches silent drops when agents address peers or `human` using colony-relative paths (`"human"`,
        // `"default_agent:32"`, multi-hop relative paths), broken canonical `MailSent` bridge paths, or broken
        // `SaveAgentState` / `DeliverStateRestore` checkpoint delivery.
        let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
            .with_cycle::<()>()
            .add_root::<AgentBus>(&(), AgentBusConfig)?
            .add_root::<ColonyProbe>(&(), ProbeCfg)?
            .ready();
        let mut harness = Harness::<Bench>::bare(engine)?;
        harness.settle();
        let bus = harness.root::<AgentBus>();
        let probe = harness.root::<ColonyProbe>();

        harness.tell(probe, &SpawnWatchdog { key: 1, budget: 7 })?;
        harness.tell(probe, &SpawnStarterHuman)?;
        harness.tell(probe, &SpawnStarterDefault { key: 32 })?;
        harness.settle();

        let watchdog = harness.state(probe)?.watchdogs[0];
        let starter_human = harness.state(probe)?.starter_humans[0];
        let starter_default = harness.state(probe)?.starter_defaults[0];

        harness.tell(watchdog, &SpawnSubWatchdog { key: 2, budget: 5 })?;
        harness.settle();

        // Send mail using concise colony-relative paths (`"human"`, `"default_agent:32"`, and qualified relative).
        harness.tell(watchdog, &SendToPath { to: ActorPath::new("human"), body: Str::from_static("hello human") })?;
        harness.tell(
            watchdog,
            &SendToPath { to: ActorPath::new("default_agent:32"), body: Str::from_static("ping relative") },
        )?;
        harness.tell(
            watchdog,
            &SendToPath {
                to: ActorPath::new("bloomery.agent.test.watchdog:1/bloomery.agent.test.sub_watchdog:2"),
                body: Str::from_static("hop:relative-child"),
            },
        )?;
        harness.tell(
            watchdog,
            &SendToPath { to: ActorPath::new("default_agent:999"), body: Str::from_static("unresolved") },
        )?;
        harness.settle();

        assert_eq!(harness.state(starter_human)?.received.as_slice(), &[Str::from_static("hello human")]);
        assert_eq!(harness.state(starter_default)?.received.as_slice(), &[Str::from_static("ping relative")]);

        // ReadAgentTools + tool dispatch must also resolve colony-relative paths cleanly.
        let asked_reset =
            harness.ask(probe, &CallReset { target: ActorPath::new("bloomery.agent.test.watchdog:1"), budget: 19 })?;
        let Answered::Yes(reset) = harness.answer(asked_reset)? else {
            panic!("CallReset with relative path did not reply");
        };
        assert_eq!(reset, ResetOut { previous: 7, current: 19 });

        // Bridge `MailSent` events must carry the resolved canonical logical paths (not raw `"human"`).
        let probe_root = ActorPath::from_root(&PathSegment::new(ColonyProbe::NAME, &()));
        let canonical_human = crate::colony_human_path(&probe_root);
        let canonical_default =
            probe_root.child(&PathSegment::new(FakeDefaultStarter::NAME, &32_u64)).expect("default");
        let events = harness.state(probe)?.events.clone();
        assert!(events.iter().any(|e| e.as_str() == format!("mail:{canonical_human}:hello human")), "{events:?}");
        assert!(events.iter().any(|e| e.as_str() == format!("mail:{canonical_default}:ping relative")), "{events:?}");
        assert!(events.iter().any(|e| e.as_str() == "status:Reflex:hop:relative-child"), "{events:?}");

        // State checkpoint save -> restore across a fresh watchdog instance.
        harness.tell(watchdog, &SaveCheckpoint)?;
        harness.settle();
        let saved = harness.state(probe)?.saved_envelopes.last().cloned().expect("saved envelope");
        assert_eq!(saved.0, probe_root.child(&PathSegment::new(Watchdog::NAME, &1_u64)).expect("watchdog"));

        harness.tell(probe, &SpawnWatchdog { key: 9, budget: 0 })?;
        harness.settle();
        let fresh_watchdog = harness.state(probe)?.watchdogs[1];
        assert_eq!(harness.state(fresh_watchdog)?.budget, 0);

        harness.tell(
            bus,
            &DeliverStateRestore {
                target: ActorPath::new("bloomery.agent.test.watchdog:9"),
                restore: AgentStateRestore { state_envelope: saved.1 },
            },
        )?;
        harness.settle();
        assert_eq!(harness.state(fresh_watchdog)?.budget, 19);
        Ok(())
    }
}

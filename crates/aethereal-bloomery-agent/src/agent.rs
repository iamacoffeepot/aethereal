//! Inbound agent protocol ([`AgentActor`]), outbound colony protocol ([`AgentGuest`] on [`AgentBus`]), the [`Agent`]
//! lifecycle trait, ergonomic `&mut Turn` / `Mailing` helpers, and [`DefaultAgent`] (Bloomery ADR-0005).
//!
//! Together with [`AgentGuest`], this forms the bidirectional agent contract:
//! - Outbound (`agent -> AgentBus`): `path_as::<AgentBus, AgentGuest>(())`
//! - Inbound (`AgentBus` -> `agent`): [`AgentActor`] (`AgentMail`, `TurnDone`, `AgentTimer`, `AgentControl`, `AgentIdentity`)
//!
//! Single-agent crates stack `#[agent(label = "...", prompt = "...", on = [...])]` directly above `#[actor(...)]`
//! (and optionally `#[tools]` from `aethereal-tools` on the same `impl` block), call [`begin`] in `fn begin`, and
//! interact with their own LLM session and peer colony actors through the free helpers in this module.

pub use crate::agent_depends as depends;
pub use crate::agent_handles as handles;

use crate::{
    AgentControl, AgentIdentity, AgentMail, AgentStatus, AgentTimer, CodeSource, HumanInbox, InboxEntry, InboxEntryId,
    InboxEntryKind, PromptRequest, Recipient, SpawnAgentSpec, TimerToken, TurnDone,
};
use aethereal_actor::{
    Actor, Anywhere, Beginning, Conforms, DependsOnProtocol, Ended, Fault, Mailing, Portability, ProtocolRef, Speaks,
    Subscribers, SyncTurn, Turn, Upgrades, actor, path_as, protocol,
};
use aethereal_bloomery_journal::AgentId;
use aethereal_data::{ActorId, ActorPath, Bound, KindKey, Plain, Str, text};
use aethereal_tools::{Offered, Table, ToolSheet, Tooling};
use std::collections::BTreeMap;

/// Maximum number of live tools one agent may offer simultaneously through [`OfferAgentTools`].
pub const MAX_AGENT_TOOLS_PER_AGENT: usize = 64;

/// Fixed colony tool names reserved for LLM cortices through ACP / MCP (Bloomery ADR-0005 §2.4).
pub const RESERVED_AGENT_TOOL_NAMES: &[&str] =
    &["list_agents", "describe_agent", "call_agent_tool", "send_mail", "spawn_agent"];

/// Frozen host-to-agent inbound protocol pairing with [`AgentGuest`] (Bloomery ADR-0005).
///
/// Every agent registering with [`AgentBus`] must conform to `AgentActor`: handling [`AgentMail`], [`TurnDone`],
/// [`AgentTimer`], and [`AgentControl`]. [`AgentBus`]'s [`RegisterAgent`] handler enforces this contract at compile
/// time via `Speaks<AgentActor>`.
///
/// An actor that omits [`AgentControl`] fails to compile when registering with [`AgentBus`]:
///
/// ```compile_fail,E0277
/// use aethereal_actor::{Beginning, Fault, actor, path_as};
/// use aethereal_bloomery_agent::{AgentBus, AgentGuest, AgentMail, AgentTimer, RegisterAgent, TurnDone};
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
#[protocol(AgentMail, TurnDone, AgentTimer, AgentControl, AgentIdentity)]
pub struct AgentActor;

/// Lifecycle and reflex contract implemented by every programmable Bloomery `#[agent]` actor (Bloomery ADR-0005 §2.2).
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

    /// Handles incoming mail from [`Recipient::Human`] or another agent.
    fn on_mail(&mut self, _mail: AgentMail, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
    /// and its direct supervising parent (Bloomery ADR-0005 §2.8).
    fn on_identity(&mut self, _identity: AgentIdentity, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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

/// Sends asynchronous colony mail to another agent or to [`Recipient::Human`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.send_mail")]
pub struct SendMail {
    /// Typed addressee (`Recipient::Agent(id)` or `Recipient::Human`).
    pub recipient: Recipient,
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
    SetCodeSource
)]
pub struct AgentGuest;

/// Registers the calling [`Agent`] with [`AgentBus`] over [`AgentGuest`].
pub fn begin<'a, A, M, I>(turn: &mut M) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&RegisterAgent {
        label: Str::from_static(A::LABEL),
        default_prompt: Str::from_static(A::DEFAULT_PROMPT),
        subscriptions: A::SUBSCRIPTIONS.to_vec(),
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

/// Sends asynchronous mail with optional typed ADR-0063 data links to `recipient` (`AgentId` or `Human`).
pub fn send_mail<'a, A, M, I>(turn: &mut M, recipient: Recipient, mail: AgentMail) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&SendMail { recipient, mail })?;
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
/// [`AgentGuest`] (Bloomery ADR-0005 §2.8).
pub fn set_code_source<'a, A, M, I>(turn: &mut M, source: CodeSource) -> Result<(), Fault>
where
    A: Agent + Conforms<AgentActor> + DependsOnProtocol<AgentBus, AgentGuest, I>,
    M: Mailing<'a, A>,
{
    let bus = path_as::<AgentBus, AgentGuest>(());
    turn.toward(bus).send(&SetCodeSource { source })?;
    Ok(())
}

/// Dispatches [`AgentMail`] to [`Agent::on_mail`]. Invoked by [`crate::agents!`].
#[doc(hidden)]
pub fn __handle_mail<A: Agent>(agent: &mut A, mail: AgentMail, turn: &mut Turn<'_, A>) -> Result<(), Fault> {
    agent.on_mail(mail, turn)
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

#[actor(parent = Anywhere, key = u64, with(crate::agent))]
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

/// Binds a live registered actor path on [`AgentBus`] to its durable host-assigned [`AgentId`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.bind_actor")]
pub struct BindAgentActor {
    /// Live actor path of the spawned agent instance.
    pub actor: ActorPath,
    /// Authoritative durable [`AgentId`] assigned by the colony runtime.
    pub agent_id: AgentId,
}

/// Host-to-bus command delivering [`AgentMail`] to a bound agent actor.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.deliver_mail")]
pub struct DeliverMail {
    /// Target durable agent identifier.
    pub target: AgentId,
    /// Mail payload to deliver.
    pub mail: AgentMail,
}

/// Host-to-bus command delivering [`TurnDone`] to a bound agent actor.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.deliver_turn_done")]
pub struct DeliverTurnDone {
    /// Target durable agent identifier.
    pub target: AgentId,
    /// Completed turn notification.
    pub done: TurnDone,
}

/// Host-to-bus command delivering [`AgentTimer`] to a bound agent actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.deliver_timer")]
pub struct DeliverTimer {
    /// Target durable agent identifier.
    pub target: AgentId,
    /// Correlation token from the scheduled timer.
    pub token: TimerToken,
}

/// Host-to-bus command delivering [`AgentControl`] to a bound agent actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.deliver_control")]
pub struct DeliverControl {
    /// Target durable agent identifier.
    pub target: AgentId,
    /// Control action to execute.
    pub control: AgentControl,
}

/// Host-to-bus command delivering authoritative [`AgentIdentity`] (and unforgeable `ToolScope`s) to a bound agent actor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.deliver_identity")]
pub struct DeliverIdentity {
    /// Target durable agent identifier.
    pub target: AgentId,
    /// Authoritative colony identity and unforgeable session scopes.
    pub identity: AgentIdentity,
}

/// Subscribes a host colony bridge actor to live [`AgentBusEvent`] notifications.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.subscribe_bridge")]
pub struct SubscribeColonyBridge;

/// Queries the live tools offered by `target` on [`AgentBus`]. Answered with [`AgentToolsSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.read_tools")]
pub struct ReadAgentTools {
    /// Target durable agent identifier.
    pub target: AgentId,
}

/// Whether an actor path on [`AgentBus`] has been bound to a durable host-assigned [`AgentId`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.agent.binding")]
pub enum AgentBinding {
    /// Live actor registered on [`AgentBus`] without a durable [`AgentId`] binding yet.
    #[default]
    Unbound,
    /// Live actor is bound to this durable host-assigned [`AgentId`].
    Bound(AgentId),
}

impl AgentBinding {
    /// Bound durable [`AgentId`] when [`Self::Bound`].
    #[must_use]
    pub const fn agent_id(self) -> Option<AgentId> {
        match self {
            Self::Unbound => None,
            Self::Bound(id) => Some(id),
        }
    }

    /// Returns `true` when bound to a durable [`AgentId`].
    #[must_use]
    pub const fn is_bound(self) -> bool {
        matches!(self, Self::Bound(_))
    }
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

/// Queries the current [`HumanInbox`] buffered by [`AgentBus`]. Answered with [`HumanInbox`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agent.read_human_inbox")]
pub struct ReadHumanInbox;

/// Outbound colony events emitted by [`AgentBus`] to subscribed host bridges.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.agent.bus_event")]
pub enum AgentBusEvent {
    /// An agent actor registered with [`AgentBus`].
    Registered {
        actor: ActorPath,
        agent_id: AgentBinding,
        label: Str,
        default_prompt: Str,
        subscriptions: Vec<KindKey>,
    },
    /// An agent requested a prompt turn on its own ACP session.
    PromptRequested { actor: ActorPath, agent_id: AgentBinding, request: PromptRequest },
    /// An agent requested interrupting its active LLM turn.
    InterruptRequested { actor: ActorPath, agent_id: AgentBinding },
    /// An agent requested compacting its own ACP session transcript.
    CompactRequested { actor: ActorPath, agent_id: AgentBinding },
    /// An agent requested hibernating its own ACP subprocess.
    HibernateRequested { actor: ActorPath, agent_id: AgentBinding },
    /// An agent sent mail to a peer agent or to [`Recipient::Human`].
    MailSent { actor: ActorPath, sender_id: AgentBinding, recipient: Recipient, mail: AgentMail },
    /// An agent's live offered tools changed (or were withdrawn).
    ToolsChanged {
        actor: ActorPath,
        agent_id: AgentBinding,
        revision: u64,
        session_tools: Vec<ToolSheet>,
        colony_tools: Vec<ToolSheet>,
        worker: ToolsEndpoint,
    },
    /// An agent's tool offer was refused during validation.
    ToolsRefused { actor: ActorPath, agent_id: AgentBinding, reason: Str },
    /// An agent requested spawning a child agent.
    SpawnRequested { actor: ActorPath, parent_id: AgentBinding, spec: SpawnAgentSpec },
    /// An agent scheduled a delayed self-wakeup timer.
    TimerScheduled { actor: ActorPath, agent_id: AgentBinding, delay_millis: u64, token: TimerToken },
    /// An agent reported a status update.
    StatusReported { actor: ActorPath, agent_id: AgentBinding, status: AgentStatus, detail: Str },
    /// An agent requested changing its live code source (`Inherit` or `Branch(head)`).
    CodeSourceChanged { actor: ActorPath, agent_id: AgentBinding, source: CodeSource },
    /// A registered agent actor terminated and was cleaned up.
    Unregistered { actor: ActorPath, agent_id: AgentBinding },
}

type ColonyBridgeHearing = (AgentBusEvent,);

#[derive(Bound)]
#[kind(name = "bloomery.agent.registered_entry")]
struct RegisteredAgent {
    actor: ProtocolRef<AgentActor>,
    path: ActorPath,
    label: Str,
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

/// Root colony bus coordinating live `#[agent]` actors, offered [`Tooling`] workers, and host bridges (Bloomery
/// ADR-0005).
///
/// Guest `#[agent]` actors depend only on the narrow [`AgentGuest`] protocol on `AgentBus`.
#[derive(Bound)]
#[kind(name = "bloomery.agent.bus")]
pub struct AgentBus {
    agents: Subscribers<AgentActor>,
    bridges: Subscribers<ColonyBridgeHearing>,
    registered: Vec<RegisteredAgent>,
    bindings: BTreeMap<ActorPath, AgentId>,
    offered_tools: BTreeMap<ActorPath, OfferedTools>,
    next_tools_revision: u64,
    inbox: HumanInbox,
    next_inbox_entry_id: InboxEntryId,
}

impl AgentBus {
    fn binding_for_path(&self, actor_path: &ActorPath) -> AgentBinding {
        self.bindings.get(actor_path).copied().map_or(AgentBinding::Unbound, AgentBinding::Bound)
    }

    fn path_for_actor_id(&self, actor_id: ActorId) -> Option<ActorPath> {
        self.registered.iter().find(|entry| entry.actor.id() == actor_id).map(|entry| entry.path.clone())
    }

    fn actor_for_agent_id(&self, target: AgentId) -> Option<ProtocolRef<AgentActor>> {
        let path = self.bindings.iter().find_map(|(path, &id)| (id == target).then_some(path))?;
        self.registered.iter().find(|entry| &entry.path == path).map(|entry| entry.actor)
    }

    fn emit_bridge(&self, event: &AgentBusEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.bridges.references().is_empty() {
            turn.to(&self.bridges).send(event)?;
        }
        Ok(())
    }

    fn sender_identity(&self, turn: &Turn<'_, Self>) -> Option<(ActorPath, AgentBinding)> {
        let actor_path = turn.path_of(*turn.from()).or_else(|| self.path_for_actor_id(turn.from().id()))?;
        let agent_id = self.binding_for_path(&actor_path);
        Some((actor_path, agent_id))
    }
}

#[actor]
impl AgentBus {
    fn begin(_: AgentBusConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self {
            agents: Subscribers::new(),
            bridges: Subscribers::new(),
            registered: Vec::new(),
            bindings: BTreeMap::new(),
            offered_tools: BTreeMap::new(),
            next_tools_revision: 0,
            inbox: HumanInbox::new(),
            next_inbox_entry_id: InboxEntryId::new(1),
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
        let Some(actor_path) = turn.path_of(who.into()) else {
            return Ok(());
        };
        let agent_id = self.binding_for_path(&actor_path);
        self.registered.retain(|entry| entry.actor.id() != who.id() && entry.path != actor_path);
        self.registered.push(RegisteredAgent {
            actor: who,
            path: actor_path.clone(),
            label: register.label.clone(),
            status: AgentStatus::Resting,
        });
        if !self.bridges.references().is_empty() {
            turn.to(&self.bridges).send(&AgentBusEvent::Registered {
                actor: actor_path,
                agent_id,
                label: register.label,
                default_prompt: register.default_prompt,
                subscriptions: register.subscriptions,
            })?;
        }
        Ok(())
    }

    #[tell]
    fn prompt_self(&mut self, prompt: PromptSelf, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((actor_path, agent_id)) = self.sender_identity(turn) else {
            return Ok(());
        };
        if let Some(entry) = self.registered.iter_mut().find(|entry| entry.path == actor_path) {
            entry.status = AgentStatus::Thinking;
        }
        self.emit_bridge(&AgentBusEvent::PromptRequested { actor: actor_path, agent_id, request: prompt.request }, turn)
    }

    #[tell]
    fn interrupt_self(&mut self, _: InterruptSelf, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((actor_path, agent_id)) = self.sender_identity(turn) else {
            return Ok(());
        };
        self.emit_bridge(&AgentBusEvent::InterruptRequested { actor: actor_path, agent_id }, turn)
    }

    #[tell]
    fn compact_self(&mut self, _: CompactSelf, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((actor_path, agent_id)) = self.sender_identity(turn) else {
            return Ok(());
        };
        self.emit_bridge(&AgentBusEvent::CompactRequested { actor: actor_path, agent_id }, turn)
    }

    #[tell]
    fn hibernate_self(&mut self, _: HibernateSelf, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((actor_path, agent_id)) = self.sender_identity(turn) else {
            return Ok(());
        };
        if let Some(entry) = self.registered.iter_mut().find(|entry| entry.path == actor_path) {
            entry.status = AgentStatus::Resting;
        }
        self.emit_bridge(&AgentBusEvent::HibernateRequested { actor: actor_path, agent_id }, turn)
    }

    #[tell]
    fn send_mail(&mut self, send: SendMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((actor_path, sender_id)) = self.sender_identity(turn) else {
            return Ok(());
        };
        let mut mail = send.mail;
        if let AgentBinding::Bound(id) = sender_id {
            mail.sender = Recipient::Agent(id);
        }

        match send.recipient {
            Recipient::Agent(target) => {
                if let Some(actor) = self.actor_for_agent_id(target) {
                    turn.to(actor).send(&mail)?;
                }
            }
            Recipient::Human => {
                let kind = if mail.attachments.iter().any(|link| link.patch.is_patch()) {
                    InboxEntryKind::Patch
                } else {
                    InboxEntryKind::Message
                };
                let title = self
                    .registered
                    .iter()
                    .find(|entry| entry.path == actor_path)
                    .map_or_else(|| Str::from_static("Agent message"), |entry| entry.label.clone());
                let id = self.next_inbox_entry_id;
                self.next_inbox_entry_id = id.next();
                self.inbox.push(InboxEntry {
                    id,
                    kind,
                    sender: mail.sender,
                    title,
                    body: mail.body.clone(),
                    attachments: mail.attachments.clone(),
                    created_at_millis: mail.sent_at_millis,
                    read: false,
                    resolved: false,
                });
            }
        }

        self.emit_bridge(
            &AgentBusEvent::MailSent { actor: actor_path, sender_id, recipient: send.recipient, mail },
            turn,
        )
    }

    #[tell]
    fn offer_agent_tools(&mut self, offer: OfferAgentTools, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((actor_path, agent_id)) = self.sender_identity(turn) else {
            return Ok(());
        };
        if let Err(reason) = validate_agent_tools(&offer.session_tools, &offer.colony_tools, offer.worker) {
            return self.emit_bridge(&AgentBusEvent::ToolsRefused { actor: actor_path, agent_id, reason }, turn);
        }

        self.next_tools_revision = self.next_tools_revision.saturating_add(1);
        let revision = self.next_tools_revision;
        let session_tools = offer.session_tools;
        let colony_tools = offer.colony_tools;
        let worker = offer.worker;
        self.offered_tools.insert(
            actor_path.clone(),
            OfferedTools { revision, session_tools: session_tools.clone(), colony_tools: colony_tools.clone(), worker },
        );
        self.emit_bridge(
            &AgentBusEvent::ToolsChanged {
                actor: actor_path,
                agent_id,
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
        let Some((actor_path, agent_id)) = self.sender_identity(turn) else {
            return Ok(());
        };
        if self.offered_tools.remove(&actor_path).is_none() {
            return Ok(());
        }
        self.next_tools_revision = self.next_tools_revision.saturating_add(1);
        let revision = self.next_tools_revision;
        self.emit_bridge(
            &AgentBusEvent::ToolsChanged {
                actor: actor_path,
                agent_id,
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
        let Some((actor_path, parent_id)) = self.sender_identity(turn) else {
            return Ok(());
        };
        self.emit_bridge(&AgentBusEvent::SpawnRequested { actor: actor_path, parent_id, spec: spawn_req.spec }, turn)
    }

    #[tell]
    fn schedule_self(&mut self, sched: ScheduleSelf, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((actor_path, agent_id)) = self.sender_identity(turn) else {
            return Ok(());
        };
        self.emit_bridge(
            &AgentBusEvent::TimerScheduled {
                actor: actor_path,
                agent_id,
                delay_millis: sched.delay_millis,
                token: sched.token,
            },
            turn,
        )
    }

    #[tell]
    fn report_status(&mut self, report: ReportStatus, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((actor_path, agent_id)) = self.sender_identity(turn) else {
            return Ok(());
        };
        if let Some(entry) = self.registered.iter_mut().find(|entry| entry.path == actor_path) {
            entry.status = report.status;
        }
        self.emit_bridge(
            &AgentBusEvent::StatusReported {
                actor: actor_path,
                agent_id,
                status: report.status,
                detail: report.detail,
            },
            turn,
        )
    }

    #[tell]
    fn set_code_source(&mut self, set: SetCodeSource, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some((actor_path, agent_id)) = self.sender_identity(turn) else {
            return Ok(());
        };
        self.emit_bridge(&AgentBusEvent::CodeSourceChanged { actor: actor_path, agent_id, source: set.source }, turn)
    }

    #[tell]
    fn bind_agent_actor(&mut self, bind: BindAgentActor) -> Result<(), Fault> {
        self.bindings.retain(|_, id| *id != bind.agent_id);
        self.bindings.insert(bind.actor, bind.agent_id);
        Ok(())
    }

    #[tell]
    fn deliver_mail(&mut self, deliver: DeliverMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.actor_for_agent_id(deliver.target) {
            turn.to(actor).send(&deliver.mail)?;
        }
        Ok(())
    }

    #[tell]
    fn deliver_turn_done(&mut self, deliver: DeliverTurnDone, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.actor_for_agent_id(deliver.target) {
            turn.to(actor).send(&deliver.done)?;
        }
        Ok(())
    }

    #[tell]
    fn deliver_timer(&mut self, deliver: DeliverTimer, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.actor_for_agent_id(deliver.target) {
            turn.to(actor).send(&AgentTimer { token: deliver.token })?;
        }
        Ok(())
    }

    #[tell]
    fn deliver_control(&mut self, deliver: DeliverControl, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.actor_for_agent_id(deliver.target) {
            turn.to(actor).send(&deliver.control)?;
        }
        Ok(())
    }

    #[tell]
    fn deliver_identity(&mut self, deliver: DeliverIdentity, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(actor) = self.actor_for_agent_id(deliver.target) {
            turn.to(actor).send(&deliver.identity)?;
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
    fn read_agent_tools(&mut self, query: ReadAgentTools) -> Result<AgentToolsSnapshot, Fault> {
        let Some(path) = self.bindings.iter().find_map(|(path, &id)| (id == query.target).then_some(path)) else {
            return Ok(AgentToolsSnapshot::default());
        };
        let Some(entry) = self.offered_tools.get(path) else {
            return Ok(AgentToolsSnapshot::default());
        };
        Ok(AgentToolsSnapshot {
            revision: entry.revision,
            session_tools: entry.session_tools.clone(),
            colony_tools: entry.colony_tools.clone(),
            worker: ToolsEndpoint::Offered(entry.worker),
        })
    }

    #[request]
    fn read_human_inbox(&mut self, _: ReadHumanInbox) -> Result<HumanInbox, Fault> {
        Ok(self.inbox.clone())
    }

    #[ended]
    fn actor_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let _ = self.agents.ended(&ended);
        let _ = self.bridges.ended(&ended);
        let Some(pos) = self.registered.iter().position(|entry| entry.actor.id() == ended.actor().id()) else {
            return Ok(());
        };
        let removed = self.registered.remove(pos);
        let agent_id = self.binding_for_path(&removed.path);
        let had_tools = self.offered_tools.remove(&removed.path).is_some();
        if had_tools {
            self.next_tools_revision = self.next_tools_revision.saturating_add(1);
            let revision = self.next_tools_revision;
            self.emit_bridge(
                &AgentBusEvent::ToolsChanged {
                    actor: removed.path.clone(),
                    agent_id,
                    revision,
                    session_tools: Vec::new(),
                    colony_tools: Vec::new(),
                    worker: ToolsEndpoint::Withdrawn,
                },
                turn,
            )?;
        }
        self.emit_bridge(&AgentBusEvent::Unregistered { actor: removed.path, agent_id }, turn)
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
    let tools = &combined;

    let mut table = Table::new();
    match table.take(tools.to_vec(), worker, MAX_AGENT_TOOLS_PER_AGENT) {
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
    use crate::{AgentLifetime, DefaultAgent, DefaultAgentConfig};
    use aethereal_actor::{ActorRef, Answered, Reply, path};
    use aethereal_bloomery_journal::AgentSessionId;
    use aethereal_data::{Budget, Kind, from_bytes, to_bytes};
    use aethereal_substrate::Engine;
    use aethereal_substrate::harness::{Bench, Harness, Unheard};
    use aethereal_tools::{Call, Called, Caller, ToolSpec, tools};
    use core::num::NonZeroUsize;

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
    #[kind(name = "bloomery.agent.test.watchdog")]
    struct Watchdog {
        budget: u32,
        mail_seen: u32,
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
    #[actor(parent = Anywhere, key = u64)]
    impl Watchdog {
        fn begin(cfg: WatchdogCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            begin(turn)?;
            offer_tools(turn, Self::tool_sheets(), turn.me().protocol())?;
            Ok(Self { budget: cfg.budget, mail_seen: 0, turns_done: 0, timers_fired: 0, paused: false })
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

        #[agent]
        fn on_mail(&mut self, mail: AgentMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.mail_seen += 1;
            if mail.body.as_str() == "wake" {
                prompt(turn, Str::from_static("Inspect latest failure"))?;
                schedule_after(turn, 500, TimerToken::new(9))?;
            }
            Ok(())
        }

        #[agent]
        fn on_turn_done(&mut self, done: TurnDone, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.turns_done += 1;
            if done.succeeded {
                send_mail(turn, Recipient::Human, AgentMail::new(Recipient::Human, done.summary))?;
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
        agent_id: AgentId,
        budget: u32,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.spawn_default")]
    struct SpawnDefault {
        key: u64,
        agent_id: AgentId,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.agent.test.call_reset")]
    struct CallReset {
        target: AgentId,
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

    #[derive(Bound)]
    #[kind(name = "bloomery.agent.test.probe")]
    struct ColonyProbe {
        events: Vec<Str>,
        pending_tool: PendingToolCall,
        pending_binds: BTreeMap<Str, AgentId>,
        watchdogs: Vec<ActorRef<Watchdog>>,
        defaults: Vec<ActorRef<DefaultAgent>>,
    }

    #[actor(spawns(Watchdog, DefaultAgent), depends(AgentBus))]
    impl ColonyProbe {
        fn begin(_: ProbeCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(path::<AgentBus>(())).send(&SubscribeColonyBridge)?;
            Ok(Self {
                events: Vec::new(),
                pending_tool: PendingToolCall::Idle,
                pending_binds: BTreeMap::new(),
                watchdogs: Vec::new(),
                defaults: Vec::new(),
            })
        }

        #[tell]
        fn on_bus_event(&mut self, event: AgentBusEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let tag = match event {
                AgentBusEvent::Registered { actor, label, .. } => {
                    if let Some(agent_id) = self.pending_binds.remove(&label) {
                        turn.to(path::<AgentBus>(())).send(&BindAgentActor { actor, agent_id })?;
                    }
                    text!("registered:{label}")
                }
                AgentBusEvent::PromptRequested { request, .. } => text!("prompt:{}", request.text),
                AgentBusEvent::InterruptRequested { .. } => Str::from_static("interrupt"),
                AgentBusEvent::CompactRequested { .. } => Str::from_static("compact"),
                AgentBusEvent::HibernateRequested { .. } => Str::from_static("hibernate"),
                AgentBusEvent::MailSent { recipient, mail, .. } => text!("mail:{recipient}:{}", mail.body),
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
                AgentBusEvent::Unregistered { .. } => Str::from_static("unregistered"),
            };
            self.events.push(tag);
            Ok(())
        }

        #[tell]
        fn spawn_watchdog(&mut self, req: SpawnWatchdog, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.pending_binds.insert(Str::from_static(Watchdog::LABEL), req.agent_id);
            let Ok(actor) = turn.spawn::<Watchdog>(&req.key, WatchdogCfg { budget: req.budget }) else {
                return Err(Fault::new(&ProbeErr(Str::from_static("failed to spawn Watchdog")))?);
            };
            self.watchdogs.push(actor);
            Ok(())
        }

        #[tell]
        fn spawn_default(&mut self, req: SpawnDefault, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.pending_binds.insert(Str::from_static(DefaultAgent::LABEL), req.agent_id);
            let Ok(actor) = turn.spawn::<DefaultAgent>(&req.key, DefaultAgentConfig) else {
                return Err(Fault::new(&ProbeErr(Str::from_static("failed to spawn DefaultAgent")))?);
            };
            self.defaults.push(actor);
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
            let prev = core::mem::replace(&mut self.pending_tool, PendingToolCall::Idle);
            let PendingToolCall::Waiting { held, .. } = prev else {
                return Ok(());
            };
            let Answered::Yes(Called::Output(output)) = answered else {
                return Err(Fault::new(&ProbeErr(Str::from_static("tool call did not succeed")))?);
            };
            let decoded: ResetOut = from_bytes(turn.read(&output), &mut Budget::new(1024))?;
            turn.answer(held, &decoded)?;
            Ok(())
        }

        #[request]
        fn read_events(&mut self, _: ReadEvents) -> Result<EventsOut, Fault> {
            Ok(EventsOut { events: self.events.clone() })
        }
    }

    #[test]
    fn stacked_agent_tools_actor_runs_lifecycle_hooks_and_dispatches_offered_tools() -> Result<(), Unheard> {
        // Catches broken stacking of `#[agent(...)]` + `#[tools]` + `#[actor(...)]`, missing `with(agent)` wiring,
        // broken `Tooling` dispatch, or broken `AgentBus` routing for mail, turn-done, timers, and controls.
        assert_eq!(Watchdog::LABEL, "Watchdog");
        assert_eq!(Watchdog::DEFAULT_PROMPT, "Monitor build health and escalate regressions.");
        assert_eq!(Watchdog::SUBSCRIPTIONS, &[SampleBuildEvent::KEY]);
        assert_eq!(Watchdog::SHARED_TOOLS, &["reset_budget"]);
        assert_eq!(Watchdog::tool_sheets().len(), 2);
        assert_eq!(Watchdog::tool_sheets()[0].name.as_str(), "reset_budget");
        assert_eq!(Watchdog::tool_sheets()[1].name.as_str(), "local_scratch");

        let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
            .with_cycle::<()>()
            .add_root::<AgentBus>(&(), AgentBusConfig)?
            .add_root::<ColonyProbe>(&(), ProbeCfg)?
            .ready();
        let mut harness = Harness::<Bench>::bare(engine)?;
        harness.settle();
        let bus = harness.root::<AgentBus>();
        let probe = harness.root::<ColonyProbe>();

        let watchdog_id = AgentId::new(11);
        harness.tell(probe, &SpawnWatchdog { key: 1, agent_id: watchdog_id, budget: 3 })?;
        harness.settle();

        let asked_reset = harness.ask(probe, &CallReset { target: watchdog_id, budget: 10 })?;
        let reset = match harness.answer(asked_reset)? {
            Answered::Yes(reset) => reset,
            Answered::No(reason) => panic!("CallReset did not reply: {reason:?}"),
        };
        assert_eq!(reset, ResetOut { previous: 3, current: 10 });

        harness.tell(
            bus,
            &DeliverMail { target: watchdog_id, mail: AgentMail::new(Recipient::Human, Str::from_static("wake")) },
        )?;
        harness.tell(
            bus,
            &DeliverTurnDone {
                target: watchdog_id,
                done: TurnDone {
                    session: AgentSessionId::new(watchdog_id, 1),
                    succeeded: true,
                    summary: Str::from_static("Build green after retry"),
                    attachments: Vec::new(),
                },
            },
        )?;
        harness.tell(bus, &DeliverTimer { target: watchdog_id, token: TimerToken::new(9) })?;
        harness.tell(bus, &DeliverControl { target: watchdog_id, control: AgentControl::Pause })?;
        harness.settle();

        let asked_inbox = harness.ask(bus, &ReadHumanInbox)?;
        let Answered::Yes(inbox) = harness.answer(asked_inbox)? else {
            panic!("ReadHumanInbox did not reply");
        };
        assert_eq!(inbox.entries.len(), 1);
        assert_eq!(inbox.entries[0].sender, Recipient::Agent(watchdog_id));
        assert_eq!(inbox.entries[0].body.as_str(), "Build green after retry");
        assert_eq!(inbox.entries[0].kind, InboxEntryKind::Message);

        let asked_events = harness.ask(probe, &ReadEvents)?;
        let Answered::Yes(recorded) = harness.answer(asked_events)? else {
            panic!("ReadEvents did not reply");
        };
        assert!(recorded.events.iter().any(|e| e.as_str() == "registered:Watchdog"));
        assert!(recorded.events.iter().any(|e| e.as_str() == "tools:1:1"));
        assert!(recorded.events.iter().any(|e| e.as_str() == "prompt:Inspect latest failure"));
        assert!(recorded.events.iter().any(|e| e.as_str() == "timer:500:9"));
        assert!(recorded.events.iter().any(|e| e.as_str() == "status:Reflex:timer 9"));
        assert!(recorded.events.iter().any(|e| e.as_str() == "interrupt"));

        let default_id = AgentId::new(12);
        harness.tell(probe, &SpawnDefault { key: 2, agent_id: default_id })?;
        harness.settle();
        harness.tell(
            bus,
            &DeliverMail {
                target: default_id,
                mail: AgentMail::new(Recipient::Human, Str::from_static("hello cortex")),
            },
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
}

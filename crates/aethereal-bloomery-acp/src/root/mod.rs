//! The peer driver's root, [`AcpSessions`]: it follows the journal for the sessions an external agent drives, runs
//! each through a worker of its own, minting each its scope of tools, and is the first layer of the stack its tools
//! are served on, which lets each request in as the scope of the session whose bearer it bears (ADR-0070).
//!
//! Its state and its actor block are of every build, so a guest's actor lists it in its `depends` and subscribes to a
//! session's stream at its typed path; only a build with `host` runs it. Without `host` the state of each worker it
//! keeps is written erased, holding no reference to a worker it never spawns there, and laid out as it is with `host`
//! (ADR-0006, ADR-0059).

#[cfg(test)]
mod tests;

use crate::mail::{
    BindSessionColony, BindSessionRemote, BindSessionStage, CancelTurn, ColonySnapshot, CompactSession, CompactSettled,
    HibernateSession, McpListening, ProfileModels, PromptSession, QueryProfileModels, Register, Registered,
    RemoteEndpointTarget, SessionConfig, SessionKey, SetSessionConfig, SetThoughtLevel, StageToolSnapshot,
    UpdateColonySnapshot, UpdateStageTools,
};
use crate::stream::{AcpStreamEvent, AcpStreamEvents, ReportedModels, SubscribeStream, UnsubscribeStream};
use crate::tracker::Tracker;
use crate::{AcpSessionsSettings, Token};
use aethereal_actor::{ActorRef, Held, JobId, ProtocolRef, Reply, Time, Top, actor};
use aethereal_bloomery_journal::{Advanced, AgentId, Lane, ProjectId, Seq};
use aethereal_bloomery_llm::{AgentProfileName, SessionId};
use aethereal_data::{Bound, Plain, Str};
use aethereal_tools::ToolScope;
use std::collections::{BTreeMap, BTreeSet};
// What only the running root names: the workers it spawns, what it reaches, what it is brought, and the stack's
// kinds it lets in, none of which a build without `host` has or needs.
#[cfg(feature = "host")]
use {
    crate::AcpSession,
    aethereal_acp::protocol::{Initialized, SessionOpened as AcpSessionOpened},
    aethereal_acp::{Acp, AcpConnection, AcpEvent, Opened},
    aethereal_actor::{Answered, Beginning, Ended, Fault, Slept, Turn},
    aethereal_bloomery_journal::{Appended, EntriesRead, HeadIs, Journal},
    aethereal_http::stack::{FromStack, Inbound, Inward, Outbound, Outward},
    aethereal_mcp::Mcp,
    aethereal_tools::Caller,
};

/// What the root keeps for its ask of the log's head as it begins: nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.booting")]
pub struct Booting;

/// What the root keeps for a page of the log it asked for: nothing, as it asks one at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.paging")]
pub struct Paging;

/// What an actor of the peer driver keeps for an append: nothing, as its lane has one out at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.appending")]
pub struct Appending;

/// How far the root has followed the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Following {
    /// It has asked the log's head, which every entry up to is history.
    Booting,
    /// It reads the history up to `startup`: what it folds there is not acted on, but faulted once read if it was
    /// left running.
    CatchingUp { startup: Seq },
    /// Every entry it folds is acted on.
    Live,
}

/// Whether a page of the log is out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Page {
    Idle,
    Asked,
}

/// Where the sessions' tools are served.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum Port {
    /// Their stack has not yet said.
    Waiting,
    /// On the loopback, on this port.
    Bound(u16),
    /// Nowhere, as `detail` says.
    Unavailable(Str),
}

/// A session's bearer, once its worker has registered one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Bearer {
    None,
    Held(Token),
}

/// Continuation for an idle-hibernation [`Sleep`](aethereal_actor::Sleep) timer on one session.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.idle_check")]
pub struct IdleCheck {
    pub session: SessionId,
    pub idle_since: Time,
}

/// Idle hibernation tracking for one live ACP session worker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.acp.worker_idle")]
pub enum WorkerIdle {
    #[default]
    Active,
    Idle {
        since: Time,
    },
    Scheduled {
        since: Time,
        sleep: JobId,
    },
}

/// A session's worker, beneath the root: the scope its tools are offered in, which a request bearing its bearer is let
/// in as. Erased without `host`, where no worker is spawned, as the root's state is.
#[aethereal_data::kind(erase(without = "host"))]
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub struct Worker {
    pub(crate) session: SessionId,
    pub(crate) actor: ActorRef<AcpSession>,
    pub(crate) scope: ToolScope,
    pub(crate) bearer: Bearer,
    pub idle: WorkerIdle,
}

/// A registration held until the stack listens.
#[derive(Bound)]
pub struct Waiting {
    pub(crate) key: SessionKey,
    pub(crate) held: Held<Registered>,
}

/// A subscriber of one session's stream.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub struct Subscriber {
    pub(crate) session: SessionId,
    pub(crate) listener: ProtocolRef<AcpStreamEvents>,
}

/// Correlation token carried across one live [`QueryProfileModels`] ACP probe step.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.model_probe_key")]
pub struct ModelProbeKey {
    pub profile: AgentProfileName,
}

/// Lifecycle stage of one in-flight live [`QueryProfileModels`] probe connection.
#[aethereal_data::kind(name = "bloomery.acp.model_probe_phase", erase(without = "host"))]
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub enum ModelProbePhase {
    Opening,
    Initializing { connection: ActorRef<AcpConnection> },
    Joining { connection: ActorRef<AcpConnection> },
}

/// One coalesced in-flight [`QueryProfileModels`] probe and every caller awaiting its answer.
#[derive(Bound)]
#[kind(name = "bloomery.acp.model_probe")]
pub struct ModelProbe {
    pub profile: AgentProfileName,
    pub phase: ModelProbePhase,
    pub waiters: Vec<Held<ProfileModels>>,
}

/// The peer driver of Bloomery sessions an external agent drives over the Agent Client Protocol (ADR-0069, ADR-0070).
///
/// It follows the journal from its first entry, folding every session whose `SessionOpened` names an `Acp` driver:
/// the history up to the head it found as it began only rebuilds each session's state, so a prompt that ended is never
/// run again, and a prompt the history leaves running, which the engine stopped as it ran, is faulted. Every later
/// entry is acted on: a prompt its session takes is run by the session's worker, an [`AcpSession`] beneath the root,
/// which it spawns for the session as its first prompt comes and keeps across its turns, handing it a scope of tools
/// it mints for it, [`ToolScope::of`]; the end of a run a session's tool call requested is handed to that worker; and
/// a cancelled session's worker is stopped, which closes its agent's connection and revokes its bearer, and `Mcp`
/// drops the tools of its scope as it ends. A session a provider program drives is `SessionReactor`'s, and taken no
/// notice of.
///
/// It is also the first layer of the stack the tools are served on, [`AcpStack`](crate::AcpStack): it lets in a
/// request bearing one of its sessions' bearers from no page or this machine's, as
/// [`Caller::Scoped`](aethereal_tools::Caller::Scoped) in that session's scope, so `Mcp` shows and calls that
/// session's tools alone. And it tells each subscriber of a session's stream what the session's agent says as it runs,
/// outside the journal.
#[derive(Bound)]
#[kind(name = "bloomery.acp.sessions")]
pub struct AcpSessions {
    pub(crate) settings: AcpSessionsSettings,
    pub(crate) tracker: Tracker,
    pub(crate) following: Following,
    pub(crate) cursor: Seq,
    pub(crate) page: Page,
    pub(crate) lane: Lane,
    pub(crate) port: Port,
    pub(crate) workers: BTreeMap<SessionKey, Worker>,
    pub(crate) waiting: Vec<Waiting>,
    pub(crate) subscribers: Vec<Subscriber>,
    pub last_connected: BTreeMap<SessionId, AcpStreamEvent>,
    pub cached_profile_models: BTreeMap<AgentProfileName, ReportedModels>,
    pub model_probes: Vec<ModelProbe>,
    pub desired_configs: BTreeMap<SessionId, Vec<SessionConfig>>,
    pub session_stages: BTreeMap<SessionId, ProjectId>,
    pub session_remotes: BTreeMap<SessionId, RemoteEndpointTarget>,
    pub stage_tools: BTreeMap<ProjectId, StageToolSnapshot>,
    pub session_colonies: BTreeMap<SessionId, AgentId>,
    pub colony_snapshot: ColonySnapshot,
    pub(crate) hibernated: BTreeSet<SessionId>,
    pub pending_prompts: BTreeMap<SessionId, Vec<Str>>,
    pub compacting: BTreeSet<SessionId>,
    pub(crate) next: SessionKey,
}

/// What the root handles, each written in `host`'s driver: every build reads what it takes and answers from the
/// signatures here, and only a build with `host` runs it. The stack's requests are kept to `host`, as only its stack,
/// which a guest never runs, sends them.
#[actor(parent = Top, depends(Journal, Acp, Mcp), spawns(AcpSession), run(with = "host"))]
impl AcpSessions {
    fn begin(settings: AcpSessionsSettings, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(settings, turn)
    }

    /// The log's head as the root began: every entry up to it is history.
    #[answer]
    fn head_is(&mut self, head: (Answered<HeadIs>, Booting), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_head_is(head, turn)
    }

    /// The log moved on.
    #[tell]
    fn advanced(&mut self, advanced: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_advanced(advanced, turn)
    }

    /// A page of the log: each entry folded, and acted on past the history.
    #[answer]
    fn paged(&mut self, page: (Answered<EntriesRead>, Paging), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_paged(page, turn)
    }

    /// The stack listens, or does not: each registration held is answered.
    #[tell]
    fn mcp_listening(&mut self, listening: McpListening, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_mcp_listening(listening, turn)
    }

    /// A worker's session takes `token` as its bearer, answered with the stack's address once it listens.
    #[request]
    fn register(&mut self, register: Register, turn: &mut Turn<'_, Self>) -> Result<Reply<Registered>, Fault> {
        Ok(self.handle_register(&register, turn))
    }

    /// Tells `listener` what the session's agent says from now on, replaying any cached `SessionConnected` snapshot.
    #[tell]
    fn subscribe_stream(&mut self, subscribe: SubscribeStream, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_subscribe_stream(&subscribe, turn);

        Ok(())
    }

    /// Queries the live model catalog of `query.profile` via cached connected state or a short-lived ACP probe.
    #[request]
    fn query_profile_models(
        &mut self,
        query: QueryProfileModels,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<ProfileModels>, Fault> {
        self.handle_query_profile_models(query, turn)
    }

    /// Stops telling `listener` about `session`'s live agent stream.
    #[tell]
    fn unsubscribe_stream(&mut self, unsubscribe: UnsubscribeStream) -> Result<(), Fault> {
        self.handle_unsubscribe_stream(&unsubscribe);

        Ok(())
    }

    /// Applies one typed [`SessionConfig`] (`ThoughtLevel`, `Model`, or `Mode`) to `session`.
    #[tell]
    fn set_session_config(&mut self, set: SetSessionConfig, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_set_session_config(set, turn)
    }

    /// Explicitly sets a session's ACP `thought_level` (`"low"`, `"medium"`, or `"high"`).
    #[tell]
    fn set_thought_level(&mut self, set: SetThoughtLevel, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_set_thought_level(set, turn)
    }

    /// Submits a prompt turn to `session` (appending `UserPrompted` immediately when idle, or queuing until idle).
    #[tell]
    fn prompt_session(&mut self, prompt: PromptSession, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_prompt_session(prompt, turn)
    }

    /// Interrupts the active turn running on `session` without cancelling the durable journal session.
    #[tell]
    fn cancel_turn(&mut self, cancel: CancelTurn, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_cancel_turn(&cancel.session, turn)
    }

    /// Compacts `session` when idle via summary-preserving compaction without cold-wiping context.
    #[tell]
    fn compact_session(&mut self, compact: CompactSession, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_compact_session(&compact.session, turn)
    }

    /// Clears the in-flight compaction marker when a worker finishes compaction without committing `SessionCompacted`.
    #[tell]
    fn compact_settled(&mut self, settled: CompactSettled, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_compact_settled(&settled.session, turn)
    }

    /// Hibernates `session`'s idle ACP subprocess without cancelling the durable journal session.
    #[tell]
    fn hibernate_session(&mut self, hibernate: HibernateSession, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_hibernate_session(&hibernate.session, turn)
    }

    /// Fires when an idle-hibernation [`Sleep`](aethereal_actor::Sleep) elapses for one session.
    #[answer]
    fn idle_hibernation_elapsed(
        &mut self,
        check: (Answered<Slept>, IdleCheck),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_idle_hibernation_elapsed(check, turn)
    }

    /// What a session's agent said, from its worker: told to each of the session's subscribers.
    #[tell]
    fn stream(&mut self, event: AcpStreamEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_stream(&event, turn)
    }

    /// Associates `bind.session` with `bind.stage` for live stage tool visibility.
    #[tell]
    fn bind_session_stage(&mut self, bind: BindSessionStage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_bind_session_stage(&bind, turn)
    }

    /// Binds `bind.session` to a remote Streamable HTTP/WebSocket ACP endpoint (or clears it back to local stdio).
    #[tell]
    fn bind_session_remote(&mut self, bind: BindSessionRemote, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_bind_session_remote(bind, turn)
    }

    /// Updates the live stage tool snapshot for `update.project` and pushes it strictly to bound session workers.
    #[tell]
    fn update_stage_tools(&mut self, update: UpdateStageTools, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_update_stage_tools(update, turn)
    }

    /// Associates `bind.session` with `bind.colony` so colony-bound sessions receive the five fixed colony tools.
    #[tell]
    fn bind_session_colony(&mut self, bind: BindSessionColony, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_bind_session_colony(&bind, turn)
    }

    /// Updates the live colony snapshot and fans it out to all colony-bound session workers.
    #[tell]
    fn update_colony_snapshot(&mut self, update: UpdateColonySnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_update_colony_snapshot(update, turn)
    }

    /// A worker ended, which revokes its session's bearer; a subscriber did, which is forgotten; or a stage tool
    /// worker did, which withdraws its tools from bound sessions.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_ended(&ended, turn)
    }

    /// The root's append was answered.
    #[answer]
    fn appended(&mut self, append: (Answered<Appended>, Appending), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_appended(append, turn)
    }

    /// Lets in a request from no page or this machine's that bears a session's bearer, as that session's scope.
    #[cfg(feature = "host")]
    #[request]
    fn inbound(&mut self, inbound: Inbound<()>, _: &mut Turn<'_, Self, FromStack>) -> Result<Inward<Caller>, Fault> {
        Ok(self.admit(&inbound))
    }

    /// Nothing to do on the way out: the head passes on unchanged.
    #[cfg(feature = "host")]
    #[request]
    fn outbound(&mut self, outbound: Outbound, _: &mut Turn<'_, Self, FromStack>) -> Result<Outward, Fault> {
        Ok(Outward::Pass(outbound.response))
    }

    /// One-shot model probe connection opened, or refused.
    #[answer]
    fn probe_opened(
        &mut self,
        answer: (Answered<Opened>, ModelProbeKey),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_probe_opened(answer, turn)
    }

    /// One-shot model probe connection initialized, or failed.
    #[answer]
    fn probe_initialized(
        &mut self,
        answer: (Answered<Initialized>, ModelProbeKey),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_probe_initialized(answer, turn)
    }

    /// One-shot model probe session opened with live `available_models`, or failed.
    #[answer]
    fn probe_session_opened(
        &mut self,
        answer: (Answered<AcpSessionOpened>, ModelProbeKey),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_probe_session_opened(answer, turn)
    }

    /// Discards asynchronous `AcpEvent` notifications emitted on short-lived model probe connections.
    #[cfg(feature = "host")]
    #[tell]
    fn probe_acp_event(&mut self, _: AcpEvent) {}
}

//! Fixed LLM colony tool bridge for one [`AcpSession`] worker (Bloomery ADR-0005 §2.4).
//!
//! Exposes the five fixed colony tools (`list_agents`, `describe_agent`, `call_agent_tool`, `send_mail`, and
//! `spawn_agent`) to colony-bound ACP sessions without bloating their `Mcp` schemas when agents spawn, update, or
//! hot-reload. Proxies `call_agent_tool` directly to each live agent actor's `Tooling` endpoint and routes
//! `send_mail` / `spawn_agent` through the host colony runtime's [`ColonyDispatcher`](crate::ColonyDispatcher).

use super::bridge::bridged;
use super::{AcpSession, Link, Offering, Turning};
use crate::mail::{
    AgentToolsWorker, ApplyColonySnapshot, ApplySessionColony, ColonyAgentSpawned, ColonyMailSent, ColonySnapshot,
};
use crate::tools::{FIXED_COLONY_TOOL_NAMES, SpawnedAgent};
use aethereal_actor::{Answered, Fault, Held, Level, Reply, Turn, path};
use aethereal_bloomery_journal::AgentId;
use aethereal_data::{Bound, Plain, Str, text, to_bytes};
use aethereal_mcp::Mcp;
use aethereal_tools::{Call, Called, Done, OfferScoped, Offered, Output, ToolSheet, Tooling, WithdrawScoped};
use core::mem;

/// Whether the five fixed colony tools are currently offered in `Mcp` for this session's scope.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.colony_tools_state")]
pub enum ColonyToolsState {
    #[default]
    Unoffered,
    Offered,
}

/// Synchronization state machine for offering or withdrawing the fixed colony tools on `Mcp`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.colony_sync_state")]
pub enum ColonySyncState {
    #[default]
    Idle,
    /// A colony binding update arrived while initial `OfferScoped` was in flight and must sync once it settles.
    Dirty,
    /// A colony `OfferScoped` is currently in flight with no newer updates queued.
    InFlight,
    /// A colony `OfferScoped` is currently in flight and another binding update arrived that must sync right after.
    InFlightDirty,
}

/// Synchronization state machine for offering or replacing this agent's session-local tools on
/// `Mcp` directly against the live `#[agent]` actor's `Tooling` worker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.local_agent_sync_state")]
pub enum LocalAgentSyncState {
    #[default]
    Idle,
    /// A local-tool update arrived while initial `OfferScoped` was in flight and must sync once it settles.
    Dirty,
    /// A local-tool `OfferScoped` is currently in flight with no newer updates queued.
    InFlight,
    /// A local-tool `OfferScoped` is currently in flight and another update arrived that must sync right after.
    InFlightDirty,
}

/// One in-flight colony tool call proxied from `Mcp` to a live agent actor or the host [`ColonyDispatcher`](crate::ColonyDispatcher).
#[derive(Bound)]
#[kind(name = "bloomery.acp.pending_colony_call")]
pub enum PendingColonyCall {
    /// Proxied `call_agent_tool` awaiting `Called` from the target agent's `Tooling` worker.
    Tool { held: Held<Called>, target: AgentId, tool: Str, output: Output },
    /// Proxied `send_mail` awaiting [`ColonyMailSent`] from [`ColonyDispatcher`](crate::ColonyDispatcher).
    SendMail { held: Held<Called> },
    /// Proxied `spawn_agent` awaiting [`ColonyAgentSpawned`] from [`ColonyDispatcher`](crate::ColonyDispatcher).
    SpawnAgent { held: Held<Called> },
}

impl PendingColonyCall {
    /// Extracts the held `Mcp` reply handle so the call can be refused cleanly on shutdown or rebind.
    pub fn into_held(self) -> Held<Called> {
        match self {
            Self::Tool { held, .. } | Self::SendMail { held } | Self::SpawnAgent { held } => held,
        }
    }
}

impl AcpSession {
    /// Collects the five fixed colony [`ToolSheet`]s to include in the initial `Mcp` offer when colony-bound.
    pub fn initial_colony_tool_sheets(&self) -> (Vec<ToolSheet>, bool) {
        if !self.colony_scope.is_bound() {
            return (Vec::new(), false);
        }

        (Self::colony_sheets(), true)
    }

    /// Updates this session's bound colony agent identity and snapshot, syncing the fixed colony tools to `Mcp`.
    pub fn apply_session_colony(&mut self, apply: ApplySessionColony, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let changed = self.colony_scope != apply.colony;
        if changed {
            self.fail_colony_calls(&text!("the session switched to a different colony agent"), turn)?;
        }

        self.colony_scope = apply.colony;
        if self.colony_scope.is_bound() {
            self.colony_snapshot = apply.snapshot;
        } else {
            self.colony_snapshot = ColonySnapshot::default();
        }

        self.sync_colony_tools_to_mcp(turn)?;
        self.sync_local_agent_tools_to_mcp(turn)
    }

    /// Updates this worker's in-memory colony snapshot and resyncs THIS agent's session-local session-local
    /// tools with `Mcp` only when its own local toolset or live `Tooling` worker actually changed.
    pub fn apply_colony_snapshot(
        &mut self,
        apply: ApplyColonySnapshot,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !self.colony_scope.is_bound() {
            return Ok(());
        }
        if apply.snapshot.revision < self.colony_snapshot.revision {
            return Ok(());
        }

        self.colony_snapshot = apply.snapshot;
        self.sync_local_agent_tools_to_mcp(turn)
    }

    /// Live session-local tool sheets offered by THIS session's bound agent, filtered against
    /// static, stage, and fixed colony tool name collisions.
    pub(super) fn live_local_agent_tools(&self) -> Vec<ToolSheet> {
        let Some(agent_id) = self.colony_scope.agent() else {
            return Vec::new();
        };
        let Some(entry) = self.colony_snapshot.agent(agent_id) else {
            return Vec::new();
        };
        if entry.archived || !matches!(entry.worker, AgentToolsWorker::Active(_)) {
            return Vec::new();
        }
        entry.session_tools.iter().filter(|sheet| !self.hides_local_agent_tool(&sheet.name)).cloned().collect()
    }

    fn desired_local_agent_offer(&self, turn: &mut Turn<'_, Self>) -> (Vec<ToolSheet>, AgentToolsWorker) {
        let Some(agent_id) = self.colony_scope.agent() else {
            return (Vec::new(), AgentToolsWorker::Absent);
        };
        let Some(entry) = self.colony_snapshot.agent(agent_id) else {
            return (Vec::new(), AgentToolsWorker::Absent);
        };
        if entry.archived {
            return (Vec::new(), AgentToolsWorker::Absent);
        }
        let AgentToolsWorker::Active(worker) = entry.worker else {
            return (Vec::new(), AgentToolsWorker::Absent);
        };
        let mut sheets = Vec::new();
        for sheet in &entry.session_tools {
            if self.hides_local_agent_tool(&sheet.name) {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "skipping session-local agent tool `{}` on session {} because it collides with a built-in tool",
                        sheet.name, self.opened.session
                    ),
                );
            } else {
                sheets.push(sheet.clone());
            }
        }
        if sheets.is_empty() {
            (Vec::new(), AgentToolsWorker::Absent)
        } else {
            (sheets, AgentToolsWorker::Active(worker))
        }
    }

    /// Projects THIS agent's session-local tools directly into `self.scope` via
    /// `Mcp::OfferScoped`, pointing straight at the live `#[agent]` actor's `Tooling` worker.
    pub fn sync_local_agent_tools_to_mcp(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.tools_offered {
            if matches!(self.link, Link::Offering { .. }) {
                self.local_agent_sync = LocalAgentSyncState::Dirty;
            }
            return Ok(());
        }
        if matches!(self.local_agent_sync, LocalAgentSyncState::InFlight | LocalAgentSyncState::InFlightDirty) {
            self.local_agent_sync = LocalAgentSyncState::InFlightDirty;
            return Ok(());
        }
        self.local_agent_sync = LocalAgentSyncState::Idle;

        let (desired_tools, desired_worker) = self.desired_local_agent_offer(turn);
        if desired_worker == self.offered_local_agent_worker && desired_tools == self.offered_local_agent_sheets {
            return Ok(());
        }

        self.withdraw_local_agent_tools_from_mcp(turn)?;

        if let AgentToolsWorker::Active(worker) = desired_worker
            && !desired_tools.is_empty()
        {
            let names: Vec<Str> = desired_tools.iter().map(|sheet| sheet.name.clone()).collect();
            self.offered_local_agent_worker = AgentToolsWorker::Active(worker);
            self.offered_local_agent_sheets = desired_tools.clone();
            self.local_agent_sync = LocalAgentSyncState::InFlight;
            let offer = OfferScoped { scope: self.scope, tools: desired_tools, worker };
            turn.to(path::<Mcp>(())).ask(&offer, &Offering::LocalAgentSync { names })?;
        }

        Ok(())
    }

    /// Withdraws any session-local agent tools previously offered into `self.scope`.
    pub fn withdraw_local_agent_tools_from_mcp(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let AgentToolsWorker::Active(old_worker) = self.offered_local_agent_worker {
            for name in mem::take(&mut self.offered_local_agent_tools) {
                let withdraw = WithdrawScoped { scope: self.scope, tool: name, worker: old_worker };
                turn.to(path::<Mcp>(())).send(&withdraw)?;
            }
        } else {
            self.offered_local_agent_tools.clear();
        }
        self.offered_local_agent_sheets.clear();
        self.offered_local_agent_worker = AgentToolsWorker::Absent;
        Ok(())
    }

    /// Completes an in-flight session-local agent tool `OfferScoped` with `Mcp` and reruns once if another update
    /// arrived while in flight.
    pub fn take_local_agent_sync_offered(
        &mut self,
        answered: &Answered<Offered>,
        names: Vec<Str>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let rerun = self.local_agent_sync == LocalAgentSyncState::InFlightDirty;
        self.local_agent_sync = LocalAgentSyncState::Idle;

        match answered {
            Answered::Yes(Offered::Yes) => {
                self.offered_local_agent_tools = names;
            }
            Answered::Yes(refused) => {
                self.offered_local_agent_tools.clear();
                self.offered_local_agent_sheets.clear();
                self.offered_local_agent_worker = AgentToolsWorker::Absent;
                turn.log(
                    Level::Warn,
                    format_args!(
                        "Mcp refused session-local agent tools for session {}: {refused:?}",
                        self.opened.session
                    ),
                );
            }
            Answered::No(unanswered) => {
                self.offered_local_agent_tools.clear();
                self.offered_local_agent_sheets.clear();
                self.offered_local_agent_worker = AgentToolsWorker::Absent;
                turn.log(
                    Level::Warn,
                    format_args!(
                        "Mcp did not answer session-local agent tools for session {}: {unanswered:?}",
                        self.opened.session
                    ),
                );
            }
        }

        if rerun {
            return self.sync_local_agent_tools_to_mcp(turn);
        }
        Ok(())
    }

    /// Synchronizes the five fixed colony tools with `Mcp` when colony binding changes mid-session.
    pub fn sync_colony_tools_to_mcp(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.tools_offered {
            if matches!(self.link, Link::Offering { .. }) {
                self.colony_sync = ColonySyncState::Dirty;
            }
            return Ok(());
        }
        if matches!(self.colony_sync, ColonySyncState::InFlight | ColonySyncState::InFlightDirty) {
            self.colony_sync = ColonySyncState::InFlightDirty;
            return Ok(());
        }
        self.colony_sync = ColonySyncState::Idle;

        let want_colony = self.colony_scope.is_bound();
        let has_colony = self.colony_tools == ColonyToolsState::Offered;
        let worker = turn.me().protocol::<Tooling>();
        if has_colony && !want_colony {
            for name in FIXED_COLONY_TOOL_NAMES {
                let withdraw = WithdrawScoped { scope: self.scope, tool: Str::from_static(name), worker };
                turn.to(path::<Mcp>(())).send(&withdraw)?;
            }
            self.colony_tools = ColonyToolsState::Unoffered;
            return Ok(());
        }

        if !has_colony && want_colony {
            self.colony_sync = ColonySyncState::InFlight;
            let offer = OfferScoped { scope: self.scope, tools: Self::colony_sheets(), worker };
            turn.to(path::<Mcp>(())).ask(&offer, &Offering::ColonySync)?;
        }

        Ok(())
    }

    /// Completes an in-flight colony tool offer with `Mcp` and reruns once if another binding update arrived in flight.
    pub fn take_colony_sync_offered(
        &mut self,
        answered: &Answered<Offered>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let rerun = self.colony_sync == ColonySyncState::InFlightDirty;
        self.colony_sync = ColonySyncState::Idle;

        match answered {
            Answered::Yes(Offered::Yes) => {
                self.colony_tools = ColonyToolsState::Offered;
            }
            Answered::Yes(refused) => {
                turn.log(
                    Level::Warn,
                    format_args!("Mcp refused fixed colony tools for session {}: {refused:?}", self.opened.session),
                );
            }
            Answered::No(unanswered) => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "Mcp did not answer fixed colony tools for session {}: {unanswered:?}",
                        self.opened.session
                    ),
                );
            }
        }

        if rerun {
            return self.sync_colony_tools_to_mcp(turn);
        }

        Ok(())
    }

    /// Runs `call` when it is of one of the colony's fixed tools: none otherwise.
    pub fn try_take_colony_call(
        &mut self,
        call: &Call,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Option<Reply<Called>>, Fault> {
        if !FIXED_COLONY_TOOL_NAMES.contains(&call.tool.as_str()) {
            return Ok(None);
        }
        if self.turning == Turning::Ending {
            return Ok(Some(Reply::Now(Called::Refused(text!("the session is ending")))));
        }

        self.dispatch_tool(call, turn).map(Some)
    }

    /// Answers an in-flight `call_agent_tool` once the target agent's `Tooling` actor replies or times out.
    pub fn take_colony_tool_answered(
        &mut self,
        number: u64,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingColonyCall::Tool { held, target, tool, output }) = self.colony_calls.remove(&number) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::No(unanswered) => {
                Called::Refused(text!("agent {target} tool `{tool}` did not answer: {unanswered:?}"))
            }
            Answered::Yes(Called::Refused(reason)) => Called::Refused(reason),
            Answered::Yes(Called::Image { png, text }) => Called::Image { png, text },
            Answered::Yes(Called::Output(bytes)) => bridged(&tool, &output, &bytes, turn)?,
        };

        turn.answer(held, &reply)?;
        self.finish(turn)
    }

    /// Answers an in-flight `send_mail` once [`ColonyDispatcher`](crate::ColonyDispatcher) replies or times out.
    pub fn take_colony_mail_answered(
        &mut self,
        number: u64,
        answered: Answered<ColonyMailSent>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingColonyCall::SendMail { held }) = self.colony_calls.remove(&number) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::No(unanswered) => Called::Refused(text!("colony mail delivery did not answer: {unanswered:?}")),
            Answered::Yes(ColonyMailSent::Refused { reason }) => Called::Refused(reason),
            Answered::Yes(ColonyMailSent::Delivered) => Called::output(turn, to_bytes(&Done {})?),
        };

        turn.answer(held, &reply)?;
        self.finish(turn)
    }

    /// Answers an in-flight `spawn_agent` once [`ColonyDispatcher`](crate::ColonyDispatcher) replies or times out.
    pub fn take_colony_spawn_answered(
        &mut self,
        number: u64,
        answered: Answered<ColonyAgentSpawned>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(PendingColonyCall::SpawnAgent { held }) = self.colony_calls.remove(&number) else {
            return Ok(());
        };

        let reply = match answered {
            Answered::No(unanswered) => Called::Refused(text!("colony spawn did not answer: {unanswered:?}")),
            Answered::Yes(ColonyAgentSpawned::Refused { reason }) => Called::Refused(reason),
            Answered::Yes(ColonyAgentSpawned::Spawned { agent_id, depth, lifetime }) => {
                let spawned = to_bytes(&SpawnedAgent { agent_id, depth, lifetime })?;
                Called::output(turn, spawned)
            }
        };

        turn.answer(held, &reply)?;
        self.finish(turn)
    }

    /// Refuses every in-flight colony call with `reason`.
    pub fn fail_colony_calls(&mut self, reason: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for (_, pending) in mem::take(&mut self.colony_calls) {
            turn.answer(pending.into_held(), &Called::Refused(reason.clone()))?;
        }

        Ok(())
    }
}

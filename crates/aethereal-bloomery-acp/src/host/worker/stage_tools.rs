//! Dynamic hot-reloadable stage tools for one [`AcpSession`] worker.
//!
//! Keeps the session's scoped `Mcp` table synchronized with live [`StageToolSnapshot`] updates for the session's
//! bound `stage_id` alone, exposes provider-safe `list_stage_tools` and `call_stage_tool` bridge tools, and proxies
//! direct and bridged calls to the stage's live [`Tooling`] actor with bounded timeouts.

use super::bridge::{StageRoute, bridged};
use super::{AcpSession, Link, Offering, Turning};
use crate::mail::{ApplySessionStage, ApplyStageTools, StageToolSnapshot, StageToolsWorker};
use crate::tools::{FIXED_COLONY_TOOL_NAMES, FIXED_STAGE_TOOL_NAMES};
use aethereal_actor::{Answered, Fault, Held, Level, Reply, Turn, path};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_mcp::Mcp;
use aethereal_tools::{Call, Called, OfferScoped, Offered, ToolSheet, Tooling, WithdrawScoped};
use core::mem;

/// Whether the built-in `list_stage_tools` / `call_stage_tool` bridge tools are currently offered in `Mcp`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.bridge_tools_state")]
pub enum BridgeToolsState {
    #[default]
    Unoffered,
    Offered,
}

/// Synchronization state machine for dynamic stage tool offers to `Mcp`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.stage_sync_state")]
pub enum StageSyncState {
    #[default]
    Idle,
    /// A stage tool update arrived while initial `OfferScoped` was in flight and must sync once it settles.
    Dirty,
    /// A dynamic `OfferScoped` is currently in flight with no newer updates queued.
    InFlight,
    /// A dynamic `OfferScoped` is in flight and another update arrived that must sync right after.
    InFlightDirty,
}

/// One in-flight stage tool call proxied from `Mcp` to the bound stage actor.
#[derive(Bound)]
pub struct PendingStageCall {
    pub held: Held<Called>,
    pub tool: Str,
    pub route: StageRoute,
}

impl AcpSession {
    /// Collects the extra stage-scoped [`ToolSheet`]s (built-in discovery/dispatch bridge tools plus non-colliding
    /// live stage tools) to include in the initial `Mcp` offer, returning `(sheets, stage_names, offered_bridge)`.
    pub fn initial_stage_tool_sheets(&self, turn: &mut Turn<'_, Self>) -> (Vec<ToolSheet>, Vec<Str>, bool) {
        if !self.stage_scope.is_project() {
            return (Vec::new(), Vec::new(), false);
        }
        let mut sheets = Self::stage_bridge_sheets();
        let (stage_sheets, stage_names) = self.filtered_stage_tool_sheets(turn);
        sheets.extend(stage_sheets);
        (sheets, stage_names, true)
    }

    /// Updates the session's bound stage and its live stage tool snapshot, immediately resyncing `Mcp` when offered.
    pub fn apply_session_stage(&mut self, apply: ApplySessionStage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let next_stage = apply.stage;
        let stage_changed = self.stage_scope != next_stage;
        if stage_changed {
            self.fail_stage_calls(&text!("the session switched to a different stage"), turn)?;
        }
        self.stage_scope = next_stage;
        self.stage_tools = if self.stage_scope.is_project() {
            apply.snapshot
        } else {
            StageToolSnapshot::default()
        };
        self.sync_stage_tools_to_mcp(turn)
    }

    /// Applies a live [`StageToolSnapshot`] update if and only if it targets this session's bound project.
    pub fn apply_stage_tools(&mut self, apply: ApplyStageTools, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(bound) = self.stage_scope.project() else {
            return Ok(());
        };
        if bound != apply.project {
            return Ok(());
        }
        if apply.snapshot.revision < self.stage_tools.revision {
            return Ok(());
        }
        self.stage_tools = apply.snapshot;
        self.sync_stage_tools_to_mcp(turn)
    }

    /// Synchronizes dynamic stage tools (and bridge tools on stage rescoping) with `Mcp` for `self.scope`.
    pub fn sync_stage_tools_to_mcp(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.tools_offered {
            if matches!(self.link, Link::Offering { .. }) {
                self.stage_sync = StageSyncState::Dirty;
            }
            return Ok(());
        }
        if matches!(self.stage_sync, StageSyncState::InFlight | StageSyncState::InFlightDirty) {
            self.stage_sync = StageSyncState::InFlightDirty;
            return Ok(());
        }
        self.stage_sync = StageSyncState::Idle;

        let worker = turn.me().protocol::<Tooling>();
        for name in mem::take(&mut self.offered_stage_tools) {
            turn.to(path::<Mcp>(())).send(&WithdrawScoped { scope: self.scope, tool: name, worker })?;
        }

        let want_bridge = self.stage_scope.is_project();
        let has_bridge = self.bridge_tools == BridgeToolsState::Offered;
        let mut to_offer = Vec::new();
        let mut offering_bridge = false;
        if has_bridge && !want_bridge {
            for name in FIXED_STAGE_TOOL_NAMES {
                let withdraw = WithdrawScoped { scope: self.scope, tool: Str::from_static(name), worker };
                turn.to(path::<Mcp>(())).send(&withdraw)?;
            }
            self.bridge_tools = BridgeToolsState::Unoffered;
        } else if !has_bridge && want_bridge {
            to_offer.extend(Self::stage_bridge_sheets());
            offering_bridge = true;
        }

        let (stage_sheets, stage_names) = if want_bridge {
            self.filtered_stage_tool_sheets(turn)
        } else {
            (Vec::new(), Vec::new())
        };
        to_offer.extend(stage_sheets);

        if to_offer.is_empty() {
            return Ok(());
        }

        self.stage_sync = StageSyncState::InFlight;
        let offer = OfferScoped { scope: self.scope, tools: to_offer, worker };
        let context = Offering::StageSync { names: stage_names, offered_bridge: offering_bridge };
        turn.to(path::<Mcp>(())).ask(&offer, &context)?;
        Ok(())
    }

    /// Completes an in-flight dynamic stage tool sync with `Mcp` and triggers one more pass if another hot-reload
    /// arrived while it was in flight.
    pub fn take_stage_sync_offered(
        &mut self,
        answered: &Answered<Offered>,
        names: Vec<Str>,
        offered_bridge: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let rerun = self.stage_sync == StageSyncState::InFlightDirty;
        self.stage_sync = StageSyncState::Idle;
        match answered {
            Answered::Yes(Offered::Yes) => {
                self.offered_stage_tools = names;
                if offered_bridge {
                    self.bridge_tools = BridgeToolsState::Offered;
                }
            }
            Answered::Yes(refused) => {
                turn.log(
                    Level::Warn,
                    format_args!("Mcp refused dynamic stage tools for session {}: {refused:?}", self.opened.session),
                );
            }
            Answered::No(unanswered) => {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "Mcp did not answer dynamic stage tools for session {}: {unanswered:?}",
                        self.opened.session
                    ),
                );
            }
        }
        if rerun {
            return self.sync_stage_tools_to_mcp(turn);
        }
        self.maybe_open_after_initial_sync(turn)
    }

    /// Dispatches `list_stage_tools`, `call_stage_tool`, or a direct stage tool call. Returns `Ok(None)` when `call`
    /// targets a static program tool handled by the journaled program path.
    pub fn try_take_stage_call(
        &mut self,
        call: &Call,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Option<Reply<Called>>, Fault> {
        if self.turning == Turning::Ending {
            return Ok(Some(Reply::Now(Called::Refused(text!("the session is ending")))));
        }
        if FIXED_STAGE_TOOL_NAMES.contains(&call.tool.as_str()) {
            return self.dispatch_tool(call, turn).map(Some);
        }
        if self.is_static_tool(call.tool.as_str()) {
            return Ok(None);
        }
        if let Some(reply) = self.handle_direct_stage_call(call, turn)? {
            return Ok(Some(reply));
        }
        Ok(None)
    }

    /// Answers an in-flight proxied stage tool call once the live stage actor replies (or times out / ends).
    pub fn take_stage_tool_answered(
        &mut self,
        number: u64,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.stage_calls.remove(&number) else {
            return Ok(());
        };
        let reply = match answered {
            Answered::No(unanswered) => {
                Called::Refused(text!("stage tool `{}` did not answer: {unanswered:?}", pending.tool))
            }
            Answered::Yes(Called::Refused(reason)) => Called::Refused(reason),
            Answered::Yes(Called::Image { png, text }) => Called::Image { png, text },
            Answered::Yes(Called::Output(bytes)) => match &pending.route {
                StageRoute::Direct => Called::Output(bytes),
                StageRoute::Bridged(output) => bridged(&pending.tool, output, &bytes, turn)?,
            },
        };
        turn.answer(pending.held, &reply)?;
        self.finish(turn)
    }

    /// Refuses every in-flight stage tool call with `reason`.
    pub fn fail_stage_calls(&mut self, reason: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for (_, pending) in mem::take(&mut self.stage_calls) {
            turn.answer(pending.held, &Called::Refused(reason.clone()))?;
        }
        Ok(())
    }

    /// Forwards `call` to the session's stage when it offers the tool by that name: none otherwise.
    fn handle_direct_stage_call(
        &mut self,
        call: &Call,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Option<Reply<Called>>, Fault> {
        let is_offered = self.stage_tools.tools.iter().any(|sheet| sheet.name == call.tool);
        if !self.stage_scope.is_project() || !is_offered {
            return Ok(None);
        }
        let StageToolsWorker::Active(worker) = self.stage_tools.worker else {
            return Ok(Some(Reply::Now(Called::Refused(text!("stage tool `{}` is no longer active", call.tool)))));
        };

        self.forward_stage_call(worker, call.clone(), StageRoute::Direct, turn).map(Some)
    }

    /// The tools the session's stage offers now, but those whose names the session's own tools hide.
    pub(super) fn live_stage_tools(&self) -> impl Iterator<Item = &ToolSheet> {
        let is_served = matches!(self.stage_tools.worker, StageToolsWorker::Active(_));

        self.stage_tools.tools.iter().filter(move |sheet| is_served && !self.hides(&sheet.name))
    }

    fn filtered_stage_tool_sheets(&self, turn: &mut Turn<'_, Self>) -> (Vec<ToolSheet>, Vec<Str>) {
        if !matches!(self.stage_tools.worker, StageToolsWorker::Active(_)) {
            return (Vec::new(), Vec::new());
        }
        for sheet in self.stage_tools.tools.iter().filter(|sheet| self.hides(&sheet.name)) {
            turn.log(
                Level::Warn,
                format_args!(
                    "skipping stage tool `{}` on session {} because it collides with a built-in tool",
                    sheet.name, self.opened.session
                ),
            );
        }

        self.live_stage_tools().map(|sheet| (sheet.clone(), sheet.name.clone())).unzip()
    }

    /// Whether a tool of the session's own is named `name`, so a stage's of that name is not offered.
    fn hides(&self, name: &str) -> bool {
        self.is_static_tool(name) || FIXED_STAGE_TOOL_NAMES.contains(&name) || FIXED_COLONY_TOOL_NAMES.contains(&name)
    }

    /// Whether `name` collides with a built-in, fixed, or live stage tool on this session, so a session-local agent
    /// tool of that name must not shadow it.
    pub(super) fn hides_local_agent_tool(&self, name: &str) -> bool {
        self.hides(name) || self.offered_stage_tools.iter().any(|stage_tool| stage_tool.as_str() == name)
    }

    fn is_static_tool(&self, name: &str) -> bool {
        self.opened.tools.iter().any(|offer| offer.tool_name.as_str() == name)
    }
}

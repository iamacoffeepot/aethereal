//! Dynamic hot-reloadable stage tools for one [`AcpSession`] worker.
//!
//! Keeps the session's scoped `Mcp` table synchronized with live [`StageToolSnapshot`] updates for the session's
//! bound `stage_id` alone, exposes provider-safe `list_stage_tools` and `call_stage_tool` bridge tools, and proxies
//! direct and bridged calls to the stage's live [`Tooling`] actor with bounded timeouts.

use super::{AcpSession, Link, Offering, ProxiedToolCalling, Turning};
use crate::mail::{
    ApplySessionStage, ApplyStageTools, CALL_STAGE_TOOL_NAME, FIXED_COLONY_TOOL_NAMES, LIST_STAGE_TOOLS_NAME,
    SessionStage, StageToolSnapshot, StageToolsWorker,
};
use aethereal_actor::{Answered, Bytes, Fault, Held, Level, ProtocolRef, Reply, Turn, path};
use aethereal_data::{
    Bound, Budget, Json, JsonValue, JsonView, Plain, Str, read_json, text, to_json, write_json_string,
};
use aethereal_mcp::Mcp;
use aethereal_tools::{Call, Called, Caller, OfferScoped, Offered, Output, ToolSheet, Tooling, WithdrawScoped};
use core::mem;
use core::str;
use core::time::Duration;
use std::collections::BTreeSet;

/// Maximum bytes budgeted when encoding or decoding JSON for one stage tool call or schema listing.
const STAGE_CODEC_BUDGET_BYTES: usize = 1 << 20;

/// Maximum time an [`AcpSession`] waits for a live stage actor to answer one [`Call`].
const STAGE_TOOL_CALL_TIMEOUT_MILLIS: u64 = 15_000;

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
    pub via_bridge: bool,
    pub output: Output,
}

impl AcpSession {
    /// Collects the extra stage-scoped [`ToolSheet`]s (built-in discovery/dispatch bridge tools plus non-colliding
    /// live stage tools) to include in the initial `Mcp` offer, returning `(sheets, stage_names, offered_bridge)`.
    pub fn initial_stage_tool_sheets(&self, turn: &mut Turn<'_, Self>) -> (Vec<ToolSheet>, Vec<Str>, bool) {
        if !self.stage_scope.is_project() {
            return (Vec::new(), Vec::new(), false);
        }
        let mut sheets = vec![list_stage_tools_sheet(), call_stage_tool_sheet()];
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
            turn.to(path::<Mcp>(())).send(&WithdrawScoped {
                scope: self.scope,
                tool: Str::from_static(LIST_STAGE_TOOLS_NAME),
                worker,
            })?;
            turn.to(path::<Mcp>(())).send(&WithdrawScoped {
                scope: self.scope,
                tool: Str::from_static(CALL_STAGE_TOOL_NAME),
                worker,
            })?;
            self.bridge_tools = BridgeToolsState::Unoffered;
        } else if !has_bridge && want_bridge {
            to_offer.push(list_stage_tools_sheet());
            to_offer.push(call_stage_tool_sheet());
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
        Ok(())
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
        if call.tool.as_str() == LIST_STAGE_TOOLS_NAME {
            return Ok(Some(self.handle_list_stage_tools(turn)));
        }
        if call.tool.as_str() == CALL_STAGE_TOOL_NAME {
            return Ok(Some(self.handle_call_stage_tool(call, turn)?));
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
            Answered::Yes(Called::Output(bytes)) => {
                if pending.via_bridge {
                    bridge_stage_output(&pending.tool, &pending.output, &bytes, turn)
                } else {
                    Called::Output(bytes)
                }
            }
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

    fn handle_list_stage_tools(&self, turn: &mut Turn<'_, Self>) -> Reply<Called> {
        let mut out = String::from(r#"{"project_id":"#);
        match self.stage_scope {
            SessionStage::Project(project) => out.push_str(&project.number().to_string()),
            SessionStage::Unscoped => out.push_str("null"),
        }
        let active = self.stage_scope.is_project() && matches!(self.stage_tools.worker, StageToolsWorker::Active(_));
        let revision = if self.stage_scope.is_project() {
            self.stage_tools.revision
        } else {
            0
        };
        out.push_str(r#","revision":"#);
        out.push_str(&revision.to_string());
        out.push_str(r#","tools":["#);
        if active {
            let static_names = self.static_tool_names();
            let mut first = true;
            for sheet in &self.stage_tools.tools {
                if static_names.contains(sheet.name.as_str())
                    || sheet.name.as_str() == LIST_STAGE_TOOLS_NAME
                    || sheet.name.as_str() == CALL_STAGE_TOOL_NAME
                    || FIXED_COLONY_TOOL_NAMES.contains(&sheet.name.as_str())
                {
                    continue;
                }
                let mut budget = Budget::new(STAGE_CODEC_BUDGET_BYTES);
                let Ok(schema) = sheet.input.json_schema(&mut budget) else {
                    continue;
                };
                if !first {
                    out.push(',');
                }
                first = false;
                out.push_str(r#"{"name":"#);
                write_json_string(sheet.name.as_str(), &mut out);
                out.push_str(r#","description":"#);
                write_json_string(sheet.description.as_str(), &mut out);
                out.push_str(r#","input_schema":"#);
                out.push_str(schema.as_str());
                out.push('}');
            }
        }
        out.push_str("]}");
        Reply::Now(Called::output(turn, out.into_bytes()))
    }

    fn handle_call_stage_tool(&mut self, call: &Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let SessionStage::Project(project) = self.stage_scope else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("this session is not bound to a stage"))));
        };
        let Ok(raw) = str::from_utf8(turn.read(&call.input)) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("`call_stage_tool` input must be UTF-8 JSON"))));
        };
        let Ok(tree) = read_json(raw, &mut Budget::for_json(raw)) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static("`call_stage_tool` input must be valid JSON"))));
        };
        let root = JsonView::root(&tree);
        if root.members().is_none() {
            return Ok(Reply::Now(Called::Refused(Str::from_static("`call_stage_tool` input must be a JSON object"))));
        }
        let Some(tool_name) = root.field("tool").and_then(|field| field.text()) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static(
                "`call_stage_tool` requires a string `tool` field",
            ))));
        };
        if tool_name.is_empty() {
            return Ok(Reply::Now(Called::Refused(Str::from_static(
                "`call_stage_tool` requires a non-empty `tool` name",
            ))));
        }

        let StageToolsWorker::Active(worker) = self.stage_tools.worker else {
            return Ok(Reply::Now(Called::Refused(text!("stage `{project}` has no active stage tools"))));
        };
        let Some(sheet) = self.stage_tools.tools.iter().find(|item| item.name.as_str() == tool_name).cloned() else {
            return Ok(Reply::Now(Called::Refused(text!("stage `{project}` offers no tool `{tool_name}`"))));
        };

        let encoded = match root.field("input") {
            None => sheet.input.bytes_of("{}", &mut Budget::new(STAGE_CODEC_BUDGET_BYTES)),
            Some(value) if matches!(value.value(), JsonValue::Null) => {
                sheet.input.bytes_of("{}", &mut Budget::new(STAGE_CODEC_BUDGET_BYTES))
            }
            Some(value) => sheet.input.bytes_of_value(&tree, value.value()),
        };
        let encoded_bytes = match encoded {
            Ok(bytes) => bytes,
            Err(error) => {
                return Ok(Reply::Now(Called::Refused(text!(
                    "arguments do not match stage tool `{tool_name}`: {error}"
                ))));
            }
        };
        let Ok(input_blob) = turn.put(encoded_bytes) else {
            return Ok(Reply::Now(Called::Refused(Str::from_static(
                "the engine had no room to hold the stage tool arguments",
            ))));
        };

        self.forward_stage_call(worker, sheet.name, input_blob, call.caller, sheet.output, true, turn)
    }

    fn handle_direct_stage_call(
        &mut self,
        call: &Call,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Option<Reply<Called>>, Fault> {
        let SessionStage::Project(_) = &self.stage_scope else {
            return Ok(None);
        };
        let Some(sheet) = self.stage_tools.tools.iter().find(|item| item.name == call.tool).cloned() else {
            return Ok(None);
        };
        let StageToolsWorker::Active(worker) = self.stage_tools.worker else {
            return Ok(Some(Reply::Now(Called::Refused(text!("stage tool `{}` is no longer active", call.tool)))));
        };
        let reply = self.forward_stage_call(
            worker,
            call.tool.clone(),
            call.input.clone(),
            call.caller,
            sheet.output,
            false,
            turn,
        )?;
        Ok(Some(reply))
    }

    #[allow(clippy::too_many_arguments, reason = "internal forwarding helper bundling one stage call's envelope")]
    fn forward_stage_call(
        &mut self,
        worker: ProtocolRef<Tooling>,
        tool: Str,
        input: Bytes,
        caller: Caller,
        output: Output,
        via_bridge: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Called>, Fault> {
        let number = self.next;
        self.next = self.next.saturating_add(1);
        let (held, later) = turn.hold();
        let due = turn.now() + Duration::from_millis(STAGE_TOOL_CALL_TIMEOUT_MILLIS);
        let forwarded = Call { tool: tool.clone(), input, caller };
        turn.to(worker).within(due).ask(&forwarded, &ProxiedToolCalling::Stage { number })?;
        self.stage_calls.insert(number, PendingStageCall { held, tool, via_bridge, output });
        Ok(Reply::Later(later))
    }

    fn filtered_stage_tool_sheets(&self, turn: &mut Turn<'_, Self>) -> (Vec<ToolSheet>, Vec<Str>) {
        if !matches!(self.stage_tools.worker, StageToolsWorker::Active(_)) {
            return (Vec::new(), Vec::new());
        }
        let static_names = self.static_tool_names();
        let mut sheets = Vec::new();
        let mut names = Vec::new();
        for sheet in &self.stage_tools.tools {
            let collides = static_names.contains(sheet.name.as_str())
                || sheet.name.as_str() == LIST_STAGE_TOOLS_NAME
                || sheet.name.as_str() == CALL_STAGE_TOOL_NAME
                || FIXED_COLONY_TOOL_NAMES.contains(&sheet.name.as_str());
            if collides {
                turn.log(
                    Level::Warn,
                    format_args!(
                        "skipping stage tool `{}` on session {} because it collides with a built-in tool",
                        sheet.name, self.opened.session
                    ),
                );
                continue;
            }
            names.push(sheet.name.clone());
            sheets.push(sheet.clone());
        }
        (sheets, names)
    }

    fn is_static_tool(&self, name: &str) -> bool {
        self.opened.tools.iter().any(|offer| offer.tool_name.as_str() == name)
    }

    fn static_tool_names(&self) -> BTreeSet<&str> {
        self.opened.tools.iter().map(|offer| offer.tool_name.as_str()).collect()
    }
}

fn list_stage_tools_sheet() -> ToolSheet {
    let schema = parse_static_json(r#"{"type":"object","properties":{},"additionalProperties":false}"#);
    ToolSheet::raw_json(
        Str::from_static(LIST_STAGE_TOOLS_NAME),
        Str::from_static("Lists live tools currently offered by the active stage bound to this chat session."),
        schema,
        Output::Json,
    )
}

fn call_stage_tool_sheet() -> ToolSheet {
    let schema = parse_static_json(
        r#"{"type":"object","properties":{"tool":{"type":"string","description":"Name of the stage tool to invoke."},"input":{"type":"object","description":"JSON object arguments for the stage tool."}},"required":["tool"],"additionalProperties":false}"#,
    );
    ToolSheet::raw_json(
        Str::from_static(CALL_STAGE_TOOL_NAME),
        Str::from_static("Invokes a live tool currently offered by this chat session's bound stage."),
        schema,
        Output::JsonOrImage,
    )
}

fn parse_static_json(raw: &'static str) -> Json {
    Json::parse(raw, &mut Budget::for_json(raw)).expect("static stage tool JSON schema is valid")
}

fn bridge_stage_output(tool: &Str, output: &Output, bytes: &Bytes, turn: &mut Turn<'_, AcpSession>) -> Called {
    match output {
        Output::Value(schema) | Output::ValueOrImage(schema) => {
            let raw = turn.read(bytes);
            match to_json(schema, raw, &mut Budget::new(STAGE_CODEC_BUDGET_BYTES)) {
                Ok(json) => Called::output(turn, json.into_bytes()),
                Err(error) => Called::Refused(text!("stage tool `{tool}` output failed to encode as JSON: {error}")),
            }
        }
        Output::Json | Output::JsonOrImage => Called::Output(bytes.clone()),
        Output::Image => Called::Refused(text!("stage tool `{tool}` returned bytes instead of an image")),
    }
}

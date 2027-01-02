//! Sans-I/O protocol machine for Claude CLI bidirectional `stream-json` (ADR-0070).
//!
//! Translates the exact same ACP requests (`Initialize`, `NewSession`, `LoadSession`, `SetSessionConfigOption`,
//! `Prompt`, `Cancel`, `AnswerPermission`) and events (`SessionUpdate`, `PermissionRequest`, `PromptOutcome`) into
//! Claude Code's newline-delimited `stream-json` frames over `aethereal-data` alone, so it builds cleanly on
//! `wasm32-unknown-unknown` and without the `stdio` feature.

pub mod args;
pub mod decode;
pub mod encode;
#[cfg(test)]
mod tests;

pub use args::{ClaudeSessionTarget, build_cli_args, build_mcp_config_json, fallback_session_uuid, format_uuid_v4};

use crate::machine::{Answer, MachineEvent, PROTOCOL_VERSION, ProtocolError, RequestId};
use crate::protocol::{
    AUTH_REQUIRED, AcpStopReason, AgentCapabilities, AuthMethod, AuthMethodKind, ConfigOptionSet, InitializeResult,
    Initialized, PermissionDecision, PermissionOption, PermissionRequest, PromptOutcome, PromptParams, Prompted,
    RequestFailure, RpcError, RpcId, SessionCreated, SessionOpened, SessionUpdate, SetSessionConfigOptionParams,
};
use aethereal_data::{Json, Plain, Str, text};
use core::mem;
use decode::{AssistantBlock, ClaudeFrame, ClaudeInitInfo, ResultOutcome, WireText, WireUsage};
use std::collections::BTreeMap;

/// Option id used to allow a Claude `can_use_tool` permission request once.
pub const PERMISSION_ALLOW_ONCE: &str = "allow_once";

/// Option id used to reject a Claude `can_use_tool` permission request once.
pub const PERMISSION_REJECT_ONCE: &str = "reject_once";

/// Capabilities advertised by the native Claude CLI `stream-json` backend.
#[must_use]
pub const fn claude_capabilities() -> AgentCapabilities {
    AgentCapabilities { load_session: true, prompt_image: true, prompt_audio: false, mcp_http: true, mcp_sse: true }
}

/// Terminal auth method offered when Claude reports that the user is not logged in.
#[must_use]
pub fn claude_terminal_login_method() -> AuthMethod {
    AuthMethod {
        id: text!("claude-login"),
        name: text!("Claude Login"),
        description: Some(text!("Sign in to Claude Code in a terminal")),
        kind: AuthMethodKind::Terminal { args: vec![text!("auth"), text!("login")], env: Vec::new() },
    }
}

/// What a pending outbound `control_request` sent to Claude is answering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum ControlKind {
    /// `initialize` sent for a `ProbeAgent` check.
    ProbeInitialize,
    /// `initialize` sent right after starting a session subprocess (`NewSession` / `LoadSession`).
    SessionInitialize,
    /// `set_model`, `set_permission_mode`, or `set_max_thinking_tokens`.
    SetConfigOption,
    /// `interrupt` sent for `Cancel`.
    Interrupt,
}

/// Whether a pending Claude `control_request` answers an external ACP request or is internal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum ControlCaller {
    External(RequestId),
    Internal,
}

/// State tracked for one outbound Claude `control_request` awaiting its `control_response`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
struct PendingControl {
    caller: ControlCaller,
    kind: ControlKind,
}

/// Active session binding tracked by [`ClaudeMachine`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Plain)]
enum SessionBinding {
    #[default]
    Unbound,
    Bound {
        session_id: Str,
    },
}

/// Whether incremental `stream_event` deltas have already been emitted for the current assistant message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
enum StreamedDelta {
    #[default]
    Unseen,
    Seen,
}

/// Whether the client has asked to cancel the active turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
enum CancelState {
    #[default]
    Active,
    Requested,
}

/// Active prompt turn lifecycle inside [`ClaudeMachine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
enum PromptPhase {
    #[default]
    Idle,
    Running {
        request_id: RequestId,
        streamed_text: StreamedDelta,
        streamed_thinking: StreamedDelta,
        cancel_requested: CancelState,
        last_call_input_tokens: u64,
        last_call_context_tokens: u64,
    },
}

/// One incoming Claude `can_use_tool` permission request awaiting the listener's decision.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct AskedPermission {
    request_id: Str,
    input: Json,
}

/// Sans-I/O protocol machine translating ACP operations to and from Claude CLI `stream-json` frames (ADR-0070).
#[derive(Debug, Default, Plain)]
pub struct ClaudeMachine {
    next_id: u64,
    session: SessionBinding,
    prompt: PromptPhase,
    controls: BTreeMap<Str, PendingControl>,
    permissions: Vec<AskedPermission>,
    announced_tools: BTreeMap<Str, Str>,
    outbox: Vec<Str>,
}

impl ClaudeMachine {
    /// A fresh machine with no bound session, no active turn, and an empty outbox.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Binds the active session identifier used on emitted [`SessionUpdate`] and [`PermissionRequest`] events.
    pub fn bind_session(&mut self, session_id: Str) {
        self.session = SessionBinding::Bound { session_id };
    }

    /// Returns the currently bound session identifier, when one is active.
    #[must_use]
    pub fn session_id(&self) -> Option<&Str> {
        match &self.session {
            SessionBinding::Unbound => None,
            SessionBinding::Bound { session_id } => Some(session_id),
        }
    }

    /// Queues a `control_request` `initialize` frame for a capability and auth probe.
    pub fn probe_initialize(&mut self) -> RequestId {
        self.enqueue_control(ControlKind::ProbeInitialize, encode::control_initialize)
    }

    /// Queues a `control_request` `initialize` frame for a newly started or resumed session process.
    pub fn session_initialize(&mut self) -> RequestId {
        self.enqueue_control(ControlKind::SessionInitialize, encode::control_initialize)
    }

    /// Queues a Claude control request implementing `session/set_config_option` for `model`, `mode`, or
    /// `thought_level` / `effort`.
    ///
    /// # Errors
    ///
    /// Returns an error description when `config_id` is unsupported or its value cannot be parsed.
    pub fn set_session_config_option(&mut self, params: &SetSessionConfigOptionParams) -> Result<RequestId, Str> {
        match params.config_id.as_str() {
            "model" => {
                let model = params.value.as_str();
                Ok(self.enqueue_control(ControlKind::SetConfigOption, |id| encode::control_set_model(id, model)))
            }
            "mode" => {
                let mode = params.value.as_str();
                Ok(self
                    .enqueue_control(ControlKind::SetConfigOption, |id| encode::control_set_permission_mode(id, mode)))
            }
            "thought_level" | "effort" => {
                let Some(tokens) = encode::thought_level_to_tokens(params.value.as_str()) else {
                    return Err(text!("unsupported Claude thought_level value: {}", params.value));
                };
                Ok(self.enqueue_control(ControlKind::SetConfigOption, |id| {
                    encode::control_set_max_thinking_tokens(id, tokens)
                }))
            }
            other => Err(text!("unsupported Claude session config option: {other}")),
        }
    }

    /// Queues a `user` message frame starting a turn of the active session.
    ///
    /// # Errors
    ///
    /// Returns an error description when another prompt turn is already running on this machine.
    pub fn prompt(&mut self, params: &PromptParams) -> Result<RequestId, Str> {
        if !matches!(self.prompt, PromptPhase::Idle) {
            return Err(text!("a Claude prompt turn is already running on this connection"));
        }
        let id = self.alloc_request_id();
        self.outbox.push(encode::user_prompt(&params.content));
        self.prompt = PromptPhase::Running {
            request_id: id,
            streamed_text: StreamedDelta::Unseen,
            streamed_thinking: StreamedDelta::Unseen,
            cancel_requested: CancelState::Active,
            last_call_input_tokens: 0,
            last_call_context_tokens: 0,
        };

        Ok(id)
    }

    /// Cancels the active turn by denying any pending `can_use_tool` prompts and sending `control_request: interrupt`.
    pub fn cancel(&mut self) {
        let pending = mem::take(&mut self.permissions);
        for asked in pending {
            self.outbox.push(encode::permission_deny(asked.request_id.as_str(), "Turn cancelled by client"));
        }
        if let PromptPhase::Running { cancel_requested, .. } = &mut self.prompt {
            *cancel_requested = CancelState::Requested;
            let control_id = self.alloc_control_id();
            self.outbox.push(encode::control_interrupt(control_id.as_str()));
            self.controls
                .insert(control_id, PendingControl { caller: ControlCaller::Internal, kind: ControlKind::Interrupt });
        }
    }

    /// Answers a pending Claude `can_use_tool` permission request.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::UnknownPermission`] when no matching permission request is waiting.
    pub fn answer_permission(&mut self, id: &RpcId, decision: &PermissionDecision) -> Result<(), ProtocolError> {
        let RpcId::Text(request_id) = id else {
            return Err(ProtocolError::UnknownPermission);
        };
        let Some(index) = self.permissions.iter().position(|asked| asked.request_id == *request_id) else {
            return Err(ProtocolError::UnknownPermission);
        };
        let asked = self.permissions.remove(index);
        let frame = match decision {
            PermissionDecision::Selected { option_id } if is_allow_option(option_id.as_str()) => {
                encode::permission_allow(asked.request_id.as_str(), &asked.input)
            }
            PermissionDecision::Selected { .. } => {
                encode::permission_deny(asked.request_id.as_str(), "Permission denied by policy")
            }
            PermissionDecision::Cancelled => {
                encode::permission_deny(asked.request_id.as_str(), "Permission cancelled by client")
            }
        };
        self.outbox.push(frame);

        Ok(())
    }

    /// Empties and returns every queued outbound NDJSON line (without trailing `\n`), in order.
    pub fn take_frames(&mut self) -> Vec<Str> {
        mem::take(&mut self.outbox)
    }

    /// Clears all in-flight state when the underlying subprocess or connection ends.
    pub fn disconnect(&mut self) {
        self.prompt = PromptPhase::Idle;
        self.controls.clear();
        self.permissions.clear();
        self.announced_tools.clear();
        self.outbox.clear();
    }

    /// Resets session-scoped state before spawning a replacement subprocess on the same connection.
    pub fn reset_for_new_process(&mut self) {
        self.disconnect();
        self.session = SessionBinding::Unbound;
    }

    /// Feeds one NDJSON stdout line from Claude into the machine and returns the resulting ACP events.
    ///
    /// # Errors
    ///
    /// Returns [`ProtocolError::Malformed`] when the line is not valid JSON or lacks a Claude frame `type`.
    pub fn receive_frame(&mut self, line: &str) -> Result<Vec<MachineEvent>, ProtocolError> {
        let frame = decode::decode_frame(line)?;

        Ok(self.apply_frame(frame))
    }

    /// Applies one decoded [`ClaudeFrame`] to machine state and produces zero or more [`MachineEvent`]s.
    fn apply_frame(&mut self, frame: ClaudeFrame) -> Vec<MachineEvent> {
        match frame {
            ClaudeFrame::ControlSuccess { request_id, init } => self.handle_control_success(&request_id, init),
            ClaudeFrame::ControlError { request_id, message } => self.handle_control_error(&request_id, message),
            ClaudeFrame::CanUseTool { request_id, tool_name, tool_use_id, input } => {
                self.handle_can_use_tool(request_id, tool_name, tool_use_id, input)
            }
            ClaudeFrame::UnsupportedControlRequest { request_id, subtype } => {
                let message = text!("unsupported control request subtype: {subtype}");
                self.outbox.push(encode::control_error(request_id.as_str(), message.as_str()));
                Vec::new()
            }
            ClaudeFrame::SystemInit { session_id, .. } => {
                self.maybe_adopt_session_id(&session_id);
                Vec::new()
            }
            ClaudeFrame::MessageStart { usage, single_call_context_tokens } => {
                if let PromptPhase::Running { streamed_text, streamed_thinking, .. } = &mut self.prompt {
                    *streamed_text = StreamedDelta::Unseen;
                    *streamed_thinking = StreamedDelta::Unseen;
                }
                self.record_call_usage(usage, single_call_context_tokens, false);
                Vec::new()
            }
            ClaudeFrame::MessageDelta { usage, single_call_context_tokens } => {
                self.record_call_usage(usage, single_call_context_tokens, true);
                Vec::new()
            }
            ClaudeFrame::TextDelta { session_id, text } => self.handle_text_delta(&session_id, text),
            ClaudeFrame::ThinkingDelta { session_id, text } => self.handle_thinking_delta(&session_id, text),
            ClaudeFrame::AssistantMessage { session_id, blocks, usage, single_call_context_tokens } => {
                self.record_call_usage(usage, single_call_context_tokens, false);
                self.handle_assistant_message(&session_id, blocks)
            }
            ClaudeFrame::UserToolResults { session_id, results } => self.handle_tool_results(&session_id, results),
            ClaudeFrame::TurnResult { session_id, outcome } => self.handle_turn_result(&session_id, outcome),
            ClaudeFrame::Ignored => Vec::new(),
        }
    }

    /// Resolves a successful `control_response` against pending outbound control requests.
    fn handle_control_success(&mut self, request_id: &Str, init: ClaudeInitInfo) -> Vec<MachineEvent> {
        let Some(pending) = self.controls.remove(request_id) else {
            return Vec::new();
        };
        let ControlCaller::External(acp_id) = pending.caller else {
            return Vec::new();
        };

        let answer = match pending.kind {
            ControlKind::ProbeInitialize => {
                let auth_methods = if init.auth_required {
                    vec![claude_terminal_login_method()]
                } else {
                    Vec::new()
                };
                Answer::Initialize(Initialized::Ready(InitializeResult {
                    protocol_version: PROTOCOL_VERSION,
                    agent_capabilities: claude_capabilities(),
                    auth_methods,
                }))
            }
            ControlKind::SessionInitialize => {
                if init.auth_required {
                    let error = RpcError {
                        code: AUTH_REQUIRED,
                        message: text!("Claude CLI requires authentication (`claude auth login`)"),
                        data: None,
                    };
                    Answer::NewSession(SessionOpened::Failed(RequestFailure::Rpc(error)))
                } else {
                    let session_id = self.current_session_id();
                    let created = SessionCreated {
                        session_id,
                        current_mode: init.current_mode.into_option(),
                        available_modes: init.available_modes,
                        current_model: init.current_model.into_option(),
                        available_models: init.available_models,
                    };
                    Answer::NewSession(SessionOpened::Ready(created))
                }
            }
            ControlKind::SetConfigOption => Answer::SetConfigOption(ConfigOptionSet::Done),
            ControlKind::Interrupt => return Vec::new(),
        };

        vec![MachineEvent::Answered { id: acp_id, answer }]
    }

    /// Resolves a failed `control_response` against pending outbound control requests.
    fn handle_control_error(&mut self, request_id: &Str, message: Str) -> Vec<MachineEvent> {
        let Some(pending) = self.controls.remove(request_id) else {
            return Vec::new();
        };
        let ControlCaller::External(acp_id) = pending.caller else {
            return Vec::new();
        };
        let failure = RequestFailure::Rpc(RpcError { code: -32001, message, data: None });
        let answer = match pending.kind {
            ControlKind::ProbeInitialize => Answer::Initialize(Initialized::Failed(failure)),
            ControlKind::SessionInitialize => Answer::NewSession(SessionOpened::Failed(failure)),
            ControlKind::SetConfigOption => Answer::SetConfigOption(ConfigOptionSet::Failed(failure)),
            ControlKind::Interrupt => return Vec::new(),
        };

        vec![MachineEvent::Answered { id: acp_id, answer }]
    }

    /// Translates an incoming Claude `can_use_tool` control request into an ACP [`PermissionRequest`].
    fn handle_can_use_tool(
        &mut self,
        request_id: Str,
        tool_name: Str,
        tool_use_id: WireText,
        input: Json,
    ) -> Vec<MachineEvent> {
        self.permissions.push(AskedPermission { request_id: request_id.clone(), input: input.clone() });
        let options = vec![
            PermissionOption {
                option_id: Str::from_static(PERMISSION_ALLOW_ONCE),
                name: text!("Allow"),
                kind: Some(Str::from_static(PERMISSION_ALLOW_ONCE)),
            },
            PermissionOption {
                option_id: Str::from_static(PERMISSION_REJECT_ONCE),
                name: text!("Reject"),
                kind: Some(Str::from_static(PERMISSION_REJECT_ONCE)),
            },
        ];
        let request = PermissionRequest {
            request_id: RpcId::Text(request_id),
            session_id: self.current_session_id(),
            tool_call_id: tool_use_id.into_option(),
            name: Some(tool_name.clone()),
            title: Some(tool_name),
            raw_input: Some(input),
            options,
        };

        vec![MachineEvent::PermissionRequested(request)]
    }

    /// Handles a streamed text delta and records that streamed text was seen for the current message.
    fn handle_text_delta(&mut self, wire_session: &WireText, text: Str) -> Vec<MachineEvent> {
        self.maybe_adopt_session_id(wire_session);
        if text.is_empty() {
            return Vec::new();
        }
        if let PromptPhase::Running { streamed_text, .. } = &mut self.prompt {
            *streamed_text = StreamedDelta::Seen;
        }
        let session_id = self.current_session_id();

        vec![MachineEvent::Update(SessionUpdate::AgentMessageChunk { session_id, text })]
    }

    /// Handles a streamed thinking delta and records that streamed thinking was seen for the current message.
    fn handle_thinking_delta(&mut self, wire_session: &WireText, text: Str) -> Vec<MachineEvent> {
        self.maybe_adopt_session_id(wire_session);
        if text.is_empty() {
            return Vec::new();
        }
        if let PromptPhase::Running { streamed_thinking, .. } = &mut self.prompt {
            *streamed_thinking = StreamedDelta::Seen;
        }
        let session_id = self.current_session_id();

        vec![MachineEvent::Update(SessionUpdate::AgentThoughtChunk { session_id, text })]
    }

    /// Handles a complete `assistant` message frame: emits `ToolCall` for every `tool_use` block, and emits fallback
    /// text/thinking chunks only when `stream_event` deltas did not already stream them.
    fn handle_assistant_message(&mut self, wire_session: &WireText, blocks: Vec<AssistantBlock>) -> Vec<MachineEvent> {
        self.maybe_adopt_session_id(wire_session);
        let session_id = self.current_session_id();
        let (emit_text, emit_thinking) = match self.prompt {
            PromptPhase::Running { streamed_text, streamed_thinking, .. } => {
                (streamed_text == StreamedDelta::Unseen, streamed_thinking == StreamedDelta::Unseen)
            }
            PromptPhase::Idle => (true, true),
        };

        let mut events = Vec::new();
        for block in blocks {
            match block {
                AssistantBlock::Text(text) => {
                    if emit_text && !text.is_empty() {
                        events.push(MachineEvent::Update(SessionUpdate::AgentMessageChunk {
                            session_id: session_id.clone(),
                            text,
                        }));
                    }
                }
                AssistantBlock::Thinking(text) => {
                    if emit_thinking && !text.is_empty() {
                        events.push(MachineEvent::Update(SessionUpdate::AgentThoughtChunk {
                            session_id: session_id.clone(),
                            text,
                        }));
                    }
                }
                AssistantBlock::ToolUse { id, name, input } => {
                    self.announced_tools.insert(id.clone(), name.clone());
                    events.push(MachineEvent::Update(SessionUpdate::ToolCall {
                        session_id: session_id.clone(),
                        tool_call_id: id,
                        name: Some(name.clone()),
                        title: name,
                        kind: Some(text!("tool_use")),
                        status: Some(text!("in_progress")),
                        raw_input: Some(input),
                    }));
                }
            }
        }

        events
    }

    /// Translates `tool_result` blocks in a `user` frame into [`SessionUpdate::ToolCallUpdate`] events.
    fn handle_tool_results(
        &mut self,
        wire_session: &WireText,
        results: Vec<decode::ToolResultBlock>,
    ) -> Vec<MachineEvent> {
        self.maybe_adopt_session_id(wire_session);
        let session_id = self.current_session_id();
        let mut events = Vec::new();

        for result in results {
            let name = self.announced_tools.get(&result.tool_use_id).cloned();
            let status = if result.is_error {
                text!("failed")
            } else {
                text!("completed")
            };
            events.push(MachineEvent::Update(SessionUpdate::ToolCallUpdate {
                session_id: session_id.clone(),
                tool_call_id: result.tool_use_id,
                name,
                title: None,
                status: Some(status),
                raw_output: result.output.into_option(),
            }));
        }

        events
    }

    /// Updates the current model call's single-request context window size without summing across tool rounds.
    fn record_call_usage(&mut self, usage: WireUsage, single_call_context_tokens: u64, is_delta: bool) {
        let PromptPhase::Running { last_call_input_tokens, last_call_context_tokens, .. } = &mut self.prompt else {
            return;
        };
        if single_call_context_tokens > 0 {
            *last_call_context_tokens = single_call_context_tokens;
            return;
        }
        let WireUsage::Present(usage) = usage else {
            return;
        };
        let call_input =
            usage.input_tokens.saturating_add(usage.cached_read_tokens).saturating_add(usage.cached_write_tokens);
        if call_input > 0 || !is_delta {
            *last_call_input_tokens = call_input;
        }
        let context = last_call_input_tokens.saturating_add(usage.output_tokens);
        if context > 0 {
            *last_call_context_tokens = context;
        }
    }

    /// Resolves the active prompt turn when Claude emits its terminal `result` frame.
    fn handle_turn_result(&mut self, wire_session: &WireText, outcome: ResultOutcome) -> Vec<MachineEvent> {
        self.maybe_adopt_session_id(wire_session);
        let phase = mem::take(&mut self.prompt);
        let PromptPhase::Running { request_id, cancel_requested, last_call_context_tokens, .. } = phase else {
            return Vec::new();
        };

        let prompted = match (cancel_requested, outcome) {
            (
                CancelState::Requested,
                ResultOutcome::Stopped { usage, last_iteration_context_tokens, context_limit_tokens, .. }
                | ResultOutcome::Failed { usage, last_iteration_context_tokens, context_limit_tokens, .. },
            ) => {
                let context_tokens = if last_call_context_tokens > 0 {
                    last_call_context_tokens
                } else {
                    last_iteration_context_tokens
                };
                Prompted::Done(PromptOutcome {
                    stop_reason: AcpStopReason::Cancelled,
                    usage: usage.into_option(),
                    context_tokens,
                    context_limit_tokens,
                })
            }
            (
                CancelState::Active,
                ResultOutcome::Stopped { stop_reason, usage, last_iteration_context_tokens, context_limit_tokens },
            ) => {
                let context_tokens = if last_call_context_tokens > 0 {
                    last_call_context_tokens
                } else {
                    last_iteration_context_tokens
                };
                Prompted::Done(PromptOutcome {
                    stop_reason,
                    usage: usage.into_option(),
                    context_tokens,
                    context_limit_tokens,
                })
            }
            (CancelState::Active, ResultOutcome::Failed { code, message, .. }) => {
                let error = RpcError { code, message, data: None };
                Prompted::Failed(RequestFailure::Rpc(error))
            }
        };

        vec![MachineEvent::Answered { id: request_id, answer: Answer::Prompt(prompted) }]
    }

    /// Adopts `wire_session` if no session id was bound yet.
    fn maybe_adopt_session_id(&mut self, wire_session: &WireText) {
        if let WireText::Present(id) = wire_session {
            if matches!(self.session, SessionBinding::Unbound) && !id.is_empty() {
                self.session = SessionBinding::Bound { session_id: id.clone() };
            }
        }
    }

    /// Returns the bound session id or an empty string if unbound.
    fn current_session_id(&self) -> Str {
        match &self.session {
            SessionBinding::Bound { session_id } => session_id.clone(),
            SessionBinding::Unbound => Str::default(),
        }
    }

    /// Allocates a new [`RequestId`] and corresponding Claude `control_request` frame.
    fn enqueue_control(&mut self, kind: ControlKind, build: impl FnOnce(&str) -> Str) -> RequestId {
        let acp_id = self.alloc_request_id();
        let control_id = self.alloc_control_id();
        let frame = build(control_id.as_str());
        self.outbox.push(frame);
        self.controls.insert(control_id, PendingControl { caller: ControlCaller::External(acp_id), kind });

        acp_id
    }

    /// Allocates the next monotonic ACP [`RequestId`].
    fn alloc_request_id(&mut self) -> RequestId {
        self.next_id += 1;

        RequestId::from_raw(self.next_id)
    }

    /// Allocates the next monotonic Claude `control_request` identifier string.
    fn alloc_control_id(&mut self) -> Str {
        self.next_id += 1;
        let id = self.next_id;

        text!("ctrl-{id}")
    }
}

/// Whether `option_id` represents an allow permission decision.
fn is_allow_option(option_id: &str) -> bool {
    matches!(option_id, PERMISSION_ALLOW_ONCE | "allow_always" | "allow")
}

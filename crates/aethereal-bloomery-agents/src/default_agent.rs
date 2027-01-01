//! Editable baseline `#[agent]` actor (`DefaultAgent`, Bloomery ADR-0005 §2.8).
//!
//! Fresh chat agents start on [`DefaultAgent`] instead of a non-WASM wrapper so any agent can immediately read its
//! own source file, add deterministic `0`-token reflexes (`on_mail`, `on_timer`, `on_build_event`), durable state, or
//! typed `#[tool]` actions, compile on its `codeBranch` via `build`, and switch its live code source via its own
//! `Caller`-guarded `set_code_source` tool.

use aethereal_actor::{Anywhere, Beginning, Fault, Portability, Turn, Upgrades, actor};
use aethereal_bloomery_agent::{
    AgentControl, AgentIdentity, AgentMail, AgentStatus, CodeSource, HeadRef, PromptRequest, TimerToken, TurnDone,
    agent,
};
use aethereal_bloomery_journal::Seq;
use aethereal_data::{Plain, Str, text};
use aethereal_tools::{Caller, ToolError, ToolSpec, tools};

/// Startup configuration for [`DefaultAgent`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.default_agent_config")]
pub struct DefaultAgentConfig {
    /// Initial durable note persisted in actor state and inspectable at `0` LLM tokens.
    pub note: Str,
    /// When `true`, handles simple `"ping"` mail at `0` LLM tokens with a `"pong"` reply instead of waking the cortex.
    pub auto_reply_enabled: bool,
}

/// Typed build notification handled by [`DefaultAgent::on_build_event`] at `0` LLM tokens.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.default_build_event")]
pub struct DefaultBuildEvent {
    /// Branch whose Sabi build completed or failed.
    pub branch: HeadRef,
    /// Journal sequence number of the build request.
    pub build_seq: Seq,
    /// Whether the build succeeded.
    pub succeeded: bool,
    /// Concise build summary or diagnostic line.
    pub summary: Str,
}

/// Input payload for [`DefaultAgent`]'s `read_self_state` tool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.read_self_state_in")]
#[tool(
    name = "read_self_state",
    output = ReadSelfStateOut,
    doc = "Reads this agent's durable counters, note, code source, and 0-token reflex settings without waking its LLM cortex.",
)]
pub struct ReadSelfStateIn {}

/// Output payload returned by [`DefaultAgent`]'s `read_self_state` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.read_self_state_out")]
pub struct ReadSelfStateOut {
    /// Completed LLM cortex turns observed through `on_turn_done`.
    pub turn_count: u32,
    /// Deterministic `0`-token reflex invocations handled in Rust without waking the LLM.
    pub reflex_count: u32,
    /// Delayed non-blocking timer wakeups observed through `on_timer`.
    pub timer_count: u32,
    /// Durable scratch note stored in actor state.
    pub last_note: Str,
    /// Whether the built-in `0`-token `"ping"` -> `"pong"` reflex is currently active.
    pub auto_reply_enabled: bool,
    /// Whether this agent is currently paused.
    pub paused: bool,
    /// Current live code source requested by this agent (`Inherit` or `Branch(HeadRef)`).
    pub code_source: CodeSource,
}

/// Tri-state update for [`DefaultAgent`]'s built-in `0`-token `"ping"` -> `"pong"` reflex.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.auto_reply_update")]
pub enum AutoReplyUpdate {
    /// Leave the current `auto_reply_enabled` setting unchanged.
    #[default]
    Keep,
    /// Enable the built-in `0`-token `"ping"` -> `"pong"` reflex.
    Enabled,
    /// Disable the built-in `0`-token `"ping"` -> `"pong"` reflex.
    Disabled,
}

/// Whether [`DefaultAgent`] has received its authoritative host [`AgentIdentity`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.identity_binding")]
pub enum IdentityBinding {
    /// Host identity has not been delivered yet.
    #[default]
    Unbound,
    /// Authoritative host identity and unforgeable session scopes are bound.
    Bound(AgentIdentity),
}

/// Input payload for [`DefaultAgent`]'s `set_self_note` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.set_self_note_in")]
#[tool(
    name = "set_self_note",
    output = SetSelfNoteOut,
    doc = "Updates this agent's durable scratch note and sets or keeps the built-in `0`-token `ping` reflex.",
)]
pub struct SetSelfNoteIn {
    /// New durable note persisted in actor state.
    pub note: Str,
    /// Whether to keep, enable, or disable the `0`-token `"ping"` -> `"pong"` mail reflex.
    pub auto_reply: AutoReplyUpdate,
}

/// Output payload returned by [`DefaultAgent`]'s `set_self_note` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.set_self_note_out")]
pub struct SetSelfNoteOut {
    /// Previous durable note before this update.
    pub previous_note: Str,
    /// Active durable note after this update.
    pub current_note: Str,
    /// Active `auto_reply_enabled` flag after this update.
    pub auto_reply_enabled: bool,
}

/// Input payload for [`DefaultAgent`]'s `Caller`-guarded `set_code_source` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.set_code_source_in")]
#[tool(
    name = "set_code_source",
    output = SetCodeSourceOut,
    doc = "Switches this agent's live `#[agent]` WASM code source to `\"Inherit\"` (nearest ancestor / `ACTIVE_AGENTS`) \
           or `{\"Branch\": <HeadRef>}` (for example `{\"Branch\":{\"DeskAgent\":1}}` or \
           `{\"Branch\":{\"Branch\":\"my-branch\"}}`). Authorized strictly for the host owner, this agent's own ACP \
           session, or its direct supervising parent.",
)]
pub struct SetCodeSourceIn {
    /// Target code source (`CodeSource::Inherit` or `CodeSource::Branch(HeadRef)`).
    pub source: CodeSource,
}

/// Output payload returned by [`DefaultAgent`]'s `set_code_source` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.set_code_source_out")]
pub struct SetCodeSourceOut {
    /// Newly requested code source sent over `AgentGuest::SetCodeSource`.
    pub source: CodeSource,
}

/// Real editable baseline `#[agent]` WASM actor for general Bloomery chat agents (Bloomery ADR-0005 §2.8).
///
/// Edit this file on your `codeBranch` to specialize reflexes, timers, durable state, or offered `#[tool]` methods,
/// compile via `build`, and switch your live code source via `call_agent_tool` (`tool: "set_code_source"`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Portability, Upgrades)]
#[kind(name = "bloomery.agents.default_agent")]
pub struct DefaultAgent {
    turn_count: u32,
    reflex_count: u32,
    timer_count: u32,
    last_note: Str,
    auto_reply_enabled: bool,
    paused: bool,
    identity: IdentityBinding,
    code_source: CodeSource,
}

impl DefaultAgent {
    /// Number of completed LLM cortex turns recorded by `on_turn_done`.
    #[must_use]
    pub const fn turn_count(&self) -> u32 {
        self.turn_count
    }

    /// Number of `0`-token Rust reflex invocations handled without waking the LLM cortex.
    #[must_use]
    pub const fn reflex_count(&self) -> u32 {
        self.reflex_count
    }

    /// Number of delayed timer wakeups handled by `on_timer`.
    #[must_use]
    pub const fn timer_count(&self) -> u32 {
        self.timer_count
    }

    /// Current durable scratch note stored in actor state.
    #[must_use]
    pub const fn last_note(&self) -> &Str {
        &self.last_note
    }

    /// Whether the built-in `0`-token `"ping"` -> `"pong"` reflex is enabled.
    #[must_use]
    pub const fn auto_reply_enabled(&self) -> bool {
        self.auto_reply_enabled
    }

    /// Whether this agent is currently paused.
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    /// Last authoritative colony identity and unforgeable session scopes delivered by the host.
    #[must_use]
    pub const fn identity(&self) -> IdentityBinding {
        self.identity
    }

    /// Current code source last requested through `set_code_source`.
    #[must_use]
    pub const fn code_source(&self) -> &CodeSource {
        &self.code_source
    }

    fn is_authorized_caller(&self, caller: Caller) -> bool {
        match caller {
            Caller::Owner => true,
            Caller::Scoped { scope } => match self.identity {
                IdentityBinding::Bound(identity) => identity.is_authorized_controller(Caller::Scoped { scope }),
                IdentityBinding::Unbound => false,
            },
            Caller::Session { .. } => false,
        }
    }
}

#[aethereal_bloomery_agent::agent(
    label = "DefaultAgent",
    prompt = "Help the human build, verify, and evolve Bloomery stages or agents. Read your own source file from \
              [Self: ...] (`crates/aethereal-bloomery-agents/src/default_agent.rs`), edit it on your `code_branch`, \
              compile with `build`, then call your native session-local `set_code_source` tool to run on your branch \
              or revert to `Inherit`.",
    bundle = false
)]
#[tools]
#[actor(parent = Anywhere, key = u64)]
impl DefaultAgent {
    fn begin(config: DefaultAgentConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        agent::begin(turn)?;
        agent::offer_tools(turn, Self::tool_sheets(), turn.me().protocol())?;
        Ok(Self {
            turn_count: 0,
            reflex_count: 0,
            timer_count: 0,
            last_note: config.note,
            auto_reply_enabled: config.auto_reply_enabled,
            paused: false,
            identity: IdentityBinding::Unbound,
            code_source: CodeSource::Inherit,
        })
    }

    /// Returns this agent's durable counters, note, code source, and reflex state at `0` LLM tokens.
    #[tool(spec)]
    fn read_self_state(&mut self, _: ReadSelfStateIn) -> ReadSelfStateOut {
        ReadSelfStateOut {
            turn_count: self.turn_count,
            reflex_count: self.reflex_count,
            timer_count: self.timer_count,
            last_note: self.last_note.clone(),
            auto_reply_enabled: self.auto_reply_enabled,
            paused: self.paused,
            code_source: self.code_source.clone(),
        }
    }

    /// Updates this agent's durable note and optional `auto_reply_enabled` flag at `0` LLM tokens.
    #[tool(spec)]
    fn set_self_note(&mut self, input: SetSelfNoteIn) -> SetSelfNoteOut {
        let previous_note = core::mem::replace(&mut self.last_note, input.note);
        match input.auto_reply {
            AutoReplyUpdate::Keep => {}
            AutoReplyUpdate::Enabled => self.auto_reply_enabled = true,
            AutoReplyUpdate::Disabled => self.auto_reply_enabled = false,
        }
        self.reflex_count = self.reflex_count.saturating_add(1);
        SetSelfNoteOut {
            previous_note,
            current_note: self.last_note.clone(),
            auto_reply_enabled: self.auto_reply_enabled,
        }
    }

    /// Switches this agent's live `#[agent]` WASM code source (`Inherit` or `Branch(head)`), strictly allowing only
    /// `Caller::Owner`, this agent's own ACP session `ToolScope`, or its direct supervising parent's `ToolScope`.
    #[tool(spec)]
    fn set_code_source(
        &mut self,
        input: SetCodeSourceIn,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SetCodeSourceOut, ToolError> {
        if !self.is_authorized_caller(caller) {
            return Err(ToolError::refused(Str::from_static(
                "unauthorized caller: only the host owner, this agent's own session, or its direct parent may call \
                 `set_code_source`",
            )));
        }
        agent::set_code_source(turn, input.source.clone())?;
        self.code_source = input.source.clone();
        self.reflex_count = self.reflex_count.saturating_add(1);
        Ok(SetCodeSourceOut { source: input.source })
    }

    /// Handles a build notification at `0` LLM tokens, recording status without waking the cortex.
    #[tell]
    fn on_build_event(&mut self, event: DefaultBuildEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.reflex_count = self.reflex_count.saturating_add(1);
        if self.paused {
            return Ok(());
        }
        let outcome = if event.succeeded {
            "ok"
        } else {
            "failed"
        };
        let detail = if event.summary.is_empty() {
            text!("build {} on {} {outcome}", event.build_seq.value(), event.branch)
        } else {
            text!("build {} on {} {outcome}: {}", event.build_seq.value(), event.branch, event.summary)
        };
        agent::report_status(turn, AgentStatus::Reflex, detail)
    }

    #[agent]
    fn on_mail(&mut self, mail: AgentMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.paused {
            return Ok(());
        }
        if self.auto_reply_enabled && mail.body.as_str().trim().eq_ignore_ascii_case("ping") {
            self.reflex_count = self.reflex_count.saturating_add(1);
            agent::report_status(turn, AgentStatus::Reflex, Str::from_static("0-token ping reflex"))?;
            let reply = AgentMail::new(mail.sender, Str::from_static("pong"));
            return agent::send_mail(turn, mail.sender, reply);
        }
        agent::prompt_with(turn, PromptRequest { text: mail.body, attachments: mail.attachments })
    }

    #[agent]
    fn on_turn_done(&mut self, done: TurnDone, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.turn_count = self.turn_count.saturating_add(1);
        let status = if done.succeeded {
            AgentStatus::Resting
        } else {
            AgentStatus::Error
        };
        agent::report_status(turn, status, done.summary)
    }

    #[agent]
    fn on_timer(&mut self, token: TimerToken, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.timer_count = self.timer_count.saturating_add(1);
        self.reflex_count = self.reflex_count.saturating_add(1);
        if self.paused {
            return Ok(());
        }
        agent::report_status(turn, AgentStatus::Reflex, text!("timer {} fired (#{})", token.raw(), self.timer_count))
    }

    #[agent]
    fn on_control(&mut self, control: AgentControl, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match control {
            AgentControl::Pause => {
                self.paused = true;
                agent::interrupt(turn)?;
                agent::report_status(turn, AgentStatus::Paused, Str::from_static("agent paused"))
            }
            AgentControl::Resume | AgentControl::Wake => {
                self.paused = false;
                agent::report_status(turn, AgentStatus::Resting, Str::from_static("ready"))
            }
            AgentControl::StopTurn => agent::interrupt(turn),
            AgentControl::Archive => {
                self.paused = true;
                agent::interrupt(turn)?;
                agent::withdraw_tools(turn)?;
                agent::report_status(turn, AgentStatus::Done, Str::from_static("agent archived"))?;
                turn.close();
                Ok(())
            }
        }
    }

    #[agent]
    fn on_identity(&mut self, identity: AgentIdentity, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.identity = IdentityBinding::Bound(identity);
        Ok(())
    }
}

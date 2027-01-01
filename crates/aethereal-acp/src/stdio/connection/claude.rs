//! Native Claude CLI `stream-json` subprocess wiring inside [`AcpConnection`] (ADR-0070).

use super::{
    AcpConnection, Asking, Exit, Link, Output, Sending, Source, Starting, StreamChannel, Wires, Writes, hang_up, queue,
};
use crate::claude::args::{fallback_session_uuid, format_uuid_v4};
use crate::claude::{ClaudeMachine, ClaudeSessionTarget, build_cli_args, claude_capabilities};
use crate::machine::PROTOCOL_VERSION;
use crate::protocol::{
    Authenticated, ConfigOptionSet, InitializeResult, Initialized, LoadSessionParams, NewSessionParams,
    PermissionDecision, PromptParams, Prompted, RequestFailure, RpcError, RpcId, SessionOpened,
    SetSessionConfigOptionParams,
};
use crate::stdio::{Acp, AcpEvent, AcpStartError, DisconnectReason, Launch, LaunchOutcome, Launched};
use crate::{MachineEvent, NdjsonFramer};
use aethereal_actor::{ActorRef, Answered, Beginning, Draw, Drawn, Fault, Held, Level, Reply, Turn, path};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_process::{ExitStatus, Piped, Processes, Start, Started, Stderr, Stdio, Stop};
use aethereal_tcp::{HungUp, Read, Write, Wrote};
use core::mem;

/// Whether a Claude connection spawns immediately for a capability probe or lazily per session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.claude_launch_mode")]
pub enum ClaudeLaunchMode {
    /// Spawn immediately on open (`--no-session-persistence`) so `ProbeAgent` verifies the binary and auth.
    Probe,
    /// Stay in standby until `NewSession` or `LoadSession` provides `cwd`, `mcp_servers`, and session target.
    Session,
}

/// Answer tag held while drawing 128 bits of host randomness to form a Claude `--session-id` UUID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.minting_claude_session")]
pub struct MintingClaudeSession;

/// Whether a running Claude subprocess was launched for a probe or an active session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum ClaudeProcessRole {
    Probe,
    Session,
}

/// Subprocess lifecycle for a Claude CLI `stream-json` connection.
#[derive(Debug, Bound)]
pub enum ClaudeProcess {
    /// No `claude` subprocess is currently running (waiting for `NewSession` or `LoadSession`).
    Standby,
    /// Drawing 16 random bytes from the host to mint an RFC 4122 v4 UUID for `--session-id`.
    DrawingSessionId { params: NewSessionParams, held: Held<SessionOpened> },
    /// Asked `Processes` to start `claude` for a probe; will notify `root` on `Started`.
    StartingProbe { root: ActorRef<Acp> },
    /// Asked `Processes` to start `claude` for a new or resumed session.
    StartingSession { target: ClaudeSessionTarget, held: Held<SessionOpened> },
    /// The `claude` subprocess is running and its stdio pipes are connected.
    Running { wires: Wires, role: ClaudeProcessRole },
}

/// Active Claude CLI `stream-json` connection state held inside [`AcpConnection`].
#[derive(Debug, Bound)]
pub struct ClaudeLink {
    pub launch: Launch,
    pub machine: ClaudeMachine,
    pub process: ClaudeProcess,
    pub generation: u64,
    pub retired_exits: u32,
    pub session_sequence: u64,
    pub max_line_bytes: u32,
}

impl ClaudeLink {
    /// Builds initial state for a Claude connection during [`AcpConnection::begin`].
    pub fn begin(
        key: u64,
        launch: Launch,
        root: ActorRef<Acp>,
        mode: ClaudeLaunchMode,
        max_line_bytes: u32,
        turn: &mut Beginning<'_, AcpConnection>,
    ) -> Result<Self, Fault> {
        let process = match mode {
            ClaudeLaunchMode::Probe => {
                let args = build_cli_args(&launch.args, &ClaudeSessionTarget::Probe, &[]);
                let start = Start {
                    program: launch.program.clone(),
                    args,
                    working_dir: launch.working_dir.clone(),
                    environment: launch.environment.clone(),
                    stdin: Stdio::Connected,
                    stdout: Stdio::Connected,
                    stderr: Stderr::Connected,
                    starter: turn.me().protocol(),
                };
                turn.to(path::<Processes>(())).ask(&start, &Starting)?;
                ClaudeProcess::StartingProbe { root }
            }
            ClaudeLaunchMode::Session => {
                turn.to(root).send(&Launched { key, outcome: LaunchOutcome::Running })?;
                ClaudeProcess::Standby
            }
        };

        Ok(Self {
            launch,
            machine: ClaudeMachine::new(),
            process,
            generation: 0,
            retired_exits: 0,
            session_sequence: 0,
            max_line_bytes,
        })
    }
}

impl AcpConnection {
    /// Handles `Processes::Start` completion for a Claude probe or session subprocess.
    pub fn claude_started(&mut self, answered: Answered<Started>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Link::Claude(claude) = &mut self.link else {
            return Ok(());
        };
        let running = match answered {
            Answered::Yes(Started::Running { process, pipe: Piped::Connected(stdio), stderr }) => {
                Ok((process, stdio, stderr))
            }
            Answered::Yes(Started::Running { process, .. }) => {
                turn.to(process).send(&Stop)?;
                Err(AcpStartError::Failed { detail: text!("the Claude program's stdio was not connected") })
            }
            Answered::Yes(Started::Refused(refused)) => Err(AcpStartError::from(refused)),
            Answered::No(unanswered) => Err(AcpStartError::Failed { detail: text!("{unanswered:?}") }),
        };

        let previous = mem::replace(&mut claude.process, ClaudeProcess::Standby);
        match (previous, running) {
            (ClaudeProcess::StartingProbe { root }, Ok((process, stdio, stderr))) => {
                let generation = claude.generation;
                self.reading.open(
                    turn,
                    stdio.protocol(),
                    Read,
                    Source { channel: StreamChannel::Output, generation },
                )?;
                if let Piped::Connected(errors) = stderr {
                    self.reading.open(
                        turn,
                        errors.protocol(),
                        Read,
                        Source { channel: StreamChannel::Errors, generation },
                    )?;
                }
                let owner = super::Owner::Process { process, stdio, stderr, exit: Exit::Running };
                let wires = Wires { writing: stdio.protocol(), owner, writes: Writes::Idle, output: Output::Open };
                claude.process = ClaudeProcess::Running { wires, role: ClaudeProcessRole::Probe };
                turn.to(root).send(&Launched { key: self.key, outcome: LaunchOutcome::Running })?;
                self.claude_flush(turn)
            }
            (ClaudeProcess::StartingProbe { root }, Err(refused)) => {
                turn.to(root).send(&Launched { key: self.key, outcome: LaunchOutcome::Refused(refused) })?;
                turn.close();
                Ok(())
            }
            (ClaudeProcess::StartingSession { target, held }, Ok((process, stdio, stderr))) => {
                let generation = claude.generation;
                let max_line = u64::from(claude.max_line_bytes);
                self.output = NdjsonFramer::new(max_line);
                self.errors = NdjsonFramer::new(max_line);
                self.reading.open(
                    turn,
                    stdio.protocol(),
                    Read,
                    Source { channel: StreamChannel::Output, generation },
                )?;
                if let Piped::Connected(errors) = stderr {
                    self.reading.open(
                        turn,
                        errors.protocol(),
                        Read,
                        Source { channel: StreamChannel::Errors, generation },
                    )?;
                }
                let owner = super::Owner::Process { process, stdio, stderr, exit: Exit::Running };
                let wires = Wires { writing: stdio.protocol(), owner, writes: Writes::Idle, output: Output::Open };
                claude.process = ClaudeProcess::Running { wires, role: ClaudeProcessRole::Session };
                if let Some(session_id) = target.session_id() {
                    claude.machine.bind_session(session_id.clone());
                }
                let id = claude.machine.session_initialize();
                self.asking.insert(id, Asking::Session(held));
                self.claude_flush(turn)
            }
            (ClaudeProcess::StartingSession { held, .. }, Err(refused)) => {
                let error =
                    RpcError { code: -32001, message: text!("failed to start Claude CLI: {refused:?}"), data: None };
                turn.answer(held, &SessionOpened::Failed(RequestFailure::Rpc(error)))?;
                Ok(())
            }
            (other, Ok((process, ..))) => {
                claude.process = other;
                turn.to(process).send(&Stop)?;
                Ok(())
            }
            (other, Err(_)) => {
                claude.process = other;
                Ok(())
            }
        }
    }

    /// Handles host randomness completion when minting a UUID for `NewSession`.
    pub fn claude_drawn(&mut self, answered: &Answered<Drawn>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Link::Claude(claude) = &mut self.link else {
            return Ok(());
        };
        let previous = mem::replace(&mut claude.process, ClaudeProcess::Standby);
        let ClaudeProcess::DrawingSessionId { params, held } = previous else {
            claude.process = previous;
            return Ok(());
        };

        let session_id = match answered {
            Answered::Yes(Drawn::Bytes(bytes)) => format_uuid_v4(*bytes),
            _ => {
                claude.session_sequence += 1;
                fallback_session_uuid(self.key, claude.session_sequence)
            }
        };
        let target = ClaudeSessionTarget::New { session_id };
        self.start_claude_session(params.cwd, &params.mcp_servers, target, held, turn)
    }

    /// Answers `Initialize` for a Claude connection (live probe control request or standby capability response).
    pub fn claude_initialize(&mut self, turn: &mut Turn<'_, Self>) -> Result<Reply<Initialized>, Fault> {
        let Link::Claude(claude) = &mut self.link else {
            return Ok(Reply::Now(Initialized::Failed(RequestFailure::Disconnected)));
        };
        if matches!(claude.process, ClaudeProcess::Running { role: ClaudeProcessRole::Probe, .. }) {
            let id = claude.machine.probe_initialize();
            let (held, later) = turn.hold();
            self.asking.insert(id, Asking::Initialize(held));
            self.claude_flush(turn)?;
            return Ok(Reply::Later(later));
        }

        let ready = InitializeResult {
            protocol_version: PROTOCOL_VERSION,
            agent_capabilities: claude_capabilities(),
            auth_methods: Vec::new(),
        };

        Ok(Reply::Now(Initialized::Ready(ready)))
    }

    /// Answers `Authenticate` for Claude (authentication happens via `claude auth login` in a terminal).
    #[allow(clippy::unused_self, reason = "keeps sibling Claude handler signatures uniform")]
    pub fn claude_authenticate(&mut self) -> Reply<Authenticated> {
        let error = RpcError {
            code: -32601,
            message: text!("Claude CLI uses terminal authentication (`claude auth login`)"),
            data: None,
        };

        Reply::Now(Authenticated::Failed(RequestFailure::Rpc(error)))
    }

    /// Starts a fresh persistent Claude session, drawing a UUID v4 for `--session-id`.
    pub fn claude_new_session(
        &mut self,
        params: NewSessionParams,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionOpened>, Fault> {
        self.retire_claude_process(turn)?;
        let (held, later) = turn.hold();
        let Link::Claude(claude) = &mut self.link else {
            return Ok(Reply::Now(SessionOpened::Failed(RequestFailure::Disconnected)));
        };
        claude.process = ClaudeProcess::DrawingSessionId { params, held };
        turn.run(&Draw, &MintingClaudeSession)?;

        Ok(Reply::Later(later))
    }

    /// Resumes an existing Claude session via `--resume <session_id>`.
    pub fn claude_load_session(
        &mut self,
        params: LoadSessionParams,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionOpened>, Fault> {
        self.retire_claude_process(turn)?;
        let (held, later) = turn.hold();
        let target = ClaudeSessionTarget::Resume { session_id: params.session_id };
        self.start_claude_session(params.cwd, &params.mcp_servers, target, held, turn)?;

        Ok(Reply::Later(later))
    }

    /// Applies `model`, `mode`, or `thought_level` / `effort` via Claude `control_request`.
    pub fn claude_set_config_option(
        &mut self,
        params: &SetSessionConfigOptionParams,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<ConfigOptionSet>, Fault> {
        let Link::Claude(claude) = &mut self.link else {
            return Ok(Reply::Now(ConfigOptionSet::Failed(RequestFailure::Disconnected)));
        };
        if !matches!(claude.process, ClaudeProcess::Running { role: ClaudeProcessRole::Session, .. }) {
            return Ok(Reply::Now(ConfigOptionSet::Failed(RequestFailure::Disconnected)));
        }
        let id = match claude.machine.set_session_config_option(params) {
            Ok(id) => id,
            Err(message) => {
                let error = RpcError { code: -32602, message, data: None };
                return Ok(Reply::Now(ConfigOptionSet::Failed(RequestFailure::Rpc(error))));
            }
        };
        let (held, later) = turn.hold();
        self.asking.insert(id, Asking::SetConfigOption(held));
        self.claude_flush(turn)?;

        Ok(Reply::Later(later))
    }

    /// Sends a user prompt turn to the active persistent Claude subprocess.
    pub fn claude_prompt(
        &mut self,
        params: &PromptParams,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Prompted>, Fault> {
        let Link::Claude(claude) = &mut self.link else {
            return Ok(Reply::Now(Prompted::Failed(RequestFailure::Disconnected)));
        };
        if !matches!(claude.process, ClaudeProcess::Running { role: ClaudeProcessRole::Session, .. }) {
            return Ok(Reply::Now(Prompted::Failed(RequestFailure::Disconnected)));
        }
        let id = match claude.machine.prompt(params) {
            Ok(id) => id,
            Err(message) => {
                let error = RpcError { code: -32001, message, data: None };
                return Ok(Reply::Now(Prompted::Failed(RequestFailure::Rpc(error))));
            }
        };
        let (held, later) = turn.hold();
        self.asking.insert(id, Asking::Prompt(held));
        self.claude_flush(turn)?;

        Ok(Reply::Later(later))
    }

    /// Cancels an active Claude turn by denying pending permissions and sending `control_request: interrupt`.
    pub fn claude_cancel(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Link::Claude(claude) = &mut self.link else {
            return Ok(());
        };
        claude.machine.cancel();

        self.claude_flush(turn)
    }

    /// Answers a pending Claude `can_use_tool` permission request.
    pub fn claude_answer_permission(
        &mut self,
        request_id: &RpcId,
        decision: &PermissionDecision,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Link::Claude(claude) = &mut self.link else {
            return Ok(());
        };
        if let Err(error) = claude.machine.answer_permission(request_id, decision) {
            turn.log(Level::Warn, format_args!("a Claude permission answer was dropped: {error}"));
        }

        self.claude_flush(turn)
    }

    /// Hands one NDJSON stdout line to [`ClaudeMachine`] and dispatches every resulting ACP event.
    pub fn claude_frame(&mut self, turn: &mut Turn<'_, Self>, line: &str) -> Result<(), Fault> {
        let events = {
            let Link::Claude(claude) = &mut self.link else {
                return Ok(());
            };
            match claude.machine.receive_frame(line) {
                Ok(events) => events,
                Err(error) => {
                    turn.log(Level::Warn, format_args!("Claude sent a non-protocol line: {error}"));
                    return Ok(());
                }
            }
        };

        for event in events {
            match event {
                MachineEvent::Answered { id, answer } => {
                    if let Some(asking) = self.asking.remove(&id) {
                        asking.answer(turn, answer)?;
                    }
                }
                MachineEvent::Update(update) => {
                    turn.to(self.listener).send(&AcpEvent::Update(update))?;
                }
                MachineEvent::PermissionRequested(request) => {
                    turn.to(self.listener).send(&AcpEvent::PermissionRequested(request))?;
                }
            }
        }

        Ok(())
    }

    /// Flushes queued Claude NDJSON frames to the active subprocess stdin, paced one write at a time.
    pub fn claude_flush(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Link::Claude(claude) = &mut self.link else {
            return Ok(());
        };
        for frame in claude.machine.take_frames() {
            queue(&mut self.unsent, frame.as_bytes());
            queue(&mut self.unsent, b"\n");
        }
        let ClaudeProcess::Running { wires, .. } = &mut claude.process else {
            return Ok(());
        };
        if wires.writes == Writes::Out {
            return Ok(());
        }
        let Some(next) = self.unsent.pop_front() else {
            return Ok(());
        };
        let Ok(bytes) = turn.put(next) else {
            turn.log(Level::Error, "the engine had no room for a write to Claude");
            return self.disconnect(turn, DisconnectReason::HungUp { how: HungUp::NoRoom });
        };
        turn.to(wires.writing).ask(&Write { parts: vec![bytes] }, &Sending)?;
        wires.writes = Writes::Out;

        Ok(())
    }

    /// Handles write completion on a Claude subprocess stdin pipe.
    pub fn claude_wrote(&mut self, answered: Answered<Wrote>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Link::Claude(claude) = &mut self.link else {
            return Ok(());
        };
        let ClaudeProcess::Running { wires, .. } = &mut claude.process else {
            return Ok(());
        };
        wires.writes = Writes::Idle;
        if answered == Answered::Yes(Wrote::Sent) {
            return self.claude_flush(turn);
        }
        turn.log(Level::Warn, format_args!("a write to Claude failed: {answered:?}"));

        self.disconnect(turn, DisconnectReason::HungUp { how: HungUp::Reset })
    }

    /// Handles EOF on a Claude subprocess stdout pipe.
    pub fn claude_output_ended(&mut self, turn: &mut Turn<'_, Self>, how: HungUp) -> Result<(), Fault> {
        let Link::Claude(claude) = &mut self.link else {
            return Ok(());
        };
        let ClaudeProcess::Running { wires, .. } = &mut claude.process else {
            return Ok(());
        };
        match wires.owner {
            super::Owner::Transport => self.disconnect(turn, DisconnectReason::HungUp { how }),
            super::Owner::Process { exit: Exit::Exited(status), .. } => {
                self.disconnect(turn, DisconnectReason::Exited { status })
            }
            super::Owner::Process { process, exit: Exit::Running, .. } => {
                wires.output = Output::Ended(how);
                turn.to(process).send(&Stop)?;
                Ok(())
            }
        }
    }

    /// Handles `Exited` from `Processes` for a Claude subprocess, ignoring exits from retired generations.
    pub fn claude_exited(&mut self, status: ExitStatus, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Link::Claude(claude) = &mut self.link else {
            return Ok(());
        };
        if claude.retired_exits > 0 {
            claude.retired_exits -= 1;
            return Ok(());
        }
        let ClaudeProcess::Running { wires, .. } = &mut claude.process else {
            return Ok(());
        };
        let super::Owner::Process { exit, .. } = &mut wires.owner else {
            return Ok(());
        };
        *exit = Exit::Exited(status);
        if let Output::Ended(_) = wires.output {
            return self.disconnect(turn, DisconnectReason::Exited { status });
        }

        Ok(())
    }

    /// Tears down all Claude state and any in-flight subprocess or pending launch when the connection disconnects.
    pub fn claude_disconnect(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Link::Claude(claude) = &mut self.link else {
            return Ok(());
        };
        claude.machine.disconnect();
        let previous = mem::replace(&mut claude.process, ClaudeProcess::Standby);
        match previous {
            ClaudeProcess::Standby => {}
            ClaudeProcess::DrawingSessionId { held, .. } | ClaudeProcess::StartingSession { held, .. } => {
                turn.answer(held, &SessionOpened::Failed(RequestFailure::Disconnected))?;
            }
            ClaudeProcess::StartingProbe { root } => {
                let refused = AcpStartError::Failed { detail: text!("closed before Claude probe started") };
                turn.to(root).send(&Launched { key: self.key, outcome: LaunchOutcome::Refused(refused) })?;
            }
            ClaudeProcess::Running { wires, .. } => {
                hang_up(turn, wires)?;
            }
        }

        Ok(())
    }

    /// Spawns the `claude` subprocess for a new or resumed session.
    fn start_claude_session(
        &mut self,
        cwd: Str,
        mcp_servers: &[crate::protocol::McpServer],
        target: ClaudeSessionTarget,
        held: Held<SessionOpened>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Link::Claude(claude) = &mut self.link else {
            turn.answer(held, &SessionOpened::Failed(RequestFailure::Disconnected))?;
            return Ok(());
        };
        let working_dir = if cwd.is_empty() {
            claude.launch.working_dir.clone()
        } else {
            Some(cwd)
        };
        let args = build_cli_args(&claude.launch.args, &target, mcp_servers);
        let start = Start {
            program: claude.launch.program.clone(),
            args,
            working_dir,
            environment: claude.launch.environment.clone(),
            stdin: Stdio::Connected,
            stdout: Stdio::Connected,
            stderr: Stderr::Connected,
            starter: turn.me().protocol(),
        };
        claude.process = ClaudeProcess::StartingSession { target, held };
        turn.to(path::<Processes>(())).ask(&start, &Starting)?;

        Ok(())
    }

    /// Stops any existing Claude subprocess cleanly before spawning a replacement session subprocess.
    fn retire_claude_process(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for (_, asking) in mem::take(&mut self.asking) {
            asking.fail(turn, RequestFailure::Disconnected)?;
        }
        self.unsent.clear();
        let Link::Claude(claude) = &mut self.link else {
            return Ok(());
        };
        claude.machine.reset_for_new_process();
        let previous = mem::replace(&mut claude.process, ClaudeProcess::Standby);
        match previous {
            ClaudeProcess::Standby => {}
            ClaudeProcess::DrawingSessionId { held, .. } | ClaudeProcess::StartingSession { held, .. } => {
                turn.answer(held, &SessionOpened::Failed(RequestFailure::Disconnected))?;
            }
            ClaudeProcess::StartingProbe { root } => {
                let refused = AcpStartError::Failed { detail: text!("superseded by session start") };
                turn.to(root).send(&Launched { key: self.key, outcome: LaunchOutcome::Refused(refused) })?;
            }
            ClaudeProcess::Running { wires, .. } => {
                claude.generation += 1;
                if matches!(wires.owner, super::Owner::Process { exit: Exit::Running, .. }) {
                    claude.retired_exits += 1;
                }
                hang_up(turn, wires)?;
            }
        }

        Ok(())
    }
}

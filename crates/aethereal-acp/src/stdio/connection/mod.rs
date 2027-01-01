//! A connection: one agent spoken to over a byte stream, its program's stdin and stdout or a transport it was handed,
//! each line it writes handed to its protocol machine (ACP or Claude `stream-json`), and each frame the machine writes
//! sent to it (ADR-0070).

mod claude;

pub use claude::{ClaudeLaunchMode, MintingClaudeSession};

use super::{Acp, AcpEvent, AcpEvents, AcpStartError, DisconnectReason, LaunchOutcome, Launched};
use crate::protocol::{
    AuthenticateParams, Authenticated, CancelParams, ConfigOptionSet, InitializeParams, Initialized, LoadSessionParams,
    NewSessionParams, PermissionDecision, PromptParams, Prompted, RequestFailure, RpcId, SessionOpened,
    SetSessionConfigOptionParams,
};
use crate::remote::{ConnectingRemote, RemoteChannel, RemoteEndpoint, RemoteStreamFramer, ResponseFraming};
use crate::{AcpMachine, Answer, FrameError, MachineEvent, NdjsonFramer, RequestId};
use aethereal_actor::{
    ActorRef, Answered, Beginning, Drawn, Ended, Fault, Held, Level, Number, Part, ProtocolRef, Reply, Streams, Taken,
    Turn, actor, path,
};
use aethereal_data::{ActorPath, Bound, Ephemeral, Kind, PathSegment, Plain, Str, bounded, text};
use aethereal_http::{
    Client, Connect as HttpConnect, Connected as HttpConnected, Finished, Follow, Header, Http, HttpConnecting, Method,
    Outgoing, Received, Receiving, Switch,
};
use aethereal_process::{
    Environment, ExitStatus, Exited, Pipe, Piped, Process, Processes, Start, Started, Stderr, Stdio, Stop,
};
use aethereal_tcp::{Finish, HungUp, Read, Reading, Shut, Transport, Write, Writing, Wrote};
use claude::ClaudeLink;
use core::mem;
use std::collections::{BTreeMap, VecDeque};
use std::num::NonZeroU32;

/// The most bytes of one write: well under what a pipe or a connection holds unsent by default, so a frame of any
/// length, an image in Base64, goes in writes one at a time and is never answered `Full`.
const WRITE_BYTES: usize = 64 * 1024;

/// How many parts of each stream a connection reads ahead of what it has taken: each part is one read, of at most
/// 64 KiB, so a few keep an agent writing while a long line is put together.
const WINDOW: u32 = 4;

/// Asks a connection to `initialize` its agent: the first request of every connection.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.initialize")]
pub struct Initialize(pub InitializeParams);

/// Asks a connection to `authenticate` its agent with one of its agent's auth methods.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.authenticate")]
pub struct Authenticate(pub AuthenticateParams);

/// Asks a connection for a new session of its agent.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.new_session")]
pub struct NewSession(pub NewSessionParams);

/// Asks a connection to load a session of its agent again.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.load_session")]
pub struct LoadSession(pub LoadSessionParams);

/// Asks a connection to set a session config option (`thought_level`, `model`, `mode`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.set_session_config_option")]
pub struct SetSessionConfigOption(pub SetSessionConfigOptionParams);

/// Asks a connection for a turn of a session: answered once the turn has stopped, its updates told to the listener
/// as it runs.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.prompt")]
pub struct Prompt(pub PromptParams);

/// Tells a connection to cancel a session's turn: the agent answers the turn's prompt `Cancelled`, and every
/// permission the session asked for and the listener has not answered is answered cancelled.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.cancel")]
pub struct Cancel(pub CancelParams);

/// Tells a connection the listener's answer to a permission its agent asked for.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.answer_permission")]
pub struct AnswerPermission {
    pub request_id: RpcId,
    pub decision: PermissionDecision,
}

/// Tells a connection to end: its agent's stdin is finished and its program stopped, or its transport shut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.close")]
pub struct Close;

/// The program a connection starts, as its profile and its open state it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.launch")]
pub struct Launch {
    pub program: Str,
    pub args: Vec<Str>,
    pub working_dir: Option<Str>,
    pub environment: Environment,
}

/// How a connection reaches its agent.
#[derive(Debug, Bound)]
#[kind(name = "aether.acp.plan")]
pub enum Plan {
    /// It starts the agent's program beneath `Processes`, and tells the root, `root`, once it has.
    Launch { launch: Launch, root: ActorRef<Acp> },
    /// It speaks Claude CLI bidirectional `stream-json` over stdio beneath `Processes`.
    Claude { launch: Launch, root: ActorRef<Acp>, mode: ClaudeLaunchMode },
    /// It reads and writes this transport.
    Attach(Transport),
    /// It speaks Streamable HTTP/SSE/NDJSON over `Http` to a remote ACP worker endpoint.
    Remote { endpoint: RemoteEndpoint, root: ActorRef<Acp> },
}

/// What a connection is made from: its key beneath the root, how it reaches its agent, its listener, and the longest
/// line it reads.
#[derive(Debug, Bound)]
#[kind(name = "aether.acp.connection_config")]
pub struct ConnectionConfig {
    pub key: u64,
    pub plan: Plan,
    pub listener: ProtocolRef<AcpEvents>,
    pub max_line_bytes: u32,
}

/// What a connection keeps for its start: nothing, as it makes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.starting")]
pub struct Starting;

/// What a connection keeps for a write: nothing, as it has one out at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.sending")]
pub struct Sending;

/// Which of an agent's stdio streams a part was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum StreamChannel {
    /// Its stdout, or its transport: protocol frames.
    Output,
    /// Its stderr: lines of its log.
    Errors,
}

/// A tagged stream source, carrying its subprocess generation so retired pipes never race a replacement session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
struct Source {
    channel: StreamChannel,
    generation: u64,
}

/// A request of the listener's the agent has not answered, by what it answers.
#[derive(Bound)]
enum Asking {
    Initialize(Held<Initialized>),
    Authenticate(Held<Authenticated>),
    Session(Held<SessionOpened>),
    SetConfigOption(Held<ConfigOptionSet>),
    Prompt(Held<Prompted>),
}

impl Asking {
    /// Answers its asker with `answer`, or as malformed when it answers another kind of request, which the machine
    /// never does.
    fn answer(self, turn: &mut Turn<'_, AcpConnection>, answer: Answer) -> Result<(), Fault> {
        match (self, answer) {
            (Self::Initialize(held), Answer::Initialize(answer)) => turn.answer(held, &answer)?,
            (Self::Authenticate(held), Answer::Authenticate(answer)) => turn.answer(held, &answer)?,
            (Self::Session(held), Answer::NewSession(answer) | Answer::LoadSession(answer)) => {
                turn.answer(held, &answer)?;
            }
            (Self::SetConfigOption(held), Answer::SetConfigOption(answer)) => turn.answer(held, &answer)?,
            (Self::Prompt(held), Answer::Prompt(answer)) => turn.answer(held, &answer)?,
            (asking, _) => {
                let detail = text!("answered as another request");
                asking.fail(turn, RequestFailure::Malformed { detail })?;
            }
        }

        Ok(())
    }

    /// Answers its asker that its request came to nothing, as `failure` says.
    fn fail(self, turn: &mut Turn<'_, AcpConnection>, failure: RequestFailure) -> Result<(), Fault> {
        match self {
            Self::Initialize(held) => turn.answer(held, &Initialized::Failed(failure))?,
            Self::Authenticate(held) => turn.answer(held, &Authenticated::Failed(failure))?,
            Self::Session(held) => turn.answer(held, &SessionOpened::Failed(failure))?,
            Self::SetConfigOption(held) => turn.answer(held, &ConfigOptionSet::Failed(failure))?,
            Self::Prompt(held) => turn.answer(held, &Prompted::Failed(failure))?,
        }

        Ok(())
    }
}

/// Whether a program a connection started still runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Exit {
    Running,
    Exited(ExitStatus),
}

/// What a connection's byte stream is: the pipes of a program it started, or a transport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum Owner {
    /// A program it started and stops as it ends: its process, the pipe of its stdin and stdout, the pipe of its
    /// stderr, and whether it has exited.
    Process { process: ActorRef<Process>, stdio: ActorRef<Pipe>, stderr: Piped, exit: Exit },
    /// A transport, which it shuts as it ends.
    Transport,
}

/// Where a connection's writing stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Writes {
    /// No write is out: the next is sent as it is made.
    Idle,
    /// A write is out, and the next waits for its answer.
    Out,
}

/// Where a connection's reading of its agent's frames stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Output {
    Open,
    /// It ended, as `HungUp` says, before its program was told exited: the connection waits for that.
    Ended(HungUp),
}

/// The byte stream of a connection that has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
struct Wires {
    writing: ProtocolRef<Writing>,
    owner: Owner,
    writes: Writes,
    output: Output,
}

/// Lifecycle state of one remote HTTP client channel inside [`RemoteWires`].
#[derive(Debug, Default, Bound)]
struct RemoteChannelState {
    client: Option<ActorRef<Client>>,
    connecting: bool,
    in_flight: bool,
    queue: VecDeque<Str>,
}

/// Active remote Streamable HTTP connection state held by [`AcpConnection`].
#[derive(Debug, Bound)]
struct RemoteWires {
    endpoint: RemoteEndpoint,
    primary: RemoteChannelState,
    sidecar: RemoteChannelState,
    session_header: Option<Str>,
    max_line_bytes: u32,
}

/// Where a connection stands.
#[derive(Debug, Bound)]
enum Link {
    /// It has asked `Processes` to start its program, and tells `root` once it has.
    Starting { root: ActorRef<Acp> },
    /// It reads and writes its agent over stdio/byte-stream.
    Running(Wires),
    /// It speaks Claude CLI bidirectional `stream-json` over stdio beneath `Processes`.
    Claude(Box<ClaudeLink>),
    /// It is dialing the remote ACP HTTP endpoint and will tell `root` once open.
    ConnectingRemote { endpoint: RemoteEndpoint, root: ActorRef<Acp>, max_line_bytes: u32 },
    /// It speaks Streamable HTTP/SSE/NDJSON to its remote ACP endpoint.
    Remote(Box<RemoteWires>),
}

/// One agent, spoken to over a byte stream or remote HTTP endpoint, beneath the root, keyed by the root's count
/// (ADR-0070): it is asked to [`Initialize`], [`Authenticate`], open a [`NewSession`] or [`LoadSession`], and
/// [`Prompt`], each answered once the agent has; and told to [`Cancel`] a turn, to [`AnswerPermission`], and to
/// [`Close`]. What the agent tells and asks as a turn runs, and each line of its stderr, it tells its listener as an
/// [`AcpEvent`].
///
/// It reads its agent's frames through a [`Reading`] stream, paced by its credit, and writes them one write at a
/// time, so a slow agent holds back what is written to it. A program it started is its own: the program's process and
/// pipes watch it, so they end with it, and it watches its listener, so it ends, stopping the program, once its
/// listener does.
#[derive(Bound)]
#[kind(name = "aether.acp.connection")]
pub struct AcpConnection {
    key: u64,
    listener: ProtocolRef<AcpEvents>,
    machine: AcpMachine,
    output: NdjsonFramer,
    errors: NdjsonFramer,
    reading: Streams<Reading, Source>,
    http_streams: Streams<Receiving, RemoteChannel>,
    primary_framer: Ephemeral<Option<RemoteStreamFramer>>,
    sidecar_framer: Ephemeral<Option<RemoteStreamFramer>>,
    asking: BTreeMap<RequestId, Asking>,
    /// Bytes of frames not yet written, each at most [`WRITE_BYTES`].
    unsent: VecDeque<Vec<u8>>,
    link: Link,
}

#[actor(key = u64, parent = Acp, depends(Processes))]
impl AcpConnection {
    fn begin(config: ConnectionConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.watch(config.listener);
        let window = NonZeroU32::new(WINDOW).unwrap_or(NonZeroU32::MIN);
        let mut reading = Streams::new(window);
        let http_streams = Streams::new(window);
        let link = match config.plan {
            Plan::Launch { launch, root } => {
                let start = Start {
                    program: launch.program,
                    args: launch.args,
                    working_dir: launch.working_dir,
                    environment: launch.environment,
                    stdin: Stdio::Connected,
                    stdout: Stdio::Connected,
                    stderr: Stderr::Connected,
                    starter: turn.me().protocol(),
                };
                turn.to(path::<Processes>(())).ask(&start, &Starting)?;
                Link::Starting { root }
            }
            Plan::Claude { launch, root, mode } => {
                let claude = ClaudeLink::begin(config.key, launch, root, mode, config.max_line_bytes, turn)?;
                Link::Claude(Box::new(claude))
            }
            Plan::Attach(transport) => {
                reading.open(
                    turn,
                    transport.reading,
                    Read,
                    Source { channel: StreamChannel::Output, generation: 0 },
                )?;
                Link::Running(Wires {
                    writing: transport.writing,
                    owner: Owner::Transport,
                    writes: Writes::Idle,
                    output: Output::Open,
                })
            }
            Plan::Remote { endpoint, root } => {
                if let Some(http) = find_http_in_beginning(turn) {
                    let connect = HttpConnect { peer: endpoint.peer() };
                    turn.to(http).ask(&connect, &ConnectingRemote { channel: RemoteChannel::Primary })?;
                    Link::ConnectingRemote { endpoint, root, max_line_bytes: config.max_line_bytes }
                } else {
                    let refused =
                        AcpStartError::Failed { detail: text!("no Http root is available for remote ACP endpoint") };
                    turn.to(root).send(&Launched { key: config.key, outcome: LaunchOutcome::Refused(refused) })?;
                    Link::Starting { root }
                }
            }
        };
        let framer = || NdjsonFramer::new(u64::from(config.max_line_bytes));

        Ok(Self {
            key: config.key,
            listener: config.listener,
            machine: AcpMachine::new(),
            output: framer(),
            errors: framer(),
            reading,
            http_streams,
            primary_framer: Ephemeral::default(),
            sidecar_framer: Ephemeral::default(),
            asking: BTreeMap::new(),
            unsent: VecDeque::new(),
            link,
        })
    }

    /// Its program started, or did not: it reads the program's stdout and stderr and writes its stdin, and tells the
    /// root; or tells the root why not, and ends.
    #[answer]
    fn started(
        &mut self,
        (answered, Starting): (Answered<Started>, Starting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return self.claude_started(answered, turn);
        }
        let Link::Starting { root } = self.link else {
            return Ok(());
        };
        let running = match answered {
            Answered::Yes(Started::Running { process, pipe: Piped::Connected(stdio), stderr }) => {
                Ok((process, stdio, stderr))
            }
            Answered::Yes(Started::Running { process, .. }) => {
                turn.to(process).send(&Stop)?;
                Err(AcpStartError::Failed { detail: text!("the program's stdio was not connected") })
            }
            Answered::Yes(Started::Refused(refused)) => Err(AcpStartError::from(refused)),
            Answered::No(unanswered) => Err(AcpStartError::Failed { detail: text!("{unanswered:?}") }),
        };
        let (process, stdio, stderr) = match running {
            Ok(running) => running,
            Err(refused) => {
                turn.to(root).send(&Launched { key: self.key, outcome: LaunchOutcome::Refused(refused) })?;
                turn.close();
                return Ok(());
            }
        };
        self.reading.open(turn, stdio.protocol(), Read, Source { channel: StreamChannel::Output, generation: 0 })?;
        if let Piped::Connected(errors) = stderr {
            self.reading.open(
                turn,
                errors.protocol(),
                Read,
                Source { channel: StreamChannel::Errors, generation: 0 },
            )?;
        }
        let owner = Owner::Process { process, stdio, stderr, exit: Exit::Running };
        self.link =
            Link::Running(Wires { writing: stdio.protocol(), owner, writes: Writes::Idle, output: Output::Open });
        turn.to(root).send(&Launched { key: self.key, outcome: LaunchOutcome::Running })?;

        self.flush(turn)
    }

    /// Host randomness completed while minting a Claude `--session-id` UUID.
    #[answer]
    fn drawn(
        &mut self,
        (answered, MintingClaudeSession): (Answered<Drawn>, MintingClaudeSession),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.claude_drawn(&answered, turn)
    }

    #[request]
    fn initialize(
        &mut self,
        Initialize(params): Initialize,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Initialized>, Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return self.claude_initialize(turn);
        }
        let id = self.machine.initialize(&params);
        let (held, later) = turn.hold();
        self.asking.insert(id, Asking::Initialize(held));
        self.flush(turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn authenticate(
        &mut self,
        Authenticate(params): Authenticate,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Authenticated>, Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return Ok(self.claude_authenticate());
        }
        let id = self.machine.authenticate(&params);
        let (held, later) = turn.hold();
        self.asking.insert(id, Asking::Authenticate(held));
        self.flush(turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn new_session(
        &mut self,
        NewSession(params): NewSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionOpened>, Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return self.claude_new_session(params, turn);
        }
        let id = self.machine.new_session(&params);
        let (held, later) = turn.hold();
        self.asking.insert(id, Asking::Session(held));
        self.flush(turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn load_session(
        &mut self,
        LoadSession(params): LoadSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<SessionOpened>, Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return self.claude_load_session(params, turn);
        }
        let id = self.machine.load_session(&params);
        let (held, later) = turn.hold();
        self.asking.insert(id, Asking::Session(held));
        self.flush(turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn set_session_config_option(
        &mut self,
        SetSessionConfigOption(params): SetSessionConfigOption,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<ConfigOptionSet>, Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return self.claude_set_config_option(&params, turn);
        }
        let id = self.machine.set_session_config_option(&params);
        let (held, later) = turn.hold();
        self.asking.insert(id, Asking::SetConfigOption(held));
        self.flush(turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn prompt(&mut self, Prompt(params): Prompt, turn: &mut Turn<'_, Self>) -> Result<Reply<Prompted>, Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return self.claude_prompt(&params, turn);
        }
        let id = self.machine.prompt(&params);
        let (held, later) = turn.hold();
        self.asking.insert(id, Asking::Prompt(held));
        self.flush(turn)?;

        Ok(Reply::Later(later))
    }

    #[tell]
    fn cancel(&mut self, Cancel(params): Cancel, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return self.claude_cancel(turn);
        }
        self.machine.cancel(&params);

        self.flush(turn)
    }

    /// Writes the listener's answer to a permission; one to a permission the agent is not waiting on, as one the
    /// listener answered twice, is logged and dropped.
    #[tell]
    fn answer_permission(&mut self, answer: AnswerPermission, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return self.claude_answer_permission(&answer.request_id, &answer.decision, turn);
        }
        if let Err(error) = self.machine.answer_permission(&answer.request_id, &answer.decision) {
            turn.log(Level::Warn, format_args!("an answer to a permission was dropped: {error}"));
        }

        self.flush(turn)
    }

    #[tell]
    fn close(&mut self, _: Close, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.disconnect(turn, DisconnectReason::Closed)
    }

    /// Its listener has ended, which is the one actor it watches: no one wants the agent any more.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if ended.actor().id() != self.listener.id() {
            return Ok(());
        }

        self.disconnect(turn, DisconnectReason::Closed)
    }

    /// Bytes its agent wrote: frames handed to the machine, or lines of its stderr told to the listener.
    #[tell]
    fn part(&mut self, part: Part<Reading>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Taken { value, kept, .. }) = self.reading.part(turn, part)? else {
            return Ok(());
        };
        let source = *kept;
        if let Link::Claude(claude) = &self.link {
            if source.generation != claude.generation {
                return Ok(());
            }
        }
        let bytes = turn.read(&value.bytes);
        let lines = match source.channel {
            StreamChannel::Output => self.output.push(bytes),
            StreamChannel::Errors => self.errors.push(bytes),
        };

        self.lines(turn, source.channel, lines)
    }

    /// A stream of its agent's ended: the last line of it is read; and once its frames have ended, the connection
    /// ends, when its program has exited or it has none, or stops its program and waits for it to exit.
    #[answer]
    fn hung_up(
        &mut self,
        (answered, number): (Answered<HungUp>, Number),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(source) = self.reading.answered(turn, &answered, number)? else {
            return Ok(());
        };
        if let Link::Claude(claude) = &self.link {
            if source.generation != claude.generation {
                return Ok(());
            }
        }
        let last = match source.channel {
            StreamChannel::Output => self.output.finish(),
            StreamChannel::Errors => self.errors.finish(),
        };
        self.lines(turn, source.channel, last.into_iter().collect())?;
        if source.channel == StreamChannel::Errors {
            return Ok(());
        }
        let how = match answered {
            Answered::Yes(how) => how,
            Answered::No(_) => HungUp::Reset,
        };

        self.output_ended(turn, how)
    }

    /// Its program has exited: once its frames have ended too, the connection ends.
    #[tell]
    fn exited(&mut self, Exited { status, .. }: Exited, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return self.claude_exited(status, turn);
        }
        let Link::Running(Wires { owner: Owner::Process { exit, .. }, output, .. }) = &mut self.link else {
            return Ok(());
        };
        *exit = Exit::Exited(status);
        if let Output::Ended(_) = output {
            return self.disconnect(turn, DisconnectReason::Exited { status });
        }

        Ok(())
    }

    /// A write was answered: the next is sent; or it was not sent, and the stream is gone, so the connection ends.
    #[answer]
    fn wrote(
        &mut self,
        (answered, Sending): (Answered<Wrote>, Sending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return self.claude_wrote(answered, turn);
        }
        let Link::Running(wires) = &mut self.link else {
            return Ok(());
        };
        wires.writes = Writes::Idle;
        if answered == Answered::Yes(Wrote::Sent) {
            return self.flush(turn);
        }
        turn.log(Level::Warn, format_args!("a write to the agent failed: {answered:?}"));

        self.disconnect(turn, DisconnectReason::HungUp { how: HungUp::Reset })
    }

    /// The `Http` client dial for a remote ACP endpoint finished.
    #[answer]
    fn remote_connected(
        &mut self,
        (answered, ctx): (Answered<HttpConnected>, ConnectingRemote),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let client = match answered {
            Answered::Yes(HttpConnected::Open { client }) => Ok(client),
            Answered::Yes(other) => Err(text!("remote ACP HTTP connect failed: {other:?}")),
            Answered::No(unanswered) => Err(text!("remote ACP HTTP connect unanswered: {unanswered:?}")),
        };

        if let Link::ConnectingRemote { endpoint, root, max_line_bytes } = &self.link {
            let (endpoint, root, max_line_bytes) = (endpoint.clone(), *root, *max_line_bytes);
            match client {
                Ok(client) => {
                    self.link = Link::Remote(Box::new(RemoteWires {
                        endpoint,
                        primary: RemoteChannelState { client: Some(client), ..RemoteChannelState::default() },
                        sidecar: RemoteChannelState::default(),
                        session_header: None,
                        max_line_bytes,
                    }));
                    turn.to(root).send(&Launched { key: self.key, outcome: LaunchOutcome::Running })?;
                    return self.flush(turn);
                }
                Err(detail) => {
                    turn.to(root).send(&Launched {
                        key: self.key,
                        outcome: LaunchOutcome::Refused(AcpStartError::Failed { detail }),
                    })?;
                    turn.close();
                    return Ok(());
                }
            }
        }

        let Link::Remote(remote) = &mut self.link else {
            return Ok(());
        };
        match (ctx.channel, client) {
            (RemoteChannel::Primary, Ok(client)) => {
                remote.primary.client = Some(client);
                remote.primary.connecting = false;
                self.pump_remote(turn)
            }
            (RemoteChannel::Sidecar, Ok(client)) => {
                remote.sidecar.client = Some(client);
                remote.sidecar.connecting = false;
                self.pump_remote(turn)
            }
            (RemoteChannel::Primary, Err(detail)) => {
                remote.primary.connecting = false;
                turn.log(Level::Warn, format_args!("remote ACP primary reconnect failed: {detail}"));
                self.disconnect(turn, DisconnectReason::HungUp { how: HungUp::Reset })
            }
            (RemoteChannel::Sidecar, Err(detail)) => {
                remote.sidecar.connecting = false;
                turn.log(Level::Warn, format_args!("remote ACP sidecar connect failed: {detail}"));
                Ok(())
            }
        }
    }

    /// One streamed part of a remote Streamable HTTP ACP response (head or chunk of JSON/SSE/NDJSON bytes).
    #[tell]
    fn remote_part(&mut self, part: Part<Receiving>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(Taken { value, kept, .. }) = self.http_streams.part(turn, part)? else {
            return Ok(());
        };
        let channel = *kept;
        let max_line_bytes = match &self.link {
            Link::Remote(remote) => remote.max_line_bytes,
            _ => return Ok(()),
        };
        match value {
            Received::Head(head) => {
                if let Link::Remote(remote) = &mut self.link {
                    for header in &head.headers {
                        if header.name.as_str().eq_ignore_ascii_case("acp-session-id")
                            || header.name.as_str().eq_ignore_ascii_case("mcp-session-id")
                        {
                            remote.session_header = Some(header.value.clone());
                        }
                    }
                }
                if !(200..300).contains(&head.status) {
                    turn.log(Level::Warn, format_args!("remote ACP HTTP endpoint answered status {}", head.status));
                }
                let mode = ResponseFraming::from_response(head.status, &head.headers);
                let framer = RemoteStreamFramer::new(mode, max_line_bytes);
                match channel {
                    RemoteChannel::Primary => *self.primary_framer = Some(framer),
                    RemoteChannel::Sidecar => *self.sidecar_framer = Some(framer),
                }
            }
            Received::Bytes(bytes) => {
                let raw = turn.read(&bytes);
                let decoded = match channel {
                    RemoteChannel::Primary => {
                        self.primary_framer.as_mut().map_or_else(Vec::new, |framer| framer.push(raw))
                    }
                    RemoteChannel::Sidecar => {
                        self.sidecar_framer.as_mut().map_or_else(Vec::new, |framer| framer.push(raw))
                    }
                };
                self.deliver_remote_frames(turn, decoded)?;
            }
            Received::Switched { .. } => {}
        }
        Ok(())
    }

    /// One Streamable HTTP response finished on `Primary` or `Sidecar`.
    #[answer]
    fn remote_finished(
        &mut self,
        (answered, number): (Answered<Finished>, Number),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(channel) = self.http_streams.answered(turn, &answered, number)? else {
            return Ok(());
        };
        let trailing = match channel {
            RemoteChannel::Primary => self.primary_framer.take().map_or_else(Vec::new, |mut framer| framer.finish()),
            RemoteChannel::Sidecar => self.sidecar_framer.take().map_or_else(Vec::new, |mut framer| framer.finish()),
        };
        self.deliver_remote_frames(turn, trailing)?;

        let mut fatal = false;
        if let Link::Remote(remote) = &mut self.link {
            match channel {
                RemoteChannel::Primary => {
                    remote.primary.in_flight = false;
                    match answered {
                        Answered::Yes(Finished::Whole) => {}
                        Answered::Yes(Finished::Closed(_)) => {
                            remote.primary.client = None;
                        }
                        Answered::Yes(Finished::Failed(failure)) => {
                            remote.primary.client = None;
                            turn.log(Level::Warn, format_args!("remote ACP HTTP request failed: {failure:?}"));
                            fatal = true;
                        }
                        Answered::No(_) => {
                            remote.primary.client = None;
                            fatal = true;
                        }
                    }
                }
                RemoteChannel::Sidecar => {
                    remote.sidecar.in_flight = false;
                    if !matches!(answered, Answered::Yes(Finished::Whole)) {
                        remote.sidecar.client = None;
                    }
                }
            }
        }
        if fatal {
            return self.disconnect(turn, DisconnectReason::HungUp { how: HungUp::Reset });
        }
        self.pump_remote(turn)
    }
}

impl AcpConnection {
    /// Handles each of `lines` read from `channel`.
    fn lines(
        &mut self,
        turn: &mut Turn<'_, Self>,
        channel: StreamChannel,
        lines: Vec<Result<Str, FrameError>>,
    ) -> Result<(), Fault> {
        for line in lines {
            let line = match line {
                Ok(line) => line,
                Err(error) => {
                    turn.log(Level::Warn, format_args!("a line of the agent's {channel:?} was dropped: {error:?}"));
                    continue;
                }
            };
            match channel {
                StreamChannel::Output => self.frame(turn, &line)?,
                StreamChannel::Errors => {
                    turn.log(Level::Debug, format_args!("the agent's stderr: {line}"));
                    turn.to(self.listener).send(&AcpEvent::StderrLine(line))?;
                }
            }
        }

        self.flush(turn)
    }

    /// Hands `frame` to the active machine, and does what it meant: answers the request it answers, or tells the
    /// listener what the agent told or asks. A frame that means nothing is logged and passed over.
    fn frame(&mut self, turn: &mut Turn<'_, Self>, frame: &str) -> Result<(), Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return self.claude_frame(turn, frame);
        }
        let events = match self.machine.receive_frame(frame) {
            Ok(events) => events,
            Err(error) => {
                turn.log(Level::Warn, format_args!("the agent sent {error}"));
                return Ok(());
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

    /// Takes the machine's frames into what is unsent, each ended by `\n`, and sends the next write when none is out.
    fn flush(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return self.claude_flush(turn);
        }
        if let Link::Remote(remote) = &mut self.link {
            for frame in self.machine.take_frames() {
                if remote.primary.in_flight {
                    remote.sidecar.queue.push_back(frame);
                } else {
                    remote.primary.queue.push_back(frame);
                }
            }
            return self.pump_remote(turn);
        }
        if matches!(self.link, Link::ConnectingRemote { .. }) {
            return Ok(());
        }
        for frame in self.machine.take_frames() {
            queue(&mut self.unsent, frame.as_bytes());
            queue(&mut self.unsent, b"\n");
        }
        let Link::Running(wires) = &mut self.link else {
            return Ok(());
        };
        if wires.writes == Writes::Out {
            return Ok(());
        }
        let Some(next) = self.unsent.pop_front() else {
            return Ok(());
        };
        let Ok(bytes) = turn.put(next) else {
            turn.log(Level::Error, "the engine had no room for a write to the agent");
            return self.disconnect(turn, DisconnectReason::HungUp { how: HungUp::NoRoom });
        };
        turn.to(wires.writing).ask(&Write { parts: vec![bytes] }, &Sending)?;
        wires.writes = Writes::Out;

        Ok(())
    }

    /// Its agent's frames have ended, as `how` says: a transport's connection ends; a program's ends once it is told
    /// the program exited, and the program, which closed its stdout, is stopped so it does.
    fn output_ended(&mut self, turn: &mut Turn<'_, Self>, how: HungUp) -> Result<(), Fault> {
        if matches!(self.link, Link::Claude(_)) {
            return self.claude_output_ended(turn, how);
        }
        let Link::Running(wires) = &mut self.link else {
            return Ok(());
        };
        match wires.owner {
            Owner::Transport => self.disconnect(turn, DisconnectReason::HungUp { how }),
            Owner::Process { exit: Exit::Exited(status), .. } => {
                self.disconnect(turn, DisconnectReason::Exited { status })
            }
            Owner::Process { process, exit: Exit::Running, .. } => {
                wires.output = Output::Ended(how);
                turn.to(process).send(&Stop)?;
                Ok(())
            }
        }
    }

    /// Ends the connection, as `reason` says: every request waiting is answered `Disconnected`, the listener is told,
    /// and its byte stream hung up: a program's stdin finished, its pipes shut, and the program stopped; or a
    /// transport shut.
    fn disconnect(&mut self, turn: &mut Turn<'_, Self>, reason: DisconnectReason) -> Result<(), Fault> {
        self.machine.disconnect();
        for (_, asking) in mem::take(&mut self.asking) {
            asking.fail(turn, RequestFailure::Disconnected)?;
        }
        self.unsent.clear();
        turn.to(self.listener).send(&AcpEvent::Disconnected { reason })?;
        match &self.link {
            Link::Running(wires) => hang_up(turn, *wires)?,
            Link::Claude(_) => self.claude_disconnect(turn)?,
            Link::Starting { .. } | Link::ConnectingRemote { .. } | Link::Remote(_) => {}
        }
        turn.close();

        Ok(())
    }

    fn deliver_remote_frames(
        &mut self,
        turn: &mut Turn<'_, Self>,
        frames: Vec<Result<Str, FrameError>>,
    ) -> Result<(), Fault> {
        for item in frames {
            match item {
                Ok(frame) => self.frame(turn, &frame)?,
                Err(error) => {
                    turn.log(Level::Warn, format_args!("remote ACP frame dropped: {error:?}"));
                }
            }
        }
        self.flush(turn)
    }

    fn pump_remote(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pump_remote_channel(turn, RemoteChannel::Primary)?;
        self.pump_remote_channel(turn, RemoteChannel::Sidecar)
    }

    fn pump_remote_channel(&mut self, turn: &mut Turn<'_, Self>, channel: RemoteChannel) -> Result<(), Fault> {
        let Link::Remote(remote) = &mut self.link else {
            return Ok(());
        };
        let (in_flight, queue_empty, client_opt, connecting, peer) = match channel {
            RemoteChannel::Primary => (
                remote.primary.in_flight,
                remote.primary.queue.is_empty(),
                remote.primary.client,
                remote.primary.connecting,
                remote.endpoint.peer(),
            ),
            RemoteChannel::Sidecar => (
                remote.sidecar.in_flight,
                remote.sidecar.queue.is_empty(),
                remote.sidecar.client,
                remote.sidecar.connecting,
                remote.endpoint.peer(),
            ),
        };
        if in_flight || queue_empty {
            return Ok(());
        }
        let Some(client) = client_opt else {
            if !connecting {
                let Some(http) = find_http(turn) else {
                    return self.disconnect(turn, DisconnectReason::HungUp { how: HungUp::Reset });
                };
                match channel {
                    RemoteChannel::Primary => remote.primary.connecting = true,
                    RemoteChannel::Sidecar => remote.sidecar.connecting = true,
                }
                turn.to(http).ask(&HttpConnect { peer }, &ConnectingRemote { channel })?;
            }
            return Ok(());
        };

        let next_frame = match channel {
            RemoteChannel::Primary => remote.primary.queue.pop_front(),
            RemoteChannel::Sidecar => remote.sidecar.queue.pop_front(),
        };
        let Some(frame) = next_frame else {
            return Ok(());
        };
        let path = remote.endpoint.path.clone();
        let query = remote.endpoint.query.clone();
        let auth = remote.endpoint.secret_auth();
        let session_header = remote.session_header.clone();
        match channel {
            RemoteChannel::Primary => remote.primary.in_flight = true,
            RemoteChannel::Sidecar => remote.sidecar.in_flight = true,
        }

        let Ok(body) = turn.put(frame.as_bytes().to_vec()) else {
            turn.log(Level::Error, "the engine had no room for a remote ACP JSON-RPC request");
            return self.disconnect(turn, DisconnectReason::HungUp { how: HungUp::NoRoom });
        };
        let mut headers = vec![
            Header::new(bounded!("content-type"), Str::from_static("application/json")),
            Header::new(
                bounded!("accept"),
                Str::from_static("text/event-stream, application/x-ndjson, application/json"),
            ),
        ];
        if let Some(session_id) = session_header {
            headers.push(Header::new(bounded!("acp-session-id"), session_id));
        }
        let request = Outgoing { method: Method::Post, path, query, headers, body };
        let follow = match auth {
            Some(auth) => Follow::authenticated(request, Switch::Stay, auth),
            None => Follow::new(request, Switch::Stay),
        };
        self.http_streams.open(turn, client.protocol(), follow, channel)?;
        Ok(())
    }
}

fn find_http(turn: &mut Turn<'_, AcpConnection>) -> Option<ProtocolRef<HttpConnecting>> {
    let found = turn.resolve(&ActorPath::from_root(&PathSegment::new(Http::NAME, &())))?;
    turn.cast::<HttpConnecting>(found)
}

fn find_http_in_beginning(turn: &mut Beginning<'_, AcpConnection>) -> Option<ProtocolRef<HttpConnecting>> {
    let found = turn.resolve(&ActorPath::from_root(&PathSegment::new(Http::NAME, &())))?;
    turn.cast::<HttpConnecting>(found)
}

/// Hangs up the byte stream `wires`: a program's stdin finished, its pipes shut, and the program stopped; or a
/// transport shut.
fn hang_up(turn: &mut Turn<'_, AcpConnection>, wires: Wires) -> Result<(), Fault> {
    turn.to(wires.writing).send(&Finish)?;
    turn.to(wires.writing).send(&Shut)?;
    if let Owner::Process { process, stderr, .. } = wires.owner {
        if let Piped::Connected(errors) = stderr {
            turn.to(errors.protocol::<Writing>()).send(&Shut)?;
        }
        turn.to(process).send(&Stop)?;
    }

    Ok(())
}

/// Adds `bytes` to the end of `unsent`, filling its last write before starting the next, none past [`WRITE_BYTES`].
fn queue(unsent: &mut VecDeque<Vec<u8>>, bytes: &[u8]) {
    let mut rest = bytes;
    while !rest.is_empty() {
        let room = unsent.back().map_or(0, |last| WRITE_BYTES.saturating_sub(last.len()));
        if room == 0 {
            unsent.push_back(Vec::with_capacity(WRITE_BYTES.min(rest.len())));
            continue;
        }
        let (now, later) = rest.split_at(room.min(rest.len()));
        if let Some(last) = unsent.back_mut() {
            last.extend_from_slice(now);
        }
        rest = later;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_queued_in_order_and_cut_into_writes_of_at_most_the_write_bytes() {
        // Catches a frame longer than a pipe holds unsent sent as one write, answered `Full` for good, small frames
        // each made a write of their own, and bytes reordered across writes, which would garble the agent's lines.
        let mut unsent = VecDeque::new();
        let long: Vec<u8> = (0..=u8::MAX).cycle().take(WRITE_BYTES * 2 + 10).collect();

        queue(&mut unsent, b"{}\n");
        queue(&mut unsent, &long);
        queue(&mut unsent, b"[]\n");

        let lengths: Vec<usize> = unsent.iter().map(Vec::len).collect();
        let joined: Vec<u8> = unsent.into_iter().flatten().collect();
        let mut expected = b"{}\n".to_vec();
        expected.extend_from_slice(&long);
        expected.extend_from_slice(b"[]\n");
        assert_eq!(lengths, [WRITE_BYTES, WRITE_BYTES, 16]);
        assert_eq!(joined, expected);
    }
}

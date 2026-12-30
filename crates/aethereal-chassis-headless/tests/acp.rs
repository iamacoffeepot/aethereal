//! The ACP capability on the native host (ADR-0070, ADR-0040, ADR-0036): a real agent, started by the root as a real
//! program through the real launcher, and spoken to over its real pipes. Each agent is this test binary itself, run
//! again with the one test, `agent`, picked, and told how to behave by an [`Agent`] among its arguments: it speaks ACP
//! over its stdin and stdout, writes its process id and a line saying it is ready to its stderr, and tells back what
//! it was sent, so a test reads what reached it. The same agent serves a TCP connection the root attaches to.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
#![allow(
    clippy::disallowed_methods,
    reason = "a test's agent reads its stdin and writes its stdout, outside the engine"
)]

use aethereal_acp::protocol::{
    AcpStopReason, AgentCapabilities, AgentProfileName, AuthMethod, AuthMethodKind, AuthenticateParams, Authenticated,
    CancelParams, ClientCapabilities, EnvVar, InitializeParams, InitializeResult, Initialized, McpHeader, McpServer,
    NewSessionParams, PermissionDecision, PermissionOption, PermissionRequest, PromptContent, PromptOutcome,
    PromptParams, Prompted, RequestFailure, RpcId, SessionOpened, SessionUpdate, ToolLoading,
};
use aethereal_acp::{
    Acp, AcpConnection, AcpEvent, AcpEvents, AcpSettings, AcpStartError, AgentProfile, AnswerPermission,
    AttachTransport, Authenticate, Cancel, Close, DisconnectReason, Initialize, NewSession, OpenConnection, Opened,
    ProbeAgent, ProbeResult, Prompt,
};
use aethereal_actor::{ActorRef, Answered, Fault, Turn, actor};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_data::{
    Bound, Budget, Json, JsonTree, JsonValue, Plain, Str, bounded, read_json, text, write_json_string,
};
use aethereal_process::{Processes, ProcessesSettings};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Unbuilt};
use aethereal_tcp::{Connect, Connected, Framing, Tcp, Transport};
#[cfg(target_os = "linux")]
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpListener;
use std::{env, mem, process, thread};

/// How an agent this test starts behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Agent {
    /// It offers no way to log in, and runs each turn to its end, asking one permission along the way.
    Ready,
    /// It offers two ways to log in, one its own and one in a terminal, and opens no session until it is logged in.
    Login,
    /// It holds each turn until the turn is cancelled.
    Holds,
}

/// What a token among an agent's arguments begins with.
const BEHAVES: &str = "aethereal-acp-agent=";

/// The line an agent writes to its stderr once it is ready, after its process id.
const READY: &str = "agent ready";

/// The session every agent opens.
const SESSION: &str = "s1";

impl Agent {
    const ALL: [Self; 3] = [Self::Ready, Self::Login, Self::Holds];

    /// The name its token carries, and its profile is listed under.
    const fn name(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Login => "login",
            Self::Holds => "holds",
        }
    }

    /// The token that picks it among a program's arguments.
    fn token(self) -> String {
        format!("{BEHAVES}{}", self.name())
    }

    /// The behaviour whose token is among `args`, when one is.
    fn among(args: &[String]) -> Option<Self> {
        Self::ALL.into_iter().find(|agent| args.contains(&agent.token()))
    }

    /// The name of its profile.
    fn profile(self) -> AgentProfileName {
        profile_name(self.name())
    }

    /// Its profile: this binary, running the test `agent` alone as it, quietly: the test harness then writes only the
    /// line `running 1 test` to its stdout before the agent's frames, which a connection passes over as a line that
    /// is no message, as it would any agent's stray output.
    fn agent_profile(self) -> AgentProfile {
        let args = vec![
            text!("--exact"),
            text!("agent"),
            text!("--nocapture"),
            text!("--test-threads=1"),
            text!("--quiet"),
            Str::from_owned(self.token()),
        ];

        AgentProfile { program: this_binary(), args, ..AgentProfile::agy(None) }
    }
}

/// The test an agent runs when started: an agent told how to behave serves its stdin and stdout until its stdin
/// ends, and in a run of the suite, where no behaviour is named, it does nothing.
#[test]
fn agent() {
    let args: Vec<String> = env::args().collect();
    let Some(agent) = Agent::among(&args) else {
        return;
    };
    let mut errors = io::stderr();
    let _ = writeln!(errors, "pid={}\n{READY}", process::id());
    let _ = errors.flush();
    serve(io::stdin().lock(), io::stdout(), agent);
    process::exit(0);
}

/// Where an agent's turn stands.
enum Turning {
    /// No turn runs.
    Idle,
    /// A turn, the prompt of id `prompt`, waits on the answer to the permission request of id `permission`.
    Permission { prompt: String, permission: String },
    /// A turn, the prompt of id `prompt`, waits to be cancelled.
    Cancel { prompt: String },
}

/// The member `name` of `value`, when it is an object that has it.
fn field<'t, 'j>(tree: &'t JsonTree<'j>, value: Option<&'t JsonValue<'j>>, name: &str) -> Option<&'t JsonValue<'j>> {
    let Some(JsonValue::Object(members)) = value else {
        return None;
    };

    tree.member(*members, name)
}

/// The text of `value`, when it is a string.
fn string<'t>(value: Option<&'t JsonValue<'_>>) -> Option<&'t str> {
    let Some(JsonValue::String(text)) = value else {
        return None;
    };

    Some(text)
}

/// `text` as a JSON string.
fn quoted(text: &str) -> String {
    let mut out = String::new();
    write_json_string(text, &mut out);

    out
}

/// Writes `frame` as one line, the line breaks its literal is written across made spaces, and flushes it.
fn send(output: &mut impl Write, frame: &str) {
    let line = frame.replace('\n', " ");
    let _ = writeln!(output, "{line}");
    let _ = output.flush();
}

/// The response to the request `id` whose result is `result`.
fn result(id: &str, result: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#)
}

/// The update `update` of the session, as a notification.
fn update(update: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"{SESSION}","update":{update}}}}}"#)
}

/// A chunk of the agent's message saying `said`.
fn said(said: &str) -> String {
    let text = quoted(said);

    update(&format!(r#"{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":{text}}}}}"#))
}

/// What `initialize` answers, as `agent` behaves.
fn initialize_result(agent: Agent) -> String {
    let methods = match agent {
        Agent::Login => {
            r#"[{"id":"oauth","name":"Sign in","description":"Sign in with a browser"},
            {"id":"tty","name":"Terminal","type":"terminal","args":["login"],"env":{"LOGIN_MODE":"tty"}}]"#
        }
        Agent::Ready | Agent::Holds => "[]",
    };

    format!(
        r#"{{"protocolVersion":1,"agentCapabilities":{{"loadSession":false,"promptCapabilities":{{"image":true}},
        "mcpCapabilities":{{"http":true}}}},"authMethods":{methods}}}"#
    )
}

/// Each MCP server of `params`, as the agent says it reached it: its type, name, and URL, and each header.
fn servers(tree: &JsonTree<'_>, params: Option<&JsonValue<'_>>) -> String {
    let Some(JsonValue::Array(servers)) = field(tree, params, "mcpServers") else {
        return String::from("no servers");
    };
    let described: Vec<String> = tree
        .elements(*servers)
        .iter()
        .map(|server| {
            let server = Some(server);
            let headers = match field(tree, server, "headers") {
                Some(JsonValue::Array(headers)) => tree.elements(*headers),
                _ => &[],
            };
            let headers: Vec<String> = headers
                .iter()
                .map(|header| {
                    let name = string(field(tree, Some(header), "name")).unwrap_or_default();
                    let value = string(field(tree, Some(header), "value")).unwrap_or_default();
                    format!("{name}={value}")
                })
                .collect();
            let kind = string(field(tree, server, "type")).unwrap_or("stdio");
            let name = string(field(tree, server, "name")).unwrap_or_default();
            let url = string(field(tree, server, "url")).unwrap_or_default();
            format!("mcp {kind} {name} {url} {}", headers.join(" "))
        })
        .collect();
    if described.is_empty() {
        return String::from("no servers");
    }

    described.join("; ")
}

/// Each block of the prompt of `params`, as the agent says it read it.
fn prompted(tree: &JsonTree<'_>, params: Option<&JsonValue<'_>>) -> String {
    let Some(JsonValue::Array(blocks)) = field(tree, params, "prompt") else {
        return String::from("no prompt");
    };
    let read: Vec<String> = tree
        .elements(*blocks)
        .iter()
        .map(|block| {
            let block = Some(block);
            match string(field(tree, block, "type")) {
                Some("text") => format!("text={}", string(field(tree, block, "text")).unwrap_or_default()),
                Some("image") => format!(
                    "image={}:{}",
                    string(field(tree, block, "mimeType")).unwrap_or_default(),
                    string(field(tree, block, "data")).unwrap_or_default()
                ),
                _ => String::from("unknown"),
            }
        })
        .collect();

    read.join(" ")
}

/// Serves ACP over `input` and `output`, as `agent` behaves, until `input` ends.
fn serve(input: impl BufRead, mut output: impl Write, agent: Agent) {
    let mut turning = Turning::Idle;
    let mut logged_in = false;
    let mut permissions = 0_u32;
    for line in input.lines() {
        let Ok(line) = line else {
            return;
        };
        let Ok(tree) = read_json(&line, &mut Budget::new(1 << 24)) else {
            continue;
        };
        let root = Some(tree.root());
        let method = string(field(&tree, root, "method"));
        let id = field(&tree, root, "id").map(|id| String::from(Json::of_value(&tree, id).as_str()));
        let params = field(&tree, root, "params");
        match (method, id) {
            (Some("initialize"), Some(id)) => send(&mut output, &result(&id, &initialize_result(agent))),
            (Some("authenticate"), Some(id)) => {
                logged_in = true;
                send(&mut output, &result(&id, "{}"));
            }
            (Some("session/new"), Some(id)) if agent == Agent::Login && !logged_in => {
                let refused = r#"{"code":-32000,"message":"Authentication required"}"#;
                send(&mut output, &format!(r#"{{"jsonrpc":"2.0","id":{id},"error":{refused}}}"#));
            }
            (Some("session/new"), Some(id)) => {
                send(&mut output, &result(&id, &format!(r#"{{"sessionId":"{SESSION}"}}"#)));
                send(&mut output, &said(&servers(&tree, params)));
            }
            (Some("session/prompt"), Some(id)) if agent == Agent::Holds => turning = Turning::Cancel { prompt: id },
            (Some("session/prompt"), Some(id)) => {
                let thought = r#"{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"thinking"}}"#;
                send(&mut output, &update(thought));
                send(&mut output, &said(&prompted(&tree, params)));
                let call = r#"{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Write a file","kind":"edit",
                    "status":"pending","rawInput":{"path":"notes.txt"}}"#;
                send(&mut output, &update(call));
                permissions += 1;
                let permission = format!(r#""perm-{permissions}""#);
                send(
                    &mut output,
                    &format!(
                        r#"{{"jsonrpc":"2.0","id":{permission},"method":"session/request_permission","params":{{
                        "sessionId":"{SESSION}","toolCall":{{"toolCallId":"t1","title":"Write a file",
                        "rawInput":{{"path":"notes.txt"}}}},"options":[
                        {{"optionId":"allow","name":"Allow","kind":"allow_once"}},
                        {{"optionId":"deny","name":"Deny","kind":"reject_once"}}]}}}}"#
                    ),
                );
                turning = Turning::Permission { prompt: id, permission };
            }
            (Some("session/cancel"), None) => {
                if let Turning::Cancel { prompt } = mem::replace(&mut turning, Turning::Idle) {
                    send(&mut output, &result(&prompt, r#"{"stopReason":"cancelled"}"#));
                }
            }
            (None, Some(id)) => {
                let Turning::Permission { prompt, permission } = mem::replace(&mut turning, Turning::Idle) else {
                    continue;
                };
                if id != permission {
                    turning = Turning::Permission { prompt, permission };
                    continue;
                }
                let outcome = field(&tree, field(&tree, root, "result"), "outcome");
                let chosen = match string(field(&tree, outcome, "outcome")) {
                    Some("selected") => {
                        format!("selected:{}", string(field(&tree, outcome, "optionId")).unwrap_or_default())
                    }
                    _ => String::from("cancelled"),
                };
                send(&mut output, &said(&format!("permission={chosen}")));
                send(&mut output, &result(&prompt, r#"{"stopReason":"end_turn"}"#));
            }
            _ => {}
        }
    }
}

/// This test binary, as a program to start.
fn this_binary() -> Str {
    let Ok(binary) = env::current_exe() else {
        panic!("the test knows its own binary");
    };

    Str::from_owned(binary.display().to_string())
}

/// The profile name `name`.
fn profile_name(name: &str) -> AgentProfileName {
    let Ok(name) = AgentProfileName::parse(Str::copy_str(name)) else {
        panic!("{name} is a profile's name");
    };

    name
}

/// The name of a profile whose program is not there.
const MISSING: &str = "missing";

/// The settings listing a profile of each behaviour, and one whose program is missing.
fn settings() -> AcpSettings {
    let missing = AgentProfile { program: text!("/nonexistent/aethereal-acp-agent"), ..AgentProfile::agy(None) };

    Agent::ALL
        .into_iter()
        .fold(AcpSettings::default(), |settings, agent| settings.with_profile(agent.profile(), agent.agent_profile()))
        .with_profile(profile_name(MISSING), missing)
}

/// An engine that reads an agent's updates whole.
fn engine() -> EngineSettings {
    EngineSettings { read_limit: 256 * 1024, ..EngineSettings::default() }
}

/// A program holding the process capability and the ACP capability, its profiles [`settings`].
fn acp() -> Result<Harness<Headless>, Unheard> {
    Harness::of(
        Headless::program()
            .with_engine(engine())
            .root_with::<Processes>(ProcessesSettings { kill_after_millis: 60_000 })
            .root_with::<Acp>(settings()),
    )
}

/// What probing the profile `profile` comes to.
fn probe(harness: &mut Harness<Headless>, profile: AgentProfileName) -> Result<ProbeResult, Unheard> {
    let root = harness.root::<Acp>();
    let asked = harness.ask(root, &ProbeAgent { profile, working_dir: None })?;
    let Answered::Yes(probed) = harness.answer(asked)? else {
        panic!("the root answers a probe");
    };

    Ok(probed)
}

/// The capabilities every agent of this test says it has.
const CAPABILITIES: AgentCapabilities =
    AgentCapabilities { load_session: false, prompt_image: true, prompt_audio: false, mcp_http: true, mcp_sse: false };

#[test]
fn a_probe_of_an_agent_with_no_login_is_ready() -> Result<(), Unheard> {
    // Catches a probe that never initializes, one that reads the agent's capabilities wrong, and one that calls an
    // agent with no auth methods unready.
    let mut harness = acp()?;

    let probed = probe(&mut harness, Agent::Ready.profile())?;

    assert_eq!(probed, ProbeResult::Ready { protocol_version: 1, capabilities: CAPABILITIES });

    Ok(())
}

#[test]
fn a_probe_of_an_agent_that_offers_logins_names_each() -> Result<(), Unheard> {
    // Catches a probe that calls an agent offering logins ready, and one that loses a method's terminal arguments or
    // its environment, which a person runs to log in.
    let mut harness = acp()?;

    let probed = probe(&mut harness, Agent::Login.profile())?;

    let methods = vec![
        AuthMethod {
            id: text!("oauth"),
            name: text!("Sign in"),
            description: Some(text!("Sign in with a browser")),
            kind: AuthMethodKind::Agent,
        },
        AuthMethod {
            id: text!("tty"),
            name: text!("Terminal"),
            description: None,
            kind: AuthMethodKind::Terminal {
                args: vec![text!("login")],
                env: vec![EnvVar { name: text!("LOGIN_MODE"), value: text!("tty") }],
            },
        },
    ];
    assert_eq!(probed, ProbeResult::AuthRequired { protocol_version: 1, capabilities: CAPABILITIES, methods });

    Ok(())
}

#[test]
fn a_probe_of_an_agent_that_cannot_start_says_why() -> Result<(), Unheard> {
    // Catches a profile not listed started all the same, or refused as some other failure, and a missing program
    // reported as one that started and failed to initialize.
    let mut harness = acp()?;

    let unknown = probe(&mut harness, profile_name("unlisted"))?;
    let missing = probe(&mut harness, profile_name(MISSING))?;

    assert_eq!(unknown, ProbeResult::Unavailable(AcpStartError::UnknownProfile));
    assert_eq!(missing, ProbeResult::Unavailable(AcpStartError::NotFound));

    Ok(())
}

/// A connection to the agent of the profile `profile`, telling the outside.
fn open(harness: &mut Harness<Headless>, profile: AgentProfileName) -> Result<ActorRef<AcpConnection>, Unheard> {
    let root = harness.root::<Acp>();
    let listener = harness.protocol::<AcpEvents>();
    let asked = harness.ask(root, &OpenConnection { profile, working_dir: None, listener })?;
    let opened = harness.answer(asked)?;
    let Answered::Yes(Opened::Connected(connection)) = opened else {
        panic!("the agent's connection opens: {opened:?}");
    };

    Ok(connection)
}

/// The process id the agent writes to its stderr as it starts, once it has said it is ready: each line read while it
/// runs, before it is sent anything.
fn started(harness: &mut Harness<Headless>) -> Result<libc::pid_t, Unheard> {
    let AcpEvent::StderrLine(first) = harness.heard::<AcpEvent>()? else {
        panic!("the agent's stderr is told first");
    };
    let ready = harness.heard::<AcpEvent>()?;
    assert_eq!(ready, AcpEvent::StderrLine(text!("{READY}")));
    let Some(Ok(pid)) = first.strip_prefix("pid=").map(str::parse) else {
        panic!("the agent wrote its process id: {first}");
    };

    Ok(pid)
}

/// What `connection` answers `initialize`, offering nothing.
fn initialize(harness: &mut Harness<Headless>, connection: ActorRef<AcpConnection>) -> Result<Initialized, Unheard> {
    let asked = harness.ask(connection, &Initialize(InitializeParams::new(ClientCapabilities::default())))?;
    let Answered::Yes(initialized) = harness.answer(asked)? else {
        panic!("the connection answers `initialize`");
    };

    Ok(initialized)
}

/// What `connection` answers `session/new` in `/work` with `servers`.
fn new_session(
    harness: &mut Harness<Headless>,
    connection: ActorRef<AcpConnection>,
    servers: Vec<McpServer>,
) -> Result<SessionOpened, Unheard> {
    let asked = harness.ask(connection, &NewSession(NewSessionParams { cwd: text!("/work"), mcp_servers: servers }))?;
    let Answered::Yes(opened) = harness.answer(asked)? else {
        panic!("the connection answers `session/new`");
    };

    Ok(opened)
}

/// The update the listener is told next.
fn next_update(harness: &mut Harness<Headless>) -> Result<SessionUpdate, Unheard> {
    let event = harness.heard::<AcpEvent>()?;
    let AcpEvent::Update(update) = event else {
        panic!("an update is told: {event:?}");
    };

    Ok(update)
}

/// A chunk of the agent's message in the test's session.
fn message(text: Str) -> SessionUpdate {
    SessionUpdate::AgentMessageChunk { session_id: text!("{SESSION}"), text }
}

/// Prompts a turn of `connection` that asks one permission, answers it with `decision`, and answers with what the
/// agent said of the answer and how the turn ended.
fn turn_answered(
    harness: &mut Harness<Headless>,
    connection: ActorRef<AcpConnection>,
    decision: PermissionDecision,
) -> Result<(SessionUpdate, Answered<Prompted>), Unheard> {
    let content = vec![
        PromptContent::Text(text!("look")),
        PromptContent::Image { data_base64: text!("iVBORw0KGgo="), mime_type: text!("image/png") },
    ];
    let asked = harness.ask(connection, &Prompt(PromptParams { session_id: text!("{SESSION}"), content }))?;
    let thought = next_update(harness)?;
    let echoed = next_update(harness)?;
    let call = next_update(harness)?;
    let event = harness.heard::<AcpEvent>()?;
    let AcpEvent::PermissionRequested(request) = event else {
        panic!("the agent asks a permission: {event:?}");
    };

    assert_eq!(thought, SessionUpdate::AgentThoughtChunk { session_id: text!("{SESSION}"), text: text!("thinking") });
    assert_eq!(echoed, message(text!("text=look image=image/png:iVBORw0KGgo=")), "the prompt reached the agent whole");
    assert!(matches!(call, SessionUpdate::ToolCall { ref tool_call_id, .. } if tool_call_id == "t1"), "{call:?}");
    let expected = PermissionRequest {
        request_id: request.request_id.clone(),
        session_id: text!("{SESSION}"),
        tool_call_id: Some(text!("t1")),
        name: None,
        title: Some(text!("Write a file")),
        raw_input: Json::parse(r#"{"path":"notes.txt"}"#, &mut Budget::new(1024)).ok(),
        options: vec![
            PermissionOption { option_id: text!("allow"), name: text!("Allow"), kind: Some(text!("allow_once")) },
            PermissionOption { option_id: text!("deny"), name: text!("Deny"), kind: Some(text!("reject_once")) },
        ],
    };
    assert_eq!(request, expected);
    assert!(matches!(request.request_id, RpcId::Text(_)), "the agent's string id is kept: {:?}", request.request_id);

    harness.tell(connection, &AnswerPermission { request_id: request.request_id, decision })?;
    let said = next_update(harness)?;

    Ok((said, harness.answer(asked)?))
}

#[test]
fn a_session_is_refused_until_its_agent_is_logged_in_and_then_runs_turns_with_permissions() -> Result<(), Unheard> {
    // Catches the whole of a connection's life failing anywhere: `-32000` not told apart, `authenticate` not
    // reaching the agent, an MCP server's bearer header lost on the way, a prompt's image dropped, updates told out
    // of order or not at all, a permission answered under another id or in another shape, and a turn's outcome lost.
    let mut harness = acp()?;
    let connection = open(&mut harness, Agent::Login.profile())?;
    started(&mut harness)?;

    let initialized = initialize(&mut harness, connection)?;
    let refused = new_session(&mut harness, connection, Vec::new())?;
    let asked = harness.ask(connection, &Authenticate(AuthenticateParams { method_id: text!("oauth") }))?;
    let authenticated = harness.answer(asked)?;
    let engine_server = McpServer::Http {
        name: text!("engine"),
        url: text!("http://127.0.0.1:9/mcp"),
        headers: vec![McpHeader { name: text!("Authorization"), value: text!("Bearer secret") }],
        loading: ToolLoading::AgentChoice,
    };
    let opened = new_session(&mut harness, connection, vec![engine_server])?;
    let reached = next_update(&mut harness)?;
    let allowed = turn_answered(&mut harness, connection, PermissionDecision::Selected { option_id: text!("allow") })?;
    let cancelled = turn_answered(&mut harness, connection, PermissionDecision::Cancelled)?;

    assert!(matches!(initialized, Initialized::Ready(_)), "{initialized:?}");
    let SessionOpened::Failed(RequestFailure::Rpc(error)) = refused else {
        panic!("the session is refused until the agent is logged in: {refused:?}");
    };
    assert!(error.is_auth_required(), "{error:?}");
    assert_eq!(authenticated, Answered::Yes(Authenticated::Done));
    let SessionOpened::Ready(created) = opened else {
        panic!("the session opens once the agent is logged in: {opened:?}");
    };
    assert_eq!(created.session_id, SESSION);
    assert_eq!(reached, message(text!("mcp http engine http://127.0.0.1:9/mcp Authorization=Bearer secret")));
    let end_turn = Answered::Yes(Prompted::Done(PromptOutcome { stop_reason: AcpStopReason::EndTurn, usage: None }));
    assert_eq!(allowed, (message(text!("permission=selected:allow")), end_turn.clone()));
    assert_eq!(cancelled, (message(text!("permission=cancelled")), end_turn));

    Ok(())
}

#[test]
fn a_turn_cancelled_as_it_runs_stops_cancelled() -> Result<(), Unheard> {
    // Catches a cancel never written to the agent, or written as a request it would answer, so the turn's prompt is
    // never answered.
    let mut harness = acp()?;
    let connection = open(&mut harness, Agent::Holds.profile())?;
    started(&mut harness)?;
    initialize(&mut harness, connection)?;
    new_session(&mut harness, connection, Vec::new())?;
    next_update(&mut harness)?;

    let params = PromptParams { session_id: text!("{SESSION}"), content: vec![PromptContent::Text(text!("go"))] };
    let asked = harness.ask(connection, &Prompt(params))?;
    harness.tell(connection, &Cancel(CancelParams { session_id: text!("{SESSION}") }))?;
    let prompted = harness.answer(asked)?;

    assert_eq!(
        prompted,
        Answered::Yes(Prompted::Done(PromptOutcome { stop_reason: AcpStopReason::Cancelled, usage: None }))
    );

    Ok(())
}

/// Whether the process `pid` has ended: gone, or a zombie its new parent has not reaped yet, as an orphan's parent in a
/// container may never.
fn is_gone(pid: libc::pid_t) -> bool {
    #[cfg(target_os = "linux")]
    {
        let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return true;
        };
        // The state follows the command's name, which is in parentheses and may hold spaces.
        let state = stat.rsplit_once(") ").and_then(|(_, rest)| rest.chars().next());
        state == Some('Z')
    }
    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: `kill` with signal 0 checks the process exists, and touches no memory.
        unsafe { libc::kill(pid, 0) != 0 }
    }
}

#[test]
fn stderr_is_told_while_the_agent_runs_and_close_ends_its_program() -> Result<(), Unheard> {
    // Catches an agent's stderr read only once it exits, so a running agent's log is never seen; and a close that
    // ends the connection but leaves its program running.
    let mut harness = acp()?;
    let connection = open(&mut harness, Agent::Ready.profile())?;

    let pid = started(&mut harness)?;
    let running = !is_gone(pid);
    harness.tell(connection, &Close)?;
    let closed = harness.heard::<AcpEvent>()?;
    waiting::until(BUDGET, || {
        harness.step();
        is_gone(pid)
    });

    assert!(running, "the agent's stderr was told while it ran");
    assert_eq!(closed, AcpEvent::Disconnected { reason: DisconnectReason::Closed });
    assert!(is_gone(pid), "the agent's program ended with its connection");
    assert!(harness.state(connection).is_err(), "the connection ended");

    Ok(())
}

/// What the test's listener is made from: nothing.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.acp.listener_config")]
struct ListenerConfig;

/// End: told to the test's listener.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.acp.leave")]
struct Leave;

/// A listener of a connection that keeps each line of its agent's stderr, and ends when told.
#[derive(Bound)]
#[kind(name = "aether.test.acp.listener")]
struct Listener {
    lines: Vec<Str>,
}

#[actor]
impl Listener {
    fn begin(_: ListenerConfig) -> Result<Self, Fault> {
        Ok(Self { lines: Vec::new() })
    }

    #[tell]
    fn event(&mut self, event: AcpEvent) -> Result<(), Fault> {
        if let AcpEvent::StderrLine(line) = event {
            self.lines.push(line);
        }

        Ok(())
    }

    #[tell]
    fn leave(&mut self, _: Leave, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }
}

impl Bootstrap<Headless> for Listener {
    const SECTION: &'static str = "listener";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Headless, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), ListenerConfig)?;

        Ok(())
    }
}

#[test]
fn a_listener_that_ends_ends_its_connection_and_its_agents_program() -> Result<(), Unheard> {
    // Catches a connection that does not watch its listener, or watches it and does nothing when it ends, so an agent
    // outlives the actor that wanted it.
    let mut harness = Harness::of(
        Headless::program()
            .with_engine(engine())
            .root_with::<Processes>(ProcessesSettings { kill_after_millis: 60_000 })
            .root_with::<Acp>(settings())
            .root::<Listener>(),
    )?;
    let listener = harness.root::<Listener>();
    let root = harness.root::<Acp>();
    let open = OpenConnection { profile: Agent::Ready.profile(), working_dir: None, listener: listener.protocol() };
    let asked = harness.ask(root, &open)?;
    let Answered::Yes(Opened::Connected(connection)) = harness.answer(asked)? else {
        panic!("the agent's connection opens");
    };
    let lines = harness.wait_until(|harness| {
        let lines = &harness.state(listener)?.lines;

        Ok((lines.len() >= 2).then(|| lines.clone()))
    })?;
    let Some(Ok(pid)) = lines.first().and_then(|line| line.strip_prefix("pid=")).map(str::parse::<libc::pid_t>) else {
        panic!("the agent wrote its process id: {lines:?}");
    };

    harness.tell(listener, &Leave)?;
    waiting::until(BUDGET, || {
        harness.step();
        is_gone(pid) && harness.state(connection).is_err()
    });

    assert!(is_gone(pid), "the agent's program ended with its listener");
    assert!(harness.state(connection).is_err(), "the connection ended with its listener");

    Ok(())
}

#[test]
fn a_connection_attached_to_a_tcp_transport_speaks_acp_with_no_program_started() -> Result<(), Unheard> {
    // Catches an attached connection that waits for a program it never starts, reads or writes anything but the
    // transport it was handed, or is not told when the transport's peer hangs up.
    let Ok(listening) = TcpListener::bind(("127.0.0.1", 0)) else {
        panic!("the test binds a loopback port");
    };
    let Ok(address) = listening.local_addr() else {
        panic!("a bound listener has an address");
    };
    let peer = thread::spawn(move || {
        let Ok((socket, _)) = listening.accept() else {
            return;
        };
        let Ok(writer) = socket.try_clone() else {
            return;
        };
        serve(BufReader::new(socket), writer, Agent::Ready);
    });
    let mut harness = Harness::of(
        Headless::program()
            .with_engine(engine())
            .root::<Tcp>()
            .root_with::<Processes>(ProcessesSettings { kill_after_millis: 60_000 })
            .root_with::<Acp>(settings()),
    )?;
    let tcp = harness.root::<Tcp>();
    let connect = Connect {
        host: bounded!("127.0.0.1"),
        port: address.port(),
        framing: Framing::Chunks { most_bytes: 64 * 1024 },
    };
    let asked = harness.ask(tcp, &connect)?;
    let Answered::Yes(Connected::Open { connection: dialed, .. }) = harness.answer(asked)? else {
        panic!("the loopback peer is reached");
    };
    let listener = harness.protocol::<AcpEvents>();
    let root = harness.root::<Acp>();
    let asked = harness.ask(root, &AttachTransport { transport: Transport::of_dialed(dialed), listener })?;
    let Answered::Yes(Opened::Connected(connection)) = harness.answer(asked)? else {
        panic!("the transport is attached");
    };

    let initialized = initialize(&mut harness, connection)?;
    let opened = new_session(&mut harness, connection, Vec::new())?;
    let reached = next_update(&mut harness)?;
    harness.tell(connection, &Close)?;
    let closed = harness.heard::<AcpEvent>()?;
    let served = peer.join();

    assert_eq!(
        initialized,
        Initialized::Ready(InitializeResult {
            protocol_version: 1,
            agent_capabilities: CAPABILITIES,
            auth_methods: Vec::new(),
        })
    );
    assert!(matches!(opened, SessionOpened::Ready(ref created) if created.session_id == SESSION), "{opened:?}");
    assert_eq!(reached, message(text!("no servers")));
    assert_eq!(closed, AcpEvent::Disconnected { reason: DisconnectReason::Closed });
    assert!(served.is_ok(), "the peer served until the connection was shut");

    Ok(())
}

#[test]
fn a_headless_program_listing_acp_names_each_flag_once() {
    // Catches a setting of the process or the ACP capability whose flag another listed section already names, as the
    // process capability's `--stop-within-millis` once was by the headless host's own: every program listing it would
    // then stop before it started.
    let flags = Headless::program().root::<Processes>().root::<Acp>().flag_table();

    assert!(flags.is_ok(), "the program's flags are read: {flags:?}");
}

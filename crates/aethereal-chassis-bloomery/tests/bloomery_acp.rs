//! The peer session driver on the native host (ADR-0069, ADR-0070): a real program holding the journal, the driver, the
//! reactors with the session's real view and reactor and an outer workflow compiled from real `.wasm` bundles, TCP,
//! processes, the ACP capability, the MCP root and the stack the sessions' tools are served on, and the peer driver. Each
//! agent is this test binary itself, run again with the one test, `agent`, picked, and told how to behave by an
//! [`Agent`] among its arguments: it speaks ACP over its stdin and stdout, writes its process id and a line saying it is
//! ready to its stderr, and calls the session's tools with real HTTP requests of MCP's revision `2026-07-28` to the
//! server it was told of, as a real agent's MCP client does.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
#![allow(
    clippy::disallowed_methods,
    reason = "a test's agent reads its stdin, writes its stdout, and calls its MCP server, outside the engine; \
              the test lays out its directory and reads the bundles it runs"
)]

use aethereal_acp::protocol::{AcpUsage, AgentProfileName as AcpProfileName, EnvVar, SessionUpdate};
use aethereal_acp::{Acp, AcpSettings, AgentProfile};
use aethereal_actor::Answered;
use aethereal_bloomery_acp::{
    AcpSessions, AcpSessionsSettings, AcpStack, AcpStreamEvent, AcpStreamEvents, AcpTurnTelemetry, Refusal,
    ReportedModels, StreamEvent, SubscribeStream, defaults,
};
use aethereal_bloomery_journal::harness::{artifact, commit, events, log};
use aethereal_bloomery_journal::{
    BYTES_PER_WRITTEN, Batch, Blob, Cause, Entry, Head, HeadMoved, JournalSettings, Journaled, Ref, Seq, Symbol,
};
use aethereal_bloomery_llm::{
    AgentProfileName, BuilderError, MediaRef, MediaType, SessionAnswer, SessionBuilder, SessionCancelled,
    SessionFaulted, SessionId, SessionQuery, SessionState, SessionStatus, SessionView, SlotName, ToolCallSettled,
    ToolName, TurnCompleted, UserPrompted, field,
};
use aethereal_bloomery_program::{DriverSettings, Fault, Memoized, Program, ProgramRef, Requested};
use aethereal_bloomery_reactor::{
    QueryView, Reactor, ReactorRef, ReactorSet, ReactorSettings, Reactors, View, ViewQueried, ViewRef,
};
use aethereal_bloomery_tree::programs::{EditFile, EditFileInput, EditFileOutput, ReadFile, ReadFileInput};
use aethereal_bloomery_tree::{Name, Node, Tree};
use aethereal_chassis_bloomery::host::{NativeAcpSessions, NativeDriver, NativeJournal, NativeReactors};
use aethereal_chassis_bloomery::runtime::{CLAUDE_ACP_PROFILE, bloomery_claude_profile};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_chassis_headless::waiting::is_gone;
use aethereal_data::{
    Bare, Budget, Decode, Encode, JsonView, Kind, KindId, Reader, Str, Writer, base64, read_json, text,
    write_json_string,
};
use aethereal_guest_session_program::{DONE, EDIT_ARGUMENTS, FILE, READ_ARGUMENTS, REWRITTEN, Scripted};
use aethereal_guest_session_reactor::{SLOT, WORKSPACE, Workflow};
use aethereal_mcp::Mcp;
use aethereal_process::{Processes, ProcessesSettings};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Host};
use aethereal_tcp::Tcp;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{self, BufRead, Read as _, Write};
use std::net::TcpStream;
use std::{env, fs, process, thread};

/// How an agent this test starts behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Agent {
    /// Reads the file and writes it, a call at a time, as the scripted provider does, then says it is done.
    Parity,
    /// Reads the file twice and writes two other files, all four calls at once, then says how each ended.
    Parallel,
    /// Calls a tool the session does not offer, a tool with arguments that are no input of it, and a tool whose program
    /// faults, then says how each ended.
    Errors,
    /// Says back each block of its prompt.
    Images,
    /// Calls its server with no bearer, a wrong one, and its own from another site and from this machine, then says
    /// the status of each answer and the tools the last listed.
    Guarded,
    /// Writes a line to its stderr and says it holds, then holds its turn until the turn is cancelled.
    Holds,
    /// Offers a way to log in, and opens no session until it is logged in.
    Login,
    /// Offers a way to log in and opens a session, but its login has expired by its first prompt, which it refuses.
    Expires,
    /// Says its message in the chunks [`STREAMED`], then holds its turn until the turn is cancelled.
    Streams,
    /// Begins a call of its own shell tool, [`BUILT_IN`], and asks permission to run it; once answered, reports the call
    /// failed and ends its turn having said nothing.
    BuiltIn,
    /// Reports its PID and MCP `tools/list`; on a prompt containing `"refresh"`, also checks permissions for newly
    /// added `edit_file` vs retired `read_file` and calls `edit_file`.
    ToolsRefresh,
}

/// What a token among an agent's arguments begins with.
const BEHAVES: &str = "aethereal-bloomery-acp-agent=";

/// The line an agent writes to its stderr once it is ready, after its process id.
const READY: &str = "agent ready";

/// The line a holding agent writes to its stderr as it takes its prompt.
const HOLDING: &str = "holding";

/// The session every agent opens.
const AGENT_SESSION: &str = "external-1";

/// The chunks a streaming agent says its message in, in order.
const STREAMED: [&str; 3] = ["Reading ", "the workspace ", "now."];

/// The agent's own tool a built-in agent asks to run, by its programmatic name.
const BUILT_IN: &str = "run_command";

/// The id of the built-in agent's call of [`BUILT_IN`].
const BUILT_IN_CALL: &str = "call-1";

/// The id of the built-in agent's permission request, as JSON.
const PERMISSION_ID: &str = r#""permission-1""#;

impl Agent {
    const ALL: [Self; 11] = [
        Self::Parity,
        Self::Parallel,
        Self::Errors,
        Self::Images,
        Self::Guarded,
        Self::Holds,
        Self::Login,
        Self::Expires,
        Self::Streams,
        Self::BuiltIn,
        Self::ToolsRefresh,
    ];

    /// The name its token carries, and its profile is listed under.
    const fn name(self) -> &'static str {
        match self {
            Self::Parity => "parity",
            Self::Parallel => "parallel",
            Self::Errors => "errors",
            Self::Images => "images",
            Self::Guarded => "guarded",
            Self::Holds => "holds",
            Self::Login => "login",
            Self::Expires => "expires",
            Self::Streams => "streams",
            Self::BuiltIn => "built-in",
            Self::ToolsRefresh => "tools-refresh",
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

    /// The name of its profile, as the session names it.
    fn session_profile(self) -> AgentProfileName {
        let Ok(name) = AgentProfileName::parse(self.name()) else {
            panic!("{} is a profile's name", self.name());
        };
        name
    }

    /// The name of its profile, as the ACP capability lists it.
    fn profile(self) -> AcpProfileName {
        let Ok(name) = AcpProfileName::parse(Str::from_static(self.name())) else {
            panic!("{} is a profile's name", self.name());
        };
        name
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
    serve(io::stdin().lock(), &mut io::stdout(), agent);
    process::exit(0);
}

/// `text` as a JSON string.
fn quoted(text: &str) -> String {
    let mut out = String::new();
    write_json_string(text, &mut out);

    out
}

/// Writes `frame` as one line, and flushes it.
fn send(output: &mut impl Write, frame: &str) {
    let _ = writeln!(output, "{frame}");
    let _ = output.flush();
}

/// The response to the request `id` whose result is `result`.
fn result(id: &str, result: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#)
}

/// The response to the request `id` of an agent that is logged out.
fn logged_out(id: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":-32000,"message":"Authentication required"}}}}"#)
}

/// A chunk of the agent's message saying `said`, as a notification.
fn said(said: &str) -> String {
    let text = quoted(said);

    format!(
        r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"{AGENT_SESSION}","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":{text}}}}}}}}}"#
    )
}

/// An update of the agent's call `call` of `tool`, of the kind `kind` (`tool_call` or `tool_call_update`), standing at
/// `status`, as a notification.
fn call_update(kind: &str, call: &str, tool: &str, status: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"{AGENT_SESSION}","update":{{"sessionUpdate":"{kind}","toolCallId":"{call}","name":"{tool}","title":"Run ls","kind":"execute","status":"{status}"}}}}}}"#
    )
}

/// The built-in agent's request for permission to run its call of [`BUILT_IN`]: by its id and title alone, so its
/// programmatic name is the one its call began with.
fn permission_request() -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{PERMISSION_ID},"method":"session/request_permission","params":{{"sessionId":"{AGENT_SESSION}","toolCall":{{"toolCallId":"{BUILT_IN_CALL}","title":"Run ls"}},"options":[{{"optionId":"yes","name":"Allow","kind":"allow_once"}},{{"optionId":"no","name":"Reject","kind":"reject_once"}}]}}}}"#
    )
}

/// What `initialize` answers, as `agent` behaves.
fn initialize_result(agent: Agent) -> String {
    let methods = match agent {
        Agent::Login | Agent::Expires => r#"[{"id":"oauth","name":"Sign in","description":"Sign in with a browser"}]"#,
        _ => "[]",
    };

    format!(
        r#"{{"protocolVersion":1,"agentCapabilities":{{"loadSession":false,"promptCapabilities":{{"image":true}},"mcpCapabilities":{{"http":true}}}},"authMethods":{methods}}}"#
    )
}

/// The MCP server an agent was told of as its session opened: where it is, and the bearer it is called with.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Server {
    port: u16,
    authorization: String,
}

/// The server `params` of `session/new` name: the one server, `bloomery`, over HTTP.
fn server(params: JsonView<'_, '_>) -> Server {
    let server = params.field("mcpServers").and_then(|servers| servers.elements()?.next());
    let Some(server) = server else {
        panic!("the session is opened with its tools' server");
    };
    assert_eq!(server.field("type").and_then(|kind| kind.text()), Some("http"));
    assert_eq!(server.field("name").and_then(|name| name.text()), Some("bloomery"));
    let url = server.field("url").and_then(|url| url.text()).unwrap_or_default();
    let port = url.strip_prefix("http://127.0.0.1:").and_then(|rest| rest.strip_suffix("/mcp"));
    let Some(Ok(port)) = port.map(str::parse) else {
        panic!("the server is on the loopback: {url}");
    };
    let header = server.field("headers").and_then(|headers| headers.elements()?.next());
    let name = header.and_then(|header| header.field("name")?.text());
    let value = header.and_then(|header| header.field("value")?.text());
    let (Some("Authorization"), Some(authorization)) = (name, value) else {
        panic!("the server is called with a bearer");
    };
    let eager = params.field("_meta").and_then(|meta| meta.field("antigravity")?.field("eagerMcpServers"));
    let eager = eager.and_then(|names| names.elements()?.next()?.text());
    assert_eq!(eager, Some("bloomery"), "the session's tools are loaded as it opens");

    Server { port, authorization: String::from(authorization) }
}

/// What the server answered a request: its status, and its body.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Answer {
    status: u16,
    body: String,
}

/// Posts `body` to the server at `port`, with each of `headers`, on a connection of its own, and reads its answer.
fn post(port: u16, headers: &[(&str, &str)], body: &str) -> Answer {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        panic!("the server takes a connection");
    };
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nAccept: application/json, \
         text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in headers {
        let _ = write!(request, "{name}: {value}\r\n");
    }
    request.push_str("\r\n");
    request.push_str(body);
    let _ = stream.write_all(request.as_bytes());
    let mut read = Vec::new();
    let _ = stream.read_to_end(&mut read);
    let read = String::from_utf8_lossy(&read).into_owned();
    let Some((head, body)) = read.split_once("\r\n\r\n") else {
        panic!("the server answers with a head: {read:?}");
    };
    let Some(Ok(status)) = head.split(' ').nth(1).map(str::parse) else {
        panic!("the server answers with a status: {head:?}");
    };
    let chunked = head.to_ascii_lowercase().contains("transfer-encoding: chunked");
    let body = if chunked {
        unchunked(body)
    } else {
        String::from(body)
    };

    Answer { status, body }
}

/// The body of `chunked`, its chunks joined.
fn unchunked(mut chunked: &str) -> String {
    let mut body = String::new();
    while let Some((size, rest)) = chunked.split_once("\r\n") {
        let Ok(size) = usize::from_str_radix(size.trim(), 16) else {
            break;
        };
        if size == 0 || rest.len() < size {
            break;
        }
        body.push_str(&rest[..size]);
        chunked = rest[size..].trim_start_matches("\r\n");
    }

    body
}

/// The revision of MCP every request speaks, the only one the server takes (ADR-0037).
const MCP_VERSION: &str = "2026-07-28";

/// One request of an MCP client: its JSON-RPC id, its method, the tool it calls, if any, and its params' members
/// beside `_meta`, written as JSON members each followed by a comma.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rpc<'a> {
    id: u32,
    method: &'a str,
    tool: Option<&'a str>,
    fields: &'a str,
}

impl Rpc<'_> {
    /// Its body: the params' members, then `_meta` with what every request of the revision carries.
    fn body(&self) -> String {
        let Self { id, method, fields, .. } = *self;
        let meta = format!(
            r#"{{"io.modelcontextprotocol/protocolVersion":"{MCP_VERSION}","io.modelcontextprotocol/clientCapabilities":{{}}}}"#
        );

        format!(r#"{{"jsonrpc":"2.0","id":{id},"method":"{method}","params":{{{fields}"_meta":{meta}}}}}"#)
    }

    /// Posts it to the server at `port` with `headers` beside the revision's own, which name its method, and its
    /// tool when it calls one.
    fn post(&self, port: u16, headers: &[(&str, &str)]) -> Answer {
        let mut sent = vec![("MCP-Protocol-Version", MCP_VERSION), ("Mcp-Method", self.method)];
        sent.extend(self.tool.map(|tool| ("Mcp-Name", tool)));
        sent.extend_from_slice(headers);

        post(port, &sent, &self.body())
    }
}

/// The request `id` that lists the tools.
const fn list(id: u32) -> Rpc<'static> {
    Rpc { id, method: "tools/list", tool: None, fields: "" }
}

impl Server {
    /// Posts `rpc` with the bearer, from no other site.
    fn post(&self, rpc: &Rpc<'_>) -> Answer {
        rpc.post(self.port, &[("Authorization", &self.authorization)])
    }

    /// The names of the tools the server lists, in order.
    fn list(&self) -> Vec<String> {
        let listed = self.post(&list(1));
        assert_eq!(listed.status, 200, "{listed:?}");
        let Ok(tree) = read_json(&listed.body, &mut Budget::new(1 << 20)) else {
            panic!("the tools are listed as JSON: {listed:?}");
        };
        let tools = JsonView::root(&tree).field("result").and_then(|result| result.field("tools"));
        let names = tools.and_then(|tools| {
            tools
                .elements()
                .map(|tools| tools.filter_map(|tool| tool.field("name")?.text().map(String::from)).collect::<Vec<_>>())
        });

        names.unwrap_or_default()
    }

    /// Calls the tool `name` on `arguments` as the request `id`, and answers with whether it failed and its text.
    fn call(&self, id: u32, name: &str, arguments: &str) -> (bool, String) {
        let fields = format!(r#""name":"{name}","arguments":{arguments},"#);
        let called = self.post(&Rpc { id, method: "tools/call", tool: Some(name), fields: &fields });
        assert_eq!(called.status, 200, "{called:?}");
        let Ok(tree) = read_json(&called.body, &mut Budget::new(1 << 20)) else {
            panic!("the call is answered as JSON: {called:?}");
        };
        let result = JsonView::root(&tree).field("result");
        let is_error = result.and_then(|result| result.field("isError")?.boolean()).unwrap_or(true);
        let content = result.and_then(|result| result.field("content")?.elements()?.next());
        let text = content.and_then(|content| content.field("text")?.text()).unwrap_or_default();

        (is_error, String::from(text))
    }

    /// The JSON-RPC error code a call of the tool `name`, with no arguments, is refused with: none when it is not.
    fn refusal(&self, id: u32, name: &str) -> Option<i64> {
        let fields = format!(r#""name":"{name}","#);
        let refused = self.post(&Rpc { id, method: "tools/call", tool: Some(name), fields: &fields });
        assert_eq!(refused.status, 200, "{refused:?}");
        let Ok(tree) = read_json(&refused.body, &mut Budget::new(1 << 20)) else {
            panic!("the call is answered as JSON: {refused:?}");
        };

        JsonView::root(&tree).field("error")?.field("code")?.i64()
    }
}

/// Each block of the prompt of `params`, as the agent says it read it.
fn prompted(params: JsonView<'_, '_>) -> String {
    let Some(blocks) = params.field("prompt").and_then(|prompt| prompt.elements()) else {
        return String::from("no prompt");
    };
    let read: Vec<String> = blocks
        .map(|block| match block.field("type").and_then(|kind| kind.text()) {
            Some("text") => format!("text={}", block.field("text").and_then(|text| text.text()).unwrap_or_default()),
            Some("image") => format!(
                "image={}:{}",
                block.field("mimeType").and_then(|mime| mime.text()).unwrap_or_default(),
                block.field("data").and_then(|data| data.text()).unwrap_or_default()
            ),
            _ => String::from("unknown"),
        })
        .collect();

    read.join(" ")
}

/// What `agent` does with its prompt, through `server`: what it says, or nothing when it holds its turn.
fn turn(agent: Agent, server: &Server, params: JsonView<'_, '_>) -> Option<String> {
    match agent {
        Agent::Parity => {
            let tools = server.list();
            assert!(tools.iter().any(|tool| tool == "read_file") && tools.iter().any(|tool| tool == "edit_file"));
            let (read_failed, _) = server.call(3, "read_file", READ_ARGUMENTS);
            let (edit_failed, _) = server.call(4, "edit_file", EDIT_ARGUMENTS);
            assert!(!read_failed && !edit_failed, "the scripted calls succeed");
            Some(String::from(DONE))
        }
        Agent::Parallel => {
            let calls = [
                ("read_file", READ_ARGUMENTS),
                ("edit_file", r#"{"edit":{"Write":{"content":"first"}},"path":"a.txt"}"#),
                ("read_file", READ_ARGUMENTS),
                ("edit_file", r#"{"edit":{"Write":{"content":"second"}},"path":"b.txt"}"#),
            ];
            let failed: Vec<bool> = thread::scope(|scope| {
                // Every call is started before any is waited on, so the four are made at once.
                #[allow(clippy::needless_collect, reason = "every call is started before any is joined")]
                let calls: Vec<_> = (3..)
                    .zip(calls)
                    .map(|(id, (name, arguments))| scope.spawn(move || server.call(id, name, arguments).0))
                    .collect();
                calls.into_iter().map(|call| call.join().unwrap_or(true)).collect()
            });
            Some(format!("failed={failed:?}"))
        }
        Agent::Errors => {
            let unknown = server.refusal(3, "nope");
            let (unfit, _) = server.call(4, "edit_file", r#"{"path":5}"#);
            let (faulted, _) = server.call(5, "read_file", r#"{"path":"missing.txt"}"#);
            Some(format!("refused={unknown:?} failed={:?}", [unfit, faulted]))
        }
        Agent::Images => Some(prompted(params)),
        Agent::Guarded => {
            let port = server.port;
            let bare = list(1).post(port, &[]);
            let wrong = list(1).post(port, &[("Authorization", "Bearer 00000000000000000000000000000000")]);
            let elsewhere =
                list(1).post(port, &[("Authorization", &server.authorization), ("Origin", "http://evil.example")]);
            let local = format!("http://localhost:{port}");
            let here = list(1).post(port, &[("Authorization", &server.authorization), ("Origin", &local)]);
            let mut tools = server.list();
            tools.sort();
            let statuses = [bare.status, wrong.status, elsewhere.status, here.status];
            Some(format!("statuses={statuses:?} tools={tools:?}"))
        }
        Agent::Holds => {
            let mut errors = io::stderr();
            let _ = writeln!(errors, "{HOLDING}");
            let _ = errors.flush();
            None
        }
        Agent::Login => Some(String::from("logged out")),
        Agent::Expires | Agent::Streams | Agent::BuiltIn | Agent::ToolsRefresh => {
            panic!("{agent:?} is served as its turn runs, by `serve`")
        }
    }
}

/// Serves ACP over `input` and `output`, as `agent` behaves, until `input` ends.
fn serve(input: impl BufRead, output: &mut impl Write, agent: Agent) {
    let mut told = None;
    let mut holding = None;
    let mut asking = None;
    for line in input.lines() {
        let Ok(line) = line else {
            return;
        };
        let Ok(tree) = read_json(&line, &mut Budget::new(1 << 24)) else {
            continue;
        };
        let root = JsonView::root(&tree);
        let method = root.field("method").and_then(|method| method.text());
        let id = root.field("id").map(|id| String::from(id.json().as_str()));
        let params = root.field("params");
        match (method, id, params) {
            (Some("initialize"), Some(id), _) => send(output, &result(&id, &initialize_result(agent))),
            (Some("session/new"), Some(id), _) if agent == Agent::Login => send(output, &logged_out(&id)),
            (Some("session/prompt"), Some(id), _) if agent == Agent::Expires => send(output, &logged_out(&id)),
            (Some("session/new"), Some(id), Some(params)) => {
                told = Some(server(params));
                let created = format!(
                    r#"{{"sessionId":"{AGENT_SESSION}","models":{{"currentModelId":"test-model"}},"modes":{{"currentModeId":"default"}}}}"#
                );
                send(output, &result(&id, &created));
            }
            (Some("session/prompt"), Some(id), _) if agent == Agent::Streams => {
                for chunk in STREAMED {
                    send(output, &said(chunk));
                }
                holding = Some(id);
            }
            (Some("session/prompt"), Some(id), Some(params)) if agent == Agent::ToolsRefresh => {
                let Some(server) = &told else {
                    panic!("a prompt comes once the session is open");
                };
                let text = prompted(params);
                let mut tools = server.list();
                tools.sort();
                let pid = std::process::id();
                if text.contains("refresh") {
                    let req_new = format!(
                        r#"{{"jsonrpc":"2.0","id":"perm-new","method":"session/request_permission","params":{{"sessionId":"{AGENT_SESSION}","toolCall":{{"toolCallId":"call-new","name":"mcp__bloomery__edit_file","title":"Edit"}},"options":[{{"optionId":"yes","name":"Allow","kind":"allow_once"}},{{"optionId":"no","name":"Reject","kind":"reject_once"}}]}}}}"#
                    );
                    let req_old = format!(
                        r#"{{"jsonrpc":"2.0","id":"perm-old","method":"session/request_permission","params":{{"sessionId":"{AGENT_SESSION}","toolCall":{{"toolCallId":"call-old","name":"mcp__bloomery__read_file","title":"Read"}},"options":[{{"optionId":"yes","name":"Allow","kind":"allow_once"}},{{"optionId":"no","name":"Reject","kind":"reject_once"}}]}}}}"#
                    );
                    send(output, &req_new);
                    send(output, &req_old);
                    asking = Some(id);
                } else {
                    send(output, &said(&format!("pid={pid} tools={tools:?}")));
                    send(output, &result(&id, r#"{"stopReason":"end_turn"}"#));
                }
            }
            (None, Some(id), _) if agent == Agent::ToolsRefresh && (id == r#""perm-new""# || id == r#""perm-old""#) => {
                let decision = root
                    .field("result")
                    .and_then(|r| r.field("outcome"))
                    .and_then(|o| o.field("optionId"))
                    .and_then(|v| v.text())
                    .unwrap_or("none")
                    .to_string();
                if id == r#""perm-new""# {
                    holding = Some(decision);
                } else {
                    let allow_new = holding.take().unwrap_or_else(|| String::from("missing"));
                    let deny_old = decision;
                    let Some(prompt_id) = asking.take() else {
                        panic!("prompt id held while checking permissions");
                    };
                    let Some(server) = &told else {
                        panic!("server present");
                    };
                    let mut tools = server.list();
                    tools.sort();
                    let (edit_failed, _) = server.call(10, "edit_file", EDIT_ARGUMENTS);
                    let pid = std::process::id();
                    send(
                        output,
                        &said(&format!(
                            "pid={pid} tools={tools:?} allow_new={allow_new} deny_old={deny_old} edit_ok={}",
                            !edit_failed
                        )),
                    );
                    send(output, &result(&prompt_id, r#"{"stopReason":"end_turn"}"#));
                }
            }
            (Some("session/prompt"), Some(id), _) if agent == Agent::BuiltIn => {
                let thought = format!(
                    r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"{AGENT_SESSION}","update":{{"sessionUpdate":"agent_thought_chunk","content":{{"type":"text","text":"thinking"}}}}}}}}"#
                );
                send(output, &thought);
                send(output, &call_update("tool_call", BUILT_IN_CALL, BUILT_IN, "pending"));
                send(output, &permission_request());
                asking = Some(id);
            }
            (None, Some(id), _) if id == PERMISSION_ID => {
                let Some(prompt) = asking.take() else {
                    panic!("a permission is answered while the turn that asked it runs");
                };
                send(output, &call_update("tool_call_update", BUILT_IN_CALL, BUILT_IN, "failed"));
                send(
                    output,
                    &result(
                        &prompt,
                        r#"{"stopReason":"end_turn","usage":{"inputTokens":1200,"outputTokens":45,"cachedReadTokens":800,"cachedWriteTokens":100,"thoughtTokens":30,"totalTokens":1245}}"#,
                    ),
                );
            }
            (Some("session/prompt"), Some(id), Some(params)) => {
                let Some(server) = &told else {
                    panic!("a prompt comes once the session is open");
                };
                let Some(says) = turn(agent, server, params) else {
                    send(output, &said(HOLDING));
                    holding = Some(id);
                    continue;
                };
                send(output, &said(&says));
                send(output, &result(&id, r#"{"stopReason":"end_turn"}"#));
            }
            (Some("session/cancel"), None, _) => {
                if let Some(prompt) = holding.take() {
                    send(output, &result(&prompt, r#"{"stopReason":"cancelled"}"#));
                }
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

/// A directory for one test, named for it, removed when dropped: the journal is kept beneath `journal/`.
struct Dir(Scratch);

impl Dir {
    /// An empty directory for `test`.
    fn new(test: &str) -> Self {
        Self(Scratch::new(test))
    }

    /// The journal's settings, kept here, within bounds the bundles fit.
    fn settings(&self) -> JournalSettings {
        JournalSettings {
            root: self.0.named("journal"),
            most_artifact_bytes: 1 << 24,
            most_batch_events: 64,
            most_read_entries: 64,
            ..JournalSettings::default()
        }
    }
}

/// A program holding the journal, kept in `dir`, the driver, the reactors, TCP, processes, the ACP capability with a
/// profile of each behaviour, the MCP root, the peer driver, and the stack its sessions' tools are served on, built and
/// started.
fn engine(dir: &Dir) -> Result<Harness<Headless>, Unheard> {
    let driver = DriverSettings { most_concurrent_runs: 4, memory_limit_bytes: 64 << 20, ..DriverSettings::default() };
    let reactors = ReactorSettings {
        view_fuel_limit: 500_000_000,
        view_memory_limit_bytes: 64 << 20,
        reactor_fuel_limit: 500_000_000,
        reactor_memory_limit_bytes: 64 << 20,
        ..ReactorSettings::default()
    };
    let profiles = Agent::ALL
        .into_iter()
        .fold(AcpSettings::default(), |settings, agent| settings.with_profile(agent.profile(), agent.agent_profile()));
    Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 20, ..EngineSettings::default() })
            .root_by::<NativeJournal>(dir.settings())
            .root_by::<NativeDriver>(driver)
            .root_by::<NativeReactors>(reactors)
            .root::<Tcp>()
            .root_with::<Processes>(ProcessesSettings { kill_after_millis: 60_000 })
            .root_with::<Acp>(profiles)
            .root::<Mcp>()
            .root_by::<NativeAcpSessions>(AcpSessionsSettings::default())
            .root_with::<AcpStack>(defaults()),
    )
}

/// The bundle the build script built at `path`, as its `.wasm` bytes.
fn bundle(path: &str) -> Vec<u8> {
    let Ok(wasm) = fs::read(path) else {
        panic!("the build script built the bundle at {path}");
    };
    wasm
}

/// Commits the one event `event`, caused by `cause`, and answers with its position.
fn record<K: Kind + Encode<Journaled>>(
    harness: &mut Harness<Headless>,
    event: &K,
    cause: Cause,
) -> Result<Seq, Unheard> {
    let mut batch = Batch::new();
    batch.event(event, cause)?;

    Ok(commit(harness, &batch)?.first)
}

/// The log, once `done` holds of it, the harness stepping the host until it does or the wait is spent.
fn logged(harness: &mut Harness<Headless>, mut done: impl FnMut(&[Entry]) -> bool) -> Result<Vec<Entry>, Unheard> {
    harness.wait_until(|harness| {
        let entries = log(harness)?;

        Ok(done(&entries).then_some(entries))
    })
}

/// The text of the file `name` in the tree `tree`, as the journal keeps it.
fn file_text(harness: &mut Harness<Headless>, tree: Ref<Tree>, name: &str) -> Result<String, Unheard> {
    let tree = artifact(harness, tree)?;
    let Some(Node::File(blob)) = tree.get(name).cloned() else {
        panic!("the tree holds a file at {name}");
    };
    let Ok(text) = String::from_utf8(artifact(harness, blob)?.0) else {
        panic!("the file is text");
    };

    Ok(text)
}

/// The session `name`.
fn session_id(name: &str) -> SessionId {
    let Ok(id) = SessionId::parse(name) else {
        panic!("{name:?} is a session's identifier");
    };
    id
}

/// The tool name `name`.
fn tool(name: &str) -> ToolName {
    let Ok(name) = ToolName::parse(name) else {
        panic!("{name:?} is a tool's name");
    };
    name
}

/// The slot every session threads its workspace through.
fn workspace_slot() -> SlotName {
    let Ok(name) = SlotName::parse(SLOT) else {
        panic!("{SLOT:?} is a slot's name");
    };
    name
}

/// The bundles deployed, staged as the engine's first batch: the programs' bundle, the view's and the reactors'.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Deployed {
    programs: Ref<Blob>,
}

/// Stages the three bundles, deploys the session's view, its reactor, and the workflow, and commits it all.
fn deploy(harness: &mut Harness<Headless>) -> Result<Deployed, Unheard> {
    let mut batch = Batch::new();
    let programs = batch.stage(&Blob(bundle(env!("AETHEREAL_GUEST_SESSION_PROGRAM"))))?;
    let views = batch.stage(&Blob(bundle(env!("AETHEREAL_GUEST_SESSION_VIEW"))))?;
    let reactors = batch.stage(&Blob(bundle(env!("AETHEREAL_GUEST_SESSION_REACTOR"))))?;
    let mut set = ReactorSet::default();
    set.views.insert(SessionView::NAME, ViewRef { bundle: views, name: SessionView::NAME });
    for name in [aethereal_bloomery_llm::SessionReactor::NAME, Workflow::NAME] {
        set.reactors.insert(name, ReactorRef { bundle: reactors, name, config: None });
    }
    let set = batch.stage(&set)?;
    batch.event(&Head::<ReactorSet>::new(Symbol::new("reactors/active")).move_to(set).into_event(), Cause::Seed)?;
    commit(harness, &batch)?;

    Ok(Deployed { programs })
}

/// Stages a workspace of `files`, each a name and its text, into `batch`.
fn workspace(batch: &mut Batch, files: &[(&str, &str)]) -> Ref<Tree> {
    let mut entries = BTreeMap::new();
    for (name, text) in files {
        let Ok(name) = Name::parse(name) else {
            panic!("{name:?} is a file's name");
        };
        let Ok(blob) = batch.stage(&Blob(text.as_bytes().to_vec())) else {
            panic!("a file's text stages");
        };
        entries.insert(name, Node::File(blob));
    }
    let Ok(tree) = batch.stage(&Tree::new(entries)) else {
        panic!("a tree stages");
    };
    tree
}

/// The tools a session offers over its workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Toolset {
    /// `read_file` and `edit_file`.
    ReadAndEdit,
    /// `read_file` alone.
    ReadOnly,
}

/// Offers `toolset` of `programs` in `builder`, each bound to the workspace's slot, starting at `workspace`.
fn offer_tools<D>(
    builder: &mut SessionBuilder<D>,
    programs: Ref<Blob>,
    workspace: Ref<Tree>,
    toolset: Toolset,
) -> Result<(), BuilderError> {
    let slot = builder.slot(workspace_slot(), workspace)?;
    builder.offer::<ReadFile>(tool("read_file"), programs)?.bind_input(field!(ReadFileInput::tree), &slot)?;
    if toolset == Toolset::ReadOnly {
        return Ok(());
    }
    builder
        .offer::<EditFile>(tool("edit_file"), programs)?
        .bind_input(field!(EditFileInput::tree), &slot)?
        .bind_output(field!(EditFileOutput::new_tree), &slot)?;

    Ok(())
}

/// The system prompt every session is opened with.
const SYSTEM: &str = "You keep a workspace of text files.";

/// The files every workspace begins with.
const FILES: &[(&str, &str)] = &[(FILE, "first draft")];

/// Opens the session `name`, driven by `agent`, over a workspace of [`FILES`] with `read_file` and `edit_file` offered
/// over it, and answers with the workspace as it began.
fn open_agent(
    harness: &mut Harness<Headless>,
    deployed: Deployed,
    name: &str,
    agent: Agent,
) -> Result<Ref<Tree>, Unheard> {
    open_offering(harness, deployed, name, agent, Toolset::ReadAndEdit)
}

/// Opens the session `name`, driven by `agent`, over a workspace of [`FILES`] with `toolset` offered over it, and
/// answers with the workspace as it began.
fn open_offering(
    harness: &mut Harness<Headless>,
    deployed: Deployed,
    name: &str,
    agent: Agent,
    toolset: Toolset,
) -> Result<Ref<Tree>, Unheard> {
    let mut batch = Batch::new();
    let workspace = workspace(&mut batch, FILES);
    let mut builder = SessionBuilder::acp(session_id(name), agent.session_profile(), Str::from_static(SYSTEM));
    let Ok(()) = offer_tools(&mut builder, deployed.programs, workspace, toolset) else {
        panic!("the tools are offered");
    };
    batch.event(&builder.build(), Cause::Seed)?;
    commit(harness, &batch)?;

    Ok(workspace)
}

/// The user's prompt `content` to the session `name`, with `attachments`.
fn prompt(name: &str, content: &'static str, attachments: Vec<MediaRef>) -> UserPrompted {
    UserPrompted { session: session_id(name), content: Str::from_static(content), attachments }
}

/// The events of `K` in `entries` that are of the session `name`, as `session` reads one's session.
fn of_session<K: Kind + Decode<Journaled>>(
    entries: &[Entry],
    name: &str,
    session: impl Fn(&K) -> &SessionId,
) -> Vec<(Seq, Cause, K)> {
    events::<K>(entries).into_iter().filter(|(.., event)| **session(event) == *name).collect()
}

/// The ends of the session `name`'s prompts.
fn completions(entries: &[Entry], name: &str) -> Vec<(Seq, Cause, TurnCompleted)> {
    of_session::<TurnCompleted>(entries, name, |completed| &completed.session)
}

/// The settlements of the session `name`'s calls.
fn settlements(entries: &[Entry], name: &str) -> Vec<(Seq, Cause, ToolCallSettled)> {
    of_session::<ToolCallSettled>(entries, name, |settled| &settled.session)
}

/// The one of `items`: a prompt that ended once.
fn only<T>(items: Vec<T>) -> T {
    let count = items.len();
    let mut items = items.into_iter();
    let (Some(item), None) = (items.next(), items.next()) else {
        panic!("one prompt ended, not {count}");
    };
    item
}

/// The log once the session `name`'s prompts have ended `count` times.
fn completed(harness: &mut Harness<Headless>, name: &str, count: usize) -> Result<Vec<Entry>, Unheard> {
    logged(harness, |entries| completions(entries, name).len() >= count)
}

/// `value`'s bare bytes: a query as it crosses into a view's module.
fn bare<T: Encode<Bare>>(value: &T) -> Vec<u8> {
    let mut out = Writer::<Bare>::new(());
    assert_eq!(value.encode(&mut out), Ok(()));
    out.into_bytes()
}

/// The state of the session `name`, as the session's view answers it once it holds of the state `done`, the harness
/// stepping the host until it does or the wait is spent.
fn view_state(
    harness: &mut Harness<Headless>,
    name: &str,
    mut done: impl FnMut(&SessionState) -> bool,
) -> Result<SessionState, Unheard> {
    harness.wait_until(|harness| Ok(queried_state(harness, name)?.filter(&mut done)))
}

/// The state of the session `name`, as the session's view answers it now: none while it does not answer one.
fn queried_state(harness: &mut Harness<Headless>, name: &str) -> Result<Option<SessionState>, Unheard> {
    let query = harness.put(bare(&SessionQuery::BySession(session_id(name))))?;
    let reactors = harness.root::<Reactors>();
    let asked = harness.ask(reactors, &QueryView { view: SessionView::NAME, query })?;
    let Answered::Yes(queried) = harness.answer(asked)? else {
        panic!("every query is answered");
    };
    let ViewQueried::Answer { kind_key, kind_id, payload } = queried else {
        return Ok(None);
    };
    if (kind_key, kind_id) != (SessionAnswer::KEY, KindId::of::<SessionAnswer>()) {
        return Ok(None);
    }
    let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
    let mut budget = Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN));
    let answer = SessionAnswer::decode(&mut Reader::<Bare>::new(&bytes, &mut budget, ()));
    let Ok(SessionAnswer::Session(state)) = answer else {
        return Ok(None);
    };

    Ok(Some(state))
}

/// What a settlement says, apart from which call and session it was: its tool, text, error, and slots filled.
fn settled_as(
    settled: &ToolCallSettled,
) -> (ToolName, Str, bool, BTreeMap<SlotName, aethereal_bloomery_journal::ErasedRef>) {
    (settled.tool_name.clone(), settled.content.clone(), settled.is_error, settled.slot_updates.clone())
}

/// The workspace a prompt's end left.
fn final_workspace(completed: &TurnCompleted) -> Ref<Tree> {
    let workspace = completed.slots.get(&workspace_slot()).and_then(|slot| slot.typed::<Tree>());
    let Some(workspace) = workspace else {
        panic!("the prompt ends with a workspace");
    };
    workspace
}

#[test]
fn a_session_an_agent_drives_records_what_one_a_program_drives_does_and_its_workflow_runs_the_same()
-> Result<(), Unheard> {
    // Catches the worker or the peer driver recording a call differently from the session reactor: a tool's input
    // encoded otherwise (so its run is not memoized from the API session's identical one), a result decoded into other
    // text or slots, a settlement or a prompt's end caused by another entry, a slot not carried into the end, the
    // session's view folding the agent's session into another state, or the outer workflow not moving its head on it.
    let dir = Dir::new("parity");
    let mut harness = engine(&dir)?;
    let deployed = deploy(&mut harness)?;
    let mut batch = Batch::new();
    let workspace = workspace(&mut batch, FILES);
    let mut builder = SessionBuilder::new(
        session_id("api"),
        ProgramRef::of::<Scripted>(deployed.programs),
        text!("scripted"),
        Str::from_static(SYSTEM),
    );
    let Ok(()) = offer_tools(&mut builder, deployed.programs, workspace, Toolset::ReadAndEdit) else {
        panic!("the tools are offered");
    };
    batch.event(&builder.build(), Cause::Seed)?;
    commit(&mut harness, &batch)?;
    let peer_workspace = open_agent(&mut harness, deployed, "peer", Agent::Parity)?;

    record(&mut harness, &prompt("api", "rewrite the notes", Vec::new()), Cause::Seed)?;
    completed(&mut harness, "api", 1)?;
    let peer_prompt = record(&mut harness, &prompt("peer", "rewrite the notes", Vec::new()), Cause::Seed)?;
    let entries = logged(&mut harness, |entries| {
        completions(entries, "peer").len() == 1 && events::<HeadMoved>(entries).len() >= 3
    })?;

    assert_eq!(peer_workspace, workspace, "both sessions begin at one workspace");
    let api_settled: Vec<_> = settlements(&entries, "api").iter().map(|(.., settled)| settled_as(settled)).collect();
    let peer_settled = settlements(&entries, "peer");
    assert_eq!(api_settled.len(), 2, "the scripted provider read and wrote the file");
    assert_eq!(peer_settled.iter().map(|(.., settled)| settled_as(settled)).collect::<Vec<_>>(), api_settled);
    let (_, api_cause, api_end) = only(completions(&entries, "api"));
    let (_, peer_cause, peer_end) = only(completions(&entries, "peer"));
    assert!(matches!(api_cause, Cause::Entry(_)));
    assert_eq!(peer_cause, Cause::Entry(peer_prompt));
    assert_eq!(peer_end.slots, api_end.slots);
    assert_eq!((peer_end.stop_reason, &*peer_end.assistant_text), (api_end.stop_reason, DONE));
    assert_eq!(file_text(&mut harness, final_workspace(&peer_end), FILE)?, REWRITTEN);
    // Each call the agent made was requested by its prompt, memoized from the API session's identical run, and settled
    // by that memo.
    let requests: Vec<Seq> = events::<Requested>(&entries)
        .into_iter()
        .filter(|(_, cause, _)| *cause == Cause::Entry(peer_prompt))
        .map(|(seq, ..)| seq)
        .collect();
    let memos = events::<Memoized>(&entries);
    let memoized: Vec<Seq> = requests
        .iter()
        .filter_map(|request| memos.iter().find(|(_, cause, _)| *cause == Cause::Entry(*request)).map(|(seq, ..)| *seq))
        .collect();
    assert_eq!(requests.len(), 2, "the agent's two calls were requested by its prompt");
    assert_eq!(
        peer_settled.iter().map(|(_, cause, _)| *cause).collect::<Vec<_>>(),
        memoized.iter().map(|seq| Cause::Entry(*seq)).collect::<Vec<_>>()
    );
    let moved: Vec<HeadMoved> = events::<HeadMoved>(&entries)
        .into_iter()
        .map(|(.., moved)| moved)
        .filter(|moved| moved.symbol == WORKSPACE.symbol())
        .collect();
    let expected = WORKSPACE.move_to(final_workspace(&peer_end)).into_event();
    assert_eq!(moved, vec![expected, expected], "the workflow moved its head on each prompt's end");
    let api_state = view_state(&mut harness, "api", |state| state.status() == SessionStatus::Idle)?;
    let peer_state = view_state(&mut harness, "peer", |state| state.status() == SessionStatus::Idle)?;
    assert_eq!(peer_state.filled_slots(), api_state.filled_slots());
    assert_eq!(peer_state.status(), SessionStatus::Idle);

    Ok(())
}

#[test]
fn calls_on_one_slot_read_together_and_write_one_at_a_time_so_no_write_is_lost() -> Result<(), Unheard> {
    // Catches writers of one slot run at once: each would edit the workspace the prompt began with, and the later
    // settlement would drop the earlier's file; and a write requested before the one ahead of it settled, so it encoded
    // the slot as it was before that write.
    let dir = Dir::new("parallel");
    let mut harness = engine(&dir)?;
    let deployed = deploy(&mut harness)?;
    open_agent(&mut harness, deployed, "peer", Agent::Parallel)?;

    record(&mut harness, &prompt("peer", "write two files", Vec::new()), Cause::Seed)?;
    let entries = completed(&mut harness, "peer", 1)?;

    let (.., end) = only(completions(&entries, "peer"));
    assert_eq!(&*end.assistant_text, "failed=[false, false, false, false]");
    let tree = final_workspace(&end);
    assert_eq!(file_text(&mut harness, tree, "a.txt")?, "first");
    assert_eq!(file_text(&mut harness, tree, "b.txt")?, "second");
    assert_eq!(file_text(&mut harness, tree, FILE)?, "first draft");
    let settled = settlements(&entries, "peer");
    let writes: Vec<Seq> =
        settled.iter().filter(|(.., settled)| settled.tool_name == tool("edit_file")).map(|(seq, ..)| *seq).collect();
    let edit_requests: Vec<Seq> = events::<Requested>(&entries)
        .into_iter()
        .filter(|(.., requested)| requested.program.name == <EditFile as Program>::NAME)
        .map(|(seq, ..)| seq)
        .collect();
    let ([first_write, _], [_, second_request]) = (writes.as_slice(), edit_requests.as_slice()) else {
        panic!("two writes were requested and settled: {writes:?} {edit_requests:?}");
    };
    assert!(second_request > first_write, "the second write was requested once the first settled");

    Ok(())
}

#[test]
fn a_call_of_no_tool_is_refused_and_one_whose_arguments_do_not_fit_or_that_faults_settles_as_an_error()
-> Result<(), Unheard> {
    // Catches a call of a tool the session never declared run or journaled rather than refused as MCP's invalid params;
    // a failed call answered as a success, so the agent goes on as if it worked; one never settled in the journal, so
    // the session's record differs from an API session's; and a fault that leaves the agent's call waiting.
    let dir = Dir::new("errors");
    let mut harness = engine(&dir)?;
    let deployed = deploy(&mut harness)?;
    open_agent(&mut harness, deployed, "peer", Agent::Errors)?;

    record(&mut harness, &prompt("peer", "try the tools", Vec::new()), Cause::Seed)?;
    let entries = completed(&mut harness, "peer", 1)?;

    let (.., end) = only(completions(&entries, "peer"));
    assert_eq!(&*end.assistant_text, "refused=Some(-32602) failed=[true, true]");
    let settled: Vec<(ToolName, bool)> = settlements(&entries, "peer")
        .iter()
        .map(|(.., settled)| (settled.tool_name.clone(), settled.is_error))
        .collect();
    assert_eq!(settled, vec![(tool("edit_file"), true), (tool("read_file"), true)]);
    assert_eq!(events::<Fault>(&entries).len(), 1, "the read of a missing file faulted its run");

    Ok(())
}

#[test]
fn an_attached_image_is_sent_to_the_agent_in_base64_after_the_system_prompt() -> Result<(), Unheard> {
    // Catches an attachment dropped, sent as its reference rather than its bytes, sent with the wrong media type, or
    // not Base64; and the system prompt left out of a fresh agent session's first prompt.
    let dir = Dir::new("images");
    let mut harness = engine(&dir)?;
    let deployed = deploy(&mut harness)?;
    open_agent(&mut harness, deployed, "peer", Agent::Images)?;
    let png = b"\x89PNG\r\n\x1a\n image bytes".to_vec();
    let mut batch = Batch::new();
    let data = batch.stage(&Blob(png.clone()))?;
    batch.event(&prompt("peer", "look", vec![MediaRef { media_type: MediaType::ImagePng, data }]), Cause::Seed)?;

    commit(&mut harness, &batch)?;
    let entries = completed(&mut harness, "peer", 1)?;

    let mut encoded = String::new();
    base64::encode(&png, &mut encoded);
    let (.., end) = only(completions(&entries, "peer"));
    assert_eq!(&*end.assistant_text, format!("text={SYSTEM} text=look image=image/png:{encoded}"));

    Ok(())
}

#[test]
fn the_stack_refuses_a_call_with_no_bearer_or_a_wrong_one_or_from_another_site_and_shows_each_session_its_own_tools()
-> Result<(), Unheard> {
    // Catches a stack that serves any caller on the loopback, so another program on the machine could run a session's
    // tools; one that takes a bearer that is not a session's; one a web page could reach through the user's browser;
    // and a bearer let in as another scope than its session's, or the global table, so one session's agent sees or
    // calls another's tools: the session that offers only `read_file` is listed it alone while the other, still
    // running, holds both.
    let dir = Dir::new("guarded");
    let mut harness = engine(&dir)?;
    let deployed = deploy(&mut harness)?;
    open_offering(&mut harness, deployed, "peer", Agent::Guarded, Toolset::ReadAndEdit)?;
    open_offering(&mut harness, deployed, "other", Agent::Guarded, Toolset::ReadOnly)?;

    record(&mut harness, &prompt("peer", "call the server", Vec::new()), Cause::Seed)?;
    completed(&mut harness, "peer", 1)?;
    record(&mut harness, &prompt("other", "call the server", Vec::new()), Cause::Seed)?;
    let entries = completed(&mut harness, "other", 1)?;

    let (.., peer) = only(completions(&entries, "peer"));
    let (.., other) = only(completions(&entries, "other"));
    assert_eq!(&*peer.assistant_text, r#"statuses=[401, 401, 403, 200] tools=["edit_file", "read_file"]"#);
    assert_eq!(&*other.assistant_text, r#"statuses=[401, 401, 403, 200] tools=["read_file"]"#);

    Ok(())
}

/// Subscribes the harness to what the session `name`'s agent says.
fn subscribe(harness: &mut Harness<Headless>, name: &str) -> Result<(), Unheard> {
    let listener = harness.protocol::<AcpStreamEvents>();
    let root = harness.root::<AcpSessions>();
    harness.tell(root, &SubscribeStream { session: session_id(name), listener })?;

    Ok(())
}

#[test]
fn a_cancelled_session_ends_its_agent_and_a_subscriber_hears_what_the_agent_says_and_writes() -> Result<(), Unheard> {
    // Catches a cancel that leaves the agent's program running, or records the cancelled prompt as completed; and
    // a stream that tells a subscriber nothing of the agent's message or its stderr while it runs.
    let dir = Dir::new("holds");
    let mut harness = engine(&dir)?;
    let deployed = deploy(&mut harness)?;
    open_agent(&mut harness, deployed, "peer", Agent::Holds)?;
    subscribe(&mut harness, "peer")?;

    record(&mut harness, &prompt("peer", "hold", Vec::new()), Cause::Seed)?;
    let mut pid = None;
    let mut chunk = false;
    let mut stderr_held = false;
    while pid.is_none() || !chunk || !stderr_held {
        let AcpStreamEvent { session, event } = harness.heard::<AcpStreamEvent>()?;
        assert_eq!(session, session_id("peer"));
        match event {
            StreamEvent::StderrLine(line) if line.starts_with("pid=") => {
                pid = line.strip_prefix("pid=").and_then(|pid| pid.parse::<libc::pid_t>().ok());
            }
            StreamEvent::StderrLine(line) => stderr_held |= *line == *HOLDING,
            StreamEvent::Update(SessionUpdate::AgentMessageChunk { text, .. }) => {
                chunk |= *text == *HOLDING;
            }
            _ => {}
        }
    }
    let Some(pid) = pid else {
        panic!("the agent wrote its process id");
    };
    let running = !is_gone(pid);
    record(&mut harness, &SessionCancelled { session: session_id("peer"), reason: text!("enough") }, Cause::Seed)?;
    // The program's own job reaps it and wakes the engine, so the wait ends once it is gone.
    harness.wait_until(|_| Ok(is_gone(pid).then_some(())))?;
    let entries = log(&mut harness)?;

    assert!(running, "the agent ran while it held its turn");
    assert_eq!(completions(&entries, "peer").len(), 0, "a cancelled prompt does not complete");
    assert_eq!(of_session::<SessionFaulted>(&entries, "peer", |faulted| &faulted.session).len(), 0);

    Ok(())
}

#[test]
fn an_agent_that_asks_for_a_login_faults_its_session_and_tells_its_subscriber_how_to_log_in() -> Result<(), Unheard> {
    // Catches an agent's refusal to open a session until it is logged in left unrecorded, so the session hangs
    // running; the ways to log in it offers never told to whoever watches the session; and a login that expires once
    // the session is open told as a bare fault, with no word that it is a sign-in that is wanted.
    let dir = Dir::new("login");
    let mut harness = engine(&dir)?;
    let deployed = deploy(&mut harness)?;
    for (agent, name) in [(Agent::Login, "logged-out"), (Agent::Expires, "expired")] {
        open_agent(&mut harness, deployed, name, agent)?;
        subscribe(&mut harness, name)?;

        let prompted = record(&mut harness, &prompt(name, "go", Vec::new()), Cause::Seed)?;
        let entries = logged(&mut harness, |entries| {
            !of_session::<SessionFaulted>(entries, name, |faulted| &faulted.session).is_empty()
        })?;
        let methods = loop {
            let AcpStreamEvent { session, event } = harness.heard::<AcpStreamEvent>()?;
            if let StreamEvent::AuthRequired { methods, .. } = event {
                assert_eq!(session, session_id(name));
                break methods;
            }
        };

        let faulted = of_session::<SessionFaulted>(&entries, name, |faulted| &faulted.session);
        assert!(matches!(faulted.as_slice(), [(_, cause, _)] if *cause == Cause::Entry(prompted)), "{faulted:?}");
        assert_eq!(methods.iter().map(|method| &*method.id).collect::<Vec<_>>(), ["oauth"], "{name}");
        assert_eq!(completions(&entries, name).len(), 0, "{name}");
    }

    Ok(())
}

#[test]
fn a_subscriber_of_a_session_not_yet_opened_hears_each_chunk_while_its_turn_runs() -> Result<(), Unheard> {
    // Catches chunks gathered and told only once the turn completes, or told out of order; and a subscription to a
    // session not yet opened dropped, or kept only for sessions the root already tracks: a desk that chooses its
    // session and subscribes before asking for it then hears nothing until it subscribes again, and shows the reply
    // whole as the turn ends.
    let dir = Dir::new("streams");
    let mut harness = engine(&dir)?;
    let deployed = deploy(&mut harness)?;
    subscribe(&mut harness, "peer")?;
    open_agent(&mut harness, deployed, "peer", Agent::Streams)?;

    record(&mut harness, &prompt("peer", "stream", Vec::new()), Cause::Seed)?;
    let mut heard = Vec::new();
    while heard.len() < STREAMED.len() {
        let AcpStreamEvent { session, event } = harness.heard::<AcpStreamEvent>()?;
        assert_eq!(session, session_id("peer"));
        if let StreamEvent::Update(SessionUpdate::AgentMessageChunk { text, .. }) = event {
            heard.push(text);
        }
    }
    let entries = log(&mut harness)?;

    assert_eq!(heard, STREAMED.map(Str::from_static));
    assert_eq!(completions(&entries, "peer").len(), 0, "every chunk is heard while its turn still runs");
    record(&mut harness, &SessionCancelled { session: session_id("peer"), reason: text!("heard") }, Cause::Seed)?;

    Ok(())
}

#[test]
fn a_built_in_tool_the_agent_asks_to_run_is_refused_and_its_subscriber_told_why() -> Result<(), Unheard> {
    // Catches a refusal of the agent's own tool answered to the agent but told to no one watching, so a turn the agent
    // then ends without a word stops with nothing to say why; one told under the request's title rather than the
    // programmatic name its call began with; and one that faults the session rather than letting the turn end.
    let dir = Dir::new("built-in");
    let mut harness = engine(&dir)?;
    let deployed = deploy(&mut harness)?;
    open_agent(&mut harness, deployed, "peer", Agent::BuiltIn)?;
    subscribe(&mut harness, "peer")?;

    record(&mut harness, &prompt("peer", "list the files", Vec::new()), Cause::Seed)?;
    let entries = completed(&mut harness, "peer", 1)?;
    let denied = loop {
        let AcpStreamEvent { event, .. } = harness.heard::<AcpStreamEvent>()?;
        if let StreamEvent::PermissionDenied { tool_call_id, tool, refusal } = event {
            break (tool_call_id, tool, refusal);
        }
    };

    assert_eq!(denied, (Some(Str::from_static(BUILT_IN_CALL)), Str::from_static(BUILT_IN), Refusal::NotOffered));
    let (.., completed) = only(completions(&entries, "peer"));
    assert!(completed.assistant_text.is_empty(), "the agent said nothing: {:?}", completed.assistant_text);
    assert_eq!(of_session::<SessionFaulted>(&entries, "peer", |faulted| &faulted.session).len(), 0);

    let recorded: Vec<(Seq, Cause, AcpTurnTelemetry)> =
        of_session(&entries, "peer", |telemetry: &AcpTurnTelemetry| &telemetry.session);
    let (_, _, telemetry) = only(recorded);
    assert_eq!(telemetry.agent.as_str(), "built-in");
    assert_eq!(telemetry.model.as_deref(), Some("test-model"));
    assert_eq!(telemetry.mode.as_deref(), Some("default"));
    assert_eq!(telemetry.thought_chunks, 1);
    assert_eq!(telemetry.thought_bytes, 8);
    assert_eq!((telemetry.permission_requests, telemetry.permission_denials), (1, 1));
    assert_eq!(telemetry.observed_tools.len(), 1);
    assert_eq!(telemetry.observed_tools[0].tool.as_str(), BUILT_IN);
    assert_eq!(telemetry.observed_tools[0].status.as_str(), "denied");
    assert_eq!(
        telemetry.usage,
        Some(AcpUsage {
            input_tokens: 1200,
            output_tokens: 45,
            cached_read_tokens: 800,
            cached_write_tokens: 100,
            thought_tokens: 30,
            total_tokens: 1245,
        })
    );

    Ok(())
}

/// Environment variable pointing the fake Claude wrapper script at this test binary.
const CLAUDE_TEST_BIN_ENV: &str = "BLOOMERY_CLAUDE_TEST_BIN";

/// Environment variable pointing the fake Claude wrapper script at the NUL-delimited argv capture file.
const CLAUDE_ARGS_FILE_ENV: &str = "BLOOMERY_CLAUDE_ARGS_FILE";

/// Streamed chunks emitted by the fake Claude `stream-json` subprocess.
const CLAUDE_STREAMED: [&str; 3] = ["Claude ", "read ", "it."];

/// Self-re-exec entry point for the fake Claude `stream-json` subprocess; no-ops during normal test runs.
#[test]
fn claude_agent() {
    let Ok(args_file) = env::var(CLAUDE_ARGS_FILE_ENV) else {
        return;
    };
    let raw_args = fs::read(&args_file).expect("wrapper wrote NUL-delimited Claude CLI args");
    let trimmed = raw_args.strip_suffix(&[0]).unwrap_or(&raw_args);
    let cli_args: Vec<String> =
        trimmed.split(|byte| *byte == 0).map(|slice| String::from_utf8_lossy(slice).into_owned()).collect();

    assert_eq!(flag_value(&cli_args, "--tools").as_deref(), Some(""), "missing --tools \"\": {cli_args:?}");
    assert!(cli_args.iter().any(|arg| arg == "-p"), "missing -p: {cli_args:?}");
    assert_eq!(flag_value(&cli_args, "--input-format").as_deref(), Some("stream-json"));
    assert_eq!(flag_value(&cli_args, "--output-format").as_deref(), Some("stream-json"));
    assert!(cli_args.iter().any(|arg| arg == "--verbose"), "missing --verbose");
    assert!(cli_args.iter().any(|arg| arg == "--include-partial-messages"), "missing --include-partial-messages");
    assert!(cli_args.iter().any(|arg| arg == "--strict-mcp-config"), "missing --strict-mcp-config");

    let session_id = flag_value(&cli_args, "--session-id").expect("missing --session-id");
    assert_eq!(session_id.len(), 36, "expected RFC 4122 UUID session id: {session_id}");
    let mcp_json = flag_value(&cli_args, "--mcp-config").expect("missing --mcp-config");
    let server = claude_mcp_server(&mcp_json);

    serve_claude(io::stdin().lock(), &mut io::stdout(), &session_id, &server);
    process::exit(0);
}

/// Extracts the argument immediately following `flag` in `args`.
fn flag_value(args: &[String], flag: &str) -> Option<String> {
    let index = args.iter().position(|arg| arg == flag)?;

    args.get(index + 1).cloned()
}

/// Parses Claude's inline `--mcp-config` JSON and verifies the loopback `bloomery` HTTP server and Bearer header.
fn claude_mcp_server(mcp_json: &str) -> Server {
    let Ok(tree) = read_json(mcp_json, &mut Budget::new(1 << 20)) else {
        panic!("invalid --mcp-config JSON: {mcp_json}");
    };
    let bloomery = JsonView::root(&tree)
        .field("mcpServers")
        .and_then(|servers| servers.field("bloomery"))
        .expect("bloomery MCP server present in --mcp-config");
    assert_eq!(bloomery.field("type").and_then(|kind| kind.text()), Some("http"));
    let url = bloomery.field("url").and_then(|value| value.text()).unwrap_or_default();
    let port = url.strip_prefix("http://127.0.0.1:").and_then(|rest| rest.strip_suffix("/mcp"));
    let Some(Ok(port)) = port.map(str::parse) else {
        panic!("Claude MCP server must target loopback HTTP: {url}");
    };
    let authorization = bloomery
        .field("headers")
        .and_then(|headers| headers.field("Authorization"))
        .and_then(|value| value.text())
        .expect("Authorization header present in --mcp-config");
    assert!(authorization.starts_with("Bearer "), "expected Bearer token header: {authorization}");

    Server { port, authorization: String::from(authorization) }
}

/// Serves Claude CLI `stream-json` frames over `input` and `output`, calling the real loopback MCP server on prompt.
fn serve_claude(input: impl BufRead, output: &mut impl Write, session_id: &str, server: &Server) {
    for line in input.lines() {
        let Ok(line) = line else {
            return;
        };
        let Ok(tree) = read_json(&line, &mut Budget::new(1 << 24)) else {
            continue;
        };
        let root = JsonView::root(&tree);
        match root.field("type").and_then(|kind| kind.text()) {
            Some("control_request") => {
                let req_id = root.field("request_id").and_then(|id| id.text()).unwrap_or_default();
                let subtype = root.field("request").and_then(|req| req.field("subtype")?.text());
                if subtype == Some("initialize") {
                    let frame = format!(
                        r#"{{"type":"control_response","response":{{"subtype":"success","request_id":{},"response":{{"models":[{{"value":"claude-sonnet-4-6"}},{{"value":"claude-opus-4-6"}}],"currentModel":"claude-sonnet-4-6","permissionMode":"default"}}}}}}"#,
                        quoted(req_id),
                    );
                    send(output, &frame);
                }
            }
            Some("user") => {
                let tools = server.list();
                assert!(tools.iter().any(|tool| tool == "read_file"), "Claude MCP server lists read_file: {tools:?}");
                let (read_failed, _) = server.call(2, "read_file", READ_ARGUMENTS);
                assert!(!read_failed, "Claude MCP read_file call must succeed with Bearer auth");

                let sid = quoted(session_id);
                send(
                    output,
                    &format!(r#"{{"type":"stream_event","session_id":{sid},"event":{{"type":"message_start"}}}}"#),
                );
                send(
                    output,
                    &format!(
                        r#"{{"type":"stream_event","session_id":{sid},"event":{{"type":"content_block_delta","delta":{{"type":"thinking_delta","thinking":"planning"}}}}}}"#
                    ),
                );
                for chunk in CLAUDE_STREAMED {
                    let escaped = quoted(chunk);
                    send(
                        output,
                        &format!(
                            r#"{{"type":"stream_event","session_id":{sid},"event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":{escaped}}}}}}}"#
                        ),
                    );
                }
                send(
                    output,
                    &format!(
                        r#"{{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","session_id":{sid},"usage":{{"input_tokens":900,"output_tokens":35,"cache_read_input_tokens":600,"cache_creation_input_tokens":50}},"modelUsage":{{"claude-sonnet-4-6":{{"thinkingTokens":20}}}}}}"#
                    ),
                );
            }
            _ => {}
        }
    }
}

/// Writes an executable POSIX wrapper script that captures Claude CLI args (including `--tools ""` and
/// `--mcp-config`) and execs this test binary's `claude_agent` test.
fn write_claude_wrapper(dir: &Dir) -> AgentProfile {
    use std::os::unix::fs::PermissionsExt as _;

    let wrapper_path = dir.0.path("fake-claude.sh");
    let args_file = dir.0.named("claude.args");
    let script = format!(
        "#!/bin/sh\nout=\"${CLAUDE_ARGS_FILE_ENV}\"\n: > \"$out\"\nfor arg in \"$@\"; do\n  printf '%s\\0' \"$arg\" >> \"$out\"\ndone\nexec \"${CLAUDE_TEST_BIN_ENV}\" --exact claude_agent --nocapture --test-threads=1 --quiet\n"
    );
    fs::write(&wrapper_path, script).expect("write fake claude wrapper");
    fs::set_permissions(&wrapper_path, fs::Permissions::from_mode(0o755)).expect("chmod +x wrapper");

    let mut profile = bloomery_claude_profile();
    profile.program = Str::from_owned(wrapper_path.display().to_string());
    profile.env_set.push(EnvVar { name: Str::from_static(CLAUDE_TEST_BIN_ENV), value: this_binary() });
    profile.env_set.push(EnvVar { name: Str::from_static(CLAUDE_ARGS_FILE_ENV), value: Str::from_owned(args_file) });

    profile
}

/// Starts a full Bloomery ACP engine carrying the `claude` fake `stream-json` profile and a `missing-claude` profile.
fn engine_with_claude(dir: &Dir) -> Result<Harness<Headless>, Unheard> {
    let driver = DriverSettings { most_concurrent_runs: 4, memory_limit_bytes: 64 << 20, ..DriverSettings::default() };
    let reactors = ReactorSettings {
        view_fuel_limit: 500_000_000,
        view_memory_limit_bytes: 64 << 20,
        reactor_fuel_limit: 500_000_000,
        reactor_memory_limit_bytes: 64 << 20,
        ..ReactorSettings::default()
    };
    let claude_name = AcpProfileName::parse(Str::from_static(CLAUDE_ACP_PROFILE)).expect("valid claude profile");
    let missing_name = AcpProfileName::parse(Str::from_static("missing-claude")).expect("valid missing profile");
    let mut missing_profile = bloomery_claude_profile();
    missing_profile.program = text!("/nonexistent/bloomery-missing-claude");

    let profiles = AcpSettings::default()
        .with_profile(claude_name, write_claude_wrapper(dir))
        .with_profile(missing_name, missing_profile);

    Harness::of(
        Headless::program()
            .with_engine(EngineSettings { read_limit: 1 << 20, ..EngineSettings::default() })
            .root_by::<NativeJournal>(dir.settings())
            .root_by::<NativeDriver>(driver)
            .root_by::<NativeReactors>(reactors)
            .root::<Tcp>()
            .root_with::<Processes>(ProcessesSettings { kill_after_millis: 60_000 })
            .root_with::<Acp>(profiles)
            .root::<Mcp>()
            .root_by::<NativeAcpSessions>(AcpSessionsSettings::default())
            .root_with::<AcpStack>(defaults()),
    )
}

/// Opens a session driven by an arbitrary `AgentProfileName` with `ReadAndEdit` tools over the test workspace.
fn open_profile(
    harness: &mut Harness<Headless>,
    deployed: Deployed,
    name: &str,
    profile: AgentProfileName,
) -> Result<Ref<Tree>, Unheard> {
    let mut batch = Batch::new();
    let workspace = workspace(&mut batch, FILES);
    let mut builder = SessionBuilder::acp(session_id(name), profile, Str::from_static(SYSTEM));
    let Ok(()) = offer_tools(&mut builder, deployed.programs, workspace, Toolset::ReadAndEdit) else {
        panic!("the tools are offered");
    };
    batch.event(&builder.build(), Cause::Seed)?;
    commit(harness, &batch)?;

    Ok(workspace)
}

#[test]
fn claude_stream_json_session_streams_chunks_usage_mcp_bearer_and_reports_missing_binary() -> Result<(), Unheard> {
    // Catches `AcpSessions` failing to open or complete a prompt on a `claude` (`AgentProtocol::ClaudeStreamJson`)
    // profile, dropping the `--mcp-config` Bearer header, losing streamed chunks/usage telemetry, or mishandling a
    // missing `claude` binary instead of emitting `StreamEvent::ProviderUnavailable`.
    let dir = Dir::new("claude-stream-json");
    let mut harness = engine_with_claude(&dir)?;
    let deployed = deploy(&mut harness)?;

    let claude_profile = AgentProfileName::parse(CLAUDE_ACP_PROFILE).expect("valid claude profile");
    open_profile(&mut harness, deployed, "claude-peer", claude_profile.clone())?;
    subscribe(&mut harness, "claude-peer")?;

    record(&mut harness, &prompt("claude-peer", "read the workspace file", Vec::new()), Cause::Seed)?;
    let entries = completed(&mut harness, "claude-peer", 1)?;

    let mut connected_models = None;
    let mut thoughts = Vec::new();
    let mut message_chunks = Vec::new();
    loop {
        let AcpStreamEvent { session, event } = harness.heard::<AcpStreamEvent>()?;
        if session != session_id("claude-peer") {
            continue;
        }
        match event {
            StreamEvent::SessionConnected { profile, external_session_id, models, .. } => {
                assert_eq!(profile, claude_profile);
                assert_eq!(external_session_id.as_str().len(), 36);
                connected_models = Some(models);
            }
            StreamEvent::Update(SessionUpdate::AgentThoughtChunk { text, .. }) => {
                thoughts.push(text);
            }
            StreamEvent::Update(SessionUpdate::AgentMessageChunk { text, .. }) => {
                message_chunks.push(text);
                if message_chunks.len() == CLAUDE_STREAMED.len() {
                    break;
                }
            }
            _ => {}
        }
    }

    let Some(ReportedModels::Known { current, available }) = connected_models else {
        panic!("expected SessionConnected with Claude model catalog");
    };
    assert_eq!(current.as_str(), "claude-sonnet-4-6");
    let available_names: Vec<&str> = available.iter().map(|model| model.as_str()).collect();
    assert_eq!(available_names, vec!["claude-sonnet-4-6", "claude-opus-4-6"]);
    assert_eq!(thoughts, vec![Str::from_static("planning")]);
    assert_eq!(message_chunks, CLAUDE_STREAMED.map(Str::from_static));

    let (.., done) = only(completions(&entries, "claude-peer"));
    assert_eq!(done.assistant_text.as_str(), "Claude read it.");
    assert_eq!(of_session::<SessionFaulted>(&entries, "claude-peer", |faulted| &faulted.session).len(), 0);

    let recorded: Vec<(Seq, Cause, AcpTurnTelemetry)> =
        of_session(&entries, "claude-peer", |telemetry: &AcpTurnTelemetry| &telemetry.session);
    let (_, _, telemetry) = only(recorded);
    assert_eq!(telemetry.agent.as_str(), CLAUDE_ACP_PROFILE);
    assert_eq!(telemetry.model.as_deref(), Some("claude-sonnet-4-6"));
    assert_eq!(telemetry.thought_chunks, 1);
    assert_eq!(telemetry.thought_bytes, 8);
    assert_eq!(
        telemetry.usage,
        Some(AcpUsage {
            input_tokens: 900,
            output_tokens: 35,
            cached_read_tokens: 600,
            cached_write_tokens: 50,
            thought_tokens: 20,
            total_tokens: 1585,
        })
    );

    // Verify a missing Claude binary emits `StreamEvent::ProviderUnavailable` cleanly without breaking prior sessions.
    let missing_profile = AgentProfileName::parse("missing-claude").expect("valid missing profile");
    open_profile(&mut harness, deployed, "missing-peer", missing_profile.clone())?;
    subscribe(&mut harness, "missing-peer")?;

    record(&mut harness, &prompt("missing-peer", "hello", Vec::new()), Cause::Seed)?;
    let missing_entries = logged(&mut harness, |entries| {
        !of_session::<SessionFaulted>(entries, "missing-peer", |faulted| &faulted.session).is_empty()
    })?;
    let unavailable = loop {
        let AcpStreamEvent { session, event } = harness.heard::<AcpStreamEvent>()?;
        if session == session_id("missing-peer") {
            if let StreamEvent::ProviderUnavailable { profile, detail } = event {
                break (profile, detail);
            }
        }
    };
    assert_eq!(unavailable.0, missing_profile);
    assert!(
        unavailable.1.as_str().contains("NotFound"),
        "expected NotFound detail for missing Claude binary: {}",
        unavailable.1
    );
    assert_eq!(completions(&missing_entries, "missing-peer").len(), 0);

    Ok(())
}

#[test]
fn session_tools_updated_refreshes_mcp_tools_permissions_and_recycles_idle_link() -> Result<(), Unheard> {
    // Catches `SessionToolsUpdated` failing to update a live `AcpSession` worker's scoped `Mcp` `tools/list` (adding
    // new tools and withdrawing retired ones), failing to refresh its permission allowlist, or failing to recycle its
    // idle ACP subprocess so the next turn reconnects with the updated tools.
    use aethereal_bloomery_llm::SessionToolsUpdated;

    let dir = Dir::new("session-tools-updated");
    let mut harness = engine(&dir)?;
    let deployed = deploy(&mut harness)?;

    // Open session offering ONLY `read_file` initially.
    let mut batch = Batch::new();
    let ws = workspace(&mut batch, &[("notes.txt", "before")]);
    let mut builder = SessionBuilder::acp(session_id("upgrade"), Agent::ToolsRefresh.session_profile(), Str::empty());
    let slot = builder.slot(workspace_slot(), ws).expect("workspace slot");
    builder
        .offer::<ReadFile>(tool("read_file"), deployed.programs)
        .expect("offer read_file")
        .bind_input(field!(ReadFileInput::tree), &slot)
        .expect("bind read_file");
    batch.event(&builder.build(), Cause::Seed)?;
    commit(&mut harness, &batch)?;

    // Turn 1: subprocess connects and observes only `read_file`.
    record(&mut harness, &prompt("upgrade", "initial", Vec::new()), Cause::Seed)?;
    let entries1 = completed(&mut harness, "upgrade", 1)?;
    let (_, _, turn1) = only(completions(&entries1, "upgrade"));
    assert!(
        turn1.assistant_text.as_str().contains(r#"tools=["read_file"]"#),
        "turn 1 must see only read_file: {}",
        turn1.assistant_text
    );
    let pid1 = turn1
        .assistant_text
        .as_str()
        .strip_prefix("pid=")
        .and_then(|rest| rest.split_whitespace().next())
        .expect("turn 1 pid")
        .to_string();

    // Build replacement tool list: withdraw `read_file`, add `edit_file`.
    let mut upgraded_builder =
        SessionBuilder::acp(session_id("upgrade"), Agent::ToolsRefresh.session_profile(), Str::empty());
    let upgraded_slot = upgraded_builder.empty_slot::<Tree>(workspace_slot()).expect("workspace slot");
    upgraded_builder
        .offer::<EditFile>(tool("edit_file"), deployed.programs)
        .expect("offer edit_file")
        .bind_input(field!(EditFileInput::tree), &upgraded_slot)
        .expect("bind edit_file input")
        .bind_output(field!(EditFileOutput::new_tree), &upgraded_slot)
        .expect("bind edit_file output");
    let new_tools = upgraded_builder.build().tools;

    record(&mut harness, &SessionToolsUpdated { session: session_id("upgrade"), tools: new_tools }, Cause::Seed)?;

    // Turn 2: idle link recycled (new PID), MCP tools/list has only `edit_file`, permissions allow `edit_file` and
    // deny retired `read_file`, and calling `edit_file` updates the workspace tree.
    record(&mut harness, &prompt("upgrade", "refresh", Vec::new()), Cause::Seed)?;
    let entries2 = completed(&mut harness, "upgrade", 2)?;
    let turns = completions(&entries2, "upgrade");
    assert_eq!(turns.len(), 2);
    let turn2 = &turns[1].2;
    let text2 = turn2.assistant_text.as_str();
    let pid2 = text2.strip_prefix("pid=").and_then(|rest| rest.split_whitespace().next()).expect("turn 2 pid");
    assert_ne!(pid2, pid1, "idle ACP subprocess must be recycled after SessionToolsUpdated: {text2}");
    assert!(
        text2.contains(r#"tools=["edit_file"]"#),
        "MCP tools/list must add edit_file and withdraw read_file: {text2}"
    );
    assert!(text2.contains("allow_new=yes"), "newly added tool must be permitted: {text2}");
    assert!(text2.contains("deny_old=no"), "withdrawn tool must be denied: {text2}");
    assert!(text2.contains("edit_ok=true"), "calling newly added edit_file must succeed: {text2}");
    assert_eq!(file_text(&mut harness, final_workspace(turn2), "notes.txt")?, "rewritten");

    Ok(())
}

#[test]
fn session_slots_added_and_tools_updated_recovers_legacy_session_with_deleted_program() -> Result<(), Unheard> {
    // Catches an existing session opened without a newly introduced slot and pointing at a deleted program name
    // (`bloomery.sandbox.test_screen`) faulting on the next prompt even after `SessionSlotsAdded` +
    // `SessionToolsUpdated` are committed, or a live `AcpSession` worker failing to fold `ApplySessionSlots` before
    // validating newly offered tools that bind the backfilled slot.
    use aethereal_bloomery_llm::{SessionSlotsAdded, SessionToolsUpdated, SlotDecl, ToolOffer};
    use aethereal_bloomery_program::{ProgramName, ProgramRef};

    let dir = Dir::new("session-slots-added-recovery");
    let mut harness = engine(&dir)?;
    let deployed = deploy(&mut harness)?;

    let baseline_slot = SlotName::parse("baseline").expect("baseline slot");

    // 1. Legacy cold session opened with ONLY `workspace` (no `baseline` slot) and a deleted program name
    //    `bloomery.sandbox.test_screen` that does not exist in `deployed.programs`.
    let mut open_batch = Batch::new();
    let ws = workspace(&mut open_batch, &[("notes.txt", "before")]);
    let mut legacy_builder =
        SessionBuilder::acp(session_id("legacy"), Agent::ToolsRefresh.session_profile(), Str::empty());
    let _ws_slot = legacy_builder.slot(workspace_slot(), ws).expect("workspace slot");
    let mut legacy_opened = legacy_builder.build();
    legacy_opened.tools.push(ToolOffer {
        tool_name: tool("test_screen"),
        description: None,
        program: ProgramRef { bundle: deployed.programs, name: ProgramName::new("bloomery.sandbox.test_screen") },
        input_bindings: BTreeMap::new(),
        output_binding: None,
    });
    open_batch.event(&legacy_opened, Cause::Seed)?;
    commit(&mut harness, &open_batch)?;

    // Upgrade batch: backfill `baseline` via `SessionSlotsAdded`, then replace deleted `test_screen` with `edit_file`
    // + `diff_trees` (which binds `baseline` and `workspace`).
    let mut upgrade_batch = Batch::new();
    let base_tree = workspace(&mut upgrade_batch, &[("notes.txt", "base")]);
    upgrade_batch.event(
        &SessionSlotsAdded {
            session: session_id("legacy"),
            slots: BTreeMap::from([(baseline_slot.clone(), SlotDecl::Filled(base_tree.erase()))]),
        },
        Cause::Seed,
    )?;
    let mut upgraded_builder =
        SessionBuilder::acp(session_id("legacy"), Agent::ToolsRefresh.session_profile(), Str::empty());
    let up_ws = upgraded_builder.empty_slot::<Tree>(workspace_slot()).expect("workspace slot");
    let up_base = upgraded_builder.empty_slot::<Tree>(baseline_slot.clone()).expect("baseline slot");
    upgraded_builder
        .offer::<EditFile>(tool("edit_file"), deployed.programs)
        .expect("offer edit_file")
        .bind_input(field!(EditFileInput::tree), &up_ws)
        .expect("bind edit_file input")
        .bind_output(field!(EditFileOutput::new_tree), &up_ws)
        .expect("bind edit_file output");
    upgraded_builder
        .offer::<ReadFile>(tool("read_baseline"), deployed.programs)
        .expect("offer read_baseline")
        .bind_input(field!(ReadFileInput::tree), &up_base)
        .expect("bind read_baseline tree");
    let upgraded_tools = upgraded_builder.build().tools;
    upgrade_batch
        .event(&SessionToolsUpdated { session: session_id("legacy"), tools: upgraded_tools.clone() }, Cause::Seed)?;
    commit(&mut harness, &upgrade_batch)?;

    // Prompting the recovered legacy session must succeed cleanly with zero `SessionFaulted`.
    record(&mut harness, &prompt("legacy", "refresh", Vec::new()), Cause::Seed)?;
    let entries = completed(&mut harness, "legacy", 1)?;
    assert_eq!(
        of_session::<SessionFaulted>(&entries, "legacy", |faulted| &faulted.session).len(),
        0,
        "recovered legacy session must not fault on prompt"
    );
    let (_, _, turn) = only(completions(&entries, "legacy"));
    let text = turn.assistant_text.as_str();
    assert!(
        text.contains(r#"tools=["edit_file", "read_baseline"]"#),
        "recovered session must offer both edit_file and slot-backfilled read_baseline: {text}"
    );
    assert!(text.contains("edit_ok=true"), "edit_file must succeed on recovered legacy session: {text}");
    assert_eq!(file_text(&mut harness, final_workspace(&turn), "notes.txt")?, "rewritten");

    // 2. Live worker path: session already running Turn 1 with `read_file` on `workspace` only receives live
    //    `SessionSlotsAdded` (adding `baseline`) + `SessionToolsUpdated` (adding `diff_trees` + `edit_file`).
    let mut live_batch = Batch::new();
    let live_ws = workspace(&mut live_batch, &[("notes.txt", "before")]);
    let mut live_builder =
        SessionBuilder::acp(session_id("live-slot"), Agent::ToolsRefresh.session_profile(), Str::empty());
    let live_ws_slot = live_builder.slot(workspace_slot(), live_ws).expect("workspace slot");
    live_builder
        .offer::<ReadFile>(tool("read_file"), deployed.programs)
        .expect("offer read_file")
        .bind_input(field!(ReadFileInput::tree), &live_ws_slot)
        .expect("bind read_file");
    live_batch.event(&live_builder.build(), Cause::Seed)?;
    commit(&mut harness, &live_batch)?;

    record(&mut harness, &prompt("live-slot", "initial", Vec::new()), Cause::Seed)?;
    let _ = completed(&mut harness, "live-slot", 1)?;

    let mut live_upgrade = Batch::new();
    let live_base = workspace(&mut live_upgrade, &[("notes.txt", "base")]);
    live_upgrade.event(
        &SessionSlotsAdded {
            session: session_id("live-slot"),
            slots: BTreeMap::from([(baseline_slot, SlotDecl::Filled(live_base.erase()))]),
        },
        Cause::Seed,
    )?;
    live_upgrade
        .event(&SessionToolsUpdated { session: session_id("live-slot"), tools: upgraded_tools }, Cause::Seed)?;
    commit(&mut harness, &live_upgrade)?;

    record(&mut harness, &prompt("live-slot", "refresh", Vec::new()), Cause::Seed)?;
    let live_entries = completed(&mut harness, "live-slot", 2)?;
    assert_eq!(
        of_session::<SessionFaulted>(&live_entries, "live-slot", |faulted| &faulted.session).len(),
        0,
        "live worker must fold ApplySessionSlots before validating ApplySessionTools"
    );
    let live_turns = completions(&live_entries, "live-slot");
    let live_text = live_turns[1].2.assistant_text.as_str();
    assert!(
        live_text.contains(r#"tools=["edit_file", "read_baseline"]"#),
        "live worker must expose both edit_file and read_baseline after slot backfill: {live_text}"
    );
    assert!(live_text.contains("edit_ok=true"), "live worker edit_file must succeed: {live_text}");

    Ok(())
}

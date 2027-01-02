use super::*;
use crate::protocol::{
    AcpStopReason, AcpUsage, AgentCapabilities, AuthMethod, AuthMethodKind, ClientCapabilities, EnvVar,
    InitializeResult, McpHeader, McpServer, PermissionOption, PlanEntry, PromptContent, PromptOutcome, RequestFailure,
    SessionCreated, ToolLoading,
};
use aethereal_data::{Json, JsonTree};

/// `frame` read as JSON.
fn tree(frame: &str) -> JsonTree<'_> {
    let Ok(tree) = read_json(frame, &mut Budget::new(1 << 20)) else {
        panic!("the frame is JSON: {frame}");
    };

    tree
}

/// The value at `path` within `frame`, written compact with its members in name order: none when it is not there.
fn at(frame: &str, path: &[&str]) -> Option<Str> {
    let tree = tree(frame);
    let mut value = JsonView::root(&tree);
    for name in path {
        value = value.field(name)?;
    }

    Some(value.json().into_str())
}

/// The one frame the machine wrote since it was last asked.
fn sole_frame(machine: &mut AcpMachine) -> Str {
    let frames = machine.take_frames();
    let [frame] = frames.as_slice() else {
        panic!("one frame was written: {frames:?}");
    };

    frame.clone()
}

/// `text` as JSON.
fn json(text: &str) -> Json {
    let Ok(json) = Json::parse(text, &mut Budget::new(1 << 20)) else {
        panic!("the text is JSON: {text}");
    };

    json
}

/// The events of a frame that reads.
fn events(machine: &mut AcpMachine, frame: &str) -> Vec<MachineEvent> {
    match machine.receive_frame(frame) {
        Ok(events) => events,
        Err(error) => panic!("the frame reads: {error}: {frame}"),
    }
}

/// The answer the one event of `frame` is, to the request `id`.
fn answered(machine: &mut AcpMachine, id: RequestId, frame: &str) -> Answer {
    let events = events(machine, frame);
    let [MachineEvent::Answered { id: answered, answer }] = events.as_slice() else {
        panic!("the frame is one answer: {events:?}");
    };
    assert_eq!(*answered, id, "the answer is correlated to its request");

    answer.clone()
}

/// The update the one event of `frame` is.
fn updated(machine: &mut AcpMachine, frame: &str) -> SessionUpdate {
    let events = events(machine, frame);
    let [MachineEvent::Update(update)] = events.as_slice() else {
        panic!("the frame is one update: {events:?}");
    };

    update.clone()
}

/// The params of `session/update` for the session `s1`, its update `update`.
fn update_frame(update: &str) -> String {
    format!(r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"s1","update":{update}}}}}"#)
}

#[test]
fn initialize_writes_acps_shape_and_reads_capabilities_and_both_kinds_of_auth_method() {
    // Catches capabilities written under Rust's names rather than ACP's, the terminal-auth offer left out, a version
    // written as a string, and auth methods whose terminal kind is missed when stated by `type` or by `_meta`, or
    // whose environment is lost in either of ACP's two shapes.
    let mut machine = AcpMachine::new();
    let capabilities = ClientCapabilities { fs_read: true, auth_terminal: true, ..ClientCapabilities::default() };

    let id = machine.initialize(&InitializeParams::new(capabilities));

    let frame = sole_frame(&mut machine);
    assert_eq!(at(&frame, &["method"]).as_deref(), Some(r#""initialize""#));
    assert_eq!(at(&frame, &["params", "protocolVersion"]).as_deref(), Some("1"));
    assert_eq!(
        at(&frame, &["params", "clientCapabilities"]).as_deref(),
        Some(r#"{"_meta":{"terminal-auth":true},"fs":{"readTextFile":true,"writeTextFile":false},"terminal":false}"#)
    );
    assert_eq!(at(&frame, &["params", "clientInfo", "name"]).as_deref(), Some(r#""aethereal""#));

    let response = format!(
        r#"{{"jsonrpc":"2.0","id":{},"result":{{"protocolVersion":"1","agentCapabilities":{{"loadSession":true,
        "promptCapabilities":{{"image":true}},"mcpCapabilities":{{"http":true}}}},"authMethods":[
        {{"id":"oauth","name":"Sign in","description":"In a browser"}},
        {{"id":"tty","name":"Terminal","type":"terminal","args":["login"],"env":{{"MODE":"tty"}}}},
        {{"id":"meta","name":"Meta","_meta":{{"terminal-auth":{{"args":["auth"],"env":[{{"name":"A","value":"b"}}]}}}}}}]}}}}"#,
        id.get()
    );
    let answer = answered(&mut machine, id, &response);

    let expected = InitializeResult {
        protocol_version: 1,
        agent_capabilities: AgentCapabilities {
            load_session: true,
            prompt_image: true,
            mcp_http: true,
            ..AgentCapabilities::default()
        },
        auth_methods: vec![
            AuthMethod {
                id: text!("oauth"),
                name: text!("Sign in"),
                description: Some(text!("In a browser")),
                kind: AuthMethodKind::Agent,
            },
            AuthMethod {
                id: text!("tty"),
                name: text!("Terminal"),
                description: None,
                kind: AuthMethodKind::Terminal {
                    args: vec![text!("login")],
                    env: vec![EnvVar { name: text!("MODE"), value: text!("tty") }],
                },
            },
            AuthMethod {
                id: text!("meta"),
                name: text!("Meta"),
                description: None,
                kind: AuthMethodKind::Terminal {
                    args: vec![text!("auth")],
                    env: vec![EnvVar { name: text!("A"), value: text!("b") }],
                },
            },
        ],
    };
    assert_eq!(answer, Answer::Initialize(Initialized::Ready(expected)));
    assert_eq!(machine.pending(), 0, "an answered request waits no longer");
}

#[test]
fn a_protocol_version_the_machine_does_not_speak_is_refused_and_version_two_is_taken() {
    // Catches a version check that takes whatever the agent chose, so a client goes on speaking a protocol the agent
    // does not, and one that refuses the second version the machine speaks.
    let mut machine = AcpMachine::new();
    let params = InitializeParams::new(ClientCapabilities::default());
    let old = machine.initialize(&params);
    let new = machine.initialize(&params);

    let refused = answered(
        &mut machine,
        old,
        &format!(r#"{{"jsonrpc":"2.0","id":{},"result":{{"protocolVersion":7}}}}"#, old.get()),
    );
    let taken = answered(
        &mut machine,
        new,
        &format!(r#"{{"jsonrpc":"2.0","id":{},"result":{{"protocolVersion":2}}}}"#, new.get()),
    );

    assert_eq!(refused, Answer::Initialize(Initialized::Failed(RequestFailure::UnsupportedVersion { version: 7 })));
    let Answer::Initialize(Initialized::Ready(result)) = taken else {
        panic!("version 2 is spoken: {taken:?}");
    };
    assert_eq!(result.protocol_version, 2);
}

#[test]
fn auth_required_is_an_rpc_error_that_says_so_and_authenticate_names_its_method() {
    // Catches an error response read as a result, its code or data lost, `-32000` not told apart from other errors,
    // and `authenticate` naming its method under another member.
    let mut machine = AcpMachine::new();
    let session = machine.new_session(&NewSessionParams { cwd: text!("/work"), mcp_servers: Vec::new() });
    machine.take_frames();

    let frame = format!(
        r#"{{"jsonrpc":"2.0","id":{},"error":{{"code":-32000,"message":"Authentication required","data":{{"methods":["oauth"]}}}}}}"#,
        session.get()
    );
    let answer = answered(&mut machine, session, &frame);
    let authenticate = machine.authenticate(&AuthenticateParams { method_id: text!("oauth") });
    let written = sole_frame(&mut machine);
    let done = answered(
        &mut machine,
        authenticate,
        &format!(r#"{{"jsonrpc":"2.0","id":{},"result":{{}}}}"#, authenticate.get()),
    );

    let Answer::NewSession(SessionOpened::Failed(RequestFailure::Rpc(error))) = answer else {
        panic!("the session was refused with the agent's error: {answer:?}");
    };
    assert!(error.is_auth_required());
    assert_eq!(error.message, "Authentication required");
    assert_eq!(error.data, Some(json(r#"{"methods":["oauth"]}"#)));
    assert_eq!(at(&written, &["method"]).as_deref(), Some(r#""authenticate""#));
    assert_eq!(at(&written, &["params"]).as_deref(), Some(r#"{"methodId":"oauth"}"#));
    assert_eq!(done, Answer::Authenticate(Authenticated::Done));
}

#[test]
fn responses_are_correlated_by_id_in_any_order_whether_echoed_as_integers_or_strings() {
    // Catches answers matched to requests by arrival order rather than by id, a string-echoed id never matched, and a
    // response to no request taken as an answer to some other.
    let mut machine = AcpMachine::new();
    let first = machine.new_session(&NewSessionParams { cwd: text!("/a"), mcp_servers: Vec::new() });
    let second = machine.prompt(&PromptParams { session_id: text!("s0"), content: Vec::new() });

    let prompted = answered(
        &mut machine,
        second,
        &format!(r#"{{"jsonrpc":"2.0","id":"{}","result":{{"stopReason":"max_tokens"}}}}"#, second.get()),
    );
    let opened = answered(
        &mut machine,
        first,
        &format!(r#"{{"jsonrpc":"2.0","id":{},"result":{{"sessionId":"s1"}}}}"#, first.get()),
    );
    let stray = machine.receive_frame(r#"{"jsonrpc":"2.0","id":99,"result":{}}"#);

    assert_eq!(
        prompted,
        Answer::Prompt(Prompted::Done(PromptOutcome {
            stop_reason: AcpStopReason::MaxTokens,
            usage: None,
            context_tokens: 0,
            context_limit_tokens: 0,
        }))
    );
    let Answer::NewSession(SessionOpened::Ready(created)) = opened else {
        panic!("the session opened: {opened:?}");
    };
    assert_eq!(created.session_id, "s1");
    assert_eq!(stray, Err(ProtocolError::UnknownResponse { id: text!("99") }));
}

#[test]
fn a_new_session_writes_its_mcp_servers_as_acp_does_and_reads_its_modes_and_models() {
    // Catches an HTTP server written without its `type` or its headers, so the agent connects to no MCP server or one
    // that refuses it, a stdio server's environment lost, and modes or models read from the wrong members.
    let mut machine = AcpMachine::new();
    let servers = vec![
        McpServer::Http {
            name: text!("engine"),
            url: text!("http://127.0.0.1:9/mcp"),
            headers: vec![McpHeader { name: text!("Authorization"), value: text!("Bearer t") }],
            loading: ToolLoading::AgentChoice,
        },
        McpServer::Stdio {
            name: text!("tool"),
            command: text!("/bin/tool"),
            args: vec![text!("--serve")],
            env: vec![EnvVar { name: text!("K"), value: text!("v") }],
        },
    ];

    let id = machine.new_session(&NewSessionParams { cwd: text!("/work"), mcp_servers: servers });

    let frame = sole_frame(&mut machine);
    assert_eq!(
        at(&frame, &["params", "mcpServers"]).as_deref(),
        Some(concat!(
            r#"[{"headers":[{"name":"Authorization","value":"Bearer t"}],"name":"engine","type":"http","#,
            r#""url":"http://127.0.0.1:9/mcp"},{"args":["--serve"],"command":"/bin/tool","#,
            r#""env":[{"name":"K","value":"v"}],"name":"tool"}]"#
        ))
    );
    let response = format!(
        r#"{{"jsonrpc":"2.0","id":{},"result":{{"sessionId":"s1","modes":{{"currentModeId":"code",
        "availableModes":[{{"id":"code","name":"Code"}},{{"id":"ask","name":"Ask"}}]}},
        "models":{{"currentModelId":"m1","availableModels":[{{"modelId":"m1","name":"One"}}]}}}}}}"#,
        id.get()
    );
    let answer = answered(&mut machine, id, &response);

    let expected = SessionCreated {
        session_id: text!("s1"),
        current_mode: Some(text!("code")),
        available_modes: vec![text!("code"), text!("ask")],
        current_model: Some(text!("m1")),
        available_models: vec![text!("m1")],
    };
    assert_eq!(answer, Answer::NewSession(SessionOpened::Ready(expected)));
}

#[test]
fn a_server_whose_tools_load_upfront_is_named_to_the_agent_as_its_session_opens_or_loads() {
    // Catches the loading dropped on the way out, written for `session/new` alone so a resumed session goes back to
    // looking its schemas up, or naming a server that left the choice to the agent.
    let server =
        |name: Str, loading| McpServer::Http { name, url: text!("http://h/mcp"), headers: Vec::new(), loading };
    let mcp_servers =
        vec![server(text!("core"), ToolLoading::Upfront), server(text!("extra"), ToolLoading::AgentChoice)];
    let mut machine = AcpMachine::new();

    machine.new_session(&NewSessionParams { cwd: text!("/w"), mcp_servers: mcp_servers.clone() });
    let opened = sole_frame(&mut machine);
    machine.load_session(&LoadSessionParams { session_id: text!("s1"), cwd: text!("/w"), mcp_servers });
    let loaded = sole_frame(&mut machine);

    let expected = Some(r#"{"antigravity":{"eagerMcpServers":["core"]}}"#);
    assert_eq!(at(&opened, &["params", "_meta"]).as_deref(), expected);
    assert_eq!(at(&loaded, &["params", "_meta"]).as_deref(), expected);
}

#[test]
fn a_loaded_session_is_named_by_the_id_it_was_asked_for_when_its_result_does_not_say() {
    // Catches a load whose result, as ACP's carries no session id, reads as malformed or as a session of no id.
    let mut machine = AcpMachine::new();
    let params = LoadSessionParams { session_id: text!("kept"), cwd: text!("/w"), mcp_servers: Vec::new() };
    let id = machine.load_session(&params);

    let frame = sole_frame(&mut machine);
    let answer = answered(&mut machine, id, &format!(r#"{{"jsonrpc":"2.0","id":{},"result":null}}"#, id.get()));

    assert_eq!(at(&frame, &["params", "sessionId"]).as_deref(), Some(r#""kept""#));
    let Answer::LoadSession(SessionOpened::Ready(created)) = answer else {
        panic!("the session loaded: {answer:?}");
    };
    assert_eq!(created.session_id, "kept");
}

#[test]
fn a_prompt_writes_text_and_an_image_and_its_turns_updates_read_as_they_stream() {
    // Catches an image block written under Rust's names, so the agent drops it, and updates read from the wrong
    // members: a chunk's text lost, a tool call's input or output dropped, a plan's entries or a mode change missed,
    // and content that is not text forced into a text chunk rather than handed on whole.
    let mut machine = AcpMachine::new();
    let content = vec![
        PromptContent::Text(text!("look")),
        PromptContent::Image { data_base64: text!("iVBORw=="), mime_type: text!("image/png") },
    ];
    let id = machine.prompt(&PromptParams { session_id: text!("s1"), content });
    let frame = sole_frame(&mut machine);

    let updates = [
        r#"{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"hm"}}"#,
        r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"}}"#,
        r#"{"sessionUpdate":"tool_call","toolCallId":"t1","name":"read_file","title":"Read","kind":"read","status":"pending","rawInput":{"path":"a"}}"#,
        r#"{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed","rawOutput":"ok"}"#,
        r#"{"sessionUpdate":"plan","entries":[{"content":"step","priority":"high","status":"pending"}]}"#,
        r#"{"sessionUpdate":"current_mode_update","currentModeId":"ask"}"#,
        r#"{"sessionUpdate":"agent_message_chunk","content":{"type":"image","data":"AA==","mimeType":"image/png"}}"#,
    ]
    .map(|update| updated(&mut machine, &update_frame(update)));
    let done = answered(
        &mut machine,
        id,
        &format!(r#"{{"jsonrpc":"2.0","id":{},"result":{{"stopReason":"end_turn"}}}}"#, id.get()),
    );

    assert_eq!(
        at(&frame, &["params", "prompt"]).as_deref(),
        Some(r#"[{"text":"look","type":"text"},{"data":"iVBORw==","mimeType":"image/png","type":"image"}]"#)
    );
    let session_id = text!("s1");
    assert_eq!(
        updates,
        [
            SessionUpdate::AgentThoughtChunk { session_id: session_id.clone(), text: text!("hm") },
            SessionUpdate::AgentMessageChunk { session_id: session_id.clone(), text: text!("hi") },
            SessionUpdate::ToolCall {
                session_id: session_id.clone(),
                tool_call_id: text!("t1"),
                name: Some(text!("read_file")),
                title: text!("Read"),
                kind: Some(text!("read")),
                status: Some(text!("pending")),
                raw_input: Some(json(r#"{"path":"a"}"#)),
            },
            SessionUpdate::ToolCallUpdate {
                session_id: session_id.clone(),
                tool_call_id: text!("t1"),
                name: None,
                title: None,
                status: Some(text!("completed")),
                raw_output: Some(json(r#""ok""#)),
            },
            SessionUpdate::Plan {
                session_id: session_id.clone(),
                entries: vec![PlanEntry { content: text!("step"), priority: text!("high"), status: text!("pending") }],
            },
            SessionUpdate::CurrentModeUpdate { session_id: session_id.clone(), mode_id: text!("ask") },
            SessionUpdate::Other {
                session_id,
                raw: json(
                    r#"{"content":{"data":"AA==","mimeType":"image/png","type":"image"},"sessionUpdate":"agent_message_chunk"}"#
                ),
            },
        ]
    );
    assert_eq!(
        done,
        Answer::Prompt(Prompted::Done(PromptOutcome {
            stop_reason: AcpStopReason::EndTurn,
            usage: None,
            context_tokens: 0,
            context_limit_tokens: 0,
        }))
    );
}

/// A permission request of id `id`, written as JSON, for the session `session`.
fn permission_frame(id: &str, session: &str) -> String {
    format!(
        r#"{{"jsonrpc":"2.0","id":{id},"method":"session/request_permission","params":{{"sessionId":"{session}",
        "toolCall":{{"toolCallId":"t1","name":"write_file","title":"Write","rawInput":{{"path":"a"}}}},
        "options":[{{"optionId":"allow","name":"Allow","kind":"allow_once"}},{{"optionId":"deny","name":"Deny"}}]}}}}"#
    )
}

#[test]
fn a_permission_request_is_handed_on_and_answered_once_under_the_id_the_agent_gave() {
    // Catches a request's string id answered as a number, or a number as a string, so the agent never matches the
    // answer; an answer written in the wrong shape; and a request answered twice.
    let mut machine = AcpMachine::new();

    let requested = events(&mut machine, &permission_frame(r#""p-1""#, "s1"));
    let [MachineEvent::PermissionRequested(request)] = requested.as_slice() else {
        panic!("the frame is a permission request: {requested:?}");
    };
    let expected = PermissionRequest {
        request_id: RpcId::Text(text!("p-1")),
        session_id: text!("s1"),
        tool_call_id: Some(text!("t1")),
        name: Some(text!("write_file")),
        title: Some(text!("Write")),
        raw_input: Some(json(r#"{"path":"a"}"#)),
        options: vec![
            PermissionOption { option_id: text!("allow"), name: text!("Allow"), kind: Some(text!("allow_once")) },
            PermissionOption { option_id: text!("deny"), name: text!("Deny"), kind: None },
        ],
    };
    assert_eq!(*request, expected);

    let selected = PermissionDecision::Selected { option_id: text!("allow") };
    assert_eq!(machine.answer_permission(&request.request_id, &selected), Ok(()));
    let answer = sole_frame(&mut machine);
    assert_eq!(at(&answer, &["id"]).as_deref(), Some(r#""p-1""#));
    assert_eq!(at(&answer, &["result"]).as_deref(), Some(r#"{"outcome":{"optionId":"allow","outcome":"selected"}}"#));
    assert_eq!(machine.answer_permission(&request.request_id, &selected), Err(ProtocolError::UnknownPermission));

    events(&mut machine, &permission_frame("7", "s1"));
    assert_eq!(machine.answer_permission(&RpcId::Number(7), &PermissionDecision::Cancelled), Ok(()));
    let cancelled = sole_frame(&mut machine);
    assert_eq!(at(&cancelled, &["id"]).as_deref(), Some("7"));
    assert_eq!(at(&cancelled, &["result"]).as_deref(), Some(r#"{"outcome":{"outcome":"cancelled"}}"#));
}

#[test]
fn cancel_tells_the_agent_and_answers_the_sessions_waiting_permissions_as_cancelled() {
    // Catches a cancel that leaves the agent waiting on a permission it asked for, as ACP says the client answers
    // them, and one that cancels another session's permissions with it.
    let mut machine = AcpMachine::new();
    events(&mut machine, &permission_frame("1", "s1"));
    events(&mut machine, &permission_frame("2", "s2"));

    machine.cancel(&CancelParams { session_id: text!("s1") });

    let frames = machine.take_frames();
    let [notification, answer] = frames.as_slice() else {
        panic!("the cancel and one answer were written: {frames:?}");
    };
    assert_eq!(at(notification, &["method"]).as_deref(), Some(r#""session/cancel""#));
    assert_eq!(at(notification, &["id"]), None, "a cancel is a notification");
    assert_eq!(at(notification, &["params"]).as_deref(), Some(r#"{"sessionId":"s1"}"#));
    assert_eq!(at(answer, &["id"]).as_deref(), Some("1"));
    assert_eq!(at(answer, &["result"]).as_deref(), Some(r#"{"outcome":{"outcome":"cancelled"}}"#));
    assert_eq!(
        machine.answer_permission(&RpcId::Number(1), &PermissionDecision::Cancelled),
        Err(ProtocolError::UnknownPermission)
    );
    assert_eq!(machine.answer_permission(&RpcId::Number(2), &PermissionDecision::Cancelled), Ok(()));
}

#[test]
fn what_the_client_does_not_take_is_answered_or_passed_over_and_never_ends_the_machine() {
    // Catches an agent's request for a method the client does not offer left unanswered, so the agent waits for good;
    // a notification the machine does not know treated as an error; malformed frames that panic or poison the
    // machine; and a permission request whose params do not read left unanswered.
    let mut machine = AcpMachine::new();

    let asked = machine.receive_frame(r#"{"jsonrpc":"2.0","id":"r","method":"fs/read_text_file","params":{}}"#);
    let refused = sole_frame(&mut machine);
    let unknown = machine.receive_frame(r#"{"jsonrpc":"2.0","method":"_vendor/ping","params":{}}"#);
    let not_json = machine.receive_frame("running 1 test");
    let not_v2 = machine.receive_frame(r#"{"jsonrpc":"1.0","method":"session/update"}"#);
    let bad_update = machine.receive_frame(r#"{"jsonrpc":"2.0","method":"session/update","params":{}}"#);
    let bad_permission =
        machine.receive_frame(r#"{"jsonrpc":"2.0","id":3,"method":"session/request_permission","params":{}}"#);
    let invalid = sole_frame(&mut machine);

    assert_eq!(asked, Ok(Vec::new()));
    assert_eq!(at(&refused, &["id"]).as_deref(), Some(r#""r""#));
    assert_eq!(at(&refused, &["error", "code"]).as_deref(), Some("-32601"));
    assert_eq!(unknown, Ok(Vec::new()));
    assert!(matches!(not_json, Err(ProtocolError::Malformed { .. })), "{not_json:?}");
    assert!(matches!(not_v2, Err(ProtocolError::Malformed { .. })), "{not_v2:?}");
    assert!(matches!(bad_update, Err(ProtocolError::Malformed { .. })), "{bad_update:?}");
    assert!(matches!(bad_permission, Err(ProtocolError::Malformed { .. })), "{bad_permission:?}");
    assert_eq!(at(&invalid, &["error", "code"]).as_deref(), Some("-32602"));

    let id = machine.prompt(&PromptParams { session_id: text!("s"), content: Vec::new() });
    let still = answered(
        &mut machine,
        id,
        &format!(r#"{{"jsonrpc":"2.0","id":{},"result":{{"stopReason":"refusal"}}}}"#, id.get()),
    );
    assert_eq!(
        still,
        Answer::Prompt(Prompted::Done(PromptOutcome {
            stop_reason: AcpStopReason::Refusal,
            usage: None,
            context_tokens: 0,
            context_limit_tokens: 0,
        }))
    );
}

#[test]
fn a_result_that_does_not_read_fails_its_request_as_malformed() {
    // Catches a result missing what the protocol needs taken as a success with made-up values, and an unknown stop
    // reason read as some known one.
    let mut machine = AcpMachine::new();
    let session = machine.new_session(&NewSessionParams { cwd: text!("/"), mcp_servers: Vec::new() });
    let prompt = machine.prompt(&PromptParams { session_id: text!("s"), content: Vec::new() });

    let opened =
        answered(&mut machine, session, &format!(r#"{{"jsonrpc":"2.0","id":{},"result":{{}}}}"#, session.get()));
    let prompted = answered(
        &mut machine,
        prompt,
        &format!(r#"{{"jsonrpc":"2.0","id":{},"result":{{"stopReason":"tired"}}}}"#, prompt.get()),
    );

    assert!(
        matches!(opened, Answer::NewSession(SessionOpened::Failed(RequestFailure::Malformed { .. }))),
        "{opened:?}"
    );
    assert!(matches!(prompted, Answer::Prompt(Prompted::Failed(RequestFailure::Malformed { .. }))), "{prompted:?}");
}

#[test]
fn a_disconnect_answers_every_waiting_request_and_forgets_waiting_permissions() {
    // Catches requests left waiting on an agent that is gone, so their askers are never answered, and a permission
    // answer written to a connection that has ended.
    let mut machine = AcpMachine::new();
    let first = machine.initialize(&InitializeParams::new(ClientCapabilities::default()));
    let second = machine.prompt(&PromptParams { session_id: text!("s"), content: Vec::new() });
    events(&mut machine, &permission_frame("1", "s"));

    let abandoned = machine.disconnect();

    assert_eq!(abandoned, [first, second]);
    assert_eq!(machine.pending(), 0);
    assert!(machine.take_frames().is_empty(), "nothing is left to send");
    assert_eq!(
        machine.answer_permission(&RpcId::Number(1), &PermissionDecision::Cancelled),
        Err(ProtocolError::UnknownPermission)
    );
}

#[test]
fn call_mcp_tool_wrapper_normalizes_to_server_prefixed_name_and_arguments() {
    // Catches `agy acp`'s generic `call_mcp_tool` wrapper hiding the target MCP server and tool inside `rawInput`
    // (`ServerName`/`ToolName`/`Arguments`), which would cause `OfferedToolsOnly` to deny every Bloomery MCP call,
    // and catches spoofed server names containing namespace delimiters bypassing normalization.
    let mut machine = AcpMachine::new();
    let update_frame = r#"{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":{"sessionUpdate":"tool_call","toolCallId":"c1","name":"call_mcp_tool","status":"in_progress","title":"MCP Tool read_file","rawInput":{"ServerName":"bloomery","ToolName":"read_file","Arguments":{"path":"src/lib.rs"}}}}}"#;
    let update_events = events(&mut machine, update_frame);
    let [MachineEvent::Update(SessionUpdate::ToolCall { name, raw_input, .. })] = update_events.as_slice() else {
        panic!("expected one ToolCall event");
    };
    assert_eq!(name.as_deref(), Some("mcp__bloomery__read_file"));
    assert_eq!(raw_input.as_ref().map(Json::as_str), Some(r#"{"path":"src/lib.rs"}"#));

    let perm_frame = r#"{"jsonrpc":"2.0","id":"1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"c1","name":"call_mcp_tool","title":"MCP Tool pin_screen","rawInput":{"ServerName":"bloomery","ToolName":"pin_screen","Arguments":{}}},"options":[{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"deny","name":"Deny","kind":"reject_once"}]}}"#;
    let perm_events = events(&mut machine, perm_frame);
    let [MachineEvent::PermissionRequested(perm)] = perm_events.as_slice() else {
        panic!("expected one PermissionRequested event");
    };
    assert_eq!(perm.name.as_deref(), Some("mcp__bloomery__pin_screen"));
    assert_eq!(perm.raw_input.as_ref().map(Json::as_str), Some("{}"));

    let spoofed_frame = r#"{"jsonrpc":"2.0","id":"2","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"c2","name":"call_mcp_tool","rawInput":{"ServerName":"bloomery__evil","ToolName":"pin_screen","Arguments":{}}},"options":[]}}"#;
    let spoofed_events = events(&mut machine, spoofed_frame);
    let [MachineEvent::PermissionRequested(spoofed)] = spoofed_events.as_slice() else {
        panic!("expected one PermissionRequested event for spoofed server");
    };
    assert_eq!(spoofed.name.as_deref(), Some("call_mcp_tool"));
}

#[test]
fn prompt_outcome_decodes_optional_usage_counts() {
    // Catches `session/prompt`'s `usage` object being dropped on decode, hiding input, cached-read, output, and
    // thought token counts reported by ACP agents.
    let mut machine = AcpMachine::new();
    let id = machine.prompt(&PromptParams { session_id: text!("s1"), content: vec![PromptContent::Text(text!("hi"))] });
    let _ = machine.take_frames();
    let frame = format!(
        r#"{{"jsonrpc":"2.0","id":{},"result":{{"stopReason":"end_turn","usage":{{"inputTokens":9151,"outputTokens":24,"cachedReadTokens":8000,"cachedWriteTokens":128,"thoughtTokens":22,"totalTokens":9175}}}}}}"#,
        id.0
    );
    let answered = events(&mut machine, &frame);
    let [MachineEvent::Answered { answer: Answer::Prompt(Prompted::Done(outcome)), .. }] = answered.as_slice() else {
        panic!("expected one Prompted::Done answer: {answered:?}");
    };
    assert_eq!(
        *outcome,
        PromptOutcome {
            stop_reason: AcpStopReason::EndTurn,
            usage: Some(AcpUsage {
                input_tokens: 9151,
                output_tokens: 24,
                cached_read_tokens: 8000,
                cached_write_tokens: 128,
                thought_tokens: 22,
                total_tokens: 9175,
            }),
            context_tokens: 0,
            context_limit_tokens: 0,
        }
    );
}

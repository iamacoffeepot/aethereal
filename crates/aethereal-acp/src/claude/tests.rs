//! Unit tests for Claude CLI `stream-json` CLI argument building, MCP config encoding, and sans-I/O protocol machine.

use super::args::{ClaudeSessionTarget, build_cli_args, build_mcp_config_json, fallback_session_uuid, format_uuid_v4};
use super::{ClaudeMachine, PERMISSION_ALLOW_ONCE, PERMISSION_REJECT_ONCE, claude_capabilities};
use crate::machine::{Answer, MachineEvent, PROTOCOL_VERSION, ProtocolError};
use crate::protocol::{
    AUTH_REQUIRED, AcpStopReason, AcpUsage, AuthMethodKind, ConfigOptionSet, EnvVar, Initialized, McpHeader, McpServer,
    PermissionDecision, PromptContent, PromptOutcome, PromptParams, Prompted, RequestFailure, RpcId, SessionOpened,
    SessionUpdate, SetSessionConfigOptionParams, ToolLoading,
};
use aethereal_data::{Budget, JsonView, Str, read_json, text};

#[test]
fn mcp_config_encodes_http_bearer_headers_and_stdio_servers() {
    // Catches malformed `--mcp-config` JSON or dropped Authorization Bearer headers, which would prevent Claude from
    // authenticating to Bloomery's scoped loopback MCP server.
    let servers = vec![
        McpServer::Http {
            name: text!("bloomery"),
            url: text!("http://127.0.0.1:43210/mcp"),
            headers: vec![McpHeader { name: text!("Authorization"), value: text!("Bearer secret123") }],
            loading: ToolLoading::Upfront,
        },
        McpServer::Stdio {
            name: text!("local"),
            command: text!("my-mcp"),
            args: vec![text!("--serve")],
            env: vec![EnvVar { name: text!("MODE"), value: text!("strict") }],
        },
    ];

    let json = build_mcp_config_json(&servers);
    let tree = read_json(json.as_str(), &mut Budget::for_json(json.as_str())).expect("valid mcp config json");
    let root = JsonView::root(&tree);
    let bloomery = root.field("mcpServers").and_then(|m| m.field("bloomery")).expect("bloomery server entry");
    assert_eq!(bloomery.field("type").and_then(|v| v.text()), Some("http"));
    assert_eq!(bloomery.field("url").and_then(|v| v.text()), Some("http://127.0.0.1:43210/mcp"));
    assert_eq!(
        bloomery.field("headers").and_then(|h| h.field("Authorization")).and_then(|v| v.text()),
        Some("Bearer secret123")
    );

    let local = root.field("mcpServers").and_then(|m| m.field("local")).expect("local stdio entry");
    assert_eq!(local.field("type").and_then(|v| v.text()), Some("stdio"));
    assert_eq!(local.field("command").and_then(|v| v.text()), Some("my-mcp"));
    assert_eq!(local.field("env").and_then(|e| e.field("MODE")).and_then(|v| v.text()), Some("strict"));
}

#[test]
fn cli_args_include_stream_json_strict_mcp_and_target_flags_without_duplicating_profile_flags() {
    // Catches duplicate `-p`/`--tools` flags or missing `--resume` / `--session-id` / `--strict-mcp-config` flags.
    let base = vec![text!("--tools"), text!(""), text!("--model"), text!("sonnet"), text!("--effort"), text!("high")];
    let servers = vec![McpServer::Http {
        name: text!("bloomery"),
        url: text!("http://127.0.0.1:9999/mcp"),
        headers: Vec::new(),
        loading: ToolLoading::Upfront,
    }];

    let new_args = build_cli_args(&base, &ClaudeSessionTarget::New { session_id: text!("uuid-new") }, &servers);
    assert!(new_args.contains(&text!("-p")));
    assert!(new_args.contains(&text!("--input-format")));
    assert!(new_args.contains(&text!("--output-format")));
    assert!(new_args.contains(&text!("--verbose")));
    assert!(new_args.contains(&text!("--include-partial-messages")));
    assert!(new_args.contains(&text!("--strict-mcp-config")));
    assert!(new_args.contains(&text!("--session-id")));
    assert!(new_args.contains(&text!("uuid-new")));
    assert!(new_args.contains(&text!("--tools")));
    assert!(new_args.contains(&text!("--effort")));

    let resume_args = build_cli_args(&base, &ClaudeSessionTarget::Resume { session_id: text!("uuid-old") }, &servers);
    assert!(resume_args.contains(&text!("--resume")));
    assert!(resume_args.contains(&text!("uuid-old")));
    assert!(!resume_args.contains(&text!("--session-id")));

    let probe_args = build_cli_args(&base, &ClaudeSessionTarget::Probe, &[]);
    assert!(probe_args.contains(&text!("--no-session-persistence")));
    assert!(!probe_args.contains(&text!("--resume")));
}

#[test]
fn uuid_v4_formatting_sets_rfc4122_version_and_variant_bits() {
    // Catches invalid session UUIDs rejected by `claude --session-id <uuid>`.
    let uuid = format_uuid_v4([0xff; 16]);
    assert_eq!(uuid.as_str(), "ffffffff-ffff-4fff-bfff-ffffffffffff");

    let fallback = fallback_session_uuid(1, 2);
    assert_eq!(fallback.len(), 36);
    assert_eq!(&fallback.as_str()[14..15], "4");
}

#[test]
fn probe_and_session_initialize_decode_models_modes_and_auth_status() {
    // Catches dropped model catalogs, broken `"default"` resolvedModel extraction, or missed auth_required detection.
    let mut probe = ClaudeMachine::new();
    let probe_id = probe.probe_initialize();
    let sent = probe.take_frames();
    assert_eq!(sent.len(), 1);
    let ctrl_id = extract_field(sent[0].as_str(), "request_id");

    let init_frame = format!(
        r#"{{"type":"control_response","response":{{"subtype":"success","request_id":"{ctrl_id}","response":{{"models":[{{"value":"default","resolvedModel":"claude-opus-5-6"}},{{"value":"opus"}},{{"value":"sonnet"}}],"current_permission_mode":"default","account":{{"loggedIn":false}}}}}}}}"#
    );
    let events = probe.receive_frame(&init_frame).expect("probe frame decodes");
    assert_eq!(events.len(), 1);
    let MachineEvent::Answered { id, answer: Answer::Initialize(Initialized::Ready(result)) } = &events[0] else {
        panic!("expected Initialize Ready, got {events:?}");
    };
    assert_eq!(*id, probe_id);
    assert_eq!(result.protocol_version, PROTOCOL_VERSION);
    assert_eq!(result.agent_capabilities, claude_capabilities());
    assert_eq!(result.auth_methods.len(), 1);
    assert!(matches!(result.auth_methods[0].kind, AuthMethodKind::Terminal { .. }));

    let mut session = ClaudeMachine::new();
    session.bind_session(text!("sid-123"));
    let session_req = session.session_initialize();
    let sent = session.take_frames();
    let ctrl_id = extract_field(sent[0].as_str(), "request_id");
    let ok_frame = format!(
        r#"{{"type":"control_response","response":{{"subtype":"success","request_id":"{ctrl_id}","response":{{"models":[{{"value":"default","resolvedModel":"claude-opus-5-6"}},{{"value":"opus"}},{{"value":"sonnet"}}],"current_permission_mode":"dontAsk"}}}}}}"#
    );
    let events = session.receive_frame(&ok_frame).expect("session frame decodes");
    let MachineEvent::Answered { id, answer: Answer::NewSession(SessionOpened::Ready(created)) } = &events[0] else {
        panic!("expected SessionOpened Ready, got {events:?}");
    };
    assert_eq!(*id, session_req);
    assert_eq!(created.session_id.as_str(), "sid-123");
    assert_eq!(created.current_model.as_deref(), Some("claude-opus-5-6"));
    assert_eq!(created.available_models, vec![text!("opus"), text!("sonnet")]);
    assert_eq!(created.current_mode.as_deref(), Some("dontAsk"));
}

#[test]
fn streaming_deltas_are_not_duplicated_by_summary_assistant_frame() {
    // Catches doubled assistant text/thinking when Claude emits both `stream_event` deltas and a complete `assistant`
    // summary message, while still emitting text when no streaming deltas preceded `assistant`.
    let mut machine = ClaudeMachine::new();
    machine.bind_session(text!("s1"));
    let prompt_id = machine
        .prompt(&PromptParams { session_id: text!("s1"), content: vec![PromptContent::Text(text!("hello"))] })
        .expect("prompt starts");
    let _ = machine.take_frames();

    assert!(
        machine
            .receive_frame(r#"{"type":"stream_event","event":{"type":"message_start"}}"#)
            .expect("decodes")
            .is_empty()
    );
    let thought = machine
        .receive_frame(
            r#"{"type":"stream_event","session_id":"s1","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"step 1"}}}"#,
        )
        .expect("thought decodes");
    assert_eq!(
        thought,
        vec![MachineEvent::Update(SessionUpdate::AgentThoughtChunk { session_id: text!("s1"), text: text!("step 1") })]
    );

    let text_chunk = machine
        .receive_frame(
            r#"{"type":"stream_event","session_id":"s1","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"hi"}}}"#,
        )
        .expect("text decodes");
    assert_eq!(
        text_chunk,
        vec![MachineEvent::Update(SessionUpdate::AgentMessageChunk { session_id: text!("s1"), text: text!("hi") })]
    );

    // Summary assistant frame for the same message must NOT duplicate text or thinking.
    let summary = machine
        .receive_frame(
            r#"{"type":"assistant","session_id":"s1","message":{"role":"assistant","content":[{"type":"thinking","thinking":"step 1"},{"type":"text","text":"hi"}]}}"#,
        )
        .expect("summary decodes");
    assert!(summary.is_empty());

    // A second message with no stream_event deltas MUST emit fallback text from `assistant`.
    let _ = machine.receive_frame(r#"{"type":"stream_event","event":{"type":"message_start"}}"#).expect("decodes");
    let fallback = machine
        .receive_frame(
            r#"{"type":"assistant","session_id":"s1","message":{"role":"assistant","content":[{"type":"text","text":"final"}]}}"#,
        )
        .expect("fallback decodes");
    assert_eq!(
        fallback,
        vec![MachineEvent::Update(SessionUpdate::AgentMessageChunk { session_id: text!("s1"), text: text!("final") })]
    );

    let done = machine
        .receive_frame(
            r#"{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","session_id":"s1","usage":{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":5,"cache_creation_input_tokens":3,"output_tokens_details":{"thinking_tokens":7}}}"#,
        )
        .expect("result decodes");
    assert_eq!(
        done,
        vec![MachineEvent::Answered {
            id: prompt_id,
            answer: Answer::Prompt(Prompted::Done(PromptOutcome {
                stop_reason: AcpStopReason::EndTurn,
                usage: Some(AcpUsage {
                    input_tokens: 10,
                    output_tokens: 20,
                    cached_read_tokens: 5,
                    cached_write_tokens: 3,
                    thought_tokens: 7,
                    total_tokens: 38,
                }),
                context_tokens: 0,
                context_limit_tokens: 0,
            })),
        }]
    );
}

#[test]
fn tool_use_permission_round_trip_and_tool_result_map_to_acp_events() {
    // Catches broken MCP tool call/result mapping or missing `updatedInput` in Claude `can_use_tool` allow responses.
    let mut machine = ClaudeMachine::new();
    machine.bind_session(text!("s-tool"));

    let call_events = machine
        .receive_frame(
            r#"{"type":"assistant","session_id":"s-tool","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"mcp__bloomery__read_file","input":{"path":"README.md"}}]}}"#,
        )
        .expect("tool_use decodes");
    assert_eq!(call_events.len(), 1);
    let MachineEvent::Update(SessionUpdate::ToolCall { tool_call_id, name, raw_input, .. }) = &call_events[0] else {
        panic!("expected ToolCall, got {call_events:?}");
    };
    assert_eq!(tool_call_id.as_str(), "toolu_1");
    assert_eq!(name.as_deref(), Some("mcp__bloomery__read_file"));
    assert!(raw_input.as_ref().is_some_and(|json| json.as_str().contains("README.md")));

    let perm_events = machine
        .receive_frame(
            r#"{"type":"control_request","request_id":"perm-1","request":{"subtype":"can_use_tool","tool_name":"mcp__bloomery__read_file","tool_use_id":"toolu_1","input":{"path":"README.md"}}}"#,
        )
        .expect("can_use_tool decodes");
    assert_eq!(perm_events.len(), 1);
    let MachineEvent::PermissionRequested(request) = &perm_events[0] else {
        panic!("expected PermissionRequested, got {perm_events:?}");
    };
    assert_eq!(request.request_id, RpcId::Text(text!("perm-1")));
    assert_eq!(request.name.as_deref(), Some("mcp__bloomery__read_file"));
    assert_eq!(request.options.len(), 2);

    machine
        .answer_permission(
            &RpcId::Text(text!("perm-1")),
            &PermissionDecision::Selected { option_id: Str::from_static(PERMISSION_ALLOW_ONCE) },
        )
        .expect("allow encodes");
    let frames = machine.take_frames();
    assert_eq!(frames.len(), 1);
    assert!(frames[0].as_str().contains(r#""behavior":"allow""#));
    assert!(frames[0].as_str().contains(r#""updatedInput":{"path":"README.md"}"#));

    // Answering an unknown permission id must fail with UnknownPermission.
    let err = machine.answer_permission(
        &RpcId::Text(text!("perm-1")),
        &PermissionDecision::Selected { option_id: Str::from_static(PERMISSION_REJECT_ONCE) },
    );
    assert_eq!(err, Err(ProtocolError::UnknownPermission));

    let result_events = machine
        .receive_frame(
            r#"{"type":"user","session_id":"s-tool","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","is_error":false,"content":"ok"}]}}"#,
        )
        .expect("tool_result decodes");
    assert_eq!(result_events.len(), 1);
    match &result_events[0] {
        MachineEvent::Update(SessionUpdate::ToolCallUpdate { tool_call_id, name, status, raw_output, .. }) => {
            assert_eq!(tool_call_id.as_str(), "toolu_1");
            assert_eq!(name.as_deref(), Some("mcp__bloomery__read_file"));
            assert_eq!(status.as_deref(), Some("completed"));
            assert_eq!(raw_output.as_ref().map(|j| j.as_str()), Some(r#""ok""#));
        }
        other => panic!("expected ToolCallUpdate, got {other:?}"),
    }
}

#[test]
fn cancel_denies_pending_permissions_sends_interrupt_and_marks_result_cancelled() {
    // Catches hung permission prompts or misclassified error results after a client cancels a running Claude turn.
    let mut machine = ClaudeMachine::new();
    machine.bind_session(text!("s-cancel"));
    let prompt_id = machine
        .prompt(&PromptParams { session_id: text!("s-cancel"), content: vec![PromptContent::Text(text!("work"))] })
        .expect("prompt starts");
    let _ = machine.take_frames();

    let _ = machine
        .receive_frame(
            r#"{"type":"control_request","request_id":"perm-9","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}}"#,
        )
        .expect("can_use_tool decodes");

    machine.cancel();
    let outbound = machine.take_frames();
    assert_eq!(outbound.len(), 2);
    assert!(outbound[0].as_str().contains(r#""behavior":"deny""#));
    assert!(outbound[1].as_str().contains(r#""subtype":"interrupt""#));

    let done = machine
        .receive_frame(r#"{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["Aborted"]}"#)
        .expect("cancelled result decodes");
    assert_eq!(
        done,
        vec![MachineEvent::Answered {
            id: prompt_id,
            answer: Answer::Prompt(Prompted::Done(PromptOutcome {
                stop_reason: AcpStopReason::Cancelled,
                usage: None,
                context_tokens: 0,
                context_limit_tokens: 0,
            })),
        }]
    );
}

#[test]
fn config_options_image_prompts_and_auth_error_results_encode_and_decode_cleanly() {
    // Catches wrong control request payloads for model/mode/thought_level, broken Base64 image blocks, or missed
    // `AUTH_REQUIRED` mapping on auth failures.
    let mut machine = ClaudeMachine::new();
    machine.bind_session(text!("s-cfg"));

    let model_req = machine
        .set_session_config_option(&SetSessionConfigOptionParams {
            session_id: text!("s-cfg"),
            config_id: text!("model"),
            value: text!("sonnet"),
        })
        .expect("model option accepted");
    let mode_req = machine
        .set_session_config_option(&SetSessionConfigOptionParams {
            session_id: text!("s-cfg"),
            config_id: text!("mode"),
            value: text!("dontAsk"),
        })
        .expect("mode option accepted");
    let think_req = machine
        .set_session_config_option(&SetSessionConfigOptionParams {
            session_id: text!("s-cfg"),
            config_id: text!("thought_level"),
            value: text!("high"),
        })
        .expect("thought_level accepted");
    assert!(
        machine
            .set_session_config_option(&SetSessionConfigOptionParams {
                session_id: text!("s-cfg"),
                config_id: text!("unknown_option"),
                value: text!("x"),
            })
            .is_err()
    );

    let frames = machine.take_frames();
    assert_eq!(frames.len(), 3);
    assert!(frames[0].as_str().contains(r#""subtype":"set_model""#));
    assert!(frames[1].as_str().contains(r#""subtype":"set_permission_mode""#));
    assert!(frames[2].as_str().contains(r#""max_thinking_tokens":32768"#));

    for (frame, expected_id) in
        [(frames[0].as_str(), model_req), (frames[1].as_str(), mode_req), (frames[2].as_str(), think_req)]
    {
        let ctrl_id = extract_field(frame, "request_id");
        let resp =
            format!(r#"{{"type":"control_response","response":{{"subtype":"success","request_id":"{ctrl_id}"}}}}"#);
        let events = machine.receive_frame(&resp).expect("control response decodes");
        assert_eq!(
            events,
            vec![MachineEvent::Answered { id: expected_id, answer: Answer::SetConfigOption(ConfigOptionSet::Done) }]
        );
    }

    let prompt_id = machine
        .prompt(&PromptParams {
            session_id: text!("s-cfg"),
            content: vec![
                PromptContent::Text(text!("describe")),
                PromptContent::Image { data_base64: text!("AAAA"), mime_type: text!("image/png") },
            ],
        })
        .expect("image prompt accepted");
    let prompt_frames = machine.take_frames();
    assert!(prompt_frames[0].as_str().contains(r#""media_type":"image/png""#));
    assert!(prompt_frames[0].as_str().contains(r#""data":"AAAA""#));

    let auth_fail = machine
        .receive_frame(
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"Not logged in"}"#,
        )
        .expect("auth error decodes");
    match &auth_fail[0] {
        MachineEvent::Answered { id, answer: Answer::Prompt(Prompted::Failed(RequestFailure::Rpc(err))) } => {
            assert_eq!(*id, prompt_id);
            assert_eq!(err.code, AUTH_REQUIRED);
        }
        other => panic!("expected Rpc failure, got {other:?}"),
    }
}

/// Helper reading top-level string field `key` from a JSON frame.
fn extract_field(json: &str, key: &str) -> Str {
    let tree = read_json(json, &mut Budget::for_json(json)).expect("valid json");
    JsonView::root(&tree).field(key).and_then(|v| v.str()).expect("field present")
}

#[test]
fn claude_machine_tracks_last_model_call_context_across_multi_tool_turn() {
    // Catches multi-tool turns summing `cache_read_input_tokens` from `result.usage` across rounds instead of
    // reporting the final assistant call's single-request context occupancy.
    let mut machine = ClaudeMachine::new();
    machine.bind_session(text!("s-multi"));

    let prompt_id = machine
        .prompt(&PromptParams { session_id: text!("s-multi"), content: vec![PromptContent::Text(text!("inspect"))] })
        .expect("prompt");
    let _ = machine.take_frames();

    let rounds = [
        (100_u64, 25_000_u64, 5_000_u64, 300_u64),
        (60, 30_300, 400, 250),
        (50, 30_900, 450, 220),
        (45, 31_500, 400, 230),
        (40, 32_000, 400, 500),
    ];
    for (idx, (input, cache_read, cache_write, output)) in rounds.iter().enumerate() {
        let frame = format!(
            r#"{{"type":"assistant","session_id":"s-multi","message":{{"role":"assistant","content":[{{"type":"text","text":"round {idx}"}}],"usage":{{"input_tokens":{input},"cache_read_input_tokens":{cache_read},"cache_creation_input_tokens":{cache_write},"output_tokens":{output}}}}}}}"#
        );
        let _ = machine.receive_frame(&frame).expect("assistant frame");
    }

    let events = machine
        .receive_frame(
            r#"{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","session_id":"s-multi","usage":{"input_tokens":295,"output_tokens":1500,"cache_read_input_tokens":149700,"cache_creation_input_tokens":6650}}"#,
        )
        .expect("result frame");

    assert_eq!(
        events,
        vec![MachineEvent::Answered {
            id: prompt_id,
            answer: Answer::Prompt(Prompted::Done(PromptOutcome {
                stop_reason: AcpStopReason::EndTurn,
                usage: Some(AcpUsage {
                    input_tokens: 295,
                    output_tokens: 1_500,
                    cached_read_tokens: 149_700,
                    cached_write_tokens: 6_650,
                    thought_tokens: 0,
                    total_tokens: 158_145,
                }),
                context_tokens: 32_940,
                context_limit_tokens: 0,
            })),
        }]
    );
}

#[test]
fn claude_machine_reads_usage_iterations_and_model_context_window() {
    // Catches providers emitting `usage.iterations` and `modelUsage.*.contextWindow` (e.g. 1M-context Claude Opus)
    // failing to extract the last iteration's context occupancy or the reported context window limit.
    let mut machine = ClaudeMachine::new();
    machine.bind_session(text!("s-iter"));

    let prompt_id = machine
        .prompt(&PromptParams { session_id: text!("s-iter"), content: vec![PromptContent::Text(text!("go"))] })
        .expect("prompt");
    let _ = machine.take_frames();

    let events = machine
        .receive_frame(
            r#"{"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","session_id":"s-iter","usage":{"input_tokens":500,"output_tokens":2000,"cache_read_input_tokens":900000,"cache_creation_input_tokens":5000,"iterations":[{"type":"message","input_tokens":200,"cache_read_input_tokens":440000,"cache_creation_input_tokens":3000,"output_tokens":1000},{"type":"message","input_tokens":300,"cache_read_input_tokens":460000,"cache_creation_input_tokens":2000,"output_tokens":1000}]},"modelUsage":{"claude-opus-5-6":{"inputTokens":500,"outputTokens":2000,"contextWindow":1000000}}}"#,
        )
        .expect("result frame");

    assert_eq!(
        events,
        vec![MachineEvent::Answered {
            id: prompt_id,
            answer: Answer::Prompt(Prompted::Done(PromptOutcome {
                stop_reason: AcpStopReason::EndTurn,
                usage: Some(AcpUsage {
                    input_tokens: 500,
                    output_tokens: 2_000,
                    cached_read_tokens: 900_000,
                    cached_write_tokens: 5_000,
                    thought_tokens: 0,
                    total_tokens: 907_500,
                }),
                context_tokens: 463_300,
                context_limit_tokens: 1_000_000,
            })),
        }]
    );
}

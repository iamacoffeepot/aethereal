//! The request a turn is written as: its body's members, cache breakpoints, reasoning and sampling, the blocks sent
//! and left out, and the request's endpoint and headers.

use super::super::error::Unsendable;
use super::super::media::Media;
use super::encode;
use crate::provider::anthropic::{ANTHROPIC_TAG, DEFAULT_VERSION};
use crate::{
    CachePolicy, ContentBlock, LlmTurnInput, MediaRef, MediaType, Message, ProviderEndpoint, ReasoningEffort, Role,
    SamplingConfig, ThinkingConfig, ToolChoice, ToolDeclaration, ToolName,
};
use aethereal_bloomery_effects::https::{HttpsAuth, HttpsHeader, HttpsMethod, HttpsRequest};
use aethereal_bloomery_journal::{Batch, Blob, Ref};
use aethereal_data::{Budget, Json, Str, text};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// The JSON `text`.
fn json(text: &str) -> Json {
    let Ok(json) = Json::parse(text, &mut Budget::new(1 << 12)) else {
        panic!("{text} is JSON");
    };
    json
}

/// The text `text`, as a block.
fn text(text: &'static str) -> ContentBlock {
    ContentBlock::Text(Str::from_static(text))
}

/// The tool name `text`.
fn tool(text: &str) -> ToolName {
    let Ok(name) = ToolName::parse(text) else {
        panic!("{text} is a tool's name");
    };
    name
}

/// A blob of `bytes`.
fn blob(bytes: &[u8]) -> Ref<Blob> {
    let Ok(blob) = Batch::new().stage(&Blob(bytes.to_vec())) else {
        panic!("a blob stages");
    };
    blob
}

/// A message of `role` holding `content`.
const fn message(role: Role, content: Vec<ContentBlock>) -> Message {
    Message { role, content }
}

/// A turn asking `model-x` about `messages`, with no system prompt, tool, reasoning, caching, or sampling.
fn turn(messages: Vec<Message>) -> LlmTurnInput {
    LlmTurnInput {
        model: text!("model-x"),
        system: Str::empty(),
        messages,
        tools: vec![],
        tool_choice: ToolChoice::Auto,
        output_schema: None,
        max_tokens: 512,
        thinking: ThinkingConfig::Off,
        cache_policy: CachePolicy::Off,
        sampling: SamplingConfig::default(),
        endpoint: None,
        auth: None,
        provider_options: None,
    }
}

/// A turn of one user message saying `hi`.
fn hello() -> LlmTurnInput {
    turn(vec![message(Role::User, vec![text("hi")])])
}

/// The request `input` is written as, with no media.
fn request(input: &LlmTurnInput) -> HttpsRequest {
    let Ok(request) = encode(input, &Media::default()) else {
        panic!("the turn is sent");
    };
    request
}

/// The body `input` is written as, with `media`.
fn body_with(input: &LlmTurnInput, media: &Media) -> String {
    let Ok(request) = encode(input, media) else {
        panic!("the turn is sent");
    };
    let Ok(body) = String::from_utf8(request.body) else {
        panic!("the body is text");
    };
    body
}

/// The body `input` is written as, with no media.
fn body(input: &LlmTurnInput) -> String {
    body_with(input, &Media::default())
}

#[test]
fn a_full_turn_is_written_in_one_fixed_order() {
    // Tripwire: the body's bytes for a turn holding every kind of block and setting. A member moved, a tool's schema or
    // a call's arguments re-quoted, a breakpoint misplaced, or Base64 mistaken changes these bytes, and a prompt whose
    // bytes change between turns is not read from the cache.
    let image = blob(b"png!");
    let report = blob(b"%PDF");
    let mut media = Media::default();
    media.insert(image, b"png!".to_vec());
    media.insert(report, b"%PDF".to_vec());
    let input = LlmTurnInput {
        system: text!("Be brief."),
        tools: vec![
            ToolDeclaration {
                name: tool("list"),
                description: text!("Lists."),
                input_schema: json(r#"{"type":"object"}"#),
            },
            ToolDeclaration {
                name: tool("read"),
                description: text!("Reads."),
                input_schema: json(r#"{"type":"object","properties":{"path":{"type":"string"}}}"#),
            },
        ],
        tool_choice: ToolChoice::Required(tool("read")),
        output_schema: Some(json(r#"{"type":"object"}"#)),
        cache_policy: CachePolicy::ProviderDefault,
        sampling: SamplingConfig {
            temperature_millis: Some(700),
            top_p_millis: Some(25),
            stop_sequences: vec![text!("END")],
        },
        ..turn(vec![
            message(
                Role::User,
                vec![text("look"), ContentBlock::Media(MediaRef { media_type: MediaType::ImagePng, data: image })],
            ),
            message(
                Role::Assistant,
                vec![ContentBlock::ToolUse {
                    id: text!("call_1"),
                    name: tool("read"),
                    input: json(r#"{"path": "a.txt"}"#),
                }],
            ),
            message(
                Role::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: text!("call_1"),
                    content: text!("the report"),
                    attachments: vec![MediaRef { media_type: MediaType::ApplicationPdf, data: report }],
                    is_error: true,
                }],
            ),
        ])
    };

    let expected = concat!(
        r#"{"model":"model-x","max_tokens":512,"#,
        r#""system":[{"type":"text","text":"Be brief.","cache_control":{"type":"ephemeral"}}],"#,
        r#""tools":[{"name":"list","description":"Lists.","input_schema":{"type":"object"}},"#,
        r#"{"name":"read","description":"Reads.","input_schema":{"type":"object","properties":{"path":{"type":"string"}}},"#,
        r#""cache_control":{"type":"ephemeral"}}],"#,
        r#""tool_choice":{"type":"tool","name":"read"},"#,
        r#""messages":[{"role":"user","content":[{"type":"text","text":"look"},"#,
        r#"{"type":"image","source":{"type":"base64","media_type":"image/png","data":"cG5nIQ=="}}]},"#,
        r#"{"role":"assistant","content":[{"type":"tool_use","id":"call_1","name":"read","input":{"path": "a.txt"}}]},"#,
        r#"{"role":"user","content":[{"type":"tool_result","tool_use_id":"call_1","content":[{"type":"text","text":"the report"},"#,
        r#"{"type":"document","source":{"type":"base64","media_type":"application/pdf","data":"JVBERg=="}}],"#,
        r#""is_error":true,"cache_control":{"type":"ephemeral"}}]}],"#,
        r#""output_config":{"format":{"type":"json_schema","schema":{"type":"object"}}},"#,
        r#""temperature":0.7,"top_p":0.025,"stop_sequences":["END"]}"#,
    );
    assert_eq!(body_with(&input, &media), expected);
}

#[test]
fn a_bare_turn_writes_only_what_it_sets() {
    // Catches an empty system prompt, an empty tool list, or a tool choice with no tools sent, each of which the API
    // refuses, and caching asked for when the turn asks none.
    let input = LlmTurnInput { tool_choice: ToolChoice::Any, ..hello() };
    assert_eq!(
        body(&input),
        r#"{"model":"model-x","max_tokens":512,"messages":[{"role":"user","content":[{"type":"text","text":"hi"}]}]}"#
    );
}

#[test]
fn each_tool_choice_is_written_as_the_api_names_it() {
    // Catches a choice written under another type, and a required tool's name left out.
    let tools = vec![ToolDeclaration {
        name: tool("read"),
        description: Str::empty(),
        input_schema: json(r#"{"type":"object"}"#),
    }];
    for (choice, written) in [
        (ToolChoice::Auto, r#""tool_choice":{"type":"auto"}"#),
        (ToolChoice::Any, r#""tool_choice":{"type":"any"}"#),
        (ToolChoice::None, r#""tool_choice":{"type":"none"}"#),
        (ToolChoice::Required(tool("read")), r#""tool_choice":{"type":"tool","name":"read"}"#),
    ] {
        let input = LlmTurnInput { tools: tools.clone(), tool_choice: choice, ..hello() };
        assert!(body(&input).contains(written), "{written}");
    }
}

#[test]
fn reasoning_drops_sampling_and_shares_output_config_with_the_format() {
    // Catches temperature or top-p sent beside reasoning, which the API refuses; an effort tier mapped to another;
    // effort and a structured answer's format written as two `output_config` members, of which the API keeps one.
    let sampled = LlmTurnInput {
        sampling: SamplingConfig { temperature_millis: Some(1000), top_p_millis: Some(0), stop_sequences: vec![] },
        output_schema: Some(json(r#"{"type":"object"}"#)),
        ..hello()
    };

    let budget = body(&LlmTurnInput { thinking: ThinkingConfig::Budget { budget_tokens: 2048 }, ..sampled.clone() });
    assert!(budget.contains(r#""thinking":{"type":"enabled","budget_tokens":2048}"#), "{budget}");
    assert!(budget.contains(r#""output_config":{"format":{"type":"json_schema","schema":{"type":"object"}}}"#));
    assert!(!budget.contains("temperature") && !budget.contains("top_p"), "{budget}");

    for (effort, level) in [
        (ReasoningEffort::Minimal, "low"),
        (ReasoningEffort::Low, "low"),
        (ReasoningEffort::Medium, "medium"),
        (ReasoningEffort::High, "high"),
        (ReasoningEffort::Max, "max"),
    ] {
        let written = body(&LlmTurnInput { thinking: ThinkingConfig::Effort(effort), ..sampled.clone() });
        assert!(written.contains(r#""thinking":{"type":"adaptive"}"#), "{written}");
        let config = alloc::format!(
            r#""output_config":{{"effort":"{level}","format":{{"type":"json_schema","schema":{{"type":"object"}}}}}}"#
        );
        assert!(written.contains(&config), "{written}");
        assert!(!written.contains("temperature") && !written.contains("top_p"), "{written}");
        assert_eq!(written.matches("output_config").count(), 1);
    }

    let off = body(&sampled);
    assert!(off.contains(r#""temperature":1,"top_p":0"#), "{off}");
    assert!(!off.contains("thinking"), "{off}");
}

#[test]
fn a_retention_picks_the_nearest_tier_and_off_places_no_breakpoint() {
    // Catches a five-minute retention asked as an hour or the reverse, the boundary on the wrong side, and a
    // breakpoint placed when caching is off.
    let tools = vec![ToolDeclaration {
        name: tool("read"),
        description: Str::empty(),
        input_schema: json(r#"{"type":"object"}"#),
    }];
    let cached = LlmTurnInput { system: text!("sys"), tools, ..hello() };
    for (policy, control, breakpoints) in [
        (CachePolicy::Off, r#""cache_control""#, 0),
        (CachePolicy::ProviderDefault, r#""cache_control":{"type":"ephemeral"}"#, 3),
        (CachePolicy::Retain { ttl_seconds: 300 }, r#""cache_control":{"type":"ephemeral","ttl":"5m"}"#, 3),
        (CachePolicy::Retain { ttl_seconds: 301 }, r#""cache_control":{"type":"ephemeral","ttl":"1h"}"#, 3),
        (CachePolicy::Retain { ttl_seconds: 3600 }, r#""cache_control":{"type":"ephemeral","ttl":"1h"}"#, 3),
    ] {
        let written = body(&LlmTurnInput { cache_policy: policy, ..cached.clone() });
        assert_eq!(written.matches(control).count(), breakpoints, "{policy:?}: {written}");
    }
}

#[test]
fn the_last_breakpoint_is_on_the_last_user_message_block_that_can_hold_one() {
    // Catches the breakpoint put on the assistant's message after the prompt, on a block the API refuses it on, or on
    // the first user message rather than the last.
    let input = LlmTurnInput {
        cache_policy: CachePolicy::ProviderDefault,
        ..turn(vec![
            message(Role::User, vec![text("first")]),
            message(
                Role::User,
                vec![
                    text("second"),
                    ContentBlock::Opaque {
                        tag: Str::from_static(ANTHROPIC_TAG),
                        data: json(r#"{"type":"server_tool_use"}"#),
                    },
                ],
            ),
            message(Role::Assistant, vec![text("answer")]),
        ])
    };
    let written = body(&input);
    assert!(
        written.contains(
            r#"{"type":"text","text":"second","cache_control":{"type":"ephemeral"}},{"type":"server_tool_use"}"#
        ),
        "{written}"
    );
    assert_eq!(written.matches("cache_control").count(), 1, "{written}");
}

#[test]
fn reasoning_and_opaque_blocks_go_back_only_to_the_provider_that_wrote_them() {
    // Catches another provider's reasoning or opaque block sent to the API, which refuses its signature; reasoning
    // with no signature sent; a block of ours rewritten rather than echoed as it was; and a message left with no
    // block sent as empty content, which the API refuses.
    let ours = ContentBlock::Thinking {
        text: text!("hmm"),
        signature: Some(text!("sig==")),
        tag: Str::from_static(ANTHROPIC_TAG),
    };
    let redacted = ContentBlock::Opaque {
        tag: Str::from_static(ANTHROPIC_TAG),
        data: json(r#"{"type":"redacted_thinking","data":"xyz"}"#),
    };
    let foreign = vec![
        ContentBlock::Thinking { text: text!("theirs"), signature: Some(text!("other")), tag: text!("openai") },
        ContentBlock::Thinking { text: text!("unsigned"), signature: None, tag: Str::from_static(ANTHROPIC_TAG) },
        ContentBlock::Opaque { tag: text!("openai"), data: json(r#"{"encrypted":"e"}"#) },
    ];
    let input = turn(vec![
        message(Role::User, vec![text("hi")]),
        message(Role::Assistant, foreign),
        message(Role::Assistant, vec![ours, redacted, text("done")]),
    ]);

    let written = body(&input);
    assert!(written.contains(concat!(
        r#"{"role":"assistant","content":[{"type":"thinking","thinking":"hmm","signature":"sig=="},"#,
        r#"{"type":"redacted_thinking","data":"xyz"},{"type":"text","text":"done"}]}"#
    )));
    for left_out in ["theirs", "unsigned", "encrypted"] {
        assert!(!written.contains(left_out), "{left_out}: {written}");
    }
    assert_eq!(written.matches(r#""role":"assistant""#).count(), 1, "{written}");
}

#[test]
fn a_tool_result_without_attachments_is_its_text_and_with_only_media_holds_no_empty_text() {
    // Catches a plain result written as an array, and an empty text block written beside an attachment, which the
    // API refuses.
    let image = blob(b"gif");
    let mut media = Media::default();
    media.insert(image, b"gif".to_vec());
    let result = |content: &'static str, attachments: Vec<MediaRef>| ContentBlock::ToolResult {
        tool_use_id: text!("t"),
        content: Str::from_static(content),
        attachments,
        is_error: false,
    };
    let plain = body(&turn(vec![message(Role::User, vec![result("ok", vec![])])]));
    assert!(plain.contains(r#"{"type":"tool_result","tool_use_id":"t","content":"ok"}"#), "{plain}");
    let attachment = MediaRef { media_type: MediaType::ImageGif, data: image };
    let only_media = body_with(&turn(vec![message(Role::User, vec![result("", vec![attachment])])]), &media);
    assert!(
        only_media.contains(
            r#""content":[{"type":"image","source":{"type":"base64","media_type":"image/gif","data":"Z2lm"}}]}"#
        ),
        "{only_media}"
    );
}

#[test]
fn media_the_api_does_not_take_or_was_not_fetched_is_not_sent() {
    // Catches audio sent as an image, and an attachment whose bytes are missing written with no data.
    let clip = blob(b"wav");
    let attached =
        |media_type| turn(vec![message(Role::User, vec![ContentBlock::Media(MediaRef { media_type, data: clip })])]);
    let mut media = Media::default();
    media.insert(clip, b"wav".to_vec());
    assert_eq!(encode(&attached(MediaType::AudioWav), &media), Err(Unsendable::Media(MediaType::AudioWav)));
    assert_eq!(encode(&attached(MediaType::VideoMp4), &media), Err(Unsendable::Media(MediaType::VideoMp4)));
    assert_eq!(encode(&attached(MediaType::ImageJpeg), &Media::default()), Err(Unsendable::Unfetched));
}

#[test]
fn the_request_goes_to_the_endpoint_with_its_headers_and_secret() {
    // Catches the default endpoint used when the turn names another, a path override ignored, the version or betas
    // left off the headers, and the turn's secret not handed to the host to send with it.
    let auth = HttpsAuth::header(text!("anthropic/api-key"), text!("x-api-key"));
    let header =
        |name: &'static str, value: &'static str| HttpsHeader::new(Str::from_static(name), Str::from_static(value));

    let default = request(&LlmTurnInput { auth: Some(auth.clone()), ..hello() });
    assert_eq!(
        (default.method, default.host.as_str(), default.port, default.path.as_str()),
        (HttpsMethod::Post, "api.anthropic.com", 443, "/v1/messages")
    );
    assert_eq!(
        default.headers,
        [header("content-type", "application/json"), header("anthropic-version", DEFAULT_VERSION)]
    );
    assert_eq!(default.auth, Some(auth));

    let elsewhere = request(&LlmTurnInput {
        endpoint: Some(ProviderEndpoint { host: text!("proxy.test"), port: 8443, path: None }),
        provider_options: Some(json(r#"{"anthropic_beta":"b-1","anthropic_version":"2099-01-01","top_k":3}"#)),
        ..hello()
    });
    assert_eq!(
        (elsewhere.host.as_str(), elsewhere.port, elsewhere.path.as_str()),
        ("proxy.test", 8443, "/v1/messages")
    );
    assert_eq!(
        elsewhere.headers,
        [
            header("content-type", "application/json"),
            header("anthropic-version", "2099-01-01"),
            header("anthropic-beta", "b-1"),
        ]
    );
    assert!(elsewhere.body.ends_with(br#","top_k":3}"#));
    assert_eq!(elsewhere.auth, None);

    let pathed = request(&LlmTurnInput {
        endpoint: Some(ProviderEndpoint {
            host: text!("localhost"),
            port: 9000,
            path: Some(text!("/anthropic/v1/messages")),
        }),
        ..hello()
    });
    assert_eq!(pathed.path.as_str(), "/anthropic/v1/messages");
}

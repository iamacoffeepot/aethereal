//! The wire's envelope, its negotiated router, and its replies, each read back as JSON.

use super::{
    Content, INVALID_PARAMS, INVALID_REQUEST, LATEST, METHOD_NOT_FOUND, PARSE_ERROR, ServerInfo, WireReply, WireRouted,
    WireTool, route_negotiated, tool_content, tool_result,
};
use aethereal_data::{Budget, Json, JsonObject, JsonTree, JsonView, read_json, text};
use aethereal_http::Status;

/// The server the tests route for.
fn server() -> ServerInfo {
    ServerInfo { name: text!("test-server"), version: text!("1.2.3") }
}

/// The tools the tests' server lists.
fn tools() -> Vec<WireTool> {
    let schema = Json::parse(r#"{"type":"object","properties":{"path":{"type":"string"}}}"#, &mut Budget::new(4096));
    let Ok(schema) = schema else {
        panic!("the schema is JSON");
    };

    vec![WireTool { name: text!("read"), description: text!("Reads a file."), input_schema: schema }]
}

/// The request of `method` numbered `id`, its params what `params` writes.
fn request(id: u32, method: &str, params: impl FnOnce(&mut JsonObject<'_>)) -> Vec<u8> {
    JsonObject::build_bytes(|request| {
        request.text("jsonrpc", "2.0").number("id", id).text("method", method).object("params", params);
    })
}

/// What the server answers `body` with now.
fn respond(body: &[u8]) -> WireReply {
    let WireRouted::Respond(reply) = route_negotiated(body, &server(), &tools()) else {
        panic!("the request is answered now");
    };

    reply
}

/// The status and the JSON text of `reply`, which has a body.
fn json(reply: &WireReply) -> (Status, String) {
    let WireReply::Json { status, body } = reply else {
        panic!("the reply has a body: {reply:?}");
    };
    let Ok(text) = String::from_utf8(body.clone()) else {
        panic!("the body is UTF-8");
    };

    (*status, text)
}

/// Reads `text`, and hands `check` its root.
fn read(text: &str, check: impl FnOnce(JsonView<'_, '_>)) {
    let Ok(tree): Result<JsonTree<'_>, _> = read_json(text, &mut Budget::for_json(text)) else {
        panic!("the reply is JSON: {text}");
    };

    check(JsonView::root(&tree));
}

/// The error code of the reply `reply`, and its status.
fn error_code(reply: &WireReply) -> (Status, Option<i32>) {
    let (status, text) = json(reply);
    let mut code = None;
    read(&text, |root| code = root.field("error").and_then(|error| error.field("code")?.i32()));

    (status, code)
}

#[test]
fn initialize_answers_in_the_revision_asked_when_spoken_and_the_latest_when_not() {
    // Catches a revision answered other than the one asked, and a client of an unknown one left unanswered.
    for (asked, answered) in [("2025-06-18", "2025-06-18"), ("2025-03-26", "2025-03-26"), ("2024-11-05", LATEST)] {
        let reply = respond(&request(1, "initialize", |params| {
            params.text("protocolVersion", asked).object("capabilities", |_| {});
        }));
        let (status, text) = json(&reply);

        assert_eq!(status, Status::Ok);
        read(&text, |root| {
            let result = root.field("result");
            let version = result.and_then(|result| result.field("protocolVersion")?.text());
            let name = result.and_then(|result| result.field("serverInfo")?.field("name")?.text());
            let tools = result.and_then(|result| result.field("capabilities")?.field("tools"));
            assert_eq!(version, Some(answered));
            assert_eq!(name, Some("test-server"));
            assert!(tools.is_some(), "it says it serves tools: {text}");
            assert_eq!(root.field("id").and_then(|id| id.u32()), Some(1));
        });
    }
}

#[test]
fn initialize_without_a_revision_is_invalid_params() {
    // Catches a missing `protocolVersion` taken as the latest, which would hide a client's malformed handshake.
    let reply = respond(&request(2, "initialize", |_| {}));

    assert_eq!(error_code(&reply), (Status::Ok, Some(INVALID_PARAMS)));
}

#[test]
fn a_notification_is_accepted_with_no_body() {
    // Catches `notifications/initialized` answered as a request, which a client would read as a stray response.
    let body = JsonObject::build_bytes(|notification| {
        notification.text("jsonrpc", "2.0").text("method", "notifications/initialized");
    });

    assert_eq!(respond(&body), WireReply::Empty(Status::Accepted));
}

#[test]
fn ping_answers_an_empty_result_to_its_id() {
    // Catches the id dropped or rewritten: a string id must come back as the same string.
    let body = JsonObject::build_bytes(|ping| {
        ping.text("jsonrpc", "2.0").text("id", "a\"b").text("method", "ping");
    });
    let (status, text) = json(&respond(&body));

    assert_eq!(status, Status::Ok);
    read(&text, |root| {
        assert_eq!(root.field("id").and_then(|id| id.text()), Some("a\"b"));
        assert_eq!(root.field("result").and_then(|result| result.members()).map(|members| members.len()), Some(0));
    });
}

#[test]
fn tools_list_lists_each_tool_with_its_schema() {
    // Catches the schema written as a string rather than as JSON, which a client could not read as a schema.
    let (_, text) = json(&respond(&request(3, "tools/list", |_| {})));

    read(&text, |root| {
        let listed = root.field("result").and_then(|result| result.field("tools")?.elements()?.next());
        let Some(tool) = listed else {
            panic!("a tool is listed: {text}");
        };
        let schema_type = tool.field("inputSchema").and_then(|schema| schema.field("type")?.text());
        assert_eq!(tool.field("name").and_then(|name| name.text()), Some("read"));
        assert_eq!(tool.field("description").and_then(|description| description.text()), Some("Reads a file."));
        assert_eq!(schema_type, Some("object"));
    });
}

#[test]
fn tools_call_is_handed_on_with_its_arguments_and_an_object_when_none() {
    // Catches arguments dropped, and missing arguments handed on as something other than `{}`.
    let with = request(4, "tools/call", |params| {
        params.text("name", "read").object("arguments", |arguments| {
            arguments.text("path", "a.txt");
        });
    });
    let without = request(5, "tools/call", |params| {
        params.text("name", "read");
    });

    let WireRouted::Call { id, name, arguments } = route_negotiated(&with, &server(), &tools()) else {
        panic!("the call is handed on");
    };
    assert_eq!((id.as_str(), &*name, arguments.as_str()), ("4", "read", r#"{"path":"a.txt"}"#));
    let WireRouted::Call { arguments, .. } = route_negotiated(&without, &server(), &tools()) else {
        panic!("the call is handed on");
    };
    assert_eq!(arguments, Json::empty_object());
}

#[test]
fn tools_call_of_no_tool_or_with_arguments_that_are_no_object_is_invalid_params() {
    // Catches a call of a tool not listed handed on, and arguments of an array taken as an object.
    let unnamed = request(6, "tools/call", |_| {});
    let unknown = request(7, "tools/call", |params| {
        params.text("name", "write");
    });
    let listed = request(8, "tools/call", |params| {
        params.text("name", "read").array("arguments", |_| {});
    });

    for body in [unnamed, unknown, listed] {
        assert_eq!(error_code(&respond(&body)), (Status::Ok, Some(INVALID_PARAMS)));
    }
}

#[test]
fn an_unknown_method_is_method_not_found() {
    // Catches an unknown method answered as some other, or passed over in silence.
    let reply = respond(&request(9, "resources/list", |_| {}));

    assert_eq!(error_code(&reply), (Status::Ok, Some(METHOD_NOT_FOUND)));
}

#[test]
fn a_body_that_is_no_json_is_a_parse_error_with_a_null_id() {
    // Catches a body that is not JSON taken for a request, and the error sent without an id at all.
    for body in [b"{\"jsonrpc\":".as_slice(), b"\xff\xfe".as_slice()] {
        let reply = respond(body);
        let (_, text) = json(&reply);

        assert_eq!(error_code(&reply), (Status::BadRequest, Some(PARSE_ERROR)));
        read(&text, |root| assert!(root.field("id").is_some_and(|id| id.is_null()), "the id is null: {text}"));
    }
}

#[test]
fn json_that_is_no_request_is_an_invalid_request() {
    // Catches a batch, a wrong `jsonrpc`, a missing method, and an id of `null` taken for a request.
    let bodies: [&[u8]; 4] = [
        br#"[{"jsonrpc":"2.0","id":1,"method":"ping"}]"#,
        br#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#,
        br#"{"jsonrpc":"2.0","id":1}"#,
        br#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
    ];

    for body in bodies {
        assert_eq!(error_code(&respond(body)), (Status::BadRequest, Some(INVALID_REQUEST)));
    }
}

#[test]
fn a_tool_result_says_whether_it_is_an_error() {
    // Catches `isError` written the other way round, or the text escaped twice.
    for is_error in [false, true] {
        let (status, text) = json(&tool_result(&Json::null(), "said \"so\"", is_error));

        assert_eq!(status, Status::Ok);
        read(&text, |root| {
            let result = root.field("result");
            let block = result.and_then(|result| result.field("content")?.elements()?.next());
            assert_eq!(result.and_then(|result| result.field("isError")?.boolean()), Some(is_error));
            assert_eq!(block.and_then(|block| block.field("text")?.text()), Some("said \"so\""));
        });
    }
}

#[test]
fn an_image_block_carries_its_bytes_in_base64_and_its_type() {
    // Catches the image's bytes written raw, or its blocks out of order.
    let blocks = [Content::Image { data: b"png", mime_type: "image/png" }, Content::Text("a picture")];
    let (_, text) = json(&tool_content(&Json::null(), &blocks, false));

    read(&text, |root| {
        let Some(mut content) = root.field("result").and_then(|result| result.field("content")?.elements()) else {
            panic!("the result has content: {text}");
        };
        let image = content.next();
        assert_eq!(image.and_then(|image| image.field("type")?.text()), Some("image"));
        assert_eq!(image.and_then(|image| image.field("data")?.text()), Some("cG5n"));
        assert_eq!(image.and_then(|image| image.field("mimeType")?.text()), Some("image/png"));
        assert_eq!(content.next().and_then(|block| block.field("type")?.text()), Some("text"));
    });
}

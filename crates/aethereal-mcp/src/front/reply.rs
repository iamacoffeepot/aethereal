//! The JSON a request is answered with (ADR-0037).

use super::{VERSION, base64};
use aethereal_actor::{Guard, Turn};
use aethereal_data::{Budget, Json, JsonObject, SchemaNodes, read_json, text, to_json, write_json_string};
use aethereal_http::Status;
use aethereal_http::stack::Response;
use aethereal_tools::{HeldOutput, HeldTool, Table};
use core::str;

/// `-32022`: the revision asked for is not spoken.
const UNSUPPORTED_VERSION: i32 = -32022;
/// The most bytes of JSON a tool's output may write.
const OUTPUT_BYTES: usize = 256 * 1024 * 1024;
/// What every result says of who answered it.
const SERVER_INFO: &str = concat!(
    "\"_meta\":{\"io.modelcontextprotocol/serverInfo\":{\"name\":\"aethereal\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\"}}"
);
/// What a result that holds a list says of how long it keeps: not at all, as tools come and go, and the same for every
/// caller.
const FRESHNESS: &str = "\"ttlMs\":0,\"cacheScope\":\"public\"";
/// Room enough for the fixed text a result is framed in, past its id and its own fields.
const FRAME_BYTES: usize = SERVER_INFO.len() + 128;

/// What a request is answered with, before its body is put as a blob by the actor that answers it (ADR-0042).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireReply {
    /// `status`, with no body.
    Empty(Status),
    /// JSON-RPC text, sent with `status`.
    Json { status: Status, body: Vec<u8> },
}

impl WireReply {
    /// The reply as a response, its JSON put as a blob in `turn`: one the engine has no room to hold is answered `503`
    /// with no body, which needs none (ADR-0042).
    pub fn into_response<Me, F: Guard<Me>>(self, turn: &mut Turn<'_, Me, F>) -> Response {
        let (status, body) = match self {
            Self::Empty(status) => return Response::empty(status),
            Self::Json { status, body } => (status, body),
        };

        turn.put(body).map_or_else(
            |_| Response::empty(Status::ServiceUnavailable),
            |body| Response::new(status, text!("application/json"), body),
        )
    }
}

/// The JSON-RPC error `code` to request `id`, sent with `status`.
pub fn error(status: Status, id: &Json, code: i32, message: &str) -> WireReply {
    let body = JsonObject::build_bytes(|reply| {
        reply.text("jsonrpc", "2.0").json("id", id).object("error", |error| {
            error.number("code", code).text("message", message);
        });
    });

    WireReply::Json { status, body }
}

/// A reply of JSON-RPC text.
fn json(status: Status, body: String) -> WireReply {
    WireReply::Json { status, body: body.into_bytes() }
}

/// The reply to request `id` whose result, without its common fields, is `fields`.
fn result(id: &Json, fields: &str) -> WireReply {
    let mut body = opened(id, fields.len());
    body.push_str(fields);

    closed(body)
}

/// A reply to request `id` up to its result's own fields, with room for `fields` bytes of them, written straight
/// into it so that a large result is not copied again.
fn opened(id: &Json, fields: usize) -> String {
    opened_in(String::with_capacity(fields + id.as_str().len() + FRAME_BYTES), id)
}

/// A reply to request `id` up to its result's own fields, written into `body`, which is empty.
fn opened_in(mut body: String, id: &Json) -> String {
    body.push_str("{\"jsonrpc\":\"2.0\",\"id\":");
    body.push_str(id.as_str());
    body.push_str(",\"result\":{\"resultType\":\"complete\",");

    body
}

/// The reply that is `body`, [`opened`] with its result's own fields written after, closed.
fn closed(mut body: String) -> WireReply {
    body.push(',');
    body.push_str(SERVER_INFO);
    body.push_str("}}");

    json(Status::Ok, body)
}

/// `text` as a JSON string.
fn quoted(text: &str) -> String {
    let mut out = String::new();
    write_json_string(text, &mut out);

    out
}

/// The error for a revision not spoken, naming the one that is.
pub fn unsupported(id: &Json, requested: &str) -> WireReply {
    let requested = quoted(requested);
    let data = format!("{{\"supported\":[\"{VERSION}\"],\"requested\":{requested}}}");
    let id = id.as_str();
    let body = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"error\":{{\"code\":{UNSUPPORTED_VERSION},\
         \"message\":\"Unsupported protocol version\",\"data\":{data}}}}}"
    );

    json(Status::BadRequest, body)
}

/// The answer to `server/discover`.
pub fn discover(id: &Json) -> WireReply {
    result(id, &format!("\"supportedVersions\":[\"{VERSION}\"],\"capabilities\":{{\"tools\":{{}}}},{FRESHNESS}"))
}

/// The answer to `tools/list`.
pub fn list(id: &Json, table: &Table) -> WireReply {
    let tools = table.tools().map(|(name, held)| listed(name, held)).collect::<Vec<_>>().join(",");

    result(id, &format!("\"tools\":[{tools}],{FRESHNESS}"))
}

/// A tool's entry in `tools/list`, from the JSON Schema written as it was offered. Only a tool that answers a value
/// lists an output schema of its own, as `structuredContent` must match one listed, and an image or JSON of no schema
/// has none (ADR-0043).
fn listed(name: &str, held: &HeldTool) -> String {
    let (name, description, input) = (quoted(name), quoted(&held.description), &held.input_schema);
    let output = match &held.output {
        HeldOutput::Value { json_schema, .. } => format!(",\"outputSchema\":{json_schema}"),
        HeldOutput::Image | HeldOutput::ValueOrImage(_) | HeldOutput::Json | HeldOutput::JsonOrImage => String::new(),
    };

    format!("{{\"name\":{name},\"description\":{description},\"inputSchema\":{input}{output}}}")
}

/// The result of a tool that could not do it, which says why.
pub fn refused(id: &Json, why: &str) -> WireReply {
    let text = quoted(why);

    result(id, &format!("\"content\":[{{\"type\":\"text\",\"text\":{text}}}],\"isError\":true"))
}

/// The JSON of a tool's output, `bytes` a value of `schema` by its word, which the agent reads: refused, as the reply to
/// request `id`, when it is no value of it. The tool's bytes are read where they lie (ADR-0042).
pub fn value(id: &Json, schema: &SchemaNodes, bytes: &[u8]) -> Result<String, WireReply> {
    to_json(schema, bytes, &mut Budget::new(OUTPUT_BYTES))
        .map_err(|_| refused(id, "the tool's output is no value of its schema"))
}

/// The JSON text of a tool's output whose sheet says it is JSON of no schema, `bytes` by the tool's word, which the
/// agent reads: refused, as the reply to request `id`, when it is not one JSON value in UTF-8. The tool's bytes are read
/// where they lie (ADR-0042).
pub fn json_text<'bytes>(id: &Json, bytes: &'bytes [u8]) -> Result<&'bytes str, WireReply> {
    let refusal = || refused(id, "the tool's output is not JSON");
    let text = str::from_utf8(bytes).map_err(|_| refusal())?;
    read_json(text, &mut Budget::for_json(text)).map_err(|_| refusal())?;

    Ok(text)
}

/// The room the result to request `id` of a tool whose output's JSON is `value` takes: the text is the value escaped
/// once more, as long as it and longer by an escape for each quote and backslash, beside the value itself.
pub fn output_room(id: &Json, value: &str) -> usize {
    2 * value.len() + id.as_str().len() + 2 * FRAME_BYTES
}

/// The room the result to request `id` of a tool that answered an image of `png` bytes with `text` takes: the image in
/// Base64, and the text escaped, longer by an escape for each quote and backslash.
pub fn image_room(id: &Json, png: usize, text: &str) -> usize {
    base64::encoded_len(png) + 2 * text.len() + id.as_str().len() + 2 * FRAME_BYTES
}

/// The result to request `id` of a tool that answered the image `png` with `text`, written into `buffer`, which has
/// the room [`image_room`] says: an image block, then a text block, and no `structuredContent` (ADR-0043).
pub fn image(id: &Json, png: &[u8], text: &str, mut buffer: Vec<u8>) -> WireReply {
    buffer.clear();
    // An empty buffer is always text.
    let mut body = opened_in(String::from_utf8(buffer).unwrap_or_default(), id);
    body.push_str("\"content\":[{\"type\":\"image\",\"data\":\"");
    base64::encode(png, &mut body);
    body.push_str("\",\"mimeType\":\"image/png\"},{\"type\":\"text\",\"text\":");
    write_json_string(text, &mut body);
    body.push_str("}],\"isError\":false");

    closed(body)
}

/// The result to request `id` of a tool whose output's JSON is `value`, written into `buffer`, which has the room
/// [`output_room`] says: one the actor that answers it keeps, so a large result is built in memory already in use.
pub fn output(id: &Json, value: &str, mut buffer: Vec<u8>) -> WireReply {
    buffer.clear();
    // An empty buffer is always text.
    let mut body = opened_in(String::from_utf8(buffer).unwrap_or_default(), id);
    body.push_str("\"content\":[{\"type\":\"text\",\"text\":");
    write_json_string(value, &mut body);
    body.push_str("}],\"structuredContent\":");
    body.push_str(value);
    body.push_str(",\"isError\":false");

    closed(body)
}

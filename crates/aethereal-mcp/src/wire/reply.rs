//! What a request is answered with: no body, or JSON-RPC text, written with `aethereal-data`'s JSON writer.

use aethereal_actor::{Guard, Turn};
use aethereal_data::{Json, JsonObject, text};
use aethereal_http::Status;
use aethereal_http::stack::Response;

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

/// One block of a tool's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Content<'a> {
    /// Text, which the agent reads.
    Text(&'a str),
    /// An image's bytes, of the type `mime_type`, written in Base64.
    Image { data: &'a [u8], mime_type: &'a str },
}

/// The JSON-RPC error `code` to request `id`, sent with `status`; `id` is `null` when the request's could not be read.
#[must_use]
pub fn error(status: Status, id: &Json, code: i32, message: &str) -> WireReply {
    let body = JsonObject::build_bytes(|reply| {
        reply.text("jsonrpc", "2.0").json("id", id).object("error", |error| {
            error.number("code", code).text("message", message);
        });
    });

    WireReply::Json { status, body }
}

/// The result to request `id` of a call whose one block is `text`: an error of the tool's, which the agent reads,
/// when `is_error`.
#[must_use]
pub fn tool_result(id: &Json, text: &str, is_error: bool) -> WireReply {
    tool_content(id, &[Content::Text(text)], is_error)
}

/// The result to request `id` of a call whose blocks are `content`, in order: an error of the tool's when
/// `is_error`.
#[must_use]
pub fn tool_content(id: &Json, content: &[Content<'_>], is_error: bool) -> WireReply {
    result(id, |result| {
        result
            .array("content", |blocks| {
                for block in content {
                    blocks.object(|written| written_block(written, *block));
                }
            })
            .boolean("isError", is_error);
    })
}

/// Writes `block` as a content block's members.
fn written_block(written: &mut JsonObject<'_>, block: Content<'_>) {
    match block {
        Content::Text(text) => written.text("type", "text").text("text", text),
        Content::Image { data, mime_type } => {
            written.text("type", "image").base64("data", data).text("mimeType", mime_type)
        }
    };
}

/// The reply `200` to request `id` whose result's members `write` writes.
pub(super) fn result(id: &Json, write: impl FnOnce(&mut JsonObject<'_>)) -> WireReply {
    let body = JsonObject::build_bytes(|reply| {
        reply.text("jsonrpc", "2.0").json("id", id).object("result", write);
    });

    WireReply::Json { status: Status::Ok, body }
}

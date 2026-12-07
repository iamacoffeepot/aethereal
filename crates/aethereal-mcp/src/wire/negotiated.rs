//! A server of MCP's Streamable HTTP that negotiates its revision: it answers the handshake of each revision it
//! knows, and routes `ping`, `tools/list`, and `tools/call` over the tools its caller lists.

use super::envelope::{Envelope, INVALID_PARAMS, INVALID_REQUEST, Id, METHOD_NOT_FOUND, PARSE_ERROR};
use super::reply::{WireReply, error, result};
use aethereal_data::{Budget, Json, JsonView, Str, read_json};
use aethereal_http::Status;
use core::str;

/// The revisions spoken, oldest first: a client that asks for one of them is answered in it.
pub const VERSIONS: [&str; 4] = ["2025-03-26", "2025-06-18", "2025-11-25", "2026-07-28"];
/// The revision a client that asks for none of [`VERSIONS`] is answered in, the latest, as the handshake has a server
/// answer one it speaks.
pub const LATEST: &str = VERSIONS[VERSIONS.len() - 1];

/// One tool a server lists: its name, what it does, and the JSON Schema its arguments hold to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WireTool {
    pub name: Str,
    pub description: Str,
    pub input_schema: Json,
}

/// What a server says of itself as it answers `initialize`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerInfo {
    pub name: Str,
    pub version: Str,
}

/// Where a request goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireRouted {
    /// It is answered now.
    Respond(WireReply),
    /// It is a call of the tool `name` listed, its `arguments` an object, `{}` when the request has none: the caller
    /// runs it and answers request `id`, as with [`tool_result`](super::tool_result).
    Call { id: Json, name: Str, arguments: Json },
}

/// What the request whose body's bytes are `body` is, for a server that says `server` of itself and lists `tools`.
///
/// It reads the body alone: its method and path are its stack's router's to check (ADR-0035), and its `Origin` the
/// handler's, before it reads the body. Each message without an `id` is a notification, `notifications/initialized`
/// among them, and is answered `202 Accepted`. A body that is not JSON is answered `400` with [`PARSE_ERROR`], and one
/// that is no request [`INVALID_REQUEST`]; every request read is answered `200`, an error in it or not.
#[must_use]
pub fn route_negotiated(body: &[u8], server: &ServerInfo, tools: &[WireTool]) -> WireRouted {
    let Ok(text) = str::from_utf8(body) else {
        return WireRouted::Respond(error(Status::BadRequest, &Json::null(), PARSE_ERROR, "the body is not UTF-8"));
    };
    let Ok(tree) = read_json(text, &mut Budget::for_json(text)) else {
        return WireRouted::Respond(error(Status::BadRequest, &Json::null(), PARSE_ERROR, "the body is not JSON"));
    };
    let Some(envelope) = Envelope::of(&tree) else {
        let refused = error(Status::BadRequest, &Json::null(), INVALID_REQUEST, "the body is no JSON-RPC request");
        return WireRouted::Respond(refused);
    };
    let Id::Of(id) = &envelope.id else {
        return WireRouted::Respond(WireReply::Empty(Status::Accepted));
    };

    Negotiating { envelope: &envelope, id, server, tools }.routed()
}

/// A request to answer.
struct Negotiating<'call, 'tree, 'json> {
    envelope: &'call Envelope<'tree, 'json>,
    id: &'call Json,
    server: &'call ServerInfo,
    tools: &'call [WireTool],
}

impl Negotiating<'_, '_, '_> {
    /// Where the request goes, by its method.
    fn routed(&self) -> WireRouted {
        let reply = match self.envelope.method {
            "initialize" => self.initialized(),
            "ping" => result(self.id, |_| {}),
            "tools/list" => self.listed(),
            "tools/call" => return self.called(),
            _ => error(Status::Ok, self.id, METHOD_NOT_FOUND, "no such method"),
        };

        WireRouted::Respond(reply)
    }

    /// The error of [`INVALID_PARAMS`] that says `message`.
    fn invalid(&self, message: &str) -> WireReply {
        error(Status::Ok, self.id, INVALID_PARAMS, message)
    }

    /// The answer to `initialize`: the revision the client asked for when it is spoken, and the latest when not.
    fn initialized(&self) -> WireReply {
        let Some(requested) = self.envelope.text_param("protocolVersion") else {
            return self.invalid("`protocolVersion` is missing");
        };
        let spoken = VERSIONS.iter().find(|version| **version == requested);
        let version = spoken.copied().unwrap_or(LATEST);

        result(self.id, |result| {
            result
                .text("protocolVersion", version)
                .object("capabilities", |capabilities| {
                    capabilities.object("tools", |_| {});
                })
                .object("serverInfo", |info| {
                    info.text("name", &self.server.name).text("version", &self.server.version);
                });
        })
    }

    /// The answer to `tools/list`: every tool, on one page.
    fn listed(&self) -> WireReply {
        result(self.id, |result| {
            result.array("tools", |listed| {
                for tool in self.tools {
                    listed.object(|entry| {
                        entry
                            .text("name", &tool.name)
                            .text("description", &tool.description)
                            .json("inputSchema", &tool.input_schema);
                    });
                }
            });
        })
    }

    /// A call of a tool listed, its arguments an object.
    fn called(&self) -> WireRouted {
        let Some(name) = self.envelope.text_param("name") else {
            return WireRouted::Respond(self.invalid("`name` is missing"));
        };
        let Some(tool) = self.tools.iter().find(|tool| tool.name == name) else {
            return WireRouted::Respond(self.invalid("no such tool"));
        };
        let arguments = match self.envelope.param("arguments") {
            None => Json::empty_object(),
            Some(arguments) if is_object(arguments) => arguments.json(),
            Some(_) => return WireRouted::Respond(self.invalid("`arguments` is no object")),
        };

        WireRouted::Call { id: self.id.clone(), name: tool.name.clone(), arguments }
    }
}

/// Whether `value` is a JSON object.
fn is_object(value: JsonView<'_, '_>) -> bool {
    value.members().is_some()
}

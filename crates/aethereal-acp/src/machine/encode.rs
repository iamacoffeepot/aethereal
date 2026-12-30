//! The frames the client sends, each one JSON-RPC 2.0 message written onto one line, members named as ACP names them.

use super::RequestId;
use crate::protocol::{
    EnvVar, InitializeParams, LoadSessionParams, McpServer, NewSessionParams, PermissionDecision, PromptContent,
    PromptParams, RpcId, SetSessionConfigOptionParams, ToolLoading,
};
use aethereal_data::{JsonObject, Str};

/// The request `method` of id `id`, its params written by `params`.
pub fn request(id: RequestId, method: &str, params: impl FnOnce(&mut JsonObject<'_>)) -> Str {
    JsonObject::build(|message| {
        message.text("jsonrpc", "2.0").number("id", id.get()).text("method", method).object("params", params);
    })
}

/// The notification `method`, its params written by `params`.
pub fn notification(method: &str, params: impl FnOnce(&mut JsonObject<'_>)) -> Str {
    JsonObject::build(|message| {
        message.text("jsonrpc", "2.0").text("method", method).object("params", params);
    })
}

/// The member `id`: an integer, or a string, as its sender wrote it.
fn id(message: &mut JsonObject<'_>, id: &RpcId) {
    match id {
        RpcId::Number(number) => message.number("id", number),
        RpcId::Text(text) => message.text("id", text),
    };
}

/// The response to the agent's request `of` whose result `result` writes.
fn response(of: &RpcId, result: impl FnOnce(&mut JsonObject<'_>)) -> Str {
    JsonObject::build(|message| {
        message.text("jsonrpc", "2.0");
        id(message, of);
        message.object("result", result);
    })
}

/// The error `code` answering the agent's request `of`.
pub fn error(of: &RpcId, code: i32, text: &str) -> Str {
    JsonObject::build(|message| {
        message.text("jsonrpc", "2.0");
        id(message, of);
        message.object("error", |error| {
            error.number("code", code).text("message", text);
        });
    })
}

/// The answer to the agent's permission request `of`.
pub fn permission_answer(of: &RpcId, decision: &PermissionDecision) -> Str {
    response(of, |result| {
        result.object("outcome", |outcome| match decision {
            PermissionDecision::Selected { option_id } => {
                outcome.text("outcome", "selected").text("optionId", option_id);
            }
            PermissionDecision::Cancelled => {
                outcome.text("outcome", "cancelled");
            }
        });
    })
}

/// The params of `initialize`. A client that runs terminal auth methods says so as ACP's `terminal-auth` extension
/// does, in its capabilities' `_meta`.
pub fn initialize(object: &mut JsonObject<'_>, params: &InitializeParams) {
    let capabilities = params.client_capabilities;
    object.number("protocolVersion", params.protocol_version).object("clientCapabilities", |offered| {
        offered
            .object("fs", |fs| {
                fs.boolean("readTextFile", capabilities.fs_read).boolean("writeTextFile", capabilities.fs_write);
            })
            .boolean("terminal", capabilities.terminal);
        if capabilities.auth_terminal {
            offered.object("_meta", |meta| {
                meta.boolean("terminal-auth", true);
            });
        }
    });
    if let Some(info) = &params.client_info {
        object.object("clientInfo", |client| {
            client.text("name", &info.name).text("version", &info.version);
        });
    }
}

/// The params of `session/new`.
pub fn new_session(object: &mut JsonObject<'_>, params: &NewSessionParams) {
    object.text("cwd", &params.cwd);
    mcp_servers(object, &params.mcp_servers);
}

/// The params of `session/load`.
pub fn load_session(object: &mut JsonObject<'_>, params: &LoadSessionParams) {
    object.text("sessionId", &params.session_id).text("cwd", &params.cwd);
    mcp_servers(object, &params.mcp_servers);
}

/// The params of `session/set_config_option`.
pub fn set_session_config_option(object: &mut JsonObject<'_>, params: &SetSessionConfigOptionParams) {
    object.text("sessionId", &params.session_id).text("configId", &params.config_id).text("value", &params.value);
}

/// The member `mcpServers`: a server over HTTP typed `http`, and one over stdio untyped, as ACP writes it; and, when any
/// loads its tools up front, `_meta`, where ACP has an agent's extensions, naming each as `agy acp` reads them.
fn mcp_servers(object: &mut JsonObject<'_>, servers: &[McpServer]) {
    object.array("mcpServers", |list| {
        for each in servers {
            list.object(|server| match each {
                McpServer::Http { name, url, headers, .. } => {
                    server.text("type", "http").text("name", name).text("url", url).array("headers", |list| {
                        for header in headers {
                            list.object(|object| {
                                object.text("name", &header.name).text("value", &header.value);
                            });
                        }
                    });
                }
                McpServer::Stdio { name, command, args, env } => {
                    server.text("name", name).text("command", command).array("args", |list| {
                        for arg in args {
                            list.text(arg);
                        }
                    });
                    variables(server, "env", env);
                }
            });
        }
    });

    let upfront: Vec<&Str> = servers.iter().filter_map(loaded_upfront).collect();
    if upfront.is_empty() {
        return;
    }
    object.object("_meta", |meta| {
        meta.object("antigravity", |antigravity| {
            antigravity.array("eagerMcpServers", |list| {
                for name in upfront {
                    list.text(name);
                }
            });
        });
    });
}

/// The name of `server` when it loads its tools up front.
fn loaded_upfront(server: &McpServer) -> Option<&Str> {
    match server {
        McpServer::Http { name, loading: ToolLoading::Upfront, .. } => Some(name),
        McpServer::Http { loading: ToolLoading::AgentChoice, .. } | McpServer::Stdio { .. } => None,
    }
}

/// The member `name`: each of `env` as an object of its name and its value.
fn variables(object: &mut JsonObject<'_>, name: &str, env: &[EnvVar]) {
    object.array(name, |list| {
        for each in env {
            list.object(|variable| {
                variable.text("name", &each.name).text("value", &each.value);
            });
        }
    });
}

/// The params of `session/prompt`.
pub fn prompt(object: &mut JsonObject<'_>, params: &PromptParams) {
    object.text("sessionId", &params.session_id).array("prompt", |list| {
        for each in &params.content {
            list.object(|block| match each {
                PromptContent::Text(text) => {
                    block.text("type", "text").text("text", text);
                }
                PromptContent::Image { data_base64, mime_type } => {
                    block.text("type", "image").text("data", data_base64).text("mimeType", mime_type);
                }
            });
        }
    });
}

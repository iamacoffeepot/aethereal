//! CLI argument assembly and inline MCP server configuration for Claude CLI `stream-json` sessions (ADR-0070).

use crate::protocol::McpServer;
use aethereal_data::{JsonObject, Plain, Str, text};

/// Which session lifecycle a Claude CLI subprocess launch targets.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.claude_session_target")]
pub enum ClaudeSessionTarget {
    /// Ephemeral capability and auth probe (`--no-session-persistence`).
    Probe,
    /// Fresh persistent session assigned the explicit UUID `session_id` (`--session-id <uuid>`).
    New { session_id: Str },
    /// Resuming an existing Claude session (`--resume <session_id>`).
    Resume { session_id: Str },
}

impl ClaudeSessionTarget {
    /// The target session identifier, when the launch is for a named session rather than a probe.
    #[must_use]
    pub const fn session_id(&self) -> Option<&Str> {
        match self {
            Self::Probe => None,
            Self::New { session_id } | Self::Resume { session_id } => Some(session_id),
        }
    }
}

/// Encodes `servers` as the inline JSON object accepted by `claude --mcp-config <json>`.
#[must_use]
pub fn build_mcp_config_json(servers: &[McpServer]) -> Str {
    JsonObject::build(|root| {
        root.object("mcpServers", |map| {
            for server in servers {
                match server {
                    McpServer::Http { name, url, headers, .. } => {
                        map.object(name.as_str(), |entry| {
                            entry.text("type", "http").text("url", url.as_str());
                            if !headers.is_empty() {
                                entry.object("headers", |header_map| {
                                    for header in headers {
                                        header_map.text(header.name.as_str(), header.value.as_str());
                                    }
                                });
                            }
                        });
                    }
                    McpServer::Stdio { name, command, args, env } => {
                        map.object(name.as_str(), |entry| {
                            entry.text("type", "stdio").text("command", command.as_str()).array("args", |list| {
                                for arg in args {
                                    list.text(arg.as_str());
                                }
                            });
                            if !env.is_empty() {
                                entry.object("env", |env_map| {
                                    for variable in env {
                                        env_map.text(variable.name.as_str(), variable.value.as_str());
                                    }
                                });
                            }
                        });
                    }
                }
            }
        });
    })
}

/// Builds the full Claude CLI argument vector from profile `base_args`, session `target`, and scoped `mcp_servers`.
///
/// Preserves every caller-configured flag in `base_args` (such as `--tools ""`, `--model`, or `--effort`) and appends
/// only the required bidirectional `stream-json`, strict MCP config, and session persistence/resume flags that are not
/// already specified.
#[must_use]
pub fn build_cli_args(base_args: &[Str], target: &ClaudeSessionTarget, mcp_servers: &[McpServer]) -> Vec<Str> {
    let mut args = base_args.to_vec();

    if !has_any_flag(base_args, &["-p", "--print"]) {
        args.push(text!("-p"));
    }
    if !has_flag(base_args, "--input-format") {
        args.push(text!("--input-format"));
        args.push(text!("stream-json"));
    }
    if !has_flag(base_args, "--output-format") {
        args.push(text!("--output-format"));
        args.push(text!("stream-json"));
    }
    if !has_flag(base_args, "--verbose") {
        args.push(text!("--verbose"));
    }
    if !has_flag(base_args, "--include-partial-messages") {
        args.push(text!("--include-partial-messages"));
    }
    if !has_flag(base_args, "--strict-mcp-config") {
        args.push(text!("--strict-mcp-config"));
    }
    if !has_flag(base_args, "--mcp-config") {
        args.push(text!("--mcp-config"));
        args.push(build_mcp_config_json(mcp_servers));
    }

    match target {
        ClaudeSessionTarget::Probe => {
            if !has_flag(base_args, "--no-session-persistence") {
                args.push(text!("--no-session-persistence"));
            }
        }
        ClaudeSessionTarget::New { session_id } => {
            if !has_flag(base_args, "--session-id") {
                args.push(text!("--session-id"));
                args.push(session_id.clone());
            }
        }
        ClaudeSessionTarget::Resume { session_id } => {
            if !has_any_flag(base_args, &["-r", "--resume"]) {
                args.push(text!("--resume"));
                args.push(session_id.clone());
            }
        }
    }

    args
}

/// Formats 16 random bytes into a canonical lowercase RFC 4122 version-4 UUID string.
#[must_use]
pub fn format_uuid_v4(mut bytes: [u8; 16]) -> Str {
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;

    let mut out = String::with_capacity(36);
    for (index, byte) in bytes.iter().enumerate() {
        if matches!(index, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        out.push(hex_nibble(byte >> 4));
        out.push(hex_nibble(byte & 0x0f));
    }

    Str::from_owned(out)
}

/// Deterministic RFC 4122 v4 UUID used when a minimal host serves no `Randomness` job.
#[must_use]
pub fn fallback_session_uuid(connection_key: u64, sequence: u64) -> Str {
    let mut bytes = [0u8; 16];
    let hi = connection_key.to_be_bytes();
    let lo = sequence.to_be_bytes();
    bytes[..8].copy_from_slice(&hi);
    bytes[8..].copy_from_slice(&lo);

    format_uuid_v4(bytes)
}

/// Whether `args` contains `flag` either as a standalone token or in `flag=value` form.
fn has_flag(args: &[Str], flag: &str) -> bool {
    args.iter().any(|arg| {
        let raw = arg.as_str();
        if raw == flag {
            return true;
        }
        let Some(rest) = raw.strip_prefix(flag) else {
            return false;
        };

        rest.starts_with('=')
    })
}

/// Whether `args` contains any flag in `flags`.
fn has_any_flag(args: &[Str], flags: &[&str]) -> bool {
    flags.iter().any(|flag| has_flag(args, flag))
}

/// Lowercase ASCII hex digit for a 4-bit nibble.
const fn hex_nibble(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'a' + (nibble - 10)) as char,
        _ => '0',
    }
}

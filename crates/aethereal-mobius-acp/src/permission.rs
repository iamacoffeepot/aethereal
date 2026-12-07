//! What the session answers when its agent asks permission to run a tool (ADR-0070): yes only to the session's own
//! tools, served through `Mcp` in its scope and recorded in the journal; no to everything else, so an agent's own file
//! and shell tools cannot change what the session holds behind the journal's back.

use aethereal_acp::protocol::{PermissionDecision, PermissionOption, PermissionRequest};
use aethereal_data::{Plain, Str};
use aethereal_mobius_llm::ToolName;

/// The name the session's tools are offered to the agent under, as its MCP server.
pub const SERVER_NAME: &str = "mobius";

/// How the session answers its agent's permission requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "mobius.acp.permission_policy")]
pub enum PermissionPolicy {
    /// Allows a call of a tool the session offers through its MCP server, and refuses every other.
    #[default]
    OfferedToolsOnly,
    /// Refuses every request: the agent may only call what needs no permission.
    DenyAll,
}

impl PermissionPolicy {
    /// What to answer `request`, of a session offering the tools `offered`.
    #[must_use]
    pub fn decide(self, request: &PermissionRequest, offered: &[ToolName]) -> PermissionDecision {
        let is_offered = request
            .title
            .as_deref()
            .map(offered_tool)
            .is_some_and(|tool| offered.iter().any(|name| name.as_str() == tool));
        let allowed = match self {
            Self::OfferedToolsOnly => is_offered,
            Self::DenyAll => false,
        };
        let wanted: &[&str] = if allowed {
            &["allow_once", "allow_always"]
        } else {
            &["reject_once", "reject_always"]
        };
        let chosen = wanted.iter().find_map(|kind| option_of(&request.options, kind));

        chosen.map_or(PermissionDecision::Cancelled, |option_id| PermissionDecision::Selected { option_id })
    }
}

/// The tool a permission's title names as one of the session's: the title itself, or the tool past its server's name,
/// as agents name an MCP server's tools (`mcp__mobius__edit_file`, `mobius__edit_file`, `mobius/edit_file`).
fn offered_tool(title: &str) -> &str {
    let title = title.trim();
    let prefixed = ["mcp__", ""].into_iter().find_map(|outer| {
        let rest = title.strip_prefix(outer)?.strip_prefix(SERVER_NAME)?;
        rest.strip_prefix("__").or_else(|| rest.strip_prefix('/'))
    });

    prefixed.unwrap_or(title)
}

/// The id of the first of `options` of the kind `kind`.
fn option_of(options: &[PermissionOption], kind: &str) -> Option<Str> {
    options.iter().find(|option| option.kind.as_deref() == Some(kind)).map(|option| option.option_id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_acp::protocol::RpcId;
    use aethereal_data::text;

    /// A request titled `title`, offering to allow or reject once.
    fn request(title: &str) -> PermissionRequest {
        let option = |id: &'static str, kind: &'static str| PermissionOption {
            option_id: Str::from_static(id),
            name: Str::from_static(id),
            kind: Some(Str::from_static(kind)),
        };
        PermissionRequest {
            request_id: RpcId::Number(1),
            session_id: text!("s"),
            tool_call_id: None,
            title: Some(Str::copy_str(title)),
            raw_input: None,
            options: vec![option("yes", "allow_once"), option("no", "reject_once")],
        }
    }

    /// The tools offered.
    fn offered() -> Vec<ToolName> {
        let Ok(name) = ToolName::parse("edit_file") else {
            panic!("`edit_file` is a tool's name");
        };
        vec![name]
    }

    #[test]
    fn only_the_sessions_own_tools_are_allowed() {
        // Catches an agent's own shell or file tool allowed, which would change the workspace outside the journal; a
        // session's tool refused under the names agents give an MCP server's tools; and another server's tool of the
        // same name allowed.
        let yes = PermissionDecision::Selected { option_id: text!("yes") };
        let no = PermissionDecision::Selected { option_id: text!("no") };
        let policy = PermissionPolicy::OfferedToolsOnly;

        assert_eq!(policy.decide(&request("mcp__mobius__edit_file"), &offered()), yes);
        assert_eq!(policy.decide(&request("mobius/edit_file"), &offered()), yes);
        assert_eq!(policy.decide(&request("edit_file"), &offered()), yes);
        assert_eq!(policy.decide(&request("mcp__other__edit_file"), &offered()), no);
        assert_eq!(policy.decide(&request("Write notes.txt"), &offered()), no);
        assert_eq!(PermissionPolicy::DenyAll.decide(&request("edit_file"), &offered()), no);
    }

    #[test]
    fn a_request_with_no_option_to_choose_is_cancelled() {
        // Catches a refusal answered with an option of the wrong kind, or none at all, which leaves the agent waiting.
        let mut refusing = request("Run a command");
        refusing.options.retain(|option| option.kind.as_deref() == Some("allow_once"));

        assert_eq!(PermissionPolicy::OfferedToolsOnly.decide(&refusing, &offered()), PermissionDecision::Cancelled);
    }
}

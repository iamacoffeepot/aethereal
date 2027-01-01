//! What the session answers when its agent asks permission to run a tool (ADR-0070): yes only to the session's own
//! tools, served through `Mcp` in its scope and recorded in the journal; no to everything else, so an agent's own file
//! and shell tools cannot change what the session holds behind the journal's back.

use aethereal_acp::protocol::{PermissionDecision, PermissionOption, PermissionRequest};
use aethereal_bloomery_llm::ToolName;
use aethereal_data::{Plain, Str};

/// The name the session's tools are offered to the agent under, as its MCP server.
pub const SERVER_NAME: &str = "bloomery";

/// How the session answers its agent's permission requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.acp.permission_policy")]
pub enum PermissionPolicy {
    /// Allows a call of a tool the session offers through its MCP server, identified by programmatic tool `name`
    /// carrying our server prefix, and refuses every other (failing closed when `name` is absent or unprefixed).
    #[default]
    OfferedToolsOnly,
    /// Refuses every request: the agent may only call what needs no permission.
    DenyAll,
}

/// Why the session refused a permission its agent asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.refusal")]
pub enum Refusal {
    /// The tool is none the session offers through its MCP server: one of the agent's own, such as its shell, or one
    /// it named by no programmatic name.
    NotOffered,
    /// The session's policy refuses every request, [`PermissionPolicy::DenyAll`].
    DenyAll,
}

impl Refusal {
    /// Why, in a few words a person reads.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::NotOffered => "not a tool the session offers",
            Self::DenyAll => "the session refuses every tool",
        }
    }
}

/// What the policy rules on one permission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.verdict")]
pub enum Verdict {
    /// The call may run.
    Allowed,
    /// The call is refused, as the refusal says.
    Refused(Refusal),
}

impl Verdict {
    /// The answer `request` takes: an option of its own that allows once (or always, when once is not offered) for an
    /// allowed call, or that rejects once (or always) for a refused one; cancelled when it offers none of the kind.
    #[must_use]
    pub fn answer(self, request: &PermissionRequest) -> PermissionDecision {
        let wanted: &[&str] = match self {
            Self::Allowed => &["allow_once", "allow_always"],
            Self::Refused(_) => &["reject_once", "reject_always"],
        };
        let chosen = wanted.iter().find_map(|kind| option_of(&request.options, kind));

        chosen.map_or(PermissionDecision::Cancelled, |option_id| PermissionDecision::Selected { option_id })
    }
}

impl PermissionPolicy {
    /// What it rules on `request`, of a session offering the tools `offered`, using `resolved_name` (from
    /// `request.name` or an earlier `ToolCall`/`ToolCallUpdate` sharing `request.tool_call_id`). Fails closed when no
    /// programmatic name is known or when the name does not carry our MCP server prefix; never grants permission from
    /// display `title`.
    #[must_use]
    pub fn verdict(self, request: &PermissionRequest, resolved_name: Option<&str>, offered: &[ToolName]) -> Verdict {
        let is_offered = resolved_name
            .or(request.name.as_deref())
            .and_then(offered_tool)
            .is_some_and(|tool| offered.iter().any(|name| name.as_str() == tool));
        match self {
            Self::OfferedToolsOnly if is_offered => Verdict::Allowed,
            Self::OfferedToolsOnly => Verdict::Refused(Refusal::NotOffered),
            Self::DenyAll => Verdict::Refused(Refusal::DenyAll),
        }
    }

    /// What to answer `request`: its [`Self::verdict`], answered as [`Verdict::answer`] says.
    #[must_use]
    pub fn decide(
        self,
        request: &PermissionRequest,
        resolved_name: Option<&str>,
        offered: &[ToolName],
    ) -> PermissionDecision {
        self.verdict(request, resolved_name, offered).answer(request)
    }
}

/// The tool inside our MCP server (`bloomery`) that a programmatic tool identifier names, or `None` when the identifier
/// does not carry our server prefix (`mcp__bloomery__<tool>`, `mcp_bloomery_<tool>`, `bloomery__<tool>`, `bloomery/<tool>`).
/// Bare tool names without our server prefix are rejected so an agent's built-in tools cannot collide with session
/// tools.
fn offered_tool(name: &str) -> Option<&str> {
    let name = name.trim();

    ["mcp__", "mcp_", ""].into_iter().find_map(|outer| {
        let rest = name.strip_prefix(outer)?.strip_prefix(SERVER_NAME)?;
        rest.strip_prefix("__")
            .or_else(|| rest.strip_prefix('/'))
            .or_else(|| (!outer.is_empty()).then(|| rest.strip_prefix('_')).flatten())
    })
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

    /// A request with programmatic `name` and human display `title`, offering to allow or reject once.
    fn request(name: Option<&str>, title: Option<&str>) -> PermissionRequest {
        let option = |id: &'static str, kind: &'static str| PermissionOption {
            option_id: Str::from_static(id),
            name: Str::from_static(id),
            kind: Some(Str::from_static(kind)),
        };
        PermissionRequest {
            request_id: RpcId::Number(1),
            session_id: text!("s"),
            tool_call_id: Some(text!("call-1")),
            name: name.map(Str::copy_str),
            title: title.map(Str::copy_str),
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
        // Catches an agent's own built-in shell or file tool (even sharing a tool name) being allowed, a display title
        // granting permission when programmatic `name` is missing, another MCP server's tool of the same name being
        // allowed, and our own server's tool refused under standard ACP/MCP naming conventions or resolved via
        // `toolCallId`.
        let yes = PermissionDecision::Selected { option_id: text!("yes") };
        let no = PermissionDecision::Selected { option_id: text!("no") };
        let policy = PermissionPolicy::OfferedToolsOnly;

        assert_eq!(policy.decide(&request(Some("mcp__bloomery__edit_file"), None), None, &offered()), yes);
        assert_eq!(
            policy.decide(
                &request(Some("mcp_bloomery_edit_file"), Some("Run mcp_bloomery_edit_file")),
                None,
                &offered()
            ),
            yes
        );
        assert_eq!(policy.decide(&request(Some("bloomery__edit_file"), None), None, &offered()), yes);
        assert_eq!(policy.decide(&request(Some("bloomery/edit_file"), None), None, &offered()), yes);
        assert_eq!(
            policy.decide(
                &request(None, Some("Run mcp_bloomery_edit_file")),
                Some("mcp_bloomery_edit_file"),
                &offered()
            ),
            yes
        );

        assert_eq!(policy.decide(&request(Some("edit_file"), None), None, &offered()), no);
        assert_eq!(policy.decide(&request(None, Some("mcp__bloomery__edit_file")), None, &offered()), no);
        assert_eq!(policy.decide(&request(None, Some("Run mcp_bloomery_edit_file")), None, &offered()), no);
        assert_eq!(policy.decide(&request(Some("mcp_other_edit_file"), None), None, &offered()), no);
        assert_eq!(policy.decide(&request(Some("mcp__other__edit_file"), None), None, &offered()), no);
        assert_eq!(policy.decide(&request(Some("bash"), Some("Write notes.txt")), None, &offered()), no);
        assert_eq!(
            PermissionPolicy::DenyAll.decide(&request(Some("mcp_bloomery_edit_file"), None), None, &offered()),
            no
        );
    }

    #[test]
    fn a_refusal_says_whether_the_tool_is_not_offered_or_every_tool_is_refused() {
        // Catches a refusal told to whoever watches under the wrong reason, so a UI blames the agent's tool for a
        // policy that refuses everything, or says a refused call was not offered when it was.
        let built_in = request(Some("run_command"), Some("Run ls"));
        let own = request(Some("mcp__bloomery__edit_file"), None);

        let policy = PermissionPolicy::OfferedToolsOnly;
        assert_eq!(policy.verdict(&built_in, None, &offered()), Verdict::Refused(Refusal::NotOffered));
        assert_eq!(policy.verdict(&own, None, &offered()), Verdict::Allowed);
        assert_eq!(PermissionPolicy::DenyAll.verdict(&own, None, &offered()), Verdict::Refused(Refusal::DenyAll));
    }

    #[test]
    fn a_request_with_no_option_to_choose_is_cancelled() {
        // Catches a refusal answered with an option of the wrong kind, or none at all, which leaves the agent waiting.
        let mut refusing = request(Some("bash"), Some("Run a command"));
        refusing.options.retain(|option| option.kind.as_deref() == Some("allow_once"));

        assert_eq!(
            PermissionPolicy::OfferedToolsOnly.decide(&refusing, None, &offered()),
            PermissionDecision::Cancelled
        );
    }

    #[test]
    fn fixed_colony_tools_require_server_prefix_and_offered_membership() {
        // Catches an unbound session accidentally allowing fixed colony tools, or a colony-bound session accepting
        // unprefixed built-in tool names that collide with `list_agents` or `call_agent_tool`.
        let colony_offered: Vec<ToolName> = crate::FIXED_COLONY_TOOL_NAMES
            .iter()
            .map(|name| ToolName::parse(name).expect("valid colony tool name"))
            .collect();
        let policy = PermissionPolicy::OfferedToolsOnly;

        for name in crate::FIXED_COLONY_TOOL_NAMES {
            let prefixed = aethereal_data::text!("mcp__bloomery__{name}");
            assert_eq!(
                policy.verdict(&request(Some(prefixed.as_str()), None), None, &colony_offered),
                Verdict::Allowed
            );
            assert_eq!(
                policy.verdict(&request(Some(name), None), None, &colony_offered),
                Verdict::Refused(Refusal::NotOffered)
            );
            assert_eq!(
                policy.verdict(&request(Some(prefixed.as_str()), None), None, &offered()),
                Verdict::Refused(Refusal::NotOffered)
            );
        }
    }
}

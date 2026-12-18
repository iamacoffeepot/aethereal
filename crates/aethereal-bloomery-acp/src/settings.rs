//! The peer driver's settings, the section `bloomery_acp` (ADR-0070).

use crate::PermissionPolicy;
use aethereal_data::{Plain, Str, text};

/// The peer driver's section, `bloomery_acp`: where its agents' sessions work, and how it answers their permission
/// requests. How much of a request the sessions' tools are served past is the `mcp` section's.
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "bloomery.acp.settings")]
#[settings]
pub struct AcpSessionsSettings {
    /// The absolute directory each agent's session works in, as ACP's `session/new` names it.
    pub working_dir: Str,
    /// How an agent's permission requests are answered.
    pub permission_policy: PermissionPolicy,
    /// When true, eagerly starts and initializes each open agent session before its first user prompt.
    pub prewarm: bool,
}

impl Default for AcpSessionsSettings {
    fn default() -> Self {
        Self { working_dir: text!("/"), permission_policy: PermissionPolicy::default(), prewarm: false }
    }
}

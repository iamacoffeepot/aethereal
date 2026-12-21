//! The peer driver's settings, the section `bloomery_acp` (ADR-0070).

use crate::PermissionPolicy;
use aethereal_data::{Plain, Str, text};

/// Whether idle ACP subprocesses automatically hibernate to reclaim memory after a period of inactivity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.idle_hibernation")]
pub enum IdleHibernation {
    /// Keep warm ACP subprocesses alive until the session ends or is explicitly hibernated.
    #[default]
    Disabled,
    /// Stop an idle ACP subprocess after `seconds` seconds without a prompt; the session stays idle in the journal and
    /// resumes via ACP `session/load` on the next prompt.
    AfterSeconds(u64),
}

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
    /// Idle hibernation policy for warm ACP subprocesses.
    pub idle_hibernation: IdleHibernation,
    /// When true, coordinators may compact a session before hibernating it. Defaults to false.
    pub auto_compact_on_hibernate: bool,
}

impl Default for AcpSessionsSettings {
    fn default() -> Self {
        Self {
            working_dir: text!("/"),
            permission_policy: PermissionPolicy::default(),
            prewarm: false,
            idle_hibernation: IdleHibernation::Disabled,
            auto_compact_on_hibernate: false,
        }
    }
}

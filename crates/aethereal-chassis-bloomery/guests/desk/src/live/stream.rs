//! Live [`AcpStreamEvent`] handling and authentication notice formatting for [`Desk`].

use crate::agents::ThreadStreamCompleteness;
use crate::desk_state::{AgentConnectionNotice, SessionModelChoice};
use crate::{Desk, Reported, ToolStatus};
use aethereal_acp::protocol::{AuthMethod, SessionUpdate};
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_acp::{AcpStreamEvent, ReportedModels, StreamEvent};
use aethereal_data::{Str, text};
use core::fmt::Write as _;

impl Desk {
    /// Handles a live [`AcpStreamEvent`] streamed from `AcpSessions` outside the journal.
    pub fn on_stream_event(&mut self, event: AcpStreamEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match &event.event {
            StreamEvent::SessionConnected { profile, models: ReportedModels::Known { available, .. }, .. } => {
                let available_models: Vec<Str> = available.iter().map(|model| Str::copy_str(model.as_str())).collect();
                self.cache_provider_models(profile.as_str(), &available_models);
                self.clear_profile_model_probe(profile.as_str());
            }
            StreamEvent::ProviderUnavailable { profile, .. } => {
                self.mark_profile_models_unavailable(profile.as_str());
            }
            StreamEvent::AuthRequired { .. } => {
                let active_profile = self.effective_profile_name();
                self.mark_profile_models_unavailable(active_profile.as_str());
            }
            _ => {}
        }
        let matches_main = self.active_agent.is_main() && self.link.session.follows(&event.session);
        let matches_agent = !self.active_agent.is_main() && self.followed_agent_session.matches(&event.session);
        if !matches_main && !matches_agent {
            return Ok(());
        }
        let now_seconds = turn.wall_time().secs();
        self.refresh_wall_clock(turn);
        match event.event {
            StreamEvent::Update(SessionUpdate::AgentMessageChunk { text: chunk, .. }) => {
                if !chunk.is_empty() {
                    self.mark_live_thread_streaming();
                    self.thread.stream(chunk, now_seconds);
                    self.chat_open = true;
                }
            }
            StreamEvent::Update(SessionUpdate::ToolCall { tool_call_id, name, title, status, raw_input, .. }) => {
                self.mark_live_thread_streaming();
                let status = status.as_deref().map_or(ToolStatus::Running, ToolStatus::of_acp);
                let reported = Reported { name, title: Some(title), input: raw_input };
                self.thread.tool_began(tool_call_id, &reported, status, self.moment(now_seconds));
            }
            StreamEvent::Update(SessionUpdate::ToolCallUpdate { tool_call_id, name, title, status, .. }) => {
                self.mark_live_thread_streaming();
                let status = status.as_deref().map(ToolStatus::of_acp);
                let reported = Reported { name, title, input: None };
                self.thread.tool_moved(tool_call_id, &reported, status, self.moment(now_seconds));
            }
            StreamEvent::PermissionDenied { tool_call_id, tool, .. } => {
                self.mark_live_thread_streaming();
                self.thread.tool_denied(tool_call_id, &tool, self.moment(now_seconds));
                self.chat_open = true;
            }
            StreamEvent::AuthRequired { methods, detail } => {
                let profile = self.effective_profile_name();
                self.link.auth_notice_shown = true;
                self.agent_notice = AgentConnectionNotice::AuthRequired { detail: detail.clone() };
                self.thread.notice(format_auth_notice(profile.as_str(), &methods, detail.as_str()), now_seconds);
                self.end_turn(Str::empty(), now_seconds);
            }
            StreamEvent::SessionConnected { profile, models, .. } => {
                self.agent_notice = AgentConnectionNotice::Healthy;
                let profile_str = Str::copy_str(profile.as_str());
                self.session_capabilities.profile = profile_str.clone();
                if let ReportedModels::Known { current, available } = models {
                    let current_str = Str::copy_str(current.as_str());
                    let available_models: Vec<Str> =
                        available.into_iter().map(|model| Str::copy_str(model.as_str())).collect();
                    self.cache_provider_models(profile_str.as_str(), &available_models);
                    self.session_capabilities.current_model = SessionModelChoice::Explicit(current_str);
                    self.session_capabilities.available_models = available_models;
                }
            }
            StreamEvent::SessionHibernated => {
                self.agent_notice = AgentConnectionNotice::Hibernated;
            }
            StreamEvent::SessionDetached { detail, .. } => {
                let note = if detail.is_empty() {
                    Str::from_static(
                        "**Session detached** — provider no longer lists this session. Start a new chat to continue.",
                    )
                } else {
                    text!("**Session detached:** {detail}")
                };
                self.agent_notice = AgentConnectionNotice::Detached { reason: detail };
                self.thread.notice(note, now_seconds);
                self.end_turn(Str::empty(), now_seconds);
            }
            StreamEvent::ProviderUnavailable { profile, detail } => {
                let note = if detail.is_empty() {
                    text!("**Provider `{profile}` unavailable** — check that the CLI is installed and on `PATH`.")
                } else {
                    text!("**Provider `{profile}` unavailable:** {detail}")
                };
                self.agent_notice = AgentConnectionNotice::ProviderUnavailable { detail };
                self.thread.notice(note, now_seconds);
                self.end_turn(Str::empty(), now_seconds);
            }
            StreamEvent::Update(_) | StreamEvent::StderrLine(_) => {}
        }
        self.sync_chat_clock_timer(turn)
    }

    fn mark_live_thread_streaming(&mut self) {
        if matches!(self.drawer_cache.active_thread_sync.stream, ThreadStreamCompleteness::Complete) {
            self.drawer_cache.active_thread_sync.stream = ThreadStreamCompleteness::Streaming;
        }
    }
}

/// Formats an actionable Markdown onboarding notice when the ACP agent requires sign-in (`-32000`).
fn format_auth_notice(profile: &str, methods: &[AuthMethod], detail: &str) -> Str {
    let normalized = profile.trim().to_ascii_lowercase();
    let mut out = match normalized.as_str() {
        "claude" => String::from(
            "**Sign-in required** (Claude)\n\nRun `claude auth login` in your terminal to authenticate, then send your message again.",
        ),
        "" | "agy" | "antigravity" => String::from(
            "**Sign-in required** (Antigravity)\n\nRun `agy acp --login` in your terminal to authenticate, then send your message again.",
        ),
        _ => {
            let display = crate::agent_config::provider_display_name(profile);
            format!(
                "**Sign-in required** ({display})\n\nAuthenticate `{profile}` in your terminal, then send your message again."
            )
        }
    };
    if !methods.is_empty() {
        out.push_str("\n\nAvailable authentication methods:");
        for method in methods {
            let _ = write!(out, "\n- **{}** (`{}`)", method.name.as_str(), method.id.as_str());
        }
    } else if !detail.is_empty() {
        let _ = write!(out, "\n\nDetails: {detail}");
    }

    Str::from_owned(out)
}

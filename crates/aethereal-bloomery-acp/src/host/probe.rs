//! Short-lived ACP model catalog probes (`QueryProfileModels`) on [`AcpSessions`].
//!
//! Answers immediately from [`AcpSessions::cached_profile_models`] whenever a connected session or prior probe has
//! already reported a provider's real models; otherwise opens one coalesced ACP connection (`initialize` +
//! `session/new`, then `close`) and caches the reported catalog for every future session and Draft tab.

use crate::mail::{ProfileModels, QueryProfileModels};
use crate::root::{AcpSessions, ModelProbe, ModelProbeKey, ModelProbePhase};
use crate::stream::ReportedModels;
use aethereal_acp::protocol::{
    AgentProfileName as AcpProfileName, ClientCapabilities, InitializeParams, Initialized, NewSessionParams,
    RequestFailure, SessionOpened as AcpSessionOpened,
};
use aethereal_acp::{Acp, AcpEvents, Close, Initialize, NewSession, OpenConnection, Opened};
use aethereal_actor::{Answered, Fault, Reply, Turn, path};
use aethereal_bloomery_llm::{AgentProfileName, ModelId};
use aethereal_data::{Str, text};

impl AcpSessions {
    /// Caches live models reported by a connected session and resolves any in-flight probes for `profile`.
    pub fn record_connected_profile_models(
        &mut self,
        profile: &AgentProfileName,
        models: &ReportedModels,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let ReportedModels::Known { current, available } = models else {
            return Ok(());
        };
        self.cached_profile_models.insert(profile.clone(), models.clone());
        let reply = ProfileModels::Known {
            profile: profile.clone(),
            current: Some(current.clone()),
            available: available.clone(),
        };
        self.finish_model_probe(profile, &reply, turn)
    }

    /// Answers `query` from cached live models, coalesces into an in-flight probe, or starts a fresh ACP probe.
    pub fn handle_query_profile_models(
        &mut self,
        query: QueryProfileModels,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<ProfileModels>, Fault> {
        if let Some(ReportedModels::Known { current, available }) = self.cached_profile_models.get(&query.profile) {
            return Ok(Reply::Now(ProfileModels::Known {
                profile: query.profile,
                current: Some(current.clone()),
                available: available.clone(),
            }));
        }
        if let Some(probe) = self.model_probes.iter_mut().find(|probe| probe.profile == query.profile) {
            let (held, later) = turn.hold();
            probe.waiters.push(held);
            return Ok(Reply::Later(later));
        }
        let Ok(acp_profile) = AcpProfileName::parse(Str::copy_str(query.profile.as_str())) else {
            return Ok(Reply::Now(ProfileModels::Unavailable {
                profile: query.profile,
                detail: Str::from_static("invalid ACP profile name"),
            }));
        };
        let (held, later) = turn.hold();
        let open = OpenConnection {
            profile: acp_profile,
            working_dir: Some(self.settings.working_dir.clone()),
            listener: turn.me().protocol::<AcpEvents>(),
        };
        turn.to(path::<Acp>(())).ask(&open, &ModelProbeKey { profile: query.profile.clone() })?;
        self.model_probes.push(ModelProbe {
            profile: query.profile,
            phase: ModelProbePhase::Opening,
            waiters: vec![held],
        });

        Ok(Reply::Later(later))
    }

    /// Advances a live model probe once `Acp::OpenConnection` answers.
    pub fn handle_probe_opened(
        &mut self,
        (answered, key): (Answered<Opened>, ModelProbeKey),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(probe) = self.model_probes.iter_mut().find(|probe| probe.profile == key.profile) else {
            if let Answered::Yes(Opened::Connected(connection)) = answered {
                let _ = turn.to(connection).send(&Close);
            }
            return Ok(());
        };
        let connection = match answered {
            Answered::Yes(Opened::Connected(connection)) => connection,
            Answered::Yes(Opened::Refused(refused)) => {
                let reply = ProfileModels::Unavailable {
                    profile: key.profile.clone(),
                    detail: text!("provider did not start: {refused:?}"),
                };
                return self.finish_model_probe(&key.profile, &reply, turn);
            }
            Answered::No(unanswered) => {
                let reply = ProfileModels::Unavailable {
                    profile: key.profile.clone(),
                    detail: text!("provider did not answer: {unanswered:?}"),
                };
                return self.finish_model_probe(&key.profile, &reply, turn);
            }
        };
        turn.to(connection).ask(&Initialize(InitializeParams::new(ClientCapabilities::default())), &key)?;
        probe.phase = ModelProbePhase::Initializing { connection };

        Ok(())
    }

    /// Advances a live model probe once `AcpConnection::Initialize` answers.
    pub fn handle_probe_initialized(
        &mut self,
        (answered, key): (Answered<Initialized>, ModelProbeKey),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let connection = match self.model_probes.iter().find(|probe| probe.profile == key.profile) {
            Some(ModelProbe { phase: ModelProbePhase::Initializing { connection }, .. }) => *connection,
            _ => return Ok(()),
        };
        match answered {
            Answered::Yes(Initialized::Ready(_)) => {
                let params = NewSessionParams { cwd: self.settings.working_dir.clone(), mcp_servers: Vec::new() };
                turn.to(connection).ask(&NewSession(params), &key)?;
                if let Some(probe) = self.model_probes.iter_mut().find(|probe| probe.profile == key.profile) {
                    probe.phase = ModelProbePhase::Joining { connection };
                }
                Ok(())
            }
            Answered::Yes(Initialized::Failed(RequestFailure::Rpc(error))) if error.is_auth_required() => {
                let reply = ProfileModels::AuthRequired { profile: key.profile.clone(), detail: error.message };
                self.finish_model_probe(&key.profile, &reply, turn)
            }
            Answered::Yes(Initialized::Failed(failure)) => {
                let reply = ProfileModels::Unavailable {
                    profile: key.profile.clone(),
                    detail: text!("initialize failed: {failure:?}"),
                };
                self.finish_model_probe(&key.profile, &reply, turn)
            }
            Answered::No(unanswered) => {
                let reply = ProfileModels::Unavailable {
                    profile: key.profile.clone(),
                    detail: text!("initialize unanswered: {unanswered:?}"),
                };
                self.finish_model_probe(&key.profile, &reply, turn)
            }
        }
    }

    /// Completes a live model probe once `AcpConnection::NewSession` answers with `available_models`.
    pub fn handle_probe_session_opened(
        &mut self,
        (answered, key): (Answered<AcpSessionOpened>, ModelProbeKey),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if !self.model_probes.iter().any(|probe| probe.profile == key.profile) {
            return Ok(());
        }
        let reply = match answered {
            Answered::Yes(AcpSessionOpened::Ready(created)) => {
                let mut available: Vec<ModelId> =
                    created.available_models.iter().filter_map(|raw| ModelId::parse(raw.as_str()).ok()).collect();
                let current = created
                    .current_model
                    .as_deref()
                    .and_then(|raw| ModelId::parse(raw).ok())
                    .or_else(|| available.first().cloned());
                if let Some(current_id) = &current {
                    if !available.contains(current_id) {
                        available.insert(0, current_id.clone());
                    }
                    self.cached_profile_models.insert(
                        key.profile.clone(),
                        ReportedModels::Known { current: current_id.clone(), available: available.clone() },
                    );
                }
                ProfileModels::Known { profile: key.profile.clone(), current, available }
            }
            Answered::Yes(AcpSessionOpened::Failed(RequestFailure::Rpc(error))) if error.is_auth_required() => {
                ProfileModels::AuthRequired { profile: key.profile.clone(), detail: error.message }
            }
            Answered::Yes(AcpSessionOpened::Failed(failure)) => ProfileModels::Unavailable {
                profile: key.profile.clone(),
                detail: text!("session/new failed: {failure:?}"),
            },
            Answered::No(unanswered) => ProfileModels::Unavailable {
                profile: key.profile.clone(),
                detail: text!("session/new unanswered: {unanswered:?}"),
            },
        };

        self.finish_model_probe(&key.profile, &reply, turn)
    }

    fn finish_model_probe(
        &mut self,
        profile: &AgentProfileName,
        reply: &ProfileModels,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(index) = self.model_probes.iter().position(|probe| &probe.profile == profile) else {
            return Ok(());
        };
        let probe = self.model_probes.swap_remove(index);
        match probe.phase {
            ModelProbePhase::Opening => {}
            ModelProbePhase::Initializing { connection } | ModelProbePhase::Joining { connection } => {
                let _ = turn.to(connection).send(&Close);
            }
        }
        for held in probe.waiters {
            turn.answer(held, reply)?;
        }

        Ok(())
    }
}

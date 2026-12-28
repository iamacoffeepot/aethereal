//! Dynamic `(profile, model, effort)` picker, queued mid-turn config handoff, runtime hibernation/LRU preferences,
//! and full-stage `StageLens::History` browser logic for [`Desk`].

use super::desk_state::{ActiveAgent, HistoryFilter, PendingAgentConfig, SessionModelChoice};
use super::items::{
    ConfigOptionItem, EffortLevel, HistoryAgentItem, ModelSubmenuItem, ProviderOptionItem, StageLens, clamp_chip_label,
};
use super::live::DeskModelQuery;
use super::{Desk, ModelProbeStatus};
use aethereal_actor::{Answered, Fault, Tick, Turn, path};
use aethereal_bloomery_acp::{AcpSessions, ProfileModels, QueryProfileModels};
use aethereal_bloomery_desk_ui::marks;
use aethereal_bloomery_desk_ui::styles;
use aethereal_bloomery_llm::AgentProfileName;
use aethereal_bloomery_stage::{
    AgentId, StageAgentAction, StageAgentRoster, StageAgentRuntimeSettings, StageAgentScope, StageBusCommand,
    StageHibernationPolicy, StageThoughtLevel,
};
use aethereal_data::{Str, text};
use aethereal_render::text::Colour;
use aethereal_ui::prelude::SvgSource;
use core::f32::consts::TAU;
use core::mem;

impl Desk {
    /// Dynamic list of ACP provider profiles discovered from `Acp::ListProfiles` via `StageBus`.
    #[must_use]
    pub fn available_profiles(&self) -> &[Str] {
        &self.stage_hub.available_profiles
    }

    #[must_use]
    pub fn has_available_profiles(&self) -> bool {
        !self.stage_hub.available_profiles.is_empty()
    }

    #[must_use]
    pub fn has_available_models(&self) -> bool {
        !self.effective_available_models().is_empty()
    }

    /// Caches live ACP-reported models for `profile` so new Draft tabs and subsequent sessions keep real provider
    /// model catalogs immediately without collapsing back to `Default`.
    pub fn cache_provider_models(&mut self, profile: &str, models: &[Str]) {
        if models.is_empty() {
            return;
        }
        let key = normalize_profile_key(profile);
        if let Some((_, slot)) = self.provider_model_catalog.iter_mut().find(|(existing, _)| existing == &key) {
            *slot = models.to_vec();
        } else {
            self.provider_model_catalog.push((key, models.to_vec()));
        }
    }

    /// Effective model catalog for the active provider: live ACP-reported models on this session, else cached live
    /// models for this provider profile. Never synthesizes hardcoded fallback model names.
    #[must_use]
    pub fn effective_available_models(&self) -> Vec<Str> {
        if !self.session_capabilities.available_models.is_empty() {
            return self.session_capabilities.available_models.clone();
        }
        let profile = self.effective_profile_name();
        let key = normalize_profile_key(profile.as_str());
        if let Some((_, cached)) = self.provider_model_catalog.iter().find(|(existing, _)| existing == &key) {
            if !cached.is_empty() {
                return cached.clone();
            }
        }
        Vec::new()
    }

    /// Whether the active provider's live ACP model catalog is still loading (not yet reported and not errored).
    #[must_use]
    pub fn is_loading_models(&self) -> bool {
        if self.is_sandbox()
            || self.agent_notice.is_severe()
            || self.effective_model_choice().as_str().is_some()
            || !self.effective_available_models().is_empty()
        {
            return false;
        }
        let profile = self.effective_profile_name();
        let key = normalize_profile_key(profile.as_str());
        self.runtime_sync
            .model_probes
            .iter()
            .find(|(existing, _)| existing == &key)
            .is_some_and(|(_, status)| matches!(status, ModelProbeStatus::Loading | ModelProbeStatus::AwaitingStream))
    }

    /// Whether any live `QueryProfileModels` RPC is currently in flight to `AcpSessions` (drives spinner animation).
    #[must_use]
    pub fn has_in_flight_model_probe(&self) -> bool {
        self.runtime_sync.model_probes.iter().any(|(_, status)| *status == ModelProbeStatus::Loading)
    }

    /// Whether the model picker popover should display its quiet `"Loading models…"` spinner row.
    #[must_use]
    pub fn show_model_loading_row(&self) -> bool {
        self.is_loading_models()
    }

    /// Whether the model picker popover should display the selectable model list.
    #[must_use]
    pub fn show_model_picker_list(&self) -> bool {
        !self.is_loading_models()
    }

    /// Minimal circular loading arc SVG shown beside `"Loading…"` while awaiting live ACP models.
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn model_spinner_icon(&self) -> SvgSource {
        marks::spinner()
    }

    /// Quantized rotation angle in radians for the inline model-loading spinner (`1.0s` full turn at 8 Hz).
    #[must_use]
    pub fn model_spinner_angle(&self) -> f32 {
        const SPINNER_CYCLE_NANOS: u64 = 1_000_000_000;
        if !self.has_in_flight_model_probe() {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let phase = (self.animation_nanos() % SPINNER_CYCLE_NANOS) as f32 / SPINNER_CYCLE_NANOS as f32;
        phase * TAU
    }

    /// Clears any loading/unavailable probe status once live ACP models arrive for `profile`.
    pub fn clear_profile_model_probe(&mut self, profile: &str) {
        let key = normalize_profile_key(profile);
        self.runtime_sync.model_probes.retain(|(existing, _)| existing != &key);
    }

    /// Marks `profile`'s live model catalog unavailable so the loading spinner settles quietly to `"Default"`.
    pub fn mark_profile_models_unavailable(&mut self, profile: &str) {
        let key = normalize_profile_key(profile);
        self.set_profile_model_probe_status(&key, ModelProbeStatus::Unavailable);
    }

    fn set_profile_model_probe_status(&mut self, key: &Str, status: ModelProbeStatus) {
        if let Some((_, slot)) = self.runtime_sync.model_probes.iter_mut().find(|(existing, _)| existing == key) {
            *slot = status;
        } else {
            self.runtime_sync.model_probes.push((key.clone(), status));
        }
    }

    /// Queries `AcpSessions` for `profile`'s real live model catalog when not yet cached and not already probed.
    pub fn ensure_profile_models_queried(&mut self, profile: &str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        let key = normalize_profile_key(profile);
        if self.provider_model_catalog.iter().any(|(existing, models)| existing == &key && !models.is_empty()) {
            self.clear_profile_model_probe(key.as_str());
            return Ok(());
        }
        if self.runtime_sync.model_probes.iter().any(|(existing, _)| existing == &key) {
            return Ok(());
        }
        let Ok(agent_profile) = AgentProfileName::parse(key.as_str()) else {
            return Ok(());
        };
        self.set_profile_model_probe_status(&key, ModelProbeStatus::Loading);
        turn.subscribe::<Tick>();
        turn.to(path::<AcpSessions>(()))
            .ask(&QueryProfileModels { profile: agent_profile }, &DeskModelQuery { profile: key })?;
        Ok(())
    }

    /// Handles the live `AcpSessions::QueryProfileModels` reply for `query.profile`.
    pub fn on_profile_models_queried(&mut self, answered: Answered<ProfileModels>, query: &DeskModelQuery) {
        match answered {
            Answered::Yes(ProfileModels::Known { profile, current, available }) => {
                let models: Vec<Str> = available.iter().map(|model| Str::copy_str(model.as_str())).collect();
                if !models.is_empty() {
                    self.cache_provider_models(profile.as_str(), &models);
                }
                self.clear_profile_model_probe(profile.as_str());
                let active_key = normalize_profile_key(self.effective_profile_name().as_str());
                if active_key == normalize_profile_key(profile.as_str())
                    && self.session_capabilities.available_models.is_empty()
                {
                    self.session_capabilities.profile = Str::copy_str(profile.as_str());
                    if let Some(current_id) = current {
                        self.session_capabilities.current_model =
                            SessionModelChoice::Explicit(Str::copy_str(current_id.as_str()));
                    }
                    self.session_capabilities.available_models = models;
                }
            }
            Answered::Yes(ProfileModels::AuthRequired { profile, .. } | ProfileModels::Unavailable { profile, .. }) => {
                self.mark_profile_models_unavailable(profile.as_str());
            }
            Answered::No(_) => {
                // No `AcpSessions` actor is mounted (such as a standalone UI bench): stay in `AwaitingStream` so the
                // UI shows `"Loading…"` until a live `SessionConnected` event arrives without burning idle `Tick`s.
                let already_known = self
                    .provider_model_catalog
                    .iter()
                    .any(|(existing, models)| existing == &query.profile && !models.is_empty());
                if !already_known {
                    self.set_profile_model_probe_status(&query.profile, ModelProbeStatus::AwaitingStream);
                }
            }
        }
    }

    /// Effective profile name for the active chat (selected override, active agent profile, reported profile, or first).
    #[must_use]
    pub fn effective_profile_name(&self) -> Str {
        if !self.selected_profile.is_empty() {
            return self.selected_profile.clone();
        }
        if let Some(agent) = self.active_agent_summary() {
            if !agent.profile.is_empty() {
                return agent.profile.clone();
            }
        }
        if !self.session_capabilities.profile.is_empty() {
            return self.session_capabilities.profile.clone();
        }
        self.stage_hub.available_profiles.first().cloned().unwrap_or_else(Str::empty)
    }

    /// Effective model choice for the active chat (explicit selection, active agent model, or reported current model).
    #[must_use]
    pub fn effective_model_choice(&self) -> SessionModelChoice {
        if self.selected_model != SessionModelChoice::ProviderDefault {
            return self.selected_model.clone();
        }
        if let Some(agent) = self.active_agent_summary() {
            if !agent.model.is_empty() {
                return SessionModelChoice::Explicit(agent.model.clone());
            }
        }
        self.session_capabilities.current_model.clone()
    }

    /// Compact composer footer chip label showing active `(profile · model · effort)` or effort when no capabilities
    /// have been reported yet.
    #[must_use]
    pub fn composer_config_label(&self) -> Str {
        let profile = self.effective_profile_name();
        let model = self.effective_model_choice();
        format_config_summary(profile.as_str(), model.as_str(), self.effort)
    }

    /// Caption at the top of the composer config popover.
    #[must_use]
    pub fn effort_popover_caption(&self) -> Str {
        let profile = self.effective_profile_name();
        if profile.is_empty() {
            Str::from_static("REASONING EFFORT")
        } else {
            text!("{} · REASONING EFFORT", provider_display_name(profile.as_str()).as_str().to_ascii_uppercase())
        }
    }

    #[must_use]
    pub const fn has_pending_config(&self) -> bool {
        self.pending_agent_config.is_queued()
    }

    #[must_use]
    pub fn pending_config_caption(&self) -> Str {
        match &self.pending_agent_config {
            PendingAgentConfig::None => Str::empty(),
            PendingAgentConfig::Queued { profile, model, effort } => {
                let summary = format_config_summary(profile.as_str(), model.as_str(), *effort);
                text!("Next turn: {summary}")
            }
        }
    }

    /// Dynamic provider options inside the composer config popover with friendly names, muted vendor subtitles, and
    /// original monochrome geometric marks.
    #[must_use]
    pub fn profile_picker_items(&self) -> Vec<ProviderOptionItem> {
        let current = self.effective_profile_name();
        self.stage_hub
            .available_profiles
            .iter()
            .enumerate()
            .map(|(idx, profile)| {
                let subtitle = provider_vendor_subtitle(profile.as_str());
                let has_subtitle = !subtitle.is_empty();
                ProviderOptionItem {
                    id: u64::try_from(idx).unwrap_or(0),
                    label: provider_display_name(profile.as_str()),
                    subtitle,
                    has_subtitle,
                    icon: marks::provider_icon(profile.as_str()),
                    active: current.as_str() == profile.as_str(),
                }
            })
            .collect()
    }

    /// Dynamic model options inside the composer config popover (`0` = Provider default, `1..` = effective models).
    #[must_use]
    pub fn model_picker_items(&self) -> Vec<ConfigOptionItem> {
        let models = self.effective_available_models();
        if models.is_empty() {
            return Vec::new();
        }
        let current = self.effective_model_choice();
        let mut items = Vec::with_capacity(models.len() + 1);
        items.push(ConfigOptionItem {
            id: 0,
            label: Str::from_static("Provider default"),
            active: self.selected_model == SessionModelChoice::ProviderDefault && current.as_str().is_none(),
        });
        for (idx, model) in models.iter().enumerate() {
            items.push(ConfigOptionItem {
                id: u64::try_from(idx + 1).unwrap_or(1),
                label: model.clone(),
                active: current.as_str() == Some(model.as_str()),
            });
        }
        items
    }

    /// Selects a provider profile by its picker index. Locked once an agent session has initialized (editable in Draft).
    pub fn select_profile_by_index(&mut self, index: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let ActiveAgent::Agent(_) = self.active_agent {
            return Ok(());
        }
        let Some(idx) = usize::try_from(index).ok() else {
            return Ok(());
        };
        let Some(profile) = self.stage_hub.available_profiles.get(idx).cloned() else {
            return Ok(());
        };
        let changed_provider = self.effective_profile_name() != profile;
        let next_model = if changed_provider {
            SessionModelChoice::ProviderDefault
        } else {
            self.effective_model_choice()
        };
        self.apply_or_queue_config(profile, next_model, self.effort, turn)?;
        self.settle_focus();
        Ok(())
    }

    /// Selects a model by its picker index (`0` = provider default, `1..` = `effective_available_models()[id - 1]`).
    pub fn select_model_by_index(&mut self, index: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let models = self.effective_available_models();
        let next_model = if index == 0 {
            SessionModelChoice::ProviderDefault
        } else {
            let Some(idx) = usize::try_from(index.saturating_sub(1)).ok() else {
                return Ok(());
            };
            let Some(model) = models.get(idx).cloned() else {
                return Ok(());
            };
            SessionModelChoice::Explicit(model)
        };
        let profile = self.effective_profile_name();
        self.apply_or_queue_config(profile, next_model, self.effort, turn)?;
        self.settle_focus();
        Ok(())
    }

    /// Friendly provider label shown in the borderless composer provider trigger (`Antigravity`, `Claude`, `Codex`, `Gemini`).
    #[must_use]
    pub fn composer_provider_label(&self) -> Str {
        let profile = self.effective_profile_name();
        provider_display_name(profile.as_str())
    }

    /// Monochrome geometric vector mark shown beside the composer provider trigger label.
    #[must_use]
    pub fn composer_provider_icon(&self) -> SvgSource {
        let profile = self.effective_profile_name();
        marks::provider_icon(profile.as_str())
    }

    /// Ink colour for the monochrome provider icon inside the composer trigger chip.
    #[must_use]
    pub fn composer_provider_icon_colour(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if self.is_active_provider_locked() {
            palette.ink_muted
        } else {
            palette.ink_secondary
        }
    }

    /// Ink colour for one provider icon row inside the provider picker popover.
    #[must_use]
    pub fn provider_option_icon_colour(&self, active: bool) -> Colour {
        let palette = styles::chrome(self.theme);
        if active {
            palette.ink_primary
        } else {
            palette.ink_secondary
        }
    }

    /// Primary-ink model label shown in the composer `<Model Effort>` trigger (`<live model>`, `"Loading…"`, or `"Default"`).
    #[must_use]
    pub fn composer_model_label(&self) -> Str {
        if let Some(model_name) = self.effective_model_choice().as_str() {
            return compact_model_label(model_name);
        }
        if let Some(first) = self.effective_available_models().first() {
            return compact_model_label(first.as_str());
        }
        if self.is_loading_models() {
            return Str::from_static("Loading…");
        }
        Str::from_static("Default")
    }

    /// Muted-gray effort label shown beside the model name (`High` / `Med` / `Low`).
    #[must_use]
    pub fn composer_effort_label(&self) -> &'static str {
        let label = self.effort.chip_label();
        let model = self.composer_model_label();
        let lower = model.to_ascii_lowercase();
        let suffix = match self.effort {
            EffortLevel::High => "-high",
            EffortLevel::Med => "-med",
            EffortLevel::Low => "-low",
        };
        if lower.ends_with(suffix) || (self.effort == EffortLevel::Med && lower.ends_with("-medium")) {
            ""
        } else {
            label
        }
    }

    /// Model rows for the `<Model Effort>` popup, each carrying precomputed right-popout hover submenu effort keys.
    #[must_use]
    pub fn model_submenu_items(&self) -> Vec<ModelSubmenuItem> {
        let current_model = self.effective_model_choice();
        let current_effort = self.effort;
        let models = self.effective_available_models();
        if models.is_empty() {
            if self.is_loading_models() {
                return Vec::new();
            }
            return vec![ModelSubmenuItem {
                id: 0,
                label: Str::from_static("Default"),
                active: true,
                effort_high_active: current_effort == EffortLevel::High,
                effort_med_active: current_effort == EffortLevel::Med,
                effort_low_active: current_effort == EffortLevel::Low,
                high_key: 2,
                med_key: 1,
                low_key: 0,
            }];
        }
        models
            .iter()
            .enumerate()
            .map(|(idx, model)| {
                let id = u64::try_from(idx + 1).unwrap_or(1);
                let active =
                    current_model.as_str() == Some(model.as_str()) || (current_model.as_str().is_none() && idx == 0);
                ModelSubmenuItem {
                    id,
                    label: compact_model_label(model.as_str()),
                    active,
                    effort_high_active: active && current_effort == EffortLevel::High,
                    effort_med_active: active && current_effort == EffortLevel::Med,
                    effort_low_active: active && current_effort == EffortLevel::Low,
                    high_key: (id << 2) | 2,
                    med_key: (id << 2) | 1,
                    low_key: id << 2,
                }
            })
            .collect()
    }

    /// Selects a model with sticky last-used effort when the user clicks a model row directly.
    pub fn select_model_with_sticky_effort(&mut self, index: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let sticky_effort = self.last_used_agent_config.effort;
        self.effort = sticky_effort;
        let next_model = self.model_choice_for_picker_index(index);
        self.last_used_agent_config.model = next_model.clone();
        let profile = self.effective_profile_name();
        self.apply_or_queue_config(profile, next_model, sticky_effort, turn)?;
        self.settle_focus();
        Ok(())
    }

    /// Selects both `(model, effort)` in one click from the model row's right-popout Effort hover submenu.
    pub fn select_model_and_effort_key(&mut self, key: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let model_index = key >> 2;
        let effort = match key & 0b11 {
            0 => EffortLevel::Low,
            1 => EffortLevel::Med,
            _ => EffortLevel::High,
        };
        let next_model = self.model_choice_for_picker_index(model_index);
        self.effort = effort;
        self.last_used_agent_config.effort = effort;
        self.last_used_agent_config.model = next_model.clone();
        let profile = self.effective_profile_name();
        self.apply_or_queue_config(profile, next_model, effort, turn)?;
        self.settle_focus();
        Ok(())
    }

    fn model_choice_for_picker_index(&self, index: u64) -> SessionModelChoice {
        if index == 0 {
            return SessionModelChoice::ProviderDefault;
        }
        let Some(idx) = usize::try_from(index.saturating_sub(1)).ok() else {
            return SessionModelChoice::ProviderDefault;
        };
        self.effective_available_models()
            .get(idx)
            .cloned()
            .map_or(SessionModelChoice::ProviderDefault, SessionModelChoice::Explicit)
    }

    /// Selects reasoning effort (`Low` / `Med` / `High`), queuing for next turn if a turn is currently running.
    pub fn select_effort_level(&mut self, effort: EffortLevel, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.effort = effort;
        let profile = self.effective_profile_name();
        let model = self.effective_model_choice();
        self.apply_or_queue_config(profile, model, effort, turn)?;
        self.settle_focus();
        Ok(())
    }

    /// Applies `(profile, model, effort)` immediately when idle, or queues it until the running turn settles.
    pub fn apply_or_queue_config(
        &mut self,
        profile: Str,
        model: SessionModelChoice,
        effort: EffortLevel,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.is_waiting() {
            self.pending_agent_config = PendingAgentConfig::Queued { profile, model, effort };
            return Ok(());
        }
        self.apply_config_now(&profile, &model, effort, turn)
    }

    /// Applies any queued `(profile, model, effort)` selection once the active turn finishes.
    pub fn flush_pending_agent_config(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let pending = mem::take(&mut self.pending_agent_config);
        if let PendingAgentConfig::Queued { profile, model, effort } = pending {
            self.apply_config_now(&profile, &model, effort, turn)?;
        }
        Ok(())
    }

    fn apply_config_now(
        &mut self,
        profile: &Str,
        model: &SessionModelChoice,
        effort: EffortLevel,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let provider_changed = !profile.is_empty()
            && !self.session_capabilities.profile.is_empty()
            && self.session_capabilities.profile != *profile;
        if !profile.is_empty() {
            self.selected_profile = profile.clone();
            self.last_used_agent_config.profile = profile.clone();
        }
        self.selected_model = model.clone();
        self.effort = effort;
        self.last_used_agent_config.model = model.clone();
        self.last_used_agent_config.effort = effort;
        if provider_changed {
            self.session_capabilities.clear();
            self.session_capabilities.profile = profile.clone();
        }

        if let ActiveAgent::Draft(draft_id) = self.active_agent {
            if let Some(draft) = self.draft_agent_tabs.iter_mut().find(|tab| tab.id == draft_id) {
                if !profile.is_empty() {
                    draft.profile = profile.clone();
                }
                draft.model = model.clone();
                draft.effort = effort;
            }
            if !profile.is_empty() {
                self.ensure_profile_models_queried(profile.as_str(), turn)?;
            }
            return Ok(());
        }

        let thought_level = effort_to_stage_thought(effort);
        if let ActiveAgent::Agent(agent_id) = self.active_agent {
            let wire_profile = if profile.is_empty() {
                self.active_agent_summary().map_or_else(Str::empty, |item| item.profile.clone())
            } else {
                profile.clone()
            };
            let action = StageAgentAction::SwitchConfig {
                agent_id,
                profile: wire_profile,
                model: model.to_wire(),
                thought_level,
            };
            self.send_stage_command(&StageBusCommand::Agent(action), turn)?;
            let now_secs = turn.wall_time().secs();
            self.wall_now_secs = now_secs;
            let summary = self.composer_config_label();
            self.thread.notice(text!("*Switched agent config to {summary}.*"), now_secs);
            return Ok(());
        }

        self.push_session_config(turn)
    }

    /// Compacts context for the active agent (or Main) while keeping full visible history in the thread.
    pub fn trigger_compact(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let now_secs = turn.wall_time().secs();
        self.wall_now_secs = now_secs;
        match self.active_agent {
            ActiveAgent::Agent(agent_id) => {
                let next_gen = self.active_agent_summary().map_or(2, |item| item.session.generation.saturating_add(1));
                let action = StageAgentAction::Compact { agent_id };
                self.send_stage_command(&StageBusCommand::Agent(action), turn)?;
                self.thread.notice(
                    text!("*Compacted context into generation {next_gen} — full history stays visible above.*"),
                    now_secs,
                );
            }
            ActiveAgent::Main => {
                self.mark_main_session_ended();
                self.thread.notice(
                    Str::from_static(
                        "*Context compacted — next turn opens a fresh generation while keeping this transcript.*",
                    ),
                    now_secs,
                );
            }
            ActiveAgent::Draft(_) => {
                self.thread.notice(Str::from_static("*Draft tab has no active context to compact yet.*"), now_secs);
            }
        }
        Ok(())
    }

    /// Requests immediate subprocess hibernation for the active agent (or Main) without losing durable state.
    pub fn trigger_hibernate(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let now_secs = turn.wall_time().secs();
        self.wall_now_secs = now_secs;
        match self.active_agent {
            ActiveAgent::Agent(agent_id) => {
                let action = StageAgentAction::Hibernate { agent_id };
                self.send_stage_command(&StageBusCommand::Agent(action), turn)?;
                self.thread.notice(
                    Str::from_static("*Hibernated idle agent subprocess — next message resumes seamlessly.*"),
                    now_secs,
                );
            }
            ActiveAgent::Main => {
                self.hibernate_main_session(turn)?;
                self.thread.notice(
                    Str::from_static("*Hibernated Main subprocess — next message resumes seamlessly.*"),
                    now_secs,
                );
            }
            ActiveAgent::Draft(_) => {
                self.thread.notice(Str::from_static("*Draft tab has no running session to hibernate.*"), now_secs);
            }
        }
        Ok(())
    }

    /// Current multi-agent runtime settings synchronized through `StageBus`.
    #[must_use]
    pub const fn runtime_settings(&self) -> StageAgentRuntimeSettings {
        self.stage_hub.runtime_settings
    }

    #[must_use]
    pub fn is_hibernation_off(&self) -> bool {
        self.stage_hub.runtime_settings.idle_hibernation == StageHibernationPolicy::Off
    }

    #[must_use]
    pub fn is_hibernation_5m(&self) -> bool {
        self.stage_hub.runtime_settings.idle_hibernation == StageHibernationPolicy::AfterSeconds(300)
    }

    #[must_use]
    pub fn is_hibernation_15m(&self) -> bool {
        self.stage_hub.runtime_settings.idle_hibernation == StageHibernationPolicy::AfterSeconds(900)
    }

    #[must_use]
    pub const fn is_auto_compact_enabled(&self) -> bool {
        self.stage_hub.runtime_settings.auto_compact_on_hibernate
    }

    #[must_use]
    pub const fn is_lru_cap_4(&self) -> bool {
        self.stage_hub.runtime_settings.active_lru_cap == 4
    }

    #[must_use]
    pub const fn is_lru_cap_8(&self) -> bool {
        self.stage_hub.runtime_settings.active_lru_cap == 8
    }

    #[must_use]
    pub const fn is_lru_cap_12(&self) -> bool {
        self.stage_hub.runtime_settings.active_lru_cap == 12
    }

    /// Updates and broadcasts multi-agent runtime settings through `StageBus`.
    pub fn update_runtime_settings(
        &mut self,
        next: StageAgentRuntimeSettings,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.stage_hub.runtime_settings = next;
        self.send_stage_command(&StageBusCommand::Agent(StageAgentAction::ConfigureRuntime(next)), turn)
    }

    #[must_use]
    pub const fn is_history_lens_active(&self) -> bool {
        matches!(self.active_lens, StageLens::History)
    }

    #[must_use]
    pub fn show_history_stage_surface(&self) -> bool {
        self.is_history_lens_active()
    }

    #[must_use]
    pub fn history_search_string(&self) -> String {
        String::from(self.history_search.as_str())
    }

    #[must_use]
    pub fn history_search_is_empty(&self) -> bool {
        self.history_search.is_empty()
    }

    #[must_use]
    pub const fn auto_compact_toggle_label(&self) -> &'static str {
        if self.stage_hub.runtime_settings.auto_compact_on_hibernate {
            "Auto-compact on hibernate: On"
        } else {
            "Auto-compact on hibernate: Off"
        }
    }

    #[must_use]
    pub const fn history_filter(&self) -> HistoryFilter {
        self.history_filter
    }

    #[must_use]
    pub const fn history_filter_is_all(&self) -> bool {
        matches!(self.history_filter, HistoryFilter::All)
    }

    #[must_use]
    pub const fn history_filter_is_recent(&self) -> bool {
        matches!(self.history_filter, HistoryFilter::Recent)
    }

    #[must_use]
    pub const fn history_filter_is_archived(&self) -> bool {
        matches!(self.history_filter, HistoryFilter::Archived)
    }

    /// Opens the full-stage searchable `Recent` vs `Archived` agent history browser.
    pub fn open_history_stage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_active_lens(StageLens::History, turn)?;
        self.sync_stage_rect(turn)
    }

    /// Closes the full-stage agent history browser and returns to the live stage lens.
    pub fn close_history_stage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.active_lens == StageLens::History {
            self.set_active_lens(StageLens::Game, turn)?;
            self.sync_stage_rect(turn)?;
        }
        Ok(())
    }

    /// Search-filtered `Recent` and `Archived` agents displayed in full-stage `StageLens::History`.
    #[must_use]
    pub fn history_stage_items(&self) -> Vec<HistoryAgentItem> {
        let needle = self.history_search.as_str().trim().to_ascii_lowercase();
        self.stage_hub
            .agents
            .iter()
            .filter(|agent| match self.history_filter {
                HistoryFilter::All => {
                    matches!(agent.roster, StageAgentRoster::Recent | StageAgentRoster::Archived)
                }
                HistoryFilter::Recent => agent.roster == StageAgentRoster::Recent,
                HistoryFilter::Archived => agent.roster == StageAgentRoster::Archived,
            })
            .filter(|agent| {
                if needle.is_empty() {
                    return true;
                }
                agent.title.as_str().to_ascii_lowercase().contains(&needle)
                    || agent.branch.to_ref_name().as_str().to_ascii_lowercase().contains(&needle)
                    || agent.detail.as_str().to_ascii_lowercase().contains(&needle)
                    || agent.profile.as_str().to_ascii_lowercase().contains(&needle)
                    || agent.model.as_str().to_ascii_lowercase().contains(&needle)
            })
            .map(|agent| {
                let scope_label = match agent.scope {
                    StageAgentScope::General => Str::from_static("general"),
                    StageAgentScope::Project(project) => text!("{project}"),
                };
                let model_bit = if agent.model.is_empty() {
                    agent.profile.as_str()
                } else {
                    agent.model.as_str()
                };
                let meta = text!("{scope_label} · gen {} · {model_bit}", agent.session.generation);
                let archived = agent.roster == StageAgentRoster::Archived;
                HistoryAgentItem {
                    id: u64::from(agent.id.raw()),
                    title: agent.title.clone(),
                    meta,
                    branch: agent.branch.to_ref_name(),
                    detail: agent.detail.clone(),
                    bucket_label: Str::from_static(if archived {
                        "Archived"
                    } else {
                        "Recent"
                    }),
                    archived,
                    dot_colour: self.agent_phase_colour(agent.phase),
                }
            })
            .collect()
    }

    #[must_use]
    pub fn has_history_stage_items(&self) -> bool {
        !self.history_stage_items().is_empty()
    }

    #[must_use]
    pub fn show_history_empty_state(&self) -> bool {
        self.history_stage_items().is_empty()
    }

    #[must_use]
    pub fn history_empty_label(&self) -> &'static str {
        if self.history_search.as_str().trim().is_empty() {
            match self.history_filter {
                HistoryFilter::All => "No recent or archived agents yet.",
                HistoryFilter::Recent => "No recent inactive agents.",
                HistoryFilter::Archived => "No archived agents.",
            }
        } else {
            "No agents match this search."
        }
    }

    /// Moves one agent in History into `Archived`.
    pub fn archive_agent_by_id(&mut self, raw_agent_id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        let action = StageAgentAction::SetRoster { agent_id, roster: StageAgentRoster::Archived };
        self.send_stage_command(&StageBusCommand::Agent(action), turn)
    }

    /// Soft-deletes one agent from the History UI while keeping its immutable journal intact.
    pub fn delete_agent_by_id(&mut self, raw_agent_id: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let agent_id = AgentId::new(u32::try_from(raw_agent_id).unwrap_or(0));
        let action = StageAgentAction::SetRoster { agent_id, roster: StageAgentRoster::Deleted };
        self.send_stage_command(&StageBusCommand::Agent(action), turn)
    }
}

const fn effort_to_stage_thought(effort: EffortLevel) -> StageThoughtLevel {
    match effort {
        EffortLevel::Low => StageThoughtLevel::Low,
        EffortLevel::Med => StageThoughtLevel::Medium,
        EffortLevel::High => StageThoughtLevel::High,
    }
}

fn format_config_summary(profile: &str, model: Option<&str>, effort: EffortLevel) -> Str {
    let display_profile = if profile.trim().is_empty() {
        Str::empty()
    } else {
        provider_display_name(profile)
    };
    let model_label = model.map(compact_model_label);
    Str::join_non_empty([display_profile.as_str(), model_label.as_deref().unwrap_or(""), effort.chip_label()], " · ")
}

fn compact_model_label(raw: &str) -> Str {
    clamp_chip_label(raw.trim(), 24)
}

fn normalize_profile_key(profile: &str) -> Str {
    let trimmed = profile.trim();
    if trimmed.is_empty() {
        Str::from_static("agy")
    } else {
        Str::from_owned(trimmed.to_ascii_lowercase())
    }
}

/// Maps raw ACP profile slugs (`"agy"`, `"claude"`, `"codex"`, `"gemini"`) to friendly display names.
#[must_use]
pub fn provider_display_name(profile: &str) -> Str {
    let trimmed = profile.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "" | "agy" | "antigravity" => Str::from_static("Antigravity"),
        "claude" => Str::from_static("Claude"),
        "codex" => Str::from_static("Codex"),
        "gemini" => Str::from_static("Gemini"),
        _ => {
            let mut chars = trimmed.chars();
            let Some(first) = chars.next() else {
                return Str::from_static("Antigravity");
            };
            let mut titled = String::with_capacity(trimmed.len());
            for upper in first.to_uppercase() {
                titled.push(upper);
            }
            titled.push_str(chars.as_str());
            Str::from_owned(titled)
        }
    }
}

/// Optional muted vendor subtitle shown beside known providers in the composer provider picker.
#[must_use]
pub fn provider_vendor_subtitle(profile: &str) -> Str {
    match profile.trim().to_ascii_lowercase().as_str() {
        "" | "agy" | "antigravity" | "gemini" => Str::from_static("Google"),
        "claude" => Str::from_static("Anthropic"),
        "codex" => Str::from_static("OpenAI"),
        _ => Str::empty(),
    }
}

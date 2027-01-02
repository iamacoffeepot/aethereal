//! `Settings -> Agents` direct `AcpProfiles`, `ReviewQueue`, `StageBus`, and `ColonyControl` management plus parent sync.

use crate::Settings;
use aethereal_acp::{ListProfiles, ProfileList};
use aethereal_actor::{Answered, Beginning, Fault, Turn};
use aethereal_bloomery_agent::{ColonyAction, ColonyArchivePolicy, ColonyCompactThreshold, ColonyIdleHibernate};
use aethereal_bloomery_desk_ui::settings::{
    SettingsColonyPrefs, SettingsCompaction, SettingsEphemeralArchive, SettingsIdleCacheTtl, SettingsParentEvent,
    SettingsTab, provider_display_name,
};
use aethereal_bloomery_stage::{
    ReviewAction, StageAgentAction, StageAgentRuntimeSettings, StageHibernationPolicy, SteeringCadence,
};
use aethereal_data::{Plain, Str, text};

/// Ask context for querying available ACP provider profiles directly from `Acp as AcpProfiles`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.settings.acp_profiles_ask")]
pub struct SettingsAcpProfilesAsk;

/// Display row for one per-`(provider, model)` compaction & cache-TTL rule inside `Settings -> Agents`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelTtlRowItem {
    pub id: u64,
    pub target_label: Str,
    pub compaction_label: Str,
    pub ttl_label: Str,
}

impl Settings {
    /// Queries available ACP provider profiles directly on startup.
    pub fn start_profiles_query(&self, turn: &mut Beginning<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        if let Some(acp) = self.services.acp_profiles.target() {
            turn.to(acp).ask(&ListProfiles, &SettingsAcpProfilesAsk)?;
        }

        Ok(())
    }

    /// Applies the direct [`ProfileList`] answer from `Acp as AcpProfiles`.
    pub fn on_acp_profiles_listed(&mut self, answered: Answered<ProfileList>) {
        if let Answered::Yes(list) = answered {
            self.available_profiles =
                list.profiles.into_iter().map(|profile| Str::copy_str(profile.as_str())).collect();
        }
    }

    fn update_runtime_settings(
        &mut self,
        next: StageAgentRuntimeSettings,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.runtime_settings = next;
        if !self.is_sandbox() {
            if let Some(review_queue) = self.services.review_queue.target() {
                turn.to(review_queue).send(&ReviewAction::Agent(StageAgentAction::ConfigureRuntime(next)))?;
            }
        }
        self.notify_parent(&SettingsParentEvent::RuntimeSettingsChanged(next), turn)
    }

    fn apply_steering_cadence(&mut self, cadence: SteeringCadence, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.steering_cadence = cadence;
        if !self.is_sandbox() {
            if let Some(review_queue) = self.services.review_queue.target() {
                turn.to(review_queue).send(&ReviewAction::SetSteeringCadence(cadence))?;
            }
        }
        self.notify_parent(&SettingsParentEvent::SteeringCadenceChanged(cadence), turn)
    }

    fn send_colony_settings_update(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let settings = &self.colony_prefs;
        let ephemeral_auto_archive = match settings.ephemeral_auto_archive {
            SettingsEphemeralArchive::Minutes5 => ColonyArchivePolicy::AfterSeconds(300),
            SettingsEphemeralArchive::Minutes15 => ColonyArchivePolicy::AfterSeconds(900),
            SettingsEphemeralArchive::Hour1 => ColonyArchivePolicy::AfterSeconds(3600),
            SettingsEphemeralArchive::Manual => ColonyArchivePolicy::Manual,
        };
        let compact_after_tokens = settings.model_ttl_rules.first().map_or(ColonyCompactThreshold::Unchanged, |rule| {
            ColonyCompactThreshold::Tokens(match rule.compaction {
                SettingsCompaction::Percent60 => 60_000,
                SettingsCompaction::Percent75 => 75_000,
                SettingsCompaction::Percent85 => 85_000,
                SettingsCompaction::Off => 0,
            })
        });
        let idle_hibernate = settings.model_ttl_rules.first().map_or(ColonyIdleHibernate::Unchanged, |rule| {
            ColonyIdleHibernate::Seconds(match rule.idle_cache_ttl {
                SettingsIdleCacheTtl::Minutes5 => 300,
                SettingsIdleCacheTtl::Minutes15 => 900,
                SettingsIdleCacheTtl::Hour1 => 3600,
            })
        });
        let action = ColonyAction::UpdateSettings {
            max_spawn_depth: settings.max_depth,
            max_autonomous_hops: settings.autonomous_turn_cap,
            ephemeral_auto_archive,
            compact_after_tokens,
            idle_hibernate,
        };
        if !self.is_sandbox() {
            if let Some(colony) = self.services.colony.target() {
                turn.to(colony).send(&action)?;
            }
        }
        let snapshot: SettingsColonyPrefs = self.colony_prefs.clone();
        self.notify_parent(&SettingsParentEvent::ColonyPrefsChanged(snapshot), turn)
    }
}

#[aethereal_ui::events]
impl Settings {
    /// Whether `Settings -> Agents` is the active Settings tab.
    #[must_use]
    pub const fn is_settings_tab_agents(&self) -> bool {
        matches!(self.tab, SettingsTab::Agents)
    }

    /// Switches Settings to the `Agents` tab.
    pub fn select_settings_tab_agents(&mut self) {
        self.tab = SettingsTab::Agents;
    }

    /// Available ACP provider profiles formatted for subtle status display.
    #[must_use]
    pub fn available_providers_summary(&self) -> Str {
        if self.available_profiles.is_empty() {
            return Str::from_static("Default studio providers");
        }
        let labels: Vec<String> = self
            .available_profiles
            .iter()
            .map(|slug| String::from(provider_display_name(slug.as_str()).as_str()))
            .collect();
        Str::from_owned(labels.join(" · "))
    }

    /// Helper sentence explaining the active Sabi steering cadence.
    #[must_use]
    pub const fn agent_guidance_cadence_hint(&self) -> &'static str {
        match self.steering_cadence {
            SteeringCadence::PerEdit => "Check agent work after each file edit.",
            SteeringCadence::PerCompile => "Check agent work at build and patch milestones.",
            SteeringCadence::PrePr => "Check agent work only before review and merge.",
        }
    }

    #[must_use]
    pub const fn is_cadence_per_edit(&self) -> bool {
        matches!(self.steering_cadence, SteeringCadence::PerEdit)
    }

    #[must_use]
    pub const fn is_cadence_per_compile(&self) -> bool {
        matches!(self.steering_cadence, SteeringCadence::PerCompile)
    }

    #[must_use]
    pub const fn is_cadence_pre_pr(&self) -> bool {
        matches!(self.steering_cadence, SteeringCadence::PrePr)
    }

    pub fn set_cadence_per_edit(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.apply_steering_cadence(SteeringCadence::PerEdit, turn)
    }

    pub fn set_cadence_per_compile(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.apply_steering_cadence(SteeringCadence::PerCompile, turn)
    }

    pub fn set_cadence_pre_pr(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.apply_steering_cadence(SteeringCadence::PrePr, turn)
    }

    #[must_use]
    pub fn is_hibernation_off(&self) -> bool {
        self.runtime_settings.idle_hibernation == StageHibernationPolicy::Off
    }

    #[must_use]
    pub fn is_hibernation_5m(&self) -> bool {
        self.runtime_settings.idle_hibernation == StageHibernationPolicy::AfterSeconds(300)
    }

    #[must_use]
    pub fn is_hibernation_15m(&self) -> bool {
        self.runtime_settings.idle_hibernation == StageHibernationPolicy::AfterSeconds(900)
    }

    #[must_use]
    pub fn is_hibernation_30m(&self) -> bool {
        self.runtime_settings.idle_hibernation == StageHibernationPolicy::AfterSeconds(1800)
    }

    #[must_use]
    pub fn is_hibernation_1h(&self) -> bool {
        self.runtime_settings.idle_hibernation == StageHibernationPolicy::AfterSeconds(3600)
    }

    pub fn set_hibernation_off(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings;
        next.idle_hibernation = StageHibernationPolicy::Off;
        self.update_runtime_settings(next, turn)
    }

    pub fn set_hibernation_5m(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings;
        next.idle_hibernation = StageHibernationPolicy::AfterSeconds(300);
        self.update_runtime_settings(next, turn)
    }

    pub fn set_hibernation_15m(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings;
        next.idle_hibernation = StageHibernationPolicy::AfterSeconds(900);
        self.update_runtime_settings(next, turn)
    }

    pub fn set_hibernation_30m(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings;
        next.idle_hibernation = StageHibernationPolicy::AfterSeconds(1800);
        self.update_runtime_settings(next, turn)
    }

    pub fn set_hibernation_1h(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings;
        next.idle_hibernation = StageHibernationPolicy::AfterSeconds(3600);
        self.update_runtime_settings(next, turn)
    }

    #[must_use]
    pub const fn is_auto_compact_enabled(&self) -> bool {
        self.runtime_settings.auto_compact_on_hibernate
    }

    #[must_use]
    pub const fn auto_compact_toggle_label(&self) -> &'static str {
        if self.runtime_settings.auto_compact_on_hibernate {
            "On"
        } else {
            "Off"
        }
    }

    pub fn toggle_auto_compact_on_hibernate(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings;
        next.auto_compact_on_hibernate = !next.auto_compact_on_hibernate;
        self.update_runtime_settings(next, turn)
    }

    #[must_use]
    pub const fn is_lru_cap_4(&self) -> bool {
        self.runtime_settings.active_lru_cap == 4
    }

    #[must_use]
    pub const fn is_lru_cap_8(&self) -> bool {
        self.runtime_settings.active_lru_cap == 8
    }

    #[must_use]
    pub const fn is_lru_cap_12(&self) -> bool {
        self.runtime_settings.active_lru_cap == 12
    }

    pub fn set_lru_cap_4(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings;
        next.active_lru_cap = 4;
        self.update_runtime_settings(next, turn)
    }

    pub fn set_lru_cap_8(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings;
        next.active_lru_cap = 8;
        self.update_runtime_settings(next, turn)
    }

    pub fn set_lru_cap_12(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut next = self.runtime_settings;
        next.active_lru_cap = 12;
        self.update_runtime_settings(next, turn)
    }

    #[must_use]
    pub const fn is_ephemeral_archive_5m(&self) -> bool {
        matches!(self.colony_prefs.ephemeral_auto_archive, SettingsEphemeralArchive::Minutes5)
    }

    #[must_use]
    pub const fn is_ephemeral_archive_15m(&self) -> bool {
        matches!(self.colony_prefs.ephemeral_auto_archive, SettingsEphemeralArchive::Minutes15)
    }

    #[must_use]
    pub const fn is_ephemeral_archive_1h(&self) -> bool {
        matches!(self.colony_prefs.ephemeral_auto_archive, SettingsEphemeralArchive::Hour1)
    }

    #[must_use]
    pub const fn is_ephemeral_archive_manual(&self) -> bool {
        matches!(self.colony_prefs.ephemeral_auto_archive, SettingsEphemeralArchive::Manual)
    }

    pub fn set_ephemeral_archive_5m(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony_prefs.ephemeral_auto_archive = SettingsEphemeralArchive::Minutes5;
        self.send_colony_settings_update(turn)
    }

    pub fn set_ephemeral_archive_15m(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony_prefs.ephemeral_auto_archive = SettingsEphemeralArchive::Minutes15;
        self.send_colony_settings_update(turn)
    }

    pub fn set_ephemeral_archive_1h(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony_prefs.ephemeral_auto_archive = SettingsEphemeralArchive::Hour1;
        self.send_colony_settings_update(turn)
    }

    pub fn set_ephemeral_archive_manual(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony_prefs.ephemeral_auto_archive = SettingsEphemeralArchive::Manual;
        self.send_colony_settings_update(turn)
    }

    #[must_use]
    pub fn settings_model_ttl_items(&self) -> Vec<ModelTtlRowItem> {
        self.colony_prefs
            .model_ttl_rules
            .iter()
            .map(|rule| ModelTtlRowItem {
                id: rule.id,
                target_label: text!("{} · {}", provider_display_name(rule.provider.as_str()), rule.model.as_str()),
                compaction_label: text!("Compact: {}", rule.compaction.label()),
                ttl_label: text!("Cache TTL: {}", rule.idle_cache_ttl.label()),
            })
            .collect()
    }

    pub fn cycle_model_ttl_compaction(&mut self, turn: &mut Turn<'_, Self>, rule_id: u64) -> Result<(), Fault> {
        if let Some(rule) = self.colony_prefs.model_ttl_rules.iter_mut().find(|rule| rule.id == rule_id) {
            rule.compaction = rule.compaction.next();
        }
        self.send_colony_settings_update(turn)
    }

    pub fn cycle_model_ttl_idle(&mut self, turn: &mut Turn<'_, Self>, rule_id: u64) -> Result<(), Fault> {
        if let Some(rule) = self.colony_prefs.model_ttl_rules.iter_mut().find(|rule| rule.id == rule_id) {
            rule.idle_cache_ttl = rule.idle_cache_ttl.next();
        }
        self.send_colony_settings_update(turn)
    }

    #[must_use]
    pub const fn is_colony_max_depth_2(&self) -> bool {
        self.colony_prefs.max_depth == 2
    }

    #[must_use]
    pub const fn is_colony_max_depth_4(&self) -> bool {
        self.colony_prefs.max_depth == 4
    }

    #[must_use]
    pub const fn is_colony_max_depth_6(&self) -> bool {
        self.colony_prefs.max_depth == 6
    }

    #[must_use]
    pub const fn is_colony_max_depth_8(&self) -> bool {
        self.colony_prefs.max_depth == 8
    }

    pub fn set_colony_max_depth_2(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony_prefs.max_depth = 2;
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_max_depth_4(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony_prefs.max_depth = 4;
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_max_depth_6(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony_prefs.max_depth = 6;
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_max_depth_8(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony_prefs.max_depth = 8;
        self.send_colony_settings_update(turn)
    }

    #[must_use]
    pub const fn is_colony_turn_cap_8(&self) -> bool {
        self.colony_prefs.autonomous_turn_cap == 8
    }

    #[must_use]
    pub const fn is_colony_turn_cap_16(&self) -> bool {
        self.colony_prefs.autonomous_turn_cap == 16
    }

    #[must_use]
    pub const fn is_colony_turn_cap_32(&self) -> bool {
        self.colony_prefs.autonomous_turn_cap == 32
    }

    #[must_use]
    pub const fn is_colony_turn_cap_64(&self) -> bool {
        self.colony_prefs.autonomous_turn_cap == 64
    }

    pub fn set_colony_turn_cap_8(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony_prefs.autonomous_turn_cap = 8;
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_turn_cap_16(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony_prefs.autonomous_turn_cap = 16;
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_turn_cap_32(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony_prefs.autonomous_turn_cap = 32;
        self.send_colony_settings_update(turn)
    }

    pub fn set_colony_turn_cap_64(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.colony_prefs.autonomous_turn_cap = 64;
        self.send_colony_settings_update(turn)
    }
}

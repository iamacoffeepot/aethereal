//! Minimal `Settings` child-actor lifecycle shell and startup `audio-prefs.json` restore for [`Desk`].
//!
//! `Desk` spawns the standalone `guests/settings` child actor ONLY when the user opens Settings, embeds it via
//! `aethereal-ui`'s native `child { ... }` slot (`CallArea::Inherit`), and terminates it immediately on close for
//! zero idle cost. All Settings UI, tabs, and direct capability subscriptions live in `aethereal-bloomery-settings`.

use crate::Desk;
use crate::colony::{ColonySettings, CompactionThreshold, EphemeralAutoArchive, IdleCacheTtl, ModelCacheTtlRule};
use aethereal_acp::{Acp, AcpProfiles};
use aethereal_actor::{ActorRef, Answered, Beginning, Ended, Fault, Level, ProtocolRef, Spawn, Turn, path, path_as};
use aethereal_audio::{Audio, AudioDeviceSelection, AudioOutputCommand};
use aethereal_bloomery_agent::{ColonyBinding, ColonyControl};
use aethereal_bloomery_desk_ui::settings::{
    AUDIO_PREFS_PATH, DaemonsControlBinding, GrantDaemonsControl, ServiceBinding, SettingsAppearance,
    SettingsColonyPrefs, SettingsCommand, SettingsCompaction, SettingsConfig, SettingsEphemeralArchive,
    SettingsGitInitialView, SettingsIdleCacheTtl, SettingsModelTtlRule, SettingsPanel, SettingsParent,
    SettingsParentEvent, SettingsServices, SettingsStageLabel, SettingsTab, decode_audio_prefs, settings_kind,
};
use aethereal_bloomery_git::GitBridge;
use aethereal_bloomery_journal::{Journal, Symbol};
use aethereal_bloomery_reactor::Reactors;
use aethereal_bloomery_stage::{ReviewQueue, StageBus, Viewers};
use aethereal_daemons::{Daemons, DaemonsQuery};
use aethereal_data::{Bound, FilePath, Plain};
use aethereal_files::{FileRead, Files, Mount, ReadFile};
use aethereal_render::draw_list::Callee;
use aethereal_ui::{Called, PinMode, Viewport};

/// Ask context for one-shot startup `audio-prefs.json` restore on `Files` (`Mount::save()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.reading_audio_prefs")]
pub struct ReadingAudioPrefs;

/// Lifecycle slot of `Desk`'s on-demand `Settings` child UI panel actor (`0` idle cost when `Closed`).
#[derive(Debug, Default, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.desk.settings_panel_slot")]
pub enum SettingsPanelSlot {
    /// Settings modal is closed and no child actor exists.
    #[default]
    Closed,
    /// Settings modal is open, backed by a live child `Settings` actor.
    Open { actor: ProtocolRef<SettingsPanel>, called: Called, generation: u64 },
}

impl SettingsPanelSlot {
    /// Whether the Settings child panel is currently open.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        matches!(self, Self::Open { .. })
    }

    /// Returns the `Called` child handle when open, for `show: self.settings_child() as called`.
    #[must_use]
    pub fn called(&self) -> Option<Called> {
        match self {
            Self::Closed => None,
            Self::Open { called, .. } => Some(called.clone()),
        }
    }

    /// Returns the live `SettingsPanel` protocol reference when open.
    #[must_use]
    pub const fn actor(&self) -> Option<ProtocolRef<SettingsPanel>> {
        match self {
            Self::Closed => None,
            Self::Open { actor, .. } => Some(*actor),
        }
    }
}

fn colony_settings_to_wire(settings: &ColonySettings) -> SettingsColonyPrefs {
    SettingsColonyPrefs {
        ephemeral_auto_archive: match settings.ephemeral_auto_archive {
            EphemeralAutoArchive::Minutes5 => SettingsEphemeralArchive::Minutes5,
            EphemeralAutoArchive::Minutes15 => SettingsEphemeralArchive::Minutes15,
            EphemeralAutoArchive::Hour1 => SettingsEphemeralArchive::Hour1,
            EphemeralAutoArchive::Manual => SettingsEphemeralArchive::Manual,
        },
        model_ttl_rules: settings
            .model_ttl_rules
            .iter()
            .map(|rule| SettingsModelTtlRule {
                id: rule.id,
                provider: rule.provider.clone(),
                model: rule.model.clone(),
                compaction: match rule.compaction {
                    CompactionThreshold::Off => SettingsCompaction::Off,
                    CompactionThreshold::Percent60 => SettingsCompaction::Percent60,
                    CompactionThreshold::Percent75 => SettingsCompaction::Percent75,
                    CompactionThreshold::Percent85 => SettingsCompaction::Percent85,
                },
                idle_cache_ttl: match rule.idle_cache_ttl {
                    IdleCacheTtl::Minutes5 => SettingsIdleCacheTtl::Minutes5,
                    IdleCacheTtl::Minutes15 => SettingsIdleCacheTtl::Minutes15,
                    IdleCacheTtl::Hour1 => SettingsIdleCacheTtl::Hour1,
                },
            })
            .collect(),
        max_depth: settings.max_depth,
        autonomous_turn_cap: settings.autonomous_turn_cap,
    }
}

fn colony_settings_from_wire(wire: &SettingsColonyPrefs) -> ColonySettings {
    ColonySettings {
        ephemeral_auto_archive: match wire.ephemeral_auto_archive {
            SettingsEphemeralArchive::Minutes5 => EphemeralAutoArchive::Minutes5,
            SettingsEphemeralArchive::Minutes15 => EphemeralAutoArchive::Minutes15,
            SettingsEphemeralArchive::Hour1 => EphemeralAutoArchive::Hour1,
            SettingsEphemeralArchive::Manual => EphemeralAutoArchive::Manual,
        },
        model_ttl_rules: wire
            .model_ttl_rules
            .iter()
            .map(|rule| ModelCacheTtlRule {
                id: rule.id,
                provider: rule.provider.clone(),
                model: rule.model.clone(),
                compaction: match rule.compaction {
                    SettingsCompaction::Off => CompactionThreshold::Off,
                    SettingsCompaction::Percent60 => CompactionThreshold::Percent60,
                    SettingsCompaction::Percent75 => CompactionThreshold::Percent75,
                    SettingsCompaction::Percent85 => CompactionThreshold::Percent85,
                },
                idle_cache_ttl: match rule.idle_cache_ttl {
                    SettingsIdleCacheTtl::Minutes5 => IdleCacheTtl::Minutes5,
                    SettingsIdleCacheTtl::Minutes15 => IdleCacheTtl::Minutes15,
                    SettingsIdleCacheTtl::Hour1 => IdleCacheTtl::Hour1,
                },
            })
            .collect(),
        max_depth: wire.max_depth,
        autonomous_turn_cap: wire.autonomous_turn_cap,
    }
}

impl Desk {
    /// Starts the one-shot startup `Files::ReadFile` load for `audio-prefs.json` on `Mount::save()`.
    pub fn start_audio_prefs_load(&self, turn: &mut Beginning<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            return Ok(());
        }
        turn.to(path::<Files>(()))
            .ask(&ReadFile { mount: Mount::save(), path: FilePath::new(AUDIO_PREFS_PATH) }, &ReadingAudioPrefs)?;

        Ok(())
    }

    /// Applies saved `audio-prefs.json` preferences directly to [`Audio`] when startup loading completes.
    pub fn on_audio_prefs_read(&self, answered: Answered<FileRead>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Answered::Yes(FileRead::Read { bytes }) = answered else {
            return Ok(());
        };
        let Some(doc) = decode_audio_prefs(turn.read(&bytes)) else {
            return Ok(());
        };
        let mut audio = turn.to(path::<Audio>(()));
        audio.send(&AudioOutputCommand::SetMasterGain(doc.master_gain))?;
        audio.send(&AudioOutputCommand::SetMuted(doc.muted))?;
        if doc.selection != AudioDeviceSelection::SystemDefault {
            audio.send(&AudioOutputCommand::SelectDevice(doc.selection))?;
        }

        Ok(())
    }

    /// Whether the Settings child panel is currently mounted and open.
    #[must_use]
    pub const fn settings_modal_open(&self) -> bool {
        self.settings_panel.is_open()
    }

    /// Whether the Studio Settings modal (`Theme`, `UI Scale`, `Dock Side`, etc.) is open.
    #[must_use]
    pub const fn prefs_menu_open(&self) -> bool {
        self.settings_panel.is_open()
    }

    /// Returns the `Called` handle of the live `Settings` child actor when open (`show: self.settings_child() as called`).
    #[must_use]
    pub fn settings_child(&self) -> Option<Called> {
        self.settings_panel.called()
    }

    /// Returns the live `SettingsPanel` protocol ref when open.
    #[must_use]
    pub const fn settings_child_actor(&self) -> Option<ProtocolRef<SettingsPanel>> {
        self.settings_panel.actor()
    }

    /// Returns the current `DaemonsControlBinding` granted by the host chassis.
    #[must_use]
    pub const fn daemons_control_binding(&self) -> DaemonsControlBinding {
        self.daemons_control
    }

    /// Stores the host-granted `DaemonsControl` capability and forwards it immediately if Settings is open.
    pub fn on_grant_daemons_control(
        &mut self,
        grant: GrantDaemonsControl,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let binding = DaemonsControlBinding::Control(grant.control);
        self.daemons_control = binding;
        if let Some(actor) = self.settings_panel.actor() {
            turn.to(actor).send(&SettingsCommand::GrantDaemonsControl(binding))?;
        }

        Ok(())
    }

    /// Forwards a newly granted [`ColonyControl`] capability if Settings is open.
    pub fn forward_colony_to_settings(
        &self,
        colony: ProtocolRef<ColonyControl>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(actor) = self.settings_panel.actor() {
            turn.to(actor).send(&SettingsCommand::GrantColony(colony))?;
        }

        Ok(())
    }

    /// Spawns (or focuses) the standalone `Settings` child actor on `tab` and `git_initial`.
    pub fn open_settings_modal(
        &mut self,
        tab: SettingsTab,
        git_initial: SettingsGitInitialView,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.close_popovers();
        if let Some(actor) = self.settings_panel.actor() {
            if matches!(tab, SettingsTab::GitRemotes) {
                turn.to(actor).send(&SettingsCommand::OpenGitEditor(git_initial))?;
            } else {
                turn.to(actor).send(&SettingsCommand::SelectTab(tab))?;
            }
            self.settle_focus();
            return Ok(());
        }

        let services = self.resolve_settings_services(turn);
        let generation = self.settings_generation.saturating_add(1);
        self.settings_generation = generation;
        let width_pixels = self.settings_modal_width_pixels();
        let height_pixels = self.settings_modal_height_pixels();
        let frame = self.ui.target().frame;
        let mode = if self.is_sandbox() {
            PinMode::Offscreen
        } else {
            PinMode::Live
        };
        let scale = self.ui.viewport().scale;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "clamped positive pixel dimensions")]
        let viewport =
            Viewport::window(width_pixels.round().max(1.0) as u32, height_pixels.round().max(1.0) as u32, scale);
        let known_branches: Vec<Symbol> =
            self.file_branches.iter().filter_map(|(name, _)| Symbol::parse(name.as_str()).ok()).collect();
        let stage_labels: Vec<SettingsStageLabel> = self
            .stage_hub
            .stages
            .iter()
            .filter_map(|stage| {
                let project = stage.id.project()?;
                if self.deleted_stages.contains(&project) {
                    return None;
                }
                Some(SettingsStageLabel { project, title: stage.title.clone() })
            })
            .collect();
        let config = SettingsConfig {
            frame,
            viewport,
            mode,
            parent: turn.me().protocol::<SettingsParent>(),
            services,
            initial_tab: tab,
            initial_git_view: git_initial,
            appearance: SettingsAppearance {
                theme: self.theme,
                ui_scale_percent: self.ui_scale_percent,
                rail_side: self.rail_side,
            },
            runtime_settings: self.drawer_cache.review.runtime_settings,
            steering_cadence: self.drawer_cache.review.steering_cadence,
            colony_prefs: colony_settings_to_wire(&self.drawer_cache.colony.settings),
            active_branch: self.file_branch.clone(),
            active_stage: self.stage_hub.active_stage,
            known_branches,
            stage_labels,
        };
        let kind = settings_kind();
        match turn.spawn_named::<SettingsPanel>(&kind, &generation, &config) {
            Ok(actor) => {
                turn.watch(actor);
                let called = Called::named(Callee::named(&kind, &generation), actor);
                self.settings_panel = SettingsPanelSlot::Open { actor, called, generation };
            }
            Err(refused) => {
                turn.log(Level::Error, format_args!("failed to spawn Settings child actor: {refused:?}"));
            }
        }
        self.settle_focus();

        Ok(())
    }

    /// Handles a typed notification sent directly from the live `Settings` child actor.
    pub fn on_settings_parent_event(
        &mut self,
        event: SettingsParentEvent,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match event {
            SettingsParentEvent::CloseRequested => self.close_settings_modal(turn),
            SettingsParentEvent::AppearanceChanged(appearance) => {
                let theme_changed = self.theme != appearance.theme;
                let scale_changed = self.ui_scale_percent != appearance.ui_scale_percent;
                let rail_changed = self.rail_side != appearance.rail_side;
                self.theme = appearance.theme;
                self.rail_side = appearance.rail_side;
                if theme_changed {
                    self.refresh_file_view_cache();
                    self.sync_child_panel_theme(turn)?;
                    self.sync_theme_to_stage_bus(turn)?;
                }
                if scale_changed {
                    self.set_ui_scale_percent(appearance.ui_scale_percent, turn)?;
                } else if rail_changed {
                    self.sync_stage_rect(turn)?;
                }
                Ok(())
            }
            SettingsParentEvent::RuntimeSettingsChanged(next) => {
                let cap_changed = self.drawer_cache.review.runtime_settings.active_lru_cap != next.active_lru_cap;
                self.drawer_cache.review.runtime_settings = next;
                if cap_changed && !self.is_sandbox() {
                    self.rewatch_agent_roster(turn)?;
                }
                Ok(())
            }
            SettingsParentEvent::SteeringCadenceChanged(cadence) => {
                self.drawer_cache.review.steering_cadence = cadence;
                Ok(())
            }
            SettingsParentEvent::ColonyPrefsChanged(prefs) => {
                self.drawer_cache.colony.settings = colony_settings_from_wire(&prefs);
                Ok(())
            }
        }
    }

    /// Clears `settings_panel` if the child `Settings` actor ended unexpectedly.
    pub fn on_settings_child_ended(&mut self, ended: &Ended) {
        if let SettingsPanelSlot::Open { actor, .. } = &self.settings_panel {
            if actor.id() == ended.actor().id() {
                self.settings_panel = SettingsPanelSlot::Closed;
            }
        }
    }

    fn resolve_settings_services(&self, turn: &Turn<'_, Self>) -> SettingsServices {
        if self.is_sandbox() {
            return SettingsServices::default();
        }
        let colony = match self.colony_binding {
            ColonyBinding::Unbound => ServiceBinding::Unbound,
            ColonyBinding::Bound(bound) => ServiceBinding::Bound(bound),
        };
        SettingsServices {
            audio: ServiceBinding::from_option(turn.found(&path::<Audio>(())).map(ActorRef::protocol)),
            daemons_query: ServiceBinding::from_option(turn.found(&path_as::<Daemons, DaemonsQuery>(()))),
            daemons_control: self.daemons_control,
            files: ServiceBinding::from_option(turn.found(&path::<Files>(())).map(ActorRef::protocol)),
            journal: ServiceBinding::from_option(turn.found(&path::<Journal>(())).map(ActorRef::protocol)),
            acp_profiles: ServiceBinding::from_option(turn.found(&path_as::<Acp, AcpProfiles>(()))),
            reactors: ServiceBinding::from_option(turn.found(&path::<Reactors>(())).map(ActorRef::protocol)),
            git_bridge: ServiceBinding::from_option(turn.found(&path::<GitBridge>(())).map(ActorRef::protocol)),
            viewers: ServiceBinding::from_option(turn.found(&path::<Viewers>(())).map(ActorRef::protocol)),
            review_queue: ServiceBinding::from_option(turn.found(&path::<ReviewQueue>(())).map(ActorRef::protocol)),
            stage_bus: ServiceBinding::from_option(turn.found(&path::<StageBus>(())).map(ActorRef::protocol)),
            colony,
        }
    }
}

#[aethereal_ui::events]
impl Desk {
    /// Toggles the centered Studio Settings modal from the titlebar gear icon.
    pub fn toggle_settings_modal(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.settings_panel.is_open() {
            self.close_settings_modal(turn)
        } else {
            self.open_settings_modal(SettingsTab::Appearance, SettingsGitInitialView::List, turn)
        }
    }

    /// Closes the centered Studio Settings modal and terminates the child actor immediately (zero idle cost).
    pub fn close_settings_modal(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let SettingsPanelSlot::Open { actor, .. } =
            core::mem::replace(&mut self.settings_panel, SettingsPanelSlot::Closed)
        {
            turn.terminate_child(actor);
        }
        self.settle_focus();

        Ok(())
    }
}

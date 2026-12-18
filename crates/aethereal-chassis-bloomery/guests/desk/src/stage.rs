//! Active stage switcher, blank stage canvas, lens tabs, demo lenses, transport controls, and step recording for [`Desk`].

use crate::Desk;
use crate::items::{
    DemoLensTabItem, EphemeralDemoLens, RailSide, RecordedFrame, StageLens, StageMenuItem, clamp_chip_label,
    format_activity_counts, stage_display_name,
};
use aethereal_actor::{Fault, Tick, Turn};
use aethereal_bloomery_desk_ui::state::Visibility;
use aethereal_bloomery_desk_ui::styles;
use aethereal_bloomery_llm::MediaRef;
use aethereal_bloomery_stage::{StageBusCommand, StageRect, StageState};
use aethereal_data::{Str, text};

impl Desk {
    /// Always-on 32px Manila Folder Stage Lens Strip on every project stage (hidden only on Void).
    #[must_use]
    pub fn show_stage_lens_strip(&self) -> bool {
        !self.is_on_void()
    }
    pub(crate) const fn add_project_menu_open(&self) -> bool {
        self.add_project_menu_open
    }
    pub(crate) const fn add_lens_menu_open(&self) -> bool {
        self.add_lens_menu_open
    }
    pub(crate) fn closed_project_menu_items(&self) -> Vec<StageMenuItem> {
        let active = self.active_stage_id();
        self.stage_menu_items().into_iter().filter(|item| active != Some(item.id.as_str())).collect()
    }
    pub(crate) fn has_closed_project_menu_items(&self) -> bool {
        !self.closed_project_menu_items().is_empty()
    }
    pub(crate) fn closed_lens_menu_items(&self) -> Vec<DemoLensTabItem> {
        self.closed_demo_lenses
            .iter()
            .map(|lens| DemoLensTabItem { id: lens.id, label: text!("Demo: {}", lens.title), active: false })
            .collect()
    }
    pub(crate) fn has_closed_lens_menu_items(&self) -> bool {
        !self.closed_demo_lenses.is_empty()
    }
    pub(crate) fn has_stage_well_overlay(&self) -> bool {
        self.show_review_diff_surface() || self.show_demo_lens_surface()
    }
    pub(crate) fn listen_stage_click(&self) -> bool {
        self.state.visibility() == Visibility::Open && !self.is_on_void() && !self.has_stage_well_overlay()
    }
    pub(crate) fn stage_well_left_pixels(&self) -> f32 {
        match self.rail_side {
            RailSide::Right => 0.0,
            RailSide::Left => self.dock_width_pixels(),
        }
    }
    pub(crate) fn stage_well_width_pixels(&self) -> f32 {
        (self.viewport_width_pixels() - self.dock_width_pixels()).max(200.0)
    }
    pub(crate) fn stage_well_overlay_height_pixels(&self) -> f32 {
        (self.viewport_height_pixels() - self.titlebar_height_pixels() - styles::STAGE_LENS_STRIP_HEIGHT_PIXELS)
            .max(200.0)
    }
    pub(crate) fn active_stage_id(&self) -> Option<&str> {
        self.stage_hub.active_stage.as_deref()
    }
    pub(crate) fn active_stage_state(&self) -> Option<&StageState> {
        let active = self.active_stage_id()?;
        self.stage_hub.stages.iter().find(|item| item.id.as_str() == active)
    }
    #[must_use]
    pub fn active_stage_tick(&self) -> u64 {
        self.active_stage_state().map_or(0, |state| state.tick)
    }
    pub(crate) fn active_stage_summary(&self) -> &str {
        self.active_stage_state().map_or("", |state| state.summary.as_str())
    }
    #[must_use]
    pub fn active_stage_is_blank(&self) -> bool {
        self.active_stage_state().is_some_and(|state| state.is_blank)
    }
    pub(crate) fn show_blank_stage_hint(&self) -> bool {
        self.active_stage_is_blank() && !self.has_stage_well_overlay()
    }
    pub(crate) fn blank_stage_hint_text(&self) -> String {
        format!("{} · Empty stage — ask Main to build here", self.active_stage_title())
    }
    pub(crate) fn is_on_playable_stage(&self) -> bool {
        self.stage_hub.active_stage.is_some() && !self.active_stage_is_blank()
    }
    #[must_use]
    pub fn is_on_void(&self) -> bool {
        self.stage_hub.active_stage.is_none()
    }
    pub(crate) fn blank_stage_rect(&self) -> StageRect {
        self.stage_well_rect_ui().unwrap_or_else(|| StageRect {
            x: 0.0,
            y: 0.0,
            width: self.viewport_width_pixels(),
            height: self.viewport_height_pixels(),
        })
    }
    pub(crate) fn blank_stage_left_pixels(&self) -> f32 {
        self.blank_stage_rect().x
    }
    pub(crate) fn blank_stage_top_pixels(&self) -> f32 {
        self.blank_stage_rect().y
    }
    pub(crate) fn blank_stage_width_pixels(&self) -> f32 {
        self.blank_stage_rect().width
    }
    pub(crate) fn blank_stage_height_pixels(&self) -> f32 {
        self.blank_stage_rect().height
    }
    #[must_use]
    pub fn inspect_stage_id(&self) -> Str {
        self.stage_hub.active_stage.clone().unwrap_or_else(|| Str::from_static("void"))
    }
    #[must_use]
    pub fn active_stage_paused(&self) -> bool {
        self.active_stage_state().is_some_and(|state| state.paused)
    }
    pub(crate) fn pause_tooltip(&self) -> &'static str {
        if self.active_stage_paused() {
            "Resume live simulation"
        } else {
            "Pause simulation"
        }
    }
    pub(crate) fn rec_tooltip(&self) -> &'static str {
        if self.is_recording() {
            "Stop step-recording and attach frame sequence chip"
        } else {
            "Start step-recording (captures each step, stroke, and pin)"
        }
    }
    #[must_use]
    pub fn active_stage_title(&self) -> String {
        self.active_stage_id().map_or_else(|| String::from("Void"), |id| stage_display_name(id, &self.stage_hub.stages))
    }
    pub(crate) fn game_lens_tab_label(&self) -> String {
        format!("Game: {}", self.active_stage_title())
    }
    pub(crate) fn is_game_lens_active(&self) -> bool {
        self.active_lens == StageLens::Game
    }
    pub(crate) fn active_stage_demo_lenses(&self) -> Vec<&EphemeralDemoLens> {
        let Some(active) = self.active_stage_id() else {
            return Vec::new();
        };
        self.open_demo_lenses.iter().filter(|lens| lens.stage.as_str() == active).collect()
    }
    pub(crate) fn demo_lens_tabs(&self) -> Vec<DemoLensTabItem> {
        self.active_stage_demo_lenses()
            .into_iter()
            .map(|lens| DemoLensTabItem {
                id: lens.id,
                label: text!("Demo: {}", clamp_chip_label(lens.title.as_str(), 22)),
                active: self.active_lens == StageLens::Demo { id: lens.id },
            })
            .collect()
    }
    pub(crate) fn active_demo_lens(&self) -> Option<&EphemeralDemoLens> {
        let StageLens::Demo { id } = self.active_lens else {
            return None;
        };
        let active = self.active_stage_id()?;
        self.open_demo_lenses.iter().find(|lens| lens.id == id && lens.stage.as_str() == active)
    }
    pub(crate) fn show_demo_lens_surface(&self) -> bool {
        !self.is_on_void() && self.active_demo_lens().is_some()
    }
    pub(crate) fn demo_lens_title(&self) -> String {
        self.active_demo_lens().map_or_else(String::new, |lens| String::from(lens.title.as_str()))
    }
    pub(crate) fn demo_lens_subtitle(&self) -> String {
        self.active_demo_lens().map_or_else(String::new, |lens| String::from(lens.subtitle.as_str()))
    }
    pub(crate) fn demo_param_a_label(&self) -> String {
        self.active_demo_lens().map_or_else(String::new, |lens| String::from(lens.param_a_label.as_str()))
    }
    pub(crate) fn demo_param_a_value_text(&self) -> String {
        self.active_demo_lens().map_or_else(String::new, |lens| format!("{}", lens.param_a_value))
    }
    pub(crate) fn demo_param_a_fill_pixels(&self) -> f32 {
        self.active_demo_lens().map_or(0.0, |lens| {
            let span = (lens.param_a_max - lens.param_a_min).max(1);
            #[allow(clippy::cast_precision_loss)]
            let ratio = ((lens.param_a_value - lens.param_a_min) as f32 / span as f32).clamp(0.0, 1.0);
            (ratio * 116.0).max(4.0)
        })
    }
    pub(crate) fn demo_param_b_label(&self) -> String {
        self.active_demo_lens().map_or_else(String::new, |lens| String::from(lens.param_b_label.as_str()))
    }
    pub(crate) fn demo_param_b_value_text(&self) -> String {
        self.active_demo_lens().map_or_else(String::new, |lens| format!("{}", lens.param_b_value))
    }
    pub(crate) fn demo_param_b_fill_pixels(&self) -> f32 {
        self.active_demo_lens().map_or(0.0, |lens| {
            let span = (lens.param_b_max - lens.param_b_min).max(1);
            #[allow(clippy::cast_precision_loss)]
            let ratio = ((lens.param_b_value - lens.param_b_min) as f32 / span as f32).clamp(0.0, 1.0);
            (ratio * 116.0).max(4.0)
        })
    }
    pub(crate) fn other_stage_has_activity(&self) -> bool {
        let current = self.active_stage_id();
        self.stage_hub.workers.iter().any(|job| Some(job.stage.as_str()) != current)
            || self.stage_hub.patches.iter().any(|patch| Some(patch.stage.as_str()) != current)
    }
    pub(crate) fn stage_menu_items(&self) -> Vec<StageMenuItem> {
        let active_id = self.active_stage_id();
        let mut entries: Vec<(Str, Str, bool)> = Vec::new();

        for (builtin_id, fallback_title) in [("pong", "Pong"), ("sandbox", "Particle Sandbox")] {
            if let Some(found) = self.stage_hub.stages.iter().find(|item| item.id.as_str() == builtin_id) {
                let title = if found.title.is_empty() {
                    Str::from_static(fallback_title)
                } else {
                    found.title.clone()
                };
                entries.push((found.id.clone(), title, found.is_blank));
            } else {
                entries.push((Str::from_static(builtin_id), Str::from_static(fallback_title), false));
            }
        }

        for state in &self.stage_hub.stages {
            if state.id.as_str() == "pong" || state.id.as_str() == "sandbox" {
                continue;
            }
            entries.push((state.id.clone(), state.title.clone(), state.is_blank));
        }

        entries
            .into_iter()
            .enumerate()
            .map(|(index, (id, title, is_blank))| {
                let active = active_id == Some(id.as_str());
                let badge = self.stage_activity_badge(id.as_str());
                let has_activity = !badge.is_empty();
                let meta = if has_activity {
                    badge
                } else if is_blank {
                    Str::from_static("Blank")
                } else {
                    Str::empty()
                };
                let has_meta = !meta.is_empty();
                StageMenuItem { index: index as u64, id, title, active, has_activity, meta, has_meta }
            })
            .collect()
    }
    pub(crate) fn stage_activity_badge(&self, stage_id: &str) -> Str {
        let workers = self.stage_hub.workers.iter().filter(|job| job.stage.as_str() == stage_id).count();
        let patches = self.stage_hub.patches.iter().filter(|patch| patch.stage.as_str() == stage_id).count();
        format_activity_counts(workers, patches)
    }
    pub(crate) fn attach_media_to_recorded_frame(&mut self, session_id: u64, frame_index: u32, media: MediaRef) {
        if self.recording.id == session_id
            && let Some(frame) = self.recording.frames.iter_mut().find(|item| item.frame_index == frame_index)
        {
            frame.media = Some(media);
            return;
        }
        if let Some(sequence) = self.recordings.iter_mut().find(|seq| seq.id == session_id)
            && let Some(frame) = sequence.frames.iter_mut().find(|item| item.frame_index == frame_index)
        {
            frame.media = Some(media);
        }
    }
    pub(crate) fn record_step_frame(&mut self, trigger: Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.recording.active {
            return Ok(());
        }
        let frame_index = u32::try_from(self.recording.frames.len() + 1).unwrap_or(u32::MAX);
        let stage = self.stage_hub.active_stage.clone().unwrap_or_else(|| Str::from_static("stage"));
        let tick = self.active_stage_tick();
        let summary = Str::copy_str(self.active_stage_summary());
        let stroke_count = u32::try_from(self.strokes.len()).unwrap_or(u32::MAX);
        let pin_labels = self.pins.iter().map(|held| held.pin.label.clone()).collect();
        let session_id = self.recording.id;

        self.recording.frames.push(RecordedFrame {
            frame_index,
            tick,
            stage,
            trigger,
            summary,
            stroke_count,
            pin_labels,
            media: None,
        });
        self.capture_recording_frame(session_id, frame_index, turn)
    }
    pub(crate) fn collect_recording_media(&self) -> Vec<MediaRef> {
        self.recordings.iter().flat_map(|seq| seq.frames.iter()).filter_map(|frame| frame.media).collect()
    }
    pub(crate) fn select_stage(&mut self, target: Option<Str>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        let target_changed = self.stage_hub.active_stage != target;
        self.stage_hub.active_stage.clone_from(&target);
        for state in &mut self.stage_hub.stages {
            state.active = target.as_ref().is_some_and(|id| id == &state.id);
        }
        if target_changed {
            self.active_lens = StageLens::Game;
            if let Some(patch_id) = self.open_review_patch_id
                && !self
                    .stage_hub
                    .patches
                    .iter()
                    .any(|patch| patch.id == patch_id && Some(&patch.stage) == target.as_ref())
            {
                self.open_review_patch_id = None;
            }
            self.refresh_review_view_cache();
        }
        Self::send_stage_command(&StageBusCommand::SelectStage(target), turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }
    /// Switches into full-screen Play Mode (`SetStageRect(None)`, unpaused, prompt unfocused).
    pub(crate) fn enter_play_mode(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        self.minimize();
        let _ = self.ui.clear_focus();
        self.sync_stage_rect(turn)?;
        if self.is_on_playable_stage() {
            self.set_stage_paused(false, turn)?;
        }
        Ok(())
    }
    /// Switches into Direct Mode (full-height docked Studio Dock beside stage, paused by default, prompt focused).
    pub(crate) fn enter_direct_mode(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.restore();
        self.sync_stage_rect(turn)?;
        if self.is_on_playable_stage() {
            self.set_stage_paused(true, turn)?;
        }
        Ok(())
    }
    pub(crate) fn adjust_active_demo_lens(&mut self, delta_a: i32, delta_b: i32) {
        let StageLens::Demo { id } = self.active_lens else {
            return;
        };
        if let Some(lens) = self.open_demo_lenses.iter_mut().find(|item| item.id == id) {
            lens.param_a_value = (lens.param_a_value + delta_a).clamp(lens.param_a_min, lens.param_a_max);
            lens.param_b_value = (lens.param_b_value + delta_b).clamp(lens.param_b_min, lens.param_b_max);
        }
    }
    pub(crate) fn enqueue_animated_step(&mut self, count: u32, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(active) = self.stage_hub.active_stage.clone() else {
            return Ok(());
        };
        self.set_stage_paused(true, turn)?;
        if let Some(state) = self.stage_hub.stages.iter_mut().find(|item| item.id == active) {
            state.tick = state.tick.saturating_add(1);
        }
        Self::send_stage_command(&StageBusCommand::StepFrames(1), turn)?;
        let remaining = count.saturating_sub(1);
        if remaining > 0 {
            if self.pending_step_stage.as_ref() == Some(&active) {
                self.pending_step_frames = self.pending_step_frames.saturating_add(remaining);
            } else {
                self.pending_step_stage = Some(active);
                self.pending_step_frames = remaining;
            }
            turn.subscribe::<Tick>();
        } else if self.recording.active {
            self.record_step_frame(text!("step +{count}"), turn)?;
        }
        Ok(())
    }
    pub(crate) fn step_stage_frames(&mut self, count: u32, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(active) = self.stage_hub.active_stage.clone() else {
            return Ok(());
        };
        self.set_stage_paused(true, turn)?;
        if let Some(state) = self.stage_hub.stages.iter_mut().find(|item| item.id == active) {
            state.tick = state.tick.saturating_add(u64::from(count));
        }
        Self::send_stage_command(&StageBusCommand::StepFrames(count), turn)?;
        if self.recording.active {
            self.record_step_frame(text!("step +{count}"), turn)?;
        }
        Ok(())
    }
}

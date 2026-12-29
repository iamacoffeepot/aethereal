//! Per-project right-panel `Export` tab state, getters, active-stage sync, and `export_bloom` dispatch.

use super::{BLOOM_REPLY_BUDGET_BYTES, BloomExportState};
use crate::Desk;
use crate::items::DrawerTab;
use crate::live::DeskToolCall;
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_bundle::{BundleMode, ExportBloom, ExportBloomOutcome};
use aethereal_data::{Budget, Str, from_bytes, text};
use aethereal_tools::{CallTool, Called, Caller, ToolSpec as _, Tools};

impl Desk {
    /// Whether the right Project Panel is currently showing the `Export` tab.
    #[must_use]
    pub const fn is_drawer_export(&self) -> bool {
        matches!(self.drawer_tab, DrawerTab::Export)
    }

    /// Active project heading inside the right-panel Export tab.
    #[must_use]
    pub fn bloom_export_heading(&self) -> Str {
        let title = self.active_export_title();
        Str::from_owned(format!("EXPORT {title}").to_uppercase())
    }

    /// Helper description inside the `.bloom Bundle` card of the Export tab.
    #[must_use]
    pub fn bloom_export_subtitle(&self) -> Str {
        let builtin = self.active_export_builtin();
        if builtin.is_empty() {
            Str::from_static("Package a project directory containing bloom.toml as a portable .bloom bundle.")
        } else {
            text!(
                "Built-in '{builtin}' exports Play-Only directly; select a project directory containing bloom.toml for Hybrid or Source."
            )
        }
    }

    /// Whether the active project is a new blank project with no files generated yet.
    #[must_use]
    pub fn bloom_export_is_blank_project(&self) -> bool {
        !self.is_on_void() && self.active_stage_is_blank() && self.active_export_builtin().is_empty()
    }

    /// Friendly explanation shown in Export when the active project has no generated files yet.
    #[must_use]
    pub fn bloom_export_blank_message(&self) -> Str {
        text!(
            "No files in {} yet — describe what you want to build in Chat before exporting.",
            self.active_export_title()
        )
    }

    /// Concise 1-line helper description for the currently selected `.bloom` bundle mode.
    #[must_use]
    pub fn bloom_export_mode_description(&self) -> &'static str {
        match self.bloom_export_effective_mode() {
            BundleMode::PlayOnly => {
                "Play-Only: Compiled runnable bundle — opens directly to play without exposing source."
            }
            BundleMode::Hybrid => "Hybrid: Runnable bundle plus full source — recipients can play and remix.",
            BundleMode::SourceOnly => "Source: Source files and bloom.toml manifest only — smallest archive.",
        }
    }

    /// Current source directory draft in the Export tab.
    #[must_use]
    pub fn bloom_export_dir_draft(&self) -> String {
        self.drawer_cache.bloom_export.project_dir_draft.clone()
    }

    /// Current destination path draft in the Export tab.
    #[must_use]
    pub fn bloom_export_output_draft(&self) -> String {
        let state = &self.drawer_cache.bloom_export;
        let current_title = self.active_export_title();
        let synced_same = state.synced_stage == Some(self.active_stage_id());
        let title_matches = state.project_title == current_title;
        if synced_same && title_matches && !state.output_path_draft.is_empty() {
            state.output_path_draft.clone()
        } else {
            format!("{}.bloom", self.active_export_slug())
        }
    }

    /// Effective selected export mode for the active project.
    #[must_use]
    pub fn bloom_export_effective_mode(&self) -> BundleMode {
        let state = &self.drawer_cache.bloom_export;
        if state.synced_stage == Some(self.active_stage_id()) {
            state.mode
        } else if self.active_export_builtin().is_empty() {
            BundleMode::Hybrid
        } else {
            BundleMode::PlayOnly
        }
    }

    /// Whether the selected export mode matches `mode`.
    #[must_use]
    pub fn bloom_export_mode_is(&self, mode: BundleMode) -> bool {
        self.bloom_export_effective_mode() == mode
    }

    /// Whether the Export tab should display the `bloom.toml` source directory input.
    #[must_use]
    pub fn bloom_export_show_dir_input(&self) -> bool {
        self.active_export_builtin().is_empty() || self.bloom_export_effective_mode() != BundleMode::PlayOnly
    }

    /// Inline feedback or error text inside the Export tab.
    #[must_use]
    pub fn bloom_export_status(&self) -> Str {
        let state = &self.drawer_cache.bloom_export;
        if state.synced_stage == Some(self.active_stage_id()) {
            Str::copy_str(&state.status)
        } else {
            Str::empty()
        }
    }

    /// Whether [`Self::bloom_export_status`] is non-empty.
    #[must_use]
    pub fn bloom_export_has_status(&self) -> bool {
        let state = &self.drawer_cache.bloom_export;
        state.synced_stage == Some(self.active_stage_id()) && !state.status.is_empty()
    }

    /// Whether [`Self::bloom_export_status`] represents an error.
    #[must_use]
    pub fn bloom_export_is_error(&self) -> bool {
        let state = &self.drawer_cache.bloom_export;
        state.synced_stage == Some(self.active_stage_id()) && state.is_error
    }

    /// Whether the Export button is enabled.
    #[must_use]
    pub fn bloom_export_can_submit(&self) -> bool {
        let state = &self.drawer_cache.bloom_export;
        if state.exporting || self.bloom_export_output_draft().trim().is_empty() {
            return false;
        }
        let has_dir = !state.project_dir_draft.trim().is_empty();
        has_dir
            || (!self.active_export_builtin().is_empty() && self.bloom_export_effective_mode() == BundleMode::PlayOnly)
    }

    /// Primary button label inside the Export tab's `.bloom Bundle` card.
    #[must_use]
    pub fn bloom_export_submit_label(&self) -> Str {
        if self.drawer_cache.bloom_export.exporting {
            Str::from_static("Exporting...")
        } else {
            let draft = self.bloom_export_output_draft();
            let filename = super::path_basename(&draft);
            text!("Export {filename}")
        }
    }

    /// Active project human-readable slug used for default `.bloom` filenames (`bubble-shiba`, never `project-1`).
    #[must_use]
    pub fn active_export_slug(&self) -> String {
        if self.active_stage_id().is_void() {
            return String::from("void");
        }
        slugify_project_title(&self.active_export_title())
    }

    /// Active project human title for the Export tab header.
    fn active_export_title(&self) -> String {
        let active = self.active_stage_id();
        self.all_project_entries().into_iter().find(|(id, _, _)| *id == active).map_or_else(
            || active.pin_label().map_or_else(|| String::from("void"), |s| s.as_str().to_owned()),
            |(_, title, _)| title.as_str().to_owned(),
        )
    }

    /// Built-in bundled screen slug when the active stage is a built-in screen.
    fn active_export_builtin(&self) -> String {
        let slug = self.active_export_slug();
        match slug.as_str() {
            "pong" | "sandbox" | "scratchpad" | "void" | "desk" => slug,
            _ => String::new(),
        }
    }

    /// Syncs `drawer_cache.bloom_export` to the currently active stage if it changed.
    pub fn sync_bloom_export_to_active_stage(&mut self) {
        let stage = self.active_stage_id();
        let current_title = self.active_export_title();
        if self.drawer_cache.bloom_export.synced_stage == Some(stage) {
            if self.drawer_cache.bloom_export.project_title != current_title {
                let prev_default =
                    format!("{}.bloom", slugify_project_title(&self.drawer_cache.bloom_export.project_title));
                let next_default = format!("{}.bloom", slugify_project_title(&current_title));
                let unchanged_default = self.drawer_cache.bloom_export.output_path_draft.is_empty()
                    || self.drawer_cache.bloom_export.output_path_draft == prev_default;
                if unchanged_default {
                    self.drawer_cache.bloom_export.output_path_draft = next_default;
                }
                self.drawer_cache.bloom_export.project_title = current_title;
            }
            return;
        }
        let slug = self.active_export_slug();
        let title = self.active_export_title();
        let builtin = self.active_export_builtin();
        let mode = if builtin.is_empty() {
            BundleMode::Hybrid
        } else {
            BundleMode::PlayOnly
        };
        self.drawer_cache.bloom_export = BloomExportState {
            synced_stage: Some(stage),
            project_title: title,
            builtin_screen: builtin,
            project_dir_draft: String::new(),
            output_path_draft: format!("{slug}.bloom"),
            mode,
            exporting: false,
            status: String::new(),
            is_error: false,
        };
    }

    /// Switches the right Project Panel to the `Export` tab for the active project.
    pub fn switch_to_export_tab(&mut self) {
        self.sync_bloom_export_to_active_stage();
        self.drawer_tab = DrawerTab::Export;
    }

    /// Updates the bundle mode chip inside the Export tab.
    pub fn update_export_bloom_mode(&mut self, mode: BundleMode) {
        self.sync_bloom_export_to_active_stage();
        let state = &mut self.drawer_cache.bloom_export;
        state.mode = mode;
        state.status.clear();
        state.is_error = false;
    }

    /// Updates the source directory draft inside the Export tab.
    pub fn update_export_bloom_dir(&mut self, value: String) {
        self.sync_bloom_export_to_active_stage();
        let state = &mut self.drawer_cache.bloom_export;
        state.project_dir_draft = value;
        state.status.clear();
        state.is_error = false;
    }

    /// Updates the output file path draft inside the Export tab.
    pub fn update_export_bloom_output(&mut self, value: String) {
        self.sync_bloom_export_to_active_stage();
        let state = &mut self.drawer_cache.bloom_export;
        state.output_path_draft = value;
        state.status.clear();
        state.is_error = false;
    }

    /// Dispatches `export_bloom` via `Tools` from the right-panel Export tab.
    pub fn request_export_bloom(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.sync_bloom_export_to_active_stage();
        let req = {
            let state = &mut self.drawer_cache.bloom_export;
            if state.exporting || state.output_path_draft.trim().is_empty() {
                return Ok(());
            }
            let dir_trimmed = state.project_dir_draft.trim();
            let out_trimmed = state.output_path_draft.trim();
            if dir_trimmed.is_empty() && state.builtin_screen.is_empty() {
                state.status = String::from("Enter a project directory containing bloom.toml.");
                state.is_error = true;
                return Ok(());
            }
            state.exporting = true;
            state.status = String::from("Packing and validating .bloom bundle...");
            state.is_error = false;
            ExportBloom {
                project_dir: Str::copy_str(dir_trimmed),
                output_path: Str::copy_str(out_trimmed),
                wasm_path: None,
                builtin_screen: (!state.builtin_screen.is_empty()).then(|| Str::copy_str(&state.builtin_screen)),
                mode: Some(Str::from_static(state.mode.as_str())),
            }
        };
        if self.is_sandbox() {
            let state = &mut self.drawer_cache.bloom_export;
            state.exporting = false;
            state.status = String::from("Export is disabled in offscreen UI sandboxes.");
            state.is_error = true;
            return Ok(());
        }
        if !self.link.has_bundle_tools() {
            let state = &mut self.drawer_cache.bloom_export;
            state.exporting = false;
            state.status = String::from("Bundle tools are still starting — try again in a moment.");
            state.is_error = true;
            return Ok(());
        }
        let Some(input) = Self::put_encoded(&req, turn) else {
            let state = &mut self.drawer_cache.bloom_export;
            state.exporting = false;
            state.status = String::from("Engine blob store is full — could not send export_bloom.");
            state.is_error = true;
            return Ok(());
        };
        let call = CallTool {
            tool: Str::from_static(ExportBloom::NAME),
            revision: self.link.tools_revision(),
            input,
            caller: Caller::Owner,
        };
        turn.to(path::<Tools>(())).ask(&call, &DeskToolCall::ExportBloom)?;
        Ok(())
    }

    /// Handles `Tools::CallTool` reply for `export_bloom`.
    pub fn on_bloom_exported(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) {
        let state = &mut self.drawer_cache.bloom_export;
        state.exporting = false;
        match answered {
            Answered::Yes(Called::Output(blob)) => {
                let bytes = turn.read(&blob);
                match from_bytes::<ExportBloomOutcome>(bytes, &mut Budget::new(BLOOM_REPLY_BUDGET_BYTES)) {
                    Ok(outcome) => {
                        state.is_error = false;
                        let path = outcome.path.as_str();
                        let filename = super::path_basename(path);
                        let dir = super::path_parent(path);
                        if dir.is_empty() {
                            state.status = format!(
                                "Exported {} ({}): {filename}",
                                outcome.mode,
                                super::format_byte_size(outcome.compressed_bytes),
                            );
                        } else {
                            state.status = format!(
                                "Exported {} ({}): {filename}\n{dir}",
                                outcome.mode,
                                super::format_byte_size(outcome.compressed_bytes),
                            );
                        }
                    }
                    Err(why) => {
                        state.is_error = true;
                        state.status = format!("Could not decode export result: {why}");
                    }
                }
            }
            Answered::Yes(Called::Refused(why)) => {
                state.is_error = true;
                why.as_str().clone_into(&mut state.status);
            }
            other => {
                state.is_error = true;
                state.status = format!("export_bloom failed: {other:?}");
            }
        }
    }
}

/// Converts a human project title (e.g. `"Bubble Shiba"`, `"Color Pad!"`) into a clean kebab-case `.bloom` filename
/// stem (`"bubble-shiba"`, `"color-pad"`).
#[must_use]
pub fn slugify_project_title(title: &str) -> String {
    let mut out = String::with_capacity(title.len());
    let mut pending_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending_dash && !out.is_empty() {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
            pending_dash = false;
        } else if !out.is_empty() {
            pending_dash = true;
        }
    }

    if out.is_empty() {
        String::from("project")
    } else {
        out
    }
}

#[cfg(test)]
mod slug_tests {
    use super::slugify_project_title;

    #[test]
    fn slugify_project_title_turns_human_names_into_clean_bloom_stems() {
        // Catches Export leaking internal `project-1.bloom` slugs instead of human-readable project filenames.
        assert_eq!(slugify_project_title("Bubble Shiba"), "bubble-shiba");
        assert_eq!(slugify_project_title("Amber Kitsune"), "amber-kitsune");
        assert_eq!(slugify_project_title("Color Pad! (v2)"), "color-pad-v2");
        assert_eq!(slugify_project_title("   "), "project");
    }
}

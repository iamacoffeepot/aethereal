//! `.bloom` project bundle import, pre-run static capability trust review, per-project right-panel Export state,
//! and tool dispatch.

use crate::items::DrawerTab;
use crate::live::DeskToolCall;
use crate::{BloomModalNode, Desk, DeskNode};
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_bundle::{
    BloomEntry, BloomInspection, BloomLayer, BloomManifest, BloomVersion, BundleMode, CURRENT_FORMAT_VERSION,
    CapabilityTier, DeclaredActor, DeclaredCapability, ExportBloom, ExportBloomOutcome, ImportBloom,
    ImportBloomOutcome, InspectBloom,
};
use aethereal_bloomery_stage::{StageBusCommand, is_void_stage};
use aethereal_data::{Budget, KindName, Plain, Str, from_bytes, text};
use aethereal_tools::{CallTool, Called, Caller, ToolSpec as _, Tools};
use aethereal_window::{FileFilter, FilePickerMode, PickFile, PickedFile};

/// Maximum encoded bytes read from a `.bloom` tool reply blob.
const BLOOM_REPLY_BUDGET_BYTES: usize = 2 * 1024 * 1024;

/// View-model row for one declared actor inside the `.bloom` Trust Review modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BloomActorItem {
    pub index: u64,
    pub name: Str,
    pub meta: Str,
}

/// View-model row for one declared host capability inside the `.bloom` Trust Review modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BloomCapabilityItem {
    pub index: u64,
    pub badge: Str,
    pub root_kind: Str,
    pub label: Str,
    pub elevated: bool,
}

/// Ephemeral state machine for the centered `.bloom` Import & Capability Trust Review modal.
#[derive(Debug, Default)]
pub enum BloomModalState {
    #[default]
    Closed,
    /// Prompt asking the user for a `.bloom` file path (or inviting drag-and-drop onto the window).
    ImportPrompt { path_draft: String, status: String, is_error: bool, loading: bool },
    /// Pre-run Capability & Trust Review displaying compiler-verified `aethereal.declared` capabilities before launch.
    TrustReview { path: String, inspection: Box<BloomInspection>, importing: bool, error: String },
}

/// Ephemeral state for the per-project `Export` tab inside the right Project Panel.
/// Which Desk path field requested a native OS file dialog via [`PickFile`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.file_pick_target")]
pub enum BloomFilePickTarget {
    ImportBundle,
    ExportProjectDir,
    ExportOutputFile,
}

/// Ephemeral in-flight flags preventing duplicate overlapping native file dialogs.
#[derive(Debug, Default)]
pub struct BloomPickerState {
    pub import_open: bool,
    pub export_dir_open: bool,
    pub export_output_open: bool,
}

#[derive(Debug, Default)]
pub struct BloomExportState {
    pub synced_stage_id: String,
    pub project_title: String,
    pub builtin_screen: String,
    pub project_dir_draft: String,
    pub output_path_draft: String,
    pub mode: BundleMode,
    pub exporting: bool,
    pub status: String,
    pub is_error: bool,
}

impl Desk {
    /// Whether the right Project Panel is currently showing the `Export` tab.
    #[must_use]
    pub const fn is_drawer_export(&self) -> bool {
        matches!(self.drawer_tab, DrawerTab::Export)
    }

    /// Whether any `.bloom` modal (`ImportPrompt` or `TrustReview`) is currently open.
    #[must_use]
    pub fn bloom_modal_open(&self) -> bool {
        !matches!(self.drawer_cache.bloom_modal, BloomModalState::Closed)
    }

    /// Whether the `.bloom` modal is showing the import file path prompt.
    #[must_use]
    pub fn bloom_modal_is_import_prompt(&self) -> bool {
        matches!(self.drawer_cache.bloom_modal, BloomModalState::ImportPrompt { .. })
    }

    /// Whether the `.bloom` modal is showing the pre-run capability & trust review.
    #[must_use]
    pub fn bloom_modal_is_trust_review(&self) -> bool {
        matches!(self.drawer_cache.bloom_modal, BloomModalState::TrustReview { .. })
    }

    /// Current path draft inside the Import `.bloom` modal.
    #[must_use]
    pub fn bloom_import_path_draft(&self) -> String {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::ImportPrompt { path_draft, .. } => path_draft.clone(),
            _ => String::new(),
        }
    }

    /// Inline status or error text inside the Import `.bloom` modal.
    #[must_use]
    pub fn bloom_import_status(&self) -> Str {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::ImportPrompt { status, .. } => Str::copy_str(status),
            _ => Str::empty(),
        }
    }

    /// Whether [`Self::bloom_import_status`] is non-empty.
    #[must_use]
    pub fn bloom_import_has_status(&self) -> bool {
        matches!(
            &self.drawer_cache.bloom_modal,
            BloomModalState::ImportPrompt { status, .. } if !status.is_empty()
        )
    }

    /// Whether [`Self::bloom_import_status`] represents an error.
    #[must_use]
    pub fn bloom_import_is_error(&self) -> bool {
        matches!(self.drawer_cache.bloom_modal, BloomModalState::ImportPrompt { is_error: true, .. })
    }

    /// Whether the Import modal's Inspect button is currently enabled.
    #[must_use]
    pub fn bloom_import_can_submit(&self) -> bool {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::ImportPrompt { path_draft, loading, .. } => !loading && !path_draft.trim().is_empty(),
            _ => false,
        }
    }

    /// Primary button label inside the Import `.bloom` modal.
    #[must_use]
    pub fn bloom_import_submit_label(&self) -> &'static str {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::ImportPrompt { loading: true, .. } => "Inspecting...",
            _ => "Inspect Bundle",
        }
    }

    /// Project title shown in the Capability & Trust Review modal header.
    #[must_use]
    pub fn bloom_trust_title(&self) -> Str {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { inspection, .. } => inspection.manifest.title.clone(),
            _ => Str::empty(),
        }
    }

    /// Bundle mode badge label shown in the Capability & Trust Review modal header.
    #[must_use]
    pub fn bloom_trust_mode_label(&self) -> &'static str {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { inspection, .. } => match inspection.manifest.mode {
                BundleMode::Hybrid => "Hybrid",
                BundleMode::PlayOnly => "Play-Only",
                BundleMode::SourceOnly => "Source-Only",
            },
            _ => "",
        }
    }

    /// Subtitle line (`id • vX.Y.Z • by Author`) shown in the Trust Review modal.
    #[must_use]
    pub fn bloom_trust_subtitle(&self) -> Str {
        let BloomModalState::TrustReview { inspection, .. } = &self.drawer_cache.bloom_modal else {
            return Str::empty();
        };
        let m = &inspection.manifest;
        if m.author.as_str().is_empty() {
            text!("{} • v{}", m.id, m.version)
        } else {
            text!("{} • v{} • by {}", m.id, m.version, m.author)
        }
    }

    /// Optional description line in the Trust Review modal.
    #[must_use]
    pub fn bloom_trust_description(&self) -> Str {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { inspection, .. } => inspection.manifest.description.clone(),
            _ => Str::empty(),
        }
    }

    /// Whether the Trust Review modal has a non-empty description.
    #[must_use]
    pub fn bloom_trust_has_description(&self) -> bool {
        matches!(
            &self.drawer_cache.bloom_modal,
            BloomModalState::TrustReview { inspection, .. } if !inspection.manifest.description.is_empty()
        )
    }

    /// Payload summary line (`WASM: ... • Source: ...`).
    #[must_use]
    pub fn bloom_trust_payload_summary(&self) -> Str {
        let BloomModalState::TrustReview { inspection, .. } = &self.drawer_cache.bloom_modal else {
            return Str::empty();
        };
        let wasm_part = if inspection.wasm_bytes == 0 {
            Str::from_static("No prebuilt .wasm")
        } else {
            text!("WASM {}", format_byte_size(inspection.wasm_bytes))
        };
        let source_part = if inspection.source_file_count == 0 {
            Str::from_static("No editable source")
        } else {
            text!("{} source files ({})", inspection.source_file_count, format_byte_size(inspection.source_bytes))
        };
        text!("{wasm_part}  •  {source_part}")
    }

    /// Entry screen summary line (`Entry: pin ... -> kind ...`).
    #[must_use]
    pub fn bloom_trust_entry_summary(&self) -> Str {
        let BloomModalState::TrustReview { inspection, .. } = &self.drawer_cache.bloom_modal else {
            return Str::empty();
        };
        let entry = &inspection.manifest.entry;
        text!("Entry pin '{}'  →  {} ({})", entry.pin_name, entry.actor_kind, entry.layer)
    }

    /// Whether the inspected `.bloom` bundle declares any Elevated host capabilities.
    #[must_use]
    pub fn bloom_trust_has_elevated(&self) -> bool {
        matches!(
            self.drawer_cache.bloom_modal,
            BloomModalState::TrustReview { ref inspection, .. } if inspection.has_elevated_capabilities
        )
    }

    /// Trust summary copy displayed in the colored audit banner.
    #[must_use]
    pub fn bloom_trust_banner_copy(&self) -> &'static str {
        if self.bloom_trust_has_elevated() {
            "Elevated host capabilities declared — review before running this bundle."
        } else {
            "Standard UI & stage capabilities only — no host network, filesystem, process, or secret access."
        }
    }

    /// Declared actor list rendered in the Trust Review modal.
    #[must_use]
    pub fn bloom_trust_actors(&self) -> Vec<BloomActorItem> {
        let BloomModalState::TrustReview { inspection, .. } = &self.drawer_cache.bloom_modal else {
            return Vec::new();
        };
        inspection
            .declared_actors
            .iter()
            .enumerate()
            .map(|(index, actor)| BloomActorItem {
                index: index as u64,
                name: Str::copy_str(actor.name.as_str()),
                meta: Str::from_owned(format!("{} deps • {} handlers", actor.dependency_count, actor.handler_count)),
            })
            .collect()
    }

    /// Whether the Trust Review modal has any declared actors to show.
    #[must_use]
    pub fn bloom_trust_has_actors(&self) -> bool {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { inspection, .. } => !inspection.declared_actors.is_empty(),
            _ => false,
        }
    }

    /// Declared host capabilities rendered in the Trust Review modal.
    #[must_use]
    pub fn bloom_trust_capabilities(&self) -> Vec<BloomCapabilityItem> {
        let BloomModalState::TrustReview { inspection, .. } = &self.drawer_cache.bloom_modal else {
            return Vec::new();
        };
        inspection
            .capabilities
            .iter()
            .enumerate()
            .map(|(index, cap)| {
                let elevated = cap.tier == CapabilityTier::Elevated;
                BloomCapabilityItem {
                    index: index as u64,
                    badge: if elevated {
                        text!("ELEVATED")
                    } else {
                        text!("STANDARD")
                    },
                    root_kind: Str::copy_str(cap.root_kind.as_str()),
                    label: cap.label.clone(),
                    elevated,
                }
            })
            .collect()
    }

    /// Whether the Trust Review modal has any declared capabilities to list.
    #[must_use]
    pub fn bloom_trust_has_capabilities(&self) -> bool {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { inspection, .. } => !inspection.capabilities.is_empty(),
            _ => false,
        }
    }

    /// Error message shown in the Trust Review modal if `import_bloom` fails.
    #[must_use]
    pub fn bloom_trust_error(&self) -> Str {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { error, .. } => Str::copy_str(error),
            _ => Str::empty(),
        }
    }

    /// Whether [`Self::bloom_trust_error`] is non-empty.
    #[must_use]
    pub fn bloom_trust_has_error(&self) -> bool {
        matches!(
            &self.drawer_cache.bloom_modal,
            BloomModalState::TrustReview { error, .. } if !error.is_empty()
        )
    }

    /// Whether the Trust Review modal's `Open & Run` button is enabled.
    #[must_use]
    pub fn bloom_trust_can_confirm(&self) -> bool {
        matches!(self.drawer_cache.bloom_modal, BloomModalState::TrustReview { importing: false, .. })
    }

    /// Label for the Trust Review primary confirmation button.
    #[must_use]
    pub fn bloom_trust_confirm_label(&self) -> &'static str {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { importing: true, .. } => "Opening...",
            BloomModalState::TrustReview { inspection, .. } if inspection.manifest.mode == BundleMode::SourceOnly => {
                "Import Source"
            }
            _ => "Open & Run",
        }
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
            Str::from_static("Package a bloom.toml project directory as a portable .bloom bundle.")
        } else {
            text!("Built-in '{builtin}' exports Play-Only directly; add a bloom.toml directory for Hybrid.")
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
        if state.synced_stage_id == self.active_stage_id() && !state.output_path_draft.is_empty() {
            state.output_path_draft.clone()
        } else {
            format!("{}.bloom", self.active_export_slug())
        }
    }

    /// Effective selected export mode for the active project.
    #[must_use]
    pub fn bloom_export_effective_mode(&self) -> BundleMode {
        let state = &self.drawer_cache.bloom_export;
        if state.synced_stage_id == self.active_stage_id() {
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
        if state.synced_stage_id == self.active_stage_id() {
            Str::copy_str(&state.status)
        } else {
            Str::empty()
        }
    }

    /// Whether [`Self::bloom_export_status`] is non-empty.
    #[must_use]
    pub fn bloom_export_has_status(&self) -> bool {
        let state = &self.drawer_cache.bloom_export;
        state.synced_stage_id == self.active_stage_id() && !state.status.is_empty()
    }

    /// Whether [`Self::bloom_export_status`] represents an error.
    #[must_use]
    pub fn bloom_export_is_error(&self) -> bool {
        let state = &self.drawer_cache.bloom_export;
        state.synced_stage_id == self.active_stage_id() && state.is_error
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
            let filename = path_basename(&draft);
            text!("Export {filename}")
        }
    }

    /// Whether the Import modal `Browse...` button is currently enabled.
    #[must_use]
    pub fn bloom_import_browse_enabled(&self) -> bool {
        !self.drawer_cache.bloom_picker.import_open
    }

    /// Label for the Import modal `Browse...` button.
    #[must_use]
    pub fn bloom_import_browse_label(&self) -> &'static str {
        if self.drawer_cache.bloom_picker.import_open {
            "Picking..."
        } else {
            "Browse..."
        }
    }

    /// Whether the Export tab `Project Directory` `Browse...` button is currently enabled.
    #[must_use]
    pub fn bloom_export_dir_browse_enabled(&self) -> bool {
        !self.drawer_cache.bloom_picker.export_dir_open && !self.drawer_cache.bloom_export.exporting
    }

    /// Label for the Export tab `Project Directory` `Browse...` button.
    #[must_use]
    pub fn bloom_export_dir_browse_label(&self) -> &'static str {
        if self.drawer_cache.bloom_picker.export_dir_open {
            "Picking..."
        } else {
            "Browse..."
        }
    }

    /// Whether the Export tab `Output File` `Browse...` button is currently enabled.
    #[must_use]
    pub fn bloom_export_output_browse_enabled(&self) -> bool {
        !self.drawer_cache.bloom_picker.export_output_open && !self.drawer_cache.bloom_export.exporting
    }

    /// Label for the Export tab `Output File` `Browse...` button.
    #[must_use]
    pub fn bloom_export_output_browse_label(&self) -> &'static str {
        if self.drawer_cache.bloom_picker.export_output_open {
            "Picking..."
        } else {
            "Browse..."
        }
    }

    /// Active project slug used for default `.bloom` filenames.
    fn active_export_slug(&self) -> String {
        let active = self.active_stage_id();
        if is_void_stage(active) {
            String::from("void")
        } else {
            active.to_owned()
        }
    }

    /// Active project human title for the Export tab header.
    fn active_export_title(&self) -> String {
        let active = self.active_stage_id();
        self.all_project_entries()
            .into_iter()
            .find(|(id, _, _)| id.as_str() == active)
            .map_or_else(|| active.to_owned(), |(_, title, _)| title.as_str().to_owned())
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
        let stage_id = self.active_stage_id().to_owned();
        if self.drawer_cache.bloom_export.synced_stage_id == stage_id {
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
            synced_stage_id: stage_id,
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

    /// Updates `bloom_modal` and keeps `Screen`'s modal `Tab` focus trap strictly synchronized with it.
    fn set_bloom_modal(&mut self, next: BloomModalState) {
        let open = !matches!(next, BloomModalState::Closed);
        self.drawer_cache.bloom_modal = next;
        if open {
            self.ui.trap_focus_within(DeskNode::BloomModal(BloomModalNode::BloomModalOverlay).path());
        } else {
            self.ui.clear_focus_trap();
        }
    }

    /// Opens the `.bloom` Import modal with an empty path draft and focuses the path input.
    pub fn show_import_bloom_modal(&mut self) {
        self.set_bloom_modal(BloomModalState::ImportPrompt {
            path_draft: String::new(),
            status: String::new(),
            is_error: false,
            loading: false,
        });
        self.ui.focus(&DeskNode::BloomModal(BloomModalNode::BloomImportPathInput).path());
    }

    /// Closes the `.bloom` Import / Trust Review modal cleanly.
    pub fn dismiss_bloom_modal(&mut self) {
        self.set_bloom_modal(BloomModalState::Closed);
    }

    /// Updates the path draft inside the Import `.bloom` modal.
    pub fn update_import_bloom_path(&mut self, value: String) {
        if let BloomModalState::ImportPrompt { path_draft, status, is_error, .. } = &mut self.drawer_cache.bloom_modal {
            *path_draft = value;
            status.clear();
            *is_error = false;
        }
    }

    /// Dispatches `inspect_bloom` for the path typed into the Import `.bloom` modal.
    pub fn request_inspect_bloom_from_prompt(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let path_str = match &self.drawer_cache.bloom_modal {
            BloomModalState::ImportPrompt { path_draft, loading: false, .. } => path_draft.trim().to_owned(),
            _ => return Ok(()),
        };
        if path_str.is_empty() {
            return Ok(());
        }
        self.request_inspect_bloom(path_str, turn)
    }

    /// Handles an OS file drop onto the Bloomery window: `.bloom` files open directly into static Trust Review.
    pub fn on_file_dropped(&mut self, dropped_path: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let raw = dropped_path.as_str().trim();
        let is_bloom = raw.len() >= 6 && raw[raw.len() - 6..].eq_ignore_ascii_case(".bloom");
        if !is_bloom {
            return Ok(());
        }
        self.request_inspect_bloom(raw.to_owned(), turn)
    }

    /// Calls `inspect_bloom` via `Tools` without compiling or executing any WebAssembly.
    pub fn request_inspect_bloom(&mut self, bundle_path: String, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            self.set_bloom_modal(BloomModalState::ImportPrompt {
                path_draft: bundle_path,
                status: String::from("Bundle inspection is unavailable in offscreen UI sandboxes."),
                is_error: true,
                loading: false,
            });
            return Ok(());
        }
        if !self.link.has_bundle_tools() {
            self.set_bloom_modal(BloomModalState::ImportPrompt {
                path_draft: bundle_path,
                status: String::from("Bundle tools are still starting — try again in a moment."),
                is_error: true,
                loading: false,
            });
            return Ok(());
        }
        let req = InspectBloom { path: Str::copy_str(&bundle_path) };
        let Some(input) = Self::put_encoded(&req, turn) else {
            self.set_bloom_modal(BloomModalState::ImportPrompt {
                path_draft: bundle_path,
                status: String::from("Engine blob store is full — could not send inspect_bloom."),
                is_error: true,
                loading: false,
            });
            return Ok(());
        };
        self.set_bloom_modal(BloomModalState::ImportPrompt {
            path_draft: bundle_path,
            status: String::from("Inspecting bundle manifest and capabilities..."),
            is_error: false,
            loading: true,
        });
        let call = CallTool {
            tool: Str::from_static(InspectBloom::NAME),
            revision: self.link.tools_revision(),
            input,
            caller: Caller::Owner,
        };
        turn.to(path::<Tools>(())).ask(&call, &DeskToolCall::InspectBloom)?;
        Ok(())
    }

    /// Confirms the pre-run Trust Review and calls `import_bloom` with `activate: true`.
    pub fn request_confirm_import_bloom(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let bundle_path = match &mut self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { path: bundle_path, importing, error, .. } => {
                if *importing {
                    return Ok(());
                }
                *importing = true;
                error.clear();
                bundle_path.clone()
            }
            _ => return Ok(()),
        };
        if self.is_sandbox() {
            self.set_bloom_modal(BloomModalState::Closed);
            return Ok(());
        }
        let req = ImportBloom { path: Str::copy_str(&bundle_path), activate: true };
        let Some(input) = Self::put_encoded(&req, turn) else {
            if let BloomModalState::TrustReview { importing, error, .. } = &mut self.drawer_cache.bloom_modal {
                *importing = false;
                *error = String::from("Engine blob store is full — could not send import_bloom.");
            }
            return Ok(());
        };
        let call = CallTool {
            tool: Str::from_static(ImportBloom::NAME),
            revision: self.link.tools_revision(),
            input,
            caller: Caller::Owner,
        };
        turn.to(path::<Tools>(())).ask(&call, &DeskToolCall::ImportBloom)?;
        Ok(())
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

    /// Handles `Tools::CallTool` reply for `inspect_bloom`.
    pub fn on_bloom_inspected(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) {
        let current_path = match &self.drawer_cache.bloom_modal {
            BloomModalState::ImportPrompt { path_draft, .. } => path_draft.clone(),
            BloomModalState::TrustReview { path, .. } => path.clone(),
            BloomModalState::Closed => String::new(),
        };
        match answered {
            Answered::Yes(Called::Output(blob)) => {
                let bytes = turn.read(&blob);
                match from_bytes::<BloomInspection>(bytes, &mut Budget::new(BLOOM_REPLY_BUDGET_BYTES)) {
                    Ok(inspection) => {
                        self.set_bloom_modal(BloomModalState::TrustReview {
                            path: current_path,
                            inspection: Box::new(inspection),
                            importing: false,
                            error: String::new(),
                        });
                    }
                    Err(why) => {
                        self.set_bloom_modal(BloomModalState::ImportPrompt {
                            path_draft: current_path,
                            status: format!("Could not decode bundle inspection: {why}"),
                            is_error: true,
                            loading: false,
                        });
                    }
                }
            }
            Answered::Yes(Called::Refused(why)) => {
                self.set_bloom_modal(BloomModalState::ImportPrompt {
                    path_draft: current_path,
                    status: why.as_str().to_owned(),
                    is_error: true,
                    loading: false,
                });
            }
            other => {
                self.set_bloom_modal(BloomModalState::ImportPrompt {
                    path_draft: current_path,
                    status: format!("inspect_bloom did not complete: {other:?}"),
                    is_error: true,
                    loading: false,
                });
            }
        }
    }

    /// Handles `Tools::CallTool` reply for `import_bloom`.
    pub fn on_bloom_imported(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Called::Output(blob)) => {
                let bytes = turn.read(&blob);
                match from_bytes::<ImportBloomOutcome>(bytes, &mut Budget::new(BLOOM_REPLY_BUDGET_BYTES)) {
                    Ok(outcome) => {
                        turn.log(
                            Level::Info,
                            format_args!(
                                "imported .bloom '{}' (pin='{}', branch='{}')",
                                outcome.id, outcome.pin_name, outcome.branch
                            ),
                        );
                        self.set_bloom_modal(BloomModalState::Closed);
                        if outcome.pinned {
                            self.send_stage_command(&StageBusCommand::SelectStage(outcome.pin_name), turn)?;
                        }
                    }
                    Err(why) => {
                        if let BloomModalState::TrustReview { importing, error, .. } =
                            &mut self.drawer_cache.bloom_modal
                        {
                            *importing = false;
                            *error = format!("Could not decode import result: {why}");
                        }
                    }
                }
            }
            Answered::Yes(Called::Refused(why)) => {
                if let BloomModalState::TrustReview { importing, error, .. } = &mut self.drawer_cache.bloom_modal {
                    *importing = false;
                    why.as_str().clone_into(error);
                }
            }
            other => {
                if let BloomModalState::TrustReview { importing, error, .. } = &mut self.drawer_cache.bloom_modal {
                    *importing = false;
                    *error = format!("import_bloom failed: {other:?}");
                }
            }
        }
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
                        let filename = path_basename(path);
                        let dir = path_parent(path);
                        if dir.is_empty() {
                            state.status = format!(
                                "Exported {} ({}): {filename}",
                                outcome.mode,
                                format_byte_size(outcome.compressed_bytes),
                            );
                        } else {
                            state.status = format!(
                                "Exported {} ({}): {filename}\n{dir}",
                                outcome.mode,
                                format_byte_size(outcome.compressed_bytes),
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

    /// Opens the native OS Open File dialog for selecting a `.bloom` bundle to import.
    pub fn request_browse_import_bloom(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.drawer_cache.bloom_picker.import_open {
            return Ok(());
        }
        let default_directory = path_parent(&self.bloom_import_path_draft()).to_owned();
        self.drawer_cache.bloom_picker.import_open = true;
        if let BloomModalState::ImportPrompt { status, is_error, .. } = &mut self.drawer_cache.bloom_modal {
            status.clear();
            *is_error = false;
        }
        let req = PickFile {
            mode: FilePickerMode::OpenFile,
            title: text!("Import .bloom Project"),
            filters: vec![FileFilter { name: text!("Bloomery Bundle"), extensions: vec![text!("bloom")] }],
            default_name: text!(""),
            default_directory: Str::from_owned(default_directory),
        };
        turn.run(&req, &BloomFilePickTarget::ImportBundle)?;
        Ok(())
    }

    /// Opens the native OS directory picker for selecting a `bloom.toml` project folder.
    pub fn request_browse_export_dir(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.sync_bloom_export_to_active_stage();
        if self.drawer_cache.bloom_picker.export_dir_open || self.drawer_cache.bloom_export.exporting {
            return Ok(());
        }
        let default_directory = self.drawer_cache.bloom_export.project_dir_draft.trim().to_owned();
        self.drawer_cache.bloom_picker.export_dir_open = true;
        let req = PickFile {
            mode: FilePickerMode::PickDirectory,
            title: text!("Select Bloomery Project Directory"),
            filters: Vec::new(),
            default_name: text!(""),
            default_directory: Str::from_owned(default_directory),
        };
        turn.run(&req, &BloomFilePickTarget::ExportProjectDir)?;
        Ok(())
    }

    /// Opens the native OS Save File dialog for choosing a destination `.bloom` path.
    pub fn request_browse_export_output(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.sync_bloom_export_to_active_stage();
        if self.drawer_cache.bloom_picker.export_output_open || self.drawer_cache.bloom_export.exporting {
            return Ok(());
        }
        let current = self.bloom_export_output_draft();
        let default_name = ensure_bloom_extension(path_basename(&current));
        let default_directory = path_parent(&current).to_owned();
        self.drawer_cache.bloom_picker.export_output_open = true;
        let req = PickFile {
            mode: FilePickerMode::SaveFile,
            title: text!("Export .bloom Bundle"),
            filters: vec![FileFilter { name: text!("Bloomery Bundle"), extensions: vec![text!("bloom")] }],
            default_name: Str::from_owned(default_name),
            default_directory: Str::from_owned(default_directory),
        };
        turn.run(&req, &BloomFilePickTarget::ExportOutputFile)?;
        Ok(())
    }

    /// Handles completion of a [`PickFile`] native file dialog job.
    pub fn on_bloom_file_picked(
        &mut self,
        answered: Answered<PickedFile>,
        target: BloomFilePickTarget,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match target {
            BloomFilePickTarget::ImportBundle => self.drawer_cache.bloom_picker.import_open = false,
            BloomFilePickTarget::ExportProjectDir => self.drawer_cache.bloom_picker.export_dir_open = false,
            BloomFilePickTarget::ExportOutputFile => self.drawer_cache.bloom_picker.export_output_open = false,
        }
        match answered {
            Answered::Yes(PickedFile::Chosen { path }) => match target {
                BloomFilePickTarget::ImportBundle => {
                    self.update_import_bloom_path(path.as_str().to_owned());
                    self.request_inspect_bloom_from_prompt(turn)?;
                }
                BloomFilePickTarget::ExportProjectDir => {
                    self.update_export_bloom_dir(path.as_str().to_owned());
                }
                BloomFilePickTarget::ExportOutputFile => {
                    self.update_export_bloom_output(ensure_bloom_extension(path.as_str()));
                }
            },
            Answered::Yes(PickedFile::Cancelled) => {}
            Answered::Yes(PickedFile::Unavailable) | Answered::No(_) => {
                let message = String::from("Native file picker is unavailable here — enter a path directly.");
                match target {
                    BloomFilePickTarget::ImportBundle => {
                        if let BloomModalState::ImportPrompt { status, is_error, .. } =
                            &mut self.drawer_cache.bloom_modal
                        {
                            *status = message;
                            *is_error = true;
                        }
                    }
                    BloomFilePickTarget::ExportProjectDir | BloomFilePickTarget::ExportOutputFile => {
                        self.sync_bloom_export_to_active_stage();
                        self.drawer_cache.bloom_export.status = message;
                        self.drawer_cache.bloom_export.is_error = true;
                    }
                }
            }
        }
        Ok(())
    }

    /// Populates the `fixture-bloom` offscreen sandbox fixture with a realistic Capability & Trust Review modal.
    pub fn seed_bloom_fixture(&mut self, now_seconds: u64) {
        self.seed_chat_fixture(now_seconds);
        let entry_kind = KindName::parse("community.synth_pad").unwrap_or_else(|| KindName::new("bloomery.pong"));
        let inspection = BloomInspection {
            manifest: BloomManifest {
                format_version: CURRENT_FORMAT_VERSION,
                id: text!("synth-pad"),
                title: text!("Modular Synth Pad"),
                version: BloomVersion { major: 1, minor: 2, patch: 0 },
                author: text!("K. Sato"),
                description: text!(
                    "Interactive polyphonic synth pad with live waveform visualizer and preset sharing."
                ),
                min_bloomery_version: BloomVersion { major: 0, minor: 1, patch: 0 },
                mode: BundleMode::Hybrid,
                entry: BloomEntry {
                    pin_name: text!("synth-pad"),
                    actor_kind: entry_kind.clone(),
                    layer: BloomLayer::Board,
                },
                crate_dir: text!("."),
                thumbnail_svg: None,
            },
            wasm_bytes: 342_512,
            wasm_digest: None,
            source_file_count: 14,
            source_bytes: 48_920,
            declared_actors: vec![DeclaredActor { name: entry_kind, dependency_count: 3, handler_count: 7 }],
            capabilities: vec![
                DeclaredCapability {
                    root_kind: KindName::new("aether.ui.cork_board"),
                    tier: CapabilityTier::Standard,
                    label: text!("Screen & UI rendering"),
                },
                DeclaredCapability {
                    root_kind: KindName::new("aether.window.windows"),
                    tier: CapabilityTier::Standard,
                    label: text!("Window input & resize events"),
                },
                DeclaredCapability {
                    root_kind: KindName::new("aether.http.http"),
                    tier: CapabilityTier::Elevated,
                    label: text!("Outbound HTTP network requests"),
                },
            ],
            has_elevated_capabilities: true,
        };
        self.set_bloom_modal(BloomModalState::TrustReview {
            path: String::from("/Users/shared/Downloads/synth-pad.bloom"),
            inspection: Box::new(inspection),
            importing: false,
            error: String::new(),
        });
    }
}

/// Formats a byte count cleanly in bytes, KB, or MB.
fn format_byte_size(bytes: u64) -> Str {
    if bytes < 1024 {
        text!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        let kb_tenths = (bytes * 10) / 1024;
        text!("{}.{} KB", kb_tenths / 10, kb_tenths % 10)
    } else {
        let mb_tenths = (bytes * 10) / (1024 * 1024);
        text!("{}.{} MB", mb_tenths / 10, mb_tenths % 10)
    }
}

fn path_basename(path: &str) -> &str {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().filter(|part| !part.is_empty()).unwrap_or(trimmed)
}

fn path_parent(path: &str) -> &str {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    match trimmed.rfind(['/', '\\']) {
        Some(0) => "/",
        Some(index) => &trimmed[..index],
        None => "",
    }
}

fn ensure_bloom_extension(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::from("project.bloom");
    }
    if trimmed.len() >= 6 && trimmed[trimmed.len() - 6..].eq_ignore_ascii_case(".bloom") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.bloom")
    }
}

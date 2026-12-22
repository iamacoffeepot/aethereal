//! `.bloom` project bundle import, pre-run static capability trust review, export modal state, and tool dispatch.

use crate::Desk;
use crate::live::DeskToolCall;
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_bundle::{
    BloomEntry, BloomInspection, BloomLayer, BloomManifest, BloomVersion, BundleMode, CURRENT_FORMAT_VERSION,
    CapabilityTier, DeclaredActor, DeclaredCapability, ExportBloom, ExportBloomOutcome, ImportBloom,
    ImportBloomOutcome, InspectBloom,
};
use aethereal_bloomery_stage::{StageBusCommand, is_void_stage};
use aethereal_data::{Budget, KindName, Str, from_bytes, text};
use aethereal_tools::{CallTool, Called, Caller, ToolSpec as _, Tools};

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

/// Ephemeral state machine for the `.bloom` import, capability trust review, and export modal.
#[derive(Debug, Default)]
pub enum BloomModalState {
    #[default]
    Closed,
    /// Prompt asking the user for a `.bloom` file path (or inviting drag-and-drop onto the window).
    ImportPrompt { path_draft: String, status: String, is_error: bool, loading: bool },
    /// Pre-run Capability & Trust Review displaying compiler-verified `aethereal.declared` capabilities before launch.
    TrustReview { path: String, inspection: Box<BloomInspection>, importing: bool, error: String },
    /// Export modal packing a built-in screen or `bloom.toml` directory into a portable `.bloom` file.
    ExportPrompt {
        project_title: String,
        builtin_screen: String,
        project_dir_draft: String,
        output_path_draft: String,
        mode: BundleMode,
        exporting: bool,
        status: String,
        is_error: bool,
    },
}

impl Desk {
    /// Whether any `.bloom` modal is currently open.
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

    /// Whether the `.bloom` modal is showing the project export dialog.
    #[must_use]
    pub fn bloom_modal_is_export_prompt(&self) -> bool {
        matches!(self.drawer_cache.bloom_modal, BloomModalState::ExportPrompt { .. })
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
    pub fn bloom_import_status(&self) -> String {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::ImportPrompt { status, .. } => status.clone(),
            _ => String::new(),
        }
    }

    /// Whether [`Self::bloom_import_status`] is non-empty.
    #[must_use]
    pub fn bloom_import_has_status(&self) -> bool {
        !self.bloom_import_status().is_empty()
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
    pub fn bloom_trust_title(&self) -> String {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { inspection, .. } => inspection.manifest.title.as_str().to_owned(),
            _ => String::new(),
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
    pub fn bloom_trust_subtitle(&self) -> String {
        let BloomModalState::TrustReview { inspection, .. } = &self.drawer_cache.bloom_modal else {
            return String::new();
        };
        let m = &inspection.manifest;
        if m.author.as_str().is_empty() {
            format!("{} • v{}", m.id, m.version)
        } else {
            format!("{} • v{} • by {}", m.id, m.version, m.author)
        }
    }

    /// Optional description line in the Trust Review modal.
    #[must_use]
    pub fn bloom_trust_description(&self) -> String {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { inspection, .. } => inspection.manifest.description.as_str().to_owned(),
            _ => String::new(),
        }
    }

    /// Whether the Trust Review modal has a non-empty description.
    #[must_use]
    pub fn bloom_trust_has_description(&self) -> bool {
        !self.bloom_trust_description().is_empty()
    }

    /// Payload summary line (`WASM: ... • Source: ...`).
    #[must_use]
    pub fn bloom_trust_payload_summary(&self) -> String {
        let BloomModalState::TrustReview { inspection, .. } = &self.drawer_cache.bloom_modal else {
            return String::new();
        };
        let wasm_part = if inspection.wasm_bytes == 0 {
            String::from("No prebuilt .wasm")
        } else {
            format!("WASM {}", format_byte_size(inspection.wasm_bytes))
        };
        let source_part = if inspection.source_file_count == 0 {
            String::from("No editable source")
        } else {
            format!("{} source files ({})", inspection.source_file_count, format_byte_size(inspection.source_bytes))
        };
        format!("{wasm_part}  •  {source_part}")
    }

    /// Entry screen summary line (`Entry: pin ... -> kind ...`).
    #[must_use]
    pub fn bloom_trust_entry_summary(&self) -> String {
        let BloomModalState::TrustReview { inspection, .. } = &self.drawer_cache.bloom_modal else {
            return String::new();
        };
        let entry = &inspection.manifest.entry;
        format!("Entry pin '{}'  →  {} ({})", entry.pin_name, entry.actor_kind, entry.layer)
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
    pub fn bloom_trust_error(&self) -> String {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::TrustReview { error, .. } => error.clone(),
            _ => String::new(),
        }
    }

    /// Whether [`Self::bloom_trust_error`] is non-empty.
    #[must_use]
    pub fn bloom_trust_has_error(&self) -> bool {
        !self.bloom_trust_error().is_empty()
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

    /// Title shown in the Export `.bloom` modal.
    #[must_use]
    pub fn bloom_export_title(&self) -> String {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::ExportPrompt { project_title, .. } => format!("Export {project_title} as .bloom"),
            _ => String::new(),
        }
    }

    /// Subtitle explaining built-in vs directory export in the Export modal.
    #[must_use]
    pub fn bloom_export_subtitle(&self) -> String {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::ExportPrompt { builtin_screen, .. } if !builtin_screen.is_empty() => {
                format!(
                    "Built-in screen '{builtin_screen}' — Play-Only exports directly; add a bloom.toml directory for Hybrid."
                )
            }
            _ => String::from("Point to a project directory containing bloom.toml and choose an output .bloom file."),
        }
    }

    /// Current source directory draft in the Export modal.
    #[must_use]
    pub fn bloom_export_dir_draft(&self) -> String {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::ExportPrompt { project_dir_draft, .. } => project_dir_draft.clone(),
            _ => String::new(),
        }
    }

    /// Current destination path draft in the Export modal.
    #[must_use]
    pub fn bloom_export_output_draft(&self) -> String {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::ExportPrompt { output_path_draft, .. } => output_path_draft.clone(),
            _ => String::new(),
        }
    }

    /// Whether the selected export mode matches `mode`.
    #[must_use]
    pub fn bloom_export_mode_is(&self, mode: BundleMode) -> bool {
        matches!(self.drawer_cache.bloom_modal, BloomModalState::ExportPrompt { mode: current, .. } if current == mode)
    }

    /// Whether the Export modal should display the `bloom.toml` source directory input.
    #[must_use]
    pub fn bloom_export_show_dir_input(&self) -> bool {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::ExportPrompt { builtin_screen, mode, .. } => {
                builtin_screen.is_empty() || *mode != BundleMode::PlayOnly
            }
            _ => false,
        }
    }

    /// Inline feedback or error text inside the Export modal.
    #[must_use]
    pub fn bloom_export_status(&self) -> String {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::ExportPrompt { status, .. } => status.clone(),
            _ => String::new(),
        }
    }

    /// Whether [`Self::bloom_export_status`] is non-empty.
    #[must_use]
    pub fn bloom_export_has_status(&self) -> bool {
        !self.bloom_export_status().is_empty()
    }

    /// Whether [`Self::bloom_export_status`] represents an error.
    #[must_use]
    pub fn bloom_export_is_error(&self) -> bool {
        matches!(self.drawer_cache.bloom_modal, BloomModalState::ExportPrompt { is_error: true, .. })
    }

    /// Whether the Export button is enabled.
    #[must_use]
    pub fn bloom_export_can_submit(&self) -> bool {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::ExportPrompt {
                builtin_screen,
                project_dir_draft,
                output_path_draft,
                mode,
                exporting,
                ..
            } => {
                if *exporting || output_path_draft.trim().is_empty() {
                    return false;
                }
                let has_dir = !project_dir_draft.trim().is_empty();
                has_dir || (!builtin_screen.is_empty() && *mode == BundleMode::PlayOnly)
            }
            _ => false,
        }
    }

    /// Primary button label in the Export modal.
    #[must_use]
    pub fn bloom_export_submit_label(&self) -> &'static str {
        match &self.drawer_cache.bloom_modal {
            BloomModalState::ExportPrompt { exporting: true, .. } => "Exporting...",
            _ => "Export .bloom",
        }
    }

    /// Opens the Import `.bloom` prompt modal.
    pub fn show_import_bloom_modal(&mut self) {
        self.drawer_cache.bloom_modal = BloomModalState::ImportPrompt {
            path_draft: String::new(),
            status: String::new(),
            is_error: false,
            loading: false,
        };
    }

    /// Closes any open `.bloom` modal.
    pub fn dismiss_bloom_modal(&mut self) {
        self.drawer_cache.bloom_modal = BloomModalState::Closed;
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
            self.drawer_cache.bloom_modal = BloomModalState::ImportPrompt {
                path_draft: bundle_path,
                status: String::from("Bundle inspection is unavailable in offscreen UI sandboxes."),
                is_error: true,
                loading: false,
            };
            return Ok(());
        }
        if !self.link.has_bundle_tools() {
            self.drawer_cache.bloom_modal = BloomModalState::ImportPrompt {
                path_draft: bundle_path,
                status: String::from("Bundle tools are still starting — try again in a moment."),
                is_error: true,
                loading: false,
            };
            return Ok(());
        }
        let req = InspectBloom { path: Str::copy_str(&bundle_path) };
        let Some(input) = Self::put_encoded(&req, turn) else {
            self.drawer_cache.bloom_modal = BloomModalState::ImportPrompt {
                path_draft: bundle_path,
                status: String::from("Engine blob store is full — could not send inspect_bloom."),
                is_error: true,
                loading: false,
            };
            return Ok(());
        };
        self.drawer_cache.bloom_modal = BloomModalState::ImportPrompt {
            path_draft: bundle_path,
            status: String::from("Inspecting bundle manifest and capabilities..."),
            is_error: false,
            loading: true,
        };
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
            self.drawer_cache.bloom_modal = BloomModalState::Closed;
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

    /// Opens the Export `.bloom` modal prefilled for the currently active project stage.
    pub fn show_export_active_bloom_modal(&mut self) {
        let active_id = self.active_stage_id();
        let active_index = self.all_project_entries().into_iter().position(|(id, _, _)| id == active_id).unwrap_or(0);
        self.show_export_bloom_modal(active_index as u64);
    }

    /// Opens the Export `.bloom` modal prefilled for the project at `index` in the Projects Sidebar.
    pub fn show_export_bloom_modal(&mut self, index: u64) {
        let Ok(idx) = usize::try_from(index) else {
            return;
        };
        let Some((stage_id, title, _)) = self.all_project_entries().into_iter().nth(idx) else {
            return;
        };
        let slug = if is_void_stage(stage_id.as_str()) {
            String::from("void")
        } else {
            stage_id.as_str().to_owned()
        };
        let builtin_screen = match slug.as_str() {
            "pong" | "sandbox" | "scratchpad" | "void" | "desk" => slug.clone(),
            _ => String::new(),
        };
        let default_mode = if builtin_screen.is_empty() {
            BundleMode::Hybrid
        } else {
            BundleMode::PlayOnly
        };
        self.drawer_cache.bloom_modal = BloomModalState::ExportPrompt {
            project_title: title.as_str().to_owned(),
            builtin_screen,
            project_dir_draft: String::new(),
            output_path_draft: format!("{slug}.bloom"),
            mode: default_mode,
            exporting: false,
            status: String::new(),
            is_error: false,
        };
    }

    /// Updates the bundle mode chip inside the Export `.bloom` modal.
    pub fn update_export_bloom_mode(&mut self, mode: BundleMode) {
        if let BloomModalState::ExportPrompt { mode: current, status, is_error, .. } =
            &mut self.drawer_cache.bloom_modal
        {
            *current = mode;
            status.clear();
            *is_error = false;
        }
    }

    /// Updates the source directory draft inside the Export `.bloom` modal.
    pub fn update_export_bloom_dir(&mut self, value: String) {
        if let BloomModalState::ExportPrompt { project_dir_draft, status, is_error, .. } =
            &mut self.drawer_cache.bloom_modal
        {
            *project_dir_draft = value;
            status.clear();
            *is_error = false;
        }
    }

    /// Updates the output file path draft inside the Export `.bloom` modal.
    pub fn update_export_bloom_output(&mut self, value: String) {
        if let BloomModalState::ExportPrompt { output_path_draft, status, is_error, .. } =
            &mut self.drawer_cache.bloom_modal
        {
            *output_path_draft = value;
            status.clear();
            *is_error = false;
        }
    }

    /// Dispatches `export_bloom` via `Tools` from the Export `.bloom` modal.
    pub fn request_export_bloom(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let req = match &mut self.drawer_cache.bloom_modal {
            BloomModalState::ExportPrompt {
                builtin_screen,
                project_dir_draft,
                output_path_draft,
                mode,
                exporting,
                status,
                is_error,
                ..
            } => {
                if *exporting || output_path_draft.trim().is_empty() {
                    return Ok(());
                }
                let dir_trimmed = project_dir_draft.trim();
                let out_trimmed = output_path_draft.trim();
                if dir_trimmed.is_empty() && builtin_screen.is_empty() {
                    *status = String::from("Enter a project directory containing bloom.toml.");
                    *is_error = true;
                    return Ok(());
                }
                *exporting = true;
                *status = String::from("Packing and validating .bloom bundle...");
                *is_error = false;
                ExportBloom {
                    project_dir: Str::copy_str(dir_trimmed),
                    output_path: Str::copy_str(out_trimmed),
                    wasm_path: None,
                    builtin_screen: (!builtin_screen.is_empty()).then(|| Str::copy_str(builtin_screen)),
                    mode: Some(Str::from_static(mode.as_str())),
                }
            }
            _ => return Ok(()),
        };
        if self.is_sandbox() {
            if let BloomModalState::ExportPrompt { exporting, status, is_error, .. } =
                &mut self.drawer_cache.bloom_modal
            {
                *exporting = false;
                *status = String::from("Export is disabled in offscreen UI sandboxes.");
                *is_error = true;
            }
            return Ok(());
        }
        if !self.link.has_bundle_tools() {
            if let BloomModalState::ExportPrompt { exporting, status, is_error, .. } =
                &mut self.drawer_cache.bloom_modal
            {
                *exporting = false;
                *status = String::from("Bundle tools are still starting — try again in a moment.");
                *is_error = true;
            }
            return Ok(());
        }
        let Some(input) = Self::put_encoded(&req, turn) else {
            if let BloomModalState::ExportPrompt { exporting, status, is_error, .. } =
                &mut self.drawer_cache.bloom_modal
            {
                *exporting = false;
                *status = String::from("Engine blob store is full — could not send export_bloom.");
                *is_error = true;
            }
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
            _ => String::new(),
        };
        match answered {
            Answered::Yes(Called::Output(blob)) => {
                let bytes = turn.read(&blob);
                match from_bytes::<BloomInspection>(bytes, &mut Budget::new(BLOOM_REPLY_BUDGET_BYTES)) {
                    Ok(inspection) => {
                        self.drawer_cache.bloom_modal = BloomModalState::TrustReview {
                            path: current_path,
                            inspection: Box::new(inspection),
                            importing: false,
                            error: String::new(),
                        };
                    }
                    Err(why) => {
                        self.drawer_cache.bloom_modal = BloomModalState::ImportPrompt {
                            path_draft: current_path,
                            status: format!("Could not decode bundle inspection: {why}"),
                            is_error: true,
                            loading: false,
                        };
                    }
                }
            }
            Answered::Yes(Called::Refused(why)) => {
                self.drawer_cache.bloom_modal = BloomModalState::ImportPrompt {
                    path_draft: current_path,
                    status: why.as_str().to_owned(),
                    is_error: true,
                    loading: false,
                };
            }
            other => {
                self.drawer_cache.bloom_modal = BloomModalState::ImportPrompt {
                    path_draft: current_path,
                    status: format!("inspect_bloom did not complete: {other:?}"),
                    is_error: true,
                    loading: false,
                };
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
                        self.drawer_cache.bloom_modal = BloomModalState::Closed;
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
        if let BloomModalState::ExportPrompt { exporting, status, is_error, .. } = &mut self.drawer_cache.bloom_modal {
            *exporting = false;
            match answered {
                Answered::Yes(Called::Output(blob)) => {
                    let bytes = turn.read(&blob);
                    match from_bytes::<ExportBloomOutcome>(bytes, &mut Budget::new(BLOOM_REPLY_BUDGET_BYTES)) {
                        Ok(outcome) => {
                            *is_error = false;
                            *status = format!(
                                "Exported {} ({}) to {}",
                                outcome.mode,
                                format_byte_size(outcome.compressed_bytes),
                                outcome.path
                            );
                        }
                        Err(why) => {
                            *is_error = true;
                            *status = format!("Could not decode export result: {why}");
                        }
                    }
                }
                Answered::Yes(Called::Refused(why)) => {
                    *is_error = true;
                    why.as_str().clone_into(status);
                }
                other => {
                    *is_error = true;
                    *status = format!("export_bloom failed: {other:?}");
                }
            }
        }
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
        self.drawer_cache.bloom_modal = BloomModalState::TrustReview {
            path: String::from("/Users/shared/Downloads/synth-pad.bloom"),
            inspection: Box::new(inspection),
            importing: false,
            error: String::new(),
        };
    }
}

/// Formats a byte count cleanly in bytes, KB, or MB.
fn format_byte_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        let kb_tenths = (bytes * 10) / 1024;
        format!("{}.{} KB", kb_tenths / 10, kb_tenths % 10)
    } else {
        let mb_tenths = (bytes * 10) / (1024 * 1024);
        format!("{}.{} MB", mb_tenths / 10, mb_tenths % 10)
    }
}

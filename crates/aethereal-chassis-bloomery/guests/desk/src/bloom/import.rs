//! `.bloom` import modal state getters, file-drop entry, and `inspect_bloom` / `import_bloom` tool flows.

use super::{BLOOM_REPLY_BUDGET_BYTES, BloomModalState};
use crate::live::DeskToolCall;
use crate::{BloomModalNode, Desk, DeskNode};
use aethereal_actor::{Answered, Fault, Level, Turn, path};
use aethereal_bloomery_bundle::{BloomInspection, ImportBloom, ImportBloomOutcome, InspectBloom};
use aethereal_bloomery_stage::{StageBusCommand, StageId};
use aethereal_data::{Budget, Str, from_bytes};
use aethereal_tools::{CallTool, Called, Caller, ToolSpec as _, Tools};

impl Desk {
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
                                outcome.id,
                                outcome.stage,
                                outcome
                                    .branch
                                    .as_ref()
                                    .map_or_else(Str::empty, aethereal_bloomery_views::HeadRef::to_ref_name)
                            ),
                        );
                        self.set_bloom_modal(BloomModalState::Closed);
                        if outcome.pinned {
                            self.send_stage_command(
                                &StageBusCommand::SelectStage(StageId::Project(outcome.stage)),
                                turn,
                            )?;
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
}

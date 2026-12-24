//! Native OS file and directory picker integration for `.bloom` import and export fields.

use super::{BloomFilePickTarget, BloomModalState};
use crate::Desk;
use aethereal_actor::{Answered, Fault, Turn};
use aethereal_data::{Str, text};
use aethereal_window::{FileFilter, FilePickerMode, PickFile, PickedFile};

impl Desk {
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

    /// Opens the native OS Open File dialog for selecting a `.bloom` bundle to import.
    pub fn request_browse_import_bloom(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.drawer_cache.bloom_picker.import_open {
            return Ok(());
        }
        let default_directory = super::path_parent(&self.bloom_import_path_draft()).to_owned();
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
        let default_name = super::ensure_bloom_extension(super::path_basename(&current));
        let default_directory = super::path_parent(&current).to_owned();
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
                    self.update_export_bloom_output(super::ensure_bloom_extension(path.as_str()));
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
}

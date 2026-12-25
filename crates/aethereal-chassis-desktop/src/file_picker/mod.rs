//! Native OS file dialogs on the desktop, run on [`BlockingPool`] so neither the winit event loop nor the engine's I/O
//! runner ever blocks while the person browses files.
//!
//! Uses `rfd::AsyncFileDialog` (pure-Rust `xdg-portal` on Linux with no GTK3 dependency, native `AppKit` main-queue
//! dispatch on macOS, native COM dialogs on Windows).

use aethereal_actor::ServiceFuture;
use aethereal_chassis_headless::{BlockingPool, Errand};
use aethereal_window::{
    FileFilter, FilePicked, FilePicker, FilePickerMode, FilePicking, FileSaved, FileSaving, PickFile, SaveFileMetadata,
};
use core::num::NonZeroUsize;
#[cfg(target_os = "linux")]
use std::env;
use std::path::Path;

/// The host's native file picker, served to desktop jobs via `Service<dyn FilePicker>`.
pub struct SystemFilePicker {
    pool: BlockingPool<Errand>,
}

impl SystemFilePicker {
    /// Starts the desktop file-picker worker on [`BlockingPool`].
    #[must_use]
    pub fn new() -> Self {
        Self { pool: BlockingPool::errands("aethereal-file-picker", NonZeroUsize::MIN) }
    }
}

impl Default for SystemFilePicker {
    fn default() -> Self {
        Self::new()
    }
}

impl FilePicker for SystemFilePicker {
    fn pick(&self, request: &PickFile) -> FilePicking<'_> {
        let req = request.clone();
        let reply = self.pool.ask(move || run_dialog_with_display(has_display_session(), &req));

        ServiceFuture::pending(async move { reply.await.unwrap_or(FilePicked::Unavailable) })
    }

    fn save(&self, request: &SaveFileMetadata, contents: Vec<u8>) -> FileSaving<'_> {
        let req = request.clone();
        let reply = self.pool.ask(move || run_save_dialog_with_display(has_display_session(), &req, &contents));

        ServiceFuture::pending(async move { reply.await.unwrap_or(FileSaved::Unavailable) })
    }
}

fn has_display_session() -> bool {
    #[cfg(target_os = "linux")]
    {
        env::var_os("WAYLAND_DISPLAY").is_some() || env::var_os("DISPLAY").is_some()
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

fn build_dialog(
    title: &str,
    default_name: &str,
    default_directory: &str,
    filters: &[FileFilter],
    apply_default_name: bool,
    apply_filters: bool,
) -> rfd::AsyncFileDialog {
    let mut dialog = rfd::AsyncFileDialog::new();
    let clean_title = title.replace('\0', "");
    if !clean_title.is_empty() {
        dialog = dialog.set_title(clean_title);
    }
    let clean_name = default_name.replace('\0', "");
    if apply_default_name && !clean_name.is_empty() {
        dialog = dialog.set_file_name(clean_name);
    }
    let clean_dir = default_directory.replace('\0', "");
    if !clean_dir.is_empty() && Path::new(&clean_dir).is_dir() {
        dialog = dialog.set_directory(clean_dir);
    }
    if apply_filters {
        for filter in filters {
            let name = filter.name.as_str().replace('\0', "");
            let exts: Vec<String> = filter
                .extensions
                .iter()
                .map(|ext| ext.as_str().trim_start_matches('.').replace('\0', ""))
                .filter(|ext| !ext.is_empty())
                .collect();
            if !name.is_empty() && !exts.is_empty() {
                dialog = dialog.add_filter(name, &exts);
            }
        }
    }

    dialog
}

fn run_dialog_with_display(has_display: bool, request: &PickFile) -> FilePicked {
    if !has_display {
        return FilePicked::Unavailable;
    }

    let dialog = build_dialog(
        request.title.as_str(),
        request.default_name.as_str(),
        request.default_directory.as_str(),
        &request.filters,
        matches!(request.mode, FilePickerMode::SaveFile),
        !matches!(request.mode, FilePickerMode::PickDirectory),
    );
    let chosen = pollster::block_on(async move {
        match request.mode {
            FilePickerMode::OpenFile => dialog.pick_file().await,
            FilePickerMode::SaveFile => dialog.save_file().await,
            FilePickerMode::PickDirectory => dialog.pick_folder().await,
        }
    });

    chosen.map_or(FilePicked::Cancelled, |handle| FilePicked::Chosen(handle.path().to_string_lossy().into_owned()))
}

fn run_save_dialog_with_display(has_display: bool, request: &SaveFileMetadata, contents: &[u8]) -> FileSaved {
    if !has_display {
        return FileSaved::Unavailable;
    }

    let dialog = build_dialog(
        request.title.as_str(),
        request.default_name.as_str(),
        request.default_directory.as_str(),
        &request.filters,
        true,
        true,
    );
    let bytes_written = u64::try_from(contents.len()).unwrap_or(u64::MAX);

    pollster::block_on(async move {
        let Some(handle) = dialog.save_file().await else {
            return FileSaved::Cancelled;
        };
        let path = handle.path().to_string_lossy().into_owned();
        match handle.write(contents).await {
            Ok(()) => FileSaved::Saved { path, bytes_written },
            Err(error) => FileSaved::Failed { message: error.to_string() },
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::text;

    #[test]
    fn desktop_file_picker_returns_unavailable_without_display_session() {
        // Catches headless desktop environments attempting D-Bus portal calls instead of answering Unavailable.
        let pick_req = PickFile {
            mode: FilePickerMode::OpenFile,
            title: text!("Open"),
            filters: Vec::new(),
            default_name: text!(""),
            default_directory: text!(""),
        };
        assert_eq!(run_dialog_with_display(false, &pick_req), FilePicked::Unavailable);

        let save_req = SaveFileMetadata {
            title: text!("Export Audio"),
            filters: vec![FileFilter { name: text!("MP3 Audio"), extensions: vec![text!("mp3")] }],
            default_name: text!("piece.mp3"),
            default_directory: text!(""),
        };
        assert_eq!(run_save_dialog_with_display(false, &save_req, b"mp3-bytes"), FileSaved::Unavailable);
    }

    #[test]
    fn build_dialog_sanitizes_nul_bytes_and_leading_dots() {
        // Catches panics or malformed filter lists when callers pass leading dots or embedded NULs.
        let filters = vec![FileFilter {
            name: text!("Audio\0Files"),
            extensions: vec![text!(".wav"), text!(".mp3"), text!(""), text!("\0")],
        }];
        let _dialog = build_dialog("Export\0Mix", "mix\0.mp3", "/nonexistent-dir-check", &filters, true, true);
    }
}

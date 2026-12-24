//! Native OS file dialogs on the desktop, run on [`BlockingPool`] so neither the winit event loop nor the engine's I/O
//! runner ever blocks while the person browses files.
//!
//! Uses `rfd::AsyncFileDialog` (pure-Rust `xdg-portal` on Linux with no GTK3 dependency, native `AppKit` main-queue
//! dispatch on macOS, native COM dialogs on Windows).

use aethereal_actor::ServiceFuture;
use aethereal_chassis_headless::{BlockingPool, Errand};
use aethereal_window::{FilePicked, FilePicker, FilePickerMode, FilePicking, PickFile};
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
        let reply = self.pool.ask(move || run_dialog(&req));
        ServiceFuture::pending(async move { reply.await.unwrap_or(FilePicked::Unavailable) })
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

fn run_dialog(request: &PickFile) -> FilePicked {
    if !has_display_session() {
        return FilePicked::Unavailable;
    }
    let mut dialog = rfd::AsyncFileDialog::new();
    let title = request.title.as_str().replace('\0', "");
    if !title.is_empty() {
        dialog = dialog.set_title(title);
    }
    let default_name = request.default_name.as_str().replace('\0', "");
    if !default_name.is_empty() && matches!(request.mode, FilePickerMode::SaveFile) {
        dialog = dialog.set_file_name(default_name);
    }
    let default_dir = request.default_directory.as_str().replace('\0', "");
    if !default_dir.is_empty() && Path::new(&default_dir).is_dir() {
        dialog = dialog.set_directory(default_dir);
    }
    if !matches!(request.mode, FilePickerMode::PickDirectory) {
        for filter in &request.filters {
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

    let chosen = pollster::block_on(async move {
        match request.mode {
            FilePickerMode::OpenFile => dialog.pick_file().await,
            FilePickerMode::SaveFile => dialog.save_file().await,
            FilePickerMode::PickDirectory => dialog.pick_folder().await,
        }
    });
    chosen.map_or(FilePicked::Cancelled, |handle| FilePicked::Chosen(handle.path().to_string_lossy().into_owned()))
}

//! Native OS file dialogs on the desktop, opened on a dedicated thread so neither the winit event loop nor the
//! engine's I/O runner ever blocks while the person browses files.
//!
//! Uses `rfd::AsyncFileDialog` (pure-Rust `xdg-portal` on Linux with no GTK3 dependency, native `AppKit` main-queue
//! dispatch on macOS, native COM dialogs on Windows) and mirrors [`crate::clipboard::SystemClipboard`]'s
//! `Shelf`/`Delivered` handoff.

use aethereal_window::{FilePicked, FilePicker, FilePickerMode, FilePicking, PickFile};
use core::future::Future;
use core::mem;
use core::pin::Pin;
use core::task::{Context, Poll, Waker};
#[cfg(target_os = "linux")]
use std::env;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};

/// The host's native file picker, served to desktop jobs via `Service<dyn FilePicker>`.
pub struct SystemFilePicker {
    /// Locked because `FilePicker` is `Send + Sync` and reached from runner threads outside any actor turn.
    asks: Mutex<Sender<Asked>>,
    thread: Running,
}

enum Running {
    Thread(JoinHandle<()>),
    Unmade,
}

struct Asked {
    request: PickFile,
    shelf: Shelf<FilePicked>,
}

/// Shared between the picker worker thread and the polling job future (different threads, outside actor turns).
type Shelf<T> = Arc<Mutex<Delivery<T>>>;

enum Delivery<T> {
    Asked,
    Polled(Waker),
    Done(T),
    Handed,
}

impl SystemFilePicker {
    /// Starts the desktop file-picker service thread.
    #[must_use]
    pub fn new() -> Self {
        let (asks, asked) = mpsc::channel();
        #[allow(clippy::disallowed_methods)] // The native host owns the real threads (ADR-0001).
        let spawned = thread::Builder::new().name(String::from("aethereal-file-picker")).spawn(move || serve(&asked));
        let thread = spawned.map_or(Running::Unmade, Running::Thread);
        Self { asks: Mutex::new(asks), thread }
    }
}

impl Default for SystemFilePicker {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for SystemFilePicker {
    fn drop(&mut self) {
        let (closed, _) = mpsc::channel();
        drop(mem::replace(self.asks.get_mut().unwrap_or_else(PoisonError::into_inner), closed));
        if let Running::Thread(thread) = mem::replace(&mut self.thread, Running::Unmade) {
            thread.join().ok();
        }
    }
}

impl FilePicker for SystemFilePicker {
    fn pick(&self, request: &PickFile) -> FilePicking<'_> {
        let held = Arc::new(Mutex::new(Delivery::Asked));
        let sent = match &self.thread {
            Running::Thread(_) => {
                let sender = self.asks.lock().unwrap_or_else(PoisonError::into_inner);
                sender.send(Asked { request: request.clone(), shelf: Arc::clone(&held) }).is_ok()
            }
            Running::Unmade => false,
        };
        if !sent {
            *held.lock().unwrap_or_else(PoisonError::into_inner) = Delivery::Done(FilePicked::Unavailable);
        }
        Box::pin(Delivered { shelf: held })
    }
}

fn serve(asked: &Receiver<Asked>) {
    for ask in asked {
        let outcome = run_dialog(&ask.request);
        deliver(&ask.shelf, outcome);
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

fn deliver<T>(shelf: &Shelf<T>, done: T) {
    let was = mem::replace(&mut *shelf.lock().unwrap_or_else(PoisonError::into_inner), Delivery::Done(done));
    if let Delivery::Polled(waker) = was {
        waker.wake();
    }
}

struct Delivered {
    shelf: Shelf<FilePicked>,
}

impl Future for Delivered {
    type Output = FilePicked;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<FilePicked> {
        let mut delivery = self.shelf.lock().unwrap_or_else(PoisonError::into_inner);
        match mem::replace(&mut *delivery, Delivery::Handed) {
            Delivery::Done(done) => Poll::Ready(done),
            Delivery::Asked | Delivery::Polled(_) => {
                *delivery = Delivery::Polled(context.waker().clone());
                Poll::Pending
            }
            Delivery::Handed => Poll::Ready(FilePicked::Unavailable),
        }
    }
}

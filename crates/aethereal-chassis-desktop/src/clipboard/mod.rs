//! The system clipboard on the desktop (ADR-0024: The clipboard): `arboard`, run on [`BlockingPool::with_state`] so
//! reads and writes never block the thread that polls a clipboard job and on X11 the clipboard handle lives for the
//! program's life, keeping text copied available to other programs.

use aethereal_actor::ServiceFuture;
use aethereal_chassis_headless::{BlockingPool, Deliver, Oneshot};
use aethereal_window::{Clipboard, ClipboardRead, ClipboardReading, ClipboardWriting, ClipboardWritten};
use arboard::Error;
use core::num::NonZeroUsize;

/// The system clipboard, served to the desktop's jobs. Dropping it stops its worker once queued work finishes.
pub struct SystemClipboard {
    pool: BlockingPool<Asked>,
}

/// One read or write asked of the clipboard worker, paired with its one-shot delivery.
enum Asked {
    Read(Deliver<ClipboardRead>),
    Write(String, Deliver<ClipboardWritten>),
}

impl SystemClipboard {
    /// The system clipboard, its dedicated worker started with one persistent `arboard::Clipboard` handle.
    #[must_use]
    pub fn new() -> Self {
        let pool = BlockingPool::with_state("aethereal-clipboard", NonZeroUsize::MIN, arboard::Clipboard::new, serve);
        Self { pool }
    }
}

impl Default for SystemClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Clipboard for SystemClipboard {
    fn read(&self) -> ClipboardReading<'_> {
        let (delivery, oneshot) = Oneshot::pair();
        self.pool.submit(Asked::Read(delivery));
        ServiceFuture::pending(async move { oneshot.await.unwrap_or(ClipboardRead::Unavailable) })
    }

    fn write(&self, text: String) -> ClipboardWriting<'_> {
        let (delivery, oneshot) = Oneshot::pair();
        self.pool.submit(Asked::Write(text, delivery));
        ServiceFuture::pending(async move { oneshot.await.unwrap_or(ClipboardWritten::Unavailable) })
    }
}

/// Runs one clipboard request against the worker's persistent `arboard::Clipboard` handle.
fn serve(opened: &mut Result<arboard::Clipboard, Error>, ask: Asked) {
    match (ask, opened) {
        (Asked::Read(delivery), Ok(clipboard)) => delivery.deliver(read(clipboard.get_text())),
        (Asked::Write(text, delivery), Ok(clipboard)) => delivery.deliver(written(&clipboard.set_text(text))),
        (Asked::Read(delivery), Err(_)) => delivery.deliver(ClipboardRead::Unavailable),
        (Asked::Write(_, delivery), Err(_)) => delivery.deliver(ClipboardWritten::Unavailable),
    }
}

/// What a read that came to `got` comes to.
fn read(got: Result<String, Error>) -> ClipboardRead {
    match got {
        Ok(text) => ClipboardRead::Text(text),
        Err(Error::ContentNotAvailable) => ClipboardRead::Empty,
        Err(Error::ClipboardNotSupported) => ClipboardRead::Unavailable,
        Err(_) => ClipboardRead::Refused,
    }
}

/// What a write that came to `set` comes to.
fn written(set: &Result<(), Error>) -> ClipboardWritten {
    match set {
        Ok(()) => ClipboardWritten::Written,
        Err(Error::ClipboardNotSupported) => ClipboardWritten::Unavailable,
        Err(_) => ClipboardWritten::Refused,
    }
}

//! Browser-only platform modules compiled on `wasm32`: DOM clipboard, clock, fetch files, WebGPU, event listeners,
//! wasm memory, and program bootstrap (ADR-0001).

mod clipboard;
mod clock;
mod files;
mod gpu;
mod listening;
mod memory;
mod program;

pub use crate::canvas::Density;
pub use crate::jobs::EventLoop;
pub use clock::Performance;
pub use files::{BrowserMount, BrowserMountConfig, FileUrls};
pub use listening::Listening;
pub use program::{Paging, RunningSettings, Started, Starting, WindowsSettings};
/// The futures crate an async `#[wasm_bindgen]` export names, for a page to point the macro at.
pub use wasm_bindgen_futures;

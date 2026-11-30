//! Files on a page: a root that saves a note into the origin private file system, reads it back, and fetches an
//! asset beside the page, printing each outcome over the canvas. `cargo xtask example files --serve` builds the page
//! and serves it.

#[cfg(target_arch = "wasm32")]
mod page;
#[cfg(target_arch = "wasm32")]
#[path = "../shared/said.rs"]
mod said;

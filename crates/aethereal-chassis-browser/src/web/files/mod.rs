//! The browser's files: the program's assets and guest modules fetched relative to the page, and its saves and its
//! cache in the origin private file system, served by one mount whose jobs wait on the page (ADR-0032, ADR-0039,
//! ADR-0054).

mod fetching;
mod jobs;
mod mount;

pub use fetching::Fetching;
pub use mount::{BrowserMount, BrowserMountConfig};

use aethereal_data::Plain;

/// Where the browser reads each namespace from: the file capability's section, `files` (ADR-0028, ADR-0032, ADR-0054).
/// Its saves and its cache are the origin's, so they have nothing to set (ADR-0039).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "aether.files.urls")]
#[settings]
pub struct FileUrls {
    /// The URL the program's assets are fetched beneath: relative to the page, or absolute.
    #[flag]
    pub assets: String,
    /// The URL the program's guest modules, and the manifest that lists them, are fetched beneath: relative to the
    /// page, or absolute.
    #[flag]
    pub code: String,
}

impl Default for FileUrls {
    fn default() -> Self {
        Self { assets: String::from("assets"), code: String::from("code") }
    }
}

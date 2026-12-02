//! Settings for [`Tickets`](super::Tickets): where visual tickets and their annotated PNGs are persisted on disk.

use aethereal_data::Plain;

/// Default maximum size of a single ticket's PNG screenshot: 16 MiB.
pub const DEFAULT_MOST_IMAGE_BYTES: u64 = 16 << 20;

/// Configuration for the hub's persistent visual tickets store (`[tickets]` section).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.tickets_settings")]
#[settings]
pub struct TicketsSettings {
    /// Directory storing `index.json` and `<id>.png` files (relative to working directory unless absolute).
    pub dir: String,
    /// Maximum byte size accepted for a single ticket's PNG screenshot.
    pub most_image_bytes: u64,
}

impl Default for TicketsSettings {
    fn default() -> Self {
        Self { dir: String::from("tickets"), most_image_bytes: DEFAULT_MOST_IMAGE_BYTES }
    }
}

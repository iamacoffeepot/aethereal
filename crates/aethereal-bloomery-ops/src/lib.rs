//! Direct Bloomery operational root actors ([`StudioDaemons`] and [`Storage`]) and their `no_std` mail vocabulary.
//!
//! - Without the default `host` feature, this crate builds `#![no_std]` over `alloc`, exposing the live daemon and
//!   storage snapshot/command types plus guest-addressable actor markers (`run(with = "host")`) so WASM UI guests such
//!   as `Desk` address `path::<StudioDaemons>(())` and `path::<Storage>(())` directly without `StageBus` proxies or
//!   host/substrate dependencies (ADR-0006, ADR-0059).
//! - With `host` (default), it runs [`StudioDaemons`] (subscribing to `Daemons` strictly on demand while at least one
//!   UI subscriber is attached) and [`Storage`] (running on-demand off-thread folder scans and `Journal::ReadStats`
//!   reads with zero `Journal::Listen` or idle polling).

#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(
    not(feature = "host"),
    allow(
        dead_code,
        rustdoc::broken_intra_doc_links,
        rustdoc::private_intra_doc_links,
        reason = "host-only handlers live behind `host`; default build checks dead code and docs"
    )
)]

extern crate alloc;
#[cfg(any(feature = "host", test))]
extern crate std;

pub mod daemons;
pub mod storage;

pub use daemons::{
    DaemonAction, DaemonControlPhase, DaemonNotice, DaemonRecord, DaemonsAvailability, DaemonsControlBinding,
    DaemonsProjection, DaemonsSnapshot, ListSyncNeeded, StudioDaemons, StudioDaemonsConfig, SubscribeStudioDaemons,
    UnsubscribeStudioDaemons, format_restart_refused, format_start_refused, format_stop_refused,
};
pub use storage::{
    BlobCategory, BlobCategoryStat, JournalStorageStats, RefreshStorage, ScanStorageLocations, Storage, StorageConfig,
    StorageLocationKind, StorageLocationStat, StorageLocationStatus, StorageLocationsScanned, StorageSnapshot,
    SubscribeStorage, UnsubscribeStorage, classify_blob_category, summarize_blob_categories,
};
#[cfg(feature = "host")]
pub use storage::{StorageScanner, StorageScannerConfig, StorageSettings, build_storage_snapshot, scan_locations};

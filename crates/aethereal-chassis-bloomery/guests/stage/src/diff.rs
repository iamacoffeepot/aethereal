//! On-demand full single-file patch diff protocol shared between `Desk`, [`crate::StageBus`], and host `QueueBridge`.
//!
//! Keeps [`crate::StageHubSnapshot`] lean by omitting oversized file hunks from `QueuedPatch.diff_lines`, while letting
//! `Desk`'s Review surface ask `StageBus` -> `QueueBridge` to compute the full unified diff of one file directly from
//! `Journal` trees and blobs off `wasm32` and return it as a zero-copy [`Utf8`] blob.

use aethereal_actor::Utf8;
use aethereal_data::{Bound, Plain, Str};

/// Read-only request from `Desk` to [`crate::StageBus`] (forwarded to host `QueueBridge`) to load the full unified
/// diff for one file path inside a queued patch.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.load_patch_file_diff")]
pub struct LoadPatchFileDiff {
    pub patch_id: u64,
    pub path: Str,
}

/// On-demand full single-file diff reply returned to `Desk` from [`crate::StageBus`].
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.stage.patch_file_diff_loaded")]
pub enum PatchFileDiffLoaded {
    /// Full unified diff hunks (`@@ -old,n +new,m @@` + `+`/`-`/` ` lines) plus exact line totals.
    Loaded { patch_id: u64, path: Str, added_lines: u32, removed_lines: u32, patch: Utf8 },
    /// File is binary, non-UTF-8, a non-file entry, or exceeds the single-file text diff byte ceiling.
    BinaryOrOversized { patch_id: u64, path: Str, reason: Str },
    /// File has no textual changes between the patch base and target trees.
    Unchanged { patch_id: u64, path: Str },
    /// Patch or source artifacts could not be read (for example, patch closed or no queue bridge attached).
    Unavailable { patch_id: u64, path: Str, reason: Str },
}

/// Reply sent from host `QueueBridge` back to [`crate::StageBus`] to answer a held [`LoadPatchFileDiff`] request.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.stage.patch_file_diff_result")]
pub struct StagePatchFileDiffResult {
    pub request_id: u64,
    pub result: PatchFileDiffLoaded,
}

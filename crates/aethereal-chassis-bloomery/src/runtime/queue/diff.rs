//! Host-side on-demand single-file unified diff loader for [`QueueBridge`].
//!
//! Resolves one requested file path against a queued patch's `base_tree` (`engine/main` at enqueue time) and committed
//! `tree` directly through `Journal::ReadArtifact`, computing unbounded UTF-8 unified hunks natively off `wasm32`
//! (bounded safely against binary, non-UTF-8, non-file, or `> 512 KiB` blobs) and handing the result back to
//! `StageBus` as a zero-copy [`aethereal_actor::Utf8`] blob.

use super::{ArtifactContext, QueueBridge};
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ReadArtifact, Ref};
use aethereal_bloomery_stage::{PatchFileDiffLoaded, StageBus, StagePatchFileDiffResult};
use aethereal_bloomery_tree::programs::unified_diff;
use aethereal_bloomery_tree::{Commit, LinkTarget, Node, Tree, TreePath};
use aethereal_data::{Budget, Str, from_bytes, text};
use core::str;
use std::collections::BTreeMap;

/// Maximum single-file blob size in bytes examined as UTF-8 text for on-demand Review diffs (512 KiB).
pub const MAX_SINGLE_FILE_DIFF_BYTES: usize = 512 * 1024;

/// Maximum serialized `Tree` decode budget when walking a single path's directory chain.
const TREE_DECODE_BUDGET_BYTES: usize = 2 << 20;

/// Maximum serialized `Blob` decode budget (covers `MAX_SINGLE_FILE_DIFF_BYTES` plus framing overhead).
const BLOB_DECODE_BUDGET_BYTES: usize = 2 << 20;

/// Serialized payload ceiling above which a `Blob` is guaranteed to exceed `MAX_SINGLE_FILE_DIFF_BYTES`.
const OVERSIZED_RAW_PAYLOAD_BYTES: usize = MAX_SINGLE_FILE_DIFF_BYTES + 1024;

/// Standard unified diff context lines surrounding each changed hunk.
const DIFF_CONTEXT_LINES: u32 = 3;

/// Per-side asynchronous resolution state for one file path (`base` or `target` tree).
#[derive(Debug)]
enum SideState {
    Absent,
    ReadingBaseCommit,
    Walking { depth: usize },
    FoundBlob(Ref<Blob>),
    FetchingBlob,
    BlobLoaded(Blob),
    NonFile(Str),
    ReadError(Str),
}

impl SideState {
    const fn is_walking(&self) -> bool {
        matches!(self, Self::ReadingBaseCommit | Self::Walking { .. })
    }

    const fn is_fetching(&self) -> bool {
        matches!(self, Self::FetchingBlob)
    }
}

/// Active on-demand single-file diff load tracked in [`QueueBridge`].
#[derive(Debug)]
pub struct PendingFileDiffLoad {
    patch_id: u64,
    path: Str,
    segments: Vec<Str>,
    base: SideState,
    target: SideState,
}

/// Ephemeral host-side registry of in-flight on-demand file diff loads on [`QueueBridge`].
#[derive(Debug, Default)]
pub struct FileDiffLoader {
    pending: BTreeMap<u64, PendingFileDiffLoad>,
}

impl FileDiffLoader {
    /// Returns the number of currently in-flight on-demand file diff loads.
    #[cfg(test)]
    #[must_use]
    pub fn in_flight_count(&self) -> usize {
        self.pending.len()
    }
}

/// Starts loading the full single-file unified diff for `(patch_id, file_path)` and replies to [`StageBus`].
pub fn start_load_patch_file_diff(
    bridge: &mut QueueBridge,
    request_id: u64,
    patch_id: u64,
    file_path: Str,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(record) = bridge.patches.iter().find(|entry| entry.patch.id == patch_id) else {
        return send_result(
            request_id,
            PatchFileDiffLoaded::Unavailable {
                patch_id,
                path: file_path,
                reason: Str::from_static("Patch is no longer queued"),
            },
            turn,
        );
    };

    let normalized = file_path.as_str().trim().trim_start_matches('/');
    let Ok(parsed_path) = TreePath::parse(normalized) else {
        return send_result(
            request_id,
            PatchFileDiffLoaded::Unavailable {
                patch_id,
                path: file_path,
                reason: Str::from_static("Invalid file path in diff header"),
            },
            turn,
        );
    };
    let segments: Vec<Str> = parsed_path.segments().map(Str::copy_str).collect();
    if segments.is_empty() {
        return send_result(
            request_id,
            PatchFileDiffLoaded::Unavailable {
                patch_id,
                path: file_path,
                reason: Str::from_static("Empty file path in diff header"),
            },
            turn,
        );
    }

    let base_tree = record.base_tree;
    let base_commit = record.base_commit;
    let target_tree = record.tree;
    if base_tree == Some(target_tree) {
        return send_result(request_id, PatchFileDiffLoaded::Unchanged { patch_id, path: file_path }, turn);
    }

    let base = match (base_tree, base_commit) {
        (Some(tree), _) => {
            turn.to(path::<Journal>(())).ask(
                &ReadArtifact { digest: tree.digest() },
                &ArtifactContext::PatchDiffTree { request_id, is_target: false },
            )?;
            SideState::Walking { depth: 0 }
        }
        (None, Some(commit_ref)) => {
            turn.to(path::<Journal>(())).ask(
                &ReadArtifact { digest: commit_ref.digest() },
                &ArtifactContext::PatchDiffBaseCommit { request_id },
            )?;
            SideState::ReadingBaseCommit
        }
        (None, None) => SideState::Absent,
    };

    turn.to(path::<Journal>(())).ask(
        &ReadArtifact { digest: target_tree.digest() },
        &ArtifactContext::PatchDiffTree { request_id, is_target: true },
    )?;

    bridge.file_diffs.pending.insert(
        request_id,
        PendingFileDiffLoad { patch_id, path: file_path, segments, base, target: SideState::Walking { depth: 0 } },
    );
    Ok(())
}

/// Handles a `Journal::ReadArtifact` answer for the fallback base `Commit` when `BranchView` was unavailable.
pub fn on_base_commit_read(
    bridge: &mut QueueBridge,
    answered: Answered<ArtifactRead>,
    request_id: u64,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(mut load) = bridge.file_diffs.pending.remove(&request_id) else {
        return Ok(());
    };
    if !matches!(load.base, SideState::ReadingBaseCommit) {
        bridge.file_diffs.pending.insert(request_id, load);
        return Ok(());
    }
    load.base = match answered {
        Answered::Yes(ArtifactRead::Found { payload, .. }) => {
            let bytes = turn.read(&payload);
            match from_bytes::<Commit>(bytes, &mut Budget::new(TREE_DECODE_BUDGET_BYTES)) {
                Ok(commit) => {
                    turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: commit.tree.digest() },
                        &ArtifactContext::PatchDiffTree { request_id, is_target: false },
                    )?;
                    SideState::Walking { depth: 0 }
                }
                Err(_) => SideState::ReadError(Str::from_static("Could not decode base commit from journal")),
            }
        }
        Answered::Yes(ArtifactRead::Missing) => SideState::Absent,
        Answered::Yes(ArtifactRead::Corrupt | ArtifactRead::Failed) | Answered::No(_) => {
            SideState::ReadError(Str::from_static("Journal could not read base commit"))
        }
    };
    advance_load(bridge, request_id, load, turn)
}

/// Handles a `Journal::ReadArtifact` answer for a directory `Tree` step of an on-demand file diff load.
pub fn on_tree_read(
    bridge: &mut QueueBridge,
    answered: Answered<ArtifactRead>,
    request_id: u64,
    is_target: bool,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(mut load) = bridge.file_diffs.pending.remove(&request_id) else {
        return Ok(());
    };

    let side = if is_target {
        &mut load.target
    } else {
        &mut load.base
    };
    let SideState::Walking { depth } = *side else {
        bridge.file_diffs.pending.insert(request_id, load);
        return Ok(());
    };

    let next_state = match answered {
        Answered::Yes(ArtifactRead::Found { payload, .. }) => {
            let bytes = turn.read(&payload);
            match from_bytes::<Tree>(bytes, &mut Budget::new(TREE_DECODE_BUDGET_BYTES)) {
                Ok(dir) => step_directory(&dir, &load.segments, depth, request_id, is_target, turn)?,
                Err(_) => SideState::ReadError(Str::from_static("Could not decode workspace directory from journal")),
            }
        }
        Answered::Yes(ArtifactRead::Missing) => {
            SideState::ReadError(Str::from_static("Workspace directory missing from journal"))
        }
        Answered::Yes(ArtifactRead::Corrupt | ArtifactRead::Failed) | Answered::No(_) => {
            SideState::ReadError(Str::from_static("Journal could not read workspace directory"))
        }
    };

    if is_target {
        load.target = next_state;
    } else {
        load.base = next_state;
    }

    advance_load(bridge, request_id, load, turn)
}

/// Handles a `Journal::ReadArtifact` answer for a leaf file `Blob` of an on-demand file diff load.
pub fn on_blob_read(
    bridge: &mut QueueBridge,
    answered: Answered<ArtifactRead>,
    request_id: u64,
    is_target: bool,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let Some(mut load) = bridge.file_diffs.pending.remove(&request_id) else {
        return Ok(());
    };

    let next_state = match answered {
        Answered::Yes(ArtifactRead::Found { payload, .. }) => {
            let bytes = turn.read(&payload);
            if bytes.len() > OVERSIZED_RAW_PAYLOAD_BYTES {
                SideState::NonFile(text!("File exceeds {} KiB inline diff limit", MAX_SINGLE_FILE_DIFF_BYTES / 1024))
            } else {
                from_bytes::<Blob>(bytes, &mut Budget::new(BLOB_DECODE_BUDGET_BYTES)).map_or_else(
                    |_| SideState::ReadError(Str::from_static("Could not decode file blob from journal")),
                    SideState::BlobLoaded,
                )
            }
        }
        Answered::Yes(ArtifactRead::Missing) => {
            SideState::ReadError(Str::from_static("File contents missing from journal"))
        }
        Answered::Yes(ArtifactRead::Corrupt | ArtifactRead::Failed) | Answered::No(_) => {
            SideState::ReadError(Str::from_static("Journal could not read file blob"))
        }
    };

    if is_target {
        load.target = next_state;
    } else {
        load.base = next_state;
    }

    advance_load(bridge, request_id, load, turn)
}

fn step_directory(
    dir: &Tree,
    segments: &[Str],
    depth: usize,
    request_id: u64,
    is_target: bool,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<SideState, Fault> {
    let Some(segment) = segments.get(depth) else {
        return Ok(SideState::Absent);
    };
    let Some(node) = dir.get(segment.as_str()) else {
        return Ok(SideState::Absent);
    };
    let is_leaf = depth + 1 == segments.len();
    if !is_leaf {
        let next_tree = match node {
            Node::Directory(sub) => Some(*sub),
            Node::Link(link) => match link.target {
                LinkTarget::Tree(sub) => Some(sub),
                LinkTarget::Blob(_) => None,
            },
            Node::File(_) | Node::Executable(_) | Node::Symlink(_) => None,
        };
        let Some(sub) = next_tree else {
            return Ok(SideState::Absent);
        };
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: sub.digest() }, &ArtifactContext::PatchDiffTree { request_id, is_target })?;
        return Ok(SideState::Walking { depth: depth + 1 });
    }

    match node {
        Node::File(blob) | Node::Executable(blob) => Ok(SideState::FoundBlob(*blob)),
        Node::Link(link) => match link.target {
            LinkTarget::Blob(blob) => Ok(SideState::FoundBlob(blob)),
            LinkTarget::Tree(_) => Ok(SideState::NonFile(Str::from_static("Path is a linked directory"))),
        },
        Node::Directory(_) => Ok(SideState::NonFile(Str::from_static("Path is a directory"))),
        Node::Symlink(target) => Ok(SideState::NonFile(text!("Symbolic link -> {target}"))),
    }
}

fn advance_load(
    bridge: &mut QueueBridge,
    request_id: u64,
    mut load: PendingFileDiffLoad,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    if load.base.is_walking() || load.target.is_walking() {
        bridge.file_diffs.pending.insert(request_id, load);
        return Ok(());
    }

    if let Some(early) = short_circuit_result(&load) {
        return send_result(request_id, early, turn);
    }

    if let SideState::FoundBlob(old_ref) = load.base {
        turn.to(path::<Journal>(())).ask(
            &ReadArtifact { digest: old_ref.digest() },
            &ArtifactContext::PatchDiffBlob { request_id, is_target: false },
        )?;
        load.base = SideState::FetchingBlob;
    }
    if let SideState::FoundBlob(new_ref) = load.target {
        turn.to(path::<Journal>(())).ask(
            &ReadArtifact { digest: new_ref.digest() },
            &ArtifactContext::PatchDiffBlob { request_id, is_target: true },
        )?;
        load.target = SideState::FetchingBlob;
    }
    if load.base.is_fetching() || load.target.is_fetching() {
        bridge.file_diffs.pending.insert(request_id, load);
        return Ok(());
    }

    finish_loaded_diff(request_id, load, turn)
}

fn short_circuit_result(load: &PendingFileDiffLoad) -> Option<PatchFileDiffLoaded> {
    for side in [&load.base, &load.target] {
        match side {
            SideState::ReadError(reason) => {
                return Some(PatchFileDiffLoaded::Unavailable {
                    patch_id: load.patch_id,
                    path: load.path.clone(),
                    reason: reason.clone(),
                });
            }
            SideState::NonFile(reason) => {
                return Some(PatchFileDiffLoaded::BinaryOrOversized {
                    patch_id: load.patch_id,
                    path: load.path.clone(),
                    reason: reason.clone(),
                });
            }
            _ => {}
        }
    }

    match (&load.base, &load.target) {
        (SideState::Absent, SideState::Absent) => {
            Some(PatchFileDiffLoaded::Unchanged { patch_id: load.patch_id, path: load.path.clone() })
        }
        (SideState::FoundBlob(old_ref), SideState::FoundBlob(new_ref)) if old_ref == new_ref => {
            Some(PatchFileDiffLoaded::Unchanged { patch_id: load.patch_id, path: load.path.clone() })
        }
        _ => None,
    }
}

fn finish_loaded_diff(
    request_id: u64,
    load: PendingFileDiffLoad,
    turn: &mut Turn<'_, QueueBridge>,
) -> Result<(), Fault> {
    let old_text = match decode_side_text(&load.base) {
        Ok(text) => text,
        Err(reason) => {
            return send_result(
                request_id,
                PatchFileDiffLoaded::BinaryOrOversized { patch_id: load.patch_id, path: load.path, reason },
                turn,
            );
        }
    };
    let new_text = match decode_side_text(&load.target) {
        Ok(text) => text,
        Err(reason) => {
            return send_result(
                request_id,
                PatchFileDiffLoaded::BinaryOrOversized { patch_id: load.patch_id, path: load.path, reason },
                turn,
            );
        }
    };

    let diffed = unified_diff(old_text, new_text, DIFF_CONTEXT_LINES);
    if diffed.patch.is_empty() && diffed.added_lines == 0 && diffed.removed_lines == 0 {
        return send_result(
            request_id,
            PatchFileDiffLoaded::Unchanged { patch_id: load.patch_id, path: load.path },
            turn,
        );
    }

    let Ok(patch) = turn.put_utf8_owned(diffed.patch) else {
        return send_result(
            request_id,
            PatchFileDiffLoaded::Unavailable {
                patch_id: load.patch_id,
                path: load.path,
                reason: Str::from_static("Diff output exceeded actor blob transfer budget"),
            },
            turn,
        );
    };

    send_result(
        request_id,
        PatchFileDiffLoaded::Loaded {
            patch_id: load.patch_id,
            path: load.path,
            added_lines: diffed.added_lines,
            removed_lines: diffed.removed_lines,
            patch,
        },
        turn,
    )
}

fn decode_side_text(side: &SideState) -> Result<&str, Str> {
    match side {
        SideState::Absent => Ok(""),
        SideState::BlobLoaded(blob) => {
            if blob.0.len() > MAX_SINGLE_FILE_DIFF_BYTES {
                return Err(text!(
                    "File exceeds {} KiB inline diff limit ({} bytes)",
                    MAX_SINGLE_FILE_DIFF_BYTES / 1024,
                    blob.0.len()
                ));
            }
            if blob.0.contains(&0) {
                return Err(Str::from_static("Binary file — inline text diff unavailable"));
            }
            str::from_utf8(&blob.0).map_err(|_| Str::from_static("Non-UTF-8 file — inline text diff unavailable"))
        }
        SideState::NonFile(reason) => Err(reason.clone()),
        SideState::ReadingBaseCommit
        | SideState::Walking { .. }
        | SideState::FoundBlob(_)
        | SideState::FetchingBlob
        | SideState::ReadError(_) => Err(Str::from_static("File diff state incomplete")),
    }
}

fn send_result(request_id: u64, result: PatchFileDiffLoaded, turn: &mut Turn<'_, QueueBridge>) -> Result<(), Fault> {
    turn.to(path::<StageBus>(())).send(&StagePatchFileDiffResult { request_id, result })?;
    Ok(())
}

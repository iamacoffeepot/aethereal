//! Direct on-demand single-file unified diff loader on [`ReviewQueue`]: queries `ReviewView::Patch(id)`, walks
//! `Journal` trees and blobs off `wasm32`, and answers callers' held `LoadPatchFileDiff` requests directly.

use super::{ArtifactContext, ReviewQueue, ViewCheck, ask_view, decode_view_answer};
use crate::{LoadPatchFileDiff, PatchFileDiffLoaded};
use aethereal_actor::{Answered, Fault, Held, Reply, Turn, path};
use aethereal_bloomery_journal::{Blob, Journal, ReadArtifact, Ref};
use aethereal_bloomery_reactor::ViewQueried;
use aethereal_bloomery_tree::programs::unified_diff;
use aethereal_bloomery_tree::{Commit, LinkTarget, Name, Node, Tree};
use aethereal_bloomery_views::{ReviewAnswer, ReviewPatchLookup, ReviewQuery, ReviewView};
use aethereal_data::{Str, text};
use std::collections::BTreeMap;

/// Maximum UTF-8 file size diffed inline on demand (512 KiB).
const MAX_SINGLE_FILE_DIFF_BYTES: usize = 512 * 1024;

/// Context lines surrounding each unified diff hunk.
const DIFF_CONTEXT_LINES: u32 = 3;

/// Queued `LoadPatchFileDiff` request waiting for `Lane` to drain before reading `ReviewView::Patch(id)`.
pub struct PendingDiffRequest {
    pub request_id: u64,
    pub patch_id: u64,
    pub path: Str,
    pub held: Held<PatchFileDiffLoaded>,
}

/// Resolution state for one side (base or target) of a pending single-file diff load.
#[derive(Debug)]
enum SideState {
    Absent,
    ReadingBaseCommit,
    Walking { remaining: Vec<Name> },
    FoundBlob(Ref<Blob>),
    FetchingBlob,
    BlobLoaded(Blob),
    NonFile(Str),
    ReadError(Str),
}

impl SideState {
    const fn is_fetching(&self) -> bool {
        matches!(self, Self::ReadingBaseCommit | Self::Walking { .. } | Self::FetchingBlob)
    }
}

/// Active on-demand single-file diff load walking `Journal` artifacts for one held request.
struct ActiveFileDiffLoad {
    patch_id: u64,
    path: Str,
    held: Held<PatchFileDiffLoaded>,
    base: SideState,
    target: SideState,
}

/// Ephemeral host-side registry of in-flight on-demand file diff loads on [`ReviewQueue`].
#[derive(Default)]
pub struct FileDiffLoader {
    next_id: u64,
    awaiting_view: BTreeMap<u64, PendingDiffRequest>,
    active: BTreeMap<u64, ActiveFileDiffLoad>,
}

pub fn handle_request(
    queue: &mut ReviewQueue,
    request: LoadPatchFileDiff,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<Reply<PatchFileDiffLoaded>, Fault> {
    let request_id = queue.host.file_diffs.next_id.max(1);
    queue.host.file_diffs.next_id = request_id.saturating_add(1);
    let (held, later) = turn.hold();
    let pending = PendingDiffRequest { request_id, patch_id: request.patch_id, path: request.path, held };
    if queue.host.lane.is_idle() {
        start_view_lookup(queue, pending, turn)?;
    } else {
        queue.host.pending_diff_requests.push_back(pending);
    }
    Ok(Reply::Later(later))
}

pub fn pump_pending_diffs(queue: &mut ReviewQueue, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    if !queue.host.lane.is_idle() {
        return Ok(());
    }
    while let Some(pending) = queue.host.pending_diff_requests.pop_front() {
        start_view_lookup(queue, pending, turn)?;
    }
    Ok(())
}

fn start_view_lookup(
    queue: &mut ReviewQueue,
    pending: PendingDiffRequest,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let request_id = pending.request_id;
    let patch_id = pending.patch_id;
    if !ask_view::<ReviewView>(&ReviewQuery::Patch(patch_id), &ViewCheck::FileDiffPatch { request_id }, turn)? {
        turn.answer(
            pending.held,
            &PatchFileDiffLoaded::Unavailable {
                patch_id,
                path: pending.path,
                reason: Str::from_static("Engine had no room to query ReviewView"),
            },
        )?;
        return Ok(());
    }
    queue.host.file_diffs.awaiting_view.insert(request_id, pending);
    Ok(())
}

pub fn on_patch_read(
    queue: &mut ReviewQueue,
    request_id: u64,
    answered: Answered<ViewQueried>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let Some(pending) = queue.host.file_diffs.awaiting_view.remove(&request_id) else {
        return Ok(());
    };
    let detail = match decode_view_answer::<ReviewView>(turn, answered) {
        Ok(ReviewAnswer::Patch(ReviewPatchLookup::Found(detail))) => detail,
        Ok(ReviewAnswer::Patch(ReviewPatchLookup::Missing)) => {
            turn.answer(
                pending.held,
                &PatchFileDiffLoaded::Unavailable {
                    patch_id: pending.patch_id,
                    path: pending.path,
                    reason: Str::from_static("Patch is no longer in the review queue"),
                },
            )?;
            return Ok(());
        }
        Err(why) => {
            turn.answer(
                pending.held,
                &PatchFileDiffLoaded::Unavailable { patch_id: pending.patch_id, path: pending.path, reason: why },
            )?;
            return Ok(());
        }
        Ok(_) => {
            turn.answer(
                pending.held,
                &PatchFileDiffLoaded::Unavailable {
                    patch_id: pending.patch_id,
                    path: pending.path,
                    reason: Str::from_static("Unexpected ReviewView answer"),
                },
            )?;
            return Ok(());
        }
    };

    let Some(segments) = parse_tree_segments(pending.path.as_str()) else {
        turn.answer(
            pending.held,
            &PatchFileDiffLoaded::Unavailable {
                patch_id: pending.patch_id,
                path: pending.path,
                reason: Str::from_static("Invalid repository file path"),
            },
        )?;
        return Ok(());
    };

    let target_tree = detail.tree;
    let base_tree = detail.base_tree.tree();
    let base_commit = detail.base_commit.commit().or_else(|| queue.host.main_commit.commit());

    let base_state = if let Some(tree) = base_tree {
        turn.to(path::<Journal>(())).ask(
            &ReadArtifact { digest: tree.digest() },
            &ArtifactContext::Tree { request_id, is_target: false, tree },
        )?;
        SideState::Walking { remaining: segments.clone() }
    } else if let Some(commit) = base_commit {
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: commit.digest() }, &ArtifactContext::BaseCommit { request_id, commit })?;
        SideState::ReadingBaseCommit
    } else {
        SideState::Absent
    };

    turn.to(path::<Journal>(())).ask(
        &ReadArtifact { digest: target_tree.digest() },
        &ArtifactContext::Tree { request_id, is_target: true, tree: target_tree },
    )?;

    queue.host.file_diffs.active.insert(
        request_id,
        ActiveFileDiffLoad {
            patch_id: pending.patch_id,
            path: pending.path,
            held: pending.held,
            base: base_state,
            target: SideState::Walking { remaining: segments },
        },
    );
    Ok(())
}

pub fn on_base_commit_read(
    queue: &mut ReviewQueue,
    commit: Result<Commit, Str>,
    request_id: u64,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let Some(mut load) = queue.host.file_diffs.active.remove(&request_id) else {
        return Ok(());
    };
    match commit {
        Ok(commit) => {
            if let Some(segments) = parse_tree_segments(load.path.as_str()) {
                turn.to(path::<Journal>(())).ask(
                    &ReadArtifact { digest: commit.tree.digest() },
                    &ArtifactContext::Tree { request_id, is_target: false, tree: commit.tree },
                )?;
                load.base = SideState::Walking { remaining: segments };
            } else {
                load.base = SideState::ReadError(Str::from_static("Invalid repository file path"));
            }
        }
        Err(why) => {
            load.base = SideState::ReadError(why);
        }
    }
    advance_or_finish(queue, request_id, load, turn)
}

pub fn on_tree_read(
    queue: &mut ReviewQueue,
    tree: Result<Tree, Str>,
    request_id: u64,
    is_target: bool,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let Some(mut load) = queue.host.file_diffs.active.remove(&request_id) else {
        return Ok(());
    };
    let side = if is_target {
        &mut load.target
    } else {
        &mut load.base
    };

    match tree {
        Ok(tree) => {
            if let SideState::Walking { mut remaining } = std::mem::replace(side, SideState::Absent) {
                if remaining.is_empty() {
                    *side = SideState::NonFile(Str::from_static("Path points to a directory, not a file"));
                } else {
                    let head = remaining.remove(0);
                    match tree.entries.get(&head) {
                        None => *side = SideState::Absent,
                        Some(Node::File(blob_ref) | Node::Executable(blob_ref)) => {
                            if remaining.is_empty() {
                                *side = SideState::FoundBlob(*blob_ref);
                            } else {
                                *side = SideState::Absent;
                            }
                        }
                        Some(Node::Directory(sub_tree)) => {
                            if remaining.is_empty() {
                                *side = SideState::NonFile(Str::from_static("Path is a directory"));
                            } else {
                                turn.to(path::<Journal>(())).ask(
                                    &ReadArtifact { digest: sub_tree.digest() },
                                    &ArtifactContext::Tree { request_id, is_target, tree: *sub_tree },
                                )?;
                                *side = SideState::Walking { remaining };
                            }
                        }
                        Some(Node::Symlink(target)) => {
                            *side = SideState::NonFile(text!("Symbolic link -> {target}"));
                        }
                        Some(Node::Link(link)) => match link.target {
                            LinkTarget::Tree(sub_tree) => {
                                if remaining.is_empty() {
                                    *side = SideState::NonFile(Str::from_static("Path is a linked directory"));
                                } else {
                                    turn.to(path::<Journal>(())).ask(
                                        &ReadArtifact { digest: sub_tree.digest() },
                                        &ArtifactContext::Tree { request_id, is_target, tree: sub_tree },
                                    )?;
                                    *side = SideState::Walking { remaining };
                                }
                            }
                            LinkTarget::Blob(blob_ref) => {
                                if remaining.is_empty() {
                                    *side = SideState::FoundBlob(blob_ref);
                                } else {
                                    *side = SideState::Absent;
                                }
                            }
                        },
                    }
                }
            }
        }
        Err(why) => {
            *side = SideState::ReadError(why);
        }
    }

    advance_or_finish(queue, request_id, load, turn)
}

pub fn on_blob_read(
    queue: &mut ReviewQueue,
    blob: Result<Blob, Str>,
    request_id: u64,
    is_target: bool,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let Some(mut load) = queue.host.file_diffs.active.remove(&request_id) else {
        return Ok(());
    };
    let side = if is_target {
        &mut load.target
    } else {
        &mut load.base
    };
    match blob {
        Ok(blob) => *side = SideState::BlobLoaded(blob),
        Err(why) => *side = SideState::ReadError(why),
    }
    advance_or_finish(queue, request_id, load, turn)
}

fn parse_tree_segments(raw_path: &str) -> Option<Vec<Name>> {
    let trimmed = raw_path.trim().trim_start_matches("./");
    if trimmed.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for segment in trimmed.split('/') {
        if segment.is_empty() {
            continue;
        }
        out.push(Name::parse(segment).ok()?);
    }
    (!out.is_empty()).then_some(out)
}

fn advance_or_finish(
    queue: &mut ReviewQueue,
    request_id: u64,
    mut load: ActiveFileDiffLoad,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    if load.base.is_fetching() || load.target.is_fetching() {
        queue.host.file_diffs.active.insert(request_id, load);
        return Ok(());
    }

    if let Some(early) = short_circuit_result(&load) {
        turn.answer(load.held, &early)?;
        return Ok(());
    }

    if let SideState::FoundBlob(old_ref) = load.base {
        turn.to(path::<Journal>(())).ask(
            &ReadArtifact { digest: old_ref.digest() },
            &ArtifactContext::Blob { request_id, is_target: false, blob: old_ref },
        )?;
        load.base = SideState::FetchingBlob;
    }
    if let SideState::FoundBlob(new_ref) = load.target {
        turn.to(path::<Journal>(())).ask(
            &ReadArtifact { digest: new_ref.digest() },
            &ArtifactContext::Blob { request_id, is_target: true, blob: new_ref },
        )?;
        load.target = SideState::FetchingBlob;
    }
    if load.base.is_fetching() || load.target.is_fetching() {
        queue.host.file_diffs.active.insert(request_id, load);
        return Ok(());
    }

    finish_loaded_diff(load, turn)
}

fn short_circuit_result(load: &ActiveFileDiffLoad) -> Option<PatchFileDiffLoaded> {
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

fn finish_loaded_diff(load: ActiveFileDiffLoad, turn: &mut Turn<'_, ReviewQueue>) -> Result<(), Fault> {
    let old_text = match decode_side_text(&load.base) {
        Ok(text) => text,
        Err(reason) => {
            turn.answer(
                load.held,
                &PatchFileDiffLoaded::BinaryOrOversized { patch_id: load.patch_id, path: load.path, reason },
            )?;
            return Ok(());
        }
    };
    let new_text = match decode_side_text(&load.target) {
        Ok(text) => text,
        Err(reason) => {
            turn.answer(
                load.held,
                &PatchFileDiffLoaded::BinaryOrOversized { patch_id: load.patch_id, path: load.path, reason },
            )?;
            return Ok(());
        }
    };

    let diffed = unified_diff(old_text, new_text, DIFF_CONTEXT_LINES);
    if diffed.patch.is_empty() && diffed.added_lines == 0 && diffed.removed_lines == 0 {
        turn.answer(load.held, &PatchFileDiffLoaded::Unchanged { patch_id: load.patch_id, path: load.path })?;
        return Ok(());
    }

    let Ok(patch) = turn.put_utf8_owned(diffed.patch) else {
        turn.answer(
            load.held,
            &PatchFileDiffLoaded::Unavailable {
                patch_id: load.patch_id,
                path: load.path,
                reason: Str::from_static("Diff output exceeded actor blob transfer budget"),
            },
        )?;
        return Ok(());
    };

    turn.answer(
        load.held,
        &PatchFileDiffLoaded::Loaded {
            patch_id: load.patch_id,
            path: load.path,
            added_lines: diffed.added_lines,
            removed_lines: diffed.removed_lines,
            patch,
        },
    )?;
    Ok(())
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

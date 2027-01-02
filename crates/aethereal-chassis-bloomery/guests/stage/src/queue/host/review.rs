//! `attach_review_card` engine tool handler on [`ReviewQueue`]: stages PNG/JPEG/audio blobs into `Journal`,
//! resolves optional `branch`/`commit` from `ReviewView::Patch(patch_id)`, and appends [`DomainReviewAttached`].

use super::{PendingJournalEvent, ReviewQueue, ViewCheck, append, ask_view, decode_view_answer};
use crate::{
    AttachReviewCard, AudioComparison, AudioComparisonInput, DomainReviewAttached, DomainReviewCard,
    ReviewCardAttached, VisualComparison, VisualComparisonInput,
};
use aethereal_actor::{Answered, Fault, Held, Reply, Turn};
use aethereal_bloomery_journal::{Batch, Blob};
use aethereal_bloomery_reactor::ViewQueried;
use aethereal_bloomery_views::{ReviewAnswer, ReviewPatchLookup, ReviewQuery, ReviewView};
use aethereal_data::{Str, text};
use aethereal_tools::Called;

/// Maximum input payload bytes accepted for `attach_review_card` (allows multi-view PNG sheets and audio clips).
pub const REVIEW_CARD_INPUT_BYTES: usize = 16 << 20;

/// Maximum single image or audio blob size accepted for staging into `Journal` (8 MiB).
const MAX_MEDIA_BLOB_BYTES: usize = 8 << 20;

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG_MAGIC: &[u8] = &[0xff, 0xd8, 0xff];

/// Held `attach_review_card` request waiting for `ReviewView::Patch(id)` to resolve branch/commit.
pub struct PendingReviewAttach {
    pub request: AttachReviewCard,
    pub held: Held<Called>,
}

/// Validates and handles `attach_review_card`, querying `ReviewView::Patch(id)` when `patch_id` is given.
pub fn handle_attach_review_card(
    queue: &mut ReviewQueue,
    request: AttachReviewCard,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<Reply<Called>, Fault> {
    if request.title.as_str().trim().is_empty() {
        return Ok(Reply::Now(Called::Refused(Str::from_static("attach_review_card requires a non-empty title"))));
    }
    if request.patch_id.is_none() && request.branch.as_str().trim().is_empty() {
        return Ok(Reply::Now(Called::Refused(Str::from_static(
            "attach_review_card requires either patch_id or a non-empty branch",
        ))));
    }

    if let Some(patch_id) = request.patch_id {
        let request_id = queue.host.next_review_attach_id.max(1);
        queue.host.next_review_attach_id = request_id.saturating_add(1);
        if ask_view::<ReviewView>(&ReviewQuery::Patch(patch_id), &ViewCheck::AttachReviewCard { request_id }, turn)? {
            let (held, later) = turn.hold();
            queue.host.pending_review_attaches.insert(request_id, PendingReviewAttach { request, held });
            return Ok(Reply::Later(later));
        }
    }

    let (held, later) = turn.hold();
    finish_attach(queue, request, held, None, turn)?;
    Ok(Reply::Later(later))
}

pub fn on_patch_read(
    queue: &mut ReviewQueue,
    request_id: u64,
    answered: Answered<ViewQueried>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let Some(pending) = queue.host.pending_review_attaches.remove(&request_id) else {
        return Ok(());
    };
    let found = match decode_view_answer::<ReviewView>(turn, answered) {
        Ok(ReviewAnswer::Patch(ReviewPatchLookup::Found(detail))) => Some(detail),
        _ => None,
    };
    finish_attach(queue, pending.request, pending.held, found, turn)
}

fn finish_attach(
    queue: &mut ReviewQueue,
    request: AttachReviewCard,
    held: Held<Called>,
    matched_patch: Option<Box<aethereal_bloomery_views::ReviewPatchDetail>>,
    turn: &mut Turn<'_, ReviewQueue>,
) -> Result<(), Fault> {
    let mut branch = Str::copy_str(request.branch.as_str().trim());
    let mut commit = request.commit;
    let applied_to_queued_patch = matched_patch.is_some();
    if let Some(detail) = matched_patch {
        if branch.is_empty() {
            branch = detail.summary.branch.to_ref_name();
        }
        if commit.is_none() {
            commit = Some(detail.summary.commit.digest());
        }
    }

    let mut batch = Batch::new();
    let mut staged_blobs: u32 = 0;

    let mut comparisons = Vec::with_capacity(request.comparisons.len());
    for comparison in request.comparisons {
        match stage_visual_comparison(&mut batch, comparison, &mut staged_blobs) {
            Ok(resolved) => comparisons.push(resolved),
            Err(reason) => {
                turn.answer(held, &Called::Refused(reason))?;
                return Ok(());
            }
        }
    }

    let audio_ab = match request.audio_ab {
        Some(audio) => match stage_audio_comparison(&mut batch, audio, &mut staged_blobs) {
            Ok(resolved) => Some(resolved),
            Err(reason) => {
                turn.answer(held, &Called::Refused(reason))?;
                return Ok(());
            }
        },
        None => None,
    };

    let card = DomainReviewCard {
        title: request.title,
        domain: request.domain,
        summary: request.summary,
        comparisons,
        metrics: request.metrics,
        critiques: request.critiques,
        audio_ab,
    };
    let attached =
        DomainReviewAttached { patch_id: request.patch_id, branch: branch.clone(), commit, card: card.clone() };
    let output = ReviewCardAttached {
        patch_id: request.patch_id,
        branch,
        card_title: card.title.clone(),
        staged_blobs,
        applied_to_queued_patch,
        card,
    };

    let attaching = PendingJournalEvent::DomainReviewAttached {
        attached: Box::new(attached),
        held: Some(held),
        output: Box::new(output),
    };
    append::record_with(queue, batch, attaching, turn)
}

fn stage_visual_comparison(
    batch: &mut Batch,
    input: VisualComparisonInput,
    staged_blobs: &mut u32,
) -> Result<VisualComparison, Str> {
    let before_blob = match (input.before_blob, input.before_png) {
        (_, Some(bytes)) => {
            validate_image_bytes(&bytes, "before_png")?;
            let staged = batch.stage(&Blob(bytes)).map_err(|why| text!("failed to stage before_png blob: {why}"))?;
            *staged_blobs = staged_blobs.saturating_add(1);
            Some(staged)
        }
        (Some(existing), None) => Some(existing),
        (None, None) => None,
    };

    let (after_blob, inferred_dims) = match (input.after_blob, input.after_png) {
        (_, Some(bytes)) => {
            validate_image_bytes(&bytes, "after_png")?;
            let dims = parse_image_dimensions(&bytes);
            let staged = batch.stage(&Blob(bytes)).map_err(|why| text!("failed to stage after_png blob: {why}"))?;
            *staged_blobs = staged_blobs.saturating_add(1);
            (staged, dims)
        }
        (Some(existing), None) => (existing, None),
        (None, None) => {
            return Err(Str::from_static("visual comparison requires either after_blob or non-empty after_png bytes"));
        }
    };

    let (width_pixels, height_pixels) = if input.width_pixels > 0 && input.height_pixels > 0 {
        (input.width_pixels, input.height_pixels)
    } else if let Some((w, h)) = inferred_dims {
        (w, h)
    } else {
        (input.width_pixels, input.height_pixels)
    };

    Ok(VisualComparison {
        label: input.label,
        before_blob,
        after_blob,
        diff_note: input.diff_note,
        width_pixels,
        height_pixels,
    })
}

fn stage_audio_comparison(
    batch: &mut Batch,
    input: AudioComparisonInput,
    staged_blobs: &mut u32,
) -> Result<AudioComparison, Str> {
    let before_audio = match (input.before_audio, input.before_audio_bytes) {
        (_, Some(bytes)) => {
            validate_media_bytes(&bytes, "before_audio_bytes")?;
            let staged =
                batch.stage(&Blob(bytes)).map_err(|why| text!("failed to stage before_audio_bytes blob: {why}"))?;
            *staged_blobs = staged_blobs.saturating_add(1);
            Some(staged)
        }
        (Some(existing), None) => Some(existing),
        (None, None) => None,
    };

    let after_audio = match (input.after_audio, input.after_audio_bytes) {
        (_, Some(bytes)) => {
            validate_media_bytes(&bytes, "after_audio_bytes")?;
            let staged =
                batch.stage(&Blob(bytes)).map_err(|why| text!("failed to stage after_audio_bytes blob: {why}"))?;
            *staged_blobs = staged_blobs.saturating_add(1);
            staged
        }
        (Some(existing), None) => existing,
        (None, None) => {
            return Err(Str::from_static(
                "audio comparison requires either after_audio or non-empty after_audio_bytes",
            ));
        }
    };

    Ok(AudioComparison {
        label: input.label,
        before_audio,
        after_audio,
        duration_millis: input.duration_millis,
        format: input.format,
    })
}

fn validate_media_bytes(bytes: &[u8], field: &str) -> Result<(), Str> {
    if bytes.is_empty() {
        return Err(text!("{field} must not be empty"));
    }
    if bytes.len() > MAX_MEDIA_BLOB_BYTES {
        return Err(text!("{field} exceeds maximum blob size of {MAX_MEDIA_BLOB_BYTES} bytes"));
    }
    Ok(())
}

fn validate_image_bytes(bytes: &[u8], field: &str) -> Result<(), Str> {
    validate_media_bytes(bytes, field)?;
    if !bytes.starts_with(PNG_MAGIC) && !bytes.starts_with(JPEG_MAGIC) {
        return Err(text!("{field} must be valid PNG or JPEG bytes"));
    }
    Ok(())
}

fn parse_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && bytes.starts_with(PNG_MAGIC) && &bytes[12..16] == b"IHDR" {
        let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if width > 0 && height > 0 {
            return Some((width, height));
        }
    }
    None
}

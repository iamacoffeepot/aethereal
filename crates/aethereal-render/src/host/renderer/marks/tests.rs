//! A mark as the render root makes it: asked for and answered once its field is made off the turn, or refused naming
//! why; its texture kept for the actor that asked, released as its texture, and let go when that actor ended before
//! its field was made.

use super::super::Renderer;
use super::super::tests::unshown::two_windows;
use super::super::tests::{MAKER, kept};
use crate::host::made::Owned;
use crate::host::mark::Field;
use crate::mark::{CreateMark, MARK_FIELD_SIZE, MarkMade, MarkRefused, Marked};
use aethereal_actor::{Answered, Services};
use aethereal_data::text;
use aethereal_math::Vec2;
use aethereal_substrate::harness::{Steps, Unheard};
use aethereal_substrate::{Inline, InlineBlocking, Jobs};
use std::sync::Arc;

/// A field of a mark of a square `viewBox` 24 across, every texel outside.
fn blank() -> Field {
    let side = MARK_FIELD_SIZE + 8;
    let rgba = [0, 0, 0, u8::MAX].repeat(usize::try_from(side * side).unwrap_or(0));

    Field { width: side, height: side, rgba, view_box: Vec2::new(24.0, 24.0), size: Vec2::new(24.0, 24.0) }
}

#[test]
fn a_mark_made_is_a_texture_its_asker_alone_releases() {
    // Catches a mark's texture kept for no one, which its asker could never release and which outlives it, or kept
    // under an id that names another texture.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);
    kept.makers.made(MAKER);

    let marked = kept.mark((&device, &queue), MAKER, &blank());

    let Some(Marked::Made(made)) = marked else {
        panic!("the mark is made: {marked:?}");
    };
    assert_eq!((made.width, made.height, made.view_box), (MARK_FIELD_SIZE + 8, MARK_FIELD_SIZE + 8, blank().view_box));
    assert!(matches!(kept.textures.release(made.texture.id, MAKER), Owned::Mine(_)));
}

#[test]
fn a_mark_whose_asker_ended_while_its_field_was_made_is_not_kept() {
    // Catches a texture kept for an actor that has ended, which nothing would ever release.
    let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let mut kept = kept(&device);
    kept.makers.made(MAKER);
    kept.makers.ended(MAKER);

    let marked = kept.mark((&device, &queue), MAKER, &blank());

    assert_eq!(marked, None);
    assert_eq!(kept.textures.alive(), 0);
}

#[test]
fn a_mark_asked_for_is_answered_once_its_field_is_made_and_one_it_cannot_draw_is_refused_naming_why()
-> Result<(), Unheard> {
    // Catches an ask answered before its job is, with no texture yet, or never, as a hold whose job's answer is not
    // handled leaves it; a document handed to the job other than as asked; and a refusal answered as a fault, which
    // tells the asker nothing of the stroke it asked for.
    let (mut harness, _, _) = two_windows()?;
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))) as Arc<dyn Jobs>);
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    let renderer = harness.root::<Renderer>();
    let square = harness.put_utf8(String::from(r#"<svg viewBox="0 0 24 24"><path d="M4 4h16v16H4z"/></svg>"#))?;
    let stroked =
        harness.put_utf8(String::from(r##"<svg viewBox="0 0 24 24"><path d="M4 4h16" stroke="#000"/></svg>"##))?;

    let made = harness.ask(renderer, &CreateMark { svg: square })?;
    let refused = harness.ask(renderer, &CreateMark { svg: stroked })?;
    let (made, refused) = (harness.answer(made)?, harness.answer(refused)?);

    let side = MARK_FIELD_SIZE + 8;
    let view_box = Vec2::new(24.0, 24.0);
    assert!(
        matches!(made, Answered::Yes(Marked::Made(MarkMade { width, height, view_box: made_box, .. }))
            if (width, height, made_box) == (side, side, view_box)),
        "{made:?}"
    );
    let stroke = MarkRefused::UnsupportedAttribute(text!("stroke=#000"));
    assert!(matches!(&refused, Answered::Yes(Marked::Refused(why)) if *why == stroke), "{refused:?}");

    Ok(())
}

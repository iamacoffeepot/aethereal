//! The desk driven as a person drives it from the keyboard: its line typed into and entered, each key delivered
//! through the first keys its screen declares, its own, as the window delivers a key that reaches them.

use super::styles::HERO_STAMP;
use super::{Activity, DeskNode, Placement, Visibility};
use crate::tests::{Bench, desk_of, program, run, window_of};
use aethereal_data::{Str, text};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{Focus, KeyPath, Segment};
use aethereal_window::{KeyEvent, Keyed};

/// Sends the desk `event` through the first keys its screen declares, and settles what it set going.
fn key(harness: &mut Harness<Bench>, event: KeyEvent) -> Result<(), Unheard> {
    let window = window_of(harness)?;
    let desk = desk_of(harness)?;
    harness.tell(desk, &Keyed { window, entry: 0, event })?;
    harness.settle();

    Ok(())
}

/// Types `text` into what has the desk's focus, as the window sends the key that types it and then its text, and runs
/// the cycles that lay out what it changed.
fn type_text(harness: &mut Harness<Bench>, text: &str) -> Result<(), Unheard> {
    key(harness, KeyEvent::KeyDown { code: text!("KeyA"), key: text!("a"), repeat: false })?;
    key(harness, KeyEvent::Text { text: Str::copy_str(text) })?;
    run(harness, 3);

    Ok(())
}

/// Presses Enter, and runs the cycles that lay out what it changed.
fn enter(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    key(harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
    run(harness, 3);

    Ok(())
}

#[test]
fn the_desk_opens_centered_and_idle_with_its_line_focused() -> Result<(), Unheard> {
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let state = harness.state(desk)?;

    assert_eq!(state.state().placement(), Placement::Centered);
    assert_eq!(state.state().visibility(), Visibility::Open);
    assert_eq!(state.state().activity(), &Activity::Idle);
    assert_eq!(state.ui.table().focus(), &Focus::On(DeskNode::Prompt.path()));

    Ok(())
}

#[test]
fn a_request_typed_and_entered_docks_waits_and_pulses_with_time() -> Result<(), Unheard> {
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    enter(&mut harness)?;
    assert_eq!(harness.state(desk)?.state().activity(), &Activity::Idle, "a blank line asks nothing");
    assert_eq!(harness.state(desk)?.state().placement(), Placement::Centered, "blank enter stays centered");

    type_text(&mut harness, " a quiet reading room ")?;
    assert_eq!(harness.state(desk)?.state().draft(), " a quiet reading room ");
    enter(&mut harness)?;
    let waited = harness.state(desk)?.now_nanos;
    run(&mut harness, 3);

    let state = harness.state(desk)?;
    assert_eq!(state.state().placement(), Placement::Docked);
    assert_eq!(state.state().activity(), &Activity::Waiting { request: text!("a quiet reading room") });
    assert_eq!(state.state().draft(), "");
    assert!(state.now_nanos > waited, "the pulse follows the time: {waited} then {}", state.now_nanos);

    let Some(line) = state.ui.laid(&DeskNode::Prompt.path()) else {
        return Err(Unheard::Program(String::from("the docked line was not laid out")));
    };
    assert!((600.0..720.0).contains(&line.rect.max.y), "docked along the foot: {:?}", line.rect);

    Ok(())
}

#[test]
fn escape_folds_the_desk_to_the_stamp_and_restores_it() -> Result<(), Unheard> {
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    key(&mut harness, KeyEvent::KeyDown { code: text!("Escape"), key: text!("Escape"), repeat: false })?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.state().visibility(), Visibility::Minimized);

    key(&mut harness, KeyEvent::KeyDown { code: text!("Escape"), key: text!("Escape"), repeat: false })?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.state().visibility(), Visibility::Open);

    Ok(())
}

#[test]
fn the_hero_stamp_lays_its_three_silhouettes_over_one_another_at_its_size() -> Result<(), Unheard> {
    // Catches a layer measured at its document's own size or at nothing, or laid beside the others rather than over
    // them, which pulls the blossom out of its seal.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let state = harness.state(desk)?;
    let stamp = DeskNode::HeroStamp.path();
    let Some(whole) = state.ui.laid(&stamp) else {
        return Err(Unheard::Program(String::from("the hero stamp was not laid out")));
    };

    assert_eq!((whole.rect.width(), whole.rect.height()), (HERO_STAMP, HERO_STAMP));
    for place in 0..3 {
        let Some(layer) = state.ui.laid(&stamp.child(Segment::Place(place))) else {
            return Err(Unheard::Program(format!("the stamp's layer {place} was not laid out")));
        };
        assert_eq!(layer.rect, whole.rect, "layer {place}");
    }

    Ok(())
}

#[test]
fn the_stamp_s_blossom_rests_while_idle_and_swirls_against_its_stamens_while_waiting() -> Result<(), Unheard> {
    // Catches a stamp left turning while nothing is asked, one that stands still while Bloomery works, and stamens
    // turned with the blossom rather than against it.
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    assert_eq!(harness.state(desk)?.bloom_angle(), 0.0);

    type_text(&mut harness, "a lantern")?;
    enter(&mut harness)?;
    run(&mut harness, 6);

    let state = harness.state(desk)?;
    let turn = state.bloom_angle();
    assert!(turn > 0.0, "the blossom turns while waiting: {turn}");
    assert_eq!(state.heart_angle(), -turn);

    Ok(())
}

#[test]
fn annotated_submit_captures_frame_stages_png_and_attaches_media_ref() -> Result<(), Unheard> {
    // Catches a regression where submitting viewport markup fails to invoke `capture_frame`, clears markup before the
    // capture frame completes, fails to stage the PNG blob in `Journal`, or omits `MediaRef` from `DeskRequested`.
    use aethereal_actor::Answered;
    use aethereal_bloomery_views::DeskRequested;
    use aethereal_data::{Budget, Kind, from_bytes};
    use aethereal_mobius_journal::{ArtifactRead, Blob, EntriesRead, Entry, Journal, ReadArtifact, ReadEntries, Seq};
    use aethereal_mobius_llm::MediaType;
    use aethereal_mobius_program::decode;
    use aethereal_render::Capture;
    use aethereal_tools::{Call, Called, Offer, Offered, ToolSheet, Tooling, Tools};
    use aethereal_window::{Button, Hearer, Over, Pointed, PointerEvent};

    let mut harness = program()?;
    let tools = harness.root::<Tools>();
    let worker = harness.protocol::<Tooling>();
    let offering = harness.ask(tools, &Offer { tools: vec![ToolSheet::of_spec::<Capture>()], worker })?;
    assert_eq!(harness.answer(offering)?, Answered::Yes(Offered::Yes));
    run(&mut harness, 3);

    let window = window_of(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let actor = desk.protocol::<Hearer>();

    let click = |harness: &mut Harness<Bench>, path: &KeyPath, x: f32, y: f32| -> Result<(), Unheard> {
        let Some(entry) = harness.state(desk)?.ui.hit_entry(path) else {
            return Err(Unheard::Program(format!("no hit entry for {path:?}")));
        };
        harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerMoved { x, y } })?;
        harness
            .tell(desk, &Pointed { window, entry, event: PointerEvent::PointerDown { x, y, button: Button::Main } })?;
        harness.tell(
            desk,
            &Pointed {
                window,
                entry,
                event: PointerEvent::PointerUp { x, y, button: Button::Main, over: Over::Entry { actor, entry, x, y } },
            },
        )?;
        run(harness, 2);

        Ok(())
    };

    let pin_path = DeskNode::PinBtn.path();
    let Some(pin_laid) = harness.state(desk)?.ui.laid(&pin_path) else {
        return Err(Unheard::Program(String::from("pin button was not laid out")));
    };
    let pin_center = (pin_laid.rect.min + pin_laid.rect.max) * 0.5;
    click(&mut harness, &pin_path, pin_center.x, pin_center.y)?;

    let canvas_path = KeyPath::of(&[Segment::Place(0), Segment::Place(1)]);
    click(&mut harness, &canvas_path, 120.0, 240.0)?;
    assert_eq!(harness.state(desk)?.pins.len(), 1, "expected 1 dropped pin on the viewport");

    type_text(&mut harness, "what is here?")?;
    key(&mut harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
    run(&mut harness, 1);

    // Markup must stay visible on screen while `capture_frame` is in flight so the captured frame shows it.
    assert_eq!(harness.state(desk)?.pins.len(), 1, "pins stay visible until capture completes");

    let asked = harness.asked::<Call>()?;
    assert_eq!(asked.request.tool.as_str(), <Capture as aethereal_tools::ToolSpec>::NAME);
    let input_bytes = harness.read(&asked.request.input).map(<[u8]>::to_vec).unwrap_or_default();
    let capture_req = from_bytes::<Capture>(&input_bytes, &mut Budget::new(4096))?;
    assert_eq!(capture_req.window, window);
    assert_eq!(capture_req.longest, Some(1280));

    let fake_png = b"\x89PNG\r\n\x1a\nbloomery-test-frame".to_vec();
    let png_blob = harness.put(fake_png.clone())?;
    harness.reply(asked, &Called::Image { png: png_blob, text: text!("frame 1280x720") })?;
    run(&mut harness, 4);

    let state = harness.state(desk)?;
    assert!(state.pins.is_empty(), "pins clear once capture finishes");
    assert_eq!(state.sent_attachments.as_str(), "1 ref · 1 image");

    let journal = harness.root::<Journal>();
    let read = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 32 })?;
    let Answered::Yes(EntriesRead::Read { entries: page, .. }) = harness.answer(read)? else {
        return Err(Unheard::Program(String::from("journal did not read entries")));
    };
    let page_bytes = harness.read(&page).map(<[u8]>::to_vec).unwrap_or_default();
    let entries = from_bytes::<Vec<Entry>>(&page_bytes, &mut Budget::new(1 << 20))?;
    let requested = entries
        .iter()
        .filter(|entry| entry.kind_key == DeskRequested::KEY)
        .find_map(|entry| decode::<DeskRequested>(&entry.payload).ok())
        .expect("DeskRequested appended after screenshot staging");
    assert_eq!(requested.pins.len(), 1);
    assert_eq!(requested.media.len(), 1);
    assert_eq!(requested.media[0].media_type, MediaType::ImagePng);

    let art = harness.ask(journal, &ReadArtifact { digest: requested.media[0].data.digest() })?;
    let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(art)? else {
        return Err(Unheard::Program(String::from("staged screenshot blob missing from journal")));
    };
    let blob_bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
    let stored = decode::<Blob>(&blob_bytes)?;
    assert_eq!(stored.0, fake_png);

    Ok(())
}

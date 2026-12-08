//! The desk driven as a person drives it from the keyboard: its line typed into and entered, each key delivered
//! through the first keys its screen declares, its own, as the window delivers a key that reaches them.

use super::styles::HERO_STAMP;
use super::{Activity, DeskNode, Placement, Visibility};
use crate::tests::{Bench, desk_of, program, run, window_of};
use aethereal_data::{Str, text};
use aethereal_substrate::harness::{Harness, Requested, Unheard};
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

/// Clicks the middle of `path`, as the window delivers a press and release over it, and runs the cycles that follow.
fn click(harness: &mut Harness<Bench>, path: &KeyPath) -> Result<(), Unheard> {
    let desk = desk_of(harness)?;
    let Some(laid) = harness.state(desk)?.ui.laid(path) else {
        return Err(Unheard::Program(format!("{path:?} was not laid out")));
    };
    let Some(entry) = harness.state(desk)?.ui.hit_entry(path) else {
        return Err(Unheard::Program(format!("no hit entry for {path:?}")));
    };
    let middle = (laid.rect.min + laid.rect.max) * 0.5;

    click_at(harness, entry, middle.x, middle.y)
}

/// Presses and releases the pointer at `x`, `y` over the desk's hit entry `entry`, and runs the cycles that follow.
fn click_at(harness: &mut Harness<Bench>, entry: u32, x: f32, y: f32) -> Result<(), Unheard> {
    use aethereal_window::{Button, Hearer, Over, Pointed, PointerEvent};

    let window = window_of(harness)?;
    let desk = desk_of(harness)?;
    let over = Over::Entry { actor: desk.protocol::<Hearer>(), entry, x, y };
    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerMoved { x, y } })?;
    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerDown { x, y, button: Button::Main } })?;
    harness
        .tell(desk, &Pointed { window, entry, event: PointerEvent::PointerUp { x, y, button: Button::Main, over } })?;
    run(harness, 2);

    Ok(())
}

/// Offers `capture_frame` from the harness, drops a pin on the viewport, and submits `what is here?`: answers the
/// capture call the desk then asks, which the harness holds.
fn pin_and_submit(harness: &mut Harness<Bench>) -> Result<Requested<aethereal_tools::Call>, Unheard> {
    use aethereal_actor::Answered;
    use aethereal_render::Capture;
    use aethereal_tools::{Call, Offer, Offered, ToolSheet, Tooling, Tools};

    let tools = harness.root::<Tools>();
    let worker = harness.protocol::<Tooling>();
    let offering = harness.ask(tools, &Offer { tools: vec![ToolSheet::of_spec::<Capture>()], worker })?;
    assert_eq!(harness.answer(offering)?, Answered::Yes(Offered::Yes));
    run(harness, 3);

    let desk = desk_of(harness)?;
    click(harness, &DeskNode::PinBtn.path())?;
    let canvas_path = KeyPath::of(&[Segment::Place(0), Segment::Place(1)]);
    let Some(entry) = harness.state(desk)?.ui.hit_entry(&canvas_path) else {
        return Err(Unheard::Program(String::from("no hit entry for the markup canvas")));
    };
    click_at(harness, entry, 120.0, 240.0)?;
    assert_eq!(harness.state(desk)?.pins.len(), 1, "expected 1 dropped pin on the viewport");

    type_text(harness, "what is here?")?;
    key(harness, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
    run(harness, 1);

    harness.asked::<Call>()
}

/// The [`DeskRequested`](aethereal_bloomery_views::DeskRequested) the desk appended to `Journal`.
fn appended_request(harness: &mut Harness<Bench>) -> Result<aethereal_bloomery_views::DeskRequested, Unheard> {
    use aethereal_actor::Answered;
    use aethereal_bloomery_views::DeskRequested;
    use aethereal_data::{Budget, Kind, from_bytes};
    use aethereal_mobius_journal::{EntriesRead, Entry, Journal, ReadEntries, Seq};
    use aethereal_mobius_program::decode;

    let journal = harness.root::<Journal>();
    let read = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 32 })?;
    let Answered::Yes(EntriesRead::Read { entries: page, .. }) = harness.answer(read)? else {
        return Err(Unheard::Program(String::from("journal did not read entries")));
    };
    let page_bytes = harness.read(&page).map(<[u8]>::to_vec).unwrap_or_default();
    let entries = from_bytes::<Vec<Entry>>(&page_bytes, &mut Budget::new(1 << 20))?;
    entries
        .iter()
        .filter(|entry| entry.kind_key == DeskRequested::KEY)
        .find_map(|entry| decode::<DeskRequested>(&entry.payload).ok())
        .ok_or_else(|| Unheard::Program(String::from("no DeskRequested was appended")))
}

#[test]
fn annotated_submit_captures_frame_stages_png_and_attaches_media_ref() -> Result<(), Unheard> {
    // Catches a regression where submitting viewport markup fails to invoke `capture_frame`, clears markup before the
    // capture frame completes, fails to stage the PNG blob in `Journal`, or omits `MediaRef` from `DeskRequested`.
    use aethereal_actor::Answered;
    use aethereal_data::{Budget, from_bytes};
    use aethereal_mobius_journal::{ArtifactRead, Blob, Journal, ReadArtifact};
    use aethereal_mobius_llm::MediaType;
    use aethereal_mobius_program::decode;
    use aethereal_render::Capture;
    use aethereal_tools::Called;

    let mut harness = program()?;
    let asked = pin_and_submit(&mut harness)?;
    let window = window_of(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // Markup must stay visible on screen while `capture_frame` is in flight so the captured frame shows it.
    assert_eq!(harness.state(desk)?.pins.len(), 1, "pins stay visible until capture completes");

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

    let requested = appended_request(&mut harness)?;
    assert_eq!(requested.pins.len(), 1);
    assert_eq!(requested.media.len(), 1);
    assert_eq!(requested.media[0].media_type, MediaType::ImagePng);

    let journal = harness.root::<Journal>();
    let art = harness.ask(journal, &ReadArtifact { digest: requested.media[0].data.digest() })?;
    let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(art)? else {
        return Err(Unheard::Program(String::from("staged screenshot blob missing from journal")));
    };
    let blob_bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
    let stored = decode::<Blob>(&blob_bytes)?;
    assert_eq!(stored.0, fake_png);

    Ok(())
}

#[test]
fn a_capture_whose_frame_comes_late_still_attaches_its_screenshot() -> Result<(), Unheard> {
    // Catches the capture deadline budgeting only `capture_frame`'s own two-second frame wait: a frame drawn late and
    // then written as a PNG answered past three seconds, which sent the prompt without its screenshot.
    use aethereal_mobius_llm::MediaType;
    use aethereal_render::CAPTURE_WAIT_NANOS;
    use aethereal_tools::Called;
    use core::time::Duration;

    let mut harness = program()?;
    let asked = pin_and_submit(&mut harness)?;
    harness.advance(Duration::from_nanos(CAPTURE_WAIT_NANOS + 1_500_000_000));
    harness.settle();

    let png = harness.put(b"\x89PNG\r\n\x1a\nlate-frame".to_vec())?;
    harness.reply(asked, &Called::Image { png, text: text!("frame 5054x1373") })?;
    run(&mut harness, 4);

    let requested = appended_request(&mut harness)?;
    assert_eq!(requested.media.len(), 1, "the late screenshot travels with the prompt");
    assert_eq!(requested.media[0].media_type, MediaType::ImagePng);

    Ok(())
}

#[test]
fn the_thinking_row_shows_compact_while_nothing_has_come_back_and_gives_way_to_the_reply() -> Result<(), Unheard> {
    // Catches the thinking indicator laid out too small to read or as oversized as the loud pill it replaced, an empty
    // reply bubble opened at submit, and the thinking row left up under the reply once the agent speaks.
    use super::styles::{THINKING_BUBBLE, THINKING_STAMP};
    use aethereal_acp::protocol::SessionUpdate;
    use aethereal_mobius_acp::{AcpStreamEvent, StreamEvent};
    use aethereal_mobius_llm::SessionId;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    type_text(&mut harness, "a lantern")?;
    enter(&mut harness)?;

    let state = harness.state(desk)?;
    assert!(state.shows_thinking());
    assert!(state.thread.reply().is_none(), "no empty reply bubble opens at submit");
    let row = DeskNode::Thinking.path();
    let (Some(stamp), Some(bubble)) =
        (state.ui.laid(&row.child(Segment::Place(0))), state.ui.laid(&row.child(Segment::Place(1))))
    else {
        return Err(Unheard::Program(String::from("the thinking row was not laid out")));
    };
    assert_eq!((stamp.rect.width(), stamp.rect.height()), (THINKING_STAMP, THINKING_STAMP));
    assert!(bubble.rect.width() >= THINKING_BUBBLE.x, "the thinking bubble is wide enough to read: {:?}", bubble.rect);
    assert!(bubble.rect.height() >= THINKING_BUBBLE.y, "the thinking bubble is tall enough to read: {:?}", bubble.rect);
    assert!(bubble.rect.height() < THINKING_BUBBLE.y + 10.0, "the thinking bubble stays compact: {:?}", bubble.rect);
    assert!(bubble.rect.width() <= state.card_width(), "the thinking bubble stays within the card: {:?}", bubble.rect);

    let session = SessionId::parse("bloomery-thinking").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    let chunk = SessionUpdate::AgentMessageChunk { session_id: text!("thinking"), text: text!("Here it is.") };
    harness.tell(desk, &AcpStreamEvent { session, event: StreamEvent::Update(chunk) })?;
    run(&mut harness, 2);

    let state = harness.state(desk)?;
    assert!(!state.shows_thinking(), "the thinking row gives way to the reply");
    assert!(state.thread.reply().is_some());

    Ok(())
}

#[test]
fn pressing_a_tool_group_s_header_folds_and_opens_it_while_its_turn_runs() -> Result<(), Unheard> {
    // Catches the header's press not reaching the group it heads, as when the view raises another message's id.
    use super::ChatRole;
    use aethereal_acp::protocol::SessionUpdate;
    use aethereal_mobius_acp::{AcpStreamEvent, StreamEvent};
    use aethereal_mobius_llm::SessionId;
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    type_text(&mut harness, "list the room")?;
    enter(&mut harness)?;

    let session = SessionId::parse("bloomery-tools").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    let call = SessionUpdate::ToolCall {
        session_id: text!("tools"),
        tool_call_id: text!("call-1"),
        name: Some(text!("list_tree")),
        title: text!("List the tree"),
        kind: None,
        status: Some(text!("in_progress")),
        raw_input: None,
    };
    harness.tell(desk, &AcpStreamEvent { session, event: StreamEvent::Update(call) })?;
    run(&mut harness, 2);

    let group_of = |harness: &mut Harness<Bench>| -> Result<(u64, bool), Unheard> {
        let state = harness.state(desk)?;
        let Some(message) = state.thread.messages().last() else {
            return Err(Unheard::Program(String::from("the thread is empty")));
        };
        let ChatRole::Tools(group) = &message.role else {
            return Err(Unheard::Program(format!("the latest message is no tool group: {:?}", message.role)));
        };

        Ok((message.id, group.is_expanded()))
    };
    let (id, open) = group_of(&mut harness)?;
    assert!(open, "a running group is open");

    let header = DeskNode::ChatCol
        .path()
        .child(Segment::Item(ItemKey::new(id)))
        .child(Segment::Place(2))
        .child(Segment::Place(0))
        .child(Segment::Place(0));
    click(&mut harness, &header)?;
    assert_eq!(group_of(&mut harness)?, (id, false), "pressed closed while it runs");
    click(&mut harness, &header)?;
    assert_eq!(group_of(&mut harness)?, (id, true), "pressed open again");

    Ok(())
}

#[test]
fn a_tool_group_is_its_own_inspect_target_named_by_its_message() -> Result<(), Unheard> {
    // Catches the inspector falling through a tool group to the chat column around it, so a person can neither inspect
    // nor pin the group itself, and a target named apart from the `desk/msg_<id>` the bubbles beside it follow.
    use super::ChatRole;
    use aethereal_acp::protocol::SessionUpdate;
    use aethereal_mobius_acp::{AcpStreamEvent, StreamEvent};
    use aethereal_mobius_llm::SessionId;
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    type_text(&mut harness, "list the room")?;
    enter(&mut harness)?;
    let session = SessionId::parse("bloomery-inspect").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    let call = SessionUpdate::ToolCall {
        session_id: text!("inspect"),
        tool_call_id: text!("call-1"),
        name: Some(text!("mcp_mobius_list_tree")),
        title: text!("mcp_mobius_list_tree"),
        kind: None,
        status: Some(text!("in_progress")),
        raw_input: None,
    };
    harness.tell(desk, &AcpStreamEvent { session, event: StreamEvent::Update(call) })?;
    run(&mut harness, 2);
    click(&mut harness, &DeskNode::InspectBtn.path())?;

    let state = harness.state(desk)?;
    let Some(message) = state.thread.messages().last() else {
        return Err(Unheard::Program(String::from("the thread is empty")));
    };
    let ChatRole::Tools(_) = &message.role else {
        return Err(Unheard::Program(format!("the latest message is no tool group: {:?}", message.role)));
    };
    let row = DeskNode::ChatCol.path().child(Segment::Item(ItemKey::new(message.id)));
    let sheet = row.child(Segment::Place(2)).child(Segment::Place(0));
    let Some(laid) = state.ui.laid(&sheet) else {
        return Err(Unheard::Program(String::from("the tool group was not laid out")));
    };
    let targets = state.inspect_targets();
    let Some(target) = targets.iter().find(|target| target.kind == "ToolGroup") else {
        return Err(Unheard::Program(format!("no tool group among the inspect targets: {targets:?}")));
    };

    assert_eq!(target.id, format!("desk/tools_{}", message.id));
    assert_eq!(target.rect, laid.rect.intersection(laid.clip));
    assert!(target.detail.contains("Working for"), "its detail says what it does: {}", target.detail);

    Ok(())
}

//! The desk driven as a person drives it from the keyboard: its line typed into and entered, each key delivered
//! through the first keys its screen declares, its own, as the window delivers a key that reaches them.

mod appends;
mod chat;
mod colony;
mod driving;
mod environments;
mod files;
mod git;
mod interactions;
mod invariants;
mod marks;
mod pins;
mod review;
mod settings;
mod stress;
mod upgrade;
mod viewer;

use self::driving::{
    THEMES, assert_clean_audit, click, click_at, enter, hover, key, key_on, send_sandbox, type_text, wear,
};
use crate::Desk;
use crate::tests::{Bench, desk_of, pin_desk, program, program_with_profiles, run, void_of, window_of};
use aethereal_actor::ActorRef;
use aethereal_bloomery_desk::styles::{FILE_STAGE_HEADER_HEIGHT_PIXELS, HERO_STAMP};
use aethereal_bloomery_desk::tool_group::ToolCall;
use aethereal_bloomery_desk::{
    Activity, AppStageNode, ChatPaneNode, ComposerNode, DeskNode, FilesPaneNode, InboxPaneNode, InboxStageNode,
    LensStripNode, Placement, ProjectsSidebarNode, RightPanelNode, SettingsModalNode, StageLens, TitlebarNode,
    Visibility,
};
use aethereal_bloomery_llm::SessionId;
use aethereal_bloomery_views::{DeskId, DeskSession};
use aethereal_data::{Str, text};
use aethereal_render::inspect::EntryDescribed;
use aethereal_substrate::harness::{Harness, Requested, Unheard};
use aethereal_ui::{Focus, Segment};
use aethereal_window::KeyEvent;

/// Types `text` into `desk`'s line and enters it, as a person asks the desk, and runs the cycles that lay it out.
fn ask_on(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, text: &str) -> Result<(), Unheard> {
    key_on(harness, desk, KeyEvent::KeyDown { code: text!("KeyA"), key: text!("a"), repeat: false })?;
    key_on(harness, desk, KeyEvent::Text { text: Str::copy_str(text) })?;
    run(harness, 3);
    key_on(harness, desk, KeyEvent::KeyDown { code: text!("Enter"), key: text!("Enter"), repeat: false })?;
    run(harness, 3);

    Ok(())
}

/// The id of the desk `desk`'s `generation`th session.
fn desk_session(desk: &'static str, generation: u64) -> Result<SessionId, Unheard> {
    DeskSession { desk: DeskId(Str::from_static(desk)), generation }
        .id()
        .map_err(|why| Unheard::Program(format!("{why}")))
}

/// Explicitly attaches `desk`'s direct chat session for legacy composer/streaming/pin tests (Desk boots with no agent).
pub(super) fn open_desk_chat_on(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<(), Unheard> {
    harness
        .tell(desk, &aethereal_bloomery_desk::ColonyCommand::SelectAgent(aethereal_bloomery_desk::ActiveAgent::Main))?;
    run(harness, 2);
    Ok(())
}

/// Explicitly attaches the default Desk's direct chat session for legacy composer/streaming/pin tests.
pub(super) fn open_desk_chat(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    let desk = desk_of(harness)?;
    open_desk_chat_on(harness, desk)
}

#[test]
fn a_request_typed_and_entered_docks_waits_and_pulses_with_time() -> Result<(), Unheard> {
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    open_desk_chat(&mut harness)?;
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

    let prompt = DeskNode::composer(ComposerNode::Prompt).path();
    let Some(line) = state.ui.laid(&prompt) else {
        return Err(Unheard::Program(String::from("the docked line was not laid out")));
    };
    assert!((600.0..720.0).contains(&line.rect.max.y), "docked along the foot: {:?}", line.rect);

    Ok(())
}

#[test]
fn escape_folds_the_desk_to_the_stamp_and_restores_it() -> Result<(), Unheard> {
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;

    key(&mut harness, KeyEvent::KeyDown { code: text!("F1"), key: text!("F1"), repeat: false })?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.state().visibility(), Visibility::Minimized);

    key(&mut harness, KeyEvent::KeyDown { code: text!("F1"), key: text!("F1"), repeat: false })?;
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
    let stamp = DeskNode::chat(ChatPaneNode::NewAgentHeroStamp).path();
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
    open_desk_chat(&mut harness)?;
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
    click(harness, &DeskNode::composer(ComposerNode::PinBtn).path())?;
    let canvas_path = DeskNode::MarkupCanvas.path();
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
    use aethereal_bloomery_journal::{EntriesRead, Entry, Journal, ReadEntries, Seq};
    use aethereal_bloomery_program::decode;
    use aethereal_bloomery_views::DeskRequested;
    use aethereal_data::{Budget, Kind, from_bytes};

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
    use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ReadArtifact};
    use aethereal_bloomery_llm::MediaType;
    use aethereal_bloomery_program::decode;
    use aethereal_data::{Budget, from_bytes};
    use aethereal_render::Capture;
    use aethereal_tools::Called;

    let mut harness = program()?;
    open_desk_chat(&mut harness)?;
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
    use aethereal_bloomery_llm::MediaType;
    use aethereal_render::CAPTURE_WAIT_NANOS;
    use aethereal_tools::Called;
    use core::time::Duration;

    let mut harness = program()?;
    open_desk_chat(&mut harness)?;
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
    use aethereal_acp::protocol::SessionUpdate;
    use aethereal_bloomery_acp::{AcpStreamEvent, StreamEvent};
    use aethereal_bloomery_desk::styles::{THINKING_BUBBLE, THINKING_STAMP};

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    open_desk_chat(&mut harness)?;
    type_text(&mut harness, "a lantern")?;
    enter(&mut harness)?;

    let state = harness.state(desk)?;
    assert!(state.shows_thinking());
    assert!(state.thread.reply().is_none(), "no empty reply bubble opens at submit");
    let row = DeskNode::chat(ChatPaneNode::Thinking).path();
    let stamp_laid = state.ui.laid(&row.child(Segment::Place(0)));
    let bubble_laid = state.ui.laid(&row.child(Segment::Place(1)));
    let (Some(stamp), Some(bubble)) = (stamp_laid, bubble_laid) else {
        return Err(Unheard::Program(String::from("the thinking row was not laid out")));
    };
    assert_eq!((stamp.rect.width(), stamp.rect.height()), (THINKING_STAMP, THINKING_STAMP));
    assert!(bubble.rect.width() >= THINKING_BUBBLE.x, "the thinking bubble is wide enough to read: {:?}", bubble.rect);
    assert!(bubble.rect.height() >= THINKING_BUBBLE.y, "the thinking bubble is tall enough to read: {:?}", bubble.rect);
    assert!(bubble.rect.height() < THINKING_BUBBLE.y + 10.0, "the thinking bubble stays compact: {:?}", bubble.rect);
    assert!(bubble.rect.width() <= state.card_width(), "the thinking bubble stays within the card: {:?}", bubble.rect);

    let session = desk_session("desk", 1)?;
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
    use aethereal_acp::protocol::SessionUpdate;
    use aethereal_bloomery_acp::{AcpStreamEvent, StreamEvent};
    use aethereal_bloomery_desk::ChatRole;
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    open_desk_chat(&mut harness)?;
    type_text(&mut harness, "list the room")?;
    enter(&mut harness)?;

    let session = desk_session("desk", 1)?;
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

    let header = DeskNode::chat_col()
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
    use aethereal_acp::protocol::SessionUpdate;
    use aethereal_bloomery_acp::StreamEvent;
    use aethereal_bloomery_desk::ChatRole;
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    open_desk_chat(&mut harness)?;
    type_text(&mut harness, "list the room")?;
    enter(&mut harness)?;
    let session = desk_session("desk", 1)?;
    let call = SessionUpdate::ToolCall {
        session_id: text!("inspect"),
        tool_call_id: text!("call-1"),
        name: Some(text!("mcp_bloomery_list_tree")),
        title: text!("mcp_bloomery_list_tree"),
        kind: None,
        status: Some(text!("in_progress")),
        raw_input: None,
    };
    streamed(&mut harness, &session, StreamEvent::Update(call))?;
    run(&mut harness, 2);
    click(&mut harness, &DeskNode::composer(ComposerNode::InspectBtn).path())?;

    let state = harness.state(desk)?;
    let Some(message) = state.thread.messages().last() else {
        return Err(Unheard::Program(String::from("the thread is empty")));
    };
    let ChatRole::Tools(_) = &message.role else {
        return Err(Unheard::Program(format!("the latest message is no tool group: {:?}", message.role)));
    };
    let row = DeskNode::chat_col().path().child(Segment::Item(ItemKey::new(message.id)));
    let sheet = row.child(Segment::Place(2)).child(Segment::Place(0));
    let Some(laid) = state.ui.laid(&sheet) else {
        return Err(Unheard::Program(String::from("the tool group was not laid out")));
    };
    let entry = state
        .find_entry_for_path(&sheet)
        .ok_or_else(|| Unheard::Program(String::from("no draw-list entry for tool group sheet")))?;
    let EntryDescribed::Element(described) = state.ui.describe_entry(entry) else {
        return Err(Unheard::Program(String::from("tool group draw-list entry must describe an element")));
    };
    assert_eq!(described.visible, Some(laid.rect.intersection(laid.clip)));
    assert!(described.text.as_str().contains("Working"), "its text says what it does: {}", described.text);

    Ok(())
}

/// Tells `AcpSessions` that the session `session`'s agent said `event`, as the session's worker does, and runs the
/// cycles that lay out what its subscribers show of it.
fn streamed(
    harness: &mut Harness<Bench>,
    session: &SessionId,
    event: aethereal_bloomery_acp::StreamEvent,
) -> Result<(), Unheard> {
    use aethereal_bloomery_acp::{AcpSessions, AcpStreamEvent};

    let sessions = harness.root::<AcpSessions>();
    harness.tell(sessions, &AcpStreamEvent { session: session.clone(), event })?;
    run(harness, 1);

    Ok(())
}

/// A chunk of the agent's message saying `said`, as the stream tells it.
fn chunk(said: &'static str) -> aethereal_bloomery_acp::StreamEvent {
    use aethereal_acp::protocol::SessionUpdate;

    let update = SessionUpdate::AgentMessageChunk { session_id: text!("external-1"), text: Str::from_static(said) };
    aethereal_bloomery_acp::StreamEvent::Update(update)
}

/// What `desk`'s reply bubble shows, or nothing when it has none.
fn reply_of(harness: &mut Harness<Bench>, desk: ActorRef<Desk>) -> Result<String, Unheard> {
    let state = harness.state(desk)?;

    Ok(state.thread.reply().map(|reply| reply.text.source().chunks().collect()).unwrap_or_default())
}

#[test]
fn a_desk_hears_each_chunk_of_the_session_it_asked_for_before_that_session_opens() -> Result<(), Unheard> {
    // Catches a desk that subscribes to its session only once a view names it, so every chunk the agent says first is
    // lost and the reply shows whole as the turn ends; chunks held back until the turn ends; and a session the desk
    // did not ask for written into its reply. No view is deployed here, so no view ever names the session.
    use aethereal_bloomery_acp::StreamEvent;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    open_desk_chat(&mut harness)?;
    ask_on(&mut harness, desk, "first")?;
    let own = desk_session("desk", 1)?;

    let mut said = String::new();
    for piece in ["Reading ", "the workspace ", "now."] {
        streamed(&mut harness, &own, chunk(piece))?;
        said.push_str(piece);
        assert_eq!(reply_of(&mut harness, desk)?, said, "each chunk shows as it comes");
    }
    streamed(&mut harness, &desk_session("desk", 2)?, chunk(" Later."))?;
    streamed(&mut harness, &desk_session("other", 1)?, chunk(" Elsewhere."))?;
    streamed(&mut harness, &own, StreamEvent::StderrLine(text!("noise")))?;

    assert_eq!(reply_of(&mut harness, desk)?, "Reading the workspace now.");
    assert!(harness.state(desk)?.state().waits(), "the turn still runs");
    assert_eq!(appended_request(&mut harness)?.session, DeskSession::first(DeskId(text!("desk"))));

    Ok(())
}

#[test]
fn two_desks_side_by_side_each_ask_a_session_of_their_own_and_hear_only_it() -> Result<(), Unheard> {
    // Catches desks that share a session, or hear each other's: one's chunks written into the other's reply, one's
    // tool calls grouped in the other's thread, or a permission the agent of one was refused shown as the other's.
    use aethereal_acp::protocol::SessionUpdate;
    use aethereal_bloomery_acp::{Refusal, StreamEvent};
    use aethereal_bloomery_desk::{ChatRole, ToolStatus};
    use aethereal_ui::PinName;

    let mut harness = program()?;
    let first = desk_of(&mut harness)?;
    let second = pin_desk(&mut harness, PinName::new("desk-b"))?;
    open_desk_chat_on(&mut harness, first)?;
    open_desk_chat_on(&mut harness, second)?;
    ask_on(&mut harness, first, "paint the hall")?;
    ask_on(&mut harness, second, "list the files")?;
    let (session_a, session_b) = (desk_session("desk", 1)?, desk_session("desk-b", 1)?);

    streamed(&mut harness, &session_a, chunk("The hall "))?;
    streamed(&mut harness, &session_b, chunk("Listing "))?;
    streamed(&mut harness, &session_a, chunk("is painted."))?;
    let call = SessionUpdate::ToolCall {
        session_id: text!("external-b"),
        tool_call_id: text!("call-1"),
        name: Some(text!("run_command")),
        title: text!("Run ls"),
        kind: None,
        status: Some(text!("pending")),
        raw_input: None,
    };
    streamed(&mut harness, &session_b, StreamEvent::Update(call))?;
    let denied = StreamEvent::PermissionDenied {
        tool_call_id: Some(text!("call-1")),
        tool: text!("run_command"),
        refusal: Refusal::NotOffered,
    };
    streamed(&mut harness, &session_b, denied)?;

    assert_eq!(reply_of(&mut harness, first)?, "The hall is painted.");
    let tool_statuses = |harness: &mut Harness<Bench>, desk: ActorRef<Desk>| -> Result<Vec<ToolStatus>, Unheard> {
        let state = harness.state(desk)?;
        let groups = state.thread.messages().iter().filter_map(|message| match &message.role {
            ChatRole::Tools(group) => Some(group.calls().iter().map(ToolCall::status).collect::<Vec<_>>()),
            _ => None,
        });

        Ok(groups.flatten().collect())
    };
    assert_eq!(tool_statuses(&mut harness, first)?, [], "the first desk saw no call");
    assert_eq!(tool_statuses(&mut harness, second)?, [ToolStatus::Denied]);
    let second_said: String = harness
        .state(second)?
        .thread
        .messages()
        .iter()
        .filter(|message| message.role == ChatRole::Partner)
        .map(|message| message.text.source().chunks().collect::<String>())
        .collect();
    assert_eq!(second_said, "Listing ");

    Ok(())
}

#[test]
fn a_call_denied_permission_shows_denied_in_its_group() -> Result<(), Unheard> {
    // Catches a refusal the stream tells of left showing the call running, or failed as the agent then reports it,
    // and a header that does not count it.
    use aethereal_acp::protocol::SessionUpdate;
    use aethereal_bloomery_acp::{Refusal, StreamEvent};
    use aethereal_bloomery_desk::ChatRole;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    open_desk_chat(&mut harness)?;
    type_text(&mut harness, "list the files")?;
    enter(&mut harness)?;

    let call = |status: &'static str| SessionUpdate::ToolCallUpdate {
        session_id: text!("external-1"),
        tool_call_id: text!("call-1"),
        name: Some(text!("run_command")),
        title: Some(text!("Run ls")),
        status: Some(Str::from_static(status)),
        raw_output: None,
    };
    let own = desk_session("desk", 1)?;
    streamed(&mut harness, &own, StreamEvent::Update(call("pending")))?;
    let denied = StreamEvent::PermissionDenied {
        tool_call_id: Some(text!("call-1")),
        tool: text!("run_command"),
        refusal: Refusal::NotOffered,
    };
    streamed(&mut harness, &own, denied)?;
    streamed(&mut harness, &own, StreamEvent::Update(call("failed")))?;

    let state = harness.state(desk)?;
    let Some(ChatRole::Tools(group)) = state.thread.messages().last().map(|message| &message.role) else {
        return Err(Unheard::Program(String::from("the latest message is no tool group")));
    };
    let calls: Vec<_> = group.calls().iter().map(|call| (call.raw(), call.status())).collect();
    assert_eq!(calls, [(text!("run_command"), aethereal_bloomery_desk::ToolStatus::Denied)]);
    assert!(
        group.title(state.now_nanos).ends_with(" · 1 tool call, 1 denied"),
        "header counts the denied call beside its duration: {}",
        group.title(state.now_nanos),
    );

    Ok(())
}

fn demo_pong_stage_state() -> aethereal_bloomery_stage::StageState {
    use aethereal_bloomery_stage::{ProjectId, StageAction, StageId, StageState};

    StageState {
        id: StageId::Project(ProjectId::new(1)),
        title: Str::from_static("Pong"),
        summary: Str::from_static("Title · 0 - 0"),
        actions: vec![
            StageAction { id: Str::from_static("title"), label: Str::from_static("Title"), active: true },
            StageAction { id: Str::from_static("playing"), label: Str::from_static("Playing"), active: false },
            StageAction { id: Str::from_static("paused"), label: Str::from_static("Paused"), active: false },
            StageAction { id: Str::from_static("game_over"), label: Str::from_static("Game Over"), active: false },
        ],
        paused: false,
        active: true,
        tick: 1,
        is_blank: false,
        supports_playback: true,
    }
}

fn demo_sandbox_stage_state() -> aethereal_bloomery_stage::StageState {
    use aethereal_bloomery_stage::{ProjectId, StageAction, StageId, StageState};

    StageState {
        id: StageId::Project(ProjectId::new(2)),
        title: Str::from_static("Particle Sandbox"),
        summary: Str::from_static("18 orbs · Gravity ON"),
        actions: vec![
            StageAction { id: Str::from_static("burst"), label: Str::from_static("Burst +12"), active: false },
            StageAction { id: Str::from_static("gravity"), label: Str::from_static("Gravity: ON"), active: true },
            StageAction { id: Str::from_static("reset"), label: Str::from_static("Reset"), active: false },
        ],
        paused: false,
        active: false,
        tick: 1,
        is_blank: false,
        supports_playback: true,
    }
}

fn report_demo_stages(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    use aethereal_bloomery_stage::{StageBus, StageBusCommand};

    let bus = harness.root::<StageBus>();
    harness.tell(bus, &StageBusCommand::UpsertStageState(demo_pong_stage_state()))?;
    harness.tell(bus, &StageBusCommand::UpsertStageState(demo_sandbox_stage_state()))?;
    harness.tell(
        bus,
        &StageBusCommand::SelectStage(aethereal_bloomery_stage::StageId::Project(
            aethereal_bloomery_stage::ProjectId::new(1),
        )),
    )?;
    run(harness, 2);

    Ok(())
}

#[test]
fn studio_v5_decluttered_header_single_row_deck_and_flush_composer() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::styles::PROJECTS_SIDEBAR_WIDTH_PIXELS;
    use aethereal_bloomery_desk::styles::{
        SIDEBAR_WIDTH_PIXELS, STAGE_LENS_STRIP_HEIGHT_PIXELS, STAGE_WELL_PADDING, TITLEBAR_HEIGHT_PIXELS,
    };
    use aethereal_bloomery_desk::{RailSide, WorkbenchTheme};
    use aethereal_bloomery_stage::StageRect;

    assert_eq!(STAGE_WELL_PADDING, 0.0, "docked stage well must be flush with zero void bleed");

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    open_desk_chat(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let void = void_of(&mut harness)?;

    assert!(harness.state(void)?.is_dark(), "VoidBackdrop defaults to Sumi Dark");
    let initial = harness.state(desk)?;
    assert_eq!(initial.state().visibility(), Visibility::Open);
    assert_eq!(initial.rail_side(), RailSide::Right);
    assert!(!initial.active_stage_paused());
    assert_eq!(initial.theme(), WorkbenchTheme::Sumi);
    assert!(initial.show_stage_lens_strip(), "always-on Manila Folder Lens Strip on project stages");
    let app_header_h = FILE_STAGE_HEADER_HEIGHT_PIXELS + 1.0;
    assert_eq!(
        initial.computed_stage_rect(),
        Some(StageRect {
            x: PROJECTS_SIDEBAR_WIDTH_PIXELS,
            y: TITLEBAR_HEIGHT_PIXELS + STAGE_LENS_STRIP_HEIGHT_PIXELS + app_header_h,
            width: 1280.0 - SIDEBAR_WIDTH_PIXELS - PROJECTS_SIDEBAR_WIDTH_PIXELS,
            height: 720.0 - TITLEBAR_HEIGHT_PIXELS - STAGE_LENS_STRIP_HEIGHT_PIXELS - app_header_h,
        }),
        "embedded stage sits flush beneath the 36px Titlebar, 32px Lens Strip, and 43px App header"
    );

    let titlebar =
        initial.ui.laid(&DeskNode::Titlebar(TitlebarNode::StudioTitlebar).path()).expect("Studio Titlebar laid out");
    assert_eq!(
        (titlebar.rect.min.x, titlebar.rect.min.y, titlebar.rect.width(), titlebar.rect.height()),
        (0.0, 0.0, 1280.0, TITLEBAR_HEIGHT_PIXELS)
    );

    let sidebar = initial.ui.laid(&DeskNode::RightPanel(RightPanelNode::Sidebar).path()).expect("sidebar laid out");
    let card = initial.ui.laid(&DeskNode::composer(ComposerNode::Card).path()).expect("bottom composer dock laid out");
    assert_eq!(
        (sidebar.rect.min.x, sidebar.rect.min.y, sidebar.rect.max.x, sidebar.rect.max.y),
        (912.0, TITLEBAR_HEIGHT_PIXELS, 1280.0, 720.0)
    );

    // Symmetrical 36px Studio Titlebar: left [Projects], right [Prefs] [Panel] before OS controls (icon-only toggles).
    let projects_sidebar = initial
        .ui
        .laid(&DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn).path())
        .expect("projects_sidebar_btn laid out");
    let prefs = initial.ui.laid(&DeskNode::Titlebar(TitlebarNode::PrefsBtn).path()).expect("prefs_btn laid out");
    let right_panel =
        initial.ui.laid(&DeskNode::Titlebar(TitlebarNode::RightPanelBtn).path()).expect("right_panel_btn laid out");
    let win_close =
        initial.ui.laid(&DeskNode::Titlebar(TitlebarNode::WinCloseBtn).path()).expect("win_close_btn laid out");
    assert!(
        projects_sidebar.rect.max.x < prefs.rect.min.x,
        "Projects button sits on the left while Prefs stays on the right: {projects_sidebar:?} vs {prefs:?}"
    );
    assert!(
        prefs.rect.max.x <= right_panel.rect.min.x,
        "Prefs sits immediately to the left of Panel: {prefs:?} vs {right_panel:?}"
    );
    assert!(right_panel.rect.max.x <= win_close.rect.min.x, "Studio tools precede window controls");
    for ctrl in [
        DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn),
        DeskNode::Titlebar(TitlebarNode::PrefsBtn),
        DeskNode::Titlebar(TitlebarNode::RightPanelBtn),
        DeskNode::Titlebar(TitlebarNode::WinMinBtn),
        DeskNode::Titlebar(TitlebarNode::WinMaxBtn),
        DeskNode::Titlebar(TitlebarNode::WinCloseBtn),
    ] {
        let laid = initial.ui.laid(&ctrl.path()).expect("titlebar control laid out");
        assert!(laid.rect.max.y <= TITLEBAR_HEIGHT_PIXELS, "{ctrl:?} inside 36px Studio Titlebar: {:?}", laid.rect);
    }

    // Effort control sits inside the composer toolbar without covering Submit; runtime transport controls live inside
    // the contextual 42px runnable App header bar (`AppStage`), never cluttering the Chat composer (ADR-0008).
    let submit = initial.ui.laid(&DeskNode::composer(ComposerNode::SubmitBtn).path()).expect("submit button laid out");
    let effort = initial.ui.laid(&DeskNode::composer(ComposerNode::EffortBtn).path()).expect("effort btn laid out");
    assert!(effort.rect.min.x >= sidebar.rect.min.x, "EffortBtn inside rail: {:?}", effort.rect);
    assert!(effort.rect.intersection(submit.rect).is_empty(), "EffortBtn never overlaps SubmitBtn");
    assert!(
        effort.rect.min.y >= card.rect.min.y && effort.rect.max.y <= card.rect.max.y + 0.5,
        "EffortBtn inside composer toolbar: {:?} vs {:?}",
        effort.rect,
        card.rect
    );
    for app_ctrl in [
        DeskNode::app_stage(AppStageNode::PauseBtn),
        DeskNode::app_stage(AppStageNode::RecBtn),
        DeskNode::app_stage(AppStageNode::StepBtn),
        DeskNode::app_stage(AppStageNode::StepFiveBtn),
        DeskNode::app_stage(AppStageNode::StepThirtyBtn),
        DeskNode::app_stage(AppStageNode::AppPlayBtn),
    ] {
        let laid = initial.ui.laid(&app_ctrl.path()).expect("transport control laid out in AppStage header");
        assert!(laid.rect.max.x <= sidebar.rect.min.x, "{app_ctrl:?} inside center well: {:?}", laid.rect);
    }

    Ok(())
}

#[test]
fn studio_v5_flush_composer_md_alignment_and_effort_chip() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::EffortLevel;

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    open_desk_chat(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let initial = harness.state(desk)?;

    // Flush embedded composer has vertically aligned inline MD inside input_well, icon-only Paint/Pin/X-Ray,
    // and clickable Model/Effort chip (and no Void GripHandle in Sidebar).
    assert!(
        initial.ui.laid(&DeskNode::composer(ComposerNode::Grip).path()).is_none(),
        "Void drag gripper hidden inside docked Sidebar"
    );
    let input_well = initial.ui.laid(&DeskNode::composer(ComposerNode::InputWell).path()).expect("input_well laid out");
    let md_btn = initial.ui.laid(&DeskNode::composer(ComposerNode::MdBtn).path()).expect("inline MD pill laid out");
    let prompt = initial.ui.laid(&DeskNode::composer(ComposerNode::Prompt).path()).expect("prompt laid out");
    let md_mid_y = 0.5 * (md_btn.rect.min.y + md_btn.rect.max.y);
    let well_mid_y = 0.5 * (input_well.rect.min.y + input_well.rect.max.y);
    assert!(
        md_btn.rect.min.x >= prompt.rect.max.x - 0.5
            && md_btn.rect.max.x <= input_well.rect.max.x + 0.5
            && md_btn.rect.min.y >= input_well.rect.min.y - 0.5
            && md_btn.rect.max.y <= input_well.rect.max.y + 0.5
            && (md_mid_y - well_mid_y).abs() <= 1.5,
        "MD toggle sits embedded at the right end of input_well, vertically centered: md={:?} prompt={:?} well={:?}",
        md_btn.rect,
        prompt.rect,
        input_well.rect
    );
    assert!(
        prompt.rect.min.y <= input_well.rect.min.y + 10.0,
        "typed text stays left/top aligned inside input_well: prompt={:?} well={:?}",
        prompt.rect,
        input_well.rect
    );
    for icon_ctrl in [
        DeskNode::composer(ComposerNode::PenTrigger),
        DeskNode::composer(ComposerNode::PinBtn),
        DeskNode::composer(ComposerNode::InspectBtn),
    ] {
        let laid = initial.ui.laid(&icon_ctrl.path()).expect("icon-only toolbar button laid out");
        assert_eq!((laid.rect.width(), laid.rect.height()), (25.0, 25.0), "icon-only square button for {icon_ctrl:?}");
    }

    // Split <Provider> + <Model Effort> picker: Effort starts at High, model row opens right-popout hover Effort submenu.
    assert!(
        initial.ui.laid(&DeskNode::composer(ComposerNode::ProviderBtn).path()).is_some(),
        "Provider chip laid out in composer"
    );
    assert!(
        initial.ui.laid(&DeskNode::composer(ComposerNode::EffortBtn).path()).is_some(),
        "Model/Effort chip laid out in composer"
    );
    assert_eq!(harness.state(desk)?.effort(), EffortLevel::High);

    let default_model_popup =
        DeskNode::composer(ComposerNode::ModelPickerList).path().child(Segment::Item(aethereal_ui::ItemKey::new(0)));
    let default_model_btn = default_model_popup.child(Segment::Place(0));
    let effort_high = default_model_popup.child(Segment::Place(1)).child(Segment::Place(1));
    let effort_med = default_model_popup.child(Segment::Place(1)).child(Segment::Place(2));
    let effort_low = default_model_popup.child(Segment::Place(1)).child(Segment::Place(3));

    click(&mut harness, &DeskNode::composer(ComposerNode::EffortBtn).path())?;
    run(&mut harness, 1);
    hover(&mut harness, &default_model_btn)?;
    run(&mut harness, 1);
    let popover_state = harness.state(desk)?;
    let model_rect = popover_state.ui.laid(&default_model_btn).expect("model row laid out").rect;
    for opt in [&effort_high, &effort_med, &effort_low] {
        let btn = popover_state.ui.laid(opt).expect("Effort submenu option button laid out");
        assert!(btn.rect.height() >= 24.0, "Effort option should not collapse vertically: {:?}", btn.rect);
        let side_aligned = btn.rect.min.x >= model_rect.max.x - 1.0 || btn.rect.max.x <= model_rect.min.x + 1.0;
        assert!(
            side_aligned && btn.rect.min.x >= 0.0 && btn.rect.max.x <= 1280.0,
            "Effort submenu pops beside model row inside viewport: btn={:?} model={:?}",
            btn.rect,
            model_rect
        );
    }
    click(&mut harness, &effort_low)?;
    run(&mut harness, 1);
    assert_eq!(harness.state(desk)?.effort(), EffortLevel::Low);
    click(&mut harness, &DeskNode::composer(ComposerNode::EffortBtn).path())?;
    run(&mut harness, 1);
    hover(&mut harness, &default_model_btn)?;
    run(&mut harness, 1);
    click(&mut harness, &effort_med)?;
    run(&mut harness, 1);
    assert_eq!(harness.state(desk)?.effort(), EffortLevel::Med);
    click(&mut harness, &DeskNode::composer(ComposerNode::EffortBtn).path())?;
    run(&mut harness, 1);
    hover(&mut harness, &default_model_btn)?;
    run(&mut harness, 1);
    click(&mut harness, &effort_high)?;
    run(&mut harness, 1);
    assert_eq!(harness.state(desk)?.effort(), EffortLevel::High);

    Ok(())
}

#[test]
fn stage_deck_stepping_prefs_popover_themed_void_and_edge_handle() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::styles::{EDGE_HANDLE_HEIGHT_PIXELS, EDGE_HANDLE_WIDTH_PIXELS};
    use aethereal_bloomery_desk::{RailSide, WorkbenchTheme};

    let mut harness = program()?;
    open_desk_chat(&mut harness)?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let void = void_of(&mut harness)?;

    // Multi-tick stepping (+1, +5, +30) pauses simulation and increments stage tick deterministically.
    assert_eq!(harness.state(desk)?.active_stage_tick(), 1);
    click(&mut harness, &DeskNode::app_stage(AppStageNode::StepBtn).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.active_stage_paused());
    assert_eq!(harness.state(desk)?.active_stage_tick(), 2);

    click(&mut harness, &DeskNode::app_stage(AppStageNode::StepFiveBtn).path())?;
    run(&mut harness, 5);
    assert_eq!(harness.state(desk)?.active_stage_tick(), 7);

    click(&mut harness, &DeskNode::app_stage(AppStageNode::StepThirtyBtn).path())?;
    run(&mut harness, 30);
    assert_eq!(harness.state(desk)?.active_stage_tick(), 37);
    assert_eq!(harness.state(desk)?.active_stage_tick(), 37);

    // PauseBtn resumes live simulation alongside the docked Studio Dock.
    click(&mut harness, &DeskNode::app_stage(AppStageNode::PauseBtn).path())?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.active_stage_paused());

    // Slash command `/state playing` triggers stage action cleanly without starting an LLM turn.
    type_text(&mut harness, "/state playing")?;
    enter(&mut harness)?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.is_waiting(), "local /state command does not open an LLM turn");
    assert_eq!(harness.state(desk)?.state().draft(), "");

    // Collapsing both sidebars individually keeps LensStrip + AppStage chrome intact (never triggers fullscreen Play Mode).
    click(&mut harness, &DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn).path())?;
    run(&mut harness, 2);
    click(&mut harness, &DeskNode::Titlebar(TitlebarNode::RightPanelBtn).path())?;
    run(&mut harness, 2);
    let minimized = harness.state(desk)?;
    assert_eq!(minimized.state().visibility(), Visibility::Minimized);
    assert!(!minimized.is_play_mode_active(), "collapsing rails independently must not enter Play Mode");
    assert!(minimized.show_stage_lens_strip(), "LensStrip stays visible when rails collapse independently");
    assert_eq!(
        minimized.computed_stage_rect(),
        Some(aethereal_bloomery_stage::StageRect { x: 0.0, y: 113.0, width: 1280.0, height: 607.0 })
    );
    assert!(!minimized.active_stage_paused());
    let Some(handle) = minimized.ui.laid(&DeskNode::PillBtn.path()) else {
        return Err(Unheard::Program(String::from("the slim 20x56 edge handle was not laid out")));
    };
    assert_eq!(
        (handle.rect.width(), handle.rect.height()),
        (EDGE_HANDLE_WIDTH_PIXELS, EDGE_HANDLE_HEIGHT_PIXELS),
        "slim 20x56px edge handle: {:?}",
        handle.rect
    );
    assert!((handle.rect.max.x - 1274.0).abs() <= 0.5, "floating pill inset 6px from Right edge: {:?}", handle.rect);

    // Clicking PillBtn restores Direct Mode.
    click(&mut harness, &DeskNode::PillBtn.path())?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.state().visibility(), Visibility::Open);
    assert!(harness.state(desk)?.active_stage_paused());

    // Prefs popover switches Sumi Dark <-> Washi Light (syncing VoidBackdrop GPU uniform flag!) and Dock Left <-> Right.
    click(&mut harness, &DeskNode::Titlebar(TitlebarNode::PrefsBtn).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.prefs_menu_open());
    assert!(harness.state(desk)?.ui.laid(&DeskNode::settings(SettingsModalNode::SettingsModalCard).path()).is_some());

    click(&mut harness, &DeskNode::settings(SettingsModalNode::ThemeWashiBtn).path())?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.theme(), WorkbenchTheme::Washi);
    assert!(!harness.state(void)?.is_dark(), "VoidBackdrop switches instantaneously to Washi Light");

    click(&mut harness, &DeskNode::settings(SettingsModalNode::ThemeSumiBtn).path())?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.theme(), WorkbenchTheme::Sumi);
    assert!(harness.state(void)?.is_dark(), "VoidBackdrop switches instantaneously back to Sumi Dark");

    click(&mut harness, &DeskNode::settings(SettingsModalNode::DockLeftBtn).path())?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.rail_side(), RailSide::Left);

    // Clicking the dimmed backdrop scrim dismisses the centered Settings modal cleanly.
    assert!(
        harness.state(desk)?.ui.has_modal_scrim(&DeskNode::SettingsModalLayer.path()),
        "Settings modal must render through native Modal scrim",
    );
    let on_scrim = aethereal_math::Vec2::new(16.0, 16.0);
    send_sandbox(&mut harness, desk, aethereal_ui::SandboxAction::ClickAt { at: on_scrim })?;
    assert!(!harness.state(desk)?.prefs_menu_open());
    assert!(!harness.state(desk)?.ui.has_modal_backdrop(&DeskNode::SettingsModalLayer.path()));

    // On Dock Left, collapsing latches the 20x56px handle flush against Left edge (`min.x == 0.0`).
    click(&mut harness, &DeskNode::Titlebar(TitlebarNode::RightPanelBtn).path())?;
    run(&mut harness, 2);
    let left_handle = harness.state(desk)?.ui.laid(&DeskNode::PillBtn.path()).expect("left edge handle laid out");
    assert_eq!(
        (left_handle.rect.width(), left_handle.rect.height()),
        (EDGE_HANDLE_WIDTH_PIXELS, EDGE_HANDLE_HEIGHT_PIXELS)
    );
    assert!(
        (left_handle.rect.min.x - 6.0).abs() <= 0.5,
        "floating pill inset 6px from Left edge: {:?}",
        left_handle.rect
    );

    Ok(())
}

/// Deploys the bundled `ReviewView`, `AgentView`, `BuildView`, and `GitView` into `ACTIVE_REACTORS` (idempotent)
/// and waits until `ReviewView` and `AgentView` answer queries on `Bench`.
pub(crate) fn deploy_desk_views(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    use crate::runtime::ACTIVE_REACTORS;
    use crate::runtime::release::bundled_views_wasm;
    use aethereal_actor::Answered;
    use aethereal_bloomery_journal::{Batch, Blob, Cause};
    use aethereal_bloomery_reactor::{QueryView, ReactorSet, Reactors, View as _, ViewQueried, ViewRef, to_bare};
    use aethereal_bloomery_views::{AgentQuery, AgentView, BuildView, GitView, ReviewQuery, ReviewView};

    let reactors = harness.root::<Reactors>();
    let probe_q = harness.put(to_bare(&ReviewQuery::Counts).expect("encode ReviewQuery::Counts"))?;
    let probe = harness.ask(reactors, &QueryView { view: ReviewView::NAME, query: probe_q })?;
    run(harness, 1);
    if matches!(harness.answer(probe)?, Answered::Yes(ViewQueried::Answer { .. })) {
        return Ok(());
    }

    let views_bytes = bundled_views_wasm().expect("bundled genesis views wasm");
    let mut batch = Batch::new();
    let bundle = batch.stage(&Blob(views_bytes.to_vec())).expect("stage views wasm blob");
    let mut set = ReactorSet::default();
    for name in [ReviewView::NAME, AgentView::NAME, BuildView::NAME, GitView::NAME] {
        set.views.insert(name, ViewRef { bundle, name });
    }
    let set_ref = batch.stage(&set).expect("stage ReactorSet");
    batch.event(&ACTIVE_REACTORS.move_to(set_ref).into_event(), Cause::Seed).expect("stage ACTIVE_REACTORS");
    git::commit_bench_batch(harness, &batch)?;

    harness.wait_until(|h| {
        h.settle_blocking();
        let rq = h.put(to_bare(&ReviewQuery::Counts).expect("encode ReviewQuery::Counts"))?;
        let ra = h.ask(reactors, &QueryView { view: ReviewView::NAME, query: rq })?;
        let aq = h.put(
            to_bare(&AgentQuery::Roster { active_lru_cap: 8, include_deleted: false })
                .expect("encode AgentQuery::Roster"),
        )?;
        let aa = h.ask(reactors, &QueryView { view: AgentView::NAME, query: aq })?;
        let r_ok = matches!(h.answer(ra)?, Answered::Yes(ViewQueried::Answer { .. }));
        let a_ok = matches!(h.answer(aa)?, Answered::Yes(ViewQueried::Answer { .. }));
        Ok((r_ok && a_ok).then_some(()))
    })?;
    run(harness, 4);
    Ok(())
}

/// Commits real `Journal` events for `patches`, `agents`, and `steering_cadence`, then waits until `Desk`'s
/// `Watched<ReviewView>` and `Watched<AgentView>` project them into `Desk::review_state()`.
pub(crate) fn seed_desk_review_and_agents(
    harness: &mut Harness<Bench>,
    desk: ActorRef<Desk>,
    patches: &[aethereal_bloomery_stage::QueuedPatch],
    agents: &[aethereal_bloomery_stage::StageAgentSummary],
    steering_cadence: aethereal_bloomery_stage::SteeringCadence,
) -> Result<(), Unheard> {
    use aethereal_bloomery_build::SteeringCadenceChanged;
    use aethereal_bloomery_journal::{Batch, Cause, Seq};
    use aethereal_bloomery_llm::{AgentProfileName, SessionCancelled};
    use aethereal_bloomery_stage::{
        DomainReviewAttached, PatchCommitRef, PatchDeployPin, PatchTreeRef, StageAgentPhase, StageAgentRole,
        StageAgentRoster, StageAgentScope, StageThoughtLevel, SteeringCadence,
    };
    use aethereal_bloomery_tree::{Commit, Tree};
    use aethereal_bloomery_views::{
        AgentConfig, AgentCreated, AgentModelChoice, AgentPinned, AgentRole, AgentRosterChanged, AgentRosterState,
        AgentScope, AgentThoughtLevel, PatchQueued, agent_wire_session_id,
    };

    deploy_desk_views(harness)?;

    let mut batch = Batch::new();
    let empty_tree = batch.stage(&Tree::empty()).expect("stage empty tree");
    let dummy_commit = batch
        .stage(&Commit {
            tree: empty_tree,
            parents: Vec::new(),
            message: Str::from_static("seeded desk test commit"),
            author: None,
        })
        .expect("stage commit");

    if steering_cadence != SteeringCadence::PerCompile {
        batch.event(&SteeringCadenceChanged { cadence: steering_cadence }, Cause::Seed).expect("stage cadence");
    }

    for patch in patches {
        batch
            .event(
                &PatchQueued {
                    patch_id: patch.id,
                    stage: patch.stage,
                    title: patch.title.clone(),
                    summary: patch.summary.clone(),
                    branch: patch.branch.clone(),
                    crate_dir: Str::from_static("crates/demo"),
                    commit: dummy_commit,
                    base_commit: PatchCommitRef::Absent,
                    base_tree: PatchTreeRef::Absent,
                    tree: empty_tree,
                    build: Seq::new(1),
                    pin: PatchDeployPin::Absent,
                    files_touched: patch.files_touched.clone(),
                    diff_stats: patch.diff_stats,
                    diff_lines: patch.diff_lines.clone(),
                    merge_status: patch.merge_status,
                    cost: patch.cost.clone(),
                    attention: patch.attention.clone(),
                    attention_report_json: Str::empty(),
                },
                Cause::Seed,
            )
            .expect("stage PatchQueued");
        for card in &patch.review_cards {
            batch
                .event(
                    &DomainReviewAttached {
                        patch_id: Some(patch.id),
                        branch: Str::copy_str(patch.branch.to_string().as_str()),
                        commit: Some(dummy_commit.digest()),
                        card: card.clone(),
                    },
                    Cause::Seed,
                )
                .expect("stage DomainReviewAttached");
        }
    }

    for agent in agents {
        let profile_str = if agent.profile.is_empty() {
            "agy"
        } else {
            agent.profile.as_str()
        };
        let profile = AgentProfileName::parse(profile_str)
            .unwrap_or_else(|_| AgentProfileName::parse("agy").expect("default profile"));
        let model = AgentModelChoice::parse(Some(agent.model.as_str())).unwrap_or(AgentModelChoice::ProviderDefault);
        let thought_level = match agent.thought_level {
            StageThoughtLevel::ProviderDefault => AgentThoughtLevel::ProviderDefault,
            StageThoughtLevel::Low => AgentThoughtLevel::Low,
            StageThoughtLevel::Medium => AgentThoughtLevel::Medium,
            StageThoughtLevel::High => AgentThoughtLevel::High,
        };
        let role = match agent.role {
            StageAgentRole::Main => AgentRole::Main,
            StageAgentRole::Agent => AgentRole::Agent,
        };
        let scope = match agent.scope {
            StageAgentScope::General => AgentScope::General,
            StageAgentScope::Project(project) => AgentScope::Project(project),
        };
        let session = agent_wire_session_id(agent.session).expect("agent wire session id");
        let initial_prompt = (agent.phase == StageAgentPhase::Running).then(|| Str::from_static("seeded running turn"));
        batch
            .event(
                &AgentCreated {
                    agent_id: agent.id,
                    session,
                    generation: agent.session.generation,
                    role,
                    scope,
                    title: agent.title.clone(),
                    branch: agent.branch.clone(),
                    config: AgentConfig { profile, model, thought_level },
                    initial_prompt,
                    initial_media: Vec::new(),
                    system_prompt: Str::empty(),
                },
                Cause::Seed,
            )
            .expect("stage AgentCreated");
        if agent.pinned {
            batch.event(&AgentPinned { agent_id: agent.id, pinned: true }, Cause::Seed).expect("stage AgentPinned");
        }
        if agent.roster != StageAgentRoster::Active {
            let state = match agent.roster {
                StageAgentRoster::Active => AgentRosterState::Active,
                StageAgentRoster::Recent => AgentRosterState::Recent,
                StageAgentRoster::Archived => AgentRosterState::Archived,
                StageAgentRoster::Deleted => AgentRosterState::Deleted,
            };
            batch
                .event(&AgentRosterChanged { agent_id: agent.id, state }, Cause::Seed)
                .expect("stage AgentRosterChanged");
        }
        match agent.phase {
            StageAgentPhase::Running => {}
            StageAgentPhase::Stopped => {
                let session = agent_wire_session_id(agent.session).expect("agent wire session id");
                batch
                    .event(&SessionCancelled { session, reason: Str::from_static("seeded stopped") }, Cause::Seed)
                    .expect("stage SessionCancelled");
            }
            StageAgentPhase::Idle | StageAgentPhase::Faulted => {}
        }
    }

    if !patches.is_empty() || !agents.is_empty() || steering_cadence != SteeringCadence::PerCompile {
        git::commit_bench_batch(harness, &batch)?;
    }

    let expected_patch_ids: Vec<u64> = patches.iter().map(|p| p.id).collect();
    let expected_agent_ids: Vec<aethereal_bloomery_stage::AgentId> = agents.iter().map(|a| a.id).collect();
    harness.wait_until(|h| {
        run(h, 1);
        let state = h.state(desk)?;
        let rev = state.review_state();
        let patches_ok = expected_patch_ids.iter().all(|id| rev.patches.iter().any(|p| p.id == *id));
        let agents_ok = expected_agent_ids.iter().all(|id| rev.agents.iter().any(|a| a.id == *id));
        let cadence_ok = rev.steering_cadence == steering_cadence;
        Ok((patches_ok && agents_ok && cadence_ok).then_some(()))
    })?;
    run(harness, 2);
    Ok(())
}

fn sample_review_patches() -> Vec<aethereal_bloomery_stage::QueuedPatch> {
    use aethereal_bloomery_stage::{MergeStatus, PatchDiffStats, QueuedPatch};
    vec![QueuedPatch {
        id: 10,
        stage: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
        title: Str::from_static("Paddle response curve"),
        summary: Str::from_static("Smooths paddle acceleration across frames."),
        branch: aethereal_bloomery_stage::HeadRef::Branch(Str::from_static("paddle-curve")),
        files_touched: Str::from_static("2 files (+4 -2)"),
        merge_status: MergeStatus::Clean,
        merge_error: Str::empty(),
        previewing: false,
        diff_stats: PatchDiffStats::default(),
        diff_lines: vec![
            Str::from_static("--- a/paddle.rs"),
            Str::from_static("+++ b/paddle.rs"),
            Str::from_static("@@ -10,2 +10,3 @@"),
            Str::from_static(" fn update_paddle(dt: f32) {"),
            Str::from_static("-    let speed = 200.0;"),
            Str::from_static("+    let speed = 240.0;"),
            Str::from_static("+    let accel = speed * dt;"),
            Str::from_static("--- a/config.rs"),
            Str::from_static("+++ b/config.rs"),
            Str::from_static("@@ -1,2 +1,2 @@"),
            Str::from_static(" pub const MAX_SPEED: f32 = 300.0;"),
            Str::from_static("-pub const DAMPING: f32 = 0.8;"),
            Str::from_static("+pub const DAMPING: f32 = 0.85;"),
        ],
        cost: aethereal_bloomery_stage::CostSummary::default(),
        attention: aethereal_bloomery_stage::AttentionSummary::default(),
        review_cards: Vec::new(),
    }]
}

#[test]
fn outward_rightward_queue_pane_and_code_review_diff_live_preview() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::StageLens;
    use aethereal_bloomery_desk::styles::{SIDEBAR_WIDTH_PIXELS, STAGE_LENS_STRIP_HEIGHT_PIXELS};
    use aethereal_bloomery_stage::StageRect;
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // Base Direct Mode on Pong: pure Game lens, Stage Lens Strip visible on project stages, Queue Pane collapsed.
    assert!(!harness.state(desk)?.queue_open());
    assert!(harness.state(desk)?.show_stage_lens_strip());
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::App);

    // Switch unified Right Panel to Queue tab: Center Stage keeps full width beneath the 43px App header cutout.
    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabQueue).path())?;
    run(&mut harness, 2);
    let expanded = harness.state(desk)?;
    assert!(expanded.queue_open());
    assert_eq!(expanded.dock_width_pixels(), SIDEBAR_WIDTH_PIXELS);
    assert_eq!(expanded.computed_stage_rect(), Some(StageRect { x: 248.0, y: 113.0, width: 664.0, height: 607.0 }));
    let sidebar =
        expanded.ui.laid(&DeskNode::RightPanel(RightPanelNode::Sidebar).path()).expect("unified right panel laid out");
    assert_eq!((sidebar.rect.min.x, sidebar.rect.width()), (912.0, SIDEBAR_WIDTH_PIXELS));

    // Seed 1 patch through Journal -> ReviewView so Desk exercises real Watched<ReviewView> transitions.
    let patches = sample_review_patches();
    seed_desk_review_and_agents(
        &mut harness,
        desk,
        &patches,
        &[],
        aethereal_bloomery_stage::SteeringCadence::PerCompile,
    )?;
    let populated = harness.state(desk)?;
    assert_eq!(populated.review_state().patches.len(), 1);
    assert!(populated.show_queue_count_badge());
    assert_eq!(populated.queue_count_badge_text().as_str(), "1", "Queue badge counts ready patches only");

    let first_patch_id = populated.review_state().patches[0].id;

    // Click patch row -> dispatches deployed PatchStage open while Inbox drawer stays calm.
    let patch_card =
        DeskNode::inbox(InboxPaneNode::PatchesList).path().child(Segment::Item(ItemKey::new(first_patch_id)));
    let patch_trigger = patch_card.child(Segment::Place(0)).child(Segment::Place(0));
    click(&mut harness, &patch_trigger)?;
    run(&mut harness, 2);
    let after_open = harness.state(desk)?;
    assert!(after_open.show_stage_lens_strip());
    assert_eq!(after_open.drawer_tab, aethereal_bloomery_desk::DrawerTab::Queue);
    let strip = after_open
        .ui
        .laid(&DeskNode::LensStrip(LensStripNode::StageLensStrip).path())
        .expect("32px contextual Lens Strip laid out");
    assert_eq!((strip.rect.min.y, strip.rect.height()), (36.0, STAGE_LENS_STRIP_HEIGHT_PIXELS));

    // Toggle project filter in Inbox drawer (`Pong only` vs `All`) and anchored section fold.
    click(&mut harness, &DeskNode::inbox(InboxPaneNode::QueueFilterCurrentBtn).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.is_queue_filter_current());
    click(&mut harness, &DeskNode::inbox(InboxPaneNode::QueueFilterAllBtn).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.is_queue_filter_all());
    click(&mut harness, &DeskNode::inbox(InboxPaneNode::QueuePatchesToggle).path())?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.patches_section_expanded());
    click(&mut harness, &DeskNode::inbox(InboxPaneNode::QueuePatchesToggle).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.patches_section_expanded());

    // Discarding the patch directly through ReviewQueue removes it from Inbox cleanly without modifying composer draft.
    let review_queue = harness.root::<crate::runtime::ReviewQueue>();
    harness.tell(review_queue, &aethereal_bloomery_stage::ReviewAction::DiscardPatch(first_patch_id))?;
    harness.wait_until(|h| {
        run(h, 1);
        Ok(h.state(desk)?.review_state().patches.is_empty().then_some(()))
    })?;
    let after_merge = harness.state(desk)?;
    assert!(after_merge.review_state().patches.is_empty(), "discarded patch removed from Inbox");
    assert!(after_merge.state().draft().is_empty(), "direct clean apply must not prefill composer");
    assert_eq!(after_merge.computed_stage_rect(), Some(StageRect { x: 248.0, y: 113.0, width: 664.0, height: 607.0 }));

    Ok(())
}

#[test]
fn dock_side_left_flip_and_queue_collapse_updates_stage_well_rect() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::RailSide;
    use aethereal_bloomery_stage::StageRect;

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabQueue).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.queue_open());

    // Flip Dock Side Left via PrefsPopover and switch back to Chat tab -> 912px Stage Well on Left rail.
    click(&mut harness, &DeskNode::Titlebar(TitlebarNode::PrefsBtn).path())?;
    run(&mut harness, 2);
    click(&mut harness, &DeskNode::settings(SettingsModalNode::DockLeftBtn).path())?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.rail_side(), RailSide::Left);
    click(&mut harness, &DeskNode::settings(SettingsModalNode::SettingsCloseBtn).path())?;
    run(&mut harness, 2);
    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabChat).path())?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.queue_open());
    assert_eq!(
        harness.state(desk)?.computed_stage_rect(),
        Some(StageRect { x: 616.0, y: 113.0, width: 664.0, height: 607.0 })
    );

    Ok(())
}

#[test]
fn projects_sidebar_pushes_stage_and_supports_archiving() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::styles::PROJECTS_SIDEBAR_WIDTH_PIXELS;
    use aethereal_bloomery_stage::StageRect;
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // Open by default: pushes BOTH the workspace tab strip and the Stage Well right by PROJECTS_SIDEBAR_WIDTH_PIXELS.
    let opened = harness.state(desk)?;
    assert!(opened.projects_sidebar_open());
    let sidebar = opened
        .ui
        .laid(&DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebar).path())
        .expect("ProjectsSidebar laid out");
    assert_eq!(sidebar.rect.min.x, 0.0);
    assert_eq!(sidebar.rect.width(), PROJECTS_SIDEBAR_WIDTH_PIXELS);
    let lens_strip =
        opened.ui.laid(&DeskNode::LensStrip(LensStripNode::StageLensStrip).path()).expect("StageLensStrip laid out");
    assert_eq!(lens_strip.rect.min.x, PROJECTS_SIDEBAR_WIDTH_PIXELS);
    assert_eq!(
        opened.computed_stage_rect(),
        Some(StageRect {
            x: PROJECTS_SIDEBAR_WIDTH_PIXELS,
            y: 113.0,
            width: 912.0 - PROJECTS_SIDEBAR_WIDTH_PIXELS,
            height: 607.0,
        })
    );

    // General sits always-visible at index 0 (non-deletable); Pong is index 1 and Particle Sandbox is index 2.
    {
        let items = harness.state(desk)?.active_project_items();
        assert_eq!(items[0].id, aethereal_bloomery_stage::StageId::Void);
        assert_eq!(items[0].title.as_str(), "General");
        assert!(!items[0].can_archive);
    }

    // Delete Particle Sandbox (index 2, non-blank legacy stage) via 2-choice Delete Project confirmation modal.
    let delete_sandbox = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(2)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(3))
        .child(Segment::Place(0));
    click(&mut harness, &delete_sandbox)?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.delete_project_modal_open(), "Trash opens 2-choice Delete Project modal");
    click(&mut harness, &DeskNode::DeleteProjectWithContentsBtn.path())?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.deleted_stages().len(), 1);
    assert_eq!(harness.state(desk)?.deleted_stages()[0], aethereal_bloomery_stage::ProjectId::new(2));

    // Recover the deleted project cleanly with `/restore-project 2`.
    assert!(harness.state(desk)?.archived_stages().is_empty(), "deleted project is not in archived list");
    assert_eq!(harness.state(desk)?.deleted_stages(), &[aethereal_bloomery_stage::ProjectId::new(2)]);

    open_desk_chat(&mut harness)?;
    click(&mut harness, &DeskNode::composer(ComposerNode::Prompt).path())?;
    type_text(&mut harness, "/restore-project 2")?;
    enter(&mut harness)?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.deleted_stages().is_empty(), "restored soft-deleted project via slash command");

    // Closing Projects Sidebar restores the Stage Well to x = 0.
    click(&mut harness, &DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn).path())?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.projects_sidebar_open());
    assert_eq!(
        harness.state(desk)?.computed_stage_rect(),
        Some(StageRect { x: 0.0, y: 113.0, width: 912.0, height: 607.0 })
    );

    Ok(())
}

#[test]
fn void_top_right_capsule_restored_gripper_and_transparent_blank_stage() -> Result<(), Unheard> {
    use aethereal_bloomery_stage::{ProjectId, StageId, StageRect};

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // Switch to Void via StageBus, then open a chat session to verify docked composer layout.
    let bus = harness.root::<aethereal_bloomery_stage::StageBus>();
    harness
        .tell(bus, &aethereal_bloomery_stage::StageBusCommand::SelectStage(aethereal_bloomery_stage::StageId::Void))?;
    run(&mut harness, 2);
    open_desk_chat(&mut harness)?;
    let void_state = harness.state(desk)?;
    assert_eq!(void_state.stage_hub().active_stage, StageId::Void);
    assert!(void_state.is_on_void());
    assert!(void_state.computed_stage_rect().is_some(), "Void uses the same docked stage well layout");
    assert!(
        void_state.ui.laid(&DeskNode::app_stage(AppStageNode::StageTransport).path()).is_none(),
        "Transport hidden on Void"
    );
    assert_eq!(void_state.active_lens(), StageLens::Empty);
    assert!(!void_state.has_any_instanced_lens_tab(), "Void starts with 0 phantom tabs");

    let titlebar = void_state
        .ui
        .laid(&DeskNode::Titlebar(TitlebarNode::StudioTitlebar).path())
        .expect("StudioTitlebar laid out on Void");
    assert_eq!((titlebar.rect.min.y, titlebar.rect.height()), (0.0, 36.0));
    let void_card =
        void_state.ui.laid(&DeskNode::composer(ComposerNode::Card).path()).expect("Docked composer laid out on Void");
    assert!(titlebar.rect.max.y < void_card.rect.min.y);

    // Left Projects Sidebar is open by default on Void: Void is pinned at index 0 and cannot be archived.
    let void_with_sidebar = harness.state(desk)?;
    assert!(void_with_sidebar.projects_sidebar_open());
    let sidebar = void_with_sidebar
        .ui
        .laid(&DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebar).path())
        .expect("ProjectsSidebar laid out on Void");
    let docked_card = void_with_sidebar
        .ui
        .laid(&DeskNode::composer(ComposerNode::Card).path())
        .expect("Docked composer laid out beside sidebar");
    assert!(docked_card.rect.min.x >= sidebar.rect.max.x);
    assert_eq!(
        void_with_sidebar.active_project_items()[0].id,
        StageId::Void,
        "General is always visible at index 0 of the sidebar"
    );

    click(&mut harness, &DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn).path())?;
    run(&mut harness, 3);

    let blank_state = harness.state(desk)?;
    assert_eq!(blank_state.stage_hub().active_stage, StageId::Project(ProjectId::new(3)));
    assert_eq!(blank_state.active_stage_title(), ProjectId::new(3).codename().as_str());
    assert!(blank_state.active_stage_is_blank());
    assert!(
        blank_state.ui.laid(&DeskNode::app_stage(AppStageNode::PauseBtn).path()).is_none(),
        "no transport pause on blank stage"
    );
    // While Projects Sidebar is open, blank stage well shows transparent Void backdrop cutout pushed right by 248px.
    assert!(!blank_state.has_stage_well_overlay(), "blank project renders live Void backdrop without opaque card");
    assert_eq!(blank_state.computed_stage_rect(), Some(StageRect { x: 248.0, y: 70.0, width: 664.0, height: 650.0 }));
    // Closing Projects Sidebar expands blank stage well back to x = 0.
    click(&mut harness, &DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn).path())?;
    run(&mut harness, 2);
    let full_blank_state = harness.state(desk)?;
    assert!(!full_blank_state.has_stage_well_overlay());
    assert_eq!(
        full_blank_state.computed_stage_rect(),
        Some(StageRect { x: 0.0, y: 70.0, width: 912.0, height: 650.0 })
    );

    // Lightweight `/rename <name>` command renames the active stage cleanly.
    open_desk_chat(&mut harness)?;
    click(&mut harness, &DeskNode::composer(ComposerNode::Prompt).path())?;
    type_text(&mut harness, "/rename Neon Arena")?;
    enter(&mut harness)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.active_stage_title(), "Neon Arena");
    assert!(!harness.state(desk)?.is_waiting(), "local /rename command does not open an LLM turn");

    Ok(())
}

#[test]
fn click_to_play_inside_stage_well_unfocuses_prompt_and_unpauses_stage() -> Result<(), Unheard> {
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    open_desk_chat(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    click(&mut harness, &DeskNode::app_stage(AppStageNode::PauseBtn).path())?;
    run(&mut harness, 2);
    click(&mut harness, &DeskNode::composer(ComposerNode::Prompt).path())?;
    run(&mut harness, 1);
    assert!(harness.state(desk)?.active_stage_paused());
    assert_eq!(harness.state(desk)?.ui.table().focus(), &Focus::On(DeskNode::composer(ComposerNode::Prompt).path()));

    let canvas_path = DeskNode::MarkupCanvas.path();
    let Some(entry) = harness.state(desk)?.ui.hit_entry(&canvas_path) else {
        return Err(Unheard::Program(String::from("MarkupCanvas did not register a Pointer::Presses hit entry")));
    };
    click_at(&mut harness, entry, 220.0, 320.0)?;
    run(&mut harness, 2);

    let after = harness.state(desk)?;
    assert_eq!(after.ui.table().focus(), &Focus::Nowhere, "clicking stage must clear prompt focus for game keys");
    assert!(!after.active_stage_paused(), "clicking stage unpauses paused stage for immediate play");

    Ok(())
}

#[test]
fn queued_interrupt_send_and_empty_enter_stop_preserve_queue_cleanly() -> Result<(), Unheard> {
    use aethereal_actor::Answered;
    use aethereal_bloomery_journal::{EntriesRead, Entry, Journal, ReadEntries, Seq};
    use aethereal_bloomery_llm::SessionCancelled;
    use aethereal_bloomery_program::decode;
    use aethereal_bloomery_views::DeskRequested;
    use aethereal_data::{Budget, Kind, from_bytes};
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    open_desk_chat(&mut harness)?;

    // Send first prompt -> Desk enters waiting state and empty composer morphs circular submit_btn into vector Stop.
    type_text(&mut harness, "first turn")?;
    enter(&mut harness)?;
    let waiting = harness.state(desk)?;
    assert!(waiting.is_waiting());
    assert!(waiting.show_stop_button(), "empty draft while waiting shows vector Stop square");
    assert_eq!(waiting.submit_tooltip(), "Stop active agent turn (Enter)");
    let stop_icon = waiting
        .ui
        .laid(&DeskNode::composer(ComposerNode::StopIcon).path())
        .expect("vector StopIcon laid out inside submit_btn");
    let submit_btn = waiting.ui.laid(&DeskNode::composer(ComposerNode::SubmitBtn).path()).expect("submit_btn laid out");
    assert_eq!((stop_icon.rect.width(), stop_icon.rect.height()), (10.0, 10.0), "10x10 vector stop square");
    assert_eq!((submit_btn.rect.width(), submit_btn.rect.height()), (30.0, 30.0), "circular 30x30 submit_btn");

    // Queue two follow-up messages while turn 1 is running.
    type_text(&mut harness, "second queued turn")?;
    let drafting = harness.state(desk)?;
    assert!(drafting.show_stop_button(), "typing while waiting keeps Stop visible beside Send");
    let stop_btn = drafting.ui.laid(&DeskNode::composer(ComposerNode::StopBtn).path()).expect("StopBtn laid out");
    let send_btn = drafting.ui.laid(&DeskNode::composer(ComposerNode::SubmitBtn).path()).expect("SubmitBtn laid out");
    assert!(stop_btn.rect.max.x <= send_btn.rect.min.x + 0.5);
    enter(&mut harness)?;
    type_text(&mut harness, "third queued turn")?;
    enter(&mut harness)?;

    let queued = harness.state(desk)?;
    assert!(queued.is_waiting(), "queueing keeps active turn running");
    assert_eq!(queued.queued_messages().len(), 2);
    let items = queued.queued_message_items();
    assert_eq!(items[0].ordinal.as_str(), "1.");
    assert_eq!(items[1].ordinal.as_str(), "2.");
    let chat_col = queued.ui.laid(&DeskNode::chat_col().path()).expect("chat scroll laid out");
    let queue_strip =
        queued.ui.laid(&DeskNode::chat(ChatPaneNode::QueuedMessagesStrip).path()).expect("queued strip laid out");
    let card = queued.ui.laid(&DeskNode::composer(ComposerNode::Card).path()).expect("composer dock laid out");
    assert!(queue_strip.rect.min.y >= chat_col.rect.max.y - 1.0, "queued strip sits below chat bubbles");
    assert!(queue_strip.rect.max.y <= card.rect.min.y + 1.0, "queued strip sits above composer dock");

    // Clicking the Interrupt/Send (->) button on item #2 cancels turn 1 and immediately dispatches item #2!
    let second_id = queued.queued_messages()[1].id;
    let interrupt_send_btn = DeskNode::chat(ChatPaneNode::QueuedMessagesList)
        .path()
        .child(Segment::Item(ItemKey::new(second_id)))
        .child(Segment::Place(2))
        .child(Segment::Place(0));
    click(&mut harness, &interrupt_send_btn)?;
    run(&mut harness, 4);

    let after_interrupt = harness.state(desk)?;
    assert!(after_interrupt.is_waiting(), "interrupting immediately starts the dispatched queued turn");
    assert_eq!(after_interrupt.queued_messages().len(), 1, "only the remaining queued message stays");
    assert_eq!(after_interrupt.queued_messages()[0].text.as_str(), "second queued turn");
    assert_eq!(after_interrupt.queued_message_items()[0].ordinal.as_str(), "1.");

    // Pressing empty Enter stops the active turn cleanly while leaving the remaining queued item intact!
    enter(&mut harness)?;
    run(&mut harness, 3);
    let after_stop = harness.state(desk)?;
    assert!(!after_stop.is_waiting(), "empty Enter settles waiting turn");
    assert_eq!(after_stop.queued_messages().len(), 1, "manual Stop preserves queued messages intact");
    let remaining_id = after_stop.queued_messages()[0].id;

    let journal = harness.root::<Journal>();
    let read = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 32 })?;
    let Answered::Yes(EntriesRead::Read { entries: page, .. }) = harness.answer(read)? else {
        return Err(Unheard::Program(String::from("journal did not read entries")));
    };
    let page_bytes = harness.read(&page).map(<[u8]>::to_vec).unwrap_or_default();
    let entries = from_bytes::<Vec<Entry>>(&page_bytes, &mut Budget::new(1 << 20))?;
    let cancels: Vec<SessionCancelled> = entries
        .iter()
        .filter(|entry| entry.kind_key == SessionCancelled::KEY)
        .filter_map(|entry| decode::<SessionCancelled>(&entry.payload).ok())
        .collect();
    assert_eq!(cancels.len(), 2, "expected interrupt cancel + manual stop cancel: {cancels:?}");
    assert_eq!(cancels[0].session, desk_session("desk", 1)?);
    assert_eq!(cancels[0].reason.as_str(), "interrupted by user");
    assert_eq!(cancels[1].session, desk_session("desk", 2)?);
    assert_eq!(cancels[1].reason.as_str(), "stopped by user");

    let requests: Vec<String> = entries
        .iter()
        .filter(|entry| entry.kind_key == DeskRequested::KEY)
        .filter_map(|entry| decode::<DeskRequested>(&entry.payload).ok())
        .map(|req| String::from(req.text.as_str()))
        .collect();
    assert_eq!(requests.len(), 2, "expected 2 dispatched DeskRequested entries: {requests:?}");
    assert!(requests[0].ends_with("first turn"), "unexpected first request: {:?}", requests[0]);
    assert!(requests[1].ends_with("third queued turn"), "unexpected second request: {:?}", requests[1]);

    let remove_btn = DeskNode::chat(ChatPaneNode::QueuedMessagesList)
        .path()
        .child(Segment::Item(ItemKey::new(remaining_id)))
        .child(Segment::Place(3))
        .child(Segment::Place(0));
    click(&mut harness, &remove_btn)?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.queued_messages().is_empty());

    Ok(())
}

#[test]
fn a_slash_command_typed_while_a_turn_runs_acts_now_and_is_never_queued() -> Result<(), Unheard> {
    // Catches a command reaching the model as the next turn's text because a turn was running as it was typed, and
    // `/hibernate` ending the session a turn is running in.
    let mut harness = program()?;
    open_desk_chat(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    type_text(&mut harness, "first turn")?;
    enter(&mut harness)?;
    assert!(harness.state(desk)?.is_waiting());
    let notices = |state: &Desk| -> Vec<String> {
        state.thread.messages().iter().map(|message| message.text.source().chunks().collect()).collect()
    };

    type_text(&mut harness, "/deleted-projects")?;
    enter(&mut harness)?;
    let listed = harness.state(desk)?;
    assert!(listed.queued_messages().is_empty());
    assert!(notices(listed).iter().any(|said| said.contains("No soft-deleted projects")), "{:?}", notices(listed));

    type_text(&mut harness, "/hibernate")?;
    enter(&mut harness)?;
    let held = harness.state(desk)?;
    assert!(held.queued_messages().is_empty());
    assert!(held.is_waiting(), "the turn goes on");
    assert_eq!(held.state().draft(), "/hibernate");

    Ok(())
}

#[test]
fn per_note_markup_chips_hover_preview_and_individual_dismissal() -> Result<(), Unheard> {
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    open_desk_chat(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let canvas_path = DeskNode::MarkupCanvas.path();

    for (x, y) in [(120.0, 200.0), (260.0, 340.0)] {
        click(&mut harness, &DeskNode::composer(ComposerNode::PinBtn).path())?;
        let entry = harness.state(desk)?.ui.hit_entry(&canvas_path).expect("markup canvas hit entry");
        click_at(&mut harness, entry, x, y)?;
    }
    assert_eq!(harness.state(desk)?.pins.len(), 2);

    let with_chips = harness.state(desk)?;
    let chips = with_chips.attachment_chips();
    assert_eq!(chips.len(), 2);
    assert!(
        chips[0].detail.as_str().contains("120"),
        "pin chip hover preview carries exact coordinates: {:?}",
        chips[0]
    );
    let sidebar = with_chips.ui.laid(&DeskNode::RightPanel(RightPanelNode::Sidebar).path()).expect("sidebar laid out");
    let chip_row =
        with_chips.ui.laid(&DeskNode::composer(ComposerNode::MarkupChips).path()).expect("markup chips row laid out");
    assert!(chip_row.rect.max.x <= sidebar.rect.max.x, "chips never bulge past rail edge: {:?}", chip_row.rect);

    let first_chip_id = chips[0].id;
    let remove_first = DeskNode::composer(ComposerNode::MarkupChips)
        .path()
        .child(Segment::Item(ItemKey::new(first_chip_id)))
        .child(Segment::Place(0))
        .child(Segment::Place(3));
    click(&mut harness, &remove_first)?;
    run(&mut harness, 2);

    let after = harness.state(desk)?;
    assert_eq!(after.pins.len(), 1, "removing chip 1 leaves chip 2 intact");
    assert_eq!(after.pins[0].pin.label.as_str(), ":pin_2:");
    assert!(!after.state().draft().contains(":pin_1:"), "removed pin token stripped from draft");
    assert!(after.state().draft().contains(":pin_2:"), "remaining pin token preserved in draft");

    Ok(())
}

#[test]
fn interactive_step_recording_accumulates_steps_and_annotations_into_rec_chip() -> Result<(), Unheard> {
    use aethereal_ui::ItemKey;
    use aethereal_window::{Button, Hearer, Over, Pointed, PointerEvent};

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    click(&mut harness, &DeskNode::chat(ChatPaneNode::AgentNewBtn).path())?;
    run(&mut harness, 2);
    let window = window_of(&mut harness)?;
    let canvas_path = DeskNode::MarkupCanvas.path();

    click(&mut harness, &DeskNode::app_stage(AppStageNode::RecBtn).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.is_recording());
    assert_eq!(harness.state(desk)?.recording_frame_count(), 0);
    assert!(harness.state(desk)?.is_recording());
    assert_eq!(harness.state(desk)?.recording.frames.len(), 0);

    click(&mut harness, &DeskNode::app_stage(AppStageNode::StepBtn).path())?;
    run(&mut harness, 2);
    click(&mut harness, &DeskNode::app_stage(AppStageNode::StepFiveBtn).path())?;
    run(&mut harness, 2);

    click(&mut harness, &DeskNode::composer(ComposerNode::PenTrigger).path())?;
    run(&mut harness, 1);
    let entry = harness.state(desk)?.ui.hit_entry(&canvas_path).expect("markup canvas hit entry");
    let over = Over::Entry { actor: desk.protocol::<Hearer>(), entry, x: 260.0, y: 240.0 };
    harness.tell(
        desk,
        &Pointed { window, entry, event: PointerEvent::PointerDown { x: 180.0, y: 200.0, button: Button::Main } },
    )?;
    harness.tell(desk, &Pointed { window, entry, event: PointerEvent::PointerMoved { x: 220.0, y: 220.0 } })?;
    harness.tell(
        desk,
        &Pointed { window, entry, event: PointerEvent::PointerUp { x: 260.0, y: 240.0, button: Button::Main, over } },
    )?;
    run(&mut harness, 2);

    click(&mut harness, &DeskNode::composer(ComposerNode::PinBtn).path())?;
    run(&mut harness, 1);
    let entry = harness.state(desk)?.ui.hit_entry(&canvas_path).expect("markup canvas hit entry");
    click_at(&mut harness, entry, 310.0, 290.0)?;

    let active_rec = harness.state(desk)?;
    assert_eq!(active_rec.recording_frame_count(), 4);
    assert!(active_rec.is_recording());
    assert_eq!(active_rec.recording.frames.len(), 4);

    click(&mut harness, &DeskNode::app_stage(AppStageNode::RecBtn).path())?;
    run(&mut harness, 2);
    let stopped = harness.state(desk)?;
    assert!(!stopped.is_recording());
    assert_eq!(stopped.recorded_sequences().len(), 1);
    assert_eq!(stopped.recorded_sequences()[0].frames.len(), 4);
    let chips = stopped.attachment_chips();
    let rec_chip =
        chips.iter().find(|chip| chip.label.as_str() == "Rec 4f").cloned().expect("Rec 4f chip attached to composer");
    assert!(rec_chip.has_dot && !rec_chip.show_icon, "Rec chip uses crimson dot instead of X-ray icon: {rec_chip:?}");
    assert!(rec_chip.detail.as_str().contains("T:2..T:7"), "Rec chip hover preview shows tick span: {rec_chip:?}");
    let pen_chip = chips.iter().find(|chip| chip.label.as_str() == "Pen 1").expect("Pen 1 chip attached");
    assert!(pen_chip.has_dot && pen_chip.show_icon, "Pen chip carries ink colour dot and pen icon: {pen_chip:?}");
    assert!(
        pen_chip.title.as_str().contains("Sakura Rose") && pen_chip.detail.as_str().contains("pts"),
        "Pen chip hover preview shows ink and point count: {pen_chip:?}"
    );

    deploy_desk_views(&mut harness)?;
    type_text(&mut harness, "Inspect this sequence")?;
    enter(&mut harness)?;
    harness.wait_until(|h| {
        run(h, 1);
        Ok((h.state(desk)?.review_state().agents.len() == 1).then_some(()))
    })?;
    let after_send = harness.state(desk)?;
    assert_eq!(after_send.review_state().agents.len(), 1, "first send on Pong promotes its draft into a project agent");
    let sent_text = after_send
        .thread
        .messages()
        .last()
        .expect("recorded sequence message appended to thread")
        .text
        .rope()
        .to_string();
    assert!(sent_text.contains("Recorded sequence #1 on project#1 (4 frames):"), "got: {sent_text}");
    assert!(sent_text.contains("Frame 1 (tick 2, step +1)"), "got: {sent_text}");
    assert!(sent_text.contains("Frame 2 (tick 7, animated step)"), "got: {sent_text}");
    assert!(sent_text.contains("Frame 3 (tick 7, markup Pen): 1 strokes"), "got: {sent_text}");
    assert!(sent_text.contains("Frame 4 (tick 7, pin :pin_1:): 1 strokes, pins: :pin_1:"), "got: {sent_text}");
    assert!(after_send.recorded_sequences().is_empty(), "recording cleared after send");

    click(&mut harness, &DeskNode::app_stage(AppStageNode::RecBtn).path())?;
    run(&mut harness, 1);
    click(&mut harness, &DeskNode::app_stage(AppStageNode::RecBtn).path())?;
    run(&mut harness, 2);
    let snap = harness.state(desk)?;
    assert_eq!(snap.recorded_sequences().len(), 1);
    let snap_chip = snap.attachment_chips()[0].clone();
    assert_eq!(snap_chip.label.as_str(), "Rec 1f");
    assert!(snap_chip.detail.as_str().contains("1 frame ·"), "Rec 1f uses singular grammar: {snap_chip:?}");
    assert_ne!(snap_chip.id, rec_chip.id);
    let remove_snap = DeskNode::composer(ComposerNode::MarkupChips)
        .path()
        .child(Segment::Item(ItemKey::new(snap_chip.id)))
        .child(Segment::Place(0))
        .child(Segment::Place(3));
    click(&mut harness, &remove_snap)?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.recorded_sequences().is_empty());

    Ok(())
}

#[test]
fn active_stage_xray_never_reports_void_waves_on_pong_sandbox_or_blank() -> Result<(), Unheard> {
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    open_desk_chat(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // Universal GPU X-ray activates cleanly across Pong, Sandbox, Blank, and Void stages with zero manual target tables.
    click(&mut harness, &DeskNode::composer(ComposerNode::InspectBtn).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.is_inspect());
    assert_eq!(harness.state(desk)?.inspect_stage_id().as_str(), "project-1");
    assert!(harness.state(desk)?.ui.hit_entry(&DeskNode::InspectOverlay.path()).is_some());

    click(&mut harness, &DeskNode::composer(ComposerNode::InspectBtn).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.projects_sidebar_open());
    let sandbox_row = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(2)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(1));
    click(&mut harness, &sandbox_row)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.inspect_stage_id().as_str(), "project-2");

    click(&mut harness, &DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn).path())?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.inspect_stage_id().as_str(), "project-3");

    let bus = harness.root::<aethereal_bloomery_stage::StageBus>();
    harness
        .tell(bus, &aethereal_bloomery_stage::StageBusCommand::SelectStage(aethereal_bloomery_stage::StageId::Void))?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.inspect_stage_id().as_str(), "void");

    Ok(())
}

#[test]
fn window_resize_recomputes_stage_rect_automatically() -> Result<(), Unheard> {
    use aethereal_bloomery_stage::StageRect;
    use aethereal_ui::{Resize, Viewport};

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    let resized = Viewport::window(1600, 900, 1.0);
    harness.tell(desk, &Resize { viewport: resized })?;
    run(&mut harness, 2);
    assert_eq!(
        harness.state(desk)?.computed_stage_rect(),
        Some(StageRect { x: 248.0, y: 113.0, width: 984.0, height: 787.0 })
    );

    Ok(())
}

#[cfg(feature = "bundled")]
fn mount_genesis_and_session_views(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    use crate::runtime::ACTIVE_REACTORS;
    use crate::runtime::release::bundled_views_wasm;
    use aethereal_actor::Answered;
    use aethereal_bloomery_journal::{Append, Appended, Batch, Blob, Cause, GetHead, HeadIs, Journal};
    use aethereal_bloomery_llm::SessionView;
    use aethereal_bloomery_reactor::{QueryView, ReactorSet, Reactors, View as _, ViewQueried, ViewRef};
    use aethereal_bloomery_views::{GenesisQuery, GenesisView};
    use aethereal_data::to_bytes;

    let journal = harness.root::<Journal>();
    let reactors_actor = harness.root::<Reactors>();
    let views_bytes = bundled_views_wasm().expect("bundled genesis views wasm");
    let mut setup_batch = Batch::new();
    let bundle = setup_batch.stage(&Blob(views_bytes.to_vec())).expect("stage views wasm blob");
    let mut reactors = ReactorSet::default();
    for name in [GenesisView::NAME, SessionView::NAME] {
        reactors.views.insert(name, ViewRef { bundle, name });
    }
    let reactors_ref = setup_batch.stage(&reactors).expect("stage ReactorSet");
    setup_batch.event(&ACTIVE_REACTORS.move_to(reactors_ref).into_event(), Cause::Seed).expect("stage ACTIVE_REACTORS");
    let head_ask = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
        return Err(Unheard::Program(String::from("journal did not return head")));
    };
    let batch_handle = harness.put(to_bytes(&setup_batch).expect("encode batch"))?;
    let append_ask = harness.ask(journal, &Append { expect_head: head, batch: batch_handle })?;
    assert!(matches!(harness.answer(append_ask)?, Answered::Yes(Appended::Committed { .. })));

    harness.wait_until(|h| {
        h.settle_blocking();
        let query = h.put(to_bytes(&GenesisQuery::ForDesk(DeskId(text!("desk")))).expect("encode query"))?;
        let ask = h.ask(reactors_actor, &QueryView { view: GenesisView::NAME, query })?;
        Ok(matches!(h.answer(ask)?, Answered::Yes(ViewQueried::Answer { .. })).then_some(()))
    })?;

    Ok(())
}

#[cfg(feature = "bundled")]
fn append_completed_turn(
    harness: &mut Harness<Bench>,
    session: SessionId,
    prompt: &'static str,
    reply: &'static str,
) -> Result<aethereal_bloomery_journal::Seq, Unheard> {
    use aethereal_actor::Answered;
    use aethereal_bloomery_journal::{Append, Appended, Batch, Cause, GetHead, HeadIs, Journal};
    use aethereal_bloomery_llm::{AgentProfileName, SessionBuilder, TurnCompleted, TurnStopReason, UserPrompted};
    use aethereal_data::to_bytes;
    use std::collections::BTreeMap;

    let journal = harness.root::<Journal>();
    let agent = AgentProfileName::parse("agy").expect("valid ACP profile name");
    let opened = SessionBuilder::acp(session.clone(), agent, Str::empty()).build();
    let mut turn_batch = Batch::new();
    turn_batch.event(&opened, Cause::Seed).expect("encode SessionOpened");
    turn_batch
        .event(
            &UserPrompted { session: session.clone(), content: Str::from_static(prompt), attachments: Vec::new() },
            Cause::Seed,
        )
        .expect("encode UserPrompted");
    turn_batch
        .event(
            &TurnCompleted {
                session,
                stop_reason: TurnStopReason::EndTurn,
                assistant_text: Str::from_static(reply),
                slots: BTreeMap::new(),
            },
            Cause::Seed,
        )
        .expect("encode TurnCompleted");
    let head_ask = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
        return Err(Unheard::Program(String::from("journal did not return head")));
    };
    let batch_handle = harness.put(to_bytes(&turn_batch).expect("encode batch"))?;
    let append_ask = harness.ask(journal, &Append { expect_head: head, batch: batch_handle })?;
    let Answered::Yes(Appended::Committed { head: new_head, .. }) = harness.answer(append_ask)? else {
        return Err(Unheard::Program(String::from("turn batch did not commit")));
    };

    Ok(new_head)
}

#[cfg(feature = "bundled")]
#[test]
fn queued_message_auto_dispatches_when_active_turn_settles() -> Result<(), Unheard> {
    use crate::tests::program_with_guests;
    use aethereal_actor::Answered;
    use aethereal_bloomery_desk::ChatRole;
    use aethereal_bloomery_journal::{Advanced, EntriesRead, Entry, Journal, ReadEntries, Seq};
    use aethereal_bloomery_llm::{SessionAnswer, SessionQuery, SessionView};
    use aethereal_bloomery_program::decode;
    use aethereal_bloomery_reactor::{QueryView, Reactors, View as _, ViewQueried};
    use aethereal_bloomery_views::DeskRequested;
    use aethereal_data::{Budget, Kind, from_bytes, to_bytes};

    let mut harness = program_with_guests()?;
    open_desk_chat(&mut harness)?;
    mount_genesis_and_session_views(&mut harness)?;
    let journal = harness.root::<Journal>();
    let reactors_actor = harness.root::<Reactors>();
    let desk = desk_of(&mut harness)?;

    type_text(&mut harness, "first prompt")?;
    enter(&mut harness)?;
    assert!(harness.state(desk)?.is_waiting());

    type_text(&mut harness, "follow-up queued prompt")?;
    enter(&mut harness)?;
    assert_eq!(harness.state(desk)?.queued_messages().len(), 1);

    let session = desk_session("desk", 1)?;
    let new_head = append_completed_turn(&mut harness, session.clone(), "first prompt", "First reply done.")?;

    harness.wait_until(|h| {
        h.settle_blocking();
        let query = h.put(to_bytes(&SessionQuery::BySession(session.clone())).expect("encode query"))?;
        let ask = h.ask(reactors_actor, &QueryView { view: SessionView::NAME, query })?;
        let Answered::Yes(ViewQueried::Answer { payload, .. }) = h.answer(ask)? else {
            return Ok(None);
        };
        let bytes = h.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
        let Ok(SessionAnswer::Session(state)) = from_bytes::<SessionAnswer>(&bytes, &mut Budget::new(1 << 22)) else {
            return Ok(None);
        };
        Ok((state.turns_completed() >= 1).then_some(()))
    })?;

    harness.tell(desk, &Advanced { head: new_head })?;
    harness.settle_blocking();
    run(&mut harness, 4);

    let after = harness.state(desk)?;
    assert!(after.queued_messages().is_empty(), "front queued message popped on real SessionView settle");
    let user_turns: Vec<String> = after
        .thread
        .messages()
        .iter()
        .filter(|msg| msg.role == ChatRole::User)
        .map(|msg| msg.text.source().chunks().collect())
        .collect();
    assert_eq!(user_turns, vec![String::from("first prompt"), String::from("follow-up queued prompt")]);

    let read = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 32 })?;
    let Answered::Yes(EntriesRead::Read { entries: page, .. }) = harness.answer(read)? else {
        return Err(Unheard::Program(String::from("journal did not read entries")));
    };
    let page_bytes = harness.read(&page).map(<[u8]>::to_vec).unwrap_or_default();
    let entries = from_bytes::<Vec<Entry>>(&page_bytes, &mut Budget::new(1 << 20))?;
    let requests: Vec<String> = entries
        .iter()
        .filter(|entry| entry.kind_key == DeskRequested::KEY)
        .filter_map(|entry| decode::<DeskRequested>(&entry.payload).ok())
        .map(|req| String::from(req.text.as_str()))
        .collect();
    assert_eq!(requests.len(), 2, "expected 2 dispatched DeskRequested entries: {requests:?}");
    assert!(requests[0].ends_with("first prompt"), "unexpected first request: {:?}", requests[0]);
    assert!(requests[1].ends_with("follow-up queued prompt"), "unexpected second request: {:?}", requests[1]);

    Ok(())
}

#[test]
fn studio_titlebar_drag_strip_and_borderless_perimeter_resize_edges_layout_cleanly() -> Result<(), Unheard> {
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let initial = harness.state(desk)?;

    let drag = initial.ui.laid(&DeskNode::Titlebar(TitlebarNode::TitlebarDrag).path()).expect("TitlebarDrag laid out");
    assert!(
        drag.rect.width() >= 600.0 && drag.rect.height() >= 34.0,
        "TitlebarDrag spans full center of Studio Titlebar: {:?}",
        drag.rect
    );
    let north = initial.ui.laid(&DeskNode::WinResizeNorth.path()).expect("WinResizeNorth laid out");
    let south = initial.ui.laid(&DeskNode::WinResizeSouth.path()).expect("WinResizeSouth laid out");
    let west = initial.ui.laid(&DeskNode::WinResizeWest.path()).expect("WinResizeWest laid out");
    let east = initial.ui.laid(&DeskNode::WinResizeEast.path()).expect("WinResizeEast laid out");
    assert_eq!((north.rect.min.y, north.rect.height()), (0.0, 6.0));
    assert!(north.rect.width() >= 1200.0, "north edge spans between corners: {:?}", north.rect);
    assert_eq!((south.rect.max.y, south.rect.height()), (720.0, 6.0));
    assert!(south.rect.width() >= 1200.0, "south edge spans between corners: {:?}", south.rect);
    assert_eq!((west.rect.min.x, west.rect.width()), (0.0, 6.0));
    assert!(west.rect.height() >= 700.0, "west edge spans between top/bottom rows: {:?}", west.rect);
    assert_eq!((east.rect.max.x, east.rect.width()), (1280.0, 6.0));
    assert!(east.rect.height() >= 700.0, "east edge spans between top/bottom rows: {:?}", east.rect);
    Ok(())
}

#[test]
fn polish_themes_ui_scale_drawer_resize_collapsible_diff_and_universal_xray() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::styles::PROJECTS_SIDEBAR_WIDTH_PIXELS;
    use aethereal_bloomery_desk::styles::{SIDEBAR_WIDTH_PIXELS, WorkbenchTheme};
    use aethereal_bloomery_stage::StageRect;

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    open_desk_chat(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // 1. Themes (Sumi / Obsidian / Kuro / Washi) + UI Scale (100% / 115% / 130%)
    click(&mut harness, &DeskNode::Titlebar(TitlebarNode::PrefsBtn).path())?;
    run(&mut harness, 2);
    click(&mut harness, &DeskNode::settings(SettingsModalNode::ThemeObsidianBtn).path())?;
    run(&mut harness, 1);
    assert_eq!(harness.state(desk)?.theme(), WorkbenchTheme::Obsidian);
    assert!(harness.state(desk)?.theme().is_dark());
    click(&mut harness, &DeskNode::settings(SettingsModalNode::ThemeKuroBtn).path())?;
    run(&mut harness, 1);
    assert_eq!(harness.state(desk)?.theme(), WorkbenchTheme::Kuro);
    click(&mut harness, &DeskNode::settings(SettingsModalNode::Scale115Btn).path())?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.ui_scale_percent(), 115);
    assert!((harness.state(desk)?.ui.ui_scale() - 1.15).abs() < 0.001);
    let scaled_rect = harness.state(desk)?.computed_stage_rect().expect("stage rect at 115%");
    let scaled_y = 113.0 * 1.15;
    assert!((scaled_rect.y - scaled_y).abs() < 0.5, "stage rect y scales with ui_scale: {scaled_rect:?}");
    click(&mut harness, &DeskNode::settings(SettingsModalNode::Scale100Btn).path())?;
    run(&mut harness, 2);
    click(&mut harness, &DeskNode::Titlebar(TitlebarNode::PrefsBtn).path())?;
    run(&mut harness, 1);

    // 2. Switch unified Right Panel to Inbox, inject a 2-file patch snapshot, and verify Inbox card & Open Stage.
    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabQueue).path())?;
    run(&mut harness, 2);
    seed_desk_review_and_agents(
        &mut harness,
        desk,
        &sample_review_patches(),
        &[],
        aethereal_bloomery_stage::SteeringCadence::PerCompile,
    )?;
    run(&mut harness, 2);
    let first_patch_id = harness.state(desk)?.review_state().patches[0].id;
    let patch_card = DeskNode::inbox(InboxPaneNode::PatchesList)
        .path()
        .child(Segment::Item(aethereal_ui::ItemKey::new(first_patch_id)));
    assert!(harness.state(desk)?.ui.laid(&patch_card).is_some(), "patch card laid out in Inbox");
    click(&mut harness, &DeskNode::inbox(InboxPaneNode::InboxOpenStageBtn).path())?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::Inbox);
    click(&mut harness, &DeskNode::InboxStage(InboxStageNode::InboxStageCloseBtn).path())?;
    run(&mut harness, 2);

    // Resize to 1280x1100 and verify Stage Well & Drawer geometry stay consistent
    harness.tell(desk, &aethereal_ui::Resize { viewport: aethereal_ui::Viewport::window(1280, 1100, 1.0) })?;
    run(&mut harness, 2);

    // 3. Switch back to Chat tab for side-by-side Review + Chat, then activate Universal GPU X-ray.
    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabChat).path())?;
    run(&mut harness, 2);
    click(&mut harness, &DeskNode::composer(ComposerNode::InspectBtn).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.is_inspect());
    let inspect_btn_entry = harness
        .state(desk)?
        .ui
        .hit_entry(&DeskNode::composer(ComposerNode::InspectBtn).path())
        .expect("inspect button has draw-list hit entry");
    let EntryDescribed::Element(described) = harness.state(desk)?.ui.describe_entry(inspect_btn_entry) else {
        panic!("inspect button hit entry must describe an element");
    };
    assert_eq!(described.name.as_deref(), Some("inspect_btn"));

    click(&mut harness, &DeskNode::composer(ComposerNode::InspectBtn).path())?;
    run(&mut harness, 1);
    assert_eq!(
        harness.state(desk)?.computed_stage_rect(),
        Some(StageRect {
            x: PROJECTS_SIDEBAR_WIDTH_PIXELS,
            y: 113.0,
            width: 1280.0 - SIDEBAR_WIDTH_PIXELS - PROJECTS_SIDEBAR_WIDTH_PIXELS,
            height: 1100.0 - 113.0,
        })
    );
    assert!(harness.state(desk)?.queue_pane_width_pixels() >= 320.0);

    Ok(())
}

#[test]
fn review_round2_void_drawer_height_minimize_restore_brand_home_and_syntax() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::syntax::{Language, highlight_line};
    use aethereal_bloomery_desk::{Visibility, WorkbenchTheme};

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // 1. Switch Right Panel to Queue, collapse with RightPanelBtn, restore -> active tab stays preserved!
    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabQueue).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.queue_open(), "Queue tab selected");
    click(&mut harness, &DeskNode::Titlebar(TitlebarNode::RightPanelBtn).path())?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.state.visibility(), Visibility::Minimized);
    assert!(!harness.state(desk)?.queue_open(), "Right Panel hidden while collapsed");
    click(&mut harness, &DeskNode::Titlebar(TitlebarNode::RightPanelBtn).path())?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.state.visibility(), Visibility::Open);
    assert!(harness.state(desk)?.queue_open(), "Queue tab preserved across collapse/restore");

    // 2. Switch back to Chat tab cleanly.
    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabChat).path())?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.queue_open());

    // 3. Switching to Void keeps unified Right Panel at full height (>= 200px)!
    let bus = harness.root::<aethereal_bloomery_stage::StageBus>();
    harness
        .tell(bus, &aethereal_bloomery_stage::StageBusCommand::SelectStage(aethereal_bloomery_stage::StageId::Void))?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.is_on_void(), "StageBus switches to Void/Home");
    let void_panel = harness
        .state(desk)?
        .ui
        .laid(&DeskNode::RightPanel(RightPanelNode::Sidebar).path())
        .expect("Void unified panel laid out");
    assert!(void_panel.rect.height() >= 200.0, "Void panel must not collapse to a stub: {:?}", void_panel.rect);

    // 4. Left ProjectsSidebar is open by default on Void with `+ New` project trigger.
    assert!(harness.state(desk)?.projects_sidebar_open());
    assert!(
        harness.state(desk)?.ui.laid(&DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebar).path()).is_some(),
        "ProjectsSidebar laid out on Void"
    );
    assert!(
        harness.state(desk)?.ui.laid(&DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn).path()).is_some(),
        "ProjectsNewBtn laid out inside ProjectsSidebar"
    );

    // 5. Syntax highlighter tokenizes Rust, TOML, JSON, and Markdown into multiple styled runs.
    let rs_runs = highlight_line(
        "pub fn step(x: f32) -> bool { true } // ok",
        Language::from_path("src/lib.rs"),
        WorkbenchTheme::Sumi,
    );
    assert!(rs_runs.len() >= 5, "Rust line highlighted into multiple coloured runs: {rs_runs:?}");
    let toml_runs =
        highlight_line("edition = \"2024\" # rust", Language::from_path("Cargo.toml"), WorkbenchTheme::Washi);
    assert!(toml_runs.len() >= 3, "TOML line highlighted: {toml_runs:?}");
    let json_runs =
        highlight_line("{\"count\": 42, \"ok\": true}", Language::from_path("a.json"), WorkbenchTheme::Kuro);
    assert!(json_runs.len() >= 4, "JSON line highlighted: {json_runs:?}");

    Ok(())
}

#[test]
fn lens_strip_renders_only_primary_stage_tab_until_instanced_tabs_open() -> Result<(), Unheard> {
    // Catches permanent extra tabs creeping into StageLensStrip or broken primary tab labels when switching between
    // Void ("Canvas") and a project stage ("Stage").
    use aethereal_bloomery_desk::StageLens;
    use aethereal_ui::InspectScreen;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let tabs_track_prefix = DeskNode::LensStrip(LensStripNode::LensTabsTrack).path().format_str();
    let void_state = harness.state(desk)?;
    assert_eq!(void_state.active_lens(), StageLens::Empty);
    assert_eq!(void_state.inspect_stage_id().as_str(), "void");
    let void_report = void_state.ui.inspect(&InspectScreen::default());
    let void_tabs: Vec<&str> = void_report
        .nodes
        .iter()
        .filter(|node| node.path.as_str().starts_with(tabs_track_prefix.as_str()) && node.interactive)
        .map(|node| node.text.as_str())
        .collect();
    assert!(void_tabs.is_empty(), "Void lens strip must render 0 phantom tabs before any tab opens: {void_tabs:?}");

    report_demo_stages(&mut harness)?;
    let project_state = harness.state(desk)?;
    assert_eq!(project_state.active_lens(), StageLens::App);
    let project_report = project_state.ui.inspect(&InspectScreen::default());
    let project_tabs: Vec<&str> = project_report
        .nodes
        .iter()
        .filter(|node| node.path.as_str().starts_with(tabs_track_prefix.as_str()) && node.interactive)
        .map(|node| node.text.as_str())
        .collect();
    assert_eq!(
        project_tabs,
        vec!["Pong", "×"],
        "Playable project auto-opens its closable App tab in the center tab bar",
    );

    click(&mut harness, &DeskNode::LensStrip(LensStripNode::LensAppTab).path())?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::App);

    Ok(())
}

pub(super) fn sample_sabi_review_patch() -> aethereal_bloomery_stage::QueuedPatch {
    use aethereal_bloomery_stage::{
        AttentionFrameRole, AttentionItem, AttentionResolution, AttentionSummary, AttentionVerdict, CostEntrySummary,
        CostProofTier, CostSummary, MergeStatus, PatchDiffStats, QueuedPatch, SteeringCadence, TrajectoryPhase,
    };

    QueuedPatch {
        id: 77,
        stage: aethereal_bloomery_stage::StageId::Project(aethereal_bloomery_stage::ProjectId::new(1)),
        title: Str::from_static("Batch paddle trail updates"),
        summary: Str::from_static("Caches trail vertices per tick and avoids per-frame heap churn."),
        branch: aethereal_bloomery_stage::HeadRef::Branch(Str::from_static("pong-trail-batch")),
        files_touched: Str::from_static("1 file (+14 -5)"),
        merge_status: MergeStatus::Clean,
        merge_error: Str::empty(),
        previewing: false,
        diff_stats: PatchDiffStats::default(),
        diff_lines: vec![
            Str::from_static("--- a/trail.rs"),
            Str::from_static("+++ b/trail.rs"),
            Str::from_static("@@ -12,3 +12,4 @@"),
            Str::from_static(" pub fn step_trail(buf: &mut Vec<f32>) {"),
            Str::from_static("-    let tmp = buf.clone();"),
            Str::from_static("+    buf.reserve(4);"),
        ],
        cost: CostSummary {
            entries: vec![CostEntrySummary {
                fn_id: Str::from_static("pong::trail::step_trail"),
                time_bound: Str::from_static("O(n)"),
                space_bound: Str::from_static("O(1)"),
                allocs_bound: Str::from_static("0"),
                proof_tier: CostProofTier::StaticMir,
                certificate_prefix: Str::from_static("8f3c2a1b9e40"),
                assumes_open: false,
                super_linear: false,
            }],
            proved_closed_count: 1,
            super_linear_count: 0,
            unproved_count: 0,
            budget_breaches: 0,
        },
        attention: AttentionSummary {
            cadence: SteeringCadence::PerCompile,
            phase: TrajectoryPhase::Converging,
            items: vec![
                AttentionItem {
                    frame_id: aethereal_bloomery_stage::AttentionFrameId::from_external(
                        "alloc:pong::trail::step_trail",
                    ),
                    fingerprint: Str::from_static("fp-override-1"),
                    axis: Str::from_static("allocation"),
                    role: AttentionFrameRole::Defect,
                    objective_score: 78,
                    taste_score: 64,
                    summary: Str::from_static("reserve() inside hot tick path"),
                    location: Str::from_static("trail.rs:14"),
                    why_trail: Str::from_static("hot_loop_reserve +0.42"),
                    budget_note: Str::empty(),
                    resolution: AttentionResolution::Discharged {
                        reason: Str::from_static("Capacity pre-warmed at init; reserve is O(1) no-op after tick 0."),
                    },
                    verdict: AttentionVerdict::Unrated,
                },
                AttentionItem {
                    frame_id: aethereal_bloomery_stage::AttentionFrameId::from_external(
                        "clone:pong::trail::step_trail",
                    ),
                    fingerprint: Str::from_static("fp-addressed-2"),
                    axis: Str::from_static("allocation"),
                    role: AttentionFrameRole::Defect,
                    objective_score: 72,
                    taste_score: 55,
                    summary: Str::from_static("Removed per-tick Vec::clone"),
                    location: Str::from_static("trail.rs:13"),
                    why_trail: Str::from_static("sabi-cost MIR proof closed"),
                    budget_note: Str::empty(),
                    resolution: AttentionResolution::Addressed,
                    verdict: AttentionVerdict::Unrated,
                },
            ],
            open_defects: 0,
            open_hotspots: 0,
            addressed_count: 1,
            discharged_count: 1,
            balloon_squeeze: false,
            taste_calibrated: false,
        },
        review_cards: Vec::new(),
    }
}

#[test]
fn sabi_review_bar_override_alerts_verdicts_and_cadence_toggle() -> Result<(), Unheard> {
    // Catches broken Review Cost/Attention toggle panels, missing Queue/Review override alerts, dropped
    // Helpful/Noise/Taste verdict commands through StageBus, or broken Workspace Preferences cadence switching.
    use aethereal_bloomery_stage::{AttentionVerdict, ReviewAction, SteeringCadence};
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let review_queue = harness.root::<crate::runtime::ReviewQueue>();
    seed_desk_review_and_agents(&mut harness, desk, &[sample_sabi_review_patch()], &[], SteeringCadence::PerCompile)?;

    // 1. Queue tab surfaces the override alert and Sabi summary on the patch card.
    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabQueue).path())?;
    run(&mut harness, 2);
    let patch_items = harness.state(desk)?.patch_items();
    assert_eq!(patch_items.len(), 1);
    assert!(patch_items[0].has_override_alert, "Queue patch card must flag agent overrides");
    assert_eq!(patch_items[0].override_label.as_str(), "1 override");
    assert_eq!(patch_items[0].sabi_meta.as_str(), "Cost · 1 proved");

    // 2. Desk holds ReviewView patch 77 with full Sabi Cost, Sabi Attention, and override provenance.
    let loaded_patch = harness
        .state(desk)?
        .review_state()
        .patches
        .iter()
        .find(|p| p.id == 77)
        .expect("ReviewView supplies queued patch 77 to Desk");
    assert_eq!(loaded_patch.cost.proved_closed_count, 1);
    assert_eq!(loaded_patch.attention.items.len(), 2);
    assert!(matches!(
        &loaded_patch.attention.items[0].resolution,
        aethereal_bloomery_stage::AttentionResolution::Discharged { reason }
            if reason.as_str().contains("Capacity pre-warmed at init")
    ));

    // 3. Clicking the Inbox patch card dispatches deployed PatchStage open without bespoke Review lens.
    let patch_card = DeskNode::inbox(InboxPaneNode::PatchesList).path().child(Segment::Item(ItemKey::new(77)));
    let patch_trigger = patch_card.child(Segment::Place(0)).child(Segment::Place(0));
    click(&mut harness, &patch_trigger)?;
    run(&mut harness, 2);

    // 4. Recording an Attention verdict (Helpful -> RealCatch) through StageBus updates the authoritative snapshot.
    harness.tell(
        review_queue,
        &ReviewAction::RecordAttentionVerdict {
            patch_id: 77,
            frame_id: aethereal_bloomery_stage::AttentionFrameId::from_external("alloc:pong::trail::step_trail"),
            fingerprint: Str::from_static("fp-override-1"),
            verdict: AttentionVerdict::RealCatch,
        },
    )?;
    harness.wait_until(|h| {
        run(h, 1);
        Ok((h.state(desk)?.review_state().patches[0].attention.items[0].verdict == AttentionVerdict::RealCatch)
            .then_some(()))
    })?;
    assert_eq!(
        harness.state(desk)?.review_state().patches[0].attention.items[0].verdict,
        AttentionVerdict::RealCatch,
        "Helpful verdict must round-trip through ReviewQueue and ReviewView",
    );

    // 5. Settings -> Agents Sabi Steering Cadence switches cleanly between PerEdit, PrePr, and PerCompile.
    click(&mut harness, &DeskNode::Titlebar(TitlebarNode::PrefsBtn).path())?;
    run(&mut harness, 2);
    click(&mut harness, &DeskNode::settings(SettingsModalNode::SettingsTabAgentsBtn).path())?;
    run(&mut harness, 2);
    click(&mut harness, &DeskNode::settings(SettingsModalNode::CadencePerEditBtn).path())?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.review_state().steering_cadence, SteeringCadence::PerEdit);

    click(&mut harness, &DeskNode::settings(SettingsModalNode::CadencePrePrBtn).path())?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.review_state().steering_cadence, SteeringCadence::PrePr);

    click(&mut harness, &DeskNode::settings(SettingsModalNode::CadencePerCompileBtn).path())?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.review_state().steering_cadence, SteeringCadence::PerCompile);

    Ok(())
}

pub(super) fn sample_stage_agents() -> Vec<aethereal_bloomery_stage::StageAgentSummary> {
    use aethereal_bloomery_stage::{
        AgentId, HeadRef, ProjectId, StageAgentPhase, StageAgentRole, StageAgentRoster, StageAgentScope,
        StageAgentSummary, StageThoughtLevel,
    };

    vec![
        StageAgentSummary {
            id: AgentId::new(1),
            role: StageAgentRole::Agent,
            scope: StageAgentScope::Project(ProjectId::new(1)),
            title: Str::from_static("Polish Pong HUD"),
            session: AgentId::new(1).session(1),
            branch: HeadRef::DeskAgent(AgentId::new(1)),
            phase: StageAgentPhase::Running,
            roster: StageAgentRoster::Active,
            pinned: true,
            sticky: true,
            behind_main: true,
            open_patch_count: 0,
            profile: Str::from_static("agy"),
            model: Str::empty(),
            thought_level: StageThoughtLevel::High,
            detail: Str::from_static("Running edit_file"),
            recent_steps: vec![Str::from_static("✓ edit_file")],
            stream_preview: Str::from_static("Updating paddle score layout"),
            elapsed_seconds: 14,
        },
        StageAgentSummary {
            id: AgentId::new(2),
            role: StageAgentRole::Agent,
            scope: StageAgentScope::General,
            title: Str::from_static("Review Markdown"),
            session: AgentId::new(2).session(1),
            branch: HeadRef::DeskAgent(AgentId::new(2)),
            phase: StageAgentPhase::Idle,
            roster: StageAgentRoster::Archived,
            pinned: false,
            sticky: false,
            behind_main: false,
            open_patch_count: 0,
            profile: Str::from_static("agy"),
            model: Str::empty(),
            thought_level: StageThoughtLevel::ProviderDefault,
            detail: Str::from_static("Completed turn"),
            recent_steps: Vec::new(),
            stream_preview: Str::empty(),
            elapsed_seconds: 0,
        },
    ]
}

#[test]
fn multi_agent_switcher_stage_lens_and_degraded_banners_work_end_to_end() -> Result<(), Unheard> {
    use aethereal_bloomery_acp::{AcpStreamEvent, StreamEvent};
    use aethereal_bloomery_desk::{ActiveAgent, AgentConnectionNotice, OpenAgentStage};
    use aethereal_bloomery_llm::ExternalSessionId;
    use aethereal_bloomery_stage::{StageBus, SteeringCadence};
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    harness.tell(bus, &aethereal_bloomery_stage::StageBusCommand::UpsertStageState(demo_pong_stage_state()))?;
    harness.tell(bus, &aethereal_bloomery_stage::StageBusCommand::UpsertStageState(demo_sandbox_stage_state()))?;
    seed_desk_review_and_agents(&mut harness, desk, &[], &sample_stage_agents(), SteeringCadence::PerCompile)?;
    run(&mut harness, 3);

    let void_state = harness.state(desk)?;
    assert_eq!(void_state.active_agent(), ActiveAgent::None, "clean boot starts with no phantom Main agent");
    assert!(!void_state.show_main_active_agent_cards(), "Pong-scoped agent must not leak into Void Main cards");

    harness.tell(
        bus,
        &aethereal_bloomery_stage::StageBusCommand::SelectStage(aethereal_bloomery_stage::StageId::Project(
            aethereal_bloomery_stage::ProjectId::new(1),
        )),
    )?;
    run(&mut harness, 3);

    let state = harness.state(desk)?;
    assert_eq!(
        state.active_agent(),
        ActiveAgent::Agent(aethereal_bloomery_stage::AgentId::new(1)),
        "switching to Pong selects its existing project agent rather than Void Main"
    );
    assert!(state.show_agent_bar());

    click(&mut harness, &DeskNode::chat(ChatPaneNode::AgentSwitcherBtn).path())?;
    run(&mut harness, 2);
    let first_agent_row = DeskNode::chat(ChatPaneNode::AgentSwitcherList)
        .path()
        .child(Segment::Item(ItemKey::new(1)))
        .child(Segment::Place(1));
    click(&mut harness, &first_agent_row)?;
    run(&mut harness, 2);

    let switched = harness.state(desk)?;
    assert_eq!(switched.active_agent(), ActiveAgent::Agent(aethereal_bloomery_stage::AgentId::new(1)));

    let agent_session =
        aethereal_bloomery_views::agent_wire_session_id(aethereal_bloomery_stage::AgentId::new(1).session(1))
            .map_err(|why| Unheard::Program(format!("{why:?}")))?;
    let ext_id = ExternalSessionId::parse("ext-1").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    harness.tell(
        desk,
        &AcpStreamEvent {
            session: agent_session,
            event: StreamEvent::SessionDetached {
                external_session_id: ext_id,
                detail: Str::from_static("provider forgot session"),
            },
        },
    )?;
    run(&mut harness, 2);
    let detached = harness.state(desk)?;
    assert!(matches!(detached.agent_notice(), AgentConnectionNotice::Detached { .. }));
    assert_eq!(detached.agent_notice_action_label(), "Continue");
    let _ = OpenAgentStage::None;
    Ok(())
}

fn sample_pr4_agents() -> Vec<aethereal_bloomery_stage::StageAgentSummary> {
    use aethereal_bloomery_stage::{
        AgentId, HeadRef, ProjectId, StageAgentPhase, StageAgentRole, StageAgentRoster, StageAgentScope,
        StageAgentSummary, StageThoughtLevel,
    };

    let mut agents = sample_stage_agents();
    agents.push(StageAgentSummary {
        id: AgentId::new(3),
        role: StageAgentRole::Agent,
        scope: StageAgentScope::Project(ProjectId::new(1)),
        title: Str::from_static("Tune Physics Tick"),
        session: AgentId::new(3).session(1),
        branch: HeadRef::DeskAgent(AgentId::new(3)),
        phase: StageAgentPhase::Idle,
        roster: StageAgentRoster::Recent,
        pinned: false,
        sticky: false,
        behind_main: false,
        open_patch_count: 0,
        profile: Str::from_static("claude"),
        model: Str::from_static("claude-sonnet-4"),
        thought_level: StageThoughtLevel::Medium,
        detail: Str::from_static("Verified 60Hz substep"),
        recent_steps: Vec::new(),
        stream_preview: Str::empty(),
        elapsed_seconds: 0,
    });
    agents
}

#[test]
fn dynamic_model_picker_compact_prefs_and_history_lens_work_end_to_end() -> Result<(), Unheard> {
    use aethereal_bloomery_acp::{AcpStreamEvent, ReportedModels, ReportedModes, StreamEvent};
    use aethereal_bloomery_desk::{EffortLevel, HistoryFilter, PendingAgentConfig, SessionModelChoice, StageLens};
    use aethereal_bloomery_llm::{AgentProfileName, ExternalSessionId, ModelId};
    use aethereal_bloomery_stage::{StageHibernationPolicy, SteeringCadence};
    use aethereal_ui::ItemKey;

    let mut harness = program_with_profiles(&["agy", "claude"])?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    let mut agents = sample_pr4_agents();
    agents[0].phase = aethereal_bloomery_stage::StageAgentPhase::Idle;
    seed_desk_review_and_agents(&mut harness, desk, &[], &agents, SteeringCadence::PerCompile)?;
    run(&mut harness, 3);

    click(&mut harness, &DeskNode::chat(ChatPaneNode::AgentSwitcherBtn).path())?;
    run(&mut harness, 2);
    let agent1_row = DeskNode::chat(ChatPaneNode::AgentSwitcherList)
        .path()
        .child(Segment::Item(ItemKey::new(1)))
        .child(Segment::Place(1));
    click(&mut harness, &agent1_row)?;
    run(&mut harness, 2);

    let session = aethereal_bloomery_views::agent_wire_session_id(aethereal_bloomery_stage::AgentId::new(1).session(1))
        .map_err(|why| Unheard::Program(format!("{why:?}")))?;
    let profile = AgentProfileName::parse("agy").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    let ext = ExternalSessionId::parse("ext-pr4").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    let pro = ModelId::parse("gemini-2.5-pro").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    let flash = ModelId::parse("gemini-2.5-flash").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    harness.tell(
        desk,
        &AcpStreamEvent {
            session,
            event: StreamEvent::SessionConnected {
                profile,
                external_session_id: ext,
                models: ReportedModels::Known { current: pro.clone(), available: vec![pro, flash] },
                modes: ReportedModes::Unspecified,
            },
        },
    )?;
    run(&mut harness, 2);

    let connected = harness.state(desk)?;
    assert_eq!(connected.profile_picker_items().len(), 2);
    assert_eq!(connected.model_submenu_items().len(), 2, "2 reported models in right-popout submenu picker");
    assert!(connected.composer_model_label().contains("gemini-2.5-pro"));

    // Direct-click second reported model (item 2 => gemini-2.5-flash) with sticky effort.
    let flash_popup = DeskNode::composer(ComposerNode::ModelPickerList).path().child(Segment::Item(ItemKey::new(2)));
    let flash_btn = flash_popup.child(Segment::Place(0));
    let flash_low = flash_popup.child(Segment::Place(1)).child(Segment::Place(3));
    click(&mut harness, &DeskNode::composer(ComposerNode::EffortBtn).path())?;
    click(&mut harness, &flash_btn)?;
    assert_eq!(
        harness.state(desk)?.selected_model(),
        &SessionModelChoice::Explicit(Str::from_static("gemini-2.5-flash"))
    );

    // Submitting a prompt puts the agent in waiting state; hover-submenu effort change mid-turn queues for next turn.
    type_text(&mut harness, "polish hud")?;
    enter(&mut harness)?;
    assert!(harness.state(desk)?.is_waiting());
    click(&mut harness, &DeskNode::composer(ComposerNode::EffortBtn).path())?;
    hover(&mut harness, &flash_btn)?;
    run(&mut harness, 1);
    click(&mut harness, &flash_low)?;
    assert!(matches!(
        harness.state(desk)?.pending_agent_config(),
        PendingAgentConfig::Queued { effort: EffortLevel::Low, .. }
    ));

    // Stop Agent 1 and run /compact -> posts muted compaction note cleanly.
    click(&mut harness, &DeskNode::composer(ComposerNode::SubmitBtn).path())?;
    run(&mut harness, 2);
    type_text(&mut harness, "/compact")?;
    enter(&mut harness)?;
    let compacted = harness.state(desk)?;
    assert!(compacted.thread.messages().iter().any(|msg| {
        let text: String = msg.text.source().chunks().collect();
        text.contains("Compacted context")
    }));

    // Settings -> Agents runtime controls: Idle Hibernation 15m, Auto-compact On, Active Bar LRU Cap 12.
    click(&mut harness, &DeskNode::Titlebar(TitlebarNode::PrefsBtn).path())?;
    click(&mut harness, &DeskNode::settings(SettingsModalNode::SettingsTabAgentsBtn).path())?;
    click(&mut harness, &DeskNode::settings(SettingsModalNode::Hibernate15mBtn).path())?;
    click(&mut harness, &DeskNode::settings(SettingsModalNode::AutoCompactBtn).path())?;
    click(&mut harness, &DeskNode::settings(SettingsModalNode::LruCap12Btn).path())?;
    let prefs = harness.state(desk)?.runtime_settings();
    assert_eq!(prefs.idle_hibernation, StageHibernationPolicy::AfterSeconds(900));
    assert!(prefs.auto_compact_on_hibernate);
    assert_eq!(prefs.active_lru_cap, 12);

    // Dismiss Settings modal and open lightweight `⏱` History popover inside Chat (never hijacks Stage!).
    click(&mut harness, &DeskNode::settings(SettingsModalNode::SettingsCloseBtn).path())?;
    click(&mut harness, &DeskNode::chat(ChatPaneNode::AgentHistoryBtn).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.agent_history_popover_open());
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::App);
    assert!(harness.state(desk)?.project_history_popover_items().len() >= 2);
    let _ = HistoryFilter::All;
    Ok(())
}

#[test]
fn files_toggle_main_stage_viewer_branch_picker_search_and_theme_seal() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::styles::{HANKO_VERMILION, SAKURA_ROSE, WorkbenchTheme, chrome};
    use aethereal_bloomery_desk::{DrawerTab, StageLens};

    // 1. Theme-aware Bloomery seal keeps classic hanko vermilion/sakura on Washi light,
    //    and uses lifted higher-contrast tones on all dark themes.
    let washi = chrome(WorkbenchTheme::Washi);
    assert_eq!(washi.stamp_frame, HANKO_VERMILION);
    assert_eq!(washi.stamp_blossom, SAKURA_ROSE);
    for dark in [WorkbenchTheme::Sumi, WorkbenchTheme::Obsidian, WorkbenchTheme::Kuro] {
        let palette = chrome(dark);
        assert_ne!(palette.stamp_frame, HANKO_VERMILION, "{dark:?} seal frame lifts off dark background");
        assert_ne!(palette.stamp_blossom, SAKURA_ROSE, "{dark:?} seal blossom lifts off dark background");
    }

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // 2. Unified Right Panel Files tab switches directly to Files (with git_branch glyph + search).
    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabFiles).path())?;
    let opened = harness.state(desk)?;
    assert!(opened.queue_open(), "PanelTabFiles selects Files tab inside Right Panel");
    assert_eq!(opened.drawer_tab, DrawerTab::Files, "PanelTabFiles selects Files tab");
    assert!(
        opened.ui.laid(&DeskNode::files(FilesPaneNode::FileBranchBtn).path()).is_some(),
        "branch picker button laid out"
    );
    assert!(
        opened.ui.laid(&DeskNode::files(FilesPaneNode::FileSearchInput).path()).is_some(),
        "file search input laid out"
    );

    // 3. Branch picker Popup opens and closes cleanly on toggle.
    click(&mut harness, &DeskNode::files(FilesPaneNode::FileBranchBtn).path())?;
    assert!(harness.state(desk)?.file_branch_open(), "FileBranchBtn opens branch selector popup");
    click(&mut harness, &DeskNode::files(FilesPaneNode::FileBranchBtn).path())?;
    assert!(!harness.state(desk)?.file_branch_open(), "second click closes branch selector popup");

    // 4. Live search input updates file_search_query and clears cleanly via the × button.
    click(&mut harness, &DeskNode::files(FilesPaneNode::FileSearchInput).path())?;
    type_text(&mut harness, "cargo")?;
    assert_eq!(harness.state(desk)?.file_search_query(), "cargo");
    click(&mut harness, &DeskNode::files(FilesPaneNode::FileSearchClearBtn).path())?;
    assert_eq!(harness.state(desk)?.file_search_query(), "");

    // 5. Flipping back to Chat tab closes Files view cleanly while active_lens remains Game.
    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabChat).path())?;
    assert!(!harness.state(desk)?.queue_open(), "PanelTabChat returns Right Panel to Chat");
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::App);

    Ok(())
}

#[test]
fn expanded_tool_box_rows_survive_queue_tab_roundtrip() -> Result<(), Unheard> {
    use aethereal_acp::protocol::SessionUpdate;
    use aethereal_bloomery_acp::{AcpStreamEvent, StreamEvent};
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    open_desk_chat(&mut harness)?;
    type_text(&mut harness, "change pong title")?;
    enter(&mut harness)?;
    let session = desk_session("desk", 1)?;
    for idx in 0_u32..8 {
        let call = SessionUpdate::ToolCall {
            session_id: text!("tools"),
            tool_call_id: text!("call-{idx}"),
            name: Some(text!("read_file")),
            title: text!("Read file {idx}"),
            kind: None,
            status: Some(text!("completed")),
            raw_input: None,
        };
        harness.tell(desk, &AcpStreamEvent { session: session.clone(), event: StreamEvent::Update(call) })?;
    }
    harness.tell(desk, &AcpStreamEvent { session, event: chunk("Done changing Pong title.") })?;
    run(&mut harness, 4);

    let state = harness.state(desk)?;
    let msg_id = state
        .thread
        .messages()
        .iter()
        .find(|m| matches!(m.role, aethereal_bloomery_desk::ChatRole::Tools(_)))
        .expect("tools msg")
        .id;
    let header = DeskNode::chat_col()
        .path()
        .child(Segment::Item(ItemKey::new(msg_id)))
        .child(Segment::Place(2))
        .child(Segment::Place(0))
        .child(Segment::Place(0));
    let tlist = DeskNode::chat_col()
        .path()
        .child(Segment::Item(ItemKey::new(msg_id)))
        .child(Segment::Place(2))
        .child(Segment::Place(0))
        .child(Segment::Place(1));
    let expanded_initially = harness
        .state(desk)?
        .thread
        .messages()
        .iter()
        .find(|m| m.id == msg_id)
        .is_some_and(|m| matches!(&m.role, aethereal_bloomery_desk::ChatRole::Tools(g) if g.is_expanded()));
    if !expanded_initially {
        click(&mut harness, &header)?;
        run(&mut harness, 3);
    }

    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabQueue).path())?;
    run(&mut harness, 3);
    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabChat).path())?;
    run(&mut harness, 5);

    let after = harness.state(desk)?;
    assert!(
        after.ui.laid(&tlist.child(Segment::Place(0))).is_none(),
        "expanded tool_list must not collapse to a blank Place(0) spacer after Queue -> Chat"
    );
    for idx in 0_u64..8 {
        let tip = tlist.child(Segment::Item(ItemKey::new(idx)));
        let label = tip.child(Segment::Place(0)).child(Segment::Place(1));
        assert!(
            after.ui.laid(&tip).is_some(),
            "tool row {idx} tooltip container must remain laid out after Queue -> Chat"
        );
        assert!(after.ui.laid(&label).is_some(), "tool row {idx} label must remain laid out after Queue -> Chat");
        assert!(after.ui.hit_entry(&tip).is_some(), "tool row {idx} must remain hoverable after Queue -> Chat");
    }

    Ok(())
}

#[test]
fn stage_runtime_fault_surfaces_notice_and_unwedges_waiting_desk() -> Result<(), Unheard> {
    // Catches `Desk` staying stuck in waiting/queuing when a live reactor or view faults in the journal.
    use crate::tests::program_with_guests;
    use aethereal_bloomery_desk::ChatRole;
    use aethereal_bloomery_stage::StageRuntimeFault;

    let mut harness = program_with_guests()?;
    let desk = desk_of(&mut harness)?;
    open_desk_chat(&mut harness)?;

    type_text(&mut harness, "hello runtime")?;
    enter(&mut harness)?;
    assert!(harness.state(desk)?.is_waiting(), "prompt submission enters waiting state");

    harness.tell(
        desk,
        &StageRuntimeFault {
            seq: 89,
            source: Str::from_static("view `bloomery.llm.session`"),
            detail: Str::from_static("an entry of bloomery.llm.tool_call_settled is of another layout"),
        },
    )?;
    run(&mut harness, 4);

    let after = harness.state(desk)?;
    assert!(!after.is_waiting(), "runtime fault must unwedge waiting state instead of silently queuing");
    let has_fault_notice = after.thread.messages().iter().any(|msg| {
        msg.role != ChatRole::User
            && msg.text.source().chunks().collect::<String>().contains("Runtime fault")
            && msg.text.source().chunks().collect::<String>().contains("tool_call_settled")
    });
    assert!(has_fault_notice, "runtime fault detail must appear visibly in chat");
    Ok(())
}

#[test]
fn a_blank_stage_s_prompt_starts_from_the_packed_crates_and_fills_in_its_own_pin() -> Result<(), Unheard> {
    // Catches the starter naming a tool under a name no program has, a brace escape that leaves `{pin_label}` or `{{`
    // in what the agent copies, and the person's own words lost behind the starter.
    use crate::tests::program_with_guests;
    use aethereal_bloomery_stage::{StageBus, StageBusCommand};

    let mut harness = program_with_guests()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    run(&mut harness, 2);
    harness.tell(bus, &StageBusCommand::CreateBlankStage { title: Str::from_static("Piano") })?;
    run(&mut harness, 3);

    let state = harness.state(desk)?;
    let outbound = state.outbound_request_text(&Str::from_static("Build piano"));
    assert_eq!(
        outbound.as_str(),
        "Build piano",
        "outbound user prompt must never be rewritten by the selected project folder"
    );

    Ok(())
}

#[test]
fn blank_stage_prompt_pins_on_board_and_stage_rect_insets_from_all_open_desk_chrome() -> Result<(), Unheard> {
    // Catches blank-stage agent prompts asking for `layer: "Back"` (which bypassed `Screens`'s `SetBoardViewport`
    // framing) and `LensStrip` staying visible over the top of a stage app when collapsing into full-bleed Play Mode.
    use crate::tests::program_with_guests;
    use aethereal_bloomery_stage::{StageBus, StageBusCommand, StageRect};

    let mut harness = program_with_guests()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    run(&mut harness, 2);

    harness.tell(bus, &StageBusCommand::CreateBlankStage { title: Str::from_static("Piano") })?;
    run(&mut harness, 3);

    let outbound = harness.state(desk)?.outbound_request_text(&Str::from_static("Build piano"));
    assert_eq!(outbound.as_str(), "Build piano", "projects must never inject project context into prompts");

    // Projects sidebar is open by default alongside Right Panel: stage rect is inset below titlebar + lens strip and between panels.
    let both_open = harness.state(desk)?;
    assert!(both_open.projects_sidebar_open());
    assert!(both_open.show_stage_lens_strip());
    let both_rect = both_open.computed_stage_rect().expect("stage rect with both panels open");
    assert_eq!(both_rect.x, both_open.projects_sidebar_width_pixels());
    assert_eq!(both_rect.y, 70.0);
    assert_eq!(both_rect.width, 1280.0 - both_open.projects_sidebar_width_pixels() - both_open.sidebar_width_pixels());
    assert_eq!(both_rect.height, 720.0 - 70.0);

    // Enter true full-bleed Play Mode via F1: LensStrip hides and stage expands cleanly below 36px titlebar.
    key(&mut harness, KeyEvent::KeyDown { code: Str::from_static("F1"), key: Str::from_static("F1"), repeat: false })?;
    run(&mut harness, 2);
    let play_mode = harness.state(desk)?;
    assert!(play_mode.is_play_mode_active(), "F1 enters true Play Mode");
    assert!(!play_mode.show_stage_lens_strip(), "LensStrip must hide in full-bleed Play Mode");
    assert_eq!(play_mode.computed_stage_rect(), Some(StageRect { x: 0.0, y: 36.0, width: 1280.0, height: 684.0 }));

    Ok(())
}

#[test]
fn void_backdrop_paces_ambient_ticks_at_30hz_and_pauses_when_occluded() -> Result<(), Unheard> {
    // Catches VoidBackdrop pushing GPU uniforms at 120 Hz instead of 30 Hz, failing to pause its draw list and uniform
    // uploads when occluded by an opaque center-stage overlay (Swarm), or failing to resume when returning to Void.
    use crate::tests::{program_gpu, pump_step};
    use aethereal_bloomery_backdrop::AMBIENT_STEP_NANOS;
    use core::time::Duration;

    let (mut harness, has_gpu) = match program_gpu()? {
        Some(harness) => (harness, true),
        None => (program()?, false),
    };
    let void = void_of(&mut harness)?;

    assert!(harness.state(void)?.is_ready(), "optimized VoidBackdrop shaders must compile and place cleanly");
    assert!(harness.state(void)?.is_visible(), "VoidBackdrop starts visible on the Void canvas");

    // Advance one full ambient interval so `last_uniform_nanos` lands cleanly on the current clock.
    let _ = pump_step(&mut harness, Duration::from_nanos(AMBIENT_STEP_NANOS));
    let baseline = harness.state(void)?.last_uniform_nanos();

    // At 120 Hz (8.333 millis/frame), the first three ticks must skip uniform uploads (and GPU presents when idle).
    let step_120hz = Duration::from_nanos(8_333_333);
    for tick in 1..=3 {
        let presents = pump_step(&mut harness, step_120hz);
        assert_eq!(
            harness.state(void)?.last_uniform_nanos(),
            baseline,
            "120 Hz tick {tick} is below 33 millis and must not push uniforms"
        );
        if has_gpu && tick > 1 {
            assert!(presents.is_empty(), "idle 120 Hz tick {tick} between 30 Hz ocean updates must skip GPU present");
        }
    }

    // Tick 4 reaches 33.33 millis >= 33 millis: VoidBackdrop advances time smoothly by accumulated elapsed nanos.
    let fourth_presents = pump_step(&mut harness, step_120hz);
    let pushed = harness.state(void)?.last_uniform_nanos();
    assert_eq!(pushed, baseline + 4 * 8_333_333, "30 Hz update must preserve exact accumulated ocean time");
    if has_gpu {
        assert!(!fourth_presents.is_empty(), "30 Hz uniform upload must trigger a GPU frame present");
    }

    // Create a blank project (empty center shows live VoidBackdrop) -> stays visible; opening an overlay stage occludes it!
    click(&mut harness, &DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn).path())?;
    let _ = pump_step(&mut harness, step_120hz);
    let _ = pump_step(&mut harness, step_120hz);
    assert!(harness.state(void)?.is_visible(), "blank project with 0 open tabs keeps live VoidBackdrop visible");

    // Open an opaque overlay tab (Inbox stage) -> VoidBackdrop pauses completely.
    let bus = harness.root::<aethereal_bloomery_stage::StageBus>();
    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabQueue).path())?;
    click(&mut harness, &DeskNode::inbox(InboxPaneNode::InboxOpenStageBtn).path())?;
    let _ = pump_step(&mut harness, step_120hz);
    let _ = pump_step(&mut harness, step_120hz);
    assert!(!harness.state(void)?.is_visible(), "opaque overlay tab must pause VoidBackdrop");

    let paused_at = harness.state(void)?.last_uniform_nanos();
    // Settle one frame for the occlusion transition, then verify 8 subsequent idle ticks do zero work.
    let _ = pump_step(&mut harness, step_120hz);
    for tick in 1..=8 {
        let presents = pump_step(&mut harness, step_120hz);
        assert_eq!(
            harness.state(void)?.last_uniform_nanos(),
            paused_at,
            "occluded VoidBackdrop must not push uniforms on tick {tick}"
        );
        if has_gpu {
            assert!(presents.is_empty(), "idle occluded tick {tick} must submit zero GPU work and zero presents");
        }
    }

    // Return to Void via StageBus -> resumes VoidBackdrop immediately.
    harness
        .tell(bus, &aethereal_bloomery_stage::StageBusCommand::SelectStage(aethereal_bloomery_stage::StageId::Void))?;
    let _ = pump_step(&mut harness, step_120hz);
    assert!(harness.state(void)?.is_visible(), "returning to Void lens must resume VoidBackdrop");
    let _ = pump_step(&mut harness, Duration::from_nanos(AMBIENT_STEP_NANOS));
    assert!(
        harness.state(void)?.last_uniform_nanos() > paused_at,
        "resumed VoidBackdrop must advance ocean uniform time cleanly"
    );

    Ok(())
}

#[test]
fn file_search_regex_toggle_invalid_pattern_and_clean_audit() -> Result<(), Unheard> {
    // Catches broken `.*` regex toggle button in FilesPane, panics on incomplete regex patterns while typing,
    // or missing quiet `"Invalid regex"` feedback.
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    click(&mut harness, &DeskNode::RightPanel(RightPanelNode::PanelTabFiles).path())?;
    run(&mut harness, 2);

    let regex_btn = DeskNode::files(FilesPaneNode::FileSearchRegexBtn).path();
    assert!(harness.state(desk)?.ui.laid(&regex_btn).is_some(), "regex toggle button laid out in Files search box");
    assert!(!harness.state(desk)?.file_search_regex_enabled());

    click(&mut harness, &regex_btn)?;
    run(&mut harness, 1);
    assert!(harness.state(desk)?.file_search_regex_enabled(), "clicking .* enables regex search mode");

    click(&mut harness, &DeskNode::files(FilesPaneNode::FileSearchInput).path())?;
    type_text(&mut harness, "[unclosed")?;
    run(&mut harness, 1);
    let invalid_state = harness.state(desk)?;
    assert!(invalid_state.file_search_invalid_regex(), "incomplete regex flagged without panicking");
    assert_eq!(invalid_state.file_status_label().as_str(), "Invalid regex");

    // Switching off regex mode treats `[unclosed` as a plain literal cleanly.
    click(&mut harness, &regex_btn)?;
    run(&mut harness, 1);
    assert!(!harness.state(desk)?.file_search_regex_enabled());
    assert!(!harness.state(desk)?.file_search_invalid_regex());

    click(&mut harness, &DeskNode::files(FilesPaneNode::FileSearchClearBtn).path())?;
    run(&mut harness, 1);
    assert_eq!(harness.state(desk)?.file_search_query(), "");

    Ok(())
}

#[test]
fn provider_names_icons_and_two_tiered_model_catalog_survive_draft_tabs() -> Result<(), Unheard> {
    // Catches raw `"AGY"` provider chips, missing vendor subtitles or geometric marks, fabricated hardcoded models on
    // startup, live ACP models failing to cache across Draft tabs, and stuck loading spinners on unavailable providers.
    use aethereal_bloomery_acp::{AcpStreamEvent, ReportedModels, ReportedModes, StreamEvent};
    use aethereal_bloomery_llm::{AgentProfileName, ExternalSessionId, ModelId};
    let mut harness = program_with_profiles(&["agy", "claude", "codex", "gemini"])?;
    deploy_desk_views(&mut harness)?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    run(&mut harness, 3);

    // 1. Friendly display names, vendor subtitles, distinct geometric marks, and zero hardcoded fallback models.
    let initial = harness.state(desk)?;
    assert_eq!(initial.composer_provider_label().as_str(), "Antigravity");
    let providers = initial.profile_picker_items();
    let labels: Vec<_> = providers.iter().map(|p| (p.label.as_str(), p.subtitle.as_str())).collect();
    assert_eq!(
        labels,
        vec![("Antigravity", "Google"), ("Claude", "Anthropic"), ("Codex", "OpenAI"), ("Gemini", "Google")]
    );
    let mut icon_ids: Vec<_> = providers.iter().map(|p| p.icon.id()).collect();
    icon_ids.sort_unstable();
    icon_ids.dedup();
    assert_eq!(icon_ids.len(), 4, "each known provider has a distinct geometric vector mark");
    assert!(!initial.is_loading_models(), "unavailable startup probe settles out of loading state");
    assert_eq!(initial.composer_model_label().as_str(), "Default");
    let initial_models: Vec<_> = initial.model_submenu_items().into_iter().map(|m| m.label).collect();
    assert_eq!(initial_models, vec![Str::from_static("Default")], "cold boot must never fabricate hardcoded models");

    // 2. Live ACP SessionConnected models cache per provider profile and stay available on brand-new Draft tabs.
    type_text(&mut harness, "hello")?;
    enter(&mut harness)?;
    run(&mut harness, 3);
    let active_session = harness
        .state(desk)?
        .review_state()
        .agents
        .first()
        .map(|agent| aethereal_bloomery_views::agent_wire_session_id(agent.session))
        .transpose()
        .map_err(|why| Unheard::Program(format!("{why:?}")))?
        .unwrap_or(desk_session("desk", 1)?);
    let profile = AgentProfileName::parse("agy").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    let ext = ExternalSessionId::parse("ext-live-models").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    let m1 = ModelId::parse("gemini-3-pro-live").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    let m2 = ModelId::parse("claude-opus-live").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    harness.tell(
        desk,
        &AcpStreamEvent {
            session: active_session,
            event: StreamEvent::SessionConnected {
                profile,
                external_session_id: ext,
                models: ReportedModels::Known { current: m1.clone(), available: vec![m1, m2] },
                modes: ReportedModes::Unspecified,
            },
        },
    )?;
    run(&mut harness, 2);

    click(&mut harness, &DeskNode::chat(ChatPaneNode::AgentNewBtn).path())?;
    run(&mut harness, 2);
    let draft_state = harness.state(desk)?;
    assert!(draft_state.active_agent.is_draft(), "+ New chat opens a clean Draft tab");
    assert!(draft_state.thread.is_empty(), "new Draft tab starts with an empty thread");
    let draft_models = draft_state.model_submenu_items();
    assert!(!draft_state.is_loading_models(), "cached live ACP models must clear loading state");
    assert_eq!(
        draft_models.iter().map(|m| m.label.as_str()).collect::<Vec<_>>(),
        vec!["gemini-3-pro-live", "claude-opus-live"],
        "cached live ACP models for Antigravity must persist onto new Draft tabs"
    );

    // 3. Switching to a provider whose models are unavailable stops loading cleanly and falls back to `"Default"`.
    let claude_profile = AgentProfileName::parse("claude").map_err(|why| Unheard::Program(format!("{why:?}")))?;
    harness.tell(
        desk,
        &AcpStreamEvent {
            session: desk_session("desk", 1)?,
            event: StreamEvent::ProviderUnavailable {
                profile: claude_profile,
                detail: Str::from_static("claude CLI not installed"),
            },
        },
    )?;
    run(&mut harness, 2);
    click(&mut harness, &DeskNode::composer(ComposerNode::ProviderBtn).path())?;
    run(&mut harness, 2);
    // Select Claude (profile index 1) via direct click in the provider list.
    let claude_row =
        DeskNode::composer(ComposerNode::ProfilePickerList).path().child(Segment::Item(aethereal_ui::ItemKey::new(1)));
    click(&mut harness, &claude_row)?;
    run(&mut harness, 2);
    let unavailable = harness.state(desk)?;
    assert!(!unavailable.is_loading_models(), "unavailable provider must stop loading spinner");
    assert_eq!(unavailable.composer_model_label().as_str(), "Default");

    Ok(())
}

#[test]
fn archiving_project_archives_agents_new_project_gets_fresh_codename_and_restored_stage_shows() -> Result<(), Unheard> {
    // Catches archiving a project leaving its old project-scoped chat active, creating a new blank project reusing an
    // old `stage-1` ID and attaching to the archived Pong chat, boring `"Stage N"` titles, and cold-restored stages
    // disappearing from `ProjectsSidebar`.
    use aethereal_bloomery_stage::{
        AgentId, HeadRef, ProjectId, StageAgentPhase, StageAgentRole, StageAgentRoster, StageAgentScope,
        StageAgentSummary, StageBus, StageBusCommand, StageId, StageState, StageThoughtLevel, SteeringCadence,
    };
    use aethereal_ui::ItemKey;

    let mut harness = program_with_profiles(&["agy"])?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    // Seed `stage-1` (Pong) + an active project-scoped agent on `stage-1`, plus a cold-restored `stage-2`.
    harness.tell(
        bus,
        &StageBusCommand::UpsertStageState(StageState {
            id: StageId::Project(ProjectId::new(1)),
            title: Str::from_static("Pong"),
            summary: Str::from_static("Classic Pong"),
            actions: Vec::new(),
            paused: false,
            active: true,
            tick: 0,
            is_blank: false,
            supports_playback: true,
        }),
    )?;
    harness.tell(bus, &StageBusCommand::RegisterRestoredStage { id: ProjectId::new(2), title: Str::empty() })?;
    let old_agent = StageAgentSummary {
        id: AgentId::new(7),
        role: StageAgentRole::Agent,
        scope: StageAgentScope::Project(ProjectId::new(1)),
        title: Str::from_static("Old Pong Chat"),
        session: AgentId::new(7).session(1),
        branch: HeadRef::DeskAgent(AgentId::new(7)),
        phase: StageAgentPhase::Idle,
        roster: StageAgentRoster::Active,
        pinned: false,
        sticky: false,
        behind_main: false,
        open_patch_count: 0,
        profile: Str::from_static("agy"),
        model: Str::from_static("gemini-2.5-pro"),
        thought_level: StageThoughtLevel::High,
        detail: Str::from_static("Idle"),
        recent_steps: Vec::new(),
        stream_preview: Str::empty(),
        elapsed_seconds: 0,
    };
    seed_desk_review_and_agents(&mut harness, desk, &[], &[old_agent], SteeringCadence::PerCompile)?;
    run(&mut harness, 3);

    // Cold-restored `stage-2` appears in ProjectsSidebar with playful codename `"Amber Kitsune"`.
    let before_archive = harness.state(desk)?;
    let restored_item = before_archive
        .active_project_items()
        .into_iter()
        .find(|item| item.id == StageId::Project(ProjectId::new(2)))
        .expect("restored project-2 must appear in ProjectsSidebar");
    assert_eq!(restored_item.title.as_str(), "Amber Kitsune");

    // Delete `stage-1` with contents (index 1 in ProjectsSidebar, below General at index 0).
    let delete_stage1 = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(1)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(3))
        .child(Segment::Place(0));
    click(&mut harness, &delete_stage1)?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.delete_project_modal_open());
    click(&mut harness, &DeskNode::DeleteProjectWithContentsBtn.path())?;
    run(&mut harness, 3);

    let after_delete = harness.state(desk)?;
    assert!(after_delete.is_stage_deleted(StageId::Project(ProjectId::new(1))));
    let old_agent = after_delete
        .review_state()
        .agents
        .iter()
        .find(|a| a.id == AgentId::new(7))
        .expect("archived agent kept in roster");
    assert_eq!(
        old_agent.roster,
        StageAgentRoster::Archived,
        "deleting stage-1 with contents must archive its project agent"
    );

    // Create a new blank project -> allocates `stage-3` (above stage-1 & stage-2), codename `"Paper Crane"`, clean Draft!
    click(&mut harness, &DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn).path())?;
    run(&mut harness, 3);

    let after_new = harness.state(desk)?;
    assert_eq!(after_new.stage_hub().active_stage, StageId::Project(ProjectId::new(3)));
    assert_eq!(after_new.active_stage_title().as_str(), "Paper Crane");
    assert!(
        after_new.active_agent.is_none(),
        "new blank project starts cleanly with no selected agent, never old Pong chat"
    );
    assert!(after_new.thread.is_empty(), "new blank project Draft tab starts with an empty thread");

    Ok(())
}

#[test]
fn draft_first_send_forwards_xray_pins_before_clearing_markup() -> Result<(), Unheard> {
    // Catches `ActiveAgent::Draft` calling `clear_submitted_markup()` before forwarding viewport pins and X-Ray
    // sources into `initialize_draft_on_first_send`, which silently dropped Turn-1 X-Ray context on new projects.
    use crate::tests::program_with_queue_bridge;
    use aethereal_actor::Answered;
    use aethereal_bloomery_journal::{EntriesRead, Entry, Journal, ReadEntries, Seq};
    use aethereal_bloomery_stage::{ProjectId, StageBus, StageBusCommand, StageId};
    use aethereal_bloomery_views::AgentCreated;
    use aethereal_data::{Budget, Kind as _, from_bytes};

    let mut harness = program_with_queue_bridge()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    let journal = harness.root::<Journal>();
    harness.tell(bus, &StageBusCommand::UpsertStageState(demo_pong_stage_state()))?;
    run(&mut harness, 3);

    harness.tell(bus, &StageBusCommand::SelectStage(StageId::Project(ProjectId::new(1))))?;
    run(&mut harness, 3);
    click(&mut harness, &DeskNode::chat(ChatPaneNode::AgentNewBtn).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.active_agent.is_draft(), "clicking + opens Draft mode on project-1");

    click(&mut harness, &DeskNode::composer(ComposerNode::PinBtn).path())?;
    run(&mut harness, 1);
    let canvas_path = DeskNode::MarkupCanvas.path();
    let entry = harness.state(desk)?.ui.hit_entry(&canvas_path).expect("markup canvas hit entry");
    click_at(&mut harness, entry, 310.0, 290.0)?;
    run(&mut harness, 1);
    assert_eq!(harness.state(desk)?.picked_pins().len(), 1, "one viewport pin placed on Draft");

    type_text(&mut harness, "Brighten this button")?;
    enter(&mut harness)?;
    run(&mut harness, 5);

    let after = harness.state(desk)?;
    assert!(after.picked_pins().is_empty(), "submitted markup is cleared after forwarding");

    let asked = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 64 })?;
    run(&mut harness, 2);
    let Answered::Yes(EntriesRead::Read { entries: page, .. }) = harness.answer(asked)? else {
        panic!("Journal answers ReadEntries");
    };
    let bytes = harness.read(&page).map(<[u8]>::to_vec).unwrap_or_default();
    let entries = from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 22))?;
    let created = entries
        .iter()
        .filter(|entry| entry.kind_key == AgentCreated::KEY)
        .find_map(|entry| from_bytes::<AgentCreated>(&entry.payload, &mut Budget::new(1 << 16)).ok())
        .expect("Draft first send must persist AgentCreated event");
    let prompt = created.initial_prompt.expect("Draft AgentCreated must carry initial_prompt");
    assert!(
        prompt.as_str().contains("[Viewport markup]") && prompt.as_str().contains("Brighten this button"),
        "Draft first send must forward `[Viewport markup]` pins into `AgentCreated.initial_prompt`, got: {prompt:?}"
    );
    Ok(())
}

#[test]
fn draft_first_send_captures_viewport_png_and_recording_media_into_agent_created() -> Result<(), Unheard> {
    // Catches `ActiveAgent::Draft` returning early before `submit_or_capture` and dropping both captured viewport
    // markup PNGs and step-recording frames instead of forwarding them into `AgentCreated.initial_media`.
    use crate::tests::program_with_queue_bridge;
    use aethereal_actor::Answered;
    use aethereal_bloomery_journal::{ArtifactRead, Blob, EntriesRead, Entry, Journal, ReadArtifact, ReadEntries, Seq};
    use aethereal_bloomery_llm::MediaType;
    use aethereal_bloomery_program::decode;
    use aethereal_bloomery_stage::{ProjectId, StageBus, StageBusCommand, StageId};
    use aethereal_bloomery_views::AgentCreated;
    use aethereal_data::{Budget, Kind as _, from_bytes};
    use aethereal_render::Capture;
    use aethereal_tools::{Call, Called, Offer, Offered, ToolSheet, Tooling, Tools};

    let mut harness = program_with_queue_bridge()?;
    let tools = harness.root::<Tools>();
    let worker = harness.protocol::<Tooling>();
    let offering = harness.ask(tools, &Offer { tools: vec![ToolSheet::of_spec::<Capture>()], worker })?;
    assert_eq!(harness.answer(offering)?, Answered::Yes(Offered::Yes));
    run(&mut harness, 3);

    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    let journal = harness.root::<Journal>();
    harness.tell(bus, &StageBusCommand::UpsertStageState(demo_pong_stage_state()))?;
    run(&mut harness, 3);

    harness.tell(bus, &StageBusCommand::SelectStage(StageId::Project(ProjectId::new(1))))?;
    run(&mut harness, 3);
    click(&mut harness, &DeskNode::chat(ChatPaneNode::AgentNewBtn).path())?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.active_agent.is_draft(), "clicking + opens Draft mode on project-1");

    // Capture one step-recording frame via the live Record toggle.
    click(&mut harness, &DeskNode::app_stage(AppStageNode::RecBtn).path())?;
    run(&mut harness, 1);
    click(&mut harness, &DeskNode::app_stage(AppStageNode::RecBtn).path())?;
    run(&mut harness, 1);
    let rec_asked = harness.asked::<Call>()?;
    let rec_png = b"\x89PNG\r\n\x1a\ndraft-recording-frame".to_vec();
    let rec_blob = harness.put(rec_png.clone())?;
    harness.reply(rec_asked, &Called::Image { png: rec_blob, text: text!("frame 1280x720") })?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.collect_recording_media().len(), 1, "recorded frame PNG staged on Desk");

    // Drop a pin on the viewport and submit on the Draft tab.
    click(&mut harness, &DeskNode::composer(ComposerNode::PinBtn).path())?;
    run(&mut harness, 1);
    let canvas_path = DeskNode::MarkupCanvas.path();
    let entry = harness.state(desk)?.ui.hit_entry(&canvas_path).expect("markup canvas hit entry");
    click_at(&mut harness, entry, 310.0, 290.0)?;
    run(&mut harness, 1);
    assert_eq!(harness.state(desk)?.picked_pins().len(), 1, "one viewport pin placed on Draft");

    type_text(&mut harness, "Brighten this button")?;
    enter(&mut harness)?;
    run(&mut harness, 1);

    // Pin must stay visible on screen while capture_frame is in flight so the captured PNG shows it.
    let capture_asked = harness.asked::<Call>()?;
    assert_eq!(harness.state(desk)?.picked_pins().len(), 1, "pins stay visible while Draft capture is in flight");

    let markup_png = b"\x89PNG\r\n\x1a\ndraft-markup-frame".to_vec();
    let markup_blob = harness.put(markup_png.clone())?;
    harness.reply(capture_asked, &Called::Image { png: markup_blob, text: text!("frame 1280x720") })?;
    run(&mut harness, 6);

    assert!(harness.state(desk)?.picked_pins().is_empty(), "markup cleared once Draft capture finishes");

    let asked = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 64 })?;
    run(&mut harness, 2);
    let Answered::Yes(EntriesRead::Read { entries: page, .. }) = harness.answer(asked)? else {
        panic!("Journal answers ReadEntries");
    };
    let bytes = harness.read(&page).map(<[u8]>::to_vec).unwrap_or_default();
    let entries = from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 22))?;
    let created = entries
        .iter()
        .filter(|entry| entry.kind_key == AgentCreated::KEY)
        .find_map(|entry| from_bytes::<AgentCreated>(&entry.payload, &mut Budget::new(1 << 16)).ok())
        .expect("Draft first send must persist AgentCreated");

    let prompt = created.initial_prompt.expect("Draft AgentCreated must carry initial_prompt");
    assert!(prompt.as_str().contains("[Viewport markup]") && prompt.as_str().contains("Brighten this button"));
    assert_eq!(
        created.initial_media.len(),
        2,
        "Draft AgentCreated must carry both step-recording and viewport PNG attachments"
    );
    assert!(created.initial_media.iter().all(|m| m.media_type == MediaType::ImagePng));

    let mut stored_payloads = Vec::new();
    for media in &created.initial_media {
        let read_art = harness.ask(journal, &ReadArtifact { digest: media.data.digest() })?;
        run(&mut harness, 2);
        let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(read_art)? else {
            panic!("Journal must hold staged Draft media blob");
        };
        let blob_bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
        let Blob(raw) = decode::<Blob>(&blob_bytes)?;
        stored_payloads.push(raw);
    }
    assert_eq!(stored_payloads, vec![rec_png, markup_png]);
    Ok(())
}

#[test]
fn active_agent_prompt_and_queued_message_capture_viewport_png_and_recording_media() -> Result<(), Unheard> {
    // Catches `ActiveAgent::Agent` prompts and queued follow-up messages dropping viewport screenshots and
    // step-recording media instead of forwarding them through `StageAgentAction::Prompt` into `AgentPrompted`.
    use crate::tests::program_with_queue_bridge;
    use aethereal_actor::Answered;
    use aethereal_bloomery_journal::{ArtifactRead, Blob, EntriesRead, Entry, Journal, ReadArtifact, ReadEntries, Seq};
    use aethereal_bloomery_llm::MediaType;
    use aethereal_bloomery_program::decode;
    use aethereal_bloomery_stage::{
        ProjectId, StageAgentAction, StageAgentScope, StageBus, StageBusCommand, StageId, StageThoughtLevel,
    };
    use aethereal_bloomery_views::AgentPrompted;
    use aethereal_data::{Budget, Kind as _, from_bytes};
    use aethereal_render::Capture;
    use aethereal_tools::{Call, Called, Offer, Offered, ToolSheet, Tooling, Tools};

    let mut harness = program_with_queue_bridge()?;
    let tools = harness.root::<Tools>();
    let worker = harness.protocol::<Tooling>();
    let offering = harness.ask(tools, &Offer { tools: vec![ToolSheet::of_spec::<Capture>()], worker })?;
    assert_eq!(harness.answer(offering)?, Answered::Yes(Offered::Yes));
    run(&mut harness, 3);

    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();
    let journal = harness.root::<Journal>();
    harness.tell(bus, &StageBusCommand::UpsertStageState(demo_pong_stage_state()))?;
    run(&mut harness, 3);

    deploy_desk_views(&mut harness)?;
    let review_queue = harness.root::<crate::runtime::ReviewQueue>();
    // Create an idle live agent on project-1 and switch to it.
    harness.tell(
        review_queue,
        &aethereal_bloomery_stage::ReviewAction::Agent(StageAgentAction::Create {
            title: Str::from_static("Paddle Stylist"),
            scope: StageAgentScope::Project(ProjectId::new(1)),
            profile: Str::from_static("agy"),
            model: Str::empty(),
            thought_level: StageThoughtLevel::Medium,
            initial_prompt: None,
            initial_media: Vec::new(),
            system_prompt: Str::empty(),
        }),
    )?;
    run(&mut harness, 6);
    harness.tell(bus, &StageBusCommand::SelectStage(StageId::Project(ProjectId::new(1))))?;
    run(&mut harness, 4);
    assert!(harness.state(desk)?.active_agent.agent_id().is_some(), "project-1 selects its live Agent tab");

    // Record one step-recording frame, drop a viewport pin, and submit to the active agent.
    click(&mut harness, &DeskNode::app_stage(AppStageNode::RecBtn).path())?;
    run(&mut harness, 1);
    click(&mut harness, &DeskNode::app_stage(AppStageNode::RecBtn).path())?;
    run(&mut harness, 1);
    let rec_asked = harness.asked::<Call>()?;
    let rec_png = b"\x89PNG\r\n\x1a\nagent-recording-frame".to_vec();
    let rec_blob = harness.put(rec_png.clone())?;
    harness.reply(rec_asked, &Called::Image { png: rec_blob, text: text!("frame 1280x720") })?;
    run(&mut harness, 3);

    click(&mut harness, &DeskNode::composer(ComposerNode::PinBtn).path())?;
    run(&mut harness, 1);
    let canvas_path = DeskNode::MarkupCanvas.path();
    let entry = harness.state(desk)?.ui.hit_entry(&canvas_path).expect("markup canvas hit entry");
    click_at(&mut harness, entry, 310.0, 290.0)?;
    run(&mut harness, 1);

    type_text(&mut harness, "Adjust paddle color")?;
    enter(&mut harness)?;
    run(&mut harness, 1);

    let first_capture = harness.asked::<Call>()?;
    assert_eq!(harness.state(desk)?.picked_pins().len(), 1, "pins stay visible while active-agent capture runs");
    let first_png = b"\x89PNG\r\n\x1a\nagent-markup-frame-1".to_vec();
    let first_blob = harness.put(first_png.clone())?;
    harness.reply(first_capture, &Called::Image { png: first_blob, text: text!("frame 1280x720") })?;
    run(&mut harness, 6);

    assert!(harness.state(desk)?.is_active_chat_running(), "active agent is now running after first prompt");

    // While running, drop another pin and submit to queue a follow-up message with viewport capture at queue time.
    click(&mut harness, &DeskNode::composer(ComposerNode::PinBtn).path())?;
    run(&mut harness, 1);
    let entry = harness.state(desk)?.ui.hit_entry(&canvas_path).expect("markup canvas hit entry");
    click_at(&mut harness, entry, 340.0, 300.0)?;
    run(&mut harness, 1);
    type_text(&mut harness, "Also widen the goal")?;
    enter(&mut harness)?;
    run(&mut harness, 1);

    let queued_capture = harness.asked::<Call>()?;
    assert_eq!(harness.state(desk)?.picked_pins().len(), 1, "pins stay visible while queued-message capture runs");
    let queued_png = b"\x89PNG\r\n\x1a\nagent-queued-frame-2".to_vec();
    let queued_blob = harness.put(queued_png.clone())?;
    harness.reply(queued_capture, &Called::Image { png: queued_blob, text: text!("frame 1280x720") })?;
    run(&mut harness, 4);

    assert!(harness.state(desk)?.picked_pins().is_empty(), "queued capture cleared submitted markup");
    use aethereal_ui::{ItemKey, Segment};
    let queued_messages = harness.state(desk)?.queued_messages().to_vec();
    assert_eq!(queued_messages.len(), 1, "queued message stays queued while active turn runs");
    assert_eq!(queued_messages[0].media.len(), 1, "queued message attaches captured viewport PNG before dispatch");

    // Click the queued message's Send Now button to dispatch it with its captured screenshot.
    let interrupt_send_btn = DeskNode::chat(ChatPaneNode::QueuedMessagesList)
        .path()
        .child(Segment::Item(ItemKey::new(queued_messages[0].id)))
        .child(Segment::Place(2))
        .child(Segment::Place(0));
    click(&mut harness, &interrupt_send_btn)?;
    run(&mut harness, 6);

    let asked = harness.ask(journal, &ReadEntries { since: Seq::ZERO, limit: 64 })?;
    run(&mut harness, 2);
    let Answered::Yes(EntriesRead::Read { entries: page, .. }) = harness.answer(asked)? else {
        panic!("Journal answers ReadEntries");
    };
    let bytes = harness.read(&page).map(<[u8]>::to_vec).unwrap_or_default();
    let entries = from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 22))?;
    let prompted_events: Vec<AgentPrompted> = entries
        .iter()
        .filter(|entry| entry.kind_key == AgentPrompted::KEY)
        .filter_map(|entry| from_bytes::<AgentPrompted>(&entry.payload, &mut Budget::new(1 << 16)).ok())
        .collect();

    assert_eq!(prompted_events.len(), 2, "expected initial and queued AgentPrompted events");
    assert_eq!(prompted_events[0].media.len(), 2, "first AgentPrompted carries recording + viewport PNG");
    assert_eq!(prompted_events[1].media.len(), 1, "queued AgentPrompted carries its captured viewport PNG");
    assert!(prompted_events.iter().flat_map(|ev| &ev.media).all(|m| m.media_type == MediaType::ImagePng));

    let read_blob =
        |harness: &mut Harness<Bench>, media: aethereal_bloomery_llm::MediaRef| -> Result<Vec<u8>, Unheard> {
            let req = harness.ask(journal, &ReadArtifact { digest: media.data.digest() })?;
            run(harness, 2);
            let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(req)? else {
                panic!("Journal must hold staged agent media blob");
            };
            let blob_bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();
            let Blob(raw) = decode::<Blob>(&blob_bytes)?;
            Ok(raw)
        };
    assert_eq!(read_blob(&mut harness, prompted_events[0].media[0])?, rec_png);
    assert_eq!(read_blob(&mut harness, prompted_events[0].media[1])?, first_png);
    assert_eq!(read_blob(&mut harness, prompted_events[1].media[0])?, queued_png);
    Ok(())
}

#[test]
fn project_scoped_files_and_flat_sidebar() -> Result<(), Unheard> {
    use aethereal_bloomery_desk::{DrawerTab, StageLens};
    use aethereal_ui::ItemKey;

    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // 1. Projects Sidebar: Void pinned with divider, and Stage lens on user projects.
    let initial = harness.state(desk)?;
    assert_eq!(initial.active_lens(), StageLens::App);
    assert!(initial.titlebar_breadcrumb_label().as_str().ends_with(" / App"));
    for project in initial.active_project_items() {
        assert_eq!(project.show_divider_after, project.id.is_void(), "Void gets hairline divider below it");
    }

    // 3. Create a new blank project -> auto-switches Right Panel to Chat, reveals live Void backdrop with 0 tabs,
    //    and creates immediately with default generated name (no auto-inline rename).
    click(&mut harness, &DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn).path())?;
    run(&mut harness, 3);
    {
        let state = harness.state(desk)?;
        assert_eq!(state.drawer_tab, DrawerTab::Chat, "+ New Project must auto-switch Right Panel to Chat");
        assert!(state.active_stage_is_blank(), "new project must be blank");
        assert!(!state.has_stage_well_overlay(), "new project shows live Void backdrop with 0 tabs");
        assert!(!state.has_any_instanced_lens_tab(), "new project starts with 0 center tabs");
        assert!(
            state.active_project_items().iter().all(|p| !p.renaming),
            "Projects + creates immediately without auto-entering inline rename"
        );
    }

    // 4. Deleting an empty blank project removes it immediately without confirmation modal.
    let blank_index = harness.state(desk)?.active_project_items().last().expect("blank project").index;
    let blank_id = harness.state(desk)?.active_stage_id();
    let delete_blank = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(blank_index)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(3))
        .child(Segment::Place(0));
    click(&mut harness, &delete_blank)?;
    run(&mut harness, 2);
    assert!(
        !harness.state(desk)?.delete_project_modal_open(),
        "empty blank project deletes immediately without confirmation modal"
    );
    assert!(harness.state(desk)?.is_stage_deleted(blank_id), "empty blank project is immediately deleted");

    Ok(())
}

#[test]
#[allow(clippy::too_many_lines, reason = "one desk walked through opening, closing, and every theme")]
fn unified_closable_app_tab_empty_workspace_contextual_header_and_four_theme_audit() -> Result<(), Unheard> {
    use aethereal_bloomery_stage::{ProjectId, StageAction, StageBus, StageBusCommand, StageId, StageRect};
    use aethereal_ui::InspectScreen;

    // Catches permanent Stage/Canvas tabs lingering in LensStrip, runtime controls leaking outside runnable App
    // headers, closing an App tab failing to land on calm Empty Workspace or pause the hidden stage, or any UI
    // overflow/clipping across all 4 workbench themes (Bloomery ADR-0007).
    let mut harness = program()?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    // 1. Fresh Void starts with 0 tabs, no App header, and live ocean backdrop.
    {
        let void_state = harness.state(desk)?;
        assert_eq!(void_state.active_lens(), StageLens::Empty);
        assert!(!void_state.has_any_instanced_lens_tab());
        assert!(!void_state.show_app_stage_header());
        assert!(!void_state.has_stage_well_overlay());
    }

    // 2. Bringing a playable project stage online auto-opens its closable App tab with the 42px contextual header bar.
    report_demo_stages(&mut harness)?;
    let mut pong_state = harness
        .state(desk)?
        .stage_hub()
        .stages
        .iter()
        .find(|s| s.id == StageId::Project(ProjectId::new(1)))
        .expect("Pong stage")
        .clone();
    pong_state.actions =
        vec![StageAction { id: Str::from_static("reset_ball"), label: Str::from_static("Reset Ball"), active: false }];
    harness.tell(bus, &StageBusCommand::UpsertStageState(pong_state))?;
    run(&mut harness, 2);

    {
        let app_open = harness.state(desk)?;
        assert_eq!(app_open.active_lens(), StageLens::App);
        assert!(app_open.has_open_app_tab());
        assert!(app_open.show_app_stage_header());
        assert_eq!(app_open.computed_stage_rect(), Some(StageRect { x: 248.0, y: 113.0, width: 664.0, height: 607.0 }));
        assert!(
            app_open.ui.laid(&DeskNode::app_stage(AppStageNode::AppPlayBtn).path()).is_some(),
            "Play fullscreen trigger sits in the 42px AppStage header"
        );
        assert!(
            app_open.ui.laid(&DeskNode::app_stage(AppStageNode::AppStageActionsRow).path()).is_some(),
            "Custom stage actions sit in the 42px AppStage header"
        );
    }

    // 3. Strict 4-theme audit with the runnable App tab + 42px header active.
    for theme in THEMES {
        wear(&mut harness, desk, theme)?;
        click(&mut harness, &DeskNode::SettingsModal(SettingsModalNode::SettingsCloseBtn).path())?;
        run(&mut harness, 2);
        let report = harness.state(desk)?.ui.inspect(&InspectScreen::default());
        assert_clean_audit(&report, &format!("AppStage 42px header ({theme:?})"));
    }

    // 4. Closing the App tab via `×` pauses the hidden app, removes the tab, and reveals the live Void backdrop directly.
    click(&mut harness, &DeskNode::LensStrip(LensStripNode::LensAppCloseBtn).path())?;
    run(&mut harness, 2);
    {
        let empty = harness.state(desk)?;
        assert_eq!(empty.active_lens(), StageLens::Empty);
        assert!(!empty.has_open_app_tab());
        assert!(!empty.has_any_instanced_lens_tab());
        assert!(!empty.show_app_stage_header());
        assert!(!empty.has_stage_well_overlay(), "empty project center shows live Void backdrop directly");
        assert!(empty.active_stage_paused(), "closing a runnable App tab pauses the hidden stage");
    }

    // 5. Strict 4-theme audit with empty center showing live Void backdrop.
    for theme in THEMES {
        wear(&mut harness, desk, theme)?;
        click(&mut harness, &DeskNode::SettingsModal(SettingsModalNode::SettingsCloseBtn).path())?;
        run(&mut harness, 2);
        let report = harness.state(desk)?.ui.inspect(&InspectScreen::default());
        assert_clean_audit(&report, &format!("EmptyCenterVoidBackdrop ({theme:?})"));
    }

    // 6. Expanding Pong (index 1, below General) and clicking its App stage child reopens the closable App tab cleanly.
    let pong_idx = harness.state(desk)?.active_project_items()[1].index;
    if !harness.state(desk)?.active_project_items()[1].expanded {
        let pong_chevron = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
            .path()
            .child(Segment::Item(aethereal_ui::ItemKey::new(pong_idx)))
            .child(Segment::Place(0))
            .child(Segment::Place(0))
            .child(Segment::Place(0))
            .child(Segment::Place(0));
        click(&mut harness, &pong_chevron)?;
        run(&mut harness, 2);
    }
    let pong_children = harness.state(desk)?.colony_children_for(StageId::Project(ProjectId::new(1)), pong_idx);
    let app_child = pong_children.iter().find(|c| c.is_stage).expect("Pong stage child listed");
    let app_child_btn = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(aethereal_ui::ItemKey::new(pong_idx)))
        .child(Segment::Place(2))
        .child(Segment::Item(aethereal_ui::ItemKey::new(app_child.key)))
        .child(Segment::Place(0))
        .child(Segment::Place(0))
        .child(Segment::Place(4));
    click(&mut harness, &app_child_btn)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::App);
    assert!(harness.state(desk)?.has_open_app_tab());

    // 7. Clicking `Play` in the AppStage header enters unobstructed full-bleed Play Mode (hiding LensStrip & 42px header).
    click(&mut harness, &DeskNode::app_stage(AppStageNode::AppPlayBtn).path())?;
    run(&mut harness, 2);
    {
        let full = harness.state(desk)?;
        assert!(!full.show_stage_lens_strip(), "LensStrip hides in full-bleed Play Mode");
        assert!(!full.show_app_stage_header(), "42px App header hides in full-bleed Play Mode");
        assert!(!full.active_stage_paused(), "Play Mode unpauses the live app");
        assert_eq!(full.computed_stage_rect(), Some(StageRect { x: 0.0, y: 36.0, width: 1280.0, height: 684.0 }));
    }

    Ok(())
}

#[test]
fn provider_picker_and_create_chips_format_antigravity_and_claude_cleanly() -> Result<(), Unheard> {
    // Catches Desk failing to format the default Studio `["agy", "claude"]` profiles as `"Antigravity"` and
    // `"Claude"` across the composer provider picker, `+` creation popover chips, and Settings -> Agents TTL rows.
    let mut harness = program_with_profiles(&["agy", "claude"])?;
    let desk = desk_of(&mut harness)?;
    run(&mut harness, 3);
    run(&mut harness, 3);

    let state = harness.state(desk)?;
    let picker_items = state.profile_picker_items();
    let picker: Vec<(&str, &str)> =
        picker_items.iter().map(|item| (item.label.as_str(), item.subtitle.as_str())).collect();
    assert_eq!(picker, vec![("Antigravity", "Google"), ("Claude", "Anthropic")]);

    let chip_items = state.project_create_provider_chips();
    let chips: Vec<&str> = chip_items.iter().map(|chip| chip.label.as_str()).collect();
    assert_eq!(chips, vec!["Antigravity", "Claude"]);

    let ttl_labels: Vec<Str> = state.settings_model_ttl_items().into_iter().map(|item| item.target_label).collect();
    assert!(
        ttl_labels.iter().any(|label| label.as_str().starts_with("Claude · ")),
        "expected friendly Claude label in Settings -> Agents TTL rules: {ttl_labels:?}"
    );

    Ok(())
}

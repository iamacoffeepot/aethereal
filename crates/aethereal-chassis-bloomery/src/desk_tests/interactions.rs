//! End-to-end tests for X-Ray Escape/toggle-off/token sync, per-tab/per-project composer draft isolation,
//! deduplicated scrollable model picker & locked provider chip, scrollable chat tabs & draft menu,
//! true `F1` Play Mode with symmetric reopen tabs & 1024px clamping, and inline queued-patch chat CTAs.

use super::stress::click_node;
use super::{click, click_at, hover, report_demo_stages, sample_pr4_agents, sample_sabi_review_patch, type_text};
use crate::tests::{Bench, desk_of, program, run, window_of};
use aethereal_acp::protocol::SessionUpdate;
use aethereal_bloomery_acp::{AcpStreamEvent, ReportedModels, ReportedModes, StreamEvent};
use aethereal_bloomery_desk::{
    ActiveAgent, ChatPaneNode, ComposerNode, DeskNode, DrawerTab, EffortLevel, LensStripNode, PlayModeSavedRails,
    ProjectsSidebarNode, SessionModelChoice, TitlebarNode, ToolMode, Visibility,
};
use aethereal_bloomery_llm::{AgentProfileName, ExternalSessionId, ModelId};
use aethereal_bloomery_stage::{
    AgentId, HeadRef, ProjectId, StageAgentPhase, StageBus, StageId, StageQueueSync, SteeringCadence,
};
use aethereal_bloomery_views::agent_wire_session_id;
use aethereal_data::{Str, text};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_ui::{Focus, ItemKey, Resize, Segment, Viewport};
use aethereal_window::{KeyEvent, Keyed};

fn drop_spot_via_ui(harness: &mut Harness<Bench>, x: f32, y: f32) -> Result<(), Unheard> {
    let desk = desk_of(harness)?;
    click_node(harness, DeskNode::composer(ComposerNode::PinBtn))?;
    let entry = harness.state(desk)?.ui.hit_entry(&DeskNode::MarkupCanvas.path()).expect("MarkupCanvas hit entry");
    click_at(harness, entry, x, y)?;
    run(harness, 2);
    Ok(())
}

fn send_key(harness: &mut Harness<Bench>, code: &'static str, key: &'static str) -> Result<(), Unheard> {
    let window = window_of(harness)?;
    let desk = desk_of(harness)?;
    harness.tell(
        desk,
        &Keyed {
            window,
            entry: 0,
            event: KeyEvent::KeyDown { code: Str::from_static(code), key: Str::from_static(key), repeat: false },
        },
    )?;
    run(harness, 2);
    Ok(())
}

#[test]
fn xray_escape_toggle_off_cancel_pill_and_chip_token_sync() -> Result<(), Unheard> {
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // Enter X-Ray mode via <> button.
    click_node(&mut harness, DeskNode::composer(ComposerNode::InspectBtn))?;
    assert_eq!(harness.state(desk)?.tool, ToolMode::Inspect);
    assert!(
        harness.state(desk)?.ui.laid(&DeskNode::XrayCancelBtn.path()).is_some(),
        "floating X-Ray cancel pill lays out while X-Ray is active"
    );

    // Global Escape exits X-Ray immediately without attaching any pin.
    send_key(&mut harness, "Escape", "Escape")?;
    assert_eq!(harness.state(desk)?.tool, ToolMode::None, "Escape cancels X-Ray mode");
    assert!(harness.state(desk)?.picked_pins().is_empty(), "Escape attaches zero pins");
    assert!(harness.state(desk)?.state.draft().is_empty());

    // Re-enter X-Ray and click <> while InspectOverlay covers the screen -> exits cleanly without self-picking.
    click_node(&mut harness, DeskNode::composer(ComposerNode::InspectBtn))?;
    assert_eq!(harness.state(desk)?.tool, ToolMode::Inspect);
    let (overlay_entry, inspect_center) = {
        let state = harness.state(desk)?;
        let overlay = state.ui.hit_entry(&DeskNode::InspectOverlay.path()).expect("InspectOverlay hit entry");
        let btn = state.ui.laid(&DeskNode::composer(ComposerNode::InspectBtn).path()).expect("InspectBtn laid");
        (overlay, (btn.rect.min + btn.rect.max) * 0.5)
    };
    click_at(&mut harness, overlay_entry, inspect_center.x, inspect_center.y)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.tool, ToolMode::None, "clicking <> while active toggles X-Ray off");
    assert!(harness.state(desk)?.picked_pins().is_empty(), "clicking <> never self-picks InspectBtn");

    // Re-enter X-Ray and click the floating Exit X-Ray (Esc) pill.
    click_node(&mut harness, DeskNode::composer(ComposerNode::InspectBtn))?;
    assert_eq!(harness.state(desk)?.tool, ToolMode::Inspect);
    click_node(&mut harness, DeskNode::XrayCancelBtn)?;
    assert_eq!(harness.state(desk)?.tool, ToolMode::None, "clicking Exit X-Ray pill cancels X-Ray");
    assert!(harness.state(desk)?.picked_pins().is_empty());

    // Drop two pins, verify chips & prompt tokens stay in sync on single-chip X removal and Clear Markup.
    drop_spot_via_ui(&mut harness, 120.0, 120.0)?;
    drop_spot_via_ui(&mut harness, 200.0, 160.0)?;
    let (first_chip_id, first_label, second_label) = {
        let state = harness.state(desk)?;
        let pins = state.picked_pins();
        assert_eq!(pins.len(), 2);
        assert!(state.state.draft().contains(pins[0].label.as_str()));
        assert!(state.state.draft().contains(pins[1].label.as_str()));
        let chips = state.attachment_chips();
        assert_eq!(chips.len(), 2);
        (chips[0].id, pins[0].label.clone(), pins[1].label.clone())
    };

    // Click X on the first pin chip -> strips matching :token: cleanly from the draft.
    let first_remove_btn = DeskNode::composer(ComposerNode::MarkupChips)
        .path()
        .child(Segment::Item(ItemKey::new(first_chip_id)))
        .child(Segment::Place(0))
        .child(Segment::Place(3));
    click(&mut harness, &first_remove_btn)?;
    run(&mut harness, 2);
    {
        let state = harness.state(desk)?;
        assert_eq!(state.picked_pins().len(), 1);
        assert!(
            !state.state.draft().contains(first_label.as_str()),
            "removing chip strips its :token: from composer draft: {:?}",
            state.state.draft()
        );
        assert!(state.state.draft().contains(second_label.as_str()));
    }

    // Click Clear Markup -> removes remaining chip AND strips its :token: from the draft.
    click_node(&mut harness, DeskNode::composer(ComposerNode::ClearBtn))?;
    run(&mut harness, 2);
    let cleared = harness.state(desk)?;
    assert!(cleared.picked_pins().is_empty());
    assert!(
        !cleared.state.draft().contains(second_label.as_str()),
        "Clear Markup leaves zero orphan :token: strings in draft: {:?}",
        cleared.state.draft()
    );
    Ok(())
}

#[test]
fn composer_draft_is_isolated_across_chat_tabs_and_projects() -> Result<(), Unheard> {
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // Switch to Project 1 (Bubble Shiba) and draft text + pin + MD preview on Main.
    let project_1 = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(1)))
        .child(Segment::Place(0))
        .child(Segment::Place(0));
    click(&mut harness, &project_1)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.active_stage_id(), StageId::Project(ProjectId::new(1)));

    type_text(&mut harness, "Draft for project main")?;
    drop_spot_via_ui(&mut harness, 140.0, 140.0)?;
    click_node(&mut harness, DeskNode::composer(ComposerNode::MdBtn))?;
    run(&mut harness, 2);
    let main_draft_text = Str::copy_str(harness.state(desk)?.state.draft());
    assert!(main_draft_text.contains("Draft for project main"));
    assert_eq!(harness.state(desk)?.picked_pins().len(), 1);
    assert!(harness.state(desk)?.is_markdown_rendered());

    // Open a new chat tab (+ New chat) -> brand-new empty raw draft with zero leaked pins or MD mode.
    click_node(&mut harness, DeskNode::chat(ChatPaneNode::AgentNewBtn))?;
    run(&mut harness, 2);
    let tab1_agent = harness.state(desk)?.active_agent();
    assert!(matches!(tab1_agent, ActiveAgent::Draft(_)));
    assert!(harness.state(desk)?.state.draft().is_empty(), "new chat tab starts with empty draft");
    assert!(harness.state(desk)?.picked_pins().is_empty(), "new chat tab starts with zero leaked pins");
    assert!(harness.state(desk)?.is_markdown_raw(), "new chat tab starts in raw edit mode");

    type_text(&mut harness, "Draft on tab 1")?;
    run(&mut harness, 1);

    // Switch back to first tab (Chat 1) -> restores original text, pin, and MD preview state.
    let first_tab_key = harness.state(desk)?.open_agent_tab_items()[0].key;
    let main_tab = DeskNode::chat(ChatPaneNode::AgentTabsStrip)
        .path()
        .child(Segment::Item(ItemKey::new(first_tab_key)))
        .child(Segment::Place(0))
        .child(Segment::Place(0));
    click(&mut harness, &main_tab)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.state.draft(), main_draft_text.as_str());
    assert_eq!(harness.state(desk)?.picked_pins().len(), 1);
    assert!(harness.state(desk)?.is_markdown_rendered());

    // Switch project to Void -> completely isolated empty draft.
    let void_row = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(0)))
        .child(Segment::Place(0))
        .child(Segment::Place(0));
    click(&mut harness, &void_row)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.active_stage_id(), StageId::Void);
    assert!(harness.state(desk)?.state.draft().is_empty(), "switching to Void isolates draft");
    assert!(harness.state(desk)?.picked_pins().is_empty());
    assert!(harness.state(desk)?.is_markdown_raw());
    type_text(&mut harness, "Void draft only")?;
    run(&mut harness, 1);

    // Switch back to Project 1 -> restores Project 1 Main draft cleanly, and tab 1 still keeps its own draft.
    click(&mut harness, &project_1)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.state.draft(), main_draft_text.as_str());
    assert_eq!(harness.state(desk)?.picked_pins().len(), 1);
    assert!(harness.state(desk)?.is_markdown_rendered());

    let ActiveAgent::Draft(draft_id) = tab1_agent else {
        unreachable!();
    };
    let tab1_key = harness
        .state(desk)?
        .open_agent_tab_items()
        .into_iter()
        .find(|item| item.key != first_tab_key)
        .expect("second draft tab present")
        .key;
    assert!(tab1_key != 0 && draft_id != 0);
    let tab1_node = DeskNode::chat(ChatPaneNode::AgentTabsStrip)
        .path()
        .child(Segment::Item(ItemKey::new(tab1_key)))
        .child(Segment::Place(0))
        .child(Segment::Place(0));
    click(&mut harness, &tab1_node)?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.state.draft(), "Draft on tab 1");
    assert!(harness.state(desk)?.picked_pins().is_empty());
    assert!(harness.state(desk)?.is_markdown_raw());
    Ok(())
}

fn sample_suffixed_acp_models() -> Vec<ModelId> {
    [
        "claude-sonnet-5-5-low",
        "claude-sonnet-5-5-medium",
        "claude-sonnet-5-5-high",
        "claude-sonnet-5-5-xhigh",
        "claude-opus-5-5-low",
        "claude-opus-5-5-medium",
        "claude-opus-5-5-high",
        "gemini-4-neon-low",
        "gemini-4-neon-medium",
        "gemini-4-neon-high",
        "gpt-5-4-low",
        "gpt-5-4-medium",
        "gpt-5-4-high",
        "codex-mini-low",
        "codex-mini-high",
        "haiku-4-5",
    ]
    .into_iter()
    .map(|name| ModelId::parse(name).expect("valid model id"))
    .collect()
}

#[test]
fn model_picker_deduplicates_clamps_in_1024x700_and_locks_provider_after_send() -> Result<(), Unheard> {
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    // Resize to compact 1024x700 viewport.
    harness.tell(desk, &Resize { viewport: Viewport::window(1024, 700, 1.0) })?;
    run(&mut harness, 2);

    // Sync an agent and report 16 effort-suffixed models across 4 families.
    let mut agents = sample_pr4_agents();
    agents[0].phase = StageAgentPhase::Idle;
    harness.tell(
        bus,
        &StageQueueSync {
            agents,
            workers: Vec::new(),
            patches: Vec::new(),
            steering_cadence: SteeringCadence::PerCompile,
            available_profiles: vec![Str::from_static("agy"), Str::from_static("claude")],
            ..Default::default()
        },
    )?;
    run(&mut harness, 2);

    let agent1_tab = DeskNode::chat(ChatPaneNode::AgentTabsStrip)
        .path()
        .child(Segment::Item(ItemKey::new(1)))
        .child(Segment::Place(0))
        .child(Segment::Place(0));
    click(&mut harness, &agent1_tab)?;
    run(&mut harness, 2);

    // On a live existing session (Agent 1), provider chip is locked and non-interactive.
    {
        let state = harness.state(desk)?;
        assert!(state.is_active_provider_locked());
        assert!(state.ui.laid(&DeskNode::composer(ComposerNode::ProviderBtn).path()).is_none());
        assert!(state.ui.laid(&DeskNode::composer(ComposerNode::ProviderLockedChip).path()).is_some());
        assert!(state.composer_provider_tooltip().contains("Provider locked"));
    }

    let available = sample_suffixed_acp_models();
    let current = ModelId::parse("claude-sonnet-5-5-high").expect("valid model id");
    let session =
        agent_wire_session_id(AgentId::new(1).session(1)).map_err(|why| Unheard::Program(format!("{why:?}")))?;
    harness.tell(
        desk,
        &AcpStreamEvent {
            session,
            event: StreamEvent::SessionConnected {
                profile: AgentProfileName::parse("agy").expect("profile"),
                external_session_id: ExternalSessionId::parse("ext-dedup").expect("ext"),
                models: ReportedModels::Known { current, available },
                modes: ReportedModes::Unspecified,
            },
        },
    )?;
    run(&mut harness, 2);

    // 16 suffixed ACP models collapse cleanly to 6 base families, and label never shows "...-high Med".
    {
        let state = harness.state(desk)?;
        assert_eq!(state.model_submenu_items().len(), 6, "16 effort-suffixed entries deduplicate to 6 families");
        assert_eq!(state.composer_model_label().as_str(), "claude-sonnet-5-5");
        assert_eq!(state.composer_effort_label(), "High");
    }

    // Open model picker popover and verify it stays strictly within 1024x700 and below the 36px titlebar.
    click_node(&mut harness, DeskNode::composer(ComposerNode::EffortBtn))?;
    run(&mut harness, 2);
    let popover_rect = harness
        .state(desk)?
        .ui
        .laid(&DeskNode::composer(ComposerNode::EffortPopover).path())
        .expect("effort_popover laid out")
        .rect;
    assert!(popover_rect.min.y >= 36.0, "model popover never overlaps top 36px titlebar at 1024x700: {popover_rect:?}");
    assert!(popover_rect.max.y <= 700.0 + 0.5, "model popover bottom stays within 700px viewport: {popover_rect:?}");

    // Hover family #2 (claude-opus-5-5) and select Low -> resolves directly to claude-opus-5-5-low.
    let opus_popup = DeskNode::composer(ComposerNode::ModelPickerList).path().child(Segment::Item(ItemKey::new(2)));
    let opus_btn = opus_popup.child(Segment::Place(0));
    let opus_low = opus_popup.child(Segment::Place(1)).child(Segment::Place(3));
    hover(&mut harness, &opus_btn)?;
    run(&mut harness, 2);
    let flyout_rect =
        harness.state(desk)?.ui.laid(&opus_popup.child(Segment::Place(1))).expect("effort flyout laid out").rect;
    assert!(
        flyout_rect.max.x <= popover_rect.min.x + 1.0,
        "effort flyout opens cleanly to the left without border collision: flyout={flyout_rect:?} popover={popover_rect:?}"
    );
    assert!(flyout_rect.max.y <= 700.0 + 0.5, "effort flyout stays inside viewport height");

    click(&mut harness, &opus_low)?;
    run(&mut harness, 2);
    assert_eq!(
        harness.state(desk)?.selected_model(),
        &SessionModelChoice::Explicit(Str::from_static("claude-opus-5-5-low"))
    );
    assert_eq!(harness.state(desk)?.effective_effort(), EffortLevel::Low);
    Ok(())
}

#[test]
fn chat_tabs_scroll_with_readable_min_width_sequential_names_draft_menu_and_history_focus() -> Result<(), Unheard> {
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // Open 6 new draft tabs without sending.
    for _ in 0..6 {
        click_node(&mut harness, DeskNode::chat(ChatPaneNode::AgentNewBtn))?;
    }
    run(&mut harness, 2);

    let tabs = harness.state(desk)?.open_agent_tab_items();
    assert_eq!(tabs.len(), 7, "7 sequential project draft tabs");
    for (idx, tab) in tabs.iter().enumerate() {
        assert_eq!(
            tab.title.as_str(),
            format!("Chat {}", idx + 1),
            "tabs keep sequential Chat N labels and never silently rename to New chat"
        );
    }

    // Every tab keeps >= 80px width inside the horizontally scrollable tab strip (never dot-stubs).
    let strip = DeskNode::chat(ChatPaneNode::AgentTabsStrip).path();
    for tab in &tabs {
        let tab_path = strip.child(Segment::Item(ItemKey::new(tab.key)));
        let laid =
            harness.state(desk)?.ui.laid(&tab_path).expect("each open tab in horizontal scroll strip is laid out");
        assert!(laid.rect.width() >= 80.0, "tab {:?} width {:.1}px must stay >= 80px", tab.title, laid.rect.width());
    }

    // Active draft tab (Chat 6) has a working `...` button that opens its menu with Rename chat.
    let active_draft = tabs.last().expect("active draft tab");
    assert!(active_draft.show_more_btn, "active draft tab shows working `...` menu button");
    assert!(active_draft.can_rename, "active draft tab supports inline rename");
    let more_popup =
        strip.child(Segment::Item(ItemKey::new(active_draft.key))).child(Segment::Place(0)).child(Segment::Place(1));
    click(&mut harness, &more_popup)?;
    run(&mut harness, 2);
    let rename_btn = more_popup.child(Segment::Place(1)).child(Segment::Place(2));
    click(&mut harness, &rename_btn)?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.is_renaming_agent(), "clicking Rename chat on draft tab opens rename bar");

    // Cancel rename and open CHAT HISTORY -> Filter chats... input is automatically focused.
    send_key(&mut harness, "Escape", "Escape")?;
    assert!(!harness.state(desk)?.is_renaming_agent());
    click_node(&mut harness, DeskNode::chat(ChatPaneNode::AgentHistoryBtn))?;
    run(&mut harness, 2);
    let search_path = DeskNode::chat(ChatPaneNode::AgentHistorySearchInput).path();
    assert_eq!(
        harness.state(desk)?.ui.table().focus(),
        &Focus::On(search_path),
        "opening CHAT HISTORY auto-focuses the Filter chats search input"
    );
    Ok(())
}

#[test]
fn f1_true_play_mode_toggles_both_rails_shows_symmetric_reopen_tabs_and_clamps_1024() -> Result<(), Unheard> {
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // Switch to a project so lens strip is active, and resize to 1024x700.
    let project_1 = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList)
        .path()
        .child(Segment::Item(ItemKey::new(1)))
        .child(Segment::Place(0))
        .child(Segment::Place(0));
    click(&mut harness, &project_1)?;
    harness.tell(desk, &Resize { viewport: Viewport::window(1024, 700, 1.0) })?;
    run(&mut harness, 2);

    // At 1024x700 with both rails open, responsive clamping guarantees Center Stage >= 50% (>= 512px).
    let stage_before = harness.state(desk)?.computed_stage_rect().expect("stage rect at 1024x700");
    assert!(
        stage_before.width >= 512.0,
        "center stage width {:.1}px must remain >= 50% (512px) at 1024x700",
        stage_before.width
    );
    assert!(harness.state(desk)?.projects_sidebar_open);
    assert_eq!(harness.state(desk)?.state.visibility(), Visibility::Open);
    assert!(harness.state(desk)?.ui.laid(&DeskNode::LensStrip(LensStripNode::StageLensStrip).path()).is_some());

    // Press F1 -> true Play Mode collapses BOTH Projects sidebar and Right panel, hides lens strip,
    // and exposes symmetric left (`>`) and right (`<`) edge reopen pull-tabs.
    send_key(&mut harness, "F1", "F1")?;
    {
        let state = harness.state(desk)?;
        assert!(!state.projects_sidebar_open, "F1 Play Mode collapses Projects sidebar");
        assert_eq!(state.state.visibility(), Visibility::Minimized, "F1 Play Mode collapses Right panel");
        assert_eq!(
            state.play_mode_saved_rails,
            PlayModeSavedRails::Saved { projects_open: true, right_panel_open: true }
        );
        assert!(
            state.ui.laid(&DeskNode::LensStrip(LensStripNode::StageLensStrip).path()).is_none(),
            "Play Mode hides lens strip for full-bleed stage"
        );
        let left_tab = state
            .ui
            .laid(&DeskNode::ProjectsEdgeBtn.path())
            .expect("symmetric left-edge '>' reopen tab laid out when Projects is collapsed");
        let right_tab = state
            .ui
            .laid(&DeskNode::PillBtn.path())
            .expect("right-edge '<' reopen tab laid out when Right panel is collapsed");
        assert!(
            (left_tab.rect.min.x - 6.0).abs() <= 1.0,
            "left reopen tab sits symmetrically 6px from left viewport edge: {:?}",
            left_tab.rect
        );
        assert!(
            (1024.0 - right_tab.rect.max.x - 6.0).abs() <= 1.0,
            "right reopen tab sits symmetrically 6px from right viewport edge: {:?}",
            right_tab.rect
        );
        assert!(
            (left_tab.rect.min.y - right_tab.rect.min.y).abs() <= 1.0,
            "left and right edge reopen tabs align vertically: left={:?} right={:?}",
            left_tab.rect,
            right_tab.rect
        );
        let stage_play = state.computed_stage_rect().expect("full-bleed stage rect");
        assert!((stage_play.width - 1024.0).abs() < 1.0, "Play Mode gives full 1024px stage width");
    }

    // Press F1 again -> restores both saved rails cleanly.
    send_key(&mut harness, "F1", "F1")?;
    {
        let state = harness.state(desk)?;
        assert!(state.projects_sidebar_open, "second F1 restores Projects sidebar");
        assert_eq!(state.state.visibility(), Visibility::Open, "second F1 restores Right panel");
        assert_eq!(state.play_mode_saved_rails, PlayModeSavedRails::Inactive);
    }

    // Independent toggle + left-edge reopen tab: collapse Projects alone, then reopen via ProjectsEdgeBtn.
    click_node(&mut harness, DeskNode::Titlebar(TitlebarNode::ProjectsSidebarBtn))?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.projects_sidebar_open);
    assert_eq!(harness.state(desk)?.state.visibility(), Visibility::Open);
    click_node(&mut harness, DeskNode::ProjectsEdgeBtn)?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.projects_sidebar_open, "left-edge '>' pull-tab reopens Projects sidebar");
    Ok(())
}

#[test]
fn queued_patch_chat_card_shows_inline_preview_and_review_actions() -> Result<(), Unheard> {
    let mut harness = program()?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let bus = harness.root::<StageBus>();

    let mut agents = sample_pr4_agents();
    agents[0].phase = StageAgentPhase::Idle;
    let mut ready_patch = sample_sabi_review_patch();
    ready_patch.branch = HeadRef::DeskAgent(AgentId::new(1));
    harness.tell(
        bus,
        &StageQueueSync {
            agents,
            workers: Vec::new(),
            patches: vec![ready_patch],
            steering_cadence: SteeringCadence::PerCompile,
            available_profiles: vec![Str::from_static("agy")],
            ..Default::default()
        },
    )?;
    run(&mut harness, 2);

    // Switch to Agent 1 and emit a completed stage_queue_patch tool call so Chat renders a Queued patch card.
    let agent1_tab = DeskNode::chat(ChatPaneNode::AgentTabsStrip)
        .path()
        .child(Segment::Item(ItemKey::new(1)))
        .child(Segment::Place(0))
        .child(Segment::Place(0));
    click(&mut harness, &agent1_tab)?;
    run(&mut harness, 2);

    let session =
        agent_wire_session_id(AgentId::new(1).session(1)).map_err(|why| Unheard::Program(format!("{why:?}")))?;
    harness.tell(
        desk,
        &AcpStreamEvent {
            session,
            event: StreamEvent::Update(SessionUpdate::ToolCall {
                session_id: Str::from_static("agent-1-g1"),
                tool_call_id: Str::from_static("tc-queue-77"),
                name: Some(Str::from_static("stage_queue_patch")),
                title: text!("Queued patch"),
                kind: None,
                status: Some(Str::from_static("completed")),
                raw_input: None,
            }),
        },
    )?;
    run(&mut harness, 2);

    // Verify ChatItem carries queued patch metadata and exposes inline Preview + Review in Queue buttons.
    let chat_msg_id = {
        let state = harness.state(desk)?;
        let item = state
            .chat_items()
            .into_iter()
            .find(|item| item.has_queued_patch)
            .expect("Queued patch tool card exposes inline Preview / Review in Queue CTA");
        assert_eq!(item.queued_patch_id, 77);
        item.id
    };

    // Click inline "Review in Queue" CTA directly on the Chat tool card.
    let cta_row = DeskNode::chat_col()
        .path()
        .child(Segment::Item(ItemKey::new(chat_msg_id)))
        .child(Segment::Place(2))
        .child(Segment::Place(0))
        .child(Segment::Place(2));
    let preview_btn = cta_row.child(Segment::Place(0));
    let review_btn = cta_row.child(Segment::Place(1));
    assert!(harness.state(desk)?.ui.laid(&preview_btn).is_some(), "inline Preview button laid out in Chat");
    assert!(harness.state(desk)?.ui.laid(&review_btn).is_some(), "inline Review in Queue button laid out in Chat");

    click(&mut harness, &review_btn)?;
    run(&mut harness, 2);
    assert_eq!(
        harness.state(desk)?.drawer_tab,
        DrawerTab::Queue,
        "clicking inline Review in Queue jumps straight to the Queue drawer"
    );
    Ok(())
}

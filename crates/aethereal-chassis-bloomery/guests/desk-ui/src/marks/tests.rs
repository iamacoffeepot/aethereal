//! Verification that every desk SVG mark is unique and blossom animation eases cleanly.

use super::{
    Document, PETAL_TURN, agent_done, agent_ephemeral, agent_error, agent_paused, agent_persistent, agent_thinking,
    archive, bloom_turn, blossom, code_file, drawer_panel, file, folder, fullscreen, git_branch, history, inbox,
    more_horizontal, panel_collapse, pause, play, pop_out, provider_antigravity, provider_claude, provider_codex,
    provider_gemini, provider_generic, reload, seal, stage_square, stamens,
};
use aethereal_lattice::icons::Icon;
use aethereal_ui::prelude::SvgSource;

const TOOLBAR: [Icon; 7] = [Icon::Pen, Icon::Arrow, Icon::Box, Icon::Pick, Icon::Inspect, Icon::Clear, Icon::Send];

#[test]
fn each_mark_hands_out_its_own_document_and_no_two_share_one() {
    let handed = [
        (Document::SealHero, seal(true)),
        (Document::Seal, seal(false)),
        (Document::Blossom, blossom()),
        (Document::Stamens, stamens()),
        (Document::Play, play()),
        (Document::Pause, pause()),
        (Document::PanelRightClose, panel_collapse(false)),
        (Document::PanelLeftClose, panel_collapse(true)),
        (Document::DrawerPanel, drawer_panel()),
        (Document::Reload, reload()),
        (Document::Archive, archive()),
        (Document::PopOut, pop_out()),
        (Document::MoreHorizontal, more_horizontal()),
        (Document::Folder, folder()),
        (Document::File, file()),
        (Document::GitBranch, git_branch()),
        (Document::History, history()),
        (Document::ProviderAntigravity, provider_antigravity()),
        (Document::ProviderClaude, provider_claude()),
        (Document::ProviderCodex, provider_codex()),
        (Document::ProviderGemini, provider_gemini()),
        (Document::ProviderGeneric, provider_generic()),
        (Document::StageSquare, stage_square()),
        (Document::AgentPersistent, agent_persistent()),
        (Document::AgentEphemeral, agent_ephemeral()),
        (Document::AgentThinking, agent_thinking()),
        (Document::AgentDone, agent_done()),
        (Document::AgentPaused, agent_paused()),
        (Document::AgentError, agent_error()),
        (Document::CodeFile, code_file()),
        (Document::Inbox, inbox()),
        (Document::Fullscreen, fullscreen()),
    ];

    for (document, source) in &handed {
        assert_eq!(source.text(), document.text(), "{}", document.name());
    }
    let toolbar = TOOLBAR.map(Icon::source);
    let mut ids: Vec<_> = handed.iter().map(|(_, source)| source).chain(&toolbar).map(SvgSource::id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), Document::ALL.len() + TOOLBAR.len());
    assert!(Document::ALL.iter().all(|document| !document.source().is_empty()));
}

#[test]
fn the_blossom_turns_one_petal_a_cycle_leaving_and_resting_gently() {
    let step = 1.0e-3;

    assert!(bloom_turn(0.0).abs() < 1.0e-6);
    assert!((bloom_turn(1.0) - PETAL_TURN).abs() < 1.0e-5);
    assert!(bloom_turn(step) < PETAL_TURN * step * 0.01, "eases out of rest: {}", bloom_turn(step));
    assert!(PETAL_TURN - bloom_turn(1.0 - step) < PETAL_TURN * step * 0.01, "eases into rest");
    let mut last = 0.0;
    for tenth in 1..=10_u8 {
        let turn = bloom_turn(f32::from(tenth) / 10.0);
        assert!(turn > last, "turns one way at {tenth}: {turn} after {last}");
        last = turn;
    }
}

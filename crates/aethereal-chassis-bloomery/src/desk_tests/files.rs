//! End-to-end offscreen `Environments`, `Journal`/`BranchView`, and native `SourceTools` (`search_tree` + `diff_branch`) tests
//! for Desk's redesigned file flow:
//! 1. Multi-file instanced Center tabs (no replacement, deduplication, neighbor focus on close, per-project isolation).
//! 2. Scrollable `min_width` Center tab strip (`lens_tabs_scroll`) preserving readable widths with 10+ open file tabs.
//! 3. `Tree | Search | Changed` modes (collapsible folder tree with small-project auto-expand vs collapsed `Void`,
//!    project-wide literal & regex `search_tree` opening/jumping to exact lines, and `Changed` branch diffs).
//! 4. Code-to-Chat `+` line pinning in `FileStage` attaching `path:line` + code snippet to the Chat composer.
//! 5. Strict 4-theme (`Sumi`, `Obsidian`, `Kuro`, `Washi`) `Screen::inspect` layout/contrast verification.

use super::colony::colony_agent;
use super::driving::{
    THEMES, assert_clean_audit, click_button_containing, click_desk_node, click_path, inspect, press_escape,
    send_sandbox, type_into_node, wear,
};
use super::{report_demo_stages, run};
use crate::Desk;
use crate::runtime::SourceTools;
use crate::tests::{Bench, BenchRendererSettings, BenchWindowsSettings, TestHost, desk_of};
use aethereal_acp::Acp;
use aethereal_actor::{ActorRef, Answered, Prepare, Render, Services, Tick};
use aethereal_bloomery_acp::AcpSessions;
use aethereal_bloomery_desk::{
    DeskNode, DiffLineKind, DrawerTab, FileStageNode, FilesPaneNode, FilesPanelMode, LensStripNode,
    ProjectsSidebarNode, RightPanelNode, SettingsModalNode, StageLens,
};
use aethereal_bloomery_journal::memory::Memory;
use aethereal_bloomery_journal::{
    Append, Appended, Batch, Blob, Cause, GetHead, Head, HeadIs, HeadRef, Journal, Ref, Symbol, Vault,
};
use aethereal_bloomery_program::Driver;
use aethereal_bloomery_reactor::{QueryView, Reactors, View as _, ViewQueried};
use aethereal_bloomery_stage::{
    AgentId, AgentLifetime, AgentStatus, BinaryKindBadge, BuiltinViewer, ColonyDeskDirective, PaneId, ProjectId,
    ResolvedFileViewer, SeedViewerSnapshot, StageBus, StageBusCommand, StageId, ViewerCandidate, ViewerKind,
    ViewerMatcher, ViewerSnapshot, Viewers,
};
use aethereal_bloomery_tree::programs::{SearchTreeInput, SearchTreeOutput};
use aethereal_bloomery_tree::{Commit, Name, Node, Tree, TreePath};
use aethereal_bloomery_views::{BranchQuery, BranchSnapshot, BranchView};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_data::{Budget, Kind, KindName, Str, from_bytes, text, to_bytes};
use aethereal_library::Library;
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_render::Renderer;
use aethereal_substrate::harness::{Harness, Steps, Unheard};
use aethereal_substrate::{EngineSettings, Host, Inline, InlineBlocking};
use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets, Toolbox, Tools};
use aethereal_ui::{ItemKey, LayoutFindingKind, SandboxAction, Segment};
use aethereal_window::{ControlsPlacement, Windows};
use std::collections::BTreeMap;
use std::sync::Arc;

fn audit_all_four_themes(harness: &mut Harness<Bench>, desk: ActorRef<Desk>, label: &str) -> Result<(), Unheard> {
    for theme in THEMES {
        wear(harness, desk, theme)?;
        press_escape(harness)?;
        let report = inspect(harness, desk)?;
        assert_clean_audit(&report, &format!("{theme:?} ({label})"));
    }
    Ok(())
}

fn program_with_source_tools(with_guests: bool) -> Result<Harness<Bench>, Unheard> {
    let settings = EngineSettings { read_limit: 1 << 24, mail_bytes: 0, blob_bytes: 1 << 28, ..Default::default() };
    let mut builder = Bench::program().with_cycle::<(Tick, Prepare, Render)>().with_engine(settings);
    if with_guests {
        builder = builder.with_guests(Arc::new(Runtime::default()));
    }
    let built = builder
        .root_with::<Windows>(BenchWindowsSettings { controls: ControlsPlacement::Right })
        .root_with::<Renderer>(BenchRendererSettings { real_gpu: false })
        .root::<Tools>()
        .root::<aethereal_tcp::Tcp>()
        .root::<aethereal_http::Http>()
        .root::<Journal>()
        .root::<aethereal_bloomery_tree::git::remote::GitRemote>()
        .root::<aethereal_files::Files>()
        .root::<aethereal_audio::Audio>()
        .root::<Library>()
        .root::<aethereal_daemons::Daemons>()
        .root::<Driver>()
        .root::<Reactors>()
        .root::<Processes>()
        .root::<Acp>()
        .root::<Mcp>()
        .root::<AcpSessions>()
        .root::<StageBus>()
        .root::<crate::runtime::GitBridge>()
        .root::<crate::runtime::Colony>()
        .root::<aethereal_ui::Screens<()>>()
        .root::<Viewers<()>>()
        .root::<Toolbox<(SourceTools,), Tools>>()
        .root::<TestHost>()
        .draws::<(TestHost,)>()
        .build()
        .map_err(|error| Unheard::Program(error.to_string()))?;

    let mut harness = Harness::over(built)?;
    let services = Services::none().with::<dyn Vault>(Arc::new(Memory::default()));
    Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
    Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
    run(&mut harness, 4);

    Ok(harness)
}

enum BuildDir {
    File(Vec<u8>),
    Dir(BTreeMap<String, Self>),
}

fn stage_dir_recursive(batch: &mut Batch, entries: &BTreeMap<String, BuildDir>) -> Ref<Tree> {
    let mut tree_entries = BTreeMap::new();
    for (name, child) in entries {
        let key = Name::parse(name.as_str()).expect("valid tree name");
        match child {
            BuildDir::File(bytes) => {
                let blob_ref = batch.stage(&Blob(bytes.clone())).expect("stage file blob");
                tree_entries.insert(key, Node::File(blob_ref));
            }
            BuildDir::Dir(sub) => {
                let sub_ref = stage_dir_recursive(batch, sub);
                tree_entries.insert(key, Node::Directory(sub_ref));
            }
        }
    }
    batch.stage(&Tree { entries: tree_entries }).expect("stage tree")
}

fn commit_branch_files(
    harness: &mut Harness<Bench>,
    branch: &str,
    files: &[(&str, &str)],
) -> Result<Ref<Tree>, Unheard> {
    let owned: Vec<(&str, Vec<u8>)> =
        files.iter().map(|(path, content)| (*path, content.as_bytes().to_vec())).collect();
    commit_branch_bytes(harness, branch, &owned)
}

fn commit_branch_bytes(
    harness: &mut Harness<Bench>,
    branch: &str,
    files: &[(&str, Vec<u8>)],
) -> Result<Ref<Tree>, Unheard> {
    let mut root_map: BTreeMap<String, BuildDir> = BTreeMap::new();
    for (path, content) in files {
        let parts: Vec<&str> = path.split('/').collect();
        let mut cursor = &mut root_map;
        for (idx, seg) in parts.iter().enumerate() {
            if idx + 1 == parts.len() {
                cursor.insert(String::from(*seg), BuildDir::File(content.clone()));
            } else {
                let entry = cursor.entry(String::from(*seg)).or_insert_with(|| BuildDir::Dir(BTreeMap::new()));
                let BuildDir::Dir(sub) = entry else {
                    panic!("path conflict at {seg}");
                };
                cursor = sub;
            }
        }
    }

    let mut batch = Batch::new();
    let tree_ref = stage_dir_recursive(&mut batch, &root_map);
    let commit = Commit {
        tree: tree_ref,
        parents: Vec::new(),
        message: text!("seed {branch}"),
        author: Some(Str::from_static("test")),
    };
    let commit_ref = batch.stage(&commit).expect("stage commit");
    let sym = Symbol::parse(branch).expect("valid branch symbol");
    batch.event(&Head::<Commit>::new(sym).move_to(commit_ref).into_event(), Cause::Seed).expect("stage head move");

    let journal = harness.root::<Journal>();
    let head_ask = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
        return Err(Unheard::Program(String::from("journal GetHead unanswered")));
    };
    let encoded = harness.put(to_bytes(&batch).expect("encode batch"))?;
    let append_ask = harness.ask(journal, &Append { expect_head: head, batch: encoded })?;
    assert!(matches!(harness.answer(append_ask)?, Answered::Yes(Appended::Committed { .. })));
    run(harness, 2);

    Ok(tree_ref)
}

#[test]
fn source_tools_accepts_direct_search_tree_input_over_vault() -> Result<(), Unheard> {
    // Catches `SourceTools` refusing Desk's direct `SearchTreeInput` payload on the `"search_tree"` tool seam.
    let mut harness = program_with_source_tools(false)?;
    let tree = commit_branch_files(
        &mut harness,
        "project/1",
        &[
            ("Cargo.toml", "[package]\nname = \"slides\"\n"),
            ("src/slide_deck.rs", "pub fn render_attention_slide() {\n    let tokens = 42;\n}\n"),
            ("README.md", "# How LLMs Work\nAttention is all you need.\n"),
        ],
    )?;

    let tools = harness.root::<Tools>();
    let listed = harness.ask(tools, &ListTools)?;
    let Answered::Yes(Sheets { revision, tools: sheets }) = harness.answer(listed)? else {
        return Err(Unheard::Program(String::from("ListTools unanswered")));
    };
    assert!(sheets.iter().any(|s| s.name.as_str() == "search_tree"), "SourceTools must offer search_tree");

    let input = SearchTreeInput {
        tree,
        query: Str::from_static("attention"),
        path: None,
        glob: None,
        regex: Some(false),
        case_insensitive: Some(true),
        context_lines: Some(0),
        max_matches: Some(200),
    };
    let payload = harness.put(to_bytes(&input).expect("encode SearchTreeInput"))?;
    let ask = harness.ask(
        tools,
        &CallTool { tool: Str::from_static("search_tree"), revision, input: payload, caller: Caller::Owner },
    )?;
    run(&mut harness, 3);
    let Answered::Yes(Called::Output(bytes)) = harness.answer(ask)? else {
        return Err(Unheard::Program(String::from("search_tree direct call did not return Output")));
    };
    let raw = harness.read(&bytes).expect("search_tree bytes readable");
    let output = from_bytes::<SearchTreeOutput>(raw, &mut Budget::new(1 << 20)).expect("decode SearchTreeOutput");
    assert_eq!(output.matches.len(), 2, "must find literal matches across both README.md and src/slide_deck.rs");
    assert!(output.matches.iter().any(|m| m.path.as_str() == "README.md" && m.line == 2));
    assert!(output.matches.iter().any(|m| m.path.as_str() == "src/slide_deck.rs" && m.line == 1));

    Ok(())
}

#[cfg(feature = "bundled")]
fn mount_branch_view(harness: &mut Harness<Bench>) -> Result<(), Unheard> {
    use crate::runtime::ACTIVE_REACTORS;
    use crate::runtime::release::bundled_views_wasm;
    use aethereal_bloomery_reactor::{ReactorSet, ViewRef};

    let journal = harness.root::<Journal>();
    let reactors_actor = harness.root::<Reactors>();
    let views_bytes = bundled_views_wasm().expect("bundled genesis views wasm");
    let mut setup_batch = Batch::new();
    let bundle = setup_batch.stage(&Blob(views_bytes.to_vec())).expect("stage views wasm blob");
    let mut reactors = ReactorSet::default();
    reactors.views.insert(BranchView::NAME, ViewRef { bundle, name: BranchView::NAME });
    let reactors_ref = setup_batch.stage(&reactors).expect("stage ReactorSet");
    setup_batch.event(&ACTIVE_REACTORS.move_to(reactors_ref).into_event(), Cause::Seed).expect("stage ACTIVE_REACTORS");
    let head_ask = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(head_ask)? else {
        return Err(Unheard::Program(String::from("journal GetHead unanswered")));
    };
    let encoded = harness.put(to_bytes(&setup_batch).expect("encode batch"))?;
    let append_ask = harness.ask(journal, &Append { expect_head: head, batch: encoded })?;
    assert!(matches!(harness.answer(append_ask)?, Answered::Yes(Appended::Committed { .. })));

    harness.wait_until(|h| {
        h.settle_blocking();
        let query = h.put(to_bytes(&BranchQuery::All).expect("encode query"))?;
        let ask = h.ask(reactors_actor, &QueryView { view: BranchView::NAME, query })?;
        Ok(matches!(h.answer(ask)?, Answered::Yes(ViewQueried::Answer { .. })).then_some(()))
    })?;

    Ok(())
}

#[cfg(feature = "bundled")]
fn wait_for_branch_heads(harness: &mut Harness<Bench>, required: &[&str]) -> Result<(), Unheard> {
    let reactors_actor = harness.root::<Reactors>();
    harness.wait_until(|h| {
        h.settle_blocking();
        let query = h.put(to_bytes(&BranchQuery::All).expect("encode query"))?;
        let ask = h.ask(reactors_actor, &QueryView { view: BranchView::NAME, query })?;
        let Answered::Yes(ViewQueried::Answer { payload, .. }) = h.answer(ask)? else {
            return Ok(None);
        };
        let Some(raw) = h.read(&payload) else {
            return Ok(None);
        };
        let Ok(snapshot) = from_bytes::<BranchSnapshot>(raw, &mut Budget::new(1 << 20)) else {
            return Ok(None);
        };
        let ready = required.iter().all(|name| snapshot.heads.iter().any(|head| head.head.as_str() == *name));
        Ok(ready.then_some(()))
    })
}

#[cfg(feature = "bundled")]
#[allow(
    clippy::too_many_lines,
    reason = "end-to-end multi-file tabs, Tree/Search/Changed, and line-pinning UI scenario"
)]
#[test]
fn multi_file_tabs_tree_search_changed_and_line_pinning_end_to_end() -> Result<(), Unheard> {
    // Catches single-file replacement regressions, duplicate tabs on re-open, wrong neighbor focus on close,
    // broken per-project tab isolation, broken Tree auto-expand vs Void collapsed root, broken project-wide
    // literal/regex `search_tree` line jump, broken Changed diff tabs, or broken `+` line-to-chat pinning.
    let mut harness = program_with_source_tools(true)?;
    mount_branch_view(&mut harness)?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    // Seed Void (`engine/main` & `engine/deployed`) with a nested workspace tree, and Project 1 with a small tree.
    let _ = commit_branch_files(
        &mut harness,
        "engine/main",
        &[
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/core\"]\n"),
            ("README.md", "# Aethereal\nEngine workspace root.\n"),
            ("crates/core/lib.rs", "pub fn engine_boot() {}\n"),
        ],
    )?;
    let _ = commit_branch_files(
        &mut harness,
        "engine/deployed",
        &[
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/core\"]\n"),
            ("README.md", "# Aethereal\nEngine workspace root.\n"),
            ("crates/core/lib.rs", "pub fn engine_boot() {}\n"),
        ],
    )?;
    let _ = commit_branch_files(
        &mut harness,
        "project/1",
        &[
            ("Cargo.toml", "[package]\nname = \"how-llms-work\"\nversion = \"0.1.0\"\n"),
            ("README.md", "# How LLMs Work\n\nSelf-attention layers route context across tokens.\n"),
            (
                "src/slide_deck.rs",
                "pub fn render_title_slide() {}\n\npub fn render_attention_map(heads: u32) -> u32 {\n    heads * 64\n}\n",
            ),
            ("src/theme.rs", "pub const ACCENT_HEX: &str = \"#d67a93\";\n"),
        ],
    )?;
    wait_for_branch_heads(&mut harness, &["engine/main", "engine/deployed", "project/1"])?;
    run(&mut harness, 4);

    // 1. Switch to Void via StageBus and open Files -> root tree stays cleanly collapsed (`crates` is NOT auto-expanded).
    let sidebar_prefix = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList).path().format_str();
    let bus = harness.root::<aethereal_bloomery_stage::StageBus>();
    harness
        .tell(bus, &aethereal_bloomery_stage::StageBusCommand::SelectStage(aethereal_bloomery_stage::StageId::Void))?;
    run(&mut harness, 3);
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    harness.settle_blocking();
    run(&mut harness, 6);
    assert!(harness.state(desk)?.is_on_void());
    assert!(!harness.state(desk)?.is_tree_dir_expanded("crates"), "Void must keep giant host trees collapsed at root");

    // Open Cargo.toml on Void so we can verify per-project tab isolation when switching to Project 1.
    let tree_prefix = DeskNode::files(FilesPaneNode::FilesTreeList).path().format_str();
    click_button_containing(&mut harness, desk, tree_prefix.as_str(), "Cargo.toml")?;
    run(&mut harness, 4);
    assert_eq!(harness.state(desk)?.open_file_tab_count(), 1);
    assert_eq!(harness.state(desk)?.file_open_path(), Some("Cargo.toml"));

    // 2. Switch to Project 1 -> Void's Cargo.toml tab is isolated; Project 1 auto-expands its small tree (`<= 30`).
    click_button_containing(&mut harness, desk, sidebar_prefix.as_str(), "Pong")?;
    run(&mut harness, 6);
    assert_eq!(harness.state(desk)?.active_stage_id(), StageId::Project(ProjectId::new(1)));
    assert_eq!(harness.state(desk)?.open_file_tab_count(), 0, "Project 1 starts with zero open file tabs");
    assert!(harness.state(desk)?.is_tree_dir_expanded("src"), "Small user project (<= 30 entries) must auto-expand");

    // Collapse `src` folder and confirm nested `slide_deck.rs` disappears, then re-expand `src`.
    click_button_containing(&mut harness, desk, tree_prefix.as_str(), "src")?;
    run(&mut harness, 2);
    assert!(!harness.state(desk)?.is_tree_dir_expanded("src"), "clicking expanded folder collapses it");
    assert!(!harness.state(desk)?.file_tree_rows().iter().any(|r| r.label.as_str() == "slide_deck.rs"));
    click_button_containing(&mut harness, desk, tree_prefix.as_str(), "src")?;
    run(&mut harness, 2);
    assert!(harness.state(desk)?.is_tree_dir_expanded("src"), "clicking collapsed folder re-expands it");
    assert!(harness.state(desk)?.file_tree_rows().iter().any(|r| r.label.as_str() == "slide_deck.rs"));

    // 3. Open 3 different files -> creates 3 distinct instanced tabs without replacing earlier ones!
    click_button_containing(&mut harness, desk, tree_prefix.as_str(), "Cargo.toml")?;
    run(&mut harness, 4);
    click_button_containing(&mut harness, desk, tree_prefix.as_str(), "slide_deck.rs")?;
    run(&mut harness, 4);
    click_button_containing(&mut harness, desk, tree_prefix.as_str(), "README.md")?;
    run(&mut harness, 4);
    assert_eq!(harness.state(desk)?.open_file_tab_count(), 3, "opening 3 files must create 3 distinct tabs");
    assert_eq!(harness.state(desk)?.file_open_path(), Some("README.md"));
    assert!(harness.state(desk)?.show_file_markdown_rendered(), "Markdown tab defaults to Rendered view");

    // Clicking an already-open file (`Cargo.toml`) focuses its existing tab without duplicating!
    click_button_containing(&mut harness, desk, tree_prefix.as_str(), "Cargo.toml")?;
    run(&mut harness, 3);
    assert_eq!(harness.state(desk)?.open_file_tab_count(), 3, "re-opening Cargo.toml must never duplicate tab");
    assert_eq!(harness.state(desk)?.file_open_path(), Some("Cargo.toml"));

    // 4. Switch to `Search` mode -> run real native literal & regex `search_tree` over Vault!
    let mode_prefix = DeskNode::files(FilesPaneNode::FilesModeSegment).path().format_str();
    click_button_containing(&mut harness, desk, mode_prefix.as_str(), "Search")?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.files_panel_mode(), FilesPanelMode::Search);

    type_into_node(&mut harness, desk, DeskNode::files(FilesPaneNode::ProjectSearchInput), "attention")?;
    run(&mut harness, 6);
    assert_eq!(
        harness.state(desk)?.project_search_match_count(),
        2,
        "native search_tree must return matches across README.md and src/slide_deck.rs",
    );

    // Enable regex (`.*`) and run regex query `fn\s+render_\w+`.
    click_desk_node(&mut harness, desk, DeskNode::files(FilesPaneNode::ProjectSearchClearBtn))?;
    click_desk_node(&mut harness, desk, DeskNode::files(FilesPaneNode::ProjectSearchRegexBtn))?;
    assert!(harness.state(desk)?.project_search_regex_enabled());
    type_into_node(&mut harness, desk, DeskNode::files(FilesPaneNode::ProjectSearchInput), r"fn\s+render_\w+")?;
    run(&mut harness, 6);
    assert_eq!(
        harness.state(desk)?.project_search_match_count(),
        2,
        "regex search_tree must find both render_title_slide and render_attention_map",
    );

    // Click line 3 match (`L3`) -> focuses existing `src/slide_deck.rs` tab and highlights line 3!
    let results_prefix = DeskNode::files(FilesPaneNode::ProjectSearchResultsList).path().format_str();
    click_button_containing(&mut harness, desk, results_prefix.as_str(), "L3")?;
    run(&mut harness, 4);
    assert_eq!(harness.state(desk)?.file_open_path(), Some("src/slide_deck.rs"));
    assert_eq!(harness.state(desk)?.open_file_tab_count(), 3, "clicking search hit focuses existing tab");
    assert!(
        harness.state(desk)?.file_line_items().iter().any(|line| line.number == 3 && line.active_match),
        "line 3 must be highlighted as active_match after jumping from Search",
    );

    // 5. Click `+` on a code line in FileStage -> pins file+line+snippet into active project's Chat composer!
    let file_scroll_prefix = DeskNode::FileStage(FileStageNode::FileStageScroll).path().format_str();
    click_button_containing(&mut harness, desk, file_scroll_prefix.as_str(), "+")?;
    run(&mut harness, 3);
    let pinned_state = harness.state(desk)?;
    assert_eq!(pinned_state.drawer_tab, DrawerTab::Chat, "pinning a file line reveals Chat composer");
    assert!(!pinned_state.pins.is_empty(), "clicking + must attach a pin to Desk::pins");
    assert!(
        pinned_state.state.draft().contains(":file/src/slide_deck.rs:L"),
        "composer draft must contain pinned `:file/src/slide_deck.rs:L<num>:` token, got: {:?}",
        pinned_state.state.draft(),
    );
    assert!(
        pinned_state.pins[0].source.as_ref().is_some_and(|s| s.file.as_str() == "src/slide_deck.rs"),
        "pin must carry typed ElementSource file path",
    );

    // 6. Switch back to Files -> `Changed` mode computes diff vs. engine/main and opens an instanced diff tab!
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    click_button_containing(&mut harness, desk, mode_prefix.as_str(), "Changed")?;
    run(&mut harness, 6);
    assert_eq!(harness.state(desk)?.files_panel_mode(), FilesPanelMode::Changed);
    assert!(harness.state(desk)?.file_diff_vs_main_active());
    assert!(!harness.state(desk)?.file_diff_entries().is_empty(), "Changed mode must list project/1 diffs vs main");
    let diff_prefix = DeskNode::files(FilesPaneNode::FilesDiffList).path().format_str();
    click_button_containing(&mut harness, desk, diff_prefix.as_str(), "slide_deck.rs")?;
    run(&mut harness, 3);
    assert_eq!(
        harness.state(desk)?.open_file_tab_count(),
        4,
        "opening a Changed diff tab appends without replacing open normal file tabs",
    );

    // 7. Close the active tab -> focuses adjacent neighbor cleanly!
    let tabs_prefix = DeskNode::LensStrip(LensStripNode::LensFileTabsRow).path().format_str();
    let report_before_close = inspect(&mut harness, desk)?;
    let close_buttons: Vec<_> = report_before_close
        .nodes
        .iter()
        .filter(|n| n.path.starts_with(tabs_prefix.as_str()) && n.interactive && !n.is_scroll && n.text == "×")
        .map(|n| n.path.clone())
        .collect();
    assert_eq!(close_buttons.len(), 4, "all 4 open file tabs must render closable × buttons");
    send_sandbox(&mut harness, desk, SandboxAction::ClickPath { path: close_buttons[3].clone() })?;
    run(&mut harness, 2);
    assert_eq!(harness.state(desk)?.open_file_tab_count(), 3);
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::File, "closing active tab focuses neighbor file tab");

    // 8. Switch back to Void -> Void's Cargo.toml tab is preserved intact!
    harness
        .tell(bus, &aethereal_bloomery_stage::StageBusCommand::SelectStage(aethereal_bloomery_stage::StageId::Void))?;
    run(&mut harness, 4);
    assert_eq!(harness.state(desk)?.open_file_tab_count(), 1, "Void's open file tab must be restored");
    assert_eq!(harness.state(desk)?.file_open_path(), Some("Cargo.toml"));

    // Switch back to Project 1 -> all 3 Project 1 file tabs are preserved intact!
    click_button_containing(&mut harness, desk, sidebar_prefix.as_str(), "Pong")?;
    run(&mut harness, 4);
    assert_eq!(harness.state(desk)?.open_file_tab_count(), 3, "Project 1's 3 open file tabs must be restored");

    audit_all_four_themes(&mut harness, desk, "multi-file tabs + Tree/Search/Changed + FileStage")?;
    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn a_diff_tab_numbers_its_rows_by_the_file_tints_them_and_pins_the_line_it_shows() -> Result<(), Unheard> {
    // Catches a changed row numbered and pinned by its place in the diff, so the agent is pointed at another line of the
    // file; a change shown in the ink of what stayed; and the file's own viewer standing in its diff's tab.
    const DECK: &str = "src/deck.rs";

    let mut harness = program_with_source_tools(true)?;
    mount_branch_view(&mut harness)?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let before: String = (1..=40).map(|line| format!("// line {line}\n")).collect();
    let after = before.replace("// line 30\n", "// line thirty\n// and a half\n");
    let _ = commit_branch_files(&mut harness, "engine/main", &[(DECK, &before)])?;
    let _ = commit_branch_files(&mut harness, "project/1", &[(DECK, &after)])?;
    wait_for_branch_heads(&mut harness, &["engine/main", "project/1"])?;

    let sidebar_prefix = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList).path().format_str();
    let bus = harness.root::<StageBus>();
    harness.tell(bus, &StageBusCommand::SelectStage(StageId::Void))?;
    run(&mut harness, 3);
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    harness.settle_blocking();
    run(&mut harness, 6);
    click_button_containing(&mut harness, desk, sidebar_prefix.as_str(), "Pong")?;
    run(&mut harness, 6);
    let mode_prefix = DeskNode::files(FilesPaneNode::FilesModeSegment).path().format_str();
    click_button_containing(&mut harness, desk, mode_prefix.as_str(), "Changed")?;
    run(&mut harness, 6);
    let diff_prefix = DeskNode::files(FilesPaneNode::FilesDiffList).path().format_str();
    click_button_containing(&mut harness, desk, diff_prefix.as_str(), "deck.rs")?;
    run(&mut harness, 3);

    let row = |state: &Desk, text: &str| {
        let rows = state.file_line_items();
        rows.into_iter().find(|row| row.text.as_str() == text).unwrap_or_else(|| panic!("the diff has a row `{text}`"))
    };
    let (added, removed) = (row(harness.state(desk)?, "+// and a half"), row(harness.state(desk)?, "-// line 30"));
    let pin = DeskNode::FileStage(FileStageNode::FileStageScroll)
        .path()
        .child(Segment::Item(ItemKey::new(added.number)))
        .child(Segment::Place(0));
    click_path(&mut harness, desk, &pin)?;
    run(&mut harness, 3);
    let pinned = harness.state(desk)?;
    assert_eq!(pinned.pins[0].source.as_ref().map(|source| source.line), Some(31));
    assert!(pinned.state.draft().contains(":file/src/deck.rs:L31:"), "{:?}", pinned.state.draft());

    assert_eq!((added.diff, added.gutter.as_str()), (DiffLineKind::Added, " 31"));
    assert_eq!((removed.diff, removed.gutter.as_str()), (DiffLineKind::Removed, " 30"));
    assert_ne!(added.runs[0].colour, removed.runs[0].colour);

    let viewers = harness.root::<Viewers<()>>();
    harness.tell(viewers, &SeedViewerSnapshot::new(resolved_character(DECK)))?;
    run(&mut harness, 3);
    assert!(!harness.state(desk)?.is_actor_file_viewer_active(), "a viewer shows the file, not the change to it");

    audit_all_four_themes(&mut harness, desk, "diff tab")
}

#[cfg(feature = "bundled")]
#[test]
fn the_hex_view_shows_the_bytes_of_the_file_and_not_of_the_text_made_of_it() -> Result<(), Unheard> {
    // Catches a binary file's dump being of the sentence its text view says in its place, and a text file's being of its
    // lines joined again, each carriage return lost.
    let mut harness = program_with_source_tools(true)?;
    mount_branch_view(&mut harness)?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let files = [("noise.dat", vec![0x00, 0xff, 0x13, 0x80]), ("notes.txt", b"a\r\nb".to_vec())];
    let _ = commit_branch_bytes(&mut harness, "project/1", &files)?;
    wait_for_branch_heads(&mut harness, &["project/1"])?;
    let sidebar_prefix = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList).path().format_str();
    click_button_containing(&mut harness, desk, sidebar_prefix.as_str(), "Pong")?;
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    harness.settle_blocking();
    run(&mut harness, 6);

    let viewers = harness.root::<Viewers<()>>();
    let tree_prefix = DeskNode::files(FilesPaneNode::FilesTreeList).path().format_str();
    for (file, hex, ascii) in [("noise.dat", "00 ff 13 80", "...."), ("notes.txt", "61 0d 0a 62", "a..b")] {
        click_button_containing(&mut harness, desk, tree_prefix.as_str(), file)?;
        run(&mut harness, 4);
        let mut snapshot = resolved_character(file);
        let Some(target) = &mut snapshot.active_target else {
            panic!("the character is resolved");
        };
        target.selected = ViewerKind::Builtin(BuiltinViewer::Hex);
        harness.tell(viewers, &SeedViewerSnapshot::new(snapshot))?;
        run(&mut harness, 3);

        let rows = harness.state(desk)?.file_hex_line_items();
        let shown: Vec<(&str, &str)> = rows.iter().map(|row| (row.hex.as_str(), row.ascii.as_str())).collect();
        assert_eq!(shown, [(hex, ascii)], "{file}");
    }

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn an_agent_s_code_opens_as_the_file_on_the_branch_it_runs_from() -> Result<(), Unheard> {
    // Catches a path or a body made up from the agent's name, an agent's own edits shown as `engine/main` has them, and
    // the code of an agent that follows its parent's branch opened from `engine/main`.
    const MEDIC: &str = "crates/agents/src/medic.rs";

    let mut harness = program_with_source_tools(true)?;
    mount_branch_view(&mut harness)?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;
    let own = HeadRef::DeskAgent(AgentId::new(2));
    let _ = commit_branch_files(&mut harness, "engine/main", &[(MEDIC, "pub struct Medic;\n")])?;
    let _ = commit_branch_files(&mut harness, own.to_ref_name().as_str(), &[(MEDIC, "pub struct FastMedic;\n")])?;
    wait_for_branch_heads(&mut harness, &["engine/main", own.to_ref_name().as_str()])?;

    let (lifetime, status) = (AgentLifetime::Persistent, AgentStatus::Resting);
    let agents = vec![
        colony_agent((1, None), lifetime, status, MEDIC),
        aethereal_bloomery_agent::ColonyAgent {
            code_override: aethereal_bloomery_agent::ColonyCodeOverride::LocalBranch(own),
            ..colony_agent((2, None), lifetime, status, MEDIC)
        },
        aethereal_bloomery_agent::ColonyAgent {
            code_override: aethereal_bloomery_agent::ColonyCodeOverride::FollowingAncestor(AgentId::new(2)),
            ..colony_agent((3, Some(2)), lifetime, status, MEDIC)
        },
    ];
    let bus = harness.root::<StageBus>();
    let colony = harness.root::<crate::runtime::Colony>();
    let snapshot = aethereal_bloomery_agent::ColonySnapshot { revision: 1, agents, ..Default::default() };
    harness.tell(colony, &aethereal_bloomery_agent::SyncColonySnapshot { snapshot })?;
    run(&mut harness, 3);

    for (agent, line) in [(1, "pub struct Medic;"), (2, "pub struct FastMedic;"), (3, "pub struct FastMedic;")] {
        let directive = ColonyDeskDirective::FocusAgentCode { agent_id: AgentId::new(agent) };
        harness.tell(bus, &StageBusCommand::ColonyDirective(directive))?;
        harness.settle_blocking();
        run(&mut harness, 6);

        let state = harness.state(desk)?;
        assert_eq!(state.active_lens(), StageLens::File);
        assert_eq!(state.file_open_path(), Some(MEDIC));
        let lines = state.file_line_items();
        assert_eq!(lines.first().map(|shown| shown.text.as_str()), Some(line), "agent {agent}");
    }
    assert_eq!(harness.state(desk)?.open_file_tab_count(), 2, "one tab for each branch's file");

    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn scrollable_center_tab_bar_preserves_min_width_with_ten_open_file_tabs() -> Result<(), Unheard> {
    // Catches center file tabs shrinking below readable `min_width` (104px) or triggering layout overflow/clipping
    // errors when 10 file tabs are opened simultaneously across all 4 themes.
    let mut harness = program_with_source_tools(true)?;
    mount_branch_view(&mut harness)?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    let mut files: Vec<(String, String)> = Vec::new();
    for idx in 1..=10 {
        files.push((format!("module_{idx:02}.rs"), format!("pub fn step_{idx:02}() -> u32 {{ {idx} }}\n")));
    }
    let refs: Vec<(&str, &str)> = files.iter().map(|(p, c)| (p.as_str(), c.as_str())).collect();
    let _ = commit_branch_files(&mut harness, "project/1", &refs)?;
    let _ = commit_branch_files(&mut harness, "engine/main", &refs)?;
    wait_for_branch_heads(&mut harness, &["project/1", "engine/main"])?;
    run(&mut harness, 4);

    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    harness.settle_blocking();
    run(&mut harness, 6);

    let tree_prefix = DeskNode::files(FilesPaneNode::FilesTreeList).path().format_str();
    for idx in 1..=10 {
        let name = format!("module_{idx:02}.rs");
        click_button_containing(&mut harness, desk, tree_prefix.as_str(), name.as_str())?;
        run(&mut harness, 3);
    }
    assert_eq!(harness.state(desk)?.open_file_tab_count(), 10, "all 10 distinct files must open as separate tabs");

    let report = inspect(&mut harness, desk)?;
    let scroll_path = DeskNode::LensStrip(LensStripNode::LensTabsScroll).path().format_str();
    assert!(
        report.nodes.iter().any(|n| n.path == scroll_path),
        "instanced center tabs must mount inside horizontal Scroll (`lens_tabs_scroll`)",
    );

    // All center tabs are pure closable instanced tabs inside `lens_tabs_scroll` (ADR-0008): no pinned Stage tab.

    // Verify `lens_tabs_track` expands beyond the scroll viewport width so 10 tabs scroll horizontally at >= 104px each.
    let scroll_node = report.nodes.iter().find(|n| n.path == scroll_path).expect("lens_tabs_scroll laid out");
    let track_path = DeskNode::LensStrip(LensStripNode::LensTabsTrack).path().format_str();
    let track_node = report.nodes.iter().find(|n| n.path == track_path).expect("lens_tabs_track laid out");
    assert!(
        track_node.rect.width() >= 10.0 * 104.0,
        "10 instanced tabs must total at least 1040px wide inside track (got {}px, viewport {}px)",
        track_node.rect.width(),
        scroll_node.rect.width(),
    );
    assert!(
        track_node.rect.width() > scroll_node.rect.width(),
        "track ({}px) must exceed viewport ({}px) so horizontal Scroll engages instead of crushing tabs",
        track_node.rect.width(),
        scroll_node.rect.width(),
    );

    // Every interactive file tab button inside `lens_file_tabs_row` keeps readable width (>= 72px label button inside
    // its >= 104px shell + 22px close button), and `Keeps::End` keeps the newest tab (`module_10.rs`) scrolled into view.
    let row_prefix = DeskNode::LensStrip(LensStripNode::LensFileTabsRow).path().format_str();
    let file_tab_buttons: Vec<_> = report
        .nodes
        .iter()
        .filter(|n| {
            n.path.starts_with(row_prefix.as_str()) && n.interactive && !n.is_scroll && n.text.starts_with("module_")
        })
        .collect();
    assert!(!file_tab_buttons.is_empty(), "visible file tabs must mount inside lens_file_tabs_row");
    assert!(
        file_tab_buttons.iter().any(|n| n.text.contains("module_10.rs")),
        "Keeps::End must keep the newest 10th file tab visible at the end of the scrollable strip",
    );
    for btn in &file_tab_buttons {
        assert!(
            btn.rect.width() >= 72.0,
            "file tab `{}` button crushed to {}px — min_width: 104px must preserve readable tab labels",
            btn.text,
            btn.rect.width(),
        );
    }

    audit_all_four_themes(&mut harness, desk, "10 open file tabs in scrollable min_width center tab strip")?;
    Ok(())
}

/// What the host syncs once it resolves the bundle descriptor at `path` to the character viewer, on Project 1.
fn resolved_character(path: &str) -> ViewerSnapshot {
    let selected = ViewerKind::Actor(KindName::new("ichor.viewer.character"));
    let character =
        ViewerCandidate { kind: selected.clone(), label: Str::from_static("Character"), supports_probe_pin: true };
    let builtins = [BuiltinViewer::Text, BuiltinViewer::Hex].map(|builtin| ViewerCandidate {
        kind: ViewerKind::Builtin(builtin),
        label: Str::from_static(builtin.label()),
        supports_probe_pin: false,
    });
    let target = ResolvedFileViewer {
        pane: PaneId::PRIMARY,
        stage: StageId::Project(ProjectId::new(1)),
        head: HeadRef::Project(ProjectId::new(1)),
        path: TreePath::parse(path).expect("descriptor path"),
        selected,
        detected_matchers: vec![ViewerMatcher::Kind(aethereal_ichor_asset::CharacterManifest::KEY)],
        candidates: [character].into_iter().chain(builtins).collect(),
        fault_notice: None,
    };

    ViewerSnapshot {
        revision: 2,
        known_kinds: aethereal_ichor_asset::KNOWN_KIND_NAMES.to_vec(),
        active_target: Some(target),
        ..Default::default()
    }
}

#[test]
fn files_tree_opens_a_bundle_by_its_descriptor_and_treats_bloom_toml_as_plain_text() -> Result<(), Unheard> {
    // Catches regressions reintroducing `bloom.toml` runnable app detection, a bundle's folder that no longer toggles, or
    // a descriptor whose tab does not take up the character viewer the host resolves for it (Bloomery ADR-0003, ADR-0004).
    let mut harness = program_with_source_tools(true)?;
    mount_branch_view(&mut harness)?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    let pong_toml = r#"id = "pong"
title = "Pong"
description = "Pong"
author = "Bloomery"
version = "0.1.0"
min_bloomery_version = "0.1.0"
mode = "hybrid"
crate_dir = "."

[entry]
pin_name = "pong"
actor_kind = "bloomery.pong"
layer = "board"
"#;
    let wren_manifest = aethereal_ichor_asset::AssetManifest {
        id: aethereal_ichor_asset::AssetId(aethereal_data::Digest::of(b"wren")),
        name: Str::from_static("Wren"),
        kind: aethereal_ichor_asset::AssetKind::Character,
        tags: Vec::new(),
        rig_family: aethereal_ichor_asset::RigBinding::Family(aethereal_ichor_asset::RigFamily::Humanoid),
        slots: aethereal_ichor_asset::AssetSlots {
            materials: aethereal_ichor_asset::SlotFile::File(Str::from_static("materials.bin")),
            ..aethereal_ichor_asset::AssetSlots::default()
        },
    };
    let manifest_bytes = aethereal_ichor_asset::encode_manifest(&wren_manifest).expect("encode binary manifest");
    let materials_bytes =
        aethereal_ichor_asset::encode_slot(&aethereal_ichor_asset::Materials(Vec::new())).expect("encode materials");
    let _ = commit_branch_bytes(
        &mut harness,
        "project/1",
        &[
            ("guests/pong/bloom.toml", pong_toml.as_bytes().to_vec()),
            ("guests/pong/src/lib.rs", b"pub fn pong() {}\n".to_vec()),
            ("assets/wren/ichor.asset.bin", manifest_bytes),
            ("assets/wren/materials.bin", materials_bytes),
            ("assets/wren/body.sculpt", b"SCULPT".to_vec()),
            ("README.md", b"# Mono-repo\n".to_vec()),
        ],
    )?;
    wait_for_branch_heads(&mut harness, &["project/1"])?;
    let viewers = harness.root::<Viewers<()>>();
    harness.tell(
        viewers,
        &SeedViewerSnapshot::new(ViewerSnapshot {
            revision: 1,
            known_kinds: aethereal_ichor_asset::KNOWN_KIND_NAMES.to_vec(),
            ..Default::default()
        }),
    )?;
    run(&mut harness, 4);

    // Switch to Project 1 so the small tree auto-expands, then open the Files pane.
    let sidebar_prefix = DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsSidebarList).path().format_str();
    click_button_containing(&mut harness, desk, sidebar_prefix.as_str(), "Pong")?;
    run(&mut harness, 4);
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    harness.settle_blocking();
    run(&mut harness, 10);

    // Verify right-aligned binary kind badges surface on Envelope files and their bundle folder, and never on text.
    let rows = harness.state(desk)?.file_tree_rows();
    let manifest_row =
        rows.iter().find(|row| !row.is_dir && row.label.as_str() == "ichor.asset.bin").expect("manifest row");
    assert_eq!(
        manifest_row.kind_badge,
        BinaryKindBadge::Named(aethereal_ichor_asset::CharacterManifest::NAME),
        "binary manifest row must show ichor.asset.character_manifest badge",
    );
    let materials_row =
        rows.iter().find(|row| !row.is_dir && row.label.as_str() == "materials.bin").expect("materials row");
    assert_eq!(
        materials_row.kind_badge,
        BinaryKindBadge::Named(aethereal_ichor_asset::Materials::NAME),
        "binary slot row must show ichor.asset.materials badge",
    );
    let wren_row = rows.iter().find(|row| row.is_dir && row.label.as_str() == "wren").expect("wren dir row");
    assert_eq!(
        wren_row.kind_badge,
        BinaryKindBadge::Named(aethereal_ichor_asset::CharacterManifest::NAME),
        "bundle directory row must surface its child ichor.asset.bin manifest kind",
    );
    let readme_row = rows.iter().find(|row| !row.is_dir && row.label.as_str() == "README.md").expect("readme row");
    assert_eq!(readme_row.kind_badge, BinaryKindBadge::None);

    // 1. Strict 4-theme audit of the `Files` tree with binary kind badges rendered on the right.
    for theme in THEMES {
        wear(&mut harness, desk, theme)?;
        click_desk_node(&mut harness, desk, DeskNode::SettingsModal(SettingsModalNode::SettingsCloseBtn))?;
        run(&mut harness, 2);
        let report = inspect(&mut harness, desk)?;
        assert_clean_audit(&report, &format!("Files tree with binary kind badges ({theme:?})"));
    }

    // 2. Clicking `bloom.toml` opens it as a plain UTF-8 text tab.
    let tree_prefix = DeskNode::files(FilesPaneNode::FilesTreeList).path().format_str();
    click_button_containing(&mut harness, desk, tree_prefix.as_str(), "bloom.toml")?;
    run(&mut harness, 6);
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::File);
    assert_eq!(harness.state(desk)?.file_open_path(), Some("guests/pong/bloom.toml"));

    // 3. Clicking the `wren` folder row only toggles it: nothing opens.
    let is_wren_expanded = |harness: &mut Harness<Bench>| -> Result<bool, Unheard> {
        let rows = harness.state(desk)?.file_tree_rows();
        Ok(rows.iter().find(|row| row.is_dir && row.label.as_str() == "wren").expect("wren dir row").expanded)
    };
    assert!(is_wren_expanded(&mut harness)?, "a small tree is expanded as it loads");
    for is_expanded in [false, true] {
        click_button_containing(&mut harness, desk, tree_prefix.as_str(), "wren")?;
        run(&mut harness, 3);
        assert_eq!(is_wren_expanded(&mut harness)?, is_expanded, "clicking a folder row toggles it");
    }
    assert_eq!(harness.state(desk)?.open_file_tab_count(), 1);

    // 4. Clicking `ichor.asset.bin` renders its schema-driven pretty JSON in Text view, shows its kind badge in
    // FileStage header, and takes up the Character viewer once the host resolves it.
    click_button_containing(&mut harness, desk, tree_prefix.as_str(), "ichor.asset.bin")?;
    run(&mut harness, 6);
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::File);
    assert_eq!(harness.state(desk)?.file_open_path(), Some("assets/wren/ichor.asset.bin"));
    assert_eq!(harness.state(desk)?.open_file_tab_count(), 2);
    assert_eq!(harness.state(desk)?.active_file_binary_kind_label().as_str(), "ichor.asset.character_manifest");
    assert!(
        harness.state(desk)?.file_line_items().iter().any(|line| line.text.as_str().contains("\"Wren\"")),
        "binary Envelope manifest must render schema-driven pretty JSON in Desk's Text viewer",
    );

    harness.tell(viewers, &SeedViewerSnapshot::new(resolved_character("assets/wren/ichor.asset.bin")))?;
    run(&mut harness, 4);
    assert!(harness.state(desk)?.is_actor_file_viewer_active());
    assert_eq!(harness.state(desk)?.file_viewer_button_label().as_str(), "Character");
    assert_clean_audit(&inspect(&mut harness, desk)?, "Binary manifest in the character viewer");

    Ok(())
}

#[test]
fn readme_header_narrow_viewports_and_search_line_jump_beyond_400_lines() -> Result<(), Unheard> {
    use aethereal_ui::{Resize, Viewport};

    let mut harness = program_with_source_tools(false)?;
    mount_branch_view(&mut harness)?;

    let mut large_rs = String::with_capacity(4500 * 32);
    for line_no in 1..=4500_usize {
        if line_no == 2387 {
            large_rs.push_str(
                "pub fn target_marker_l2387_jump_anchor() -> usize { 2387 }
",
            );
        } else {
            large_rs.push_str(&format!(
                "// colony line {line_no}
"
            ));
        }
    }
    let readme_md = "# Bloomery Desk

- Crisp rendered Markdown preview
- Clean narrow header toggle
";

    commit_branch_files(
        &mut harness,
        "engine/main",
        &[("README.md", readme_md), ("src/colony.rs", large_rs.as_str())],
    )?;
    commit_branch_files(&mut harness, "project/1", &[("README.md", readme_md), ("src/colony.rs", large_rs.as_str())])?;
    wait_for_branch_heads(&mut harness, &["engine/main", "project/1"])?;

    let desk = desk_of(&mut harness)?;
    report_demo_stages(&mut harness)?;
    run(&mut harness, 6);

    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    run(&mut harness, 6);

    // 1. Open `README.md` (`Rendered | Plain` toggle visible) and audit all 4 themes across 1440x900, 1024x700,
    //    and 130% scale @ 1024x700 — zero ParentOverflow, CollapsedText, ClippedText, or Overflow.
    let tree_prefix = DeskNode::files(FilesPaneNode::FilesTreeList).path().format_str();
    click_button_containing(&mut harness, desk, tree_prefix.as_str(), "README.md")?;
    run(&mut harness, 6);
    assert_eq!(harness.state(desk)?.active_lens(), StageLens::File);
    assert_eq!(harness.state(desk)?.file_open_path(), Some("README.md"));

    for (width, height, scale) in [(1440_u32, 900_u32, 1.0_f32), (1024, 700, 1.0), (1024, 700, 1.3)] {
        harness.tell(desk, &Resize { viewport: Viewport::window(width, height, scale) })?;
        run(&mut harness, 3);
        let report = inspect(&mut harness, desk)?;
        assert_clean_audit(&report, &format!("README.md header ({width}x{height}@{scale})"));
        let layout_defects: Vec<_> = report
            .findings
            .iter()
            .filter(|f| {
                matches!(
                    f.kind,
                    LayoutFindingKind::ViewportOverflow
                        | LayoutFindingKind::ParentOverflow
                        | LayoutFindingKind::CollapsedText
                        | LayoutFindingKind::ClippedContent
                        | LayoutFindingKind::ZeroSizeInteractive
                        | LayoutFindingKind::OverlappingInteractive
                )
            })
            .collect();
        assert!(layout_defects.is_empty(), "README.md ({width}x{height}@{scale}) defects: {layout_defects:?}");
    }
    harness.tell(desk, &Resize { viewport: Viewport::window(1440, 900, 1.0) })?;
    run(&mut harness, 2);
    audit_all_four_themes(&mut harness, desk, "README.md 4-theme header")?;

    // 2. Search for the L2387 marker in the 4,500-line `src/colony.rs`, click the match, and verify:
    //    - loads beyond 400 lines (initial chunk 4,000 lines) with truthful "4500 lines" header count
    //    - scrolls directly to line 2387 on first open (marker visible inside FileStageScroll, line 1 windowed out)
    //    - exposes "Load more lines" for the remaining 500 lines and loads all 4,500 lines on click.
    let mode_prefix = DeskNode::files(FilesPaneNode::FilesModeSegment).path().format_str();
    click_button_containing(&mut harness, desk, mode_prefix.as_str(), "Search")?;
    run(&mut harness, 3);
    type_into_node(&mut harness, desk, DeskNode::files(FilesPaneNode::ProjectSearchInput), "target_marker_l2387")?;
    run(&mut harness, 10);

    let search_prefix = DeskNode::files(FilesPaneNode::ProjectSearchResultsList).path().format_str();
    click_button_containing(&mut harness, desk, search_prefix.as_str(), "2387")?;
    run(&mut harness, 10);

    assert_eq!(harness.state(desk)?.file_open_path(), Some("src/colony.rs"));
    let meta = harness.state(desk)?.file_stage_meta_label();
    assert!(
        meta.as_str().contains("4500 lines"),
        "file header must report truthful total line count (4500 lines), got `{meta}`"
    );
    assert!(
        harness.state(desk)?.file_line_items().len() >= 2387,
        "file viewer must load past 400 lines to reach L2387, loaded={}",
        harness.state(desk)?.file_line_items().len()
    );
    assert!(
        harness.state(desk)?.file_has_more_lines(),
        "4,500-line file should expose Load more lines for the remaining 500 lines"
    );

    let jumped_report = inspect(&mut harness, desk)?;
    assert_clean_audit(&jumped_report, "Jumped colony.rs at L2387");
    let scroll_prefix = DeskNode::FileStage(FileStageNode::FileStageScroll).path().format_str();
    let has_target_line = jumped_report.nodes.iter().any(|node| {
        node.path.as_str().starts_with(scroll_prefix.as_str()) && node.text.as_str().contains("target_marker_l2387")
    });
    let has_line_one = jumped_report
        .nodes
        .iter()
        .any(|node| node.path.as_str().starts_with(scroll_prefix.as_str()) && node.text.as_str() == "// colony line 1");
    assert!(has_target_line, "clicking L2387 search match must scroll target_marker_l2387 into the visible viewport");
    assert!(!has_line_one, "jumping to L2387 must not stay stuck at line 1");

    // Clicking "Load more lines" appends the remaining 500 lines up to 4,500.
    click_desk_node(&mut harness, desk, DeskNode::FileStage(FileStageNode::FileStageLoadMoreBtn))?;
    run(&mut harness, 4);
    assert_eq!(harness.state(desk)?.file_line_items().len(), 4500);
    assert!(!harness.state(desk)?.file_has_more_lines());
    Ok(())
}

#[cfg(feature = "bundled")]
#[test]
fn files_exposes_all_workspace_branches_from_every_project() -> Result<(), Unheard> {
    // Catches legacy per-project branch filtering hiding engine/main, engine/deployed, or branch/* heads from
    // user projects or newly created blank projects.
    let mut harness = program_with_source_tools(true)?;
    mount_branch_view(&mut harness)?;
    report_demo_stages(&mut harness)?;
    let desk = desk_of(&mut harness)?;

    let _ = commit_branch_files(&mut harness, "engine/main", &[("Cargo.toml", "[workspace]\n")])?;
    let _ = commit_branch_files(&mut harness, "engine/deployed", &[("Cargo.toml", "[workspace]\n")])?;
    let _ = commit_branch_files(&mut harness, "project/1", &[("src/lib.rs", "pub fn pong() {}\n")])?;
    let _ = commit_branch_files(&mut harness, "branch/desk-agent-7", &[("src/lib.rs", "pub fn agent() {}\n")])?;
    wait_for_branch_heads(&mut harness, &["engine/main", "engine/deployed", "project/1", "branch/desk-agent-7"])?;
    run(&mut harness, 4);

    // On Project 1 (Pong), Files branch list exposes every branch head.
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    harness.settle_blocking();
    run(&mut harness, 4);
    let project_branches: Vec<String> =
        harness.state(desk)?.file_branch_items().into_iter().map(|b| String::from(b.name.as_str())).collect();
    for expected in ["engine/main", "engine/deployed", "project/1", "branch/desk-agent-7"] {
        assert!(
            project_branches.iter().any(|name| name == expected),
            "Project 1 Files must expose `{expected}`, got {project_branches:?}"
        );
    }

    // Create a brand-new blank project -> all workspace branches remain accessible in Files.
    click_desk_node(&mut harness, desk, DeskNode::ProjectsSidebar(ProjectsSidebarNode::ProjectsNewBtn))?;
    run(&mut harness, 4);
    click_desk_node(&mut harness, desk, DeskNode::RightPanel(RightPanelNode::PanelTabFiles))?;
    harness.settle_blocking();
    run(&mut harness, 4);
    assert!(!harness.state(desk)?.files_project_is_empty(), "blank project sees existing workspace branches");
    let blank_branches: Vec<String> =
        harness.state(desk)?.file_branch_items().into_iter().map(|b| String::from(b.name.as_str())).collect();
    for expected in ["engine/main", "engine/deployed", "project/1", "branch/desk-agent-7"] {
        assert!(
            blank_branches.iter().any(|name| name == expected),
            "blank project Files must expose `{expected}`, got {blank_branches:?}"
        );
    }

    Ok(())
}

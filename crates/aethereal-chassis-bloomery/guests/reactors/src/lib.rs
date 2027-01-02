//! Bloomery's genesis reactors bundle: `SessionReactor` and [`DeskReactor`] (ADR-0065, ADR-0069, ADR-0070).
//!
//! [`DeskReactor`] bridges Bloomery's `Desk` UI and the peer ACP session driver:
//! - On [`DeskRequested`], [`AgentCreated`] (with `initial_prompt`), or [`AgentPrompted`], it opens the session on its
//!   isolated feature branch when needed, resolves any X-ray element `source` spans into inline ~15-line code snippets
//!   (and style definitions) from the workspace Merkle tree, and emits [`UserPrompted`].
//! - Every session (`Agent` and `Main`) receives the consolidated **12-tool verb-first core** (`list_tree`,
//!   `search_tree`, `read_file`, `edit_file`, `diff_trees`, `sync_branch`, `build`, `inspect_screen`, `test_screen`,
//!   `read_diagnostics`, `read_history`, `describe_sabi_base`), while `Main` adds **3 orchestrator tools**
//!   (`manage_board`, `manage_agents`, `manage_git_links`) for **15 tools total**.
//! - On [`TurnCompleted`], [`SessionCancelled`], and [`SessionFaulted`], any uncommitted workspace edits are
//!   checkpointed onto the session's feature branch — never mutating `engine/main` or `engine/deployed`.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod snippet;

use aethereal_bloomery_agent::{
    AgentManifest, DEFAULT_AGENT_KIND_NAME, HUMAN_ACTOR_KIND_NAME, read_agent_bundle_manifest,
};
use aethereal_bloomery_effects::lifecycle::Booted;
use aethereal_bloomery_journal::{Blob, Head, HeadMoved, Ref, Symbol};
use aethereal_bloomery_llm::{
    AcpDriver, AgentProfileName, ProgramBundleUpgraded, SessionAnswer, SessionBuilder, SessionCancelled,
    SessionFaulted, SessionId, SessionOpened, SessionQuery, SessionSlotsAdded, SessionToolsUpdated, SessionView, Slot,
    SlotDecl, SlotName, ToolName, ToolOffer, TurnCompleted, UserPrompted, field,
};
use aethereal_bloomery_program::{FaultError, Program as _};
use aethereal_bloomery_programs::{
    BuildCrate, BuildCrateOutput, BuildProgram, DescribeSabiBaseInput, DescribeSabiBaseProgram, InspectScreenProgram,
    ManageAgentsProgram, ManageBoardProgram, ManageGitLinksInput, ManageGitLinksProgram, ReadDiagnosticsProgram,
    ReadHistoryProgram, SearchTreeProgram, SteeredEditFileOutput, SteeredEditFileProgram, SyncBranchInput,
    SyncBranchOutput, SyncBranchProgram, TestScreenProgram,
};
use aethereal_bloomery_reactor::{Event, Queries, ReactorEnv, reactor};
use aethereal_bloomery_tree::programs::{
    DiffTrees, DiffTreesInput, EditFileInput, ListTree, ListTreeInput, ReadFile, ReadFileInput, SearchTreeInput,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    ActiveAgentsHead, AgentAnswer, AgentCreated, AgentGenerationOpened, AgentId, AgentPrompted, AgentQuery, AgentRole,
    AgentRosterState, AgentScope, AgentView, BASELINE_SLOT, BranchHead, BranchQuery, BranchSnapshot, BranchView,
    DeskPrewarm, DeskRequested, ElementSource, GenesisQuery, GenesisView, HeadRef, OWNED_BRANCH_SLOT, OwnedBranch,
    PinTarget, ScreenOf, StageId, TREE_PROGRAMS_KEY, WORKSPACE_SLOT, desk_branch, format_desk_prompt_with_snippets,
};
use aethereal_data::{FixedStr, Str, text};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;

/// Default ACP agent profile name used by [`DeskReactor`] (`agy acp`).
const DEFAULT_ACP_PROFILE: &str = "agy";

/// Opening static identity & rules placed at byte 0 of every Bloomery ACP system prompt for prompt-cache sharing.
const CORE_SYSTEM_PROMPT_INTRO: &str = concat!(
    "You are a coding agent inside Bloomery (Aethereal). Use Bloomery MCP tools only (no shell/`run_command`). ",
    "Never mutate `engine/main` or `engine/deployed`; queue changes into **Ready to Review** on your feature branch.",
);

/// Shared static workflow & UI contract placed immediately after the dynamically generated `Core tools (N): ...` line.
const CORE_SYSTEM_PROMPT_BODY: &str = concat!(
    "Self-editing & colony:\n",
    "- Add 0-token reflexes (`on_mail`, `on_turn_done`, `on_timer`, `on_build_event`), state, or `#[tool]`s in ",
    "`file` from `[Self: ...]`, compile via `build`, then switch live WASM via `set_code_source` (`Branch` or ",
    "`Inherit`); send a typed `PatchProposal` via your session-local `send_patch` tool to `human` or your parent reviewer to promote upstream.\n",
    "- Colony discovery/invocation: `list_agents`, `describe_agent`, `call_agent_tool` by logical path (`human`, ",
    "`default_agent:1`).\n\n",
    "Fast workflow:\n",
    "- If `[Viewport markup]` or `[X-ray source context]` includes the snippet, edit on Turn 1. Guests: ",
    "`crates/aethereal-chassis-bloomery/guests/{pong,sandbox,backdrop,stage,desk,desk-ui}`.\n",
    "- Use `build` (inline `edits`, auto-infers `crate_dir`, keyed by `(tree, crate)` cache; edits persist on `Failed`) ",
    "to compile, then call your session-local `send_patch` tool to send a typed `PatchProposal` for receiver-owned verification. Verify with `inspect_screen`, `test_screen` (`Inspect`/`Capture`/`Click`/`Hover`/",
    "`Drag`/`Scroll`/`Type`/`Key`/`StageAction`/`StepFrames`), `read_diagnostics` (`ActorLogs`/`RecentEvents`/",
    "`EngineStats`/`RenderStats`/`RecentStalls`), `read_history` (`Log`/`ShowCommit`/`ReadFileAt`), and `sync_branch` ",
    "(merge `engine/main` or another head into your branch and resolve conflicts). Reply in 2-4 ",
    "sentences; skip edits on questions/review notes.\n\n",
    "`aethereal-ui` & `Stage` contract:\n",
    "- Text: `Str::from_static`, `Str::copy_str`, `Str::from_owned`, `text!`. Imports: ",
    "`use aethereal_render::text::{Align, Colour, Font};` (`Font::Mono`/`Sans`/`Math`, `Align::Centre`), ",
    "`use aethereal_actor::Tick;`.\n",
    "- Style: `Length::Pixels`/`Share`/`Auto`, `Edges<Length>` margin, `Edges<Space>` padding, `gap`, `grow`, ",
    "`Distribute::SpaceBetween`/`Center`/`Start`/`End`, `Alignment::*`, `rgb`/`rgba`/`Colour`, `Border { width, colour }`, ",
    "`radius: f32`, `font_size: f32`. Prefer `aethereal-lattice` controls (`ChromeButton`, `Dropdown`, `ActionMenu`, ",
    "`ModalDialog`, `Palette`).\n",
    "- `Stage` / `StageActor`: dep `aethereal-bloomery-stage = { path = \"../stage\" }`, impl `Stage`, ",
    "`aethereal_bloomery_stage::stage!(MyStage);`, `#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen, ",
    "aethereal_bloomery_stage::stage))]`, call `stage::begin(&s, turn)?` / `stage::publish(self, turn)?`. Never hardcode ",
    "`STAGE_ID`/`ProjectId`.\n",
    "- New screen (`guests/<name>/`): call `describe_sabi_base` first. `Cargo.toml` (`edition = \"2024\"`, `cdylib`, ",
    "`aethereal-actor` `guest`, `aethereal-data`, `aethereal-render` `default-features = false`, `aethereal-ui`). ",
    "`src/lib.rs`: `#![forbid(unsafe_code)]`, `#[cfg(aethereal_guest)] aethereal_actor::guest!(MyScreen);`, ",
    "`#[derive(Bound, Portability)] #[kind(name = \"bloomery.<name>\")]`, `style!`, `view!`, `impl Controls`, ",
    "`#[aethereal_ui::events]`, `begin(PinConfig)` + `#[tell] fn unpin`, `impl Upgrades`. Markup: `show: <bool>`, ",
    "`Grid` `Track::Fraction`/`Placed::Span`, `turn.subscribe::<Tick>()` + `#[on] fn tick`, `Controls::HOTKEYS`. ",
    "Tick only while something moves, as each `Tick` rebuilds the view: a stage subscribes as it is shown or resumed and ",
    "`turn.unsubscribe::<Tick>()`s as it is hidden (`on_viewer_active`) or paused.",
);

/// Concise orchestrator addendum appended only to `Main` sessions (~0.45 KB).
const MAIN_ORCHESTRATOR_ADDENDUM: &str = concat!(
    "\n\nMain orchestrator tools (+3): `manage_board` (`List` | `Pin` | `Unpin` | `Reorder`), ",
    "`manage_agents` (`Spawn` | `List` | `ReadTranscript` — delegate concurrent isolated work on its own branch with ",
    "`scope`: `General` or `Project(<id>)`), and `manage_git_links` (`ListBranches` | `CreateBranch` | ",
    "`CommitWorkspace` | `ListLinks` | `Link` | `Sync` | `Unlink`).",
);

/// Routes [`DeskRequested`] and unified multi-agent events into Bloomery's ACP sessions and checkpoints edited
/// workspace trees onto each session's isolated feature branch.
#[derive(Default)]
pub struct DeskReactor;

/// Optional agent card context formatted into the `[Self: ...]` Self-Card using the `GenesisView` already queried
/// by `open_agent_session`.
/// Optional generation handoff reason attached when opening a successor agent session.
enum HandoffReason {
    Initial,
    Handoff(Str),
}

enum SessionPromptContext {
    /// Generic desk session with no agent card prefix.
    PlainDesk,
    /// Colony agent session grounded in live `ACTIVE_AGENTS` `AgentManifest`.
    Agent { agent_id: AgentId, role: AgentRole, title: Str, system_prompt: Str, reason: HandoffReason },
}

/// Parameters needed to open one ACP session on an isolated feature branch.
struct OpenSessionSpec {
    session: SessionId,
    stage: StageId,
    branch: HeadRef,
    base_commit: Option<Ref<Commit>>,
    profile: AgentProfileName,
    mode: SessionTools,
    context: SessionPromptContext,
}

const fn scope_to_stage(scope: AgentScope) -> StageId {
    match scope {
        AgentScope::General => StageId::Void,
        AgentScope::Project(project) => StageId::Project(project),
    }
}

/// Outcome of ensuring an ACP session is open.
enum SessionOpenState {
    /// The session already ended (cancelled or faulted) and must not take prompts.
    Ended,
    /// The session is open and its workspace tree is `workspace_tree` when known.
    Open { workspace_tree: Option<Ref<Tree>> },
}

async fn open_agent_session(
    spec: OpenSessionSpec,
    env: &mut ReactorEnv<Reads, Emits>,
) -> Result<SessionOpenState, FaultError> {
    let known = env.query::<SessionView>(&SessionQuery::BySession(spec.session.clone())).await;
    match known {
        Ok(SessionAnswer::Session(state)) if state.is_ended() => return Ok(SessionOpenState::Ended),
        Ok(SessionAnswer::Session(state)) => {
            let slot = SlotName::parse(WORKSPACE_SLOT)
                .map_err(|error| FaultError::new(text!("invalid workspace slot name: {error:?}")))?;
            let workspace_tree = state.filled_slots().get(&slot).and_then(|value| value.typed::<Tree>());
            return Ok(SessionOpenState::Open { workspace_tree });
        }
        _ => {}
    }

    let genesis = env
        .query::<GenesisView>(&GenesisQuery::Current)
        .await
        .map_err(|error| FaultError::new(text!("genesis view query failed: {error:?}")))?;
    let release_ref =
        genesis.release.ok_or_else(|| FaultError::new(Str::from_static("genesis release head is not set")))?;
    let main_ref =
        genesis.main_source.ok_or_else(|| FaultError::new(Str::from_static("engine/main head is not set")))?;
    let release = env
        .read(release_ref)
        .await
        .map_err(|error| FaultError::new(text!("failed to read release artifact: {error:?}")))?;
    let main_commit = env
        .read(main_ref)
        .await
        .map_err(|error| FaultError::new(text!("failed to read engine/main commit: {error:?}")))?;
    let key = FixedStr::<64>::try_from(TREE_PROGRAMS_KEY)
        .map_err(|_| FaultError::new(Str::from_static("invalid tree programs key")))?;
    let programs = release
        .programs
        .get(&key)
        .copied()
        .ok_or_else(|| FaultError::new(Str::from_static("release has no `tree` programs bundle")))?;

    let branch_symbol = spec
        .branch
        .to_symbol()
        .map_err(|error| FaultError::new(text!("invalid session feature branch `{}`: {error}", spec.branch)))?;
    let branch_head = Head::<Commit>::new(branch_symbol);
    let heads = env
        .query::<BranchView>(&BranchQuery::All)
        .await
        .map_err(|error| FaultError::new(text!("branch view query failed: {error:?}")))?;

    let preferred_base = match spec.stage {
        StageId::Void => aethereal_bloomery_views::MAIN_SOURCE.symbol(),
        StageId::Project(project) => {
            HeadRef::Project(project).to_symbol().unwrap_or(aethereal_bloomery_views::MAIN_SOURCE.symbol())
        }
    };
    let (base_symbol, base_ref, base_tree) = match heads.get(preferred_base) {
        Some(project_head) => (preferred_base, project_head.commit, project_head.tree),
        None => (aethereal_bloomery_views::MAIN_SOURCE.symbol(), main_ref, main_commit.tree),
    };
    let owned = OwnedBranch::new(branch_symbol, base_symbol);

    // Clean branch fast-forward on wake/open: if the branch does not exist yet or still points at its clean base
    // commit, advance it to the latest project base head (`project/<id>` when present, else `engine/main`); if dirty,
    // stay pinned to the branch's own tip.
    let initial_tree = match heads.get(branch_symbol) {
        None => {
            env.emit(&branch_head.move_to(base_ref).into_event())?;
            base_tree
        }
        Some(existing) => {
            let is_clean = spec.base_commit.is_some_and(|base| existing.commit == base) || existing.tree == base_tree;
            if is_clean {
                if existing.commit != base_ref {
                    env.emit(&branch_head.move_to(base_ref).into_event())?;
                }
                base_tree
            } else {
                existing.tree
            }
        }
    };
    let owned_ref = env.stage(&owned)?;

    let dynamic_suffix = match spec.context {
        SessionPromptContext::PlainDesk => Str::empty(),
        SessionPromptContext::Agent { agent_id, role, title, system_prompt, reason } => {
            let manifest = lookup_live_agent_manifest_from_genesis(&title, genesis.active_agents, env).await;
            agent_prompt_suffix(agent_id, role, &title, &system_prompt, &spec.branch, &reason, manifest.as_ref())
        }
    };

    let opened = build_acp_session(AcpSessionParams {
        session: spec.session,
        profile: spec.profile,
        programs,
        tree: initial_tree,
        owned_branch: owned_ref,
        branch: branch_symbol,
        branch_ref: spec.branch,
        dynamic_suffix,
        mode: spec.mode,
    })?;
    env.emit(&opened)?;
    Ok(SessionOpenState::Open { workspace_tree: Some(initial_tree) })
}

async fn ensure_desk_session_open(
    session: &SessionId,
    env: &mut ReactorEnv<Reads, Emits>,
) -> Result<SessionOpenState, FaultError> {
    let branch =
        desk_branch(session).map_err(|error| FaultError::new(text!("the session's feature branch: {error}")))?;
    let profile = AgentProfileName::parse(DEFAULT_ACP_PROFILE)
        .map_err(|error| FaultError::new(text!("invalid ACP profile name: {error:?}")))?;
    open_agent_session(
        OpenSessionSpec {
            session: session.clone(),
            stage: StageId::Void,
            branch: HeadRef::Branch(Str::copy_str(branch.symbol().as_str())),
            base_commit: None,
            profile,
            mode: SessionTools::Main,
            context: SessionPromptContext::PlainDesk,
        },
        env,
    )
    .await
}

/// Looks up the live [`AgentManifest`] from `active_agents` (`ACTIVE_AGENTS` bundle set) for `title` (falling back
/// to `DefaultAgent` when `title` is a custom display name), reusing the `GenesisView` already queried.
async fn lookup_live_agent_manifest_from_genesis(
    title: &Str,
    active_agents: ActiveAgentsHead,
    env: &mut ReactorEnv<Reads, Emits>,
) -> Option<AgentManifest> {
    let ActiveAgentsHead::At(set_ref) = active_agents else {
        return None;
    };
    let agent_set = env.read(set_ref).await.ok()?;
    let trimmed = title.as_str().trim();
    let mut fallback: Option<AgentManifest> = None;
    for blob_ref in agent_set.bundles.values() {
        let Ok(blob) = env.read(*blob_ref).await else {
            continue;
        };
        let Ok(manifest) = read_agent_bundle_manifest(&blob.0) else {
            continue;
        };
        for entry in manifest.agents {
            if entry.actor_kind.as_str() == trimmed
                || entry.label.as_str().eq_ignore_ascii_case(trimmed)
                || entry.label.as_str().replace(' ', "").eq_ignore_ascii_case(&trimmed.replace(' ', ""))
            {
                return Some(entry);
            }
            if entry.actor_kind.as_str() == DEFAULT_AGENT_KIND_NAME && fallback.is_none() {
                fallback = Some(entry);
            }
        }
    }
    fallback
}

/// Formats the colony-relative logical path of a Desk-backed agent from its manifest `actor_kind` and `agent_id`.
fn format_self_logical_path(actor_kind: &str, agent_id: AgentId) -> Str {
    let short = actor_kind.rsplit('.').next().unwrap_or(actor_kind);
    if actor_kind == HUMAN_ACTOR_KIND_NAME {
        Str::from_static("human")
    } else {
        text!("{short}:{}", agent_id.raw())
    }
}

/// Formats the compact (~120-token) `[Self: ...]` Self-Card grounded in the live `ACTIVE_AGENTS` `AgentManifest`.
fn format_self_identity_card(agent_id: AgentId, manifest: Option<&AgentManifest>, branch: &HeadRef) -> Str {
    let (path, crate_name, source_file) = match manifest {
        Some(entry) => (
            format_self_logical_path(entry.actor_kind.as_str(), agent_id),
            entry.crate_name.as_str(),
            entry.source_file.as_str(),
        ),
        None => (format_self_logical_path(DEFAULT_AGENT_KIND_NAME, agent_id), "unknown", "unknown"),
    };
    text!(
        "[Self: path={path}, parent=root, crate={crate_name}, file={source_file}, code_source=Inherit, branch={branch}]\n\
         Your live `#[agent]` Rust actor wraps this session and owns your reflexes, state, and session-local tools (`set_code_source`, `send_mail`, `send_patch`, `spawn_child`, `terminate_child`).\n\
         Edit `file` on your branch, compile via `build`, then call `set_code_source` to hot-swap your live WASM actor without touching `engine/main`.\n\
         Use `describe_agent` (e.g. `path: \"human\"` or any peer path) to discover another actor's live `crate_name` and `source_file` on demand.",
    )
}

/// Formats the deterministic `Core tools (N): ...` line from the exact `ToolOffer`s attached to `SessionOpened`.
fn format_offered_tools_line(tools: &[ToolOffer]) -> Str {
    let mut out = String::new();
    let _ = write!(out, "Core tools ({}): ", tools.len());
    for (index, offer) in tools.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "`{}`", offer.tool_name.as_str());
    }
    out.push('.');
    Str::from_owned(out)
}

/// Assembles `SessionOpened.system` with the role-shared static prefix first (cache-friendly across agents of the same
/// role) followed by per-agent dynamic identity, card prompt, handoff context, and feature branch at the end.
fn assemble_system_prompt(tools: &[ToolOffer], mode: SessionTools, branch: &HeadRef, dynamic_suffix: &Str) -> Str {
    let tools_line = format_offered_tools_line(tools);
    let addendum = match mode {
        SessionTools::Main => MAIN_ORCHESTRATOR_ADDENDUM,
        SessionTools::Agent => "",
    };
    if dynamic_suffix.is_empty() {
        text!(
            "{CORE_SYSTEM_PROMPT_INTRO}\n\n{tools_line}\n\n{CORE_SYSTEM_PROMPT_BODY}{addendum}\n\nYour feature branch is `{branch}`."
        )
    } else {
        text!(
            "{CORE_SYSTEM_PROMPT_INTRO}\n\n{tools_line}\n\n{CORE_SYSTEM_PROMPT_BODY}{addendum}\n\n{dynamic_suffix}\n\nYour feature branch is `{branch}`."
        )
    }
}

fn agent_prompt_suffix(
    agent_id: AgentId,
    role: AgentRole,
    title: &Str,
    system_prompt: &Str,
    branch: &HeadRef,
    reason: &HandoffReason,
    manifest: Option<&AgentManifest>,
) -> Str {
    let card_prompt = system_prompt.as_str().trim();
    let self_header = if card_prompt.contains("[Self:") {
        Str::empty()
    } else {
        format_self_identity_card(agent_id, manifest, branch)
    };
    if role == AgentRole::Main && card_prompt.is_empty() {
        return match reason {
            HandoffReason::Handoff(why) if !self_header.is_empty() => {
                text!("{self_header}\n\nContinuing thread `{title}` on branch `{branch}` ({why}).")
            }
            HandoffReason::Handoff(why) => text!("Continuing thread `{title}` on branch `{branch}` ({why})."),
            HandoffReason::Initial => self_header,
        };
    }

    let body = if !card_prompt.is_empty() {
        text!("Agent `{title}` on branch `{branch}`.\n\n{card_prompt}")
    } else {
        text!(
            "You are Bloomery agent `{title}` on branch `{branch}`. Use `build` with inline `edits` to compile via Sabi, then call your session-local `send_patch` tool to send a typed `PatchProposal` to your reviewer or `human`, and reply concisely."
        )
    };
    let base = if self_header.is_empty() {
        body
    } else {
        text!("{self_header}\n\n{body}")
    };
    match reason {
        HandoffReason::Handoff(why) => text!("{base}\n\nSession handoff context: {why}."),
        HandoffReason::Initial => base,
    }
}

async fn checkpoint_session_workspace(
    session: &SessionId,
    explicit_tree: Option<Ref<Tree>>,
    message: &'static str,
    env: &mut ReactorEnv<Reads, Emits>,
) -> Result<(), FaultError> {
    let slot = SlotName::parse(WORKSPACE_SLOT)
        .map_err(|error| FaultError::new(text!("invalid workspace slot name: {error:?}")))?;
    let new_tree = match explicit_tree {
        Some(tree) => tree,
        None => {
            let answer = env.query::<SessionView>(&SessionQuery::BySession(session.clone())).await;
            let Ok(SessionAnswer::Session(state)) = answer else {
                return Ok(());
            };
            let Some(tree) = state.filled_slots().get(&slot).and_then(|value| value.typed::<Tree>()) else {
                return Ok(());
            };
            tree
        }
    };

    let agent_summary = match env.query::<AgentView>(&AgentQuery::BySession(session.clone())).await {
        Ok(AgentAnswer::Summary(summary)) => summary,
        _ => None,
    };
    let genesis = env
        .query::<GenesisView>(&GenesisQuery::DeskOf(session.clone()))
        .await
        .map_err(|error| FaultError::new(text!("genesis view query failed: {error:?}")))?;
    if genesis.desk.is_none() && agent_summary.is_none() {
        return Ok(());
    }

    let branch_head = match &agent_summary {
        Some(summary) => {
            let symbol = summary
                .branch
                .to_symbol()
                .map_err(|error| FaultError::new(text!("invalid agent branch `{}`: {error}", summary.branch)))?;
            Head::<Commit>::new(symbol)
        }
        None => {
            desk_branch(session).map_err(|error| FaultError::new(text!("the session's feature branch: {error}")))?
        }
    };
    let heads = env
        .query::<BranchView>(&BranchQuery::All)
        .await
        .map_err(|error| FaultError::new(text!("branch view query failed: {error:?}")))?;

    let parent = match heads.get(branch_head.symbol()) {
        Some(head) => *head,
        None => match genesis.main_source {
            Some(main) => {
                let tree = env
                    .read(main)
                    .await
                    .map_err(|error| FaultError::new(text!("failed to read engine/main commit: {error:?}")))?
                    .tree;
                BranchHead { head: branch_head.symbol(), commit: main, tree }
            }
            None => return Ok(()),
        },
    };
    if parent.tree == new_tree {
        return Ok(());
    }

    let next_commit = Commit {
        tree: new_tree,
        parents: vec![parent.commit],
        message: Str::from_static(message),
        author: Some(Str::from_static("bloomery")),
    };
    let commit_ref = env.stage(&next_commit)?;
    env.emit(&branch_head.move_to(commit_ref).into_event())?;
    Ok(())
}

/// Resolves inline source snippets for any X-ray element pins in `requested` that carry compile-time `source` metadata.
async fn resolve_desk_pin_snippets(
    requested: &DeskRequested,
    workspace_tree: Option<Ref<Tree>>,
    env: &mut ReactorEnv<Reads, Emits>,
) -> Vec<(u32, Str)> {
    if requested.pin_sources.is_empty() {
        return Vec::new();
    }
    let Some(tree) = workspace_tree else {
        return Vec::new();
    };

    let mut resolved = Vec::new();
    for entry in &requested.pin_sources {
        let screen_hint = requested.pins.iter().find(|pin| pin.id == entry.pin_id).and_then(|pin| match &pin.target {
            PinTarget::Element(element) => screen_hint_of(&element.screen),
            PinTarget::Spot | PinTarget::Backdrop => None,
        });
        if let Some(code) = snippet::resolve_source_snippet(env, tree, &entry.source, screen_hint).await {
            resolved.push((entry.pin_id, code));
        }
    }

    resolved
}

/// Extracts the guest crate hint from a pinned element's [`ScreenOf`], preferring its typed actor kind (which omits
/// instance keys such as `:3`) and falling back to the short screen name without any `:key` suffix.
fn screen_hint_of(screen: &ScreenOf) -> Option<&str> {
    if let Some(leaf) = screen.kind.as_str().rsplit('.').next().filter(|clean| !clean.is_empty()) {
        return Some(leaf);
    }

    screen.name.as_deref().and_then(|name| name.split(':').next()).filter(|clean| !clean.is_empty())
}

/// Appends inline source snippets for any X-ray [`ElementSource`] attached to an [`AgentPrompted`] event or embedded
/// inside a formatted `[Viewport markup]` prompt (such as a newly created Draft agent's `initial_prompt`).
async fn enrich_agent_prompt(
    content: Str,
    sources: &[ElementSource],
    workspace_tree: Option<Ref<Tree>>,
    env: &mut ReactorEnv<Reads, Emits>,
) -> Str {
    let Some(tree) = workspace_tree else {
        return content;
    };

    let markup_entries = snippet::extract_markup_screen_hints(content.as_str());
    let pairs: Vec<(ElementSource, Option<String>)> = if sources.is_empty() {
        markup_entries
    } else {
        sources
            .iter()
            .enumerate()
            .map(|(index, source)| {
                let hint = markup_entries
                    .iter()
                    .find(|(candidate, _)| candidate.file == source.file && candidate.line == source.line)
                    .and_then(|(_, hint)| hint.clone())
                    .or_else(|| markup_entries.get(index).and_then(|(_, hint)| hint.clone()));
                (source.clone(), hint)
            })
            .collect()
    };
    if pairs.is_empty() {
        return content;
    }

    let mut out = String::from(content.as_str());
    let mut appended = false;
    for (source, hint) in &pairs {
        if let Some(code) = snippet::resolve_source_snippet(env, tree, source, hint.as_deref()).await {
            if !appended {
                out.push_str("\n\n[X-ray source context]");
                appended = true;
            }
            let _ = write!(out, "\n- {}:{}", source.file.as_str(), source.line);
            if let Some(style) = source.style.as_deref() {
                let _ = write!(out, " (style: {style})");
            }
            let _ = write!(out, "\n{code}");
        }
    }

    if appended {
        Str::from_owned(out)
    } else {
        content
    }
}

#[reactor(
    name = "bloomery.desk",
    doc = "Opens and prompts Bloomery's ACP desk and multi-agent sessions and checkpoints workspace edits to branches.",
    reads = (SessionView, GenesisView, BranchView, AgentView),
    emits = (
        Event<SessionOpened>,
        Event<SessionSlotsAdded>,
        Event<SessionToolsUpdated>,
        Event<UserPrompted>,
        Event<HeadMoved>,
    ),
)]
impl DeskReactor {
    #[on]
    async fn desk_requested(
        &self,
        requested: DeskRequested,
        env: &mut ReactorEnv<Reads, Emits>,
    ) -> Result<(), FaultError> {
        let session =
            requested.session.id().map_err(|error| FaultError::new(text!("invalid desk session id: {error:?}")))?;
        let SessionOpenState::Open { workspace_tree } = ensure_desk_session_open(&session, env).await? else {
            return Ok(());
        };
        let snippets = resolve_desk_pin_snippets(&requested, workspace_tree, env).await;
        let content = format_desk_prompt_with_snippets(&requested, &snippets);
        env.emit(&UserPrompted { session, content, attachments: requested.media })?;

        Ok(())
    }

    #[on]
    async fn desk_prewarm(&self, prewarm: DeskPrewarm, env: &mut ReactorEnv<Reads, Emits>) -> Result<(), FaultError> {
        let session =
            prewarm.session.id().map_err(|error| FaultError::new(text!("invalid desk session id: {error:?}")))?;
        let _ = ensure_desk_session_open(&session, env).await?;
        Ok(())
    }

    #[on]
    async fn agent_created(&self, created: AgentCreated, env: &mut ReactorEnv<Reads, Emits>) -> Result<(), FaultError> {
        let mode = match created.role {
            AgentRole::Main => SessionTools::Main,
            AgentRole::Agent => SessionTools::Agent,
        };
        let opened = open_agent_session(
            OpenSessionSpec {
                session: created.session.clone(),
                stage: scope_to_stage(created.scope),
                branch: created.branch,
                base_commit: None,
                profile: created.config.profile,
                mode,
                context: SessionPromptContext::Agent {
                    agent_id: created.agent_id,
                    role: created.role,
                    title: created.title,
                    system_prompt: created.system_prompt,
                    reason: HandoffReason::Initial,
                },
            },
            env,
        )
        .await?;
        let SessionOpenState::Open { workspace_tree } = opened else {
            return Ok(());
        };
        if let Some(prompt) = created.initial_prompt {
            let content = enrich_agent_prompt(prompt, &[], workspace_tree, env).await;
            env.emit(&UserPrompted { session: created.session, content, attachments: created.initial_media })?;
        }
        Ok(())
    }

    #[on]
    async fn agent_prompted(
        &self,
        prompted: AgentPrompted,
        env: &mut ReactorEnv<Reads, Emits>,
    ) -> Result<(), FaultError> {
        let answer = env
            .query::<AgentView>(&AgentQuery::ById { agent_id: prompted.agent_id, max_timeline: 1 })
            .await
            .map_err(|error| FaultError::new(text!("agent view query failed: {error:?}")))?;
        let AgentAnswer::Detail(Some(detail)) = answer else {
            return Ok(());
        };
        let summary = detail.summary;
        let mode = match summary.role {
            AgentRole::Main => SessionTools::Main,
            AgentRole::Agent => SessionTools::Agent,
        };
        let spec = OpenSessionSpec {
            session: summary.session.clone(),
            stage: scope_to_stage(summary.scope),
            branch: summary.branch,
            base_commit: summary.base_commit,
            profile: summary.config.profile,
            mode,
            context: SessionPromptContext::Agent {
                agent_id: summary.agent_id,
                role: summary.role,
                title: summary.title,
                system_prompt: summary.system_prompt,
                reason: HandoffReason::Initial,
            },
        };
        let SessionOpenState::Open { workspace_tree } = open_agent_session(spec, env).await? else {
            return Ok(());
        };

        let content = enrich_agent_prompt(prompted.content, &prompted.sources, workspace_tree, env).await;
        env.emit(&UserPrompted { session: summary.session, content, attachments: prompted.media })?;
        Ok(())
    }

    #[on]
    async fn agent_generation_opened(
        &self,
        opened: AgentGenerationOpened,
        env: &mut ReactorEnv<Reads, Emits>,
    ) -> Result<(), FaultError> {
        let answer = env
            .query::<AgentView>(&AgentQuery::ById { agent_id: opened.agent_id, max_timeline: 1 })
            .await
            .map_err(|error| FaultError::new(text!("agent view query failed: {error:?}")))?;
        let AgentAnswer::Detail(Some(detail)) = answer else {
            return Ok(());
        };
        let summary = detail.summary;
        let mode = match summary.role {
            AgentRole::Main => SessionTools::Main,
            AgentRole::Agent => SessionTools::Agent,
        };
        let _ = open_agent_session(
            OpenSessionSpec {
                session: opened.session,
                stage: scope_to_stage(summary.scope),
                branch: opened.branch,
                base_commit: summary.base_commit,
                profile: opened.config.profile,
                mode,
                context: SessionPromptContext::Agent {
                    agent_id: opened.agent_id,
                    role: summary.role,
                    title: summary.title,
                    system_prompt: summary.system_prompt,
                    reason: HandoffReason::Handoff(opened.reason),
                },
            },
            env,
        )
        .await?;
        Ok(())
    }

    #[on]
    async fn turn_completed(
        &self,
        completed: TurnCompleted,
        env: &mut ReactorEnv<Reads, Emits>,
    ) -> Result<(), FaultError> {
        let slot = SlotName::parse(WORKSPACE_SLOT)
            .map_err(|error| FaultError::new(text!("invalid workspace slot name: {error:?}")))?;
        let Some(new_tree) = completed.slots.get(&slot).and_then(|value| value.typed::<Tree>()) else {
            return Ok(());
        };
        checkpoint_session_workspace(&completed.session, Some(new_tree), "desk turn", env).await
    }

    #[on]
    async fn session_cancelled(
        &self,
        cancelled: SessionCancelled,
        env: &mut ReactorEnv<Reads, Emits>,
    ) -> Result<(), FaultError> {
        checkpoint_session_workspace(&cancelled.session, None, "desk checkpoint (stopped)", env).await
    }

    #[on]
    async fn session_faulted(
        &self,
        faulted: SessionFaulted,
        env: &mut ReactorEnv<Reads, Emits>,
    ) -> Result<(), FaultError> {
        checkpoint_session_workspace(&faulted.session, None, "desk checkpoint (faulted)", env).await
    }

    #[on]
    async fn program_bundle_upgraded(
        &self,
        upgraded: ProgramBundleUpgraded,
        env: &mut ReactorEnv<Reads, Emits>,
    ) -> Result<(), FaultError> {
        refresh_active_session_tools(ProgramBundleOverride::Upgrade { from: upgraded.from, to: upgraded.to }, env).await
    }

    #[on]
    async fn booted(&self, _booted: Booted, env: &mut ReactorEnv<Reads, Emits>) -> Result<(), FaultError> {
        refresh_active_session_tools(ProgramBundleOverride::None, env).await
    }
}

/// What [`DeskReactor`] reads.
type Reads = (SessionView, GenesisView, BranchView, AgentView);

/// What [`DeskReactor`] emits.
type Emits =
    (Event<SessionOpened>, Event<SessionSlotsAdded>, Event<SessionToolsUpdated>, Event<UserPrompted>, Event<HeadMoved>);

/// Optional replacement bundle from a [`ProgramBundleUpgraded`] event if `GenesisView` still points at `from`.
enum ProgramBundleOverride {
    None,
    Upgrade { from: Ref<Blob>, to: Ref<Blob> },
}

/// Lazy cache for `BranchView` heads, loaded only when a project-scoped session needs `owned_branch` backfilled.
enum BranchHeadsCache {
    Unloaded,
    Loaded(BranchSnapshot),
}

impl BranchHeadsCache {
    /// Resolves the base branch symbol for `scope`, matching [`open_agent_session`].
    async fn base_symbol_for_scope(
        &mut self,
        scope: AgentScope,
        env: &mut ReactorEnv<Reads, Emits>,
    ) -> Result<Symbol, FaultError> {
        let main = aethereal_bloomery_views::MAIN_SOURCE.symbol();
        let AgentScope::Project(project) = scope else {
            return Ok(main);
        };
        let preferred = HeadRef::Project(project).to_symbol().unwrap_or(main);
        if let Self::Unloaded = self {
            let heads = env
                .query::<BranchView>(&BranchQuery::All)
                .await
                .map_err(|error| FaultError::new(text!("branch view query failed: {error:?}")))?;
            *self = Self::Loaded(heads);
        }
        let Self::Loaded(heads) = self else {
            return Ok(main);
        };
        if heads.get(preferred).is_some() {
            Ok(preferred)
        } else {
            Ok(main)
        }
    }
}

/// Whether every slot bound by `offer`'s inputs and outputs exists in `available_slots`.
fn offer_slots_available(offer: &ToolOffer, available_slots: &BTreeSet<SlotName>) -> bool {
    offer.input_bindings.values().all(|slot| available_slots.contains(slot))
        && offer
            .output_binding
            .as_ref()
            .is_none_or(|binding| binding.slots().iter().all(|slot| available_slots.contains(*slot)))
}

/// Backfills missing `owned_branch` slots and refreshes the compatible offered tool list of every active
/// (non-archived, non-ended) Desk agent session whose `SessionView` tools differ from [`build_session_tools`]. Emits
/// zero events on steady-state boots.
async fn refresh_active_session_tools(
    bundle_override: ProgramBundleOverride,
    env: &mut ReactorEnv<Reads, Emits>,
) -> Result<(), FaultError> {
    let answer = env
        .query::<AgentView>(&AgentQuery::Roster { active_lru_cap: u32::MAX, include_deleted: false })
        .await
        .map_err(|error| FaultError::new(text!("agent view query failed: {error:?}")))?;
    let AgentAnswer::Roster(roster) = answer else {
        return Ok(());
    };
    let active_agents: Vec<_> = roster
        .agents
        .into_iter()
        .filter(|agent| !matches!(agent.roster_state, AgentRosterState::Archived | AgentRosterState::Deleted))
        .collect();
    if active_agents.is_empty() {
        return Ok(());
    }

    let genesis = env
        .query::<GenesisView>(&GenesisQuery::Current)
        .await
        .map_err(|error| FaultError::new(text!("genesis view query failed: {error:?}")))?;
    let Some(release_ref) = genesis.release else {
        return Ok(());
    };
    let release = env
        .read(release_ref)
        .await
        .map_err(|error| FaultError::new(text!("failed to read release artifact: {error:?}")))?;
    let key = FixedStr::<64>::try_from(TREE_PROGRAMS_KEY)
        .map_err(|_| FaultError::new(Str::from_static("invalid tree programs key")))?;
    let Some(release_programs) = release.programs.get(&key).copied() else {
        return Ok(());
    };
    let programs = match bundle_override {
        ProgramBundleOverride::Upgrade { from, to } if release_programs == from => to,
        ProgramBundleOverride::Upgrade { .. } | ProgramBundleOverride::None => release_programs,
    };

    let owned_slot = SlotName::parse(OWNED_BRANCH_SLOT)
        .map_err(|error| FaultError::new(text!("invalid owned branch slot name: {error:?}")))?;
    let mut branch_heads = BranchHeadsCache::Unloaded;

    for agent in active_agents {
        let answer = env.query::<SessionView>(&SessionQuery::BySession(agent.session.clone())).await;
        let Ok(SessionAnswer::Session(state)) = answer else {
            continue;
        };
        if state.is_ended() {
            continue;
        }
        let Ok(branch_symbol) = agent.branch.to_symbol() else {
            continue;
        };

        let mut available_slots: BTreeSet<SlotName> = state.slots().keys().cloned().collect();
        if !available_slots.contains(&owned_slot) {
            let base_symbol = branch_heads.base_symbol_for_scope(agent.scope, env).await?;
            let owned = OwnedBranch::new(branch_symbol, base_symbol);
            let owned_ref = env.stage(&owned)?;
            let added_slots = BTreeMap::from([(owned_slot.clone(), SlotDecl::Filled(owned_ref.erase()))]);
            env.emit(&SessionSlotsAdded { session: agent.session.clone(), slots: added_slots })?;
            available_slots.insert(owned_slot.clone());
        }

        let mode = match agent.role {
            AgentRole::Main => SessionTools::Main,
            AgentRole::Agent => SessionTools::Agent,
        };
        let desired = build_session_tools(agent.session.clone(), programs, branch_symbol, mode)?;
        let compatible_desired: Vec<ToolOffer> =
            desired.into_iter().filter(|offer| offer_slots_available(offer, &available_slots)).collect();
        if state.config().tools != compatible_desired {
            env.emit(&SessionToolsUpdated { session: agent.session, tools: compatible_desired })?;
        }
    }

    Ok(())
}

/// The tool name `name`.
fn tool(name: &'static str) -> Result<ToolName, FaultError> {
    ToolName::parse(name).map_err(|error| FaultError::new(text!("invalid {name} tool name: {error:?}")))
}

/// Which toolset an ACP session receives when opened by [`DeskReactor`].
///
/// - [`SessionTools::Agent`]: Consolidated 12-tool verb-first core (full editing, branch syncing, building, screen
///   observation, interactive sandbox testing, diagnostics, Merkle history, and the crates packed for guests).
/// - [`SessionTools::Main`]: Same 12-tool core plus 3 Studio orchestrator tools (`manage_board`, `manage_agents`,
///   `manage_git_links`) = 15 tools total.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionTools {
    Main,
    Agent,
}

/// Builds the ACP [`SessionOpened`] event for Main or any isolated agent session.
struct AcpSessionParams {
    session: SessionId,
    profile: AgentProfileName,
    programs: Ref<Blob>,
    tree: Ref<Tree>,
    owned_branch: Ref<OwnedBranch>,
    branch: Symbol,
    branch_ref: HeadRef,
    dynamic_suffix: Str,
    mode: SessionTools,
}

fn build_acp_session(params: AcpSessionParams) -> Result<SessionOpened, FaultError> {
    let AcpSessionParams { session, profile, programs, tree, owned_branch, branch, branch_ref, dynamic_suffix, mode } =
        params;
    let workspace_slot = SlotName::parse(WORKSPACE_SLOT)
        .map_err(|error| FaultError::new(text!("invalid workspace slot name: {error:?}")))?;
    let baseline_slot = SlotName::parse(BASELINE_SLOT)
        .map_err(|error| FaultError::new(text!("invalid baseline slot name: {error:?}")))?;
    let owned_slot = SlotName::parse(OWNED_BRANCH_SLOT)
        .map_err(|error| FaultError::new(text!("invalid owned branch slot name: {error:?}")))?;

    let mut builder = SessionBuilder::acp(session, profile, Str::empty());
    let workspace = builder
        .slot(workspace_slot, tree)
        .map_err(|error| FaultError::new(text!("failed to declare workspace slot: {error:?}")))?;
    let baseline = builder
        .slot(baseline_slot, tree)
        .map_err(|error| FaultError::new(text!("failed to declare baseline slot: {error:?}")))?;
    let owned_branch_slot = builder
        .slot(owned_slot, owned_branch)
        .map_err(|error| FaultError::new(text!("failed to declare owned branch slot: {error:?}")))?;

    offer_session_tools(&mut builder, programs, &workspace, &baseline, &owned_branch_slot, branch, mode)?;

    let mut opened = builder.build();
    opened.system = assemble_system_prompt(&opened.tools, mode, &branch_ref, &dynamic_suffix);
    Ok(opened)
}

/// Computes the current canonical [`ToolOffer`] list for a Desk session on `branch` using `programs` and `mode`.
/// Shares [`offer_session_tools`] with [`build_acp_session`] so newly opened and upgraded sessions offer identical
/// tool definitions and slot bindings.
fn build_session_tools(
    session: SessionId,
    programs: Ref<Blob>,
    branch: Symbol,
    mode: SessionTools,
) -> Result<Vec<ToolOffer>, FaultError> {
    let workspace_slot = SlotName::parse(WORKSPACE_SLOT)
        .map_err(|error| FaultError::new(text!("invalid workspace slot name: {error:?}")))?;
    let baseline_slot = SlotName::parse(BASELINE_SLOT)
        .map_err(|error| FaultError::new(text!("invalid baseline slot name: {error:?}")))?;
    let owned_slot = SlotName::parse(OWNED_BRANCH_SLOT)
        .map_err(|error| FaultError::new(text!("invalid owned branch slot name: {error:?}")))?;
    let profile = AgentProfileName::parse(DEFAULT_ACP_PROFILE)
        .map_err(|error| FaultError::new(text!("invalid ACP profile name: {error:?}")))?;

    let mut builder = SessionBuilder::acp(session, profile, Str::empty());
    let workspace = builder
        .empty_slot::<Tree>(workspace_slot)
        .map_err(|error| FaultError::new(text!("failed to declare workspace slot: {error:?}")))?;
    let baseline = builder
        .empty_slot::<Tree>(baseline_slot)
        .map_err(|error| FaultError::new(text!("failed to declare baseline slot: {error:?}")))?;
    let owned_branch_slot = builder
        .empty_slot::<OwnedBranch>(owned_slot)
        .map_err(|error| FaultError::new(text!("failed to declare owned branch slot: {error:?}")))?;

    offer_session_tools(&mut builder, programs, &workspace, &baseline, &owned_branch_slot, branch, mode)?;
    Ok(builder.build().tools)
}

/// Offers the consolidated 12-tool verb-first core (plus the 3 Studio orchestrator tools for [`SessionTools::Main`])
/// onto `builder`, binding every input and output slot uniformly.
fn offer_session_tools(
    builder: &mut SessionBuilder<AcpDriver>,
    programs: Ref<Blob>,
    workspace: &Slot<Tree>,
    baseline: &Slot<Tree>,
    owned_branch_slot: &Slot<OwnedBranch>,
    branch: Symbol,
    mode: SessionTools,
) -> Result<(), FaultError> {
    // Shared 12-tool verb-first core (offered to both `Agent` and `Main` sessions).
    builder
        .offer::<ListTree>(tool("list_tree")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer list_tree: {error:?}")))?
        .bind_input(field!(ListTreeInput::tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind list_tree input: {error:?}")))?;
    builder
        .offer::<SearchTreeProgram>(tool("search_tree")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer search_tree: {error:?}")))?
        .bind_input(field!(SearchTreeInput::tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind search_tree input: {error:?}")))?;
    builder
        .offer::<ReadFile>(tool("read_file")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer read_file: {error:?}")))?
        .bind_input(field!(ReadFileInput::tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind read_file input: {error:?}")))?;
    builder
        .offer::<SteeredEditFileProgram>(tool("edit_file")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer edit_file: {error:?}")))?
        .bind_input(field!(EditFileInput::tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind edit_file input: {error:?}")))?
        .bind_output(field!(SteeredEditFileOutput::new_tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind edit_file output: {error:?}")))?;
    builder
        .offer::<DiffTrees>(tool("diff_trees")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer diff_trees: {error:?}")))?
        .bind_input(field!(DiffTreesInput::base), baseline)
        .map_err(|error| FaultError::new(text!("failed to bind diff_trees base: {error:?}")))?
        .bind_input(field!(DiffTreesInput::target), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind diff_trees head: {error:?}")))?;
    builder
        .offer::<SyncBranchProgram>(tool("sync_branch")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer sync_branch: {error:?}")))?
        .description(text!("{} Branch: `{branch}`.", SyncBranchProgram::DOC))
        .bind_input(field!(SyncBranchInput::tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind sync_branch input: {error:?}")))?
        .bind_input(field!(SyncBranchInput::owned_branch), owned_branch_slot)
        .map_err(|error| FaultError::new(text!("failed to bind sync_branch owned_branch: {error:?}")))?
        .bind_output(field!(SyncBranchOutput::tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind sync_branch output: {error:?}")))?;
    builder
        .offer::<BuildProgram>(tool("build")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer build: {error:?}")))?
        .description(text!("{} Branch: `{branch}`.", BuildProgram::DOC))
        .bind_input(field!(BuildCrate::tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind build input: {error:?}")))?
        .bind_input(field!(BuildCrate::owned_branch), owned_branch_slot)
        .map_err(|error| FaultError::new(text!("failed to bind build owned_branch: {error:?}")))?
        .bind_output(field!(BuildCrateOutput::new_tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind build output: {error:?}")))?;
    builder
        .offer::<InspectScreenProgram>(tool("inspect_screen")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer inspect_screen: {error:?}")))?;
    builder
        .offer::<TestScreenProgram>(tool("test_screen")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer test_screen: {error:?}")))?;
    builder
        .offer::<ReadDiagnosticsProgram>(tool("read_diagnostics")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer read_diagnostics: {error:?}")))?;
    builder
        .offer::<ReadHistoryProgram>(tool("read_history")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer read_history: {error:?}")))?;
    builder
        .offer::<DescribeSabiBaseProgram>(tool("describe_sabi_base")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer describe_sabi_base: {error:?}")))?
        .bind_input(field!(DescribeSabiBaseInput::tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind describe_sabi_base input: {error:?}")))?;

    if mode == SessionTools::Main {
        offer_studio_main_tools(builder, programs, workspace, owned_branch_slot, branch)?;
    }

    Ok(())
}

/// Offers the 3 Studio orchestrator tools exclusively to `Main` sessions (`manage_board`, `manage_agents`,
/// `manage_git_links`).
fn offer_studio_main_tools(
    builder: &mut SessionBuilder<AcpDriver>,
    programs: Ref<Blob>,
    workspace: &Slot<Tree>,
    owned_branch_slot: &Slot<OwnedBranch>,
    branch: Symbol,
) -> Result<(), FaultError> {
    builder
        .offer::<ManageBoardProgram>(tool("manage_board")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer manage_board: {error:?}")))?;
    builder
        .offer::<ManageAgentsProgram>(tool("manage_agents")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer manage_agents: {error:?}")))?;
    builder
        .offer::<ManageGitLinksProgram>(tool("manage_git_links")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer manage_git_links: {error:?}")))?
        .description(text!("{} Branch: `{branch}`.", ManageGitLinksProgram::DOC))
        .bind_input(field!(ManageGitLinksInput::tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind manage_git_links input: {error:?}")))?
        .bind_input(field!(ManageGitLinksInput::owned_branch), owned_branch_slot)
        .map_err(|error| FaultError::new(text!("failed to bind manage_git_links owned_branch: {error:?}")))?;

    Ok(())
}

#[cfg(feature = "bundle")]
aethereal_bloomery_reactor::reactors!(aethereal_bloomery_llm::SessionReactor, DeskReactor);

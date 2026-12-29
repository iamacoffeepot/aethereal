//! Bloomery's genesis reactors bundle: `SessionReactor` and [`DeskReactor`] (ADR-0065, ADR-0069, ADR-0070).
//!
//! [`DeskReactor`] bridges Bloomery's `Desk` UI and the peer ACP session driver:
//! - On [`DeskRequested`] or [`AgentPrompted`], it opens the session on its isolated feature branch when needed,
//!   resolves any X-ray element `source` spans into inline ~15-line code snippets from the workspace Merkle tree, and
//!   emits [`UserPrompted`].
//! - Isolated project/coding agents receive a lean core MCP toolset (minimizing cold schema-loading latency), while
//!   `Main` retains Studio orchestration, board, branch, sandbox, and telemetry tools.
//! - On [`TurnCompleted`], [`SessionCancelled`], and [`SessionFaulted`], any uncommitted workspace edits are
//!   checkpointed onto the session's feature branch — never mutating `engine/main` or `engine/deployed`.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod snippet;

use aethereal_bloomery_journal::{Blob, Head, HeadMoved, Ref, Symbol};
use aethereal_bloomery_llm::{
    AcpDriver, AgentProfileName, SessionAnswer, SessionBuilder, SessionCancelled, SessionFaulted, SessionId,
    SessionOpened, SessionQuery, SessionView, Slot, SlotName, ToolName, TurnCompleted, UserPrompted, field,
};
use aethereal_bloomery_program::{FaultError, Program as _};
use aethereal_bloomery_programs::{
    ActorLogsProgram, BoardScreens, BuildStatusProgram, CaptureFrameProgram, CaptureUiSandboxProgram,
    CloseUiSandboxProgram, CommitLogProgram, CommitWorkspace, CommitWorkspaceProgram, CreateBranchProgram,
    DriveUiSandboxProgram, EditAndPreview, EditAndPreviewOutput, EditAndPreviewProgram, EngineStatsProgram,
    InspectScreenProgram, InspectUiSandboxProgram, LinkBranchProgram, ListAgentsProgram, ListBranchesProgram,
    ListLinksProgram, ListUiSandboxesProgram, OpenBuildUiSandboxProgram, OpenUiSandboxProgram, PinScreenProgram,
    PlanCrateGraph, PlanCrateGraphProgram, ReadAgentTranscriptProgram, ReadFileAtProgram, ReadRecentProgram,
    RecentStallsProgram, RenderStatsProgram, ReorderScreenProgram, RequestBuild, RequestBuildProgram,
    SearchTreeProgram, ShowCommitProgram, SpawnAgentProgram, SteeredEditFileOutput, SteeredEditFileProgram,
    SubmitPatch, SubmitPatchProgram, SyncLinkProgram, UnlinkBranchProgram, UnpinScreenProgram, WaitForBuildProgram,
};
use aethereal_bloomery_reactor::{Event, Queries, ReactorEnv, reactor};
use aethereal_bloomery_tree::programs::{
    DiffTrees, DiffTreesInput, EditFileInput, ListTree, ListTreeInput, ReadFile, ReadFileInput, SearchTreeInput,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    AgentAnswer, AgentCreated, AgentGenerationOpened, AgentPrompted, AgentQuery, AgentRole, AgentScope, AgentView,
    BASELINE_SLOT, BranchHead, BranchQuery, BranchView, DeskPrewarm, DeskRequested, ElementSource, GenesisQuery,
    GenesisView, HeadRef, PinTarget, TREE_PROGRAMS_KEY, WORKSPACE_SLOT, desk_branch, format_desk_prompt_with_snippets,
};
use aethereal_data::{FixedStr, Str, text};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt::Write as _;

/// Default ACP agent profile name used by [`DeskReactor`] (`agy acp`).
const DEFAULT_ACP_PROFILE: &str = "agy";

/// Compact shared system prompt steering every Bloomery ACP session (~3.3 KB).
const CORE_SYSTEM_PROMPT: &str = concat!(
    "You are a coding agent inside Bloomery (Aethereal omni-application). Never call shell tools or `run_command` — ",
    "use Bloomery MCP tools exclusively. Never mutate `engine/main` or `engine/deployed`; all code changes enter ",
    "**Ready to Review** on your feature branch.\n\n",
    "Core tools: `list_tree`, `search_tree`, `read_file`, `edit_file`, `diff_trees`, `edit_and_preview`, ",
    "`submit_patch`, `inspect_screen`, `capture_frame`.\n\n",
    "Fast editing path:\n",
    "- If `[Viewport markup]` already includes a `source:` code snippet, skip `search_tree`/`read_file` and edit ",
    "directly on Turn 1.\n",
    "- Known screen crates under `crates/aethereal-chassis-bloomery/guests/`: `pong/src/lib.rs`, `sandbox/src/lib.rs`, ",
    "`scratchpad/src/lib.rs` (when active lens is Scratchpad, edit ONLY `guests/scratchpad`), `backdrop/src/lib.rs`, ",
    "`stage/src/lib.rs`, `desk/src/` + `desk-ui/src/`.\n",
    "- Prefer ONE `edit_and_preview` call (applies batched `edits`, auto-infers `crate_dir` when omitted, commits to ",
    "your branch, compiles via Sabi, diffs against `engine/main`, and queues into **Ready to Review**). Use ",
    "`submit_patch` if files are already edited. Fix any `BuildFailed` compiler `diagnostics` and re-submit. Reply ",
    "concisely in 2-4 sentences.\n",
    "- When the user asks questions, leaves review notes, or asks not to edit yet, reply without editing files.\n\n",
    "`aethereal-ui` & `Stage` contract:\n",
    "- Text: `Str` has no `From<&str>`; use `Str::from_static(\"...\")`, `Str::copy_str(&s)`, `Str::from_owned(s)`, or ",
    "`text!(\"fmt {x}\")`. Imports outside `aethereal_ui::prelude::*`: `use aethereal_render::text::{Align, Colour, Font};` ",
    "(`Font::Mono`/`Sans`/`Math`, `Align::Centre` British spelling), `use aethereal_actor::Tick;`.\n",
    "- Layout/Style: `width`/`height` (`Length::Pixels`/`Share`/`Auto`), `margin` (`Edges<Length>` — no ",
    "`position`/`inset`), `padding` (`Edges<Space>` or int in `style!`), `gap`, `grow`, `justify_content` ",
    "(`Distribute::SpaceBetween`/`Center`/`Start`/`End`), `align_items` (`Alignment::*`), `background` (`rgb`/`rgba`/`Colour`), ",
    "`border: Border { width, colour }`, `radius: f32`, `font_size: f32` (raw `Style` takes `f32`), `colour`. Prefer ",
    "`aethereal-lattice` controls (`ChromeButton`, `Dropdown`, `ActionMenu`, `ModalDialog`, `Palette`) for consistent ",
    "dark-theme contrast and overlays.\n",
    "- `Stage` / `StageActor`: interactive project stages depend on `aethereal-bloomery-stage = { path = \"../stage\" }`, ",
    "implement `Stage` (`fn title(&self) -> Str` plus optional `summary`/`actions`/`on_*` hooks), invoke ",
    "`aethereal_bloomery_stage::stage!(MyStage);`, declare `#[actor(parent = Anywhere, key = u64, ",
    "with(aethereal_ui::screen, aethereal_bloomery_stage::stage))]`, and call `stage::begin(&s, turn)?` / ",
    "`stage::publish(self, turn)?`. NEVER hardcode `STAGE_ID` or `ProjectId`.\n",
    "- New screen skeleton (`crates/aethereal-chassis-bloomery/guests/<name>/`): `Cargo.toml` sets `edition = \"2024\"`, ",
    "`crate-type = [\"cdylib\"]`, deps `aethereal-actor` (`features = [\"guest\"]`), `aethereal-data`, ",
    "`aethereal-render` (`default-features = false`), `aethereal-ui` (all prebuilt in base layer). `src/lib.rs` uses ",
    "`#![forbid(unsafe_code)]`, `#[cfg(aethereal_guest)] aethereal_actor::guest!(MyScreen);`, ",
    "`#[derive(Bound, Portability)] #[kind(name = \"bloomery.<name>\")]`, `style!`, `view!`, `impl Controls`, ",
    "`#[aethereal_ui::events]`, `#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen))]` with ",
    "`begin(PinConfig)` + `#[tell] fn unpin`, and `impl Upgrades`. Markup/input: `show: <bool>`, `Grid` ",
    "`Track::Fraction`/`Placed::Span`, animation `turn.subscribe::<Tick>()` + `#[on] fn tick`, keyboard ",
    "`Controls::HOTKEYS`.",
);

/// Concise orchestrator addendum appended only to `Main` sessions (~0.7 KB).
const MAIN_ORCHESTRATOR_ADDENDUM: &str = concat!(
    "\n\nMain orchestrator tools: edit directly with `edit_and_preview`/`submit_patch`, OR delegate concurrent ",
    "isolated work with `spawn_agent` (`title`, self-contained `prompt`, `scope`: `General` or `Project(<id>)`) and ",
    "inspect via `list_agents`/`read_agent_transcript`. Studio board/history/sandbox/telemetry tools (`list_screens`, ",
    "`pin_screen`, `unpin_screen`, `reorder_screen`, `inspect_screen`, `capture_frame`, `open_build_ui_sandbox`, ",
    "`inspect_ui_sandbox`, `capture_ui_sandbox`, `list_branches`, `commit_log`, `show_commit`, `read_file_at`, ",
    "`read_recent`, `actor_logs`, `engine_stats`, `render_stats`, `recent_stalls`) are available when needed.",
);

/// Routes [`DeskRequested`] and unified multi-agent events into Bloomery's ACP sessions and checkpoints edited
/// workspace trees onto each session's isolated feature branch.
#[derive(Default)]
pub struct DeskReactor;

/// Parameters needed to open one ACP session on an isolated feature branch.
struct OpenSessionSpec {
    session: SessionId,
    branch: HeadRef,
    base_commit: Option<Ref<Commit>>,
    profile: AgentProfileName,
    mode: SessionTools,
    prompt_prefix: Option<Str>,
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

    // Clean branch fast-forward on wake/open: if the branch does not exist yet or still points at its clean base
    // commit, advance it to the latest `engine/main`; if dirty, stay pinned to the branch's own tip.
    let initial_tree = match heads.get(branch_symbol) {
        None => {
            env.emit(&branch_head.move_to(main_ref).into_event())?;
            main_commit.tree
        }
        Some(existing) => {
            let is_clean =
                spec.base_commit.is_some_and(|base| existing.commit == base) || existing.tree == main_commit.tree;
            if is_clean {
                if existing.commit != main_ref {
                    env.emit(&branch_head.move_to(main_ref).into_event())?;
                }
                main_commit.tree
            } else {
                existing.tree
            }
        }
    };

    let addendum = match spec.mode {
        SessionTools::Main => MAIN_ORCHESTRATOR_ADDENDUM,
        SessionTools::Agent => "",
    };
    let prompt = match spec.prompt_prefix {
        Some(prefix) => {
            text!("{prefix}\n\n{CORE_SYSTEM_PROMPT}{addendum}\n\nYour feature branch is `{}`.", spec.branch)
        }
        None => text!("{CORE_SYSTEM_PROMPT}{addendum}\n\nYour feature branch is `{}`.", spec.branch),
    };

    let opened =
        build_acp_session(spec.session, spec.profile, programs, initial_tree, branch_symbol, prompt, spec.mode)?;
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
            branch: HeadRef::Branch(Str::copy_str(branch.symbol().as_str())),
            base_commit: None,
            profile,
            mode: SessionTools::Main,
            prompt_prefix: None,
        },
        env,
    )
    .await
}

fn agent_prompt_prefix(
    role: AgentRole,
    title: &Str,
    scope: AgentScope,
    branch: &HeadRef,
    reason: Option<&Str>,
) -> Option<Str> {
    if role == AgentRole::Main {
        return reason.map(|why| text!("Continuing Main thread `{title}` on branch `{branch}` ({why})."));
    }

    let scope_label = scope.label();
    let base = text!(
        "You are an isolated Bloomery agent (`{title}`, scope `{scope_label}`) on branch `{branch}`. Prefer a single          `edit_and_preview` call to apply edits, compile via Sabi, and queue into Ready to Review, then reply concisely."
    );
    match reason {
        Some(why) => Some(text!("{base}\n\nSession handoff context: {why}.")),
        None => Some(base),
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
            PinTarget::Element(element) => element.screen.name.as_deref(),
            PinTarget::Spot | PinTarget::Backdrop => None,
        });
        if let Some(code) = snippet::resolve_source_snippet(env, tree, &entry.source, screen_hint).await {
            resolved.push((entry.pin_id, code));
        }
    }

    resolved
}

/// Appends inline source snippets for any X-ray [`ElementSource`] attached to an [`AgentPrompted`] event.
async fn enrich_agent_prompt(
    content: Str,
    sources: &[ElementSource],
    workspace_tree: Option<Ref<Tree>>,
    env: &mut ReactorEnv<Reads, Emits>,
) -> Str {
    if sources.is_empty() {
        return content;
    }
    let Some(tree) = workspace_tree else {
        return content;
    };

    let mut out = String::from(content.as_str());
    let mut appended = false;
    for source in sources {
        if let Some(code) = snippet::resolve_source_snippet(env, tree, source, None).await {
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
    emits = (Event<SessionOpened>, Event<UserPrompted>, Event<HeadMoved>),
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
        let prompt_prefix = agent_prompt_prefix(created.role, &created.title, created.scope, &created.branch, None);
        let opened = open_agent_session(
            OpenSessionSpec {
                session: created.session.clone(),
                branch: created.branch,
                base_commit: None,
                profile: created.config.profile,
                mode,
                prompt_prefix,
            },
            env,
        )
        .await?;
        if matches!(opened, SessionOpenState::Ended) {
            return Ok(());
        }
        if let Some(prompt) = created.initial_prompt {
            env.emit(&UserPrompted { session: created.session, content: prompt, attachments: alloc::vec::Vec::new() })?;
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
        let prompt_prefix = agent_prompt_prefix(summary.role, &summary.title, summary.scope, &summary.branch, None);
        let spec = OpenSessionSpec {
            session: summary.session.clone(),
            branch: summary.branch,
            base_commit: summary.base_commit,
            profile: summary.config.profile,
            mode,
            prompt_prefix,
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
        let prompt_prefix =
            agent_prompt_prefix(summary.role, &summary.title, summary.scope, &opened.branch, Some(&opened.reason));
        let _ = open_agent_session(
            OpenSessionSpec {
                session: opened.session,
                branch: opened.branch,
                base_commit: summary.base_commit,
                profile: opened.config.profile,
                mode,
                prompt_prefix,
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
}

/// What [`DeskReactor`] reads.
type Reads = (SessionView, GenesisView, BranchView, AgentView);

/// What [`DeskReactor`] emits.
type Emits = (Event<SessionOpened>, Event<UserPrompted>, Event<HeadMoved>);

/// The tool name `name`.
fn tool(name: &'static str) -> Result<ToolName, FaultError> {
    ToolName::parse(name).map_err(|error| FaultError::new(text!("invalid {name} tool name: {error:?}")))
}

/// Which toolset an ACP session receives when opened by [`DeskReactor`].
///
/// - [`SessionTools::Agent`]: Lean 9-tool core for isolated coding/project agents (eliminates the +7-11 s lazy schema
///   loading tax caused by exposing 35+ specialized Studio tools to every project session).
/// - [`SessionTools::Main`]: Full Studio & multi-agent orchestrator workbench.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionTools {
    Main,
    Agent,
}

/// Builds the ACP [`SessionOpened`] event for Main or any isolated agent session.
fn build_acp_session(
    session: SessionId,
    profile: AgentProfileName,
    programs: Ref<Blob>,
    tree: Ref<Tree>,
    branch: Symbol,
    prompt: Str,
    mode: SessionTools,
) -> Result<SessionOpened, FaultError> {
    let workspace_slot = SlotName::parse(WORKSPACE_SLOT)
        .map_err(|error| FaultError::new(text!("invalid workspace slot name: {error:?}")))?;
    let baseline_slot = SlotName::parse(BASELINE_SLOT)
        .map_err(|error| FaultError::new(text!("invalid baseline slot name: {error:?}")))?;

    let mut builder = SessionBuilder::acp(session, profile, prompt);
    let workspace = builder
        .slot(workspace_slot, tree)
        .map_err(|error| FaultError::new(text!("failed to declare workspace slot: {error:?}")))?;
    let baseline = builder
        .slot(baseline_slot, tree)
        .map_err(|error| FaultError::new(text!("failed to declare baseline slot: {error:?}")))?;

    // Lean 9-tool core shared by all sessions (Agent & Main).
    builder
        .offer::<ListTree>(tool("list_tree")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer list_tree: {error:?}")))?
        .bind_input(field!(ListTreeInput::tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind list_tree input: {error:?}")))?;
    builder
        .offer::<SearchTreeProgram>(tool("search_tree")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer search_tree: {error:?}")))?
        .bind_input(field!(SearchTreeInput::tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind search_tree input: {error:?}")))?;
    builder
        .offer::<ReadFile>(tool("read_file")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer read_file: {error:?}")))?
        .bind_input(field!(ReadFileInput::tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind read_file input: {error:?}")))?;
    builder
        .offer::<SteeredEditFileProgram>(tool("edit_file")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer edit_file: {error:?}")))?
        .bind_input(field!(EditFileInput::tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind edit_file input: {error:?}")))?
        .bind_output(field!(SteeredEditFileOutput::new_tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind edit_file output: {error:?}")))?;
    builder
        .offer::<DiffTrees>(tool("diff_trees")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer diff_trees: {error:?}")))?
        .bind_input(field!(DiffTreesInput::base), &baseline)
        .map_err(|error| FaultError::new(text!("failed to bind diff_trees base: {error:?}")))?
        .bind_input(field!(DiffTreesInput::target), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind diff_trees head: {error:?}")))?;
    builder
        .offer::<EditAndPreviewProgram>(tool("edit_and_preview")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer edit_and_preview: {error:?}")))?
        .description(text!("{} Branch: `{branch}`.", EditAndPreviewProgram::DOC))
        .bind_input(field!(EditAndPreview::tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind edit_and_preview input: {error:?}")))?
        .bind_output(field!(EditAndPreviewOutput::new_tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind edit_and_preview output: {error:?}")))?;
    builder
        .offer::<SubmitPatchProgram>(tool("submit_patch")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer submit_patch: {error:?}")))?
        .description(text!("{} Branch: `{branch}`.", SubmitPatchProgram::DOC))
        .bind_input(field!(SubmitPatch::tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind submit_patch input: {error:?}")))?;
    builder
        .offer::<InspectScreenProgram>(tool("inspect_screen")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer inspect_screen: {error:?}")))?;
    builder
        .offer::<CaptureFrameProgram>(tool("capture_frame")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer capture_frame: {error:?}")))?;

    if mode == SessionTools::Main {
        offer_studio_main_tools(&mut builder, programs, &workspace, branch)?;
    }

    Ok(builder.build())
}

/// Offers Studio board, branch/history, offscreen sandbox, build-step, telemetry, and multi-agent orchestration tools
/// exclusively to `Main` sessions.
fn offer_studio_main_tools(
    builder: &mut SessionBuilder<AcpDriver>,
    programs: Ref<Blob>,
    workspace: &Slot<Tree>,
    branch: Symbol,
) -> Result<(), FaultError> {
    builder
        .offer::<BoardScreens>(tool("list_screens")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer list_screens: {error:?}")))?;
    builder
        .offer::<PinScreenProgram>(tool("pin_screen")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer pin_screen: {error:?}")))?;
    builder
        .offer::<UnpinScreenProgram>(tool("unpin_screen")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer unpin_screen: {error:?}")))?;
    builder
        .offer::<ReorderScreenProgram>(tool("reorder_screen")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer reorder_screen: {error:?}")))?;
    builder
        .offer::<ListBranchesProgram>(tool("list_branches")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer list_branches: {error:?}")))?;
    builder
        .offer::<CreateBranchProgram>(tool("create_branch")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer create_branch: {error:?}")))?;
    builder
        .offer::<CommitWorkspaceProgram>(tool("commit_workspace")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer commit_workspace: {error:?}")))?
        .description(text!("{} Branch: `{branch}`.", CommitWorkspaceProgram::DOC))
        .bind_input(field!(CommitWorkspace::tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind commit_workspace input: {error:?}")))?;
    builder
        .offer::<ListLinksProgram>(tool("list_links")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer list_links: {error:?}")))?;
    builder
        .offer::<LinkBranchProgram>(tool("link_branch")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer link_branch: {error:?}")))?
        .description(text!("{} Branch: `{branch}`.", LinkBranchProgram::DOC));
    builder
        .offer::<SyncLinkProgram>(tool("sync_link")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer sync_link: {error:?}")))?
        .description(text!("{} Branch: `{branch}`.", SyncLinkProgram::DOC));
    builder
        .offer::<UnlinkBranchProgram>(tool("unlink_branch")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer unlink_branch: {error:?}")))?
        .description(text!("{} Branch: `{branch}`.", UnlinkBranchProgram::DOC));
    builder
        .offer::<CommitLogProgram>(tool("commit_log")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer commit_log: {error:?}")))?;
    builder
        .offer::<ShowCommitProgram>(tool("show_commit")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer show_commit: {error:?}")))?;
    builder
        .offer::<ReadFileAtProgram>(tool("read_file_at")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer read_file_at: {error:?}")))?;
    builder
        .offer::<PlanCrateGraphProgram>(tool("plan_crate_graph")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer plan_crate_graph: {error:?}")))?
        .bind_input(field!(PlanCrateGraph::tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind plan_crate_graph input: {error:?}")))?;
    builder
        .offer::<RequestBuildProgram>(tool("request_build")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer request_build: {error:?}")))?
        .bind_input(field!(RequestBuild::tree), workspace)
        .map_err(|error| FaultError::new(text!("failed to bind request_build input: {error:?}")))?;
    builder
        .offer::<WaitForBuildProgram>(tool("wait_for_build")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer wait_for_build: {error:?}")))?;
    builder
        .offer::<BuildStatusProgram>(tool("build_status")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer build_status: {error:?}")))?;
    builder
        .offer::<ReadRecentProgram>(tool("read_recent")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer read_recent: {error:?}")))?;
    builder
        .offer::<ActorLogsProgram>(tool("actor_logs")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer actor_logs: {error:?}")))?;
    builder
        .offer::<EngineStatsProgram>(tool("engine_stats")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer engine_stats: {error:?}")))?;
    builder
        .offer::<RenderStatsProgram>(tool("render_stats")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer render_stats: {error:?}")))?;
    builder
        .offer::<RecentStallsProgram>(tool("recent_stalls")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer recent_stalls: {error:?}")))?;
    builder
        .offer::<OpenUiSandboxProgram>(tool("open_ui_sandbox")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer open_ui_sandbox: {error:?}")))?;
    builder
        .offer::<OpenBuildUiSandboxProgram>(tool("open_build_ui_sandbox")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer open_build_ui_sandbox: {error:?}")))?;
    builder
        .offer::<InspectUiSandboxProgram>(tool("inspect_ui_sandbox")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer inspect_ui_sandbox: {error:?}")))?;
    builder
        .offer::<DriveUiSandboxProgram>(tool("sandbox_input")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer sandbox_input: {error:?}")))?;
    builder
        .offer::<CaptureUiSandboxProgram>(tool("capture_ui_sandbox")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer capture_ui_sandbox: {error:?}")))?;
    builder
        .offer::<CloseUiSandboxProgram>(tool("close_ui_sandbox")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer close_ui_sandbox: {error:?}")))?;
    builder
        .offer::<ListUiSandboxesProgram>(tool("list_ui_sandboxes")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer list_ui_sandboxes: {error:?}")))?;
    builder
        .offer::<SpawnAgentProgram>(tool("spawn_agent")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer spawn_agent: {error:?}")))?;
    builder
        .offer::<ListAgentsProgram>(tool("list_agents")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer list_agents: {error:?}")))?;
    builder
        .offer::<ReadAgentTranscriptProgram>(tool("read_agent_transcript")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer read_agent_transcript: {error:?}")))?;

    Ok(())
}

#[cfg(feature = "bundle")]
aethereal_bloomery_reactor::reactors!(aethereal_bloomery_llm::SessionReactor, DeskReactor);

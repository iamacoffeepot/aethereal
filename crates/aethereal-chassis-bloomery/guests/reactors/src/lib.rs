//! Bloomery's genesis reactors bundle: `SessionReactor` and [`DeskReactor`] (ADR-0065, ADR-0069, ADR-0070).
//!
//! [`DeskReactor`] bridges Bloomery's `Desk` UI and the peer ACP session driver:
//! - On [`DeskRequested`], it prompts the desk session the request names, which the desk chose: it opens that session
//!   first when it is not yet open, making the session's own feature branch, `branch/desk-<session>` ([`desk_branch`]),
//!   at `engine/main`'s commit, as an ACP session backed by `"agy"` bound to that commit's Merkle [`Tree`] with
//!   `list_tree`, `read_file`, `edit_file`, and `diff_trees`, the board's live `list_screens`, `pin_screen`,
//!   `unpin_screen`, and `reorder_screen` ([`BoardScreens`] and its siblings), the build's `plan_crate_graph` and
//!   `request_build` of the workspace, `build_status`, and `publish_build`, and the branches' `list_branches`,
//!   `create_branch`, `commit_workspace` of the workspace, and `merge_branch` (ADR-0071), then emits
//!   [`UserPrompted`]. A request to a session that has ended is dropped: the desk sees its session ended and asks its
//!   next.
//! - On [`TurnCompleted`], whenever a desk session updated its `workspace` slot to a [`Tree`] its feature branch does
//!   not hold yet, it stages a new [`Commit`] parented on the branch and moves the branch to it. A workspace the agent
//!   committed itself mid-turn with `commit_workspace` is held already, as every view it reads has folded through the
//!   entries before [`TurnCompleted`]: it is not committed twice. It never moves `engine/main`, which moves only as the
//!   agent merges into it or deploys with `promote`, nor `engine/deployed`, which moves only once a deploy's modules
//!   went live.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use aethereal_bloomery_journal::{Blob, Entry, HeadMoved, Ref, Symbol};
use aethereal_bloomery_llm::{
    AgentProfileName, SessionAnswer, SessionBuilder, SessionId, SessionOpened, SessionQuery, SessionView, SlotName,
    ToolName, TurnCompleted, UserPrompted, field,
};
use aethereal_bloomery_program::{FaultError, Program as _};
use aethereal_bloomery_programs::{
    ActorLogsProgram, BoardScreens, BuildStatusProgram, CaptureFrameProgram, CaptureUiSandboxProgram,
    CloseUiSandboxProgram, CommitLogProgram, CommitWorkspace, CommitWorkspaceProgram, CreateBranchProgram,
    DriveUiSandboxProgram, EngineStatsProgram, InspectUiSandboxProgram, ListBranchesProgram, ListUiSandboxesProgram,
    ListWorkersProgram, OpenBuildUiSandboxProgram, OpenUiSandboxProgram, PinScreenProgram, PlanCrateGraph,
    PlanCrateGraphProgram, ReadFileAtProgram, ReadRecentProgram, RecentStallsProgram, RenderStatsProgram,
    ReorderScreenProgram, RequestBuild, RequestBuildProgram, ShowCommitProgram, SpawnWorkerProgram,
    SteeredEditFileOutput, SteeredEditFileProgram, SubmitPatch, SubmitPatchProgram, UnpinScreenProgram,
    WaitForBuildProgram,
};
use aethereal_bloomery_reactor::{Event, OnReaction, Queries, Reactor, ReactorEnv, ReactorName, dispatch_reaction};
use aethereal_bloomery_tree::programs::{
    DiffTrees, DiffTreesInput, EditFileInput, ListTree, ListTreeInput, ReadFile, ReadFileInput, SearchTree,
    SearchTreeInput,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    BASELINE_SLOT, BranchHead, BranchQuery, BranchView, DeskPrewarm, DeskRequested, GenesisQuery, GenesisView,
    TREE_PROGRAMS_KEY, WORKSPACE_SLOT, WorkerDispatched, WorkerKind, desk_branch, format_desk_prompt,
    is_worker_session,
};
use aethereal_data::{FixedStr, Str, text};
use alloc::vec;

/// Default ACP agent profile name used by [`DeskReactor`] (`agy acp`).
const DEFAULT_ACP_PROFILE: &str = "agy";

/// System prompt steering the coding agent inside Bloomery's desk session; the session's feature branch is named after
/// it.
const DESK_SYSTEM_PROMPT: &str = "You are Main, the orchestrator running inside Bloomery, the Aethereal omni-application. Never call shell tools or `run_command` — edit, compile, verify, and delegate exclusively through Bloomery MCP tools. \
Non-blocking background workers (DEFAULT for code changes, UI polish, `/optimize`, and audits): whenever the user asks for multi-step code edits, new screens, UI/UX improvements, `/optimize`, or deep audits, do NOT block the main chat with dozens of inline tool calls — immediately dispatch an isolated background worker with `spawn_worker` (`intent`, detailed self-contained `prompt` including target crate/files/X-Ray coordinates/acceptance criteria, `stage`, and `kind`: `code` for edits/features, `optimize` for offscreen `UiSandbox` audit+fix loops, or `audit` for read-only inspection reports). Each worker runs concurrently in its own ACP session and isolated branch (`branch/desk-worker-<id>`), streams live progress into the Queue drawer's `Workers` panel, and places verified patches into `Ready to Review`. After calling `spawn_worker`, reply concisely in 1-2 sentences with the worker ID and branch so control returns to the user immediately. Use `list_workers` when the user asks about running or finished workers. Answer direct questions, quick read-only checks, or review notes inline without spawning a worker. \
Fast editing workflow: for edits to an existing built-in screen, skip `list_tree`, `list_screens`, `Cargo.toml`, and \
pre-edit `capture_frame` — go straight to `search_tree` (passing `path` and `context_lines: 6`) or a targeted \
`read_file` window (`start_line`/`end_line`, <= 160 lines) on the known file: \
Pong is `crates/aethereal-chassis-bloomery/guests/pong/src/lib.rs`, \
Sandbox is `crates/aethereal-chassis-bloomery/guests/sandbox/src/lib.rs`, \
Scratchpad is `crates/aethereal-chassis-bloomery/guests/scratchpad/src/lib.rs` (isolated UI corkboard sharing `aethereal-bloomery-desk-ui` tokens — when the prompt indicates the active lens is Scratchpad, iterate ONLY in `guests/scratchpad` and do not touch `guests/desk` unless asked to promote), \
Backdrop is `crates/aethereal-chassis-bloomery/guests/backdrop/src/lib.rs`, \
StageBus is `crates/aethereal-chassis-bloomery/guests/stage/src/lib.rs`, \
Desk is under `crates/aethereal-chassis-bloomery/guests/desk/src/` (and its shared pure UI/styles/widgets under `crates/aethereal-chassis-bloomery/guests/desk-ui/src/`). \
Batch multiple edits to a file into ONE `edit_file` (`Batch`) call, build and queue for review in ONE `submit_patch` \
call, and reply concisely in 2-4 sentences explaining what is ready in the Queue. \
When the user is leaving review notes, asking questions, or explicitly asks you not to edit yet, respond concisely \
and record their notes without modifying files until they ask you to make changes. Use your bloomery \
MCP tools (`list_tree`, `search_tree`, `read_file`, `edit_file`, `diff_trees`) to inspect and modify your workspace \
Merkle tree (`read_file` returns 1-indexed `line | text` slices with optional `start_line`/`end_line`, `edit_file` \
supports `Write`/`Replace`/`ReplaceLines`/`Batch`/`Move`/`Delete`, `search_tree` searches literals or regexes with \
optional `glob`/`path`/`context_lines`, `list_tree` supports `max_depth`/`glob`, and `diff_trees` returns unified \
line patches), \
which began as `engine/main`'s tree. Call `list_screens` (read only) to see which screens are live on the Bloomery \
board right now: each screen's name, actor kind, draw layer, and the actor path it stands at beneath the board, with \
the board's own actor path and the window viewport every screen spans; `pin_screen`, `unpin_screen`, and \
`reorder_screen` place a screen of a kind the library holds on the board, take it away, and move it between or \
within the layers `back`, `board`, and `top`. Use `read_recent` and `actor_logs` to inspect live engine and actor \
logs, `capture_frame` to capture a fresh PNG of a window after deploying or editing UI, offscreen UI sandbox tools (`open_ui_sandbox`, `open_build_ui_sandbox`, `inspect_ui_sandbox`, `sandbox_input`, `capture_ui_sandbox`, `close_ui_sandbox`, `list_ui_sandboxes`) to audit, drive, and screenshot screens without touching the live window or state (`bloomery.desk` supports named fixtures `fixture-review`, `fixture-queue`, `fixture-chat`), and `engine_stats` / \
`render_stats` / `recent_stalls` to inspect memory, backlog, GPU frame telemetry, and recent slow-turn causal chains. Inline `:pin_N:` or `:screen/element:` tokens in the user's prose name \
what the `[Viewport markup]` section describes: spatial pins, inspected UI elements (each with its actor path, \
screen, key, role, and bounds), and drawn annotations, all in the viewport's logical pixels, which the attached \
screenshot shows.\n\nSource control works like Git: `engine/main` is the canonical source, `engine/deployed` the \
source whose code is live, `engine/upstream` the source the release shipped, and your session has its own feature \
branch. `commit_workspace` commits your workspace onto your feature branch at once (and does nothing when the branch \
holds it already); every turn that leaves your workspace changed is also committed there as it ends, never to \
`engine/main`. `list_branches` shows every head with its commit and tree; `commit_log`, `show_commit`, and \
`read_file_at` inspect commit history, past diffs, and historical file contents by branch head or commit digest; \
`create_branch` makes another. Code changes are gated through user review: you never mutate `engine/main` or \
`engine/deployed` directly.\n\nBuild and queue for review in one call: \
edit with `edit_file`, then call `submit_patch` with `branch` (your feature branch), `crate_dir` \
(`crates/aethereal-chassis-bloomery/guests/pong` for `Pong`, \
`crates/aethereal-chassis-bloomery/guests/sandbox` for `Sandbox`, \
`crates/aethereal-chassis-bloomery/guests/scratchpad` for `Scratchpad`, \
`crates/aethereal-chassis-bloomery/guests/backdrop` for `VoidBackdrop`, `crates/aethereal-chassis-bloomery/guests/desk` for \
`Desk`, or a new guest crate's directory under `crates/aethereal-chassis-bloomery/guests/<name>`), a concise `title` \
and `summary`, and optional `pin: { name }` for a new screen. `submit_patch` commits onto your feature branch, plans, \
compiles via Sabi, diffs against `engine/main`, and places the verified patch into **Ready to Review** for the user \
to inspect, live-preview, and merge. If compilation fails, nothing is queued and `BuildFailed` returns full compiler \
`diagnostics` so you can fix the code and call `submit_patch` again. Lower-level inspection and build tools \
(`commit_workspace`, `plan_crate_graph`, `request_build`, `wait_for_build`, `build_status`) remain available.\n\nNew pinned screen cheat sheet (create under `crates/aethereal-chassis-bloomery/guests/<name>/` — all four \
dependencies below are prebuilt in the base layer so `plan_crate_graph` builds only your crate):\n\
`Cargo.toml`:\n\
```toml\n\
[package]\n\
name = \"my-screen\"\n\
version = \"0.1.0\"\n\
edition = \"2024\"\n\
[lib]\n\
crate-type = [\"cdylib\"]\n\
[dependencies]\n\
aethereal-actor = { path = \"../../../aethereal-actor\", features = [\"guest\"] }\n\
aethereal-data = { path = \"../../../aethereal-data\" }\n\
aethereal-render = { path = \"../../../aethereal-render\", default-features = false }\n\
aethereal-ui = { path = \"../../../aethereal-ui\" }\n\
```\n\
`src/lib.rs`:\n\
```rust\n\
#![forbid(unsafe_code)]\n\
use aethereal_actor::{Anywhere, Beginning, Fault, Portability, Portable, TakeOverError, Turn, Upgrade, Upgrades, actor};\n\
use aethereal_data::Bound;\n\
use aethereal_render::pass::Interface;\n\
use aethereal_ui::prelude::*;\n\
#[cfg(aethereal_guest)]\n\
aethereal_actor::guest!(MyScreen);\n\
#[derive(Bound, Portability)]\n\
#[kind(name = \"bloomery.my_screen\")]\n\
pub struct MyScreen { ui: Screen, count: u32 }\n\
aethereal_ui::style! {\n\
    pub root { width: Length::Share(1.0), height: Length::Share(1.0) }\n\
    pub card {\n\
        margin: Edges { left: Length::Pixels(100.0), top: Length::Pixels(100.0), right: Length::Pixels(0.0), bottom: Length::Pixels(0.0) },\n\
        width: Length::Pixels(240.0), height: Length::Pixels(160.0), padding: 12, gap: 8, radius: 10.0,\n\
        background: rgb(30, 42, 68), border: Border { width: 1.0, colour: rgb(80, 120, 190) },\n\
    }\n\
    pub label { font_size: 16, colour: \"#f5f5f5\" }\n\
}\n\
aethereal_ui::view! { MyScreen, ui,\n\
    Column { style: root,\n\
        Column { style: card,\n\
            Text { style: label, \"Count: {self.count}\" }\n\
            Button { click => self.inc(), Text { style: label, \"+1\" } }\n\
        }\n\
    }\n\
}\n\
impl Controls for MyScreen {}\n\
#[aethereal_ui::events]\n\
impl MyScreen {\n\
    fn inc(&mut self, _: &mut Turn<'_, Self>) -> Result<(), Fault> { self.count += 1; Ok(()) }\n\
}\n\
#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen))]\n\
impl MyScreen {\n\
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {\n\
        let ui = Screen::begin(Target::of::<Interface>(config.frame), config.viewport, turn)?;\n\
        Ok(Self { ui, count: 0 })\n\
    }\n\
    #[tell]\n\
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> { turn.close(); Ok(()) }\n\
}\n\
impl Upgrades for MyScreen {\n\
    fn upgrade(&self) -> Upgrade { Upgrade::Now }\n\
    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {\n\
        Ok(Self { ui: old.form.ui?.ok_or_else(|| TakeOverError::missing(\"ui\"))?, count: old.form.count.ok().flatten().unwrap_or(0) })\n\
    }\n\
}\n\
```\n\
Fast path for new screens: do NOT explore `crates/aethereal-ui/` or `crates/aethereal-actor/` before coding — \
everything needed for interactive apps and games is in this cheat sheet. Write `Cargo.toml` and `src/lib.rs` \
immediately (you can issue both `edit_file` calls in parallel) and call `submit_patch` (Sabi compiles in ~3s and \
returns full rustc diagnostics in `BuildFailed` if anything needs adjustment).\n\nKey `aethereal_ui` API reference:\n- Strings: `aethereal_data::Str` does NOT implement `From<&str>`. Use `Str::from_static(\"...\")`, \
`Str::copy_str(&s)`, `Str::from_owned(string)`, or `text!(\"fmt {x}\")` (already in `aethereal_ui::prelude`).\n- Imports outside `prelude`: `use aethereal_render::text::{Align, Colour, Font};` (`Font::Mono`/`Font::Sans`/\
`Font::Math`, `Align::Left`/`Align::Centre`/`Align::Right` — British spelling `Centre`), `use aethereal_actor::Tick;` for animation.\n- Layout & positioning: a root container with clear background passes clicks through to screens beneath; place \
widgets or moving entities (paddles, balls, cards) at logical `(x, y)` via `margin: Edges { left: Length::Pixels(x), \
top: Length::Pixels(y), right: Length::Pixels(0.0), bottom: Length::Pixels(0.0) }` inside a full-viewport `Stack` \
or `Column` (`Style` has no `position`/`inset`). `Grid` takes `columns: vec![Track::Fraction(1.0); 4]` (`Track::Pixels`/\
`Share`/`Fraction`/`Auto`) and children span via `column: Placed::Span(2)` or `Placed::At { line: 1, span: 2 }`.\n- Common `Style` fields: `width`/`height`/`min_width`/`max_width` (`Length::Pixels`/`Share`/`Auto`), `margin` \
(`Edges<Length>` or `Edges::all(...)`), `padding` (`Edges<Space>` or integer in `style!`), `gap` (`Gap { rows, columns }` \
or integer in `style!`), `grow`, `shrink`, `wrap`, `justify_content` (`Distribute::SpaceBetween`/`Start`/`End`/\
`Center`/`Stretch`/`SpaceAround`/`SpaceEvenly`/`Normal`), `align_items` (`Alignment::Start`/`End`/`Center`/\
`Baseline`/`Stretch`), `background` (`rgb`/`rgba`/`Colour`), `border` (`Border { width, colour }`), `radius` (`f32`), \
`font` (`Font`), `font_size` (`f32`), `colour` (`Colour`), `text_align` (`Align`).\n- `view!` markup: show/hide any element with `show: <bool>`; pass dynamic styles via plain Rust `fn my_style(...) -> Style` \
(`Style { width: Length::Pixels(w), font_size: 16.0, ..Style::default() }` — raw `Style` structs take `f32` literals for `font_size`, unlike `style!` which also accepts integers); repeat items inside a container with \
`items: self.rows() as row key row.id,` followed by one child element; `Text { style: s, \"fmt {x}\" }` or \
`Text { style: s, text: self.label.clone() }`; `Button { style: s, click => self.f(arg), ... }` (method signature \
`fn f(&mut self, _: &mut Turn<'_, Self>, arg: T) -> Result<(), Fault>`); `TextInput { style: s, text: self.s.clone(), \
change => self.on_change(), submit => self.on_submit() }` (`on_change` takes `String`); \
`Slider { style: s, value: self.v, min: 0.0, max: 100.0, step: 1.0, change => self.on_slide() }` (`f32`); \
`Toggle { style: s, on: self.b, change => self.on_toggle() }` (`bool`); \
`Bar { style: s, fraction: self.pct, fill: Fill::Right }`.\n- Animation (`Tick`): call `turn.subscribe::<Tick>();` inside `begin`, then add `#[on] fn tick(&mut self, tick: Tick, \
_: &mut Turn<'_, Self>) -> Result<(), Fault>` inside `#[actor(...)] impl MyScreen` (`let dt = tick.delta_nanos as f32 * 1e-9;`).\n- Keyboard (`Controls`): implement `const HOTKEYS: &'static [&'static str] = &[\"KeyW\", \"KeyS\", \"ArrowUp\", \
\"ArrowDown\", \"Space\"];` and `fn key(&mut self, _: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault>` \
(`key.code` is physical key like `\"KeyW\"`/`\"ArrowUp\"`/`\"Enter\"`/`\"Escape\"`, `key.key` is layout text, \
`key.repeat: bool`, `key.held.{shift, control, alt, meta}`).\n- Custom 2D canvas (optional; prefer `Stack` + dynamic `fn -> Style` for simple games): add \
`aethereal-math = { path = \"../../../aethereal-math\" }` (prebuilt in base layer), implement `aethereal_ui::Widget` \
with `type State = Stateless;`, `fn arrange(&self) -> Arrange { Arrange::Leaf }`, and `fn draw(&self, _: &Stateless, \
_: &Style, laid: &Laid, draws: &mut Draws<'_, '_>)` calling `draws.quad(Quad { rect: Rect2 { min: Vec2::new(x0, y0), \
max: Vec2::new(x1, y1) }, clip: laid.clip, colour, border_width: 0.0, border_colour: Colour::CLEAR, radius: 0.0, \
sample: Sample::Solid })` (origin `laid.content.min`).";

/// Routes [`DeskRequested`] into Bloomery's ACP session and commits edited workspace trees onto the session's feature
/// branch.
#[derive(Default)]
pub struct DeskReactor;

impl Reactor for DeskReactor {
    const NAME: ReactorName = ReactorName::new("bloomery.desk");
    const DOC: &'static str =
        "Opens and prompts Bloomery's ACP desk session and commits workspace edits to its feature branch.";

    type Subscribes = (Event<DeskRequested>, Event<TurnCompleted>, Event<DeskPrewarm>, Event<WorkerDispatched>);
    type Reads = (SessionView, GenesisView, BranchView);
    type Emits = (Event<SessionOpened>, Event<UserPrompted>, Event<HeadMoved>);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        dispatch_reaction(self, entry, env).await
    }
}

async fn open_session_with_mode(
    session: &SessionId,
    mode: SessionTools,
    worker_meta: Option<(WorkerKind, &Str)>,
    env: &mut ReactorEnv<Reads, Emits>,
) -> Result<bool, FaultError> {
    let known = env.query::<SessionView>(&SessionQuery::BySession(session.clone())).await;
    match known {
        Ok(SessionAnswer::Session(state)) if state.is_ended() => return Ok(false),
        Ok(SessionAnswer::Session(_)) => return Ok(true),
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
    let branch =
        desk_branch(session).map_err(|error| FaultError::new(text!("the session's feature branch: {error}")))?;
    let prompt = match worker_meta {
        Some((kind, stage)) => worker_system_prompt(kind, stage, branch.symbol()),
        None => text!("{DESK_SYSTEM_PROMPT}\n\nYour feature branch is `{}`.", branch.symbol()),
    };

    let opened = build_acp_session(session.clone(), programs, main_commit.tree, branch.symbol(), prompt, mode)?;
    env.emit(&opened)?;
    env.emit(&branch.move_to(main_ref).into_event())?;
    Ok(true)
}

async fn ensure_desk_session_open(session: &SessionId, env: &mut ReactorEnv<Reads, Emits>) -> Result<bool, FaultError> {
    open_session_with_mode(session, SessionTools::MainDesk, None, env).await
}

impl OnReaction<Event<DeskRequested>> for DeskReactor {
    async fn on(
        &self,
        _: &Entry,
        requested: DeskRequested,
        env: &mut ReactorEnv<Reads, Emits>,
    ) -> Result<(), FaultError> {
        let session =
            requested.session.id().map_err(|error| FaultError::new(text!("invalid desk session id: {error:?}")))?;
        if !ensure_desk_session_open(&session, env).await? {
            return Ok(());
        }
        let content = format_desk_prompt(&requested);
        env.emit(&UserPrompted { session, content, attachments: requested.media })?;

        Ok(())
    }
}

impl OnReaction<Event<DeskPrewarm>> for DeskReactor {
    async fn on(&self, _: &Entry, prewarm: DeskPrewarm, env: &mut ReactorEnv<Reads, Emits>) -> Result<(), FaultError> {
        let session =
            prewarm.session.id().map_err(|error| FaultError::new(text!("invalid desk session id: {error:?}")))?;
        let _ = ensure_desk_session_open(&session, env).await?;
        Ok(())
    }
}

impl OnReaction<Event<WorkerDispatched>> for DeskReactor {
    async fn on(
        &self,
        _: &Entry,
        dispatched: WorkerDispatched,
        env: &mut ReactorEnv<Reads, Emits>,
    ) -> Result<(), FaultError> {
        let mode = match dispatched.kind {
            WorkerKind::Code | WorkerKind::Optimize => SessionTools::CodingWorker,
            WorkerKind::Audit => SessionTools::AuditWorker,
        };
        if !open_session_with_mode(&dispatched.session, mode, Some((dispatched.kind, &dispatched.stage)), env).await? {
            return Ok(());
        }
        env.emit(&UserPrompted {
            session: dispatched.session,
            content: dispatched.prompt,
            attachments: alloc::vec::Vec::new(),
        })?;
        Ok(())
    }
}

impl OnReaction<Event<TurnCompleted>> for DeskReactor {
    async fn on(
        &self,
        _: &Entry,
        completed: TurnCompleted,
        env: &mut ReactorEnv<Reads, Emits>,
    ) -> Result<(), FaultError> {
        let slot = SlotName::parse(WORKSPACE_SLOT)
            .map_err(|error| FaultError::new(text!("invalid workspace slot name: {error:?}")))?;
        let Some(new_tree) = completed.slots.get(&slot).and_then(|value| value.typed::<Tree>()) else {
            return Ok(());
        };
        let genesis = env
            .query::<GenesisView>(&GenesisQuery::DeskOf(completed.session.clone()))
            .await
            .map_err(|error| FaultError::new(text!("genesis view query failed: {error:?}")))?;
        if genesis.desk.is_none() && !is_worker_session(&completed.session) {
            return Ok(());
        }
        let branch = desk_branch(&completed.session)
            .map_err(|error| FaultError::new(text!("the session's feature branch: {error}")))?;
        let heads = env
            .query::<BranchView>(&BranchQuery::All)
            .await
            .map_err(|error| FaultError::new(text!("branch view query failed: {error:?}")))?;

        // A session opened before feature branches were made has none: its first commit starts it from
        // `engine/main`, which it began on.
        let parent = match heads.get(branch.symbol()) {
            Some(head) => *head,
            None => match genesis.main_source {
                Some(main) => {
                    let tree = env
                        .read(main)
                        .await
                        .map_err(|error| FaultError::new(text!("failed to read engine/main commit: {error:?}")))?
                        .tree;
                    BranchHead { head: branch.symbol(), commit: main, tree }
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
            message: Str::from_static("desk turn"),
            author: Some(Str::from_static("bloomery")),
        };
        let commit_ref = env.stage(&next_commit)?;
        env.emit(&branch.move_to(commit_ref).into_event())?;

        Ok(())
    }
}

/// What [`DeskReactor`] reads.
type Reads = (SessionView, GenesisView, BranchView);

/// What [`DeskReactor`] emits.
type Emits = (Event<SessionOpened>, Event<UserPrompted>, Event<HeadMoved>);

/// The tool name `name`.
fn tool(name: &'static str) -> Result<ToolName, FaultError> {
    ToolName::parse(name).map_err(|error| FaultError::new(text!("invalid {name} tool name: {error:?}")))
}

/// Which toolset an ACP session receives when opened by [`DeskReactor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionTools {
    MainDesk,
    CodingWorker,
    AuditWorker,
}

/// Builds a focused system prompt for a background worker session based on its [`WorkerKind`].
fn worker_system_prompt(kind: WorkerKind, stage: &Str, branch: Symbol) -> Str {
    let role_guidance = match kind {
        WorkerKind::Code => {
            "You are an isolated Bloomery background coding worker. Work autonomously in your own workspace Merkle tree without asking follow-up questions: inspect the target files, batch edits into `edit_file`, verify via Sabi (`submit_patch` — or `request_build` + `open_build_ui_sandbox` + `submit_patch` passing the verified `build` sequence number so it does not recompile), and finish with a concise 2-3 sentence summary."
        }
        WorkerKind::Optimize => {
            "You are an isolated Bloomery background UI optimization worker. Inspect the target screen inside an offscreen `UiSandbox` (`open_ui_sandbox`, `inspect_ui_sandbox`, `sandbox_input`, `capture_ui_sandbox`, `close_ui_sandbox`), fix concrete layout/UX/visual issues with `edit_file`, build once with `request_build` + `wait_for_build`, verify your compiled module with `open_build_ui_sandbox` + `inspect_ui_sandbox` + `capture_ui_sandbox`, then queue the verified patch with `submit_patch` passing that `build` sequence number so it reuses the build without recompiling. Finish with a concise 2-3 sentence summary."
        }
        WorkerKind::Audit => {
            "You are an isolated read-only Bloomery audit worker. You cannot edit files or queue patches. Inspect the workspace files, live telemetry, and offscreen `UiSandbox` screens (`open_ui_sandbox`, `inspect_ui_sandbox`, `sandbox_input`, `capture_ui_sandbox`, `close_ui_sandbox`) and finish with a concise, actionable findings summary."
        }
    };
    text!(
        "{role_guidance}\n\nTarget stage: `{stage}`. Your isolated feature branch is `{branch}`.\n\n{DESK_SYSTEM_PROMPT}"
    )
}

/// Builds the ACP [`SessionOpened`] event for Bloomery's Main desk session or an isolated background worker session.
fn build_acp_session(
    session: SessionId,
    programs: Ref<Blob>,
    tree: Ref<Tree>,
    branch: Symbol,
    prompt: Str,
    mode: SessionTools,
) -> Result<SessionOpened, FaultError> {
    let profile = AgentProfileName::parse(DEFAULT_ACP_PROFILE)
        .map_err(|error| FaultError::new(text!("invalid ACP profile name: {error:?}")))?;
    let workspace_slot = SlotName::parse(WORKSPACE_SLOT)
        .map_err(|error| FaultError::new(text!("invalid workspace slot name: {error:?}")))?;
    let baseline_slot = SlotName::parse(BASELINE_SLOT)
        .map_err(|error| FaultError::new(text!("invalid baseline slot name: {error:?}")))?;

    let mut builder = SessionBuilder::acp(session, profile, prompt);
    let workspace = builder
        .slot(workspace_slot, tree)
        .map_err(|error| FaultError::new(text!("failed to bind workspace slot: {error:?}")))?;
    let baseline = builder
        .slot(baseline_slot, tree)
        .map_err(|error| FaultError::new(text!("failed to bind baseline slot: {error:?}")))?;

    builder
        .offer::<ListTree>(tool("list_tree")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer list_tree: {error:?}")))?
        .bind_input(field!(ListTreeInput::tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind list_tree input: {error:?}")))?;
    builder
        .offer::<ReadFile>(tool("read_file")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer read_file: {error:?}")))?
        .bind_input(field!(ReadFileInput::tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind read_file input: {error:?}")))?;
    builder
        .offer::<DiffTrees>(tool("diff_trees")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer diff_trees: {error:?}")))?
        .bind_input(field!(DiffTreesInput::base), &baseline)
        .map_err(|error| FaultError::new(text!("failed to bind diff_trees base: {error:?}")))?
        .bind_input(field!(DiffTreesInput::target), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind diff_trees target: {error:?}")))?;
    builder
        .offer::<SearchTree>(tool("search_tree")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer search_tree: {error:?}")))?
        .bind_input(field!(SearchTreeInput::tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind search_tree input: {error:?}")))?;
    builder
        .offer::<BoardScreens>(tool("list_screens")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer list_screens: {error:?}")))?;
    builder
        .offer::<ListBranchesProgram>(tool("list_branches")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer list_branches: {error:?}")))?;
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
        .offer::<ReadRecentProgram>(tool("read_recent")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer read_recent: {error:?}")))?;
    builder
        .offer::<ActorLogsProgram>(tool("actor_logs")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer actor_logs: {error:?}")))?;
    builder
        .offer::<CaptureFrameProgram>(tool("capture_frame")?, programs)
        .map_err(|error| FaultError::new(text!("failed to offer capture_frame: {error:?}")))?;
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

    if matches!(mode, SessionTools::MainDesk | SessionTools::CodingWorker) {
        builder
            .offer::<SteeredEditFileProgram>(tool("edit_file")?, programs)
            .map_err(|error| FaultError::new(text!("failed to offer edit_file: {error:?}")))?
            .bind_input(field!(EditFileInput::tree), &workspace)
            .map_err(|error| FaultError::new(text!("failed to bind edit_file input: {error:?}")))?
            .bind_output(field!(SteeredEditFileOutput::new_tree), &workspace)
            .map_err(|error| FaultError::new(text!("failed to bind edit_file output: {error:?}")))?;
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
            .offer::<PlanCrateGraphProgram>(tool("plan_crate_graph")?, programs)
            .map_err(|error| FaultError::new(text!("failed to offer plan_crate_graph: {error:?}")))?
            .bind_input(field!(PlanCrateGraph::tree), &workspace)
            .map_err(|error| FaultError::new(text!("failed to bind plan_crate_graph input: {error:?}")))?;
        builder
            .offer::<RequestBuildProgram>(tool("request_build")?, programs)
            .map_err(|error| FaultError::new(text!("failed to offer request_build: {error:?}")))?
            .bind_input(field!(RequestBuild::tree), &workspace)
            .map_err(|error| FaultError::new(text!("failed to bind request_build input: {error:?}")))?;
        builder
            .offer::<WaitForBuildProgram>(tool("wait_for_build")?, programs)
            .map_err(|error| FaultError::new(text!("failed to offer wait_for_build: {error:?}")))?;
        builder
            .offer::<BuildStatusProgram>(tool("build_status")?, programs)
            .map_err(|error| FaultError::new(text!("failed to offer build_status: {error:?}")))?;
        builder
            .offer::<SubmitPatchProgram>(tool("submit_patch")?, programs)
            .map_err(|error| FaultError::new(text!("failed to offer submit_patch: {error:?}")))?
            .description(text!(
                "{} Your feature branch, which you commit onto, is `{branch}`.",
                SubmitPatchProgram::DOC
            ))
            .bind_input(field!(SubmitPatch::tree), &workspace)
            .map_err(|error| FaultError::new(text!("failed to bind submit_patch input: {error:?}")))?;
        builder
            .offer::<CreateBranchProgram>(tool("create_branch")?, programs)
            .map_err(|error| FaultError::new(text!("failed to offer create_branch: {error:?}")))?;
        builder
            .offer::<CommitWorkspaceProgram>(tool("commit_workspace")?, programs)
            .map_err(|error| FaultError::new(text!("failed to offer commit_workspace: {error:?}")))?
            .description(text!(
                "{} Your feature branch, which you commit onto, is `{branch}`.",
                CommitWorkspaceProgram::DOC
            ))
            .bind_input(field!(CommitWorkspace::tree), &workspace)
            .map_err(|error| FaultError::new(text!("failed to bind commit_workspace input: {error:?}")))?;
    }

    if mode == SessionTools::MainDesk {
        builder
            .offer::<SpawnWorkerProgram>(tool("spawn_worker")?, programs)
            .map_err(|error| FaultError::new(text!("failed to offer spawn_worker: {error:?}")))?;
        builder
            .offer::<ListWorkersProgram>(tool("list_workers")?, programs)
            .map_err(|error| FaultError::new(text!("failed to offer list_workers: {error:?}")))?;
    }

    Ok(builder.build())
}

#[cfg(feature = "bundle")]
aethereal_bloomery_reactor::reactors!(aethereal_bloomery_llm::SessionReactor, DeskReactor);

//! Bloomery's genesis reactors bundle: `SessionReactor` and [`DeskReactor`] (ADR-0065, ADR-0069, ADR-0070).
//!
//! [`DeskReactor`] bridges Bloomery's `Desk` UI and the peer ACP session driver:
//! - On [`DeskRequested`], it prompts the desk session the request names, which the desk chose: it opens that session
//!   first when it is not yet open, as an ACP session backed by `"agy"` bound to `engine/main`'s Merkle [`Tree`] with
//!   `list_tree`, `read_file`, `edit_file`, and `diff_trees`, the board's live `list_screens` ([`BoardScreens`]), and
//!   the build's `request_build` of the workspace, `build_status`, and `publish_build` (ADR-0071), then emits
//!   [`UserPrompted`]. A request to a session that has ended is dropped: the desk sees its session ended and asks its
//!   next.
//! - On [`TurnCompleted`], whenever a desk session updated its `workspace` slot to a new [`Tree`], it stages a new
//!   [`Commit`] parented on the current `engine/main` commit and advances `engine/main`.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use aethereal_bloomery_journal::{Blob, Entry, HeadMoved, Ref};
use aethereal_bloomery_llm::{
    AgentProfileName, SessionAnswer, SessionBuilder, SessionId, SessionOpened, SessionQuery, SessionView, SlotName,
    ToolName, TurnCompleted, UserPrompted, field,
};
use aethereal_bloomery_program::FaultError;
use aethereal_bloomery_programs::{
    BoardScreens, BuildStatusProgram, PublishBuildProgram, RequestBuild, RequestBuildProgram,
};
use aethereal_bloomery_reactor::{Event, OnReaction, Queries, Reactor, ReactorEnv, ReactorName, dispatch_reaction};
use aethereal_bloomery_tree::programs::{
    DiffTrees, DiffTreesInput, EditFile, EditFileInput, EditFileOutput, ListTree, ListTreeInput, ReadFile,
    ReadFileInput,
};
use aethereal_bloomery_tree::{Commit, Tree};
use aethereal_bloomery_views::{
    BASELINE_SLOT, DeskRequested, GenesisQuery, GenesisView, MAIN_SOURCE, TREE_PROGRAMS_KEY, WORKSPACE_SLOT,
    format_desk_prompt,
};
use aethereal_data::{FixedStr, Str, text};
use alloc::vec;

/// Default ACP agent profile name used by [`DeskReactor`] (`agy acp`).
const DEFAULT_ACP_PROFILE: &str = "agy";

/// System prompt steering the coding agent inside Bloomery's desk session.
const DESK_SYSTEM_PROMPT: &str = "You are running inside Bloomery, the Aethereal omni-application. Use your bloomery MCP tools (`list_tree`, `read_file`, `edit_file`, `diff_trees`) to inspect and modify the workspace Merkle tree (`engine/main`). Call `list_screens` (read only) to see which screens are live on the Bloomery board right now: each screen's name, actor kind, draw layer, and the actor path it stands at beneath the board, with the board's own actor path and the window viewport every screen spans. Inline `:pin_N:` or `:screen/element:` tokens in the user's prose name what the `[Viewport markup]` section describes: spatial pins, inspected UI elements (each with its actor path, screen, key, role, and bounds), and drawn annotations, all in the viewport's logical pixels, which the attached screenshot shows. Call `request_build` with a crate graph (its target a `cdylib`, each crate's `source_root` a directory of the workspace) to compile the workspace through Sabi, and `build_status` to read how it went: its diagnostics, or its module's `.wasm`. Call `publish_build` with a completed build to hot-reload its module into the running engine, live actors moving onto it; publishing an earlier build rolls back to it.";

/// Routes [`DeskRequested`] into Bloomery's ACP session and commits edited workspace trees back onto `engine/main`.
#[derive(Default)]
pub struct DeskReactor;

impl Reactor for DeskReactor {
    const NAME: ReactorName = ReactorName::new("bloomery.desk");
    const DOC: &'static str =
        "Opens and prompts Bloomery's ACP desk session and commits workspace edits to engine/main.";

    type Subscribes = (Event<DeskRequested>, Event<TurnCompleted>);
    type Reads = (SessionView, GenesisView);
    type Emits = (Event<SessionOpened>, Event<UserPrompted>, Event<HeadMoved>);
    type Config = ();

    async fn react(&self, entry: &Entry, env: &mut ReactorEnv<Self::Reads, Self::Emits>) -> Result<(), FaultError> {
        dispatch_reaction(self, entry, env).await
    }
}

impl OnReaction<Event<DeskRequested>> for DeskReactor {
    async fn on(
        &self,
        _: &Entry,
        requested: DeskRequested,
        env: &mut ReactorEnv<(SessionView, GenesisView), (Event<SessionOpened>, Event<UserPrompted>, Event<HeadMoved>)>,
    ) -> Result<(), FaultError> {
        let session =
            requested.session.id().map_err(|error| FaultError::new(text!("invalid desk session id: {error:?}")))?;
        let known = env.query::<SessionView>(&SessionQuery::BySession(session.clone())).await;

        match known {
            Ok(SessionAnswer::Session(state)) if state.is_ended() => return Ok(()),
            Ok(SessionAnswer::Session(_)) => {}
            _ => {
                let genesis = env
                    .query::<GenesisView>(&GenesisQuery::Current)
                    .await
                    .map_err(|error| FaultError::new(text!("genesis view query failed: {error:?}")))?;
                let release_ref = genesis
                    .release
                    .ok_or_else(|| FaultError::new(Str::from_static("genesis release head is not set")))?;
                let main_ref = genesis
                    .main_source
                    .ok_or_else(|| FaultError::new(Str::from_static("engine/main head is not set")))?;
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
                let opened = build_desk_session(session.clone(), programs, main_commit.tree)?;
                env.emit(&opened)?;
            }
        }

        let content = format_desk_prompt(&requested);
        env.emit(&UserPrompted { session, content, attachments: requested.media })?;

        Ok(())
    }
}

impl OnReaction<Event<TurnCompleted>> for DeskReactor {
    async fn on(
        &self,
        _: &Entry,
        completed: TurnCompleted,
        env: &mut ReactorEnv<(SessionView, GenesisView), (Event<SessionOpened>, Event<UserPrompted>, Event<HeadMoved>)>,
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
        if genesis.desk.is_none() {
            return Ok(());
        }
        let Some(main_ref) = genesis.main_source else {
            return Ok(());
        };
        let main_commit = env
            .read(main_ref)
            .await
            .map_err(|error| FaultError::new(text!("failed to read engine/main commit: {error:?}")))?;
        if main_commit.tree == new_tree {
            return Ok(());
        }

        let next_commit = Commit {
            tree: new_tree,
            parents: vec![main_ref],
            message: Str::from_static("desk turn"),
            author: Some(Str::from_static("bloomery")),
        };
        let commit_ref = env.stage(&next_commit)?;
        env.emit(&MAIN_SOURCE.move_to(commit_ref).into_event())?;

        Ok(())
    }
}

/// Builds the ACP [`SessionOpened`] event for Bloomery's desk session with the four workspace tree tools and the
/// build's `request_build` bound to its workspace, and the board's `list_screens` and the build's `build_status` and
/// `publish_build` offered, which read no slot.
fn build_desk_session(session: SessionId, programs: Ref<Blob>, tree: Ref<Tree>) -> Result<SessionOpened, FaultError> {
    let profile = AgentProfileName::parse(DEFAULT_ACP_PROFILE)
        .map_err(|error| FaultError::new(text!("invalid ACP profile name: {error:?}")))?;
    let workspace_slot = SlotName::parse(WORKSPACE_SLOT)
        .map_err(|error| FaultError::new(text!("invalid workspace slot name: {error:?}")))?;
    let baseline_slot = SlotName::parse(BASELINE_SLOT)
        .map_err(|error| FaultError::new(text!("invalid baseline slot name: {error:?}")))?;
    let list_tree_name = ToolName::parse("list_tree")
        .map_err(|error| FaultError::new(text!("invalid list_tree tool name: {error:?}")))?;
    let read_file_name = ToolName::parse("read_file")
        .map_err(|error| FaultError::new(text!("invalid read_file tool name: {error:?}")))?;
    let edit_file_name = ToolName::parse("edit_file")
        .map_err(|error| FaultError::new(text!("invalid edit_file tool name: {error:?}")))?;
    let diff_trees_name = ToolName::parse("diff_trees")
        .map_err(|error| FaultError::new(text!("invalid diff_trees tool name: {error:?}")))?;
    let list_screens_name = ToolName::parse("list_screens")
        .map_err(|error| FaultError::new(text!("invalid list_screens tool name: {error:?}")))?;
    let request_build_name = ToolName::parse("request_build")
        .map_err(|error| FaultError::new(text!("invalid request_build tool name: {error:?}")))?;
    let build_status_name = ToolName::parse("build_status")
        .map_err(|error| FaultError::new(text!("invalid build_status tool name: {error:?}")))?;
    let publish_build_name = ToolName::parse("publish_build")
        .map_err(|error| FaultError::new(text!("invalid publish_build tool name: {error:?}")))?;

    let mut builder = SessionBuilder::acp(session, profile, Str::from_static(DESK_SYSTEM_PROMPT));
    let workspace = builder
        .slot(workspace_slot, tree)
        .map_err(|error| FaultError::new(text!("failed to bind workspace slot: {error:?}")))?;
    let baseline = builder
        .slot(baseline_slot, tree)
        .map_err(|error| FaultError::new(text!("failed to bind baseline slot: {error:?}")))?;

    builder
        .offer::<ListTree>(list_tree_name, programs)
        .map_err(|error| FaultError::new(text!("failed to offer list_tree: {error:?}")))?
        .bind_input(field!(ListTreeInput::tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind list_tree input: {error:?}")))?;
    builder
        .offer::<ReadFile>(read_file_name, programs)
        .map_err(|error| FaultError::new(text!("failed to offer read_file: {error:?}")))?
        .bind_input(field!(ReadFileInput::tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind read_file input: {error:?}")))?;
    builder
        .offer::<EditFile>(edit_file_name, programs)
        .map_err(|error| FaultError::new(text!("failed to offer edit_file: {error:?}")))?
        .bind_input(field!(EditFileInput::tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind edit_file input: {error:?}")))?
        .bind_output(field!(EditFileOutput::new_tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind edit_file output: {error:?}")))?;
    builder
        .offer::<DiffTrees>(diff_trees_name, programs)
        .map_err(|error| FaultError::new(text!("failed to offer diff_trees: {error:?}")))?
        .bind_input(field!(DiffTreesInput::base), &baseline)
        .map_err(|error| FaultError::new(text!("failed to bind diff_trees base: {error:?}")))?
        .bind_input(field!(DiffTreesInput::target), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind diff_trees target: {error:?}")))?;
    builder
        .offer::<BoardScreens>(list_screens_name, programs)
        .map_err(|error| FaultError::new(text!("failed to offer list_screens: {error:?}")))?;
    builder
        .offer::<RequestBuildProgram>(request_build_name, programs)
        .map_err(|error| FaultError::new(text!("failed to offer request_build: {error:?}")))?
        .bind_input(field!(RequestBuild::tree), &workspace)
        .map_err(|error| FaultError::new(text!("failed to bind request_build input: {error:?}")))?;
    builder
        .offer::<BuildStatusProgram>(build_status_name, programs)
        .map_err(|error| FaultError::new(text!("failed to offer build_status: {error:?}")))?;
    builder
        .offer::<PublishBuildProgram>(publish_build_name, programs)
        .map_err(|error| FaultError::new(text!("failed to offer publish_build: {error:?}")))?;

    Ok(builder.build())
}

#[cfg(feature = "bundle")]
aethereal_bloomery_reactor::reactors!(aethereal_bloomery_llm::SessionReactor, DeskReactor);

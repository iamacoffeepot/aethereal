//! The board's tools, offered to the desk's agent as programs (ADR-0064 §7, ADR-0069 §4): [`BoardScreens`], the
//! board's `list_screens`, so the agent reads which screens are live on the window and where each one's actor stands;
//! and [`PinScreenProgram`], [`UnpinScreenProgram`], and [`ReorderScreenProgram`], the board's `pin_screen`,
//! `unpin_screen`, and `reorder_screen`, so the agent places a screen it built and deployed, and takes it away again.
//!
//! Each is the board's own tool, called through the engine's tools effect as any actor of the engine may call it: its
//! input is the board's own, and what it answers is the board's, never a copy the program keeps or makes up.

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_tools::{Done, ToolSpec};
use aethereal_ui::{
    InspectBoardScreen, ListScreens, PinScreen, PinnedScreen, ReorderScreen, ScreenInspected, ScreenList, UnpinScreen,
};

/// Lists the screens pinned on the board, in draw order from bottom to top, by asking the board through the engine's
/// `list_screens` tool. Read only: it pins, moves, and unpins nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct BoardScreens;

impl Program for BoardScreens {
    const NAME: ProgramName = ProgramName::new("bloomery.board.list_screens");
    const DOC: &'static str = "List live screens on the board (name, kind, layer, actor path, viewport). Read only.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ListScreens;
    type Result = ScreenList;

    async fn run(&self, input: &ListScreens, env: &mut Env<Self::Mode>) -> Result<ScreenList, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Pins a screen of a kind the library holds on the board, by asking the board through the engine's `pin_screen` tool.
#[derive(Debug, Clone, Copy, Default)]
pub struct PinScreenProgram;

impl Program for PinScreenProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.board.pin_screen");
    const DOC: &'static str = PinScreen::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = PinScreen;
    type Result = PinnedScreen;

    async fn run(&self, input: &PinScreen, env: &mut Env<Self::Mode>) -> Result<PinnedScreen, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Unpins a screen from the board, by asking the board through the engine's `unpin_screen` tool.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnpinScreenProgram;

impl Program for UnpinScreenProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.board.unpin_screen");
    const DOC: &'static str = UnpinScreen::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = UnpinScreen;
    type Result = Done;

    async fn run(&self, input: &UnpinScreen, env: &mut Env<Self::Mode>) -> Result<Done, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Moves a pinned screen within its layer or into another, by asking the board through the engine's `reorder_screen`
/// tool.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReorderScreenProgram;

impl Program for ReorderScreenProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.board.reorder_screen");
    const DOC: &'static str = ReorderScreen::DOC;

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ReorderScreen;
    type Result = Done;

    async fn run(&self, input: &ReorderScreen, env: &mut Env<Self::Mode>) -> Result<Done, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

/// Inspects a live pinned screen's laid-out widget tree (including source spans) and deterministic UX/layout audit
/// findings through `CorkBoard`'s `inspect_screen` tool.
#[derive(Debug, Clone, Copy, Default)]
pub struct InspectScreenProgram;

impl Program for InspectScreenProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.board.inspect_screen");
    const DOC: &'static str = "Inspect a live pinned screen's laid-out widget tree (bounds, text, source spans) and                                layout/contrast audit findings.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = InspectBoardScreen;
    type Result = ScreenInspected;

    async fn run(&self, input: &InspectBoardScreen, env: &mut Env<Self::Mode>) -> Result<ScreenInspected, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

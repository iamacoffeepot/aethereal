//! Consolidated CorkBoard management program (`manage_board`) offered to `Main` sessions (ADR-0059, ADR-0069).

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_data::{KindName, Plain};
use aethereal_tools::Done;
use aethereal_ui::{ListScreens, PinLayer, PinName, PinScreen, PinnedScreen, ReorderScreen, ScreenList, UnpinScreen};

/// Which CorkBoard operation `manage_board` performs.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.board.action")]
pub enum BoardAction {
    /// List all live pinned screens on the board in bottom-to-top draw order (read-only).
    List,
    /// Pin a screen of `kind` onto the board under `name`.
    Pin {
        /// Unique screen name on the board (e.g. `notes`, `hud`, `clock`).
        name: PinName,
        /// Actor kind name to spawn from the library's head (e.g. `bloomery.pong`).
        kind: KindName,
        /// Optional draw-order layer (`back`, `board`, or `top`; defaults to `board`).
        layer: Option<PinLayer>,
        /// Optional insertion index within its layer (appended to top when omitted).
        at: Option<u32>,
    },
    /// Unpin the screen named `name` from the board.
    Unpin {
        /// Pinned screen name to remove.
        name: PinName,
    },
    /// Move the pinned screen `name` to `index` within its layer (or into `layer`).
    Reorder {
        /// Pinned screen name to move.
        name: PinName,
        /// Target index within the layer (0 is bottom).
        index: u32,
        /// Optional new draw-order layer (`back`, `board`, or `top`).
        layer: Option<PinLayer>,
    },
}

/// Input of `manage_board`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.board.manage_input")]
pub struct ManageBoardInput {
    /// Board operation to perform (`List`, `Pin`, `Unpin`, or `Reorder`).
    pub action: BoardAction,
}

/// Output of `manage_board`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.board.manage_output")]
pub enum BoardOutput {
    /// Result of `BoardAction::List`.
    Listed(ScreenList),
    /// Result of `BoardAction::Pin`.
    Pinned(PinnedScreen),
    /// Result of `BoardAction::Unpin`.
    Unpinned(Done),
    /// Result of `BoardAction::Reorder`.
    Reordered(Done),
}

/// Consolidated CorkBoard management program (`manage_board`): lists, pins, unpins, or reorders live board screens.
#[derive(Debug, Clone, Copy, Default)]
pub struct ManageBoardProgram;

impl Program for ManageBoardProgram {
    const NAME: ProgramName = ProgramName::new("bloomery.board.manage_board");
    const DOC: &'static str = "Manage live screens on the Studio board via `action`: `List` (read-only draw order),                                `Pin { name, kind, layer, at }`, `Unpin { name }`, or `Reorder { name, index, layer }`.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ManageBoardInput;
    type Result = BoardOutput;

    async fn run(&self, input: &ManageBoardInput, env: &mut Env<Self::Mode>) -> Result<BoardOutput, FaultError> {
        let output = match &input.action {
            BoardAction::List => BoardOutput::Listed(env.call_typed(&ListScreens).await?),
            BoardAction::Pin { name, kind, layer, at } => {
                let req = PinScreen { name: name.clone(), kind: kind.clone(), layer: *layer, at: *at };
                BoardOutput::Pinned(env.call_typed(&req).await?)
            }
            BoardAction::Unpin { name } => {
                let req = UnpinScreen { name: name.clone() };
                BoardOutput::Unpinned(env.call_typed(&req).await?)
            }
            BoardAction::Reorder { name, index, layer } => {
                let req = ReorderScreen { name: name.clone(), index: *index, layer: *layer };
                BoardOutput::Reordered(env.call_typed(&req).await?)
            }
        };

        Ok(output)
    }
}

//! [`BoardScreens`]: the board's `list_screens`, offered to the desk's agent as a program, so the agent reads which
//! screens are live on the window and where each one's actor stands (ADR-0064 §7, ADR-0069 §4).
//!
//! It is the board's own tool, called through the engine's tools effect as any actor of the engine may call it: what
//! it answers is the board's [`ScreenList`], never a copy the program keeps or makes up.

use aethereal_bloomery_effects::tools::{CallToolEnv as _, CallToolRequest};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Sampled};
use aethereal_ui::{ListScreens, ScreenList};

/// Lists the screens pinned on the board, in draw order from bottom to top, by asking the board through the engine's
/// `list_screens` tool. Read only: it pins, moves, and unpins nothing.
#[derive(Debug, Clone, Copy, Default)]
pub struct BoardScreens;

impl Program for BoardScreens {
    const NAME: ProgramName = ProgramName::new("bloomery.board.list_screens");
    const DOC: &'static str = "Lists the screens live on the Bloomery board, in draw order from bottom (`back`) to top \
                               (`top`): each screen's `name`, actor `kind`, draw `layer`, and the `actor` path it \
                               stands at beneath the board; with the board's own actor path and the window \
                               `viewport` (logical `size`, frame pixels, and UI `scale`) every screen spans. Read \
                               only.";

    type Mode = Sampled<(CallToolRequest,)>;
    type Input = ListScreens;
    type Result = ScreenList;

    async fn run(&self, input: &ListScreens, env: &mut Env<Self::Mode>) -> Result<ScreenList, FaultError> {
        Ok(env.call_typed(input).await?)
    }
}

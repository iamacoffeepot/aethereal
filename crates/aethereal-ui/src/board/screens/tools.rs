//! `Screens`'s tools (`pin_screen`, `unpin_screen`, `reorder_screen`, `list_screens`, `inspect_screen`,
//! `drive_screen`), served by [`ScreensTools`] inside a program's [`Toolbox`](aethereal_tools::Toolbox) using the
//! [`BoardControl`] capability provided by [`Screens`](super::Screens) (ADR-0037, ADR-0053, ADR-0059).

use crate::board::{
    BoardControl, BoardDriveReply, BoardInspectReply, BoardReply, DriveBoardScreen, InspectBoardScreen, ListScreens,
    PinScreen, ReorderScreen, ScreenList, UnpinScreen,
};
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, ProtocolRef, Reply, Turn, actor};
use aethereal_data::{Bound, text, to_bytes};
use aethereal_tools::{Called, Done, ForwardedCall, Tool, ToolSheet, Tooling, tools};

/// The most bytes reading a board tool's input may take.
const INPUT_BYTES: usize = 16 * 1024;

/// What the board's tools worker is made from: a handle to its [`Screens`](super::Screens) under [`BoardControl`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.ui.screens_tools_config")]
pub struct ScreensToolsConfig {
    pub board: ProtocolRef<BoardControl>,
}

/// The [`Toolbox`](aethereal_tools::Toolbox) worker for [`Screens`](super::Screens)'s tools: reads each call's input,
/// asks its board via [`BoardControl`], and answers the call once the board replies.
///
/// Listing `ScreensTools` in a `Toolbox` without listing `Screens` earlier fails to compile:
///
/// ```compile_fail,E0277
/// use aethereal_substrate::{Bootstraps, Host};
/// use aethereal_tools::{Toolbox, Tools};
/// use aethereal_ui::ScreensTools;
///
/// fn assert_bootstraps<H: Host, B: Bootstraps<H, I>, I: 'static>() {}
///
/// fn missing_screens<H: Host>() {
///     assert_bootstraps::<H, (Toolbox<(ScreensTools,), Tools>, (Tools, ())), _>();
/// }
/// ```
#[derive(Bound)]
#[kind(name = "aether.ui.screens_tools")]
pub struct ScreensTools {
    board: ProtocolRef<BoardControl>,
}

#[tools(flagged, async)]
#[actor(parent = Anywhere)]
impl ScreensTools {
    fn begin(config: ScreensToolsConfig) -> Result<Self, Fault> {
        Ok(Self { board: config.board })
    }

    /// What the board answered to `pin_screen`, `unpin_screen`, or `reorder_screen`.
    #[answer]
    fn replied(
        &mut self,
        (answered, call): (Answered<BoardReply>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(BoardReply::Done) => Called::output(turn, to_bytes(&Done {})?),
            Answered::Yes(BoardReply::Pinned(screen)) => Called::output(turn, to_bytes(&screen)?),
            Answered::Yes(BoardReply::Refused(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("Screens did not answer: {why:?}")),
        };

        call.answer_called(turn, &called)
    }

    /// What the board answered to `list_screens`.
    #[answer]
    fn listed(
        &mut self,
        (answered, call): (Answered<ScreenList>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(list) => Ok(list),
            Answered::No(why) => Err(text!("Screens did not answer: {why:?}")),
        };

        call.answer(turn, output)
    }

    /// What the board answered to `inspect_screen`.
    #[answer]
    fn inspected(
        &mut self,
        (answered, call): (Answered<BoardInspectReply>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(BoardInspectReply::Inspected(snapshot)) => Ok(snapshot),
            Answered::Yes(BoardInspectReply::Refused(why)) => Err(why),
            Answered::No(why) => Err(text!("Screens did not answer inspect: {why:?}")),
        };

        call.answer(turn, output)
    }

    /// What the board answered to `drive_screen`.
    #[answer]
    fn driven(
        &mut self,
        (answered, call): (Answered<BoardDriveReply>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(BoardDriveReply::Applied(applied)) => Ok(applied),
            Answered::Yes(BoardDriveReply::Refused(why)) => Err(why),
            Answered::No(why) => Err(text!("Screens did not answer drive: {why:?}")),
        };

        call.answer(turn, output)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn pin_screen(&self, pin: PinScreen, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.board, &pin)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn unpin_screen(&self, unpin: UnpinScreen, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.board, &unpin)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn reorder_screen(&self, reorder: ReorderScreen, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.board, &reorder)
    }

    #[tool(spec, json, input_bytes = INPUT_BYTES)]
    fn list_screens(&self, list: ListScreens, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.board, &list)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn inspect_screen(&self, inspect: InspectBoardScreen, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.board, &inspect)
    }

    #[tool(spec, json, input_bytes = INPUT_BYTES)]
    fn drive_screen(&self, drive: DriveBoardScreen, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, self.board, &drive)
    }
}

impl Tool for ScreensTools {
    type Needs = (ProtocolRef<BoardControl>,);

    fn config((board,): Self::Needs) -> ScreensToolsConfig {
        ScreensToolsConfig { board }
    }

    fn sheets() -> Vec<ToolSheet> {
        Self::tool_sheets()
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

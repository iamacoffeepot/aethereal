//! The corkboard's tools (`pin_screen`, `unpin_screen`, `reorder_screen`, `list_screens`, `inspect_screen`,
//! `drive_screen`), served by one worker [`CorkBoardTools`] that [`CorkBoard`](super::CorkBoard) spawns and offers to
//! `Tools` as it begins.

use super::{
    BoardControl, BoardDriveReply, BoardInspectReply, BoardReply, DriveBoardScreen, InspectBoardScreen, ListScreens,
    PinScreen, ReorderScreen, ScreenList, UnpinScreen,
};
use aethereal_actor::{Answered, Anywhere, Fault, ProtocolRef, Reply, Turn, actor};
use aethereal_data::{Bound, text, to_bytes};
use aethereal_tools::{Called, Done, ForwardedCall, tools};

/// The most bytes reading a board tool's input may take.
const INPUT_BYTES: usize = 16 * 1024;

/// What the board's tools worker is made from: a handle to its [`CorkBoard`](super::CorkBoard) under [`BoardControl`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.ui.cork_board_tools_config")]
pub struct CorkBoardToolsConfig {
    pub board: ProtocolRef<BoardControl>,
}

/// The worker for [`CorkBoard`](super::CorkBoard)'s tools: reads each call's input, asks its board via
/// [`BoardControl`], and answers the call once the board replies.
#[derive(Bound)]
#[kind(name = "aether.ui.cork_board_tools")]
pub struct CorkBoardTools {
    board: ProtocolRef<BoardControl>,
}

#[tools(flagged, async)]
#[actor(parent = Anywhere)]
impl CorkBoardTools {
    fn begin(config: CorkBoardToolsConfig) -> Result<Self, Fault> {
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
            Answered::No(why) => Called::Refused(text!("the corkboard did not answer: {why:?}")),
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
            Answered::No(why) => Err(text!("the corkboard did not answer: {why:?}")),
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
            Answered::No(why) => Err(text!("the corkboard did not answer inspect: {why:?}")),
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
            Answered::No(why) => Err(text!("the corkboard did not answer drive: {why:?}")),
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

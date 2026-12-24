//! The corkboard's tools (`pin_screen`, `unpin_screen`, `reorder_screen`, `list_screens`, `inspect_screen`,
//! `drive_screen`), served by one worker [`CorkBoardTools`] that [`CorkBoard`](super::CorkBoard) spawns and offers to
//! `Tools` as it begins.

use super::{
    BoardControl, BoardDriveReply, BoardInspectReply, BoardReply, DriveBoardScreen, InspectBoardScreen, ListScreens,
    PinScreen, ReorderScreen, ScreenList, UnpinScreen,
};
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, ProtocolRef, Reply, Turn, actor};
use aethereal_data::{Bound, Budget, Plain, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Done, ToolSheet, ToolSpec, Tooling};
use std::collections::BTreeMap;

/// The most bytes reading a board tool's input may take.
const INPUT_BYTES: usize = 16 * 1024;

/// What the worker keeps for its ask of [`CorkBoard`](super::CorkBoard): which call it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.board_answering")]
pub struct Answering {
    call: u64,
}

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
    calls: BTreeMap<u64, Held<Called>>,
    next: u64,
}

/// What a call of one of the board's tools comes to once its input is read.
enum Order {
    Pin(PinScreen),
    Unpin(UnpinScreen),
    Reorder(ReorderScreen),
    List(ListScreens),
    Inspect(InspectBoardScreen),
    Drive(DriveBoardScreen),
}

#[actor(parent = Anywhere)]
impl CorkBoardTools {
    fn begin(config: CorkBoardToolsConfig) -> Result<Self, Fault> {
        Ok(Self { board: config.board, calls: BTreeMap::new(), next: 0 })
    }

    /// Reads the tool's input and forwards it to the board, holding the call until the board answers.
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let input = turn.read(&call.input);
        let order = match call.tool.as_str() {
            PinScreen::NAME => read::<PinScreen>(input).map(Order::Pin),
            UnpinScreen::NAME => read::<UnpinScreen>(input).map(Order::Unpin),
            ReorderScreen::NAME => read::<ReorderScreen>(input).map(Order::Reorder),
            ListScreens::NAME => read::<ListScreens>(input).map(Order::List),
            InspectBoardScreen::NAME => read::<InspectBoardScreen>(input).map(Order::Inspect),
            DriveBoardScreen::NAME => read::<DriveBoardScreen>(input).map(Order::Drive),
            other => Err(text!("the corkboard has no tool named `{other}`")),
        };
        let order = match order {
            Ok(order) => order,
            Err(why) => return Ok(Reply::Now(Called::Refused(why))),
        };
        let answering = Answering { call: self.next };
        self.next += 1;
        let (held, later) = turn.hold();
        match order {
            Order::Pin(pin) => {
                turn.to(self.board).ask(&pin, &answering)?;
            }
            Order::Unpin(unpin) => {
                turn.to(self.board).ask(&unpin, &answering)?;
            }
            Order::Reorder(reorder) => {
                turn.to(self.board).ask(&reorder, &answering)?;
            }
            Order::List(list) => {
                turn.to(self.board).ask(&list, &answering)?;
            }
            Order::Inspect(inspect) => {
                turn.to(self.board).ask(&inspect, &answering)?;
            }
            Order::Drive(drive) => {
                turn.to(self.board).ask(&drive, &answering)?;
            }
        }
        self.calls.insert(answering.call, held);

        Ok(Reply::Later(later))
    }

    /// What the board answered to `pin_screen`, `unpin_screen`, or `reorder_screen`.
    #[answer]
    fn replied(
        &mut self,
        (answered, answering): (Answered<BoardReply>, Answering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(BoardReply::Done) => Called::output(turn, to_bytes(&Done {})?),
            Answered::Yes(BoardReply::Pinned(screen)) => Called::output(turn, to_bytes(&screen)?),
            Answered::Yes(BoardReply::Refused(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("the corkboard did not answer: {why:?}")),
        };

        self.answer(answering, &called, turn)
    }

    /// What the board answered to `list_screens`.
    #[answer]
    fn listed(
        &mut self,
        (answered, answering): (Answered<ScreenList>, Answering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(list) => Called::output(turn, to_bytes(&list)?),
            Answered::No(why) => Called::Refused(text!("the corkboard did not answer: {why:?}")),
        };

        self.answer(answering, &called, turn)
    }

    /// What the board answered to `inspect_screen`.
    #[answer]
    fn inspected(
        &mut self,
        (answered, answering): (Answered<BoardInspectReply>, Answering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(BoardInspectReply::Inspected(snapshot)) => Called::output(turn, to_bytes(&snapshot)?),
            Answered::Yes(BoardInspectReply::Refused(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("the corkboard did not answer inspect: {why:?}")),
        };

        self.answer(answering, &called, turn)
    }

    /// What the board answered to `drive_screen`.
    #[answer]
    fn driven(
        &mut self,
        (answered, answering): (Answered<BoardDriveReply>, Answering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let called = match answered {
            Answered::Yes(BoardDriveReply::Applied(applied)) => Called::output(turn, to_bytes(&applied)?),
            Answered::Yes(BoardDriveReply::Refused(why)) => Called::Refused(why),
            Answered::No(why) => Called::Refused(text!("the corkboard did not answer drive: {why:?}")),
        };

        self.answer(answering, &called, turn)
    }
}

impl CorkBoardTools {
    /// The tool sheets [`CorkBoard`](super::CorkBoard) offers to `Tools`.
    #[must_use]
    pub fn sheets() -> Vec<ToolSheet> {
        vec![
            ToolSheet::of_spec::<PinScreen>(),
            ToolSheet::of_spec::<UnpinScreen>(),
            ToolSheet::of_spec::<ReorderScreen>(),
            ToolSheet::json_spec::<ListScreens>(),
            ToolSheet::of_spec::<InspectBoardScreen>(),
            ToolSheet::json_spec::<DriveBoardScreen>(),
        ]
    }

    /// The worker protocol handle offered to `Tools`.
    #[must_use]
    pub fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }

    /// Answers the held call `answering` with `called`, if still held.
    fn answer(
        &mut self,
        Answering { call }: Answering,
        called: &Called,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.calls.remove(&call) else {
            return Ok(());
        };
        turn.answer(held, called)?;

        Ok(())
    }
}

/// Decodes `bytes` as the input of the tool `T`, or returns a refusal naming it.
fn read<T: ToolSpec>(bytes: &[u8]) -> Result<T::Input, Str> {
    from_bytes::<T::Input>(bytes, &mut Budget::new(INPUT_BYTES))
        .map_err(|fault| text!("the input of `{}`: {fault}", T::NAME))
}

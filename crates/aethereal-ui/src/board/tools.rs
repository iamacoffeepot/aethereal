//! The corkboard's tools (`pin_screen`, `unpin_screen`, `reorder_screen`, `list_screens`), served by one worker
//! [`CorkBoardTools`] that [`CorkBoard`](super::CorkBoard) spawns and offers to `Tools` as it begins.

use super::{BoardControl, BoardReply, ListScreens, PinScreen, PinnedScreen, ReorderScreen, ScreenList, UnpinScreen};
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, Held, ProtocolRef, Reply, Turn, actor};
use aethereal_data::{Bound, Budget, Plain, Schema, SchemaNodes, Str, from_bytes, text, to_bytes};
use aethereal_tools::{Call, Called, Done, Output, ToolSheet, Tooling};
use std::collections::BTreeMap;

/// The tool that pins a screen on the board.
const PIN_SCREEN: &str = "pin_screen";
/// The tool that unpins a screen from the board.
const UNPIN_SCREEN: &str = "unpin_screen";
/// The tool that moves a pinned screen in draw order.
const REORDER_SCREEN: &str = "reorder_screen";
/// The tool that lists all pinned screens.
const LIST_SCREENS: &str = "list_screens";

/// The most bytes reading a board tool's input may take.
const INPUT_BYTES: usize = 8 * 1024;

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
            PIN_SCREEN => read(PIN_SCREEN, input).map(Order::Pin),
            UNPIN_SCREEN => read(UNPIN_SCREEN, input).map(Order::Unpin),
            REORDER_SCREEN => read(REORDER_SCREEN, input).map(Order::Reorder),
            LIST_SCREENS => read(LIST_SCREENS, input).map(Order::List),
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
            Answered::Yes(BoardReply::Refused(why)) => Called::Refused(Str::from_owned(why)),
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
}

impl CorkBoardTools {
    /// The tool sheets [`CorkBoard`](super::CorkBoard) offers to `Tools`.
    #[must_use]
    pub fn sheets() -> Vec<ToolSheet> {
        let pin = text!(
            "Pins a screen of `kind` onto the window under `name`, spawning it from the library's current head \
                   for `kind` with `PinConfig` under the `Pinned` protocol (`Resize`, `Unpin`). Each pinned screen \
                   receives the full window viewport and draws in its `layer` (`back`, `board`, or `top`; defaults to \
                   `board`), appended to the top of that layer when `at` is omitted."
        );
        let unpin = text!(
            "Unpins the screen named `name` from the board, sending it `Unpin` and removing it from the draw \
                     list."
        );
        let reorder = text!(
            "Moves the pinned screen named `name` to `index` within its layer (or into `layer` when \
                       specified, clamped to the top of that layer) without respawning it."
        );
        let list = text!(
            "Lists every screen currently pinned on the board, in draw order from bottom (`back`) to top \
                    (`top`), each with its `name`, `kind`, and `layer`."
        );

        vec![
            ToolSheet::of::<PinScreen>(
                Str::from_static(PIN_SCREEN),
                pin,
                Output::Value(SchemaNodes::of(&PinnedScreen::SHAPE)),
            ),
            ToolSheet::of::<UnpinScreen>(
                Str::from_static(UNPIN_SCREEN),
                unpin,
                Output::Value(SchemaNodes::of(&Done::SHAPE)),
            ),
            ToolSheet::of::<ReorderScreen>(
                Str::from_static(REORDER_SCREEN),
                reorder,
                Output::Value(SchemaNodes::of(&Done::SHAPE)),
            ),
            ToolSheet::json::<ListScreens>(
                Str::from_static(LIST_SCREENS),
                list,
                Output::Value(SchemaNodes::of(&ScreenList::SHAPE)),
            ),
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

/// Decodes `bytes` as `K`, or returns a refusal naming `tool`.
fn read<K: Plain>(tool: &str, bytes: &[u8]) -> Result<K, Str> {
    from_bytes::<K>(bytes, &mut Budget::new(INPUT_BYTES)).map_err(|fault| text!("the input of `{tool}`: {fault}"))
}

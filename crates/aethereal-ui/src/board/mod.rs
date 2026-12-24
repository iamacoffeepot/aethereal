//! The corkboard (ADR-0054, ADR-0056, ADR-0059): a root on the program's first window that pins published guest
//! screens in layered draw order, and its tools, `pin_screen`, `unpin_screen`, `reorder_screen`, `list_screens`, `inspect_screen`, and `drive_screen`.
//!
//! What it is asked and answers, and each of its tools' spec, is plain data built with no feature; the board and its
//! tools' worker are the `board` feature's.

#[cfg(feature = "board")]
mod cork_board;
mod kinds;

#[cfg(feature = "board")]
pub use cork_board::{
    Answering, BoardDriving, BoardInspecting, BoardPinFilter, CorkBoard, CorkBoardConfig, CorkBoardTools,
    CorkBoardToolsConfig, DefaultPins, DefaultSpec, Defaulting, Offering, SetActiveBoardPin, SetBoardViewport,
};
pub use kinds::{
    BoardControl, BoardDriveReply, BoardEvent, BoardInspectReply, BoardReply, BoardSubscribe, DriveBoardScreen,
    InspectBoardScreen, ListScreens, PinScreen, PinnedScreen, ReorderScreen, ScreenList, UnpinScreen,
};

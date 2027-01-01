//! `Screens` (ADR-0054, ADR-0056, ADR-0059): a root on the program's first window that pins published guest
//! screens in layered draw order, and its tools, `pin_screen`, `unpin_screen`, `reorder_screen`, `list_screens`,
//! `inspect_screen`, and `drive_screen`.
//!
//! What it is asked and answers, its addressable [`Screens`] marker (`run(with = "board")`), and each of its tools'
//! specs are built without `board`; the live board actor runtime and tools worker are the `board` feature's.

mod kinds;
mod screens;

pub use kinds::{
    BoardControl, BoardDriveReply, BoardEvent, BoardInspectReply, BoardReply, BoardSubscribe, DriveBoardScreen,
    InspectBoardScreen, ListScreens, PinScreen, PinnedScreen, ReorderScreen, ScreenList, UnpinScreen,
};
#[cfg(feature = "board")]
pub use screens::{BoardDriving, BoardInspecting, Defaulting, ScreensConfig, ScreensTools, ScreensToolsConfig};
pub use screens::{BoardPinFilter, DefaultPins, DefaultSpec, Screens, SetActiveBoardPin, SetBoardViewport};

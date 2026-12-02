//! The dev overlay (ADR-0053, ADR-0054): a screen, [`Overlay`], hosted natively through [`OverlayHost`] or bundled as a hot-reloadable WebAssembly guest on `CorkBoard<(Overlay,)>`, that knows nothing of any game. The
//! backtick steps it through three stops, [`Stop`]: hidden; a band across the top of the window; and the band with the
//! console beneath it.
//!
//! It is a screen of the widget library (ADR-0056): its view is markup, laid out and drawn by the library in a draw list
//! of its own in the window's interface pass, which follows every other pass of the window's main frame; the program's
//! root list names it last, so it draws over everything the program drew (ADR-0031, ADR-0055). What no stock widget
//! draws is the overlay's own primitive, laid out by the library and drawing into its box: the frame chart, the GPU's
//! graph, the lines' rows, the memory meters' graphs and bars, text in pieces of their own colours, and the band's
//! panel and lines, which the pointer passes through.
//!
//! The band's left column holds the frame chart: sixty seconds of each cycle's time, newest at the right, each column
//! three opaque bars to the slowest, the median, and the fastest of its cycles, each in its own ink, back to
//! front, on a scale logarithmic in a cycle's time from a quarter of the budget the renderer's frame statistics bring to
//! thirty-two of it, the budget a bright dashed line, with the median, p90, p99, and the longest beneath it, and a
//! tick in the mark's ink at each mark. Beneath it on the same axis, each column under the frame chart's of the same span, the GPU's
//! graph stacks each frame's passes by label, each at its median over the column's frames, its three pass inks
//! in the order they were first heard, with each pass's median and how busy the GPU was beneath it; and three
//! rows of thin dim bars, each column the most of its frames, draw the draws, triangles, and bytes uploaded, each
//! row's label and newest value in a gutter at its right. Beside the frame chart, its gutter counts the warnings and
//! errors logged since the console was last opened. The band's right column meters the engine's memory, one row each
//! for the process, the blobs, the backlog, the guests, and the GPU, with a bar against its limit for the blobs and the
//! backlog, lichen, then the warning's ink from 75% and the error's from 90%. Faint lines part the band's two columns, and the left
//! column's three sections.
//!
//! The console's line is the library's text input, which has the screen's focus while the console is open, so the
//! console takes every key of the window; its panel blocks the pointer, and its scrollback is the library's scroll,
//! which the wheel slides, which keeps to its newest row, and whose bar at its right edge shows where the view stands.
//! Its line calls the engine's tools, held by the tools root every engine lists (ADR-0053: Commands are tools), and
//! prints their answers as they would be typed, with the engine's recent log beneath them as it comes; what it has
//! called and not yet heard from shows at the prompt's right end. The overlay offers tools of its own, `mark`, `memory`,
//! and `set_theme`, which an agent may call too, all served by one worker that mails the overlay what needs its state.
//!
//! In an engine its hub trusts, the console is the chat with Claude's sessions (ADR-0057): [`ChatRelay`], a root a
//! program with a link lists alongside the link, carries the chat between the link and whichever overlay attaches to it; the sessions show as tabs
//! beneath the prompt, the console's own first, and with a session's tab open its transcript shows in place of the
//! scrollback, and a line goes to the session; `!` on an empty line puts the tab
//! in `!` mode, where a line runs here and is sent to the session with what it printed, as the console's own tab is
//! always, and Backspace on an empty line puts it back. Escape on a line typed empties it, on an empty one leaves `!`
//! mode, and in chat mode interrupts the session's turn. The chat's words, `new_session`, `interrupt_session`,
//! `hibernate_session`, `wake_session`, and `archive_session`, are the engine's tools, which the overlay offers with
//! the same worker once the hub shows it the chat; a chat frame the hub declines is printed in the open tab;
//! Control-Tab and Alt with a digit change tabs; and the grip, the seam between the band and the console, sets how
//! tall the console is. An engine the hub shows no chat keeps the console as it was.

mod binned;
mod chart;
mod chat;
mod colour;
mod console;
mod frames;
mod gpu;
mod layout;
mod lines;
mod marks;
mod meters;
mod overlay;
mod relay;
mod stop;
mod tickets;
mod tools;
mod widgets;

pub use overlay::{Overlay, OverlayHost, OverlayHostConfig};
pub use relay::{
    ChatRelay, ChatRelayConfig, ChatSink, Relaying, Relays, SubscribeChat, SubscribeTickets, TicketsRelay,
    TicketsRelayConfig, TicketsRelaying, TicketsRelays, TicketsSink,
};
pub use stop::Stop;
pub use tickets::TicketBar;
pub use tools::{OverlayControl, OverlayTools, OverlayToolsConfig};

#[cfg(aethereal_guest)]
aethereal_actor::guest!(Overlay, OverlayTools, TicketBar);

//! The window capability's tools: `send_input`, which performs input on a window (ADR-0046), and `list_windows`,
//! `resize_window`, `move_window`, and `set_window_mode`, which ask the window root (ADR-0047). What they take and
//! answer is plain data; their workers are the `tools` feature's.

#[cfg(feature = "tools")]
mod input;
mod spec;
#[cfg(feature = "tools")]
mod windows;

#[cfg(feature = "tools")]
pub use input::{InputTool, InputToolConfig};
pub use spec::SendInput;
#[cfg(feature = "tools")]
pub use windows::{WindowTool, WindowToolConfig};

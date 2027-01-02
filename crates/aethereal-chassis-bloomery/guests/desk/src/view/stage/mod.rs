//! Center Stage Well subviews (Runnable App header, File viewer, and Inbox).
//!
//! Full-stage Colony/Agent and History panels live in standalone child UI actor crates (`guests/colony` and
//! `guests/history`) embedded by [`Desk`](crate::Desk) via `child { ... }`.

pub mod app;
pub mod file;
pub mod inbox;

pub use app::{AppStage, AppStageNode};
pub use file::{FileStage, FileStageNode};
pub use inbox::{InboxStage, InboxStageNode};

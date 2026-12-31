//! Center Stage Well subviews (Runnable App header, File viewer, Agent history, Agent timeline, Code inspector, and
//! Inbox).

pub mod agent;
pub mod app;
pub mod code;
pub mod file;
pub mod history;
pub mod inbox;

pub use agent::{AgentStage, AgentStageNode};
pub use app::{AppStage, AppStageNode};
pub use code::{CodeStage, CodeStageNode};
pub use file::{FileStage, FileStageNode};
pub use history::{HistoryStage, HistoryStageNode};
pub use inbox::{InboxStage, InboxStageNode};

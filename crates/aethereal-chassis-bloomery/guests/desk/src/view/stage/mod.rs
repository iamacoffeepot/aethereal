//! Center Stage Well subviews (Runnable App header, File viewer, Agent history, Agent timeline, and Inbox).

pub mod agent;
pub mod app;
pub mod file;
pub mod history;
pub mod inbox;

pub use agent::{AgentStage, AgentStageNode};
pub use app::{AppStage, AppStageNode};
pub use file::{FileStage, FileStageNode};
pub use history::{HistoryStage, HistoryStageNode};
pub use inbox::{InboxStage, InboxStageNode};

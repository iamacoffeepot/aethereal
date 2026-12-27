//! Full-stage overlay subviews (File viewer, Agent history, Agent timeline, and Code Review).

pub mod agent;
pub mod file;
pub mod history;
pub mod review;
pub mod swarm;

pub use agent::{AgentStage, AgentStageNode};
pub use file::{FileStage, FileStageNode};
pub use history::{HistoryStage, HistoryStageNode};
pub use review::{ReviewDomainCardsNode, ReviewPreviewBar, ReviewPreviewBarNode, ReviewStage, ReviewStageNode};
pub use swarm::{SwarmStage, SwarmStageNode};

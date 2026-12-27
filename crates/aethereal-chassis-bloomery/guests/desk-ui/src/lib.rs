//! Pure, actor-free UI widgets, styles, theme palettes, syntax highlighting, diff review parsing, vector marks,
//! and thread/tool-group models shared by Bloomery's `Desk` guest and UI scratchpads.

#![forbid(unsafe_code)]

pub mod canvas;
pub mod code;
pub mod highlight;
pub mod marks;
pub mod review;
pub mod state;
pub mod styles;
pub mod syntax;
pub mod thinking;
pub mod thread;
pub mod tool_group;

pub use canvas::{DockAnchor, ToolMode};
pub use review::{DiffLineKind, classify_diff_line};
pub use state::{Activity, DeskState, Placement, Submission, Visibility};
pub use styles::WorkbenchTheme;
pub use thread::{ChatMessage, ChatRole, Moment, Thread};
pub use tool_group::{ActivityPill, ActivitySummary, PillTone, Reported, ToolGroup, ToolStatus};

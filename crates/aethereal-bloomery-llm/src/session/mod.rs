//! The session loop (ADR-0069, §6): [`SessionView`], every session's state folded from its typed events, and
//! [`SessionReactor`], which asks providers for turns and runs the tools they call, both pure and `no_std`, so they run
//! as guests as any view and reactor does.
//!
//! A session's [`SessionState`] is one fold the view keeps and the reactor replays: the view folds each event as it is
//! committed, and the reactor applies each event it emits to the state the view answered it, so what it decides next
//! is what the view will hold.

mod early;
mod reactor;
mod state;
mod view;

pub use early::EarlyCancels;
pub use reactor::SessionReactor;
pub use state::{
    CallState, SessionMetrics, SessionState, SessionStatus, Terminal, ToolOutcome, ToolRound, ToolUse, WaveCall,
};
pub use view::{InFlight, InFlightRole, SessionAnswer, SessionQuery, SessionView};

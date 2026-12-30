//! Studio v5 layout styles, theme palettes, and Markdown prose tokens for Bloomery's Desk.

mod agent;
mod bloom;
mod chat;
mod chrome;
mod composer;
mod drawer;
mod git;
mod review;
mod sabi;
mod settings;
mod stage;
mod swarm;
mod theme;

pub use agent::*;
pub use bloom::*;
pub use chat::*;
pub use chrome::*;
pub use composer::*;
pub use drawer::*;
pub use git::*;
pub use review::*;
pub use sabi::*;
pub use settings::*;
pub use stage::*;
pub use swarm::*;
pub use theme::{
    CHEVRON_SIDE, ChromePalette, EDGE_HANDLE_HEIGHT_PIXELS, EDGE_HANDLE_WIDTH_PIXELS, EXPANDED_DOCK_WIDTH_PIXELS,
    HANKO_VERMILION, HERO_STAMP, MINI_STAMP, PREFS_POPOVER_WIDTH_PIXELS, PROJECTS_SIDEBAR_MAX_WIDTH_PIXELS,
    PROJECTS_SIDEBAR_MIN_WIDTH_PIXELS, PROJECTS_SIDEBAR_WIDTH_PIXELS, QUEUE_PANE_EXPANDED_WIDTH_PIXELS,
    QUEUE_PANE_WIDTH_PIXELS, SAKURA_ROSE, SIDEBAR_WIDTH_PIXELS, STAGE_LENS_STRIP_HEIGHT_PIXELS, STAGE_WELL_PADDING,
    STAMP_PLUM, THINKING_BUBBLE, THINKING_DOT, THINKING_STAMP, TITLEBAR_HEIGHT_PIXELS, VOID_CARD_WIDTH_PIXELS,
    VOID_HERO_STAMP, WINDOW_RESIZE_CORNER_PIXELS, WINDOW_RESIZE_EDGE_PIXELS, WorkbenchTheme, bloom_prose, chrome,
    desk_modal_surface, desk_popover_surface, rgb,
};

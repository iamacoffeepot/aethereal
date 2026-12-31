//! Center Stage Well subviews (Empty Workspace card, Runnable App header, File viewer, Agent history, Agent timeline,
//! and Code Review).

pub mod agent;
pub mod app;
pub mod code;
pub mod file;
pub mod history;
pub mod inbox;
pub mod review;

pub use agent::{AgentStage, AgentStageNode};
pub use app::{AppStage, AppStageNode};
pub use code::{CodeStage, CodeStageNode};
pub use file::{FileStage, FileStageNode};
pub use history::{HistoryStage, HistoryStageNode};
pub use inbox::{InboxStage, InboxStageNode};
pub use review::{ReviewDomainCardsNode, ReviewPreviewBar, ReviewPreviewBarNode, ReviewStage, ReviewStageNode};

use crate::Desk;
use crate::styles::{WorkbenchTheme, chrome, outline_action_btn, outline_action_btn_text, wrap_row};
use aethereal_render::text::Font;
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Calm centered Empty Workspace card rendered when a user project has 0 open center tabs (Bloomery ADR-0007).
    empty_workspace_card(theme: WorkbenchTheme) {
        width: Length::Pixels(440.0),
        max_width: Length::Share(0.88),
        padding: Edges {
            left: Space::Pixels(24.0),
            right: Space::Pixels(24.0),
            top: Space::Pixels(22.0),
            bottom: Space::Pixels(22.0),
        },
        gap: Gap { columns: Space::Pixels(0.0), rows: Space::Pixels(12.0) },
        radius: 12.0,
        background: chrome(theme).drawer_card_bg,
        border: Border { width: 1.0, colour: chrome(theme).card_border },
        align_items: Alignment::Start,
        shrink: 0.0,
    }

    /// Primary heading inside [`empty_workspace_card`].
    empty_workspace_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 16.0,
        colour: chrome(theme).ink_primary,
    }

    /// Secondary guidance copy inside [`empty_workspace_card`].
    empty_workspace_subtitle(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 13.0,
        colour: chrome(theme).ink_secondary,
    }
}

aethereal_ui::subview! { EmptyWorkspaceCard for Desk, ui,
    Column {
        name: empty_workspace_card,
        style: empty_workspace_card(self.theme),
        Text { style: empty_workspace_title(self.theme), "{self.empty_workspace_title()}" }
        Text { style: empty_workspace_subtitle(self.theme), "{self.empty_workspace_subtitle()}" }
        Row { style: wrap_row,
            Button {
                name: empty_workspace_open_files_btn,
                style: outline_action_btn(self.theme, true) {
                    hover_background: self.sidebar_hover_bg(),
                    press_background: self.sidebar_press_bg(),
                },
                click => self.open_files_from_empty_workspace(),
                Text { style: outline_action_btn_text(self.theme, true), "Open Files" }
            }
            Button {
                name: empty_workspace_open_app_btn,
                show: self.show_empty_workspace_run_btn(),
                style: outline_action_btn(self.theme, true) {
                    hover_background: self.sidebar_hover_bg(),
                    press_background: self.sidebar_press_bg(),
                },
                click => self.select_app_lens(),
                Text { style: outline_action_btn_text(self.theme, true), "{self.empty_workspace_run_label()}" }
            }
        }
    }
}

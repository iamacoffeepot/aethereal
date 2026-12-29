//! Full-stage overlay subviews (Blank stage onboarding card, File viewer, Agent history, Agent timeline, Swarm, and Code Review).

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

use crate::Desk;
use crate::styles::{
    WorkbenchTheme, chrome, dropdown_caption, swarm_action_btn, swarm_action_btn_text, swarm_wrap_row,
};
use aethereal_render::text::Font;
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Calm centered empty-stage card differentiating blank user projects from Void's ASCII ocean.
    blank_stage_card(theme: WorkbenchTheme) {
        width: Length::Pixels(460.0),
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

    /// Primary heading inside [`blank_stage_card`].
    blank_stage_card_title(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 16.0,
        colour: chrome(theme).ink_primary,
    }

    /// Secondary guidance copy inside [`blank_stage_card`].
    blank_stage_card_subtitle(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 13.0,
        colour: chrome(theme).ink_secondary,
    }

    /// Starter idea section container inside [`blank_stage_card`].
    blank_stage_starters_col {
        width: Length::Share(1.0),
        gap: Gap { columns: Space::Pixels(0.0), rows: Space::Pixels(8.0) },
        align_items: Alignment::Start,
    }
}

aethereal_ui::subview! { BlankStageCard for Desk, ui,
    Column {
        name: blank_stage_card,
        style: blank_stage_card(self.theme),
        Text { style: blank_stage_card_title(self.theme), "{self.blank_stage_card_title()}" }
        Text { style: blank_stage_card_subtitle(self.theme), "{self.blank_stage_card_subtitle()}" }
        Column {
            show: self.show_blank_stage_starter_ideas(),
            style: blank_stage_starters_col,
            Text { style: dropdown_caption(self.theme), "STARTER IDEAS" }
            Row { style: swarm_wrap_row,
                Button {
                    name: starter_idea_color_pad_btn,
                    style: swarm_action_btn(self.theme, true) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.pick_blank_stage_starter(0),
                    Text { style: swarm_action_btn_text(self.theme, true), "Color Pad mini-game" }
                }
                Button {
                    name: starter_idea_particles_btn,
                    style: swarm_action_btn(self.theme, true) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.pick_blank_stage_starter(1),
                    Text { style: swarm_action_btn_text(self.theme, true), "Particle toy" }
                }
                Button {
                    name: starter_idea_dashboard_btn,
                    style: swarm_action_btn(self.theme, true) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.pick_blank_stage_starter(2),
                    Text { style: swarm_action_btn_text(self.theme, true), "Status dashboard" }
                }
            }
        }
    }
}

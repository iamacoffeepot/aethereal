//! Full-stage agent timeline subview.

use crate::Desk;
use crate::styles::{
    agent_action_btn_text, agent_dropdown_meta, agent_notice_action_btn, agent_stage_header, agent_stage_scroll,
    agent_stage_shell, agent_timeline_body, agent_timeline_card, agent_timeline_kind, dropdown_list, horizontal_rim,
    queue_row_stack, review_title, spacer,
};
use aethereal_ui::prelude::*;

aethereal_ui::subview! { AgentStage for Desk, ui,
    Column {
        name: agent_stage_surface,
        style: agent_stage_shell(
            self.theme,
            self.stage_well_left_pixels(),
            self.stage_well_width_pixels(),
            self.stage_well_overlay_height_pixels(),
        ),
        Row { style: agent_stage_header(self.theme),
            Column { style: queue_row_stack,
                Text { style: review_title(self.theme), "{self.stage_agent_title()}" }
                Text { style: agent_dropdown_meta(self.theme), "{self.stage_agent_meta()}" }
            }
            Column { style: spacer }
            Button {
                name: agent_stage_dock_btn,
                style: agent_notice_action_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                click => self.open_stage_agent_in_dock(),
                Text { style: agent_action_btn_text(self.theme), "Open in Dock" }
            }
        }
        Column { style: horizontal_rim(self.header_rim()) }
        Scroll { ..,
            name: agent_stage_scroll,
            style: agent_stage_scroll(),
            Text {
                show: self.show_stage_agent_empty(),
                style: agent_dropdown_meta(self.theme),
                "No messages in this agent yet — click Open in Dock to start chatting."
            }
            Column {
                style: dropdown_list,
                items: self.stage_agent_timeline_items() as item key item.id,
                Column { style: agent_timeline_card(self.theme, item.is_divider),
                    Text { style: agent_timeline_kind(self.theme, item.is_error), text: item.kind_label }
                    Text { style: agent_timeline_body(self.theme), text: item.body }
                }
            }
        }
    }
}

//! Center `Code` Stage subview: pure read-only Rust source inspector for an agent's `#[agent]` implementation and
//! `codeBranch` inheritance (Bloomery ADR-0007 §2.4).

use crate::Desk;
use crate::styles::{
    agent_dropdown_meta, agent_stage_header, agent_stage_scroll, agent_stage_shell, code_card_line, code_stage_card,
    code_stage_guidance_bar, code_stage_guidance_text, code_stage_header_actions, code_stage_header_info,
    horizontal_rim, review_title, tone_pill, tone_pill_text,
};
use aethereal_bloomery_desk_ui::styles::SabiTone;
use aethereal_ui::prelude::*;

aethereal_ui::subview! { CodeStage for Desk, ui,
    Column {
        name: code_stage_surface,
        style: agent_stage_shell(
            self.theme,
            self.stage_well_left_pixels(),
            self.stage_well_width_pixels(),
            self.stage_well_overlay_height_pixels(),
        ),
        Row { style: agent_stage_header(self.theme),
            Column { style: code_stage_header_info,
                Text { name: code_stage_title, style: review_title(self.theme), "{self.code_stage_header_title()}" }
                Text { name: code_stage_meta, style: agent_dropdown_meta(self.theme), "{self.code_stage_inheritance_label()}" }
            }
            Row { style: code_stage_header_actions,
                Column {
                    name: code_stage_readonly_badge,
                    style: tone_pill(self.theme, SabiTone::Muted),
                    Text { style: tone_pill_text(self.theme, SabiTone::Muted), "Read-only" }
                }
            }
        }
        Column { style: horizontal_rim(self.header_rim()) }
        Scroll { ..,
            name: code_stage_scroll,
            style: agent_stage_scroll(),
            Row { style: code_stage_guidance_bar(self.theme),
                Text { style: code_stage_guidance_text(self.theme), "{self.code_stage_guidance_label()}" }
            }
            Column { style: code_stage_card(self.theme),
                Text { style: code_card_line(self.theme), "{self.code_stage_body_text()}" }
            }
        }
    }
}

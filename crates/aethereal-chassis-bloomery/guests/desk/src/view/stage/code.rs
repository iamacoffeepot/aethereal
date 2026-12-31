//! Center `Code` Stage subview for inspecting and customizing an agent's Rust `#[agent]` source and local
//! override inheritance (Bloomery ADR-0007 §2.4).

use crate::Desk;
use crate::styles::{
    agent_dropdown_meta, agent_stage_header, agent_stage_scroll, agent_stage_shell, code_card_line, code_stage_card,
    code_stage_guidance_bar, code_stage_guidance_text, code_stage_header_actions, code_stage_header_info,
    hairline_text_btn, hairline_text_btn_label, horizontal_rim, review_title, tone_pill, tone_pill_text,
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
                    show: !self.code_stage_is_override(),
                    style: tone_pill(self.theme, SabiTone::Muted),
                    Text { style: tone_pill_text(self.theme, SabiTone::Muted), "Read-only" }
                }
                Button {
                    name: code_stage_customize_btn,
                    show: !self.code_stage_is_override(),
                    style: hairline_text_btn(self.theme, false) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.customize_code_stage_agent(),
                    Text { style: hairline_text_btn_label(self.theme, false), "Customize #[agent]" }
                }
                Button {
                    name: code_stage_promote_btn,
                    show: self.code_stage_is_override(),
                    disabled: !self.can_promote_code_stage(),
                    style: hairline_text_btn(self.theme, self.can_promote_code_stage()) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.promote_active_code_override(),
                    Text { style: hairline_text_btn_label(self.theme, self.can_promote_code_stage()), "{self.code_stage_promote_label()}" }
                }
                Button {
                    name: code_stage_reset_btn,
                    show: self.code_stage_is_override(),
                    style: hairline_text_btn(self.theme, false) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.reset_code_stage_override(),
                    Text { style: hairline_text_btn_label(self.theme, false), "Reset" }
                }
                Button {
                    name: code_stage_hotswap_btn,
                    style: hairline_text_btn(self.theme, false) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.hot_swap_code_stage(),
                    Text { style: hairline_text_btn_label(self.theme, false), "Hot-Swap" }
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

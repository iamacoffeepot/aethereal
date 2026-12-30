//! Full-stage file viewer subview (read-only code lines with `+` line-to-chat pinning and Rendered | Plain Markdown toggle).

use crate::Desk;
use crate::styles::{
    agent_dropdown_meta, agent_stage_shell, compact_glyph_slot, file_code_gutter, file_code_line, file_code_text,
    file_markdown_card, file_stage_header, file_stage_lines_scroll, file_stage_scroll, file_stage_title,
    horizontal_rim, md_bubble_body, review_diff_pin_btn, review_diff_pin_text, swarm_pill, swarm_pill_text,
    swarm_segment_bar, swarm_segment_btn, swarm_segment_btn_text,
};
use aethereal_bloomery_desk_ui::styles::SabiTone;
use aethereal_ui::markdown::Markdown;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::{Flow as RichFlow, Rich};

aethereal_ui::subview! { FileStage for Desk, ui,
    Column {
        name: file_stage_surface,
        style: agent_stage_shell(
            self.theme,
            self.stage_well_left_pixels(),
            self.stage_well_width_pixels(),
            self.stage_well_overlay_height_pixels(),
        ),
        Row { style: file_stage_header(self.theme),
            Svg { ..,
                style: compact_glyph_slot(self.open_file_icon_colour()),
                source: self.open_file_icon(),
                fit: PictureFit::Contain,
            }
            Text { style: file_stage_title(self.theme), "{self.file_stage_path_label()}" }
            Column {
                name: file_stage_readonly_badge,
                style: swarm_pill(self.theme, SabiTone::Muted),
                Text { style: swarm_pill_text(self.theme, SabiTone::Muted), "Read-only" }
            }
            Text { style: agent_dropdown_meta(self.theme), "{self.file_stage_meta_label()}" }
            Row {
                name: file_stage_md_toggle_bar,
                show: self.show_file_markdown_toggle(),
                style: swarm_segment_bar(self.theme),
                Button {
                    name: file_stage_md_rendered_btn,
                    style: swarm_segment_btn(self.theme, self.file_markdown_rendered) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.set_file_markdown_rendered(),
                    Text { style: swarm_segment_btn_text(self.theme, self.file_markdown_rendered), "Rendered" }
                }
                Button {
                    name: file_stage_md_plain_btn,
                    style: swarm_segment_btn(self.theme, !self.file_markdown_rendered) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.set_file_markdown_plain(),
                    Text { style: swarm_segment_btn_text(self.theme, !self.file_markdown_rendered), "Plain" }
                }
            }
        }
        Column { style: horizontal_rim(self.header_rim()) }
        Scroll { ..,
            name: file_stage_markdown_scroll,
            show: self.show_file_markdown_rendered(),
            style: file_stage_scroll(self.theme),
            selects: Selects::Texts,
            Column {
                style: file_markdown_card(self.theme),
                Column { style: md_bubble_body,
                    Markdown {
                        blocks: self.file_markdown_blocks(),
                        prose: self.prose_style(),
                        images: self.empty_images(),
                        link => self.link_clicked(),
                    }
                }
            }
        }
        Scroll { ..,
            name: file_stage_scroll,
            show: self.show_file_plain_lines(),
            style: file_stage_lines_scroll(self.theme),
            selects: Selects::Texts,
            items: self.file_line_items() as fline key fline.number,
            Row { style: file_code_line(self.theme, fline.matched, fline.active_match),
                Button {
                    style: review_diff_pin_btn {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.pin_file_line(fline.number),
                    Text { style: review_diff_pin_text(self.theme), "+" }
                }
                Text { style: file_code_gutter(self.theme, fline.matched, fline.active_match), text: fline.gutter }
                Rich { .., style: file_code_text(self.theme), runs: fline.runs, flow: RichFlow::Wraps }
            }
        }
    }
}

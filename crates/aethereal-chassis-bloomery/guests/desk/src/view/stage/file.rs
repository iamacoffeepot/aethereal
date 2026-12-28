//! Full-stage file viewer subview (code lines and Markdown preview).

use crate::Desk;
use crate::styles::{
    agent_dropdown_meta, agent_stage_shell, compact_glyph_slot, file_code_gutter, file_code_line, file_code_text,
    file_markdown_card, file_stage_header, file_stage_lines_scroll, file_stage_scroll, file_stage_title,
    horizontal_rim, md_bubble_body, queue_action_btn, queue_action_text, queue_inline_x_btn, remove_x_text, tip_box,
    tip_text,
};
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
            Text { style: agent_dropdown_meta(self.theme), "{self.file_stage_meta_label()}" }
            Button {
                name: file_stage_md_toggle_btn,
                show: self.show_file_markdown_toggle(),
                style: queue_action_btn(self.theme, self.file_markdown_rendered),
                click => self.toggle_file_markdown_mode(),
                Text { style: queue_action_text(self.theme, self.file_markdown_rendered), "{self.file_markdown_toggle_label()}" }
            }
            Tooltip { side: Side::Below, delay: self.tip_delay(),
                Button {
                    name: file_stage_close_btn,
                    style: queue_inline_x_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                    click => self.close_file_lens(),
                    Text { style: remove_x_text(self.theme), "×" }
                }
                Column { style: tip_box(self.theme),
                    Text { style: tip_text(self.theme), "Close file viewer" }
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
                Text { style: file_code_gutter(self.theme, fline.matched, fline.active_match), text: fline.gutter }
                Rich { .., style: file_code_text(self.theme), runs: fline.runs, flow: RichFlow::Wraps }
            }
        }
    }
}

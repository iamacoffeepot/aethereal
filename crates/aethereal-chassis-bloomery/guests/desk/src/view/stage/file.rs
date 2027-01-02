//! Full-stage file viewer subview: viewer picker hairline dropdown, transparent cutout over live `Screens`
//! `Board`-layer viewer actors, instant built-in `Hex`, and `Rendered | Plain` Markdown / code lines with `+`
//! line-to-chat pinning (Bloomery ADR-0004).

use crate::Desk;
use crate::styles::{
    agent_dropdown_label, agent_dropdown_panel, agent_dropdown_row, compact_glyph_slot, file_code_gutter,
    file_code_line, file_code_text, file_hex_ascii, file_hex_bytes, file_hex_offset, file_kind_badge_pill,
    file_kind_badge_text, file_markdown_card, file_stage_fault_wrap, file_stage_header, file_stage_lines_scroll,
    file_stage_meta, file_stage_scroll, file_stage_segment_bar, file_stage_shell, file_stage_title,
    file_stage_view_as_btn, file_stage_view_as_row, file_stage_view_as_text, file_viewer_candidate_row,
    file_viewer_check_slot, hairline_text_btn, hairline_text_btn_label, horizontal_rim, md_bubble_body,
    review_diff_pin_btn, review_diff_pin_text, segment_btn, segment_btn_text, tone_pill, tone_pill_text, tool_chevron,
};
use aethereal_bloomery_desk_ui::DiffLineKind;
use aethereal_bloomery_desk_ui::styles::SabiTone;
use aethereal_data::Str;
use aethereal_lattice::controls::{AlertTone, InlineAlert};
use aethereal_lattice::icons::Icon;
use aethereal_ui::markdown::Markdown;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::{Flow as RichFlow, Rich};

aethereal_ui::subview! { FileStage for Desk, ui,
    Column {
        name: file_stage_surface,
        style: file_stage_shell(
            self.theme,
            self.stage_well_left_pixels(),
            self.stage_well_width_pixels(),
            self.stage_well_overlay_height_pixels(),
            self.is_actor_file_viewer_active(),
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
                style: tone_pill(self.theme, SabiTone::Muted),
                Text { style: tone_pill_text(self.theme, SabiTone::Muted), "Read-only" }
            }
            Column {
                name: file_stage_kind_badge,
                show: self.show_active_file_binary_kind(),
                style: file_kind_badge_pill(self.theme) {
                    max_width: Length::Pixels(280.0),
                    shrink: 0.0,
                },
                Text { style: file_kind_badge_text(self.theme), "{self.active_file_binary_kind_label()}" }
            }
            Text { show: self.show_file_stage_meta(), style: file_stage_meta(self.theme), "{self.file_stage_meta_label()}" }
            Popup { ..,
                name: file_stage_view_as_btn,
                side: Side::Below,
                inside: Inside::Closes,
                style: file_stage_view_as_btn(self.theme),
                Row { style: file_stage_view_as_row,
                    Text {
                        name: file_stage_view_as_label,
                        style: file_stage_view_as_text(self.theme),
                        "{self.file_viewer_button_label()}"
                    }
                    Svg { ..,
                        style: tool_chevron(self.chevron_colour()),
                        source: self.icon(Icon::ChevronDown),
                        fit: PictureFit::Contain,
                    }
                }
                Column {
                    name: file_stage_view_as_menu,
                    style: agent_dropdown_panel(self.theme),
                    Column {
                        name: file_stage_view_as_candidates,
                        items: self.file_view_as_candidates() as cand key cand.id,
                        Button {
                            style: agent_dropdown_row(self.theme, cand.active),
                            click => self.select_file_viewer_candidate(cand.id),
                            Row { style: file_viewer_candidate_row,
                                Column { style: file_viewer_check_slot,
                                    Svg { ..,
                                        show: cand.active,
                                        style: compact_glyph_slot(self.chevron_colour()),
                                        source: self.icon(Icon::Check),
                                        fit: PictureFit::Contain,
                                    }
                                }
                                Text { style: agent_dropdown_label(self.theme, cand.active), text: cand.label }
                            }
                        }
                    }
                    Column {
                        show: self.can_set_studio_viewer_default(),
                        style: horizontal_rim(self.header_rim()),
                    }
                    Button {
                        name: file_stage_set_project_default_btn,
                        show: self.can_set_project_viewer_default(),
                        style: agent_dropdown_row(self.theme, false),
                        click => self.set_active_viewer_project_default(),
                        Text { style: agent_dropdown_label(self.theme, false), "Default for project" }
                    }
                    Button {
                        name: file_stage_set_studio_default_btn,
                        show: self.can_set_studio_viewer_default(),
                        style: agent_dropdown_row(self.theme, false),
                        click => self.set_active_viewer_studio_default(),
                        Text { style: agent_dropdown_label(self.theme, false), "Default for Studio" }
                    }
                }
            }
            Row {
                name: file_stage_md_toggle_bar,
                show: self.show_file_markdown_toggle(),
                style: file_stage_segment_bar(self.theme),
                Button {
                    name: file_stage_md_rendered_btn,
                    style: segment_btn(self.theme, self.file_markdown_rendered) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.set_file_markdown_rendered(),
                    Text { style: segment_btn_text(self.theme, self.file_markdown_rendered), "Rendered" }
                }
                Button {
                    name: file_stage_md_plain_btn,
                    style: segment_btn(self.theme, !self.file_markdown_rendered) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.set_file_markdown_plain(),
                    Text { style: segment_btn_text(self.theme, !self.file_markdown_rendered), "Plain" }
                }
            }
        }
        Column { style: horizontal_rim(self.header_rim()) }
        Column {
            name: file_stage_fault_notice,
            show: self.has_file_viewer_fault_notice(),
            style: file_stage_fault_wrap,
            InlineAlert {
                name: file_stage_fault_alert,
                palette: self.lattice_palette(),
                tone: AlertTone::Warn,
                title: Str::from_static("Viewer unavailable"),
                detail: self.file_viewer_fault_notice(),
                dismissible: true,
                dismiss => self.dismiss_file_viewer_fault_notice(),
            }
        }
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
            name: file_stage_hex_scroll,
            show: self.show_file_hex_view(),
            style: file_stage_lines_scroll(self.theme),
            selects: Selects::Texts,
            items: self.file_hex_line_items() as hline key hline.number,
            Row { style: file_code_line(self.theme, DiffLineKind::Context, false, false),
                Text { style: file_hex_offset(self.theme), text: hline.offset }
                Text { style: file_hex_bytes(self.theme), text: hline.hex }
                Text { style: file_hex_ascii(self.theme), text: hline.ascii }
            }
        }
        Scroll { ..,
            name: file_stage_scroll,
            show: self.show_file_plain_lines(),
            style: file_stage_lines_scroll(self.theme),
            selects: Selects::Texts,
            items: self.file_line_items() as fline key fline.number,
            Row { style: file_code_line(self.theme, fline.diff, fline.matched, fline.active_match),
                Button {
                    show: fline.source_line.is_some(),
                    style: review_diff_pin_btn {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.pin_file_line(fline.number),
                    Text { style: review_diff_pin_text(self.theme), "+" }
                }
                Column { show: fline.source_line.is_none(), style: review_diff_pin_btn }
                Text { style: file_code_gutter(self.theme, fline.matched, fline.active_match), text: fline.gutter }
                Rich { .., style: file_code_text(self.theme), runs: fline.runs, flow: RichFlow::Wraps }
            }
        }
        Row {
            name: file_stage_load_more_bar,
            show: self.file_has_more_lines(),
            style: file_stage_header(self.theme) {
                height: Length::Pixels(34.0),
                justify_content: Distribute::Center,
            },
            Button {
                name: file_stage_load_more_btn,
                style: hairline_text_btn(self.theme, false) {
                    hover_background: self.sidebar_hover_bg(),
                    press_background: self.sidebar_press_bg(),
                },
                click => self.load_more_file_lines(),
                Text { style: hairline_text_btn_label(self.theme, false), "{self.file_load_more_label()}" }
            }
        }
    }
}

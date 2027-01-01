//! Right panel Chat tab subview: agent bar, notices, virtualized chat stream, queued messages, and composer mount.

use super::composer;
use crate::Desk;
use crate::styles::{
    HERO_STAMP, MINI_STAMP, THINKING_STAMP, VOID_HERO_STAMP, active_agent_card, active_agent_card_meta,
    active_agent_card_title, active_agents_strip, agent_bar, agent_bar_icon_btn, agent_bar_icon_text,
    agent_dropdown_label, agent_dropdown_meta, agent_dropdown_panel, agent_dropdown_row, agent_history_popover_panel,
    agent_history_popover_scroll, agent_notice_action_btn, agent_notice_action_text, agent_notice_banner,
    agent_notice_banner_btn, agent_notice_banner_wrap, agent_notice_text, agent_readonly_footer, agent_rename_bar,
    agent_rename_input, agent_switcher_panel, agent_switcher_scroll, agent_switcher_trigger, archive_search_input,
    aside_slot, attach_badge, attach_text, back_to_inbox_bar, back_to_inbox_btn, back_to_inbox_text, bubble_meta,
    chat_patch_chip_btn, chat_patch_chip_text, chat_patch_chips_row, chat_row, chat_scroll, chat_zone, code_action_btn,
    code_action_text, code_card, code_card_divider, code_card_header, code_card_line, code_card_scroll,
    code_card_toggle, code_card_toggle_row, code_lang_pill, code_lang_text, code_source_file_btn,
    code_source_file_text, code_source_state_text, code_source_strip, code_stats_text, colony_icon_slot,
    compact_glyph_slot, dropdown_caption, dropdown_list, empty_state_wrap, file_search_box, file_search_field_wrap,
    file_search_input, file_search_placeholder, hairline_text_btn, hairline_text_btn_label, hero_blossom,
    hierarchy_crumb_btn, hierarchy_crumb_text, hierarchy_sep_btn, hierarchy_sep_text, hierarchy_trail_bar,
    horizontal_rim, md_bubble_body, md_bubble_segments, mini_blossom, msg_bubble, msg_source_pill,
    msg_source_pill_text, msg_source_row, new_agent_archetype_desc, new_agent_archetype_name, new_agent_archetype_row,
    new_agent_continue_row, new_agent_continue_status, new_agent_continue_title, new_agent_header_col,
    new_agent_header_row, new_agent_section, new_agent_section_caption, new_agent_subtitle, new_agent_title, note_text,
    project_row_inner, queue_card_top_row, queue_empty_text, queue_inline_x_btn, queue_row_stack, queue_row_trigger,
    queued_message_body, queued_message_index, queued_message_remove_btn, queued_message_row, queued_messages_caption,
    queued_messages_thread, queued_send_btn, remove_x_text, right_panel_tab_body, spacer, stage_upgrade_action_btn,
    stage_upgrade_action_row, stage_upgrade_action_text, stage_upgrade_card, stage_upgrade_card_body,
    stage_upgrade_card_header, stage_upgrade_card_meta, stage_upgrade_card_title, stage_upgrade_card_wrap,
    stage_upgrade_diag_line, stage_upgrade_diag_scroll, stage_upgrade_diag_toggle, stage_upgrade_diag_toggle_text,
    stamp_layer, stamp_slot, status_dot, status_mark_tip, thinking_blossom, thinking_bubble, thinking_dot,
    thinking_dots, thinking_row, thinking_text, time_label, time_label_hit, tiny_glyph_slot, tip_box, tip_detail,
    tip_text, tool_chevron, tool_dot, tool_group, tool_header, tool_header_row, tool_header_stack, tool_header_text,
    tool_list, tool_name, tool_outcome_pill, tool_outcome_text, tool_pill, tool_pill_arrow, tool_pill_item,
    tool_pill_text, tool_pill_trail, tool_row, tool_row_slot, tool_status_dot, tool_tip, tool_word, void_hero_blossom,
};
use aethereal_bloomery_desk_ui::marks::AgentStatusMark;
use aethereal_lattice::icons::Icon;
use aethereal_lattice::styles::gap;
use aethereal_ui::markdown::{Markdown, MarkdownBlock};
use aethereal_ui::prelude::*;

aethereal_ui::subview! { ChatThread for Desk, ui,
    Scroll { ..,
        name: chat_col,
        style: chat_scroll(self.theme, false, self.sidebar_width_pixels(), self.void_chat_max_height()),
        keeps: Keeps::End,
        selects: Selects::Texts,
        items: self.chat_items() as msg key msg.id,
        Row { style: chat_row(msg.is_user),
            Column { show: msg.is_partner, style: stamp_slot,
                Stack { style: mini_blossom,
                    Svg { .., style: stamp_layer(MINI_STAMP, self.stamp_frame_colour()), source: self.mini_seal(), fit: PictureFit::Contain }
                    Svg { style: stamp_layer(MINI_STAMP, self.stamp_blossom_colour()), source: self.blossom(), fit: PictureFit::Contain, angle: self.msg_bloom_angle(msg.swirling) }
                    Svg { style: stamp_layer(MINI_STAMP, self.stamp_heart_colour()), source: self.stamens(), fit: PictureFit::Contain, angle: self.msg_heart_angle(msg.swirling) }
                }
            }
            Column { show: msg.is_prose, style: msg_bubble(self.theme, msg.is_user, self.card_width()),
                Row { show: msg.has_source_header, style: msg_source_row,
                    Row { style: msg_source_pill(self.theme, msg.source_is_trigger),
                        Text { style: msg_source_pill_text(self.theme, msg.source_is_trigger), text: msg.source_label }
                    }
                }
                Column { show: !msg.has_oversized_code, style: md_bubble_body,
                    Markdown {
                        blocks: msg.blocks,
                        prose: self.prose_style(),
                        images: self.empty_images(),
                        link => self.link_clicked(),
                    }
                }
                Column { show: msg.has_oversized_code, style: md_bubble_segments, items: msg.segments.clone() as seg key seg.key,
                    Column { style: md_bubble_body,
                        Column { show: seg.prose_block.clone() as block, style: md_bubble_body,
                            MarkdownBlock {
                                memo,
                                block: block,
                                prose: self.prose_style(),
                                images: self.empty_images(),
                                link => self.link_clicked(),
                            }
                        }
                        Column { show: seg.is_code, style: code_card(self.theme),
                            Row { style: code_card_header,
                                Button {
                                    style: code_card_toggle {
                                        hover_background: self.sidebar_hover_bg(),
                                        press_background: self.sidebar_press_bg(),
                                    },
                                    click => self.toggle_code_block(seg.code_key),
                                    Row { style: code_card_toggle_row,
                                        Svg { .., style: tool_chevron(self.chevron_colour()), source: self.fold_chevron(seg.expanded), fit: PictureFit::Contain }
                                        Row { style: code_lang_pill(self.theme),
                                            Text { style: code_lang_text(self.theme), text: seg.language_label }
                                        }
                                        Text { style: code_stats_text(self.theme), text: seg.stats_label }
                                    }
                                }
                                Button {
                                    style: code_action_btn(self.theme),
                                    click => self.toggle_code_block(seg.code_key),
                                    Text { style: code_action_text(self.theme), text: seg.toggle_label }
                                }
                                Button {
                                    style: code_action_btn(self.theme),
                                    click => self.copy_code_block(seg.code_key),
                                    Text { style: code_action_text(self.theme), text: seg.copy_label }
                                }
                            }
                            Column { show: seg.expanded, style: code_card_divider(self.theme) }
                            Scroll { ..,
                                show: seg.expanded,
                                style: code_card_scroll(self.theme),
                                selects: Selects::Texts,
                                items: seg.code_lines.clone() as line key line.index,
                                Text { style: code_card_line(self.theme), text: line.text }
                            }
                        }
                    }
                }
                Row {
                    show: msg.has_patch_chips,
                    style: chat_patch_chips_row,
                    items: msg.patch_chips.clone() as pchip key pchip.patch_id,
                    Button {
                        style: chat_patch_chip_btn(self.theme) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.open_patch_stage(pchip.patch_id),
                        Text { style: chat_patch_chip_text(self.theme), text: pchip.label }
                    }
                }
                Row { style: bubble_meta,
                    Column { show: msg.has_attachments, style: attach_badge(self.theme),
                        Text { style: attach_text(self.theme), text: msg.attachments }
                    }
                    Tooltip { side: Side::Above, delay: self.tip_delay(),
                        Row { style: time_label_hit,
                            Text { style: time_label(self.theme), text: msg.time_ago }
                        }
                        Column { style: tip_box(self.theme),
                            Text { style: tip_text(self.theme), text: msg.exact_time }
                        }
                    }
                }
            }
            Column { show: msg.is_tools, style: aside_slot(self.card_width()),
                Column { style: tool_group(self.theme),
                    Button {
                        style: tool_header {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.toggle_tools(msg.id),
                        Column { style: tool_header_stack,
                            Row { style: tool_header_row,
                                Svg { .., style: tool_chevron(self.chevron_colour()), source: self.fold_chevron(msg.tools_open), fit: PictureFit::Contain }
                                Column { style: tool_status_dot(msg.tools_tone, self.theme) }
                                Text { style: tool_header_text(self.theme), text: msg.tools_title }
                                Row { show: msg.tools_has_outcome, style: tool_outcome_pill(msg.tools_outcome_tone, self.theme),
                                    Text { style: tool_outcome_text(msg.tools_outcome_tone, self.theme), text: msg.tools_outcome }
                                }
                            }
                            Row { style: tool_pill_trail, items: msg.tools_pills.clone() as pill key pill.index,
                                Row { style: tool_pill_item,
                                    Text { show: pill.has_arrow, style: tool_pill_arrow(self.theme), "→" }
                                    Row { style: tool_pill(pill.tone, self.theme),
                                        Text { style: tool_pill_text(pill.tone, self.theme), text: pill.label }
                                    }
                                }
                            }
                        }
                    }
                    Column { show: msg.tools_open, style: tool_list, items: msg.calls.clone() as call key call.place,
                        Tooltip { style: tool_row_slot, side: Side::Above, delay: self.tip_delay(),
                            Row { style: tool_row,
                                Column { style: tool_dot(call.status, self.theme) }
                                Text { style: tool_name(self.theme), text: call.label }
                                Text { style: tool_word(call.status, self.theme), text: call.word }
                            }
                            Column { style: tool_tip(self.theme),
                                Text { style: tip_text(self.theme), text: call.raw }
                                Text { show: call.has_input, style: tip_detail(self.theme), text: call.input }
                            }
                        }
                    }
                    Row {
                        show: msg.has_queued_patch,
                        style: stage_upgrade_action_row {
                            padding: Edges {
                                left: Space::Pixels(8.0),
                                right: Space::Pixels(8.0),
                                top: Space::Pixels(4.0),
                                bottom: Space::Pixels(6.0),
                            },
                            gap: gap(6.0, 0.0),
                        },
                        Button {
                            style: agent_notice_action_btn(self.theme) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.preview_chat_patch(msg.queued_patch_id),
                            Text {
                                style: agent_notice_action_text(self.theme, false),
                                "{self.queued_patch_preview_label(msg.queued_patch_previewing)}"
                            }
                        }
                        Button {
                            style: agent_notice_action_btn(self.theme) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.review_chat_patch(msg.queued_patch_id),
                            Text { style: agent_notice_action_text(self.theme, false), "Open in Inbox" }
                        }
                    }
                }
            }
            Column { show: msg.is_note, style: aside_slot(self.card_width()),
                RopeText { style: note_text(self.theme), text: msg.text }
            }
        }
    }
}

aethereal_ui::subview! { ChatPane for Desk, ui,
    Column {
        name: panel_chat_body,
        style: right_panel_tab_body(),
        Stack {
            name: void_hero_stamp,
            show: self.show_void_hero(),
            style: void_hero_blossom,
            Svg { .., style: stamp_layer(VOID_HERO_STAMP, self.stamp_frame_colour()), source: self.hero_seal(), fit: PictureFit::Contain }
            Svg { style: stamp_layer(VOID_HERO_STAMP, self.stamp_blossom_colour()), source: self.blossom(), fit: PictureFit::Contain, angle: self.bloom_angle() }
            Svg { style: stamp_layer(VOID_HERO_STAMP, self.stamp_heart_colour()), source: self.stamens(), fit: PictureFit::Contain, angle: self.heart_angle() }
        }

        Column {
            name: back_to_inbox_bar,
            show: self.show_back_to_inbox_bar(),
            Row { style: back_to_inbox_bar(self.theme),
                Button {
                    name: back_to_inbox_btn,
                    style: back_to_inbox_btn(self.theme) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.return_to_inbox(),
                    Text { style: back_to_inbox_text(self.theme), "← Back to Inbox" }
                }
            }
            Column { style: horizontal_rim(self.header_rim()) }
        }
        Column {
            name: agent_bar_wrap,
            show: self.show_agent_bar(),
            Row { name: agent_bar, style: agent_bar(self.theme),
                Popup { ..,
                    name: agent_switcher_btn,
                    side: Side::Below,
                    inside: Inside::Stays,
                    style: agent_switcher_trigger(self.theme) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    Row { style: project_row_inner,
                        Tooltip { side: Side::Above, delay: self.tip_delay(), style: status_mark_tip,
                            AgentStatusMark {
                                style: colony_icon_slot(self.active_agent_switcher_icon_colour()),
                                source: self.active_agent_switcher_icon(),
                                fit: PictureFit::Contain,
                                motion: self.active_agent_switcher_motion(),
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), text: self.active_agent_switcher_tooltip() }
                            }
                        }
                        Text {
                            name: agent_switcher_label,
                            style: agent_dropdown_label(self.theme, true),
                            "{self.active_agent_switcher_label()}"
                        }
                        Column { style: spacer }
                        Svg { ..,
                            name: agent_switcher_chevron,
                            style: tool_chevron(self.chevron_colour()),
                            source: self.icon(Icon::ChevronDown),
                            fit: PictureFit::Contain,
                        }
                    }
                    Column {
                        name: agent_switcher_popover,
                        style: agent_switcher_panel(self.theme),
                        Text { style: dropdown_caption(self.theme), "Colony agents" }
                        TextInput { ..,
                            name: agent_switcher_search,
                            style: archive_search_input(self.theme),
                            text: self.agent_switcher_search_string(),
                            placeholder: "Switch agent…",
                            most_lines: 1,
                            change => self.typed_agent_switcher_search(),
                            blur => self.sync_closed_popover_filters(),
                        }
                        Scroll { ..,
                            name: agent_switcher_list,
                            style: agent_switcher_scroll(self.theme),
                            items: self.agent_switcher_tree_items() as item key item.key,
                            Column {
                                Text {
                                    show: item.is_header,
                                    style: dropdown_caption(self.theme),
                                    text: item.label,
                                }
                                Button {
                                    show: !item.is_header,
                                    style: agent_dropdown_row(self.theme, item.active) {
                                        padding: Edges {
                                            left: Space::Pixels(item.indent_pixels),
                                            right: Space::Pixels(8.0),
                                            top: Space::Pixels(0.0),
                                            bottom: Space::Pixels(0.0),
                                        },
                                    },
                                    click => self.switcher_select_agent(item.agent_id),
                                    Row { style: project_row_inner,
                                        AgentStatusMark {
                                            style: colony_icon_slot(item.icon_colour),
                                            source: item.icon,
                                            fit: PictureFit::Contain,
                                            motion: item.motion,
                                        }
                                        Text { style: agent_dropdown_label(self.theme, item.active), text: item.label }
                                        Column { style: spacer }
                                        Text { show: item.has_meta, style: agent_dropdown_meta(self.theme), text: item.scope_meta }
                                    }
                                }
                            }
                        }
                    }
                }
                Button {
                    name: agent_open_code_btn,
                    show: self.has_active_agent(),
                    style: hairline_text_btn(self.theme, self.is_code_lens_active()) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.open_active_agent_code_stage(),
                    Text { style: hairline_text_btn_label(self.theme, self.is_code_lens_active()), "Code" }
                }
                Button {
                    name: agent_keep_btn,
                    show: self.show_chat_keep_btn(),
                    style: hairline_text_btn(self.theme, false) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.keep_active_agent_clicked(),
                    Text { style: hairline_text_btn_label(self.theme, false), "Keep" }
                }
                Button {
                    name: agent_restore_btn,
                    show: self.show_chat_restore_btn(),
                    style: hairline_text_btn(self.theme, false) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.restore_active_agent_clicked(),
                    Text { style: hairline_text_btn_label(self.theme, false), "Restore" }
                }
                Tooltip { side: Side::Below, delay: self.tip_delay(),
                    Button {
                        name: agent_new_btn,
                        style: agent_bar_icon_btn(self.theme, false),
                        click => self.new_agent_clicked(),
                        Text { style: agent_bar_icon_text(self.theme, false), "+" }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "New agent tab" }
                    }
                }
                Tooltip { side: Side::Below, delay: self.tip_delay(),
                    Popup { ..,
                        name: agent_history_btn,
                        side: Side::Below,
                        inside: Inside::Stays,
                        style: agent_bar_icon_btn(self.theme, self.agent_history_popover_open()),
                        Svg { .., style: compact_glyph_slot(self.chevron_colour()), source: self.mark_history(), fit: PictureFit::Contain }
                        Column {
                            name: agent_history_popover,
                            style: agent_history_popover_panel(self.theme),
                            Text { style: dropdown_caption(self.theme), "Chat history" }
                            Row { style: file_search_box(self.theme),
                                Svg { .., style: tiny_glyph_slot(self.chevron_colour()), source: self.icon(Icon::Search), fit: PictureFit::Contain }
                                Stack { style: file_search_field_wrap,
                                    TextInput {
                                        name: agent_history_search_input,
                                        style: file_search_input(self.theme),
                                        text: self.history_search_string(),
                                        most_lines: 1,
                                        enter: Enter::Submits,
                                        change => self.typed_history_search(),
                                        submit: Raises::Nothing,
                                        blur: Raises::Nothing,
                                    }
                                    Text {
                                        show: self.history_search_is_empty(),
                                        style: file_search_placeholder(self.theme),
                                        "Filter chats…"
                                    }
                                }
                            }
                            Text {
                                show: self.project_history_popover_empty(),
                                style: queue_empty_text(self.theme),
                                "No past chats for this project."
                            }
                            Scroll { ..,
                                name: agent_history_popover_list,
                                show: !self.project_history_popover_empty(),
                                style: agent_history_popover_scroll(self.theme),
                                items: self.project_history_popover_items() as item key item.id,
                                Button {
                                    style: agent_dropdown_row(self.theme, false),
                                    click => self.open_history_popover_agent(item.id),
                                    Row { style: project_row_inner,
                                        Column { style: status_dot(item.dot_colour) }
                                        Text { style: agent_dropdown_label(self.theme, false), text: item.title }
                                        Column { style: spacer }
                                        Text { style: agent_dropdown_meta(self.theme), text: item.status_label }
                                    }
                                }
                            }
                        }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "Open chat history" }
                    }
                }
            }
        Column { style: horizontal_rim(self.header_rim()) }
        Column {
            name: agent_hierarchy_trail,
            show: self.show_agent_hierarchy_trail(),
            Row { style: hierarchy_trail_bar(self.theme),
                Button {
                    name: hierarchy_root_btn,
                    show: self.hierarchy_show_root(),
                    style: hierarchy_crumb_btn(self.theme, false) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.select_hierarchy_root(),
                    Text { style: hierarchy_crumb_text(self.theme, false), "{self.hierarchy_root_label()}" }
                }
                Text { show: self.hierarchy_show_root(), style: hierarchy_sep_text(self.theme), "›" }
                Popup { ..,
                    name: hierarchy_ellipsis_btn,
                    show: self.hierarchy_has_collapsed_middle(),
                    side: Side::Below,
                    inside: Inside::Closes,
                    style: hierarchy_sep_btn(self.theme) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    Text { style: hierarchy_sep_text(self.theme), "…" }
                    Column {
                        style: agent_dropdown_panel(self.theme),
                        Text { style: dropdown_caption(self.theme), "Ancestors" }
                        Column {
                            style: dropdown_list,
                            items: self.hierarchy_collapsed_middle_items() as anc key anc.id,
                            Button {
                                style: agent_dropdown_row(self.theme, anc.active),
                                click => self.switcher_select_agent(anc.id),
                                Row { style: project_row_inner,
                                    AgentStatusMark { style: colony_icon_slot(anc.icon_colour), source: anc.icon, fit: PictureFit::Contain, motion: anc.motion }
                                    Text { style: agent_dropdown_label(self.theme, anc.active), text: anc.title }
                                }
                            }
                        }
                    }
                }
                Text { show: self.hierarchy_has_collapsed_middle(), style: hierarchy_sep_text(self.theme), "›" }
                Button {
                    name: hierarchy_parent_btn,
                    show: self.hierarchy_show_parent(),
                    style: hierarchy_crumb_btn(self.theme, false) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.select_hierarchy_parent(),
                    Text { style: hierarchy_crumb_text(self.theme, false), "{self.hierarchy_parent_label()}" }
                }
                Popup { ..,
                    name: hierarchy_siblings_btn,
                    show: self.hierarchy_show_parent(),
                    side: Side::Below,
                    inside: Inside::Closes,
                    style: hierarchy_sep_btn(self.theme) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    Text { style: hierarchy_sep_text(self.theme), "›" }
                    Column {
                        style: agent_dropdown_panel(self.theme),
                        Text { style: dropdown_caption(self.theme), "Siblings" }
                        Column {
                            style: dropdown_list,
                            items: self.hierarchy_current_siblings() as sib key sib.id,
                            Button {
                                style: agent_dropdown_row(self.theme, sib.active),
                                click => self.switcher_select_agent(sib.id),
                                Row { style: project_row_inner,
                                    AgentStatusMark { style: colony_icon_slot(sib.icon_colour), source: sib.icon, fit: PictureFit::Contain, motion: sib.motion }
                                    Text { style: agent_dropdown_label(self.theme, sib.active), text: sib.title }
                                }
                            }
                        }
                    }
                }
                Row { style: hierarchy_crumb_btn(self.theme, true),
                    Text { name: hierarchy_current_label, style: hierarchy_crumb_text(self.theme, true), "{self.hierarchy_current_label()}" }
                }
                Column { style: spacer }
                Popup { ..,
                    name: hierarchy_children_btn,
                    show: self.hierarchy_has_children(),
                    side: Side::Below,
                    inside: Inside::Closes,
                    style: hairline_text_btn(self.theme, false) {
                        height: Length::Pixels(20.0),
                        padding: Edges { left: Space::Pixels(6.0), right: Space::Pixels(6.0), top: Space::Pixels(0.0), bottom: Space::Pixels(0.0) },
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    Row { style: project_row_inner,
                        Text { style: hairline_text_btn_label(self.theme, false), "{self.hierarchy_children_label()}" }
                        Svg { .., style: tool_chevron(self.chevron_colour()), source: self.icon(Icon::ChevronDown), fit: PictureFit::Contain }
                    }
                    Column {
                        style: agent_dropdown_panel(self.theme),
                        Text { style: dropdown_caption(self.theme), "Children" }
                        Column {
                            style: dropdown_list,
                            items: self.hierarchy_direct_children() as child_opt key child_opt.id,
                            Button {
                                style: agent_dropdown_row(self.theme, child_opt.active),
                                click => self.switcher_select_agent(child_opt.id),
                                Row { style: project_row_inner,
                                    AgentStatusMark { style: colony_icon_slot(child_opt.icon_colour), source: child_opt.icon, fit: PictureFit::Contain, motion: child_opt.motion }
                                    Text { style: agent_dropdown_label(self.theme, child_opt.active), text: child_opt.title }
                                }
                            }
                        }
                    }
                }
            }
            Column { style: horizontal_rim(self.header_rim()) }
        }
        Column {
            name: code_source_strip,
            show: self.has_active_agent(),
            Row { style: code_source_strip(self.theme),
                Button {
                    name: code_source_file_btn,
                    style: code_source_file_btn {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.open_active_agent_code_stage(),
                    Text { style: code_source_file_text(self.theme), "{self.active_code_source_file_short()}" }
                }
                Text {
                    name: code_source_state_label,
                    style: code_source_state_text(self.theme, self.active_code_source_is_override()),
                    "{self.active_code_source_state_label()}"
                }
                Column { style: spacer }
            }
            Column { style: horizontal_rim(self.header_rim()) }
        }
        Row {
            name: agent_rename_bar,
            show: self.show_chat_agent_rename_bar(),
            style: agent_rename_bar(self.theme),
            TextInput { ..,
                name: agent_rename_input,
                style: agent_rename_input(self.theme),
                text: self.agent_rename_draft(),
                placeholder: self.agent_rename_placeholder(),
                most_lines: 1,
                enter: Enter::Submits,
                change => self.typed_agent_rename(),
                submit => self.submit_agent_rename(),
                blur: Raises::Nothing,
            }
            Button {
                style: agent_notice_action_btn(self.theme),
                click => self.submit_agent_rename(),
                Text { style: agent_notice_action_text(self.theme, false), "Save" }
            }
            Button {
                style: queue_inline_x_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                click => self.cancel_agent_rename(),
                Text { style: remove_x_text(self.theme), "×" }
            }
        }
        Column {
            show: self.show_agent_notice_banner(),
            style: agent_notice_banner_wrap(),
            Row {
                name: agent_notice_banner,
                style: agent_notice_banner(self.theme, self.agent_notice_severe()),
                Text { style: agent_notice_text(self.theme, self.agent_notice_severe()), "{self.agent_notice_text()}" }
                Button {
                    name: agent_notice_action_btn,
                    show: self.show_agent_notice_action(),
                    style: agent_notice_banner_btn(self.theme, self.agent_notice_severe()),
                    click => self.recover_agent_clicked(),
                    Text { style: agent_notice_action_text(self.theme, self.agent_notice_severe()), "{self.agent_notice_action_label()}" }
                }
            }
        }
    }
        Column {
            name: stage_upgrade_card_wrap,
            show: self.show_stage_upgrade_card(),
            style: stage_upgrade_card_wrap,
            Column {
                name: stage_upgrade_card,
                style: stage_upgrade_card(self.theme),
                Row { style: stage_upgrade_card_header,
                    Column { style: status_dot(self.working_dot_colour()) }
                    Text {
                        name: stage_upgrade_card_title,
                        style: stage_upgrade_card_title(self.theme),
                        "{self.stage_upgrade_card_title()}"
                    }
                    Column { style: spacer }
                    Button {
                        name: stage_upgrade_diag_toggle_btn,
                        show: self.stage_upgrade_has_diagnostics(),
                        style: stage_upgrade_diag_toggle(self.theme) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.toggle_stage_upgrade_diagnostics(),
                        Text {
                            style: stage_upgrade_diag_toggle_text(self.theme),
                            "{self.stage_upgrade_diagnostics_toggle_label()}"
                        }
                    }
                }
                Text {
                    name: stage_upgrade_card_body,
                    style: stage_upgrade_card_body(self.theme),
                    "{self.stage_upgrade_card_prompt()}"
                }
                Text {
                    show: self.stage_upgrade_has_meta(),
                    style: stage_upgrade_card_meta(self.theme),
                    "{self.stage_upgrade_card_meta()}"
                }
                Scroll { ..,
                    name: stage_upgrade_diag_scroll,
                    show: self.stage_upgrade_diagnostics_open(),
                    style: stage_upgrade_diag_scroll(self.theme),
                    selects: Selects::Texts,
                    items: self.stage_upgrade_diagnostic_lines() as diag key diag.index,
                    Text { style: stage_upgrade_diag_line(self.theme), text: diag.text }
                }
                Row { style: stage_upgrade_action_row,
                    Button {
                        name: stage_upgrade_port_btn,
                        style: stage_upgrade_action_btn(self.theme) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.port_failed_stage_with_agent(),
                        Text { style: stage_upgrade_action_text(self.theme, true), "Port & rebuild with agent" }
                    }
                    Button {
                        name: stage_upgrade_dismiss_btn,
                        style: stage_upgrade_action_btn(self.theme) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.dismiss_failed_stage_upgrade(),
                        Text { style: stage_upgrade_action_text(self.theme, false), "Dismiss" }
                    }
                }
            }
        }
    Column { style: chat_zone(false),
        Scroll { .., show: self.show_docked_empty_state(), style: empty_state_wrap(self.theme),
            Column {
                name: new_agent_empty_view,
                show: self.is_new_agent_empty_state(),
                style: new_agent_section { gap: gap(0.0, 16.0) },
                Row { style: new_agent_header_row,
                    Stack { name: new_agent_hero_stamp, style: hero_blossom,
                        Svg { .., style: stamp_layer(HERO_STAMP, self.stamp_frame_colour()), source: self.hero_seal(), fit: PictureFit::Contain }
                        Svg { style: stamp_layer(HERO_STAMP, self.stamp_blossom_colour()), source: self.blossom(), fit: PictureFit::Contain, angle: self.bloom_angle() }
                        Svg { style: stamp_layer(HERO_STAMP, self.stamp_heart_colour()), source: self.stamens(), fit: PictureFit::Contain, angle: self.heart_angle() }
                    }
                    Column { style: new_agent_header_col,
                        Text { style: new_agent_title(self.theme), "New agent" }
                        Text { style: new_agent_subtitle(self.theme), "{self.new_agent_subtitle_label()}" }
                    }
                }
                Column {
                    name: new_agent_start_as_section,
                    style: new_agent_section,
                    Text { style: new_agent_section_caption(self.theme), "Start as" }
                    Column {
                        name: new_agent_archetype_list,
                        style: dropdown_list,
                        items: self.new_agent_archetype_items() as arch key arch.index,
                        Button {
                            style: new_agent_archetype_row(self.theme, arch.selected),
                            click => self.select_new_agent_archetype(arch.index),
                            Row { style: project_row_inner,
                                Text { style: new_agent_archetype_name(self.theme), text: arch.name }
                                Text { style: new_agent_archetype_desc(self.theme), text: arch.description }
                            }
                        }
                    }
                }
                Column {
                    name: new_agent_continue_section,
                    show: !self.new_agent_continue_items().is_empty(),
                    style: new_agent_section,
                    Text { style: new_agent_section_caption(self.theme), "Continue" }
                    Column {
                        name: new_agent_continue_list,
                        style: dropdown_list,
                        items: self.new_agent_continue_items() as recent key recent.id,
                        Button {
                            style: new_agent_continue_row(self.theme),
                            click => self.select_agent(recent.id),
                            Row { style: project_row_inner,
                                Tooltip { side: Side::Above, delay: self.tip_delay(), style: status_mark_tip,
                                    AgentStatusMark {
                                        style: colony_icon_slot(recent.icon_colour),
                                        source: recent.icon,
                                        fit: PictureFit::Contain,
                                        motion: recent.motion,
                                    }
                                    Column { style: tip_box(self.theme),
                                        Text { style: tip_text(self.theme), text: recent.status_tooltip }
                                    }
                                }
                                Text { style: new_agent_continue_title(self.theme), text: recent.title }
                                Column { style: spacer }
                                Text { style: new_agent_continue_status(self.theme), text: recent.status_label }
                            }
                        }
                    }
                }
            }
            Column {
                name: existing_agent_empty_view,
                show: self.is_existing_agent_empty_state(),
                style: new_agent_header_col,
                Text { style: new_agent_title(self.theme), "{self.existing_agent_empty_title()}" }
                Text { style: new_agent_subtitle(self.theme), "{self.existing_agent_empty_branch()}" }
            }
        }
        subview ChatThread { show: !self.thread.is_empty() }
        Row { name: thinking, show: self.shows_thinking(), style: thinking_row,
            Stack { style: thinking_blossom,
                Svg { .., style: stamp_layer(THINKING_STAMP, self.stamp_frame_colour()), source: self.mini_seal(), fit: PictureFit::Contain }
                Svg { style: stamp_layer(THINKING_STAMP, self.stamp_blossom_colour()), source: self.blossom(), fit: PictureFit::Contain, angle: self.bloom_angle() }
                Svg { style: stamp_layer(THINKING_STAMP, self.stamp_heart_colour()), source: self.stamens(), fit: PictureFit::Contain, angle: self.heart_angle() }
            }
            Row { style: thinking_bubble(self.theme),
                Row { style: thinking_dots, items: self.thinking_dots() as dot key dot.place,
                    Column { style: thinking_dot(dot.colour) }
                }
                Text { style: thinking_text(self.theme), "Thinking…" }
            }
        }
        Column {
            name: queued_messages_strip,
            show: self.has_queued_messages(),
            style: queued_messages_thread(self.theme, false),
            Text { style: queued_messages_caption(self.theme), "QUEUED NEXT" }
            Column {
                name: queued_messages_list,
                style: dropdown_list,
                items: self.queued_message_items() as queued key queued.id,
                Row { style: queued_message_row(self.theme),
                    Text { style: queued_message_index(self.theme), text: queued.ordinal }
                    Text { style: queued_message_body(self.theme), text: queued.body }
                    Tooltip { side: Side::Above, delay: self.tip_delay(),
                        Button {
                            style: queued_send_btn(self.theme),
                            click => self.send_queued_message_now(queued.id),
                            Svg { ..,
                                style: compact_glyph_slot(self.accent_ink_colour()),
                                source: self.icon(Icon::ArrowRight),
                                fit: PictureFit::Contain,
                            }
                        }
                        Column { style: tip_box(self.theme),
                            Text { style: tip_text(self.theme), "{self.queued_send_tooltip()}" }
                        }
                    }
                    Tooltip { side: Side::Above, delay: self.tip_delay(),
                        Button {
                            style: queued_message_remove_btn(self.theme),
                            click => self.remove_queued_message(queued.id),
                            Text { style: remove_x_text(self.theme), "x" }
                        }
                        Column { style: tip_box(self.theme),
                            Text { style: tip_text(self.theme), "Dismiss queued message" }
                        }
                    }
                }
            }
        }
    }
    Column {
        name: main_active_agents_strip,
        show: self.show_main_active_agent_cards(),
        style: active_agents_strip(self.theme),
        Column {
            style: dropdown_list,
            items: self.main_active_agent_cards() as agent key agent.id,
            Row { style: active_agent_card(self.theme),
                Button {
                    style: queue_row_trigger { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                    click => self.select_agent(agent.id),
                    Column { style: queue_row_stack,
                        Row { style: queue_card_top_row,
                            Column { style: status_dot(agent.dot_colour) }
                            Text { style: active_agent_card_title(self.theme), text: agent.title }
                        }
                        Text { style: active_agent_card_meta(self.theme), text: agent.meta }
                    }
                }
                Button {
                    style: agent_bar_icon_btn(self.theme, false),
                    click => self.pop_agent_card_to_stage(agent.id),
                    Svg { .., style: compact_glyph_slot(self.agent_pop_glyph_colour()), source: self.mark_pop_out(), fit: PictureFit::Contain }
                }
            }
        }
    }
        subview composer::Composer { show: !self.is_active_agent_readonly() }
        Row {
            name: agent_readonly_footer,
            show: self.is_active_agent_readonly(),
            style: agent_readonly_footer(self.theme),
            Text { style: agent_notice_text(self.theme, false), "{self.readonly_footer_label()}" }
            Button {
                name: agent_readonly_action_btn,
                style: agent_notice_action_btn(self.theme),
                click => self.readonly_footer_clicked(),
                Text { style: agent_notice_action_text(self.theme, false), "{self.readonly_footer_action_label()}" }
            }
        }
    }
}

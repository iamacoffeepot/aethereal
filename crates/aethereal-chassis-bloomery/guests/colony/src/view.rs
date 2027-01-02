//! Declarative `aethereal-ui` view markup for [`ColonyPanel`](crate::ColonyPanel).

use crate::ColonyPanel;
use crate::styles::{
    action_row, agent_timeline_body, agent_timeline_card, agent_timeline_kind, body_split, detail_pane, filter_pill,
    filter_pill_text, filter_row, flex_spacer, hairline_btn, hairline_btn_text, hairline_h, hairline_v, header_title,
    info_strip, item_list, mono_meta, muted_meta, panel_header, panel_root, roster_rail, roster_row, roster_scroll,
    roster_title, row_line, search_inner, search_input, search_placeholder, search_wrap, status_dot, status_footer,
    timeline_scroll, title_stack, tool_chip, tool_chips_row,
};
use aethereal_ui::prelude::*;

aethereal_ui::view! { ColonyPanel, ui,
    Column {
        name: colony_panel_root,
        style: panel_root(self.theme()),
        Row {
            name: colony_panel_header,
            style: panel_header(self.theme()),
            Column { style: title_stack,
                Text {
                    name: colony_agent_title,
                    style: header_title(self.theme()),
                    "{self.selected_agent_title()}"
                }
                Text {
                    name: colony_agent_meta,
                    style: muted_meta(self.theme()),
                    "{self.selected_agent_meta()}"
                }
            }
            Column { style: flex_spacer }
            Row { style: action_row,
                Button {
                    name: colony_open_dock_btn,
                    disabled: !self.has_selected_agent(),
                    style: hairline_btn(self.theme(), self.has_selected_agent()),
                    click => self.open_selected_in_dock(),
                    Text { style: hairline_btn_text(self.theme(), self.has_selected_agent()), "Open in Dock" }
                }
                Button {
                    name: colony_open_code_btn,
                    show: self.has_selected_code_file(),
                    style: hairline_btn(self.theme(), true),
                    click => self.open_selected_code(),
                    Text { style: hairline_btn_text(self.theme(), true), "Code" }
                }
                Button {
                    name: colony_keep_btn,
                    show: self.can_keep_selected_agent(),
                    style: hairline_btn(self.theme(), self.has_colony_control()),
                    disabled: !self.has_colony_control(),
                    click => self.keep_selected_agent(),
                    Text { style: hairline_btn_text(self.theme(), self.has_colony_control()), "Keep" }
                }
                Button {
                    name: colony_pause_btn,
                    disabled: !self.can_control_selected_agent(),
                    style: hairline_btn(self.theme(), self.can_control_selected_agent()),
                    click => self.toggle_pause_selected_agent(),
                    Text {
                        style: hairline_btn_text(self.theme(), self.can_control_selected_agent()),
                        "{self.pause_button_label()}"
                    }
                }
                Button {
                    name: colony_archive_btn,
                    disabled: !self.can_control_selected_agent(),
                    style: hairline_btn(self.theme(), self.can_control_selected_agent()),
                    click => self.archive_selected_agent(),
                    Text { style: hairline_btn_text(self.theme(), self.can_control_selected_agent()), "Archive" }
                }
            }
        }
        Column { style: hairline_h(self.theme()) }
        Row { style: body_split,
            Column {
                name: colony_roster_rail,
                style: roster_rail(self.theme()),
                Row { style: filter_row,
                    Button {
                        name: colony_filter_all_btn,
                        style: filter_pill(self.theme(), self.filter_is_all()),
                        click => self.set_filter_all(),
                        Text { style: filter_pill_text(self.theme(), self.filter_is_all()), "All" }
                    }
                    Button {
                        name: colony_filter_active_btn,
                        style: filter_pill(self.theme(), self.filter_is_active()),
                        click => self.set_filter_active(),
                        Text { style: filter_pill_text(self.theme(), self.filter_is_active()), "Active" }
                    }
                    Button {
                        name: colony_filter_needs_btn,
                        style: filter_pill(self.theme(), self.filter_is_needs_you()),
                        click => self.set_filter_needs_you(),
                        Text { style: filter_pill_text(self.theme(), self.filter_is_needs_you()), "Needs you" }
                    }
                    Button {
                        name: colony_filter_paused_btn,
                        style: filter_pill(self.theme(), self.filter_is_paused()),
                        click => self.set_filter_paused(),
                        Text { style: filter_pill_text(self.theme(), self.filter_is_paused()), "Paused" }
                    }
                }
                Column { style: search_wrap,
                    Stack { style: search_inner,
                        TextInput {
                            name: colony_search_input,
                            style: search_input(self.theme()),
                            text: self.search_string(),
                            most_lines: 1,
                            enter: Enter::Submits,
                            change => self.typed_search(),
                            submit: Raises::Nothing,
                            blur: Raises::Nothing,
                        }
                        Text {
                            show: self.search_is_empty(),
                            style: search_placeholder(self.theme()),
                            "Filter colony agents…"
                        }
                    }
                }
                Column { style: hairline_h(self.theme()) }
                Scroll { ..,
                    name: colony_roster_scroll,
                    style: roster_scroll,
                    Text {
                        show: self.roster_is_empty(),
                        style: muted_meta(self.theme()),
                        "{self.roster_empty_label()}"
                    }
                    Column {
                        name: colony_roster_list,
                        show: !self.roster_is_empty(),
                        style: item_list,
                        items: self.roster_rows() as row key row.id,
                        Button {
                            style: roster_row(self.theme(), row.selected, row.indent_pixels),
                            click => self.select_roster_agent(row.id),
                            Row { style: row_line,
                                Column { style: status_dot(row.dot_colour) }
                                Text { style: roster_title(self.theme(), row.selected), text: row.title }
                                Column { style: flex_spacer }
                                Text { style: mono_meta(self.theme()), text: row.status_label }
                            }
                            Text { style: muted_meta(self.theme()), text: row.subtitle }
                        }
                    }
                }
                Column { style: hairline_h(self.theme()) }
                Column {
                    name: colony_status_footer,
                    style: status_footer(self.theme()),
                    Text {
                        name: colony_build_summary,
                        style: mono_meta(self.theme()),
                        "{self.build_footer_label()}"
                    }
                    Text {
                        name: colony_branch_summary,
                        style: muted_meta(self.theme()),
                        "{self.branch_footer_label()}"
                    }
                }
            }
            Column { style: hairline_v(self.theme()) }
            Column {
                name: colony_detail_pane,
                style: detail_pane,
                Column {
                    show: self.show_info_strip(),
                    style: info_strip(self.theme()),
                    Row { style: row_line,
                        Text { style: mono_meta(self.theme()), "{self.selected_code_label()}" }
                        Column { style: flex_spacer }
                        Text { style: muted_meta(self.theme()), "{self.selected_code_override_label()}" }
                    }
                    Row {
                        show: self.has_offered_tools(),
                        style: tool_chips_row,
                        items: self.offered_tool_chips() as chip key chip.id,
                        Column { style: tool_chip(self.theme()),
                            Text { style: mono_meta(self.theme()), text: chip.slash_name }
                        }
                    }
                }
                Column {
                    show: self.show_info_strip(),
                    style: hairline_h(self.theme()),
                }
                Scroll { ..,
                    name: colony_timeline_scroll,
                    style: timeline_scroll,
                    Text {
                        name: colony_timeline_empty,
                        show: self.timeline_is_empty(),
                        style: muted_meta(self.theme()),
                        "{self.timeline_empty_label()}"
                    }
                    Column {
                        name: colony_timeline_list,
                        show: !self.timeline_is_empty(),
                        style: item_list,
                        items: self.timeline_entries() as entry key entry.id,
                        Column { style: agent_timeline_card(self.theme(), entry.is_divider),
                            Text { style: agent_timeline_kind(self.theme(), entry.is_error), text: entry.kind_label }
                            Text { style: agent_timeline_body(self.theme()), text: entry.body }
                        }
                    }
                }
            }
        }
    }
}

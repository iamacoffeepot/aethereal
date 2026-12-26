//! Right panel Files tab subview: branch selector, search box, breadcrumbs, and file tree list.

use crate::Desk;
use crate::styles::{
    agent_dropdown_label, agent_dropdown_row, compact_glyph_slot, dropdown_caption, dropdown_list, file_branch_btn,
    file_branch_label, file_branch_panel, file_branch_row, file_breadcrumb_row, file_breadcrumb_text, file_entry_btn,
    file_entry_name, file_entry_row, file_header_controls_row, file_link_action_btn, file_link_action_text,
    file_link_info, file_link_meta_text, file_link_path_text, file_link_row, file_link_toggle_text, file_reload_btn,
    file_search_box, file_search_field_wrap, file_search_input, file_search_placeholder, files_body_scroll,
    files_drawer_pane, files_links_list, files_links_section, files_sticky_header, horizontal_rim, project_row_inner,
    queue_inline_x_btn, queue_list, queue_section_label, remove_x_text, tiny_glyph_slot, tip_box, tip_text,
    tool_chevron,
};
use aethereal_lattice::icons::Icon;
use aethereal_ui::prelude::*;

aethereal_ui::subview! { FilesPane for Desk, ui,
    Column {
        style: files_drawer_pane(self.queue_pane_width_pixels()),
        Column { style: files_sticky_header,
            Row { style: file_header_controls_row,
                Popup { ..,
                    name: file_branch_btn,
                    side: Side::Below,
                    inside: Inside::Closes,
                    style: file_branch_btn(self.theme, self.file_branch_open()) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    Row { style: file_branch_row,
                        Svg { ..,
                            style: tiny_glyph_slot(self.chevron_colour()),
                            source: self.mark_git_branch(),
                            fit: PictureFit::Contain,
                        }
                        Text { style: file_branch_label(self.theme), "{self.file_branch_label()}" }
                        Svg { ..,
                            style: tool_chevron(self.chevron_colour()),
                            source: self.icon(Icon::ChevronDown),
                            fit: PictureFit::Contain,
                        }
                    }
                    Column {
                        name: file_branch_panel,
                        style: file_branch_panel(self.theme),
                        Text { style: dropdown_caption(self.theme), "BRANCHES" }
                        Column {
                            name: file_branch_list,
                            style: dropdown_list,
                            items: self.file_branch_items() as branch key branch.index,
                            Button {
                                style: agent_dropdown_row(self.theme, branch.active) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.select_file_branch(branch.index),
                                Row { style: project_row_inner,
                                    Text { style: agent_dropdown_label(self.theme, branch.active), text: branch.name }
                                }
                            }
                        }
                    }
                }
                Tooltip { show: self.file_can_go_up(), side: Side::Below, delay: self.tip_delay(),
                    Button {
                        name: file_up_btn,
                        style: file_reload_btn(self.theme),
                        click => self.file_browser_up(),
                        Svg { ..,
                            style: compact_glyph_slot(self.chevron_colour()),
                            source: self.icon(Icon::ChevronUp),
                            fit: PictureFit::Contain,
                        }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "Parent directory" }
                    }
                }
                Tooltip { side: Side::Below, delay: self.tip_delay(),
                    Button {
                        name: file_reload_btn,
                        style: file_reload_btn(self.theme),
                        click => self.file_browser_refresh(),
                        Svg { ..,
                            style: compact_glyph_slot(self.chevron_colour()),
                            source: self.reload_icon(),
                            fit: PictureFit::Contain,
                        }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "Reload file tree" }
                    }
                }
            }
            Row { style: file_search_box(self.theme),
                Svg { ..,
                    style: tiny_glyph_slot(self.chevron_colour()),
                    source: self.icon(Icon::Search),
                    fit: PictureFit::Contain,
                }
                Stack { style: file_search_field_wrap,
                    TextInput {
                        name: file_search_input,
                        style: file_search_input(self.theme),
                        text: self.file_search_string(),
                        most_lines: 1,
                        enter: Enter::Submits,
                        change => self.typed_file_search(),
                        submit: Raises::Nothing,
                        blur: Raises::Nothing,
                    }
                    Text {
                        show: self.file_search_is_empty(),
                        style: file_search_placeholder(self.theme),
                        "Filter files…"
                    }
                }
                Button {
                    name: file_search_clear_btn,
                    show: !self.file_search_is_empty(),
                    style: queue_inline_x_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                    click => self.clear_file_search(),
                    Text { style: remove_x_text(self.theme), "×" }
                }
            }
            Row { style: file_breadcrumb_row(self.theme),
                Text { style: file_breadcrumb_text(self.theme), "{self.file_breadcrumb_label()}" }
                Text { style: queue_section_label(self.theme), "{self.file_status_label()}" }
            }
        }
        Column { style: horizontal_rim(self.deck_rim()) }
        Scroll { ..,
            style: files_body_scroll(self.theme, self.queue_pane_width_pixels()),
            Column {
                name: files_links_section,
                show: self.has_file_branch_links(),
                style: files_links_section,
                Text { style: queue_section_label(self.theme), "{self.file_links_heading()}" }
                Column {
                    name: files_links_list,
                    style: files_links_list,
                    items: self.file_link_items() as link key link.index,
                    Row { style: file_link_row,
                        Column { style: file_link_info,
                            Text { style: file_link_path_text(self.theme), text: link.label }
                            Text { style: file_link_meta_text(self.theme, link.needs_update), text: link.status_text }
                        }
                        Button {
                            show: link.needs_update,
                            style: file_link_action_btn {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.sync_file_link(link.index),
                            Text { style: file_link_action_text(self.theme), "Update" }
                        }
                        Button {
                            style: file_link_action_btn {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.toggle_file_link_follow(link.index),
                            Text { style: file_link_toggle_text(self.theme, link.follow), text: link.follow_label }
                        }
                    }
                }
            }
            Column {
                name: files_tree_list,
                style: queue_list,
                items: self.file_entries_view() as entry key entry.index,
                Button {
                    style: file_entry_btn(self.theme, entry.active) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                    click => self.file_browser_open(entry.index),
                    Row { style: file_entry_row,
                        Svg { ..,
                            style: compact_glyph_slot(entry.icon_colour),
                            source: entry.icon,
                            fit: PictureFit::Contain,
                        }
                        Text { style: file_entry_name(self.theme, entry.is_dir), text: entry.name }
                    }
                }
            }
        }
    }
}

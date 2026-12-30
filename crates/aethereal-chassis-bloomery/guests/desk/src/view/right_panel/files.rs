//! Right panel Files tab subview: branch selector, quiet Git sync strip, `Tree | Search | Changed` modes,
//! collapsible folder tree with basename-first filter, project-wide `search_tree`, and branch diffs.

use crate::Desk;
use crate::styles::{
    WorkbenchTheme, agent_dropdown_label, agent_dropdown_row, chrome, compact_glyph_slot, dropdown_caption,
    dropdown_list, file_branch_btn, file_branch_label, file_branch_panel, file_branch_row, file_diff_entry_row,
    file_entry_btn, file_entry_name, file_entry_row, file_header_controls_row, file_link_action_btn,
    file_link_action_text, file_link_info, file_link_meta_text, file_link_path_text, file_link_row,
    file_link_toggle_text, file_reload_btn, file_search_box, file_search_error_text, file_search_field_wrap,
    file_search_input, file_search_match_btn, file_search_match_line_badge, file_search_match_row,
    file_search_match_snippet, file_search_placeholder, file_search_regex_btn, file_search_regex_label,
    files_body_scroll, files_drawer_pane, files_links_list, files_links_section, files_sticky_header, git_action_btn,
    git_action_btn_text, git_remote_target_text, horizontal_rim, project_row_inner, queue_inline_x_btn, queue_list,
    queue_section_label, remove_x_text, spacer, swarm_action_btn, swarm_action_btn_text, swarm_body_text,
    swarm_muted_text, swarm_pill, swarm_pill_text, swarm_section_card, swarm_wrap_row, tiny_glyph_slot, tip_box,
    tip_text, tool_chevron,
};
use aethereal_lattice::controls::{AlertTone, InlineAlert, SegmentedControl};
use aethereal_lattice::icons::Icon;
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Full-width wrapper around the 3-mode `Tree | Search | Changed` segmented strip.
    files_mode_bar_wrap {
        width: Length::Share(1.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Quiet 1-line Git sync strip shown only when the active branch has a configured remote.
    files_git_sync_section {
        width: Length::Share(1.0),
        padding: pad(0.0, 0.0, 2.0, 6.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Single compact horizontal row holding `origin · main  [Pull] [Push]`.
    files_git_sync_row {
        width: Length::Share(1.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Inner label + gear icon row inside the quiet `Git` hairline button in the Files header.
    files_git_gear_row {
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Compact 12px chevron slot for collapsible tree folders.
    tree_chevron_slot(tint: Colour) {
        width: Length::Pixels(12.0),
        height: Length::Pixels(12.0),
        colour: tint,
        shrink: 0.0,
    }
    /// 12px invisible spacer aligning file icons neatly underneath parent folder chevrons.
    tree_file_chevron_spacer {
        width: Length::Pixels(12.0),
        height: Length::Pixels(12.0),
        shrink: 0.0,
    }
    /// Compact status line below the Tree filter or project-wide Search box.
    files_mode_status_row {
        width: Length::Share(1.0),
        padding: pad(2.0, 2.0, 0.0, 0.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Quiet muted empty-state hint inside `Changed` or `Search` mode.
    files_empty_mode_text(theme: WorkbenchTheme) {
        width: Length::Share(1.0),
        padding: pad(4.0, 4.0, 6.0, 6.0),
        font: Font::Sans,
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        text_flow: Flow::Wraps,
    }
    /// Horizontal wrapper holding one collapsible `Files` tree row beside an optional quiet 1px hairline `Run`/`Open` button.
    file_tree_row_shell {
        width: Length::Share(1.0),
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    /// Wrapper column for grouped project search rows (each item renders either a file header or match row).
    project_search_row_wrap {
        width: Length::Share(1.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
}

aethereal_ui::subview! { FilesPane for Desk, ui,
    Column {
        style: files_drawer_pane(self.queue_pane_width_pixels()),
        Column {
            name: files_empty_project_card,
            show: self.files_project_is_empty(),
            style: files_sticky_header {
                padding: Edges {
                    left: Space::Pixels(12.0),
                    right: Space::Pixels(12.0),
                    top: Space::Pixels(14.0),
                    bottom: Space::Pixels(14.0),
                },
            },
            Column { style: swarm_section_card(self.theme),
                Text { style: swarm_body_text(self.theme), "{self.files_empty_title()}" }
                Text {
                    style: swarm_muted_text(self.theme),
                    "Send a prompt in Chat to generate your project's files and branch."
                }
                Row { style: swarm_wrap_row,
                    Button {
                        name: files_empty_open_chat_btn,
                        style: swarm_action_btn(self.theme, true) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.select_drawer_chat(),
                        Text { style: swarm_action_btn_text(self.theme, true), "Open Chat" }
                    }
                }
            }
        }
        Column {
            show: !self.files_project_is_empty(),
            style: files_sticky_header,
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
                Tooltip { side: Side::Below, delay: self.tip_delay(),
                    Button {
                        name: git_configure_btn,
                        style: git_action_btn(self.theme, true) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.toggle_git_remote_editor(),
                        Row { style: files_git_gear_row,
                            Text { style: git_action_btn_text(self.theme, true), "Git" }
                            Svg { ..,
                                style: tiny_glyph_slot(self.chevron_colour()),
                                source: self.icon(Icon::Settings),
                                fit: PictureFit::Contain,
                            }
                        }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "Configure Git remotes" }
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
            Column {
                name: files_mode_bar,
                style: files_mode_bar_wrap,
                SegmentedControl {
                    name: files_mode_segment,
                    palette: self.lattice_palette(),
                    options: self.files_mode_items(),
                    selected: self.files_mode_selected(),
                    disabled: false,
                    choose => self.select_files_panel_mode(),
                }
            }
            Row {
                show: self.is_files_mode_tree(),
                style: file_search_box(self.theme),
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
                        "Filter filenames…"
                    }
                }
                Button {
                    name: file_search_clear_btn,
                    show: !self.file_search_is_empty(),
                    style: queue_inline_x_btn {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.clear_file_search(),
                    Text { style: remove_x_text(self.theme), "×" }
                }
                Tooltip { side: Side::Below, delay: self.tip_delay(),
                    Button {
                        name: file_search_regex_btn,
                        style: file_search_regex_btn(self.theme, self.file_search_regex_enabled()) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.toggle_file_search_regex(),
                        Text { style: file_search_regex_label(self.theme, self.file_search_regex_enabled()), ".*" }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "Toggle regex filter" }
                    }
                }
            }
            Row {
                show: self.is_files_mode_search(),
                style: file_search_box(self.theme),
                Svg { ..,
                    style: tiny_glyph_slot(self.chevron_colour()),
                    source: self.icon(Icon::Search),
                    fit: PictureFit::Contain,
                }
                Stack { style: file_search_field_wrap,
                    TextInput {
                        name: project_search_input,
                        style: file_search_input(self.theme),
                        text: self.project_search_string(),
                        most_lines: 1,
                        enter: Enter::Submits,
                        change => self.typed_project_search(),
                        submit => self.run_project_search(),
                        blur: Raises::Nothing,
                    }
                    Text {
                        show: self.project_search_is_empty(),
                        style: file_search_placeholder(self.theme),
                        "Search across project…"
                    }
                }
                Button {
                    name: project_search_clear_btn,
                    show: !self.project_search_is_empty(),
                    style: queue_inline_x_btn {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.clear_project_search(),
                    Text { style: remove_x_text(self.theme), "×" }
                }
                Tooltip { side: Side::Below, delay: self.tip_delay(),
                    Button {
                        name: project_search_regex_btn,
                        style: file_search_regex_btn(self.theme, self.project_search_regex_enabled()) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.toggle_project_search_regex(),
                        Text { style: file_search_regex_label(self.theme, self.project_search_regex_enabled()), ".*" }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "Toggle regex search" }
                    }
                }
            }
            Row {
                show: self.is_files_mode_tree(),
                style: files_mode_status_row,
                Text { style: queue_section_label(self.theme), "{self.file_status_label()}" }
            }
            Row {
                show: self.is_files_mode_search(),
                style: files_mode_status_row,
                Text {
                    name: project_search_status_label,
                    style: file_search_error_text(self.theme),
                    "{self.project_search_status_label()}"
                }
            }
            Row {
                show: self.is_files_mode_changed(),
                style: files_mode_status_row,
                Text { style: queue_section_label(self.theme), "{self.file_diff_summary_label()}" }
            }
        }
        Column { show: !self.files_project_is_empty(), style: horizontal_rim(self.deck_rim()) }
        Scroll { ..,
            show: !self.files_project_is_empty(),
            style: files_body_scroll(self.theme, self.queue_pane_width_pixels()),
            Column {
                name: git_remote_section,
                show: self.show_git_remote_section(),
                style: files_git_sync_section,
                Row { style: files_git_sync_row,
                    Text {
                        style: git_remote_target_text(self.theme, true) {
                            grow: 1.0,
                            shrink: 1.0,
                            min_width: Length::Pixels(0.0),
                        },
                        "{self.git_target_label()}"
                    }
                    Button {
                        name: git_pull_btn,
                        disabled: !self.git_can_sync(),
                        style: git_action_btn(self.theme, self.git_can_sync()) {
                            hover_background: self.git_sync_hover_bg(),
                            press_background: self.git_sync_press_bg(),
                        },
                        click => self.trigger_git_pull(),
                        Text { style: git_action_btn_text(self.theme, self.git_can_sync()), "{self.git_pull_label()}" }
                    }
                    Button {
                        name: git_push_btn,
                        disabled: !self.git_can_sync(),
                        style: git_action_btn(self.theme, self.git_can_sync()) {
                            hover_background: self.git_sync_hover_bg(),
                            press_background: self.git_sync_press_bg(),
                        },
                        click => self.trigger_git_push(),
                        Text { style: git_action_btn_text(self.theme, self.git_can_sync()), "{self.git_push_label()}" }
                    }
                }
                InlineAlert {
                    name: git_error_alert,
                    show: self.git_has_error(),
                    palette: self.lattice_palette(),
                    tone: AlertTone::Error,
                    title: self.git_error_title(),
                    detail: self.git_error_detail(),
                    dismissible: true,
                    dismiss => self.dismiss_git_error(),
                }
            }
            Column { show: self.show_git_remote_section(), style: horizontal_rim(self.deck_rim()) }
            Column {
                name: files_links_section,
                show: self.is_files_mode_tree() && self.has_file_branch_links(),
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
                            style: file_link_action_btn(self.theme) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.sync_file_link(link.index),
                            Text { style: file_link_action_text(self.theme), "Update" }
                        }
                        Button {
                            style: file_link_action_btn(self.theme) {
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
                show: self.is_files_mode_tree(),
                style: queue_list,
                items: self.file_tree_rows() as entry key entry.index,
                Row { style: file_tree_row_shell,
                    Button {
                        style: file_entry_btn(self.theme, entry.active) {
                            width: Length::Auto,
                            grow: 1.0,
                            shrink: 1.0,
                            min_width: Length::Pixels(0.0),
                            padding: Edges {
                                left: Space::Pixels(entry.indent_pixels),
                                right: Space::Pixels(6.0),
                                top: Space::Pixels(0.0),
                                bottom: Space::Pixels(0.0),
                            },
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.file_tree_row_clicked(entry.index),
                        Row { style: file_entry_row { gap: gap(5.0, 0.0) },
                            Svg { ..,
                                show: entry.is_dir && !entry.expanded,
                                style: tree_chevron_slot(self.chevron_colour()),
                                source: self.icon(Icon::ChevronRight),
                                fit: PictureFit::Contain,
                            }
                            Svg { ..,
                                show: entry.is_dir && entry.expanded,
                                style: tree_chevron_slot(self.chevron_colour()),
                                source: self.icon(Icon::ChevronDown),
                                fit: PictureFit::Contain,
                            }
                            Column { show: entry.show_file_spacer, style: tree_file_chevron_spacer }
                            Svg { ..,
                                style: compact_glyph_slot(entry.icon_colour),
                                source: entry.icon,
                                fit: PictureFit::Contain,
                            }
                            Text { style: file_entry_name(self.theme, entry.is_dir), text: entry.label }
                        }
                    }
                    Button {
                        show: entry.show_inline_action,
                        style: file_link_action_btn(self.theme) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.file_tree_row_action_clicked(entry.index),
                        Text { style: file_link_action_text(self.theme), text: entry.inline_action_label }
                    }
                }
            }
            Column {
                name: project_search_results_list,
                show: self.is_files_mode_search() && self.project_search_has_results(),
                style: queue_list,
                items: self.project_search_result_rows() as item key item.key,
                Column { style: project_search_row_wrap,
                    Button {
                        show: item.is_file_header,
                        style: file_entry_btn(self.theme, false) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.select_project_search_row(item.key),
                        Row { style: file_entry_row,
                            Svg { ..,
                                style: compact_glyph_slot(item.icon_colour),
                                source: item.icon,
                                fit: PictureFit::Contain,
                            }
                            Text { style: file_entry_name(self.theme, true), text: item.file_label }
                            Text { style: queue_section_label(self.theme), text: item.match_count_label }
                        }
                    }
                    Button {
                        show: !item.is_file_header,
                        style: file_search_match_btn(self.theme, item.active) {
                            padding: Edges {
                                left: Space::Pixels(20.0),
                                right: Space::Pixels(6.0),
                                top: Space::Pixels(3.0),
                                bottom: Space::Pixels(3.0),
                            },
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.select_project_search_row(item.key),
                        Row { style: file_search_match_row,
                            Text { style: file_search_match_line_badge(self.theme, item.active), text: item.line_label }
                            Text { style: file_search_match_snippet(self.theme, item.active), text: item.snippet }
                        }
                    }
                }
            }
            Column {
                name: files_diff_section,
                show: self.is_files_mode_changed(),
                style: files_links_section,
                Text {
                    show: self.show_changed_empty_note(),
                    style: files_empty_mode_text(self.theme),
                    "{self.changed_empty_note()}"
                }
                Column {
                    name: files_diff_list,
                    show: !self.show_changed_empty_note(),
                    style: queue_list,
                    items: self.file_diff_entries() as diff_entry key diff_entry.key,
                    Button {
                        style: file_entry_btn(self.theme, false) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.open_file_diff_entry(diff_entry.key),
                        Row { style: file_diff_entry_row,
                            Column { style: swarm_pill(self.theme, diff_entry.tone),
                                Text { style: swarm_pill_text(self.theme, diff_entry.tone), text: diff_entry.badge }
                            }
                            Text { style: file_entry_name(self.theme, false), text: diff_entry.path }
                            Column { style: spacer }
                            Text { style: queue_section_label(self.theme), text: diff_entry.stats_label }
                        }
                    }
                }
            }
        }
    }
}

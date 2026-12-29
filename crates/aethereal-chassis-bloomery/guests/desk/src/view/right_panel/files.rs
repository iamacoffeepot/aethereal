//! Right panel Files tab subview: branch selector, search box, breadcrumbs, and file tree list.

use crate::Desk;
use crate::styles::{
    agent_dropdown_label, agent_dropdown_row, compact_glyph_slot, dropdown_caption, dropdown_list, file_branch_btn,
    file_branch_label, file_branch_panel, file_branch_row, file_breadcrumb_row, file_breadcrumb_text,
    file_diff_entry_row, file_diff_toggle_btn, file_diff_toggle_text, file_entry_btn, file_entry_name, file_entry_row,
    file_header_controls_row, file_link_action_btn, file_link_action_text, file_link_info, file_link_meta_text,
    file_link_path_text, file_link_row, file_link_toggle_text, file_reload_btn, file_search_box,
    file_search_error_text, file_search_field_wrap, file_search_input, file_search_match_btn,
    file_search_match_line_badge, file_search_match_row, file_search_match_snippet, file_search_matches_header,
    file_search_matches_section, file_search_nav_btn, file_search_nav_text, file_search_placeholder,
    file_search_regex_btn, file_search_regex_label, files_body_scroll, files_drawer_pane, files_links_list,
    files_links_section, files_sticky_header, git_action_btn, git_action_btn_text, git_action_row, git_config_form,
    git_field_group, git_field_input, git_field_label, git_form_footer_row, git_policy_badge, git_policy_badge_text,
    git_policy_segment_wrap, git_remote_header_row, git_remote_section, git_remote_status_text, git_remote_summary,
    git_remote_target_text, horizontal_rim, project_row_inner, queue_inline_x_btn, queue_list, queue_section_label,
    remove_x_text, spacer, swarm_action_btn, swarm_action_btn_text, swarm_body_text, swarm_muted_text, swarm_pill,
    swarm_pill_text, swarm_section_card, swarm_wrap_row, tiny_glyph_slot, tip_box, tip_text, tool_chevron,
};
use aethereal_lattice::controls::{AlertTone, InlineAlert, SegmentedControl};
use aethereal_lattice::icons::Icon;
use aethereal_ui::prelude::*;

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
                Button {
                    name: file_diff_vs_main_btn,
                    disabled: !self.file_can_diff_vs_main(),
                    style: file_diff_toggle_btn(self.theme, self.file_diff_vs_main_active(), self.file_can_diff_vs_main()) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.toggle_file_diff_vs_main(),
                    Text {
                        style: file_diff_toggle_text(self.theme, self.file_diff_vs_main_active(), self.file_can_diff_vs_main()),
                        "Diff vs. main"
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
                        Text { style: tip_text(self.theme), "Toggle regex search" }
                    }
                }
            }
            Row { style: file_breadcrumb_row(self.theme),
                Text { style: file_breadcrumb_text(self.theme), "{self.file_breadcrumb_label()}" }
                Text { style: queue_section_label(self.theme), "{self.file_status_label()}" }
            }
        }
        Column { show: !self.files_project_is_empty(), style: horizontal_rim(self.deck_rim()) }
        Scroll { ..,
            show: !self.files_project_is_empty(),
            style: files_body_scroll(self.theme, self.queue_pane_width_pixels()),
            Column {
                name: git_remote_section,
                show: self.show_git_remote_section(),
                style: git_remote_section,
                Row { style: git_remote_header_row,
                    Text { show: self.show_git_remote_details(), style: queue_section_label(self.theme), "GIT REMOTE" }
                    Text { show: !self.show_git_remote_details(), style: git_remote_target_text(self.theme, false), "Git remote: None" }
                    Column {
                        name: git_policy_badge,
                        show: self.git_is_configured(),
                        style: git_policy_badge(self.theme),
                        Text { style: git_policy_badge_text(self.theme), "{self.git_policy_badge_label()}" }
                    }
                    Column { style: spacer }
                    Button {
                        name: git_configure_btn,
                        style: git_action_btn(self.theme, true) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.toggle_git_config(),
                        Text { style: git_action_btn_text(self.theme, true), "{self.git_configure_toggle_label()}" }
                    }
                }
                Column { show: self.show_git_remote_details(), style: git_remote_summary,
                    Text { style: git_remote_target_text(self.theme, self.git_is_configured()), "{self.git_target_label()}" }
                    Text {
                        show: self.git_is_configured(),
                        style: git_remote_status_text(self.theme),
                        "{self.git_status_label()}"
                    }
                }
                Row { show: self.show_git_remote_details(), style: git_action_row,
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
                    Button {
                        name: git_remove_btn,
                        disabled: !self.git_can_remove(),
                        style: git_action_btn(self.theme, self.git_can_remove()) {
                            hover_background: self.git_sync_hover_bg(),
                            press_background: self.git_sync_press_bg(),
                        },
                        click => self.trigger_git_remove(),
                        Text { style: git_action_btn_text(self.theme, self.git_can_remove()), "Remove" }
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
                Column {
                    name: git_config_form,
                    show: self.git_config_open(),
                    style: git_config_form(self.theme),
                    Column { style: git_field_group,
                        Text { style: git_field_label(self.theme), "REMOTE URL" }
                        TextInput { ..,
                            name: git_url_input,
                            style: git_field_input(self.theme),
                            text: self.git_url_draft(),
                            placeholder: "https://github.com/owner/repo.git",
                            most_lines: 1,
                            enter: Enter::Submits,
                            change => self.typed_git_url(),
                            submit => self.save_git_config(),
                        }
                    }
                    Column { style: git_field_group,
                        Text { style: git_field_label(self.theme), "BRANCH" }
                        TextInput { ..,
                            name: git_branch_input,
                            style: git_field_input(self.theme),
                            text: self.git_branch_draft(),
                            placeholder: "main",
                            most_lines: 1,
                            enter: Enter::Submits,
                            change => self.typed_git_branch(),
                            submit => self.save_git_config(),
                        }
                    }
                    Column { style: git_field_group,
                        Text { style: git_field_label(self.theme), "SECRET NAME" }
                        TextInput { ..,
                            name: git_secret_input,
                            style: git_field_input(self.theme),
                            text: self.git_secret_draft(),
                            placeholder: "git/github (optional)",
                            most_lines: 1,
                            enter: Enter::Submits,
                            change => self.typed_git_secret(),
                            submit => self.save_git_config(),
                        }
                    }
                    Column { style: git_field_group,
                        Text { style: git_field_label(self.theme), "AUTHOR NAME" }
                        TextInput { ..,
                            name: git_author_name_input,
                            style: git_field_input(self.theme),
                            text: self.git_author_name_draft(),
                            placeholder: "Ada Lovelace",
                            most_lines: 1,
                            enter: Enter::Submits,
                            change => self.typed_git_author_name(),
                            submit => self.save_git_config(),
                        }
                    }
                    Column { style: git_field_group,
                        Text { style: git_field_label(self.theme), "AUTHOR EMAIL" }
                        TextInput { ..,
                            name: git_author_email_input,
                            style: git_field_input(self.theme),
                            text: self.git_author_email_draft(),
                            placeholder: "ada@example.com",
                            most_lines: 1,
                            enter: Enter::Submits,
                            change => self.typed_git_author_email(),
                            submit => self.save_git_config(),
                        }
                    }
                    Column { style: git_field_group,
                        Text { style: git_field_label(self.theme), "LINK POLICY" }
                        Column { style: git_policy_segment_wrap,
                            SegmentedControl {
                                name: git_link_policy_segment,
                                palette: self.lattice_palette(),
                                options: self.git_link_policy_items(),
                                selected: self.git_link_policy_selected(),
                                disabled: false,
                                choose => self.select_git_link_policy(),
                            }
                        }
                    }
                    Row { style: git_form_footer_row,
                        Button {
                            name: git_save_btn,
                            style: git_action_btn(self.theme, true) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.save_git_config(),
                            Text { style: git_action_btn_text(self.theme, true), "Save" }
                        }
                        Button {
                            name: git_cancel_btn,
                            style: git_action_btn(self.theme, true) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.close_git_config(),
                            Text { style: git_action_btn_text(self.theme, true), "Cancel" }
                        }
                    }
                }
            }
            Column { show: self.show_git_remote_section(), style: horizontal_rim(self.deck_rim()) }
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
                name: files_diff_section,
                show: self.file_diff_vs_main_active(),
                style: files_links_section,
                Text { style: queue_section_label(self.theme), "{self.file_diff_summary_label()}" }
                Column {
                    name: files_diff_list,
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
            Column {
                name: files_matches_section,
                show: self.show_file_search_matches_section(),
                style: file_search_matches_section,
                Row { style: file_search_matches_header,
                    Text {
                        name: file_search_matches_heading,
                        style: queue_section_label(self.theme),
                        "{self.file_search_matches_heading()}"
                    }
                    Column { style: spacer }
                    Tooltip { side: Side::Below, delay: self.tip_delay(),
                        Button {
                            name: file_search_prev_btn,
                            disabled: !self.file_search_has_matches(),
                            style: file_search_nav_btn(self.theme, self.file_search_has_matches()) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.prev_file_search_match(),
                            Text { style: file_search_nav_text(self.theme, self.file_search_has_matches()), "↑" }
                        }
                        Column { style: tip_box(self.theme),
                            Text { style: tip_text(self.theme), "Previous match" }
                        }
                    }
                    Tooltip { side: Side::Below, delay: self.tip_delay(),
                        Button {
                            name: file_search_next_btn,
                            disabled: !self.file_search_has_matches(),
                            style: file_search_nav_btn(self.theme, self.file_search_has_matches()) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.next_file_search_match(),
                            Text { style: file_search_nav_text(self.theme, self.file_search_has_matches()), "↓" }
                        }
                        Column { style: tip_box(self.theme),
                            Text { style: tip_text(self.theme), "Next match" }
                        }
                    }
                }
                Text {
                    name: file_search_invalid_regex_label,
                    show: self.file_search_invalid_regex(),
                    style: file_search_error_text(self.theme),
                    "Invalid regex"
                }
                Column {
                    name: files_matches_list,
                    show: self.file_search_has_matches(),
                    style: queue_list,
                    items: self.file_search_match_items() as matched key matched.index,
                    Button {
                        style: file_search_match_btn(self.theme, matched.active) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.select_file_search_match(matched.index),
                        Row { style: file_search_match_row,
                            Text { style: file_search_match_line_badge(self.theme, matched.active), text: matched.line_label }
                            Text { style: file_search_match_snippet(self.theme, matched.active), text: matched.snippet }
                        }
                    }
                }
            }
            Column { show: self.show_file_search_matches_section(), style: horizontal_rim(self.deck_rim()) }
            Row {
                name: files_matching_header,
                show: self.show_files_matching_header(),
                style: file_search_matches_header,
                Text { style: queue_section_label(self.theme), "{self.files_matching_heading()}" }
            }
            Column {
                name: files_tree_list,
                show: !self.file_diff_vs_main_active(),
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

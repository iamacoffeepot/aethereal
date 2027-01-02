//! Declarative `aethereal-ui` view markup for [`HistoryPanel`](crate::HistoryPanel).

use crate::HistoryPanel;
use crate::styles::{
    agent_body_text, branch_pills_row, bucket_chip, changed_files_strip, commit_rail, commit_row, commit_summary_bar,
    commits_split, diff_body_text, diff_gutter_text, diff_line_row, diff_list, diff_pane, diff_scroll, file_badge_text,
    file_change_row, file_path_text, filter_pill_text, flex_spacer, hairline_btn, hairline_btn_text, hairline_h,
    hairline_v, header_title, history_agent_row_card, history_filter_pill, history_search_input,
    history_search_placeholder, history_search_wrap, history_toolbar_row, item_list, mono_meta, muted_meta,
    panel_header, panel_root, panel_scroll, row_line, row_title, status_dot, title_stack,
};
use aethereal_ui::prelude::*;

aethereal_ui::view! { HistoryPanel, ui,
    Column {
        name: history_panel_root,
        style: panel_root(self.theme()),
        Row {
            name: history_panel_header,
            style: panel_header(self.theme()),
            Column { style: title_stack,
                Text { style: header_title(self.theme()), "History" }
                Text { style: muted_meta(self.theme()), "{self.header_subtitle()}" }
            }
            Column { style: flex_spacer }
            Button {
                name: history_mode_commits_btn,
                style: history_filter_pill(self.theme(), self.is_commits_mode()),
                click => self.set_mode_commits(),
                Text { style: filter_pill_text(self.theme(), self.is_commits_mode()), "Commits" }
            }
            Button {
                name: history_mode_agents_btn,
                style: history_filter_pill(self.theme(), self.is_agents_mode()),
                click => self.set_mode_agents(),
                Text { style: filter_pill_text(self.theme(), self.is_agents_mode()), "Agents" }
            }
            Text {
                name: history_build_status,
                style: mono_meta(self.theme()),
                "{self.build_status_label()}"
            }
        }
        Column { style: hairline_h(self.theme()) }
        Column {
            name: history_commits_section,
            show: self.is_commits_mode(),
            style: commits_split,
            Row {
                name: history_branch_toolbar,
                style: history_toolbar_row(self.theme()),
                Text { style: mono_meta(self.theme()), "Branch:" }
                Row {
                    name: history_branch_list,
                    style: branch_pills_row,
                    items: self.branch_tab_items() as branch key branch.id,
                    Button {
                        style: history_filter_pill(self.theme(), branch.active),
                        click => self.select_branch_index(branch.id),
                        Text { style: filter_pill_text(self.theme(), branch.active), text: branch.label }
                    }
                }
                Column { style: flex_spacer }
                Text { style: mono_meta(self.theme()), "{self.commit_count_label()}" }
            }
            Column { style: hairline_h(self.theme()) }
            Row { style: commits_split,
                Column {
                    name: history_commit_rail,
                    style: commit_rail(self.theme()),
                    Scroll { ..,
                        name: history_commit_scroll,
                        style: panel_scroll,
                        Text {
                            show: self.commit_rows_empty(),
                            style: muted_meta(self.theme()),
                            "No commits loaded for this branch yet."
                        }
                        Column {
                            name: history_commit_list,
                            show: !self.commit_rows_empty(),
                            style: item_list,
                            items: self.commit_timeline_rows() as row key row.id,
                            Button {
                                style: commit_row(self.theme(), row.selected),
                                click => self.select_commit_index(row.id),
                                Row { style: row_line,
                                    Text { style: mono_meta(self.theme()), text: row.short_hash }
                                    Column { style: flex_spacer }
                                    Text { style: mono_meta(self.theme()), text: row.build_badge }
                                }
                                Text { style: row_title(self.theme()), text: row.subject }
                                Text { style: muted_meta(self.theme()), text: row.meta }
                            }
                        }
                    }
                }
                Column { style: hairline_v(self.theme()) }
                Column {
                    name: history_diff_pane,
                    style: diff_pane,
                    Column {
                        name: history_commit_summary,
                        style: commit_summary_bar(self.theme()),
                        Text { style: row_title(self.theme()), "{self.selected_commit_subject()}" }
                        Text { style: muted_meta(self.theme()), "{self.selected_commit_meta()}" }
                    }
                    Column { style: hairline_h(self.theme()) }
                    Column {
                        name: history_changed_files,
                        show: self.has_changed_files(),
                        style: changed_files_strip(self.theme()),
                        items: self.changed_file_rows() as file key file.id,
                        Button {
                            style: file_change_row(self.theme(), file.selected),
                            click => self.select_changed_file_index(file.id),
                            Row { style: row_line,
                                Text { style: file_badge_text(file.badge_colour), text: file.badge }
                                Text { style: file_path_text(self.theme()), text: file.path }
                            }
                        }
                    }
                    Column {
                        show: self.has_changed_files(),
                        style: hairline_h(self.theme()),
                    }
                    Scroll { ..,
                        name: history_diff_scroll,
                        style: diff_scroll,
                        Text {
                            show: self.diff_lines_empty(),
                            style: muted_meta(self.theme()),
                            "{self.diff_empty_label()}"
                        }
                        Column {
                            name: history_diff_list,
                            show: !self.diff_lines_empty(),
                            style: diff_list,
                            items: self.diff_line_rows() as line key line.id,
                            Row { style: diff_line_row(self.theme(), line.kind),
                                Text { style: diff_gutter_text(self.theme()), text: line.gutter }
                                Text { style: diff_body_text(self.theme(), line.kind), text: line.body }
                            }
                        }
                    }
                }
            }
        }
        Column {
            name: history_agents_section,
            show: self.is_agents_mode(),
            style: commits_split,
            Row { style: history_toolbar_row(self.theme()),
                Button {
                    name: history_filter_all_btn,
                    style: history_filter_pill(self.theme(), self.agent_filter_is_all()),
                    click => self.set_agent_filter_all(),
                    Text { style: filter_pill_text(self.theme(), self.agent_filter_is_all()), "All" }
                }
                Button {
                    name: history_filter_recent_btn,
                    style: history_filter_pill(self.theme(), self.agent_filter_is_recent()),
                    click => self.set_agent_filter_recent(),
                    Text { style: filter_pill_text(self.theme(), self.agent_filter_is_recent()), "Recent" }
                }
                Button {
                    name: history_filter_archived_btn,
                    style: history_filter_pill(self.theme(), self.agent_filter_is_archived()),
                    click => self.set_agent_filter_archived(),
                    Text { style: filter_pill_text(self.theme(), self.agent_filter_is_archived()), "Archived" }
                }
                Column { style: flex_spacer }
                Stack { style: history_search_wrap,
                    TextInput {
                        name: history_search_input,
                        style: history_search_input(self.theme()),
                        text: self.agent_search_string(),
                        most_lines: 1,
                        enter: Enter::Submits,
                        change => self.typed_agent_search(),
                        submit: Raises::Nothing,
                        blur: Raises::Nothing,
                    }
                    Text {
                        show: self.agent_search_is_empty(),
                        style: history_search_placeholder(self.theme()),
                        "Search agents, branches…"
                    }
                }
            }
            Column { style: hairline_h(self.theme()) }
            Scroll { ..,
                name: history_agents_scroll,
                style: panel_scroll,
                Text {
                    show: self.agent_rows_empty(),
                    style: muted_meta(self.theme()),
                    "{self.agent_empty_label()}"
                }
                Column {
                    name: history_agents_list,
                    show: !self.agent_rows_empty(),
                    style: item_list,
                    items: self.history_agent_rows() as item key item.id,
                    Column { style: history_agent_row_card(self.theme()),
                        Row { style: row_line,
                            Column { style: status_dot(item.dot_colour) }
                            Text { style: row_title(self.theme()), text: item.title }
                            Column { style: bucket_chip(self.theme()),
                                Text { style: mono_meta(self.theme()), text: item.bucket_label }
                            }
                            Column { style: flex_spacer }
                            Button {
                                style: hairline_btn(self.theme()),
                                click => self.open_history_agent(item.id),
                                Text { style: hairline_btn_text(self.theme()), "Open" }
                            }
                            Button {
                                show: !item.archived,
                                style: hairline_btn(self.theme()),
                                click => self.archive_history_agent(item.id),
                                Text { style: hairline_btn_text(self.theme()), "Archive" }
                            }
                            Button {
                                style: hairline_btn(self.theme()),
                                click => self.delete_history_agent(item.id),
                                Text { style: hairline_btn_text(self.theme()), "Delete" }
                            }
                        }
                        Text { style: muted_meta(self.theme()), text: item.meta }
                        Text { style: mono_meta(self.theme()), text: item.branch }
                        Text { style: agent_body_text(self.theme()), text: item.detail }
                    }
                }
            }
        }
    }
}

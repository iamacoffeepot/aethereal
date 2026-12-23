//! Full-stage agent history browser subview.

use crate::Desk;
use crate::events::__DeskEventArgs;
use crate::styles::{
    agent_dropdown_label, agent_dropdown_meta, agent_meta_chip, agent_meta_chip_text, agent_stage_header,
    agent_stage_scroll, agent_stage_shell, agent_timeline_body, archived_restore_btn, archived_restore_text,
    dropdown_list, history_agent_row_card, history_filter_pill, history_search_input, history_search_placeholder,
    history_search_wrap, history_toolbar_row, horizontal_rim, prefs_option_text, project_row_inner, queue_row_stack,
    review_title, spacer, status_dot,
};
use aethereal_ui::prelude::*;

aethereal_ui::subview! { HistoryStage for Desk, ui,
    Column {
        name: history_stage_surface,
        style: agent_stage_shell(
            self.theme,
            self.stage_well_left_pixels(),
            self.stage_well_width_pixels(),
            self.stage_well_overlay_height_pixels(),
        ),
        Row { style: agent_stage_header(self.theme),
            Column { style: queue_row_stack,
                Text { style: review_title(self.theme), "Agent History" }
                Text { style: agent_dropdown_meta(self.theme), "Past and archived agents · transcripts are read-only" }
            }
        }
        Column { style: horizontal_rim(self.header_rim()) }
        Row { style: history_toolbar_row(self.theme),
            Button {
                name: history_filter_all_btn,
                style: history_filter_pill(self.theme, self.history_filter_is_all()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                click => self.set_history_filter_all(),
                Text { style: prefs_option_text(self.theme, self.history_filter_is_all()), "All" }
            }
            Button {
                name: history_filter_recent_btn,
                style: history_filter_pill(self.theme, self.history_filter_is_recent()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                click => self.set_history_filter_recent(),
                Text { style: prefs_option_text(self.theme, self.history_filter_is_recent()), "Recent" }
            }
            Button {
                name: history_filter_archived_btn,
                style: history_filter_pill(self.theme, self.history_filter_is_archived()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                click => self.set_history_filter_archived(),
                Text { style: prefs_option_text(self.theme, self.history_filter_is_archived()), "Archived" }
            }
            Column { style: spacer }
            Stack { style: history_search_wrap(),
                TextInput {
                    name: history_search_input,
                    style: history_search_input(self.theme),
                    text: self.history_search_string(),
                    most_lines: 1,
                    enter: Enter::Submits,
                    change => self.typed_history_search(),
                    submit: Raises::Nothing,
                    blur: Raises::Nothing,
                }
                Text {
                    show: self.history_search_is_empty(),
                    style: history_search_placeholder(self.theme),
                    "Search agents, branches…"
                }
            }
        }
        Column { style: horizontal_rim(self.header_rim()) }
        Scroll { ..,
            name: history_stage_scroll,
            style: agent_stage_scroll,
            Text {
                show: self.show_history_empty_state(),
                style: agent_dropdown_meta(self.theme),
                "{self.history_empty_label()}"
            }
            Column {
                name: history_stage_list,
                show: self.has_history_stage_items(),
                style: dropdown_list,
                items: self.history_stage_items() as item key item.id,
                Column { style: history_agent_row_card(self.theme),
                    Row { style: project_row_inner,
                        Column { style: status_dot(item.dot_colour) }
                        Text { style: agent_dropdown_label(self.theme, false), text: item.title }
                        Column { style: agent_meta_chip(self.theme, false),
                            Text { style: agent_meta_chip_text(self.theme, false), text: item.bucket_label }
                        }
                        Column { style: spacer }
                        Button {
                            style: archived_restore_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                            click => self.restore_agent_clicked(item.id),
                            Text { style: archived_restore_text(self.theme), "Open" }
                        }
                        Button {
                            show: !item.archived,
                            style: archived_restore_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                            click => self.archive_history_agent_clicked(item.id),
                            Text { style: archived_restore_text(self.theme), "Archive" }
                        }
                        Button {
                            style: archived_restore_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                            click => self.delete_history_agent_clicked(item.id),
                            Text { style: archived_restore_text(self.theme), "Delete" }
                        }
                    }
                    Text { style: agent_dropdown_meta(self.theme), text: item.meta }
                    Text { style: agent_dropdown_meta(self.theme), text: item.branch }
                    Text { style: agent_timeline_body(self.theme), text: item.detail }
                }
            }
        }
    }
}

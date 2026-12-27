//! Collapsible left Projects Sidebar subview: active projects, subtabs, New Project/Import popout, and archived footer.

use crate::Desk;
use crate::canvas::ResizeHandle;
use crate::styles::{
    agent_dropdown_label, agent_dropdown_meta, agent_dropdown_panel, agent_dropdown_row, agent_notice_action_btn,
    agent_rename_bar, agent_rename_input, archived_project_row, archived_project_title, archived_restore_btn,
    archived_restore_text, full_width_popup, horizontal_rim, project_action_btn, project_chevron_btn, project_group,
    project_meta_text, project_row_content, project_row_inner, project_row_shell, project_select_btn,
    project_subtab_btn, project_subtab_guide, project_subtab_text, project_subtabs_col, project_subtabs_wrap,
    project_swarm_badge, project_swarm_badge_text, project_title_text, projects_archived_footer,
    projects_archived_label, projects_archived_list, projects_archived_toggle, projects_new_btn,
    projects_new_menu_caption, projects_new_text, projects_sidebar_body, projects_sidebar_header,
    projects_sidebar_list, projects_sidebar_scroll, projects_sidebar_shell, queue_inline_x_btn, rail_resize_handle,
    remove_x_text, spacer, status_dot, tiny_glyph_slot, tip_box, tip_text,
};
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;

aethereal_ui::subview! { ProjectsSidebar for Desk, ui,
    Row {
        name: projects_sidebar,
        style: projects_sidebar_shell(self.theme, self.projects_sidebar_width_pixels()),
        Column { style: projects_sidebar_body,
            Row { style: projects_sidebar_header,
                Popup { ..,
                    name: projects_new_btn,
                    side: Side::Below,
                    inside: Inside::Closes,
                    style: projects_new_btn(self.projects_sidebar_width_pixels()) {
                        hover_background: self.projects_new_hover_bg(),
                        press_background: self.projects_new_press_bg(),
                    },
                    Row { style: project_row_inner,
                        Text { style: projects_new_text(self.theme), "+ New Project" }
                    }
                    Column {
                        style: agent_dropdown_panel(self.theme),
                        Button {
                            name: projects_new_blank_btn,
                            style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                            click => self.create_blank_stage(),
                            Text { style: agent_dropdown_label(self.theme, false), "New blank project" }
                        }
                        Button {
                            name: projects_import_bloom_btn,
                            style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                            click => self.open_import_bloom_modal(),
                            Text { style: agent_dropdown_label(self.theme, false), "Import .bloom..." }
                        }
                        Text { style: projects_new_menu_caption(self.theme), "or drop a .bloom file onto window" }
                    }
                }
            }
            Column { style: horizontal_rim(self.header_rim()) }
            Row {
                name: project_rename_bar,
                show: self.is_renaming_project(),
                style: agent_rename_bar(self.theme),
                TextInput {
                    name: project_rename_input,
                    style: agent_rename_input(self.theme),
                    text: self.project_rename_draft(),
                    most_lines: 1,
                    enter: Enter::Submits,
                    change => self.typed_project_rename(),
                    submit => self.submit_project_rename(),
                    blur: Raises::Nothing,
                }
                Button {
                    style: agent_notice_action_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                    click => self.submit_project_rename(),
                    Text { style: agent_dropdown_label(self.theme, true), "Save" }
                }
                Button {
                    style: queue_inline_x_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                    click => self.cancel_project_rename(),
                    Text { style: remove_x_text(self.theme), "×" }
                }
            }
            Scroll { ..,
                style: projects_sidebar_scroll(self.theme),
                Column {
                    name: projects_sidebar_list,
                    style: projects_sidebar_list,
                    items: self.active_project_items() as project key project.index,
                    Column { style: project_group,
                        Popup { ..,
                            trigger: Trigger::Secondary,
                            side: Side::Below,
                            inside: Inside::Closes,
                            style: full_width_popup,
                            Button {
                                style: project_row_shell(self.theme, project.active) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.select_stage_by_index(project.index),
                                Row { style: project_row_content,
                                    Button {
                                        style: project_chevron_btn {
                                            hover_background: Colour::CLEAR,
                                            press_background: self.sidebar_press_bg(),
                                        },
                                        click => self.toggle_project_expanded(project.index),
                                        Svg { ..,
                                            style: tiny_glyph_slot(self.chevron_colour()),
                                            source: self.fold_chevron(project.expanded),
                                            fit: PictureFit::Contain,
                                        }
                                    }
                                    Row { style: project_select_btn,
                                        Row { style: project_row_inner,
                                            Column { style: status_dot(project.dot_colour) }
                                            Text { style: project_title_text(self.theme, project.active), text: project.title }
                                            Column { style: spacer }
                                            Column { show: project.has_swarm_badge, style: project_swarm_badge(self.theme),
                                                Text { style: project_swarm_badge_text(self.theme), text: project.swarm_badge }
                                            }
                                            Text { show: project.has_meta, style: project_meta_text(self.theme), text: project.meta }
                                        }
                                    }
                                    Tooltip { show: project.can_archive, side: Side::Above, delay: self.tip_delay(),
                                        Button {
                                            style: project_action_btn {
                                                hover_background: Colour::CLEAR,
                                                press_background: self.sidebar_press_bg(),
                                            },
                                            click => self.archive_project(project.index),
                                            Svg { ..,
                                                style: tiny_glyph_slot(self.muted_chevron_colour()),
                                                source: self.archive_icon(),
                                                fit: PictureFit::Contain,
                                            }
                                        }
                                        Column { style: tip_box(self.theme),
                                            Text { style: tip_text(self.theme), "Archive project" }
                                        }
                                    }
                                }
                            }
                            Column {
                                style: agent_dropdown_panel(self.theme),
                                Button {
                                    style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                    click => self.project_ctx_new_agent(project.index),
                                    Text { style: agent_dropdown_label(self.theme, false), "New agent tab" }
                                }
                                Button {
                                    style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                    click => self.project_ctx_open_files(project.index),
                                    Text { style: agent_dropdown_label(self.theme, false), "Open Files" }
                                }
                                Button {
                                    show: project.can_archive,
                                    style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                    click => self.start_project_rename(project.index),
                                    Text { style: agent_dropdown_label(self.theme, false), "Rename project" }
                                }
                                Button {
                                    style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                    click => self.project_ctx_open_queue(project.index),
                                    Text { style: agent_dropdown_label(self.theme, false), "Open Queue" }
                                }
                                Button {
                                    style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                    click => self.project_ctx_open_export(project.index),
                                    Text { style: agent_dropdown_label(self.theme, false), "Export..." }
                                }
                                Button {
                                    show: project.can_archive,
                                    style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                    click => self.archive_project(project.index),
                                    Text { style: agent_dropdown_label(self.theme, false), "Archive project" }
                                }
                            }
                        }
                        Row { show: project.expanded, style: project_subtabs_wrap,
                            Column { style: project_subtab_guide(self.theme) }
                            Column { style: project_subtabs_col,
                                Column {
                                    style: project_subtabs_col,
                                    items: project.subtabs as sub key sub.key,
                                    Button {
                                        style: project_subtab_btn(self.theme, sub.active) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                        click => self.select_project_subtab(sub.key),
                                        Text { style: project_subtab_text(self.theme, sub.active), text: sub.label }
                                    }
                                }
                                Column {
                                    style: project_subtabs_col,
                                    items: project.agents as agent key agent.id,
                                    Popup { ..,
                                        trigger: Trigger::Secondary,
                                        side: Side::Below,
                                        inside: Inside::Closes,
                                        style: full_width_popup,
                                        Button {
                                            style: project_subtab_btn(self.theme, agent.active) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                            click => self.select_agent(agent.id),
                                            Row { style: project_row_inner,
                                                Column { style: status_dot(agent.dot_colour) }
                                                Text { style: project_subtab_text(self.theme, agent.active), text: agent.title }
                                                Column { style: spacer }
                                                Text { show: agent.has_meta, style: agent_dropdown_meta(self.theme), text: agent.meta }
                                            }
                                        }
                                        Column {
                                            style: agent_dropdown_panel(self.theme),
                                            Button {
                                                style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                click => self.rename_agent_tab(agent.id),
                                                Text { style: agent_dropdown_label(self.theme, false), "Rename chat" }
                                            }
                                            Button {
                                                style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                click => self.compact_agent_tab(agent.id),
                                                Text { style: agent_dropdown_label(self.theme, false), "Compact context" }
                                            }
                                            Button {
                                                style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                click => self.close_agent_tab_clicked(agent.id),
                                                Text { style: agent_dropdown_label(self.theme, false), "Hibernate & close tab" }
                                            }
                                            Button {
                                                style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                click => self.toggle_archive_agent_tab(agent.id),
                                                Text { style: agent_dropdown_label(self.theme, false), "Archive chat" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Column { style: horizontal_rim(self.header_rim()) }
            Column { style: projects_archived_footer,
                Button {
                    name: projects_archived_toggle,
                    style: projects_archived_toggle { hover_background: self.archived_toggle_hover_bg(), press_background: self.archived_toggle_press_bg() },
                    click => self.toggle_archived_section(),
                    Row { style: project_row_inner,
                        Svg { ..,
                            style: tiny_glyph_slot(self.archived_toggle_icon_colour()),
                            source: self.archived_toggle_icon(),
                            fit: PictureFit::Contain,
                        }
                        Text {
                            style: projects_archived_label(self.theme, self.has_archived_projects()),
                            "{self.archived_toggle_label()}"
                        }
                    }
                }
                Scroll { ..,
                    name: projects_archived_list,
                    show: self.show_archived_projects(),
                    style: projects_archived_list,
                    items: self.archived_project_items() as archived key archived.index,
                    Popup { ..,
                        trigger: Trigger::Secondary,
                        side: Side::Below,
                        inside: Inside::Closes,
                        style: full_width_popup,
                        Row { style: archived_project_row(self.theme),
                            Text { style: archived_project_title(self.theme), text: archived.title }
                            Column { style: spacer }
                            Button {
                                style: archived_restore_btn(self.theme),
                                click => self.restore_archived_project(archived.index),
                                Text { style: archived_restore_text(self.theme), "Restore" }
                            }
                            Tooltip { side: Side::Above, delay: self.tip_delay(),
                                Button {
                                    style: queue_inline_x_btn {
                                        hover_background: self.close_hover_bg(),
                                        press_background: self.close_press_bg(),
                                    },
                                    click => self.soft_delete_archived_project(archived.index),
                                    Text { style: remove_x_text(self.theme), "×" }
                                }
                                Column { style: tip_box(self.theme),
                                    Text { style: tip_text(self.theme), "Remove archived project (recoverable via /restore-project)" }
                                }
                            }
                        }
                        Column {
                            style: agent_dropdown_panel(self.theme),
                            Button {
                                style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.restore_archived_project(archived.index),
                                Text { style: agent_dropdown_label(self.theme, false), "Restore project" }
                            }
                            Button {
                                style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.soft_delete_archived_project(archived.index),
                                Text { style: agent_dropdown_label(self.theme, false), "Remove archived project" }
                            }
                        }
                    }
                }
            }
        }
        ResizeHandle {
            name: projects_sidebar_resize,
            style: rail_resize_handle,
            colour: self.resize_handle_colour(),
            hover_colour: self.resize_handle_hover_colour(),
            action => self.on_projects_sidebar_resize(),
        }
    }
}

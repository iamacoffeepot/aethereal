//! Collapsible left Projects Sidebar subview: quiet 34px `Projects` header with `+`, unified `General` +
//! user Projects tree holding Stages and nested Agents, scoped `+` (`Agent | Stage`) creation popover,
//! collapsed attention bubbling, inline rename, context menus, and quiet searchable `Archive` footer (ADR-0007).

use crate::Desk;
use crate::canvas::ResizeHandle;
use crate::styles::{
    agent_dropdown_label, agent_dropdown_panel, agent_dropdown_row, agent_notice_action_btn, agent_notice_action_text,
    agent_rename_bar, agent_rename_input, archive_confirm_delete_btn, archive_confirm_delete_text,
    archive_search_input, archive_undo_toast_label, archive_undo_toast_row, archived_project_row,
    archived_project_title, archived_restore_btn, archived_restore_text, colony_children_list, colony_icon_slot,
    colony_tree_guide, colony_tree_label, colony_tree_meta, colony_tree_row, colony_tree_select_btn, dropdown_caption,
    dropdown_list, full_width_popup, hairline_text_btn, hairline_text_btn_label, horizontal_rim, project_action_btn,
    project_group, project_meta_text, project_row_content, project_row_inner, project_row_shell, project_select_btn,
    project_title_text, projects_archived_footer, projects_archived_label, projects_archived_list,
    projects_archived_toggle, projects_header_add_btn, projects_header_add_text, projects_header_title,
    projects_sidebar_body, projects_sidebar_header, projects_sidebar_list, projects_sidebar_scroll,
    projects_sidebar_shell, queue_inline_x_btn, rail_resize_handle, remove_x_text, spacer, status_dot, tiny_glyph_slot,
    tip_box, tip_text, tree_archetype_desc, tree_archetype_name, tree_archetype_row, tree_create_popover,
    tree_create_tab_btn, tree_create_tab_row, tree_create_tab_text, tree_disclosure_btn, tree_disclosure_spacer,
    tree_empty_cta, tree_empty_cta_actions, tree_empty_cta_body, tree_empty_cta_title, tree_project_add_btn,
    tree_provider_chip, tree_provider_chip_text, tree_provider_row,
};
use aethereal_bloomery_desk_ui::marks::AgentStatusMark;
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;

aethereal_ui::subview! { ProjectsSidebar for Desk, ui,
    Row {
        name: projects_sidebar,
        style: projects_sidebar_shell(self.theme, self.projects_sidebar_width_pixels()),
        Column { style: projects_sidebar_body,
            Row { style: projects_sidebar_header(self.theme),
                Text { name: projects_header_title, style: projects_header_title(self.theme), "Projects" }
                Column { style: spacer }
                Tooltip { side: Side::Below, delay: self.tip_delay(),
                    Button {
                        name: projects_new_btn,
                        style: projects_header_add_btn(self.theme) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.create_blank_stage(),
                        Text { style: projects_header_add_text(self.theme), "+" }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "New Project" }
                    }
                }
            }
            Column { style: horizontal_rim(self.header_rim()) }
            Scroll { ..,
                style: projects_sidebar_scroll(self.theme),
                Column {
                    name: projects_empty_cta,
                    show: self.is_projects_tree_empty(),
                    style: tree_empty_cta(self.theme),
                    Text { style: tree_empty_cta_title(self.theme), "No projects yet" }
                    Text {
                        style: tree_empty_cta_body(self.theme),
                        "Create a Project to group stages and agents, or start a standalone Agent."
                    }
                    Row { style: tree_empty_cta_actions,
                        Button {
                            name: empty_tree_new_project_btn,
                            style: hairline_text_btn(self.theme, false) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.create_blank_stage(),
                            Text { style: hairline_text_btn_label(self.theme, false), "New Project" }
                        }
                        Button {
                            name: empty_tree_new_agent_btn,
                            style: hairline_text_btn(self.theme, false) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.create_top_level_colony_agent(),
                            Text { style: hairline_text_btn_label(self.theme, false), "New Agent" }
                        }
                    }
                }
                Column {
                    name: projects_sidebar_list,
                    style: projects_sidebar_list,
                    items: self.active_project_items() as project key project.index,
                    Column { style: project_group,
                        Popup { ..,
                            show: !project.renaming,
                            trigger: Trigger::Secondary,
                            side: Side::Below,
                            inside: Inside::Closes,
                            style: full_width_popup,
                            Row {
                                style: project_row_shell(self.theme, project.active) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                Row { style: project_row_content,
                                    Button {
                                        style: tree_disclosure_btn {
                                            hover_background: self.sidebar_hover_bg(),
                                            press_background: self.sidebar_press_bg(),
                                        },
                                        click => self.toggle_project_expanded(project.index),
                                        Svg { ..,
                                            style: tiny_glyph_slot(self.muted_chevron_colour()),
                                            source: self.tree_chevron_icon(project.expanded),
                                            fit: PictureFit::Contain,
                                        }
                                    }
                                    Button {
                                        style: project_select_btn,
                                        click => self.project_row_clicked(project.index),
                                        Row { style: project_row_inner,
                                            Text { style: project_title_text(self.theme, project.active), text: project.title }
                                            Column { style: spacer }
                                            Column {
                                                show: project.show_attention_dot,
                                                style: status_dot(project.attention_dot_colour),
                                            }
                                            Text { show: project.has_meta, style: project_meta_text(self.theme), text: project.meta }
                                        }
                                    }
                                    Popup { ..,
                                        name: project_create_popup,
                                        side: Side::Below,
                                        inside: Inside::Stays,
                                        style: tree_project_add_btn(self.theme) {
                                            hover_background: self.sidebar_hover_bg(),
                                            press_background: self.sidebar_press_bg(),
                                        },
                                        Text { style: projects_header_add_text(self.theme), "+" }
                                        Column {
                                            style: tree_create_popover(self.theme),
                                            Row { style: tree_create_tab_row,
                                                Button {
                                                    style: tree_create_tab_btn(self.theme, self.is_project_create_agent_tab()),
                                                    click => self.set_project_create_tab_agent(),
                                                    Text { style: tree_create_tab_text(self.theme, self.is_project_create_agent_tab()), "Agent" }
                                                }
                                                Button {
                                                    style: tree_create_tab_btn(self.theme, self.is_project_create_stage_tab()),
                                                    click => self.set_project_create_tab_stage(),
                                                    Text { style: tree_create_tab_text(self.theme, self.is_project_create_stage_tab()), "Stage" }
                                                }
                                            }
                                            Column {
                                                show: self.is_project_create_agent_tab(),
                                                style: dropdown_list,
                                                TextInput { ..,
                                                    style: archive_search_input(self.theme),
                                                    text: self.project_create_archetype_filter_string(),
                                                    placeholder: "Filter archetypes…",
                                                    most_lines: 1,
                                                    change => self.typed_project_create_archetype_filter(),
                                                    blur => self.sync_closed_popover_filters(),
                                                }
                                                Text { style: dropdown_caption(self.theme), "PROVIDER" }
                                                Row {
                                                    style: tree_provider_row,
                                                    items: self.project_create_provider_chips() as prov key prov.id,
                                                    Button {
                                                        style: tree_provider_chip(self.theme, prov.active),
                                                        click => self.select_project_create_provider(prov.id),
                                                        Text { style: tree_provider_chip_text(self.theme, prov.active), text: prov.label }
                                                    }
                                                }
                                                Column {
                                                    style: dropdown_list,
                                                    items: self.project_create_archetype_items(project.index) as arch key arch.id,
                                                    Button {
                                                        style: tree_archetype_row(self.theme) {
                                                            hover_background: self.sidebar_hover_bg(),
                                                            press_background: self.sidebar_press_bg(),
                                                        },
                                                        click => self.create_scoped_colony_agent(arch.id),
                                                        Text { style: tree_archetype_name(self.theme), text: arch.name }
                                                        Text { style: tree_archetype_desc(self.theme), text: arch.description }
                                                    }
                                                }
                                            }
                                            Column {
                                                show: self.is_project_create_stage_tab(),
                                                style: dropdown_list,
                                                TextInput { ..,
                                                    style: archive_search_input(self.theme),
                                                    text: self.project_create_stage_filter_string(),
                                                    placeholder: "Filter deployed stages…",
                                                    most_lines: 1,
                                                    change => self.typed_project_create_stage_filter(),
                                                    blur => self.sync_closed_popover_filters(),
                                                }
                                                Column {
                                                    style: dropdown_list,
                                                    items: self.project_create_stage_items(project.index) as st_opt key st_opt.id,
                                                    Button {
                                                        style: agent_dropdown_row(self.theme, false) {
                                                            hover_background: self.sidebar_hover_bg(),
                                                            press_background: self.sidebar_press_bg(),
                                                        },
                                                        click => self.create_scoped_colony_stage(st_opt.id),
                                                        Text { style: agent_dropdown_label(self.theme, false), text: st_opt.label }
                                                    }
                                                }
                                            }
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
                                    Text { style: agent_dropdown_label(self.theme, false), "New Agent…" }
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
                                    Text { style: agent_dropdown_label(self.theme, false), "Rename" }
                                }
                                Button {
                                    show: project.can_archive,
                                    style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                    click => self.archive_project(project.index),
                                    Text { style: agent_dropdown_label(self.theme, false), "Archive Project" }
                                }
                                Button {
                                    show: project.can_archive,
                                    style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                    click => self.delete_project_ctx_clicked(project.index),
                                    Text { style: agent_dropdown_label(self.theme, false), "Delete Project" }
                                }
                            }
                        }
                        Row {
                            show: project.renaming,
                            style: agent_rename_bar(self.theme),
                            TextInput { ..,
                                name: project_rename_input,
                                style: agent_rename_input(self.theme),
                                text: self.project_rename_draft(),
                                placeholder: self.project_rename_placeholder(),
                                most_lines: 1,
                                enter: Enter::Submits,
                                change => self.typed_project_rename(),
                                submit => self.submit_project_rename(),
                                blur: Raises::Nothing,
                            }
                            Button {
                                style: agent_notice_action_btn(self.theme),
                                click => self.submit_project_rename(),
                                Text { style: agent_notice_action_text(self.theme, false), "Save" }
                            }
                            Button {
                                style: queue_inline_x_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.cancel_project_rename(),
                                Text { style: remove_x_text(self.theme), "×" }
                            }
                        }
                        Column {
                            show: project.expanded,
                            style: colony_children_list,
                            items: self.colony_children_for(project.id, project.index) as child key child.key,
                            Popup { ..,
                                trigger: Trigger::Secondary,
                                side: Side::Below,
                                inside: Inside::Closes,
                                style: full_width_popup,
                                Row {
                                    style: colony_tree_row(self.theme, child.selected, child.indent_pixels) {
                                        hover_background: self.sidebar_hover_bg(),
                                        press_background: self.sidebar_press_bg(),
                                    },
                                    Column { show: child.show_guide, style: colony_tree_guide(self.theme) }
                                    Button {
                                        show: child.has_children,
                                        style: tree_disclosure_btn {
                                            hover_background: self.sidebar_hover_bg(),
                                            press_background: self.sidebar_press_bg(),
                                        },
                                        click => self.toggle_agent_tree_expanded(child.agent_id),
                                        Svg { ..,
                                            style: tiny_glyph_slot(self.muted_chevron_colour()),
                                            source: self.tree_chevron_icon(child.expanded),
                                            fit: PictureFit::Contain,
                                        }
                                    }
                                    Column { show: !child.has_children, style: tree_disclosure_spacer }
                                    AgentStatusMark {
                                        style: colony_icon_slot(child.icon_colour),
                                        source: child.icon,
                                        fit: PictureFit::Contain,
                                        motion: child.motion,
                                    }
                                    Button {
                                        show: child.is_stage,
                                        style: colony_tree_select_btn,
                                        click => self.colony_tree_stage_clicked(child.project_index, child.stage_tab_id),
                                        Text { style: colony_tree_label(self.theme, child.selected), text: child.title }
                                    }
                                    Button {
                                        show: child.is_agent,
                                        style: colony_tree_select_btn,
                                        click => self.colony_tree_agent_clicked(child.agent_id),
                                        Text { style: colony_tree_label(self.theme, child.selected), text: child.title }
                                    }
                                    Column {
                                        show: child.show_attention_dot,
                                        style: status_dot(child.attention_dot_colour),
                                    }
                                    Text { show: child.has_meta, style: colony_tree_meta(self.theme), text: child.meta }
                                }
                                Column {
                                    style: agent_dropdown_panel(self.theme),
                                    Button {
                                        show: child.is_agent,
                                        style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                        click => self.open_agent_code_stage(child.agent_id),
                                        Text { style: agent_dropdown_label(self.theme, false), "Open Code" }
                                    }
                                    Button {
                                        show: child.is_agent && child.can_keep,
                                        style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                        click => self.keep_agent_persistent(child.agent_id),
                                        Text { style: agent_dropdown_label(self.theme, false), "Keep (Persistent)" }
                                    }
                                    Button {
                                        show: child.is_agent && child.is_running,
                                        style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                        click => self.stop_colony_agent_turn(child.agent_id),
                                        Text { style: agent_dropdown_label(self.theme, false), "Stop Turn" }
                                    }
                                    Button {
                                        show: child.is_agent,
                                        style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                        click => self.toggle_pause_colony_agent(child.agent_id),
                                        Text { style: agent_dropdown_label(self.theme, false), "Pause / Resume" }
                                    }
                                    Button {
                                        show: child.is_agent && child.can_move,
                                        style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                        click => self.move_colony_agent_to_project(child.agent_id, child.move_target_project_index),
                                        Text { style: agent_dropdown_label(self.theme, false), text: child.move_target_label }
                                    }
                                    Button {
                                        show: child.is_agent,
                                        style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                        click => self.archive_colony_agent(child.agent_id),
                                        Text { style: agent_dropdown_label(self.theme, false), "Archive" }
                                    }
                                    Button {
                                        show: child.is_stage && child.stage_tab_id != 0,
                                        style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                        click => self.close_stage_tab(child.stage_tab_id),
                                        Text { style: agent_dropdown_label(self.theme, false), "Close Stage" }
                                    }
                                }
                            }
                        }
                        Column { show: project.show_divider_after, style: horizontal_rim(self.header_rim()) }
                    }
                }
                Column {
                    name: top_level_agents_list,
                    show: !self.top_level_agent_tree_items().is_empty(),
                    style: colony_children_list,
                    items: self.top_level_agent_tree_items() as child key child.key,
                    Popup { ..,
                        trigger: Trigger::Secondary,
                        side: Side::Below,
                        inside: Inside::Closes,
                        style: full_width_popup,
                        Row {
                            style: colony_tree_row(self.theme, child.selected, child.indent_pixels) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            Button {
                                show: child.has_children,
                                style: tree_disclosure_btn {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.toggle_agent_tree_expanded(child.agent_id),
                                Svg { ..,
                                    style: tiny_glyph_slot(self.muted_chevron_colour()),
                                    source: self.tree_chevron_icon(child.expanded),
                                    fit: PictureFit::Contain,
                                }
                            }
                            Column { show: !child.has_children, style: tree_disclosure_spacer }
                            AgentStatusMark {
                                style: colony_icon_slot(child.icon_colour),
                                source: child.icon,
                                fit: PictureFit::Contain,
                                motion: child.motion,
                            }
                            Button {
                                style: colony_tree_select_btn,
                                click => self.colony_tree_agent_clicked(child.agent_id),
                                Text { style: colony_tree_label(self.theme, child.selected), text: child.title }
                            }
                            Column {
                                show: child.show_attention_dot,
                                style: status_dot(child.attention_dot_colour),
                            }
                            Text { show: child.has_meta, style: colony_tree_meta(self.theme), text: child.meta }
                        }
                        Column {
                            style: agent_dropdown_panel(self.theme),
                            Button {
                                style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.open_agent_code_stage(child.agent_id),
                                Text { style: agent_dropdown_label(self.theme, false), "Open Code" }
                            }
                            Button {
                                show: child.can_move,
                                style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.move_colony_agent_to_project(child.agent_id, child.move_target_project_index),
                                Text { style: agent_dropdown_label(self.theme, false), text: child.move_target_label }
                            }
                            Button {
                                style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.archive_colony_agent(child.agent_id),
                                Text { style: agent_dropdown_label(self.theme, false), "Archive" }
                            }
                        }
                    }
                }
            }
            Row {
                name: archive_undo_toast,
                show: self.has_archive_undo_toast(),
                style: archive_undo_toast_row(self.theme),
                Text { style: archive_undo_toast_label(self.theme), "{self.archive_undo_label()}" }
                Button {
                    name: archive_undo_btn,
                    style: agent_notice_action_btn(self.theme),
                    click => self.undo_archive_project(),
                    Text { style: agent_notice_action_text(self.theme, false), "Undo" }
                }
                Button {
                    name: archive_undo_dismiss_btn,
                    style: queue_inline_x_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                    click => self.dismiss_archive_undo(),
                    Text { style: remove_x_text(self.theme), "×" }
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
                            style: projects_archived_label(self.theme, self.has_any_archived_entries()),
                            "{self.archived_toggle_label()}"
                        }
                    }
                }
                Column {
                    show: self.show_archived_drawer(),
                    style: dropdown_list,
                    TextInput { ..,
                        name: archive_search_input,
                        style: archive_search_input(self.theme),
                        text: self.archive_search_string(),
                        placeholder: "Search archive…",
                        most_lines: 1,
                        change => self.typed_archive_search(),
                    }
                    Scroll { ..,
                        name: archived_agents_list,
                        show: !self.archived_agent_items().is_empty(),
                        style: projects_archived_list,
                        items: self.archived_agent_items() as arch_agent key arch_agent.id,
                        Row {
                            style: archived_project_row(self.theme) {
                                gap: Gap { columns: Space::Pixels(6.0), rows: Space::Pixels(0.0) },
                            },
                            Button {
                                style: colony_tree_select_btn,
                                click => self.inspect_archived_agent_clicked(arch_agent.id),
                                Text { style: archived_project_title(self.theme), text: arch_agent.title }
                            }
                            Button {
                                style: archived_restore_btn(self.theme),
                                click => self.restore_archived_agent_persistent(arch_agent.id),
                                Text { style: archived_restore_text(self.theme), "Restore" }
                            }
                        }
                    }
                    Scroll { ..,
                        name: projects_archived_list,
                        show: self.has_archived_projects(),
                        style: projects_archived_list,
                        items: self.archived_project_items() as archived key archived.index,
                        Popup { ..,
                            trigger: Trigger::Secondary,
                            side: Side::Below,
                            inside: Inside::Closes,
                            style: full_width_popup,
                            Row {
                                style: archived_project_row(self.theme) {
                                    gap: Gap { columns: Space::Pixels(8.0), rows: Space::Pixels(0.0) },
                                },
                                Text { style: archived_project_title(self.theme), text: archived.title }
                                Column { style: spacer }
                                Button {
                                    style: archived_restore_btn(self.theme),
                                    click => self.restore_archived_project(archived.index),
                                    Text { style: archived_restore_text(self.theme), "Restore" }
                                }
                                Tooltip { show: !archived.confirming_delete, side: Side::Above, delay: self.tip_delay(),
                                    Button {
                                        style: queue_inline_x_btn {
                                            hover_background: self.close_hover_bg(),
                                            press_background: self.close_press_bg(),
                                        },
                                        click => self.request_delete_archived_project(archived.index),
                                        Text { style: remove_x_text(self.theme), "×" }
                                    }
                                    Column { style: tip_box(self.theme),
                                        Text { style: tip_text(self.theme), "Delete archived project" }
                                    }
                                }
                                Button {
                                    show: archived.confirming_delete,
                                    style: archive_confirm_delete_btn(self.theme) {
                                        hover_background: self.close_hover_bg(),
                                        press_background: self.close_press_bg(),
                                    },
                                    click => self.soft_delete_archived_project(archived.index),
                                    Text { style: archive_confirm_delete_text(self.theme), "Delete?" }
                                }
                                Button {
                                    show: archived.confirming_delete,
                                    style: queue_inline_x_btn {
                                        hover_background: self.sidebar_hover_bg(),
                                        press_background: self.sidebar_press_bg(),
                                    },
                                    click => self.cancel_delete_archived_project(),
                                    Text { style: remove_x_text(self.theme), "×" }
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

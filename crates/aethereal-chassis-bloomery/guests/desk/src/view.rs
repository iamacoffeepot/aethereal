#![allow(
    clippy::large_stack_frames,
    reason = "declarative aethereal_ui::view! macro expands the complete Studio v5 tree"
)]
#![allow(dead_code, reason = "view! name: bindings stamp runtime Node::with_name metadata for universal X-ray")]

//! Declarative view markup for the Studio v5 [`Desk`](super::Desk) workspace.

use super::canvas::{GripHandle, InspectOverlay, MarkupCanvas, ResizeHandle, TitlebarDrag, WindowResizeEdge};
use super::pins::TargetHighlight;
use super::styles::{
    HERO_STAMP, MINI_STAMP, STAGE_LENS_STRIP_HEIGHT_PIXELS, SabiTone, THINKING_STAMP, VOID_HERO_STAMP, WorkbenchTheme,
    active_agent_card, active_agent_card_meta, active_agent_card_title, active_agents_strip, agent_action_btn_text,
    agent_bar, agent_bar_icon_btn, agent_bar_icon_text, agent_context_branch_header, agent_context_branch_text,
    agent_dropdown_label, agent_dropdown_meta, agent_dropdown_panel, agent_dropdown_row, agent_history_popover_panel,
    agent_history_popover_scroll, agent_meta_chip, agent_meta_chip_text, agent_notice_action_btn, agent_notice_banner,
    agent_notice_text, agent_readonly_footer, agent_rename_bar, agent_rename_input, agent_stage_header,
    agent_stage_scroll, agent_stage_shell, agent_tab_inline_btn, agent_tab_select_btn, agent_tab_shell,
    agent_tab_title, agent_tabs_row, agent_timeline_body, agent_timeline_card, agent_timeline_kind,
    archived_project_row, archived_project_title, archived_restore_btn, archived_restore_text, aside_slot,
    attach_badge, attach_text, blank_stage_canvas, blank_stage_hint_pill, blank_stage_hint_text, bloom_audit_list,
    bloom_audit_row, bloom_audit_scroll, bloom_browse_btn, bloom_browse_btn_text, bloom_cap_badge,
    bloom_cap_badge_text, bloom_footer_row, bloom_modal_body_text, bloom_modal_card, bloom_modal_center,
    bloom_modal_header_row, bloom_modal_scrim, bloom_modal_subtitle, bloom_modal_title, bloom_mode_badge,
    bloom_mode_badge_text, bloom_mode_chip, bloom_mode_chip_text, bloom_mode_picker_row, bloom_path_input,
    bloom_path_row, bloom_primary_btn, bloom_primary_btn_text, bloom_row_primary, bloom_row_secondary,
    bloom_secondary_btn, bloom_secondary_btn_text, bloom_section_label, bloom_status_text, bloom_summary_box,
    bloom_summary_text, bloom_trust_banner, bloom_trust_banner_text, bubble_meta, card_halo, card_rim, chat_row,
    chat_scroll, chat_zone, chip_glyph_slot, chrome, compact_glyph_slot, composer_bar, composer_card,
    composer_config_cluster, composer_dock, composer_dock_inner, composer_markup_row, composer_rec_dot_btn,
    composer_step_btn, composer_transport_row, composer_utility_bar, drawer_sep, drawer_tab_btn, drawer_tab_strip,
    drawer_tab_text, drawer_tool_style, dropdown_caption, dropdown_list, edge_handle_btn, edge_handle_content,
    edge_handle_dock, effort_muted_text, effort_option_btn, effort_popover_panel, effort_submenu_panel,
    empty_state_body, empty_state_card, empty_state_hint, empty_state_title, empty_state_wrap, export_live_badge,
    export_live_badge_text, export_panel_body, export_panel_scroll, export_primary_btn, export_soon_tag,
    export_target_card, export_target_desc, export_target_header_row, export_target_title, export_target_upcoming_card,
    export_target_upcoming_title, field, file_branch_btn, file_branch_label, file_branch_panel, file_branch_row,
    file_breadcrumb_row, file_breadcrumb_text, file_code_card, file_code_gutter, file_code_line, file_code_text,
    file_entry_btn, file_entry_name, file_entry_row, file_header_controls_row, file_markdown_card, file_reload_btn,
    file_search_box, file_search_field_wrap, file_search_input, file_search_placeholder, file_stage_header,
    file_stage_scroll, file_stage_title, files_body_scroll, files_drawer_pane, files_sticky_header, full_width_popup,
    glyph_slot, grip_slot, header_icon_btn, hero_blossom, history_agent_row_card, history_filter_pill,
    history_search_input, history_search_placeholder, history_search_wrap, history_toolbar_row, horizontal_rim,
    input_well, lens_tab_body, lens_tab_btn, lens_tab_close_btn, lens_tab_divider, lens_tab_shell, lens_tab_text,
    lens_tab_top_bar, markup_chip, markup_chip_label, markup_chip_remove_btn, markup_chips_row, md_body,
    md_bubble_body, md_label, md_preview, md_preview_scroll, md_style, merge_status_dot, mini_blossom,
    model_effort_btn, model_primary_text, msg_bubble, note_text, paint_drawer, patch_diff_add_text,
    patch_diff_del_text, patch_override_pill, patch_override_pill_text, patch_previewing_style, patch_row_card_style,
    patch_sabi_meta, patch_status_pill, patch_status_pill_text, pending_config_badge_text, placeholder,
    prefs_caption_note, prefs_option_btn, prefs_option_row, prefs_option_text, prefs_popover_panel, preview_banner,
    preview_banner_text, preview_stop_btn, preview_stop_text, project_action_btn, project_chevron_btn, project_group,
    project_meta_text, project_row_content, project_row_inner, project_row_shell, project_select_btn,
    project_subtab_btn, project_subtab_guide, project_subtab_text, project_subtabs_col, project_subtabs_wrap,
    project_title_text, projects_archived_footer, projects_archived_label, projects_archived_list,
    projects_archived_toggle, projects_new_btn, projects_new_menu_caption, projects_new_text, projects_sidebar_body,
    projects_sidebar_header, projects_sidebar_list, projects_sidebar_scroll, projects_sidebar_shell, prompt_input,
    provider_chip_btn, provider_chip_text, queue_action_btn, queue_action_text, queue_badge_text, queue_card_files,
    queue_card_title, queue_card_top_row, queue_drawer_tab_badge, queue_drawer_tab_badge_text, queue_empty_text,
    queue_filter_bar, queue_filter_btn, queue_filter_meta, queue_filter_text, queue_inline_x_btn, queue_list,
    queue_pane_scroll, queue_row_meta, queue_row_stack, queue_row_trigger, queue_section_label, queue_section_toggle,
    queue_section_toggle_row, queue_section_toggle_text, queued_message_body, queued_message_index,
    queued_message_remove_btn, queued_message_row, queued_messages_caption, queued_messages_thread, queued_send_btn,
    rail_chrome_cluster, rail_or_void_body, rail_or_void_shell, rail_resize_handle, remove_x_text, review_badge,
    review_badge_text, review_diff_card, review_diff_gutter, review_diff_header, review_diff_line, review_diff_pin_btn,
    review_diff_pin_spacer, review_diff_pin_text, review_diff_text, review_discard_btn, review_discard_text,
    review_file_header_btn, review_file_header_text, review_header, review_header_stack, review_header_title_row,
    review_md_card, review_merge_btn, review_merge_text, review_sabi_bar, review_sabi_bounds, review_sabi_cadence_text,
    review_sabi_card, review_sabi_card_header, review_sabi_cert, review_sabi_fn_name, review_sabi_list,
    review_sabi_note, review_sabi_override_btn, review_sabi_override_callout, review_sabi_override_text,
    review_sabi_pill, review_sabi_pill_text, review_sabi_row, review_sabi_row_top, review_sabi_toggle_btn,
    review_sabi_toggle_text, review_scroll_body, review_section_label, review_title, review_verdict_btn,
    review_verdict_row, review_verdict_text, right_panel_header, right_panel_tab_body, spacer, stage_lens_strip,
    stage_lens_strip_row, stage_picker_row, stage_tag, stage_tag_text, stage_well_overlay, stamp_layer, stamp_slot,
    status_dot, stop_square_icon, studio_titlebar_row, studio_titlebar_shell, submit_style, swatch_btn,
    thinking_blossom, thinking_bubble, thinking_dot, thinking_dots, thinking_row, thinking_text, time_label,
    time_label_hit, tiny_glyph_slot, tip_box, tip_detail, tip_text, titlebar_brand_btn, titlebar_drag_slot,
    titlebar_left_cluster, titlebar_sep, titlebar_status_pill, titlebar_status_text, titlebar_win_cluster,
    tool_chevron, tool_dot, tool_group, tool_header, tool_header_row, tool_header_text, tool_list, tool_name, tool_row,
    tool_row_slot, tool_style, tool_tip, tool_word, topbar_panel_toggle_btn, topbar_panel_toggle_text,
    transport_icon_btn, transport_text, void_hero_blossom, well_body, whole, win_corner_cap, win_ctrl_btn,
    win_edge_horiz, win_edge_vert, win_perimeter_cap_row, win_perimeter_mid_row, workspace_body, workspace_frame,
    xray_headline, xray_mono,
};
use super::{__DeskEventArgs, Desk, Visibility};
use aethereal_bloomery_bundle::BundleMode;
use aethereal_lattice::icons::Icon;
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::{Colour, Font};
use aethereal_ui::markdown::Markdown;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::{Flow as RichFlow, Rich};
use aethereal_window::ResizeDirection;

aethereal_ui::style! {
    /// Full-width Markdown wrapper preventing fenced code panels from overflowing review cards.
    review_md_body {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        align_items: Alignment::Stretch,
    }
    /// Single-column Grid container for dynamically toggled Sabi Cost and Attention cards inside `review_diff_scroll`.
    review_sabi_grid_list {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        columns: vec![Track::Fraction(1.0)],
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(0.0, 8.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Cohesive action button cluster (`Discard` · `Preview Changes` · `Merge`) that wraps cleanly below title on narrow panes.
    review_header_actions {
        gap: gap(8.0, 6.0),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }
    /// Contextual `Preview Changes` action button inside `review_header` alongside `Discard` and `Merge`.
    review_preview_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(26.0),
        radius: 6.0,
        padding: pad(10.0, 10.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `review_preview_btn`.
    review_preview_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 12.0,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_primary },
        text_flow: Flow::Unbroken,
    }
    /// Slim 38px top-of-stage action bar shown during Live Preview so Back to Diff, Discard, and Merge stay one click away.
    review_preview_bar(theme: WorkbenchTheme, left_pixels: f32, width_pixels: f32) {
        width: Length::Pixels(width_pixels),
        height: Length::Pixels(38.0),
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS),
            bottom: Length::Pixels(0.0),
        },
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        padding: pad(12.0, 12.0, 0.0, 0.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
        background: chrome(theme).header_bg,
        border: Border { width: 1.0, colour: chrome(theme).header_rim },
        shrink: 0.0,
    }
    /// Wrapping patch title inside `review_header` so narrow widths never crowd the action cluster.
    review_header_title_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 14.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Wraps,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
    }
}

aethereal_ui::view! { Desk, ui,
    Stack { style: whole,
        Stack { style: whole,
            Column {
                name: blank_stage_canvas,
                show: self.active_stage_is_blank(),
                style: blank_stage_canvas(
                    self.blank_stage_left_pixels(),
                    self.blank_stage_top_pixels(),
                    self.blank_stage_width_pixels(),
                    self.blank_stage_height_pixels(),
                ),
                Row { show: self.show_blank_stage_hint(), style: blank_stage_hint_pill(self.theme),
                    Text { style: blank_stage_hint_text(self.theme), "{self.blank_stage_hint_text()}" }
                }
            }
        }
        MarkupCanvas {
            name: markup_canvas,
            style: whole,
            mode: self.effective_tool(),
            listen_stage_click: self.listen_stage_click(),
            strokes: self.strokes,
            preview: self.pen_preview(),
            pins: self.picked_pins(),
            action => self.on_stage_canvas(),
        }
        Column { style: whole,
            Column {
                name: studio_titlebar,
                show: self.show_titlebar(),
                style: studio_titlebar_shell(self.theme),
                Row { style: studio_titlebar_row,
                    Row { style: titlebar_left_cluster,
                        Tooltip { side: Side::Below, delay: self.tip_delay(),
                            Button {
                                name: brand_home_btn,
                                style: titlebar_brand_btn,
                                click => self.switch_to_void(),
                                Row { style: stage_picker_row,
                                    Stack { name: hero_stamp, style: hero_blossom,
                                        Svg { .., style: stamp_layer(HERO_STAMP, self.stamp_frame_colour()), source: self.hero_seal(), fit: PictureFit::Contain }
                                        Svg { style: stamp_layer(HERO_STAMP, self.stamp_blossom_colour()), source: self.blossom(), fit: PictureFit::Contain, angle: self.bloom_angle() }
                                        Svg { style: stamp_layer(HERO_STAMP, self.stamp_heart_colour()), source: self.stamens(), fit: PictureFit::Contain, angle: self.heart_angle() }
                                    }
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "Home / Void workspace" }
                            }
                        }
                        Tooltip { side: Side::Below, delay: self.tip_delay(),
                            Button {
                                name: projects_sidebar_btn,
                                style: topbar_panel_toggle_btn(self.theme, self.projects_sidebar_open()) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.toggle_projects_sidebar(),
                                Row { style: stage_picker_row,
                                    Svg { ..,
                                        style: compact_glyph_slot(self.chevron_colour()),
                                        source: self.projects_sidebar_icon(),
                                        fit: PictureFit::Contain,
                                    }
                                    Text { style: topbar_panel_toggle_text(self.theme, self.projects_sidebar_open()), "Projects" }
                                    Column {
                                        show: self.other_stage_has_activity(),
                                        style: status_dot(self.working_dot_colour()),
                                    }
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "{self.projects_sidebar_tooltip()}" }
                            }
                        }
                    }
                    Stack { style: titlebar_drag_slot,
                        Row { style: titlebar_status_pill(self.theme, self.is_recording(), self.is_waiting()),
                            Column {
                                show: self.titlebar_status_dot_visible(),
                                style: status_dot(self.titlebar_status_dot_colour()),
                            }
                            Text {
                                style: titlebar_status_text(self.theme, self.is_recording(), self.window_focused),
                                "{self.titlebar_status_label()}"
                            }
                        }
                        TitlebarDrag {
                            name: titlebar_drag,
                            style: whole,
                            action => self.on_window_chrome(),
                        }
                    }
                    Row { style: rail_chrome_cluster,
                        Tooltip { side: Side::Below, delay: self.tip_delay(),
                            Popup { ..,
                                name: prefs_btn,
                                side: Side::Below,
                                inside: Inside::Stays,
                                style: header_icon_btn(self.theme, self.prefs_menu_open()),
                                Svg { ..,
                                    style: compact_glyph_slot(self.chevron_colour()),
                                    source: self.icon(Icon::Settings),
                                    fit: PictureFit::Contain,
                                }
                                Column {
                                    name: prefs_popover,
                                    style: prefs_popover_panel(self.theme),
                                    Text { style: dropdown_caption(self.theme), "THEME" }
                                    Row { style: prefs_option_row,
                                        Button {
                                            name: theme_sumi_btn,
                                            style: prefs_option_btn(self.theme, self.is_sumi()),
                                            click => self.set_theme_sumi(),
                                            Text { style: prefs_option_text(self.theme, self.is_sumi()), "Sumi" }
                                        }
                                        Button {
                                            name: theme_obsidian_btn,
                                            style: prefs_option_btn(self.theme, self.is_obsidian()),
                                            click => self.set_theme_obsidian(),
                                            Text { style: prefs_option_text(self.theme, self.is_obsidian()), "Obsidian" }
                                        }
                                    }
                                    Row { style: prefs_option_row,
                                        Button {
                                            name: theme_kuro_btn,
                                            style: prefs_option_btn(self.theme, self.is_kuro()),
                                            click => self.set_theme_kuro(),
                                            Text { style: prefs_option_text(self.theme, self.is_kuro()), "Kuro" }
                                        }
                                        Button {
                                            name: theme_washi_btn,
                                            style: prefs_option_btn(self.theme, self.is_washi()),
                                            click => self.set_theme_washi(),
                                            Text { style: prefs_option_text(self.theme, self.is_washi()), "Washi" }
                                        }
                                    }
                                    Column { style: horizontal_rim(self.header_rim()) }
                                    Text { style: dropdown_caption(self.theme), "UI SCALE" }
                                    Row { style: prefs_option_row,
                                        Button {
                                            name: scale_100_btn,
                                            style: prefs_option_btn(self.theme, self.is_ui_scale_100()),
                                            click => self.set_ui_scale_100(),
                                            Text { style: prefs_option_text(self.theme, self.is_ui_scale_100()), "100%" }
                                        }
                                        Button {
                                            name: scale_115_btn,
                                            style: prefs_option_btn(self.theme, self.is_ui_scale_115()),
                                            click => self.set_ui_scale_115(),
                                            Text { style: prefs_option_text(self.theme, self.is_ui_scale_115()), "115%" }
                                        }
                                        Button {
                                            name: scale_130_btn,
                                            style: prefs_option_btn(self.theme, self.is_ui_scale_130()),
                                            click => self.set_ui_scale_130(),
                                            Text { style: prefs_option_text(self.theme, self.is_ui_scale_130()), "130%" }
                                        }
                                    }
                                    Column { style: horizontal_rim(self.header_rim()) }
                                    Text { style: dropdown_caption(self.theme), "DOCK SIDE" }
                                    Row { style: prefs_option_row,
                                        Button {
                                            name: dock_left_btn,
                                            style: prefs_option_btn(self.theme, self.is_left_rail()),
                                            click => self.set_dock_left(),
                                            Text { style: prefs_option_text(self.theme, self.is_left_rail()), "Dock Left" }
                                        }
                                        Button {
                                            name: dock_right_btn,
                                            style: prefs_option_btn(self.theme, self.is_right_rail()),
                                            click => self.set_dock_right(),
                                            Text { style: prefs_option_text(self.theme, self.is_right_rail()), "Dock Right" }
                                        }
                                    }
                                    Column { style: horizontal_rim(self.header_rim()) }
                                    Text { style: dropdown_caption(self.theme), "SABI STEERING CADENCE" }
                                    Row { style: prefs_option_row,
                                        Button {
                                            name: cadence_per_edit_btn,
                                            style: prefs_option_btn(self.theme, self.is_cadence_per_edit()),
                                            click => self.set_cadence_per_edit(),
                                            Text { style: prefs_option_text(self.theme, self.is_cadence_per_edit()), "Edit" }
                                        }
                                        Button {
                                            name: cadence_per_compile_btn,
                                            style: prefs_option_btn(self.theme, self.is_cadence_per_compile()),
                                            click => self.set_cadence_per_compile(),
                                            Text { style: prefs_option_text(self.theme, self.is_cadence_per_compile()), "Compile" }
                                        }
                                        Button {
                                            name: cadence_pre_pr_btn,
                                            style: prefs_option_btn(self.theme, self.is_cadence_pre_pr()),
                                            click => self.set_cadence_pre_pr(),
                                            Text { style: prefs_option_text(self.theme, self.is_cadence_pre_pr()), "Pre-PR" }
                                        }
                                    }
                                    Text { style: prefs_caption_note(self.theme), "{self.steering_cadence_hint()}" }
                                    Column { style: horizontal_rim(self.header_rim()) }
                                    Text { style: dropdown_caption(self.theme), "IDLE HIBERNATION" }
                                    Row { style: prefs_option_row,
                                        Button {
                                            name: hibernate_off_btn,
                                            style: prefs_option_btn(self.theme, self.is_hibernation_off()),
                                            click => self.set_hibernation_off(),
                                            Text { style: prefs_option_text(self.theme, self.is_hibernation_off()), "Off" }
                                        }
                                        Button {
                                            name: hibernate_5m_btn,
                                            style: prefs_option_btn(self.theme, self.is_hibernation_5m()),
                                            click => self.set_hibernation_5m(),
                                            Text { style: prefs_option_text(self.theme, self.is_hibernation_5m()), "5m" }
                                        }
                                        Button {
                                            name: hibernate_15m_btn,
                                            style: prefs_option_btn(self.theme, self.is_hibernation_15m()),
                                            click => self.set_hibernation_15m(),
                                            Text { style: prefs_option_text(self.theme, self.is_hibernation_15m()), "15m" }
                                        }
                                    }
                                    Row { style: prefs_option_row,
                                        Button {
                                            name: auto_compact_btn,
                                            style: prefs_option_btn(self.theme, self.is_auto_compact_enabled()),
                                            click => self.toggle_auto_compact_on_hibernate(),
                                            Text {
                                                style: prefs_option_text(self.theme, self.is_auto_compact_enabled()),
                                                "{self.auto_compact_toggle_label()}"
                                            }
                                        }
                                    }
                                    Column { style: horizontal_rim(self.header_rim()) }
                                    Text { style: dropdown_caption(self.theme), "ACTIVE BAR LIMIT" }
                                    Row { style: prefs_option_row,
                                        Button {
                                            name: lru_cap_4_btn,
                                            style: prefs_option_btn(self.theme, self.is_lru_cap_4()),
                                            click => self.set_lru_cap_4(),
                                            Text { style: prefs_option_text(self.theme, self.is_lru_cap_4()), "4" }
                                        }
                                        Button {
                                            name: lru_cap_8_btn,
                                            style: prefs_option_btn(self.theme, self.is_lru_cap_8()),
                                            click => self.set_lru_cap_8(),
                                            Text { style: prefs_option_text(self.theme, self.is_lru_cap_8()), "8" }
                                        }
                                        Button {
                                            name: lru_cap_12_btn,
                                            style: prefs_option_btn(self.theme, self.is_lru_cap_12()),
                                            click => self.set_lru_cap_12(),
                                            Text { style: prefs_option_text(self.theme, self.is_lru_cap_12()), "12" }
                                        }
                                    }
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "Workspace preferences" }
                            }
                        }
                        Tooltip { side: Side::Below, delay: self.tip_delay(),
                            Button {
                                name: right_panel_btn,
                                style: topbar_panel_toggle_btn(self.theme, self.right_panel_open()) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.toggle_right_panel(),
                                Row { style: stage_picker_row,
                                    Svg { ..,
                                        style: compact_glyph_slot(self.chevron_colour()),
                                        source: self.drawer_panel_icon(),
                                        fit: PictureFit::Contain,
                                    }
                                    Text { style: topbar_panel_toggle_text(self.theme, self.right_panel_open()), "Panel" }
                                    Column {
                                        show: self.show_queue_dot(),
                                        style: status_dot(self.queue_dot_colour()),
                                    }
                                    Text {
                                        show: self.show_queue_count_badge(),
                                        style: queue_badge_text(self.theme, self.right_panel_open()),
                                        "{self.queue_count_badge_text()}"
                                    }
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "{self.right_panel_tooltip()}" }
                            }
                        }
                    }
                    Column { style: titlebar_sep(self.theme) }
                    Row { style: titlebar_win_cluster,
                        Tooltip { side: Side::Below, delay: self.tip_delay(),
                            Button {
                                name: win_min_btn,
                                style: win_ctrl_btn(false),
                                click => self.window_minimize(),
                                Svg { ..,
                                    style: compact_glyph_slot(self.titlebar_win_icon_colour()),
                                    source: self.icon(Icon::Minus),
                                    fit: PictureFit::Contain,
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "Minimize" }
                            }
                        }
                        Tooltip { side: Side::Below, delay: self.tip_delay(),
                            Button {
                                name: win_max_btn,
                                style: win_ctrl_btn(false),
                                click => self.window_toggle_maximize(),
                                Svg { ..,
                                    style: compact_glyph_slot(self.titlebar_win_icon_colour()),
                                    source: self.window_max_icon(),
                                    fit: PictureFit::Contain,
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "{self.window_max_tooltip()}" }
                            }
                        }
                        Tooltip { side: Side::Below, delay: self.tip_delay(),
                            Button {
                                name: win_close_btn,
                                style: win_ctrl_btn(true) { hover_background: self.close_hover_bg(), press_background: self.close_press_bg() },
                                click => self.window_close(),
                                Svg { ..,
                                    style: compact_glyph_slot(self.titlebar_close_icon_colour()),
                                    source: self.icon(Icon::Clear),
                                    fit: PictureFit::Contain,
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "Close" }
                            }
                        }
                    }
                }
                Column { style: horizontal_rim(self.header_rim()) }
            }
            Stack { style: workspace_body,
                Stack {
                    style: workspace_frame,
            Column {
                name: stage_lens_strip,
                show: self.show_stage_lens_strip(),
                style: stage_lens_strip(self.theme, self.stage_well_left_pixels(), self.stage_well_width_pixels()),
                Row { style: stage_lens_strip_row,
                    Column { style: lens_tab_shell(self.theme, self.is_game_lens_active()),
                        Column { style: lens_tab_top_bar(self.theme, self.is_game_lens_active()) }
                        Row { style: lens_tab_body,
                            Button {
                                name: lens_game_tab,
                                style: lens_tab_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.select_game_lens(),
                                Text { style: lens_tab_text(self.theme, self.is_game_lens_active()), "{self.game_lens_tab_label()}" }
                            }
                        }
                    }
                    Column { style: lens_tab_divider(self.theme) }
                    Column { style: lens_tab_shell(self.theme, self.is_scratchpad_lens_active()),
                        Column { style: lens_tab_top_bar(self.theme, self.is_scratchpad_lens_active()) }
                        Row { style: lens_tab_body,
                            Button {
                                name: lens_scratchpad_tab,
                                style: lens_tab_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.select_scratchpad_lens(),
                                Text { style: lens_tab_text(self.theme, self.is_scratchpad_lens_active()), "{self.scratchpad_lens_tab_label()}" }
                            }
                        }
                    }
                    Column { style: lens_tab_divider(self.theme) }
                    Column { show: self.has_open_review_tab(), style: lens_tab_shell(self.theme, self.is_review_lens_active()) { hover_background: self.sidebar_hover_bg() },
                        Column { style: lens_tab_top_bar(self.theme, self.is_review_lens_active()) }
                        Row { style: lens_tab_body,
                            Button {
                                name: lens_review_tab,
                                style: lens_tab_btn { hover_background: Colour::CLEAR, press_background: Colour::CLEAR },
                                click => self.select_review_lens(),
                                Text { style: lens_tab_text(self.theme, self.is_review_lens_active()), "{self.review_tab_label()}" }
                            }
                            Button {
                                name: lens_review_close_btn,
                                style: lens_tab_close_btn,
                                click => self.close_patch_review(),
                                Text { style: remove_x_text(self.theme), "×" }
                            }
                        }
                    }
                    Column { show: self.has_open_review_tab(), style: lens_tab_divider(self.theme) }
                    Column { show: self.has_open_agent_stage_tab(), style: lens_tab_shell(self.theme, self.is_agent_lens_active()) { hover_background: self.sidebar_hover_bg() },
                        Column { style: lens_tab_top_bar(self.theme, self.is_agent_lens_active()) }
                        Row { style: lens_tab_body,
                            Button {
                                name: lens_agent_tab,
                                style: lens_tab_btn { hover_background: Colour::CLEAR, press_background: Colour::CLEAR },
                                click => self.select_agent_lens(),
                                Text { style: lens_tab_text(self.theme, self.is_agent_lens_active()), "{self.agent_stage_tab_label()}" }
                            }
                            Button {
                                name: lens_agent_close_btn,
                                style: lens_tab_close_btn,
                                click => self.close_agent_stage_tab(),
                                Text { style: remove_x_text(self.theme), "×" }
                            }
                        }
                    }
                    Column { show: self.has_open_agent_stage_tab(), style: lens_tab_divider(self.theme) }
                    Column { show: self.is_history_lens_active(), style: lens_tab_shell(self.theme, true) { hover_background: self.sidebar_hover_bg() },
                        Column { style: lens_tab_top_bar(self.theme, true) }
                        Row { style: lens_tab_body,
                            Button {
                                name: lens_history_tab,
                                style: lens_tab_btn { hover_background: Colour::CLEAR, press_background: Colour::CLEAR },
                                click => self.open_history_lens(),
                                Text { style: lens_tab_text(self.theme, true), "History" }
                            }
                            Button {
                                name: lens_history_close_btn,
                                style: lens_tab_close_btn,
                                click => self.close_history_lens(),
                                Text { style: remove_x_text(self.theme), "×" }
                            }
                        }
                    }
                    Column { show: self.is_history_lens_active(), style: lens_tab_divider(self.theme) }
                    Column { show: self.has_open_file_tab(), style: lens_tab_shell(self.theme, self.is_file_lens_active()) { hover_background: self.sidebar_hover_bg() },
                        Column { style: lens_tab_top_bar(self.theme, self.is_file_lens_active()) }
                        Row { style: lens_tab_body,
                            Button {
                                name: lens_file_tab,
                                style: lens_tab_btn { hover_background: Colour::CLEAR, press_background: Colour::CLEAR },
                                click => self.select_file_lens(),
                                Text { style: lens_tab_text(self.theme, self.is_file_lens_active()), "{self.file_tab_label()}" }
                            }
                            Button {
                                name: lens_file_close_btn,
                                style: lens_tab_close_btn,
                                click => self.close_file_lens(),
                                Text { style: remove_x_text(self.theme), "×" }
                            }
                        }
                    }
                    Column { show: self.has_open_file_tab(), style: lens_tab_divider(self.theme) }
                    Column { style: spacer }
                }
                Column { style: horizontal_rim(self.header_rim()) }
            }
            Column {
                name: file_stage_surface,
                show: self.show_file_stage_surface(),
                style: agent_stage_shell(
                    self.theme,
                    self.stage_well_left_pixels(),
                    self.stage_well_width_pixels(),
                    self.stage_well_overlay_height_pixels(),
                ),
                Row { style: file_stage_header(self.theme),
                    Svg { ..,
                        style: compact_glyph_slot(self.open_file_icon_colour()),
                        source: self.open_file_icon(),
                        fit: PictureFit::Contain,
                    }
                    Text { style: file_stage_title(self.theme), "{self.file_stage_path_label()}" }
                    Text { style: agent_dropdown_meta(self.theme), "{self.file_stage_meta_label()}" }
                    Button {
                        name: file_stage_md_toggle_btn,
                        show: self.show_file_markdown_toggle(),
                        style: queue_action_btn(self.theme, self.file_markdown_rendered),
                        click => self.toggle_file_markdown_mode(),
                        Text { style: queue_action_text(self.theme, self.file_markdown_rendered), "{self.file_markdown_toggle_label()}" }
                    }
                    Tooltip { side: Side::Below, delay: self.tip_delay(),
                        Button {
                            name: file_stage_close_btn,
                            style: queue_inline_x_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                            click => self.close_file_lens(),
                            Text { style: remove_x_text(self.theme), "×" }
                        }
                        Column { style: tip_box(self.theme),
                            Text { style: tip_text(self.theme), "Close file viewer" }
                        }
                    }
                }
                Column { style: horizontal_rim(self.header_rim()) }
                Scroll { ..,
                    name: file_stage_scroll,
                    style: file_stage_scroll(self.theme),
                    selects: Selects::Texts,
                    Column {
                        show: self.show_file_markdown_rendered(),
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
                    Column {
                        name: file_stage_lines_list,
                        show: self.show_file_plain_lines(),
                        style: file_code_card(self.theme),
                        items: self.file_line_items() as fline key fline.number,
                        Row { style: file_code_line,
                            Text { style: file_code_gutter(self.theme), text: fline.gutter }
                            Rich { .., style: file_code_text(self.theme), runs: fline.runs, flow: RichFlow::Wraps }
                        }
                    }
                }
            }
            Column {
                name: history_stage_surface,
                show: self.show_history_stage_surface(),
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
            Column {
                name: agent_stage_surface,
                show: self.show_agent_stage_surface(),
                style: agent_stage_shell(
                    self.theme,
                    self.stage_well_left_pixels(),
                    self.stage_well_width_pixels(),
                    self.stage_well_overlay_height_pixels(),
                ),
                Row { style: agent_stage_header(self.theme),
                    Column { style: queue_row_stack,
                        Text { style: review_title(self.theme), "{self.stage_agent_title()}" }
                        Text { style: agent_dropdown_meta(self.theme), "{self.stage_agent_meta()}" }
                    }
                    Column { style: spacer }
                    Button {
                        name: agent_stage_dock_btn,
                        style: agent_notice_action_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.open_stage_agent_in_dock(),
                        Text { style: agent_action_btn_text(self.theme), "Open in Dock" }
                    }
                }
                Column { style: horizontal_rim(self.header_rim()) }
                Scroll { ..,
                    name: agent_stage_scroll,
                    style: agent_stage_scroll(),
                    Text {
                        show: self.show_stage_agent_empty(),
                        style: agent_dropdown_meta(self.theme),
                        "No messages in this agent yet — click Open in Dock to start chatting."
                    }
                    Column {
                        style: dropdown_list,
                        items: self.stage_agent_timeline_items() as item key item.id,
                        Column { style: agent_timeline_card(self.theme, item.is_divider),
                            Text { style: agent_timeline_kind(self.theme, item.is_error), text: item.kind_label }
                            Text { style: agent_timeline_body(self.theme), text: item.body }
                        }
                    }
                }
            }
            Row {
                name: review_preview_bar,
                show: self.is_review_live_mode(),
                style: review_preview_bar(
                    self.theme,
                    self.stage_well_left_pixels(),
                    self.stage_well_width_pixels(),
                ),
                Column { style: merge_status_dot(self.review_patch_clean(), self.theme) }
                Text { style: review_preview_text(self.theme, true), "Previewing" }
                Text { style: review_header_title_text(self.theme), "{self.review_patch_title()}" }
                Column { style: spacer }
                Button {
                    name: review_preview_back_btn,
                    style: review_preview_btn(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                    click => self.set_review_mode_diff(),
                    Text { style: review_preview_text(self.theme, false), "Back to Diff" }
                }
                Button {
                    name: review_preview_discard_btn,
                    style: review_discard_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                    click => self.discard_open_review_patch(),
                    Text { style: review_discard_text(self.theme), "Discard" }
                }
                Button {
                    name: review_preview_merge_btn,
                    style: review_merge_btn(self.theme, self.review_patch_clean()),
                    click => self.merge_open_review_patch(),
                    Text { style: review_merge_text(self.theme, self.review_patch_clean()), "{self.review_merge_action_label()}" }
                }
            }
            Column {
                name: review_surface,
                show: self.show_review_diff_surface(),
                style: stage_well_overlay(
                    self.theme,
                    self.stage_well_left_pixels(),
                    self.stage_well_width_pixels(),
                    self.stage_well_overlay_height_pixels(),
                ),
                Row { style: review_header(self.theme),
                    Column { style: review_header_stack,
                        Row { style: review_header_title_row,
                            Column { style: merge_status_dot(self.review_patch_clean(), self.theme) }
                            Text { style: review_header_title_text(self.theme), "{self.review_patch_title()}" }
                            Column { style: review_badge(self.review_merge_badge_colour()),
                                Text { style: review_badge_text(self.review_merge_badge_colour()), "{self.review_merge_badge_label()}" }
                            }
                        }
                        Text { style: xray_mono(self.theme), "{self.review_branch_and_files()}" }
                    }
                    Row { style: review_header_actions,
                        Button {
                            name: review_discard_btn,
                            style: review_discard_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                            click => self.discard_open_review_patch(),
                            Text { style: review_discard_text(self.theme), "Discard" }
                        }
                        Button {
                            name: review_preview_btn,
                            style: review_preview_btn(self.theme, self.is_review_patch_previewing()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                            click => self.toggle_review_preview(),
                            Text {
                                style: review_preview_text(self.theme, self.is_review_patch_previewing()),
                                "{self.review_preview_action_label()}"
                            }
                        }
                        Button {
                            name: review_merge_btn,
                            style: review_merge_btn(self.theme, self.review_patch_clean()),
                            click => self.merge_open_review_patch(),
                            Text { style: review_merge_text(self.theme, self.review_patch_clean()), "{self.review_merge_action_label()}" }
                        }
                    }
                }
                Column { style: horizontal_rim(self.header_rim()) }
                Row { name: review_sabi_bar, style: review_sabi_bar(self.theme),
                    Button {
                        name: review_sabi_cost_btn,
                        style: review_sabi_toggle_btn(self.theme, self.is_review_cost_open()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.toggle_review_cost_panel(),
                        Text {
                            style: review_sabi_toggle_text(self.theme, self.is_review_cost_open(), self.review_cost_tone()),
                            "{self.review_cost_badge_text()}"
                        }
                    }
                    Button {
                        name: review_sabi_attention_btn,
                        style: review_sabi_toggle_btn(self.theme, self.is_review_attention_open()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.toggle_review_attention_panel(),
                        Text {
                            style: review_sabi_toggle_text(self.theme, self.is_review_attention_open(), self.review_attention_tone()),
                            "{self.review_attention_badge_text()}"
                        }
                    }
                    Button {
                        name: review_sabi_override_btn,
                        show: self.review_has_overrides(),
                        style: review_sabi_override_btn(self.theme),
                        click => self.open_review_attention_panel(),
                        Text { style: review_sabi_override_text(self.theme), "{self.review_override_badge_text()}" }
                    }
                    Column {
                        show: self.review_phase_visible(),
                        style: review_sabi_pill(self.theme, self.review_phase_tone()),
                        Text { style: review_sabi_pill_text(self.theme, self.review_phase_tone()), "{self.review_phase_label()}" }
                    }
                    Column { style: spacer }
                    Text { style: review_sabi_cadence_text(self.theme), "{self.review_cadence_label()}" }
                }
                Column { style: horizontal_rim(self.header_rim()) }
                Scroll { ..,
                    name: review_diff_scroll,
                    style: review_scroll_body(self.theme, self.stage_well_width_pixels()),
                    Column {
                        name: review_cost_panel,
                        show: self.is_review_cost_open(),
                        style: review_sabi_card(self.theme),
                        Row { style: review_sabi_card_header(self.theme),
                            Text { style: xray_headline(self.theme), "{self.review_cost_header_title()}" }
                            Column { style: spacer }
                            Button {
                                style: review_sabi_toggle_btn(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.toggle_review_cost_panel(),
                                Text { style: review_sabi_note(self.theme), "Hide" }
                            }
                        }
                        Column { style: horizontal_rim(self.deck_rim()) }
                        Column {
                            show: !self.review_cost_has_rows(),
                            style: review_sabi_list,
                            Text {
                                style: review_sabi_note(self.theme),
                                "No .cost.ledger emitted for this patch yet — compile with Sabi Cost enabled to verify bounds."
                            }
                        }
                        Grid {
                            name: review_cost_list,
                            show: self.review_cost_has_rows(),
                            style: review_sabi_grid_list,
                            items: self.review_cost_rows() as entry key entry.id,
                            Column { style: review_sabi_row(self.theme),
                                Row { style: review_sabi_row_top,
                                    Text { style: review_sabi_fn_name(self.theme), text: entry.fn_id }
                                    Column { style: spacer }
                                    Column { style: review_sabi_pill(self.theme, entry.tone),
                                        Text { style: review_sabi_pill_text(self.theme, entry.tone), text: entry.tier_label }
                                    }
                                    Text { show: entry.has_cert, style: review_sabi_cert(self.theme), text: entry.cert_prefix }
                                }
                                Text { style: review_sabi_bounds(self.theme), text: entry.bounds }
                            }
                        }
                    }
                    Column {
                        name: review_attention_panel,
                        show: self.is_review_attention_open(),
                        style: review_sabi_card(self.theme),
                        Row { style: review_sabi_card_header(self.theme),
                            Text { style: xray_headline(self.theme), "{self.review_attention_header_title()}" }
                            Column {
                                show: self.review_phase_visible(),
                                style: review_sabi_pill(self.theme, self.review_phase_tone()),
                                Text { style: review_sabi_pill_text(self.theme, self.review_phase_tone()), "{self.review_phase_label()}" }
                            }
                            Column { style: spacer }
                            Button {
                                style: review_sabi_toggle_btn(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.toggle_review_attention_panel(),
                                Text { style: review_sabi_note(self.theme), "Hide" }
                            }
                        }
                        Column { style: horizontal_rim(self.deck_rim()) }
                        Column {
                            show: !self.review_attention_has_rows(),
                            style: review_sabi_list,
                            Text {
                                style: review_sabi_note(self.theme),
                                "No Sabi Attention findings recorded on this patch."
                            }
                        }
                        Grid {
                            name: review_attention_list,
                            show: self.review_attention_has_rows(),
                            style: review_sabi_grid_list,
                            items: self.review_attention_rows() as item key item.id,
                            Column { style: review_sabi_row(self.theme),
                                Row { style: review_sabi_row_top,
                                    Column { style: review_sabi_pill(self.theme, item.role_tone),
                                        Text { style: review_sabi_pill_text(self.theme, item.role_tone), text: item.role_label }
                                    }
                                    Column { style: review_sabi_pill(self.theme, item.resolution_tone),
                                        Text { style: review_sabi_pill_text(self.theme, item.resolution_tone), text: item.resolution_label }
                                    }
                                    Text { show: item.has_location, style: review_sabi_fn_name(self.theme), text: item.location }
                                    Column { style: spacer }
                                    Text { style: review_sabi_cert(self.theme), text: item.score_label }
                                }
                                Column { style: review_md_body,
                                    Markdown {
                                        blocks: item.summary_blocks,
                                        prose: self.prose_style(),
                                        images: self.empty_images(),
                                        link => self.link_clicked(),
                                    }
                                }
                                Column {
                                    show: item.has_override_reason,
                                    style: review_sabi_override_callout(self.theme),
                                    Column { style: review_md_body,
                                        Markdown {
                                            blocks: item.override_blocks,
                                            prose: self.review_override_prose(),
                                            images: self.empty_images(),
                                            link => self.link_clicked(),
                                        }
                                    }
                                }
                                Column {
                                    show: item.has_detail_trail,
                                    style: review_md_body,
                                    Markdown {
                                        blocks: item.detail_blocks,
                                        prose: self.review_note_prose(),
                                        images: self.empty_images(),
                                        link => self.link_clicked(),
                                    }
                                }
                                Row { style: review_verdict_row,
                                    Button {
                                        style: review_verdict_btn(self.theme, item.verdict_helpful, SabiTone::Clean) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                        click => self.mark_attention_helpful(item.id),
                                        Text { style: review_verdict_text(self.theme, item.verdict_helpful, SabiTone::Clean), "Helpful" }
                                    }
                                    Button {
                                        style: review_verdict_btn(self.theme, item.verdict_noise, SabiTone::Danger) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                        click => self.mark_attention_noise(item.id),
                                        Text { style: review_verdict_text(self.theme, item.verdict_noise, SabiTone::Danger), "Noise" }
                                    }
                                    Button {
                                        style: review_verdict_btn(self.theme, item.verdict_taste, SabiTone::Warn) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                        click => self.mark_attention_taste(item.id),
                                        Text { style: review_verdict_text(self.theme, item.verdict_taste, SabiTone::Warn), "Taste" }
                                    }
                                }
                            }
                        }
                    }
                    Column { style: review_md_card(self.theme),
                        Text { style: review_section_label(self.theme), "SUMMARY" }
                        Column { style: review_md_body,
                            Markdown {
                                blocks: self.review_markdown_blocks(),
                                prose: self.prose_style(),
                                images: self.empty_images(),
                                link => self.link_clicked(),
                            }
                        }
                    }
                    Column { style: review_diff_card(self.theme),
                        Row { style: review_diff_header(self.theme),
                            Text { style: xray_headline(self.theme), "FILES CHANGED · {self.review_patch_files()}" }
                            Column { style: spacer }
                            Text { style: queue_filter_meta(self.theme), "Click file to fold · + to pin line to chat" }
                        }
                        Column { style: horizontal_rim(self.deck_rim()) }
                        Column {
                            name: review_diff_list,
                            style: queue_list,
                            items: self.review_collapsible_rows() as row key row.id,
                            Column { style: queue_list,
                                Button {
                                    show: row.is_file_header,
                                    style: review_file_header_btn(self.theme),
                                    click => self.toggle_review_file_section(row.file_index),
                                    Row { style: queue_card_top_row,
                                        Svg { ..,
                                            show: row.collapsed,
                                            style: tool_chevron(self.chevron_colour()),
                                            source: self.icon(Icon::ChevronRight),
                                            fit: PictureFit::Contain,
                                        }
                                        Svg { ..,
                                            show: !row.collapsed,
                                            style: tool_chevron(self.chevron_colour()),
                                            source: self.icon(Icon::ChevronDown),
                                            fit: PictureFit::Contain,
                                        }
                                        Text { style: review_file_header_text(self.theme), text: row.file_path }
                                        Column { style: spacer }
                                        Text { style: patch_diff_add_text(self.theme), text: row.added_label }
                                        Text { style: patch_diff_del_text(self.theme), text: row.removed_label }
                                    }
                                }
                                Row {
                                    show: !row.is_file_header,
                                    style: review_diff_line(self.theme, row.kind),
                                    Button {
                                        show: row.can_pin,
                                        style: review_diff_pin_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                        click => self.pin_review_line(row.id),
                                        Text { style: review_diff_pin_text(self.theme), "+" }
                                    }
                                    Column { show: !row.can_pin, style: review_diff_pin_spacer }
                                    Text { style: review_diff_gutter(self.theme), text: row.gutter }
                                    Text { style: review_diff_text(self.theme, row.kind), text: row.text }
                                }
                            }
                        }
                    }
                }
            }
            Row {
                name: sidebar,
                show: self.right_panel_open(),
                style: rail_or_void_shell(
                    self.theme,
                    self.rail_left_pixels(),
                    self.rail_or_void_width_pixels(),
                    false,
                    self.state.placement(),
                    self.anchor,
                    false,
                ),
                ResizeHandle {
                    name: rail_resize_left,
                    show: self.show_left_rail_rim(),
                    style: rail_resize_handle,
                    colour: self.resize_handle_colour(),
                    hover_colour: self.resize_handle_hover_colour(),
                    action => self.on_rail_resize(),
                }
                Column { style: rail_or_void_body(false),
                    Row { name: right_panel_tabs, style: right_panel_header(self.theme),
                        Row { style: drawer_tab_strip(self.theme),
                            Button {
                                name: panel_tab_chat,
                                style: drawer_tab_btn(self.theme, self.is_drawer_chat()) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.select_drawer_chat(),
                                Text { style: drawer_tab_text(self.theme, self.is_drawer_chat()), "Chat" }
                            }
                            Button {
                                name: panel_tab_queue,
                                style: drawer_tab_btn(self.theme, self.is_drawer_queue()) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.select_drawer_queue(),
                                Row { style: queue_card_top_row,
                                    Text { style: drawer_tab_text(self.theme, self.is_drawer_queue()), "Queue" }
                                    Column { show: self.show_queue_count_badge(), style: queue_drawer_tab_badge(self.theme),
                                        Text { style: queue_drawer_tab_badge_text(self.theme), "{self.queue_count_badge_text()}" }
                                    }
                                }
                            }
                            Button {
                                name: panel_tab_files,
                                style: drawer_tab_btn(self.theme, self.is_drawer_files()) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.select_drawer_files(),
                                Text { style: drawer_tab_text(self.theme, self.is_drawer_files()), "Files" }
                            }
                            Button {
                                name: panel_tab_export,
                                style: drawer_tab_btn(self.theme, self.is_drawer_export()) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.select_drawer_export(),
                                Text { style: drawer_tab_text(self.theme, self.is_drawer_export()), "Export" }
                            }
                        }
                        Column { style: spacer }
                    }
                    Column { style: horizontal_rim(self.header_rim()) }
                    Column {
                        name: panel_chat_body,
                        show: self.is_drawer_chat(),
                        style: right_panel_tab_body(),
                        Stack {
                            name: void_hero_stamp,
                            show: self.show_void_hero(),
                            style: void_hero_blossom,
                            Svg { .., style: stamp_layer(VOID_HERO_STAMP, self.stamp_frame_colour()), source: self.hero_seal(), fit: PictureFit::Contain }
                            Svg { style: stamp_layer(VOID_HERO_STAMP, self.stamp_blossom_colour()), source: self.blossom(), fit: PictureFit::Contain, angle: self.bloom_angle() }
                            Svg { style: stamp_layer(VOID_HERO_STAMP, self.stamp_heart_colour()), source: self.stamens(), fit: PictureFit::Contain, angle: self.heart_angle() }
                        }
                        Column { show: self.show_preview_banner(),
                            Row { style: preview_banner(self.theme),
                                Text { style: preview_banner_text(self.theme), "{self.preview_banner_text()}" }
                                Button {
                                    name: stop_preview_btn,
                                    style: preview_stop_btn(self.theme),
                                    click => self.set_review_mode_diff(),
                                    Text { style: preview_stop_text(self.theme), "Back to Diff" }
                                }
                                Button {
                                    show: self.has_open_review_tab(),
                                    style: review_merge_btn(self.theme, self.review_patch_clean()),
                                    click => self.merge_open_review_patch(),
                                    Text { style: review_merge_text(self.theme, self.review_patch_clean()), "{self.review_merge_action_label()}" }
                                }
                            }
                            Column { style: horizontal_rim(self.banner_rim()) }
                        }
                        Column {
                            name: agent_bar_wrap,
                            show: self.show_agent_bar(),
                            Row { name: agent_bar, style: agent_bar(self.theme),
                                Row {
                                    name: agent_tabs_strip,
                                    style: agent_tabs_row(),
                                    items: self.open_agent_tab_items() as tab key tab.key,
                                    Popup { ..,
                                        trigger: Trigger::Secondary,
                                        side: Side::Below,
                                        inside: Inside::Closes,
                                        Row { style: agent_tab_shell(self.theme, tab.active) {
                                                hover_background: self.sidebar_hover_bg(),
                                                press_background: self.sidebar_press_bg(),
                                            },
                                            Button {
                                                style: agent_tab_select_btn(),
                                                click => self.select_agent_tab(tab.key),
                                                Row { style: agent_tab_select_btn(),
                                                    Column { style: status_dot(tab.dot_colour) }
                                                    Text { style: agent_tab_title(self.theme, tab.active), text: tab.title }
                                                }
                                            }
                                            Popup { ..,
                                                show: tab.show_more_btn,
                                                side: Side::Below,
                                                inside: Inside::Closes,
                                                style: agent_tab_inline_btn() {
                                                    hover_background: self.sidebar_hover_bg(),
                                                    press_background: self.sidebar_press_bg(),
                                                },
                                                Svg { .., style: tiny_glyph_slot(self.chevron_colour()), source: self.mark_more_horizontal(), fit: PictureFit::Contain }
                                                Column {
                                                    style: agent_dropdown_panel(self.theme),
                                                    Row { style: agent_context_branch_header(self.theme),
                                                        Svg { .., style: tiny_glyph_slot(self.chevron_colour()), source: self.mark_git_branch(), fit: PictureFit::Contain }
                                                        Text { style: agent_context_branch_text(self.theme), text: tab.branch_label }
                                                    }
                                                    Column { style: horizontal_rim(self.header_rim()) }
                                                    Button {
                                                        show: tab.can_manage_live,
                                                        style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                        click => self.rename_agent_tab(tab.key),
                                                        Text { style: agent_dropdown_label(self.theme, false), "Rename chat" }
                                                    }
                                                    Button {
                                                        show: tab.can_manage_live,
                                                        style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                        click => self.compact_agent_tab(tab.key),
                                                        Text { style: agent_dropdown_label(self.theme, false), "Compact context" }
                                                    }
                                                    Button {
                                                        style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                        click => self.close_agent_tab_clicked(tab.key),
                                                        Text { style: agent_dropdown_label(self.theme, false), "Hibernate & close tab" }
                                                    }
                                                    Button {
                                                        show: tab.can_manage_live,
                                                        style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                        click => self.toggle_archive_agent_tab(tab.key),
                                                        Text { style: agent_dropdown_label(self.theme, false), "Archive chat" }
                                                    }
                                                }
                                            }
                                            Button {
                                                show: tab.can_close,
                                                style: agent_tab_inline_btn() {
                                                    hover_background: self.sidebar_hover_bg(),
                                                    press_background: self.sidebar_press_bg(),
                                                },
                                                click => self.close_agent_tab_clicked(tab.key),
                                                Text { style: remove_x_text(self.theme), "×" }
                                            }
                                        }
                                        Column {
                                            style: agent_dropdown_panel(self.theme),
                                            Row { style: agent_context_branch_header(self.theme),
                                                Svg { .., style: tiny_glyph_slot(self.chevron_colour()), source: self.mark_git_branch(), fit: PictureFit::Contain }
                                                Text { style: agent_context_branch_text(self.theme), text: tab.branch_label }
                                            }
                                            Column { style: horizontal_rim(self.header_rim()) }
                                            Button {
                                                show: tab.can_manage_live,
                                                style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                click => self.rename_agent_tab(tab.key),
                                                Text { style: agent_dropdown_label(self.theme, false), "Rename chat" }
                                            }
                                            Button {
                                                show: tab.can_manage_live,
                                                style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                click => self.compact_agent_tab(tab.key),
                                                Text { style: agent_dropdown_label(self.theme, false), "Compact context" }
                                            }
                                            Button {
                                                show: tab.can_close,
                                                style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                click => self.close_agent_tab_clicked(tab.key),
                                                Text { style: agent_dropdown_label(self.theme, false), "Hibernate & close tab" }
                                            }
                                            Button {
                                                show: tab.can_manage_live,
                                                style: agent_dropdown_row(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                click => self.toggle_archive_agent_tab(tab.key),
                                                Text { style: agent_dropdown_label(self.theme, false), "Archive chat" }
                                            }
                                        }
                                    }
                                }
                                Tooltip { side: Side::Below, delay: self.tip_delay(),
                                    Button {
                                        name: agent_new_btn,
                                        style: agent_bar_icon_btn(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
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
                                        style: agent_bar_icon_btn(self.theme, self.agent_history_popover_open()) {
                                            hover_background: self.sidebar_hover_bg(),
                                            press_background: self.sidebar_press_bg(),
                                        },
                                        Svg { .., style: compact_glyph_slot(self.chevron_colour()), source: self.mark_history(), fit: PictureFit::Contain }
                                        Column {
                                            name: agent_history_popover,
                                            style: agent_history_popover_panel(self.theme),
                                            Text { style: dropdown_caption(self.theme), "CHAT HISTORY" }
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
                                                    style: agent_dropdown_row(self.theme, false) {
                                                        hover_background: self.sidebar_hover_bg(),
                                                        press_background: self.sidebar_press_bg(),
                                                    },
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
                        Row {
                            name: agent_rename_bar,
                            show: self.is_renaming_agent(),
                            style: agent_rename_bar(self.theme),
                            TextInput {
                                name: agent_rename_input,
                                style: agent_rename_input(self.theme),
                                text: self.agent_rename_draft(),
                                most_lines: 1,
                                enter: Enter::Submits,
                                change => self.typed_agent_rename(),
                                submit => self.submit_agent_rename(),
                                blur: Raises::Nothing,
                            }
                            Button {
                                style: agent_notice_action_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.submit_agent_rename(),
                                Text { style: agent_dropdown_label(self.theme, true), "Save" }
                            }
                            Button {
                                style: queue_inline_x_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.cancel_agent_rename(),
                                Text { style: remove_x_text(self.theme), "×" }
                            }
                        }
                        Row {
                            name: agent_notice_banner,
                            show: self.show_agent_notice_banner(),
                            style: agent_notice_banner(self.theme, self.agent_notice_severe()),
                            Text { style: agent_notice_text(self.theme, self.agent_notice_severe()), "{self.agent_notice_text()}" }
                            Button {
                                name: agent_notice_action_btn,
                                show: self.show_agent_notice_action(),
                                style: agent_notice_action_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.recover_agent_clicked(),
                                Text { style: agent_dropdown_label(self.theme, true), "{self.agent_notice_action_label()}" }
                            }
                        }
                    }
                    Column { style: chat_zone(false),
                        Column { show: self.show_docked_empty_state(), style: empty_state_wrap,
                            Column { style: empty_state_card(self.theme),
                                Text {
                                    style: empty_state_title(self.theme),
                                    "{self.empty_state_title_label()}"
                                }
                                Text {
                                    style: empty_state_body(self.theme),
                                    "{self.empty_state_body_label()}"
                                }
                                Text {
                                    style: empty_state_hint(self.theme),
                                    "{self.empty_state_hint_label()}"
                                }
                            }
                        }
                        Scroll { ..,
                            name: chat_col,
                            show: !self.thread.is_empty(),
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
                                    Column { style: md_bubble_body,
                                        Markdown {
                                            blocks: msg.blocks,
                                            prose: self.prose_style(),
                                            images: self.empty_images(),
                                            link => self.link_clicked(),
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
                                        Button { style: tool_header, click => self.toggle_tools(msg.id),
                                            Row { style: tool_header_row,
                                                Svg { .., style: tool_chevron(self.chevron_colour()), source: self.fold_chevron(msg.tools_open), fit: PictureFit::Contain }
                                                Text { style: tool_header_text(self.theme), text: msg.tools_title }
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
                                    }
                                }
                                Column { show: msg.is_note, style: aside_slot(self.card_width()),
                                    RopeText { style: note_text(self.theme), text: msg.text }
                                }
                            }
                        }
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
                                    style: agent_bar_icon_btn(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                    click => self.pop_agent_card_to_stage(agent.id),
                                    Svg { .., style: compact_glyph_slot(self.agent_pop_glyph_colour()), source: self.mark_pop_out(), fit: PictureFit::Contain }
                                }
                            }
                        }
                    }
                    Column {
                        name: card,
                        show: !self.is_active_agent_readonly(),
                        style: composer_dock(self.theme, false),
                        Column { style: horizontal_rim(self.composer_rim()) }
                        Column { style: composer_dock_inner(false),
                            Row {
                                name: markup_chips,
                                show: self.has_attachments(),
                                style: markup_chips_row,
                                items: self.attachment_chips() as chip key chip.id,
                                Tooltip { side: Side::Above, delay: self.tip_delay(),
                                    Row { style: markup_chip(self.theme),
                                        Column { show: chip.has_dot, style: status_dot(chip.dot_colour) }
                                        Svg { .., show: chip.show_icon, style: chip_glyph_slot(self.theme), source: self.icon(chip.icon), fit: PictureFit::Contain }
                                        Text { style: markup_chip_label(self.theme), text: chip.label }
                                        Button {
                                            style: markup_chip_remove_btn(self.theme),
                                            click => self.remove_attachment_chip(chip.id),
                                            Text { style: remove_x_text(self.theme), "x" }
                                        }
                                    }
                                    Column { style: tool_tip(self.theme),
                                        Text { style: tip_text(self.theme), text: chip.title }
                                        Text { style: tip_detail(self.theme), text: chip.detail }
                                    }
                                }
                            }
                            Column { show: self.show_markup_chips_divider(), style: horizontal_rim(self.deck_rim()) }
                            Column { style: card_halo(self.theme, false),
                                Column { style: composer_card(self.theme, false),
                                    Row { show: self.show_void_floating_chrome(), style: card_rim,
                                        GripHandle {
                                            name: grip,
                                            style: grip_slot,
                                            colour: self.grip_colour(),
                                            hover_colour: self.grip_hover_colour(),
                                            action => self.on_grip_drag(),
                                        }
                                    }
                                    Row { style: composer_utility_bar,
                                        Row { style: composer_markup_row,
                                            Tooltip { show: !self.paint_open(), side: Side::Above, delay: self.tip_delay(),
                                                Button {
                                                    name: pen_trigger,
                                                    style: tool_style(self.theme, false),
                                                    click => self.toggle_paint(),
                                                    Svg { .., style: glyph_slot(self.pen_colour()), source: self.icon(Icon::Pen), fit: PictureFit::Contain }
                                                }
                                                Column { style: tip_box(self.theme),
                                                    Text { style: tip_text(self.theme), "Paint (Pen, Arrow, Box)" }
                                                }
                                            }
                                            Row { show: self.paint_open(), style: paint_drawer(self.theme),
                                                Tooltip { side: Side::Above, delay: self.tip_delay(),
                                                    Button { name: pen_btn, style: drawer_tool_style(self.theme, self.is_pen()), click => self.select_pen(),
                                                        Svg { .., style: compact_glyph_slot(self.pen_colour()), source: self.icon(Icon::Pen), fit: PictureFit::Contain }
                                                    }
                                                    Column { style: tip_box(self.theme), Text { style: tip_text(self.theme), "Pen (click again to close)" } }
                                                }
                                                Tooltip { side: Side::Above, delay: self.tip_delay(),
                                                    Button { name: arrow_btn, style: drawer_tool_style(self.theme, self.is_arrow()), click => self.select_arrow(),
                                                        Svg { .., style: compact_glyph_slot(self.arrow_colour()), source: self.icon(Icon::Arrow), fit: PictureFit::Contain }
                                                    }
                                                    Column { style: tip_box(self.theme), Text { style: tip_text(self.theme), "Arrow" } }
                                                }
                                                Tooltip { side: Side::Above, delay: self.tip_delay(),
                                                    Button { name: box_btn, style: drawer_tool_style(self.theme, self.is_box()), click => self.select_box(),
                                                        Svg { .., style: compact_glyph_slot(self.box_colour()), source: self.icon(Icon::Box), fit: PictureFit::Contain }
                                                    }
                                                    Column { style: tip_box(self.theme), Text { style: tip_text(self.theme), "Box" } }
                                                }
                                                Column { style: drawer_sep(self.theme) }
                                                Button { style: swatch_btn(self.theme, 0, self.ink_is_0()), click => self.pick_ink_0() }
                                                Button { style: swatch_btn(self.theme, 1, self.ink_is_1()), click => self.pick_ink_1() }
                                                Button { style: swatch_btn(self.theme, 2, self.ink_is_2()), click => self.pick_ink_2() }
                                                Button { style: swatch_btn(self.theme, 3, self.ink_is_3()), click => self.pick_ink_3() }
                                            }
                                            Tooltip { side: Side::Above, delay: self.tip_delay(),
                                                Button {
                                                    name: pin_btn,
                                                    style: tool_style(self.theme, self.is_pick()),
                                                    click => self.toggle_pick(),
                                                    Svg { .., style: glyph_slot(self.pick_colour()), source: self.icon(Icon::Pin), fit: PictureFit::Contain }
                                                }
                                                Column { style: tip_box(self.theme),
                                                    Text { style: tip_text(self.theme), "Drop spatial pin (:pin_N:)" }
                                                }
                                            }
                                            Tooltip { side: Side::Above, delay: self.tip_delay(),
                                                Button {
                                                    name: inspect_btn,
                                                    style: tool_style(self.theme, self.is_inspect()),
                                                    click => self.toggle_inspect(),
                                                    Svg { .., style: glyph_slot(self.inspect_colour()), source: self.icon(Icon::Inspect), fit: PictureFit::Contain }
                                                }
                                                Column { style: tip_box(self.theme),
                                                    Text { style: tip_text(self.theme), "UI X-Ray (or hold Alt anywhere)" }
                                                }
                                            }
                                            Tooltip { show: self.show_inline_undo_btn(), side: Side::Above, delay: self.tip_delay(),
                                                Button {
                                                    name: undo_btn,
                                                    style: tool_style(self.theme, false),
                                                    click => self.undo_last_stroke(),
                                                    Svg { .., style: glyph_slot(self.clear_icon_colour()), source: self.icon(Icon::ArrowLeft), fit: PictureFit::Contain }
                                                }
                                                Column { style: tip_box(self.theme),
                                                    Text { style: tip_text(self.theme), "Undo last stroke (Cmd+Z)" }
                                                }
                                            }
                                            Tooltip { show: self.show_inline_clear_btn(), side: Side::Above, delay: self.tip_delay(),
                                                Button {
                                                    name: clear_btn,
                                                    style: tool_style(self.theme, false),
                                                    click => self.clear_markup(),
                                                    Svg { .., style: glyph_slot(self.clear_icon_colour()), source: self.icon(Icon::Clear), fit: PictureFit::Contain }
                                                }
                                                Column { style: tip_box(self.theme),
                                                    Text { style: tip_text(self.theme), "Clear paint, pins, and recordings" }
                                                }
                                            }
                                        }
                                        Column { style: spacer }
                                        Row {
                                            name: stage_transport,
                                            show: self.is_on_playable_stage(),
                                            style: composer_transport_row,
                                            Tooltip { side: Side::Above, delay: self.tip_delay(),
                                                Button {
                                                    name: pause_btn,
                                                    style: transport_icon_btn(self.theme, self.active_stage_paused()),
                                                    click => self.toggle_stage_paused(),
                                                    Svg { ..,
                                                        style: compact_glyph_slot(self.play_pause_icon_colour()),
                                                        source: self.play_pause_icon(),
                                                        fit: PictureFit::Contain,
                                                    }
                                                }
                                                Column { style: tip_box(self.theme),
                                                    Text { style: tip_text(self.theme), "{self.pause_tooltip()}" }
                                                }
                                            }
                                            Tooltip { side: Side::Above, delay: self.tip_delay(),
                                                Button {
                                                    name: rec_btn,
                                                    style: composer_rec_dot_btn(self.theme, self.is_recording()),
                                                    click => self.toggle_step_recording(),
                                                    Column { style: status_dot(self.rec_dot_colour()) }
                                                }
                                                Column { style: tip_box(self.theme),
                                                    Text { style: tip_text(self.theme), "{self.rec_tooltip()}" }
                                                }
                                            }
                                            Tooltip { show: self.show_composer_step_buttons(), side: Side::Above, delay: self.tip_delay(),
                                                Button {
                                                    name: step_btn,
                                                    style: composer_step_btn(self.theme),
                                                    click => self.step_stage_once(),
                                                    Text { style: transport_text(self.theme, false), "+1" }
                                                }
                                                Column { style: tip_box(self.theme),
                                                    Text { style: tip_text(self.theme), "Step 1 fixed 16ms frame" }
                                                }
                                            }
                                            Tooltip { show: self.show_composer_step_buttons(), side: Side::Above, delay: self.tip_delay(),
                                                Button {
                                                    name: step_five_btn,
                                                    style: composer_step_btn(self.theme),
                                                    click => self.step_stage_five(),
                                                    Text { style: transport_text(self.theme, false), "+5" }
                                                }
                                                Column { style: tip_box(self.theme),
                                                    Text { style: tip_text(self.theme), "Step 5 fixed 16ms frames" }
                                                }
                                            }
                                            Tooltip { show: self.show_composer_step_buttons(), side: Side::Above, delay: self.tip_delay(),
                                                Button {
                                                    name: step_thirty_btn,
                                                    style: composer_step_btn(self.theme),
                                                    click => self.step_stage_thirty(),
                                                    Text { style: transport_text(self.theme, false), "+30" }
                                                }
                                                Column { style: tip_box(self.theme),
                                                    Text { style: tip_text(self.theme), "Step 30 fixed frames (0.5s)" }
                                                }
                                            }
                                        }
                                    }
                                    Column { style: horizontal_rim(self.deck_rim()) }
                                    Row { name: input_well, style: input_well(self.theme),
                                        Column { style: well_body,
                                            Stack { show: self.is_markdown_raw(), style: field,
                                                TextInput {
                                                    name: prompt,
                                                    style: prompt_input(self.theme),
                                                    text: String::from(self.state.draft()),
                                                    most_lines: 6,
                                                    enter: Enter::Submits,
                                                    change => self.typed(),
                                                    submit => self.submitted(),
                                                    blur: Raises::Nothing,
                                                }
                                                Text {
                                                    show: self.state.draft().is_empty(),
                                                    style: placeholder(self.theme),
                                                    "{self.prompt_placeholder()}"
                                                }
                                            }
                                            Scroll { .., show: self.is_markdown_rendered(), style: md_preview_scroll(self.theme),
                                                Button { style: md_preview, click => self.edit_markdown(),
                                                    Text {
                                                        show: self.state.draft().is_empty(),
                                                        style: placeholder(self.theme),
                                                        "{self.prompt_placeholder()}"
                                                    }
                                                    Column { show: self.state.has_draft(), style: md_body,
                                                        Markdown {
                                                            blocks: self.draft_blocks(),
                                                            prose: self.prose_style(),
                                                            images: self.empty_images(),
                                                            link => self.link_clicked(),
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        Tooltip { side: Side::Above, delay: self.tip_delay(),
                                            Button {
                                                name: md_btn,
                                                style: md_style(self.theme, self.is_markdown_rendered()),
                                                click => self.toggle_markdown(),
                                                Text { style: md_label(self.theme, self.is_markdown_rendered()), "MD" }
                                            }
                                            Column { style: tip_box(self.theme),
                                                Text { style: tip_text(self.theme), "Toggle Markdown edit / rendered preview" }
                                            }
                                        }
                                    }
                                    Row { style: composer_bar,
                                        Row { style: composer_config_cluster,
                                            Tooltip { side: Side::Above, delay: self.tip_delay(),
                                                Popup { ..,
                                                    name: provider_btn,
                                                    side: Side::Above,
                                                    inside: Inside::Closes,
                                                    style: provider_chip_btn(self.theme, self.is_active_provider_locked()) {
                                                        hover_background: self.sidebar_hover_bg(),
                                                        press_background: self.sidebar_press_bg(),
                                                    },
                                                    Row { style: stage_picker_row,
                                                        Text { style: provider_chip_text(self.theme, self.is_active_provider_locked()), "{self.composer_provider_label()}" }
                                                        Svg { ..,
                                                            show: !self.is_active_provider_locked(),
                                                            style: tool_chevron(self.chevron_colour()),
                                                            source: self.icon(Icon::ChevronDown),
                                                            fit: PictureFit::Contain,
                                                        }
                                                    }
                                                    Column {
                                                        name: provider_popover,
                                                        style: effort_popover_panel(self.theme),
                                                        Text { style: dropdown_caption(self.theme), "PROVIDER" }
                                                        Column {
                                                            name: profile_picker_list,
                                                            style: dropdown_list,
                                                            items: self.profile_picker_items() as item key item.id,
                                                            Button {
                                                                style: effort_option_btn(self.theme, item.active),
                                                                click => self.select_profile_option(item.id),
                                                                Text { style: prefs_option_text(self.theme, item.active), text: item.label }
                                                            }
                                                        }
                                                    }
                                                }
                                                Column { style: tip_box(self.theme),
                                                    Text { style: tip_text(self.theme), "Provider (editable before first send)" }
                                                }
                                            }
                                            Tooltip { side: Side::Above, delay: self.tip_delay(),
                                                Popup { ..,
                                                    name: effort_btn,
                                                    side: Side::Above,
                                                    inside: Inside::Closes,
                                                    style: model_effort_btn {
                                                        hover_background: self.sidebar_hover_bg(),
                                                        press_background: self.sidebar_press_bg(),
                                                    },
                                                    Row { style: stage_picker_row,
                                                        Text { style: model_primary_text(self.theme), "{self.composer_model_label()}" }
                                                        Text { style: effort_muted_text(self.theme), "{self.composer_effort_label()}" }
                                                        Svg { ..,
                                                            style: tool_chevron(self.chevron_colour()),
                                                            source: self.icon(Icon::ChevronDown),
                                                            fit: PictureFit::Contain,
                                                        }
                                                    }
                                                    Column {
                                                        name: effort_popover,
                                                        style: effort_popover_panel(self.theme),
                                                        Text { style: dropdown_caption(self.theme), "MODEL · HOVER FOR EFFORT" }
                                                        Column {
                                                            name: model_picker_list,
                                                            style: dropdown_list,
                                                            items: self.model_submenu_items() as item key item.id,
                                                            Popup { ..,
                                                                trigger: Trigger::Hover,
                                                                side: Side::Right,
                                                                inside: Inside::Closes,
                                                                style: full_width_popup,
                                                                Button {
                                                                    style: effort_option_btn(self.theme, item.active),
                                                                    click => self.select_model_direct(item.id),
                                                                    Row { style: project_row_inner,
                                                                        Text { style: prefs_option_text(self.theme, item.active), text: item.label }
                                                                        Column { style: spacer }
                                                                        Svg { ..,
                                                                            style: tiny_glyph_slot(self.chevron_colour()),
                                                                            source: self.icon(Icon::ChevronRight),
                                                                            fit: PictureFit::Contain,
                                                                        }
                                                                    }
                                                                }
                                                                Column {
                                                                    style: effort_submenu_panel(self.theme),
                                                                    Text { style: dropdown_caption(self.theme), "EFFORT" }
                                                                    Button {
                                                                        style: effort_option_btn(self.theme, item.effort_high_active),
                                                                        click => self.select_model_effort(item.high_key),
                                                                        Text { style: prefs_option_text(self.theme, item.effort_high_active), "High · Deep reasoning" }
                                                                    }
                                                                    Button {
                                                                        style: effort_option_btn(self.theme, item.effort_med_active),
                                                                        click => self.select_model_effort(item.med_key),
                                                                        Text { style: prefs_option_text(self.theme, item.effort_med_active), "Med · Balanced" }
                                                                    }
                                                                    Button {
                                                                        style: effort_option_btn(self.theme, item.effort_low_active),
                                                                        click => self.select_model_effort(item.low_key),
                                                                        Text { style: prefs_option_text(self.theme, item.effort_low_active), "Low · Fast replies" }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                                Column { style: tip_box(self.theme),
                                                    Text { style: tip_text(self.theme), "Select model (hover to pick effort)" }
                                                }
                                            }
                                        }
                                        Column { style: spacer }
                                        Tooltip { side: Side::Above, delay: self.tip_delay(),
                                            Button {
                                                name: submit_btn,
                                                style: submit_style(self.theme, self.ready_to_send(), self.show_stop_button()),
                                                click => self.submitted(),
                                                Svg { ..,
                                                    show: self.show_send_icon(),
                                                    style: glyph_slot(self.submit_colour()),
                                                    source: self.icon(Icon::Send),
                                                    fit: PictureFit::Contain,
                                                }
                                                Column {
                                                    name: stop_icon,
                                                    show: self.show_stop_button(),
                                                    style: stop_square_icon(self.theme),
                                                }
                                            }
                                            Column { style: tip_box(self.theme),
                                                Text { style: tip_text(self.theme), "{self.submit_tooltip()}" }
                                            }
                                        }
                                    }
                                    Text {
                                        name: pending_config_caption,
                                        show: self.has_pending_config(),
                                        style: pending_config_badge_text(self.theme),
                                        "{self.pending_config_caption()}"
                                    }
                                }
                            }
                        }
                    }
                        Row {
                            name: agent_readonly_footer,
                            show: self.is_active_agent_readonly(),
                            style: agent_readonly_footer(self.theme),
                            Text { style: agent_notice_text(self.theme, false), "{self.readonly_footer_label()}" }
                            Button {
                                name: agent_readonly_action_btn,
                                style: agent_notice_action_btn(self.theme) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.readonly_footer_clicked(),
                                Text { style: agent_dropdown_label(self.theme, true), "{self.readonly_footer_action_label()}" }
                            }
                        }
                    }

                    Column {
                        show: self.is_drawer_queue(),
                        style: files_drawer_pane(self.queue_pane_width_pixels()),
                        Row { style: queue_filter_bar(self.theme),
                            Button {
                                name: queue_filter_all_btn,
                                style: queue_filter_btn(self.theme, self.is_queue_filter_all()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.set_queue_filter_all(),
                                Text { style: queue_filter_text(self.theme, self.is_queue_filter_all()), "All Projects" }
                            }
                            Button {
                                name: queue_filter_current_btn,
                                style: queue_filter_btn(self.theme, self.is_queue_filter_current()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.set_queue_filter_current(),
                                Text { style: queue_filter_text(self.theme, self.is_queue_filter_current()), "{self.queue_current_project_label()}" }
                            }
                            Column { style: spacer }
                            Text { style: queue_filter_meta(self.theme), "{self.queue_filter_meta_text()}" }
                        }
                        Column { style: horizontal_rim(self.header_rim()) }
                        Scroll { ..,
                            style: queue_pane_scroll(self.theme, self.queue_pane_width_pixels()),
                            Button {
                                name: queue_patches_toggle,
                                style: queue_section_toggle { hover_background: self.queue_patches_hover_bg(), press_background: self.queue_patches_press_bg() },
                                click => self.toggle_patches_section(),
                                Row { style: queue_section_toggle_row,
                                    Svg { ..,
                                        style: tiny_glyph_slot(self.muted_chevron_colour()),
                                        source: self.patches_fold_chevron(),
                                        fit: PictureFit::Contain,
                                    }
                                    Text { style: queue_section_toggle_text(self.theme, self.has_filtered_patches()), "{self.patch_section_title()}" }
                                }
                            }
                            Column {
                                name: patches_list,
                                show: self.patches_section_expanded(),
                                style: queue_list,
                                items: self.patch_items() as patch key patch.id,
                                Column { style: patch_row_card_style(self.theme, patch.reviewing, patch.previewing),
                                    Row { style: queue_card_top_row,
                                        Button {
                                            style: queue_row_trigger { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                            click => self.open_patch_review(patch.id),
                                            Column { style: queue_row_stack,
                                                Row { style: queue_card_top_row,
                                                    Column { style: merge_status_dot(patch.clean, self.theme) }
                                                    Text { style: queue_card_title(self.theme), text: patch.title }
                                                    Column { style: patch_status_pill(self.theme, patch.clean),
                                                        Text { style: patch_status_pill_text(self.theme, patch.clean), text: patch.merge_label }
                                                    }
                                                }
                                                Row { style: queue_row_meta,
                                                    Column { show: self.show_queue_stage_pills(), style: stage_tag(self.theme),
                                                        Text { style: stage_tag_text(self.theme), text: patch.stage }
                                                    }
                                                    Text { style: queue_card_files(self.theme), text: patch.files_touched }
                                                    Text { show: patch.has_diff_stats, style: patch_diff_add_text(self.theme), text: patch.added_label }
                                                    Text { show: patch.has_diff_stats, style: patch_diff_del_text(self.theme), text: patch.removed_label }
                                                    Text { show: patch.previewing, style: patch_previewing_style(self.theme), "· Previewing" }
                                                }
                                                Row { show: patch.has_sabi_row, style: queue_row_meta,
                                                    Column { show: patch.has_override_alert, style: patch_override_pill(self.theme),
                                                        Text { style: patch_override_pill_text(self.theme), text: patch.override_label }
                                                    }
                                                    Text { show: patch.has_sabi_meta, style: patch_sabi_meta(self.theme), text: patch.sabi_meta }
                                                }
                                            }
                                        }
                                        Tooltip { side: Side::Above, delay: self.tip_delay(),
                                            Button {
                                                style: queue_inline_x_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                click => self.discard_patch(patch.id),
                                                Text { style: remove_x_text(self.theme), "×" }
                                            }
                                            Column { style: tip_box(self.theme),
                                                Text { style: tip_text(self.theme), "Discard patch" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Column {
                        show: self.is_drawer_files(),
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

                    Column {
                        name: panel_export_body,
                        show: self.is_drawer_export(),
                        style: files_drawer_pane(self.queue_pane_width_pixels()),
                        Scroll { ..,
                            style: export_panel_scroll(self.theme),
                            Column { style: export_panel_body,
                                Text { style: bloom_section_label(self.theme), "{self.bloom_export_heading()}" }
                                Column {
                                    name: export_bloom_card,
                                    style: export_target_card(self.theme),
                                    Row { style: export_target_header_row,
                                        Text { style: export_target_title(self.theme), ".bloom Bundle" }
                                        Column { style: spacer }
                                        Row { style: export_live_badge(self.theme),
                                            Text { style: export_live_badge_text(self.theme), "Live" }
                                        }
                                    }
                                    Text { style: export_target_desc(self.theme), "{self.bloom_export_subtitle()}" }
                                    Row { style: bloom_mode_picker_row,
                                        Button {
                                            style: bloom_mode_chip(self.theme, self.bloom_export_mode_is(BundleMode::PlayOnly)) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                            click => self.select_export_bloom_play_only(),
                                            Text { style: bloom_mode_chip_text(self.theme, self.bloom_export_mode_is(BundleMode::PlayOnly)), "Play-Only" }
                                        }
                                        Button {
                                            style: bloom_mode_chip(self.theme, self.bloom_export_mode_is(BundleMode::Hybrid)) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                            click => self.select_export_bloom_hybrid(),
                                            Text { style: bloom_mode_chip_text(self.theme, self.bloom_export_mode_is(BundleMode::Hybrid)), "Hybrid" }
                                        }
                                        Button {
                                            style: bloom_mode_chip(self.theme, self.bloom_export_mode_is(BundleMode::SourceOnly)) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                            click => self.select_export_bloom_source_only(),
                                            Text { style: bloom_mode_chip_text(self.theme, self.bloom_export_mode_is(BundleMode::SourceOnly)), "Source" }
                                        }
                                    }
                                    Column { show: self.bloom_export_show_dir_input(), style: bloom_audit_list,
                                        Text { style: bloom_section_label(self.theme), "PROJECT DIRECTORY (BLOOM.TOML)" }
                                        Row { style: bloom_path_row,
                                            TextInput {
                                                name: bloom_export_dir_input,
                                                style: bloom_path_input(self.theme),
                                                text: self.bloom_export_dir_draft(),
                                                most_lines: 1,
                                                enter: Enter::Submits,
                                                change => self.typed_export_bloom_dir(),
                                                submit => self.submit_export_bloom(),
                                                blur: Raises::Nothing,
                                            }
                                            Button {
                                                name: bloom_export_dir_browse_btn,
                                                style: bloom_browse_btn(self.theme, self.bloom_export_dir_browse_enabled()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                                click => self.browse_export_bloom_dir(),
                                                Text { style: bloom_browse_btn_text(self.theme, self.bloom_export_dir_browse_enabled()), "{self.bloom_export_dir_browse_label()}" }
                                            }
                                        }
                                    }
                                    Text { style: bloom_section_label(self.theme), "OUTPUT FILE" }
                                    Row { style: bloom_path_row,
                                        TextInput {
                                            name: bloom_export_output_input,
                                            style: bloom_path_input(self.theme),
                                            text: self.bloom_export_output_draft(),
                                            most_lines: 1,
                                            enter: Enter::Submits,
                                            change => self.typed_export_bloom_output(),
                                            submit => self.submit_export_bloom(),
                                            blur: Raises::Nothing,
                                        }
                                        Button {
                                            name: bloom_export_output_browse_btn,
                                            style: bloom_browse_btn(self.theme, self.bloom_export_output_browse_enabled()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                            click => self.browse_export_bloom_output(),
                                            Text { style: bloom_browse_btn_text(self.theme, self.bloom_export_output_browse_enabled()), "{self.bloom_export_output_browse_label()}" }
                                        }
                                    }
                                    Text {
                                        show: self.bloom_export_has_status(),
                                        style: bloom_status_text(self.theme, self.bloom_export_is_error()),
                                        "{self.bloom_export_status()}"
                                    }
                                    Button {
                                        name: bloom_export_submit_btn,
                                        style: export_primary_btn(self.theme, self.bloom_export_can_submit()),
                                        click => self.submit_export_bloom(),
                                        Text { style: bloom_primary_btn_text(self.theme, self.bloom_export_can_submit()), "{self.bloom_export_submit_label()}" }
                                    }
                                }
                                Row { style: export_target_upcoming_card(self.theme),
                                    Column {
                                        Text { style: export_target_upcoming_title(self.theme), "Desktop App" }
                                        Text { style: export_target_desc(self.theme), "macOS · Windows · Linux" }
                                    }
                                    Column { style: spacer }
                                    Text { style: export_soon_tag(self.theme), "Soon" }
                                }
                                Row { style: export_target_upcoming_card(self.theme),
                                    Column {
                                        Text { style: export_target_upcoming_title(self.theme), "Web App" }
                                        Text { style: export_target_desc(self.theme), "Static WASM + WebGPU" }
                                    }
                                    Column { style: spacer }
                                    Text { style: export_soon_tag(self.theme), "Soon" }
                                }
                                Row { style: export_target_upcoming_card(self.theme),
                                    Column {
                                        Text { style: export_target_upcoming_title(self.theme), "Project Source Files" }
                                        Text { style: export_target_desc(self.theme), "Export workspace tree" }
                                    }
                                    Column { style: spacer }
                                    Text { style: export_soon_tag(self.theme), "Soon" }
                                }
                            }
                        }
                    }
                }
                ResizeHandle {
                    name: rail_resize_right,
                    show: self.show_right_rail_rim(),
                    style: rail_resize_handle,
                    colour: self.resize_handle_colour(),
                    hover_colour: self.resize_handle_hover_colour(),
                    action => self.on_rail_resize(),
                }
            }
            Row {
                name: projects_sidebar,
                show: self.projects_sidebar_open(),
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
                                Column { style: spacer }
                                Svg { ..,
                                    style: tiny_glyph_slot(self.chevron_colour()),
                                    source: self.bloom_menu_chevron(),
                                    fit: PictureFit::Contain,
                                }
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
                Column {
            show: self.state.visibility() == Visibility::Minimized,
            style: edge_handle_dock(self.is_left_rail()),
            Tooltip { side: Side::Above, delay: self.tip_delay(),
                Button {
                    name: pill_btn,
                    style: edge_handle_btn(self.theme),
                    click => self.toggle_play_direct(),
                    Column { style: edge_handle_content,
                        Svg { ..,
                            style: compact_glyph_slot(self.chevron_colour()),
                            source: self.edge_handle_chevron(),
                            fit: PictureFit::Contain,
                        }
                    }
                }
                Column { style: tip_box(self.theme),
                    Text { style: tip_text(self.theme), "Open Bloomery Studio Dock (F1)" }
                }
            }
        }
            }
        }
        Button {
            name: bloom_modal_scrim,
            show: self.bloom_modal_open(),
            style: bloom_modal_scrim(self.theme),
            click => self.close_bloom_modal(),
        }
        Column {
            name: bloom_modal_overlay,
            show: self.bloom_modal_open(),
            style: bloom_modal_center,
                Column {
                    name: bloom_import_card,
                    show: self.bloom_modal_is_import_prompt(),
                    style: bloom_modal_card(self.theme),
                    Row { style: bloom_modal_header_row,
                        Text { style: bloom_modal_title(self.theme), "Import .bloom Project" }
                        Column { style: spacer }
                        Button {
                            style: queue_inline_x_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                            click => self.close_bloom_modal(),
                            Text { style: remove_x_text(self.theme), "×" }
                        }
                    }
                    Text { style: bloom_modal_body_text(self.theme), "Enter the path to a .bloom file — or drag and drop any .bloom file directly onto this window. Bloomery statically audits every declared capability before running any WebAssembly." }
                    Text { style: bloom_section_label(self.theme), "BUNDLE PATH" }
                    Row { style: bloom_path_row,
                        TextInput {
                            name: bloom_import_path_input,
                            style: bloom_path_input(self.theme),
                            text: self.bloom_import_path_draft(),
                            most_lines: 1,
                            enter: Enter::Submits,
                            change => self.typed_import_bloom_path(),
                            submit => self.submit_inspect_bloom(),
                            blur: Raises::Nothing,
                        }
                        Button {
                            name: bloom_import_browse_btn,
                            style: bloom_browse_btn(self.theme, self.bloom_import_browse_enabled()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                            click => self.browse_import_bloom(),
                            Text { style: bloom_browse_btn_text(self.theme, self.bloom_import_browse_enabled()), "{self.bloom_import_browse_label()}" }
                        }
                    }
                    Text {
                        show: self.bloom_import_has_status(),
                        style: bloom_status_text(self.theme, self.bloom_import_is_error()),
                        "{self.bloom_import_status()}"
                    }
                    Row { style: bloom_footer_row,
                        Button {
                            name: bloom_import_cancel_btn,
                            style: bloom_secondary_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                            click => self.close_bloom_modal(),
                            Text { style: bloom_secondary_btn_text(self.theme), "Cancel" }
                        }
                        Button {
                            name: bloom_import_inspect_btn,
                            style: bloom_primary_btn(self.theme, self.bloom_import_can_submit()),
                            click => self.submit_inspect_bloom(),
                            Text { style: bloom_primary_btn_text(self.theme, self.bloom_import_can_submit()), "{self.bloom_import_submit_label()}" }
                        }
                    }
                }
                Column {
                    name: bloom_trust_card,
                    show: self.bloom_modal_is_trust_review(),
                    style: bloom_modal_card(self.theme),
                    Row { style: bloom_modal_header_row,
                        Text { style: bloom_modal_title(self.theme), "{self.bloom_trust_title()}" }
                        Row { style: bloom_mode_badge(self.theme),
                            Text { style: bloom_mode_badge_text(self.theme), "{self.bloom_trust_mode_label()}" }
                        }
                        Column { style: spacer }
                        Button {
                            style: queue_inline_x_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                            click => self.close_bloom_modal(),
                            Text { style: remove_x_text(self.theme), "×" }
                        }
                    }
                    Text { style: bloom_modal_subtitle(self.theme), "{self.bloom_trust_subtitle()}" }
                    Text {
                        show: self.bloom_trust_has_description(),
                        style: bloom_modal_body_text(self.theme),
                        "{self.bloom_trust_description()}"
                    }
                    Column { style: bloom_summary_box(self.theme),
                        Text { style: bloom_summary_text(self.theme), "{self.bloom_trust_payload_summary()}" }
                        Text { style: bloom_summary_text(self.theme), "{self.bloom_trust_entry_summary()}" }
                    }
                    Row { style: bloom_trust_banner(self.theme, self.bloom_trust_has_elevated()),
                        Text { style: bloom_trust_banner_text(self.theme, self.bloom_trust_has_elevated()), "{self.bloom_trust_banner_copy()}" }
                    }
                    Scroll { ..,
                        style: bloom_audit_scroll(self.theme),
                        Column { style: bloom_audit_list,
                            Text { show: self.bloom_trust_has_capabilities(), style: bloom_section_label(self.theme), "DECLARED HOST CAPABILITIES" }
                            Column {
                                show: self.bloom_trust_has_capabilities(),
                                style: bloom_audit_list,
                                items: self.bloom_trust_capabilities() as cap key cap.index,
                                Row { style: bloom_audit_row(self.theme),
                                    Row { style: bloom_cap_badge(self.theme, cap.elevated),
                                        Text { style: bloom_cap_badge_text(self.theme, cap.elevated), text: cap.badge }
                                    }
                                    Text { style: bloom_row_primary(self.theme), text: cap.root_kind }
                                    Column { style: spacer }
                                    Text { style: bloom_row_secondary(self.theme), text: cap.label }
                                }
                            }
                            Text { show: self.bloom_trust_has_actors(), style: bloom_section_label(self.theme), "DECLARED ACTORS" }
                            Column {
                                show: self.bloom_trust_has_actors(),
                                style: bloom_audit_list,
                                items: self.bloom_trust_actors() as actor key actor.index,
                                Row { style: bloom_audit_row(self.theme),
                                    Text { style: bloom_row_primary(self.theme), text: actor.name }
                                    Column { style: spacer }
                                    Text { style: bloom_row_secondary(self.theme), text: actor.meta }
                                }
                            }
                        }
                    }
                    Text {
                        show: self.bloom_trust_has_error(),
                        style: bloom_status_text(self.theme, true),
                        "{self.bloom_trust_error()}"
                    }
                    Row { style: bloom_footer_row,
                        Button {
                            name: bloom_trust_cancel_btn,
                            style: bloom_secondary_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                            click => self.close_bloom_modal(),
                            Text { style: bloom_secondary_btn_text(self.theme), "Cancel" }
                        }
                        Button {
                            name: bloom_trust_confirm_btn,
                            style: bloom_primary_btn(self.theme, self.bloom_trust_can_confirm()),
                            click => self.confirm_import_bloom(),
                            Text { style: bloom_primary_btn_text(self.theme, self.bloom_trust_can_confirm()), "{self.bloom_trust_confirm_label()}" }
                        }
                    }
                }
        }
        TargetHighlight { name: target_highlight, style: whole, targets: self.pin_highlights() }
        InspectOverlay {
            name: inspect_overlay,
            style: whole,
            active: self.is_inspect(),
            stage_id: self.inspect_stage_id(),
            left_inset: self.projects_sidebar_width_pixels(),
            top_inset: self.titlebar_height_pixels(),
            hovered: self.hovered_inspect(),
            drag_pos: self.dock_drag_pos(),
            drag_target: self.dock_drag_target(),
            action => self.on_inspect(),
        }
        Column {
            show: self.show_window_resize_edges(),
            style: whole,
            Row { style: win_perimeter_cap_row,
                WindowResizeEdge { style: win_corner_cap, direction: ResizeDirection::NorthWest, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
                WindowResizeEdge { name: win_resize_north, style: win_edge_horiz, direction: ResizeDirection::North, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
                WindowResizeEdge { style: win_corner_cap, direction: ResizeDirection::NorthEast, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
            }
            Row { style: win_perimeter_mid_row,
                WindowResizeEdge { name: win_resize_west, style: win_edge_vert, direction: ResizeDirection::West, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
                Column { style: spacer }
                WindowResizeEdge { name: win_resize_east, style: win_edge_vert, direction: ResizeDirection::East, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
            }
            Row { style: win_perimeter_cap_row,
                WindowResizeEdge { style: win_corner_cap, direction: ResizeDirection::SouthWest, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
                WindowResizeEdge { name: win_resize_south, style: win_edge_horiz, direction: ResizeDirection::South, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
                WindowResizeEdge { style: win_corner_cap, direction: ResizeDirection::SouthEast, rim_colour: self.sidebar_rim(), action => self.on_window_chrome() }
            }
        }
    }
}

#![allow(
    clippy::large_stack_frames,
    reason = "declarative aethereal_ui::view! macro expands the complete Studio v5 tree"
)]
#![allow(dead_code, reason = "view! name: bindings stamp runtime Node::with_name metadata for universal X-ray")]

//! Declarative view markup for the Studio v5 [`Desk`](super::Desk) workspace.

use super::canvas::{
    ClickDismiss, DrawerDragHandle, GripHandle, HoverButton, InspectOverlay, MarkupCanvas, ResizeHandle, TitlebarDrag,
    WindowResizeEdge,
};
use super::pins::TargetHighlight;
use super::styles::{
    HANKO_VERMILION, HERO_STAMP, MINI_STAMP, SAKURA_ROSE, THINKING_STAMP, VOID_HERO_STAMP, aside_slot, attach_badge,
    attach_text, blank_stage_canvas, blank_stage_hint_pill, blank_stage_hint_text, brush_preload, bubble_meta,
    card_halo, card_rim, chat_row, chat_scroll, chat_zone, chip_glyph_slot, compact_glyph_slot, composer_bar,
    composer_card, composer_config_cluster, composer_dock, composer_dock_inner, composer_markup_row,
    composer_rec_dot_btn, composer_step_btn, composer_transport_row, composer_utility_bar, demo_lens_card,
    demo_lens_wrap, demo_meter_fill, demo_meter_track, demo_param_row, drawer_sep, drawer_tab_btn, drawer_tab_strip,
    drawer_tab_text, drawer_tool_style, dropdown_action_btn, dropdown_caption, dropdown_item_row,
    dropdown_leading_slot, dropdown_list, dropdown_scroll_list, dropdown_stage_btn, dropdown_stage_inner,
    dropdown_stage_meta, dropdown_stage_title, edge_handle_btn, edge_handle_content, edge_handle_dock, effort_chip_btn,
    effort_chip_text, effort_option_btn, effort_popover_panel, empty_state_body, empty_state_card, empty_state_hint,
    empty_state_title, empty_state_wrap, field, file_breadcrumb_row, file_breadcrumb_text, file_code_card,
    file_code_gutter, file_code_line, file_code_text, file_entry_btn, file_entry_name, file_entry_row, file_kind_badge,
    file_markdown_card, file_nav_btn, file_reload_btn, glyph_slot, grip_slot, header_chip_btn, header_icon_btn,
    hero_blossom, horizontal_rim, input_well, lens_add_btn, lens_mode_btn, lens_mode_cluster, lens_mode_text,
    lens_tab_body, lens_tab_btn, lens_tab_close_btn, lens_tab_divider, lens_tab_shell, lens_tab_text, lens_tab_top_bar,
    lens_tabs_row, markup_chip, markup_chip_label, markup_chip_remove_btn, markup_chips_row, md_body, md_bubble_body,
    md_label, md_preview, md_preview_scroll, md_style, merge_status_dot, mini_blossom, msg_bubble, note_text,
    paint_drawer, placeholder, prefs_option_btn, prefs_option_row, prefs_option_text, prefs_popover_panel,
    preview_banner, preview_banner_text, preview_stop_btn, preview_stop_text, prompt_input, queue_action_btn,
    queue_action_text, queue_badge_text, queue_card, queue_card_actions_row, queue_card_title, queue_card_top_row,
    queue_danger_btn, queue_danger_text, queue_empty_text, queue_expand_btn, queue_list, queue_pane_body,
    queue_pane_header, queue_pane_scroll, queue_pane_shell, queue_section_label, queue_section_row, queue_status_label,
    queued_message_body, queued_message_index, queued_message_remove_btn, queued_message_row, queued_messages_caption,
    queued_messages_thread, queued_send_btn, rail_chrome_cluster, rail_or_void_body, rail_or_void_shell,
    rail_resize_handle, remove_x_text, review_body_wrap, review_diff_card, review_diff_gutter, review_diff_header,
    review_diff_line, review_diff_scroll, review_diff_text, review_file_header_btn, review_file_header_text,
    review_footer, review_header, review_md_card, review_sabi_banner, review_sabi_col, review_sabi_label,
    review_sabi_value, review_title, review_top_bar, sabi_badge, sabi_badge_text, sabi_fn_row, sabi_frame_card,
    sabi_section_card, spacer, stage_dropdown_panel, stage_lens_strip, stage_lens_strip_row, stage_picker_btn,
    stage_picker_row, stage_picker_text, stage_tag, stage_tag_text, stage_well_overlay, stamp_layer, stamp_slot,
    status_dot, stop_square_icon, studio_titlebar_row, studio_titlebar_shell, submit_style, swatch_btn,
    thinking_blossom, thinking_bubble, thinking_dot, thinking_dots, thinking_row, thinking_text, time_label, tip_box,
    tip_detail, tip_text, titlebar_brand_btn, titlebar_drag_slot, titlebar_left_cluster, titlebar_sep,
    titlebar_status_pill, titlebar_status_text, titlebar_win_cluster, tool_chevron, tool_dot, tool_group, tool_header,
    tool_header_row, tool_header_text, tool_list, tool_name, tool_row, tool_row_slot, tool_style, tool_tip, tool_word,
    transport_btn, transport_icon_btn, transport_text, void_drawer_grip, void_hero_blossom, well_body, whole,
    win_corner_cap, win_ctrl_btn, win_edge_horiz, win_edge_vert, win_perimeter_cap_row, win_perimeter_mid_row,
    worker_elapsed_text, worker_phase_dot, worker_stream_box, worker_stream_text, workspace_body, workspace_frame,
    xray_body, xray_box, xray_headline, xray_mono,
};
use super::{__DeskEventArgs, Desk, Visibility};
use aethereal_lattice::icons::Icon;
use aethereal_render::text::Colour;
use aethereal_ui::markdown::Markdown;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::{Flow as RichFlow, Rich};
use aethereal_window::ResizeDirection;

aethereal_ui::view! { Desk, ui,
    Stack { style: whole,
        Stack { style: whole,
            Picture { style: brush_preload, pixels: self.brush_pixels(), fit: PictureFit::ScaleDown }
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
            preview: self.preview,
            pins: self.picked_pins(),
            action => self.on_canvas(),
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
                                        Svg { .., style: stamp_layer(HERO_STAMP, HANKO_VERMILION), source: self.hero_seal(), fit: PictureFit::Contain }
                                        Svg { style: stamp_layer(HERO_STAMP, SAKURA_ROSE), source: self.blossom(), fit: PictureFit::Contain, angle: self.bloom_angle() }
                                        Svg { style: stamp_layer(HERO_STAMP, self.stamp_heart_colour()), source: self.stamens(), fit: PictureFit::Contain, angle: self.heart_angle() }
                                    }
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "Home / Void workspace" }
                            }
                        }
                        Column { style: titlebar_sep(self.theme) }
                        Tooltip { side: Side::Below, delay: self.tip_delay(),
                            Button {
                                name: stage_picker_btn,
                                style: stage_picker_btn(self.theme, self.stage_menu_open()),
                                click => self.toggle_stage_menu(),
                                Row { style: stage_picker_row,
                                    Text {
                                        style: stage_picker_text(self.theme, self.stage_menu_open()),
                                        "{self.active_stage_title()}"
                                    }
                                    Svg { ..,
                                        style: tool_chevron(self.chevron_colour()),
                                        source: self.icon(Icon::ChevronDown),
                                        fit: PictureFit::Contain,
                                    }
                                    Column {
                                        show: self.other_stage_has_activity(),
                                        style: status_dot(self.working_dot_colour()),
                                    }
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "Switch stage, create blank stage, or open Demo Lens" }
                            }
                        }
                        Tooltip { side: Side::Below, delay: self.tip_delay(),
                            Button {
                                name: titlebar_new_stage_btn,
                                style: header_icon_btn(self.theme, self.add_project_menu_open()),
                                click => self.toggle_add_project_menu(),
                                Svg { ..,
                                    style: compact_glyph_slot(self.chevron_colour()),
                                    source: self.icon(Icon::Plus),
                                    fit: PictureFit::Contain,
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "Create new blank stage" }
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
                            action => self.on_canvas(),
                        }
                    }
                    Row { style: rail_chrome_cluster,
                        Tooltip { side: Side::Below, delay: self.tip_delay(),
                            Button {
                                name: queue_btn,
                                style: header_chip_btn(self.theme, self.queue_open()),
                                click => self.toggle_queue_drawer(),
                                Row { style: stage_picker_row,
                                    Svg { ..,
                                        style: compact_glyph_slot(self.chevron_colour()),
                                        source: self.drawer_panel_icon(),
                                        fit: PictureFit::Contain,
                                    }
                                    Column {
                                        show: self.show_queue_dot(),
                                        style: status_dot(self.queue_dot_colour()),
                                    }
                                    Text {
                                        show: self.show_queue_count_badge(),
                                        style: queue_badge_text(self.theme, self.queue_open()),
                                        "{self.queue_count_badge_text()}"
                                    }
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "Toggle Studio Drawer (Queue · Review · Files)" }
                            }
                        }
                        Tooltip { side: Side::Below, delay: self.tip_delay(),
                            Button {
                                name: prefs_btn,
                                style: header_icon_btn(self.theme, self.prefs_menu_open()),
                                click => self.toggle_prefs_menu(),
                                Svg { ..,
                                    style: compact_glyph_slot(self.chevron_colour()),
                                    source: self.icon(Icon::Settings),
                                    fit: PictureFit::Contain,
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "Workspace preferences" }
                            }
                        }
                        Tooltip { show: self.show_titlebar_collapse_btn(), side: Side::Below, delay: self.tip_delay(),
                            Button {
                                name: collapse_btn,
                                style: header_icon_btn(self.theme, false),
                                click => self.toggle_play_direct(),
                                Svg { ..,
                                    style: compact_glyph_slot(self.chevron_colour()),
                                    source: self.titlebar_collapse_icon(),
                                    fit: PictureFit::Contain,
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "{self.titlebar_collapse_tooltip()}" }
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
                            HoverButton {
                                name: win_close_btn,
                                style: win_ctrl_btn(true),
                                hover_bg: self.close_hover_bg(),
                                press_bg: self.close_press_bg(),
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
                    show: self.state.visibility() == Visibility::Open,
                    style: workspace_frame,
            Column {
                name: stage_lens_strip,
                show: self.show_stage_lens_strip(),
                style: stage_lens_strip(self.theme, self.stage_well_left_pixels(), self.stage_well_width_pixels()),
                Row { style: stage_lens_strip_row,
                    Column { style: lens_tab_shell(self.theme, self.is_game_lens_active()),
                        Column { style: lens_tab_top_bar(self.theme, self.is_game_lens_active()) }
                        Row { style: lens_tab_body,
                            HoverButton {
                                name: lens_game_tab,
                                style: lens_tab_btn,
                                hover_bg: Colour::CLEAR,
                                press_bg: Colour::CLEAR,
                                click => self.select_game_lens(),
                                Text { style: lens_tab_text(self.theme, self.is_game_lens_active()), "{self.game_lens_tab_label()}" }
                            }
                        }
                    }
                    Column { style: lens_tab_divider(self.theme) }
                    Column { show: self.has_open_review_tab(), style: lens_tab_shell(self.theme, self.is_review_lens_active()),
                        Column { style: lens_tab_top_bar(self.theme, self.is_review_lens_active()) }
                        Row { style: lens_tab_body,
                            HoverButton {
                                name: lens_review_tab,
                                style: lens_tab_btn,
                                hover_bg: Colour::CLEAR,
                                press_bg: Colour::CLEAR,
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
                    Row {
                        name: lens_demo_list,
                        style: lens_tabs_row,
                        items: self.demo_lens_tabs() as tab key tab.id,
                        Row { style: lens_tabs_row,
                            Column { style: lens_tab_shell(self.theme, tab.active),
                                Column { style: lens_tab_top_bar(self.theme, tab.active) }
                                Row { style: lens_tab_body,
                                    HoverButton {
                                        style: lens_tab_btn,
                                        hover_bg: Colour::CLEAR,
                                        press_bg: Colour::CLEAR,
                                        click => self.select_demo_lens(tab.id),
                                        Text { style: lens_tab_text(self.theme, tab.active), text: tab.label }
                                    }
                                    Button {
                                        style: lens_tab_close_btn,
                                        click => self.close_demo_lens(tab.id),
                                        Text { style: remove_x_text(self.theme), "×" }
                                    }
                                }
                            }
                            Column { style: lens_tab_divider(self.theme) }
                        }
                    }
                    Tooltip { side: Side::Below, delay: self.tip_delay(),
                        Button {
                            name: lens_new_demo_btn,
                            style: lens_add_btn,
                            click => self.toggle_add_lens_menu(),
                            Svg { ..,
                                style: compact_glyph_slot(self.chevron_colour()),
                                source: self.icon(Icon::Plus),
                                fit: PictureFit::Contain,
                            }
                        }
                        Column { style: tip_box(self.theme),
                            Text { style: tip_text(self.theme), "Open or create stage lens" }
                        }
                    }
                    Column { style: spacer }
                    Row { show: self.is_review_lens_active(), style: lens_mode_cluster(self.theme),
                        Button {
                            name: lens_diff_btn,
                            style: lens_mode_btn(self.theme, self.is_review_diff_mode()),
                            click => self.set_review_mode_diff(),
                            Text { style: lens_mode_text(self.theme, self.is_review_diff_mode()), "Diff" }
                        }
                        Button {
                            name: lens_live_btn,
                            style: lens_mode_btn(self.theme, self.is_review_live_mode()),
                            click => self.set_review_mode_live(),
                            Text { style: lens_mode_text(self.theme, self.is_review_live_mode()), "Live Preview" }
                        }
                    }
                }
                Column { style: horizontal_rim(self.header_rim()) }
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
                    Column { style: merge_status_dot(self.review_patch_clean(), self.theme) }
                    Column { style: stage_tag(self.theme),
                        Text { style: stage_tag_text(self.theme), "{self.review_patch_stage()}" }
                    }
                    Text { style: review_title(self.theme), "{self.review_patch_title()}" }
                    Text { style: queue_status_label(self.theme), "{self.review_patch_merge_label()}" }
                    Column { style: spacer }
                }
                Column { style: horizontal_rim(self.header_rim()) }
                Row { style: review_sabi_banner(self.theme),
                    Column { style: review_sabi_col,
                        Text { style: review_sabi_label(self.theme), "SABI COST" }
                        Text { style: review_sabi_value(self.theme), "{self.review_patch_sabi_cost()}" }
                    }
                    Column { style: review_sabi_col,
                        Text { style: review_sabi_label(self.theme), "SABI ATTENTION" }
                        Text { style: review_sabi_value(self.theme), "{self.review_patch_sabi_attention()}" }
                    }
                }
                Column { style: horizontal_rim(self.deck_rim()) }
                Column { style: review_body_wrap,
                    Column { style: review_diff_card(self.theme),
                        Row { style: review_diff_header(self.theme),
                            Text { style: xray_headline(self.theme), "{self.review_patch_files()}" }
                            Column { style: spacer }
                            Text { style: xray_mono(self.theme), "{self.review_patch_branch()}" }
                        }
                        Column { style: horizontal_rim(self.deck_rim()) }
                        Scroll { ..,
                            name: review_diff_scroll,
                            style: review_diff_scroll(self.theme, self.stage_well_width_pixels()),
                            items: self.review_diff_lines() as line key line.number,
                            Row { style: review_diff_line(self.theme, line.kind),
                                Text { style: review_diff_gutter(self.theme), text: line.gutter }
                                Text { style: review_diff_text(self.theme, line.kind), text: line.text }
                            }
                        }
                    }
                }
                Column { style: horizontal_rim(self.header_rim()) }
                Row { style: review_footer(self.theme),
                    Text { style: queue_card_title(self.theme), "{self.review_patch_summary()}" }
                    Button {
                        name: review_merge_btn,
                        style: queue_action_btn(self.theme, true),
                        click => self.merge_open_review_patch(),
                        Text { style: queue_action_text(self.theme, true), "Ask Main to Merge" }
                    }
                    Button {
                        name: review_discard_btn,
                        style: queue_danger_btn(self.theme),
                        click => self.discard_open_review_patch(),
                        Text { style: queue_danger_text(self.theme), "Discard" }
                    }
                }
            }
            Column {
                name: demo_lens_surface,
                show: self.show_demo_lens_surface(),
                style: stage_well_overlay(
                    self.theme,
                    self.stage_well_left_pixels(),
                    self.stage_well_width_pixels(),
                    self.stage_well_overlay_height_pixels(),
                ),
                Column { style: demo_lens_wrap,
                    Column { style: demo_lens_card(self.theme),
                        Row { style: queue_card_top_row,
                            Column { style: stage_tag(self.theme),
                                Text { style: stage_tag_text(self.theme), "EPHEMERAL LENS" }
                            }
                            Text { style: review_title(self.theme), "{self.demo_lens_title()}" }
                        }
                        Text { style: empty_state_body(self.theme), "{self.demo_lens_subtitle()}" }
                        Row { style: demo_param_row(self.theme),
                            Text { style: queue_card_title(self.theme), "{self.demo_param_a_label()}" }
                            Column { style: demo_meter_track(self.theme),
                                Column { style: demo_meter_fill(self.theme, self.demo_param_a_fill_pixels()) }
                            }
                            Text { style: queue_status_label(self.theme), "{self.demo_param_a_value_text()}" }
                            Button {
                                name: demo_param_a_dec,
                                style: transport_btn(self.theme, false),
                                click => self.dec_demo_param_a(),
                                Text { style: transport_text(self.theme, false), "-" }
                            }
                            Button {
                                name: demo_param_a_inc,
                                style: transport_btn(self.theme, false),
                                click => self.inc_demo_param_a(),
                                Text { style: transport_text(self.theme, false), "+" }
                            }
                        }
                        Row { style: demo_param_row(self.theme),
                            Text { style: queue_card_title(self.theme), "{self.demo_param_b_label()}" }
                            Column { style: demo_meter_track(self.theme),
                                Column { style: demo_meter_fill(self.theme, self.demo_param_b_fill_pixels()) }
                            }
                            Text { style: queue_status_label(self.theme), "{self.demo_param_b_value_text()}" }
                            Button {
                                name: demo_param_b_dec,
                                style: transport_btn(self.theme, false),
                                click => self.dec_demo_param_b(),
                                Text { style: transport_text(self.theme, false), "-" }
                            }
                            Button {
                                name: demo_param_b_inc,
                                style: transport_btn(self.theme, false),
                                click => self.inc_demo_param_b(),
                                Text { style: transport_text(self.theme, false), "+" }
                            }
                        }
                        Row { style: queue_card_actions_row,
                            Text { style: empty_state_hint(self.theme), "Attached to {self.active_stage_title()} · Close with × in Lens Strip" }
                            Column { style: spacer }
                            Button {
                                name: demo_apply_main_btn,
                                style: queue_action_btn(self.theme, true),
                                click => self.send_demo_to_main(),
                                Text { style: queue_action_text(self.theme, true), "Apply via Main" }
                            }
                        }
                    }
                }
            }
            Row {
                name: sidebar,
                style: rail_or_void_shell(
                    self.theme,
                    self.rail_left_pixels(),
                    self.sidebar_width_pixels(),
                    self.is_on_void(),
                    self.state.placement(),
                    self.anchor,
                    self.void_has_chat(),
                ),
                ResizeHandle {
                    name: rail_resize_left,
                    show: self.show_left_rail_rim(),
                    style: rail_resize_handle,
                    tag: 'r',
                    colour: self.resize_handle_colour(),
                    hover_colour: self.resize_handle_hover_colour(),
                    action => self.on_canvas(),
                }
                Column { style: rail_or_void_body(self.is_on_void()),
                    Stack {
                        name: void_hero_stamp,
                        show: self.show_void_hero(),
                        style: void_hero_blossom,
                        Svg { .., style: stamp_layer(VOID_HERO_STAMP, HANKO_VERMILION), source: self.hero_seal(), fit: PictureFit::Contain }
                        Svg { style: stamp_layer(VOID_HERO_STAMP, SAKURA_ROSE), source: self.blossom(), fit: PictureFit::Contain, angle: self.bloom_angle() }
                        Svg { style: stamp_layer(VOID_HERO_STAMP, self.stamp_heart_colour()), source: self.stamens(), fit: PictureFit::Contain, angle: self.heart_angle() }
                    }
                    Column { show: self.show_preview_banner(),
                        Row { style: preview_banner(self.theme),
                            Text { style: preview_banner_text(self.theme), "{self.preview_banner_text()}" }
                            Button {
                                name: stop_preview_btn,
                                style: preview_stop_btn(self.theme),
                                click => self.stop_preview_patch(),
                                Text { style: preview_stop_text(self.theme), "Stop" }
                            }
                        }
                        Column { style: horizontal_rim(self.banner_rim()) }
                    }
                    Column { style: chat_zone(self.is_on_void()),
                        Column { show: self.show_docked_empty_state(), style: empty_state_wrap,
                            Column { style: empty_state_card(self.theme),
                                Text {
                                    style: empty_state_title(self.theme),
                                    "Main Orchestrator"
                                }
                                Text {
                                    style: empty_state_body(self.theme),
                                    "Click inside the stage to play directly, step & record frames in the Stage Deck, or ask Main to edit across stages."
                                }
                                Text {
                                    style: empty_state_hint(self.theme),
                                    "F1 Play Mode · Alt X-Ray · /state <name> · Click Stage to Play"
                                }
                            }
                        }
                        Scroll { ..,
                            name: chat_col,
                            show: !self.thread.is_empty(),
                            style: chat_scroll(self.theme, self.is_on_void(), self.sidebar_width_pixels(), self.void_chat_max_height()),
                            keeps: Keeps::End,
                            selects: Selects::Texts,
                            items: self.chat_items() as msg key msg.id,
                            Row { style: chat_row(msg.is_user),
                                Column { show: msg.is_partner, style: stamp_slot,
                                    Stack { style: mini_blossom,
                                        Svg { .., style: stamp_layer(MINI_STAMP, HANKO_VERMILION), source: self.mini_seal(), fit: PictureFit::Contain }
                                        Svg { style: stamp_layer(MINI_STAMP, SAKURA_ROSE), source: self.blossom(), fit: PictureFit::Contain, angle: self.msg_bloom_angle(msg.swirling) }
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
                                            Text { style: time_label(self.theme), text: msg.time_ago }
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
                                Svg { .., style: stamp_layer(THINKING_STAMP, HANKO_VERMILION), source: self.mini_seal(), fit: PictureFit::Contain }
                                Svg { style: stamp_layer(THINKING_STAMP, SAKURA_ROSE), source: self.blossom(), fit: PictureFit::Contain, angle: self.bloom_angle() }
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
                            style: queued_messages_thread(self.theme, self.is_on_void()),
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
                        name: card,
                        style: composer_dock(self.theme, self.is_on_void()),
                        Column { show: !self.is_on_void(), style: horizontal_rim(self.composer_rim()) }
                        Column { style: composer_dock_inner(self.is_on_void()),
                            Row {
                                name: markup_chips,
                                show: self.has_attachments(),
                                style: markup_chips_row,
                                items: self.attachment_chips() as chip key chip.id,
                                Tooltip { side: Side::Above, delay: self.tip_delay(),
                                    Row { style: markup_chip(self.theme),
                                        Svg { .., style: chip_glyph_slot(self.theme), source: self.icon(chip.icon), fit: PictureFit::Contain }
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
                            Column { style: card_halo(self.theme, self.is_on_void()),
                                Column { style: composer_card(self.theme, self.is_on_void()),
                                    Row { show: self.is_on_void(), style: card_rim,
                                        GripHandle {
                                            name: grip,
                                            style: grip_slot,
                                            colour: self.grip_colour(),
                                            hover_colour: self.grip_hover_colour(),
                                            action => self.on_canvas(),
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
                                                Button {
                                                    name: effort_btn,
                                                    style: effort_chip_btn(self.theme),
                                                    click => self.toggle_effort_menu(),
                                                    Row { style: stage_picker_row,
                                                        Text { style: effort_chip_text(self.theme), "{self.effort_label()}" }
                                                        Svg { ..,
                                                            style: tool_chevron(self.chevron_colour()),
                                                            source: self.icon(Icon::ChevronDown),
                                                            fit: PictureFit::Contain,
                                                        }
                                                    }
                                                }
                                                Column { style: tip_box(self.theme),
                                                    Text { style: tip_text(self.theme), "Select model reasoning effort (Low / Med / High)" }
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
                                }
                            }
                        }
                    }
                }
                ResizeHandle {
                    name: rail_resize_right,
                    show: self.show_right_rail_rim(),
                    style: rail_resize_handle,
                    tag: 'r',
                    colour: self.resize_handle_colour(),
                    hover_colour: self.resize_handle_hover_colour(),
                    action => self.on_canvas(),
                }
            }
            Row {
                name: queue_drawer,
                show: self.queue_open(),
                style: queue_pane_shell(
                    self.theme,
                    self.queue_pane_left_pixels(),
                    self.queue_pane_top_pixels(),
                    self.queue_pane_width_pixels(),
                    self.void_drawer_height_pixels(),
                    self.is_on_void(),
                ),
                ResizeHandle {
                    show: self.show_queue_left_rim(),
                    style: rail_resize_handle,
                    tag: 'q',
                    colour: self.resize_handle_colour(),
                    hover_colour: self.resize_handle_hover_colour(),
                    action => self.on_canvas(),
                }
                Column { style: queue_pane_body,
                    Row { style: queue_pane_header(self.theme),
                        DrawerDragHandle {
                            show: self.is_on_void(),
                            style: void_drawer_grip,
                            colour: self.resize_handle_colour(),
                            hover_colour: self.resize_handle_hover_colour(),
                            action => self.on_canvas(),
                        }
                        Row { style: drawer_tab_strip(self.theme),
                            Button {
                                style: drawer_tab_btn(self.theme, self.is_drawer_queue()),
                                click => self.select_drawer_queue(),
                                Text { style: drawer_tab_text(self.theme, self.is_drawer_queue()), "Queue" }
                            }
                            Button {
                                style: drawer_tab_btn(self.theme, self.is_drawer_review()),
                                click => self.select_drawer_review(),
                                Text { style: drawer_tab_text(self.theme, self.is_drawer_review()), "Review" }
                            }
                            Button {
                                style: drawer_tab_btn(self.theme, self.is_drawer_files()),
                                click => self.select_drawer_files(),
                                Text { style: drawer_tab_text(self.theme, self.is_drawer_files()), "Files" }
                            }
                        }
                        Column { style: spacer }

                        Button {
                            name: queue_demo_lens_btn,
                            show: self.show_queue_demo_lens_btn(),
                            style: queue_action_btn(self.theme, false),
                            click => self.create_demo_lens(),
                            Text { style: queue_action_text(self.theme, false), "+ Lens" }
                        }
                        Button {
                            name: demo_queue_btn,
                            show: self.show_demo_queue_btn(),
                            style: queue_action_btn(self.theme, true),
                            click => self.seed_demo_queue(),
                            Text { style: queue_action_text(self.theme, true), "Demo" }
                        }
                        Button {
                            name: queue_close_btn,
                            style: queue_action_btn(self.theme, false),
                            click => self.toggle_queue_drawer(),
                            Text { style: queue_action_text(self.theme, false), "x" }
                        }
                    }
                    Column { style: horizontal_rim(self.header_rim()) }
                    Scroll { ..,
                        show: self.is_drawer_queue(),
                        style: queue_pane_scroll(self.theme, self.queue_pane_width_pixels()),
                        Row { style: queue_section_row,
                            Text { style: queue_section_label(self.theme), "{self.worker_section_title()}" }
                        }
                        Text {
                            show: !self.has_active_workers(),
                            style: queue_empty_text(self.theme),
                            "No background workers running."
                        }
                        Column {
                            name: workers_list,
                            show: self.has_active_workers(),
                            style: queue_list,
                            items: self.worker_items() as worker key worker.id,
                            Column { style: queue_card(self.theme, false),
                                Row { style: queue_card_top_row,
                                    Column { style: worker_phase_dot(worker.phase, self.theme) }
                                    Column { style: stage_tag(self.theme),
                                        Text { style: stage_tag_text(self.theme), text: worker.stage }
                                    }
                                    Text { style: queue_card_title(self.theme), text: worker.intent }
                                    Text { style: worker_elapsed_text(self.theme), text: worker.elapsed_label }
                                }
                                Column { style: tool_group(self.theme),
                                    Button { style: tool_header, click => self.toggle_worker_expand(worker.id),
                                        Row { style: tool_header_row,
                                            Svg { ..,
                                                style: tool_chevron(self.chevron_colour()),
                                                source: self.fold_chevron(worker.expanded),
                                                fit: PictureFit::Contain,
                                            }
                                            Text { style: tool_header_text(self.theme), text: worker.steps_title }
                                        }
                                    }
                                    Column { show: worker.expanded, style: tool_list, items: worker.steps.clone() as step key step.place,
                                        Row { style: tool_row,
                                            Column { style: tool_dot(step.status, self.theme) }
                                            Text { style: tool_name(self.theme), text: step.label }
                                            Text { style: tool_word(step.status, self.theme), text: step.word }
                                        }
                                    }
                                }
                                Column { show: worker.has_stream_preview, style: worker_stream_box(self.theme),
                                    Text { style: worker_stream_text(self.theme), text: worker.stream_preview }
                                }
                                Row { style: queue_card_actions_row,
                                    Button {
                                        style: queue_action_btn(self.theme, true),
                                        click => self.ask_main_about_worker(worker.id),
                                        Text { style: queue_action_text(self.theme, true), "Ask Main" }
                                    }
                                    Column { style: spacer }
                                    Button {
                                        style: queue_danger_btn(self.theme),
                                        click => self.cancel_worker(worker.id),
                                        Text { style: queue_danger_text(self.theme), "Cancel" }
                                    }
                                }
                            }
                        }
                        Row { style: queue_section_row,
                            Text { style: queue_section_label(self.theme), "{self.patch_section_title()}" }
                        }
                        Text {
                            show: !self.has_ready_patches(),
                            style: queue_empty_text(self.theme),
                            "No patches waiting for Main."
                        }
                        Column {
                            name: patches_list,
                            show: self.has_ready_patches(),
                            style: queue_list,
                            items: self.patch_items() as patch key patch.id,
                            Column { style: queue_card(self.theme, patch.reviewing),
                                Row { style: queue_card_top_row,
                                    Column { style: merge_status_dot(patch.clean, self.theme) }
                                    Column { style: stage_tag(self.theme),
                                        Text { style: stage_tag_text(self.theme), text: patch.stage }
                                    }
                                    Text { style: queue_card_title(self.theme), text: patch.title }
                                    Text { style: queue_status_label(self.theme), text: patch.merge_label }
                                    Button {
                                        style: queue_expand_btn(self.theme, patch.expanded),
                                        click => self.toggle_patch_expand(patch.id),
                                        Svg { ..,
                                            style: tool_chevron(self.muted_chevron_colour()),
                                            source: self.fold_chevron(patch.expanded),
                                            fit: PictureFit::Contain,
                                        }
                                    }
                                }
                                Row { style: queue_card_actions_row,
                                    Button {
                                        style: queue_action_btn(self.theme, true),
                                        click => self.open_patch_review(patch.id),
                                        Text { style: queue_action_text(self.theme, true), text: patch.review_label }
                                    }
                                    Tooltip { side: Side::Above, delay: self.tip_delay(),
                                        Button {
                                            style: queue_action_btn(self.theme, false),
                                            click => self.ask_main_to_merge_patch(patch.id),
                                            Text { style: queue_action_text(self.theme, false), "Ask Main" }
                                        }
                                        Column { style: tip_box(self.theme),
                                            Text { style: tip_text(self.theme), "Ask Main to review, merge, and apply patch" }
                                        }
                                    }
                                    Column { style: spacer }
                                    Button {
                                        style: queue_danger_btn(self.theme),
                                        click => self.discard_patch(patch.id),
                                        Text { style: queue_danger_text(self.theme), "Discard" }
                                    }
                                }
                                Column { show: patch.expanded, style: xray_box(self.theme),
                                    Text { style: xray_headline(self.theme), "Patch Diff Summary" }
                                    Text { style: xray_body(self.theme), text: patch.summary }
                                    Text { style: xray_mono(self.theme), text: patch.branch }
                                    Text { style: xray_mono(self.theme), text: patch.files_touched }
                                }
                            }
                        }
                    }
                    Scroll { ..,
                        show: self.is_drawer_review(),
                        style: queue_pane_scroll(self.theme, self.queue_pane_width_pixels()),
                        Text {
                            show: !self.has_open_review_tab(),
                            style: queue_empty_text(self.theme),
                            "Select Review on a queued patch to inspect Sabi cost, attention metrics, and unified diff here while keeping the live stage visible."
                        }
                        Column { show: self.has_open_review_tab(), style: queue_list,
                            Column { style: review_top_bar(self.theme),
                                Row { style: queue_card_top_row,
                                    Column { style: merge_status_dot(self.review_patch_clean(), self.theme) }
                                    Text { style: queue_card_title(self.theme), "{self.review_patch_title()}" }
                                    Column { style: spacer }
                                    Column { style: sabi_badge(self.review_merge_badge_colour()),
                                        Text { style: sabi_badge_text(self.review_merge_badge_colour()), "{self.review_merge_badge_label()}" }
                                    }
                                }
                                Text { style: xray_mono(self.theme), "{self.review_patch_branch()}" }
                                Row { style: queue_card_actions_row,
                                    Row { style: lens_mode_cluster(self.theme),
                                        Button {
                                            name: review_diff_btn,
                                            style: lens_mode_btn(self.theme, self.review_is_diff_mode()),
                                            click => self.set_review_mode_diff(),
                                            Text { style: lens_mode_text(self.theme, self.review_is_diff_mode()), "Diff" }
                                        }
                                        Button {
                                            name: review_live_btn,
                                            style: lens_mode_btn(self.theme, self.review_is_previewing()),
                                            click => self.set_review_mode_live(),
                                            Text { style: lens_mode_text(self.theme, self.review_is_previewing()), "Live Preview" }
                                        }
                                    }
                                    Column { style: spacer }
                                    Button {
                                        style: queue_action_btn(self.theme, true),
                                        click => self.merge_open_review_patch(),
                                        Text { style: queue_action_text(self.theme, true), "Ask Main to Merge" }
                                    }
                                    Button {
                                        style: queue_danger_btn(self.theme),
                                        click => self.discard_open_review_patch(),
                                        Text { style: queue_danger_text(self.theme), "Discard" }
                                    }
                                }
                            }
                            Column { style: review_md_card(self.theme),
                                Text { style: review_sabi_label(self.theme), "SUMMARY" }
                                Column { style: md_bubble_body,
                                    Markdown {
                                        blocks: self.review_markdown_blocks(),
                                        prose: self.prose_style(),
                                        images: self.empty_images(),
                                        link => self.link_clicked(),
                                    }
                                }
                            }
                            Column { style: sabi_section_card(self.theme),
                                Text { style: review_sabi_label(self.theme), "SABI COST · ASYMPTOTIC & ALLOCS" }
                                Text { style: xray_mono(self.theme), "{self.review_sabi_cost_headline()}" }

                                Column { style: queue_list, items: self.review_sabi_cost_functions() as frow key frow.index,
                                    Row { style: sabi_fn_row(self.theme, frow.regressed),
                                        Text { style: xray_mono(self.theme), text: frow.fn_name }
                                        Column { style: spacer }
                                        Text { style: review_sabi_value(self.theme), text: frow.complexity_delta }
                                        Text { style: xray_mono(self.theme), text: frow.alloc_summary }
                                        Text { style: queue_status_label(self.theme), text: frow.proof_method }
                                    }
                                }
                            }
                            Column { style: sabi_section_card(self.theme),
                                Text { style: review_sabi_label(self.theme), "SABI ATTENTION · SALIENCE TRIAGE" }
                                Text { style: xray_mono(self.theme), "{self.review_sabi_attention_headline()}" }
                                Column { style: queue_list, items: self.review_sabi_attention_frames() as frame key frame.index,
                                    Column { style: sabi_frame_card(self.theme, frame.is_defect),
                                        Row { style: queue_card_top_row,
                                            Column { style: sabi_badge(self.review_frame_badge_colour(frame.is_defect)),
                                                Text { style: sabi_badge_text(self.review_frame_badge_colour(frame.is_defect)), "{frame.role_label} · {frame.salience}" }
                                            }
                                            Column { style: spacer }
                                            Text { style: queue_status_label(self.theme), text: frame.obligation_label }
                                        }
                                        Text { style: queue_card_title(self.theme), text: frame.title }
                                        Text { style: xray_mono(self.theme), text: frame.region }
                                        Text { style: xray_body(self.theme), text: frame.detail }
                                    }
                                }
                            }
                            Column { style: review_diff_card(self.theme),
                                Row { style: review_diff_header(self.theme),
                                    Text { style: xray_headline(self.theme), "FILES CHANGED · {self.review_patch_files()}" }
                                    Column { style: spacer }
                                    Text { style: queue_status_label(self.theme), "Click file to fold · Alt-click any line to ask" }
                                }
                                Column { style: horizontal_rim(self.deck_rim()) }
                                Column {
                                    name: drawer_review_diff_list,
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
                                                Text { style: review_file_header_text(self.theme), text: row.text }
                                            }
                                        }
                                        Row {
                                            show: !row.is_file_header,
                                            style: review_diff_line(self.theme, row.kind),
                                            Text { style: review_diff_gutter(self.theme), text: row.gutter }
                                            Text { style: review_diff_text(self.theme, row.kind), text: row.text }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Scroll { ..,
                        show: self.is_drawer_files(),
                        style: queue_pane_scroll(self.theme, self.queue_pane_width_pixels()),
                        Row { style: file_breadcrumb_row(self.theme),
                            Button {
                                show: self.file_has_open_file(),
                                style: file_nav_btn(self.theme),
                                click => self.file_browser_back(),
                                Text { style: queue_action_text(self.theme, false), "Back" }
                            }
                            Button {
                                show: self.file_can_go_up(),
                                style: file_nav_btn(self.theme),
                                click => self.file_browser_up(),
                                Text { style: queue_action_text(self.theme, false), "Up" }
                            }
                            Text { style: file_breadcrumb_text(self.theme), "{self.file_breadcrumb_label()}" }
                            Button {
                                show: self.show_file_markdown_toggle(),
                                style: queue_action_btn(self.theme, self.file_markdown_rendered),
                                click => self.toggle_file_markdown_mode(),
                                Text { style: queue_action_text(self.theme, self.file_markdown_rendered), "{self.file_markdown_toggle_label()}" }
                            }
                            Tooltip { show: !self.file_has_open_file(), side: Side::Below, delay: self.tip_delay(),
                                Button {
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
                        Text { style: queue_section_label(self.theme), "{self.file_status_label()}" }
                        Column {
                            show: !self.file_has_open_file(),
                            style: queue_list,
                            items: self.file_entries_view() as entry key entry.index,
                            Button {
                                style: file_entry_btn(self.theme, entry.is_dir),
                                click => self.file_browser_open(entry.index),
                                Row { style: file_entry_row,
                                    Text { style: file_kind_badge(self.theme, entry.is_dir), text: entry.kind_label }
                                    Text { style: file_entry_name(self.theme, entry.is_dir), text: entry.name }
                                }
                            }
                        }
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
                            name: drawer_file_lines_list,
                            show: self.show_file_plain_lines(),
                            style: file_code_card(self.theme),
                            items: self.file_line_items() as fline key fline.number,
                            Row { style: file_code_line,
                                Text { style: file_code_gutter(self.theme), text: fline.gutter }
                                Rich { .., style: file_code_text(self.theme), runs: fline.runs, flow: RichFlow::Unbroken }
                            }
                        }
                    }
                }
                ResizeHandle {
                    show: self.show_queue_right_rim(),
                    style: rail_resize_handle,
                    tag: 'q',
                    colour: self.resize_handle_colour(),
                    hover_colour: self.resize_handle_hover_colour(),
                    action => self.on_canvas(),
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
        ClickDismiss {
                name: click_dismiss,
                show: self.any_popover_open(),
                style: whole,
                dismiss => self.dismiss_popovers(),
            }
            Column {
                name: stage_dropdown,
                show: self.stage_menu_open(),
                style: stage_dropdown_panel(
                    self.theme,
                    self.stage_dropdown_left_pixels(),
                    self.stage_dropdown_top_pixels(),
                ),
                Text { style: dropdown_caption(self.theme), "STAGES" }
                Row { style: dropdown_item_row,
                    Button {
                        name: stage_item_void,
                        style: dropdown_stage_btn(self.theme, self.is_on_void()),
                        click => self.switch_to_void(),
                        Row { style: dropdown_stage_inner,
                            Column { style: dropdown_leading_slot,
                                Column { style: status_dot(self.void_dot_colour()) }
                            }
                            Text { style: dropdown_stage_title(self.theme, self.is_on_void()), "Void" }
                            Column { style: spacer }
                            Text { style: dropdown_stage_meta(self.theme), "Home" }
                        }
                    }
                }
                Column {
                    name: stage_dropdown_list,
                    style: dropdown_list,
                    items: self.stage_menu_items() as item key item.index,
                    Row { style: dropdown_item_row,
                        Button {
                            style: dropdown_stage_btn(self.theme, item.active),
                            click => self.select_stage_by_index(item.index),
                            Row { style: dropdown_stage_inner,
                                Column { style: dropdown_leading_slot,
                                    Column { style: status_dot(self.stage_item_dot_colour(item.active, item.has_activity)) }
                                }
                                Text { style: dropdown_stage_title(self.theme, item.active), text: item.title }
                                Column { style: spacer }
                                Text { show: item.has_meta, style: dropdown_stage_meta(self.theme), text: item.meta }
                            }
                        }
                    }
                }
                Column { style: horizontal_rim(self.header_rim()) }
                Button {
                    name: new_stage_btn,
                    style: dropdown_action_btn(self.theme),
                    click => self.create_blank_stage(),
                    Row { style: dropdown_stage_inner,
                        Column { style: dropdown_leading_slot,
                            Svg { ..,
                                style: compact_glyph_slot(self.chevron_colour()),
                                source: self.icon(Icon::Plus),
                                fit: PictureFit::Contain,
                            }
                        }
                        Text { style: dropdown_stage_title(self.theme, false), "New Stage" }
                    }
                }
                Button {
                    name: new_demo_lens_btn,
                    show: !self.is_on_void(),
                    style: dropdown_action_btn(self.theme),
                    click => self.create_demo_lens(),
                    Row { style: dropdown_stage_inner,
                        Column { style: dropdown_leading_slot,
                            Svg { ..,
                                style: compact_glyph_slot(self.chevron_colour()),
                                source: self.icon(Icon::Plus),
                                fit: PictureFit::Contain,
                            }
                        }
                        Text { style: dropdown_stage_title(self.theme, false), "Demo Lens" }
                        Column { style: spacer }
                        Text { style: dropdown_stage_meta(self.theme), "Temp" }
                    }
                }
            }
            Column {
                name: prefs_popover,
                show: self.prefs_menu_open(),
                style: prefs_popover_panel(
                    self.theme,
                    self.prefs_popover_left_pixels(),
                    self.prefs_popover_top_pixels(),
                ),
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
            }
            Column {
                name: effort_popover,
                show: self.effort_menu_open(),
                style: effort_popover_panel(
                    self.theme,
                    self.effort_popover_left_pixels(),
                    self.effort_popover_top_pixels(),
                ),
                Text { style: dropdown_caption(self.theme), "GEMINI · REASONING EFFORT" }
                Button {
                    name: effort_opt_high,
                    style: effort_option_btn(self.theme, self.effort_is_high()),
                    click => self.set_effort_high(),
                    Text { style: prefs_option_text(self.theme, self.effort_is_high()), "High · Deep reasoning" }
                }
                Button {
                    name: effort_opt_med,
                    style: effort_option_btn(self.theme, self.effort_is_med()),
                    click => self.set_effort_med(),
                    Text { style: prefs_option_text(self.theme, self.effort_is_med()), "Med · Balanced" }
                }
                Button {
                    name: effort_opt_low,
                    style: effort_option_btn(self.theme, self.effort_is_low()),
                    click => self.set_effort_low(),
                    Text { style: prefs_option_text(self.theme, self.effort_is_low()), "Low · Fast replies" }
                }
            }
            Column {
                name: add_project_dropdown,
                show: self.add_project_menu_open(),
                style: stage_dropdown_panel(
                    self.theme,
                    self.add_project_dropdown_left_pixels(),
                    self.stage_dropdown_top_pixels(),
                ),
                Text { style: dropdown_caption(self.theme), "OPEN PROJECT" }
                Scroll { ..,
                    show: self.has_closed_project_menu_items(),
                    style: dropdown_scroll_list,
                    Column {
                        style: dropdown_list,
                        items: self.closed_project_menu_items() as item key item.index,
                        Button {
                            style: dropdown_stage_btn(self.theme, false),
                            click => self.select_stage_by_index(item.index),
                            Row { style: dropdown_stage_inner,
                                Text { style: dropdown_stage_title(self.theme, false), text: item.title }
                                Column { style: spacer }
                                Text { style: dropdown_stage_meta(self.theme), text: item.meta }
                            }
                        }
                    }
                }
                Column { show: self.has_closed_project_menu_items(), style: horizontal_rim(self.header_rim()) }
                Button {
                    style: dropdown_stage_btn(self.theme, false),
                    click => self.create_blank_stage(),
                    Row { style: dropdown_stage_inner,
                        Text { style: dropdown_stage_title(self.theme, false), "+ New Blank Stage" }
                    }
                }
            }
            Column {
                name: add_lens_dropdown,
                show: self.add_lens_menu_open(),
                style: stage_dropdown_panel(
                    self.theme,
                    self.add_lens_dropdown_left_pixels(),
                    self.add_lens_dropdown_top_pixels(),
                ),
                Text { style: dropdown_caption(self.theme), "OPEN LENS" }
                Scroll { ..,
                    show: self.has_closed_lens_menu_items(),
                    style: dropdown_scroll_list,
                    Column {
                        style: dropdown_list,
                        items: self.closed_lens_menu_items() as item key item.id,
                        Button {
                            style: dropdown_stage_btn(self.theme, false),
                            click => self.reopen_demo_lens(item.id),
                            Row { style: dropdown_stage_inner,
                                Text { style: dropdown_stage_title(self.theme, false), text: item.label }
                            }
                        }
                    }
                }
                Column { show: self.has_closed_lens_menu_items(), style: horizontal_rim(self.header_rim()) }
                Button {
                    name: add_lens_new_btn,
                    style: dropdown_stage_btn(self.theme, false),
                    click => self.create_demo_lens(),
                    Row { style: dropdown_stage_inner,
                        Text { style: dropdown_stage_title(self.theme, false), "+ New Demo Lens" }
                    }
                }
            }
        TargetHighlight { name: target_highlight, style: whole, targets: self.pin_highlights() }
        InspectOverlay {
            name: inspect_overlay,
            style: whole,
            active: self.is_inspect(),
            stage_id: self.inspect_stage_id(),
            hovered: self.hovered_inspect(),
            drag_pos: self.drag_pos,
            drag_target: self.drag_target,
            action => self.on_canvas(),
        }
        Column {
            show: self.show_window_resize_edges(),
            style: whole,
            Row { style: win_perimeter_cap_row,
                WindowResizeEdge { style: win_corner_cap, direction: ResizeDirection::NorthWest, rim_colour: self.sidebar_rim(), action => self.on_canvas() }
                WindowResizeEdge { name: win_resize_north, style: win_edge_horiz, direction: ResizeDirection::North, rim_colour: self.sidebar_rim(), action => self.on_canvas() }
                WindowResizeEdge { style: win_corner_cap, direction: ResizeDirection::NorthEast, rim_colour: self.sidebar_rim(), action => self.on_canvas() }
            }
            Row { style: win_perimeter_mid_row,
                WindowResizeEdge { name: win_resize_west, style: win_edge_vert, direction: ResizeDirection::West, rim_colour: self.sidebar_rim(), action => self.on_canvas() }
                Column { style: spacer }
                WindowResizeEdge { name: win_resize_east, style: win_edge_vert, direction: ResizeDirection::East, rim_colour: self.sidebar_rim(), action => self.on_canvas() }
            }
            Row { style: win_perimeter_cap_row,
                WindowResizeEdge { style: win_corner_cap, direction: ResizeDirection::SouthWest, rim_colour: self.sidebar_rim(), action => self.on_canvas() }
                WindowResizeEdge { name: win_resize_south, style: win_edge_horiz, direction: ResizeDirection::South, rim_colour: self.sidebar_rim(), action => self.on_canvas() }
                WindowResizeEdge { style: win_corner_cap, direction: ResizeDirection::SouthEast, rim_colour: self.sidebar_rim(), action => self.on_canvas() }
            }
        }
    }
}

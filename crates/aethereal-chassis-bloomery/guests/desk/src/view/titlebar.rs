//! Studio titlebar subview: brand button, Projects sidebar toggle, Preferences popover, Right Panel toggle, and window controls.

use crate::Desk;
use crate::canvas::TitlebarDrag;
use crate::styles::{
    HERO_STAMP, WorkbenchTheme, chrome, compact_glyph_slot, dropdown_caption, header_icon_btn, hero_blossom,
    horizontal_rim, prefs_caption_note, prefs_option_btn, prefs_option_row, prefs_option_text, prefs_popover_panel,
    queue_badge_text, rail_chrome_cluster, stage_picker_row, stamp_layer, status_dot, studio_titlebar_row,
    studio_titlebar_shell, tip_box, tip_text, titlebar_brand_btn, titlebar_drag_slot, titlebar_left_cluster,
    titlebar_rebuild_status, titlebar_rebuild_status_text, titlebar_sep, titlebar_status_pill, titlebar_status_text,
    titlebar_win_cluster, topbar_panel_toggle_btn, topbar_panel_toggle_text, whole, win_ctrl_btn,
};
use aethereal_lattice::icons::Icon;
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Grid cell wrapper placing one window control button and its tooltip in its OS-specific column.
    win_ctrl_slot(col: Placed) {
        row: Placed::At { line: 1, span: 1 },
        column: col,
        shrink: 0.0,
    }

    /// Compact inline row pairing a theme color swatch dot with its label.
    theme_option_inner {
        gap: Gap { columns: Space::Pixels(6.0), rows: Space::Pixels(0.0) },
        align_items: Alignment::Center,
    }

    /// 9px circular preview swatch showing a theme's surface color in the Settings popover.
    theme_swatch_dot(theme: WorkbenchTheme) {
        width: Length::Pixels(9.0),
        height: Length::Pixels(9.0),
        radius: 4.5,
        background: chrome(theme).sidebar_bg,
        border: Border { width: 1.0, colour: chrome(theme).ink_muted },
        shrink: 0.0,
    }
}

aethereal_ui::subview! { Titlebar for Desk, ui,
    Column {
        name: studio_titlebar,
        style: studio_titlebar_shell(self.theme),
        Grid {
            style: studio_titlebar_row {
                padding: self.titlebar_row_padding(),
                columns: self.titlebar_row_columns(),
                rows: vec![Track::Share(1.0)],
            },
            Row {
                style: titlebar_left_cluster {
                    row: Placed::At { line: 1, span: 1 },
                    column: self.titlebar_left_cluster_column(),
                },
                Button {
                    name: brand_home_btn,
                    style: titlebar_brand_btn,
                    tooltip: "Bloomery Studio (Void)",
                    tooltip_delay: self.tip_delay(),
                    tooltip_style: tip_box(self.theme),
                    tooltip_text_style: tip_text(self.theme),
                    click => self.switch_to_void(),
                    Row { style: stage_picker_row,
                        Stack { name: hero_stamp, style: hero_blossom,
                            Svg { .., style: stamp_layer(HERO_STAMP, self.stamp_frame_colour()), source: self.hero_seal(), fit: PictureFit::Contain }
                            Svg { style: stamp_layer(HERO_STAMP, self.stamp_blossom_colour()), source: self.blossom(), fit: PictureFit::Contain, angle: self.bloom_angle() }
                            Svg { style: stamp_layer(HERO_STAMP, self.stamp_heart_colour()), source: self.stamens(), fit: PictureFit::Contain, angle: self.heart_angle() }
                        }
                    }
                }
                Button {
                    name: projects_sidebar_btn,
                    style: topbar_panel_toggle_btn(self.theme, self.projects_sidebar_open()),
                    tooltip: "{self.projects_sidebar_tooltip()}",
                    tooltip_delay: self.tip_delay(),
                    tooltip_style: tip_box(self.theme),
                    tooltip_text_style: tip_text(self.theme),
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
                Row {
                    name: stage_rebuild_status,
                    show: self.has_rebuilding_stages(),
                    style: titlebar_rebuild_status,
                    Column { style: status_dot(self.rebuilding_stage_dot_colour()) }
                    Text {
                        name: stage_rebuild_status_text,
                        style: titlebar_rebuild_status_text(self.theme),
                        "{self.rebuilding_stages_label()}"
                    }
                }
            }
            Stack {
                style: titlebar_drag_slot {
                    width: Length::Share(1.0),
                    align_self: SelfAlign::Own(Alignment::Stretch),
                    row: Placed::At { line: 1, span: 1 },
                    column: self.titlebar_drag_slot_column(),
                },
                Row { style: titlebar_status_pill(self.theme, self.is_recording(), self.is_waiting()),
                    Column {
                        show: self.titlebar_status_dot_visible(),
                        style: status_dot(self.titlebar_status_dot_colour()),
                    }
                    Text {
                        style: titlebar_status_text(self.theme, self.is_recording(), self.window_focused),
                        "{self.titlebar_breadcrumb_label()}"
                    }
                }
                TitlebarDrag {
                    name: titlebar_drag,
                    style: whole,
                    action => self.on_window_chrome(),
                }
            }
            Row {
                style: rail_chrome_cluster {
                    row: Placed::At { line: 1, span: 1 },
                    column: self.titlebar_right_cluster_column(),
                },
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
                                    style: prefs_option_btn(self.theme, self.theme == WorkbenchTheme::Sumi),
                                    click => self.set_theme(WorkbenchTheme::Sumi),
                                    Row { style: theme_option_inner,
                                        Column { style: theme_swatch_dot(WorkbenchTheme::Sumi) }
                                        Text { style: prefs_option_text(self.theme, self.theme == WorkbenchTheme::Sumi), "Sumi (Dark)" }
                                    }
                                }
                                Button {
                                    name: theme_obsidian_btn,
                                    style: prefs_option_btn(self.theme, self.theme == WorkbenchTheme::Obsidian),
                                    click => self.set_theme(WorkbenchTheme::Obsidian),
                                    Row { style: theme_option_inner,
                                        Column { style: theme_swatch_dot(WorkbenchTheme::Obsidian) }
                                        Text { style: prefs_option_text(self.theme, self.theme == WorkbenchTheme::Obsidian), "Obsidian (Dark)" }
                                    }
                                }
                            }
                            Row { style: prefs_option_row,
                                Button {
                                    name: theme_kuro_btn,
                                    style: prefs_option_btn(self.theme, self.theme == WorkbenchTheme::Kuro),
                                    click => self.set_theme(WorkbenchTheme::Kuro),
                                    Row { style: theme_option_inner,
                                        Column { style: theme_swatch_dot(WorkbenchTheme::Kuro) }
                                        Text { style: prefs_option_text(self.theme, self.theme == WorkbenchTheme::Kuro), "Kuro (Dark)" }
                                    }
                                }
                                Button {
                                    name: theme_washi_btn,
                                    style: prefs_option_btn(self.theme, self.theme == WorkbenchTheme::Washi),
                                    click => self.set_theme(WorkbenchTheme::Washi),
                                    Row { style: theme_option_inner,
                                        Column { style: theme_swatch_dot(WorkbenchTheme::Washi) }
                                        Text { style: prefs_option_text(self.theme, self.theme == WorkbenchTheme::Washi), "Washi (Light)" }
                                    }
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
                            Text { style: dropdown_caption(self.theme), "INSPECTOR POSITION" }
                            Row { style: prefs_option_row,
                                Button {
                                    name: dock_left_btn,
                                    style: prefs_option_btn(self.theme, self.is_left_rail()),
                                    click => self.set_dock_left(),
                                    Text { style: prefs_option_text(self.theme, self.is_left_rail()), "Left" }
                                }
                                Button {
                                    name: dock_right_btn,
                                    style: prefs_option_btn(self.theme, self.is_right_rail()),
                                    click => self.set_dock_right(),
                                    Text { style: prefs_option_text(self.theme, self.is_right_rail()), "Right" }
                                }
                            }
                            Text { style: prefs_caption_note(self.theme), "Choose which side holds the Chat and Inspector panel." }
                            Column { style: horizontal_rim(self.header_rim()) }
                            Text { style: dropdown_caption(self.theme), "AGENT GUIDANCE CHECKPOINTS" }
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
                            Text { style: prefs_caption_note(self.theme), "{self.agent_guidance_cadence_hint()}" }
                            Column { style: horizontal_rim(self.header_rim()) }
                            Text { style: dropdown_caption(self.theme), "IDLE AGENT SLEEP" }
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
                            Text { style: prefs_caption_note(self.theme), "Pause idle agents automatically to save memory." }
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
                            Text { style: dropdown_caption(self.theme), "MAX OPEN CHAT TABS" }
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
                            Text { style: prefs_caption_note(self.theme), "Maximum agent tabs kept open in the chat bar." }
                        }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "Settings" }
                    }
                }
                Button {
                    name: right_panel_btn,
                    style: topbar_panel_toggle_btn(self.theme, self.right_panel_open()),
                    tooltip: "{self.inspector_panel_tooltip()}",
                    tooltip_delay: self.tip_delay(),
                    tooltip_style: tip_box(self.theme),
                    tooltip_text_style: tip_text(self.theme),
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
            }
            Column {
                name: titlebar_sep,
                style: titlebar_sep(self.theme) {
                    row: Placed::At { line: 1, span: 1 },
                    column: self.titlebar_sep_column(),
                },
            }
            Grid {
                style: titlebar_win_cluster {
                    row: Placed::At { line: 1, span: 1 },
                    column: self.titlebar_win_cluster_column(),
                    columns: vec![Track::Auto, Track::Auto, Track::Auto],
                    rows: vec![Track::Auto],
                },
                Column {
                    style: win_ctrl_slot(self.win_min_btn_column()),
                    Button {
                        name: win_min_btn,
                        style: win_ctrl_btn(false),
                        tooltip: "Minimize",
                        tooltip_delay: self.tip_delay(),
                        tooltip_style: tip_box(self.theme),
                        tooltip_text_style: tip_text(self.theme),
                        click => self.window_minimize(),
                        Svg { ..,
                            style: compact_glyph_slot(self.titlebar_win_icon_colour()),
                            source: self.icon(Icon::Minus),
                            fit: PictureFit::Contain,
                        }
                    }
                }
                Column {
                    style: win_ctrl_slot(self.win_max_btn_column()),
                    Button {
                        name: win_max_btn,
                        style: win_ctrl_btn(false),
                        tooltip: "{self.window_max_tooltip()}",
                        tooltip_delay: self.tip_delay(),
                        tooltip_style: tip_box(self.theme),
                        tooltip_text_style: tip_text(self.theme),
                        click => self.window_toggle_maximize(),
                        Svg { ..,
                            style: compact_glyph_slot(self.titlebar_win_icon_colour()),
                            source: self.window_max_icon(),
                            fit: PictureFit::Contain,
                        }
                    }
                }
                Column {
                    style: win_ctrl_slot(self.win_close_btn_column()),
                    Button {
                        name: win_close_btn,
                        style: win_ctrl_btn(true) {
                            hover_background: self.close_hover_bg(),
                            press_background: self.close_press_bg(),
                        },
                        tooltip: "Close",
                        tooltip_delay: self.tip_delay(),
                        tooltip_style: tip_box(self.theme),
                        tooltip_text_style: tip_text(self.theme),
                        click => self.window_close(),
                        Svg { ..,
                            style: compact_glyph_slot(self.titlebar_close_icon_colour()),
                            source: self.icon(Icon::Clear),
                            fit: PictureFit::Contain,
                        }
                    }
                }
            }
        }
        Column { style: horizontal_rim(self.header_rim()) }
    }
}

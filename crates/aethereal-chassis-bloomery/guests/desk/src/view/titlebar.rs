//! Studio titlebar subview: brand button, Projects sidebar toggle, Settings button, Right Panel toggle, and window controls.

use crate::Desk;
use crate::canvas::TitlebarDrag;
use crate::styles::{
    HERO_STAMP, compact_glyph_slot, header_icon_btn, hero_blossom, horizontal_rim, queue_badge_text,
    rail_chrome_cluster, stage_picker_row, stamp_layer, status_dot, studio_titlebar_row, studio_titlebar_shell,
    tip_box, tip_text, titlebar_brand_btn, titlebar_drag_slot, titlebar_left_cluster, titlebar_rebuild_status,
    titlebar_rebuild_status_text, titlebar_sep, titlebar_status_pill, titlebar_status_text, titlebar_win_cluster,
    topbar_panel_toggle_btn, topbar_panel_toggle_text, whole, win_ctrl_btn,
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
                    tooltip: "Bloomery Studio (General)",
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
                            name: projects_attention_dot,
                            show: self.show_projects_titlebar_attention_dot(),
                            style: status_dot(self.projects_titlebar_attention_colour()),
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
                Button {
                    name: prefs_btn,
                    style: header_icon_btn(self.theme, self.settings_modal_open()),
                    tooltip: "Settings",
                    tooltip_delay: self.tip_delay(),
                    tooltip_style: tip_box(self.theme),
                    tooltip_text_style: tip_text(self.theme),
                    click => self.toggle_settings_modal(),
                    Svg { ..,
                        style: compact_glyph_slot(self.chevron_colour()),
                        source: self.icon(Icon::Settings),
                        fit: PictureFit::Contain,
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

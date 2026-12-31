//! Center workspace tab strip subview: pure closable instanced App, Review, Agent, History, and multi-file
//! tabs with `min_width` and horizontal scrolling (Bloomery ADR-0007).

use crate::Desk;
use crate::styles::{
    STAGE_LENS_STRIP_HEIGHT_PIXELS, agent_dropdown_label, agent_dropdown_meta, agent_dropdown_panel,
    agent_dropdown_row, file_stage_view_as_btn, file_stage_view_as_row, file_stage_view_as_text, horizontal_rim,
    lens_tab_body, lens_tab_btn, lens_tab_close_btn, lens_tab_divider, lens_tab_shell, lens_tab_text, lens_tab_top_bar,
    remove_x_text, spacer, stage_lens_strip, stage_lens_strip_row, tiny_glyph_slot, tool_chevron,
};
use aethereal_lattice::icons::Icon;
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::Colour;
use aethereal_ui::Axis;
use aethereal_ui::prelude::*;

const INSTANCED_TAB_MIN_WIDTH_PIXELS: f32 = 104.0;
const INSTANCED_TAB_MAX_WIDTH_PIXELS: f32 = 180.0;

aethereal_ui::style! {
    /// Horizontally scrollable viewport holding all instanced closable tabs without ever crushing tab labels.
    lens_tabs_scroll_view {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        height: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS - 1.0),
        align_items: Alignment::Stretch,
    }
    /// Non-shrinking horizontal track inside `lens_tabs_scroll_view` so tabs retain `min_width` and scroll smoothly.
    lens_tabs_track {
        grow: 0.0,
        shrink: 0.0,
        height: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS - 1.0),
        gap: gap(0.0, 0.0),
        align_items: Alignment::Stretch,
    }
    /// Wrapper holding one instanced file tab cell and its trailing vertical hairline divider.
    lens_file_tab_unit {
        grow: 0.0,
        shrink: 0.0,
        height: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS - 1.0),
        gap: gap(0.0, 0.0),
        align_items: Alignment::Stretch,
    }
    /// Inner icon + ellipsizing label row inside one instanced file tab button.
    lens_file_tab_label_row {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Trailing container anchoring the quiet 1px neutral hairline `Stages` launcher at the right edge of `LensStrip`.
    lens_stages_launcher_wrap {
        grow: 0.0,
        shrink: 0.0,
        height: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS - 1.0),
        padding: pad(6.0, 8.0, 0.0, 0.0),
        align_items: Alignment::Center,
    }
    /// Quiet muted empty-state padding inside the `Stages` dropdown when no standalone stages are deployed.
    lens_stages_empty_row {
        padding: pad(10.0, 10.0, 6.0, 6.0),
    }
}

aethereal_ui::subview! { LensStrip for Desk, ui,
    Column {
        name: stage_lens_strip,
        style: stage_lens_strip(self.theme, self.stage_well_left_pixels(), self.stage_well_width_pixels()),
        Row { style: stage_lens_strip_row,
            Scroll { ..,
                name: lens_tabs_scroll,
                show: self.has_any_instanced_lens_tab(),
                axis: Axis::Row,
                scrollbar: Scrollbar::Hidden,
                keeps: Keeps::End,
                style: lens_tabs_scroll_view,
                Row {
                    name: lens_tabs_track,
                    style: lens_tabs_track,
                    Column {
                        show: self.has_open_app_tab(),
                        style: lens_tab_shell(self.theme, self.is_app_lens_active()) {
                            shrink: 0.0,
                            min_width: Length::Pixels(INSTANCED_TAB_MIN_WIDTH_PIXELS),
                            max_width: Length::Pixels(INSTANCED_TAB_MAX_WIDTH_PIXELS),
                            hover_background: self.sidebar_hover_bg(),
                        },
                        Column { style: lens_tab_top_bar(self.theme, self.is_app_lens_active()) }
                        Row { style: lens_tab_body { padding: pad(0.0, 4.0, 0.0, 0.0) },
                            Button {
                                name: lens_app_tab,
                                style: lens_tab_btn {
                                    grow: 1.0,
                                    shrink: 1.0,
                                    min_width: Length::Pixels(0.0),
                                    justify_content: Distribute::Start,
                                    padding: pad(8.0, 4.0, 0.0, 0.0),
                                    hover_background: Colour::CLEAR,
                                    press_background: Colour::CLEAR,
                                },
                                click => self.select_app_lens(),
                                Row { style: lens_file_tab_label_row,
                                    Svg { ..,
                                        style: tiny_glyph_slot(self.chevron_colour()),
                                        source: self.app_play_icon(),
                                        fit: PictureFit::Contain,
                                    }
                                    Text { style: lens_tab_text(self.theme, self.is_app_lens_active()), "{self.active_stage_title()}" }
                                }
                            }
                            Button {
                                name: lens_app_close_btn,
                                style: lens_tab_close_btn {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.close_app_tab(),
                                Text { style: remove_x_text(self.theme), "×" }
                            }
                        }
                    }
                    Column { show: self.has_open_app_tab(), style: lens_tab_divider(self.theme) }
                    Column {
                        show: self.has_open_review_tab(),
                        style: lens_tab_shell(self.theme, self.is_review_lens_active()) {
                            shrink: 0.0,
                            min_width: Length::Pixels(INSTANCED_TAB_MIN_WIDTH_PIXELS),
                            max_width: Length::Pixels(INSTANCED_TAB_MAX_WIDTH_PIXELS),
                            hover_background: self.sidebar_hover_bg(),
                        },
                        Column { style: lens_tab_top_bar(self.theme, self.is_review_lens_active()) }
                        Row { style: lens_tab_body { padding: pad(0.0, 4.0, 0.0, 0.0) },
                            Button {
                                name: lens_review_tab,
                                style: lens_tab_btn {
                                    grow: 1.0,
                                    shrink: 1.0,
                                    min_width: Length::Pixels(0.0),
                                    justify_content: Distribute::Start,
                                    padding: pad(8.0, 4.0, 0.0, 0.0),
                                    hover_background: Colour::CLEAR,
                                    press_background: Colour::CLEAR,
                                },
                                click => self.select_review_lens(),
                                Text { style: lens_tab_text(self.theme, self.is_review_lens_active()), "{self.review_tab_label()}" }
                            }
                            Button {
                                name: lens_review_close_btn,
                                style: lens_tab_close_btn {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.close_patch_review(),
                                Text { style: remove_x_text(self.theme), "×" }
                            }
                        }
                    }
                    Column { show: self.has_open_review_tab(), style: lens_tab_divider(self.theme) }
                    Column {
                        show: self.has_open_agent_stage_tab(),
                        style: lens_tab_shell(self.theme, self.is_agent_lens_active()) {
                            shrink: 0.0,
                            min_width: Length::Pixels(INSTANCED_TAB_MIN_WIDTH_PIXELS),
                            max_width: Length::Pixels(INSTANCED_TAB_MAX_WIDTH_PIXELS),
                            hover_background: self.sidebar_hover_bg(),
                        },
                        Column { style: lens_tab_top_bar(self.theme, self.is_agent_lens_active()) }
                        Row { style: lens_tab_body { padding: pad(0.0, 4.0, 0.0, 0.0) },
                            Button {
                                name: lens_agent_tab,
                                style: lens_tab_btn {
                                    grow: 1.0,
                                    shrink: 1.0,
                                    min_width: Length::Pixels(0.0),
                                    justify_content: Distribute::Start,
                                    padding: pad(8.0, 4.0, 0.0, 0.0),
                                    hover_background: Colour::CLEAR,
                                    press_background: Colour::CLEAR,
                                },
                                click => self.select_agent_lens(),
                                Text { style: lens_tab_text(self.theme, self.is_agent_lens_active()), "{self.agent_stage_tab_label()}" }
                            }
                            Button {
                                name: lens_agent_close_btn,
                                style: lens_tab_close_btn {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.close_agent_stage_tab(),
                                Text { style: remove_x_text(self.theme), "×" }
                            }
                        }
                    }
                    Column { show: self.has_open_agent_stage_tab(), style: lens_tab_divider(self.theme) }
                    Column {
                        show: self.is_history_lens_active(),
                        style: lens_tab_shell(self.theme, true) {
                            shrink: 0.0,
                            min_width: Length::Pixels(INSTANCED_TAB_MIN_WIDTH_PIXELS),
                            max_width: Length::Pixels(INSTANCED_TAB_MAX_WIDTH_PIXELS),
                            hover_background: self.sidebar_hover_bg(),
                        },
                        Column { style: lens_tab_top_bar(self.theme, true) }
                        Row { style: lens_tab_body { padding: pad(0.0, 4.0, 0.0, 0.0) },
                            Button {
                                name: lens_history_tab,
                                style: lens_tab_btn {
                                    grow: 1.0,
                                    shrink: 1.0,
                                    min_width: Length::Pixels(0.0),
                                    justify_content: Distribute::Start,
                                    padding: pad(8.0, 4.0, 0.0, 0.0),
                                    hover_background: Colour::CLEAR,
                                    press_background: Colour::CLEAR,
                                },
                                click => self.open_history_lens(),
                                Text { style: lens_tab_text(self.theme, true), "History" }
                            }
                            Button {
                                name: lens_history_close_btn,
                                style: lens_tab_close_btn {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.close_history_lens(),
                                Text { style: remove_x_text(self.theme), "×" }
                            }
                        }
                    }
                    Column { show: self.is_history_lens_active(), style: lens_tab_divider(self.theme) }
                    Row {
                        name: lens_stage_tabs_row,
                        show: self.has_open_stage_tabs(),
                        style: lens_tabs_track,
                        items: self.open_stage_tab_items() as stab key stab.id,
                        Row { style: lens_file_tab_unit,
                            Column {
                                style: lens_tab_shell(self.theme, stab.active) {
                                    shrink: 0.0,
                                    min_width: Length::Pixels(INSTANCED_TAB_MIN_WIDTH_PIXELS),
                                    max_width: Length::Pixels(INSTANCED_TAB_MAX_WIDTH_PIXELS),
                                    hover_background: self.sidebar_hover_bg(),
                                },
                                Column { style: lens_tab_top_bar(self.theme, stab.active) }
                                Row { style: lens_tab_body { padding: pad(0.0, 4.0, 0.0, 0.0) },
                                    Button {
                                        style: lens_tab_btn {
                                            grow: 1.0,
                                            shrink: 1.0,
                                            min_width: Length::Pixels(0.0),
                                            justify_content: Distribute::Start,
                                            padding: pad(8.0, 4.0, 0.0, 0.0),
                                            hover_background: Colour::CLEAR,
                                            press_background: Colour::CLEAR,
                                        },
                                        click => self.select_stage_tab(stab.id),
                                        Row { style: lens_file_tab_label_row,
                                            Svg { ..,
                                                style: tiny_glyph_slot(self.chevron_colour()),
                                                source: self.app_play_icon(),
                                                fit: PictureFit::Contain,
                                            }
                                            Text { style: lens_tab_text(self.theme, stab.active), text: stab.label }
                                        }
                                    }
                                    Button {
                                        style: lens_tab_close_btn {
                                            hover_background: self.sidebar_hover_bg(),
                                            press_background: self.sidebar_press_bg(),
                                        },
                                        click => self.close_stage_tab(stab.id),
                                        Text { style: remove_x_text(self.theme), "×" }
                                    }
                                }
                            }
                            Column { style: lens_tab_divider(self.theme) }
                        }
                    }
                    Column {
                        show: self.has_open_code_stage(),
                        style: lens_tab_shell(self.theme, self.is_code_lens_active()) {
                            shrink: 0.0,
                            min_width: Length::Pixels(INSTANCED_TAB_MIN_WIDTH_PIXELS),
                            max_width: Length::Pixels(INSTANCED_TAB_MAX_WIDTH_PIXELS),
                            hover_background: self.sidebar_hover_bg(),
                        },
                        Column { style: lens_tab_top_bar(self.theme, self.is_code_lens_active()) }
                        Row { style: lens_tab_body { padding: pad(0.0, 4.0, 0.0, 0.0) },
                            Button {
                                name: lens_code_tab,
                                style: lens_tab_btn {
                                    grow: 1.0,
                                    shrink: 1.0,
                                    min_width: Length::Pixels(0.0),
                                    justify_content: Distribute::Start,
                                    padding: pad(8.0, 4.0, 0.0, 0.0),
                                    hover_background: Colour::CLEAR,
                                    press_background: Colour::CLEAR,
                                },
                                click => self.select_code_lens(),
                                Row { style: lens_file_tab_label_row,
                                    Svg { ..,
                                        style: tiny_glyph_slot(self.chevron_colour()),
                                        source: self.mark_code_file(),
                                        fit: PictureFit::Contain,
                                    }
                                    Text { style: lens_tab_text(self.theme, self.is_code_lens_active()), "{self.code_stage_tab_label()}" }
                                }
                            }
                            Button {
                                name: lens_code_close_btn,
                                style: lens_tab_close_btn {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.close_code_stage_tab(),
                                Text { style: remove_x_text(self.theme), "×" }
                            }
                        }
                    }
                    Column { show: self.has_open_code_stage(), style: lens_tab_divider(self.theme) }
                    Column {
                        show: self.has_open_inbox_stage(),
                        style: lens_tab_shell(self.theme, self.is_inbox_lens_active()) {
                            shrink: 0.0,
                            min_width: Length::Pixels(INSTANCED_TAB_MIN_WIDTH_PIXELS),
                            max_width: Length::Pixels(INSTANCED_TAB_MAX_WIDTH_PIXELS),
                            hover_background: self.sidebar_hover_bg(),
                        },
                        Column { style: lens_tab_top_bar(self.theme, self.is_inbox_lens_active()) }
                        Row { style: lens_tab_body { padding: pad(0.0, 4.0, 0.0, 0.0) },
                            Button {
                                name: lens_inbox_tab,
                                style: lens_tab_btn {
                                    grow: 1.0,
                                    shrink: 1.0,
                                    min_width: Length::Pixels(0.0),
                                    justify_content: Distribute::Start,
                                    padding: pad(8.0, 4.0, 0.0, 0.0),
                                    hover_background: Colour::CLEAR,
                                    press_background: Colour::CLEAR,
                                },
                                click => self.select_inbox_lens(),
                                Row { style: lens_file_tab_label_row,
                                    Svg { ..,
                                        style: tiny_glyph_slot(self.chevron_colour()),
                                        source: self.mark_inbox(),
                                        fit: PictureFit::Contain,
                                    }
                                    Text { style: lens_tab_text(self.theme, self.is_inbox_lens_active()), "Inbox" }
                                }
                            }
                            Button {
                                name: lens_inbox_close_btn,
                                style: lens_tab_close_btn {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.close_inbox_stage_tab(),
                                Text { style: remove_x_text(self.theme), "×" }
                            }
                        }
                    }
                    Column { show: self.has_open_inbox_stage(), style: lens_tab_divider(self.theme) }
                    Row {
                        name: lens_file_tabs_row,
                        show: self.has_open_file_tab(),
                        style: lens_tabs_track,
                        items: self.open_file_tab_items() as ftab key ftab.id,
                        Row { style: lens_file_tab_unit,
                            Column {
                                style: lens_tab_shell(self.theme, ftab.active) {
                                    shrink: 0.0,
                                    min_width: Length::Pixels(INSTANCED_TAB_MIN_WIDTH_PIXELS),
                                    max_width: Length::Pixels(INSTANCED_TAB_MAX_WIDTH_PIXELS),
                                    hover_background: self.sidebar_hover_bg(),
                                },
                                Column { style: lens_tab_top_bar(self.theme, ftab.active) }
                                Row { style: lens_tab_body { padding: pad(0.0, 4.0, 0.0, 0.0) },
                                    Button {
                                        style: lens_tab_btn {
                                            grow: 1.0,
                                            shrink: 1.0,
                                            min_width: Length::Pixels(0.0),
                                            justify_content: Distribute::Start,
                                            padding: pad(8.0, 4.0, 0.0, 0.0),
                                            hover_background: Colour::CLEAR,
                                            press_background: Colour::CLEAR,
                                        },
                                        click => self.select_file_tab(ftab.id),
                                        Row { style: lens_file_tab_label_row,
                                            Svg { ..,
                                                style: tiny_glyph_slot(ftab.icon_colour),
                                                source: ftab.icon,
                                                fit: PictureFit::Contain,
                                            }
                                            Text { style: lens_tab_text(self.theme, ftab.active), text: ftab.label }
                                        }
                                    }
                                    Button {
                                        style: lens_tab_close_btn {
                                            hover_background: self.sidebar_hover_bg(),
                                            press_background: self.sidebar_press_bg(),
                                        },
                                        click => self.close_file_tab(ftab.id),
                                        Text { style: remove_x_text(self.theme), "×" }
                                    }
                                }
                            }
                            Column { style: lens_tab_divider(self.theme) }
                        }
                    }
                }
            }
            Column { show: !self.has_any_instanced_lens_tab(), style: spacer }
            Row { style: lens_stages_launcher_wrap,
                Popup { ..,
                    name: stages_launcher_btn,
                    side: Side::Below,
                    inside: Inside::Closes,
                    style: file_stage_view_as_btn(self.theme),
                    Row { style: file_stage_view_as_row,
                        Text {
                            name: stages_launcher_label,
                            style: file_stage_view_as_text(self.theme),
                            "Stages"
                        }
                        Svg { ..,
                            style: tool_chevron(self.chevron_colour()),
                            source: self.icon(Icon::ChevronDown),
                            fit: PictureFit::Contain,
                        }
                    }
                    Column {
                        name: stages_launcher_menu,
                        style: agent_dropdown_panel(self.theme),
                        Column {
                            name: stages_launcher_items,
                            show: self.has_deployed_standalone_stages(),
                            items: self.deployed_standalone_stage_items() as stage_opt key stage_opt.id,
                            Button {
                                style: agent_dropdown_row(self.theme, false) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.launch_standalone_stage(stage_opt.id),
                                Text { style: agent_dropdown_label(self.theme, false), text: stage_opt.label }
                            }
                        }
                        Row {
                            name: stages_launcher_empty,
                            show: !self.has_deployed_standalone_stages(),
                            style: lens_stages_empty_row,
                            Text { style: agent_dropdown_meta(self.theme), "No stages deployed" }
                        }
                    }
                }
            }
        }
        Column { style: horizontal_rim(self.header_rim()) }
    }
}

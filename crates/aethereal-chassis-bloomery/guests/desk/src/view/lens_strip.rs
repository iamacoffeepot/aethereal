//! Stage lens tab strip subview (Game, Scratchpad, Review, Agent, History, and File lenses).

use crate::Desk;
use crate::styles::{
    horizontal_rim, lens_tab_body, lens_tab_btn, lens_tab_close_btn, lens_tab_divider, lens_tab_shell, lens_tab_text,
    lens_tab_top_bar, lens_tabs_row, remove_x_text, spacer, stage_lens_strip, stage_lens_strip_row,
    stage_upgrade_tab_disabled_shell, stage_upgrade_tab_disabled_text, stage_upgrade_tab_failed_shell,
    stage_upgrade_tab_failed_text, stage_upgrade_tab_inner, status_dot,
};
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;

aethereal_ui::subview! { LensStrip for Desk, ui,
    Column {
        name: stage_lens_strip,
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
            Column { style: lens_tab_shell(self.theme, self.is_swarm_lens_active()),
                Column { style: lens_tab_top_bar(self.theme, self.is_swarm_lens_active()) }
                Row { style: lens_tab_body,
                    Button {
                        name: lens_swarm_tab,
                        style: lens_tab_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.select_swarm_lens(),
                        Text { style: lens_tab_text(self.theme, self.is_swarm_lens_active()), "Swarm" }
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
            Row {
                name: stage_upgrade_tabs,
                show: self.has_stage_upgrades(),
                style: lens_tabs_row,
                items: self.stage_upgrade_tab_items() as upgrade key upgrade.index,
                Row { style: lens_tabs_row,
                    Column {
                        show: upgrade.rebuilding,
                        style: stage_upgrade_tab_disabled_shell(self.theme),
                        Row { style: stage_upgrade_tab_inner,
                            Column { style: status_dot(upgrade.dot_colour) }
                            Text {
                                style: stage_upgrade_tab_disabled_text(self.theme),
                                text: upgrade.label,
                            }
                        }
                    }
                    Column {
                        show: !upgrade.rebuilding,
                        style: stage_upgrade_tab_failed_shell(self.theme, upgrade.selected),
                        Button {
                            style: lens_tab_btn {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.select_failed_stage_upgrade(upgrade.index),
                            Row { style: stage_upgrade_tab_inner,
                                Column { style: status_dot(upgrade.dot_colour) }
                                Text {
                                    style: stage_upgrade_tab_failed_text(self.theme, upgrade.selected),
                                    text: upgrade.label,
                                }
                            }
                        }
                    }
                    Column { style: lens_tab_divider(self.theme) }
                }
            }
            Column { style: spacer }
        }
        Column { style: horizontal_rim(self.header_rim()) }
    }
}

//! Right Project Panel subview: tab bar, resize handles, and Chat/Queue/Files/Export subview mounts.

use crate::Desk;
use crate::canvas::ResizeHandle;
use crate::styles::{
    drawer_tab_btn, drawer_tab_strip, drawer_tab_text, horizontal_rim, queue_card_top_row, queue_drawer_tab_badge,
    queue_drawer_tab_badge_text, rail_or_void_body, rail_or_void_shell, rail_resize_handle, right_panel_header, spacer,
};
use aethereal_ui::prelude::*;
pub mod chat;
pub mod composer;
pub mod export;
pub mod files;
pub mod queue;
pub mod swarm;

aethereal_ui::subview! { RightPanel for Desk, ui,
    Row {
        name: sidebar,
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
                        name: panel_tab_swarm,
                        style: drawer_tab_btn(self.theme, self.is_drawer_swarm()) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.select_drawer_swarm(),
                        Row { style: queue_card_top_row,
                            Text { style: drawer_tab_text(self.theme, self.is_drawer_swarm()), "Swarm" }
                            Column { show: self.show_swarm_count_badge(), style: queue_drawer_tab_badge(self.theme),
                                Text { style: queue_drawer_tab_badge_text(self.theme), "{self.swarm_count_badge_text()}" }
                            }
                        }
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
            subview chat::ChatPane { show: self.is_drawer_chat() }
            subview swarm::SwarmPane { show: self.is_drawer_swarm() }

            subview queue::QueuePane { show: self.is_drawer_queue() }
            subview files::FilesPane { show: self.is_drawer_files() }

            subview export::ExportPane { show: self.is_drawer_export() }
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
}

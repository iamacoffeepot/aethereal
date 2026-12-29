//! Center Stage `Swarm` interactive Spatial Topology Map subview (Bloomery ADR-0006 Phase 2B).

use crate::Desk;
use crate::styles::{
    agent_dropdown_label, agent_dropdown_row, agent_stage_shell, dropdown_caption, horizontal_rim, spacer,
    swarm_action_btn, swarm_action_btn_text, swarm_canvas_scroll, swarm_control_caption, swarm_control_meta,
    swarm_control_pill, swarm_edge_arrow, swarm_edge_connector, swarm_edge_plus_btn, swarm_edge_plus_text,
    swarm_gate_popup, swarm_node_card, swarm_node_header_btn, swarm_node_list, swarm_node_meta, swarm_node_thumb_btn,
    swarm_node_thumb_caption, swarm_node_thumb_footer, swarm_node_thumb_picture, swarm_node_title, swarm_node_top_row,
    swarm_pill, swarm_pill_text, swarm_stage_card, swarm_stage_header_btn, swarm_stage_header_row,
    swarm_stage_slot_row, swarm_stage_title, swarm_stage_top_bar, swarm_topology_flow,
};
use aethereal_ui::prelude::*;

aethereal_ui::subview! { SwarmStage for Desk, ui,
    Column {
        name: swarm_stage_surface,
        style: agent_stage_shell(
            self.theme,
            self.stage_well_left_pixels(),
            self.stage_well_width_pixels(),
            self.stage_well_overlay_height_pixels(),
        ),
        Row {
            name: swarm_control_bar,
            style: swarm_stage_top_bar(self.theme),
            Row {
                name: swarm_control_pill,
                style: swarm_control_pill(self.theme),
                Column {
                    show: self.has_active_real_swarm(),
                    style: swarm_pill(self.theme, self.swarm_status_badge_tone()),
                    Text { style: swarm_pill_text(self.theme, self.swarm_status_badge_tone()), "{self.swarm_status_badge_label()}" }
                }
                Text { style: swarm_control_meta(self.theme), "{self.swarm_control_pill_label()}" }
                Button {
                    name: swarm_pause_btn,
                    disabled: !self.swarm_can_pause_or_resume(),
                    style: swarm_action_btn(self.theme, self.swarm_can_pause_or_resume()) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.toggle_swarm_pause(),
                    Text {
                        style: swarm_action_btn_text(self.theme, self.swarm_can_pause_or_resume()),
                        "{self.swarm_pause_btn_label()}"
                    }
                }
                Button {
                    name: swarm_stop_btn,
                    disabled: !self.swarm_can_stop(),
                    style: swarm_action_btn(self.theme, self.swarm_can_stop()) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.stop_active_swarm(),
                    Text { style: swarm_action_btn_text(self.theme, self.swarm_can_stop()), "Stop" }
                }
            }
            Text { style: swarm_control_caption(self.theme), "{self.swarm_control_caption_text()}" }
            Column { style: spacer }
            Button {
                name: swarm_canvas_board_btn,
                show: self.is_swarm_focused_view(),
                style: swarm_action_btn(self.theme, true) {
                    hover_background: self.sidebar_hover_bg(),
                    press_background: self.sidebar_press_bg(),
                },
                click => self.clear_swarm_selection(),
                Text { style: swarm_action_btn_text(self.theme, true), "<- Board" }
            }
        }
        Column { style: horizontal_rim(self.header_rim()) }
        Scroll { ..,
            name: swarm_topology_scroll,
            style: swarm_canvas_scroll(self.theme),
            Row {
                name: swarm_topology_flow,
                style: swarm_topology_flow,
                items: self.swarm_stage_cards() as stage key stage.key,
                Row { style: swarm_stage_slot_row,
                    Column {
                        style: swarm_stage_card(self.theme, stage.selected) {
                            width: Length::Pixels(276.0),
                            min_width: Length::Pixels(256.0),
                        },
                        Button {
                            style: swarm_stage_header_btn {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.select_swarm_stage(stage.key),
                            Row { style: swarm_stage_header_row,
                                Text {
                                    style: swarm_stage_title(self.theme) {
                                        grow: 1.0,
                                        shrink: 1.0,
                                        min_width: Length::Pixels(0.0),
                                    },
                                    text: stage.title,
                                }
                                Column { style: swarm_pill(self.theme, stage.tone),
                                    Text { style: swarm_pill_text(self.theme, stage.tone), text: stage.status_label }
                                }
                            }
                        }
                        Column {
                            style: swarm_node_list,
                            items: stage.nodes as node key node.key,
                            Column {
                                style: swarm_node_card(self.theme, node.selected),
                                Button {
                                    style: swarm_node_header_btn {
                                        hover_background: self.sidebar_hover_bg(),
                                        press_background: self.sidebar_press_bg(),
                                    },
                                    click => self.select_swarm_node(node.key),
                                    Column { style: swarm_node_list,
                                        Row { style: swarm_node_top_row,
                                            Column { style: swarm_pill(self.theme, node.kind_tone),
                                                Text { style: swarm_pill_text(self.theme, node.kind_tone), text: node.kind_label }
                                            }
                                            Column { style: spacer }
                                            Column { style: swarm_pill(self.theme, node.phase_tone),
                                                Text { style: swarm_pill_text(self.theme, node.phase_tone), text: node.phase_label }
                                            }
                                        }
                                        Text { style: swarm_node_title(self.theme), text: node.title }
                                        Text {
                                            show: node.has_meta,
                                            style: swarm_node_meta(self.theme),
                                            text: node.meta
                                        }
                                        Text {
                                            show: node.has_activity,
                                            style: swarm_node_meta(self.theme),
                                            text: node.activity
                                        }
                                    }
                                }
                                Button {
                                    show: node.has_thumb,
                                    style: swarm_node_thumb_btn(self.theme) {
                                        hover_background: self.sidebar_hover_bg(),
                                        press_background: self.sidebar_press_bg(),
                                    },
                                    click => self.open_swarm_lightbox(node.thumb_key),
                                    Picture {
                                        show: node.thumb_ready,
                                        style: swarm_node_thumb_picture,
                                        pixels: node.thumb_pixels,
                                        fit: PictureFit::Contain,
                                    }
                                    Text {
                                        show: !node.thumb_ready,
                                        style: swarm_node_thumb_caption(self.theme),
                                        "Loading preview…"
                                    }
                                    Row {
                                        show: node.has_round_badge,
                                        style: swarm_node_thumb_footer,
                                        Text { style: swarm_node_thumb_caption(self.theme), text: node.round_badge }
                                        Column { style: spacer }
                                        Text { style: swarm_node_thumb_caption(self.theme), "Inspect" }
                                    }
                                }
                            }
                        }
                    }
                    Column {
                        show: stage.has_next_edge,
                        style: swarm_edge_connector,
                        Text { style: swarm_edge_arrow(self.theme, stage.edge_active), "→" }
                        Popup { ..,
                            show: stage.can_inject_gate,
                            side: Side::Below,
                            inside: Inside::Closes,
                            style: swarm_edge_plus_btn(self.theme) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            Text { style: swarm_edge_plus_text(self.theme), "+" }
                            Column {
                                style: swarm_gate_popup(self.theme),
                                Text { style: dropdown_caption(self.theme), "INJECT EXPERT GATE" }
                                Button {
                                    style: agent_dropdown_row(self.theme, false) {
                                        hover_background: self.sidebar_hover_bg(),
                                        press_background: self.sidebar_press_bg(),
                                    },
                                    click => self.inject_swarm_gate_code(stage.key),
                                    Text { style: agent_dropdown_label(self.theme, false), "Adversarial Code Reviewer" }
                                }
                                Button {
                                    style: agent_dropdown_row(self.theme, false) {
                                        hover_background: self.sidebar_hover_bg(),
                                        press_background: self.sidebar_press_bg(),
                                    },
                                    click => self.inject_swarm_gate_portrait(stage.key),
                                    Text { style: agent_dropdown_label(self.theme, false), "Portrait Autopsy Panel" }
                                }
                                Button {
                                    style: agent_dropdown_row(self.theme, false) {
                                        hover_background: self.sidebar_hover_bg(),
                                        press_background: self.sidebar_press_bg(),
                                    },
                                    click => self.inject_swarm_gate_parity(stage.key),
                                    Text { style: agent_dropdown_label(self.theme, false), "Pixel-Parity Gate" }
                                }
                                Button {
                                    style: agent_dropdown_row(self.theme, false) {
                                        hover_background: self.sidebar_hover_bg(),
                                        press_background: self.sidebar_press_bg(),
                                    },
                                    click => self.inject_swarm_gate_silhouette(stage.key),
                                    Text { style: agent_dropdown_label(self.theme, false), "Creature Silhouette Panel" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

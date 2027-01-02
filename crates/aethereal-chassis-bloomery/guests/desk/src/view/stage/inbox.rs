//! Full-width Center `Inbox` Stage subview for `HumanActor`'s unified typed mailbox (Bloomery ADR-0006 §2.4).

use crate::Desk;
use crate::styles::{
    agent_dropdown_meta, agent_stage_header, agent_stage_scroll, agent_stage_shell, drawer_muted_text, dropdown_list,
    hairline_text_btn, hairline_text_btn_label, horizontal_rim, merge_status_dot, patch_row_card_style,
    patch_status_pill, patch_status_pill_text, queue_card_files, queue_card_title, queue_card_top_row,
    queue_inline_x_btn, queue_row_meta, queue_row_stack, queue_row_trigger, remove_x_text, review_title, spacer,
    status_dot,
};
use aethereal_ui::prelude::*;

aethereal_ui::subview! { InboxStage for Desk, ui,
    Column {
        name: inbox_stage_surface,
        style: agent_stage_shell(
            self.theme,
            self.stage_well_left_pixels(),
            self.stage_well_width_pixels(),
            self.stage_well_overlay_height_pixels(),
        ),
        Row { style: agent_stage_header(self.theme),
            Column { style: queue_row_stack,
                Text { style: review_title(self.theme), "Inbox" }
                Text { style: agent_dropdown_meta(self.theme), "Typed patches, escalations, compile errors, and guardrail alerts across the colony" }
            }
            Column { style: spacer }
            Button {
                name: inbox_stage_close_btn,
                style: hairline_text_btn(self.theme, false) {
                    hover_background: self.sidebar_hover_bg(),
                    press_background: self.sidebar_press_bg(),
                },
                click => self.close_inbox_stage_tab(),
                Text { style: hairline_text_btn_label(self.theme, false), "Close" }
            }
        }
        Column { style: horizontal_rim(self.header_rim()) }
        Scroll { ..,
            name: inbox_stage_scroll,
            style: agent_stage_scroll(),
            Text {
                show: !self.has_any_inbox_items(),
                style: drawer_muted_text(self.theme),
                "Inbox is clear — agent patches and escalations will appear here."
            }
            Column {
                name: inbox_stage_alerts,
                show: self.has_inbox_alerts(),
                style: dropdown_list,
                items: self.inbox_alert_items() as alert key alert.id,
                Column { style: patch_row_card_style(self.theme, false, false),
                    Row { style: queue_card_top_row,
                        Button {
                            style: queue_row_trigger {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.open_inbox_alert(alert.id),
                            Column { style: queue_row_stack,
                                Row { style: queue_card_top_row,
                                    Column { style: status_dot(alert.dot_colour) }
                                    Text { style: queue_card_title(self.theme), text: alert.title }
                                    Text { style: agent_dropdown_meta(self.theme), text: alert.kind_label }
                                }
                                Row { style: queue_row_meta,
                                    Text { style: queue_card_files(self.theme), text: alert.sender_label }
                                    Text { style: queue_card_files(self.theme), text: alert.summary }
                                }
                            }
                        }
                        Button {
                            style: queue_inline_x_btn {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.dismiss_inbox_alert(alert.id),
                            Text { style: remove_x_text(self.theme), "×" }
                        }
                    }
                }
            }
            Column {
                name: inbox_stage_patches,
                show: self.has_filtered_patches(),
                style: dropdown_list,
                items: self.patch_items() as patch key patch.id,
                Column { style: patch_row_card_style(self.theme, patch.reviewing, patch.previewing),
                    Row { style: queue_card_top_row,
                        Button {
                            style: queue_row_trigger {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.open_patch_stage(patch.id),
                            Column { style: queue_row_stack,
                                Row { style: queue_card_top_row,
                                    Column { style: merge_status_dot(patch.merge_tone, self.theme) }
                                    Text { style: queue_card_title(self.theme), text: patch.title }
                                    Column { style: patch_status_pill(self.theme, patch.merge_tone),
                                        Text { style: patch_status_pill_text(self.theme, patch.merge_tone), text: patch.merge_label }
                                    }
                                }
                                Text { style: queue_card_files(self.theme), text: patch.files_touched }
                            }
                        }
                        Button {
                            style: queue_inline_x_btn {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.discard_patch(patch.id),
                            Text { style: remove_x_text(self.theme), "×" }
                        }
                    }
                }
            }
        }
    }
}

//! Right panel Queue tab subview: patch filters and reviewable patch list.

use crate::Desk;
use crate::styles::{
    drawer_muted_text, files_drawer_pane, horizontal_rim, merge_status_dot, patch_diff_add_text, patch_diff_del_text,
    patch_override_pill, patch_override_pill_text, patch_previewing_style, patch_row_card_style, patch_sabi_meta,
    patch_status_pill, patch_status_pill_text, queue_card_files, queue_card_title, queue_card_top_row,
    queue_filter_bar, queue_filter_btn, queue_filter_meta, queue_filter_text, queue_inline_x_btn, queue_list,
    queue_pane_scroll, queue_row_meta, queue_row_stack, queue_row_trigger, queue_section_toggle,
    queue_section_toggle_row, queue_section_toggle_text, remove_x_text, spacer, stage_tag, stage_tag_text,
    tiny_glyph_slot, tip_box, tip_text,
};
use aethereal_ui::prelude::*;

aethereal_ui::subview! { QueuePane for Desk, ui,
    Column {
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
            Text {
                name: queue_empty_hint,
                show: !self.has_filtered_patches(),
                style: drawer_muted_text(self.theme) {
                    padding: Edges {
                        left: Space::Pixels(10.0),
                        right: Space::Pixels(10.0),
                        top: Space::Pixels(6.0),
                        bottom: Space::Pixels(6.0),
                    },
                },
                "{self.queue_empty_message()}"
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
                                        Text { style: stage_tag_text(self.theme), text: patch.stage_label }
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
}

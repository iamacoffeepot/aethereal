//! `Settings -> Storage` right-pane subview showing Bloomery disk footprint, proportional breakdown bar, journal
//! snapshot, blob categories, and folder paths.

use crate::Settings;
use crate::styles::{
    settings_empty_card, settings_helper_text, settings_outline_btn, settings_outline_btn_text, settings_section,
    settings_section_header_row, settings_section_heading, settings_storage_bar_segment, settings_storage_bar_track,
    settings_storage_card, settings_storage_folder_path, settings_storage_folder_row, settings_storage_legend_dot,
    settings_storage_legend_item, settings_storage_legend_row, settings_storage_legend_text,
    settings_storage_metric_label, settings_storage_metric_strip, settings_storage_metric_sub,
    settings_storage_metric_tile, settings_storage_metric_value, settings_storage_mini_bar_fill,
    settings_storage_mini_bar_rest, settings_storage_mini_bar_track, settings_storage_row, settings_storage_row_header,
    settings_storage_row_meta, settings_storage_row_title, settings_storage_rows, settings_storage_summary_left,
    settings_storage_summary_meta, settings_storage_summary_top_row, settings_storage_total_value, settings_tab_pane,
};
use aethereal_bloomery_desk_ui::styles::{dropdown_caption, spacer};
use aethereal_ui::prelude::*;

aethereal_ui::subview! { SettingsStoragePane for Settings, ui,
    Column {
        name: settings_storage_pane,
        style: settings_tab_pane,
        Column { style: settings_section,
            Row { style: settings_section_header_row,
                Text { style: settings_section_heading(self.theme), "Storage & Journal" }
                Column { style: spacer }
                Button {
                    name: settings_storage_refresh_btn,
                    disabled: self.is_storage_refreshing(),
                    style: settings_outline_btn(self.theme, !self.is_storage_refreshing()),
                    click => self.refresh_storage_stats(),
                    Text {
                        style: settings_outline_btn_text(self.theme, !self.is_storage_refreshing()),
                        "{self.storage_refresh_button_label()}"
                    }
                }
            }
            Text {
                style: settings_helper_text(self.theme),
                "Live on-disk footprint for Bloomery's journal, content-addressed blobs, and compiled Wasm caches."
            }
        }
        Column {
            name: settings_storage_loading_card,
            show: !self.has_storage_stats(),
            style: settings_empty_card(self.theme),
            Text {
                style: settings_helper_text(self.theme),
                "{self.storage_loading_message()}"
            }
        }
        Column {
            name: settings_storage_content,
            show: self.has_storage_stats(),
            style: settings_tab_pane,
            Column {
                name: settings_storage_summary_card,
                style: settings_storage_card(self.theme),
                Row { style: settings_storage_summary_top_row,
                    Column { style: settings_storage_summary_left,
                        Text { style: dropdown_caption(self.theme), "TOTAL DISK FOOTPRINT" }
                        Text {
                            name: settings_storage_total_text,
                            style: settings_storage_total_value(self.theme),
                            "{self.storage_total_footprint_label()}"
                        }
                    }
                    Column { style: spacer }
                    Text {
                        style: settings_storage_summary_meta(self.theme),
                        "{self.storage_location_summary_label()}"
                    }
                }
                Row {
                    name: settings_storage_bar_track,
                    style: settings_storage_bar_track(self.theme),
                    items: self.storage_bar_segments() as seg key seg.id,
                    Column { style: settings_storage_bar_segment(self.theme, seg.tone, seg.weight) }
                }
                Row {
                    name: settings_storage_legend,
                    style: settings_storage_legend_row,
                    items: self.storage_legend_items() as item key item.id,
                    Row { style: settings_storage_legend_item,
                        Column { style: settings_storage_legend_dot(self.theme, item.tone) }
                        Text { style: settings_storage_legend_text(self.theme), text: item.label }
                    }
                }
            }
            Column {
                name: settings_storage_journal_card,
                style: settings_storage_card(self.theme),
                Text { style: dropdown_caption(self.theme), "JOURNAL SNAPSHOT" }
                Row { style: settings_storage_metric_strip,
                    Column { style: settings_storage_metric_tile(self.theme),
                        Text { style: settings_storage_metric_label(self.theme), "ENTRIES" }
                        Text { style: settings_storage_metric_value(self.theme), "{self.storage_entries_value()}" }
                        Text { style: settings_storage_metric_sub(self.theme), "{self.storage_head_seq_label()}" }
                    }
                    Column { style: settings_storage_metric_tile(self.theme),
                        Text { style: settings_storage_metric_label(self.theme), "HEADS" }
                        Text { style: settings_storage_metric_value(self.theme), "{self.storage_heads_value()}" }
                        Text { style: settings_storage_metric_sub(self.theme), "branches" }
                    }
                    Column { style: settings_storage_metric_tile(self.theme),
                        Text { style: settings_storage_metric_label(self.theme), "SCHEMAS" }
                        Text { style: settings_storage_metric_value(self.theme), "{self.storage_schemas_value()}" }
                        Text { style: settings_storage_metric_sub(self.theme), "recorded kinds" }
                    }
                    Column { style: settings_storage_metric_tile(self.theme),
                        Text { style: settings_storage_metric_label(self.theme), "BLOBS" }
                        Text { style: settings_storage_metric_value(self.theme), "{self.storage_blobs_count_value()}" }
                        Text { style: settings_storage_metric_sub(self.theme), "{self.storage_blobs_bytes_label()}" }
                    }
                }
            }
            Column {
                name: settings_storage_blobs_card,
                style: settings_storage_card(self.theme),
                Text { style: dropdown_caption(self.theme), "BLOB BREAKDOWN" }
                Text {
                    show: !self.has_storage_blob_categories(),
                    style: settings_helper_text(self.theme),
                    "No content-addressed blobs stored in the journal yet."
                }
                Column {
                    name: settings_storage_blob_list,
                    show: self.has_storage_blob_categories(),
                    style: settings_storage_rows,
                    items: self.storage_blob_category_items() as cat key cat.id,
                    Column { style: settings_storage_row,
                        Row { style: settings_storage_row_header,
                            Text { style: settings_storage_row_title(self.theme), text: cat.name }
                            Column { style: spacer }
                            Text { style: settings_storage_row_meta(self.theme), text: cat.meta }
                        }
                        Row { style: settings_storage_mini_bar_track(self.theme),
                            Column { style: settings_storage_mini_bar_fill(self.theme, cat.fill_weight) }
                            Column {
                                show: cat.has_remainder,
                                style: settings_storage_mini_bar_rest(cat.remainder_weight),
                            }
                        }
                    }
                }
            }
            Column {
                name: settings_storage_folders_card,
                style: settings_storage_card(self.theme),
                Text { style: dropdown_caption(self.theme), "BLOOMERY FOLDERS" }
                Column {
                    name: settings_storage_folder_list,
                    style: settings_storage_rows,
                    items: self.storage_folder_items() as folder key folder.id,
                    Column { style: settings_storage_folder_row,
                        Row { style: settings_storage_row_header,
                            Text { style: settings_storage_row_title(self.theme), text: folder.label }
                            Column { style: spacer }
                            Text { style: settings_storage_row_meta(self.theme), text: folder.stats_line }
                        }
                        Text {
                            style: settings_storage_folder_path(self.theme, folder.configured),
                            text: folder.path_line,
                        }
                    }
                }
            }
        }
    }
}

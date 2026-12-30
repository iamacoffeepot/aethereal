//! `Settings -> File Viewers` right-pane subview listing configured Studio/project defaults and registered actor
//! file viewers (Bloomery ADR-0007 Phase 1b).

use crate::Desk;
use crate::styles::{
    dropdown_caption, settings_empty_card, settings_helper_text, settings_outline_btn, settings_outline_btn_text,
    settings_section, settings_section_header_row, settings_section_heading, settings_storage_card,
    settings_storage_row, settings_storage_row_header, settings_storage_row_meta, settings_storage_row_title,
    settings_storage_rows, settings_tab_pane, settings_viewer_badge, settings_viewer_badge_text,
    settings_viewer_meta_row, spacer,
};
use aethereal_ui::prelude::*;

aethereal_ui::subview! { SettingsViewersPane for Desk, ui,
    Column {
        name: settings_viewers_pane,
        style: settings_tab_pane,
        Column { style: settings_section,
            Row { style: settings_section_header_row,
                Text { style: settings_section_heading(self.theme), "File Viewers" }
            }
            Text {
                style: settings_helper_text(self.theme),
                "Actor-routed viewers for typed blobs, asset.json bundles, and file extensions. Per-file choices override project defaults, which override Studio defaults."
            }
        }
        Column {
            name: settings_viewers_defaults_card,
            style: settings_storage_card(self.theme),
            Text { style: dropdown_caption(self.theme), "DEFAULT ASSOCIATIONS" }
            Column {
                name: settings_viewers_defaults_empty,
                show: !self.has_viewer_defaults(),
                style: settings_empty_card(self.theme),
                Text {
                    style: settings_helper_text(self.theme),
                    "No custom defaults saved yet. Open any file and use \"View as: …\" to set a project or Studio default."
                }
            }
            Column {
                name: settings_viewers_defaults_list,
                show: self.has_viewer_defaults(),
                style: settings_storage_rows,
                items: self.viewer_default_rows() as row key row.id,
                Column { style: settings_storage_row,
                    Row { style: settings_storage_row_header,
                        Row { style: settings_viewer_meta_row,
                            Column { style: settings_viewer_badge(self.theme),
                                Text { style: settings_viewer_badge_text(self.theme), text: row.scope_label }
                            }
                            Text { style: settings_storage_row_title(self.theme), text: row.matcher_label }
                        }
                        Column { style: spacer }
                        Text { style: settings_storage_row_meta(self.theme), text: row.viewer_label }
                        Button {
                            name: settings_viewer_default_reset_btn,
                            style: settings_outline_btn(self.theme, true),
                            click => self.clear_viewer_default_at(row.id),
                            Text { style: settings_outline_btn_text(self.theme, true), "Reset" }
                        }
                    }
                }
            }
        }
        Column {
            name: settings_viewers_registered_card,
            style: settings_storage_card(self.theme),
            Text { style: dropdown_caption(self.theme), "REGISTERED VIEWERS" }
            Column {
                name: settings_viewers_registered_empty,
                show: !self.has_registered_viewers(),
                style: settings_empty_card(self.theme),
                Text {
                    style: settings_helper_text(self.theme),
                    "Only built-in Text / Code and Binary / Hex viewers are active. Install a .bloom viewer pack or declare [[viewers]] in bloom.toml to register custom viewers."
                }
            }
            Column {
                name: settings_viewers_registered_list,
                show: self.has_registered_viewers(),
                style: settings_storage_rows,
                items: self.registered_viewer_rows() as spec key spec.id,
                Column { style: settings_storage_row,
                    Row { style: settings_storage_row_header,
                        Row { style: settings_viewer_meta_row,
                            Text { style: settings_storage_row_title(self.theme), text: spec.label }
                            Column { style: settings_viewer_badge(self.theme),
                                Text { style: settings_viewer_badge_text(self.theme), text: spec.origin_label }
                            }
                            Column { style: settings_viewer_badge(self.theme),
                                Text { style: settings_viewer_badge_text(self.theme), text: spec.probe_pin_label }
                            }
                        }
                        Column { style: spacer }
                        Text { style: settings_storage_row_meta(self.theme), text: spec.actor_kind }
                    }
                    Text { style: settings_storage_row_meta(self.theme), text: spec.matchers_label }
                }
            }
        }
    }
}

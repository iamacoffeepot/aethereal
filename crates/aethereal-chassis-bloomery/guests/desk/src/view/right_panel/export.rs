//! Right panel Export tab subview: `.bloom` bundle exporter and target cards.

use crate::Desk;
use crate::styles::{
    bloom_audit_list, bloom_browse_btn, bloom_browse_btn_text, bloom_mode_chip, bloom_mode_chip_text,
    bloom_mode_picker_row, bloom_path_input, bloom_path_row, bloom_primary_btn_text, bloom_section_label,
    bloom_status_text, export_live_badge, export_live_badge_text, export_panel_body, export_panel_scroll,
    export_primary_btn, export_soon_tag, export_target_card, export_target_desc, export_target_header_row,
    export_target_title, export_target_upcoming_card, export_target_upcoming_title, files_drawer_pane, spacer,
    swarm_action_btn, swarm_action_btn_text, swarm_wrap_row,
};
use aethereal_bloomery_bundle::BundleMode;
use aethereal_ui::prelude::*;

aethereal_ui::subview! { ExportPane for Desk, ui,
    Column {
        name: panel_export_body,
        style: files_drawer_pane(self.queue_pane_width_pixels()),
        Scroll { ..,
            style: export_panel_scroll(self.theme),
            Column { style: export_panel_body,
                Text { style: bloom_section_label(self.theme), "{self.bloom_export_heading()}" }
                Column {
                    name: export_bloom_card,
                    style: export_target_card(self.theme),
                    Row { style: export_target_header_row,
                        Text { style: export_target_title(self.theme), ".bloom Bundle" }
                        Column { style: spacer }
                        Row { style: export_live_badge(self.theme),
                            Text { style: export_live_badge_text(self.theme), "Live" }
                        }
                    }
                    Column {
                        name: bloom_export_blank_notice,
                        show: self.bloom_export_is_blank_project(),
                        style: bloom_audit_list,
                        Text { style: export_target_desc(self.theme), "{self.bloom_export_blank_message()}" }
                        Row { style: swarm_wrap_row,
                            Button {
                                name: export_empty_open_chat_btn,
                                style: swarm_action_btn(self.theme, true) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.select_drawer_chat(),
                                Text { style: swarm_action_btn_text(self.theme, true), "Open Chat" }
                            }
                        }
                    }
                    Column {
                        show: !self.bloom_export_is_blank_project(),
                        style: bloom_audit_list,
                        Text { style: export_target_desc(self.theme), "{self.bloom_export_subtitle()}" }
                        Row { style: bloom_mode_picker_row,
                            Button {
                                style: bloom_mode_chip(self.theme, self.bloom_export_mode_is(BundleMode::PlayOnly)) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.select_export_bloom_play_only(),
                                Text { style: bloom_mode_chip_text(self.theme, self.bloom_export_mode_is(BundleMode::PlayOnly)), "Play-Only" }
                            }
                            Button {
                                style: bloom_mode_chip(self.theme, self.bloom_export_mode_is(BundleMode::Hybrid)) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.select_export_bloom_hybrid(),
                                Text { style: bloom_mode_chip_text(self.theme, self.bloom_export_mode_is(BundleMode::Hybrid)), "Hybrid" }
                            }
                            Button {
                                style: bloom_mode_chip(self.theme, self.bloom_export_mode_is(BundleMode::SourceOnly)) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.select_export_bloom_source_only(),
                                Text { style: bloom_mode_chip_text(self.theme, self.bloom_export_mode_is(BundleMode::SourceOnly)), "Source" }
                            }
                        }
                        Text { style: export_target_desc(self.theme), "{self.bloom_export_mode_description()}" }
                        Column { show: self.bloom_export_show_dir_input(), style: bloom_audit_list,
                            Text { style: bloom_section_label(self.theme), "PROJECT DIRECTORY CONTAINING BLOOM.TOML" }
                            Row { style: bloom_path_row,
                                TextInput { ..,
                                    name: bloom_export_dir_input,
                                    style: bloom_path_input(self.theme),
                                    text: self.bloom_export_dir_draft(),
                                    placeholder: "Select project directory containing bloom.toml…",
                                    most_lines: 1,
                                    enter: Enter::Submits,
                                    change => self.typed_export_bloom_dir(),
                                    submit => self.submit_export_bloom(),
                                    blur: Raises::Nothing,
                                }
                                Button {
                                    name: bloom_export_dir_browse_btn,
                                    style: bloom_browse_btn(self.theme, self.bloom_export_dir_browse_enabled()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                    click => self.browse_export_bloom_dir(),
                                    Text { style: bloom_browse_btn_text(self.theme, self.bloom_export_dir_browse_enabled()), "{self.bloom_export_dir_browse_label()}" }
                                }
                            }
                        }
                        Text { style: bloom_section_label(self.theme), "OUTPUT FILE" }
                        Row { style: bloom_path_row,
                            TextInput {
                                name: bloom_export_output_input,
                                style: bloom_path_input(self.theme),
                                text: self.bloom_export_output_draft(),
                                most_lines: 1,
                                enter: Enter::Submits,
                                change => self.typed_export_bloom_output(),
                                submit => self.submit_export_bloom(),
                                blur: Raises::Nothing,
                            }
                            Button {
                                name: bloom_export_output_browse_btn,
                                style: bloom_browse_btn(self.theme, self.bloom_export_output_browse_enabled()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.browse_export_bloom_output(),
                                Text { style: bloom_browse_btn_text(self.theme, self.bloom_export_output_browse_enabled()), "{self.bloom_export_output_browse_label()}" }
                            }
                        }
                        Text {
                            show: self.bloom_export_has_status(),
                            style: bloom_status_text(self.theme, self.bloom_export_is_error()),
                            "{self.bloom_export_status()}"
                        }
                        Button {
                            name: bloom_export_submit_btn,
                            style: export_primary_btn(self.theme, self.bloom_export_can_submit()),
                            click => self.submit_export_bloom(),
                            Text { style: bloom_primary_btn_text(self.theme, self.bloom_export_can_submit()), "{self.bloom_export_submit_label()}" }
                        }
                    }
                }
                Row { style: export_target_upcoming_card(self.theme),
                    Column {
                        Text { style: export_target_upcoming_title(self.theme), "Desktop App" }
                        Text { style: export_target_desc(self.theme), "macOS · Windows · Linux" }
                    }
                    Column { style: spacer }
                    Text { style: export_soon_tag(self.theme), "Soon" }
                }
                Row { style: export_target_upcoming_card(self.theme),
                    Column {
                        Text { style: export_target_upcoming_title(self.theme), "Web App" }
                        Text { style: export_target_desc(self.theme), "Static WASM + WebGPU" }
                    }
                    Column { style: spacer }
                    Text { style: export_soon_tag(self.theme), "Soon" }
                }
                Row { style: export_target_upcoming_card(self.theme),
                    Column {
                        Text { style: export_target_upcoming_title(self.theme), "Project Source Files" }
                        Text { style: export_target_desc(self.theme), "Export workspace tree" }
                    }
                    Column { style: spacer }
                    Text { style: export_soon_tag(self.theme), "Soon" }
                }
            }
        }
    }
}

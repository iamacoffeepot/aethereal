//! `.bloom` Import prompt and Capability Trust Review modal subview.

use crate::Desk;
use crate::styles::{
    bloom_audit_list, bloom_audit_row, bloom_audit_scroll, bloom_browse_btn, bloom_browse_btn_text, bloom_cap_badge,
    bloom_cap_badge_text, bloom_footer_row, bloom_modal_body_text, bloom_modal_card, bloom_modal_center,
    bloom_modal_header_row, bloom_modal_subtitle, bloom_modal_title, bloom_mode_badge, bloom_mode_badge_text,
    bloom_path_input, bloom_path_row, bloom_primary_btn, bloom_primary_btn_text, bloom_row_primary,
    bloom_row_secondary, bloom_secondary_btn, bloom_secondary_btn_text, bloom_section_label, bloom_status_text,
    bloom_summary_box, bloom_summary_text, bloom_trust_banner, bloom_trust_banner_text, queue_inline_x_btn,
    remove_x_text, spacer,
};
use aethereal_ui::prelude::*;

aethereal_ui::subview! { BloomModal for Desk, ui,
    Column {
        name: bloom_modal_overlay,
        style: bloom_modal_center,
            Column {
                name: bloom_import_card,
                show: self.bloom_modal_is_import_prompt(),
                style: bloom_modal_card(self.theme),
                Row { style: bloom_modal_header_row,
                    Text { style: bloom_modal_title(self.theme), "Import .bloom Project" }
                    Column { style: spacer }
                    Button {
                        style: queue_inline_x_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.close_bloom_modal(),
                        Text { style: remove_x_text(self.theme), "×" }
                    }
                }
                Text { style: bloom_modal_body_text(self.theme), "Enter the path to a .bloom file — or drag and drop any .bloom file directly onto this window. Bloomery statically audits every declared capability before running any WebAssembly." }
                Text { style: bloom_section_label(self.theme), "BUNDLE PATH" }
                Row { style: bloom_path_row,
                    TextInput {
                        name: bloom_import_path_input,
                        style: bloom_path_input(self.theme),
                        text: self.bloom_import_path_draft(),
                        most_lines: 1,
                        enter: Enter::Submits,
                        change => self.typed_import_bloom_path(),
                        submit => self.submit_inspect_bloom(),
                        blur: Raises::Nothing,
                    }
                    Button {
                        name: bloom_import_browse_btn,
                        style: bloom_browse_btn(self.theme, self.bloom_import_browse_enabled()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.browse_import_bloom(),
                        Text { style: bloom_browse_btn_text(self.theme, self.bloom_import_browse_enabled()), "{self.bloom_import_browse_label()}" }
                    }
                }
                Text {
                    show: self.bloom_import_has_status(),
                    style: bloom_status_text(self.theme, self.bloom_import_is_error()),
                    "{self.bloom_import_status()}"
                }
                Row { style: bloom_footer_row,
                    Button {
                        name: bloom_import_cancel_btn,
                        style: bloom_secondary_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.close_bloom_modal(),
                        Text { style: bloom_secondary_btn_text(self.theme), "Cancel" }
                    }
                    Button {
                        name: bloom_import_inspect_btn,
                        style: bloom_primary_btn(self.theme, self.bloom_import_can_submit()),
                        click => self.submit_inspect_bloom(),
                        Text { style: bloom_primary_btn_text(self.theme, self.bloom_import_can_submit()), "{self.bloom_import_submit_label()}" }
                    }
                }
            }
            Column {
                name: bloom_trust_card,
                show: self.bloom_modal_is_trust_review(),
                style: bloom_modal_card(self.theme),
                Row { style: bloom_modal_header_row,
                    Text { style: bloom_modal_title(self.theme), "{self.bloom_trust_title()}" }
                    Row { style: bloom_mode_badge(self.theme),
                        Text { style: bloom_mode_badge_text(self.theme), "{self.bloom_trust_mode_label()}" }
                    }
                    Column { style: spacer }
                    Button {
                        style: queue_inline_x_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.close_bloom_modal(),
                        Text { style: remove_x_text(self.theme), "×" }
                    }
                }
                Text { style: bloom_modal_subtitle(self.theme), "{self.bloom_trust_subtitle()}" }
                Text {
                    show: self.bloom_trust_has_description(),
                    style: bloom_modal_body_text(self.theme),
                    "{self.bloom_trust_description()}"
                }
                Column { style: bloom_summary_box(self.theme),
                    Text { style: bloom_summary_text(self.theme), "{self.bloom_trust_payload_summary()}" }
                    Text { style: bloom_summary_text(self.theme), "{self.bloom_trust_entry_summary()}" }
                }
                Row { style: bloom_trust_banner(self.theme, self.bloom_trust_has_elevated()),
                    Text { style: bloom_trust_banner_text(self.theme, self.bloom_trust_has_elevated()), "{self.bloom_trust_banner_copy()}" }
                }
                Scroll { ..,
                    style: bloom_audit_scroll(self.theme),
                    Column { style: bloom_audit_list,
                        Text { show: self.bloom_trust_has_capabilities(), style: bloom_section_label(self.theme), "DECLARED HOST CAPABILITIES" }
                        Column {
                            show: self.bloom_trust_has_capabilities(),
                            style: bloom_audit_list,
                            items: self.bloom_trust_capabilities() as cap key cap.index,
                            Row { style: bloom_audit_row(self.theme),
                                Row { style: bloom_cap_badge(self.theme, cap.elevated),
                                    Text { style: bloom_cap_badge_text(self.theme, cap.elevated), text: cap.badge }
                                }
                                Text { style: bloom_row_primary(self.theme), text: cap.root_kind }
                                Column { style: spacer }
                                Text { style: bloom_row_secondary(self.theme), text: cap.label }
                            }
                        }
                        Text { show: self.bloom_trust_has_actors(), style: bloom_section_label(self.theme), "DECLARED ACTORS" }
                        Column {
                            show: self.bloom_trust_has_actors(),
                            style: bloom_audit_list,
                            items: self.bloom_trust_actors() as actor key actor.index,
                            Row { style: bloom_audit_row(self.theme),
                                Text { style: bloom_row_primary(self.theme), text: actor.name }
                                Column { style: spacer }
                                Text { style: bloom_row_secondary(self.theme), text: actor.meta }
                            }
                        }
                    }
                }
                Text {
                    show: self.bloom_trust_has_error(),
                    style: bloom_status_text(self.theme, true),
                    "{self.bloom_trust_error()}"
                }
                Row { style: bloom_footer_row,
                    Button {
                        name: bloom_trust_cancel_btn,
                        style: bloom_secondary_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.close_bloom_modal(),
                        Text { style: bloom_secondary_btn_text(self.theme), "Cancel" }
                    }
                    Button {
                        name: bloom_trust_confirm_btn,
                        style: bloom_primary_btn(self.theme, self.bloom_trust_can_confirm()),
                        click => self.confirm_import_bloom(),
                        Text { style: bloom_primary_btn_text(self.theme, self.bloom_trust_can_confirm()), "{self.bloom_trust_confirm_label()}" }
                    }
                }
            }
    }
}

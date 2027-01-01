//! `Settings -> Daemons` subview for observing live supervised daemons and triggering restart/stop actions.

use crate::Desk;
use crate::styles::{
    settings_daemon_actions_row, settings_daemon_badge, settings_daemon_badge_text, settings_daemon_badges_row,
    settings_daemon_card, settings_daemon_detail_text, settings_daemon_identity_col, settings_daemon_key,
    settings_daemon_meta_text, settings_daemon_summary_text, settings_daemon_title, settings_daemon_title_row,
    settings_daemon_top_row, settings_empty_card, settings_git_list, settings_helper_text, settings_outline_btn,
    settings_outline_btn_text, settings_section, settings_section_header_row, settings_section_heading,
    settings_tab_pane, spacer,
};
use aethereal_data::Str;
use aethereal_lattice::controls::{AlertTone, InlineAlert};
use aethereal_ui::prelude::*;

aethereal_ui::subview! { SettingsDaemonsPane for Desk, ui,
    Column {
        name: settings_daemons_pane,
        style: settings_tab_pane,
        Column { style: settings_section,
            Row { style: settings_section_header_row,
                Text { style: settings_section_heading(self.theme), "Daemons" }
                Column { style: spacer }
                Text {
                    show: self.has_any_daemons(),
                    style: settings_daemon_summary_text(self.theme),
                    "{self.settings_daemons_summary_label()}"
                }
                Button {
                    name: settings_daemons_refresh_btn,
                    style: settings_outline_btn(self.theme, true),
                    click => self.refresh_daemons(),
                    Text { style: settings_outline_btn_text(self.theme, true), "Refresh" }
                }
            }
            Text {
                style: settings_helper_text(self.theme),
                "Supervised user-space WASM daemons shared across projects. Lifecycle state, code freshness, and live holders update reactively."
            }
        }
        InlineAlert {
            name: settings_daemons_global_alert,
            show: self.settings_daemons_has_global_notice(),
            palette: self.lattice_palette(),
            tone: AlertTone::Error,
            title: Str::from_static("Daemon action refused"),
            detail: self.settings_daemons_global_notice(),
            dismissible: true,
            dismiss => self.dismiss_daemons_global_notice(),
        }
        Column {
            name: settings_daemons_empty_card,
            show: !self.has_any_daemons(),
            style: settings_empty_card(self.theme),
            Text {
                style: settings_helper_text(self.theme),
                "{self.settings_daemons_empty_copy()}"
            }
        }
        Column {
            name: settings_daemons_list,
            show: self.has_any_daemons(),
            style: settings_git_list,
            items: self.daemon_rows() as daemon key daemon.id,
            Column { style: settings_daemon_card(self.theme),
                Row { style: settings_daemon_top_row,
                    Column { style: settings_daemon_identity_col,
                        Row { style: settings_daemon_title_row,
                            Text { style: settings_daemon_title(self.theme), text: daemon.kind_label }
                            Text { style: settings_daemon_key(self.theme), text: daemon.key_label }
                        }
                    }
                    Row { style: settings_daemon_actions_row,
                        Button {
                            style: settings_outline_btn(self.theme, daemon.restart_enabled),
                            click => self.restart_daemon_row(daemon.id),
                            Text {
                                style: settings_outline_btn_text(self.theme, daemon.restart_enabled),
                                text: daemon.restart_label
                            }
                        }
                        Button {
                            style: settings_outline_btn(self.theme, daemon.stop_enabled),
                            click => self.stop_daemon_row(daemon.id),
                            Text {
                                style: settings_outline_btn_text(self.theme, daemon.stop_enabled),
                                text: daemon.stop_label
                            }
                        }
                    }
                }
                Row { style: settings_daemon_badges_row,
                    Column { style: settings_daemon_badge(self.theme, daemon.state_tone),
                        Text {
                            style: settings_daemon_badge_text(self.theme, daemon.state_tone),
                            text: daemon.state_label
                        }
                    }
                    Column { style: settings_daemon_badge(self.theme, daemon.code_tone),
                        Text {
                            style: settings_daemon_badge_text(self.theme, daemon.code_tone),
                            text: daemon.code_label
                        }
                    }
                }
                Text { style: settings_daemon_meta_text(self.theme), text: daemon.meta_line }
                Text {
                    show: daemon.has_detail_line,
                    style: settings_daemon_detail_text(self.theme),
                    text: daemon.detail_line
                }
                InlineAlert {
                    show: daemon.has_fault,
                    palette: self.lattice_palette(),
                    tone: AlertTone::Error,
                    title: daemon.fault_title,
                    detail: daemon.fault_detail,
                    dismissible: false,
                    dismiss => self.dismiss_daemon_notice(daemon.id),
                }
                InlineAlert {
                    show: daemon.has_notice,
                    palette: self.lattice_palette(),
                    tone: AlertTone::Warn,
                    title: Str::from_static("Action refused"),
                    detail: daemon.notice_detail,
                    dismissible: true,
                    dismiss => self.dismiss_daemon_notice(daemon.id),
                }
            }
        }
    }
}

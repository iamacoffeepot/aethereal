//! `Settings -> Audio` subview for inspecting active output status, switching devices, and controlling master gain/mute.

use crate::Settings;
use crate::styles::{
    settings_audio_card, settings_audio_default_badge, settings_audio_default_badge_text, settings_audio_device_list,
    settings_audio_device_row, settings_audio_device_row_inner, settings_audio_device_sub,
    settings_audio_device_text_col, settings_audio_device_title, settings_audio_header_actions,
    settings_audio_master_row, settings_audio_radio_inner, settings_audio_radio_outer, settings_audio_status_meta,
    settings_audio_status_name, settings_audio_status_row, settings_audio_volume_readout, settings_audio_volume_slider,
    settings_daemon_badge, settings_daemon_badge_text, settings_helper_text, settings_outline_btn,
    settings_outline_btn_text, settings_outline_toggle_btn, settings_outline_toggle_text, settings_section,
    settings_section_header_row, settings_section_heading, settings_tab_pane,
};
use aethereal_bloomery_desk_ui::styles::{dropdown_caption, spacer};
use aethereal_data::Str;
use aethereal_lattice::controls::{AlertTone, InlineAlert};
use aethereal_ui::prelude::*;

aethereal_ui::subview! { SettingsAudioPane for Settings, ui,
    Column {
        name: settings_audio_pane,
        style: settings_tab_pane,
        Column { style: settings_section,
            Row { style: settings_section_header_row,
                Text { style: settings_section_heading(self.theme), "Audio" }
                Column { style: spacer }
                Row { style: settings_audio_header_actions,
                    Button {
                        name: settings_audio_refresh_btn,
                        disabled: !self.audio_can_control(),
                        style: settings_outline_btn(self.theme, self.audio_can_control()),
                        click => self.refresh_audio_devices(),
                        Text {
                            style: settings_outline_btn_text(self.theme, self.audio_can_control()),
                            "Refresh"
                        }
                    }
                    Button {
                        name: settings_audio_reconnect_btn,
                        disabled: !self.audio_can_control(),
                        style: settings_outline_btn(self.theme, self.audio_can_control()),
                        click => self.reconnect_audio_output(),
                        Text {
                            style: settings_outline_btn_text(self.theme, self.audio_can_control()),
                            "Reconnect"
                        }
                    }
                }
            }
            Text {
                style: settings_helper_text(self.theme),
                "Desktop audio output routing, automatic device-switch recovery, and master output level."
            }
        }
        InlineAlert {
            name: settings_audio_notice_alert,
            show: self.audio_has_notice(),
            palette: self.lattice_palette(),
            tone: AlertTone::Warn,
            title: Str::from_static("Audio output notice"),
            detail: self.audio_notice_message(),
            dismissible: true,
            dismiss => self.dismiss_audio_notice(),
        }
        Column {
            name: settings_audio_status_card,
            style: settings_audio_card(self.theme),
            Text { style: dropdown_caption(self.theme), "OUTPUT STATUS" }
            Row { style: settings_audio_status_row,
                Column { style: settings_daemon_badge(self.theme, self.audio_status_badge_tone()),
                    Text {
                        style: settings_daemon_badge_text(self.theme, self.audio_status_badge_tone()),
                        "{self.audio_status_badge_label()}"
                    }
                }
                Text {
                    name: settings_audio_status_device,
                    style: settings_audio_status_name(self.theme),
                    "{self.audio_status_device_label()}"
                }
                Text {
                    name: settings_audio_status_meta,
                    show: self.audio_has_status_meta(),
                    style: settings_audio_status_meta(self.theme),
                    "{self.audio_status_meta_label()}"
                }
            }
        }
        Column {
            name: settings_audio_master_card,
            style: settings_audio_card(self.theme),
            Text { style: dropdown_caption(self.theme), "MASTER OUTPUT" }
            Row { style: settings_audio_master_row,
                Button {
                    name: settings_audio_mute_btn,
                    disabled: !self.audio_can_control(),
                    style: settings_outline_toggle_btn(self.theme, self.audio_is_muted()),
                    click => self.toggle_audio_mute(),
                    Text {
                        style: settings_outline_toggle_text(self.theme, self.audio_is_muted()),
                        "{self.audio_mute_button_label()}"
                    }
                }
                Slider { ..,
                    name: settings_audio_volume_slider,
                    style: settings_audio_volume_slider(self.theme, self.audio_can_control()),
                    value: self.audio_master_gain(),
                    min: 0.0,
                    max: 1.0,
                    step: 0.05,
                    disabled: !self.audio_can_control(),
                    change => self.preview_audio_master_gain(),
                    commit => self.commit_audio_master_gain(),
                }
                Text {
                    name: settings_audio_volume_readout,
                    style: settings_audio_volume_readout(self.theme, self.audio_is_muted()),
                    "{self.audio_master_volume_label()}"
                }
            }
        }
        Column {
            name: settings_audio_devices_card,
            style: settings_audio_card(self.theme),
            Text { style: dropdown_caption(self.theme), "OUTPUT DEVICE" }
            Column { style: settings_audio_device_list,
                Button {
                    name: settings_audio_default_device_btn,
                    disabled: !self.audio_can_control(),
                    style: settings_audio_device_row(
                        self.theme,
                        self.audio_is_system_default_selected(),
                        self.audio_can_control(),
                    ),
                    click => self.select_audio_system_default(),
                    Row { style: settings_audio_device_row_inner,
                        Column { style: settings_audio_radio_outer(self.theme, self.audio_is_system_default_selected()),
                            Column { style: settings_audio_radio_inner(self.theme, self.audio_is_system_default_selected()) }
                        }
                        Column { style: settings_audio_device_text_col,
                            Text {
                                style: settings_audio_device_title(
                                    self.theme,
                                    self.audio_is_system_default_selected(),
                                    self.audio_can_control(),
                                ),
                                "System Default"
                            }
                            Text {
                                style: settings_audio_device_sub(self.theme),
                                "{self.audio_system_default_detail()}"
                            }
                        }
                    }
                }
                Column {
                    name: settings_audio_device_list,
                    show: self.audio_has_devices(),
                    style: settings_audio_device_list,
                    items: self.audio_device_rows() as dev key dev.id,
                    Button {
                        disabled: !dev.enabled,
                        style: settings_audio_device_row(self.theme, dev.selected, dev.enabled),
                        click => self.select_audio_device_row(dev.id),
                        Row { style: settings_audio_device_row_inner,
                            Column { style: settings_audio_radio_outer(self.theme, dev.selected),
                                Column { style: settings_audio_radio_inner(self.theme, dev.selected) }
                            }
                            Column { style: settings_audio_device_text_col,
                                Text {
                                    style: settings_audio_device_title(self.theme, dev.selected, dev.enabled),
                                    text: dev.name
                                }
                            }
                            Column {
                                show: dev.is_default,
                                style: settings_audio_default_badge(self.theme),
                                Text {
                                    style: settings_audio_default_badge_text(self.theme),
                                    "Default"
                                }
                            }
                        }
                    }
                }
                Text {
                    show: !self.audio_has_devices(),
                    style: settings_helper_text(self.theme),
                    "No hardware audio output devices detected on this host."
                }
            }
        }
    }
}

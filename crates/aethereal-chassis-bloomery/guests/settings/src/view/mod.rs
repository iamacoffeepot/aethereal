//! Centered Studio Settings modal (`Appearance | Agents | Git Remotes | File Viewers | Daemons | Audio | Storage`) subview.

mod audio;
mod daemons;
mod storage;
mod viewers;

use crate::Settings;
use crate::styles::{
    settings_close_btn, settings_content_body, settings_content_scroll, settings_empty_card, settings_git_card,
    settings_git_card_title, settings_git_card_top_row, settings_git_form_card, settings_git_form_footer,
    settings_git_half_col, settings_git_head_chip, settings_git_head_chip_text, settings_git_head_picker_row,
    settings_git_list, settings_git_two_col_row, settings_helper_text, settings_modal_body, settings_modal_card,
    settings_modal_header, settings_modal_subtitle, settings_modal_title, settings_modal_title_group, settings_nav_btn,
    settings_nav_btn_inner, settings_nav_btn_text, settings_nav_count_text, settings_nav_rail, settings_outline_btn,
    settings_outline_btn_text, settings_outline_toggle_btn, settings_outline_toggle_text, settings_primary_btn,
    settings_primary_btn_text, settings_rail_rim, settings_section, settings_section_header_row,
    settings_section_heading, settings_tab_pane, settings_theme_option_inner, settings_theme_swatch_dot,
    settings_ttl_label, settings_ttl_row,
};
use aethereal_bloomery_desk_ui::styles::{
    WorkbenchTheme, compact_glyph_slot, dropdown_caption, git_action_row, git_field_group, git_field_input,
    git_field_label, git_policy_badge, git_policy_badge_text, git_policy_segment_wrap, git_remote_status_text,
    git_remote_summary, git_remote_target_text, horizontal_rim, prefs_option_btn, prefs_option_row, prefs_option_text,
    spacer,
};
use aethereal_data::Str;
use aethereal_lattice::controls::{AlertTone, InlineAlert, SegmentedControl};
use aethereal_lattice::icons::Icon;
use aethereal_ui::prelude::*;
pub use audio::SettingsAudioPaneNode;
pub use daemons::SettingsDaemonsPaneNode;
pub use storage::SettingsStoragePaneNode;
pub use viewers::SettingsViewersPaneNode;

aethereal_ui::view! { Settings, ui,
    Column {
        name: settings_modal_card,
        style: settings_modal_card(self.theme),
            Row { style: settings_modal_header,
                Column { style: settings_modal_title_group,
                    Text { style: settings_modal_title(self.theme), "Settings" }
                    Text { style: settings_modal_subtitle(self.theme), "Studio-wide preferences shared across all projects" }
                }
                Column { style: spacer }
                Button {
                    name: settings_close_btn,
                    style: settings_close_btn(self.theme),
                    click => self.close_settings_modal(),
                    Svg { ..,
                        style: compact_glyph_slot(self.chevron_colour()),
                        source: self.icon(Icon::Clear),
                        fit: PictureFit::Contain,
                    }
                }
            }
            Column { style: horizontal_rim(self.header_rim()) }
            Row { style: settings_modal_body,
                Column {
                    name: settings_nav_rail,
                    style: settings_nav_rail,
                    Button {
                        name: settings_tab_appearance_btn,
                        style: settings_nav_btn(self.theme, self.is_settings_tab_appearance()),
                        click => self.select_settings_tab_appearance(),
                        Row { style: settings_nav_btn_inner,
                            Text {
                                style: settings_nav_btn_text(self.theme, self.is_settings_tab_appearance()),
                                "Appearance"
                            }
                        }
                    }
                    Button {
                        name: settings_tab_agents_btn,
                        style: settings_nav_btn(self.theme, self.is_settings_tab_agents()),
                        click => self.select_settings_tab_agents(),
                        Row { style: settings_nav_btn_inner,
                            Text {
                                style: settings_nav_btn_text(self.theme, self.is_settings_tab_agents()),
                                "Agents"
                            }
                        }
                    }
                    Button {
                        name: settings_tab_git_btn,
                        style: settings_nav_btn(self.theme, self.is_settings_tab_git_remotes()),
                        click => self.select_settings_tab_git_remotes(),
                        Row { style: settings_nav_btn_inner,
                            Text {
                                style: settings_nav_btn_text(self.theme, self.is_settings_tab_git_remotes()),
                                "Git Remotes"
                            }
                            Column { style: spacer }
                            Text {
                                show: self.has_any_git_remotes(),
                                style: settings_nav_count_text(self.theme, self.is_settings_tab_git_remotes()),
                                "{self.settings_git_count_label()}"
                            }
                        }
                    }
                    Button {
                        name: settings_tab_viewers_btn,
                        style: settings_nav_btn(self.theme, self.is_settings_tab_file_viewers()),
                        click => self.select_settings_tab_file_viewers(),
                        Row { style: settings_nav_btn_inner,
                            Text {
                                style: settings_nav_btn_text(self.theme, self.is_settings_tab_file_viewers()),
                                "File Viewers"
                            }
                            Column { style: spacer }
                            Text {
                                show: self.has_registered_viewers(),
                                style: settings_nav_count_text(self.theme, self.is_settings_tab_file_viewers()),
                                "{self.settings_viewer_count_label()}"
                            }
                        }
                    }
                    Button {
                        name: settings_tab_daemons_btn,
                        style: settings_nav_btn(self.theme, self.is_settings_tab_daemons()),
                        click => self.select_settings_tab_daemons(),
                        Row { style: settings_nav_btn_inner,
                            Text {
                                style: settings_nav_btn_text(self.theme, self.is_settings_tab_daemons()),
                                "Daemons"
                            }
                            Column { style: spacer }
                            Text {
                                show: self.has_any_daemons(),
                                style: settings_nav_count_text(self.theme, self.is_settings_tab_daemons()),
                                "{self.settings_daemon_count_label()}"
                            }
                        }
                    }
                    Button {
                        name: settings_tab_audio_btn,
                        style: settings_nav_btn(self.theme, self.is_settings_tab_audio()),
                        click => self.select_settings_tab_audio(),
                        Row { style: settings_nav_btn_inner,
                            Text {
                                style: settings_nav_btn_text(self.theme, self.is_settings_tab_audio()),
                                "Audio"
                            }
                        }
                    }
                    Button {
                        name: settings_tab_storage_btn,
                        style: settings_nav_btn(self.theme, self.is_settings_tab_storage()),
                        click => self.select_settings_tab_storage(),
                        Row { style: settings_nav_btn_inner,
                            Text {
                                style: settings_nav_btn_text(self.theme, self.is_settings_tab_storage()),
                                "Storage"
                            }
                        }
                    }
                }
                Column { style: settings_rail_rim(self.theme) }
                Scroll { ..,
                    name: settings_content_scroll,
                    style: settings_content_scroll(self.theme),
                    Column { style: settings_content_body,
                        Column {
                            name: settings_appearance_pane,
                            show: self.is_settings_tab_appearance(),
                            style: settings_tab_pane,
                            Column { style: settings_section,
                                Text { style: dropdown_caption(self.theme), "THEME" }
                                Row { style: prefs_option_row,
                                    Button {
                                        name: theme_sumi_btn,
                                        style: prefs_option_btn(self.theme, self.theme == WorkbenchTheme::Sumi),
                                        click => self.set_theme(WorkbenchTheme::Sumi),
                                        Row { style: settings_theme_option_inner,
                                            Column { style: settings_theme_swatch_dot(WorkbenchTheme::Sumi) }
                                            Text { style: prefs_option_text(self.theme, self.theme == WorkbenchTheme::Sumi), "Sumi (Dark)" }
                                        }
                                    }
                                    Button {
                                        name: theme_obsidian_btn,
                                        style: prefs_option_btn(self.theme, self.theme == WorkbenchTheme::Obsidian),
                                        click => self.set_theme(WorkbenchTheme::Obsidian),
                                        Row { style: settings_theme_option_inner,
                                            Column { style: settings_theme_swatch_dot(WorkbenchTheme::Obsidian) }
                                            Text { style: prefs_option_text(self.theme, self.theme == WorkbenchTheme::Obsidian), "Obsidian (Dark)" }
                                        }
                                    }
                                }
                                Row { style: prefs_option_row,
                                    Button {
                                        name: theme_kuro_btn,
                                        style: prefs_option_btn(self.theme, self.theme == WorkbenchTheme::Kuro),
                                        click => self.set_theme(WorkbenchTheme::Kuro),
                                        Row { style: settings_theme_option_inner,
                                            Column { style: settings_theme_swatch_dot(WorkbenchTheme::Kuro) }
                                            Text { style: prefs_option_text(self.theme, self.theme == WorkbenchTheme::Kuro), "Kuro (Dark)" }
                                        }
                                    }
                                    Button {
                                        name: theme_washi_btn,
                                        style: prefs_option_btn(self.theme, self.theme == WorkbenchTheme::Washi),
                                        click => self.set_theme(WorkbenchTheme::Washi),
                                        Row { style: settings_theme_option_inner,
                                            Column { style: settings_theme_swatch_dot(WorkbenchTheme::Washi) }
                                            Text { style: prefs_option_text(self.theme, self.theme == WorkbenchTheme::Washi), "Washi (Light)" }
                                        }
                                    }
                                }
                                Text { style: settings_helper_text(self.theme), "Surface palette applied across the workbench, code views, and backdrop." }
                            }
                            Column { style: horizontal_rim(self.header_rim()) }
                            Column { style: settings_section,
                                Text { style: dropdown_caption(self.theme), "UI SCALE" }
                                Row { style: prefs_option_row,
                                    Button {
                                        name: scale_100_btn,
                                        style: prefs_option_btn(self.theme, self.is_ui_scale_100()),
                                        click => self.set_ui_scale_100(),
                                        Text { style: prefs_option_text(self.theme, self.is_ui_scale_100()), "100%" }
                                    }
                                    Button {
                                        name: scale_115_btn,
                                        style: prefs_option_btn(self.theme, self.is_ui_scale_115()),
                                        click => self.set_ui_scale_115(),
                                        Text { style: prefs_option_text(self.theme, self.is_ui_scale_115()), "115%" }
                                    }
                                    Button {
                                        name: scale_130_btn,
                                        style: prefs_option_btn(self.theme, self.is_ui_scale_130()),
                                        click => self.set_ui_scale_130(),
                                        Text { style: prefs_option_text(self.theme, self.is_ui_scale_130()), "130%" }
                                    }
                                }
                                Text { style: settings_helper_text(self.theme), "Adjust text and control density across all workspace panels." }
                            }
                            Column { style: horizontal_rim(self.header_rim()) }
                            Column { style: settings_section,
                                Text { style: dropdown_caption(self.theme), "INSPECTOR POSITION" }
                                Row { style: prefs_option_row,
                                    Button {
                                        name: dock_left_btn,
                                        style: prefs_option_btn(self.theme, self.is_left_rail()),
                                        click => self.set_dock_left(),
                                        Text { style: prefs_option_text(self.theme, self.is_left_rail()), "Left" }
                                    }
                                    Button {
                                        name: dock_right_btn,
                                        style: prefs_option_btn(self.theme, self.is_right_rail()),
                                        click => self.set_dock_right(),
                                        Text { style: prefs_option_text(self.theme, self.is_right_rail()), "Right" }
                                    }
                                }
                                Text { style: settings_helper_text(self.theme), "Choose which side holds the Chat and Inspector panel." }
                            }
                        }
                        Column {
                            name: settings_agents_pane,
                            show: self.is_settings_tab_agents(),
                            style: settings_tab_pane,
                            Column { style: settings_section,
                                Text { style: dropdown_caption(self.theme), "AGENT GUIDANCE CHECKPOINTS" }
                                Row { style: prefs_option_row,
                                    Button {
                                        name: cadence_per_edit_btn,
                                        style: prefs_option_btn(self.theme, self.is_cadence_per_edit()),
                                        click => self.set_cadence_per_edit(),
                                        Text { style: prefs_option_text(self.theme, self.is_cadence_per_edit()), "Edit" }
                                    }
                                    Button {
                                        name: cadence_per_compile_btn,
                                        style: prefs_option_btn(self.theme, self.is_cadence_per_compile()),
                                        click => self.set_cadence_per_compile(),
                                        Text { style: prefs_option_text(self.theme, self.is_cadence_per_compile()), "Compile" }
                                    }
                                    Button {
                                        name: cadence_pre_pr_btn,
                                        style: prefs_option_btn(self.theme, self.is_cadence_pre_pr()),
                                        click => self.set_cadence_pre_pr(),
                                        Text { style: prefs_option_text(self.theme, self.is_cadence_pre_pr()), "Pre-PR" }
                                    }
                                }
                                Text { style: settings_helper_text(self.theme), "{self.agent_guidance_cadence_hint()}" }
                            }
                            Column { style: horizontal_rim(self.header_rim()) }
                            Column { style: settings_section,
                                Text { style: dropdown_caption(self.theme), "IDLE AGENT SLEEP" }
                                Row { style: prefs_option_row,
                                    Button {
                                        name: hibernate_off_btn,
                                        style: prefs_option_btn(self.theme, self.is_hibernation_off()),
                                        click => self.set_hibernation_off(),
                                        Text { style: prefs_option_text(self.theme, self.is_hibernation_off()), "Off" }
                                    }
                                    Button {
                                        name: hibernate_5m_btn,
                                        style: prefs_option_btn(self.theme, self.is_hibernation_5m()),
                                        click => self.set_hibernation_5m(),
                                        Text { style: prefs_option_text(self.theme, self.is_hibernation_5m()), "5m" }
                                    }
                                    Button {
                                        name: hibernate_15m_btn,
                                        style: prefs_option_btn(self.theme, self.is_hibernation_15m()),
                                        click => self.set_hibernation_15m(),
                                        Text { style: prefs_option_text(self.theme, self.is_hibernation_15m()), "15m" }
                                    }
                                    Button {
                                        name: hibernate_30m_btn,
                                        style: prefs_option_btn(self.theme, self.is_hibernation_30m()),
                                        click => self.set_hibernation_30m(),
                                        Text { style: prefs_option_text(self.theme, self.is_hibernation_30m()), "30m" }
                                    }
                                    Button {
                                        name: hibernate_1h_btn,
                                        style: prefs_option_btn(self.theme, self.is_hibernation_1h()),
                                        click => self.set_hibernation_1h(),
                                        Text { style: prefs_option_text(self.theme, self.is_hibernation_1h()), "1h" }
                                    }
                                }
                                Text { style: settings_helper_text(self.theme), "Pause idle agent subprocesses automatically to save memory." }
                            }
                            Column { style: horizontal_rim(self.header_rim()) }
                            Column { style: settings_section,
                                Text { style: dropdown_caption(self.theme), "AUTO-COMPACT ON HIBERNATE" }
                                Button {
                                    name: auto_compact_btn,
                                    style: settings_outline_toggle_btn(self.theme, self.is_auto_compact_enabled()),
                                    click => self.toggle_auto_compact_on_hibernate(),
                                    Text {
                                        style: settings_outline_toggle_text(self.theme, self.is_auto_compact_enabled()),
                                        "{self.auto_compact_toggle_label()}"
                                    }
                                }
                                Text { style: settings_helper_text(self.theme), "Summarize long conversation history automatically before an idle agent sleeps." }
                            }
                            Column { style: horizontal_rim(self.header_rim()) }
                            Column { style: settings_section,
                                Text { style: dropdown_caption(self.theme), "MAX OPEN CHAT TABS" }
                                Row { style: prefs_option_row,
                                    Button {
                                        name: lru_cap_4_btn,
                                        style: prefs_option_btn(self.theme, self.is_lru_cap_4()),
                                        click => self.set_lru_cap_4(),
                                        Text { style: prefs_option_text(self.theme, self.is_lru_cap_4()), "4" }
                                    }
                                    Button {
                                        name: lru_cap_8_btn,
                                        style: prefs_option_btn(self.theme, self.is_lru_cap_8()),
                                        click => self.set_lru_cap_8(),
                                        Text { style: prefs_option_text(self.theme, self.is_lru_cap_8()), "8" }
                                    }
                                    Button {
                                        name: lru_cap_12_btn,
                                        style: prefs_option_btn(self.theme, self.is_lru_cap_12()),
                                        click => self.set_lru_cap_12(),
                                        Text { style: prefs_option_text(self.theme, self.is_lru_cap_12()), "12" }
                                    }
                                }
                                Text { style: settings_helper_text(self.theme), "Maximum agent tabs kept open in the chat bar before older ones fold into history." }
                            }
                            Column { style: horizontal_rim(self.header_rim()) }
                            Column { style: settings_section,
                                Text { style: dropdown_caption(self.theme), "EPHEMERAL AUTO-ARCHIVE" }
                                Row { style: prefs_option_row,
                                    Button {
                                        name: ephemeral_archive_5m_btn,
                                        style: prefs_option_btn(self.theme, self.is_ephemeral_archive_5m()),
                                        click => self.set_ephemeral_archive_5m(),
                                        Text { style: prefs_option_text(self.theme, self.is_ephemeral_archive_5m()), "5m" }
                                    }
                                    Button {
                                        name: ephemeral_archive_15m_btn,
                                        style: prefs_option_btn(self.theme, self.is_ephemeral_archive_15m()),
                                        click => self.set_ephemeral_archive_15m(),
                                        Text { style: prefs_option_text(self.theme, self.is_ephemeral_archive_15m()), "15m" }
                                    }
                                    Button {
                                        name: ephemeral_archive_1h_btn,
                                        style: prefs_option_btn(self.theme, self.is_ephemeral_archive_1h()),
                                        click => self.set_ephemeral_archive_1h(),
                                        Text { style: prefs_option_text(self.theme, self.is_ephemeral_archive_1h()), "1h" }
                                    }
                                    Button {
                                        name: ephemeral_archive_manual_btn,
                                        style: prefs_option_btn(self.theme, self.is_ephemeral_archive_manual()),
                                        click => self.set_ephemeral_archive_manual(),
                                        Text { style: prefs_option_text(self.theme, self.is_ephemeral_archive_manual()), "Manual" }
                                    }
                                }
                                Text { style: settings_helper_text(self.theme), "Auto-archive completed ephemeral agents after this countdown (held while selected)." }
                            }
                            Column { style: horizontal_rim(self.header_rim()) }
                            Column { style: settings_section,
                                Text { style: dropdown_caption(self.theme), "MODEL COMPACTION & CACHE LIFETIME" }
                                Column {
                                    name: settings_model_ttl_list,
                                    style: settings_git_list,
                                    items: self.settings_model_ttl_items() as rule key rule.id,
                                    Row { style: settings_ttl_row(self.theme),
                                        Text { style: settings_ttl_label(self.theme), text: rule.target_label }
                                        Column { style: spacer }
                                        Button {
                                            style: settings_outline_btn(self.theme, true),
                                            click => self.cycle_model_ttl_compaction(rule.id),
                                            Text { style: settings_outline_btn_text(self.theme, true), text: rule.compaction_label }
                                        }
                                        Button {
                                            style: settings_outline_btn(self.theme, true),
                                            click => self.cycle_model_ttl_idle(rule.id),
                                            Text { style: settings_outline_btn_text(self.theme, true), text: rule.ttl_label }
                                        }
                                    }
                                }
                                Text { style: settings_helper_text(self.theme), "Click a policy chip to cycle compaction threshold and prompt-cache TTL per model." }
                            }
                            Column { style: horizontal_rim(self.header_rim()) }
                            Column { style: settings_section,
                                Text { style: dropdown_caption(self.theme), "COLONY GUARDRAILS · MAX DEPTH" }
                                Row { style: prefs_option_row,
                                    Button {
                                        name: colony_depth_2_btn,
                                        style: prefs_option_btn(self.theme, self.is_colony_max_depth_2()),
                                        click => self.set_colony_max_depth_2(),
                                        Text { style: prefs_option_text(self.theme, self.is_colony_max_depth_2()), "2" }
                                    }
                                    Button {
                                        name: colony_depth_4_btn,
                                        style: prefs_option_btn(self.theme, self.is_colony_max_depth_4()),
                                        click => self.set_colony_max_depth_4(),
                                        Text { style: prefs_option_text(self.theme, self.is_colony_max_depth_4()), "4" }
                                    }
                                    Button {
                                        name: colony_depth_6_btn,
                                        style: prefs_option_btn(self.theme, self.is_colony_max_depth_6()),
                                        click => self.set_colony_max_depth_6(),
                                        Text { style: prefs_option_text(self.theme, self.is_colony_max_depth_6()), "6" }
                                    }
                                    Button {
                                        name: colony_depth_8_btn,
                                        style: prefs_option_btn(self.theme, self.is_colony_max_depth_8()),
                                        click => self.set_colony_max_depth_8(),
                                        Text { style: prefs_option_text(self.theme, self.is_colony_max_depth_8()), "8" }
                                    }
                                }
                                Text { style: dropdown_caption(self.theme), "COLONY GUARDRAILS · AUTONOMOUS TURN CAP" }
                                Row { style: prefs_option_row,
                                    Button {
                                        name: colony_cap_8_btn,
                                        style: prefs_option_btn(self.theme, self.is_colony_turn_cap_8()),
                                        click => self.set_colony_turn_cap_8(),
                                        Text { style: prefs_option_text(self.theme, self.is_colony_turn_cap_8()), "8" }
                                    }
                                    Button {
                                        name: colony_cap_16_btn,
                                        style: prefs_option_btn(self.theme, self.is_colony_turn_cap_16()),
                                        click => self.set_colony_turn_cap_16(),
                                        Text { style: prefs_option_text(self.theme, self.is_colony_turn_cap_16()), "16" }
                                    }
                                    Button {
                                        name: colony_cap_32_btn,
                                        style: prefs_option_btn(self.theme, self.is_colony_turn_cap_32()),
                                        click => self.set_colony_turn_cap_32(),
                                        Text { style: prefs_option_text(self.theme, self.is_colony_turn_cap_32()), "32" }
                                    }
                                    Button {
                                        name: colony_cap_64_btn,
                                        style: prefs_option_btn(self.theme, self.is_colony_turn_cap_64()),
                                        click => self.set_colony_turn_cap_64(),
                                        Text { style: prefs_option_text(self.theme, self.is_colony_turn_cap_64()), "64" }
                                    }
                                }
                                Text { style: settings_helper_text(self.theme), "Limits recursive agent spawning depth and autonomous agent-to-agent turns before escalating to Inbox." }
                            }
                        }
                        Column {
                            name: settings_git_pane,
                            show: self.is_settings_tab_git_remotes(),
                            style: settings_tab_pane,
                            Column {
                                name: settings_git_list_view,
                                show: !self.settings_git_editor_open(),
                                style: settings_tab_pane,
                                Column { style: settings_section,
                                    Row { style: settings_section_header_row,
                                        Text { style: settings_section_heading(self.theme), "Configured Git Remotes" }
                                        Column { style: spacer }
                                        Button {
                                            name: settings_git_add_btn,
                                            style: settings_outline_btn(self.theme, true),
                                            click => self.open_add_git_remote(),
                                            Text { style: settings_outline_btn_text(self.theme, true), "+ Add Remote" }
                                        }
                                    }
                                    Text { style: settings_helper_text(self.theme), "Pull and push main or any project branch via Git Smart HTTP. Credentials stay in your local secure vault." }
                                }
                                Column {
                                    name: settings_git_empty_state,
                                    show: !self.has_any_git_remotes(),
                                    style: settings_empty_card(self.theme),
                                    Text { style: settings_helper_text(self.theme), "No Git remotes configured yet. Add a remote to pull or push any project or branch." }
                                    Button {
                                        name: settings_git_empty_add_btn,
                                        style: settings_outline_btn(self.theme, true),
                                        click => self.open_add_git_remote(),
                                        Text { style: settings_outline_btn_text(self.theme, true), "+ Add Git Remote" }
                                    }
                                }
                                Column {
                                    name: settings_git_remote_list,
                                    show: self.has_any_git_remotes(),
                                    style: settings_git_list,
                                    items: self.settings_git_remote_items() as remote key remote.index,
                                    Column { style: settings_git_card(self.theme),
                                        Row { style: settings_git_card_top_row,
                                            Text { style: settings_git_card_title(self.theme), text: remote.title }
                                            Column { style: git_policy_badge(self.theme),
                                                Text { style: git_policy_badge_text(self.theme), text: remote.head_badge }
                                            }
                                            Column { style: spacer }
                                            Column { style: git_policy_badge(self.theme),
                                                Text { style: git_policy_badge_text(self.theme), text: remote.policy_label }
                                            }
                                        }
                                        Column { style: git_remote_summary,
                                            Text { style: git_remote_target_text(self.theme, true), text: remote.target_line }
                                            Text { style: git_remote_status_text(self.theme), text: remote.status_line }
                                        }
                                        InlineAlert {
                                            show: remote.has_error,
                                            palette: self.lattice_palette(),
                                            tone: AlertTone::Error,
                                            title: Str::from_static("Git sync failed"),
                                            detail: remote.error_detail,
                                            dismissible: true,
                                            dismiss => self.dismiss_git_remote_error(remote.index),
                                        }
                                        Row { style: git_action_row,
                                            Button {
                                                disabled: !remote.can_sync,
                                                style: settings_outline_btn(self.theme, remote.can_sync),
                                                click => self.pull_git_remote(remote.index),
                                                Text { style: settings_outline_btn_text(self.theme, remote.can_sync), text: remote.pull_label }
                                            }
                                            Button {
                                                disabled: !remote.can_sync,
                                                style: settings_outline_btn(self.theme, remote.can_sync),
                                                click => self.push_git_remote(remote.index),
                                                Text { style: settings_outline_btn_text(self.theme, remote.can_sync), text: remote.push_label }
                                            }
                                            Button {
                                                disabled: !remote.can_sync,
                                                style: settings_outline_btn(self.theme, remote.can_sync),
                                                click => self.edit_git_remote(remote.index),
                                                Text { style: settings_outline_btn_text(self.theme, remote.can_sync), "Edit" }
                                            }
                                            Button {
                                                disabled: !remote.can_sync,
                                                style: settings_outline_btn(self.theme, remote.can_sync),
                                                click => self.remove_git_remote(remote.index),
                                                Text { style: settings_outline_btn_text(self.theme, remote.can_sync), "Remove" }
                                            }
                                        }
                                    }
                                }
                            }
                            Column {
                                name: settings_git_editor_view,
                                show: self.settings_git_editor_open(),
                                style: settings_tab_pane,
                                Row { style: settings_section_header_row,
                                    Text { style: settings_section_heading(self.theme), "{self.settings_git_editor_heading()}" }
                                    Column { style: spacer }
                                    Button {
                                        name: settings_git_back_btn,
                                        style: settings_outline_btn(self.theme, true),
                                        click => self.close_git_config(),
                                        Text { style: settings_outline_btn_text(self.theme, true), "Back to Remotes" }
                                    }
                                }
                                Column { style: settings_git_form_card(self.theme),
                                    Column { style: git_field_group,
                                        Text { style: git_field_label(self.theme), "TARGET HEAD / PROJECT" }
                                        Row {
                                            show: self.settings_git_editor_is_editing(),
                                            style: settings_git_card_top_row,
                                            Column { style: git_policy_badge(self.theme),
                                                Text { style: git_policy_badge_text(self.theme), "{self.settings_git_editing_target_label()}" }
                                            }
                                        }
                                        Row {
                                            name: settings_git_head_picker,
                                            show: self.settings_git_editor_is_adding(),
                                            style: settings_git_head_picker_row,
                                            items: self.settings_git_head_options() as option key option.index,
                                            Button {
                                                style: settings_git_head_chip(self.theme, option.selected),
                                                click => self.select_git_target_head(option.index),
                                                Text { style: settings_git_head_chip_text(self.theme, option.selected), text: option.label }
                                            }
                                        }
                                        TextInput { ..,
                                            name: settings_git_custom_head_input,
                                            show: self.settings_git_is_custom_head(),
                                            style: git_field_input(self.theme),
                                            text: self.settings_git_custom_head_draft(),
                                            placeholder: "branch/my-feature",
                                            most_lines: 1,
                                            enter: Enter::Submits,
                                            change => self.typed_git_custom_head(),
                                            submit => self.save_git_config(),
                                        }
                                    }
                                    Column { style: git_field_group,
                                        Text { style: git_field_label(self.theme), "REMOTE URL" }
                                        TextInput { ..,
                                            name: settings_git_url_input,
                                            style: git_field_input(self.theme),
                                            text: self.git_url_draft(),
                                            placeholder: "https://github.com/org/repo.git",
                                            most_lines: 1,
                                            enter: Enter::Submits,
                                            change => self.typed_git_url(),
                                            submit => self.save_git_config(),
                                        }
                                    }
                                    Row { style: settings_git_two_col_row,
                                        Column { style: settings_git_half_col,
                                            Text { style: git_field_label(self.theme), "REMOTE BRANCH" }
                                            TextInput { ..,
                                                name: settings_git_branch_input,
                                                style: git_field_input(self.theme),
                                                text: self.git_branch_draft(),
                                                placeholder: "main",
                                                most_lines: 1,
                                                enter: Enter::Submits,
                                                change => self.typed_git_branch(),
                                                submit => self.save_git_config(),
                                            }
                                        }
                                        Column { style: settings_git_half_col,
                                            Text { style: git_field_label(self.theme), "SECRET KEY NAME (OPTIONAL)" }
                                            TextInput { ..,
                                                name: settings_git_secret_input,
                                                style: git_field_input(self.theme),
                                                text: self.git_secret_draft(),
                                                placeholder: "git/github",
                                                most_lines: 1,
                                                enter: Enter::Submits,
                                                change => self.typed_git_secret(),
                                                submit => self.save_git_config(),
                                            }
                                        }
                                    }
                                    Row { style: settings_git_two_col_row,
                                        Column { style: settings_git_half_col,
                                            Text { style: git_field_label(self.theme), "AUTHOR NAME" }
                                            TextInput { ..,
                                                name: settings_git_author_name_input,
                                                style: git_field_input(self.theme),
                                                text: self.git_author_name_draft(),
                                                placeholder: "Ada Lovelace",
                                                most_lines: 1,
                                                enter: Enter::Submits,
                                                change => self.typed_git_author_name(),
                                                submit => self.save_git_config(),
                                            }
                                        }
                                        Column { style: settings_git_half_col,
                                            Text { style: git_field_label(self.theme), "AUTHOR EMAIL" }
                                            TextInput { ..,
                                                name: settings_git_author_email_input,
                                                style: git_field_input(self.theme),
                                                text: self.git_author_email_draft(),
                                                placeholder: "ada@example.com",
                                                most_lines: 1,
                                                enter: Enter::Submits,
                                                change => self.typed_git_author_email(),
                                                submit => self.save_git_config(),
                                            }
                                        }
                                    }
                                    Column { style: git_field_group,
                                        Text { style: git_field_label(self.theme), "LINK POLICY" }
                                        Column { style: git_policy_segment_wrap,
                                            SegmentedControl {
                                                name: settings_git_link_policy_segment,
                                                palette: self.lattice_palette(),
                                                options: self.git_link_policy_items(),
                                                selected: self.git_link_policy_selected(),
                                                disabled: false,
                                                choose => self.select_git_link_policy(),
                                            }
                                        }
                                        Text { style: settings_helper_text(self.theme), "{self.git_link_policy_hint()}" }
                                    }
                                    InlineAlert {
                                        name: settings_git_form_error_alert,
                                        show: self.settings_git_has_form_error(),
                                        palette: self.lattice_palette(),
                                        tone: AlertTone::Error,
                                        title: Str::from_static("Invalid remote configuration"),
                                        detail: self.settings_git_form_error(),
                                        dismissible: true,
                                        dismiss => self.dismiss_git_form_error(),
                                    }
                                    Row { style: settings_git_form_footer,
                                        Button {
                                            name: settings_git_cancel_btn,
                                            style: settings_outline_btn(self.theme, true),
                                            click => self.close_git_config(),
                                            Text { style: settings_outline_btn_text(self.theme, true), "Cancel" }
                                        }
                                        Button {
                                            name: settings_git_save_btn,
                                            style: settings_primary_btn(self.theme, true),
                                            click => self.save_git_config(),
                                            Text { style: settings_primary_btn_text(self.theme, true), "Save Remote" }
                                        }
                                    }
                                }
                            }
                        }

                        subview viewers::SettingsViewersPane { show: self.is_settings_tab_file_viewers() }
                        subview daemons::SettingsDaemonsPane { show: self.is_settings_tab_daemons() }
                        subview audio::SettingsAudioPane { show: self.is_settings_tab_audio() }
                        subview storage::SettingsStoragePane { show: self.is_settings_tab_storage() }
                    }
                }
            }
        }
}

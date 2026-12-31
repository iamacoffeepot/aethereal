//! Contextual 42px runnable App header bar pinned above a live `Board`-layer stage when its closable App tab is
//! active (Bloomery ADR-0007). Houses runtime transport controls (`Pause`, `Step`, `Record`, `Fullscreen`) and custom
//! stage actions strictly inside runnable App tabs, leaving code/asset/doc tabs and the studio titlebar clean.

use crate::Desk;
use crate::styles::{
    WorkbenchTheme, chrome, compact_glyph_slot, composer_rec_dot_btn, composer_step_btn, composer_transport_row,
    file_stage_actor_shell, file_stage_header, file_stage_title, file_stage_view_as_btn, file_stage_view_as_text,
    horizontal_rim, status_dot, tip_box, tip_text, transport_icon_btn, transport_text,
};
use aethereal_lattice::styles::{gap, pad};
use aethereal_ui::Axis;
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Ellipsizing secondary status readout inside the 42px runnable App header bar so narrow viewports never overflow.
    app_stage_meta(theme: WorkbenchTheme) {
        font_size: 11.5,
        colour: chrome(theme).ink_muted,
        shrink: 1.0,
        min_width: Length::Pixels(60.0),
        max_width: Length::Pixels(200.0),
        text_flow: Flow::Ellipsis,
    }
    /// Horizontally scrollable container around custom stage actions so many actions or narrow wells never overflow.
    app_stage_actions_scroll {
        grow: 0.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        height: Length::Pixels(24.0),
        align_items: Alignment::Center,
    }
    /// Compact horizontal row holding custom stage action buttons inside the runnable App header bar.
    app_stage_actions_row {
        grow: 0.0,
        shrink: 0.0,
        height: Length::Pixels(24.0),
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
    }
}

aethereal_ui::subview! { AppStage for Desk, ui,
    Column {
        name: app_stage_surface,
        style: file_stage_actor_shell(
            self.stage_well_left_pixels(),
            self.stage_well_width_pixels(),
        ),
        Row { style: file_stage_header(self.theme) { padding: pad(10.0, 10.0, 0.0, 0.0), gap: gap(5.0, 0.0) },
            Svg { ..,
                style: compact_glyph_slot(self.chevron_colour()),
                source: self.mark_stage_square(),
                fit: PictureFit::Contain,
            }
            Text {
                style: file_stage_title(self.theme) { min_width: Length::Pixels(44.0) },
                "{self.active_stage_title()}"
            }
            Text { show: self.show_app_stage_meta(), style: app_stage_meta(self.theme), "{self.app_stage_meta_label()}" }
            Scroll { ..,
                name: app_stage_actions_scroll,
                show: self.has_active_stage_actions(),
                axis: Axis::Row,
                scrollbar: Scrollbar::Hidden,
                keeps: Keeps::Offset,
                style: app_stage_actions_scroll,
                Row {
                    name: app_stage_actions_row,
                    style: app_stage_actions_row,
                    items: self.active_stage_action_items() as act key act.id,
                    Button {
                        style: file_stage_view_as_btn(self.theme) {
                            height: Length::Pixels(22.0),
                            padding: pad(6.0, 6.0, 0.0, 0.0),
                        },
                        click => self.trigger_active_stage_action(act.id),
                        Text {
                            style: file_stage_view_as_text(self.theme) { font_size: 10.5 },
                            text: act.label
                        }
                    }
                }
            }
            Row {
                name: stage_transport,
                style: composer_transport_row,
                Tooltip { show: self.active_stage_supports_playback(), side: Side::Below, delay: self.tip_delay(),
                    Button {
                        name: pause_btn,
                        style: transport_icon_btn(self.theme, self.active_stage_paused()),
                        click => self.toggle_stage_paused(),
                        Svg { ..,
                            style: compact_glyph_slot(self.play_pause_icon_colour()),
                            source: self.play_pause_icon(),
                            fit: PictureFit::Contain,
                        }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "{self.pause_tooltip()}" }
                    }
                }
                Tooltip { show: self.active_stage_supports_playback(), side: Side::Below, delay: self.tip_delay(),
                    Button {
                        name: rec_btn,
                        style: composer_rec_dot_btn(self.theme, self.is_recording()),
                        click => self.toggle_step_recording(),
                        Column { style: status_dot(self.rec_dot_colour()) }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "{self.rec_tooltip()}" }
                    }
                }
                Tooltip { show: self.show_stage_step_buttons(), side: Side::Below, delay: self.tip_delay(),
                    Button {
                        name: step_btn,
                        style: composer_step_btn(self.theme),
                        click => self.step_stage_once(),
                        Text { style: transport_text(self.theme, false), "+1" }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "Step 1 fixed 16ms frame" }
                    }
                }
                Tooltip { show: self.show_stage_step_buttons(), side: Side::Below, delay: self.tip_delay(),
                    Button {
                        name: step_five_btn,
                        style: composer_step_btn(self.theme),
                        click => self.step_stage_five(),
                        Text { style: transport_text(self.theme, false), "+5" }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "Step 5 fixed 16ms frames" }
                    }
                }
                Tooltip { show: self.show_stage_step_buttons(), side: Side::Below, delay: self.tip_delay(),
                    Button {
                        name: step_thirty_btn,
                        style: composer_step_btn(self.theme),
                        click => self.step_stage_thirty(),
                        Text { style: transport_text(self.theme, false), "+30" }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "Step 30 fixed frames (0.5s)" }
                    }
                }
                Tooltip { show: self.active_stage_supports_playback(), side: Side::Below, delay: self.tip_delay(),
                    Button {
                        name: app_play_btn,
                        style: transport_icon_btn(self.theme, false),
                        click => self.toggle_app_play_mode(),
                        Svg { ..,
                            style: compact_glyph_slot(self.chevron_colour()),
                            source: self.mark_fullscreen(),
                            fit: PictureFit::Contain,
                        }
                    }
                    Column { style: tip_box(self.theme),
                        Text { style: tip_text(self.theme), "Fullscreen Play Mode (F1)" }
                    }
                }
            }
        }
        Column { style: horizontal_rim(self.header_rim()) }
    }
}

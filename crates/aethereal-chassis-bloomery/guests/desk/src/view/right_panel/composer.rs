//! Docked composer subview: markup chips, prompt input, effort/provider/model popovers, and recording/step transport.

use crate::Desk;
use crate::canvas::GripHandle;
use crate::styles::{
    card_halo, card_rim, chip_glyph_slot, compact_glyph_slot, composer_bar, composer_card, composer_config_cluster,
    composer_dock, composer_dock_inner, composer_markup_row, composer_rec_dot_btn, composer_step_btn,
    composer_transport_row, composer_utility_bar, drawer_sep, drawer_tool_style, dropdown_caption, dropdown_list,
    effort_muted_text, effort_option_btn, effort_popover_panel, effort_submenu_panel, full_width_popup, glyph_slot,
    grip_slot, horizontal_rim, input_well, markup_chip, markup_chip_label, markup_chip_remove_btn, markup_chips_row,
    md_body, md_label, md_preview, md_preview_scroll, md_style, model_effort_btn, model_loading_row,
    model_loading_text, model_primary_text, paint_drawer, pending_config_badge_text, placeholder, prefs_option_text,
    project_row_inner, prompt_input, provider_chip_btn, provider_chip_text, provider_option_row,
    provider_option_subtitle, remove_x_text, spacer, stage_picker_row, status_dot, stop_square_icon, submit_style,
    swatch_btn, tiny_glyph_slot, tip_box, tip_detail, tip_text, tool_chevron, tool_style, tool_tip, transport_icon_btn,
    transport_text, well_body,
};
use aethereal_lattice::icons::Icon;
use aethereal_ui::markdown::Markdown;
use aethereal_ui::prelude::*;

aethereal_ui::subview! { Composer for Desk, ui,
    Column {
        name: card,
        style: composer_dock(self.theme, false),
        Column { style: horizontal_rim(self.composer_rim()) }
        Column { style: composer_dock_inner(false),
            Row {
                name: markup_chips,
                show: self.has_attachments(),
                style: markup_chips_row,
                items: self.attachment_chips() as chip key chip.id,
                Tooltip { side: Side::Above, delay: self.tip_delay(),
                    Row { style: markup_chip(self.theme),
                        Column { show: chip.has_dot, style: status_dot(chip.dot_colour) }
                        Svg { .., show: chip.show_icon, style: chip_glyph_slot(self.theme), source: self.icon(chip.icon), fit: PictureFit::Contain }
                        Text { style: markup_chip_label(self.theme), text: chip.label }
                        Button {
                            style: markup_chip_remove_btn(self.theme),
                            click => self.remove_attachment_chip(chip.id),
                            Text { style: remove_x_text(self.theme), "x" }
                        }
                    }
                    Column { style: tool_tip(self.theme),
                        Text { style: tip_text(self.theme), text: chip.title }
                        Text { style: tip_detail(self.theme), text: chip.detail }
                    }
                }
            }
            Column { show: self.show_markup_chips_divider(), style: horizontal_rim(self.deck_rim()) }
            Column { style: card_halo(self.theme, false),
                Column { style: composer_card(self.theme, false),
                    Row { show: self.show_void_floating_chrome(), style: card_rim,
                        GripHandle {
                            name: grip,
                            style: grip_slot,
                            colour: self.grip_colour(),
                            hover_colour: self.grip_hover_colour(),
                            action => self.on_grip_drag(),
                        }
                    }
                    Row { style: composer_utility_bar,
                        Row { style: composer_markup_row,
                            Button {
                                name: pen_trigger,
                                show: !self.paint_open(),
                                style: tool_style(self.theme, false),
                                tooltip: "Paint (Pen, Arrow, Box)",
                                tooltip_side: Side::Above,
                                tooltip_delay: self.tip_delay(),
                                tooltip_style: tip_box(self.theme),
                                tooltip_text_style: tip_text(self.theme),
                                click => self.toggle_paint(),
                                Svg { .., style: glyph_slot(self.pen_colour()), source: self.icon(Icon::Pen), fit: PictureFit::Contain }
                            }
                            Row { show: self.paint_open(), style: paint_drawer(self.theme),
                                Button {
                                    name: pen_btn,
                                    style: drawer_tool_style(self.theme, self.is_pen()),
                                    tooltip: "Pen (click again to close)",
                                    tooltip_side: Side::Above,
                                    tooltip_delay: self.tip_delay(),
                                    tooltip_style: tip_box(self.theme),
                                    tooltip_text_style: tip_text(self.theme),
                                    click => self.select_pen(),
                                    Svg { .., style: compact_glyph_slot(self.pen_colour()), source: self.icon(Icon::Pen), fit: PictureFit::Contain }
                                }
                                Button {
                                    name: arrow_btn,
                                    style: drawer_tool_style(self.theme, self.is_arrow()),
                                    tooltip: "Arrow",
                                    tooltip_side: Side::Above,
                                    tooltip_delay: self.tip_delay(),
                                    tooltip_style: tip_box(self.theme),
                                    tooltip_text_style: tip_text(self.theme),
                                    click => self.select_arrow(),
                                    Svg { .., style: compact_glyph_slot(self.arrow_colour()), source: self.icon(Icon::Arrow), fit: PictureFit::Contain }
                                }
                                Button {
                                    name: box_btn,
                                    style: drawer_tool_style(self.theme, self.is_box()),
                                    tooltip: "Box",
                                    tooltip_side: Side::Above,
                                    tooltip_delay: self.tip_delay(),
                                    tooltip_style: tip_box(self.theme),
                                    tooltip_text_style: tip_text(self.theme),
                                    click => self.select_box(),
                                    Svg { .., style: compact_glyph_slot(self.box_colour()), source: self.icon(Icon::Box), fit: PictureFit::Contain }
                                }
                                Column { style: drawer_sep(self.theme) }
                                Button { style: swatch_btn(self.theme, 0, self.ink_is_0()), click => self.pick_ink_0() }
                                Button { style: swatch_btn(self.theme, 1, self.ink_is_1()), click => self.pick_ink_1() }
                                Button { style: swatch_btn(self.theme, 2, self.ink_is_2()), click => self.pick_ink_2() }
                                Button { style: swatch_btn(self.theme, 3, self.ink_is_3()), click => self.pick_ink_3() }
                            }
                            Button {
                                name: pin_btn,
                                style: tool_style(self.theme, self.is_pick()),
                                tooltip: "Drop spatial pin (:pin_N:)",
                                tooltip_side: Side::Above,
                                tooltip_delay: self.tip_delay(),
                                tooltip_style: tip_box(self.theme),
                                tooltip_text_style: tip_text(self.theme),
                                click => self.toggle_pick(),
                                Svg { .., style: glyph_slot(self.pick_colour()), source: self.icon(Icon::Pin), fit: PictureFit::Contain }
                            }
                            Button {
                                name: inspect_btn,
                                style: tool_style(self.theme, self.is_inspect()),
                                tooltip: "UI X-Ray (or hold Alt anywhere)",
                                tooltip_side: Side::Above,
                                tooltip_delay: self.tip_delay(),
                                tooltip_style: tip_box(self.theme),
                                tooltip_text_style: tip_text(self.theme),
                                click => self.toggle_inspect(),
                                Svg { .., style: glyph_slot(self.inspect_colour()), source: self.icon(Icon::Inspect), fit: PictureFit::Contain }
                            }
                            Button {
                                name: undo_btn,
                                show: self.show_inline_undo_btn(),
                                style: tool_style(self.theme, false),
                                tooltip: "Undo last stroke (Cmd+Z)",
                                tooltip_side: Side::Above,
                                tooltip_delay: self.tip_delay(),
                                tooltip_style: tip_box(self.theme),
                                tooltip_text_style: tip_text(self.theme),
                                click => self.undo_last_stroke(),
                                Svg { .., style: glyph_slot(self.clear_icon_colour()), source: self.icon(Icon::ArrowLeft), fit: PictureFit::Contain }
                            }
                            Button {
                                name: clear_btn,
                                show: self.show_inline_clear_btn(),
                                style: tool_style(self.theme, false),
                                tooltip: "Clear paint, pins, and recordings",
                                tooltip_side: Side::Above,
                                tooltip_delay: self.tip_delay(),
                                tooltip_style: tip_box(self.theme),
                                tooltip_text_style: tip_text(self.theme),
                                click => self.clear_markup(),
                                Svg { .., style: glyph_slot(self.clear_icon_colour()), source: self.icon(Icon::Clear), fit: PictureFit::Contain }
                            }
                        }
                        Column { style: spacer }
                        Row {
                            name: stage_transport,
                            show: self.is_on_playable_stage(),
                            style: composer_transport_row,
                            Tooltip { side: Side::Above, delay: self.tip_delay(),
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
                            Tooltip { side: Side::Above, delay: self.tip_delay(),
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
                            Tooltip { show: self.show_composer_step_buttons(), side: Side::Above, delay: self.tip_delay(),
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
                            Tooltip { show: self.show_composer_step_buttons(), side: Side::Above, delay: self.tip_delay(),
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
                            Tooltip { show: self.show_composer_step_buttons(), side: Side::Above, delay: self.tip_delay(),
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
                        }
                    }
                    Column { style: horizontal_rim(self.deck_rim()) }
                    Row { name: input_well, style: input_well(self.theme),
                        Column { style: well_body,
                            TextInput { ..,
                                name: prompt,
                                show: self.is_markdown_raw(),
                                style: prompt_input(self.theme),
                                text: String::from(self.state.draft()),
                                placeholder: self.prompt_placeholder(),
                                most_lines: 6,
                                change => self.typed(),
                                submit => self.submitted(),
                            }
                            Scroll { .., show: self.is_markdown_rendered(), style: md_preview_scroll(self.theme),
                                Button { style: md_preview, click => self.edit_markdown(),
                                    Text {
                                        show: self.state.draft().is_empty(),
                                        style: placeholder(self.theme),
                                        "{self.prompt_placeholder()}"
                                    }
                                    Column { show: self.state.has_draft(), style: md_body,
                                        Markdown {
                                            blocks: self.draft_blocks(),
                                            prose: self.prose_style(),
                                            images: self.empty_images(),
                                            link => self.link_clicked(),
                                        }
                                    }
                                }
                            }
                        }
                        Tooltip { side: Side::Above, delay: self.tip_delay(),
                            Button {
                                name: md_btn,
                                style: md_style(self.theme, self.is_markdown_rendered()),
                                click => self.toggle_markdown(),
                                Text { style: md_label(self.theme, self.is_markdown_rendered()), "MD" }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "Toggle Markdown edit / rendered preview" }
                            }
                        }
                    }
                    Row { style: composer_bar,
                        Row { style: composer_config_cluster,
                            Tooltip { side: Side::Above, delay: self.tip_delay(),
                                Popup { ..,
                                    name: provider_btn,
                                    side: Side::Above,
                                    inside: Inside::Closes,
                                    style: provider_chip_btn(self.theme, self.is_active_provider_locked()),
                                    Row { style: stage_picker_row,
                                        Svg { ..,
                                            style: tiny_glyph_slot(self.composer_provider_icon_colour()),
                                            source: self.composer_provider_icon(),
                                            fit: PictureFit::Contain,
                                        }
                                        Text { style: provider_chip_text(self.theme, self.is_active_provider_locked()), "{self.composer_provider_label()}" }
                                        Svg { ..,
                                            show: !self.is_active_provider_locked(),
                                            style: tool_chevron(self.chevron_colour()),
                                            source: self.icon(Icon::ChevronDown),
                                            fit: PictureFit::Contain,
                                        }
                                    }
                                    Column {
                                        name: provider_popover,
                                        style: effort_popover_panel(self.theme),
                                        Text { style: dropdown_caption(self.theme), "PROVIDER" }
                                        Column {
                                            name: profile_picker_list,
                                            style: dropdown_list,
                                            items: self.profile_picker_items() as item key item.id,
                                            Button {
                                                style: effort_option_btn(self.theme, item.active),
                                                click => self.select_profile_option(item.id),
                                                Row { style: provider_option_row,
                                                    Svg { ..,
                                                        style: tiny_glyph_slot(self.provider_option_icon_colour(item.active)),
                                                        source: item.icon,
                                                        fit: PictureFit::Contain,
                                                    }
                                                    Text { style: prefs_option_text(self.theme, item.active), text: item.label }
                                                    Column { style: spacer }
                                                    Text {
                                                        show: item.has_subtitle,
                                                        style: provider_option_subtitle(self.theme, item.active),
                                                        text: item.subtitle,
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                Column { style: tip_box(self.theme),
                                    Text { style: tip_text(self.theme), "Provider (editable before first send)" }
                                }
                            }
                            Tooltip { side: Side::Above, delay: self.tip_delay(),
                                Popup { ..,
                                    name: effort_btn,
                                    side: Side::Above,
                                    inside: Inside::Closes,
                                    style: model_effort_btn(self.theme),
                                    Row { style: stage_picker_row,
                                        Svg {
                                            show: self.is_loading_models(),
                                            style: tiny_glyph_slot(self.muted_chevron_colour()),
                                            source: self.model_spinner_icon(),
                                            fit: PictureFit::Contain,
                                            angle: self.model_spinner_angle(),
                                        }
                                        Text { style: model_primary_text(self.theme), "{self.composer_model_label()}" }
                                        Text {
                                            show: !self.is_loading_models(),
                                            style: effort_muted_text(self.theme),
                                            "{self.composer_effort_label()}"
                                        }
                                        Svg { ..,
                                            style: tool_chevron(self.chevron_colour()),
                                            source: self.icon(Icon::ChevronDown),
                                            fit: PictureFit::Contain,
                                        }
                                    }
                                    Column {
                                        name: effort_popover,
                                        style: effort_popover_panel(self.theme),
                                        Text { style: dropdown_caption(self.theme), "MODEL · HOVER FOR EFFORT" }
                                        Row {
                                            name: model_loading_row,
                                            show: self.show_model_loading_row(),
                                            style: model_loading_row,
                                            Svg {
                                                style: tiny_glyph_slot(self.muted_chevron_colour()),
                                                source: self.model_spinner_icon(),
                                                fit: PictureFit::Contain,
                                                angle: self.model_spinner_angle(),
                                            }
                                            Text { style: model_loading_text(self.theme), "Loading models…" }
                                        }
                                        Column {
                                            name: model_picker_list,
                                            show: self.show_model_picker_list(),
                                            style: dropdown_list,
                                            items: self.model_submenu_items() as item key item.id,
                                            Popup { ..,
                                                trigger: Trigger::Hover,
                                                side: Side::Right,
                                                inside: Inside::Closes,
                                                style: full_width_popup,
                                                Button {
                                                    style: effort_option_btn(self.theme, item.active),
                                                    click => self.select_model_direct(item.id),
                                                    Row { style: project_row_inner,
                                                        Text { style: prefs_option_text(self.theme, item.active), text: item.label }
                                                        Column { style: spacer }
                                                        Svg { ..,
                                                            style: tiny_glyph_slot(self.chevron_colour()),
                                                            source: self.icon(Icon::ChevronRight),
                                                            fit: PictureFit::Contain,
                                                        }
                                                    }
                                                }
                                                Column {
                                                    style: effort_submenu_panel(self.theme),
                                                    Text { style: dropdown_caption(self.theme), "EFFORT" }
                                                    Button {
                                                        style: effort_option_btn(self.theme, item.effort_high_active),
                                                        click => self.select_model_effort(item.high_key),
                                                        Text { style: prefs_option_text(self.theme, item.effort_high_active), "High · Deep reasoning" }
                                                    }
                                                    Button {
                                                        style: effort_option_btn(self.theme, item.effort_med_active),
                                                        click => self.select_model_effort(item.med_key),
                                                        Text { style: prefs_option_text(self.theme, item.effort_med_active), "Med · Balanced" }
                                                    }
                                                    Button {
                                                        style: effort_option_btn(self.theme, item.effort_low_active),
                                                        click => self.select_model_effort(item.low_key),
                                                        Text { style: prefs_option_text(self.theme, item.effort_low_active), "Low · Fast replies" }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                Column { style: tip_box(self.theme),
                                    Text { style: tip_text(self.theme), "Select model (hover to pick effort)" }
                                }
                            }
                        }
                        Column { style: spacer }
                        Tooltip { side: Side::Above, delay: self.tip_delay(),
                            Button {
                                name: submit_btn,
                                style: submit_style(self.theme, self.ready_to_send(), self.show_stop_button()),
                                click => self.submitted(),
                                Svg { ..,
                                    show: self.show_send_icon(),
                                    style: glyph_slot(self.submit_colour()),
                                    source: self.icon(Icon::Send),
                                    fit: PictureFit::Contain,
                                }
                                Column {
                                    name: stop_icon,
                                    show: self.show_stop_button(),
                                    style: stop_square_icon(self.theme),
                                }
                            }
                            Column { style: tip_box(self.theme),
                                Text { style: tip_text(self.theme), "{self.submit_tooltip()}" }
                            }
                        }
                    }
                    Text {
                        name: pending_config_caption,
                        show: self.has_pending_config(),
                        style: pending_config_badge_text(self.theme),
                        "{self.pending_config_caption()}"
                    }
                }
            }
        }
    }
}

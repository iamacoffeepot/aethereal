//! Declarative UI tree for [`TicketBar`].

use super::events::__TicketBarEventArgs;
use super::styles::{
    btn, chip_add_btn, chip_btn, chip_group, chip_inner_btn, chip_input_field, chip_input_pill, collapsed_pill,
    color_dot, color_notes_col, comments_box, dock_anchor, empty_list_box, gap, grip_bar, input_full, input_note_box,
    label_col, lightbox_bar, lightbox_frame, lightbox_overlay, list_row_card, list_scroll, log_text_col, min_btn, mono,
    mono_accent, mono_dim, mono_input, mono_wrap, paint_strip, pill_btn, preview_card, preview_image_btn,
    preview_img_col, preview_picture, preview_shell, preview_side, row_bar, row_between, row_body_col, row_tag_pill,
    row_wrap, save_btn, sep_h, sep_h_spaced, sep_v, swatch, tray_body, tray_shell, whole,
};
use super::{FitPicture, PaintCanvas, TicketBar};
use crate::colour::{Ink, Surface};
use crate::widgets::Grip;
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::{Flow, Picture, Rich};

/// How opaque the grip's handle bar is drawn, matching `Overlay`'s console grip.
const HANDLE_OPACITY: f32 = 0.35;

aethereal_ui::view! { TicketBar, ui,
    Stack { style: whole,
        Picture { show: self.has_frozen_frame(), style: whole, pixels: self.frozen_picture() }
        PaintCanvas {
            style: whole,
            active: self.can_draw(),
            strokes: self.strokes_clone(),
            preview: self.preview_clone(),
            draw => self.on_draw(),
        }

        Column {
            show: self.shows_chrome(),
            style: dock_anchor {
                justify_content: self.dock_justify(),
                gap: self.dock_gap(),
            },
            // Ticket Detail & Preview Popout Card (resizable via top Grip)
            Column {
                show: self.shows_preview(),
                style: preview_shell {
                    width: self.preview_width(),
                    background: self.surface(Surface::Sheet),
                    border: self.active_border(),
                },
                Grip {
                    style: grip_bar {
                        background: self.surface(Surface::Inset),
                        colour: self.faded(Ink::Dim, HANDLE_OPACITY),
                    },
                    change => self.resize_preview(),
                }
                Row { style: preview_card,
                    Column { style: preview_img_col,
                        Button {
                            style: preview_image_btn {
                                width: self.preview_img_width(),
                                height: self.preview_img_height(),
                                background: self.surface(Surface::Deepest),
                                border: self.divider_border(),
                            },
                            click => self.open_lightbox(),
                            Picture {
                                show: self.has_selected_picture(),
                                style: preview_picture,
                                pixels: self.selected_picture(),
                            }
                            Text {
                                show: self.missing_selected_picture(),
                                style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Dim) },
                                "{self.preview_placeholder()}"
                            }
                        }
                        Text {
                            show: self.has_selected_picture(),
                            style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Dim) },
                            "Click image to magnify"
                        }
                    }
                    Column { style: preview_side { width: self.preview_side_width() },
                        Row { style: row_between,
                            Text {
                                style: mono_accent { font_size: self.font_body(), colour: self.ink(Ink::Lichen) },
                                "{self.selected_header()}"
                            }
                            Row { style: row_bar,
                                Button {
                                    show: self.has_selected_picture(),
                                    style: btn { background: self.idle_bg(), border: self.divider_border() },
                                    click => self.open_lightbox(),
                                    Rich { .., style: mono { font_size: self.font_small() }, runs: self.magnify_runs(), flow: Flow::Unbroken }
                                }
                                Button {
                                    style: btn { background: self.idle_bg(), border: self.divider_border() },
                                    click => self.close_preview(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Close" }
                                }
                            }
                        }

                        // Removable Tag Pills + inline (+) chip on Ticket Detail
                        Row { style: row_wrap { width: Length::Share(1.0) },
                            Text { style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "Tags:" }
                            Row { style: row_wrap, items: self.edit_tag_pills() as pill key pill.key,
                                Button {
                                    style: pill_btn { background: self.active_bg(), border: self.active_border() },
                                    click => self.remove_edit_tag(pill.idx),
                                    Rich {
                                        ..,
                                        style: mono_dim { font_size: self.font_small() },
                                        runs: self.active_pill_runs(pill),
                                        flow: Flow::Unbroken,
                                    }
                                }
                            }
                            Button {
                                show: self.edit_tag_input_closed(),
                                style: chip_add_btn { background: self.surface(Surface::Deepest), border: self.divider_border() },
                                click => self.toggle_edit_tag_input(),
                                Rich { .., style: mono { font_size: self.font_small() }, runs: self.add_tag_chip_runs(), flow: Flow::Unbroken }
                            }
                            Row {
                                show: self.edit_tag_input_open,
                                style: chip_input_pill { background: self.surface(Surface::Inset), border: self.active_border() },
                                Row { style: chip_input_field,
                                    TextInput {
                                        style: mono_input { font_size: self.font_small(), colour: self.ink(Ink::Input) },
                                        text: self.edit_tag_draft_clone(),
                                        most_lines: 1,
                                        enter: Enter::Submits,
                                        change => self.on_edit_tag_draft(),
                                        submit => self.submit_edit_tag(),
                                    }
                                }
                                Button {
                                    style: chip_inner_btn { background: Colour::CLEAR },
                                    click => self.add_edit_tag(),
                                    Rich { .., style: mono { font_size: self.font_small() }, runs: self.confirm_tag_runs(), flow: Flow::Unbroken }
                                }
                                Button {
                                    style: chip_inner_btn { background: Colour::CLEAR },
                                    click => self.toggle_edit_tag_input(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "×" }
                                }
                            }
                        }

                        Row { style: input_full { background: self.surface(Surface::Inset), border: self.divider_border() },
                            TextInput {
                                style: mono_input { font_size: self.font_body(), colour: self.ink(Ink::Input) },
                                text: self.edit_body_clone(),
                                most_lines: 8,
                                enter: Enter::Submits,
                                change => self.on_edit_body(),
                                submit => self.submit_update_text(),
                            }
                        }
                        Text {
                            show: self.selected_has_logs(),
                            style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Mark) },
                            "{self.selected_logs_summary()}"
                        }
                        Row { style: row_between,
                            Row { style: row_bar,
                                Button {
                                    style: save_btn { background: self.active_bg(), border: self.active_border() },
                                    click => self.apply_update(),
                                    Rich { .., style: mono { font_size: self.font_small() }, runs: self.update_runs(), flow: Flow::Unbroken }
                                }
                                Button {
                                    style: btn { background: self.idle_bg(), border: self.divider_border() },
                                    click => self.toggle_selected_resolved(),
                                    Rich { .., style: mono { font_size: self.font_small() }, runs: self.selected_resolve_runs(), flow: Flow::Unbroken }
                                }
                            }
                            Button {
                                style: btn { background: self.surface(Surface::Inset), border: self.danger_border() },
                                click => self.delete_selected(),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Error) }, "Delete" }
                            }
                        }
                        Scroll { ..,
                            style: comments_box {
                                height: self.comments_height(),
                                grow: 1.0,
                                background: self.surface(Surface::Deepest),
                                border: self.divider_border(),
                            },
                            keeps: Keeps::End,
                            items: self.selected_comments() as c key c.index,
                            Row { style: row_bar { width: Length::Share(1.0) },
                                Text { style: mono_accent { font_size: self.font_small(), colour: self.ink(Ink::Label) }, "{c.author}:" }
                                Text { style: mono_wrap { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "{c.body}" }
                            }
                        }
                        Row { style: row_bar { width: Length::Share(1.0) },
                            Row { style: input_note_box { background: self.surface(Surface::Inset), border: self.divider_border() },
                                TextInput {
                                    style: mono_input { font_size: self.font_body(), colour: self.ink(Ink::Input) },
                                    text: self.reply_draft_clone(),
                                    most_lines: 1,
                                    enter: Enter::Submits,
                                    change => self.on_edit_reply(),
                                    submit => self.send_reply_text(),
                                }
                            }
                            Button {
                                style: btn { background: self.idle_bg(), border: self.divider_border() },
                                click => self.send_reply(),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Reply" }
                            }
                        }
                    }
                }
            }

            // Collapsed pill
            Button {
                show: self.is_collapsed(),
                style: collapsed_pill {
                    background: self.surface(Surface::Sheet),
                    border: self.divider_border(),
                },
                click => self.expand(),
                Rich { .., style: mono { font_size: self.font_body() }, runs: self.collapsed_runs(), flow: Flow::Unbroken }
            }

            // Expanded Ticket Bar (resizable via top Grip + scale/width/dock controls)
            Column {
                show: self.expanded,
                style: tray_shell {
                    width: self.tray_width(),
                    background: self.surface(Surface::Sheet),
                    border: self.divider_border(),
                },
                Grip {
                    show: self.shows_tray_grip(),
                    style: grip_bar {
                        background: self.surface(Surface::Inset),
                        colour: self.faded(Ink::Dim, HANDLE_OPACITY),
                    },
                    change => self.resize_tray(),
                }
                Column { style: tray_body,
                    Row { style: row_between,
                        Row { style: row_bar,
                            Button {
                                style: btn { background: self.new_tab_bg(), border: self.new_tab_border() },
                                click => self.show_new(),
                                Rich { .., style: mono { font_size: self.font_body() }, runs: self.new_tab_runs(), flow: Flow::Unbroken }
                            }
                            Button {
                                style: btn { background: self.tickets_tab_bg(), border: self.tickets_tab_border() },
                                click => self.show_tickets(),
                                Rich { .., style: mono { font_size: self.font_body() }, runs: self.tickets_tab_runs(), flow: Flow::Unbroken }
                            }
                            Button {
                                style: btn { background: self.logs_tab_bg(), border: self.logs_tab_border() },
                                click => self.show_logs(),
                                Rich { .., style: mono { font_size: self.font_body() }, runs: self.logs_tab_runs(), flow: Flow::Unbroken }
                            }
                            Row { show: self.in_tickets(), style: sep_v { background: self.ink(Ink::Divider) } }
                            Button {
                                show: self.in_tickets(),
                                style: btn { background: self.filter_open_bg(), border: self.divider_border() },
                                click => self.set_filter_open(),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Open" }
                            }
                            Button {
                                show: self.in_tickets(),
                                style: btn { background: self.filter_replied_bg(), border: self.filter_replied_border() },
                                click => self.set_filter_replied(),
                                Rich { .., style: mono { font_size: self.font_small() }, runs: self.filter_replied_runs(), flow: Flow::Unbroken }
                            }
                            Button {
                                show: self.in_tickets(),
                                style: btn { background: self.filter_all_bg(), border: self.divider_border() },
                                click => self.set_filter_all(),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "All" }
                            }
                            Row { show: self.in_logs(), style: sep_v { background: self.ink(Ink::Divider) } }
                            Button {
                                show: self.in_logs(),
                                style: btn { background: self.idle_bg(), border: self.divider_border() },
                                click => self.refresh_logs(),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Refresh" }
                            }
                        }
                        Row { style: row_bar,
                            Button {
                                style: btn { background: self.idle_bg(), border: self.divider_border() },
                                click => self.scale_down(),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "A-" }
                            }
                            Text {
                                style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Dim) },
                                "{self.scale_label()}"
                            }
                            Button {
                                style: btn { background: self.idle_bg(), border: self.divider_border() },
                                click => self.scale_up(),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "A+" }
                            }
                            Button {
                                style: btn { background: self.wide_bg(), border: self.divider_border() },
                                click => self.toggle_wide(),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Wide" }
                            }
                            Button {
                                style: btn { background: self.dock_bg(), border: self.divider_border() },
                                click => self.toggle_dock_top(),
                                Rich { .., style: mono { font_size: self.font_small() }, runs: self.dock_runs(), flow: Flow::Unbroken }
                            }
                            Row { style: sep_v { background: self.ink(Ink::Divider) } }
                            Button {
                                style: btn { background: self.idle_bg(), border: self.divider_border() },
                                click => self.snap_ui(),
                                Rich { .., style: mono { font_size: self.font_small() }, runs: self.snap_ui_runs(), flow: Flow::Unbroken }
                            }
                            Button {
                                style: btn { background: self.pause_bg(), border: self.pause_border() },
                                click => self.toggle_pause(),
                                Rich { .., style: mono { font_size: self.font_small() }, runs: self.pause_runs(), flow: Flow::Unbroken }
                            }
                            Row { style: sep_v { background: self.ink(Ink::Divider) } }
                            Button {
                                style: min_btn { background: self.active_bg(), border: self.divider_border() },
                                click => self.collapse(),
                                Text { style: mono { font_size: self.font_body(), colour: self.ink(Ink::Text) }, "_" }
                            }
                        }
                    }

                    Row { style: sep_h { background: self.ink(Ink::Divider) } }

                    // Tab 1: + New Ticket (Ticket input at top, aligned color rows, Tags below, Attachments + Create, collapsible Paint strip below Paint button)
                    Column { show: self.in_new(), style: row_between { gap: gap(0.0, 8.0) },
                        // Primary Ticket Input (aligned left & right with color-keyed rows below; expands up to 8 lines)
                        Row { style: row_bar { width: Length::Share(1.0) },
                            Row { style: label_col { width: self.label_col_width() },
                                Text { style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "Ticket:" }
                            }
                            Row { style: input_note_box { background: self.surface(Surface::Inset), border: self.divider_border() },
                                TextInput {
                                    style: mono_input { font_size: self.font_body(), colour: self.ink(Ink::Input) },
                                    text: self.body_clone(),
                                    most_lines: 8,
                                    enter: Enter::Submits,
                                    change => self.edit_body(),
                                    submit => self.create_ticket_text(),
                                }
                            }
                        }

                        // Color-keyed annotation inputs (exact same left/right alignment as Ticket:)
                        Column { show: self.has_multi_color_strokes(), style: color_notes_col, items: self.active_color_notes() as cn key cn.idx,
                            Row { style: row_bar { width: Length::Share(1.0) },
                                Row { style: label_col { width: self.label_col_width() },
                                    Row {
                                        style: color_dot {
                                            width: self.color_dot_px(),
                                            height: self.color_dot_px(),
                                            background: cn.colour,
                                        }
                                    }
                                    Text {
                                        style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Text) },
                                        "{cn.name}:"
                                    }
                                }
                                Row { style: input_note_box { background: self.surface(Surface::Inset), border: self.divider_border() },
                                    TextInput {
                                        style: mono_input { font_size: self.font_body(), colour: self.ink(Ink::Input) },
                                        text: cn.text,
                                        most_lines: 1,
                                        enter: Enter::Submits,
                                        change => self.edit_color_note(cn.idx),
                                        submit => self.create_ticket_text(),
                                    }
                                }
                            }
                        }

                        // Tags row (active removable pills + unified reusable chips + inline (+) chip at end)
                        Row { style: row_wrap { width: Length::Share(1.0) },
                            Row { style: label_col { width: self.label_col_width() },
                                Text { style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "Tags:" }
                            }
                            Row { style: row_wrap, items: self.active_tag_pills() as pill key pill.key,
                                Button {
                                    style: pill_btn { background: self.active_bg(), border: self.active_border() },
                                    click => self.remove_draft_tag(pill.idx),
                                    Rich {
                                        ..,
                                        style: mono_dim { font_size: self.font_small() },
                                        runs: self.active_pill_runs(pill),
                                        flow: Flow::Unbroken,
                                    }
                                }
                            }
                            Row { style: row_wrap, items: self.unselected_label_chips() as chip key chip.key,
                                Row {
                                    style: chip_group {
                                        background: self.surface(Surface::Deepest),
                                        border: self.divider_border(),
                                    },
                                    Button {
                                        style: chip_inner_btn { background: Colour::CLEAR },
                                        click => self.add_chip_tag(chip.idx),
                                        Rich {
                                            ..,
                                            style: mono_dim { font_size: self.font_small() },
                                            runs: self.quick_chip_runs(chip),
                                            flow: Flow::Unbroken,
                                        }
                                    }
                                    Button {
                                        show: chip.custom,
                                        style: chip_inner_btn { background: Colour::CLEAR },
                                        click => self.forget_custom_tag(chip.idx),
                                        Text {
                                            style: mono_dim {
                                                font_size: self.font_small(),
                                                colour: self.ink(Ink::Error),
                                            },
                                            "×"
                                        }
                                    }
                                }
                            }
                            Button {
                                show: self.tag_input_closed(),
                                style: chip_add_btn { background: self.surface(Surface::Deepest), border: self.divider_border() },
                                click => self.toggle_tag_input(),
                                Rich { .., style: mono { font_size: self.font_small() }, runs: self.add_tag_chip_runs(), flow: Flow::Unbroken }
                            }
                            Row {
                                show: self.tag_input_open,
                                style: chip_input_pill { background: self.surface(Surface::Inset), border: self.active_border() },
                                Row { style: chip_input_field,
                                    TextInput {
                                        style: mono_input { font_size: self.font_small(), colour: self.ink(Ink::Input) },
                                        text: self.tag_draft_clone(),
                                        most_lines: 1,
                                        enter: Enter::Submits,
                                        change => self.edit_tag_draft(),
                                        submit => self.submit_draft_tag(),
                                    }
                                }
                                Button {
                                    style: chip_inner_btn { background: Colour::CLEAR },
                                    click => self.add_draft_tag(),
                                    Rich { .., style: mono { font_size: self.font_small() }, runs: self.confirm_tag_runs(), flow: Flow::Unbroken }
                                }
                                Button {
                                    style: chip_inner_btn { background: Colour::CLEAR },
                                    click => self.toggle_tag_input(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "×" }
                                }
                            }
                        }

                        // Attached logs summary strip
                        Row { show: self.has_attached_logs(), style: row_between,
                            Text {
                                style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Mark) },
                                "{self.attached_logs_summary()}"
                            }
                            Button {
                                style: btn { background: self.idle_bg(), border: self.divider_border() },
                                click => self.clear_attached_logs(),
                                Rich { .., style: mono { font_size: self.font_small() }, runs: self.clear_logs_runs(), flow: Flow::Unbroken }
                            }
                        }

                        Row { style: sep_h_spaced { background: self.ink(Ink::Divider) } }

                        // Attachments + Create action footer
                        Row { style: row_between,
                            Row { style: row_bar,
                                Button {
                                    style: btn { background: self.paint_toggle_bg(), border: self.paint_toggle_border() },
                                    click => self.toggle_paint_strip(),
                                    Rich { .., style: mono { font_size: self.font_small() }, runs: self.paint_toggle_runs(), flow: Flow::Unbroken }
                                }
                                Button {
                                    show: self.can_toggle_screenshot(),
                                    style: btn { background: self.shot_toggle_bg(), border: self.divider_border() },
                                    click => self.toggle_include_screenshot(),
                                    Rich { .., style: mono { font_size: self.font_small() }, runs: self.shot_toggle_runs(), flow: Flow::Unbroken }
                                }
                                Rich {
                                    ..,
                                    show: self.forces_screenshot(),
                                    style: mono_dim { font_size: self.font_small() },
                                    runs: self.shot_paint_runs(),
                                    flow: Flow::Unbroken,
                                }
                                Button {
                                    style: btn { background: self.logs_attach_bg(), border: self.logs_attach_border() },
                                    click => self.show_logs(),
                                    Rich { .., style: mono { font_size: self.font_small() }, runs: self.logs_attach_runs(), flow: Flow::Unbroken }
                                }
                            }
                            Row { style: row_bar,
                                Rich {
                                    ..,
                                    show: self.paused,
                                    style: mono_dim { font_size: self.font_small() },
                                    runs: self.frozen_runs(),
                                    flow: Flow::Unbroken,
                                }
                                Button {
                                    style: save_btn { background: self.active_bg(), border: self.active_border() },
                                    click => self.create_ticket(),
                                    Rich { .., style: mono { font_size: self.font_body() }, runs: self.create_ticket_runs(), flow: Flow::Unbroken }
                                }
                            }
                        }

                        // Collapsible Paint Strip (appears right beneath the Paint button)
                        Row {
                            show: self.shows_paint_strip(),
                            style: paint_strip {
                                background: self.surface(Surface::Deepest),
                                border: self.divider_border(),
                            },
                            Row { style: row_bar,
                                Button {
                                    style: btn { background: self.nav_bg(), border: self.nav_border() },
                                    click => self.pick_navigate(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Nav" }
                                }
                                Button {
                                    style: btn { background: self.brush_bg(), border: self.brush_border() },
                                    click => self.pick_brush(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Pen" }
                                }
                                Button {
                                    style: btn { background: self.box_bg(), border: self.box_border() },
                                    click => self.pick_box(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Box" }
                                }
                                Button {
                                    style: btn { background: self.arrow_bg(), border: self.arrow_border() },
                                    click => self.pick_arrow(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Arrow" }
                                }
                                Row { style: sep_v { background: self.ink(Ink::Divider) } }
                                Row { style: row_bar, items: self.swatches() as sw key sw.idx,
                                    Button {
                                        style: swatch {
                                            width: self.swatch_px(),
                                            height: self.swatch_px(),
                                            background: sw.colour,
                                            border: sw.border,
                                        },
                                        click => self.pick_colour(sw.idx)
                                    }
                                }
                                Row { style: sep_v { background: self.ink(Ink::Divider) } }
                                Button {
                                    style: btn { background: self.size_s_bg(), border: self.divider_border() },
                                    click => self.pick_size_s(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "S" }
                                }
                                Button {
                                    style: btn { background: self.size_m_bg(), border: self.divider_border() },
                                    click => self.pick_size_m(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "M" }
                                }
                                Button {
                                    style: btn { background: self.size_l_bg(), border: self.divider_border() },
                                    click => self.pick_size_l(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "L" }
                                }
                            }
                            Row { style: row_bar,
                                Button {
                                    style: btn { background: self.idle_bg(), border: self.divider_border() },
                                    click => self.undo(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Undo" }
                                }
                                Button {
                                    style: btn { background: self.idle_bg(), border: self.divider_border() },
                                    click => self.redo(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Redo" }
                                }
                                Button {
                                    style: btn { background: self.idle_bg(), border: self.divider_border() },
                                    click => self.clear(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "Clear" }
                                }
                            }
                        }

                        Text {
                            show: self.has_toast(),
                            style: mono_accent { font_size: self.font_small(), colour: self.ink(Ink::Dim) },
                            "{self.toast}"
                        }
                    }

                    // Tab 2: Tickets List (with tag filter chips + steady height when empty)
                    Column { show: self.in_tickets(), style: row_between { gap: gap(0.0, 6.0) },
                        Row { show: self.has_filter_tags(), style: row_wrap { width: Length::Share(1.0) },
                            Text { style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "Filter:" }
                            Button {
                                style: chip_btn {
                                    background: self.filter_all_tags_bg(),
                                    border: self.filter_all_tags_border(),
                                },
                                click => self.clear_filter_tag(),
                                Rich { .., style: mono_dim { font_size: self.font_small() }, runs: self.all_tags_runs(), flow: Flow::Unbroken }
                            }
                            Row { style: row_wrap, items: self.filter_tag_chips() as ft key ft.key,
                                Button {
                                    style: chip_btn {
                                        background: self.filter_chip_bg(ft.active),
                                        border: self.filter_chip_border(ft.active),
                                    },
                                    click => self.select_filter_tag(ft.idx),
                                    Rich {
                                        ..,
                                        style: mono_dim { font_size: self.font_small() },
                                        runs: self.filter_chip_runs(ft),
                                        flow: Flow::Unbroken,
                                    }
                                }
                            }
                        }
                        Column {
                            show: self.visible_tickets_empty(),
                            style: empty_list_box { height: self.list_max_height() },
                            Text {
                                style: mono_wrap { font_size: self.font_body(), colour: self.ink(Ink::Dim) },
                                "No tickets match this filter — switch to + New to file one."
                            }
                        }
                        Scroll { ..,
                            show: self.has_visible_tickets(),
                            style: list_scroll { height: self.list_max_height() },
                            items: self.visible_tickets() as row key row.id,
                            Button {
                                style: list_row_card {
                                    background: self.row_bg(row.selected),
                                    border: self.row_border(row.selected),
                                },
                                click => self.select_ticket(row.id),
                                Column { style: row_body_col,
                                    Row { style: row_between,
                                        Row { style: row_bar,
                                            Text {
                                                style: mono_accent { font_size: self.font_small(), colour: self.ink(Ink::Lichen) },
                                                "#{row.id}"
                                            }
                                            Row { style: row_bar, items: row.tags as tag key tag.key,
                                                Row {
                                                    style: row_tag_pill {
                                                        background: self.surface(Surface::Deepest),
                                                        border: self.active_border(),
                                                    },
                                                    Rich {
                                                        ..,
                                                        style: mono_dim { font_size: self.font_small() },
                                                        runs: self.row_tag_runs(tag),
                                                        flow: Flow::Unbroken,
                                                    }
                                                }
                                            }
                                            Text {
                                                style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Dim) },
                                                "({row.status_tag})"
                                            }
                                        }
                                        Text {
                                            style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Dim) },
                                            "{row.meta}"
                                        }
                                    }
                                    Text {
                                        style: mono_wrap { font_size: self.font_body(), colour: self.ink(Ink::Text) },
                                        "{row.body}"
                                    }
                                    Text {
                                        show: row.has_reply_preview,
                                        style: mono_wrap { font_size: self.font_small(), colour: self.ink(Ink::Lichen) },
                                        "{row.reply_preview}"
                                    }
                                }
                            }
                        }
                    }

                    // Tab 3: Live Console Logs (steady height even when empty)
                    Column { show: self.in_logs(), style: row_between { gap: gap(0.0, 6.0) },
                        Column {
                            show: self.recent_logs_empty(),
                            style: empty_list_box { height: self.list_max_height() },
                            Text {
                                style: mono_wrap { font_size: self.font_body(), colour: self.ink(Ink::Dim) },
                                "No recent warnings or errors in engine logs."
                            }
                        }
                        Scroll { ..,
                            show: self.has_recent_logs(),
                            style: list_scroll { height: self.list_max_height() },
                            items: self.log_items() as entry key entry.idx,
                            Row {
                                style: list_row_card {
                                    background: self.surface(Surface::Inset),
                                    border: self.log_row_border(entry.is_error),
                                },
                                Column { style: log_text_col,
                                    Text {
                                        style: mono_dim {
                                            font_size: self.font_small(),
                                            colour: self.log_badge_ink(entry.is_error),
                                        },
                                        "{entry.badge} · {entry.actor}"
                                    }
                                    Text {
                                        style: mono_wrap { font_size: self.font_small(), colour: self.ink(Ink::Text) },
                                        "{entry.text}"
                                    }
                                }
                                Row { style: row_bar,
                                    Button {
                                        style: btn { background: self.log_attach_btn_bg(entry.attached), border: self.divider_border() },
                                        click => self.attach_log(entry.idx),
                                        Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Attach" }
                                    }
                                    Button {
                                        style: btn { background: self.active_bg(), border: self.active_border() },
                                        click => self.ticket_from_log(entry.idx),
                                        Rich { .., style: mono { font_size: self.font_small() }, runs: self.plus_ticket_runs(), flow: Flow::Unbroken }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Full-screen Magnified Preview Lightbox (explicit pixel dims from viewport so FitPicture never collapses)
        Column {
            show: self.shows_lightbox(),
            style: lightbox_overlay { background: self.lightbox_bg() },
            Row { style: lightbox_bar { width: self.lightbox_width() },
                Text {
                    style: mono_accent { font_size: self.font_body(), colour: self.ink(Ink::Lichen) },
                    "{self.selected_header()}"
                }
                Button {
                    style: btn { background: self.surface(Surface::Sheet), border: self.active_border() },
                    click => self.close_lightbox(),
                    Rich { .., style: mono { font_size: self.font_body() }, runs: self.close_lightbox_runs(), flow: Flow::Unbroken }
                }
            }
            Column {
                style: lightbox_frame {
                    width: self.lightbox_width(),
                    height: self.lightbox_height(),
                    background: self.surface(Surface::Deepest),
                    border: self.active_border(),
                },
                FitPicture {
                    style: preview_picture {
                        width: self.lightbox_img_width(),
                        height: self.lightbox_img_height(),
                    },
                    pixels: self.selected_picture(),
                }
            }
        }
    }
}

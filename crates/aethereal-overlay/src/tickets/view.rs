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
use super::{BarTab, DrawTool, PaintCanvas, TicketBar, TicketsFilter};
use crate::colour::{Ink, Surface};
use crate::widgets::Grip;
use aethereal_render::text::Colour;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::Rich;

/// How opaque the grip's handle bar is drawn, matching `Overlay`'s console grip.
const HANDLE_OPACITY: f32 = 0.35;

aethereal_ui::view! { TicketBar, ui,
    Stack { style: whole,
        Picture { show: self.has_frozen_frame(), style: whole, pixels: self.frozen_picture(), fit: PictureFit::ScaleDown }
        PaintCanvas {
            style: whole,
            active: self.can_draw(),
            strokes: self.strokes,
            preview: self.preview,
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
                                fit: PictureFit::ScaleDown,
                            }
                            Text {
                                show: !self.has_selected_picture(),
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
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Magnify" }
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
                                    Text { style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Lichen) }, "{pill.label} ×" }
                                }
                            }
                            Button {
                                show: !self.edit_tag_input_open,
                                style: chip_add_btn { background: self.surface(Surface::Deepest), border: self.divider_border() },
                                click => self.toggle_edit_tag_input(),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Lichen) }, "+" }
                            }
                            Row {
                                show: self.edit_tag_input_open,
                                style: chip_input_pill { background: self.surface(Surface::Inset), border: self.active_border() },
                                Row { style: chip_input_field,
                                    TextInput {
                                        style: mono_input { font_size: self.font_small(), colour: self.ink(Ink::Input) },
                                        text: self.edit_tag_draft,
                                        most_lines: 1,
                                        enter: Enter::Submits,
                                        change => self.on_edit_tag_draft(),
                                        submit => self.submit_edit_tag(),
                                    }
                                }
                                Button {
                                    style: chip_inner_btn { background: Colour::CLEAR },
                                    click => self.add_edit_tag(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Lichen) }, "Add" }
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
                                text: self.edit_body,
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
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Lichen) }, "Save Changes" }
                                }
                                Button {
                                    style: btn { background: self.idle_bg(), border: self.divider_border() },
                                    click => self.toggle_selected_resolved(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "{self.selected_resolve_label()}" }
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
                                    text: self.reply_draft,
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
                show: !self.expanded,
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
                    show: self.tab != BarTab::New,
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
                                click => self.show_tab(BarTab::New),
                                Text { style: mono { font_size: self.font_body(), colour: self.new_tab_ink() }, "+ New" }
                            }
                            Button {
                                style: btn { background: self.tickets_tab_bg(), border: self.tickets_tab_border() },
                                click => self.show_tab(BarTab::Tickets),
                                Text { style: mono { font_size: self.font_body(), colour: self.tickets_tab_ink() }, "{self.tickets_tab_label()}" }
                            }
                            Button {
                                style: btn { background: self.logs_tab_bg(), border: self.logs_tab_border() },
                                click => self.show_logs(),
                                Text { style: mono { font_size: self.font_body(), colour: self.logs_tab_ink() }, "{self.logs_tab_label()}" }
                            }
                            Row { show: self.tab == BarTab::Tickets, style: sep_v { background: self.ink(Ink::Divider) } }
                            Button {
                                show: self.tab == BarTab::Tickets,
                                style: btn { background: self.filter_open_bg(), border: self.divider_border() },
                                click => self.set_filter(TicketsFilter::Open),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Open" }
                            }
                            Button {
                                show: self.tab == BarTab::Tickets,
                                style: btn { background: self.filter_replied_bg(), border: self.filter_replied_border() },
                                click => self.set_filter(TicketsFilter::Replied),
                                Text { style: mono { font_size: self.font_small(), colour: self.filter_replied_ink() }, "{self.filter_replied_label()}" }
                            }
                            Button {
                                show: self.tab == BarTab::Tickets,
                                style: btn { background: self.filter_all_bg(), border: self.divider_border() },
                                click => self.set_filter(TicketsFilter::All),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "All" }
                            }
                            Row { show: self.tab == BarTab::Logs, style: sep_v { background: self.ink(Ink::Divider) } }
                            Button {
                                show: self.tab == BarTab::Logs,
                                style: btn { background: self.idle_bg(), border: self.divider_border() },
                                click => self.refresh_logs(),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Refresh" }
                            }
                        }
                        Row { style: row_bar,
                            Button {
                                style: btn { background: self.idle_bg(), border: self.divider_border() },
                                click => self.step_scale(-0.25),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "A-" }
                            }
                            Text {
                                style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Dim) },
                                "{self.scale_label()}"
                            }
                            Button {
                                style: btn { background: self.idle_bg(), border: self.divider_border() },
                                click => self.step_scale(0.25),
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
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "{self.dock_label()}" }
                            }
                            Row { style: sep_v { background: self.ink(Ink::Divider) } }
                            Button {
                                style: btn { background: self.idle_bg(), border: self.divider_border() },
                                click => self.snap_ui(),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Snap UI" }
                            }
                            Button {
                                style: btn { background: self.pause_bg(), border: self.pause_border() },
                                click => self.toggle_pause(),
                                Text { style: mono { font_size: self.font_small(), colour: self.pause_ink() }, "{self.pause_label()}" }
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
                    Column { show: self.tab == BarTab::New, style: row_between { gap: gap(0.0, 8.0) },
                        // Primary Ticket Input (aligned left & right with color-keyed rows below; expands up to 8 lines)
                        Row { style: row_bar { width: Length::Share(1.0) },
                            Row { style: label_col { width: self.label_col_width() },
                                Text { style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "Ticket:" }
                            }
                            Row { style: input_note_box { background: self.surface(Surface::Inset), border: self.divider_border() },
                                TextInput {
                                    style: mono_input { font_size: self.font_body(), colour: self.ink(Ink::Input) },
                                    text: self.body,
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
                                    Text { style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Lichen) }, "{pill.label} ×" }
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
                                        Text { style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "+ {chip.label}" }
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
                                show: !self.tag_input_open,
                                style: chip_add_btn { background: self.surface(Surface::Deepest), border: self.divider_border() },
                                click => self.toggle_tag_input(),
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Lichen) }, "+" }
                            }
                            Row {
                                show: self.tag_input_open,
                                style: chip_input_pill { background: self.surface(Surface::Inset), border: self.active_border() },
                                Row { style: chip_input_field,
                                    TextInput {
                                        style: mono_input { font_size: self.font_small(), colour: self.ink(Ink::Input) },
                                        text: self.tag_draft,
                                        most_lines: 1,
                                        enter: Enter::Submits,
                                        change => self.edit_tag_draft(),
                                        submit => self.submit_draft_tag(),
                                    }
                                }
                                Button {
                                    style: chip_inner_btn { background: Colour::CLEAR },
                                    click => self.add_draft_tag(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Lichen) }, "Add" }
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
                                Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "Clear Logs" }
                            }
                        }

                        Row { style: sep_h_spaced { background: self.ink(Ink::Divider) } }

                        // Attachments + Create action footer
                        Row { style: row_between,
                            Row { style: row_bar,
                                Button {
                                    style: btn { background: self.paint_toggle_bg(), border: self.paint_toggle_border() },
                                    click => self.toggle_paint_strip(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.paint_toggle_ink() }, "{self.paint_toggle_label()}" }
                                }
                                Button {
                                    show: self.can_toggle_screenshot(),
                                    style: btn { background: self.shot_toggle_bg(), border: self.divider_border() },
                                    click => self.toggle_include_screenshot(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.shot_toggle_ink() }, "{self.shot_toggle_label()}" }
                                }
                                Text { show: self.forces_screenshot(), style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Lichen) }, "Shot + Paint" }
                                Button {
                                    style: btn { background: self.logs_attach_bg(), border: self.logs_attach_border() },
                                    click => self.show_logs(),
                                    Text { style: mono { font_size: self.font_small(), colour: self.logs_attach_ink() }, "{self.logs_attach_label()}" }
                                }
                            }
                            Row { style: row_bar,
                                Text { show: self.paused, style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Mark) }, "Frozen 1:1" }
                                Button {
                                    style: save_btn { background: self.active_bg(), border: self.active_border() },
                                    click => self.create_ticket(),
                                    Text { style: mono { font_size: self.font_body(), colour: self.ink(Ink::Lichen) }, "Create Ticket" }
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
                                    click => self.pick_tool(DrawTool::Navigate),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Nav" }
                                }
                                Button {
                                    style: btn { background: self.brush_bg(), border: self.brush_border() },
                                    click => self.pick_tool(DrawTool::Brush),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Pen" }
                                }
                                Button {
                                    style: btn { background: self.box_bg(), border: self.box_border() },
                                    click => self.pick_tool(DrawTool::Box),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "Box" }
                                }
                                Button {
                                    style: btn { background: self.arrow_bg(), border: self.arrow_border() },
                                    click => self.pick_tool(DrawTool::Arrow),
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
                                    click => self.pick_size(0),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "S" }
                                }
                                Button {
                                    style: btn { background: self.size_m_bg(), border: self.divider_border() },
                                    click => self.pick_size(1),
                                    Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Text) }, "M" }
                                }
                                Button {
                                    style: btn { background: self.size_l_bg(), border: self.divider_border() },
                                    click => self.pick_size(2),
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
                    Column { show: self.tab == BarTab::Tickets, style: row_between { gap: gap(0.0, 6.0) },
                        Row { show: self.has_filter_tags(), style: row_wrap { width: Length::Share(1.0) },
                            Text { style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Dim) }, "Filter:" }
                            Button {
                                style: chip_btn {
                                    background: self.filter_all_tags_bg(),
                                    border: self.filter_all_tags_border(),
                                },
                                click => self.clear_filter_tag(),
                                Text { style: mono_dim { font_size: self.font_small(), colour: self.all_tags_ink() }, "All Tags" }
                            }
                            Row { style: row_wrap, items: self.filter_tag_chips() as ft key ft.key,
                                Button {
                                    style: chip_btn {
                                        background: self.filter_chip_bg(ft.active),
                                        border: self.filter_chip_border(ft.active),
                                    },
                                    click => self.select_filter_tag(ft.idx),
                                    Text { style: mono_dim { font_size: self.font_small(), colour: self.filter_chip_ink(ft.active) }, "{ft.label}" }
                                }
                            }
                        }
                        Column {
                            show: !self.has_visible_tickets(),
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
                                                    Text { style: mono_dim { font_size: self.font_small(), colour: self.ink(Ink::Lichen) }, "{tag.label}" }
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
                    Column { show: self.tab == BarTab::Logs, style: row_between { gap: gap(0.0, 6.0) },
                        Column {
                            show: !self.has_recent_logs(),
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
                                        Text { style: mono { font_size: self.font_small(), colour: self.ink(Ink::Lichen) }, "+ Ticket" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Full-screen Magnified Preview Lightbox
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
                    Text { style: mono { font_size: self.font_body(), colour: self.ink(Ink::Text) }, "Close (Esc)" }
                }
            }
            Column {
                style: lightbox_frame {
                    width: self.lightbox_width(),
                    height: self.lightbox_height(),
                    background: self.surface(Surface::Deepest),
                    border: self.active_border(),
                },
                Picture {
                    style: preview_picture {
                        width: self.lightbox_img_width(),
                        height: self.lightbox_img_height(),
                    },
                    pixels: self.selected_picture(),
                    fit: PictureFit::Contain,
                }
            }
        }
    }
}

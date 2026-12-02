//! Declarative UI tree for [`TicketBar`].

use super::events::__TicketBarEventArgs;
use super::styles::{
    collapsed_pill, color_dot, color_notes_col, comments_box, dock_anchor, empty_list_box, gap, label_col,
    lightbox_bar, lightbox_frame, lightbox_overlay, list_row_card, list_scroll, log_text_col, mono, mono_accent,
    mono_small, mono_wrap, mono_wrap_small, paint_strip, preview_card, preview_image_btn, preview_img_col,
    preview_picture, preview_shell, preview_side, row_bar, row_between, row_body_col, row_wrap, swatch, tray_body,
    tray_shell, whole,
};
use super::{BarTab, DrawTool, PaintCanvas, TicketBar, TicketsFilter};
use crate::colour::{Ink, Surface};
use crate::widgets::{
    ChipButton, ChromeButton, ChromeTab, GripBar, InlineTagInput, InputBox, PrimaryButton, RuleH, RuleV, TagBadge,
    TagChip, Tone, chrome_full_width, chrome_rule_h_spaced,
};
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::Rich;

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
            },
            // Ticket Detail & Preview Popout Card (resizable via top GripBar)
            Column {
                show: self.shows_preview(),
                style: preview_shell {
                    width: self.preview_width(),
                    background: self.surface(Surface::Sheet),
                    border: self.active_border(),
                },
                GripBar { palette: self.palette, change => self.resize_preview() }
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
                                style: mono_small { colour: self.ink(Ink::Dim) },
                                "{self.preview_placeholder()}"
                            }
                        }
                        Text {
                            show: self.has_selected_picture(),
                            style: mono_small { colour: self.ink(Ink::Dim) },
                            "Click image to magnify"
                        }
                    }
                    Column { style: preview_side { width: self.preview_side_width() },
                        Row { style: row_between,
                            Text {
                                style: mono_accent { font_size: 13.0, colour: self.ink(Ink::Lichen) },
                                "{self.selected_header()}"
                            }
                            Row { style: row_bar,
                                ChromeButton {
                                    show: self.has_selected_picture(),
                                    palette: self.palette,
                                    tone: Tone::Neutral,
                                    click => self.open_lightbox(),
                                    "Magnify"
                                }
                                ChromeButton { palette: self.palette, tone: Tone::Neutral, click => self.close_preview(), "Close" }
                            }
                        }

                        // Removable Tag Pills + inline (+) chip on Ticket Detail
                        Row { style: row_wrap { width: Length::Share(1.0) },
                            Text { style: mono_small { colour: self.ink(Ink::Dim) }, "Tags:" }
                            Row { style: row_wrap, items: self.edit_tag_pills() as pill key pill.key,
                                ChipButton { palette: self.palette, tone: Tone::Active, click => self.remove_edit_tag(pill.idx), "{pill.label} ×" }
                            }
                            ChipButton {
                                show: !self.edit_tag_input_open,
                                palette: self.palette,
                                tone: Tone::ChipAccent,
                                click => self.toggle_edit_tag_input(),
                                "+"
                            }
                            InlineTagInput {
                                show: self.edit_tag_input_open,
                                palette: self.palette,
                                value: self.edit_tag_draft,
                                change => |text| self.edit_tag_draft = text,
                                submit => self.add_edit_tag(),
                                add => self.add_edit_tag(),
                                cancel => self.toggle_edit_tag_input(),
                            }
                        }

                        InputBox {
                            style: chrome_full_width,
                            palette: self.palette,
                            text: self.edit_body,
                            most_lines: 8,
                            enter: Enter::Submits,
                            change => |text| self.edit_body = text,
                            submit => self.apply_update(),
                        }
                        Text {
                            show: self.selected_has_logs(),
                            style: mono_small { colour: self.ink(Ink::Mark) },
                            "{self.selected_logs_summary()}"
                        }
                        Row { style: row_between,
                            Row { style: row_bar,
                                ChromeButton { palette: self.palette, tone: Tone::Active, click => self.apply_update(), "Save Changes" }
                                ChromeButton { palette: self.palette, tone: Tone::Neutral, click => self.toggle_selected_resolved(), "{self.selected_resolve_label()}" }
                            }
                            ChromeButton { palette: self.palette, tone: Tone::Danger, click => self.delete_selected(), "Delete" }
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
                                Text { style: mono_accent { colour: self.ink(Ink::Label) }, "{c.author}:" }
                                Text { style: mono_wrap_small { colour: self.ink(Ink::Text) }, "{c.body}" }
                            }
                        }
                        Row { style: row_bar { width: Length::Share(1.0) },
                            InputBox {
                                palette: self.palette,
                                text: self.reply_draft,
                                most_lines: 1,
                                enter: Enter::Submits,
                                change => |text| self.reply_draft = text,
                                submit => self.send_reply(),
                            }
                            ChromeButton { palette: self.palette, tone: Tone::Neutral, click => self.send_reply(), "Reply" }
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
                Rich { .., style: mono, runs: self.collapsed_runs(), flow: Flow::Unbroken }
            }

            // Expanded Ticket Bar (resizable via top GripBar + scale/width/dock controls)
            Column {
                show: self.expanded,
                style: tray_shell {
                    width: self.tray_width(),
                    background: self.surface(Surface::Sheet),
                    border: self.divider_border(),
                },
                GripBar { show: self.tab != BarTab::New, palette: self.palette, change => self.resize_tray() }
                Column { style: tray_body,
                    Row { style: row_between,
                        Row { style: row_bar,
                            ChromeTab { palette: self.palette, tone: self.tab_tone(BarTab::New), click => self.show_tab(BarTab::New), "+ New" }
                            ChromeTab { palette: self.palette, tone: self.tab_tone(BarTab::Tickets), click => self.show_tab(BarTab::Tickets), "{self.tickets_tab_label()}" }
                            ChromeTab { palette: self.palette, tone: self.tab_tone(BarTab::Logs), click => self.show_logs(), "{self.logs_tab_label()}" }
                            RuleV { show: self.tab == BarTab::Tickets, palette: self.palette }
                            ChromeButton {
                                show: self.tab == BarTab::Tickets,
                                palette: self.palette,
                                tone: self.filter_tone(TicketsFilter::Open),
                                click => || self.filter = TicketsFilter::Open,
                                "Open"
                            }
                            ChromeButton {
                                show: self.tab == BarTab::Tickets,
                                palette: self.palette,
                                tone: self.filter_tone(TicketsFilter::Replied),
                                click => || self.filter = TicketsFilter::Replied,
                                "{self.filter_replied_label()}"
                            }
                            ChromeButton {
                                show: self.tab == BarTab::Tickets,
                                palette: self.palette,
                                tone: self.filter_tone(TicketsFilter::All),
                                click => || self.filter = TicketsFilter::All,
                                "All"
                            }
                            RuleV { show: self.tab == BarTab::Logs, palette: self.palette }
                            ChromeButton {
                                show: self.tab == BarTab::Logs,
                                palette: self.palette,
                                tone: Tone::Neutral,
                                click => self.refresh_logs(),
                                "Refresh"
                            }
                        }
                        Row { style: row_bar,
                            ChromeButton { palette: self.palette, tone: Tone::Muted, click => self.step_scale(-0.25), "A-" }
                            Text { style: mono_small { colour: self.ink(Ink::Dim) }, "{self.scale_label()}" }
                            ChromeButton { palette: self.palette, tone: Tone::Muted, click => self.step_scale(0.25), "A+" }
                            ChromeButton { palette: self.palette, tone: Tone::raised_if(self.wide), click => || self.wide = !self.wide, "Wide" }
                            ChromeButton { palette: self.palette, tone: Tone::raised_if(self.dock_top), click => || self.dock_top = !self.dock_top, if self.dock_top { "Bottom" } else { "Top" } }
                            RuleV { palette: self.palette }
                            ChromeButton { palette: self.palette, tone: Tone::Neutral, click => self.snap_ui(), "Snap UI" }
                            ChromeButton { palette: self.palette, tone: Tone::when(self.paused, Tone::Mark, Tone::Neutral), click => self.toggle_pause(), if self.paused { "Unfreeze" } else { "Freeze" } }
                            RuleV { palette: self.palette }
                            ChromeTab { palette: self.palette, tone: Tone::Raised, click => self.collapse(), "_" }
                        }
                    }

                    RuleH { palette: self.palette }

                    // Tab 1: + New Ticket
                    Column { show: self.tab == BarTab::New, style: row_between { gap: gap(0.0, 8.0) },
                        // Primary Ticket Input
                        Row { style: row_bar { width: Length::Share(1.0) },
                            Row { style: label_col,
                                Text { style: mono_small { colour: self.ink(Ink::Dim) }, "Ticket:" }
                            }
                            InputBox {
                                palette: self.palette,
                                text: self.body,
                                most_lines: 8,
                                enter: Enter::Submits,
                                change => |text| { self.body = text; self.toast.clear(); },
                                submit => self.create_ticket(),
                            }
                        }

                        // Color-keyed annotation inputs
                        Column { show: self.has_multi_color_strokes(), style: color_notes_col, items: self.active_color_notes() as cn key cn.idx,
                            Row { style: row_bar { width: Length::Share(1.0) },
                                Row { style: label_col,
                                    Row { style: color_dot { background: cn.colour } }
                                    Text { style: mono_small { colour: self.ink(Ink::Text) }, "{cn.name}:" }
                                }
                                InputBox {
                                    palette: self.palette,
                                    text: cn.text,
                                    most_lines: 1,
                                    enter: Enter::Submits,
                                    change => self.edit_color_note(cn.idx),
                                    submit => self.create_ticket(),
                                }
                            }
                        }

                        // Tags row (active removable pills + unified reusable chips + inline (+) chip at end)
                        Row { style: row_wrap { width: Length::Share(1.0) },
                            Row { style: label_col,
                                Text { style: mono_small { colour: self.ink(Ink::Dim) }, "Tags:" }
                            }
                            Row { style: row_wrap, items: self.active_tag_pills() as pill key pill.key,
                                ChipButton { palette: self.palette, tone: Tone::Active, click => self.remove_draft_tag(pill.idx), "{pill.label} ×" }
                            }
                            Row { style: row_wrap, items: self.unselected_label_chips() as chip key chip.key,
                                TagChip {
                                    palette: self.palette,
                                    label: chip.label,
                                    removable: chip.custom,
                                    select => self.add_chip_tag(chip.idx),
                                    remove => self.forget_custom_tag(chip.idx),
                                }
                            }
                            ChipButton {
                                show: !self.tag_input_open,
                                palette: self.palette,
                                tone: Tone::ChipAccent,
                                click => self.toggle_tag_input(),
                                "+"
                            }
                            InlineTagInput {
                                show: self.tag_input_open,
                                palette: self.palette,
                                value: self.tag_draft,
                                change => |text| self.tag_draft = text,
                                submit => self.add_draft_tag(),
                                add => self.add_draft_tag(),
                                cancel => self.toggle_tag_input(),
                            }
                        }

                        // Attached logs summary strip
                        Row { show: !self.attached_logs.is_empty(), style: row_between,
                            Text {
                                style: mono_small { colour: self.ink(Ink::Mark) },
                                "{self.attached_logs_summary()}"
                            }
                            ChromeButton { palette: self.palette, tone: Tone::Muted, click => || self.attached_logs.clear(), "Clear Logs" }
                        }

                        RuleH { style: chrome_rule_h_spaced, palette: self.palette }

                        // Attachments + Create action footer
                        Row { style: row_between,
                            Row { style: row_bar,
                                ChromeButton { palette: self.palette, tone: Tone::active_if(self.shows_paint_strip()), click => self.toggle_paint_strip(), "{self.paint_toggle_label()}" }
                                ChromeButton {
                                    show: self.can_toggle_screenshot(),
                                    palette: self.palette,
                                    tone: Tone::when(self.include_screenshot, Tone::Active, Tone::Muted),
                                    click => || self.include_screenshot = !self.include_screenshot,
                                    if self.include_screenshot { "+ Screen" } else { "Text Only" }
                                }
                                Text { show: self.forces_screenshot(), style: mono_small { colour: self.ink(Ink::Lichen) }, "Shot + Paint" }
                                ChromeButton { palette: self.palette, tone: self.logs_attach_tone(), click => self.show_logs(), "{self.logs_attach_label()}" }
                            }
                            Row { style: row_bar,
                                Text { show: self.paused, style: mono_small { colour: self.ink(Ink::Mark) }, "Frozen 1:1" }
                                PrimaryButton { palette: self.palette, tone: Tone::Active, click => self.create_ticket(), "Create Ticket" }
                            }
                        }

                        // Collapsible Paint Strip
                        Row {
                            show: self.shows_paint_strip(),
                            style: paint_strip {
                                background: self.surface(Surface::Deepest),
                                border: self.divider_border(),
                            },
                            Row { style: row_bar,
                                ChromeButton { palette: self.palette, tone: Tone::selected_if(self.tool == DrawTool::Navigate), click => self.pick_tool(DrawTool::Navigate), "Nav" }
                                ChromeButton { palette: self.palette, tone: Tone::selected_if(self.tool == DrawTool::Brush), click => self.pick_tool(DrawTool::Brush), "Pen" }
                                ChromeButton { palette: self.palette, tone: Tone::selected_if(self.tool == DrawTool::Box), click => self.pick_tool(DrawTool::Box), "Box" }
                                ChromeButton { palette: self.palette, tone: Tone::selected_if(self.tool == DrawTool::Arrow), click => self.pick_tool(DrawTool::Arrow), "Arrow" }
                                RuleV { palette: self.palette }
                                Row { style: row_bar, items: self.swatches() as sw key sw.idx,
                                    Button {
                                        style: swatch { background: sw.colour, border: sw.border },
                                        click => self.pick_colour(sw.idx)
                                    }
                                }
                                RuleV { palette: self.palette }
                                ChromeButton { palette: self.palette, tone: Tone::raised_if(self.size_idx == 0), click => || self.size_idx = 0, "S" }
                                ChromeButton { palette: self.palette, tone: Tone::raised_if(self.size_idx == 1), click => || self.size_idx = 1, "M" }
                                ChromeButton { palette: self.palette, tone: Tone::raised_if(self.size_idx == 2), click => || self.size_idx = 2, "L" }
                            }
                            Row { style: row_bar,
                                ChromeButton { palette: self.palette, tone: Tone::Neutral, click => self.undo(), "Undo" }
                                ChromeButton { palette: self.palette, tone: Tone::Neutral, click => self.redo(), "Redo" }
                                ChromeButton { palette: self.palette, tone: Tone::Muted, click => self.clear(), "Clear" }
                            }
                        }

                        Text {
                            show: !self.toast.is_empty(),
                            style: mono_accent { colour: self.ink(Ink::Dim) },
                            "{self.toast}"
                        }
                    }

                    // Tab 2: Tickets List
                    Column { show: self.tab == BarTab::Tickets, style: row_between { gap: gap(0.0, 6.0) },
                        Row { show: self.has_filter_tags(), style: row_wrap { width: Length::Share(1.0) },
                            Text { style: mono_small { colour: self.ink(Ink::Dim) }, "Filter:" }
                            ChipButton { palette: self.palette, tone: Tone::chip_if(self.filter_tag.is_empty()), click => || self.filter_tag.clear(), "All Tags" }
                            Row { style: row_wrap, items: self.filter_tag_chips() as ft key ft.key,
                                ChipButton { palette: self.palette, tone: Tone::chip_if(ft.active), click => self.select_filter_tag(ft.idx), "{ft.label}" }
                            }
                        }
                        Column {
                            show: !self.has_visible_tickets(),
                            style: empty_list_box { height: self.list_max_height() },
                            Text {
                                style: mono_wrap { colour: self.ink(Ink::Dim) },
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
                                            Text { style: mono_accent { colour: self.ink(Ink::Lichen) }, "#{row.id}" }
                                            Row { style: row_bar, items: row.tags as tag key tag.key,
                                                TagBadge { palette: self.palette, "{tag.label}" }
                                            }
                                            Text { style: mono_small { colour: self.ink(Ink::Dim) }, "({row.status_tag})" }
                                        }
                                        Text { style: mono_small { colour: self.ink(Ink::Dim) }, "{row.meta}" }
                                    }
                                    Text { style: mono_wrap { colour: self.ink(Ink::Text) }, "{row.body}" }
                                    Text {
                                        show: row.has_reply_preview,
                                        style: mono_wrap_small { colour: self.ink(Ink::Lichen) },
                                        "{row.reply_preview}"
                                    }
                                }
                            }
                        }
                    }

                    // Tab 3: Live Console Logs
                    Column { show: self.tab == BarTab::Logs, style: row_between { gap: gap(0.0, 6.0) },
                        Column {
                            show: self.recent_logs.is_empty(),
                            style: empty_list_box { height: self.list_max_height() },
                            Text {
                                style: mono_wrap { colour: self.ink(Ink::Dim) },
                                "No recent warnings or errors in engine logs."
                            }
                        }
                        Scroll { ..,
                            show: !self.recent_logs.is_empty(),
                            style: list_scroll { height: self.list_max_height() },
                            items: self.log_items() as entry key entry.idx,
                            Row {
                                style: list_row_card {
                                    background: self.surface(Surface::Inset),
                                    border: self.log_row_border(entry.is_error),
                                },
                                Column { style: log_text_col,
                                    Text {
                                        style: mono_small { colour: self.log_badge_ink(entry.is_error) },
                                        "{entry.badge} · {entry.actor}"
                                    }
                                    Text { style: mono_wrap_small { colour: self.ink(Ink::Text) }, "{entry.text}" }
                                }
                                Row { style: row_bar,
                                    ChromeButton { palette: self.palette, tone: Tone::raised_if(entry.attached), click => self.attach_log(entry.idx), "Attach" }
                                    ChromeButton { palette: self.palette, tone: Tone::Active, click => self.ticket_from_log(entry.idx), "+ Ticket" }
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
                    style: mono_accent { font_size: 13.0, colour: self.ink(Ink::Lichen) },
                    "{self.selected_header()}"
                }
                ChromeTab { palette: self.palette, tone: Tone::Sheet, click => || self.lightbox_open = false, "Close (Esc)" }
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

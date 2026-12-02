//! Declarative UI tree for [`TicketBar`]: the shell around its parts, [`Paint`](super::paint::Paint),
//! [`Composer`](super::composer::Composer), [`DetailCard`](super::detail::DetailCard), and
//! [`LogsTab`](super::logs::LogsTab).

use super::composer::{Composer, ComposerProps};
use super::detail::{DetailCard, DetailCardProps};
use super::events::__TicketBarEventArgs;
use super::logs::{LogsTab, LogsTabProps};
use super::paint::{Paint, PaintProps};
use super::styles::{
    collapsed_pill, dock_anchor, empty_list_box, gap, list_row_card, list_scroll, mono, mono_accent, mono_small,
    mono_wrap, mono_wrap_small, row_bar, row_between, row_body_col, row_wrap, tray_body, tray_shell, whole,
};
use super::{BarTab, PaintCanvas, TicketBar, TicketsFilter};
use crate::colour::{Ink, Surface};
use crate::widgets::{
    ChipButton, ChromeButton, ChromeTab, GripBar, Lightbox, LightboxProps, RuleH, RuleV, TagBadge, Tone,
};
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::Rich;

aethereal_ui::view! { TicketBar, ui,
    Stack { style: whole,
        Picture { show: self.has_frozen_frame(), style: whole, pixels: self.frozen_picture(), fit: PictureFit::ScaleDown }
        PaintCanvas {
            style: whole,
            active: self.can_draw(),
            strokes: self.paint.strokes(),
            preview: self.paint.preview(),
            draw => self.on_draw(),
        }

        Column {
            show: self.shows_chrome(),
            style: dock_anchor {
                justify_content: self.dock_justify(),
            },
            // Ticket Detail & Preview Popout Card (resizable via its top GripBar)
            self.detail?: DetailCard {
                show: self.shows_preview(),
                palette: self.palette,
                ticket: self.detail_ticket(),
                layout: self.detail_layout(),
                out => self.detailed(),
            }

            // Collapsed pill
            Button {
                show: !self.prefs.expanded,
                style: collapsed_pill {
                    background: self.surface(Surface::Sheet),
                    border: self.divider_border(),
                },
                click => self.expand(),
                Rich { .., style: mono, runs: self.collapsed_runs(), flow: Flow::Unbroken }
            }

            // Expanded Ticket Bar (resizable via top GripBar + scale/width/dock controls)
            Column {
                show: self.prefs.expanded,
                style: tray_shell {
                    width: self.tray_width(),
                    background: self.surface(Surface::Sheet),
                    border: self.divider_border(),
                },
                GripBar { show: self.prefs.tab != BarTab::New, palette: self.palette, change => self.resize_tray() }
                Column { style: tray_body,
                    Row { style: row_between,
                        Row { style: row_bar,
                            ChromeTab { palette: self.palette, tone: self.tab_tone(BarTab::New), click => self.show_tab(BarTab::New), "+ New" }
                            ChromeTab { palette: self.palette, tone: self.tab_tone(BarTab::Tickets), click => self.show_tab(BarTab::Tickets), "{self.tickets_tab_label()}" }
                            ChromeTab { palette: self.palette, tone: self.tab_tone(BarTab::Logs), click => self.show_logs(), "{self.logs_tab_label()}" }
                            RuleV { show: self.prefs.tab == BarTab::Tickets, palette: self.palette }
                            ChromeButton {
                                show: self.prefs.tab == BarTab::Tickets,
                                palette: self.palette,
                                tone: self.filter_tone(TicketsFilter::Open),
                                click => || self.filter = TicketsFilter::Open,
                                "Open"
                            }
                            ChromeButton {
                                show: self.prefs.tab == BarTab::Tickets,
                                palette: self.palette,
                                tone: self.filter_tone(TicketsFilter::Replied),
                                click => || self.filter = TicketsFilter::Replied,
                                "{self.filter_replied_label()}"
                            }
                            ChromeButton {
                                show: self.prefs.tab == BarTab::Tickets,
                                palette: self.palette,
                                tone: self.filter_tone(TicketsFilter::All),
                                click => || self.filter = TicketsFilter::All,
                                "All"
                            }
                            RuleV { show: self.prefs.tab == BarTab::Logs, palette: self.palette }
                            ChromeButton {
                                show: self.prefs.tab == BarTab::Logs,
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
                            ChromeButton { palette: self.palette, tone: Tone::raised_if(self.prefs.wide), click => || self.prefs.wide = !self.prefs.wide, "Wide" }
                            ChromeButton { palette: self.palette, tone: Tone::raised_if(self.prefs.dock_top), click => || self.prefs.dock_top = !self.prefs.dock_top, if self.prefs.dock_top { "Bottom" } else { "Top" } }
                            RuleV { palette: self.palette }
                            ChromeButton { palette: self.palette, tone: Tone::Neutral, click => self.snap_ui(), "Snap UI" }
                            ChromeButton { palette: self.palette, tone: Tone::when(self.paint.is_paused(), Tone::Mark, Tone::Neutral), click => self.toggle_pause(), if self.paint.is_paused() { "Unfreeze" } else { "Freeze" } }
                            RuleV { palette: self.palette }
                            ChromeTab { palette: self.palette, tone: Tone::Raised, click => self.collapse(), "_" }
                        }
                    }

                    RuleH { palette: self.palette }

                    // Tab 1: + New Ticket
                    Column { show: self.prefs.tab == BarTab::New, style: row_between { gap: gap(0.0, 8.0) },
                        self.composer: Composer {
                            palette: self.palette,
                            noted: self.paint.noted_colours(),
                            painting: self.paint.shows_strip(),
                            paint_label: self.paint.toggle_label(),
                            forced_shot: self.forces_screenshot(),
                            frozen: self.paint.is_paused(),
                            logs: self.logs.len(),
                            out => self.composed(),
                        }
                        self.paint: Paint { show: self.paint.shows_strip(), palette: self.palette, out => self.painted() }
                        Text { show: !self.toast.is_empty(), style: mono_accent { colour: self.ink(Ink::Dim) }, "{self.toast}" }
                    }

                    // Tab 2: Tickets List
                    Column { show: self.prefs.tab == BarTab::Tickets, style: row_between { gap: gap(0.0, 6.0) },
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
                    self.logs: LogsTab {
                        show: self.prefs.tab == BarTab::Logs,
                        palette: self.palette,
                        height: self.list_max_height(),
                        attached: self.composer.attached_logs(),
                        out => self.logged(),
                    }
                }
            }
        }

        // Full-screen Magnified Preview Lightbox
        self.lightbox: Lightbox {
            show: self.lightbox.is_open(),
            palette: self.palette,
            title: self.selected_header(),
            picture: self.selected_picture(),
            viewport: self.ui.logical_size(),
        }
    }
}

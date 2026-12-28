//! Full-stage code review diff, Domain Review Cards (visual comparisons + Lightbox zoom, metric deltas,
//! collapsible `CritiqueCard` verdicts, audio A/B controls), Sabi cost/attention cards, and live-preview action bar.

use crate::Desk;
use crate::styles::{
    STAGE_LENS_STRIP_HEIGHT_PIXELS, SabiTone, WorkbenchTheme, chrome, horizontal_rim, merge_status_dot,
    patch_diff_add_text, patch_diff_del_text, queue_card_top_row, queue_filter_meta, queue_list, review_audio_btn,
    review_audio_btn_text, review_audio_strip, review_badge, review_badge_text, review_critique_body,
    review_critique_finding, review_critique_list, review_diff_card, review_diff_gutter, review_diff_header,
    review_diff_line, review_diff_pin_btn, review_diff_pin_spacer, review_diff_pin_text, review_diff_text,
    review_discard_btn, review_discard_text, review_domain_card, review_domain_card_body, review_domain_card_header,
    review_domain_list, review_domain_note, review_domain_sublabel, review_file_header_btn, review_file_header_text,
    review_header, review_header_stack, review_header_title_row, review_load_diff_btn, review_load_diff_btn_text,
    review_load_diff_row, review_md_card, review_merge_btn, review_merge_text, review_metric_name, review_metric_pill,
    review_metric_strip, review_metric_value, review_sabi_bar, review_sabi_bounds, review_sabi_cadence_text,
    review_sabi_card, review_sabi_card_header, review_sabi_cert, review_sabi_fn_name, review_sabi_list,
    review_sabi_note, review_sabi_override_btn, review_sabi_override_callout, review_sabi_override_text,
    review_sabi_pill, review_sabi_pill_text, review_sabi_row, review_sabi_row_top, review_sabi_toggle_btn,
    review_sabi_toggle_text, review_scroll_body, review_section_label, review_verdict_btn, review_verdict_row,
    review_verdict_text, review_visual_block, review_visual_frame_btn, review_visual_frame_header,
    review_visual_frames_row, review_visual_list, review_visual_picture, review_visual_placeholder, spacer,
    stage_well_overlay, tool_chevron, xray_headline, xray_mono,
};
use aethereal_lattice::controls::{Disclosure, SegmentedControl};
use aethereal_lattice::icons::Icon;
use aethereal_lattice::styles::{gap, pad};
use aethereal_render::text::Font;
use aethereal_ui::markdown::Markdown;
use aethereal_ui::prelude::*;

aethereal_ui::style! {
    /// Full-width Markdown wrapper preventing fenced code panels from overflowing review cards.
    review_md_body {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        align_items: Alignment::Stretch,
    }
    /// Single-column Grid container for dynamically toggled Sabi Cost and Attention cards inside `review_diff_scroll`.
    review_sabi_grid_list {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        columns: vec![Track::Fraction(1.0)],
        padding: pad(12.0, 12.0, 10.0, 10.0),
        gap: gap(0.0, 8.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
    /// Cohesive action button cluster (`Discard` · `Preview Changes` · `Merge`) that wraps cleanly below title on narrow panes.
    review_header_actions {
        gap: gap(8.0, 6.0),
        align_items: Alignment::Center,
        wrap: true,
        shrink: 0.0,
    }
    /// Contextual `Preview Changes` action button inside `review_header` alongside `Discard` and `Merge`.
    review_preview_btn(theme: WorkbenchTheme, active: bool) {
        height: Length::Pixels(26.0),
        radius: 6.0,
        padding: pad(10.0, 10.0, 0.0, 0.0),
        background: if active { chrome(theme).accent_bg } else { chrome(theme).btn_bg },
        border: Border {
            width: 1.0,
            colour: if active { chrome(theme).accent_border } else { chrome(theme).btn_border },
        },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }
    /// Label inside `review_preview_btn`.
    review_preview_text(theme: WorkbenchTheme, active: bool) {
        font: Font::Sans,
        font_size: 12.0,
        colour: if active { chrome(theme).accent_ink } else { chrome(theme).ink_primary },
        text_flow: Flow::Unbroken,
    }
    /// Slim 38px top-of-stage action bar shown during Live Preview so Back to Diff, Discard, and Merge stay one click away.
    review_preview_bar(theme: WorkbenchTheme, left_pixels: f32, width_pixels: f32) {
        width: Length::Pixels(width_pixels),
        height: Length::Pixels(38.0),
        margin: Edges {
            left: Length::Pixels(left_pixels),
            right: Length::Pixels(0.0),
            top: Length::Pixels(STAGE_LENS_STRIP_HEIGHT_PIXELS),
            bottom: Length::Pixels(0.0),
        },
        align_self: SelfAlign::Own(Alignment::Start),
        justify_self: SelfAlign::Own(Alignment::Start),
        padding: pad(12.0, 12.0, 0.0, 0.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
        background: chrome(theme).header_bg,
        border: Border { width: 1.0, colour: chrome(theme).header_rim },
        shrink: 0.0,
    }
    /// Wrapping patch title inside `review_header` so narrow widths never crowd the action cluster.
    review_header_title_text(theme: WorkbenchTheme) {
        font: Font::Sans,
        font_size: 14.0,
        colour: chrome(theme).ink_primary,
        text_flow: Flow::Wraps,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
    }
    /// Wrapper column around `SegmentedControl` inside `review_sabi_bar`.
    review_surface_mode_slot {
        shrink: 0.0,
        align_items: Alignment::Center,
    }
    /// Wrapper around visual frame inner column inside `review_visual_frame_btn`.
    review_visual_frame_inner {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }
}

aethereal_ui::subview! { ReviewPreviewBar for Desk, ui,
    Row {
        name: review_preview_bar,
        style: review_preview_bar(
            self.theme,
            self.stage_well_left_pixels(),
            self.stage_well_width_pixels(),
        ),
        Column { style: merge_status_dot(self.review_patch_clean(), self.theme) }
        Text { style: review_preview_text(self.theme, true), "Previewing" }
        Text { style: review_header_title_text(self.theme), "{self.review_patch_title()}" }
        Column { style: spacer }
        Button {
            name: review_preview_back_btn,
            style: review_preview_btn(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
            click => self.set_review_mode_diff(),
            Text { style: review_preview_text(self.theme, false), "Back to Diff" }
        }
        Button {
            name: review_preview_discard_btn,
            style: review_discard_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
            click => self.discard_open_review_patch(),
            Text { style: review_discard_text(self.theme), "Discard" }
        }
        Button {
            name: review_preview_merge_btn,
            style: review_merge_btn(self.theme, self.review_patch_clean()),
            click => self.merge_open_review_patch(),
            Text { style: review_merge_text(self.theme, self.review_patch_clean()), "{self.review_merge_action_label()}" }
        }
    }
}

aethereal_ui::subview! { ReviewDomainCards for Desk, ui,
    Column {
        name: review_domain_cards,
        style: review_domain_list,
        items: self.review_domain_card_items() as card key card.id,
        Column { style: review_domain_card(self.theme),
            Row { style: review_domain_card_header(self.theme),
                Column { style: review_sabi_pill(self.theme, card.domain_tone),
                    Text { style: review_sabi_pill_text(self.theme, card.domain_tone), text: card.domain_label }
                }
                Text { style: xray_headline(self.theme), text: card.title }
                Column { style: spacer }
                Text { style: review_domain_sublabel(self.theme), text: card.badge_text }
            }
            Column { style: horizontal_rim(self.deck_rim()) }
            Column { style: review_domain_card_body,
                Text { show: card.has_summary, style: review_domain_note(self.theme), text: card.summary }
                Column {
                    show: card.has_visuals,
                    style: review_visual_list,
                    items: card.comparisons as comp key comp.id,
                    Column { style: review_visual_block(self.theme),
                        Row { style: review_sabi_row_top,
                            Text { style: review_sabi_fn_name(self.theme), text: comp.label }
                            Column { style: spacer }
                            Text { show: comp.has_dimensions, style: review_domain_sublabel(self.theme), text: comp.dimensions }
                        }
                        Text { show: comp.has_diff_note, style: review_domain_note(self.theme), text: comp.diff_note }
                        Row { style: review_visual_frames_row,
                            Button {
                                show: comp.has_before,
                                style: review_visual_frame_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.open_review_visual_lightbox(comp.before_zoom_key),
                                Column { style: review_visual_frame_inner,
                                    Row { style: review_visual_frame_header,
                                        Text { style: review_domain_sublabel(self.theme), "Before" }
                                        Column { style: spacer }
                                        Text { show: comp.before_ready, style: review_domain_sublabel(self.theme), "Zoom" }
                                    }
                                    Picture {
                                        show: comp.before_ready,
                                        style: review_visual_picture,
                                        pixels: comp.before_pixels,
                                        fit: PictureFit::Contain,
                                    }
                                    Column {
                                        show: !comp.before_ready,
                                        style: review_visual_placeholder(self.theme),
                                        Text { style: review_domain_sublabel(self.theme), "Loading preview…" }
                                    }
                                }
                            }
                            Button {
                                style: review_visual_frame_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.open_review_visual_lightbox(comp.after_zoom_key),
                                Column { style: review_visual_frame_inner,
                                    Row { style: review_visual_frame_header,
                                        Text { style: review_domain_sublabel(self.theme), "After" }
                                        Column { style: spacer }
                                        Text { show: comp.after_ready, style: review_domain_sublabel(self.theme), "Zoom" }
                                    }
                                    Picture {
                                        show: comp.after_ready,
                                        style: review_visual_picture,
                                        pixels: comp.after_pixels,
                                        fit: PictureFit::Contain,
                                    }
                                    Column {
                                        show: !comp.after_ready,
                                        style: review_visual_placeholder(self.theme),
                                        Text { style: review_domain_sublabel(self.theme), "Loading preview…" }
                                    }
                                }
                            }
                        }
                    }
                }
                Row {
                    show: card.has_metrics,
                    style: review_metric_strip,
                    items: card.metrics as metric key metric.id,
                    Row { style: review_metric_pill(self.theme),
                        Text { style: review_metric_name(self.theme), text: metric.name }
                        Text { style: review_metric_value(self.theme, metric.tone), text: metric.value_delta }
                        Column { style: review_sabi_pill(self.theme, metric.tone),
                            Text { style: review_sabi_pill_text(self.theme, metric.tone), text: metric.status_label }
                        }
                    }
                }
                Column {
                    show: card.has_critiques,
                    style: review_critique_list,
                    items: card.critiques as critique key critique.id,
                    Column { style: review_sabi_row(self.theme),
                        Disclosure {
                            palette: self.lattice_palette(),
                            label: critique.header,
                            open: critique.open,
                            toggle => self.toggle_review_critique(critique.id),
                            Column { style: review_critique_body,
                                Row { style: review_sabi_row_top,
                                    Column { style: review_sabi_pill(self.theme, critique.verdict_tone),
                                        Text { style: review_sabi_pill_text(self.theme, critique.verdict_tone), text: critique.verdict_label }
                                    }
                                    Text { show: critique.has_score, style: review_sabi_cert(self.theme), text: critique.score_label }
                                }
                                Text { show: critique.has_summary, style: review_domain_note(self.theme), text: critique.summary }
                                Column {
                                    show: critique.has_findings,
                                    style: review_critique_body,
                                    items: critique.findings as finding key finding.id,
                                    Text { style: review_critique_finding(self.theme), text: finding.text }
                                }
                            }
                        }
                    }
                }
                Row {
                    show: card.has_audio,
                    style: review_audio_strip(self.theme),
                    Text { style: review_sabi_fn_name(self.theme), text: card.audio_label }
                    Text { style: review_domain_sublabel(self.theme), text: card.audio_meta }
                    Column { style: spacer }
                    Button {
                        disabled: !card.audio_has_before,
                        style: review_audio_btn(self.theme, card.audio_playing_before) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.play_review_audio_before(card.card_index),
                        Text {
                            style: review_audio_btn_text(self.theme, card.audio_playing_before, !card.audio_has_before),
                            "Play A (Before)"
                        }
                    }
                    Button {
                        style: review_audio_btn(self.theme, card.audio_playing_after) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.play_review_audio_after(card.card_index),
                        Text {
                            style: review_audio_btn_text(self.theme, card.audio_playing_after, false),
                            "Play B (After)"
                        }
                    }
                    Button {
                        disabled: !card.audio_playing_any,
                        style: review_audio_btn(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.stop_review_audio(),
                        Text {
                            style: review_audio_btn_text(self.theme, false, !card.audio_playing_any),
                            "Stop"
                        }
                    }
                }
            }
        }
    }
}

aethereal_ui::subview! { ReviewStage for Desk, ui,
    Column {
        name: review_surface,
        style: stage_well_overlay(
            self.theme,
            self.stage_well_left_pixels(),
            self.stage_well_width_pixels(),
            self.stage_well_overlay_height_pixels(),
        ),
        Row { style: review_header(self.theme),
            Column { style: review_header_stack,
                Row { style: review_header_title_row,
                    Column { style: merge_status_dot(self.review_patch_clean(), self.theme) }
                    Text { style: review_header_title_text(self.theme), "{self.review_patch_title()}" }
                    Column { style: review_badge(self.review_merge_badge_colour()),
                        Text { style: review_badge_text(self.review_merge_badge_colour()), "{self.review_merge_badge_label()}" }
                    }
                }
                Text { style: xray_mono(self.theme), "{self.review_branch_and_files()}" }
            }
            Row { style: review_header_actions,
                Button {
                    name: review_swarm_back_btn,
                    show: self.is_swarm_review_active(),
                    style: review_discard_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                    click => self.back_to_swarm_from_review(),
                    Text { style: review_discard_text(self.theme), "<- Swarm" }
                }
                Button {
                    name: review_swarm_rework_btn,
                    show: self.is_swarm_review_fork_open(),
                    style: review_discard_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                    click => self.rework_open_swarm_review(),
                    Text { style: review_discard_text(self.theme), "{self.swarm_review_rework_label()}" }
                }
                Button {
                    name: review_swarm_approve_btn,
                    show: self.is_swarm_review_fork_open(),
                    style: review_merge_btn(self.theme, true),
                    click => self.approve_open_swarm_review(),
                    Text { style: review_merge_text(self.theme, true), "{self.swarm_review_approve_label()}" }
                }
                Button {
                    name: review_discard_btn,
                    show: self.is_patch_review_active(),
                    style: review_discard_btn(self.theme) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                    click => self.discard_open_review_patch(),
                    Text { style: review_discard_text(self.theme), "Discard" }
                }
                Button {
                    name: review_preview_btn,
                    show: self.is_patch_review_active(),
                    style: review_preview_btn(self.theme, self.is_review_patch_previewing()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                    click => self.toggle_review_preview(),
                    Text {
                        style: review_preview_text(self.theme, self.is_review_patch_previewing()),
                        "{self.review_preview_action_label()}"
                    }
                }
                Button {
                    name: review_merge_btn,
                    show: self.is_patch_review_active(),
                    style: review_merge_btn(self.theme, self.review_patch_clean()),
                    click => self.merge_open_review_patch(),
                    Text { style: review_merge_text(self.theme, self.review_patch_clean()), "{self.review_merge_action_label()}" }
                }
            }
        }
        Column { style: horizontal_rim(self.header_rim()) }
        Row { name: review_sabi_bar, show: self.is_patch_review_active(), style: review_sabi_bar(self.theme),
            Column {
                name: review_surface_mode_switch,
                show: self.review_has_domain_cards(),
                style: review_surface_mode_slot,
                SegmentedControl {
                    ..,
                    palette: self.lattice_palette(),
                    options: self.review_surface_mode_items(),
                    selected: self.review_surface_mode(),
                    choose => self.select_review_surface_mode(),
                }
            }
            Button {
                name: review_sabi_cost_btn,
                style: review_sabi_toggle_btn(self.theme, self.is_review_cost_open()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                click => self.toggle_review_cost_panel(),
                Text {
                    style: review_sabi_toggle_text(self.theme, self.is_review_cost_open(), self.review_cost_tone()),
                    "{self.review_cost_badge_text()}"
                }
            }
            Button {
                name: review_sabi_attention_btn,
                style: review_sabi_toggle_btn(self.theme, self.is_review_attention_open()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                click => self.toggle_review_attention_panel(),
                Text {
                    style: review_sabi_toggle_text(self.theme, self.is_review_attention_open(), self.review_attention_tone()),
                    "{self.review_attention_badge_text()}"
                }
            }
            Button {
                name: review_sabi_override_btn,
                show: self.review_has_overrides(),
                style: review_sabi_override_btn(self.theme),
                click => self.open_review_attention_panel(),
                Text { style: review_sabi_override_text(self.theme), "{self.review_override_badge_text()}" }
            }
            Column {
                show: self.review_phase_visible(),
                style: review_sabi_pill(self.theme, self.review_phase_tone()),
                Text { style: review_sabi_pill_text(self.theme, self.review_phase_tone()), "{self.review_phase_label()}" }
            }
            Column { style: spacer }
            Text { style: review_sabi_cadence_text(self.theme), "{self.review_cadence_label()}" }
        }
        Column { style: horizontal_rim(self.header_rim()) }
        Scroll { ..,
            name: review_diff_scroll,
            style: review_scroll_body(self.theme, self.stage_well_width_pixels()),
            subview ReviewDomainCards { show: self.show_review_domain_cards() }
            Column {
                name: review_cost_panel,
                show: self.is_review_cost_open(),
                style: review_sabi_card(self.theme),
                Row { style: review_sabi_card_header(self.theme),
                    Text { style: xray_headline(self.theme), "{self.review_cost_header_title()}" }
                    Column { style: spacer }
                    Button {
                        style: review_sabi_toggle_btn(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.toggle_review_cost_panel(),
                        Text { style: review_sabi_note(self.theme), "Hide" }
                    }
                }
                Column { style: horizontal_rim(self.deck_rim()) }
                Column {
                    show: !self.review_cost_has_rows(),
                    style: review_sabi_list,
                    Text {
                        style: review_sabi_note(self.theme),
                        "No .cost.ledger emitted for this patch yet — compile with Sabi Cost enabled to verify bounds."
                    }
                }
                Grid {
                    name: review_cost_list,
                    show: self.review_cost_has_rows(),
                    style: review_sabi_grid_list,
                    items: self.review_cost_rows() as entry key entry.id,
                    Column { style: review_sabi_row(self.theme),
                        Row { style: review_sabi_row_top,
                            Text { style: review_sabi_fn_name(self.theme), text: entry.fn_id }
                            Column { style: spacer }
                            Column { style: review_sabi_pill(self.theme, entry.tone),
                                Text { style: review_sabi_pill_text(self.theme, entry.tone), text: entry.tier_label }
                            }
                            Text { show: entry.has_cert, style: review_sabi_cert(self.theme), text: entry.cert_prefix }
                        }
                        Text { style: review_sabi_bounds(self.theme), text: entry.bounds }
                    }
                }
            }
            Column {
                name: review_attention_panel,
                show: self.is_review_attention_open(),
                style: review_sabi_card(self.theme),
                Row { style: review_sabi_card_header(self.theme),
                    Text { style: xray_headline(self.theme), "{self.review_attention_header_title()}" }
                    Column {
                        show: self.review_phase_visible(),
                        style: review_sabi_pill(self.theme, self.review_phase_tone()),
                        Text { style: review_sabi_pill_text(self.theme, self.review_phase_tone()), "{self.review_phase_label()}" }
                    }
                    Column { style: spacer }
                    Button {
                        style: review_sabi_toggle_btn(self.theme, false) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                        click => self.toggle_review_attention_panel(),
                        Text { style: review_sabi_note(self.theme), "Hide" }
                    }
                }
                Column { style: horizontal_rim(self.deck_rim()) }
                Column {
                    show: !self.review_attention_has_rows(),
                    style: review_sabi_list,
                    Text {
                        style: review_sabi_note(self.theme),
                        "No Sabi Attention findings recorded on this patch."
                    }
                }
                Grid {
                    name: review_attention_list,
                    show: self.review_attention_has_rows(),
                    style: review_sabi_grid_list,
                    items: self.review_attention_rows() as item key item.id,
                    Column { style: review_sabi_row(self.theme),
                        Row { style: review_sabi_row_top,
                            Column { style: review_sabi_pill(self.theme, item.role_tone),
                                Text { style: review_sabi_pill_text(self.theme, item.role_tone), text: item.role_label }
                            }
                            Column { style: review_sabi_pill(self.theme, item.resolution_tone),
                                Text { style: review_sabi_pill_text(self.theme, item.resolution_tone), text: item.resolution_label }
                            }
                            Text { show: item.has_location, style: review_sabi_fn_name(self.theme), text: item.location }
                            Column { style: spacer }
                            Text { style: review_sabi_cert(self.theme), text: item.score_label }
                        }
                        Column { style: review_md_body,
                            Markdown {
                                blocks: item.summary_blocks,
                                prose: self.prose_style(),
                                images: self.empty_images(),
                                link => self.link_clicked(),
                            }
                        }
                        Column {
                            show: item.has_override_reason,
                            style: review_sabi_override_callout(self.theme),
                            Column { style: review_md_body,
                                Markdown {
                                    blocks: item.override_blocks,
                                    prose: self.review_override_prose(),
                                    images: self.empty_images(),
                                    link => self.link_clicked(),
                                }
                            }
                        }
                        Column {
                            show: item.has_detail_trail,
                            style: review_md_body,
                            Markdown {
                                blocks: item.detail_blocks,
                                prose: self.review_note_prose(),
                                images: self.empty_images(),
                                link => self.link_clicked(),
                            }
                        }
                        Row { style: review_verdict_row,
                            Button {
                                style: review_verdict_btn(self.theme, item.verdict_helpful, SabiTone::Clean) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.mark_attention_helpful(item.id),
                                Text { style: review_verdict_text(self.theme, item.verdict_helpful, SabiTone::Clean), "Helpful" }
                            }
                            Button {
                                style: review_verdict_btn(self.theme, item.verdict_noise, SabiTone::Danger) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.mark_attention_noise(item.id),
                                Text { style: review_verdict_text(self.theme, item.verdict_noise, SabiTone::Danger), "Noise" }
                            }
                            Button {
                                style: review_verdict_btn(self.theme, item.verdict_taste, SabiTone::Warn) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.mark_attention_taste(item.id),
                                Text { style: review_verdict_text(self.theme, item.verdict_taste, SabiTone::Warn), "Taste" }
                            }
                        }
                    }
                }
            }
            Column { show: self.is_patch_review_active(), style: review_md_card(self.theme),
                Text { style: review_section_label(self.theme), "SUMMARY" }
                Column { style: review_md_body,
                    Markdown {
                        blocks: self.review_markdown_blocks(),
                        prose: self.prose_style(),
                        images: self.empty_images(),
                        link => self.link_clicked(),
                    }
                }
            }
            Column { show: self.is_patch_review_active(), style: review_diff_card(self.theme),
                Row { style: review_diff_header(self.theme),
                    Text { style: xray_headline(self.theme), "FILES CHANGED · {self.review_patch_files()}" }
                    Column { style: spacer }
                    Text { style: queue_filter_meta(self.theme), "Click file to fold · + to pin line to chat" }
                }
                Column { style: horizontal_rim(self.deck_rim()) }
                Column {
                    name: review_diff_list,
                    style: queue_list,
                    items: self.review_collapsible_rows() as row key row.id,
                    Column { style: queue_list,
                        Button {
                            show: row.is_file_header,
                            style: review_file_header_btn(self.theme),
                            click => self.toggle_review_file_section(row.file_index),
                            Row { style: queue_card_top_row,
                                Svg { ..,
                                    show: row.collapsed,
                                    style: tool_chevron(self.chevron_colour()),
                                    source: self.icon(Icon::ChevronRight),
                                    fit: PictureFit::Contain,
                                }
                                Svg { ..,
                                    show: !row.collapsed,
                                    style: tool_chevron(self.chevron_colour()),
                                    source: self.icon(Icon::ChevronDown),
                                    fit: PictureFit::Contain,
                                }
                                Text { style: review_file_header_text(self.theme), text: row.file_path }
                                Column { style: spacer }
                                Text { style: patch_diff_add_text(self.theme), text: row.added_label }
                                Text { style: patch_diff_del_text(self.theme), text: row.removed_label }
                            }
                        }
                        Row {
                            show: !row.is_file_header && row.load_row.is_none(),
                            style: review_diff_line(self.theme, row.kind),
                            Button {
                                show: row.can_pin,
                                style: review_diff_pin_btn { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.pin_review_line(row.id),
                                Text { style: review_diff_pin_text(self.theme), "+" }
                            }
                            Column { show: !row.can_pin, style: review_diff_pin_spacer }
                            Text { style: review_diff_gutter(self.theme), text: row.gutter }
                            Text { style: review_diff_text(self.theme, row.kind), text: row.text }
                        }
                        Row {
                            show: row.load_row.is_active(),
                            style: review_load_diff_row(self.theme),
                            Text { style: review_domain_note(self.theme), text: row.load_row.status_text() }
                            Column { style: spacer }
                            Button {
                                show: row.load_row.has_button(),
                                disabled: row.load_row.is_disabled(),
                                style: review_load_diff_btn(self.theme, row.load_row.is_disabled()) { hover_background: self.sidebar_hover_bg(), press_background: self.sidebar_press_bg() },
                                click => self.load_review_file_diff(row.file_index),
                                Text {
                                    style: review_load_diff_btn_text(self.theme, row.load_row.is_disabled()),
                                    text: row.load_row.button_label()
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

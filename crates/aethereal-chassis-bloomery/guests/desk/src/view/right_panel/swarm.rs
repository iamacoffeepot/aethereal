//! Right Panel `Swarm` Tab subview: strict 2-row chrome budget (Row 2 Swarm Tab Strip + selection-driven body +
//! bottom Steering Composer) (Bloomery ADR-0006 Phase 2B).

use crate::Desk;
use crate::styles::{
    agent_dropdown_label, agent_dropdown_meta, agent_dropdown_panel, agent_dropdown_row, git_field_group,
    git_field_input, git_field_label, horizontal_rim, queue_section_label, spacer, status_dot, swarm_action_btn,
    swarm_action_btn_text, swarm_body_scroll, swarm_body_text, swarm_column, swarm_composer_bar, swarm_composer_input,
    swarm_drawer_pane, swarm_muted_text, swarm_pill, swarm_pill_text, swarm_primary_btn, swarm_primary_btn_text,
    swarm_section_card, swarm_segment_bar, swarm_segment_btn, swarm_segment_btn_text, swarm_tab_btn, swarm_tab_inner,
    swarm_tab_items_row, swarm_tab_label, swarm_tab_strip, swarm_thumb_btn, swarm_thumb_picture, swarm_wrap_row,
};
use aethereal_bloomery_desk_ui::styles::SabiTone;
use aethereal_lattice::controls::{Disclosure, SegmentedControl};
use aethereal_ui::prelude::*;

aethereal_ui::subview! { SwarmPane for Desk, ui,
    Column {
        name: swarm_drawer_pane,
        style: swarm_drawer_pane(self.queue_pane_width_pixels()),
        Row {
            name: swarm_tab_strip,
            style: swarm_tab_strip(self.theme),
            Row {
                name: swarm_tab_list,
                style: swarm_tab_items_row,
                items: self.swarm_tab_items() as tab key tab.key,
                Button {
                    style: swarm_tab_btn(self.theme, tab.active) {
                        hover_background: self.sidebar_hover_bg(),
                        press_background: self.sidebar_press_bg(),
                    },
                    click => self.select_swarm_tab(tab.key),
                    Row { style: swarm_tab_inner,
                        Column { style: status_dot(tab.dot_colour) }
                        Text { style: swarm_tab_label(self.theme, tab.active), text: tab.title }
                    }
                }
            }
            Button {
                name: swarm_new_draft_btn,
                style: swarm_action_btn(self.theme, true) {
                    hover_background: self.sidebar_hover_bg(),
                    press_background: self.sidebar_press_bg(),
                },
                click => self.create_draft_swarm_tab(),
                Text { style: swarm_action_btn_text(self.theme, true), "+" }
            }
            Button {
                name: swarm_archived_disabled_btn,
                show: !self.swarm_has_archived(),
                disabled: true,
                style: swarm_action_btn(self.theme, false),
                click => self.clear_swarm_selection(),
                Text {
                    style: swarm_action_btn_text(self.theme, false),
                    "{self.swarm_archived_label()}"
                }
            }
            Popup { ..,
                name: swarm_archived_btn,
                show: self.swarm_has_archived(),
                side: Side::Below,
                inside: Inside::Closes,
                style: swarm_action_btn(self.theme, true) {
                    hover_background: self.sidebar_hover_bg(),
                    press_background: self.sidebar_press_bg(),
                },
                Text {
                    style: swarm_action_btn_text(self.theme, true),
                    "{self.swarm_archived_label()}"
                }
                Column {
                    style: agent_dropdown_panel(self.theme),
                    Column {
                        style: swarm_column,
                        items: self.swarm_archived_items() as archived key archived.key,
                        Button {
                            style: agent_dropdown_row(self.theme, false) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.unarchive_swarm_run(archived.key),
                            Row { style: swarm_wrap_row,
                                Text { style: agent_dropdown_label(self.theme, false), text: archived.title }
                                Column { style: spacer }
                                Text { style: agent_dropdown_meta(self.theme), text: archived.status_label }
                            }
                        }
                    }
                }
            }
        }
        Column { style: horizontal_rim(self.deck_rim()) }
        Scroll { ..,
            name: swarm_body_scroll,
            style: swarm_body_scroll(self.theme),
            Column {
                name: swarm_artifact_requests_section,
                show: self.has_swarm_artifact_requests(),
                style: swarm_column,
                Text { style: queue_section_label(self.theme), "ARTIFACT REQUESTS" }
                Column {
                    name: swarm_inbound_requests_list,
                    show: self.has_swarm_inbound_requests(),
                    style: swarm_column,
                    items: self.swarm_inbound_request_items() as req key req.key,
                    Column { style: swarm_section_card(self.theme),
                        Row { style: swarm_wrap_row,
                            Text { style: agent_dropdown_meta(self.theme), text: req.header }
                            Column { style: spacer }
                            Column { style: swarm_pill(self.theme, req.status_tone),
                                Text { style: swarm_pill_text(self.theme, req.status_tone), text: req.status_label }
                            }
                        }
                        Text { style: swarm_body_text(self.theme), text: req.specification }
                        Text { show: req.has_meta, style: swarm_muted_text(self.theme), text: req.meta }
                        Row {
                            show: req.can_resolve,
                            style: swarm_wrap_row,
                            Button {
                                show: req.can_launch,
                                style: swarm_action_btn(self.theme, true) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.launch_fulfillment_swarm_for_request(req.key),
                                Text { style: swarm_action_btn_text(self.theme, true), "Launch Swarm" }
                            }
                            Button {
                                style: swarm_action_btn(self.theme, true) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.fulfill_inbound_artifact_request(req.key),
                                Text { style: swarm_action_btn_text(self.theme, true), "Fulfill" }
                            }
                            Button {
                                style: swarm_action_btn(self.theme, true) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.decline_inbound_artifact_request(req.key),
                                Text { style: swarm_action_btn_text(self.theme, true), "Decline" }
                            }
                        }
                    }
                }
                Column {
                    name: swarm_outbound_requests_list,
                    show: self.has_swarm_outbound_requests(),
                    style: swarm_column,
                    items: self.swarm_outbound_request_items() as req key req.key,
                    Column { style: swarm_section_card(self.theme),
                        Row { style: swarm_wrap_row,
                            Text { style: agent_dropdown_meta(self.theme), text: req.header }
                            Column { style: spacer }
                            Column { style: swarm_pill(self.theme, req.status_tone),
                                Text { style: swarm_pill_text(self.theme, req.status_tone), text: req.status_label }
                            }
                        }
                        Text { style: swarm_body_text(self.theme), text: req.specification }
                        Text { show: req.has_meta, style: swarm_muted_text(self.theme), text: req.meta }
                    }
                }
            }
            Column {
                name: swarm_empty_launch_card,
                show: self.show_swarm_empty_launch_prompt(),
                style: swarm_section_card(self.theme),
                Text { style: swarm_body_text(self.theme), "No active swarms in this project." }
                Text {
                    style: swarm_muted_text(self.theme),
                    "Preview a multi-agent workflow before starting any agents."
                }
                Text { style: swarm_muted_text(self.theme), "Foundry: Plan → Build → Review" }
                Text { style: swarm_muted_text(self.theme), "Council: Parallel perspectives → Synthesis" }
                Text { style: swarm_muted_text(self.theme), "Atelier: Design → Implement → Polish" }
                Text { style: swarm_muted_text(self.theme), "Crystallize: Audit → Harden → Verify" }
                Row { style: swarm_wrap_row,
                    Button {
                        name: swarm_empty_new_btn,
                        style: swarm_action_btn(self.theme, true) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.create_draft_swarm_tab(),
                        Text { style: swarm_action_btn_text(self.theme, true), "+ New Swarm Draft" }
                    }
                }
            }
            Column {
                name: swarm_draft_card,
                show: self.is_swarm_draft_selected(),
                style: swarm_section_card(self.theme),
                Text { style: queue_section_label(self.theme), "DRAFT SWARM · LIVE PREVIEW" }
                Column { style: git_field_group,
                    Text { style: git_field_label(self.theme), "BLUEPRINT" }
                    Row {
                        name: swarm_draft_blueprint_segment,
                        style: swarm_segment_bar(self.theme),
                        items: self.swarm_draft_blueprint_items() as opt key opt.key,
                        Button {
                            style: swarm_segment_btn(self.theme, opt.active) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.select_draft_blueprint_key(opt.key),
                            Text {
                                style: swarm_segment_btn_text(self.theme, opt.active),
                                text: opt.label
                            }
                        }
                    }
                    Text { style: swarm_muted_text(self.theme), "{self.swarm_draft_blueprint_subtitle()}" }
                }
                Column { style: git_field_group,
                    Text { style: git_field_label(self.theme), "TITLE" }
                    TextInput { ..,
                        name: swarm_draft_title_input,
                        style: git_field_input(self.theme),
                        text: self.swarm_draft_title_string(),
                        placeholder: "Swarm title (optional)",
                        most_lines: 1,
                        enter: Enter::Submits,
                        change => self.typed_draft_title(),
                        submit => self.launch_draft_swarm(),
                    }
                }
                Column { style: git_field_group,
                    Text { style: git_field_label(self.theme), "GOAL" }
                    TextInput { ..,
                        name: swarm_draft_goal_input,
                        style: git_field_input(self.theme),
                        text: self.swarm_draft_goal_string(),
                        placeholder: "Describe the swarm goal or target subsystem…",
                        most_lines: 1,
                        enter: Enter::Submits,
                        change => self.typed_draft_goal(),
                        submit => self.launch_draft_swarm(),
                    }
                }
                Column { style: git_field_group,
                    Text { style: git_field_label(self.theme), "BASE BRANCH" }
                    TextInput { ..,
                        name: swarm_draft_branch_input,
                        style: git_field_input(self.theme),
                        text: self.swarm_draft_branch_string(),
                        placeholder: self.swarm_draft_branch_placeholder(),
                        most_lines: 1,
                        enter: Enter::Submits,
                        change => self.typed_draft_branch(),
                        submit => self.launch_draft_swarm(),
                    }
                }
                Row { style: swarm_wrap_row,
                    Button {
                        name: swarm_launch_btn,
                        style: swarm_primary_btn(self.theme, true),
                        click => self.launch_draft_swarm(),
                        Text { style: swarm_primary_btn_text(self.theme, true), "Launch" }
                    }
                    Button {
                        name: swarm_discard_draft_btn,
                        style: swarm_action_btn(self.theme, true) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.discard_draft_swarm_tab(),
                        Text { style: swarm_action_btn_text(self.theme, true), "Discard" }
                    }
                }
            }
            Column {
                name: swarm_board_feed,
                show: self.is_swarm_board_view(),
                style: swarm_column,
                Column {
                    name: swarm_forks_section,
                    show: self.has_swarm_forks(),
                    style: swarm_column,
                    items: self.swarm_fork_items() as fork key fork.key,
                    Column { style: swarm_section_card(self.theme),
                        Text { style: queue_section_label(self.theme), "TASTE FORK · OWNER DECISION" }
                        Text { style: swarm_body_text(self.theme), text: fork.prompt }
                        Row { style: swarm_wrap_row,
                            Button {
                                show: fork.has_visual_review,
                                style: swarm_action_btn(self.theme, true) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.open_swarm_fork_review(fork.key),
                                Text { style: swarm_action_btn_text(self.theme, true), text: fork.review_button_label }
                            }
                            Button {
                                style: swarm_action_btn(self.theme, true) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.approve_swarm_fork(fork.key),
                                Text { style: swarm_action_btn_text(self.theme, true), text: fork.approve_label }
                            }
                            Button {
                                style: swarm_action_btn(self.theme, true) {
                                    hover_background: self.sidebar_hover_bg(),
                                    press_background: self.sidebar_press_bg(),
                                },
                                click => self.rework_swarm_fork(fork.key),
                                Text { style: swarm_action_btn_text(self.theme, true), text: fork.rework_label }
                            }
                        }
                    }
                }
                Row { style: swarm_wrap_row,
                    Text { style: queue_section_label(self.theme), "STAGE OUTCOMES" }
                    Column { style: spacer }
                    Button {
                        name: swarm_archive_run_btn,
                        style: swarm_action_btn(self.theme, true) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.archive_active_swarm_run(),
                        Text { style: swarm_action_btn_text(self.theme, true), "Archive" }
                    }
                }
                Column {
                    name: swarm_stage_outcomes_list,
                    style: swarm_column,
                    items: self.swarm_stage_cards() as stage key stage.key,
                    Column { style: swarm_section_card(self.theme),
                        Disclosure {
                            palette: self.lattice_palette(),
                            label: stage.outcome_header,
                            open: stage.open,
                            toggle => self.toggle_swarm_stage_outcome(stage.key),
                            Column { style: swarm_column,
                                Text {
                                    show: stage.has_summary,
                                    style: swarm_muted_text(self.theme),
                                    text: stage.summary
                                }
                                Row {
                                    show: stage.has_branch,
                                    style: swarm_wrap_row,
                                    Text { style: agent_dropdown_meta(self.theme), text: stage.branch }
                                    Button {
                                        style: swarm_action_btn(self.theme, true) {
                                            hover_background: self.sidebar_hover_bg(),
                                            press_background: self.sidebar_press_bg(),
                                        },
                                        click => self.inspect_swarm_stage_branch(stage.key),
                                        Text { style: swarm_action_btn_text(self.theme, true), "Inspect Branch in Files" }
                                    }
                                }
                                Button {
                                    show: stage.has_thumb,
                                    style: swarm_thumb_btn(self.theme) {
                                        hover_background: self.sidebar_hover_bg(),
                                        press_background: self.sidebar_press_bg(),
                                    },
                                    click => self.open_swarm_lightbox(stage.thumb_key),
                                    Picture {
                                        show: stage.thumb_ready,
                                        style: swarm_thumb_picture,
                                        pixels: stage.thumb_pixels,
                                        fit: PictureFit::Contain,
                                    }
                                    Text {
                                        show: !stage.thumb_ready,
                                        style: swarm_muted_text(self.theme),
                                        "Loading stage preview…"
                                    }
                                }
                                Row {
                                    show: stage.has_visual_review,
                                    style: swarm_wrap_row,
                                    Button {
                                        style: swarm_action_btn(self.theme, true) {
                                            hover_background: self.sidebar_hover_bg(),
                                            press_background: self.sidebar_press_bg(),
                                        },
                                        click => self.open_swarm_stage_review(stage.key),
                                        Text { style: swarm_action_btn_text(self.theme, true), text: stage.review_button_label }
                                    }
                                }
                            }
                        }
                    }
                }
                Text { style: queue_section_label(self.theme), "BOARD" }
                Column {
                    name: swarm_board_list,
                    style: swarm_column,
                    items: self.swarm_board_items() as post key post.key,
                    Column { style: swarm_section_card(self.theme),
                        Row { style: swarm_wrap_row,
                            Text { style: agent_dropdown_meta(self.theme), text: post.header }
                            Column { style: spacer }
                            Text { style: agent_dropdown_meta(self.theme), text: post.kind_label }
                        }
                        Text { style: swarm_body_text(self.theme), text: post.body }
                        Button {
                            show: post.has_thumb,
                            style: swarm_thumb_btn(self.theme) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.open_swarm_lightbox(post.thumb_key),
                            Picture {
                                show: post.thumb_ready,
                                style: swarm_thumb_picture,
                                pixels: post.thumb_pixels,
                                fit: PictureFit::Contain,
                            }
                            Text {
                                show: !post.thumb_ready,
                                style: swarm_muted_text(self.theme),
                                "Loading visual artifact…"
                            }
                        }
                    }
                }
            }
            Column {
                name: swarm_focused_inspector,
                show: self.is_swarm_focused_view(),
                style: swarm_column,
                Row { style: swarm_wrap_row,
                    Button {
                        name: swarm_back_to_board_btn,
                        style: swarm_action_btn(self.theme, true) {
                            hover_background: self.sidebar_hover_bg(),
                            press_background: self.sidebar_press_bg(),
                        },
                        click => self.clear_swarm_selection(),
                        Text { style: swarm_action_btn_text(self.theme, true), "<- Board" }
                    }
                }
                Column { style: swarm_section_card(self.theme),
                    Row { style: swarm_wrap_row,
                        Text { style: swarm_body_text(self.theme), "{self.swarm_focus_title()}" }
                        Column { style: swarm_pill(self.theme, self.swarm_focus_status_tone()),
                            Text {
                                style: swarm_pill_text(self.theme, self.swarm_focus_status_tone()),
                                "{self.swarm_focus_status_label()}"
                            }
                        }
                    }
                    Text { style: agent_dropdown_meta(self.theme), "{self.swarm_focus_kind_label()}" }
                    Text { style: swarm_muted_text(self.theme), "{self.swarm_focus_summary()}" }
                    Row {
                        show: self.swarm_focus_has_branch(),
                        style: swarm_wrap_row,
                        Text { style: agent_dropdown_meta(self.theme), "{self.swarm_focus_branch_label()}" }
                        Button {
                            name: swarm_focus_inspect_branch_btn,
                            style: swarm_action_btn(self.theme, true) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.inspect_selected_swarm_branch(),
                            Text { style: swarm_action_btn_text(self.theme, true), "Inspect Branch in Files" }
                        }
                    }
                }
                Column {
                    name: swarm_focus_slot_card,
                    show: self.swarm_focus_has_slot_controls(),
                    style: swarm_section_card(self.theme),
                    Text { style: queue_section_label(self.theme), "ROLE FENCE & MODEL" }
                    Row {
                        name: swarm_focus_remote_badge,
                        show: self.swarm_focus_is_remote_transport(),
                        style: swarm_wrap_row,
                        Column { style: swarm_pill(self.theme, SabiTone::Clean),
                            Text { style: swarm_pill_text(self.theme, SabiTone::Clean), "REMOTE ACP" }
                        }
                        Text { style: agent_dropdown_meta(self.theme), "{self.swarm_focus_transport_label()}" }
                    }
                    Text { style: swarm_muted_text(self.theme), "{self.swarm_focus_fence_label()}" }
                    Row { style: swarm_wrap_row,
                        Button {
                            name: swarm_node_provider_btn,
                            style: swarm_action_btn(self.theme, true) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.cycle_selected_node_provider(),
                            Text { style: swarm_action_btn_text(self.theme, true), "{self.swarm_focus_provider_label()}" }
                        }
                        Button {
                            name: swarm_node_model_btn,
                            style: swarm_action_btn(self.theme, true) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.cycle_selected_node_model(),
                            Text { style: swarm_action_btn_text(self.theme, true), "{self.swarm_focus_model_label()}" }
                        }
                        Button {
                            name: swarm_node_effort_btn,
                            style: swarm_action_btn(self.theme, true) {
                                hover_background: self.sidebar_hover_bg(),
                                press_background: self.sidebar_press_bg(),
                            },
                            click => self.cycle_selected_node_effort(),
                            Text { style: swarm_action_btn_text(self.theme, true), "{self.swarm_focus_effort_label()}" }
                        }
                    }
                }
                Column {
                    name: swarm_focus_activity_card,
                    show: self.swarm_focus_has_activity_card(),
                    style: swarm_section_card(self.theme),
                    Text { style: queue_section_label(self.theme), "LIVE ACTIVITY & OUTPUT" }
                    Text {
                        show: self.swarm_focus_has_activity_meta(),
                        style: agent_dropdown_meta(self.theme),
                        "{self.swarm_focus_activity_meta()}"
                    }
                    Column {
                        style: swarm_column,
                        items: self.swarm_focus_activity_rows() as row key row.key,
                        Text { style: swarm_muted_text(self.theme), text: row.text }
                    }
                    Text {
                        show: self.swarm_focus_has_output_excerpt(),
                        style: swarm_body_text(self.theme),
                        "{self.swarm_focus_output_excerpt()}"
                    }
                }
                Column {
                    name: swarm_focus_critique_card,
                    show: self.swarm_focus_is_expert_gate(),
                    style: swarm_section_card(self.theme),
                    Text { style: queue_section_label(self.theme), "CRITIQUE CARD" }
                    Text { style: swarm_body_text(self.theme), "{self.swarm_focus_critique_header()}" }
                    Column {
                        style: swarm_column,
                        items: self.swarm_focus_critique_rows() as row key row.key,
                        Text { style: swarm_muted_text(self.theme), text: row.text }
                    }
                }
                Column {
                    name: swarm_focus_oracle_card,
                    show: self.swarm_focus_is_oracle(),
                    style: swarm_section_card(self.theme),
                    Text { style: queue_section_label(self.theme), "LOCKED ORACLE SPEC" }
                    Column {
                        style: swarm_column,
                        items: self.swarm_focus_oracle_rows() as row key row.key,
                        Text { style: swarm_muted_text(self.theme), text: row.text }
                    }
                }
                Column {
                    name: swarm_focus_watcher_card,
                    show: self.swarm_focus_is_watcher(),
                    style: swarm_section_card(self.theme),
                    Text { style: queue_section_label(self.theme), "ADVISOR SUGGESTIONS" }
                    SegmentedControl {
                        name: swarm_advisor_filter_segment,
                        palette: self.lattice_palette(),
                        options: self.swarm_advisor_filter_options(),
                        selected: self.swarm_advisor_filter_selected(),
                        disabled: false,
                        choose => self.select_swarm_advisor_filter(),
                    }
                    Column {
                        name: swarm_advisor_list,
                        style: swarm_column,
                        items: self.swarm_advisor_suggestions() as sug key sug.key,
                        Column { style: swarm_section_card(self.theme),
                            Row { style: swarm_wrap_row,
                                Text { style: agent_dropdown_meta(self.theme), text: sug.category_label }
                                Column { style: spacer }
                                Column { style: swarm_pill(self.theme, sug.status_tone),
                                    Text { style: swarm_pill_text(self.theme, sug.status_tone), text: sug.status_label }
                                }
                            }
                            Text { style: swarm_body_text(self.theme), text: sug.title }
                            Text { style: agent_dropdown_meta(self.theme), text: sug.location }
                            Text { style: swarm_muted_text(self.theme), text: sug.rationale }
                            Row {
                                show: sug.is_open,
                                style: swarm_wrap_row,
                                Button {
                                    style: swarm_action_btn(self.theme, true) {
                                        hover_background: self.sidebar_hover_bg(),
                                        press_background: self.sidebar_press_bg(),
                                    },
                                    click => self.promote_swarm_suggestion(sug.key),
                                    Text { style: swarm_action_btn_text(self.theme, true), "Promote" }
                                }
                                Button {
                                    style: swarm_action_btn(self.theme, true) {
                                        hover_background: self.sidebar_hover_bg(),
                                        press_background: self.sidebar_press_bg(),
                                    },
                                    click => self.dismiss_swarm_suggestion(sug.key),
                                    Text { style: swarm_action_btn_text(self.theme, true), "Dismiss" }
                                }
                            }
                        }
                    }
                }
            }
        }
        Column { show: self.has_active_real_swarm(), style: horizontal_rim(self.deck_rim()) }
        Row {
            name: swarm_steering_bar,
            show: self.has_active_real_swarm(),
            style: swarm_composer_bar(self.theme),
            TextInput { ..,
                name: swarm_steering_input,
                style: swarm_composer_input(self.theme),
                text: self.swarm_steering_string(),
                placeholder: self.swarm_steering_placeholder(),
                most_lines: 1,
                enter: Enter::Submits,
                change => self.typed_swarm_steering(),
                submit => self.submit_swarm_steering(),
            }
            Button {
                name: swarm_steering_send_btn,
                disabled: !self.swarm_can_send_steering(),
                style: swarm_primary_btn(self.theme, self.swarm_can_send_steering()),
                click => self.submit_swarm_steering(),
                Text {
                    style: swarm_primary_btn_text(self.theme, self.swarm_can_send_steering()),
                    "Send"
                }
            }
        }
    }
}

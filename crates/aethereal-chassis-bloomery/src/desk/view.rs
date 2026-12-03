//! The desk's markup: full-viewport `MarkupCanvas` beneath the 2-tier composer card, ephemeral request bubble beside
//! the swirling Hanko stamp, hover tooltips on every tool, inline Paint + Pin + X-Ray Inspect + MD edit/render toggle,
//! slim centered pull-tab underneath, and icon-only bottom-center Hanko stamp when collapsed.

use super::canvas::{GripHandle, InspectOverlay, MarkupCanvas, PillDrag};
use super::styles::{
    HANKO_VERMILION, HERO_STAMP, MINI_STAMP, SAKURA_ROSE, STAMP_PLUM, attach_badge, attach_text, brush_preload,
    bubble_meta, bubble_text, card, card_rim, chat_chip, chat_chip_text, chat_controls, chat_list, chat_md_style,
    chat_md_text_style, chat_row, chat_scroll, chat_stage, composer_bar, docked_stack, drawer_sep, field, glyph_slot,
    grip_slot, halo, hero_blossom, input_well, md_body, md_bubble_body, md_label, md_preview, md_style, mini_blossom,
    msg_bubble, paint_drawer, pill, pill_dock_for, pill_halo, placeholder, prompt_input, spacer, stage_style,
    stamp_layer, stamp_slot, submit_style, swatch_btn, time_label, tip_box, tip_text, tool_style, well_body, whole,
};
use super::{Desk, Placement, Visibility};
use aethereal_lattice::icons::Icon;
use aethereal_ui::markdown::Markdown;
use aethereal_ui::prelude::*;

aethereal_ui::view! { Desk, ui,
    Stack { style: whole,
        Picture { style: brush_preload, pixels: self.brush_pixels(), fit: PictureFit::ScaleDown }
        MarkupCanvas {
            style: whole,
            mode: self.effective_tool(),
            strokes: self.strokes,
            preview: self.preview,
            pins: self.pins,
            action => self.on_canvas(),
        }
        Column {
            show: self.state.visibility() == Visibility::Open,
            style: stage_style(self.state.placement(), self.anchor, self.ui.logical_size()),
            Stack { name: hero_stamp, show: self.state.placement() == Placement::Centered, style: hero_blossom,
                Svg { .., style: stamp_layer(HERO_STAMP, HANKO_VERMILION), source: self.hero_seal(), fit: PictureFit::Contain }
                Svg { style: stamp_layer(HERO_STAMP, SAKURA_ROSE), source: self.blossom(), fit: PictureFit::Contain, angle: self.bloom_angle() }
                Svg { style: stamp_layer(HERO_STAMP, STAMP_PLUM), source: self.stamens(), fit: PictureFit::Contain, angle: self.heart_angle() }
            }
            Column { style: docked_stack,
                Column { show: self.shows_chat_above(), style: chat_stage(self.card_width()),
                    Row { style: chat_controls,
                        Column { style: spacer }
                        Button { name: chat_md_above, style: chat_md_style(&self.palette, self.chat_is_rendered()), click => self.toggle_chat_markdown(),
                            Text { style: chat_md_text_style(&self.palette, self.chat_is_rendered()), "MD" }
                        }
                        Button { name: chat_hide_above, style: chat_chip(&self.palette), click => self.toggle_chat(),
                            Text { style: chat_chip_text(&self.palette), "{self.chat_toggle_label()}" }
                        }
                    }
                    Scroll { ..,
                        name: chat_col,
                        show: self.shows_chat_scroll(),
                        style: chat_scroll(&self.palette, self.card_width(), self.chat_max_height()),
                        keeps: Keeps::End,
                        selects: Selects::Texts,
                        Column { name: chat_list_above, style: chat_list, items: self.chat_items() as msg key msg.id,
                            Row { style: chat_row(msg.is_user),
                                Column { show: msg.is_partner, style: stamp_slot,
                                    Stack { style: mini_blossom,
                                        Svg { .., style: stamp_layer(MINI_STAMP, HANKO_VERMILION), source: self.mini_seal(), fit: PictureFit::Contain }
                                        Svg { style: stamp_layer(MINI_STAMP, SAKURA_ROSE), source: self.blossom(), fit: PictureFit::Contain, angle: self.msg_bloom_angle(msg.swirling) }
                                        Svg { style: stamp_layer(MINI_STAMP, STAMP_PLUM), source: self.stamens(), fit: PictureFit::Contain, angle: self.msg_heart_angle(msg.swirling) }
                                    }
                                }
                                Column { style: msg_bubble(&self.palette, msg.is_user, self.card_width()),
                                    Column { show: self.chat_is_rendered(), style: md_bubble_body,
                                        Markdown {
                                            blocks: msg.blocks,
                                            prose: self.prose_style(),
                                            images: self.empty_images(),
                                            link => self.link_clicked(),
                                        }
                                    }
                                    Text { show: self.chat_is_raw(), style: bubble_text(&self.palette), text: msg.text }
                                    Row { style: bubble_meta,
                                        Column { show: msg.has_attachments, style: attach_badge(&self.palette),
                                            Text { style: attach_text(&self.palette), text: msg.attachments }
                                        }
                                        Tooltip { side: Side::Above, delay: self.tip_delay(),
                                            Text { style: time_label(&self.palette), text: msg.time_ago }
                                            Column { style: tip_box(&self.palette),
                                                Text { style: tip_text(&self.palette), text: msg.exact_time }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                Column { style: halo(&self.palette),
                    Column { name: card, style: card(&self.palette, self.card_width()),
                        Row { style: card_rim,
                            GripHandle {
                                name: grip,
                                style: grip_slot,
                                colour: self.grip_colour(),
                                hover_colour: self.grip_hover_colour(),
                                action => self.on_canvas(),
                            }
                        }
                        Row { name: input_well, style: input_well,
                            Column { style: well_body,
                                Stack { show: self.is_markdown_raw(), style: field,
                                    TextInput {
                                        name: prompt,
                                        style: prompt_input,
                                        text: String::from(self.state.draft()),
                                        most_lines: 6,
                                        enter: Enter::Submits,
                                        change => self.typed(),
                                        submit => self.submitted(),
                                        blur: Raises::Nothing,
                                    }
                                    Text { show: self.state.draft().is_empty(), style: placeholder, "Begin..." }
                                }
                                Button { show: self.is_markdown_rendered(), style: md_preview, click => self.edit_markdown(),
                                    Text { show: self.state.draft().is_empty(), style: placeholder, "Begin..." }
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
                            Tooltip { side: Side::Above, delay: self.tip_delay(),
                                Button {
                                    name: md_btn,
                                    style: md_style(&self.palette, self.is_markdown_rendered()),
                                    click => self.toggle_markdown(),
                                    Text { style: md_label(self.is_markdown_rendered(), &self.palette), "MD" }
                                }
                                Column { style: tip_box(&self.palette),
                                    Text { style: tip_text(&self.palette), "Toggle Markdown edit / rendered preview" }
                                }
                            }
                        }
                        Row { style: composer_bar,
                            Tooltip { show: self.paint_closed(), side: Side::Above, delay: self.tip_delay(),
                                Button {
                                    name: pen_trigger,
                                    style: tool_style(&self.palette, false),
                                    click => self.open_paint(),
                                    Svg { .., style: glyph_slot(self.pen_colour()), source: self.icon(Icon::Pen), fit: PictureFit::Contain }
                                }
                                Column { style: tip_box(&self.palette),
                                    Text { style: tip_text(&self.palette), "Paint (Pen, Arrow, Box)" }
                                }
                            }
                            Row { show: self.paint_open(), style: paint_drawer(&self.palette),
                                Tooltip { side: Side::Above, delay: self.tip_delay(),
                                    Button {
                                        name: pen_btn,
                                        style: tool_style(&self.palette, self.is_pen()),
                                        click => self.select_pen(),
                                        Svg { .., style: glyph_slot(self.pen_colour()), source: self.icon(Icon::Pen), fit: PictureFit::Contain }
                                    }
                                    Column { style: tip_box(&self.palette),
                                        Text { style: tip_text(&self.palette), "Pen (click again to close)" }
                                    }
                                }
                                Tooltip { side: Side::Above, delay: self.tip_delay(),
                                    Button {
                                        name: arrow_btn,
                                        style: tool_style(&self.palette, self.is_arrow()),
                                        click => self.select_arrow(),
                                        Svg { .., style: glyph_slot(self.arrow_colour()), source: self.icon(Icon::Arrow), fit: PictureFit::Contain }
                                    }
                                    Column { style: tip_box(&self.palette),
                                        Text { style: tip_text(&self.palette), "Arrow" }
                                    }
                                }
                                Tooltip { side: Side::Above, delay: self.tip_delay(),
                                    Button {
                                        name: box_btn,
                                        style: tool_style(&self.palette, self.is_box()),
                                        click => self.select_box(),
                                        Svg { .., style: glyph_slot(self.box_colour()), source: self.icon(Icon::Box), fit: PictureFit::Contain }
                                    }
                                    Column { style: tip_box(&self.palette),
                                        Text { style: tip_text(&self.palette), "Box" }
                                    }
                                }
                                Column { style: drawer_sep(&self.palette) }
                                Button { style: swatch_btn(0, self.ink_is_0(), &self.palette), click => self.pick_ink_0() }
                                Button { style: swatch_btn(1, self.ink_is_1(), &self.palette), click => self.pick_ink_1() }
                                Button { style: swatch_btn(2, self.ink_is_2(), &self.palette), click => self.pick_ink_2() }
                                Button { style: swatch_btn(3, self.ink_is_3(), &self.palette), click => self.pick_ink_3() }
                            }
                            Tooltip { side: Side::Above, delay: self.tip_delay(),
                                Button {
                                    name: pin_btn,
                                    style: tool_style(&self.palette, self.is_pick()),
                                    click => self.toggle_pick(),
                                    Svg { .., style: glyph_slot(self.pick_colour()), source: self.icon(Icon::Pick), fit: PictureFit::Contain }
                                }
                                Column { style: tip_box(&self.palette),
                                    Text { style: tip_text(&self.palette), "Drop spatial pin (:pin_N:)" }
                                }
                            }
                            Tooltip { side: Side::Above, delay: self.tip_delay(),
                                Button {
                                    name: inspect_btn,
                                    style: tool_style(&self.palette, self.is_inspect()),
                                    click => self.toggle_inspect(),
                                    Svg { .., style: glyph_slot(self.inspect_colour()), source: self.icon(Icon::Inspect), fit: PictureFit::Contain }
                                }
                                Column { style: tip_box(&self.palette),
                                    Text { style: tip_text(&self.palette), "Inspect UI / actor (hold Alt or click to toggle)" }
                                }
                            }
                            Tooltip { show: self.has_markup(), side: Side::Above, delay: self.tip_delay(),
                                Button {
                                    name: clear_btn,
                                    style: tool_style(&self.palette, false),
                                    click => self.clear_markup(),
                                    Svg { .., style: glyph_slot(self.fold_colour()), source: self.icon(Icon::Clear), fit: PictureFit::Contain }
                                }
                                Column { style: tip_box(&self.palette),
                                    Text { style: tip_text(&self.palette), "Clear paint & pins" }
                                }
                            }
                            Column { style: spacer }
                            Tooltip { side: Side::Above, delay: self.tip_delay(),
                                Button {
                                    name: send_btn,
                                    style: submit_style(&self.palette, self.ready_to_send()),
                                    click => self.submitted(),
                                    Svg { .., style: glyph_slot(self.submit_colour()), source: self.icon(Icon::Send), fit: PictureFit::Contain }
                                }
                                Column { style: tip_box(&self.palette),
                                    Text { style: tip_text(&self.palette), "Send with attached markup (Enter)" }
                                }
                            }
                        }
                    }
                }

                Column { show: self.shows_chat_below(), style: chat_stage(self.card_width()),
                    Scroll { ..,
                        name: chat_col_below,
                        show: self.shows_chat_scroll(),
                        style: chat_scroll(&self.palette, self.card_width(), self.chat_max_height()),
                        keeps: Keeps::End,
                        selects: Selects::Texts,
                        Column { name: chat_list_below, style: chat_list, items: self.chat_items() as msg key msg.id,
                            Row { style: chat_row(msg.is_user),
                                Column { show: msg.is_partner, style: stamp_slot,
                                    Stack { style: mini_blossom,
                                        Svg { .., style: stamp_layer(MINI_STAMP, HANKO_VERMILION), source: self.mini_seal(), fit: PictureFit::Contain }
                                        Svg { style: stamp_layer(MINI_STAMP, SAKURA_ROSE), source: self.blossom(), fit: PictureFit::Contain, angle: self.msg_bloom_angle(msg.swirling) }
                                        Svg { style: stamp_layer(MINI_STAMP, STAMP_PLUM), source: self.stamens(), fit: PictureFit::Contain, angle: self.msg_heart_angle(msg.swirling) }
                                    }
                                }
                                Column { style: msg_bubble(&self.palette, msg.is_user, self.card_width()),
                                    Column { show: self.chat_is_rendered(), style: md_bubble_body,
                                        Markdown {
                                            blocks: msg.blocks,
                                            prose: self.prose_style(),
                                            images: self.empty_images(),
                                            link => self.link_clicked(),
                                        }
                                    }
                                    Text { show: self.chat_is_raw(), style: bubble_text(&self.palette), text: msg.text }
                                    Row { style: bubble_meta,
                                        Column { show: msg.has_attachments, style: attach_badge(&self.palette),
                                            Text { style: attach_text(&self.palette), text: msg.attachments }
                                        }
                                        Tooltip { side: Side::Above, delay: self.tip_delay(),
                                            Text { style: time_label(&self.palette), text: msg.time_ago }
                                            Column { style: tip_box(&self.palette),
                                                Text { style: tip_text(&self.palette), text: msg.exact_time }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Row { style: chat_controls,
                        Column { style: spacer }
                        Button { name: chat_md_below, style: chat_md_style(&self.palette, self.chat_is_rendered()), click => self.toggle_chat_markdown(),
                            Text { style: chat_md_text_style(&self.palette, self.chat_is_rendered()), "MD" }
                        }
                        Button { name: chat_hide_below, style: chat_chip(&self.palette), click => self.toggle_chat(),
                            Text { style: chat_chip_text(&self.palette), "{self.chat_toggle_label()}" }
                        }
                    }
                }
            }
        }
        Column { show: self.state.visibility() == Visibility::Minimized, style: pill_dock_for(self.anchor, self.ui.logical_size()),
            Column { style: pill_halo(&self.palette),
                PillDrag { name: pill_btn, style: pill(&self.palette), action => self.on_canvas(),
                    Stack { style: mini_blossom,
                        Svg { .., style: stamp_layer(MINI_STAMP, HANKO_VERMILION), source: self.mini_seal(), fit: PictureFit::Contain }
                        Svg { style: stamp_layer(MINI_STAMP, SAKURA_ROSE), source: self.blossom(), fit: PictureFit::Contain, angle: self.bloom_angle() }
                        Svg { style: stamp_layer(MINI_STAMP, STAMP_PLUM), source: self.stamens(), fit: PictureFit::Contain, angle: self.heart_angle() }
                    }
                }
            }
        }
        InspectOverlay {
            style: whole,
            active: self.is_inspect(),
            targets: self.inspect_targets(),
            drag_pos: self.drag_pos,
            drag_target: self.drag_target,
            action => self.on_canvas(),
        }
    }
}

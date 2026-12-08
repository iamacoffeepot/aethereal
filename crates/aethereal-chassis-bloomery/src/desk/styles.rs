//! The desk's own layouts, coloured from the design system's Bloom palette (ADR-0060).

use super::canvas::{DockAnchor, INKS, dock_gutters};
use super::{Placement, ToolStatus};
use aethereal_lattice::palette::{Ink, Palette, Surface};
use aethereal_lattice::styles::{gap, mono, pad, prose as lattice_prose, surfaced};
use aethereal_math::Vec2;
use aethereal_render::text::{Colour, Font};
use aethereal_ui::markdown::{Inks, Prose};
use aethereal_ui::prelude::*;

/// Soft sakura-blush tint for the idle send button so it reads clearly as a button, distinct from the input well.
/// Clean bright warm-paper input well (`#fbf7f2`) so dark ink text pops effortlessly against it.
const INPUT_BG: Colour = Colour::opaque(0.964, 0.928, 0.888);
/// Distinct warm-iron input border (`#948b83`) giving the well crisp definition inside the porcelain card.
const INPUT_EDGE: Colour = Colour::opaque(0.296, 0.258, 0.226);
/// Deep sumi-ink charcoal (`#141013`) for crisp, effortless reading inside the input box.
const INPUT_INK: Colour = Colour::opaque(0.007, 0.005, 0.006);
/// Readable warm espresso-slate (`#59514b`) for the "Begin..." placeholder.
const PLACEHOLDER_INK: Colour = Colour::opaque(0.100, 0.083, 0.071);

const SEND_IDLE_BG: Colour = Colour::opaque(0.825, 0.725, 0.758);
/// Soft plum border for the idle send button.
const SEND_IDLE_EDGE: Colour = Colour::opaque(0.555, 0.405, 0.472);
/// Rich hanko plum-iron fill for the active send button and active toolbar buttons (`#6e3f5a`).
const PLUM_ACTIVE: Colour = Colour::opaque(0.155, 0.049, 0.102);
/// Warm forged-iron fill for active utility toggles like `MD` so Hanko plum stays distinctive for Send.
const IRON_ACTIVE: Colour = Colour::opaque(0.052, 0.044, 0.040);
/// Soft warm-stone surface for right-aligned User bubbles so turns separate cleanly from bright Partner bubbles.
const USER_BUBBLE_BG: Colour = Colour::opaque(0.840, 0.790, 0.735);

/// Warm hanko vermilion (`#c8432f`) for the seal's frame.
pub const HANKO_VERMILION: Colour = Colour::opaque(0.578, 0.056, 0.028);
/// Sakura rose (`#d65a8f`) for the seal's blossom.
pub const SAKURA_ROSE: Colour = Colour::opaque(0.672, 0.102, 0.274);
/// Plum iron (`#6e3f5a`) for the blossom's heart and stamens.
pub const STAMP_PLUM: Colour = PLUM_ACTIVE;
/// The hero stamp's side, centred over the line while the desk is inert.
pub const HERO_STAMP: f32 = 58.0;
/// The mini stamp's side, beside the partner's turns and in the folded pill.
pub const MINI_STAMP: f32 = 26.0;
/// The thinking row's stamp side: a little smaller than a reply's, so the working seal sits quietly beside its words.
pub const THINKING_STAMP: f32 = 24.0;
/// Barely blushed washi paper (`#f4ecea`) behind the thinking row's words, a breath warmer than the sheet around it.
const THINKING_WASH: Colour = Colour::opaque(0.905, 0.838, 0.823);
/// Muted dusty rose (`#c9a3a8`) edging the thinking row's bubble: there, without the bright rose of the seal.
const THINKING_EDGE: Colour = Colour::opaque(0.584, 0.366, 0.392);
/// Muted rose-plum (`#a86f7e`) for the thinking row's dots, whose ink breathes as `thinking::strength` says.
pub const THINKING_DOT: Colour = Colour::opaque(0.392, 0.159, 0.209);
/// The thinking row's bubble's least width and height: room for its dots and words, and no more.
pub const THINKING_BUBBLE: Vec2 = Vec2::new(128.0, 30.0);
/// The side of the fold chevron leading a tool group's header.
pub const CHEVRON_SIDE: f32 = 12.0;
/// Sage ink (`#5f8a62`) for a call that completed.
const CALL_DONE: Colour = Colour::opaque(0.114, 0.254, 0.122);
/// Warm amber ink (`#c98a2b`) for a call still running.
const CALL_RUNNING: Colour = Colour::opaque(0.584, 0.254, 0.025);
/// The indent of a tool group or a note, so it lines up with the reply bubbles beside their stamps.
const ASIDE_INDENT: f32 = MINI_STAMP + 8.0;
/// Subtle warm-iron drop halo behind floating surfaces so they lift unmistakably off the soft stone ground.
const HALO_OPACITY: f32 = 0.20;

aethereal_ui::style! {
    /// The whole window, drawing nothing, so the pointer passes through to the board beneath.
    pub whole { width: Length::Share(1.0), height: Length::Share(1.0) }

    /// Zero-sized transparent preload slot keeping the AA brush disc texture uploaded on the GPU.
    pub brush_preload { width: Length::Pixels(0.0), height: Length::Pixels(0.0), colour: Colour::CLEAR }

    /// Inert opening layout: optically centered in the window (slightly above mathematical middle).
    pub center_stage {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        justify_content: Distribute::Center,
        align_items: Alignment::Center,
        gap: gap(0.0, 18.0),
        padding: pad(24.0, 24.0, 24.0, 84.0),
    }

    /// Active docked layout: settled along the foot of the window.
    pub bar_dock {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        justify_content: Distribute::End,
        align_items: Alignment::Center,
        padding: pad(24.0, 24.0, 24.0, 14.0),
    }

    /// Docked column holding the floating waiting stamp ledge, card, and slim centered fold tab underneath.
    pub docked_stack {
        align_items: Alignment::Center,
        gap: gap(0.0, 4.0),
        shrink: 0.0,
    }

    /// Folded pill layout tucked directly at the bottom center, right beneath where the bar lives.
    pub pill_dock {
        width: Length::Share(1.0),
        height: Length::Share(1.0),
        justify_content: Distribute::End,
        align_items: Alignment::Center,
        padding: pad(20.0, 20.0, 20.0, 14.0),
    }

    /// Soft warm-iron halo ring giving the floating card clear depth against the textured stone ground.
    pub halo(p: &Palette) {
        radius: 20.0,
        padding: pad(3.0, 3.0, 3.0, 3.0),
        shrink: 0.0,
        background: p.faded(Ink::Dim, HALO_OPACITY),
    }

    /// The 2-tier floating composer card: 3-dot grip handle along top rim, full-width input, and inline tool row.
    pub card(p: &Palette, card_w: f32): surfaced(p, Surface::Raised, Ink::Divider) {
        width: Length::Pixels(card_w),
        radius: 17.0,
        padding: pad(12.0, 12.0, 4.0, 8.0),
        gap: gap(0.0, 6.0),
        align_items: Alignment::Stretch,
    }

    /// Tactile top 3-dot drag handle filling the center of `card_rim`.
    pub grip_slot {
        grow: 1.0,
        height: Length::Pixels(14.0),
    }
    /// Top rim row inside the composer card: centered 3-dot grip with optional top-right minimize icon (Option 3).
    pub card_rim {
        width: Length::Share(1.0),
        height: Length::Pixels(14.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Unified high-contrast input well: bright warm paper holding the editable line or rendered Markdown on the left
    /// and the sleek `MD` mode toggle embedded cleanly inside the top-right corner.
    pub input_well {
        width: Length::Share(1.0),
        background: INPUT_BG,
        border: Border { width: 1.0, colour: INPUT_EDGE },
        radius: 10.0,
        padding: pad(10.0, 6.0, 5.0, 5.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
    }

    /// Permanent body column inside `input_well` so switching between raw edit and rendered Markdown keeps the
    /// embedded `MD` button locked to the exact same pixel position.
    pub well_body {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        min_height: Length::Pixels(22.0),
        align_items: Alignment::Stretch,
    }

    /// The line and its placeholder, laid one over the other, filling `well_body`.
    pub field { width: Length::Share(1.0), align_items: Alignment::Stretch }

    /// Bare borderless text input sitting flush inside `well_body`.
    pub prompt_input {
        width: Length::Share(1.0),
        font_size: 13.0,
        colour: INPUT_INK,
        padding: pad(0.0, 0.0, 3.0, 3.0),
    }

    /// Readable placeholder aligned cleanly with the input box's inner text origin in both raw and rendered modes.
    pub placeholder {
        font_size: 13.0,
        colour: PLACEHOLDER_INK,
        padding: pad(0.0, 0.0, 3.0, 3.0),
    }

    /// Scrollable rendered Markdown preview box bounded to match `prompt_input`'s 6-line cap.
    pub md_preview_scroll(p: &Palette) {
        width: Length::Share(1.0),
        min_height: Length::Pixels(22.0),
        max_height: Length::Pixels(160.0),
        colour: p.ink(Ink::Dim),
    }

    /// Bare rendered Markdown preview surface sitting flush inside `md_preview_scroll`.
    pub md_preview {
        width: Length::Share(1.0),
        min_height: Length::Pixels(22.0),
        align_items: Alignment::Stretch,
    }

    /// Full-width wrapper around rendered Markdown blocks when non-empty.
    pub md_body {
        width: Length::Share(1.0),
        padding: pad(0.0, 0.0, 2.0, 2.0),
        align_items: Alignment::Stretch,
    }

    /// Sleek embedded `MD` badge inside the text box at rest (rendered preview active).
    pub md_idle(p: &Palette) {
        width: Length::Pixels(28.0),
        height: Length::Pixels(21.0),
        radius: 5.5,
        background: p.surface(Surface::Raised),
        border: Border { width: 1.0, colour: INPUT_EDGE },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Sleek embedded `MD` badge inside the text box when editing raw Markdown: warm forged-iron charcoal.
    pub md_active(_p: &Palette) {
        width: Length::Pixels(28.0),
        height: Length::Pixels(21.0),
        radius: 5.5,
        background: IRON_ACTIVE,
        border: Border { width: 1.0, colour: IRON_ACTIVE },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Label inside the embedded `MD` toggle badge.
    pub md_label(active: bool, p: &Palette) {
        font_size: 9.5,
        colour: if active { p.surface(Surface::Raised) } else { p.ink(Ink::Dim) },
    }

    /// Bottom action row inside the composer card: Paint + Picker cluster on left, Send button on right.
    pub composer_bar {
        width: Length::Share(1.0),
        align_items: Alignment::Center,
        gap: gap(6.0, 0.0),
    }

    /// Inline pop-out paint drawer holding Pen/Arrow/Box selector and color swatches.
    pub paint_drawer(p: &Palette): surfaced(p, Surface::Sheet, Ink::Divider) {
        radius: 10.0,
        padding: pad(4.0, 6.0, 3.0, 3.0),
        gap: gap(4.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    /// Flexible spacer pushing the send button cleanly to the trailing edge.
    pub spacer { grow: 1.0 }

    /// Quiet inline tool button at rest with a crisp warm-iron outline.
    pub tool_idle(p: &Palette) {
        width: Length::Pixels(26.0),
        height: Length::Pixels(26.0),
        radius: 7.0,
        background: p.surface(Surface::Raised),
        border: Border { width: 1.0, colour: INPUT_EDGE },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Active inline tool button highlighted in Hanko plum.
    pub tool_active(_p: &Palette) {
        width: Length::Pixels(26.0),
        height: Length::Pixels(26.0),
        radius: 8.0,
        background: PLUM_ACTIVE,
        border: Border { width: 1.0, colour: PLUM_ACTIVE },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Tiny divider dot between tool icons and ink swatches inside the pop-out paint drawer.
    pub drawer_sep(p: &Palette) {
        width: Length::Pixels(1.0),
        height: Length::Pixels(14.0),
        background: p.ink(Ink::Divider),
        shrink: 0.0,
    }

    /// Swatch dot button inside the pop-out paint drawer.
    pub swatch_btn(ink_idx: usize, selected: bool, p: &Palette) {
        width: Length::Pixels(16.0),
        height: Length::Pixels(16.0),
        radius: 8.0,
        background: INKS[ink_idx.min(INKS.len() - 1)],
        border: Border {
            width: if selected { 2.0 } else { 1.0 },
            colour: if selected { p.ink(Ink::Text) } else { p.ink(Ink::Divider) },
        },
        shrink: 0.0,
    }

    /// Circular send button when empty: soft sakura-blush tint & distinct round shape apart from square tool buttons.
    pub submit_idle(_p: &Palette) {
        width: Length::Pixels(30.0),
        height: Length::Pixels(30.0),
        radius: 15.0,
        background: SEND_IDLE_BG,
        border: Border { width: 1.0, colour: SEND_IDLE_EDGE },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Circular send button once words or markup are ready: rich hanko plum seal matching the cherry blossom.
    pub submit_ready(_p: &Palette) {
        width: Length::Pixels(30.0),
        height: Length::Pixels(30.0),
        radius: 15.0,
        background: PLUM_ACTIVE,
        border: Border { width: 1.0, colour: PLUM_ACTIVE },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Whisper-thin halo about the centered fold tab tucked underneath the card.
    pub fold_halo(p: &Palette) {
        radius: 7.0,
        padding: pad(1.0, 1.0, 1.0, 1.0),
        shrink: 0.0,
        background: p.faded(Ink::Dim, HALO_OPACITY),
    }

    /// Slim pull-tab centered beneath the docked card so it feels attached and understated.
    pub fold(p: &Palette): surfaced(p, Surface::Raised, Ink::Divider) {
        width: Length::Pixels(46.0),
        height: Length::Pixels(12.0),
        radius: 6.0,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Soft halo ring about the folded icon-only stamp pill.
    pub pill_halo(p: &Palette) {
        radius: 17.0,
        padding: pad(3.0, 3.0, 3.0, 3.0),
        shrink: 0.0,
        background: p.faded(Ink::Dim, HALO_OPACITY),
    }

    /// The folded desk pill: icon-only cherry blossom stamp button centered along the bottom edge.
    pub pill(p: &Palette): surfaced(p, Surface::Raised, Ink::Divider) {
        width: Length::Pixels(42.0),
        height: Length::Pixels(42.0),
        radius: 14.0,
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Wrapper column rising directly above/below the docked composer card for chat controls and scrollable thread.
    pub chat_stage(card_w: f32) {
        width: Length::Pixels(card_w),
        gap: gap(0.0, 5.0),
        padding: pad(0.0, 0.0, 0.0, 4.0),
        align_items: Alignment::Stretch,
        shrink: 0.0,
    }

    /// Quiet micro-control strip tucked at the top-right edge of the chat column (`Hide chat` / `Clear`).
    pub chat_controls {
        width: Length::Share(1.0),
        gap: gap(5.0, 0.0),
        align_items: Alignment::Center,
        padding: pad(2.0, 2.0, 0.0, 0.0),
        shrink: 0.0,
    }

    /// Subtle pill button for toggling raw MD, hiding, or clearing the conversation column.
    pub chat_chip(p: &Palette) {
        height: Length::Pixels(20.0),
        radius: 10.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: p.surface(Surface::Raised),
        border: Border { width: 1.0, colour: INPUT_EDGE },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Active dark forged-iron pill button (e.g. when chat `MD` raw mode is toggled on).
    pub chat_chip_active(_p: &Palette) {
        height: Length::Pixels(20.0),
        radius: 10.0,
        padding: pad(8.0, 8.0, 0.0, 0.0),
        background: IRON_ACTIVE,
        border: Border { width: 1.0, colour: IRON_ACTIVE },
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    /// Caption inside chat micro-control pills.
    pub chat_chip_text(p: &Palette): mono(p, Ink::Dim) { font_size: 10.0 }

    /// Light caption inside active dark forged-iron chat micro-control pills.
    pub chat_chip_text_active(p: &Palette): mono(p, Ink::Text) {
        font_size: 10.0,
        colour: p.surface(Surface::Raised),
    }

    /// Transparent virtualized vertical scroll column: shrinks cleanly to 1-2 short bubbles, then caps at `max_h`.
    pub chat_scroll(p: &Palette, card_w: f32, max_h: f32) {
        width: Length::Pixels(card_w),
        max_height: Length::Pixels(max_h),
        gap: gap(0.0, 8.0),
        padding: pad(2.0, 10.0, 2.0, 4.0),
        align_items: Alignment::Stretch,
        colour: p.ink(Ink::Dim),
        shrink: 0.0,
    }

    /// One turn row: right-aligned for User, left-aligned with top-anchored partner emblem for Partner.
    pub chat_row(is_user: bool) {
        width: Length::Share(1.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Start,
        justify_content: if is_user { Distribute::End } else { Distribute::Start },
        shrink: 0.0,
    }

    /// Top-aligned partner emblem slot (`padding_top: 4px` aligns optically with line 1 of short AND tall bubbles!).
    pub stamp_slot {
        padding: pad(0.0, 0.0, 4.0, 0.0),
        shrink: 0.0,
    }

    /// One chat bubble: warm stone for User, crisp porcelain for Partner, strictly bounded & wrapping cleanly.
    pub msg_bubble(p: &Palette, is_user: bool, card_w: f32) {
        max_width: Length::Pixels(if is_user { (card_w - 120.0).max(160.0) } else { (card_w - 56.0).max(180.0) }),
        radius: 13.0,
        background: if is_user { USER_BUBBLE_BG } else { p.surface(Surface::Raised) },
        border: Border { width: 1.0, colour: INPUT_EDGE },
        padding: pad(11.0, 12.0, 8.0, 8.0),
        gap: gap(0.0, 6.0),
        align_items: Alignment::Start,
        shrink: 1.0,
    }

    /// Main wrapping raw text inside chat bubbles (explicit `Flow::Wraps` overriding `mono`'s single-line `Stays`).
    pub bubble_text(p: &Palette): mono(p, Ink::Text) {
        font_size: 12.0,
        text_flow: Flow::BreakWord,
        max_width: Length::Share(1.0),
    }

    /// Wrapper holding rendered Markdown inside a chat bubble.
    pub md_bubble_body {
        max_width: Length::Share(1.0),
        align_items: Alignment::Stretch,
    }

    /// Subtle attachment pill inside the floating bubble (e.g. `2 strokes · 1 pin`).
    pub attach_badge(p: &Palette): surfaced(p, Surface::Sheet, Ink::Divider) {
        radius: 8.0,
        padding: pad(6.0, 6.0, 2.0, 2.0),
        shrink: 0.0,
    }

    /// Caption text inside the attachment badge.
    pub attach_text(p: &Palette): mono(p, Ink::Dim) { font_size: 10.5 }

    /// Quiet footer row at the foot of a chat bubble holding any attachment pill and the relative timestamp.
    pub bubble_meta {
        width: Length::Share(1.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
        justify_content: Distribute::End,
        shrink: 0.0,
    }

    /// Subtle muted relative timestamp (`just now`, `2m ago`) with exact UTC shown on hover.
    pub time_label(p: &Palette): mono(p, Ink::Dim) { font_size: 9.5 }

    /// Crisp hover tooltip surface matching the Bloom palette.
    pub tip_box(p: &Palette): surfaced(p, Surface::Raised, Ink::Divider) {
        radius: 8.0,
        padding: pad(8.0, 8.0, 4.0, 4.0),
        shrink: 0.0,
    }

    /// Hover tooltip text.
    pub tip_text(p: &Palette): mono(p, Ink::Dim) { font_size: 11.0 }

    /// A call's tooltip: the tool's raw name and how it stands, over its input.
    pub tool_tip(p: &Palette): tip_box(p) { gap: gap(0.0, 3.0), max_width: Length::Pixels(420.0) }

    /// Fixed slot for an 11×11 toolbar glyph, tinted `ink`.
    pub glyph_slot(ink: Colour) { width: Length::Pixels(11.0), height: Length::Pixels(11.0), colour: ink, shrink: 0.0 }

    /// Slim slot for the fold chevron inside the thin pull-tab.
    pub fold_glyph_slot { width: Length::Pixels(9.0), height: Length::Pixels(7.0), shrink: 0.0 }

    /// Hero cherry blossom emblem slot (`58×58`).
    pub hero_blossom { width: Length::Pixels(HERO_STAMP), height: Length::Pixels(HERO_STAMP), shrink: 0.0 }

    /// The thinking row: its swirling stamp beside the bubble of pulsing dots and words, laid like a reply.
    pub thinking_row {
        width: Length::Share(1.0),
        gap: gap(8.0, 0.0),
        align_items: Alignment::Center,
        padding: pad(2.0, 10.0, 3.0, 2.0),
        shrink: 0.0,
    }

    /// The thinking row's stamp slot.
    pub thinking_blossom { width: Length::Pixels(THINKING_STAMP), height: Length::Pixels(THINKING_STAMP), shrink: 0.0 }

    /// The thinking row's bubble: washi paper edged in muted rose, compact as a reply's meta line.
    pub thinking_bubble(p: &Palette) {
        min_width: Length::Pixels(THINKING_BUBBLE.x),
        min_height: Length::Pixels(THINKING_BUBBLE.y),
        radius: 12.0,
        background: THINKING_WASH,
        border: Border { width: 1.0, colour: THINKING_EDGE },
        padding: pad(12.0, 14.0, 6.0, 6.0),
        gap: gap(6.0, 0.0),
        align_items: Alignment::Center,
        colour: p.ink(Ink::Text),
        shrink: 0.0,
    }

    /// One of the thinking row's three dots, inked `ink` as its pulse stands.
    pub thinking_dot(ink: Colour) {
        width: Length::Pixels(6.0),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: ink,
        shrink: 0.0,
    }

    /// The thinking row's three dots, close together.
    pub thinking_dots { gap: gap(4.0, 0.0), align_items: Alignment::Center, shrink: 0.0 }

    /// The thinking row's words, a little under the reply's body size, in its ink.
    pub thinking_text {
        font: Font::Sans,
        font_size: 12.5,
        colour: INPUT_INK,
        padding: pad(2.0, 0.0, 0.0, 0.0),
        shrink: 0.0,
    }

    /// The slot of a tool group or a note, indented to line up with the reply bubbles.
    pub aside_slot(card_w: f32) {
        max_width: Length::Pixels((card_w - 56.0).max(180.0)),
        padding: pad(ASIDE_INDENT, 0.0, 0.0, 0.0),
        align_items: Alignment::Start,
        shrink: 1.0,
    }

    /// A group of the agent's tool calls: a quiet sheet beneath the reply bubbles' porcelain.
    pub tool_group(p: &Palette): surfaced(p, Surface::Sheet, Ink::Divider) {
        radius: 10.0,
        padding: pad(8.0, 10.0, 5.0, 5.0),
        gap: gap(0.0, 4.0),
        align_items: Alignment::Stretch,
        shrink: 1.0,
    }

    /// A tool group's header, pressed to open or fold its list: a button holding [`tool_header_row`].
    pub tool_header { padding: pad(0.0, 4.0, 1.0, 1.0), radius: 6.0 }

    /// The chevron and words of a tool group's header, side by side with a clear gap so the chevron never sits over
    /// the words: a `Button` stacks what it holds, so the header lays them out in this row within it.
    pub tool_header_row { gap: gap(7.0, 0.0), align_items: Alignment::Center }

    /// The fold chevron leading a tool group's header, tinted `ink`.
    pub tool_chevron(ink: Colour) {
        width: Length::Pixels(CHEVRON_SIDE),
        height: Length::Pixels(CHEVRON_SIDE),
        colour: ink,
        shrink: 0.0,
    }

    /// A tool group's header words.
    pub tool_header_text(p: &Palette): mono(p, Ink::Dim) { font_size: 11.0 }

    /// An open tool group's list of calls, indented under the header's words.
    pub tool_list { gap: gap(0.0, 3.0), padding: pad(CHEVRON_SIDE + 7.0, 0.0, 0.0, 2.0), align_items: Alignment::Stretch }

    /// One call's row: its status dot, what it does, and its status word at the end.
    pub tool_row { gap: gap(6.0, 0.0), align_items: Alignment::Center }

    /// The dot leading a call's row, inked as the call stands.
    pub tool_dot(status: ToolStatus) {
        width: Length::Pixels(6.0),
        height: Length::Pixels(6.0),
        radius: 3.0,
        background: call_ink(status),
        shrink: 0.0,
    }

    /// What a call does, in a person's words, in its row.
    pub tool_name(p: &Palette): mono(p, Ink::Text) { font_size: 11.0, shrink: 1.0 }

    /// A call's status word, inked as the call stands.
    pub tool_word(status: ToolStatus) { font: Font::Mono, font_size: 10.0, colour: call_ink(status), shrink: 0.0 }

    /// A call's input in its tooltip, under the tool's raw name.
    pub tip_detail(p: &Palette): mono(p, Ink::Faint) { font_size: 10.0 }

    /// A muted note the desk adds itself, as a turn that ended with nothing to show.
    pub note_text(p: &Palette): mono(p, Ink::Dim) { font_size: 11.0, padding: pad(2.0, 0.0, 2.0, 2.0) }

    /// Mini cherry blossom emblem slot (`26×26`) above the bar and inside the folded pill.
    pub mini_blossom { width: Length::Pixels(MINI_STAMP), height: Length::Pixels(MINI_STAMP), shrink: 0.0 }

    /// One silhouette of the hanko stamp, `side` across, tinted `ink`, laid over the others in its slot.
    pub stamp_layer(side: f32, ink: Colour) {
        width: Length::Pixels(side),
        height: Length::Pixels(side),
        colour: ink,
        shrink: 0.0,
    }
}

/// The ink a call standing at `status` is marked in: amber while it runs, sage once done, vermilion when it failed, and
/// the stamp's plum when it was denied permission, so a refusal reads apart from a failure.
#[must_use]
pub const fn call_ink(status: ToolStatus) -> Colour {
    match status {
        ToolStatus::Running => CALL_RUNNING,
        ToolStatus::Done => CALL_DONE,
        ToolStatus::Failed => HANKO_VERMILION,
        ToolStatus::Denied => STAMP_PLUM,
    }
}

/// Selects the open stage layout style from `placement` and the active flex-grid `anchor`.
#[must_use]
pub fn stage_style(placement: Placement, anchor: DockAnchor, viewport: Vec2) -> Style {
    let (gx, gt, gb) = dock_gutters(viewport.x, viewport.y);
    match placement {
        Placement::Centered => Style { padding: pad(gx, gx, gt, 84.0), ..center_stage() },
        Placement::Docked => {
            let (justify_content, align_items) = match anchor {
                DockAnchor::BottomCenter => (Distribute::End, Alignment::Center),
                DockAnchor::BottomLeft => (Distribute::End, Alignment::Start),
                DockAnchor::BottomRight => (Distribute::End, Alignment::End),
                DockAnchor::TopCenter => (Distribute::Start, Alignment::Center),
                DockAnchor::LeftCenter => (Distribute::Center, Alignment::Start),
                DockAnchor::RightCenter => (Distribute::Center, Alignment::End),
            };
            Style { justify_content, align_items, padding: pad(gx, gx, gt, gb), ..bar_dock() }
        }
    }
}

/// Selects the collapsed stamp pill layout style matching the active flex-grid `anchor`.
#[must_use]
pub fn pill_dock_for(anchor: DockAnchor, viewport: Vec2) -> Style {
    let (gx, gt, gb) = dock_gutters(viewport.x, viewport.y);
    let (justify_content, align_items) = match anchor {
        DockAnchor::BottomCenter => (Distribute::End, Alignment::Center),
        DockAnchor::BottomLeft => (Distribute::End, Alignment::Start),
        DockAnchor::BottomRight => (Distribute::End, Alignment::End),
        DockAnchor::TopCenter => (Distribute::Start, Alignment::Center),
        DockAnchor::LeftCenter => (Distribute::Center, Alignment::Start),
        DockAnchor::RightCenter => (Distribute::Center, Alignment::End),
    };
    Style { justify_content, align_items, padding: pad(gx, gx, gt, gb), ..pill_dock() }
}

/// Selects the trailing send button style from `ready`.
#[must_use]
pub fn submit_style(palette: &Palette, ready: bool) -> Style {
    if ready {
        submit_ready(palette)
    } else {
        submit_idle(palette)
    }
}

/// Selects an inline toolbar button's style from `active`.
#[must_use]
pub fn tool_style(palette: &Palette, active: bool) -> Style {
    if active {
        tool_active(palette)
    } else {
        tool_idle(palette)
    }
}

/// Selects the `MD` toggle pill style from `editing_markdown`.
#[must_use]
pub fn md_style(palette: &Palette, editing_markdown: bool) -> Style {
    if editing_markdown {
        md_active(palette)
    } else {
        md_idle(palette)
    }
}

/// Selects the chat `MD` toggle pill style from `raw`.
#[must_use]
pub fn chat_md_style(palette: &Palette, raw: bool) -> Style {
    if raw {
        chat_chip_active(palette)
    } else {
        chat_chip(palette)
    }
}

/// Selects the chat `MD` toggle label style from `raw`.
#[must_use]
pub fn chat_md_text_style(palette: &Palette, raw: bool) -> Style {
    if raw {
        chat_chip_text_active(palette)
    } else {
        chat_chip_text(palette)
    }
}

/// Bloom-tailored Markdown prose: crisp Sans body in deep sumi-ink, unmistakable Hanko-plum monospace inline `` `code` ``,
/// and warm stone framed code blocks so rendered Markdown pops cleanly on light porcelain surfaces.
#[must_use]
pub fn bloom_prose(palette: &Palette) -> Prose {
    let base = lattice_prose(palette).inks().clone();
    let body =
        Style { font: Font::Sans, font_size: 13.0, colour: INPUT_INK, text_flow: Flow::Wraps, ..Style::default() };
    let heading = |size: f32| Style {
        font: Font::Sans,
        font_size: size,
        colour: INPUT_INK,
        text_flow: Flow::Wraps,
        ..Style::default()
    };
    let code =
        Style { font: Font::Mono, font_size: 12.0, colour: INPUT_INK, text_flow: Flow::Wraps, ..Style::default() };

    Prose::new(Inks {
        document: Style { gap: gap(0.0, 5.0), padding: pad(0.0, 0.0, 0.0, 0.0), ..Style::default() },
        paragraph: body.clone(),
        headings: [heading(17.0), heading(15.0), heading(13.5)],
        code_panel: Style {
            min_width: Length::Pixels(240.0),
            width: Length::Share(1.0),
            padding: pad(8.0, 8.0, 6.0, 6.0),
            background: palette.surface(Surface::Sheet),
            border: Border { width: 1.0, colour: INPUT_EDGE },
            radius: 7.0,
            ..Style::default()
        },
        code,
        list: Style { gap: gap(0.0, 4.0), ..Style::default() },
        item: Style { gap: gap(6.0, 0.0), align_items: Alignment::Start, ..Style::default() },
        marker: Style { min_width: Length::Pixels(16.0), shrink: 0.0, ..body.clone() },
        table: Style {
            gap: gap(1.0, 1.0),
            background: INPUT_EDGE,
            border: Border { width: 1.0, colour: INPUT_EDGE },
            ..Style::default()
        },
        head_cell: Style {
            padding: pad(6.0, 6.0, 4.0, 4.0),
            background: palette.surface(Surface::Sheet),
            colour: INPUT_INK,
            ..body.clone()
        },
        cell: Style {
            padding: pad(6.0, 6.0, 4.0, 4.0),
            background: palette.surface(Surface::Raised),
            colour: INPUT_INK,
            ..body
        },
        strong: INPUT_INK,
        emphasis: INPUT_INK,
        inline_code: palette.ink(Ink::Lichen),
        ..base
    })
}

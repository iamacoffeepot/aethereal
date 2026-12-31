//! Filterable studio pickers and modal action launchers: fast case-insensitive scoring ([`fuzzy_score`],
//! [`filter_entries`], [`filter_commands`]), [`Combobox`], and [`CommandPalette`] (ADR-0060).
//!
//! [`Combobox`] pairs a searchable [`TextInput`](aethereal_ui::widgets::TextInput) with a scrollable filtered options
//! list inside an elevated popover. [`CommandPalette`] mounts a centered modal launcher (`Side::Center`, `modal: true`,
//! [`Palette::modal_scrim`]) with category/icon display, right-aligned shortcut hints, and `Up`/`Down`/`Enter`/`Escape`
//! keyboard navigation.

use super::Tone;
use crate::icons::Icon;
use crate::palette::{Ink, Palette, Surface};
use crate::styles::{
    DIVIDER_PIXELS, RADIUS_CONTROL_PIXELS, Spacing, button, gap, menu_item, modal_surface, mono_small, pad,
    popover_surface, rule_across, surfaced,
};
use aethereal_data::{Plain, Str, text};
use aethereal_math::Vec2;
use aethereal_render::draw_list::Pointer;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::{Editing, Enter, PictureFit, Scroll, Scrollbar, TextInput};
use aethereal_ui::{
    Arrange, Axis, Draws, Event, Handed, Hears, Input, Key, KeyCode, Laid, Measuring, Offer, Pointing, Raised, Raises,
    Raising, Reads, Shortcut, ShortcutStyle, Stateless, Style, Used, Widget, is_carry_tag,
};

/// Default maximum number of filtered rows rendered in the scrollable window at one time.
pub const DEFAULT_MAX_VISIBLE_RESULTS: u32 = 25;

/// Maximum height of the scrollable option list inside [`Combobox`], in logical pixels.
const COMBOBOX_LIST_MAX_HEIGHT_PIXELS: f32 = 240.0;

/// Maximum height of the scrollable command list inside [`CommandPalette`], in logical pixels.
const PALETTE_LIST_MAX_HEIGHT_PIXELS: f32 = 300.0;

/// Width of the centered [`CommandPalette`] modal card in logical pixels.
const PALETTE_WIDTH_PIXELS: f32 = 480.0;

/// Leading icon size inside [`CommandPalette`] rows and search header, in logical pixels.
const ROW_ICON_PIXELS: f32 = 14.0;

/// Keys intercepted by [`ListNav`] when passed upward from its focused search field.
const LIST_NAV_KEYS: &[&str] = &[KeyCode::ArrowUp.as_str(), KeyCode::ArrowDown.as_str(), KeyCode::Escape.as_str()];

/// Case-insensitive fuzzy / substring match score for `query` against `haystack`.
///
/// Returns `Some(score)` with higher scores ranking earlier (exact > prefix > word-boundary substring > subsequence),
/// or `None` when not all query characters appear in order. An empty or whitespace-only `query` matches everything with
/// score `0`.
#[must_use]
pub fn fuzzy_score(query: &str, haystack: &str) -> Option<u32> {
    let query = query.trim();
    if query.is_empty() {
        return Some(0);
    }
    let q_bytes = query.as_bytes();
    let h_bytes = haystack.as_bytes();
    if q_bytes.len() > h_bytes.len() {
        return None;
    }
    if h_bytes.eq_ignore_ascii_case(q_bytes) {
        return Some(10_000);
    }
    let length_penalty = u32::try_from(h_bytes.len() - q_bytes.len()).unwrap_or(u32::MAX).min(500);
    if h_bytes[..q_bytes.len()].eq_ignore_ascii_case(q_bytes) {
        return Some(8_000 - length_penalty);
    }
    if let Some(position) = find_ascii_substring(h_bytes, q_bytes) {
        let boundary_bonus = if is_word_boundary(h_bytes, position) {
            500
        } else {
            0
        };
        let pos_penalty = u32::try_from(position).unwrap_or(u32::MAX).min(1_000);
        return Some(6_000 + boundary_bonus - pos_penalty - (length_penalty / 2));
    }

    subsequence_score(q_bytes, h_bytes, length_penalty)
}

/// Finds the first ASCII case-insensitive occurrence of `needle` in `haystack`.
fn find_ascii_substring(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    let last_start = haystack.len().checked_sub(needle.len())?;
    for start in 0..=last_start {
        if haystack[start..start + needle.len()].eq_ignore_ascii_case(needle) {
            return Some(start);
        }
    }

    None
}

/// Whether `index` starts a word in `bytes` (index 0, after a separator, or an ASCII camelCase transition).
fn is_word_boundary(bytes: &[u8], index: usize) -> bool {
    if index == 0 {
        return true;
    }
    let prev = bytes[index - 1];
    let curr = bytes[index];
    let after_separator = matches!(prev, b' ' | b'_' | b'-' | b'/' | b':' | b'.');
    let camel_transition = prev.is_ascii_lowercase() && curr.is_ascii_uppercase();

    after_separator || camel_transition
}

/// Scores an ordered case-insensitive subsequence match, rewarding consecutive runs and word boundaries.
fn subsequence_score(query: &[u8], haystack: &[u8], length_penalty: u32) -> Option<u32> {
    let mut score: u32 = 2_000;
    let mut cursor: usize = 0;
    let mut previous_match: Option<usize> = None;
    for &wanted in query {
        let wanted_lower = wanted.to_ascii_lowercase();
        let mut matched_at = None;
        for (index, &byte) in haystack.iter().enumerate().skip(cursor) {
            if byte.to_ascii_lowercase() == wanted_lower {
                matched_at = Some(index);
                break;
            }
        }
        let found = matched_at?;
        if let Some(prev) = previous_match {
            if found == prev + 1 {
                score = score.saturating_add(40);
            } else {
                let gap_penalty = u32::try_from(found - prev).unwrap_or(100).min(100);
                score = score.saturating_sub(gap_penalty);
            }
        } else {
            let start_penalty = u32::try_from(found).unwrap_or(200).min(200);
            score = score.saturating_sub(start_penalty);
        }
        if is_word_boundary(haystack, found) {
            score = score.saturating_add(60);
        }
        previous_match = Some(found);
        cursor = found + 1;
    }

    Some(score.saturating_sub(length_penalty))
}

/// Filters `entries` against `query` case-insensitively and returns matching indices ranked best-first (with stable
/// original-order tie breaking).
#[must_use]
pub fn filter_entries<T: AsRef<str>>(query: &str, entries: &[T]) -> Vec<usize> {
    if query.trim().is_empty() {
        return (0..entries.len()).collect();
    }
    let mut scored: Vec<(u32, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| fuzzy_score(query, entry.as_ref()).map(|score| (score, index)))
        .collect();
    scored.sort_unstable_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));

    scored.into_iter().map(|(_, index)| index).collect()
}

/// Filters [`CommandEntry`] records against `query`, scoring label matches highest, then category and keywords.
#[must_use]
pub fn filter_commands(query: &str, entries: &[CommandEntry]) -> Vec<usize> {
    if query.trim().is_empty() {
        return (0..entries.len()).collect();
    }
    let mut scored: Vec<(u32, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| command_score(query, entry).map(|score| (score, index)))
        .collect();
    scored.sort_unstable_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));

    scored.into_iter().map(|(_, index)| index).collect()
}

/// Computes the best match score for a [`CommandEntry`] across its label, category, and keywords.
fn command_score(query: &str, entry: &CommandEntry) -> Option<u32> {
    let label_score = fuzzy_score(query, entry.label.as_str()).map(|score| score.saturating_add(2_000));
    let category_score = if entry.category.is_empty() {
        None
    } else {
        fuzzy_score(query, entry.category.as_str())
    };
    let keyword_score = if entry.keywords.is_empty() {
        None
    } else {
        fuzzy_score(query, entry.keywords.as_str())
    };

    label_score.into_iter().chain(category_score).chain(keyword_score).max()
}

/// Computes a bounded window `[start..end)` of length at most `max_visible` inside `total` items that always includes
/// `active`.
fn visible_window(total: usize, active: usize, max_visible: u32) -> (usize, usize) {
    let limit = usize::try_from(max_visible.max(1)).unwrap_or(total);
    if total <= limit {
        return (0, total);
    }
    let clamped_active = active.min(total - 1);
    let half = limit / 2;
    let start = clamped_active.saturating_sub(half).min(total - limit);

    (start, start + limit)
}

/// Column container that intercepts `ArrowUp`, `ArrowDown`, and `Escape` bubbled up from a focused search field.
///
/// On `ArrowUp`/`ArrowDown`, raises `step(next_index)` (`u32`) and consumes the key. On `Escape`, raises `cancel` (if
/// bound) and returns [`Used::Passed`] so any enclosing `Popup` also shuts cleanly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListNav<E> {
    pub active: u32,
    pub count: u32,
    pub step: E,
    pub cancel: Raises<E>,
}

impl<E: Event> Raising for ListNav<E> {
    type Event = E;
}

impl<E: Event> Widget for ListNav<E> {
    type State = Stateless;

    fn carries_tag(&self) -> bool {
        is_carry_tag::<E>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Flex(Axis::Column)
    }

    fn draw(&self, _: &Stateless, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}

    fn hears(&self) -> Hears {
        Hears::Keys(LIST_NAV_KEYS)
    }

    fn key(&self, _: &mut Stateless, key: &Key, input: &mut Input<'_, '_>) -> Used {
        match key.key_code() {
            Some(KeyCode::ArrowDown) if self.count > 0 => {
                let current = self.active % self.count;
                let next = (current + 1) % self.count;
                input.raise(next.raise(self.step));
                Used::Used
            }
            Some(KeyCode::ArrowUp) if self.count > 0 => {
                let current = self.active % self.count;
                let prev = (current + self.count - 1) % self.count;
                input.raise(prev.raise(self.step));
                Used::Used
            }
            Some(KeyCode::Escape) => {
                if let Raises::Event(cancel) = &self.cancel {
                    input.raise(Raised::Event(*cancel));
                }
                Used::Passed
            }
            _ => Used::Passed,
        }
    }
}

/// Single-line search input backed by stock [`TextInput`] that emits `submit(u32)` on Enter only when `submit_id` is
/// `Some(id)`, leaving ArrowUp/ArrowDown/Escape free to bubble to [`ListNav`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchInput<E> {
    pub text: String,
    pub placeholder: Str,
    pub submit_id: Option<u32>,
    pub change: E,
    pub submit: Raises<E>,
}

impl<E: Event> Raising for SearchInput<E> {
    type Event = E;
}

impl<E: Event> SearchInput<E> {
    /// Builds the underlying single-line stock [`TextInput`] sharing `self`'s text, placeholder, and change event.
    fn inner(&self) -> TextInput<E> {
        TextInput {
            text: self.text.clone(),
            placeholder: self.placeholder.clone(),
            change: self.change,
            submit: Raises::Nothing,
            blur: Raises::Nothing,
            most_lines: 1,
            enter: Enter::Submits,
            read_only: false,
            disabled: false,
        }
    }
}

impl<E: Event> Widget for SearchInput<E> {
    type State = Editing;

    fn carries_tag(&self) -> bool {
        is_carry_tag::<E>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, style: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        self.inner().measure(style, measuring, offer)
    }

    fn least(&self, style: &Style, measuring: &mut Measuring<'_>) -> Vec2 {
        self.inner().least(style, measuring)
    }

    fn draw(&self, editing: &Editing, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        self.inner().draw(editing, style, laid, draws);
    }

    fn pointer(&self, editing: &Editing) -> Pointer {
        self.inner().pointer(editing)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn hears(&self) -> Hears {
        Hears::Typing
    }

    fn pointed(&self, editing: &mut Editing, pointing: Pointing, input: &mut Input<'_, '_>) {
        self.inner().pointed(editing, pointing, input);
    }

    fn key(&self, editing: &mut Editing, key: &Key, input: &mut Input<'_, '_>) -> Used {
        let is_enter = matches!(key.key_code(), Some(KeyCode::Enter | KeyCode::NumpadEnter));
        if is_enter && !key.held.shift {
            if let Some(id) = self.submit_id {
                if let Raises::Event(submit) = &self.submit {
                    input.raise(id.raise(*submit));
                }
            }
            return Used::Used;
        }

        self.inner().key(editing, key, input)
    }

    fn typed(&self, editing: &mut Editing, text: &str, input: &mut Input<'_, '_>) {
        self.inner().typed(editing, text, input);
    }

    fn composing(&self, editing: &mut Editing, text: &str, caret: u32, input: &mut Input<'_, '_>) {
        self.inner().composing(editing, text, caret, input);
    }

    fn blurred(&self, editing: &mut Editing, input: &mut Input<'_, '_>) {
        self.inner().blurred(editing, input);
    }

    fn reads(&self) -> Reads {
        self.inner().reads()
    }

    fn read(&self) -> String {
        self.inner().read()
    }

    fn boundary(&self, at: Vec2, style: &Style, laid: &Laid, measuring: &mut Measuring<'_>) -> u32 {
        self.inner().boundary(at, style, laid, measuring)
    }
}

/// One selectable option inside a [`Combobox`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "lattice.combobox_entry")]
pub struct ComboboxEntry {
    pub id: u32,
    pub label: Str,
    pub detail: Str,
}

impl ComboboxEntry {
    /// Creates a combobox option with `id` and `label`.
    #[must_use]
    pub const fn new(id: u32, label: Str) -> Self {
        Self { id, label, detail: Str::from_static("") }
    }

    /// Attaches muted secondary detail text displayed on the right of the option row.
    #[must_use]
    pub fn with_detail(mut self, detail: Str) -> Self {
        self.detail = detail;
        self
    }
}

impl AsRef<str> for ComboboxEntry {
    fn as_ref(&self) -> &str {
        self.label.as_str()
    }
}

/// Ordered list of options presented by a [`Combobox`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComboboxEntries(pub Vec<ComboboxEntry>);

impl FromIterator<ComboboxEntry> for ComboboxEntries {
    fn from_iter<Items: IntoIterator<Item = ComboboxEntry>>(items: Items) -> Self {
        Self(items.into_iter().collect())
    }
}

impl FromIterator<&'static str> for ComboboxEntries {
    fn from_iter<Labels: IntoIterator<Item = &'static str>>(labels: Labels) -> Self {
        let entries = (0..).zip(labels).map(|(id, label)| ComboboxEntry::new(id, Str::from_static(label))).collect();
        Self(entries)
    }
}

impl FromIterator<Str> for ComboboxEntries {
    fn from_iter<Labels: IntoIterator<Item = Str>>(labels: Labels) -> Self {
        let entries = (0..).zip(labels).map(|(id, label)| ComboboxEntry::new(id, label)).collect();
        Self(entries)
    }
}

/// Rendered row produced by filtering [`ComboboxEntries`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct ComboboxRow {
    id: u32,
    label: Str,
    detail: Str,
    tone: Tone,
}

/// Filtered snapshot of a [`Combobox`] ready for markup rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FilteredCombobox {
    rows: Vec<ComboboxRow>,
    total_matches: u32,
    active_id: Option<u32>,
}

impl FilteredCombobox {
    /// Whether more matches exist than the rendered slice holds.
    fn has_overflow(&self) -> bool {
        (self.total_matches as usize) > self.rows.len()
    }

    /// Summary caption shown when matches are windowed.
    fn overflow_caption(&self) -> Str {
        overflow_caption(self.rows.len(), self.total_matches)
    }
}

impl ComboboxEntries {
    /// Label of the option matching `chosen` ID, or `fallback` when none matches.
    #[must_use]
    pub fn label_for(&self, chosen: u32, fallback: &str) -> Str {
        self.0
            .iter()
            .find(|entry| entry.id == chosen)
            .map_or_else(|| Str::copy_str(fallback), |entry| entry.label.clone())
    }

    /// Label of `chosen` with default `"Select..."` fallback for markup bindings.
    fn chosen_label(&self, chosen: u32) -> Str {
        self.label_for(chosen, "Select...")
    }

    /// Computes filtered, windowed rows around `active` for rendering inside [`Combobox`].
    fn view(&self, query: &str, active: u32, max_visible: u32) -> FilteredCombobox {
        let indices = filter_entries(query, &self.0);
        let total = indices.len();
        if total == 0 {
            return FilteredCombobox { rows: Vec::new(), total_matches: 0, active_id: None };
        }
        let active_pos = usize::try_from(active).unwrap_or(0) % total;
        let active_id = Some(self.0[indices[active_pos]].id);
        let (start, end) = visible_window(total, active_pos, max_visible);
        let mut rows = Vec::with_capacity(end - start);
        for (offset, &entry_index) in indices[start..end].iter().enumerate() {
            let entry = &self.0[entry_index];
            let is_active = start + offset == active_pos;
            let tone = Tone::when(is_active, Tone::Selected, Tone::Ghost);
            rows.push(ComboboxRow { id: entry.id, label: entry.label.clone(), detail: entry.detail.clone(), tone });
        }
        let total_matches = u32::try_from(total).unwrap_or(u32::MAX);

        FilteredCombobox { rows, total_matches, active_id }
    }
}

/// Screen-side helper holding a [`Combobox`]'s selection, filter query, and active highlight index.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "lattice.combobox_state")]
pub struct ComboboxState {
    pub chosen: u32,
    pub query: Str,
    pub active: u32,
}

impl ComboboxState {
    /// Initializes state with `chosen` selected.
    #[must_use]
    pub const fn new(chosen: u32) -> Self {
        Self { chosen, query: Str::from_static(""), active: 0 }
    }

    /// Updates the filter query and resets the active highlight to the top match.
    pub fn set_query(&mut self, query: String) {
        self.query = Str::from_owned(query);
        self.active = 0;
    }

    /// Updates the highlighted match index from keyboard navigation.
    pub const fn set_active(&mut self, active: u32) {
        self.active = active;
    }

    /// Commits `chosen` and resets the filter query and highlight index.
    pub fn choose(&mut self, chosen: u32) {
        self.chosen = chosen;
        self.query = Str::from_static("");
        self.active = 0;
    }
}

/// One command entry inside a [`CommandPalette`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandEntry {
    pub id: u32,
    pub label: Str,
    pub category: Str,
    pub shortcut: Str,
    pub icon: Option<Icon>,
    pub keywords: Str,
    pub enabled: bool,
}

impl CommandEntry {
    /// Creates an enabled command with `id` and `label`.
    #[must_use]
    pub const fn new(id: u32, label: Str) -> Self {
        Self {
            id,
            label,
            category: Str::from_static(""),
            shortcut: Str::from_static(""),
            icon: None,
            keywords: Str::from_static(""),
            enabled: true,
        }
    }

    /// Sets the command's optional category label (e.g. `"View"`, `"File"`).
    #[must_use]
    pub fn category(mut self, category: Str) -> Self {
        self.category = category;
        self
    }

    /// Sets a pre-formatted shortcut hint string (e.g. `"⌘Z"`).
    #[must_use]
    pub fn shortcut(mut self, shortcut: Str) -> Self {
        self.shortcut = shortcut;
        self
    }

    /// Formats and sets a shortcut hint directly from a declarative [`Shortcut`].
    #[must_use]
    pub fn shortcut_for(mut self, shortcut: Shortcut, style: ShortcutStyle) -> Self {
        self.shortcut = shortcut.label(style);
        self
    }

    /// Sets an optional leading [`Icon`].
    #[must_use]
    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Sets extra searchable keywords not shown in the primary label.
    #[must_use]
    pub fn keywords(mut self, keywords: Str) -> Self {
        self.keywords = keywords;
        self
    }

    /// Marks this command enabled or disabled.
    #[must_use]
    pub const fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// Ordered list of commands presented by a [`CommandPalette`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandEntries(pub Vec<CommandEntry>);

impl FromIterator<CommandEntry> for CommandEntries {
    fn from_iter<Items: IntoIterator<Item = CommandEntry>>(items: Items) -> Self {
        Self(items.into_iter().collect())
    }
}

/// Rendered command row produced by filtering [`CommandEntries`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct CommandRow {
    id: u32,
    label: Str,
    category: Str,
    shortcut: Str,
    icon: Option<Icon>,
    enabled: bool,
    tone: Tone,
}

/// Filtered snapshot of a [`CommandPalette`] ready for markup rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FilteredCommands {
    rows: Vec<CommandRow>,
    total_matches: u32,
    active_id: Option<u32>,
}

impl FilteredCommands {
    /// Whether more matches exist than the rendered slice holds.
    fn has_overflow(&self) -> bool {
        (self.total_matches as usize) > self.rows.len()
    }

    /// Summary caption shown when matches are windowed.
    fn overflow_caption(&self) -> Str {
        overflow_caption(self.rows.len(), self.total_matches)
    }
}

impl CommandEntries {
    /// Computes filtered, windowed command rows around `active`.
    fn view(&self, query: &str, active: u32, max_visible: u32) -> FilteredCommands {
        let indices = filter_commands(query, &self.0);
        let total = indices.len();
        if total == 0 {
            return FilteredCommands { rows: Vec::new(), total_matches: 0, active_id: None };
        }
        let active_pos = usize::try_from(active).unwrap_or(0) % total;
        let active_entry = &self.0[indices[active_pos]];
        let active_id = if active_entry.enabled {
            Some(active_entry.id)
        } else {
            None
        };
        let (start, end) = visible_window(total, active_pos, max_visible);
        let mut rows = Vec::with_capacity(end - start);
        for (offset, &entry_index) in indices[start..end].iter().enumerate() {
            let entry = &self.0[entry_index];
            let is_active = start + offset == active_pos;
            let tone = if entry.enabled {
                Tone::when(is_active, Tone::Selected, Tone::Ghost)
            } else {
                Tone::Disabled
            };
            rows.push(CommandRow {
                id: entry.id,
                label: entry.label.clone(),
                category: entry.category.clone(),
                shortcut: entry.shortcut.clone(),
                icon: entry.icon,
                enabled: entry.enabled,
                tone,
            });
        }
        let total_matches = u32::try_from(total).unwrap_or(u32::MAX);

        FilteredCommands { rows, total_matches, active_id }
    }
}

/// Screen-side helper holding a [`CommandPalette`]'s search query and active row index.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "lattice.command_palette_state")]
pub struct CommandPaletteState {
    pub query: Str,
    pub active: u32,
}

impl CommandPaletteState {
    /// Updates the filter query and resets the active highlight to the top match.
    pub fn set_query(&mut self, query: String) {
        self.query = Str::from_owned(query);
        self.active = 0;
    }

    /// Updates the active highlight index from keyboard navigation.
    pub const fn set_active(&mut self, active: u32) {
        self.active = active;
    }

    /// Clears the query and resets the active highlight index (call on run or close).
    pub fn reset(&mut self) {
        self.query = Str::from_static("");
        self.active = 0;
    }
}

/// Formats a subtle window summary when more matches exist than the rendered slice holds.
fn overflow_caption(shown: usize, total: u32) -> Str {
    text!("Showing {shown} of {total} matches — type to narrow")
}

aethereal_ui::style! {
    combobox_trigger(p: &Palette): button(p, Tone::Neutral) {
        min_width: Length::Pixels(180.0),
        min_height: Length::Pixels(28.0),
        justify_content: Distribute::SpaceBetween,
        gap: Spacing::Sm.gap_columns(),
    }
    combobox_panel(p: &Palette): popover_surface(p) {
        width: Length::Pixels(260.0),
        padding: Spacing::Sm.pad_all(),
        gap: Spacing::Xs.gap_rows(),
    }
    combobox_nav {
        width: Length::Share(1.0),
        gap: Spacing::Xs.gap_rows(),
        align_items: Alignment::Stretch,
    }
    search_box(p: &Palette): surfaced(p, Surface::Inset, Ink::Divider) {
        width: Length::Share(1.0),
        min_height: Length::Pixels(28.0),
        radius: RADIUS_CONTROL_PIXELS,
        padding: pad(8.0, 8.0, 5.0, 5.0),
        colour: p.ink(Ink::Text),
        shrink: 0.0,
    }
    scroll_inner {
        width: Length::Share(1.0),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Stretch,
    }
    combobox_scroll(p: &Palette) {
        width: Length::Share(1.0),
        max_height: Length::Pixels(COMBOBOX_LIST_MAX_HEIGHT_PIXELS),
        colour: p.ink(Ink::Dim),
        align_items: Alignment::Stretch,
    }
    combobox_row(p: &Palette, tone: Tone): menu_item(p, tone) {
        justify_content: Distribute::SpaceBetween,
        gap: Spacing::Sm.gap_columns(),
    }
    empty_state_row {
        width: Length::Share(1.0),
        padding: pad(8.0, 8.0, 8.0, 8.0),
        align_items: Alignment::Center,
    }
    footer_hint_row {
        width: Length::Share(1.0),
        min_width: Length::Pixels(0.0),
        padding: pad(6.0, 6.0, 4.0, 2.0),
        align_items: Alignment::Center,
    }
    footer_hint_text(p: &Palette): mono_small(p, Ink::Dim) {
        grow: 1.0,
        shrink: 1.0,
        min_width: Length::Pixels(0.0),
        text_flow: Flow::Wraps,
    }
    chevron_icon(p: &Palette) {
        width: Length::Pixels(ROW_ICON_PIXELS),
        height: Length::Pixels(ROW_ICON_PIXELS),
        colour: p.ink(Ink::Dim),
        shrink: 0.0,
    }
    palette_trigger(p: &Palette): button(p, Tone::Neutral) {
        min_width: Length::Pixels(180.0),
        min_height: Length::Pixels(28.0),
        justify_content: Distribute::SpaceBetween,
        gap: Spacing::Md.gap_columns(),
    }
    palette_trigger_left {
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    palette_card(p: &Palette): modal_surface(p) {
        width: Length::Pixels(PALETTE_WIDTH_PIXELS),
        padding: Spacing::Md.pad_all(),
        gap: Spacing::Sm.gap_rows(),
    }
    palette_search_row {
        width: Length::Share(1.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
        shrink: 0.0,
    }
    palette_search_input(p: &Palette): surfaced(p, Surface::Inset, Ink::Divider) {
        grow: 1.0,
        min_height: Length::Pixels(30.0),
        radius: RADIUS_CONTROL_PIXELS,
        padding: pad(8.0, 8.0, 6.0, 6.0),
        colour: p.ink(Ink::Text),
    }
    palette_divider(p: &Palette): rule_across(p) {
        height: Length::Pixels(DIVIDER_PIXELS),
        shrink: 0.0,
    }
    palette_scroll(p: &Palette) {
        width: Length::Share(1.0),
        max_height: Length::Pixels(PALETTE_LIST_MAX_HEIGHT_PIXELS),
        colour: p.ink(Ink::Dim),
        gap: gap(0.0, 2.0),
        align_items: Alignment::Stretch,
    }
    palette_row(p: &Palette, tone: Tone): menu_item(p, tone) {
        justify_content: Distribute::SpaceBetween,
        gap: Spacing::Md.gap_columns(),
        min_height: Length::Pixels(28.0),
    }
    palette_row_left {
        grow: 1.0,
        min_width: Length::Pixels(0.0),
        gap: Spacing::Sm.gap_columns(),
        align_items: Alignment::Center,
    }
    row_icon(p: &Palette, ink: Ink) {
        width: Length::Pixels(ROW_ICON_PIXELS),
        height: Length::Pixels(ROW_ICON_PIXELS),
        colour: p.ink(ink),
        shrink: 0.0,
    }
}

impl CommandRow {
    /// Resolves this row's optional icon into an SVG source (safe fallback when hidden by `show`).
    fn icon_source(&self) -> SvgSource {
        self.icon.unwrap_or(Icon::Search).source()
    }
}

/// Markup-safe associated helpers for [`Combobox`] and [`CommandPalette`].
struct ComboboxHelp;

#[allow(clippy::needless_pass_by_value, reason = "called from widget! markup which passes path values by move")]
impl ComboboxHelp {
    /// Converts a `Str` query into an owned `String` for `SearchInput`.
    fn query_owned(query: Str) -> String {
        query.as_str().to_owned()
    }

    /// Filters `entries` using `query` as a `Str` (markup-safe argument).
    fn combobox_view(entries: ComboboxEntries, query: Str, active: u32, max_visible: u32) -> FilteredCombobox {
        entries.view(query.as_str(), active, max_visible)
    }

    /// Filters command `entries` using `query` as a `Str` (markup-safe argument).
    fn commands_view(entries: CommandEntries, query: Str, active: u32, max_visible: u32) -> FilteredCommands {
        entries.view(query.as_str(), active, max_visible)
    }
}

aethereal_ui::widget! {
    /// Internal body of [`Combobox`] receiving a pre-filtered snapshot so filtering runs once per view rebuild.
    struct ComboboxBody {
        palette: Palette,
        query: Str,
        active: u32,
        placeholder: Str,
        filtered: FilteredCombobox,
    }
    raises choose(u32), query_change(String), active_change(u32);

    Column { style: combobox_panel(&palette),
        ListNav {
            style: combobox_nav,
            active: active,
            count: filtered.total_matches,
            step => active_change,
            cancel: Raises::Nothing,
            SearchInput {
                style: search_box(&palette),
                text: ComboboxHelp::query_owned(query),
                placeholder: placeholder,
                submit_id: filtered.active_id,
                change => query_change,
                submit => choose,
            }
            Row { show: filtered.rows.is_empty(), style: empty_state_row,
                Text { style: mono_small(&palette, Ink::Dim), "No matching options" }
            }
            Scroll { ..,
                show: !filtered.rows.is_empty(),
                style: combobox_scroll(&palette),
                scrollbar: Scrollbar::Overlay,
                Column { style: scroll_inner, items: filtered.rows as row key row.id,
                    Button { style: combobox_row(&palette, row.tone), click => choose(row.id),
                        Text { style: mono_small(&palette, row.tone.label()), text: row.label }
                        Text { show: !row.detail.is_empty(), style: mono_small(&palette, Ink::Dim), text: row.detail }
                    }
                }
            }
            Row { show: filtered.has_overflow(), style: footer_hint_row,
                Text { style: footer_hint_text(&palette), text: filtered.overflow_caption() }
            }
        }
    }
}

aethereal_ui::widget! {
    /// Filterable searchable dropdown picker with `TextInput` placeholder, scrollable ranked options, and
    /// `Up`/`Down`/`Enter`/`Escape` keyboard navigation raising `choose(u32)`.
    pub struct Combobox {
        palette: Palette,
        entries: ComboboxEntries,
        chosen: u32 = 0,
        query: Str = Str::from_static(""),
        active: u32 = 0,
        placeholder: Str = Str::from_static("Filter options..."),
        max_visible: u32 = DEFAULT_MAX_VISIBLE_RESULTS,
    }
    raises choose(u32), query_change(String), active_change(u32);

    Popup { .., side: Side::Below, modal: false, inside: Inside::Closes,
        Row { style: combobox_trigger(&palette),
            Text { style: mono_small(&palette, Ink::Text), text: entries.chosen_label(chosen) }
            Svg { .., style: chevron_icon(&palette), source: Icon::ChevronDown.source(), fit: PictureFit::Contain }
        }
        ComboboxBody {
            palette: palette,
            query: query.clone(),
            active: active,
            placeholder: placeholder,
            filtered: ComboboxHelp::combobox_view(entries, query, active, max_visible),
            choose => choose,
            query_change => query_change,
            active_change => active_change,
        }
    }
}

aethereal_ui::widget! {
    /// Internal body of [`CommandPalette`] receiving a pre-filtered snapshot so filtering runs once per view rebuild.
    struct CommandPaletteBody {
        palette: Palette,
        query: Str,
        active: u32,
        placeholder: Str,
        filtered: FilteredCommands,
    }
    raises run(u32), close, query_change(String), active_change(u32);

    Column { style: palette_card(&palette),
        ListNav {
            style: combobox_nav,
            active: active,
            count: filtered.total_matches,
            step => active_change,
            cancel => close,
            Row { style: palette_search_row,
                Svg { .., style: chevron_icon(&palette), source: Icon::Search.source(), fit: PictureFit::Contain }
                SearchInput {
                    style: palette_search_input(&palette),
                    text: ComboboxHelp::query_owned(query),
                    placeholder: placeholder,
                    submit_id: filtered.active_id,
                    change => query_change,
                    submit => run,
                }
                Text { style: mono_small(&palette, Ink::Dim), "Esc" }
            }
            Row { style: palette_divider(&palette) }
            Row { show: filtered.rows.is_empty(), style: empty_state_row,
                Text { style: mono_small(&palette, Ink::Dim), "No matching commands" }
            }
            Scroll { ..,
                show: !filtered.rows.is_empty(),
                style: palette_scroll(&palette),
                scrollbar: Scrollbar::Overlay,
                Column { style: scroll_inner, items: filtered.rows as row key row.id,
                    Column {
                        Button { show: row.enabled, style: palette_row(&palette, row.tone), click => run(row.id),
                            Row { style: palette_row_left,
                                Svg { ..,
                                    show: row.icon.is_some(),
                                    style: row_icon(&palette, row.tone.label()),
                                    source: row.icon_source(),
                                    fit: PictureFit::Contain,
                                }
                                Text {
                                    show: !row.category.is_empty(),
                                    style: mono_small(&palette, Ink::Dim),
                                    text: row.category.clone(),
                                }
                                Text { style: mono_small(&palette, row.tone.label()), text: row.label.clone() }
                            }
                            Text {
                                show: !row.shortcut.is_empty(),
                                style: mono_small(&palette, Ink::Dim),
                                text: row.shortcut.clone(),
                            }
                        }
                        Row { show: !row.enabled, style: palette_row(&palette, Tone::Disabled),
                            Row { style: palette_row_left,
                                Svg { ..,
                                    show: row.icon.is_some(),
                                    style: row_icon(&palette, Ink::Dim),
                                    source: row.icon_source(),
                                    fit: PictureFit::Contain,
                                }
                                Text {
                                    show: !row.category.is_empty(),
                                    style: mono_small(&palette, Ink::Dim),
                                    text: row.category,
                                }
                                Text { style: mono_small(&palette, Ink::Dim), text: row.label }
                            }
                            Text {
                                show: !row.shortcut.is_empty(),
                                style: mono_small(&palette, Ink::Dim),
                                text: row.shortcut,
                            }
                        }
                    }
                }
            }
            Row { show: filtered.has_overflow(), style: footer_hint_row,
                Text { style: footer_hint_text(&palette), text: filtered.overflow_caption() }
            }
        }
    }
}

aethereal_ui::widget! {
    /// Centered modal `⌘K` action launcher built on `Popup` (`Side::Center`, `modal: true`, `Palette::modal_scrim`)
    /// with search `TextInput`, scrollable ranked command list, optional category/icon, right-aligned shortcut hints,
    /// and `Up`/`Down`/`Enter`/`Escape` keyboard navigation raising `run(u32)` and `close`.
    pub struct CommandPalette {
        palette: Palette,
        entries: CommandEntries,
        query: Str = Str::from_static(""),
        active: u32 = 0,
        trigger_label: Str = Str::from_static("Commands"),
        trigger_shortcut: Str = Str::from_static("⌘K"),
        placeholder: Str = Str::from_static("Type a command..."),
        max_visible: u32 = DEFAULT_MAX_VISIBLE_RESULTS,
    }
    raises run(u32), close, query_change(String), active_change(u32);

    Popup { .., side: Side::Center, modal: true, inside: Inside::Closes, scrim: palette.modal_scrim(),
        Stack {
            Row { show: children.is_empty(), style: palette_trigger(&palette),
                Row { style: palette_trigger_left,
                    Svg { .., style: chevron_icon(&palette), source: Icon::Search.source(), fit: PictureFit::Contain }
                    Text { style: mono_small(&palette, Ink::Text), text: trigger_label }
                }
                Text { show: !trigger_shortcut.is_empty(), style: mono_small(&palette, Ink::Dim), text: trigger_shortcut }
            }
            Column { show: !children.is_empty(), children }
        }
        CommandPaletteBody {
            palette: palette,
            query: query.clone(),
            active: active,
            placeholder: placeholder,
            filtered: ComboboxHelp::commands_view(entries, query, active, max_visible),
            run => run,
            close => close,
            query_change => query_change,
            active_change => active_change,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ComboboxEntries, CommandEntries, CommandEntry, filter_commands, filter_entries, fuzzy_score, visible_window,
    };
    use aethereal_data::text;

    #[test]
    fn filter_entries_ranks_exact_prefix_substring_and_subsequence_deterministically() {
        // Catches broken case folding, reversed sort direction, or subsequence outranking exact/prefix matches.
        let entries = ["Camera: Reset Position", "Reload Shaders", "Render: Show Wireframe", "Reset", "Reset Viewport"];
        let ranked = filter_entries("reset", &entries);

        assert_eq!(ranked, vec![3, 4, 0]);
        assert!(fuzzy_score("rs", "Reload Shaders").is_some());
        assert!(fuzzy_score("xyz", "Reload Shaders").is_none());
        assert_eq!(filter_entries("   ", &entries), vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn filter_commands_matches_title_category_and_keywords_and_scales_past_500_items() {
        // Catches category/keyword misses or unstable ranking over large studio command lists.
        let mut commands = Vec::with_capacity(512);
        commands
            .push(CommandEntry::new(1, text!("Toggle Grid")).category(text!("Viewport")).keywords(text!("snap lines")));
        commands.push(
            CommandEntry::new(2, text!("Rebuild Lightmap")).category(text!("Lighting")).keywords(text!("bake gi")),
        );
        for index in 3..512_u32 {
            commands.push(CommandEntry::new(index, text!("Asset Action #{index:03}")).category(text!("Assets")));
        }

        let grid = filter_commands("snap", &commands);
        assert_eq!(grid, vec![0]);

        let lighting = filter_commands("lighting", &commands);
        assert_eq!(lighting, vec![1]);

        let action = filter_commands("action #250", &commands);
        assert_eq!(action.first().copied(), Some(249));
    }

    #[test]
    fn visible_window_keeps_active_item_inside_bounded_slice() {
        // Catches off-by-one slicing or active items scrolling out of the rendered window.
        assert_eq!(visible_window(10, 4, 40), (0, 10));
        assert_eq!(visible_window(500, 0, 40), (0, 40));
        assert_eq!(visible_window(500, 100, 40), (80, 120));
        assert_eq!(visible_window(500, 499, 40), (460, 500));

        let entries: ComboboxEntries = ["Alpha", "Beta", "Gamma"].into_iter().collect();
        let filtered = entries.view("be", 0, 40);
        assert_eq!(filtered.total_matches, 1);
        assert_eq!(filtered.active_id, Some(1));

        let commands = CommandEntries::from_iter([
            CommandEntry::new(10, text!("Undo")),
            CommandEntry::new(11, text!("Disabled")).enabled(false),
        ]);
        assert_eq!(commands.view("", 0, 40).active_id, Some(10));
        assert_eq!(commands.view("", 1, 40).active_id, None);
    }
}

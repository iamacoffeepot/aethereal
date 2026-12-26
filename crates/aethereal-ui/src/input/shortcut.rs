//! Declarative keyboard shortcut chords ([`Shortcut`]) and action registries ([`ShortcutMap`]) for studio screens
//! (ADR-0056: Focus and keys).
//!
//! A [`Shortcut`] is a compact `Copy + Plain` key chord combining a W3C physical key code with platform-aware
//! [`ShortcutModifiers`] (`primary` matches Command on macOS and Control on Linux/Windows). [`ShortcutMap`] binds
//! shortcuts to typed screen actions with human-readable labels, detects colliding chords via
//! [`ShortcutMap::conflicts`], dispatches incoming [`Key`] presses in one line via [`ShortcutMap::resolve`], and
//! derives the screen's declared [`HOTKEYS`](crate::Controls::HOTKEYS) via [`ShortcutMap::hotkey_codes`].

use super::{Held, Key, KeyCode};
use aethereal_data::{FixedStr, Plain, Str};
use core::fmt::Write;

/// Maximum UTF-8 byte length of a W3C physical key code held inline in a [`Shortcut`].
pub const MAX_SHORTCUT_CODE_BYTES: usize = 24;

/// Modifier flags held alongside a [`Shortcut`]'s key code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Plain)]
#[kind(name = "aether.ui.shortcut_modifiers")]
#[allow(clippy::struct_excessive_bools, reason = "each keyboard modifier chord flag is independent")]
pub struct ShortcutModifiers {
    /// Platform primary command key: Command (`Meta`) on macOS, Control (`Control`) on Linux/Windows.
    pub primary: bool,
    /// Shift modifier.
    pub shift: bool,
    /// Alt / Option modifier.
    pub alt: bool,
    /// Explicit Control modifier, independent of `primary`.
    pub control: bool,
    /// Explicit Meta / Command modifier, independent of `primary`.
    pub meta: bool,
}

impl ShortcutModifiers {
    /// No modifiers held.
    pub const NONE: Self = Self { primary: false, shift: false, alt: false, control: false, meta: false };

    /// Platform primary command modifier (`Cmd` on macOS, `Ctrl` on Linux/Windows).
    pub const PRIMARY: Self = Self { primary: true, ..Self::NONE };

    /// Platform primary command modifier combined with Shift.
    pub const PRIMARY_SHIFT: Self = Self { primary: true, shift: true, ..Self::NONE };

    /// Platform primary command modifier combined with Alt / Option.
    pub const PRIMARY_ALT: Self = Self { primary: true, alt: true, ..Self::NONE };

    /// Shift modifier alone.
    pub const SHIFT: Self = Self { shift: true, ..Self::NONE };

    /// Alt / Option modifier alone.
    pub const ALT: Self = Self { alt: true, ..Self::NONE };

    /// Explicit Control modifier alone.
    pub const CONTROL: Self = Self { control: true, ..Self::NONE };

    /// Explicit Meta / Command modifier alone.
    pub const META: Self = Self { meta: true, ..Self::NONE };

    /// Whether `held` modifiers satisfy this chord's modifier requirement.
    #[must_use]
    pub const fn matches(self, held: Held) -> bool {
        if held.shift != self.shift || held.alt != self.alt {
            return false;
        }
        if self.primary {
            if !held.command() {
                return false;
            }
            if self.control && !held.control {
                return false;
            }
            if self.meta && !held.meta {
                return false;
            }
            return true;
        }

        held.control == self.control && held.meta == self.meta
    }

    /// Whether there exists any keyboard [`Held`] modifier combination that satisfies both `self` and `other`.
    #[must_use]
    pub const fn overlaps(self, other: Self) -> bool {
        if self.shift != other.shift || self.alt != other.alt {
            return false;
        }
        let mut control_index = 0;
        while control_index < 2 {
            let mut meta_index = 0;
            while meta_index < 2 {
                let candidate =
                    Held { shift: self.shift, alt: self.alt, control: control_index == 1, meta: meta_index == 1 };
                if self.matches(candidate) && other.matches(candidate) {
                    return true;
                }
                meta_index += 1;
            }
            control_index += 1;
        }

        false
    }
}

/// Platform display style used by [`Shortcut::label`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.ui.shortcut_style")]
pub enum ShortcutStyle {
    /// macOS compact glyph notation (`⌘⇧Z`, `⌥R`, `⌃K`).
    Mac,
    /// Cross-platform explicit key names (`Ctrl+Shift+Z`, `Alt+R`, `Meta+K`).
    #[default]
    Standard,
}

/// A compact, `Copy + Plain` keyboard shortcut chord: a W3C physical key code paired with [`ShortcutModifiers`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "aether.ui.shortcut")]
pub struct Shortcut {
    pub code: FixedStr<MAX_SHORTCUT_CODE_BYTES>,
    pub modifiers: ShortcutModifiers,
}

impl Shortcut {
    /// Constructs a shortcut from a static W3C key code and explicit [`ShortcutModifiers`].
    #[must_use]
    pub const fn new(code: &'static str, modifiers: ShortcutModifiers) -> Self {
        Self { code: FixedStr::from_static(code), modifiers }
    }

    /// Constructs a shortcut from a typed [`KeyCode`] and explicit [`ShortcutModifiers`].
    #[must_use]
    pub const fn from_code(code: KeyCode, modifiers: ShortcutModifiers) -> Self {
        Self::new(code.as_str(), modifiers)
    }

    /// An unmodified single-key shortcut (e.g. `Shortcut::key("Space")`).
    #[must_use]
    pub const fn key(code: &'static str) -> Self {
        Self::new(code, ShortcutModifiers::NONE)
    }

    /// A platform-primary shortcut (`Cmd` on macOS, `Ctrl` on Linux/Windows; e.g. `Shortcut::primary("KeyZ")`).
    #[must_use]
    pub const fn primary(code: &'static str) -> Self {
        Self::new(code, ShortcutModifiers::PRIMARY)
    }

    /// A platform-primary + Shift shortcut (e.g. `Shortcut::primary_shift("KeyZ")`).
    #[must_use]
    pub const fn primary_shift(code: &'static str) -> Self {
        Self::new(code, ShortcutModifiers::PRIMARY_SHIFT)
    }

    /// A platform-primary + Alt shortcut (e.g. `Shortcut::primary_alt("KeyF")`).
    #[must_use]
    pub const fn primary_alt(code: &'static str) -> Self {
        Self::new(code, ShortcutModifiers::PRIMARY_ALT)
    }

    /// A Shift-modified shortcut (e.g. `Shortcut::shift("Tab")`).
    #[must_use]
    pub const fn shift(code: &'static str) -> Self {
        Self::new(code, ShortcutModifiers::SHIFT)
    }

    /// An Alt / Option-modified shortcut (e.g. `Shortcut::alt("KeyR")`).
    #[must_use]
    pub const fn alt(code: &'static str) -> Self {
        Self::new(code, ShortcutModifiers::ALT)
    }

    /// An explicit Control-modified shortcut.
    #[must_use]
    pub const fn control(code: &'static str) -> Self {
        Self::new(code, ShortcutModifiers::CONTROL)
    }

    /// An explicit Meta / Command-modified shortcut.
    #[must_use]
    pub const fn meta(code: &'static str) -> Self {
        Self::new(code, ShortcutModifiers::META)
    }

    /// The W3C physical key code wire string.
    #[must_use]
    pub fn code(&self) -> &str {
        self.code.as_str()
    }

    /// The typed [`KeyCode`] for this shortcut when the code is a standard W3C key.
    #[must_use]
    pub fn key_code(&self) -> Option<KeyCode> {
        KeyCode::parse(self.code.as_str())
    }

    /// Whether an incoming [`Key`] event matches this shortcut's code and modifiers.
    #[must_use]
    pub fn matches(&self, key: &Key) -> bool {
        let same_code = key.code.as_str() == self.code.as_str();
        let same_modifiers = self.modifiers.matches(key.held);

        same_code && same_modifiers
    }

    /// Whether `self` and `other` can match the same physical key press (either identical chords or overlapping
    /// `primary` vs explicit `control`/`meta` chords on the same key code).
    #[must_use]
    pub fn conflicts_with(&self, other: &Self) -> bool {
        let same_code = self.code.as_str() == other.code.as_str();
        let overlapping_modifiers = self.modifiers.overlaps(other.modifiers);

        same_code && overlapping_modifiers
    }

    /// Formats this shortcut as a platform-native display hint (e.g. `"⌘⇧Z"` for [`ShortcutStyle::Mac`],
    /// `"Ctrl+Shift+Z"` for [`ShortcutStyle::Standard`]).
    #[must_use]
    pub fn label(&self, style: ShortcutStyle) -> Str {
        let mut buffer = String::with_capacity(24);
        let mods = self.modifiers;
        match style {
            ShortcutStyle::Mac => {
                if mods.control {
                    buffer.push('⌃');
                }
                if mods.alt {
                    buffer.push('⌥');
                }
                if mods.primary || mods.meta {
                    buffer.push('⌘');
                }
                if mods.shift {
                    buffer.push('⇧');
                }
            }
            ShortcutStyle::Standard => {
                if mods.primary || mods.control {
                    buffer.push_str("Ctrl+");
                }
                if mods.meta {
                    buffer.push_str("Meta+");
                }
                if mods.alt {
                    buffer.push_str("Alt+");
                }
                if mods.shift {
                    buffer.push_str("Shift+");
                }
            }
        }
        let key_display = display_key_code(self.code.as_str(), style);
        let _ = buffer.write_str(key_display);

        Str::from_owned(buffer)
    }
}

/// One registered binding inside a [`ShortcutMap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutBinding<A> {
    pub shortcut: Shortcut,
    pub action: A,
    pub label: Str,
    pub category: Str,
}

/// Two bindings in a [`ShortcutMap`] whose chords collide on the same physical key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortcutConflict<'map, A> {
    pub first: &'map ShortcutBinding<A>,
    pub duplicate: &'map ShortcutBinding<A>,
}

/// Declarative registry mapping [`Shortcut`] chords to typed screen actions with conflict detection, 1-line key
/// dispatch, and derived hotkey declaration lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutMap<A> {
    bindings: Vec<ShortcutBinding<A>>,
}

impl<A> Default for ShortcutMap<A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A> ShortcutMap<A> {
    /// Creates an empty shortcut registry.
    #[must_use]
    pub const fn new() -> Self {
        Self { bindings: Vec::new() }
    }

    /// Registers `shortcut` for `action` with human-readable `label`.
    pub fn bind(&mut self, shortcut: Shortcut, action: A, label: Str) -> &mut Self {
        self.bind_categorized(shortcut, action, label, Str::from_static(""))
    }

    /// Registers `shortcut` for `action` with human-readable `label` and `category`.
    pub fn bind_categorized(&mut self, shortcut: Shortcut, action: A, label: Str, category: Str) -> &mut Self {
        self.bindings.push(ShortcutBinding { shortcut, action, label, category });
        self
    }

    /// All registered bindings in registration order.
    #[must_use]
    pub fn bindings(&self) -> &[ShortcutBinding<A>] {
        &self.bindings
    }

    /// Number of registered bindings.
    #[must_use]
    pub fn len(&self) -> usize {
        self.bindings.len()
    }

    /// Whether the registry holds no bindings.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    /// Returns every pair of bindings whose chords collide on the same physical key press.
    #[must_use]
    pub fn conflicts(&self) -> Vec<ShortcutConflict<'_, A>> {
        let mut found = Vec::new();
        for (index, first) in self.bindings.iter().enumerate() {
            for duplicate in &self.bindings[index + 1..] {
                if first.shortcut.conflicts_with(&duplicate.shortcut) {
                    found.push(ShortcutConflict { first, duplicate });
                }
            }
        }

        found
    }

    /// Resolves an incoming [`Key`] event to the first matching registered action.
    #[must_use]
    pub fn resolve(&self, key: &Key) -> Option<&A> {
        self.bindings.iter().find(|binding| binding.shortcut.matches(key)).map(|binding| &binding.action)
    }

    /// Resolves a non-repeat [`Key`] event to the first matching registered action (ignores held-key auto-repeats).
    #[must_use]
    pub fn resolve_once(&self, key: &Key) -> Option<&A> {
        if key.repeat {
            return None;
        }

        self.resolve(key)
    }

    /// Returns deduplicated W3C key code strings for every standard key bound in this registry, suitable for deriving
    /// a screen's declared hotkeys.
    #[must_use]
    pub fn hotkey_codes(&self) -> Vec<&'static str> {
        let mut codes: Vec<&'static str> = Vec::new();
        for binding in &self.bindings {
            let Some(key_code) = binding.shortcut.key_code() else {
                continue;
            };
            let wire = key_code.as_str();
            if !codes.contains(&wire) {
                codes.push(wire);
            }
        }

        codes
    }

    /// Formats the shortcut hint for the first binding matching `action` in `style`.
    #[must_use]
    pub fn hint_for(&self, action: &A, style: ShortcutStyle) -> Option<Str>
    where
        A: PartialEq,
    {
        self.bindings.iter().find(|binding| &binding.action == action).map(|binding| binding.shortcut.label(style))
    }
}

/// Human-readable display label for a W3C physical key code under `style`.
fn display_key_code(code: &str, style: ShortcutStyle) -> &str {
    if let Some(letter) = code.strip_prefix("Key") {
        let is_single_upper = letter.len() == 1 && letter.as_bytes()[0].is_ascii_uppercase();
        if is_single_upper {
            return letter;
        }
    }
    if let Some(digit) = code.strip_prefix("Digit") {
        let is_single_digit = digit.len() == 1 && digit.as_bytes()[0].is_ascii_digit();
        if is_single_digit {
            return digit;
        }
    }
    match (code, style) {
        ("Space", _) => "Space",
        ("Enter" | "NumpadEnter", ShortcutStyle::Mac) => "↩",
        ("Enter" | "NumpadEnter", ShortcutStyle::Standard) => "Enter",
        ("Escape", ShortcutStyle::Mac) => "⎋",
        ("Escape", ShortcutStyle::Standard) => "Esc",
        ("Backspace", ShortcutStyle::Mac) => "⌫",
        ("Backspace", ShortcutStyle::Standard) => "Backspace",
        ("Delete", ShortcutStyle::Mac) => "⌦",
        ("Delete", ShortcutStyle::Standard) => "Del",
        ("Tab", ShortcutStyle::Mac) => "⇥",
        ("Tab", ShortcutStyle::Standard) => "Tab",
        ("ArrowUp", _) => "↑",
        ("ArrowDown", _) => "↓",
        ("ArrowLeft", _) => "←",
        ("ArrowRight", _) => "→",
        ("Minus", _) => "-",
        ("Equal", _) => "=",
        ("BracketLeft", _) => "[",
        ("BracketRight", _) => "]",
        ("Backslash", _) => "\\",
        ("Semicolon", _) => ";",
        ("Quote", _) => "'",
        ("Comma", _) => ",",
        ("Period", _) => ".",
        ("Slash", _) => "/",
        ("Backquote", _) => "`",
        _ => code,
    }
}

#[cfg(test)]
mod tests {
    use super::{Shortcut, ShortcutMap, ShortcutModifiers, ShortcutStyle};
    use crate::input::{Held, Key, KeyCode};
    use aethereal_data::{Str, text};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum StudioAction {
        PlayPause,
        Undo,
        Redo,
        ResetView,
        CommandPalette,
    }

    fn key(code: &'static str, held: Held) -> Key {
        Key { code: Str::from_static(code), key: Str::from_static(""), repeat: false, held }
    }

    #[test]
    fn shortcut_matches_primary_across_meta_and_control_and_rejects_extra_modifiers() {
        // Catches primary failing on macOS (meta) or Linux/Windows (control), or matching when extra shift/alt are held.
        let undo = Shortcut::primary("KeyZ");
        let redo = Shortcut::primary_shift("KeyZ");
        let space = Shortcut::key("Space");
        let meta_z = key("KeyZ", Held { meta: true, ..Held::default() });
        let ctrl_z = key("KeyZ", Held { control: true, ..Held::default() });
        let meta_shift_z = key("KeyZ", Held { meta: true, shift: true, ..Held::default() });
        let plain_z = key("KeyZ", Held::default());

        assert!(undo.matches(&meta_z));
        assert!(undo.matches(&ctrl_z));
        assert!(!undo.matches(&meta_shift_z));
        assert!(!undo.matches(&plain_z));
        assert!(redo.matches(&meta_shift_z));
        assert!(!redo.matches(&meta_z));
        assert!(space.matches(&key("Space", Held::default())));
        assert!(!space.matches(&key("Space", Held { alt: true, ..Held::default() })));
    }

    #[test]
    fn shortcut_labels_format_for_mac_and_standard_styles_without_panicking() {
        // Catches reversed modifier ordering, wrong glyph symbols, or unhandled W3C key code prefixes.
        let redo = Shortcut::primary_shift("KeyZ");
        let reset = Shortcut::alt("KeyR");
        let palette = Shortcut::primary("KeyK");
        let enter = Shortcut::from_code(KeyCode::Enter, ShortcutModifiers::PRIMARY);
        let escape = Shortcut::key("Escape");
        let digit = Shortcut::primary("Digit1");
        let unknown = Shortcut::key("MediaPlayPause");

        assert_eq!(redo.label(ShortcutStyle::Mac), "⌘⇧Z");
        assert_eq!(redo.label(ShortcutStyle::Standard), "Ctrl+Shift+Z");
        assert_eq!(reset.label(ShortcutStyle::Mac), "⌥R");
        assert_eq!(reset.label(ShortcutStyle::Standard), "Alt+R");
        assert_eq!(palette.label(ShortcutStyle::Mac), "⌘K");
        assert_eq!(palette.label(ShortcutStyle::Standard), "Ctrl+K");
        assert_eq!(enter.label(ShortcutStyle::Mac), "⌘↩");
        assert_eq!(enter.label(ShortcutStyle::Standard), "Ctrl+Enter");
        assert_eq!(escape.label(ShortcutStyle::Mac), "⎋");
        assert_eq!(escape.label(ShortcutStyle::Standard), "Esc");
        assert_eq!(digit.label(ShortcutStyle::Mac), "⌘1");
        assert_eq!(unknown.label(ShortcutStyle::Standard), "MediaPlayPause");
    }

    #[test]
    fn shortcut_map_resolves_actions_detects_conflicts_and_derives_hotkey_codes() {
        // Catches missed duplicate-chord collisions, overlapping primary/control collisions, wrong resolve order,
        // or duplicate/missing codes in derived hotkey_codes().
        let mut map = ShortcutMap::new();
        map.bind(Shortcut::key("Space"), StudioAction::PlayPause, text!("Play / Pause"))
            .bind(Shortcut::primary("KeyZ"), StudioAction::Undo, text!("Undo"))
            .bind(Shortcut::primary_shift("KeyZ"), StudioAction::Redo, text!("Redo"))
            .bind(Shortcut::alt("KeyR"), StudioAction::ResetView, text!("Reset View"))
            .bind(Shortcut::primary("KeyK"), StudioAction::CommandPalette, text!("Command Palette"));

        assert!(map.conflicts().is_empty());
        assert_eq!(map.hotkey_codes(), vec!["Space", "KeyZ", "KeyR", "KeyK"]);
        assert_eq!(map.resolve(&key("KeyZ", Held { meta: true, ..Held::default() })), Some(&StudioAction::Undo));
        assert_eq!(
            map.resolve(&key("KeyZ", Held { control: true, shift: true, ..Held::default() })),
            Some(&StudioAction::Redo)
        );
        assert_eq!(map.hint_for(&StudioAction::CommandPalette, ShortcutStyle::Mac), Some(text!("⌘K")));

        let mut repeated = key("Space", Held::default());
        repeated.repeat = true;
        assert_eq!(map.resolve(&repeated), Some(&StudioAction::PlayPause));
        assert_eq!(map.resolve_once(&repeated), None);

        // Exact duplicate and overlapping primary vs explicit control chords must both surface as conflicts.
        map.bind(Shortcut::control("KeyZ"), StudioAction::Undo, text!("Duplicate Ctrl+Z"));
        map.bind(Shortcut::primary("KeyK"), StudioAction::CommandPalette, text!("Duplicate Palette"));
        let conflicts = map.conflicts();
        assert_eq!(conflicts.len(), 2);
        assert_eq!(conflicts[0].first.label, "Undo");
        assert_eq!(conflicts[0].duplicate.label, "Duplicate Ctrl+Z");
        assert_eq!(conflicts[1].first.label, "Command Palette");
        assert_eq!(conflicts[1].duplicate.label, "Duplicate Palette");
    }
}

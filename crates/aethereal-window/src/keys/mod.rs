//! The keys' cascade (ADR-0055): a window's keys delivered top-down through the keys its actors declared in their draw
//! lists, in the declared order of the draw calls, until one blocks.
//!
//! An actor declares the keys it hears in a window with a `Keys` entry in its draw list, at its place in the sequence.
//! The renderer, the subscriber of the window's probes, sends the window those entries, the last called first,
//! [`KeysListed`], whenever they change. The window sends each key that goes down, as [`Keyed`], to the actor of each
//! entry whose [`KeySet`] holds it, from the top, until the first that blocks: so focus is a declaration, and a screen
//! that takes the keys lists `KeySet::All` with `blocks: true` while it wants them.
//!
//! - **A key that is down keeps whom its press was sent to:** its repeats and its release go there, however the
//!   entries changed since.
//! - **The window losing the keyboard lets every key go:** whoever holds one hears it come up then, as its release may
//!   never come, and not again when it does.
//! - **Typed text follows the `KeyDown` that typed it,** to wherever the latest key that went down was sent, as a host
//!   sends a key's text after it (ADR-0051).
//!
//! Keys, typed text, and repeats are not sent to a window's raw subscribers: one would hear keys a declaration above
//! it blocked, and blocking would then mean nothing.

mod code;

pub use code::KeyCode;

use crate::event::Event;
use crate::window::WindowId;
use aethereal_actor::ProtocolRef;
use aethereal_data::{Bound, Plain, Str};
use core::mem;
use std::collections::BTreeMap;

/// The keys an entry hears, each by its place on the keyboard, its `code`, as the W3C UI Events name it (`"KeyW"`,
/// `"Backquote"`), whatever the layout.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.key_set")]
pub enum KeySet {
    /// Every key.
    All,
    /// These keys.
    Of(Vec<Str>),
}

impl KeySet {
    /// The keys at `codes`.
    #[must_use]
    pub fn of<const N: usize>(codes: [&'static str; N]) -> Self {
        Self::Of(codes.into_iter().map(Str::from_static).collect())
    }

    /// The keys at typed [`KeyCode`]s.
    #[must_use]
    pub fn of_codes(codes: impl IntoIterator<Item = KeyCode>) -> Self {
        Self::Of(codes.into_iter().map(KeyCode::to_wire).collect())
    }

    /// Whether it holds the key at `code`.
    #[must_use]
    pub fn holds(&self, code: &str) -> bool {
        match self {
            Self::All => true,
            Self::Of(codes) => codes.iter().any(|held| held == code),
        }
    }
}

/// The `Keys` entries of the draw lists walked for a window's main frame, sent to the window's actor by the subscriber
/// of its probes whenever they change: the last called first. The window sends its keys through them from the next it
/// hears.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.window.keys_listed")]
pub struct KeysListed {
    pub entries: Vec<KeysEntry>,
}

/// One `Keys` entry: the entry numbered `entry`, from 0, of the draw list `actor` sent, the keys it hears, and whether
/// it blocks them from the entries beneath it.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.window.keys_entry")]
pub struct KeysEntry {
    pub actor: ProtocolRef<KeyHearer>,
    pub entry: u32,
    pub keys: KeySet,
    pub blocks: bool,
}

/// What an actor whose draw list declares keys handles.
pub type KeyHearer = (Keyed,);

/// A key or typed text, sent to an actor through the entry numbered `entry` of its draw list, which declared the keys
/// it hears in `window`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.keyed")]
pub struct Keyed {
    pub window: WindowId,
    pub entry: u32,
    pub event: KeyEvent,
}

/// What the keyboard did, named as [`Event`]'s keys and text are.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum KeyEvent {
    /// A key went down, or repeats as it is held, as [`Event::KeyDown`] says.
    KeyDown { code: Str, key: Str, repeat: bool },
    /// A key came up, as [`Event::KeyUp`] says, or the window lost the keyboard with it down.
    KeyUp { code: Str, key: Str },
    /// Text typed, as [`Event::Text`] says: sent where the key that typed it was.
    Text { text: Str },
    /// What the input method is composing, as [`Event::Composing`] says: sent where typed text goes.
    Composing { text: Str, caret: u32 },
}

impl KeyEvent {
    /// Parses the physical [`KeyCode`] of a `KeyDown` or `KeyUp` event (`None` for text/IME or unlisted keys).
    #[must_use]
    pub fn key_code(&self) -> Option<KeyCode> {
        match self {
            Self::KeyDown { code, .. } | Self::KeyUp { code, .. } => KeyCode::parse(code.as_str()),
            Self::Text { .. } | Self::Composing { .. } => None,
        }
    }
}

/// The most keys a window keeps a record of as down. Far more than a keyboard has, it bounds what performed keys that
/// never come up can hold (ADR-0046); a key pressed past it is sent through the entries as they stand, its release
/// too.
const MOST_KEYS_DOWN: usize = 256;

/// An entry a key is delivered to: an entry of an actor's draw list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
struct Reached {
    actor: ProtocolRef<KeyHearer>,
    entry: u32,
}

/// A key whose press the window heard and whose release it has not.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
enum Down {
    /// It is held, `key` what it last meant under the layout, and its repeats and its release go to `reached`, which
    /// its press was sent to.
    Held { key: Str, reached: Vec<Reached> },
    /// The window lost the keyboard with it down, and those who held it were told it came up: its own release, if one
    /// comes, goes to no one, and its next press is a new one.
    LetGo,
}

/// A window's keys, as its actor keeps them: the `Keys` entries as they were last listed, the last called first; each
/// key whose release has not come, by its `code`; and the entries the latest key that went down was sent to, which
/// typed text follows.
#[derive(Debug, Default, Bound)]
pub struct KeyCascade {
    listed: Vec<KeysEntry>,
    down: BTreeMap<Str, Down>,
    typing: Vec<Reached>,
}

impl KeyCascade {
    /// Takes in the entries a frame lists, which every key from the next goes through. Keys down keep whom their presses
    /// were sent to.
    pub fn listed(&mut self, listed: KeysListed) {
        self.listed = listed.entries;
    }

    /// Takes in `event`, heard by `window`, and answers whom it is sent to, in order: a press goes through the entries
    /// and is recorded, unless its key is down already, when it goes as its record says, as a repeat does; a release
    /// goes as its press did, and its record is dropped; typed text goes where the latest press went. The window losing
    /// the keyboard lets every key held go, each to whoever holds it. Any other event is not the keys'.
    pub fn heard(&mut self, window: WindowId, event: &Event) -> Vec<(ProtocolRef<KeyHearer>, Keyed)> {
        let (reached, event) = match event {
            Event::KeyDown { code, key, repeat } => {
                let reached = self.press(code, key);
                (reached, KeyEvent::KeyDown { code: code.clone(), key: key.clone(), repeat: *repeat })
            }
            Event::KeyUp { code, key } => {
                let reached = self.release(code);
                (reached, KeyEvent::KeyUp { code: code.clone(), key: key.clone() })
            }
            Event::Text { text } => (self.text_targets(), KeyEvent::Text { text: text.clone() }),
            Event::Composing { text, caret } => {
                (self.text_targets(), KeyEvent::Composing { text: text.clone(), caret: *caret })
            }
            Event::FocusLost => return self.let_go(window),
            Event::PointerMoved { .. }
            | Event::PointerDown { .. }
            | Event::PointerUp { .. }
            | Event::Wheel { .. }
            | Event::Resized(_)
            | Event::Moded(_)
            | Event::FocusGained
            | Event::FileDropped { .. }
            | Event::CloseRequested
            | Event::Closed => return Vec::new(),
        };

        keyed(window, &reached, &event).collect()
    }

    /// The entries a press of the key at `code`, which means `key`, is sent to: those that hold it, when it is down
    /// already, or those it reaches through the entries. It is recorded as held by them, unless the record is full.
    /// Typed text follows them from here.
    fn press(&mut self, code: &Str, key: &Str) -> Vec<Reached> {
        let reached = match self.down.get(code) {
            Some(Down::Held { reached, .. }) => reached.clone(),
            Some(Down::LetGo) | None => cascade(&self.listed, code),
        };
        let has_room = self.down.len() < MOST_KEYS_DOWN;
        let is_recorded = self.down.contains_key(code);
        if is_recorded || has_room {
            self.down.insert(code.clone(), Down::Held { key: key.clone(), reached: reached.clone() });
        }
        self.typing.clone_from(&reached);

        reached
    }

    /// The entries the release of the key at `code` is sent to, its record dropped: those that hold it; none, when the
    /// window let it go already; or with no record, those it reaches through the entries.
    fn release(&mut self, code: &Str) -> Vec<Reached> {
        match self.down.remove(code) {
            Some(Down::Held { reached, .. }) => reached,
            Some(Down::LetGo) => Vec::new(),
            None => cascade(&self.listed, code),
        }
    }

    /// Lets every key held go, as `window` loses the keyboard, and answers a release of each for the entries that hold
    /// it. A key let go before is told no one again.
    fn let_go(&mut self, window: WindowId) -> Vec<(ProtocolRef<KeyHearer>, Keyed)> {
        let mut sent = Vec::new();
        for (code, down) in &mut self.down {
            let Down::Held { key, reached } = mem::replace(down, Down::LetGo) else {
                continue;
            };
            let event = KeyEvent::KeyUp { code: code.clone(), key };
            sent.extend(keyed(window, &reached, &event));
        }

        sent
    }

    /// Recipients for committed or composed text: follows the active pressed key when held or still listed,
    /// otherwise falls back to the topmost `KeySet::All` typist entries in `self.listed` so IME or synthetic
    /// text commits work even before a physical `KeyDown` or after a draw-list entry reindex.
    fn text_targets(&self) -> Vec<Reached> {
        let typing_still_listed = !self.typing.is_empty()
            && self
                .typing
                .iter()
                .any(|target| self.listed.iter().any(|item| item.actor == target.actor && item.entry == target.entry));
        let is_held = self.down.values().any(|down| matches!(down, Down::Held { .. }));
        if is_held || typing_still_listed {
            return self.typing.clone();
        }
        cascade_typing(&self.listed)
    }
}

/// `event`, heard by `window`, as sent to each entry of `reached`.
fn keyed<'a>(
    window: WindowId,
    reached: &'a [Reached],
    event: &'a KeyEvent,
) -> impl Iterator<Item = (ProtocolRef<KeyHearer>, Keyed)> + use<'a> {
    reached.iter().map(move |to| (to.actor, Keyed { window, entry: to.entry, event: event.clone() }))
}

/// Entries in `listed` that accept arbitrary text (`KeySet::All`), stopping at the first blocking one.
fn cascade_typing(listed: &[KeysEntry]) -> Vec<Reached> {
    let mut reached = Vec::new();
    for item in listed {
        if !matches!(item.keys, KeySet::All) {
            continue;
        }
        reached.push(Reached { actor: item.actor, entry: item.entry });
        if item.blocks {
            break;
        }
    }
    reached
}

/// The entries the key at `code` reaches through `listed`, from its top: each whose set holds it, until the first of
/// those that blocks, which is reached too. An entry whose set does not hold it is passed over, whether it blocks or
/// not.
fn cascade(listed: &[KeysEntry], code: &str) -> Vec<Reached> {
    let mut reached = Vec::new();
    for listed in listed {
        if !listed.keys.holds(code) {
            continue;
        }
        reached.push(Reached { actor: listed.actor, entry: listed.entry });
        if listed.blocks {
            break;
        }
    }

    reached
}

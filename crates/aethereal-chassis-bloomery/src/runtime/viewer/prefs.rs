//! Studio-local mutable viewer preferences persisted outside both Git trees and the append-only `Journal`
//! (Bloomery ADR-0007 §4.5).
//!
//! Stores:
//! - per-file explicit `"View as: …"` choices,
//! - per-project and Studio global matcher-to-viewer defaults, and
//! - LRU-bounded opaque per-file viewer state blobs (camera orbit, mood, overlay toggles; capped at
//!   [`MAX_VIEWER_STATE_BYTES`]).

use aethereal_bloomery_journal::StageId;
use aethereal_bloomery_stage::{
    MAX_VIEWER_STATE_BYTES, ViewerDefaultEntry, ViewerDefaultScope, ViewerKind, ViewerMatcher,
};
use aethereal_bloomery_tree::TreePath;
use aethereal_data::{
    Budget, KindName, Plain, Schema as _, SchemaNodes, Str, from_bytes, from_json, to_bytes, to_json_pretty,
};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;

/// Current on-disk JSON schema version for `viewer-prefs.json`.
pub const VIEWER_PREFS_FORMAT_VERSION: u32 = 1;

/// Maximum number of per-file viewer state blobs retained in `viewer-prefs.json` (LRU evicted).
pub const MAX_SAVED_STATE_ENTRIES: usize = 256;

/// Maximum JSON decode budget when loading `viewer-prefs.json` (16 MiB).
const PREFS_JSON_BUDGET_BYTES: usize = 16 * 1024 * 1024;

/// One persisted per-file `"View as: …"` selection.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.file_choice")]
pub struct FileViewerChoice {
    pub stage: StageId,
    pub path: TreePath,
    pub viewer: ViewerKind,
}

/// One persisted studio-local opaque viewer state entry (LRU-ordered by `last_used_seq`).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.saved_state_entry")]
pub struct SavedViewerStateEntry {
    pub stage: StageId,
    pub path: TreePath,
    pub actor_kind: KindName,
    pub last_used_seq: u64,
    /// Lowercase hexadecimal encoding of the viewer's opaque state bytes (`<= MAX_VIEWER_STATE_BYTES`).
    pub state_hex: Str,
}

/// Serializable document stored in `<bloomery-data-dir>/viewer-prefs.json`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.prefs_document")]
pub struct ViewerPrefsDocument {
    pub format_version: u32,
    pub next_lru_seq: u64,
    pub file_choices: Vec<FileViewerChoice>,
    pub defaults: Vec<ViewerDefaultEntry>,
    pub saved_states: Vec<SavedViewerStateEntry>,
}

impl Default for ViewerPrefsDocument {
    fn default() -> Self {
        Self {
            format_version: VIEWER_PREFS_FORMAT_VERSION,
            next_lru_seq: 1,
            file_choices: Vec::new(),
            defaults: Vec::new(),
            saved_states: Vec::new(),
        }
    }
}

/// In-memory and disk-backed studio-local viewer preferences store.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.viewer.prefs_store")]
pub struct ViewerPrefsStore {
    doc: ViewerPrefsDocument,
}

impl ViewerPrefsStore {
    /// Creates an empty in-memory store.
    #[must_use]
    pub fn new() -> Self {
        Self { doc: ViewerPrefsDocument::default() }
    }

    /// Loads preferences from `path`, calmly falling back to defaults if the file does not exist or cannot be parsed.
    #[must_use]
    #[allow(
        clippy::disallowed_methods,
        reason = "studio-local mutable viewer-prefs.json lives outside the append-only Journal and Git trees"
    )]
    pub fn load_or_default(path: &Path) -> Self {
        let Ok(text) = fs::read_to_string(path) else {
            return Self::new();
        };
        Self::from_json_str(&text).unwrap_or_default()
    }

    /// Decodes a [`ViewerPrefsStore`] from pretty/compact ADR-0007 JSON text.
    #[must_use]
    pub fn from_json_str(text: &str) -> Option<Self> {
        let schema = SchemaNodes::of(&ViewerPrefsDocument::SHAPE);
        let mut budget = Budget::new(PREFS_JSON_BUDGET_BYTES);
        let bytes = from_json(&schema, text, &mut budget).ok()?;
        let mut decode_budget = Budget::new(PREFS_JSON_BUDGET_BYTES);
        let doc: ViewerPrefsDocument = from_bytes(&bytes, &mut decode_budget).ok()?;
        if doc.format_version != VIEWER_PREFS_FORMAT_VERSION {
            return None;
        }
        Some(Self { doc })
    }

    /// Serializes this store as pretty JSON text using `aethereal-data`'s schema-driven JSON codec.
    #[must_use]
    pub fn to_json_string(&self) -> Option<String> {
        let bytes = to_bytes(&self.doc).ok()?;
        let schema = SchemaNodes::of(&ViewerPrefsDocument::SHAPE);
        let mut budget = Budget::new(PREFS_JSON_BUDGET_BYTES);
        to_json_pretty(&schema, &bytes, &mut budget).ok().map(|json| String::from(json.as_str()))
    }

    /// Atomically persists this store to `path` via write-to-temp + rename.
    ///
    /// # Errors
    ///
    /// Returns an `io::Error` if serialization, directory creation, write, or rename fails.
    #[allow(
        clippy::disallowed_methods,
        reason = "studio-local mutable viewer-prefs.json lives outside the append-only Journal and Git trees"
    )]
    pub fn save_atomic(&self, path: &Path) -> io::Result<()> {
        let json = self.to_json_string().ok_or_else(|| io::Error::other("failed to serialize viewer-prefs.json"))?;
        if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            fs::create_dir_all(parent)?;
        }
        let temp_path = temp_sibling_path(path);
        fs::write(&temp_path, json)?;
        fs::rename(&temp_path, path)?;
        Ok(())
    }

    /// Returns the explicit per-file viewer choice for `(stage, path)`, if recorded.
    #[must_use]
    pub fn file_choice(&self, stage: StageId, path: &TreePath) -> Option<&ViewerKind> {
        self.doc
            .file_choices
            .iter()
            .find(|entry| entry.stage == stage && entry.path == *path)
            .map(|entry| &entry.viewer)
    }

    /// Records or updates the explicit per-file viewer choice for `(stage, path)`.
    pub fn set_file_choice(&mut self, stage: StageId, path: TreePath, viewer: ViewerKind) {
        if let Some(existing) =
            self.doc.file_choices.iter_mut().find(|entry| entry.stage == stage && entry.path == path)
        {
            existing.viewer = viewer;
        } else {
            self.doc.file_choices.push(FileViewerChoice { stage, path, viewer });
        }
    }

    /// Returns the configured default viewer for `(scope, matcher)`, if any.
    #[must_use]
    pub fn default_for(&self, scope: ViewerDefaultScope, matcher: &ViewerMatcher) -> Option<&ViewerKind> {
        self.doc
            .defaults
            .iter()
            .find(|entry| entry.scope == scope && entry.matcher == *matcher)
            .map(|entry| &entry.viewer)
    }

    /// Sets or replaces a per-project or Studio global default association for `matcher`.
    pub fn set_default(&mut self, scope: ViewerDefaultScope, matcher: ViewerMatcher, viewer: ViewerKind) {
        if let Some(existing) =
            self.doc.defaults.iter_mut().find(|entry| entry.scope == scope && entry.matcher == matcher)
        {
            existing.viewer = viewer;
        } else {
            self.doc.defaults.push(ViewerDefaultEntry { scope, matcher, viewer });
        }
        self.doc.defaults.sort_by(|a, b| a.scope.cmp(&b.scope).then_with(|| a.matcher.cmp(&b.matcher)));
    }

    /// Removes a configured default association for `(scope, matcher)`, returning whether an entry was removed.
    pub fn clear_default(&mut self, scope: ViewerDefaultScope, matcher: &ViewerMatcher) -> bool {
        let before = self.doc.defaults.len();
        self.doc.defaults.retain(|entry| !(entry.scope == scope && entry.matcher == *matcher));
        self.doc.defaults.len() != before
    }

    /// Returns all configured default associations in deterministic order.
    #[must_use]
    pub fn defaults(&self) -> &[ViewerDefaultEntry] {
        &self.doc.defaults
    }

    /// Reads the saved studio-local opaque viewer state for `(stage, path, actor_kind)`, if present and valid hex.
    #[must_use]
    pub fn saved_state(&self, stage: StageId, path: &TreePath, actor_kind: &KindName) -> Option<Vec<u8>> {
        let entry = self
            .doc
            .saved_states
            .iter()
            .find(|item| item.stage == stage && item.path == *path && item.actor_kind == *actor_kind)?;
        decode_hex(entry.state_hex.as_str())
    }

    /// Stores or updates the studio-local opaque viewer state for `(stage, path, actor_kind)`, enforcing
    /// [`MAX_VIEWER_STATE_BYTES`] and LRU eviction at [`MAX_SAVED_STATE_ENTRIES`].
    ///
    /// Returns `false` if `bytes.len() > MAX_VIEWER_STATE_BYTES`.
    pub fn put_saved_state(&mut self, stage: StageId, path: TreePath, actor_kind: KindName, bytes: &[u8]) -> bool {
        if bytes.len() > MAX_VIEWER_STATE_BYTES {
            return false;
        }
        let seq = self.doc.next_lru_seq;
        self.doc.next_lru_seq = self.doc.next_lru_seq.saturating_add(1);
        let state_hex = encode_hex(bytes);

        if let Some(existing) = self
            .doc
            .saved_states
            .iter_mut()
            .find(|item| item.stage == stage && item.path == path && item.actor_kind == actor_kind)
        {
            existing.last_used_seq = seq;
            existing.state_hex = state_hex;
        } else {
            self.doc.saved_states.push(SavedViewerStateEntry {
                stage,
                path,
                actor_kind,
                last_used_seq: seq,
                state_hex,
            });
        }

        while self.doc.saved_states.len() > MAX_SAVED_STATE_ENTRIES {
            if let Some((oldest_idx, _)) =
                self.doc.saved_states.iter().enumerate().min_by_key(|(_, item)| item.last_used_seq)
            {
                self.doc.saved_states.swap_remove(oldest_idx);
            } else {
                break;
            }
        }
        true
    }

    /// Returns the number of currently stored per-file viewer state entries.
    #[must_use]
    pub fn saved_state_count(&self) -> usize {
        self.doc.saved_states.len()
    }
}

fn temp_sibling_path(path: &Path) -> PathBuf {
    let file_name = path.file_name().and_then(|name| name.to_str()).unwrap_or("viewer-prefs.json");
    let temp_name = format!("{file_name}.tmp.{}", process::id());
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(temp_name),
        _ => PathBuf::from(temp_name),
    }
}

fn encode_hex(bytes: &[u8]) -> Str {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    Str::copy_str(&out)
}

fn decode_hex(raw: &str) -> Option<Vec<u8>> {
    let bytes = raw.as_bytes();
    if !bytes.len().is_multiple_of(2) || bytes.len() / 2 > MAX_VIEWER_STATE_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.chunks_exact(2) {
        let hi = hex_nibble(chunk[0])?;
        let lo = hex_nibble(chunk[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

const fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

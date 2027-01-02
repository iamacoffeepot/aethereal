//! Studio-local mutable audio output preferences persisted outside both Git trees and the append-only `Journal`
//! (`<bloomery-data-dir>/audio-prefs.json`).

use aethereal_audio::{AudioDeviceSelection, sanitize_master_gain};
use aethereal_chassis_headless::whole_file;
use aethereal_data::{Budget, Plain, Schema as _, SchemaNodes, from_bytes, from_json, to_bytes, to_json_pretty};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process;

/// Current on-disk JSON schema version for `audio-prefs.json`.
pub const AUDIO_PREFS_FORMAT_VERSION: u32 = 1;

/// Maximum JSON decode budget when loading `audio-prefs.json` (1 MiB).
const PREFS_JSON_BUDGET_BYTES: usize = 1024 * 1024;

/// Serializable audio preferences stored in `<bloomery-data-dir>/audio-prefs.json`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.audio.prefs_document")]
pub struct AudioPrefsDocument {
    pub format_version: u32,
    pub selection: AudioDeviceSelection,
    pub master_gain: f32,
    pub muted: bool,
}

impl Default for AudioPrefsDocument {
    fn default() -> Self {
        Self {
            format_version: AUDIO_PREFS_FORMAT_VERSION,
            selection: AudioDeviceSelection::SystemDefault,
            master_gain: 1.0,
            muted: false,
        }
    }
}

/// Result of attempting to load persisted audio output preferences from disk.
#[derive(Debug, Clone, PartialEq)]
pub enum LoadedAudioPrefs {
    /// No readable preferences file existed on disk; keep live defaults without reopening the stream.
    Absent,
    /// A valid preferences file was loaded and should be applied to the host audio controller.
    Loaded(AudioPrefsDocument),
}

/// Disk-backed studio-local audio output preferences store.
pub struct AudioPrefsStore;

impl AudioPrefsStore {
    /// Loads preferences from `path`, returning [`LoadedAudioPrefs::Absent`] when the file is missing or malformed.
    #[must_use]
    #[allow(
        clippy::disallowed_methods,
        reason = "studio-local mutable audio-prefs.json lives outside the append-only Journal and Git trees"
    )]
    pub fn load(path: &Path) -> LoadedAudioPrefs {
        let Ok(text) = fs::read_to_string(path) else {
            return LoadedAudioPrefs::Absent;
        };
        match Self::from_json_str(&text) {
            Some(doc) => LoadedAudioPrefs::Loaded(doc),
            None => LoadedAudioPrefs::Absent,
        }
    }

    /// Decodes an [`AudioPrefsDocument`] from schema-driven JSON text.
    #[must_use]
    pub fn from_json_str(text: &str) -> Option<AudioPrefsDocument> {
        let schema = SchemaNodes::of(&AudioPrefsDocument::SHAPE);
        let mut budget = Budget::new(PREFS_JSON_BUDGET_BYTES);
        let bytes = from_json(&schema, text, &mut budget).ok()?;
        let mut decode_budget = Budget::new(PREFS_JSON_BUDGET_BYTES);
        let mut doc: AudioPrefsDocument = from_bytes(&bytes, &mut decode_budget).ok()?;
        if doc.format_version != AUDIO_PREFS_FORMAT_VERSION {
            return None;
        }
        doc.master_gain = sanitize_master_gain(doc.master_gain);

        Some(doc)
    }

    /// Encodes `doc` as pretty JSON text using `aethereal-data`'s schema-driven JSON codec.
    #[must_use]
    pub fn to_json_string(doc: &AudioPrefsDocument) -> Option<String> {
        let normalized = AudioPrefsDocument {
            format_version: AUDIO_PREFS_FORMAT_VERSION,
            selection: doc.selection.clone(),
            master_gain: sanitize_master_gain(doc.master_gain),
            muted: doc.muted,
        };
        let bytes = to_bytes(&normalized).ok()?;
        let schema = SchemaNodes::of(&AudioPrefsDocument::SHAPE);
        let mut budget = Budget::new(PREFS_JSON_BUDGET_BYTES);

        to_json_pretty(&schema, &bytes, &mut budget).ok().map(|json| String::from(json.as_str()))
    }

    /// Atomically persists `doc` to `path` via temp-file write and rename.
    ///
    /// # Errors
    ///
    /// Returns any filesystem error creating parent directories, writing the temporary file, or renaming into place.
    #[allow(
        clippy::disallowed_methods,
        reason = "studio-local mutable audio-prefs.json lives outside the append-only Journal and Git trees"
    )]
    pub fn save(doc: &AudioPrefsDocument, path: &Path) -> io::Result<()> {
        let Some(json) = Self::to_json_string(doc) else {
            return Err(io::Error::other("failed to encode audio preferences as JSON"));
        };
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let temp_path = temp_prefs_path(path);
        whole_file::replace(path, &temp_path, json.as_bytes())
    }
}

fn temp_prefs_path(path: &Path) -> PathBuf {
    let file_name = path.file_name().and_then(|name| name.to_str()).unwrap_or("audio-prefs.json");
    let pid = process::id();
    let temp_name = format!(".{file_name}.{pid}.tmp");
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(temp_name),
        _ => PathBuf::from(temp_name),
    }
}

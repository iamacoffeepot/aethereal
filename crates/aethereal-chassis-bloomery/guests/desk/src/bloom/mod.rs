//! `.bloom` project bundle import, pre-run static capability trust review, per-project right-panel Export state,
//! native file-picker integration, and tool dispatch.

mod export;
mod import;
mod picker;
mod trust;

use crate::{BloomModalNode, Desk, DeskNode};
use aethereal_bloomery_bundle::{BloomInspection, BundleMode};
use aethereal_data::{Plain, Str, text};

/// Maximum encoded bytes read from a `.bloom` tool reply blob.
const BLOOM_REPLY_BUDGET_BYTES: usize = 2 * 1024 * 1024;

/// View-model row for one declared actor inside the `.bloom` Trust Review modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BloomActorItem {
    pub index: u64,
    pub name: Str,
    pub meta: Str,
}

/// View-model row for one declared host capability inside the `.bloom` Trust Review modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BloomCapabilityItem {
    pub index: u64,
    pub badge: Str,
    pub root_kind: Str,
    pub label: Str,
    pub elevated: bool,
}

/// Ephemeral state machine for the centered `.bloom` Import & Capability Trust Review modal.
#[derive(Debug, Default)]
pub enum BloomModalState {
    #[default]
    Closed,
    /// Prompt asking the user for a `.bloom` file path (or inviting drag-and-drop onto the window).
    ImportPrompt { path_draft: String, status: String, is_error: bool, loading: bool },
    /// Pre-run Capability & Trust Review displaying compiler-verified `aethereal.declared` capabilities before launch.
    TrustReview { path: String, inspection: Box<BloomInspection>, importing: bool, error: String },
}

/// Which Desk path field requested a native OS file dialog via [`PickFile`](aethereal_window::PickFile).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.file_pick_target")]
pub enum BloomFilePickTarget {
    ImportBundle,
    ExportProjectDir,
    ExportOutputFile,
}

/// Ephemeral in-flight flags preventing duplicate overlapping native file dialogs.
#[derive(Debug, Default)]
pub struct BloomPickerState {
    pub import_open: bool,
    pub export_dir_open: bool,
    pub export_output_open: bool,
}

/// Ephemeral state for the per-project `Export` tab inside the right Project Panel.
#[derive(Debug, Default)]
pub struct BloomExportState {
    pub synced_stage: Option<aethereal_bloomery_stage::StageId>,
    pub project_title: String,
    pub builtin_screen: String,
    pub project_dir_draft: String,
    pub output_path_draft: String,
    pub mode: BundleMode,
    pub exporting: bool,
    pub status: String,
    pub is_error: bool,
}

impl Desk {
    /// Updates `bloom_modal` and keeps `Screen`'s modal `Tab` focus trap strictly synchronized with it.
    fn set_bloom_modal(&mut self, next: BloomModalState) {
        let open = !matches!(next, BloomModalState::Closed);
        self.drawer_cache.bloom_modal = next;
        if open {
            self.ui.trap_focus_within(DeskNode::BloomModal(BloomModalNode::BloomModalOverlay).path());
        } else {
            self.ui.clear_focus_trap();
        }
    }
}

/// Formats a byte count cleanly in bytes, KB, or MB.
fn format_byte_size(bytes: u64) -> Str {
    if bytes < 1024 {
        text!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        let kb_tenths = (bytes * 10) / 1024;
        text!("{}.{} KB", kb_tenths / 10, kb_tenths % 10)
    } else {
        let mb_tenths = (bytes * 10) / (1024 * 1024);
        text!("{}.{} MB", mb_tenths / 10, mb_tenths % 10)
    }
}

fn path_basename(path: &str) -> &str {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().filter(|part| !part.is_empty()).unwrap_or(trimmed)
}

fn path_parent(path: &str) -> &str {
    let trimmed = path.trim().trim_end_matches(['/', '\\']);
    match trimmed.rfind(['/', '\\']) {
        Some(0) => "/",
        Some(index) => &trimmed[..index],
        None => "",
    }
}

fn ensure_bloom_extension(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::from("project.bloom");
    }
    if trimmed.len() >= 6 && trimmed[trimmed.len() - 6..].eq_ignore_ascii_case(".bloom") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.bloom")
    }
}

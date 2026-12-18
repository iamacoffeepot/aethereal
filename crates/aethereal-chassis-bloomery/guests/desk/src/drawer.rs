//! Right-side Studio drawer: worker & patch queue, diff/Sabi review surface, and workspace file browser for [`Desk`].

use crate::Desk;
use crate::items::{
    DiffLineItem, DrawerTab, FileEntry, FileLineItem, PatchItem, StageLens, WorkerItem, clamp_chip_label,
    worker_phase_label, worker_step_items,
};
use aethereal_bloomery_desk_ui::marks;
use aethereal_bloomery_desk_ui::review::{self, DiffLineKind, classify_diff_line};
use aethereal_bloomery_desk_ui::styles;
use aethereal_bloomery_desk_ui::syntax;
use aethereal_bloomery_stage::{MergeStatus, QueuedPatch, WorkerJob};
use aethereal_data::{Str, text};
use aethereal_render::text::Colour;
use aethereal_ui::markdown::{Blocks, Document};
use aethereal_ui::prelude::*;

impl Desk {
    pub(crate) fn file_is_markdown(&self) -> bool {
        self.file_open_path.as_deref().is_some_and(|path| {
            path.to_ascii_lowercase().ends_with(".md") || path.to_ascii_lowercase().ends_with(".markdown")
        })
    }
    pub(crate) fn show_file_markdown_toggle(&self) -> bool {
        self.file_has_open_file() && self.file_is_markdown()
    }
    pub(crate) fn show_file_markdown_rendered(&self) -> bool {
        self.file_has_open_file() && self.file_is_markdown() && self.file_markdown_rendered
    }
    pub(crate) fn show_file_plain_lines(&self) -> bool {
        self.file_has_open_file() && !(self.file_is_markdown() && self.file_markdown_rendered)
    }
    pub(crate) fn file_markdown_toggle_label(&self) -> &'static str {
        if self.file_markdown_rendered {
            "Plain"
        } else {
            "Rendered"
        }
    }
    pub(crate) fn file_markdown_blocks(&self) -> Blocks {
        self.drawer_cache.file_markdown_blocks.clone()
    }
    /// Recomputes cached Files-tab syntax-highlighted lines and Markdown blocks whenever the open file or theme changes.
    pub(crate) fn refresh_file_view_cache(&mut self) {
        let lang = self.file_open_path.as_deref().map_or(syntax::Language::Plain, syntax::Language::from_path);
        self.drawer_cache.file_line_items = self
            .file_open_lines
            .iter()
            .enumerate()
            .map(|(idx, line)| FileLineItem {
                number: (idx + 1) as u64,
                gutter: text!("{:>3}", idx + 1),
                text: line.clone(),
                runs: syntax::highlight_line(line.as_str(), lang, self.theme),
            })
            .collect();
        self.drawer_cache.file_markdown_blocks = if self.file_is_markdown() {
            let joined = self.file_open_lines.iter().map(Str::as_str).collect::<Vec<_>>().join("\n");
            Document::new(&joined).blocks()
        } else {
            Blocks::default()
        };
    }
    /// Recomputes cached Review-tab summary Markdown blocks and collapsible diff rows whenever the active patch,
    /// collapsed file set, or stage hub snapshot changes.
    pub(crate) fn refresh_review_view_cache(&mut self) {
        let md = self.open_review_patch().map_or_else(Str::empty, review::build_review_markdown_summary);
        self.drawer_cache.review_markdown_blocks = if md.is_empty() {
            Blocks::default()
        } else {
            Document::new(md.as_str()).blocks()
        };
        self.drawer_cache.review_collapsible_rows = self
            .open_review_patch()
            .map_or_else(Vec::new, |patch| review::build_collapsible_diff_rows(patch, &self.collapsed_review_files));
    }
    pub(crate) fn is_drawer_queue(&self) -> bool {
        self.drawer_tab == DrawerTab::Queue
    }
    pub(crate) fn is_drawer_review(&self) -> bool {
        self.drawer_tab == DrawerTab::Review
    }
    pub(crate) fn is_drawer_files(&self) -> bool {
        self.drawer_tab == DrawerTab::Files
    }
    pub(crate) fn show_queue_demo_lens_btn(&self) -> bool {
        !self.is_on_void() && self.is_drawer_queue()
    }
    pub(crate) fn show_demo_queue_btn(&self) -> bool {
        self.is_queue_empty() && self.is_drawer_queue()
    }
    pub(crate) fn review_is_previewing(&self) -> bool {
        self.open_review_patch().is_some_and(|patch| patch.previewing)
    }
    pub(crate) fn review_is_diff_mode(&self) -> bool {
        !self.review_is_previewing()
    }
    pub(crate) fn file_has_open_file(&self) -> bool {
        self.file_open_path.is_some()
    }
    pub(crate) fn file_can_go_up(&self) -> bool {
        self.file_dir_stack.len() > 1 && self.file_open_path.is_none()
    }
    pub(crate) fn file_breadcrumb_label(&self) -> String {
        if let Some(open) = &self.file_open_path {
            return String::from(open.as_str());
        }
        if self.file_dir_stack.is_empty() {
            return String::from("Workspace");
        }
        let mut parts = Vec::with_capacity(self.file_dir_stack.len());
        for (idx, (label, _)) in self.file_dir_stack.iter().enumerate() {
            if idx == 0 {
                parts.push(self.file_branch.as_str());
            } else {
                parts.push(label.as_str());
            }
        }
        parts.join(" / ")
    }
    pub(crate) fn file_status_label(&self) -> String {
        String::from(self.file_status.as_str())
    }
    pub(crate) fn file_entries_view(&self) -> Vec<FileEntry> {
        self.file_entries.clone()
    }
    pub(crate) fn file_line_items(&self) -> Vec<FileLineItem> {
        self.drawer_cache.file_line_items.clone()
    }
    pub(crate) fn open_review_patch(&self) -> Option<&QueuedPatch> {
        let patch_id = self.open_review_patch_id?;
        self.stage_hub.patches.iter().find(|patch| patch.id == patch_id)
    }
    pub(crate) fn has_open_review_tab(&self) -> bool {
        self.open_review_patch().is_some()
    }
    pub(crate) fn is_review_lens_active(&self) -> bool {
        matches!(self.active_lens, StageLens::Review { patch_id, .. } if self.open_review_patch_id == Some(patch_id))
    }
    pub(crate) fn is_review_diff_mode(&self) -> bool {
        matches!(self.active_lens, StageLens::Review { patch_id, live_preview: false } if self.open_review_patch_id == Some(patch_id))
    }
    pub(crate) fn is_review_live_mode(&self) -> bool {
        matches!(self.active_lens, StageLens::Review { patch_id, live_preview: true } if self.open_review_patch_id == Some(patch_id))
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn show_review_diff_surface(&self) -> bool {
        false
    }
    pub(crate) fn review_tab_label(&self) -> String {
        let Some(patch) = self.open_review_patch() else {
            return String::new();
        };
        let mode = if self.is_review_live_mode() {
            "Live"
        } else {
            "Diff"
        };
        format!("Review: {} ({mode})", clamp_chip_label(patch.title.as_str(), 22))
    }
    pub(crate) fn review_patch_title(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| String::from(patch.title.as_str()))
    }
    pub(crate) fn review_patch_stage(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| String::from(patch.stage.as_str()))
    }
    pub(crate) fn review_patch_clean(&self) -> bool {
        self.open_review_patch().is_some_and(|patch| patch.merge_status == MergeStatus::Clean)
    }
    pub(crate) fn review_patch_merge_label(&self) -> &'static str {
        if self.review_patch_clean() {
            "Clean"
        } else {
            "Overlaps"
        }
    }
    pub(crate) fn review_patch_sabi_cost(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| {
            if patch.sabi_cost.is_empty() {
                String::from("1 crate · verified")
            } else {
                String::from(patch.sabi_cost.as_str())
            }
        })
    }
    pub(crate) fn review_patch_sabi_attention(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| {
            if patch.sabi_attention.is_empty() {
                String::from(patch.summary.as_str())
            } else {
                String::from(patch.sabi_attention.as_str())
            }
        })
    }
    pub(crate) fn review_patch_files(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| String::from(patch.files_touched.as_str()))
    }
    pub(crate) fn review_patch_branch(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| String::from(patch.branch.as_str()))
    }
    pub(crate) fn review_patch_summary(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| String::from(patch.summary.as_str()))
    }
    pub(crate) fn review_diff_lines(&self) -> Vec<DiffLineItem> {
        let Some(patch) = self.open_review_patch() else {
            return Vec::new();
        };
        patch
            .diff_lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let kind = classify_diff_line(line.as_str());
                let gutter = if kind == DiffLineKind::Hunk {
                    Str::from_static("··")
                } else {
                    text!("{:>2}", index + 1)
                };
                DiffLineItem { number: index as u64, gutter, text: line.clone(), kind }
            })
            .collect()
    }
    pub(crate) fn show_preview_banner(&self) -> bool {
        !self.is_on_void() && self.has_previewing_patch()
    }
    pub(crate) fn show_queue_dot(&self) -> bool {
        self.has_active_workers() || self.has_ready_patches()
    }
    pub(crate) fn has_ready_patches(&self) -> bool {
        !self.stage_hub.patches.is_empty()
    }
    pub(crate) fn has_active_workers(&self) -> bool {
        !self.stage_hub.workers.is_empty()
    }
    pub(crate) fn is_queue_empty(&self) -> bool {
        self.stage_hub.workers.is_empty() && self.stage_hub.patches.is_empty()
    }
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    pub(crate) fn drawer_panel_icon(&self) -> SvgSource {
        marks::drawer_panel()
    }
    #[must_use]
    pub fn show_queue_count_badge(&self) -> bool {
        !self.stage_hub.workers.is_empty() || !self.stage_hub.patches.is_empty()
    }
    #[must_use]
    pub fn queue_count_badge_text(&self) -> Str {
        let total = self.stage_hub.workers.len() + self.stage_hub.patches.len();
        text!("{total}")
    }
    pub(crate) fn review_markdown_blocks(&self) -> Blocks {
        self.drawer_cache.review_markdown_blocks.clone()
    }
    #[must_use]
    pub fn review_collapsible_rows(&self) -> Vec<review::ReviewDiffRow> {
        self.drawer_cache.review_collapsible_rows.clone()
    }
    pub(crate) fn review_sabi_cost_report(&self) -> Option<review::SabiCostReport> {
        self.open_review_patch().map(review::build_sabi_cost_report)
    }
    pub(crate) fn review_sabi_cost_headline(&self) -> Str {
        self.review_sabi_cost_report().map_or_else(Str::empty, |r| r.headline)
    }
    #[must_use]
    pub fn review_sabi_cost_functions(&self) -> Vec<review::SabiCostFnRow> {
        self.review_sabi_cost_report().map_or_else(Vec::new, |r| r.functions)
    }
    pub(crate) fn review_sabi_attention_report(&self) -> Option<review::SabiAttentionReport> {
        self.open_review_patch().map(review::build_sabi_attention_report)
    }
    pub(crate) fn review_sabi_attention_headline(&self) -> Str {
        self.review_sabi_attention_report().map_or_else(Str::empty, |r| r.headline)
    }
    #[must_use]
    pub fn review_sabi_attention_frames(&self) -> Vec<review::SabiAttentionFrameRow> {
        self.review_sabi_attention_report().map_or_else(Vec::new, |r| r.frames)
    }
    pub(crate) fn review_frame_badge_colour(&self, is_defect: bool) -> Colour {
        let p = styles::chrome(self.theme);
        if is_defect {
            p.dot_danger
        } else {
            p.dot_working
        }
    }
    pub(crate) fn review_merge_badge_colour(&self) -> Colour {
        let p = styles::chrome(self.theme);
        if self.review_patch_clean() {
            p.dot_ready
        } else {
            p.dot_danger
        }
    }
    pub(crate) fn review_merge_badge_label(&self) -> Str {
        if self.review_patch_clean() {
            Str::from_static("CLEAN")
        } else {
            Str::from_static("OVERLAPS")
        }
    }
    pub(crate) fn previewing_patch(&self) -> Option<&QueuedPatch> {
        self.stage_hub.patches.iter().find(|patch| patch.previewing)
    }
    #[must_use]
    pub fn has_previewing_patch(&self) -> bool {
        self.previewing_patch().is_some()
    }
    pub(crate) fn preview_banner_text(&self) -> String {
        self.previewing_patch().map_or_else(String::new, |patch| format!("PREVIEWING · {}", patch.title.as_str()))
    }
    pub(crate) fn worker_section_title(&self) -> String {
        format!("WORKING · {}", self.stage_hub.workers.len())
    }
    pub(crate) fn patch_section_title(&self) -> String {
        format!("PATCH QUEUE · {}", self.stage_hub.patches.len())
    }
    pub(crate) fn worker_items(&self) -> Vec<WorkerItem> {
        self.stage_hub
            .workers
            .iter()
            .map(|job: &WorkerJob| {
                let steps = worker_step_items(job);
                let step_count = steps.len();
                let phase = worker_phase_label(job.phase);
                let noun = if step_count == 1 {
                    "step"
                } else {
                    "steps"
                };
                let steps_title = text!("{step_count} {noun} · {phase}");
                let stream_preview = if job.stream_preview.is_empty() {
                    job.detail.clone()
                } else {
                    job.stream_preview.clone()
                };
                let has_stream_preview = !stream_preview.is_empty();
                WorkerItem {
                    id: job.id,
                    stage: job.stage.clone(),
                    intent: job.intent.clone(),
                    phase: job.phase,
                    steps_title,
                    steps,
                    stream_preview,
                    has_stream_preview,
                    elapsed_label: text!("{}s", job.elapsed_seconds),
                    expanded: self.expanded_worker_id == Some(job.id),
                }
            })
            .collect()
    }
    pub(crate) fn patch_items(&self) -> Vec<PatchItem> {
        self.stage_hub
            .patches
            .iter()
            .map(|patch: &QueuedPatch| {
                let clean = patch.merge_status == MergeStatus::Clean;
                let reviewing = self.open_review_patch_id == Some(patch.id);
                PatchItem {
                    id: patch.id,
                    stage: patch.stage.clone(),
                    title: patch.title.clone(),
                    summary: patch.summary.clone(),
                    branch: patch.branch.clone(),
                    files_touched: patch.files_touched.clone(),
                    clean,
                    merge_label: Str::from_static(if clean {
                        "Clean"
                    } else {
                        "Overlaps"
                    }),
                    reviewing,
                    review_label: Str::from_static(if reviewing {
                        "Reviewing"
                    } else {
                        "Review"
                    }),
                    expanded: self.expanded_patch_id == Some(patch.id),
                }
            })
            .collect()
    }
}

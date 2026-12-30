//! Right-side Studio drawer: worker & patch queue, diff review surface, and workspace file browser for [`Desk`].

use crate::Desk;
use crate::desk_state::{FilesPanelMode, OpenFile, OpenFileTab, OpenFileTabId};
use crate::items::{
    DrawerTab, FileBranchItem, FileEntry, FileEntryRow, FileLineItem, FileLinkRow, FileSearchMatchItem, FileTreeRow,
    FileTreeRowAction, OpenFileTabItem, PatchItem, ProjectSearchResultRow, QueueFilter, StageLens, WorkerItem,
    format_search_file_path, stage_display_name, worker_phase_label, worker_step_items,
};
use crate::review::queue_patch_domain_badge;
use crate::sabi_view::{build_attention_rows, override_count_label, queue_patch_sabi_meta};
use crate::{DeskNode, FileStageNode, FilesPaneNode};
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_desk_ui::marks;
use aethereal_bloomery_desk_ui::review;
use aethereal_bloomery_desk_ui::styles;
use aethereal_bloomery_desk_ui::syntax;
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_stage::{MergeStatus, QueuedPatch, SteeringCadence, WorkerJob, WorkerPhase};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_tree::programs::{SearchTreeOutput, TextMatcher};
use aethereal_bloomery_views::LinkStatus;
use aethereal_data::{Str, text};
use aethereal_lattice::controls::{SegmentItem, SegmentItems};
use aethereal_render::text::Colour;
use aethereal_ui::markdown::{Blocks, Document};
use aethereal_ui::prelude::*;
use std::collections::BTreeMap;

/// Maximum preview match rows rendered in the legacy open-file Matches list.
const MAX_FILE_SEARCH_PREVIEW_MATCHES: usize = 8;
/// Target maximum character width of each clickable match preview snippet.
const MAX_FILE_SEARCH_SNIPPET_CHARS: usize = 68;
/// Maximum total tree entries for which a user project auto-expands its folder tree on load.
const TREE_AUTO_EXPAND_MAX_ENTRIES: usize = 30;
/// Maximum filename-filter matches projected into the `Tree` list at once.
const MAX_FILTERED_TREE_ROWS: usize = 200;
/// Visual indentation per tree depth level in logical pixels.
const TREE_INDENT_STEP_PIXELS: f32 = 14.0;
/// Base left padding for depth-0 tree rows in logical pixels.
const TREE_BASE_INDENT_PIXELS: f32 = 6.0;
/// Maximum depth indentation levels applied visually so deeply nested paths remain readable.
const TREE_MAX_VISUAL_DEPTH: u16 = 6;

#[derive(Debug, Clone)]
struct TreeRowTarget {
    row: FileTreeRow,
    full_path: Str,
    tree: Option<Ref<Tree>>,
    blob: Option<Ref<Blob>>,
    inline_action: FileTreeRowAction,
    action_path: Str,
    action_blob: Option<Ref<Blob>>,
}

/// Recognizes `bloom.toml` runnable apps (files or enclosing directories) and `asset.json` bundle directories
/// inside the indexed `Files` tree (Bloomery ADR-0008 Phase C).
fn detect_tree_row_action(
    full_path: &str,
    is_dir: bool,
    blob: Option<Ref<Blob>>,
    dirs: &BTreeMap<Str, Vec<FileEntry>>,
) -> (FileTreeRowAction, Str, Option<Ref<Blob>>) {
    if is_dir {
        if let Some(children) = dirs.get(full_path) {
            if let Some(bloom) = children.iter().find(|item| !item.is_dir && item.name.as_str() == "bloom.toml") {
                return (FileTreeRowAction::RunApp, text!("{full_path}/bloom.toml"), bloom.blob);
            }
            if let Some(asset) = children.iter().find(|item| !item.is_dir && item.name.as_str() == "asset.json") {
                return (FileTreeRowAction::OpenBundle, Str::copy_str(full_path), asset.blob);
            }
        }
        return (FileTreeRowAction::None, Str::empty(), None);
    }
    if full_path == "bloom.toml" || full_path.ends_with("/bloom.toml") {
        return (FileTreeRowAction::RunApp, Str::copy_str(full_path), blob);
    }
    (FileTreeRowAction::None, Str::empty(), None)
}

/// Cached collapsible directory tree and visible row projection for the active Files branch.
#[derive(Debug, Default)]
pub struct FileTreeCache {
    branch_root: Option<Ref<Tree>>,
    dirs: BTreeMap<Str, Vec<FileEntry>>,
    expanded_dirs: Vec<Str>,
    user_toggled: bool,
    visible_rows: Vec<TreeRowTarget>,
}

impl FileTreeCache {
    /// Resets cached directories and expansion flags for a newly selected branch root.
    pub fn reset_for_root(&mut self, root: Ref<Tree>) {
        self.branch_root = Some(root);
        self.dirs.clear();
        self.expanded_dirs.clear();
        self.user_toggled = false;
        self.visible_rows.clear();
    }

    /// Clears all cached tree entries and expansion state.
    pub fn clear(&mut self) {
        self.branch_root = None;
        self.dirs.clear();
        self.expanded_dirs.clear();
        self.user_toggled = false;
        self.visible_rows.clear();
    }

    /// Whether the cached tree belongs to `root`.
    #[must_use]
    pub fn matches_root(&self, root: Ref<Tree>) -> bool {
        self.branch_root == Some(root)
    }

    /// Records the decoded sorted children of directory `dir_path` (`""` for branch root).
    pub fn insert_dir(&mut self, dir_path: Str, entries: Vec<FileEntry>) {
        self.dirs.insert(dir_path, entries);
    }

    /// Returns cached directory children for `dir_path`, if already loaded.
    #[must_use]
    pub fn entries_for(&self, dir_path: &str) -> Option<&[FileEntry]> {
        self.dirs.get(dir_path).map(Vec::as_slice)
    }

    /// Total number of cached directory + file entries across all loaded folders.
    #[must_use]
    pub fn total_entry_count(&self) -> usize {
        self.dirs.values().map(Vec::len).sum()
    }

    /// Whether `dir_path` is currently expanded in the collapsible tree.
    #[must_use]
    pub fn is_expanded(&self, dir_path: &str) -> bool {
        self.expanded_dirs.iter().any(|item| item.as_str() == dir_path)
    }

    /// Sets every known non-root directory expanded when auto-expanding a small user project.
    pub fn expand_all_known_dirs(&mut self) {
        self.expanded_dirs.clear();
        for (dir_path, entries) in &self.dirs {
            if !dir_path.is_empty() && !self.expanded_dirs.contains(dir_path) {
                self.expanded_dirs.push(dir_path.clone());
            }
            for entry in entries {
                if entry.is_dir {
                    let full = if dir_path.is_empty() {
                        entry.name.clone()
                    } else {
                        text!("{}/{}", dir_path.as_str(), entry.name.as_str())
                    };
                    if !self.expanded_dirs.contains(&full) {
                        self.expanded_dirs.push(full);
                    }
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
struct ProjectSearchTarget {
    row: ProjectSearchResultRow,
    file_path: Str,
    line_number: Option<u32>,
}

/// Cached grouped project-wide `search_tree` results for the active branch.
#[derive(Debug, Default)]
pub struct ProjectSearchCache {
    pub generation: u64,
    pub in_flight: bool,
    pub invalid_regex: bool,
    pub error: Str,
    pub files_searched: u32,
    pub truncated: bool,
    pub match_count: usize,
    pub matched_files: usize,
    selected_key: Option<u64>,
    rows: Vec<ProjectSearchTarget>,
}

impl ProjectSearchCache {
    /// Advances the request generation so out-of-order responses from earlier keystrokes are discarded.
    pub fn bump_generation(&mut self) -> u64 {
        self.generation = self.generation.saturating_add(1);
        self.generation
    }

    /// Clears results, selection, and status flags.
    pub fn clear_results(&mut self) {
        self.in_flight = false;
        self.invalid_regex = false;
        self.error = Str::empty();
        self.files_searched = 0;
        self.truncated = false;
        self.match_count = 0;
        self.matched_files = 0;
        self.selected_key = None;
        self.rows.clear();
    }
}

#[aethereal_ui::events]
impl Desk {
    /// Switches the Markdown file viewer explicitly to Rendered view.
    pub fn set_file_markdown_rendered(&mut self) {
        self.file_markdown_rendered = true;
        self.save_active_project_open_file();
    }

    /// Switches the Markdown file viewer explicitly to Plain source lines view.
    pub fn set_file_markdown_plain(&mut self) {
        self.file_markdown_rendered = false;
        self.save_active_project_open_file();
    }

    /// Focuses the instanced open file tab identified by `tab_id` inside the Center Stage lens strip.
    pub fn select_file_tab(&mut self, turn: &mut Turn<'_, Self>, tab_id: u64) -> Result<(), Fault> {
        let Ok(raw) = u32::try_from(tab_id) else {
            return Ok(());
        };
        self.focus_existing_file_tab(OpenFileTabId::new(raw), None, turn)
    }

    /// Closes ONLY the instanced file tab `tab_id`, focusing its neighbor or returning to Stage/Canvas if none remain.
    pub fn close_file_tab(&mut self, turn: &mut Turn<'_, Self>, tab_id: u64) -> Result<(), Fault> {
        let Ok(raw) = u32::try_from(tab_id) else {
            return Ok(());
        };
        self.close_file_tab_impl(OpenFileTabId::new(raw), turn)
    }

    /// Switches the Right Panel `Files` mode (`Tree | Search | Changed`).
    pub fn select_files_panel_mode(&mut self, turn: &mut Turn<'_, Self>, selected: u32) -> Result<(), Fault> {
        self.set_files_panel_mode_impl(FilesPanelMode::from_segment_index(selected), turn)
    }

    /// Opens a file or expands/collapses a folder in the collapsible `Tree` view.
    pub fn file_tree_row_clicked(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.file_tree_row_clicked_impl(index, turn)
    }

    /// Runs a `bloom.toml` app or opens an `asset.json` bundle from its quiet inline tree action button.
    pub fn file_tree_row_action_clicked(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        self.file_tree_row_action_clicked_impl(index, turn)
    }

    /// Updates the project-wide `Search` query and triggers host-accelerated `search_tree`.
    pub fn typed_project_search(&mut self, turn: &mut Turn<'_, Self>, value: String) -> Result<(), Fault> {
        self.project_search_query = Str::from_owned(value);
        self.run_project_search_impl(turn)
    }

    /// Clears the project-wide `Search` query and its grouped matches.
    pub fn clear_project_search(&mut self) {
        self.project_search_query = Str::empty();
        self.drawer_cache.project_search.bump_generation();
        self.drawer_cache.project_search.clear_results();
    }

    /// Toggles regex (`.*`) mode in project-wide `Search` and re-runs the active query.
    pub fn toggle_project_search_regex(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.project_search_regex = !self.project_search_regex;
        self.run_project_search_impl(turn)
    }

    /// Submits the current project-wide `Search` query immediately.
    pub fn run_project_search(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.run_project_search_impl(turn)
    }

    /// Opens or focuses the file tab for a clicked `Search` file header or match row and jumps to its line.
    pub fn select_project_search_row(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        self.select_project_search_row_impl(key, turn)
    }

    /// Pins `line_number` from the open file tab into the active project's Chat composer and reveals Chat.
    pub fn pin_file_line(&mut self, turn: &mut Turn<'_, Self>, line_number: u64) -> Result<(), Fault> {
        if self.pin_open_file_line(line_number) {
            self.drawer_tab = DrawerTab::Chat;
            self.queue_open = false;
            self.sync_stage_rect(turn)?;
        }
        Ok(())
    }

    /// Opens the Git remote editor (delegates to `toggle_git_config_impl`, wired into Settings -> Git Remotes).
    pub fn toggle_git_remote_editor(&mut self) {
        self.toggle_git_config_impl();
    }
}

impl Desk {
    #[must_use]
    pub fn file_is_markdown(&self) -> bool {
        if let Some(tab) = self.active_open_file_tab() {
            return tab.is_markdown();
        }
        self.file_open.as_deref().is_some_and(|path| {
            path.to_ascii_lowercase().ends_with(".md") || path.to_ascii_lowercase().ends_with(".markdown")
        })
    }

    #[must_use]
    pub fn show_file_markdown_toggle(&self) -> bool {
        self.file_has_open_file()
            && self.file_is_markdown()
            && !self.is_actor_file_viewer_active()
            && !self.is_hex_file_viewer_active()
    }

    #[must_use]
    pub fn show_file_markdown_rendered(&self) -> bool {
        self.show_file_markdown_toggle() && self.file_markdown_rendered
    }

    #[must_use]
    pub fn show_file_plain_lines(&self) -> bool {
        self.file_has_open_file()
            && !self.is_actor_file_viewer_active()
            && !self.is_hex_file_viewer_active()
            && !(self.file_is_markdown() && self.file_markdown_rendered)
    }

    #[must_use]
    pub fn file_markdown_toggle_label(&self) -> &'static str {
        if self.file_markdown_rendered {
            "Rendered"
        } else {
            "Plain"
        }
    }

    /// Plain-English 1-line guidance checkpoint description shown in Settings.
    #[must_use]
    pub fn agent_guidance_cadence_hint(&self) -> &'static str {
        match self.stage_hub.steering_cadence {
            SteeringCadence::PerEdit => "Check agent work after each file edit.",
            SteeringCadence::PerCompile => "Check agent work at build and patch milestones.",
            SteeringCadence::PrePr => "Check agent work only before review and merge.",
        }
    }

    /// Quiet 1-line empty state displayed in the Queue tab when no patches match the current filter.
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub const fn queue_empty_message(&self) -> &'static str {
        "Agent changes appear here for your review before applying to your project."
    }

    /// Whether the active user project has no workspace files or branches yet (prevents leaking host repo files).
    #[must_use]
    pub fn files_project_is_empty(&self) -> bool {
        if self.is_on_void() {
            return false;
        }
        let no_entries = self.file_entries.is_empty() && self.file_branch_index.is_empty();
        let no_scoped_branch = self.scoped_branch_names_for_stage(self.active_stage_id()).is_empty();
        if self.active_stage_is_blank() {
            return no_entries && no_scoped_branch;
        }
        !self.file_branches.is_empty() && no_entries && no_scoped_branch
    }

    /// Heading for the empty project-scoped Files card (`No files in <Project> yet`).
    #[must_use]
    pub fn files_empty_title(&self) -> Str {
        text!("No files in {} yet", self.active_stage_title())
    }

    /// Whether the quiet 1-line Git remote sync bar should appear (only when the active branch has a configured remote
    /// and the filename filter is empty).
    #[must_use]
    pub fn show_git_remote_section(&self) -> bool {
        !self.files_project_is_empty() && self.git_is_configured() && self.file_search_is_empty()
    }

    /// Whether the expanded `GIT REMOTE` target summary and sync actions should appear.
    #[must_use]
    pub fn show_git_remote_details(&self) -> bool {
        self.git_is_configured() || self.git_config_open()
    }

    /// Whether the `MATCHING FILES` section header should appear above filtered tree results.
    #[must_use]
    pub fn show_files_matching_header(&self) -> bool {
        !self.files_project_is_empty() && !self.file_search_is_empty() && !self.file_diff_vs_main_active()
    }

    /// Section header labeling filename/path search results separately from in-file text matches.
    #[must_use]
    pub fn files_matching_heading(&self) -> Str {
        let shown = self.file_entries_view().len();
        let total = if self.file_branch_index.is_empty() {
            self.file_entries.len()
        } else {
            self.file_branch_index.len()
        };
        text!("MATCHING FILES · {shown} of {total}")
    }

    #[must_use]
    pub fn file_markdown_blocks(&self) -> Blocks {
        self.drawer_cache.file_markdown_blocks.clone()
    }

    /// Recomputes cached Files-tab syntax-highlighted lines and Markdown blocks whenever the open file or theme changes.
    pub fn refresh_file_view_cache(&mut self) {
        let active_line = self.active_open_file_tab().and_then(|tab| tab.active_line).map(u64::from);
        let lang = self.file_open.as_deref().map_or(syntax::Language::Plain, syntax::Language::from_path);
        self.drawer_cache.file_line_items = self
            .file_open_lines
            .iter()
            .enumerate()
            .map(|(idx, line)| {
                let number = (idx + 1) as u64;
                let is_active_line = active_line == Some(number);
                FileLineItem {
                    number,
                    gutter: text!("{:>3}", idx + 1),
                    text: line.clone(),
                    runs: syntax::highlight_line(line.as_str(), lang, self.theme),
                    matched: is_active_line,
                    active_match: is_active_line,
                }
            })
            .collect();
        self.drawer_cache.file_markdown_blocks = if self.file_is_markdown() {
            let joined = self.file_open_lines.iter().map(Str::as_str).collect::<Vec<_>>().join("\n");
            Document::new(&joined).blocks()
        } else {
            Blocks::default()
        };
        self.refresh_file_search_cache();
    }

    /// Recomputes open-file search match previews and line highlight flags whenever query, regex mode, open file, or
    /// active match changes.
    pub fn refresh_file_search_cache(&mut self) {
        self.drawer_cache.file_search_matches.clear();
        self.drawer_cache.file_search_invalid_regex = false;
        let pinned_active_line = self.active_open_file_tab().and_then(|tab| tab.active_line).map(u64::from);
        for line in &mut self.drawer_cache.file_line_items {
            let is_pinned = pinned_active_line == Some(line.number);
            line.matched = is_pinned;
            line.active_match = is_pinned;
        }

        let compiled = FileSearchMatcher::compile(self.file_search_query.as_str(), self.file_search_regex);
        let mut matcher = match compiled {
            FileSearchCompile::Empty => {
                self.drawer_cache.file_search_active_match = 0;
                self.refresh_file_tree_cache();
                return;
            }
            FileSearchCompile::InvalidRegex => {
                self.drawer_cache.file_search_invalid_regex = true;
                self.drawer_cache.file_search_active_match = 0;
                self.refresh_file_tree_cache();
                return;
            }
            FileSearchCompile::Ready(matcher) => matcher,
        };
        self.refresh_file_tree_cache();

        if !self.file_has_open_file() {
            self.drawer_cache.file_search_active_match = 0;
            return;
        }

        let mut found = Vec::new();
        for (idx, line) in self.drawer_cache.file_line_items.iter_mut().enumerate() {
            if let Some((start, end)) = matcher.find_first(line.text.as_str()) {
                line.matched = true;
                let line_number = (idx + 1) as u64;
                found.push(FileSearchMatchItem {
                    index: found.len() as u64,
                    line_number,
                    line_label: text!("L{line_number}"),
                    snippet: build_match_snippet(line.text.as_str(), start, end),
                    active: false,
                });
            }
        }

        if found.is_empty() {
            self.drawer_cache.file_search_active_match = 0;
            return;
        }

        let active_idx = self.drawer_cache.file_search_active_match.min(found.len() - 1);
        self.drawer_cache.file_search_active_match = active_idx;
        found[active_idx].active = true;
        let active_line_idx = usize::try_from(found[active_idx].line_number.saturating_sub(1)).unwrap_or(0);
        if let Some(line) = self.drawer_cache.file_line_items.get_mut(active_line_idx) {
            line.active_match = true;
        }
        self.drawer_cache.file_search_matches = found;
    }

    /// Jumps to the `match_index`-th open-file search match, updating highlights and scrolling `FileStage` straight to
    /// the matched line.
    pub fn jump_to_file_search_match(&mut self, match_index: usize, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.drawer_cache.file_search_matches.is_empty() {
            return Ok(());
        }
        let clamped = match_index.min(self.drawer_cache.file_search_matches.len() - 1);
        let line_number = self.drawer_cache.file_search_matches[clamped].line_number;
        self.drawer_cache.file_search_active_match = clamped;
        self.apply_active_file_search_highlight();
        if self.file_is_markdown() && self.file_markdown_rendered {
            self.file_markdown_rendered = false;
        }
        if self.active_lens != StageLens::File {
            self.set_active_lens(StageLens::File, turn)?;
            self.sync_stage_rect(turn)?;
        }
        let line_idx = u32::try_from(line_number.saturating_sub(1)).unwrap_or(0);
        self.ui.jump(&DeskNode::FileStage(FileStageNode::FileStageScroll).path(), aethereal_ui::Jump::Item(line_idx));
        Ok(())
    }

    /// Steps backward (`-1`) or forward (`+1`) through open-file search matches with wraparound.
    pub fn step_file_search_match(&mut self, delta: isize, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let count = self.drawer_cache.file_search_matches.len();
        if count == 0 {
            return Ok(());
        }
        let current = self.drawer_cache.file_search_active_match.min(count - 1);
        let next = if delta < 0 {
            if current == 0 {
                count - 1
            } else {
                current - 1
            }
        } else {
            (current + 1) % count
        };
        self.jump_to_file_search_match(next, turn)
    }

    fn apply_active_file_search_highlight(&mut self) {
        let active_idx = self.drawer_cache.file_search_active_match;
        let mut active_line_number = None;
        for (idx, item) in self.drawer_cache.file_search_matches.iter_mut().enumerate() {
            item.active = idx == active_idx;
            if item.active {
                active_line_number = Some(item.line_number);
            }
        }
        for line in &mut self.drawer_cache.file_line_items {
            line.active_match = active_line_number == Some(line.number);
        }
    }

    /// Recomputes cached Review-tab summary Markdown blocks, Sabi Attention Markdown rows, and collapsible diff rows
    /// whenever the active patch, collapsed file set, or stage hub snapshot changes.
    pub fn refresh_review_view_cache(&mut self) {
        let md = self.open_review_patch().map_or_else(Str::empty, build_review_summary_markdown);
        self.drawer_cache.review_markdown_blocks = if md.is_empty() {
            Blocks::default()
        } else {
            Document::new(md.as_str()).blocks()
        };
        self.drawer_cache.review_attention_rows = self.open_review_patch().map_or_else(Vec::new, build_attention_rows);
        self.drawer_cache.review_collapsible_rows = self.open_review_patch().map_or_else(Vec::new, |patch| {
            review::build_collapsible_diff_rows_with_loaded(
                patch,
                &self.collapsed_review_files,
                &self.drawer_cache.review_file_diffs.files,
            )
        });
        self.refresh_review_domain_cache();
    }

    #[must_use]
    pub fn is_drawer_chat(&self) -> bool {
        self.drawer_tab == DrawerTab::Chat
    }

    #[must_use]
    pub fn is_drawer_queue(&self) -> bool {
        self.drawer_tab == DrawerTab::Queue
    }

    #[must_use]
    pub fn is_drawer_files(&self) -> bool {
        self.drawer_tab == DrawerTab::Files
    }

    #[must_use]
    pub fn is_queue_filter_all(&self) -> bool {
        self.queue_filter == QueueFilter::All
    }

    #[must_use]
    pub fn is_queue_filter_current(&self) -> bool {
        self.queue_filter == QueueFilter::CurrentProject
    }

    #[must_use]
    pub fn queue_current_project_label(&self) -> Str {
        text!("{} only", self.active_stage_title())
    }

    #[must_use]
    pub fn show_queue_stage_pills(&self) -> bool {
        self.is_queue_filter_all()
    }

    fn filtered_workers(&self) -> Vec<&WorkerJob> {
        let active = self.active_stage_id();
        self.stage_hub.workers.iter().filter(|job| self.is_queue_filter_all() || active == job.stage).collect()
    }

    fn filtered_patches(&self) -> Vec<&QueuedPatch> {
        let active = self.active_stage_id();
        self.stage_hub.patches.iter().filter(|patch| self.is_queue_filter_all() || active == patch.stage).collect()
    }

    #[must_use]
    pub fn queue_filter_meta_text(&self) -> Str {
        text!("{} ready", self.filtered_patches().len())
    }

    #[must_use]
    pub fn has_filtered_workers(&self) -> bool {
        !self.filtered_workers().is_empty()
    }

    #[must_use]
    pub fn has_filtered_patches(&self) -> bool {
        !self.filtered_patches().is_empty()
    }

    #[must_use]
    pub fn workers_section_expanded(&self) -> bool {
        self.workers_section_open && self.has_filtered_workers()
    }

    #[must_use]
    pub fn workers_fold_chevron(&self) -> SvgSource {
        self.fold_chevron(self.workers_section_expanded())
    }

    #[must_use]
    pub fn patches_fold_chevron(&self) -> SvgSource {
        self.fold_chevron(self.patches_section_expanded())
    }

    #[must_use]
    pub fn patches_section_expanded(&self) -> bool {
        self.patches_section_open && self.has_filtered_patches()
    }

    #[must_use]
    pub fn queue_workers_hover_bg(&self) -> Colour {
        if self.has_filtered_workers() {
            self.sidebar_hover_bg()
        } else {
            Colour::CLEAR
        }
    }

    #[must_use]
    pub fn queue_workers_press_bg(&self) -> Colour {
        if self.has_filtered_workers() {
            self.sidebar_press_bg()
        } else {
            Colour::CLEAR
        }
    }

    #[must_use]
    pub fn queue_patches_hover_bg(&self) -> Colour {
        if self.has_filtered_patches() {
            self.sidebar_hover_bg()
        } else {
            Colour::CLEAR
        }
    }

    #[must_use]
    pub fn queue_patches_press_bg(&self) -> Colour {
        if self.has_filtered_patches() {
            self.sidebar_press_bg()
        } else {
            Colour::CLEAR
        }
    }

    #[must_use]
    pub fn active_open_file_tab(&self) -> Option<&OpenFileTab> {
        self.drawer_cache.project_open_files.active_tab(self.active_stage_id())
    }

    /// Number of open instanced file tabs on the active project.
    #[must_use]
    pub fn open_file_tab_count(&self) -> usize {
        self.drawer_cache.project_open_files.tabs_for_project(self.active_stage_id()).len()
    }

    /// Active open file tab identifier for the active project, if any.
    #[must_use]
    pub fn active_file_tab_id(&self) -> Option<OpenFileTabId> {
        self.drawer_cache.project_open_files.active_tab_id(self.active_stage_id())
    }

    /// All open instanced file tabs projected for the scrollable Center Stage lens strip.
    #[must_use]
    pub fn open_file_tab_items(&self) -> Vec<OpenFileTabItem> {
        let project = self.active_stage_id();
        let active_id = self.drawer_cache.project_open_files.active_tab_id(project);
        let file_lens_active = self.active_lens == StageLens::File;
        self.drawer_cache
            .project_open_files
            .tabs_for_project(project)
            .iter()
            .map(|tab| OpenFileTabItem {
                id: u64::from(tab.id.raw()),
                label: tab.tab_label(),
                active: file_lens_active && active_id == Some(tab.id),
                icon: self.mark_entry_icon(tab.path.as_str(), false),
                icon_colour: self.entry_icon_colour(tab.path.as_str(), false),
            })
            .collect()
    }

    /// Closes `tab_id` on the active project, focusing its adjacent neighbor or returning to Stage/Canvas if none left.
    pub fn close_file_tab_impl(&mut self, tab_id: OpenFileTabId, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let project = self.active_stage_id();
        let closed_path = self
            .drawer_cache
            .project_open_files
            .tabs_for_project(project)
            .iter()
            .find(|tab| tab.id == tab_id)
            .map(|tab| tab.path.clone());
        let was_active = self.drawer_cache.project_open_files.active_tab_id(project) == Some(tab_id);
        let next_active = self.drawer_cache.project_open_files.close_tab(project, tab_id);
        self.sync_active_file_tab_projection();
        if let Some(path) = closed_path {
            self.notify_viewer_close_file(project, path.as_str(), turn)?;
        }
        if next_active.is_none() && self.active_lens == StageLens::File {
            let next = self.fallback_lens_after_close();
            self.set_active_lens(next, turn)?;
        } else if was_active && self.active_lens == StageLens::File {
            self.notify_viewer_open_active_file(turn)?;
            if let Some(line) = self.active_open_file_tab().and_then(|tab| tab.active_line) {
                let line_idx = line.saturating_sub(1);
                self.ui.jump(
                    &DeskNode::FileStage(FileStageNode::FileStageScroll).path(),
                    aethereal_ui::Jump::Item(line_idx),
                );
            }
        }
        self.sync_stage_rect(turn)
    }

    #[must_use]
    pub fn file_has_open_file(&self) -> bool {
        self.file_open.is_open() || self.open_file_tab_count() > 0
    }

    #[must_use]
    pub fn has_open_file_tab(&self) -> bool {
        self.open_file_tab_count() > 0
    }

    #[must_use]
    pub fn is_file_lens_active(&self) -> bool {
        self.active_lens == StageLens::File && self.file_has_open_file()
    }

    #[must_use]
    pub fn show_file_stage_surface(&self) -> bool {
        self.is_file_lens_active()
    }

    #[must_use]
    pub fn file_tab_label(&self) -> Str {
        if let Some(tab) = self.active_open_file_tab() {
            return tab.tab_label();
        }
        let OpenFile::Open(open) = &self.file_open else {
            return Str::empty();
        };
        let path = open.as_str();
        Str::copy_str(path.rsplit_once('/').map_or(path, |(_, name)| name))
    }

    #[must_use]
    pub fn file_stage_path_label(&self) -> Str {
        if let Some(tab) = self.active_open_file_tab() {
            return tab.path.clone();
        }
        match &self.file_open {
            OpenFile::Open(open) => open.clone(),
            OpenFile::Closed => Str::empty(),
        }
    }

    #[must_use]
    pub fn file_stage_meta_label(&self) -> Str {
        if let Some(tab) = self.active_open_file_tab() {
            if let Some(base) = tab.diff_mode.base() {
                return text!("{} vs. {} · {} lines", tab.branch.as_str(), base, tab.lines.len());
            }
            return text!("{} · {} lines", tab.branch.as_str(), tab.lines.len());
        }
        text!("{} · {} lines", self.file_branch.as_str(), self.file_open_lines.len())
    }

    /// 3-mode `SegmentedControl` options (`Tree | Search | Changed`) rendered below the Files branch picker.
    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn files_mode_items(&self) -> SegmentItems {
        [
            SegmentItem {
                id: FilesPanelMode::Tree.segment_index(),
                label: Str::from_static("Tree"),
                icon: None,
                disabled: false,
            },
            SegmentItem {
                id: FilesPanelMode::Search.segment_index(),
                label: Str::from_static("Search"),
                icon: None,
                disabled: false,
            },
            SegmentItem {
                id: FilesPanelMode::Changed.segment_index(),
                label: Str::from_static("Changed"),
                icon: None,
                disabled: false,
            },
        ]
        .into_iter()
        .collect()
    }

    #[must_use]
    pub const fn files_mode_selected(&self) -> u32 {
        self.files_panel_mode.segment_index()
    }

    #[must_use]
    pub fn is_files_mode_tree(&self) -> bool {
        self.files_panel_mode == FilesPanelMode::Tree
    }

    #[must_use]
    pub fn is_files_mode_search(&self) -> bool {
        self.files_panel_mode == FilesPanelMode::Search
    }

    #[must_use]
    pub fn is_files_mode_changed(&self) -> bool {
        self.files_panel_mode == FilesPanelMode::Changed
    }

    /// Switches `files_panel_mode` and kicks off any on-demand data fetch (`search_tree` or `diff_branch`).
    pub fn set_files_panel_mode_impl(&mut self, mode: FilesPanelMode, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.files_panel_mode = mode;
        match mode {
            FilesPanelMode::Tree => {
                self.drawer_cache.swarm.file_diff_vs_main = false;
                self.refresh_file_tree_cache();
            }
            FilesPanelMode::Search => {
                self.drawer_cache.swarm.file_diff_vs_main = false;
                if !self.project_search_query.as_str().trim().is_empty()
                    && !self.drawer_cache.project_search.in_flight
                    && self.drawer_cache.project_search.rows.is_empty()
                {
                    self.run_project_search_impl(turn)?;
                }
            }
            FilesPanelMode::Changed => {
                self.drawer_cache.swarm.file_diff_vs_main = self.file_can_diff_vs_main();
                if self.file_can_diff_vs_main() && self.drawer_cache.swarm.file_branch_diff.is_none() {
                    self.request_branch_diff(turn)?;
                }
            }
        }
        Ok(())
    }

    /// Applies the small-project auto-expand rule (`<= 30` entries on user projects; collapsed at root on Void).
    pub fn apply_tree_auto_expand_policy(&mut self) {
        if self.drawer_cache.file_tree.user_toggled {
            return;
        }
        if self.is_on_void() {
            self.drawer_cache.file_tree.expanded_dirs.clear();
            return;
        }
        let total = self.drawer_cache.file_tree.total_entry_count().max(self.file_branch_index.len());
        if total > 0 && total <= TREE_AUTO_EXPAND_MAX_ENTRIES {
            self.drawer_cache.file_tree.expand_all_known_dirs();
        } else {
            self.drawer_cache.file_tree.expanded_dirs.clear();
        }
    }

    /// Whether `dir_path` is currently expanded in the collapsible `Tree` view.
    #[must_use]
    pub fn is_tree_dir_expanded(&self, dir_path: &str) -> bool {
        self.drawer_cache.file_tree.is_expanded(dir_path)
    }

    /// Seeds a branch directory map directly (used when synthesizing tree rows from `file_branch_index` or tests).
    pub fn seed_file_tree_entries(&mut self, dirs: BTreeMap<Str, Vec<FileEntry>>) {
        self.drawer_cache.file_tree.clear();
        for (dir_path, entries) in dirs {
            self.drawer_cache.file_tree.insert_dir(dir_path, entries);
        }
        self.apply_tree_auto_expand_policy();
        self.refresh_file_tree_cache();
    }

    /// Recomputes flattened visible rows for the `Tree` mode (either collapsible folder hierarchy or basename-first
    /// filename filter matches when `file_search_query` is non-empty).
    pub fn refresh_file_tree_cache(&mut self) {
        if self.drawer_cache.file_tree.dirs.is_empty() {
            if !self.file_branch_index.is_empty() {
                let synthesized = synthesize_dirs_from_index(&self.file_branch_index);
                for (dir_path, entries) in synthesized {
                    self.drawer_cache.file_tree.insert_dir(dir_path, entries);
                }
                self.apply_tree_auto_expand_policy();
            } else if !self.file_entries.is_empty() {
                self.drawer_cache.file_tree.insert_dir(Str::empty(), self.file_entries.clone());
            }
        }

        let open_path = self.file_open.as_deref().map(Str::copy_str);
        let compiled = FileSearchMatcher::compile(self.file_search_query.as_str(), self.file_search_regex);
        let mut out: Vec<TreeRowTarget> = Vec::new();

        match compiled {
            FileSearchCompile::InvalidRegex => {
                self.drawer_cache.file_tree.visible_rows = out;
                return;
            }
            FileSearchCompile::Ready(mut matcher) => {
                let mut candidates: Vec<(u8, Str, Option<Ref<Blob>>)> = Vec::new();
                if self.file_branch_index.is_empty() {
                    for (dir_path, entries) in &self.drawer_cache.file_tree.dirs {
                        for entry in entries {
                            if entry.is_dir {
                                continue;
                            }
                            let full = if dir_path.is_empty() {
                                entry.name.clone()
                            } else {
                                text!("{}/{}", dir_path.as_str(), entry.name.as_str())
                            };
                            let base_match = matcher.is_match(entry.name.as_str());
                            if base_match || matcher.is_match(full.as_str()) {
                                candidates.push((u8::from(!base_match), full, entry.blob));
                            }
                        }
                    }
                } else {
                    for entry in &self.file_branch_index {
                        let base = entry.name.as_str().rsplit_once('/').map_or(entry.name.as_str(), |(_, n)| n);
                        let base_match = matcher.is_match(base);
                        if base_match || matcher.is_match(entry.name.as_str()) {
                            candidates.push((u8::from(!base_match), entry.name.clone(), entry.blob));
                        }
                    }
                }

                candidates.sort_by(|a, b| {
                    a.0.cmp(&b.0).then_with(|| a.1.len().cmp(&b.1.len())).then_with(|| a.1.as_str().cmp(b.1.as_str()))
                });
                candidates.truncate(MAX_FILTERED_TREE_ROWS);

                for (idx, (_, full_path, blob)) in candidates.into_iter().enumerate() {
                    let active = open_path.as_deref() == Some(full_path.as_str());
                    let (inline_action, action_path, action_blob) =
                        detect_tree_row_action(full_path.as_str(), false, blob, &self.drawer_cache.file_tree.dirs);
                    let row = FileTreeRow {
                        index: idx as u64,
                        label: format_search_file_path(full_path.as_str()),
                        indent_pixels: TREE_BASE_INDENT_PIXELS,
                        is_dir: false,
                        expanded: false,
                        show_file_spacer: false,
                        active,
                        icon: self.mark_entry_icon(full_path.as_str(), false),
                        icon_colour: self.entry_icon_colour(full_path.as_str(), false),
                        show_inline_action: inline_action != FileTreeRowAction::None,
                        inline_action_label: Str::from_static(inline_action.label()),
                    };
                    out.push(TreeRowTarget {
                        row,
                        full_path,
                        tree: None,
                        blob,
                        inline_action,
                        action_path,
                        action_blob,
                    });
                }
            }
            FileSearchCompile::Empty => {
                let dirs_snapshot = self.drawer_cache.file_tree.dirs.clone();
                let expanded_snapshot = self.drawer_cache.file_tree.expanded_dirs.clone();
                self.collect_visible_tree_rows(
                    "",
                    0,
                    &dirs_snapshot,
                    &expanded_snapshot,
                    open_path.as_deref(),
                    &mut out,
                );
            }
        }

        self.drawer_cache.file_tree.visible_rows = out;
    }

    fn collect_visible_tree_rows(
        &self,
        dir_path: &str,
        depth: u16,
        dirs: &BTreeMap<Str, Vec<FileEntry>>,
        expanded: &[Str],
        open_path: Option<&str>,
        out: &mut Vec<TreeRowTarget>,
    ) {
        let Some(entries) = dirs.get(dir_path) else {
            return;
        };
        let indent_pixels =
            f32::from(depth.min(TREE_MAX_VISUAL_DEPTH)).mul_add(TREE_INDENT_STEP_PIXELS, TREE_BASE_INDENT_PIXELS);
        for entry in entries {
            let full_path = if dir_path.is_empty() {
                entry.name.clone()
            } else {
                text!("{dir_path}/{}", entry.name.as_str())
            };
            let is_expanded = entry.is_dir && expanded.iter().any(|item| item.as_str() == full_path.as_str());
            let (inline_action, action_path, action_blob) =
                detect_tree_row_action(full_path.as_str(), entry.is_dir, entry.blob, dirs);
            let active = open_path == Some(full_path.as_str())
                || (inline_action != FileTreeRowAction::None && open_path == Some(action_path.as_str()));
            let idx = out.len() as u64;
            let row = FileTreeRow {
                index: idx,
                label: entry.name.clone(),
                indent_pixels,
                is_dir: entry.is_dir,
                expanded: is_expanded,
                show_file_spacer: !entry.is_dir,
                active,
                icon: self.mark_entry_icon(full_path.as_str(), entry.is_dir),
                icon_colour: self.entry_icon_colour(full_path.as_str(), entry.is_dir),
                show_inline_action: inline_action != FileTreeRowAction::None,
                inline_action_label: Str::from_static(inline_action.label()),
            };
            out.push(TreeRowTarget {
                row,
                full_path: full_path.clone(),
                tree: entry.tree,
                blob: entry.blob,
                inline_action,
                action_path,
                action_blob,
            });
            if is_expanded {
                self.collect_visible_tree_rows(full_path.as_str(), depth + 1, dirs, expanded, open_path, out);
            }
        }
    }

    /// Visible rows rendered inside the collapsible `Tree` mode list.
    #[must_use]
    pub fn file_tree_rows(&self) -> Vec<FileTreeRow> {
        self.drawer_cache.file_tree.visible_rows.iter().map(|entry| entry.row.clone()).collect()
    }

    /// Handles clicking one row in `Tree`: toggles folder expansion or opens/focuses the file's instanced tab.
    pub fn file_tree_row_clicked_impl(&mut self, index: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(target) = self.drawer_cache.file_tree.visible_rows.get(idx).cloned() else {
            return Ok(());
        };
        if target.row.is_dir {
            self.drawer_cache.file_tree.user_toggled = true;
            if let Some(pos) =
                self.drawer_cache.file_tree.expanded_dirs.iter().position(|item| item == &target.full_path)
            {
                self.drawer_cache.file_tree.expanded_dirs.remove(pos);
            } else {
                self.drawer_cache.file_tree.expanded_dirs.push(target.full_path.clone());
                if !self.drawer_cache.file_tree.dirs.contains_key(&target.full_path) {
                    if let (Some(branch_root), Some(sub_tree)) = (self.active_file_branch_root(), target.tree) {
                        self.request_tree_dir_artifact(branch_root, target.full_path, sub_tree, turn)?;
                    }
                }
            }
            self.refresh_file_tree_cache();
            return Ok(());
        }

        if let Some(blob) = target.blob {
            return self.request_file_artifact(target.full_path, blob, None, turn);
        }
        self.open_file_path_at_line(target.full_path, None, turn)
    }

    /// Handles clicking the quiet inline `Run` / `Open` action on a `bloom.toml` runnable app or `asset.json` bundle
    /// row without toggling its folder chevron (Bloomery ADR-0008 Phase C).
    pub fn file_tree_row_action_clicked_impl(&mut self, index: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(target) = self.drawer_cache.file_tree.visible_rows.get(idx).cloned() else {
            return Ok(());
        };
        if target.inline_action == FileTreeRowAction::None || target.action_path.is_empty() {
            return Ok(());
        }
        if let Some(blob) = target.action_blob {
            return self.request_file_artifact(target.action_path, blob, None, turn);
        }
        if target.inline_action == FileTreeRowAction::OpenBundle {
            let fallback_lines = vec![text!("// Bundle directory: {}", target.action_path)];
            return self.open_file_tab_with_lines(
                target.action_path,
                self.file_branch.clone(),
                fallback_lines,
                None,
                crate::desk_state::OpenFileDiffMode::File,
                turn,
            );
        }
        self.open_file_path_at_line(target.action_path, None, turn)
    }

    #[must_use]
    pub fn project_search_string(&self) -> String {
        String::from(self.project_search_query.as_str())
    }

    #[must_use]
    pub fn project_search_is_empty(&self) -> bool {
        self.project_search_query.is_empty()
    }

    #[must_use]
    pub fn project_search_invalid_regex(&self) -> bool {
        self.drawer_cache.project_search.invalid_regex
    }

    #[must_use]
    pub fn project_search_in_flight(&self) -> bool {
        self.drawer_cache.project_search.in_flight
    }

    #[must_use]
    pub fn project_search_match_count(&self) -> usize {
        self.drawer_cache.project_search.match_count
    }

    #[must_use]
    pub fn project_search_has_results(&self) -> bool {
        !self.drawer_cache.project_search.rows.is_empty()
    }

    #[must_use]
    pub fn project_search_result_rows(&self) -> Vec<ProjectSearchResultRow> {
        self.drawer_cache.project_search.rows.iter().map(|entry| entry.row.clone()).collect()
    }

    /// Quiet status line beneath the project-wide `Search` input box.
    #[must_use]
    pub fn project_search_status_label(&self) -> Str {
        if self.drawer_cache.project_search.invalid_regex {
            return Str::from_static("Invalid regex");
        }
        if !self.drawer_cache.project_search.error.is_empty() {
            return self.drawer_cache.project_search.error.clone();
        }
        if self.drawer_cache.project_search.in_flight {
            return Str::from_static("Searching project…");
        }
        if self.project_search_query.as_str().trim().is_empty() {
            return Str::from_static("Search text or regex across all files");
        }
        let matches = self.drawer_cache.project_search.match_count;
        let files = self.drawer_cache.project_search.matched_files;
        if matches == 0 {
            return Str::from_static("No matches found");
        }
        let match_word = if matches == 1 {
            "match"
        } else {
            "matches"
        };
        let file_word = if files == 1 {
            "file"
        } else {
            "files"
        };
        if self.drawer_cache.project_search.truncated {
            text!("{matches}+ {match_word} in {files} {file_word} (capped)")
        } else {
            text!("{matches} {match_word} in {files} {file_word}")
        }
    }

    /// Validates `project_search_query` and dispatches host-accelerated `search_tree`.
    pub fn run_project_search_impl(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let trimmed = self.project_search_query.as_str().trim();
        if trimmed.is_empty() {
            self.drawer_cache.project_search.bump_generation();
            self.drawer_cache.project_search.clear_results();
            return Ok(());
        }
        match FileSearchMatcher::compile(trimmed, self.project_search_regex) {
            FileSearchCompile::Empty => {
                self.drawer_cache.project_search.clear_results();
                return Ok(());
            }
            FileSearchCompile::InvalidRegex => {
                self.drawer_cache.project_search.bump_generation();
                self.drawer_cache.project_search.clear_results();
                self.drawer_cache.project_search.invalid_regex = true;
                return Ok(());
            }
            FileSearchCompile::Ready(_) => {
                self.drawer_cache.project_search.invalid_regex = false;
            }
        }
        self.request_project_search(turn)
    }

    /// Converts a [`SearchTreeOutput`] into grouped file-header + clickable match rows.
    pub fn apply_project_search_output(&mut self, output: SearchTreeOutput) {
        let mut grouped: Vec<(Str, Vec<(u32, Str)>)> = Vec::new();
        for hit in output.matches {
            let path = Str::copy_str(hit.path.as_str());
            if let Some((_, list)) = grouped.iter_mut().find(|(existing, _)| existing == &path) {
                list.push((hit.line, hit.text));
            } else {
                grouped.push((path, vec![(hit.line, hit.text)]));
            }
        }

        let mut matcher =
            match FileSearchMatcher::compile(self.project_search_query.as_str(), self.project_search_regex) {
                FileSearchCompile::Ready(m) => Some(m),
                FileSearchCompile::Empty | FileSearchCompile::InvalidRegex => None,
            };

        let mut rows: Vec<ProjectSearchTarget> = Vec::new();
        let mut total_matches = 0_usize;
        let matched_files = grouped.len();
        for (file_path, hits) in grouped {
            total_matches += hits.len();
            let header_key = rows.len() as u64;
            let icon = self.mark_entry_icon(file_path.as_str(), false);
            let icon_colour = self.entry_icon_colour(file_path.as_str(), false);
            rows.push(ProjectSearchTarget {
                row: ProjectSearchResultRow {
                    key: header_key,
                    is_file_header: true,
                    file_label: format_search_file_path(file_path.as_str()),
                    match_count_label: text!("{}", hits.len()),
                    icon: icon.clone(),
                    icon_colour,
                    line_label: Str::empty(),
                    snippet: Str::empty(),
                    active: false,
                },
                file_path: file_path.clone(),
                line_number: hits.first().map(|(line, _)| *line),
            });

            for (line_number, raw_text) in hits {
                let snippet = matcher.as_mut().and_then(|m| m.find_first(raw_text.as_str())).map_or_else(
                    || build_match_snippet(raw_text.as_str(), 0, 0),
                    |(start, end)| build_match_snippet(raw_text.as_str(), start, end),
                );
                let key = rows.len() as u64;
                rows.push(ProjectSearchTarget {
                    row: ProjectSearchResultRow {
                        key,
                        is_file_header: false,
                        file_label: Str::empty(),
                        match_count_label: Str::empty(),
                        icon: icon.clone(),
                        icon_colour,
                        line_label: text!("L{line_number}"),
                        snippet,
                        active: false,
                    },
                    file_path: file_path.clone(),
                    line_number: Some(line_number),
                });
            }
        }

        let cache = &mut self.drawer_cache.project_search;
        cache.in_flight = false;
        cache.invalid_regex = false;
        cache.error = Str::empty();
        cache.files_searched = output.files_searched;
        cache.truncated = output.truncated;
        cache.match_count = total_matches;
        cache.matched_files = matched_files;
        cache.selected_key = None;
        cache.rows = rows;
    }

    /// Fallback local search across the active project's open tabs when running in standalone sandbox mode.
    pub fn search_open_tabs_locally(&mut self, query: &str) {
        let mut matcher = match FileSearchMatcher::compile(query, self.project_search_regex) {
            FileSearchCompile::Ready(m) => m,
            FileSearchCompile::Empty => {
                self.drawer_cache.project_search.clear_results();
                return;
            }
            FileSearchCompile::InvalidRegex => {
                self.drawer_cache.project_search.clear_results();
                self.drawer_cache.project_search.invalid_regex = true;
                return;
            }
        };

        let tabs: Vec<OpenFileTab> =
            self.drawer_cache.project_open_files.tabs_for_project(self.active_stage_id()).to_vec();
        let mut rows: Vec<ProjectSearchTarget> = Vec::new();
        let mut total_matches = 0_usize;
        let mut matched_files = 0_usize;
        for tab in tabs {
            if tab.diff_mode.is_diff() {
                continue;
            }
            let mut hits = Vec::new();
            for (idx, line) in tab.lines.iter().enumerate() {
                if let Some((start, end)) = matcher.find_first(line.as_str()) {
                    let line_number = u32::try_from(idx + 1).unwrap_or(u32::MAX);
                    hits.push((line_number, build_match_snippet(line.as_str(), start, end)));
                }
            }
            if hits.is_empty() {
                continue;
            }
            matched_files += 1;
            total_matches += hits.len();
            let icon = self.mark_entry_icon(tab.path.as_str(), false);
            let icon_colour = self.entry_icon_colour(tab.path.as_str(), false);
            let header_key = rows.len() as u64;
            rows.push(ProjectSearchTarget {
                row: ProjectSearchResultRow {
                    key: header_key,
                    is_file_header: true,
                    file_label: format_search_file_path(tab.path.as_str()),
                    match_count_label: text!("{}", hits.len()),
                    icon: icon.clone(),
                    icon_colour,
                    line_label: Str::empty(),
                    snippet: Str::empty(),
                    active: false,
                },
                file_path: tab.path.clone(),
                line_number: hits.first().map(|(line, _)| *line),
            });
            for (line_number, snippet) in hits {
                let key = rows.len() as u64;
                rows.push(ProjectSearchTarget {
                    row: ProjectSearchResultRow {
                        key,
                        is_file_header: false,
                        file_label: Str::empty(),
                        match_count_label: Str::empty(),
                        icon: icon.clone(),
                        icon_colour,
                        line_label: text!("L{line_number}"),
                        snippet,
                        active: false,
                    },
                    file_path: tab.path.clone(),
                    line_number: Some(line_number),
                });
            }
        }

        let cache = &mut self.drawer_cache.project_search;
        cache.in_flight = false;
        cache.invalid_regex = false;
        cache.error = Str::empty();
        cache.files_searched = u32::try_from(matched_files).unwrap_or(u32::MAX);
        cache.truncated = false;
        cache.match_count = total_matches;
        cache.matched_files = matched_files;
        cache.selected_key = None;
        cache.rows = rows;
    }

    /// Handles clicking a grouped `Search` file header or match row: opens/focuses its file tab and jumps to its line.
    pub fn select_project_search_row_impl(&mut self, key: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let found = self
            .drawer_cache
            .project_search
            .rows
            .iter()
            .find(|entry| entry.row.key == key)
            .map(|entry| (entry.file_path.clone(), entry.line_number));
        let Some((file_path, line_number)) = found else {
            return Ok(());
        };
        self.drawer_cache.project_search.selected_key = Some(key);
        for entry in &mut self.drawer_cache.project_search.rows {
            entry.row.active = entry.row.key == key;
        }
        self.open_file_path_at_line(file_path, line_number, turn)
    }

    /// Whether the `Changed` mode currently has a quiet empty-state message to display.
    #[must_use]
    pub fn show_changed_empty_note(&self) -> bool {
        if !self.is_files_mode_changed() {
            return false;
        }
        if !self.file_can_diff_vs_main() {
            return true;
        }
        self.drawer_cache.swarm.file_branch_diff.as_ref().is_some_and(|diff| diff.files.is_empty())
    }

    /// Quiet empty-state message shown in `Changed` mode when on `engine/main` or when a branch has zero diffs.
    #[must_use]
    pub fn changed_empty_note(&self) -> &'static str {
        if self.file_can_diff_vs_main() {
            "No changed files vs. engine/main."
        } else {
            "Viewing engine/main — switch to a project or agent branch to inspect changes."
        }
    }

    #[must_use]
    pub fn open_file_icon(&self) -> SvgSource {
        let path = self.file_open.as_deref().unwrap_or("");
        self.mark_entry_icon(path, false)
    }

    #[must_use]
    pub fn open_file_icon_colour(&self) -> Colour {
        let path = self.file_open.as_deref().unwrap_or("");
        self.entry_icon_colour(path, false)
    }

    #[must_use]
    pub fn is_files_drawer_open(&self) -> bool {
        self.queue_open() && self.drawer_tab == DrawerTab::Files
    }

    #[must_use]
    pub fn is_queue_drawer_active(&self) -> bool {
        self.queue_open() && self.drawer_tab == DrawerTab::Queue
    }

    #[must_use]
    pub fn file_branch_label(&self) -> Str {
        self.file_branch.clone()
    }

    #[must_use]
    pub fn file_branch_open(&self) -> bool {
        self.ui.popup_open(&DeskNode::files(FilesPaneNode::FileBranchBtn).path())
    }

    #[must_use]
    pub fn file_branch_items(&self) -> Vec<FileBranchItem> {
        let names = self.scoped_branch_names_for_stage(self.active_stage_id());
        names
            .into_iter()
            .enumerate()
            .map(|(index, name)| FileBranchItem {
                index: index as u64,
                active: name.as_str() == self.file_branch.as_str(),
                name,
            })
            .collect()
    }

    #[must_use]
    pub fn file_search_string(&self) -> String {
        String::from(self.file_search_query.as_str())
    }

    #[must_use]
    pub fn file_search_is_empty(&self) -> bool {
        self.file_search_query.is_empty()
    }

    #[must_use]
    pub fn file_can_go_up(&self) -> bool {
        self.file_dir_stack.len() > 1
    }

    #[must_use]
    pub fn file_entry_is_open(&self, name: &str, is_dir: bool) -> bool {
        if is_dir {
            return false;
        }
        let Some(open_path) = self.file_open.as_deref() else {
            return false;
        };
        let mut full = String::new();
        for (idx, (seg, _)) in self.file_dir_stack.iter().enumerate() {
            if idx > 0 {
                if !full.is_empty() {
                    full.push('/');
                }
                full.push_str(seg.as_str());
            }
        }
        if !full.is_empty() {
            full.push('/');
        }
        full.push_str(name);
        open_path == full
    }

    #[must_use]
    pub fn file_breadcrumb_label(&self) -> Str {
        if self.file_dir_stack.len() <= 1 {
            return Str::from_static("/");
        }
        let parts: Vec<&str> = self.file_dir_stack.iter().skip(1).map(|(label, _)| label.as_str()).collect();
        text!("/{}", parts.join("/"))
    }

    #[must_use]
    pub fn file_search_invalid_regex(&self) -> bool {
        self.drawer_cache.file_search_invalid_regex
    }

    #[must_use]
    pub fn show_file_search_matches_section(&self) -> bool {
        self.file_has_open_file() && !self.file_search_query.as_str().trim().is_empty()
    }

    #[must_use]
    pub fn file_search_has_matches(&self) -> bool {
        !self.drawer_cache.file_search_matches.is_empty()
    }

    #[must_use]
    pub fn file_search_match_count(&self) -> usize {
        self.drawer_cache.file_search_matches.len()
    }

    #[must_use]
    pub fn file_search_active_match_index(&self) -> usize {
        self.drawer_cache.file_search_active_match
    }

    #[must_use]
    pub fn file_search_matches_heading(&self) -> Str {
        if self.drawer_cache.file_search_invalid_regex {
            return Str::from_static("IN-FILE MATCHES · Invalid regex");
        }
        let file_name = self.file_tab_label();
        let count = self.drawer_cache.file_search_matches.len();
        if count == 0 {
            return text!("IN-FILE MATCHES · {} · 0", file_name.as_str());
        }
        let active = self.drawer_cache.file_search_active_match.min(count - 1) + 1;
        if count == 1 {
            text!("IN-FILE MATCHES · {} · 1", file_name.as_str())
        } else {
            text!("IN-FILE MATCHES · {} · {active} / {count}", file_name.as_str())
        }
    }

    #[must_use]
    pub fn file_search_match_items(&self) -> Vec<FileSearchMatchItem> {
        self.drawer_cache.file_search_matches.iter().take(MAX_FILE_SEARCH_PREVIEW_MATCHES).cloned().collect()
    }

    #[must_use]
    pub fn file_status_label(&self) -> Str {
        if self.drawer_cache.file_search_invalid_regex {
            return Str::from_static("Invalid regex");
        }
        let needle = self.file_search_query.as_str().trim();
        if !needle.is_empty() {
            let shown = self.file_entries_view().len();
            let total = if self.file_branch_index.is_empty() {
                self.file_entries.len()
            } else {
                self.file_branch_index.len()
            };
            return text!("{shown} of {total} files");
        }
        self.file_status.clone()
    }

    #[must_use]
    pub fn file_entries_view(&self) -> Vec<FileEntryRow> {
        let mut matcher = match FileSearchMatcher::compile(self.file_search_query.as_str(), self.file_search_regex) {
            FileSearchCompile::Ready(matcher) => Some(matcher),
            FileSearchCompile::Empty | FileSearchCompile::InvalidRegex => None,
        };
        if let Some(active_matcher) = &mut matcher {
            if !self.file_branch_index.is_empty() {
                let open_path = self.file_open.as_deref();
                return self
                    .file_branch_index
                    .iter()
                    .filter(|entry| active_matcher.is_match(entry.name.as_str()))
                    .map(|entry| FileEntryRow {
                        index: entry.index,
                        name: format_search_file_path(entry.name.as_str()),
                        is_dir: false,
                        active: open_path == Some(entry.name.as_str()),
                        icon: self.mark_entry_icon(entry.name.as_str(), false),
                        icon_colour: self.entry_icon_colour(entry.name.as_str(), false),
                    })
                    .collect();
            }
        }
        self.file_entries
            .iter()
            .filter(|entry| matcher.as_mut().is_none_or(|active| active.is_match(entry.name.as_str())))
            .map(|entry| FileEntryRow {
                index: entry.index,
                name: entry.name.clone(),
                is_dir: entry.is_dir,
                active: self.file_entry_is_open(entry.name.as_str(), entry.is_dir),
                icon: self.mark_entry_icon(entry.name.as_str(), entry.is_dir),
                icon_colour: self.entry_icon_colour(entry.name.as_str(), entry.is_dir),
            })
            .collect()
    }

    #[must_use]
    pub fn file_line_items(&self) -> Vec<FileLineItem> {
        self.drawer_cache.file_line_items.clone()
    }

    #[must_use]
    pub fn has_file_branch_links(&self) -> bool {
        !self.drawer_cache.file_branch_links.is_empty()
    }

    #[must_use]
    pub fn file_links_heading(&self) -> Str {
        text!("LINKS · {}", self.drawer_cache.file_branch_links.len())
    }

    #[must_use]
    pub fn file_link_items(&self) -> Vec<FileLinkRow> {
        self.drawer_cache
            .file_branch_links
            .iter()
            .enumerate()
            .map(|(idx, listed)| {
                let name = listed.local_path.file_name();
                let (status_text, needs_update) = match listed.status {
                    LinkStatus::UpToDate => (text!("{} · Up to date", listed.link.head), false),
                    LinkStatus::UpdateAvailable { .. } => (text!("{} · Update available", listed.link.head), true),
                    LinkStatus::UpstreamMissing => (text!("{} · Upstream missing", listed.link.head), false),
                };
                let follow_label = if listed.link.follow {
                    Str::from_static("Follow")
                } else {
                    Str::from_static("Pinned")
                };
                FileLinkRow {
                    index: idx as u64,
                    label: Str::copy_str(name.as_str()),
                    status_text,
                    needs_update,
                    follow: listed.link.follow,
                    follow_label,
                }
            })
            .collect()
    }

    #[must_use]
    pub fn open_review_patch(&self) -> Option<&QueuedPatch> {
        let patch_id = self.open_review.patch_id()?;
        self.stage_hub.patches.iter().find(|patch| patch.id == patch_id)
    }

    #[must_use]
    pub fn is_swarm_review_active(&self) -> bool {
        self.active_lens == StageLens::SwarmReview && self.drawer_cache.domain_review.swarm_review.is_some()
    }

    #[must_use]
    pub fn is_patch_review_active(&self) -> bool {
        !self.is_swarm_review_active()
    }

    #[must_use]
    pub fn is_swarm_review_fork_open(&self) -> bool {
        self.is_swarm_review_active()
            && self.drawer_cache.domain_review.swarm_review.as_ref().is_some_and(|rev| rev.fork_id.is_some())
    }

    #[must_use]
    pub fn swarm_review_approve_label(&self) -> Str {
        self.drawer_cache
            .domain_review
            .swarm_review
            .as_ref()
            .map_or_else(|| Str::from_static("Approve & Advance"), |rev| rev.approve_label.clone())
    }

    #[must_use]
    pub fn swarm_review_rework_label(&self) -> Str {
        self.drawer_cache
            .domain_review
            .swarm_review
            .as_ref()
            .map_or_else(|| Str::from_static("Request Changes"), |rev| rev.rework_label.clone())
    }

    #[must_use]
    pub fn has_open_review_tab(&self) -> bool {
        self.open_review_patch().is_some() || self.drawer_cache.domain_review.swarm_review.is_some()
    }

    #[must_use]
    pub fn is_review_lens_active(&self) -> bool {
        matches!(self.active_lens, StageLens::Review { patch_id, .. } if self.open_review.is_patch(patch_id))
            || self.is_swarm_review_active()
    }

    #[must_use]
    pub fn is_review_diff_mode(&self) -> bool {
        matches!(self.active_lens, StageLens::Review { patch_id, live_preview: false } if self.open_review.is_patch(patch_id))
    }

    #[must_use]
    pub fn is_review_live_mode(&self) -> bool {
        matches!(self.active_lens, StageLens::Review { patch_id, live_preview: true } if self.open_review.is_patch(patch_id))
    }

    #[must_use]
    pub fn show_review_diff_surface(&self) -> bool {
        self.is_review_diff_mode() || self.is_swarm_review_active()
    }

    #[must_use]
    pub fn review_tab_label(&self) -> Str {
        if let Some(swarm_review) = &self.drawer_cache.domain_review.swarm_review {
            if self.active_lens == StageLens::SwarmReview || self.open_review_patch().is_none() {
                return text!("Review: {}", swarm_review.title.as_str());
            }
        }
        let Some(patch) = self.open_review_patch() else {
            return Str::empty();
        };
        text!("Review: {}", patch.title)
    }

    #[must_use]
    pub fn is_review_patch_merging(&self) -> bool {
        self.open_review.patch_id().is_some_and(|id| self.merging_patch.is_patch(id))
    }

    #[must_use]
    pub fn review_merge_action_label(&self) -> &'static str {
        if self.is_review_patch_merging() {
            return "Merging…";
        }
        if self.open_review_patch().is_some_and(|p| !p.merge_error.is_empty()) && self.review_patch_clean() {
            return "Retry Merge";
        }
        if self.review_patch_clean() {
            "Merge"
        } else {
            "Resolve Overlaps"
        }
    }

    #[must_use]
    pub fn is_review_patch_previewing(&self) -> bool {
        self.open_review_patch().is_some_and(|patch| patch.previewing)
    }

    #[must_use]
    pub fn review_preview_action_label(&self) -> &'static str {
        if self.is_review_patch_previewing() {
            "Resume Preview"
        } else {
            "Preview Changes"
        }
    }

    #[must_use]
    pub fn review_branch_and_files(&self) -> Str {
        if self.is_swarm_review_active() {
            return self
                .drawer_cache
                .domain_review
                .swarm_review
                .as_ref()
                .map_or_else(Str::empty, |rev| rev.subtitle.clone());
        }
        let Some(patch) = self.open_review_patch() else {
            return Str::empty();
        };
        if patch.files_touched.is_empty() {
            patch.branch.to_ref_name()
        } else {
            text!("{} · {}", patch.branch, patch.files_touched.as_str())
        }
    }

    #[must_use]
    pub fn review_patch_title(&self) -> Str {
        if self.is_swarm_review_active() {
            return self
                .drawer_cache
                .domain_review
                .swarm_review
                .as_ref()
                .map_or_else(Str::empty, |rev| rev.title.clone());
        }
        self.open_review_patch().map_or_else(Str::empty, |patch| patch.title.clone())
    }

    #[must_use]
    pub fn review_patch_clean(&self) -> bool {
        if self.is_swarm_review_active() {
            return !self.is_swarm_review_fork_open();
        }
        self.open_review_patch().is_some_and(|patch| patch.merge_status == MergeStatus::Clean)
    }

    #[must_use]
    pub fn review_patch_files(&self) -> Str {
        self.open_review_patch().map_or_else(Str::empty, |patch| patch.files_touched.clone())
    }

    #[must_use]
    pub fn show_preview_banner(&self) -> bool {
        self.has_previewing_patch()
    }

    #[must_use]
    pub fn show_queue_dot(&self) -> bool {
        self.has_ready_patches()
    }

    #[must_use]
    pub fn has_ready_patches(&self) -> bool {
        !self.stage_hub.patches.is_empty()
    }

    #[must_use]
    pub fn active_worker_count(&self) -> usize {
        self.stage_hub
            .workers
            .iter()
            .filter(|job| matches!(job.phase, WorkerPhase::Editing | WorkerPhase::Compiling | WorkerPhase::Verifying))
            .count()
    }

    #[must_use]
    pub fn has_active_workers(&self) -> bool {
        self.active_worker_count() > 0
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    #[must_use]
    pub fn drawer_panel_icon(&self) -> SvgSource {
        marks::drawer_panel()
    }

    #[must_use]
    pub fn show_queue_count_badge(&self) -> bool {
        self.has_ready_patches()
    }

    #[must_use]
    pub fn queue_count_badge_text(&self) -> Str {
        let total = self.stage_hub.patches.len();
        text!("{total}")
    }

    #[must_use]
    pub fn review_markdown_blocks(&self) -> Blocks {
        self.drawer_cache.review_markdown_blocks.clone()
    }

    #[must_use]
    pub fn review_collapsible_rows(&self) -> Vec<review::ReviewDiffRow> {
        self.drawer_cache.review_collapsible_rows.clone()
    }

    #[must_use]
    pub fn review_merge_badge_colour(&self) -> Colour {
        let p = styles::chrome(self.theme);
        if self.review_patch_clean() {
            p.dot_ready
        } else {
            p.dot_working
        }
    }

    #[must_use]
    pub fn review_merge_badge_label(&self) -> Str {
        if self.is_swarm_review_active() {
            return self
                .drawer_cache
                .domain_review
                .swarm_review
                .as_ref()
                .map_or_else(|| Str::from_static("Visual"), |rev| rev.badge_label.clone());
        }
        if self.review_patch_clean() {
            Str::from_static("Clean")
        } else {
            Str::from_static("Overlaps")
        }
    }

    #[must_use]
    pub fn previewing_patch(&self) -> Option<&QueuedPatch> {
        self.stage_hub.patches.iter().find(|patch| patch.previewing)
    }

    #[must_use]
    pub fn has_previewing_patch(&self) -> bool {
        self.previewing_patch().is_some()
    }

    #[must_use]
    pub fn preview_banner_text(&self) -> Str {
        self.previewing_patch().map_or_else(Str::empty, |patch| text!("PREVIEWING · {}", patch.title.as_str()))
    }

    #[must_use]
    pub fn worker_section_title(&self) -> Str {
        text!("Workers ({})", self.filtered_workers().len())
    }

    #[must_use]
    pub fn patch_section_title(&self) -> Str {
        text!("Ready to Review ({})", self.filtered_patches().len())
    }

    #[must_use]
    pub fn worker_items(&self) -> Vec<WorkerItem> {
        self.filtered_workers()
            .into_iter()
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
                    stage_label: stage_display_name(job.stage, &self.stage_hub.stages),
                    intent: job.intent.clone(),
                    phase: job.phase,
                    failed: job.phase == WorkerPhase::Failed,
                    steps_title,
                    steps,
                    stream_preview,
                    has_stream_preview,
                    elapsed_label: text!("{}s", job.elapsed_seconds),
                    expanded: self.expanded_worker.is_expanded(job.id),
                }
            })
            .collect()
    }

    #[must_use]
    pub fn patch_items(&self) -> Vec<PatchItem> {
        self.filtered_patches()
            .into_iter()
            .map(|patch: &QueuedPatch| {
                let clean = patch.merge_status == MergeStatus::Clean && patch.merge_error.is_empty();
                let reviewing = self.open_review.is_patch(patch.id);
                let (_, added, removed) = review::patch_diff_totals(patch);
                let has_override_alert = patch.attention.has_overrides();
                let override_label = if has_override_alert {
                    override_count_label(patch.attention.discharged_count)
                } else {
                    Str::empty()
                };
                let sabi_only = queue_patch_sabi_meta(&patch.cost, &patch.attention);
                let domain_badge = queue_patch_domain_badge(patch);
                let sabi_meta = match (domain_badge.is_empty(), sabi_only.is_empty()) {
                    (true, _) => sabi_only,
                    (false, true) => domain_badge,
                    (false, false) => text!("{} · {}", domain_badge.as_str(), sabi_only.as_str()),
                };
                let has_sabi_meta = !sabi_meta.is_empty();
                let has_sabi_row = has_override_alert || has_sabi_meta;
                PatchItem {
                    id: patch.id,
                    stage_label: stage_display_name(patch.stage, &self.stage_hub.stages),
                    title: patch.title.clone(),
                    files_touched: patch.files_touched.clone(),
                    clean,
                    merge_label: Str::from_static(if !patch.merge_error.is_empty() {
                        "Merge failed"
                    } else if clean {
                        "Clean"
                    } else {
                        "Overlaps"
                    }),
                    added_label: text!("+{added}"),
                    removed_label: text!("-{removed}"),
                    has_diff_stats: added > 0 || removed > 0,
                    has_override_alert,
                    override_label,
                    has_sabi_meta,
                    has_sabi_row,
                    sabi_meta,
                    reviewing,
                    previewing: patch.previewing,
                }
            })
            .collect()
    }
}

fn build_review_summary_markdown(patch: &QueuedPatch) -> Str {
    let files = review::parse_patch_files(patch);
    let total_add: u32 = files.iter().map(|file| file.added).sum();
    let total_del: u32 = files.iter().map(|file| file.removed).sum();
    let merge_note = match patch.merge_status {
        MergeStatus::Clean => "Clean merge against active branch",
        MergeStatus::Overlaps => "**Overlaps** with `engine/main` — reconcile before merging",
    };
    let error_line = if patch.merge_error.is_empty() {
        Str::empty()
    } else {
        text!("\n- **Merge error:** {}", patch.merge_error.as_str())
    };
    let body = patch.summary.as_str().trim();
    if body.is_empty() {
        text!(
            "- **Files:** {} touched (`+{}` / `-{}`)\n- **Merge:** {}{}",
            files.len(),
            total_add,
            total_del,
            merge_note,
            error_line.as_str()
        )
    } else {
        text!(
            "{}\n\n---\n\n- **Files:** {} touched (`+{}` / `-{}`)\n- **Merge:** {}{}",
            body,
            files.len(),
            total_add,
            total_del,
            merge_note,
            error_line.as_str()
        )
    }
}

enum FileSearchCompile {
    Empty,
    InvalidRegex,
    Ready(TextMatcher),
}

struct FileSearchMatcher;

impl FileSearchMatcher {
    fn compile(raw_query: &str, use_regex: bool) -> FileSearchCompile {
        let query = raw_query.trim();
        if query.is_empty() {
            return FileSearchCompile::Empty;
        }
        TextMatcher::compile(query, use_regex, true).map_or(FileSearchCompile::InvalidRegex, FileSearchCompile::Ready)
    }
}

/// Builds a sorted collapsible directory map from a flat recursive file index (`path -> FileEntry`).
fn synthesize_dirs_from_index(index: &[FileEntry]) -> BTreeMap<Str, Vec<FileEntry>> {
    let mut dirs: BTreeMap<Str, Vec<FileEntry>> = BTreeMap::new();
    for entry in index {
        let mut prefix = String::new();
        let parts: Vec<&str> = entry.name.as_str().split('/').collect();
        for (i, part) in parts.iter().enumerate() {
            let parent_key = Str::copy_str(prefix.as_str());
            let is_leaf = i + 1 == parts.len();
            let list = dirs.entry(parent_key).or_default();
            if is_leaf {
                if !list.iter().any(|existing| !existing.is_dir && existing.name.as_str() == *part) {
                    list.push(FileEntry {
                        index: entry.index,
                        name: Str::copy_str(part),
                        kind_label: entry.kind_label.clone(),
                        is_dir: false,
                        tree: None,
                        blob: entry.blob,
                    });
                }
            } else if !list.iter().any(|existing| existing.is_dir && existing.name.as_str() == *part) {
                list.push(FileEntry {
                    index: 0,
                    name: Str::copy_str(part),
                    kind_label: Str::from_static("DIR"),
                    is_dir: true,
                    tree: None,
                    blob: None,
                });
            }
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
        }
    }
    for entries in dirs.values_mut() {
        entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.as_str().cmp(b.name.as_str())));
    }
    dirs
}

fn build_match_snippet(line: &str, match_start: usize, match_end: usize) -> Str {
    let trimmed_start = line.len().saturating_sub(line.trim_start().len());
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Str::empty();
    }
    if trimmed.chars().count() <= MAX_FILE_SEARCH_SNIPPET_CHARS {
        return Str::copy_str(trimmed);
    }

    let rel_start = match_start.saturating_sub(trimmed_start).min(trimmed.len());
    let rel_end = match_end.saturating_sub(trimmed_start).min(trimmed.len()).max(rel_start);
    let match_char_start = trimmed[..rel_start].chars().count();
    let match_char_end = trimmed[..rel_end].chars().count();
    let total_chars = trimmed.chars().count();

    let lead_context = 18_usize;
    let window_start_char = match_char_start.saturating_sub(lead_context);
    let window_end_char = (window_start_char + MAX_FILE_SEARCH_SNIPPET_CHARS).min(total_chars).max(match_char_end);
    let adjusted_start_char = window_end_char.saturating_sub(MAX_FILE_SEARCH_SNIPPET_CHARS);

    let byte_start = trimmed.char_indices().nth(adjusted_start_char).map_or(0, |(idx, _)| idx);
    let byte_end = trimmed.char_indices().nth(window_end_char).map_or(trimmed.len(), |(idx, _)| idx);
    let slice = trimmed[byte_start..byte_end].trim();

    match (adjusted_start_char > 0, window_end_char < total_chars) {
        (true, true) => text!("…{slice}…"),
        (true, false) => text!("…{slice}"),
        (false, true) => text!("{slice}…"),
        (false, false) => Str::copy_str(slice),
    }
}

#[cfg(test)]
mod search_tests {
    use super::{FileSearchCompile, FileSearchMatcher, build_match_snippet};

    #[test]
    fn file_search_matcher_supports_plain_case_insensitive_regex_and_invalid_regex() {
        // Catches broken case-insensitive span offsets, regex mode failing to match patterns, or panics on invalid regex.
        let FileSearchCompile::Ready(mut plain) = FileSearchMatcher::compile("Paddle", false) else {
            panic!("plain matcher must compile");
        };
        assert_eq!(plain.find_first("let paddle_y = 12.0;"), Some((4, 10)));
        assert_eq!(plain.find_first("let ball_x = 0.0;"), None);

        let FileSearchCompile::Ready(mut regex) = FileSearchMatcher::compile(r"fn\s+step_\w+", true) else {
            panic!("valid regex must compile");
        };
        assert_eq!(regex.find_first("pub fn step_physics(dt: f32)"), Some((4, 19)));
        assert_eq!(regex.find_first("let step = 1;"), None);

        assert!(matches!(FileSearchMatcher::compile("[unclosed", true), FileSearchCompile::InvalidRegex));
        assert!(matches!(FileSearchMatcher::compile("   ", false), FileSearchCompile::Empty));
    }

    #[test]
    fn match_snippet_centers_around_match_without_splitting_utf8() {
        // Catches UTF-8 char-boundary panics or hiding the matched token past the end of a long line.
        let long_line = "    // leading prefix comment explaining physics — then target_token_here followed by trailing commentary that exceeds sixty eight characters";
        let start = long_line.find("target_token_here").expect("token present");
        let end = start + "target_token_here".len();
        let snippet = build_match_snippet(long_line, start, end);
        assert!(snippet.as_str().contains("target_token_here"), "snippet must keep match visible: {snippet}");
        assert!(snippet.as_str().starts_with('…'), "trimmed prefix marked with ellipsis: {snippet}");
    }
}

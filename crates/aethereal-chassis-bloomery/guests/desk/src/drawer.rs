//! Right-side Studio drawer: worker & patch queue, diff review surface, and workspace file browser for [`Desk`].

use crate::Desk;
use crate::desk_state::OpenFile;
use crate::items::{
    DrawerTab, FileBranchItem, FileEntryRow, FileLineItem, FileLinkRow, FileSearchMatchItem, PatchItem, QueueFilter,
    StageLens, WorkerItem, format_search_file_path, stage_display_name, worker_phase_label, worker_step_items,
};
use crate::review::queue_patch_domain_badge;
use crate::sabi_view::{build_attention_rows, override_count_label, queue_patch_sabi_meta};
use crate::{DeskNode, FileStageNode, FilesPaneNode};
use aethereal_actor::{Fault, Turn};
use aethereal_bloomery_desk_ui::marks;
use aethereal_bloomery_desk_ui::review;
use aethereal_bloomery_desk_ui::styles;
use aethereal_bloomery_desk_ui::syntax;
use aethereal_bloomery_stage::{MergeStatus, QueuedPatch, SteeringCadence, WorkerJob, WorkerPhase};
use aethereal_bloomery_tree::programs::TextMatcher;
use aethereal_bloomery_views::LinkStatus;
use aethereal_data::{Str, text};
use aethereal_render::text::Colour;
use aethereal_ui::markdown::{Blocks, Document};
use aethereal_ui::prelude::*;

/// Maximum preview match rows rendered in the Files drawer Matches list.
const MAX_FILE_SEARCH_PREVIEW_MATCHES: usize = 8;
/// Target maximum character width of each clickable match preview snippet.
const MAX_FILE_SEARCH_SNIPPET_CHARS: usize = 68;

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
}

impl Desk {
    #[must_use]
    pub fn file_is_markdown(&self) -> bool {
        self.file_open.as_deref().is_some_and(|path| {
            path.to_ascii_lowercase().ends_with(".md") || path.to_ascii_lowercase().ends_with(".markdown")
        })
    }

    #[must_use]
    pub fn show_file_markdown_toggle(&self) -> bool {
        self.file_has_open_file() && self.file_is_markdown()
    }

    #[must_use]
    pub fn show_file_markdown_rendered(&self) -> bool {
        self.file_has_open_file() && self.file_is_markdown() && self.file_markdown_rendered
    }

    #[must_use]
    pub fn show_file_plain_lines(&self) -> bool {
        self.file_has_open_file() && !(self.file_is_markdown() && self.file_markdown_rendered)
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

    /// Whether the `GIT REMOTE` section should appear (hidden while searching or on empty projects).
    #[must_use]
    pub fn show_git_remote_section(&self) -> bool {
        !self.files_project_is_empty() && self.file_search_is_empty()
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
        let lang = self.file_open.as_deref().map_or(syntax::Language::Plain, syntax::Language::from_path);
        self.drawer_cache.file_line_items = self
            .file_open_lines
            .iter()
            .enumerate()
            .map(|(idx, line)| FileLineItem {
                number: (idx + 1) as u64,
                gutter: text!("{:>3}", idx + 1),
                text: line.clone(),
                runs: syntax::highlight_line(line.as_str(), lang, self.theme),
                matched: false,
                active_match: false,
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
        for line in &mut self.drawer_cache.file_line_items {
            line.matched = false;
            line.active_match = false;
        }

        let compiled = FileSearchMatcher::compile(self.file_search_query.as_str(), self.file_search_regex);
        let mut matcher = match compiled {
            FileSearchCompile::Empty => {
                self.drawer_cache.file_search_active_match = 0;
                return;
            }
            FileSearchCompile::InvalidRegex => {
                self.drawer_cache.file_search_invalid_regex = true;
                self.drawer_cache.file_search_active_match = 0;
                return;
            }
            FileSearchCompile::Ready(matcher) => matcher,
        };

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
    pub fn file_has_open_file(&self) -> bool {
        self.file_open.is_open()
    }

    #[must_use]
    pub fn has_open_file_tab(&self) -> bool {
        self.file_has_open_file()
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
        let OpenFile::Open(open) = &self.file_open else {
            return Str::empty();
        };
        let path = open.as_str();
        Str::copy_str(path.rsplit_once('/').map_or(path, |(_, name)| name))
    }

    #[must_use]
    pub fn file_stage_path_label(&self) -> Str {
        match &self.file_open {
            OpenFile::Open(open) => open.clone(),
            OpenFile::Closed => Str::empty(),
        }
    }

    #[must_use]
    pub fn file_stage_meta_label(&self) -> Str {
        text!("{} · {} lines", self.file_branch.as_str(), self.file_open_lines.len())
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

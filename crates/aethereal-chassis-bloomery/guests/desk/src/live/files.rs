//! Drawer File Viewer Merkle tree loading, file blob reads, collapsible branch tree indexing,
//! multi-file tab lifecycle, and host-accelerated project-wide `search_tree` for [`Desk`].

use super::{DeskArtifactRead, DeskQuery, DeskToolCall};
use crate::desk_state::{FileIndexRoot, OpenFile, OpenFileDiffMode};
use crate::drawer::{PeekedKindKey, PeekedSchemaType};
use crate::viewer::MAX_HEX_PREVIEW_BYTES;
use crate::{Desk, DeskNode, FileEntry, FileStageNode, FilesPanelMode, StageLens};
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ReadArtifact, Ref};
use aethereal_bloomery_reactor::{QueryView, Reactors, View};
use aethereal_bloomery_stage::{
    HeadRef, StageId, peek_blob_kind_key, peek_envelope_schema_type, resolve_binary_kind_badge,
};
use aethereal_bloomery_tree::programs::{SearchTreeInput, SearchTreeOutput};
use aethereal_bloomery_tree::{LinkTarget, Node, Tree};
use aethereal_bloomery_views::{
    BranchLinks, BranchQuery, BranchSnapshot, BranchView, DEPLOYED_SOURCE, LinkBranch, ListLinks, MAIN_SOURCE, SyncLink,
};
use aethereal_data::{Budget, Str, envelope_to_pretty_json, from_bytes, text};
use aethereal_tools::{CallTool, Called, Caller, ToolSpec as _, Tools};
use core::str;
use std::sync::Arc;

const MAX_INDEXED_FILES: usize = 8192;
const MAX_INDEXED_DIRS: u32 = 2048;
const MAX_PROBED_BINARY_BLOBS: usize = 512;
const MAX_SCHEMA_PEEK_BLOB_BYTES: usize = 256 * 1024;
const ENVELOPE_JSON_VIEW_BUDGET_BYTES: usize = 2 << 20;
const INDEX_BIT: u64 = 1_u64 << 63;
const PROJECT_SEARCH_MAX_MATCHES: u32 = 200;
/// Initial line window loaded immediately into `FileStageScroll` (covers typical source files in full).
const INITIAL_OPEN_FILE_LINES: usize = 4_000;
/// Additional lines appended per `"Load more lines"` click for very large files.
pub(crate) const LOAD_MORE_FILE_LINES_STEP: usize = 4_000;
/// Extra lines loaded past a jumped-to search match so surrounding context is immediately visible.
const TARGET_LINE_LOOKAHEAD: usize = 250;

impl Desk {
    /// Returns the Merkle root [`Ref<Tree>`] for the currently selected branch in the Files panel, if known.
    #[must_use]
    pub fn active_file_branch_root(&self) -> Option<Ref<Tree>> {
        self.file_branches
            .iter()
            .find(|(name, _)| name.as_str() == self.file_branch.as_str())
            .map(|(_, tree)| *tree)
            .or_else(|| self.file_dir_stack.first().map(|(_, tree)| *tree))
    }

    /// Queries [`BranchView`] to load the root workspace tree into the Drawer File Viewer.
    pub fn request_file_browser_root(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.file_status = Str::from_static("Loading workspace tree…");
        if let Some(query) = Self::put_encoded(&BranchQuery::All, turn) {
            turn.to(path::<Reactors>(())).ask(&QueryView { view: BranchView::NAME, query }, &DeskQuery::Branches)?;
        }
        Ok(())
    }

    /// Starts a bounded recursive Merkle walk of `branch_root` so collapsible Tree expansion and filename filtering
    /// resolve nested directories and files across the active branch.
    pub fn request_branch_index(&mut self, branch_root: Ref<Tree>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.file_branch_index.clear();
        self.drawer_cache.file_tree.reset_for_root(branch_root);
        self.file_index_root = FileIndexRoot::Indexing(branch_root);
        self.file_index_dirs_visited = 0;
        turn.to(path::<Journal>(())).ask(
            &ReadArtifact { digest: branch_root.digest() },
            &DeskArtifactRead::IndexTree { branch_root, prefix: Str::empty() },
        )?;
        Ok(())
    }

    /// Reads one directory [`Tree`] artifact from `Journal` for the Drawer File Viewer.
    pub fn request_tree_artifact(
        &mut self,
        label: Str,
        tree: Ref<Tree>,
        push_stack: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.file_status = text!("Reading {label}…");
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: tree.digest() }, &DeskArtifactRead::Tree { label, tree, push_stack })?;
        Ok(())
    }

    /// Reads one folder [`Tree`] artifact on demand when the user expands a folder in the collapsible `Tree` mode.
    pub fn request_tree_dir_artifact(
        &mut self,
        branch_root: Ref<Tree>,
        dir_path: Str,
        tree: Ref<Tree>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: tree.digest() }, &DeskArtifactRead::TreeDir { branch_root, dir_path })?;
        Ok(())
    }

    /// Reads one file [`Blob`] artifact from `Journal` into an instanced file tab (focusing any existing tab first).
    pub fn request_file_artifact(
        &mut self,
        file_path: Str,
        blob: Ref<Blob>,
        target_line: Option<u32>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let project = self.active_stage_id();
        let branch = self.file_branch.clone();
        if let Some(existing_id) =
            self.drawer_cache.project_open_files.find_existing(project, branch.as_str(), file_path.as_str(), false)
        {
            return self.focus_existing_file_tab(existing_id, target_line, turn);
        }

        let short_name = file_path.rsplit_once('/').map_or(file_path.as_str(), |(_, name)| name);
        self.file_status = text!("Opening {short_name}…");
        turn.to(path::<Journal>(())).ask(
            &ReadArtifact { digest: blob.digest() },
            &DeskArtifactRead::File { path: file_path, branch, target_line },
        )?;
        Ok(())
    }

    /// Opens or focuses `full_path` of the branch shown in `Files` (optionally jumping to `target_line`).
    pub fn open_file_path_at_line(
        &mut self,
        full_path: Str,
        target_line: Option<u32>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.open_file_on_branch(self.file_branch.clone(), full_path, target_line, turn)
    }

    /// Opens or focuses `full_path` as `branch` has it, whichever branch `Files` shows, loading the branches first when
    /// that one is not known yet.
    pub fn open_branch_file(&mut self, branch: Str, full_path: Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.branch_root(&branch).is_some() {
            self.open_file_on_branch(branch, full_path, None, turn)?;
        } else {
            self.open_file_tab_with_lines(
                branch.clone(),
                full_path.clone(),
                Vec::new(),
                None,
                OpenFileDiffMode::File,
                turn,
            )?;
            self.drawer_cache.pending_open_file = Some((branch, full_path));
            self.request_file_browser_root(turn)?;
        }

        self.sync_stage_rect(turn)
    }

    /// The root of `branch`'s tree, if its head is known.
    fn branch_root(&self, branch: &Str) -> Option<Ref<Tree>> {
        if *branch == self.file_branch {
            return self.active_file_branch_root();
        }

        self.file_branches.iter().find(|(name, _)| name == branch).map(|(_, tree)| *tree)
    }

    /// Opens or focuses `full_path` of `branch` (optionally jumping to `target_line`), using the blob refs indexed of
    /// the branch in `Files` or walking the Merkle tree from its root when indexing has not reached `full_path`.
    fn open_file_on_branch(
        &mut self,
        branch: Str,
        full_path: Str,
        target_line: Option<u32>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let project = self.active_stage_id();
        if let Some(existing_id) =
            self.drawer_cache.project_open_files.find_existing(project, branch.as_str(), full_path.as_str(), false)
        {
            let has_loaded_lines = self
                .drawer_cache
                .project_open_files
                .tabs_for_project(project)
                .iter()
                .find(|tab| tab.id == existing_id)
                .is_some_and(|tab| !tab.lines.is_empty());
            if has_loaded_lines {
                return self.focus_existing_file_tab(existing_id, target_line, turn);
            }
        }

        let indexed = branch == self.file_branch;
        if let Some(blob) = self.find_cached_blob_for_path(full_path.as_str()).filter(|_| indexed) {
            return self.request_file_artifact(full_path, blob, target_line, turn);
        }

        let Some(branch_root) = self.branch_root(&branch) else {
            self.file_status = text!("No branch `{branch}`");
            return Ok(());
        };
        let remaining = full_path.clone();
        let short_name = full_path.rsplit_once('/').map_or(full_path.as_str(), |(_, name)| name);
        self.file_status = text!("Opening {short_name}…");
        turn.to(path::<Journal>(())).ask(
            &ReadArtifact { digest: branch_root.digest() },
            &DeskArtifactRead::ResolveFilePath { full_path, remaining, branch, target_line },
        )?;
        Ok(())
    }

    /// Focuses an already-open instanced file tab, optionally highlighting and scrolling to `target_line`.
    pub fn focus_existing_file_tab(
        &mut self,
        tab_id: crate::OpenFileTabId,
        target_line: Option<u32>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let project = self.active_stage_id();
        if !self.drawer_cache.project_open_files.select_tab(project, tab_id) {
            return Ok(());
        }
        if let Some(line) = target_line {
            if let Some(tab) = self.drawer_cache.project_open_files.active_tab_mut(project) {
                tab.active_line = Some(line);
                let needed = (line as usize).saturating_add(TARGET_LINE_LOOKAHEAD);
                if needed > tab.lines.len() && !tab.remaining_lines.is_empty() {
                    let take = needed.saturating_sub(tab.lines.len()).min(tab.remaining_lines.len());
                    tab.lines.extend(tab.remaining_lines.drain(..take));
                }
                if tab.is_markdown() {
                    tab.markdown_rendered = false;
                }
            }
        }
        self.sync_active_file_tab_projection();
        self.set_active_lens(StageLens::File, turn)?;
        self.sync_stage_rect(turn)?;
        if let Some(line) = target_line.or_else(|| self.active_open_file_tab().and_then(|tab| tab.active_line)) {
            let line_idx = line.saturating_sub(1);
            self.ui
                .jump(&DeskNode::FileStage(FileStageNode::FileStageScroll).path(), aethereal_ui::Jump::Item(line_idx));
        }
        Ok(())
    }

    /// Opens a new instanced file tab (or focuses the matching existing tab) with already-loaded lines.
    pub fn open_file_tab_with_lines(
        &mut self,
        branch: Str,
        path: Str,
        lines: Vec<Str>,
        active_line: Option<u32>,
        diff_mode: OpenFileDiffMode,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let project = self.active_stage_id();
        let is_md = !diff_mode.is_diff()
            && (path.as_str().to_ascii_lowercase().ends_with(".md")
                || path.as_str().to_ascii_lowercase().ends_with(".markdown"));
        let markdown_rendered = is_md && active_line.is_none();
        let _tab_id = self.drawer_cache.project_open_files.open_or_focus(
            project,
            branch,
            path,
            lines,
            markdown_rendered,
            active_line,
            diff_mode,
        );
        if active_line.is_some() {
            if let Some(tab) = self.drawer_cache.project_open_files.active_tab_mut(project) {
                tab.markdown_rendered = false;
            }
        }
        self.sync_active_file_tab_projection();
        self.set_active_lens(StageLens::File, turn)?;
        self.sync_stage_rect(turn)?;
        if let Some(line) = active_line {
            let line_idx = line.saturating_sub(1);
            self.ui
                .jump(&DeskNode::FileStage(FileStageNode::FileStageScroll).path(), aethereal_ui::Jump::Item(line_idx));
        }
        Ok(())
    }

    /// Calls host-accelerated `search_tree` on `SourceTools` over `Vault` scoped to the active project's branch tree.
    pub fn request_project_search(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let query = Str::copy_str(self.project_search_query.as_str().trim());
        if query.is_empty() {
            self.drawer_cache.project_search.clear_results();
            return Ok(());
        }

        let generation = self.drawer_cache.project_search.bump_generation();
        let Some(tree) = self.active_file_branch_root() else {
            self.search_open_tabs_locally(query.as_str());
            return Ok(());
        };

        if self.is_sandbox() {
            self.search_open_tabs_locally(query.as_str());
            return Ok(());
        }

        let request = SearchTreeInput {
            tree,
            query,
            path: None,
            glob: None,
            regex: Some(self.project_search_regex),
            case_insensitive: Some(true),
            context_lines: Some(0),
            max_matches: Some(PROJECT_SEARCH_MAX_MATCHES),
        };
        let Some(input) = Self::put_encoded(&request, turn) else {
            return Ok(());
        };
        self.drawer_cache.project_search.in_flight = true;
        self.drawer_cache.project_search.error = Str::empty();
        let call = CallTool {
            tool: Str::from_static("search_tree"),
            revision: self.link.tools_revision(),
            input,
            caller: Caller::Owner,
        };
        turn.to(path::<Tools>(())).ask(&call, &DeskToolCall::SearchTree { generation })?;
        Ok(())
    }

    /// Stores the latest host-accelerated `search_tree` results into `drawer_cache.project_search`.
    pub fn on_project_search_completed(
        &mut self,
        generation: u64,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) {
        if generation != self.drawer_cache.project_search.generation {
            return;
        }
        self.drawer_cache.project_search.in_flight = false;
        match answered {
            Answered::Yes(Called::Output(bytes)) => {
                let raw = turn.read(&bytes);
                if let Ok(output) = from_bytes::<SearchTreeOutput>(raw, &mut Budget::new(4 << 20)) {
                    self.apply_project_search_output(output);
                } else {
                    self.drawer_cache.project_search.clear_results();
                    self.drawer_cache.project_search.error = Str::from_static("Could not decode search results");
                }
            }
            Answered::Yes(Called::Refused(why)) => {
                self.drawer_cache.project_search.clear_results();
                self.drawer_cache.project_search.error = why;
            }
            Answered::Yes(Called::Image { .. }) | Answered::No(_) => {
                let query = Str::copy_str(self.project_search_query.as_str().trim());
                self.search_open_tabs_locally(query.as_str());
            }
        }
    }

    /// Handles `Journal::ReadArtifact` responses for the Drawer File Viewer.
    pub fn on_artifact_read(
        &mut self,
        answered: Answered<ArtifactRead>,
        reading: DeskArtifactRead,
        turn: &mut Turn<'_, Self>,
    ) {
        let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered else {
            self.file_status = Str::from_static("Artifact unavailable");
            return;
        };
        let bytes = turn.read(&payload);
        match reading {
            DeskArtifactRead::Tree { label, tree, push_stack } => {
                let Ok(dir) = from_bytes::<Tree>(bytes, &mut Budget::new(1 << 21)) else {
                    self.file_status = Str::from_static("Could not decode directory");
                    return;
                };
                if push_stack {
                    self.file_dir_stack.push((label, tree));
                }
                let entries = sorted_tree_entries(&dir);
                self.file_status = text!("{} items", entries.len());
                self.file_entries.clone_from(&entries);
                if self.file_dir_stack.len() <= 1 {
                    self.probe_binary_kind_entries(&entries, turn);
                    self.drawer_cache.file_tree.insert_dir(Str::empty(), entries);
                    self.apply_tree_auto_expand_policy();
                    self.refresh_file_tree_cache();
                }
            }
            DeskArtifactRead::TreeDir { branch_root, dir_path } => {
                if !self.drawer_cache.file_tree.matches_root(branch_root) {
                    return;
                }
                let Ok(dir) = from_bytes::<Tree>(bytes, &mut Budget::new(1 << 21)) else {
                    return;
                };
                let entries = sorted_tree_entries(&dir);
                self.probe_binary_kind_entries(&entries, turn);
                self.drawer_cache.file_tree.insert_dir(dir_path, entries);
                self.refresh_file_tree_cache();
            }
            DeskArtifactRead::IndexTree { branch_root, prefix } => {
                if let Ok(dir) = from_bytes::<Tree>(bytes, &mut Budget::new(1 << 21)) {
                    self.index_branch_tree_artifact(branch_root, &prefix, dir, turn);
                }
            }
            DeskArtifactRead::ResolveFilePath { full_path, remaining, branch, target_line } => {
                let Ok(dir) = from_bytes::<Tree>(bytes, &mut Budget::new(1 << 21)) else {
                    self.file_status = Str::from_static("Could not decode directory");
                    return;
                };
                self.resolve_file_path_step(dir, full_path, remaining.as_str(), branch, target_line, turn);
            }
            DeskArtifactRead::PeekKind { digest } => {
                if let Some(raw) = bytes.get(4..) {
                    let kind_key = peek_blob_kind_key(raw).map_or(PeekedKindKey::None, PeekedKindKey::Key);
                    let schema_type = if raw.len() <= MAX_SCHEMA_PEEK_BLOB_BYTES {
                        peek_envelope_schema_type(raw).map_or(PeekedSchemaType::None, PeekedSchemaType::Name)
                    } else {
                        PeekedSchemaType::None
                    };
                    self.drawer_cache.file_tree.record_blob_probe(digest, kind_key, schema_type);
                    self.refresh_file_tree_cache();
                }
            }
            DeskArtifactRead::File { path: file_path, branch, target_line } => {
                let Ok(blob) = from_bytes::<Blob>(bytes, &mut Budget::new(1 << 22)) else {
                    self.file_status = Str::from_static("Could not decode file blob");
                    return;
                };
                let binary_kind = resolve_binary_kind_badge(
                    &blob.0,
                    &self.stage_hub.viewer.stages,
                    &self.stage_hub.viewer.known_kinds,
                );
                if let Some(blob_ref) = self.find_cached_blob_for_path(file_path.as_str()) {
                    let kind_key = peek_blob_kind_key(&blob.0).map_or(PeekedKindKey::None, PeekedKindKey::Key);
                    let schema_type = if blob.0.len() <= MAX_SCHEMA_PEEK_BLOB_BYTES {
                        peek_envelope_schema_type(&blob.0).map_or(PeekedSchemaType::None, PeekedSchemaType::Name)
                    } else {
                        PeekedSchemaType::None
                    };
                    self.drawer_cache.file_tree.record_blob_probe(blob_ref.digest(), kind_key, schema_type);
                    self.refresh_file_tree_cache();
                }
                let mut rendered_as_json = false;
                let (lines, total_lines, remaining_lines, status) = if let Ok(text_body) = str::from_utf8(&blob.0) {
                    let mut all_lines: Vec<Str> = text_body.lines().map(Str::copy_str).collect();
                    let total_lines = all_lines.len();
                    let initial_take = target_line
                        .map_or(INITIAL_OPEN_FILE_LINES, |line| {
                            (line as usize).saturating_add(TARGET_LINE_LOOKAHEAD).max(INITIAL_OPEN_FILE_LINES)
                        })
                        .min(total_lines);
                    let remaining = all_lines.split_off(initial_take);
                    (all_lines, total_lines, remaining, text!("{total_lines} lines · {} B", blob.0.len()))
                } else if let Ok(pretty_json) =
                    envelope_to_pretty_json(&blob.0, &mut Budget::new(ENVELOPE_JSON_VIEW_BUDGET_BYTES))
                {
                    rendered_as_json = true;
                    let mut all_lines: Vec<Str> = pretty_json.json.as_str().lines().map(Str::copy_str).collect();
                    let total_lines = all_lines.len();
                    let initial_take = INITIAL_OPEN_FILE_LINES.min(total_lines);
                    let remaining = all_lines.split_off(initial_take);
                    (all_lines, total_lines, remaining, text!("Envelope · {} B", blob.0.len()))
                } else {
                    let binary_lines = vec![text!("<binary file · {} bytes>", blob.0.len())];
                    (binary_lines, 1, Vec::new(), text!("Binary · {} B", blob.0.len()))
                };
                self.file_status = status;
                let _ =
                    self.open_file_tab_with_lines(branch, file_path, lines, target_line, OpenFileDiffMode::File, turn);
                let project = self.active_stage_id();
                if let Some(tab) = self.drawer_cache.project_open_files.active_tab_mut(project) {
                    tab.total_lines = total_lines;
                    tab.remaining_lines = remaining_lines;
                    tab.head = Arc::from(&blob.0[..blob.0.len().min(MAX_HEX_PREVIEW_BYTES)]);
                    tab.rendered_as_json = rendered_as_json;
                    tab.binary_kind = binary_kind;
                }
                if rendered_as_json {
                    self.refresh_file_view_cache();
                }
            }
        }
    }

    fn resolve_file_path_step(
        &mut self,
        dir: Tree,
        full_path: Str,
        remaining: &str,
        branch: Str,
        target_line: Option<u32>,
        turn: &mut Turn<'_, Self>,
    ) {
        let (head, tail) = match remaining.split_once('/') {
            Some((seg, rest)) => (seg, Some(rest)),
            None => (remaining, None),
        };
        let found = dir.entries.into_iter().find(|(name, _)| name.as_str() == head);
        let Some((_, node)) = found else {
            self.file_status = Str::from_static("File not found on branch");
            return;
        };
        match (tail, node) {
            (Some(rest), Node::Directory(sub)) => {
                let _ = turn.to(path::<Journal>(())).ask(
                    &ReadArtifact { digest: sub.digest() },
                    &DeskArtifactRead::ResolveFilePath {
                        full_path,
                        remaining: Str::copy_str(rest),
                        branch,
                        target_line,
                    },
                );
            }
            (Some(rest), Node::Link(link)) => {
                if let LinkTarget::Tree(sub) = link.target {
                    let _ = turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: sub.digest() },
                        &DeskArtifactRead::ResolveFilePath {
                            full_path,
                            remaining: Str::copy_str(rest),
                            branch,
                            target_line,
                        },
                    );
                }
            }
            (None, Node::File(blob) | Node::Executable(blob)) => {
                let _ = turn.to(path::<Journal>(())).ask(
                    &ReadArtifact { digest: blob.digest() },
                    &DeskArtifactRead::File { path: full_path, branch, target_line },
                );
            }
            (None, Node::Link(link)) => {
                if let LinkTarget::Blob(blob) = link.target {
                    let _ = turn.to(path::<Journal>(())).ask(
                        &ReadArtifact { digest: blob.digest() },
                        &DeskArtifactRead::File { path: full_path, branch, target_line },
                    );
                }
            }
            _ => {
                self.file_status = Str::from_static("File unavailable");
            }
        }
    }

    fn find_cached_blob_for_path(&self, target_path: &str) -> Option<Ref<Blob>> {
        if let Some(entry) = self.file_branch_index.iter().find(|item| item.name.as_str() == target_path) {
            if let Some(blob) = entry.blob {
                return Some(blob);
            }
        }
        let (dir_key, base) = target_path.rsplit_once('/').map_or(("", target_path), |(d, f)| (d, f));
        self.drawer_cache
            .file_tree
            .entries_for(dir_key)
            .and_then(|entries| entries.iter().find(|entry| !entry.is_dir && entry.name.as_str() == base))
            .and_then(|entry| entry.blob)
    }
}

/// Converts a decoded Merkle [`Tree`] into deterministic directories-first alphabetical [`FileEntry`] rows.
fn sorted_tree_entries(dir: &Tree) -> Vec<FileEntry> {
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for (name, node) in &dir.entries {
        let name_str = Str::copy_str(name.as_str());
        match node {
            Node::Directory(sub) => dirs.push((name_str, *sub)),
            Node::File(blob) | Node::Executable(blob) => files.push((name_str, *blob)),
            Node::Link(link) => match link.target {
                LinkTarget::Tree(sub) => dirs.push((name_str, sub)),
                LinkTarget::Blob(blob) => files.push((name_str, blob)),
            },
            Node::Symlink(_) => {}
        }
    }
    dirs.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
    files.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));

    let mut entries = Vec::with_capacity(dirs.len() + files.len());
    let mut idx = 0_u64;
    for (name, sub) in dirs {
        entries.push(FileEntry {
            index: idx,
            name,
            kind_label: Str::from_static("DIR"),
            is_dir: true,
            tree: Some(sub),
            blob: None,
        });
        idx += 1;
    }
    for (name, blob) in files {
        let ext = file_kind_badge_label(name.as_str());
        entries.push(FileEntry {
            index: idx,
            name,
            kind_label: Str::from_static(ext),
            is_dir: false,
            tree: None,
            blob: Some(blob),
        });
        idx += 1;
    }
    entries
}

/// Short monospace file-kind badge shown beside each entry in the Drawer File Viewer.
fn file_kind_badge_label(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    match ext {
        "rs" => "RS",
        "toml" => "TOML",
        "md" => "MD",
        "json" => "JSON",
        "svg" => "SVG",
        "wgsl" => "WGSL",
        "sh" => "SH",
        "txt" => "TXT",
        _ => "FILE",
    }
}

impl Desk {
    fn index_branch_tree_artifact(
        &mut self,
        branch_root: Ref<Tree>,
        prefix: &Str,
        dir: Tree,
        turn: &mut Turn<'_, Self>,
    ) {
        if !self.file_index_root.matches(branch_root) {
            return;
        }
        let entries = sorted_tree_entries(&dir);
        self.probe_binary_kind_entries(&entries, turn);
        self.drawer_cache.file_tree.insert_dir(prefix.clone(), entries);

        for (name, node) in dir.entries {
            let rel_path = if prefix.is_empty() {
                Str::copy_str(name.as_str())
            } else {
                text!("{}/{}", prefix.as_str(), name.as_str())
            };
            match node {
                Node::Directory(sub) => {
                    let ignored = matches!(name.as_str(), ".git" | "target" | "node_modules");
                    if !ignored && self.file_index_dirs_visited < MAX_INDEXED_DIRS {
                        self.file_index_dirs_visited = self.file_index_dirs_visited.saturating_add(1);
                        let _ = turn.to(path::<Journal>(())).ask(
                            &ReadArtifact { digest: sub.digest() },
                            &DeskArtifactRead::IndexTree { branch_root, prefix: rel_path },
                        );
                    }
                }
                Node::File(blob) | Node::Executable(blob) => {
                    if self.file_branch_index.len() < MAX_INDEXED_FILES {
                        let idx = INDEX_BIT | (self.file_branch_index.len() as u64);
                        let ext = file_kind_badge_label(rel_path.as_str());
                        self.file_branch_index.push(FileEntry {
                            index: idx,
                            name: rel_path,
                            kind_label: Str::from_static(ext),
                            is_dir: false,
                            tree: None,
                            blob: Some(blob),
                        });
                    }
                }
                Node::Link(link) => match link.target {
                    LinkTarget::Tree(sub) => {
                        if self.file_index_dirs_visited < MAX_INDEXED_DIRS {
                            self.file_index_dirs_visited = self.file_index_dirs_visited.saturating_add(1);
                            let _ = turn.to(path::<Journal>(())).ask(
                                &ReadArtifact { digest: sub.digest() },
                                &DeskArtifactRead::IndexTree { branch_root, prefix: rel_path },
                            );
                        }
                    }
                    LinkTarget::Blob(blob) => {
                        if self.file_branch_index.len() < MAX_INDEXED_FILES {
                            let idx = INDEX_BIT | (self.file_branch_index.len() as u64);
                            let ext = file_kind_badge_label(rel_path.as_str());
                            self.file_branch_index.push(FileEntry {
                                index: idx,
                                name: rel_path,
                                kind_label: Str::from_static(ext),
                                is_dir: false,
                                tree: None,
                                blob: Some(blob),
                            });
                        }
                    }
                },
                Node::Symlink(_) => {}
            }
        }
        self.apply_tree_auto_expand_policy();
        self.refresh_file_tree_cache();
    }

    /// Calls `list_links` for `self.file_branch` so the Files pane surfaces live link freshness status.
    pub fn request_branch_links(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let request = ListLinks { branch: self.file_branch.clone() };
        let Some(input) = Self::put_encoded(&request, turn) else {
            return Ok(());
        };
        let call = CallTool {
            tool: Str::from_static(ListLinks::NAME),
            revision: self.link.tools_revision(),
            input,
            caller: Caller::Owner,
        };
        turn.to(path::<Tools>(())).ask(&call, &DeskToolCall::ListLinks)?;

        Ok(())
    }

    /// Calls `sync_link` for the mounted link at `index` in `self.drawer_cache.file_branch_links`.
    pub fn request_sync_branch_link(&mut self, index: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(listed) = self.drawer_cache.file_branch_links.get(idx) else {
            return Ok(());
        };
        let request = SyncLink {
            branch: self.file_branch.clone(),
            local_path: Some(listed.local_path.clone()),
            follow_only: false,
            owned_branch: None,
        };
        let Some(input) = Self::put_encoded(&request, turn) else {
            return Ok(());
        };
        let call = CallTool {
            tool: Str::from_static(SyncLink::NAME),
            revision: self.link.tools_revision(),
            input,
            caller: Caller::Owner,
        };
        turn.to(path::<Tools>(())).ask(&call, &DeskToolCall::SyncLink)?;

        Ok(())
    }

    /// Toggles `follow` on the mounted link at `index` in `self.drawer_cache.file_branch_links`.
    pub fn request_toggle_branch_link_follow(&mut self, index: u64, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Ok(idx) = usize::try_from(index) else {
            return Ok(());
        };
        let Some(listed) = self.drawer_cache.file_branch_links.get(idx) else {
            return Ok(());
        };
        let request = LinkBranch {
            branch: self.file_branch.clone(),
            local_path: listed.local_path.clone(),
            head: Str::copy_str(listed.link.head.as_str()),
            source_path: listed.link.source_path.clone(),
            follow: !listed.link.follow,
            owned_branch: None,
        };
        let Some(input) = Self::put_encoded(&request, turn) else {
            return Ok(());
        };
        let call = CallTool {
            tool: Str::from_static(LinkBranch::NAME),
            revision: self.link.tools_revision(),
            input,
            caller: Caller::Owner,
        };
        turn.to(path::<Tools>(())).ask(&call, &DeskToolCall::ToggleLinkFollow)?;

        Ok(())
    }

    /// Stores the latest `list_links` response in `self.drawer_cache.file_branch_links`.
    pub fn on_branch_links_listed(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) {
        let Answered::Yes(Called::Output(bytes)) = answered else {
            return;
        };
        let raw = turn.read(&bytes);
        if let Ok(snapshot) = from_bytes::<BranchLinks>(raw, &mut Budget::new(1 << 20)) {
            if snapshot.branch.as_str() == self.file_branch.as_str() {
                self.drawer_cache.file_branch_links = snapshot.links;
            }
        }
    }

    /// Refreshes the Files tree and link list after `sync_link` or `link_branch` finishes.
    pub fn on_branch_link_mutated(
        &mut self,
        answered: Answered<Called>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Called::Output(_)) => self.request_file_browser_root(turn),
            Answered::Yes(Called::Refused(why)) => {
                self.file_status = why;
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

impl Desk {
    /// Persists the active tab's markdown mode into `ProjectOpenFiles` (all tabs already live in `ProjectOpenFiles`).
    pub fn save_active_project_open_file(&mut self) {
        let project = self.active_stage_id();
        if let Some(tab) = self.drawer_cache.project_open_files.active_tab_mut(project) {
            tab.markdown_rendered = self.file_markdown_rendered;
        }
    }

    /// Mirrors the active project's active [`OpenFileTab`](crate::OpenFileTab) into `file_open` / `file_open_lines`
    /// and refreshes syntax-highlighted lines, Markdown blocks, and tree active highlight.
    pub fn sync_active_file_tab_projection(&mut self) {
        let project = self.active_stage_id();
        if let Some(tab) = self.drawer_cache.project_open_files.active_tab(project).cloned() {
            self.file_open = OpenFile::Open(tab.path);
            self.file_open_lines = tab.lines;
            self.file_markdown_rendered = tab.markdown_rendered;
        } else {
            self.file_open.close();
            self.file_open_lines.clear();
        }
        self.refresh_file_view_cache();
        self.refresh_file_tree_cache();
    }

    /// Returns all available workspace branches (`engine/main`, `engine/deployed`, `engine/upstream`, all `branch/*`
    /// and `project/*` heads), visible in `Files` from every project.
    #[must_use]
    pub fn all_file_branch_names(&self) -> Vec<Str> {
        let mut names: Vec<Str> = Vec::new();
        for (name, _) in &self.file_branches {
            if !names.contains(name) {
                names.push(name.clone());
            }
        }
        let engine_main = Str::from_static("engine/main");
        if !names.contains(&engine_main) {
            names.push(engine_main);
        }
        if !self.file_branch.is_empty() && !names.contains(&self.file_branch) {
            names.push(self.file_branch.clone());
        }
        names
    }

    /// Returns the preferred default branch name for the active workspace, preferring a matching `project/<id>` head
    /// when present and otherwise falling back to `engine/deployed`, `engine/main`, or the first known branch.
    #[must_use]
    pub fn active_project_default_branch(&self) -> Option<Str> {
        if let Some(project) = self.active_stage_id().project() {
            let canonical = HeadRef::Project(project).to_ref_name();
            if self.file_branches.iter().any(|(name, _)| *name == canonical) {
                return Some(canonical);
            }
        }
        self.file_branches
            .iter()
            .find(|(name, _)| name.as_str() == "engine/deployed")
            .or_else(|| self.file_branches.iter().find(|(name, _)| name.as_str() == "engine/main"))
            .or_else(|| self.file_branches.first())
            .map(|(name, _)| name.clone())
            .or_else(|| Some(Str::from_static("engine/main")))
    }

    /// Applies a `BranchView` snapshot, exposing all branches in `Files` from every project.
    pub fn on_branches_loaded(&mut self, snapshot: &BranchSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.file_branches = snapshot.heads.iter().map(|head| (Str::copy_str(head.head.as_str()), head.tree)).collect();
        let active_project_head = self.active_stage_id().project().and_then(|project| {
            let canonical = HeadRef::Project(project).to_ref_name();
            snapshot.heads.iter().find(|item| item.head.as_str() == canonical.as_str())
        });
        let head = snapshot
            .heads
            .iter()
            .find(|item| !self.file_branch.is_empty() && item.head.as_str() == self.file_branch.as_str())
            .or(active_project_head)
            .or_else(|| snapshot.get(DEPLOYED_SOURCE.symbol()))
            .or_else(|| snapshot.get(MAIN_SOURCE.symbol()))
            .or_else(|| snapshot.heads.first());
        let Some(head) = head else {
            self.file_status = Str::from_static("No source branches found");
            return Ok(());
        };
        self.file_branch = Str::copy_str(head.head.as_str());
        self.file_dir_stack.clear();
        self.request_branch_index(head.tree, turn)?;
        self.request_branch_links(turn)?;
        self.request_tree_artifact(Str::from_static("root"), head.tree, true, turn)?;
        if self.files_panel_mode == FilesPanelMode::Search && !self.project_search_query.as_str().trim().is_empty() {
            self.request_project_search(turn)?;
        }
        if let Some((branch, path)) = self.drawer_cache.pending_open_file.take() {
            self.open_file_on_branch(branch, path, None, turn)?;
        }
        Ok(())
    }

    /// Preserves `prev_stage`'s multi-file tab set and restores `target`'s open file tabs while keeping all workspace
    /// branches accessible in `Files`.
    pub fn sync_files_for_stage_switch(
        &mut self,
        prev_stage: StageId,
        target: StageId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let Some(tab) = self.drawer_cache.project_open_files.active_tab_mut(prev_stage) {
            tab.markdown_rendered = self.file_markdown_rendered;
        }

        self.file_search_query = Str::empty();
        self.project_search_query = Str::empty();
        self.files_panel_mode = FilesPanelMode::Tree;
        self.drawer_cache.file_search_active_match = 0;
        self.drawer_cache.project_search.clear_results();

        self.file_dir_stack.clear();
        self.file_entries.clear();
        self.file_branch_index.clear();
        self.drawer_cache.file_tree.clear();
        self.file_index_root = FileIndexRoot::Idle;
        self.drawer_cache.file_branch_links.clear();
        self.drawer_cache.file_diff.file_diff_vs_main = false;
        self.drawer_cache.file_diff.file_branch_diff = None;
        self.drawer_cache.file_diff.file_diff_status = Str::empty();

        self.sync_active_file_tab_projection();

        let preferred_head = target
            .project()
            .and_then(|project| {
                let canonical = HeadRef::Project(project).to_ref_name();
                self.file_branches.iter().find(|(b, _)| *b == canonical).cloned()
            })
            .or_else(|| {
                if target.is_void() || self.file_branch.is_empty() {
                    None
                } else {
                    self.file_branches.iter().find(|(b, _)| *b == self.file_branch).cloned()
                }
            })
            .or_else(|| self.file_branches.iter().find(|(name, _)| name.as_str() == "engine/deployed").cloned())
            .or_else(|| self.file_branches.iter().find(|(name, _)| name.as_str() == "engine/main").cloned())
            .or_else(|| self.file_branches.first().cloned());

        if let Some((name, tree)) = preferred_head {
            self.file_branch = name;
            if !self.is_sandbox() {
                self.request_branch_index(tree, turn)?;
                self.request_branch_links(turn)?;
                self.request_tree_artifact(Str::from_static("root"), tree, true, turn)?;
            }
        } else {
            self.file_branch = Str::from_static("engine/main");
            self.file_status = Str::from_static("Ready");
        }

        Ok(())
    }
}

/// Whether `name` is a candidate for binary framed / `Envelope` kind inspection (skips common plain-text source files).
fn is_binary_kind_candidate(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    if base.starts_with('.') {
        return false;
    }
    let Some((_, ext)) = base.rsplit_once('.') else {
        return true;
    };
    !matches!(
        ext.to_ascii_lowercase().as_str(),
        "rs" | "toml"
            | "md"
            | "markdown"
            | "txt"
            | "json"
            | "yaml"
            | "yml"
            | "wgsl"
            | "glsl"
            | "html"
            | "css"
            | "js"
            | "ts"
            | "tsx"
            | "jsx"
            | "py"
            | "sh"
            | "lock"
            | "svg"
            | "xml"
            | "csv"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
    )
}

impl Desk {
    /// Schedules bounded `Journal::ReadArtifact` probes for uncached candidate binary files in `entries`.
    fn probe_binary_kind_entries(&mut self, entries: &[FileEntry], turn: &mut Turn<'_, Self>) {
        if self.is_sandbox() {
            return;
        }
        for entry in entries {
            if entry.is_dir || !is_binary_kind_candidate(entry.name.as_str()) {
                continue;
            }
            let Some(blob) = entry.blob else {
                continue;
            };
            let digest = blob.digest();
            if self.drawer_cache.file_tree.has_blob_probe(digest) {
                continue;
            }
            if self.drawer_cache.file_tree.blob_probe_count() >= MAX_PROBED_BINARY_BLOBS {
                break;
            }
            self.drawer_cache.file_tree.mark_blob_probe_pending(digest);
            let _ = turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &DeskArtifactRead::PeekKind { digest });
        }
    }
}

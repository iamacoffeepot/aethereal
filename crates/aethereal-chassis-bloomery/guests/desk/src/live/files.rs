//! Drawer File Viewer Merkle tree loading, file blob reads, and recursive branch indexing for [`Desk`].

use super::{DeskArtifactRead, DeskQuery, DeskToolCall};
use crate::desk_state::{FileIndexRoot, OpenFile, ProjectOpenFileEntry};
use crate::{Desk, FileEntry, StageLens};
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_journal::{ArtifactRead, Blob, Journal, ReadArtifact, Ref};
use aethereal_bloomery_reactor::{QueryView, Reactors, View};
use aethereal_bloomery_stage::{HeadRef, StageAgentScope, StageId};
use aethereal_bloomery_tree::{LinkTarget, Node, Tree};
use aethereal_bloomery_views::{
    BranchLinks, BranchQuery, BranchSnapshot, BranchView, DEPLOYED_SOURCE, LinkBranch, ListLinks, MAIN_SOURCE, SyncLink,
};
use aethereal_data::{Budget, Str, from_bytes, text};
use aethereal_tools::{CallTool, Called, Caller, ToolSpec as _, Tools};
use core::str;

impl Desk {
    /// Queries [`BranchView`] to load the root workspace tree into the Drawer File Viewer.
    pub fn request_file_browser_root(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.file_status = Str::from_static("Loading workspace tree…");
        if let Some(query) = Self::put_encoded(&BranchQuery::All, turn) {
            turn.to(path::<Reactors>(())).ask(&QueryView { view: BranchView::NAME, query }, &DeskQuery::Branches)?;
        }
        Ok(())
    }

    /// Starts a bounded recursive Merkle walk of `branch_root` so branch-wide file search resolves nested paths.
    pub fn request_branch_index(&mut self, branch_root: Ref<Tree>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.file_branch_index.clear();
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

    /// Reads one file [`Blob`] artifact from `Journal` for the Drawer File Viewer.
    pub fn request_file_artifact(
        &mut self,
        file_path: Str,
        blob: Ref<Blob>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let short_name = file_path.rsplit_once('/').map_or(file_path.as_str(), |(_, name)| name);
        self.file_status = text!("Opening {short_name}…");
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: blob.digest() }, &DeskArtifactRead::File { path: file_path })?;
        Ok(())
    }

    /// Handles `Journal::ReadArtifact` responses for the Drawer File Viewer.
    pub fn on_artifact_read(
        &mut self,
        answered: Answered<ArtifactRead>,
        reading: DeskArtifactRead,
        turn: &mut Turn<'_, Self>,
    ) {
        let Answered::Yes(ArtifactRead::Found { payload, .. }) = answered else {
            if let DeskArtifactRead::ReviewImage { digest } = reading {
                self.on_review_image_blob_failed(digest);
            } else {
                self.file_status = Str::from_static("Artifact unavailable");
            }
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
                let mut dirs = Vec::new();
                let mut files = Vec::new();
                for (name, node) in dir.entries {
                    let name_str = Str::copy_str(name.as_str());
                    match node {
                        Node::Directory(sub) => dirs.push((name_str, sub)),
                        Node::File(blob) | Node::Executable(blob) => files.push((name_str, blob)),
                        Node::Link(link) => match link.target {
                            LinkTarget::Tree(sub) => dirs.push((name_str, sub)),
                            LinkTarget::Blob(blob) => files.push((name_str, blob)),
                        },
                        Node::Symlink(_) => {}
                    }
                }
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
                self.file_status = text!("{} items", entries.len());
                self.file_entries = entries;
            }
            DeskArtifactRead::IndexTree { branch_root, prefix } => {
                if let Ok(dir) = from_bytes::<Tree>(bytes, &mut Budget::new(1 << 21)) {
                    self.index_branch_tree_artifact(branch_root, &prefix, dir, turn);
                }
            }
            DeskArtifactRead::File { path: file_path } => {
                let Ok(blob) = from_bytes::<Blob>(bytes, &mut Budget::new(1 << 22)) else {
                    self.file_status = Str::from_static("Could not decode file blob");
                    return;
                };
                if let Ok(text_body) = str::from_utf8(&blob.0) {
                    let max_lines = 400_usize;
                    let total_lines = text_body.lines().count();
                    let mut lines: Vec<Str> = text_body.lines().take(max_lines).map(Str::copy_str).collect();
                    if total_lines > max_lines {
                        lines.push(text!("… ({} more lines truncated)", total_lines - max_lines));
                    }
                    self.file_open = OpenFile::Open(file_path);
                    self.file_open_lines = lines;
                    self.save_active_project_open_file();
                    self.refresh_file_view_cache();
                    self.file_status = text!("{total_lines} lines · {} B", blob.0.len());
                } else {
                    self.file_open = OpenFile::Open(file_path);
                    self.file_open_lines = vec![text!("<binary file · {} bytes>", blob.0.len())];
                    self.save_active_project_open_file();
                    self.refresh_file_view_cache();
                    self.file_status = text!("Binary · {} B", blob.0.len());
                }
                let _ = self.set_active_lens(StageLens::File, turn);
                let _ = self.sync_stage_rect(turn);
            }
            DeskArtifactRead::ReviewImage { digest } => {
                self.on_review_image_blob_loaded(digest, bytes);
            }
        }
    }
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

const MAX_INDEXED_FILES: usize = 8192;
const MAX_INDEXED_DIRS: u32 = 2048;
const INDEX_BIT: u64 = 1_u64 << 63;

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
    /// Saves the active project's open file tab state so switching projects restores it cleanly.
    pub fn save_active_project_open_file(&mut self) {
        let project = self.active_stage_id();
        match &self.file_open {
            OpenFile::Open(path) => {
                self.drawer_cache.project_open_files.save(ProjectOpenFileEntry {
                    project,
                    path: path.clone(),
                    branch: self.file_branch.clone(),
                    lines: self.file_open_lines.clone(),
                    markdown_rendered: self.file_markdown_rendered,
                });
            }
            OpenFile::Closed => {
                self.drawer_cache.project_open_files.clear_for_project(project);
            }
        }
    }

    /// Returns branch names scoped strictly to `stage` (`Void` owns host `engine/*` branches; user projects own only
    /// their `project/<id>` branch plus agent, patch, and swarm branches belonging to that project).
    #[must_use]
    pub fn scoped_branch_names_for_stage(&self, stage: StageId) -> Vec<Str> {
        let mut names: Vec<Str> = Vec::new();
        if stage.is_void() {
            for (name, _) in &self.file_branches {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
            let engine_main = Str::from_static("engine/main");
            if !names.contains(&engine_main) {
                names.push(engine_main);
            }
            for run in &self.stage_hub.swarm.runs {
                if !run.stage.is_void() {
                    continue;
                }
                for st in &run.stages {
                    if let Some(branch) = &st.branch {
                        let ref_name = branch.to_ref_name();
                        if !names.contains(&ref_name) {
                            names.push(ref_name);
                        }
                    }
                }
                for node in &run.nodes {
                    if let Some(branch) = &node.branch {
                        let ref_name = branch.to_ref_name();
                        if !names.contains(&ref_name) {
                            names.push(ref_name);
                        }
                    }
                }
            }
            if !self.file_branch.is_empty() && !names.contains(&self.file_branch) {
                names.push(self.file_branch.clone());
            }
            return names;
        }

        let Some(project) = stage.project() else {
            return names;
        };

        let mut allowed: Vec<Str> = vec![HeadRef::Project(project).to_ref_name()];
        for agent in &self.stage_hub.agents {
            if agent.scope == StageAgentScope::Project(project) {
                let agent_ref = HeadRef::DeskAgent(agent.id).to_ref_name();
                if !allowed.contains(&agent_ref) {
                    allowed.push(agent_ref);
                }
            }
        }
        for patch in &self.stage_hub.patches {
            if patch.stage == stage {
                let patch_ref = patch.branch.to_ref_name();
                if !allowed.contains(&patch_ref) {
                    allowed.push(patch_ref);
                }
            }
        }
        for run in &self.stage_hub.swarm.runs {
            if run.stage != stage {
                continue;
            }
            for st in &run.stages {
                if let Some(branch) = &st.branch {
                    let ref_name = branch.to_ref_name();
                    if !allowed.contains(&ref_name) {
                        allowed.push(ref_name);
                    }
                }
            }
            for node in &run.nodes {
                if let Some(branch) = &node.branch {
                    let ref_name = branch.to_ref_name();
                    if !allowed.contains(&ref_name) {
                        allowed.push(ref_name);
                    }
                }
            }
        }

        for (branch_name, _) in &self.file_branches {
            if allowed.contains(branch_name) && !names.contains(branch_name) {
                names.push(branch_name.clone());
            }
        }

        names
    }

    /// Returns the default branch name for the active project when one exists in the workspace snapshot.
    #[must_use]
    pub fn active_project_default_branch(&self) -> Option<Str> {
        let stage = self.active_stage_id();
        if stage.is_void() {
            return Some(Str::from_static("engine/main"));
        }
        let scoped = self.scoped_branch_names_for_stage(stage);
        let project = stage.project()?;
        let canonical = HeadRef::Project(project).to_ref_name();
        if scoped.contains(&canonical) {
            return Some(canonical);
        }
        scoped.into_iter().next()
    }

    /// Applies a `BranchView` snapshot while strictly scoping visible branches and trees to the active project.
    pub fn on_branches_loaded(&mut self, snapshot: &BranchSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.file_branches = snapshot.heads.iter().map(|head| (Str::copy_str(head.head.as_str()), head.tree)).collect();
        let active = self.active_stage_id();
        if active.is_void() {
            let head = snapshot
                .heads
                .iter()
                .find(|item| item.head.as_str() == self.file_branch.as_str())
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
            return self.request_tree_artifact(Str::from_static("root"), head.tree, true, turn);
        }

        let scoped = self.scoped_branch_names_for_stage(active);
        let preferred = if !self.file_branch.is_empty() && scoped.contains(&self.file_branch) {
            Some(self.file_branch.clone())
        } else {
            self.active_project_default_branch()
        };
        let head =
            preferred.as_ref().and_then(|name| snapshot.heads.iter().find(|item| item.head.as_str() == name.as_str()));
        let Some(head) = head else {
            self.file_branch = Str::empty();
            self.file_dir_stack.clear();
            self.file_entries.clear();
            self.file_branch_index.clear();
            self.file_index_root = FileIndexRoot::Idle;
            self.drawer_cache.file_branch_links.clear();
            self.file_status = Str::from_static("No files yet");
            return Ok(());
        };
        self.file_branch = Str::copy_str(head.head.as_str());
        self.file_dir_stack.clear();
        self.request_branch_index(head.tree, turn)?;
        self.request_branch_links(turn)?;
        self.request_tree_artifact(Str::from_static("root"), head.tree, true, turn)
    }

    /// Saves `prev_stage`'s open file tab, restores `target`'s open file tab, and scopes the Files browser to `target`.
    pub fn sync_files_for_stage_switch(
        &mut self,
        prev_stage: StageId,
        target: StageId,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match &self.file_open {
            OpenFile::Open(path) => {
                self.drawer_cache.project_open_files.save(ProjectOpenFileEntry {
                    project: prev_stage,
                    path: path.clone(),
                    branch: self.file_branch.clone(),
                    lines: self.file_open_lines.clone(),
                    markdown_rendered: self.file_markdown_rendered,
                });
            }
            OpenFile::Closed => {
                self.drawer_cache.project_open_files.clear_for_project(prev_stage);
            }
        }

        if let Some(saved) = self.drawer_cache.project_open_files.get_for_project(target).cloned() {
            self.file_open = OpenFile::Open(saved.path);
            self.file_open_lines = saved.lines;
            self.file_markdown_rendered = saved.markdown_rendered;
        } else {
            self.file_open.close();
            self.file_open_lines.clear();
        }
        self.file_search_query = Str::empty();
        self.drawer_cache.file_search_active_match = 0;
        self.refresh_file_view_cache();

        self.file_dir_stack.clear();
        self.file_entries.clear();
        self.file_branch_index.clear();
        self.file_index_root = FileIndexRoot::Idle;
        self.drawer_cache.file_branch_links.clear();
        self.drawer_cache.swarm.file_diff_vs_main = false;
        self.drawer_cache.swarm.file_branch_diff = None;
        self.drawer_cache.swarm.file_diff_status = Str::empty();

        if target.is_void() {
            let void_head = self
                .file_branches
                .iter()
                .find(|(name, _)| name.as_str() == "engine/deployed")
                .or_else(|| self.file_branches.iter().find(|(name, _)| name.as_str() == "engine/main"))
                .or_else(|| self.file_branches.first())
                .cloned();
            if let Some((name, tree)) = void_head {
                self.file_branch = name;
                if !self.is_sandbox() {
                    self.request_branch_index(tree, turn)?;
                    self.request_branch_links(turn)?;
                    self.request_tree_artifact(Str::from_static("root"), tree, true, turn)?;
                }
            } else {
                self.file_branch = Str::from_static("engine/deployed");
                self.file_status = Str::from_static("Ready");
            }
            return Ok(());
        }

        let target_branch = self.active_project_default_branch();
        let matched =
            target_branch.as_ref().and_then(|name| self.file_branches.iter().find(|(b, _)| b == name).cloned());
        if let Some((name, tree)) = matched {
            self.file_branch = name;
            if !self.is_sandbox() {
                self.request_branch_index(tree, turn)?;
                self.request_branch_links(turn)?;
                self.request_tree_artifact(Str::from_static("root"), tree, true, turn)?;
            }
        } else {
            self.file_branch = Str::empty();
            self.file_status = Str::from_static("No files yet");
        }

        Ok(())
    }
}

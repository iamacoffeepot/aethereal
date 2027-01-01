//! Read-only `Files` panel `Diff vs. main` branch diff state and handlers for [`Desk`].

use crate::Desk;
use crate::items::{FileLineItem, format_search_file_path};
use crate::live::DeskToolCall;
use aethereal_actor::{Answered, Fault, Turn, path};
use aethereal_bloomery_desk_ui::review::PlacedDiffReader;
use aethereal_bloomery_desk_ui::styles::{SabiTone, WorkbenchTheme, diff_ink};
use aethereal_bloomery_stage::{BranchDiff, BranchDiffFile, BranchDiffStatus, DiffBranch};
use aethereal_data::{Budget, Str, from_bytes, text};
use aethereal_render::text::Run;
use aethereal_tools::{CallTool, Called, Caller, ToolSpec as _, Tools};

/// Ephemeral Files `Diff vs. main` state held inside `DrawerViewCache`.
#[derive(Debug, Default)]
pub struct FileDiffState {
    pub file_diff_vs_main: bool,
    pub file_branch_diff: Option<BranchDiff>,
    pub file_diff_status: Str,
}

/// One changed file row rendered inside `FilesPane` when `Diff vs. main` is toggled on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiffEntryItem {
    pub key: u64,
    pub path: Str,
    pub badge: Str,
    pub tone: SabiTone,
    pub stats_label: Str,
}

#[aethereal_ui::events]
impl Desk {
    /// Opens one changed file from the read-only `Files` `Changed` list as an instanced diff tab in `FileStage`.
    pub fn open_file_diff_entry(&mut self, turn: &mut Turn<'_, Self>, key: u64) -> Result<(), Fault> {
        let index = usize::try_from(key).unwrap_or(usize::MAX);
        let found = self.drawer_cache.file_diff.file_branch_diff.as_ref().and_then(|diff| {
            diff.files.get(index).map(|file| (file.path.clone(), diff.base.clone(), shown_diff_lines(file)))
        });
        let Some((path, base, lines)) = found else {
            return Ok(());
        };
        let branch = self.file_branch.clone();
        self.open_file_tab_with_lines(branch, path, lines, None, crate::OpenFileDiffMode::DiffVs { base }, turn)
    }
}

impl Desk {
    /// Whether `Diff vs. main` is actionable for the currently selected `Files` branch (disabled on `engine/main`).
    #[must_use]
    pub fn file_can_diff_vs_main(&self) -> bool {
        !self.file_branch.is_empty() && self.file_branch.as_str() != "engine/main"
    }

    /// Whether `Files` is currently displaying the read-only `Changed` view against `engine/main`.
    #[must_use]
    pub fn file_diff_vs_main_active(&self) -> bool {
        self.files_panel_mode == crate::FilesPanelMode::Changed && self.file_can_diff_vs_main()
    }

    /// Changed files returned by read-only `diff_branch` against `engine/main`.
    #[must_use]
    pub fn file_diff_entries(&self) -> Vec<FileDiffEntryItem> {
        let Some(diff) = &self.drawer_cache.file_diff.file_branch_diff else {
            return Vec::new();
        };
        diff.files
            .iter()
            .enumerate()
            .map(|(idx, file)| {
                let tone = match file.status {
                    BranchDiffStatus::Added => SabiTone::Clean,
                    BranchDiffStatus::Modified | BranchDiffStatus::TypeChanged => SabiTone::Warn,
                    BranchDiffStatus::Removed => SabiTone::Danger,
                };
                FileDiffEntryItem {
                    key: u64::try_from(idx).unwrap_or(0),
                    path: format_search_file_path(file.path.as_str()),
                    badge: Str::from_static(file.status.badge()),
                    tone,
                    stats_label: text!("+{} -{}", file.added_lines, file.removed_lines),
                }
            })
            .collect()
    }

    /// Summary heading for the read-only `Diff vs. main` section in `FilesPane`.
    #[must_use]
    pub fn file_diff_summary_label(&self) -> Str {
        if let Some(diff) = &self.drawer_cache.file_diff.file_branch_diff {
            return branch_diff_summary(diff);
        }
        if self.drawer_cache.file_diff.file_diff_status.is_empty() {
            return text!("DIFF VS. engine/main · {}", self.file_branch.as_str());
        }
        self.drawer_cache.file_diff.file_diff_status.clone()
    }

    /// Calls read-only `diff_branch` on `SourceTools` for `self.file_branch` vs `engine/main`.
    pub fn request_branch_diff(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.is_sandbox() {
            self.drawer_cache.file_diff.file_diff_status =
                text!("Read-only diff for {} vs. engine/main", self.file_branch.as_str());
            return Ok(());
        }
        self.drawer_cache.file_diff.file_diff_status = text!("Diffing {} vs. engine/main…", self.file_branch.as_str());
        let request = DiffBranch {
            branch: self.file_branch.clone(),
            base: Some(Str::from_static("engine/main")),
            ..DiffBranch::default()
        };
        let Some(input) = Self::put_encoded(&request, turn) else {
            return Ok(());
        };
        let call = CallTool {
            tool: Str::from_static(DiffBranch::NAME),
            revision: self.link.tools_revision(),
            input,
            caller: Caller::Owner,
        };
        turn.to(path::<Tools>(())).ask(&call, &DeskToolCall::DiffBranch)?;
        Ok(())
    }

    /// Stores the read-only `diff_branch` response into `DrawerViewCache`.
    pub fn on_branch_diff_loaded(&mut self, answered: Answered<Called>, turn: &mut Turn<'_, Self>) {
        match answered {
            Answered::Yes(Called::Output(bytes)) => {
                let raw = turn.read(&bytes);
                if let Ok(diff) = from_bytes::<BranchDiff>(raw, &mut Budget::new(4 << 20)) {
                    if diff.branch == self.file_branch {
                        self.drawer_cache.file_diff.file_branch_diff = Some(diff);
                        self.drawer_cache.file_diff.file_diff_status = Str::empty();
                    }
                }
            }
            Answered::Yes(Called::Refused(why)) => {
                self.drawer_cache.file_diff.file_branch_diff = None;
                self.drawer_cache.file_diff.file_diff_status = why;
            }
            _ => {}
        }
    }
}

/// The heading over the files of `diff`, which says how many of the changed ones are listed when not all are.
fn branch_diff_summary(diff: &BranchDiff) -> Str {
    let BranchDiff { base, files, changed, omitted, listed_added, listed_removed, .. } = diff;
    let listed = files.len();
    if *omitted > 0 {
        return text!(
            "DIFF VS. {base} · first {listed} of {changed} files (+{listed_added} -{listed_removed} in those)"
        );
    }

    text!("DIFF VS. {base} · {listed} files (+{listed_added} -{listed_removed})")
}

/// The lines a diff tab shows of `file`, the last of them saying how many were left out when any were.
fn shown_diff_lines(file: &BranchDiffFile) -> Vec<Str> {
    let mut lines = file.diff_lines.clone();
    if file.omitted_lines > 0 {
        lines.push(text!("… {} more diff lines not shown", file.omitted_lines));
    }

    lines
}

/// The rows a diff tab shows of `lines`, each numbered by the line of the file it is, as the change leaves it or, for one
/// it removes, as it was.
pub fn diff_line_items(lines: &[Str], theme: WorkbenchTheme) -> Vec<FileLineItem> {
    let mut reader = PlacedDiffReader::default();

    lines
        .iter()
        .zip(1..)
        .map(|(line, number)| {
            let (read, place) = reader.read(line.as_str());
            let diff = read.kind();
            FileLineItem {
                number,
                source_line: place.standing(),
                diff,
                gutter: place.shown().map_or_else(Str::empty, |line| text!("{line:>3}")),
                text: line.clone(),
                runs: vec![Run::new(line.clone(), diff_ink(theme, diff))],
                matched: false,
                active_match: false,
            }
        })
        .collect()
}

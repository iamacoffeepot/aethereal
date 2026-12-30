//! `EditFile`: a tree with one file written, changed, moved, or removed.

use super::fetched::Fetched;
use super::lines::{apply_batch, count_lines, replace_lines};
use super::{byte_count, fault, file_contents, present, text_of};
use crate::store::reference_of;
use crate::{MemoryError, Node, Tree, TreeError, TreePath, find_enclosing_link, lookup, remove, write};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramMode, ProgramName, Pure};
use aethereal_data::{Plain, Str, text};
use alloc::string::String;
use alloc::vec::Vec;

/// The file [`EditFile`] edits, and how.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.edit_file_input")]
pub struct EditFileInput {
    /// The tree the file is in.
    pub tree: Ref<Tree>,
    /// Where the file is, from the tree's root.
    pub path: TreePath,
    /// What is done to it.
    pub edit: FileEdit,
}

/// One in-file text transformation used inside [`FileEdit::Batch`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.text_edit")]
pub enum TextEdit {
    /// Replaces text the file holds.
    Replace {
        /// The text replaced: found once in the file, or at least once when every occurrence is replaced.
        old: Str,
        /// The text put in its place.
        new: Str,
        /// Whether every occurrence of `old` is replaced, or its only one.
        replace_all: bool,
    },
    /// Replaces 1-indexed inclusive lines `start_line..=end_line` with `content` (or inserts before `start_line` when
    /// `end_line + 1 == start_line`; empty `content` deletes the line range).
    ReplaceLines {
        /// First 1-indexed line to replace (or insertion point when `end_line + 1 == start_line`).
        start_line: u32,
        /// Last 1-indexed line to replace, inclusive (`start_line - 1` to insert without replacing).
        end_line: u32,
        /// Replacement text (lines without `"{line} | "` prefixes).
        content: Str,
    },
}

/// What [`EditFile`] does to a file.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum FileEdit {
    /// Writes the file whole, making it, and each directory its path names, where the tree has none.
    Write {
        /// The file's text.
        content: Str,
    },
    /// Replaces text the file holds.
    Replace {
        /// The text replaced: found once in the file, or at least once when every occurrence is replaced.
        old: Str,
        /// The text put in its place.
        new: Str,
        /// Whether every occurrence of `old` is replaced, or its only one.
        replace_all: bool,
    },
    /// Replaces 1-indexed inclusive lines `start_line..=end_line` with `content` (or inserts before `start_line` when
    /// `end_line + 1 == start_line`; empty `content` deletes the line range).
    ReplaceLines {
        /// First 1-indexed line to replace (or insertion point when `end_line + 1 == start_line`).
        start_line: u32,
        /// Last 1-indexed line to replace, inclusive (`start_line - 1` to insert without replacing).
        end_line: u32,
        /// Replacement text (lines without `"{line} | "` prefixes).
        content: Str,
    },
    /// Applies multiple text edits to the file in one pass: non-overlapping `ReplaceLines` edits are applied against
    /// the original line numbers first, then `Replace` edits in order.
    Batch {
        /// The edits to apply.
        edits: Vec<TextEdit>,
    },
    /// Moves or renames the file or symbolic link to `to` without reading its blob, preserving executable mode and
    /// pruning directories left empty at `path`.
    Move {
        /// Destination path from the tree's root.
        to: TreePath,
    },
    /// Removes the file, and each directory that removal leaves empty, up to the nearest that holds another entry.
    Delete,
}

/// The tree with the file edited.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.edit_file_output")]
pub struct EditFileOutput {
    /// The root of the tree as edited: every subtree off the file's path keeps its reference.
    pub new_tree: Ref<Tree>,
    /// How many bytes the file holds as edited (`0` for `Delete` and zero-read `Move`).
    pub bytes_written: u64,
    /// Total number of lines in the file as edited (`0` for `Delete` and zero-read `Move`).
    pub total_lines: u32,
}

/// Writes, changes, moves, or removes a file of a tree, making the tree it is in (ADR-0068 §6).
///
/// It reads only the directories along the edited path(s), edits through [`write()`] or [`remove`], and stages the new
/// blob (when rewritten) and every directory the edit made new. A rewritten or moved file keeps whether it is
/// executable. A directory at the path, a missing file, invalid line ranges, overlapping batch line edits, text to
/// replace found nowhere or ambiguously without `replace_all`, or walking through a file fail the run, saying which.
#[derive(Debug, Clone, Copy, Default)]
pub struct EditFile;

impl Program for EditFile {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.edit_file");
    const DOC: &'static str = "Edits a file of the tree, by its path from the tree's root: `Write` writes it whole \
                               (making missing directories); `Replace` replaces unique `old` text (or all occurrences \
                               with `replace_all`); `ReplaceLines` replaces 1-indexed inclusive `start_line..=end_line` \
                               (pass `end_line = start_line - 1` to insert before `start_line`, or empty `content` to \
                               delete lines); `Batch` applies multiple `ReplaceLines`/`Replace` edits in one call \
                               (non-overlapping `ReplaceLines` use original line numbers); `Move` renames a file or \
                               symlink to `to` without reading its contents; `Delete` removes it and prunes empty \
                               directories. Pass `edit` as a JSON object (never a JSON-encoded string), e.g. \
                               `{\"Replace\":{\"old\":\"...\",\"new\":\"...\",\"replace_all\":false}}` or \
                               `{\"Batch\":{\"edits\":[{\"Replace\":{\"old\":\"...\",\"new\":\"...\",\"replace_all\":false}}]}}`, \
                               or the bare string `\"Delete\"`.";

    type Mode = Pure;
    type Input = EditFileInput;
    type Result = EditFileOutput;

    async fn run(&self, input: &EditFileInput, env: &mut Env) -> Result<EditFileOutput, FaultError> {
        edit_file_in(env, input).await
    }
}

/// Applies one [`EditFileInput`] against any [`ProgramMode`] environment so composite programs (such as
/// cadence-steered edits) reuse the exact same tree mutation logic without duplicating file-edit semantics.
///
/// # Errors
///
/// As [`EditFile`].
pub async fn edit_file_in<M: ProgramMode>(
    env: &mut Env<M>,
    input: &EditFileInput,
) -> Result<EditFileOutput, FaultError> {
    let path = &input.path;
    let mut fetched = Fetched::new();
    fetched.fetch_path(env, input.tree, path.parent().as_ref()).await?;
    if let Some((link_path, link)) = find_enclosing_link(&fetched, input.tree, path).map_err(fault)? {
        let error = TreeError::<MemoryError>::read_only_link(path.clone(), link_path, link.head);
        return Err(fault(error));
    }
    let existing = lookup(&fetched, input.tree, path).map_err(fault)?;

    let (new_tree, bytes_written, total_lines) = match &input.edit {
        FileEdit::Write { content } => {
            if let Some(node) = &existing {
                file_contents(path, node)?;
            }
            let lines = count_lines(content);
            let blob = Blob(content.as_bytes().to_vec());
            let new_tree = put(env, &mut fetched, input.tree, path, existing.as_ref(), &blob)?;
            (new_tree, byte_count(content.len()), lines)
        }
        FileEdit::Replace { old, new, replace_all } => {
            let node = present(path, existing)?;
            let text = text_of(path, env.read(file_contents(path, &node)?).await?)?;
            let updated = replaced(path, &text, old, new, *replace_all)?;
            let lines = count_lines(&updated);
            let blob = Blob(updated.into_bytes());
            let new_tree = put(env, &mut fetched, input.tree, path, Some(&node), &blob)?;
            (new_tree, byte_count(blob.0.len()), lines)
        }
        FileEdit::ReplaceLines { start_line, end_line, content } => {
            let node = present(path, existing)?;
            let text = text_of(path, env.read(file_contents(path, &node)?).await?)?;
            let updated = replace_lines(path, &text, *start_line, *end_line, content)?;
            let lines = count_lines(&updated);
            let blob = Blob(updated.into_bytes());
            let new_tree = put(env, &mut fetched, input.tree, path, Some(&node), &blob)?;
            (new_tree, byte_count(blob.0.len()), lines)
        }
        FileEdit::Batch { edits } => {
            let node = present(path, existing)?;
            let text = text_of(path, env.read(file_contents(path, &node)?).await?)?;
            let updated = apply_batch(path, &text, edits)?;
            let lines = count_lines(&updated);
            let blob = Blob(updated.into_bytes());
            let new_tree = put(env, &mut fetched, input.tree, path, Some(&node), &blob)?;
            (new_tree, byte_count(blob.0.len()), lines)
        }
        FileEdit::Move { to } => {
            let node = present(path, existing)?;
            if let Node::Directory(_) = node {
                return Err(fault(format_args!("{path} is a directory")));
            }
            if to == path {
                return Ok(EditFileOutput { new_tree: input.tree, bytes_written: 0, total_lines: 0 });
            }
            fetched.fetch_path(env, input.tree, to.parent().as_ref()).await?;
            if let Some((link_path, link)) = find_enclosing_link(&fetched, input.tree, to).map_err(fault)? {
                let error = TreeError::<MemoryError>::read_only_link(to.clone(), link_path, link.head);
                return Err(fault(error));
            }
            if let Some(Node::Directory(_)) = lookup(&fetched, input.tree, to).map_err(fault)? {
                return Err(fault(format_args!("{to} is a directory")));
            }
            let moved = write(&mut fetched, input.tree, to, node).map_err(fault)?;
            let pruned = remove(&mut fetched, moved, path).map_err(fault)?.root;
            (pruned, 0, 0)
        }
        FileEdit::Delete => {
            if let Node::Directory(_) = present(path, existing)? {
                return Err(fault(format_args!("{path} is a directory")));
            }
            (remove(&mut fetched, input.tree, path).map_err(fault)?.root, 0, 0)
        }
    };
    fetched.stage_written(env, new_tree)?;

    Ok(EditFileOutput { new_tree, bytes_written, total_lines })
}

/// Walks upward from `path` in `tree` and returns the nearest ancestor directory containing a `Cargo.toml` file.
///
/// Returns `Ok(None)` when `path` is outside any crate manifest or when the enclosing manifest sits at the tree root.
///
/// # Errors
///
/// When reading a directory along `path` fails.
pub async fn find_enclosing_crate_dir<M: ProgramMode>(
    env: &mut Env<M>,
    tree: Ref<Tree>,
    path: &TreePath,
) -> Result<Option<Str>, FaultError> {
    let mut fetched = Fetched::new();
    let mut cursor = path.parent();
    while let Some(dir) = cursor {
        fetched.fetch_path(env, tree, Some(&dir)).await?;
        let manifest = TreePath::from_text(text!("{}/Cargo.toml", dir.as_str())).map_err(fault)?;
        if let Some(Node::File(_) | Node::Executable(_)) = lookup(&fetched, tree, &manifest).map_err(fault)? {
            return Ok(Some(Str::copy_str(dir.as_str())));
        }
        cursor = dir.parent();
    }

    Ok(None)
}

/// The root of `tree` with a file of `blob` at `path`, executable when `existing` is, read and written through
/// `fetched`: the blob is staged when the tree changed, for it to cite.
fn put<M: ProgramMode>(
    env: &mut Env<M>,
    fetched: &mut Fetched,
    tree: Ref<Tree>,
    path: &TreePath,
    existing: Option<&Node>,
    blob: &Blob,
) -> Result<Ref<Tree>, FaultError> {
    let reference = reference_of(blob).map_err(fault)?;
    let root = write(fetched, tree, path, keeping_mode(existing, reference)).map_err(fault)?;

    // An edit that leaves the file as it was makes no tree new, and the blob, which the journal holds already, would
    // be staged with nothing to cite it: a run's every staged artifact is reached from its result.
    if root != tree {
        env.stage(blob)?;
    }

    Ok(root)
}

/// The file holding `blob`, executable when `existing` is.
const fn keeping_mode(existing: Option<&Node>, blob: Ref<Blob>) -> Node {
    match existing {
        Some(Node::Executable(_)) => Node::Executable(blob),
        _ => Node::File(blob),
    }
}

/// `text`, the file at `path`'s, with `old` replaced by `new`: in its one occurrence, or in each when `replace_all`.
pub(super) fn replaced(
    path: &TreePath,
    text: &str,
    old: &str,
    new: &str,
    replace_all: bool,
) -> Result<String, FaultError> {
    if old.is_empty() {
        return Err(FaultError::new(text!("the text to replace is empty")));
    }

    match text.matches(old).count() {
        0 => Err(fault(format_args!("{path} does not hold the text to replace"))),
        1 => Ok(text.replacen(old, new, 1)),
        _ if replace_all => Ok(text.replace(old, new)),
        found => Err(fault(format_args!(
            "{path} holds the text to replace {found} times: give more of the text around it, or replace them all"
        ))),
    }
}

#[cfg(feature = "vault")]
pub use vault_edit::edit_files_in_vault;

#[cfg(feature = "vault")]
mod vault_edit {
    use super::{FileEdit, apply_batch, fault, file_contents, keeping_mode, present, replace_lines, replaced, text_of};
    use crate::store::reference_of;
    use crate::{
        MemoryError, Node, Tree, TreeError, TreePath, TreeRead, TreeWrite, find_enclosing_link, lookup, remove, write,
    };
    use aethereal_bloomery_journal::{Batch, Blob, Found, Ref, Stored, Vault};
    use aethereal_bloomery_program::FaultError;
    use aethereal_data::{Budget, Digest, Kind, KindId, Plain, Str, from_bytes, text, verify_framed};
    use alloc::collections::btree_map::Entry;
    use alloc::collections::{BTreeMap, BTreeSet};
    use alloc::vec;
    use alloc::vec::Vec;

    const VAULT_DECODE_BUDGET_BYTES: usize = 16 * 1024 * 1024;

    /// Applies one or more `(path, FileEdit)` operations directly against a host [`Vault`], staging every newly
    /// written blob and directory spine into a [`Batch`] in child-before-parent order and returning
    /// `(new_tree, batch, inferred_crate_dir)`.
    pub async fn edit_files_in_vault(
        vault: &dyn Vault,
        root: Ref<Tree>,
        edits: &[(TreePath, FileEdit)],
    ) -> Result<(Ref<Tree>, Batch, Option<Str>), FaultError> {
        let mut overlay = VaultOverlay::new();
        let mut current_tree = root;
        for (path, edit) in edits {
            current_tree = apply_vault_edit(&mut overlay, vault, current_tree, path, edit).await?;
        }

        let inferred_crate_dir = infer_vault_crate_dir(&mut overlay, vault, current_tree, edits).await?;
        let batch = overlay.stage_into_batch(current_tree)?;

        Ok((current_tree, batch, inferred_crate_dir))
    }

    struct VaultOverlay {
        trees: BTreeMap<Ref<Tree>, Tree>,
        blobs: BTreeMap<Ref<Blob>, Blob>,
        written_trees: BTreeSet<Ref<Tree>>,
        written_blobs: BTreeSet<Ref<Blob>>,
    }

    fn decode_vault_entry<T: Kind + Plain>(digest: Digest, found: Found<Stored>) -> Result<T, FaultError> {
        let stored = match found {
            Found::Found(stored) => stored,
            Found::Missing => {
                return Err(FaultError::new(text!("missing artifact {digest} in vault")));
            }
        };
        let payload = verify_framed(&stored.framed, digest, T::KEY, KindId::of::<T>())
            .map_err(|_| FaultError::new(text!("corrupt or mismatched artifact {digest} in vault")))?;

        from_bytes::<T>(payload, &mut Budget::new(VAULT_DECODE_BUDGET_BYTES))
            .map_err(|error| FaultError::new(text!("failed to decode vault artifact {digest}: {error}")))
    }

    impl VaultOverlay {
        const fn new() -> Self {
            Self {
                trees: BTreeMap::new(),
                blobs: BTreeMap::new(),
                written_trees: BTreeSet::new(),
                written_blobs: BTreeSet::new(),
            }
        }

        async fn fetch_tree(&mut self, vault: &dyn Vault, reference: Ref<Tree>) -> Result<(), FaultError> {
            if self.trees.contains_key(&reference) {
                return Ok(());
            }
            let found = vault
                .read_artifact(reference.digest())
                .await
                .map_err(|_| FaultError::new(Str::from_static("failed to read tree from vault")))?;
            let tree: Tree = decode_vault_entry(reference.digest(), found)?;
            self.trees.insert(reference, tree);

            Ok(())
        }

        async fn fetch_blob(&mut self, vault: &dyn Vault, reference: Ref<Blob>) -> Result<Blob, FaultError> {
            if let Some(blob) = self.blobs.get(&reference) {
                return Ok(blob.clone());
            }
            let found = vault
                .read_artifact(reference.digest())
                .await
                .map_err(|_| FaultError::new(Str::from_static("failed to read blob from vault")))?;
            let blob: Blob = decode_vault_entry(reference.digest(), found)?;
            self.blobs.insert(reference, blob.clone());

            Ok(blob)
        }

        async fn fetch_path(
            &mut self,
            vault: &dyn Vault,
            root: Ref<Tree>,
            path: Option<&TreePath>,
        ) -> Result<(), FaultError> {
            let mut names = path.into_iter().flat_map(TreePath::names);
            let mut next = Some(root);
            while let Some(tree) = next {
                self.fetch_tree(vault, tree).await?;
                next = self
                    .trees
                    .get(&tree)
                    .and_then(|fetched| names.next().and_then(|name| fetched.get(&name).and_then(Node::readable_tree)));
            }

            Ok(())
        }

        fn put_blob(
            &mut self,
            tree: Ref<Tree>,
            path: &TreePath,
            existing: Option<&Node>,
            blob: Blob,
        ) -> Result<Ref<Tree>, FaultError> {
            let reference = reference_of(&blob).map_err(fault)?;
            let next = write(self, tree, path, keeping_mode(existing, reference)).map_err(fault)?;
            if next != tree {
                self.blobs.insert(reference, blob);
                self.written_blobs.insert(reference);
            }

            Ok(next)
        }

        fn stage_into_batch(self, root: Ref<Tree>) -> Result<Batch, FaultError> {
            let mut batch = Batch::new();
            if !self.written_trees.contains(&root) {
                return Ok(batch);
            }

            let mut order: Vec<Ref<Tree>> = Vec::new();
            let mut visited: BTreeSet<Ref<Tree>> = BTreeSet::new();
            let mut blobs_to_stage: BTreeSet<Ref<Blob>> = BTreeSet::new();
            let mut stack: Vec<(Ref<Tree>, bool)> = vec![(root, false)];

            while let Some((current, expanded)) = stack.pop() {
                if expanded {
                    order.push(current);
                    continue;
                }
                if !visited.insert(current) {
                    continue;
                }
                stack.push((current, true));
                if let Some(tree) = self.trees.get(&current) {
                    for node in tree.entries.values() {
                        match node {
                            Node::Directory(child) if self.written_trees.contains(child) => {
                                stack.push((*child, false));
                            }
                            Node::File(blob) | Node::Executable(blob) if self.written_blobs.contains(blob) => {
                                blobs_to_stage.insert(*blob);
                            }
                            _ => {}
                        }
                    }
                }
            }

            for blob_ref in blobs_to_stage {
                if let Some(blob) = self.blobs.get(&blob_ref) {
                    batch.stage(blob).map_err(fault)?;
                }
            }
            for tree_ref in order {
                if let Some(tree) = self.trees.get(&tree_ref) {
                    batch.stage(tree).map_err(fault)?;
                }
            }

            Ok(batch)
        }
    }

    impl TreeRead for VaultOverlay {
        type Error = MemoryError;

        fn read_tree(&self, tree: Ref<Tree>) -> Result<Tree, MemoryError> {
            self.trees.get(&tree).cloned().ok_or_else(|| MemoryError::Missing { digest: tree.digest() })
        }
    }

    impl TreeWrite for VaultOverlay {
        fn write_tree(&mut self, tree: &Tree) -> Result<Ref<Tree>, MemoryError> {
            let reference = reference_of(tree)?;
            if let Entry::Vacant(vacant) = self.trees.entry(reference) {
                vacant.insert(tree.clone());
                self.written_trees.insert(reference);
            }

            Ok(reference)
        }
    }

    async fn apply_vault_edit(
        overlay: &mut VaultOverlay,
        vault: &dyn Vault,
        current_tree: Ref<Tree>,
        path: &TreePath,
        edit: &FileEdit,
    ) -> Result<Ref<Tree>, FaultError> {
        overlay.fetch_path(vault, current_tree, path.parent().as_ref()).await?;
        if let Some((link_path, link)) = find_enclosing_link(overlay, current_tree, path).map_err(fault)? {
            let error = TreeError::<MemoryError>::read_only_link(path.clone(), link_path, link.head);
            return Err(fault(error));
        }
        let existing = lookup(overlay, current_tree, path).map_err(fault)?;

        match edit {
            FileEdit::Write { content } => {
                if let Some(node) = &existing {
                    file_contents(path, node)?;
                }
                overlay.put_blob(current_tree, path, existing.as_ref(), Blob(content.as_bytes().to_vec()))
            }
            FileEdit::Replace { old, new, replace_all } => {
                let node = present(path, existing)?;
                let blob = overlay.fetch_blob(vault, file_contents(path, &node)?).await?;
                let text = text_of(path, blob)?;
                let updated = replaced(path, &text, old, new, *replace_all)?;
                overlay.put_blob(current_tree, path, Some(&node), Blob(updated.into_bytes()))
            }
            FileEdit::ReplaceLines { start_line, end_line, content } => {
                let node = present(path, existing)?;
                let blob = overlay.fetch_blob(vault, file_contents(path, &node)?).await?;
                let text = text_of(path, blob)?;
                let updated = replace_lines(path, &text, *start_line, *end_line, content)?;
                overlay.put_blob(current_tree, path, Some(&node), Blob(updated.into_bytes()))
            }
            FileEdit::Batch { edits: sub_edits } => {
                let node = present(path, existing)?;
                let blob = overlay.fetch_blob(vault, file_contents(path, &node)?).await?;
                let text = text_of(path, blob)?;
                let updated = apply_batch(path, &text, sub_edits)?;
                overlay.put_blob(current_tree, path, Some(&node), Blob(updated.into_bytes()))
            }
            FileEdit::Move { to } => apply_vault_move(overlay, vault, current_tree, path, existing, to).await,
            FileEdit::Delete => {
                if let Node::Directory(_) = present(path, existing)? {
                    return Err(fault(format_args!("{path} is a directory")));
                }
                Ok(remove(overlay, current_tree, path).map_err(fault)?.root)
            }
        }
    }

    async fn apply_vault_move(
        overlay: &mut VaultOverlay,
        vault: &dyn Vault,
        current_tree: Ref<Tree>,
        path: &TreePath,
        existing: Option<Node>,
        to: &TreePath,
    ) -> Result<Ref<Tree>, FaultError> {
        let node = present(path, existing)?;
        if let Node::Directory(_) = node {
            return Err(fault(format_args!("{path} is a directory")));
        }
        if to == path {
            return Ok(current_tree);
        }

        overlay.fetch_path(vault, current_tree, to.parent().as_ref()).await?;
        if let Some((link_path, link)) = find_enclosing_link(overlay, current_tree, to).map_err(fault)? {
            let error = TreeError::<MemoryError>::read_only_link(to.clone(), link_path, link.head);
            return Err(fault(error));
        }
        if let Some(Node::Directory(_)) = lookup(overlay, current_tree, to).map_err(fault)? {
            return Err(fault(format_args!("{to} is a directory")));
        }

        let moved = write(overlay, current_tree, to, node).map_err(fault)?;
        Ok(remove(overlay, moved, path).map_err(fault)?.root)
    }

    async fn infer_vault_crate_dir(
        overlay: &mut VaultOverlay,
        vault: &dyn Vault,
        tree: Ref<Tree>,
        edits: &[(TreePath, FileEdit)],
    ) -> Result<Option<Str>, FaultError> {
        for (path, _) in edits {
            let mut cursor = path.parent();
            while let Some(dir) = cursor {
                overlay.fetch_path(vault, tree, Some(&dir)).await?;
                let manifest = TreePath::from_text(text!("{}/Cargo.toml", dir.as_str())).map_err(fault)?;
                if let Some(Node::File(_) | Node::Executable(_)) = lookup(overlay, tree, &manifest).map_err(fault)? {
                    return Ok(Some(Str::copy_str(dir.as_str())));
                }
                cursor = dir.parent();
            }
        }

        Ok(None)
    }
}

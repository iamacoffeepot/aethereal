//! Bundles kept in Bloomery trees, and found across the branches a tree links (ADR-0068).

use crate::bundle::read_manifest;
use crate::{AssetError, AssetKind, AssetManifest, AssetSource, MANIFEST_FILE, RigFamily, encode_manifest};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_tree::{BlobRead, BlobWrite, Name, Node, Tree, TreePath, TreeRead, TreeWrite, lookup, write};
use aethereal_data::{Str, text};
use alloc::collections::btree_map::IntoIter;
use alloc::vec::Vec;
use core::fmt::Display;

/// How many directories deep a search goes. A branch that links one that links it back nests a level deeper each time
/// either is synced, though no tree can hold itself.
const MOST_DEPTH: usize = 64;

/// Where a bundle sits inside a tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum BundleRoot {
    #[default]
    Root,
    Directory(TreePath),
}

impl BundleRoot {
    fn from_option(path: Option<TreePath>) -> Self {
        path.map_or(Self::Root, Self::Directory)
    }

    fn as_path(&self) -> Option<&TreePath> {
        match self {
            Self::Root => None,
            Self::Directory(path) => Some(path),
        }
    }
}

/// The files of a bundle in a tree, read through whatever branches lie on the way to it.
#[derive(Debug)]
pub struct TreeAssetSource<'store, S> {
    store: &'store S,
    root: Ref<Tree>,
    bundle: BundleRoot,
}

impl<'store, S> TreeAssetSource<'store, S> {
    /// The bundle in the directory `bundle` of the tree `root`, or in the root itself for none, as
    /// [`DiscoveredAsset::bundle`] says it.
    #[must_use]
    pub fn new(store: &'store S, root: Ref<Tree>, bundle: Option<TreePath>) -> Self {
        Self { store, root, bundle: BundleRoot::from_option(bundle) }
    }
}

impl<S: TreeRead<Error: Display> + BlobRead<Error: Display>> AssetSource for TreeAssetSource<'_, S> {
    fn read(&self, file_name: &str) -> Result<Option<Vec<u8>>, AssetError> {
        let path = within(self.bundle.as_path(), file_name)?;
        let Some(node) = lookup(self.store, self.root, &path).map_err(failed)? else {
            return Ok(None);
        };

        let blob = node.readable_blob().ok_or_else(|| AssetError::Source(text!("{path} is not a file")))?;
        let Blob(bytes) = self.store.read_blob(blob).map_err(failed)?;
        Ok(Some(bytes))
    }
}

/// The path of `file_name` in the directory `bundle`, which it cannot lead out of: no path holds a `..`.
fn within(bundle: Option<&TreePath>, file_name: &str) -> Result<TreePath, AssetError> {
    let path = bundle.map_or_else(|| Str::copy_str(file_name), |bundle| text!("{bundle}/{file_name}"));

    TreePath::from_text(path).map_err(failed)
}

/// What a store or a tree says went wrong.
fn failed(error: impl Display) -> AssetError {
    AssetError::Source(text!("{error}"))
}

/// An asset that [`discover_assets`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredAsset {
    /// Where its manifest is, from the root that was searched.
    pub path: TreePath,
    /// Whether it is another branch's, seen through a link, and so not to be written to here.
    pub via_link: bool,
    /// What it says of itself.
    pub manifest: AssetManifest,
}

impl DiscoveredAsset {
    /// The directory it is in: none for the root that was searched.
    #[must_use]
    pub fn bundle(&self) -> Option<TreePath> {
        self.path.parent()
    }
}

/// Filter over [`AssetKind`] in an [`AssetQuery`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AssetKindFilter {
    /// Match assets of any kind.
    #[default]
    Any,
    /// Match only assets of this kind.
    Only(AssetKind),
}

/// Filter over tags in an [`AssetQuery`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TagFilter {
    /// Match assets regardless of tags.
    #[default]
    Any,
    /// Match only assets carrying this tag.
    Has(Str),
}

/// Filter over [`RigFamily`] in an [`AssetQuery`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum RigFamilyFilter {
    /// Match assets regardless of rig family.
    #[default]
    Any,
    /// Match only assets bound to this rig family.
    Only(RigFamily),
}

/// Which assets are looked for: those of which all that is asked is so. The default asks nothing, and is every asset.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AssetQuery {
    /// What it is to be.
    pub kind: AssetKindFilter,
    /// A tag it is to have.
    pub tag: TagFilter,
    /// The family it is to be of.
    pub rig_family: RigFamilyFilter,
}

impl AssetQuery {
    /// This query, of assets that are a `kind`.
    #[must_use]
    pub fn of_kind(self, kind: AssetKind) -> Self {
        Self { kind: AssetKindFilter::Only(kind), ..self }
    }

    /// This query, of assets that have `tag`.
    #[must_use]
    pub fn tagged(self, tag: Str) -> Self {
        Self { tag: TagFilter::Has(tag), ..self }
    }

    /// This query, of assets of `family`.
    #[must_use]
    pub fn of_family(self, family: RigFamily) -> Self {
        Self { rig_family: RigFamilyFilter::Only(family), ..self }
    }

    /// Whether the asset that `manifest` tells of is looked for.
    #[must_use]
    pub fn matches(&self, manifest: &AssetManifest) -> bool {
        let is_kind = match self.kind {
            AssetKindFilter::Any => true,
            AssetKindFilter::Only(kind) => kind == manifest.kind,
        };
        let is_tagged = match &self.tag {
            TagFilter::Any => true,
            TagFilter::Has(tag) => manifest.tags.contains(tag),
        };
        let is_related = match &self.rig_family {
            RigFamilyFilter::Any => true,
            RigFamilyFilter::Only(family) => manifest.rig_family.family() == Some(family),
        };

        is_kind && is_tagged && is_related
    }
}

/// A directory that a search is in.
struct Searched {
    tree: Ref<Tree>,
    path: BundleRoot,
    via_link: bool,
    /// What of it is still to be looked at.
    entries: IntoIter<Name, Node>,
}

impl Searched {
    fn open<S: TreeRead<Error: Display>>(
        store: &S,
        tree: Ref<Tree>,
        path: BundleRoot,
        via_link: bool,
    ) -> Result<Self, AssetError> {
        let entries = store.read_tree(tree).map_err(failed)?.entries.into_iter();

        Ok(Self { tree, path, via_link, entries })
    }
}

/// Every asset that `query` asks for in the tree `root` and in the branches it links, in the order of their paths.
///
/// # Errors
///
/// What is wrong [`At`](AssetError::At) the first manifest that is refused, or at a directory that is
/// [`Nested`](AssetError::Nested) too deep, and [`AssetError::Source`] when the store fails.
pub fn discover_assets<S: TreeRead<Error: Display> + BlobRead<Error: Display>>(
    store: &S,
    root: Ref<Tree>,
    query: &AssetQuery,
) -> Result<Vec<DiscoveredAsset>, AssetError> {
    let mut found = Vec::new();
    // The directories from the root down to the one that is looked through.
    let mut searched = Vec::from([Searched::open(store, root, BundleRoot::Root, false)?]);

    while let Some(directory) = searched.last_mut() {
        let Some((name, node)) = directory.entries.next() else {
            searched.pop();
            continue;
        };

        let path = match &directory.path {
            BundleRoot::Directory(path) => path.join(&name).map_err(failed)?,
            BundleRoot::Root => TreePath::from_name(name.clone()),
        };
        let via_link = directory.via_link || node.link().is_some();

        if let Some(tree) = node.readable_tree() {
            let is_deep = searched.len() >= MOST_DEPTH;
            let is_within_itself = searched.iter().any(|above| above.tree == tree);
            if is_deep || is_within_itself {
                return Err(AssetError::Nested.at(&text!("{path}")));
            }

            searched.push(Searched::open(store, tree, BundleRoot::Directory(path), via_link)?);
            continue;
        }

        let manifest = node.readable_blob().filter(|_| name.as_str() == MANIFEST_FILE);
        if let Some(blob) = manifest {
            let Blob(bytes) = store.read_blob(blob).map_err(failed)?;
            let manifest = read_manifest(&bytes).map_err(|error| error.at(&text!("{path}")))?;
            if query.matches(&manifest) {
                found.push(DiscoveredAsset { path, via_link, manifest });
            }
        }
    }

    Ok(found)
}

/// One file of a bundle that is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleFile {
    /// Its name, as a slot of the manifest has it.
    pub name: Str,
    /// What it holds.
    pub bytes: Vec<u8>,
}

/// The root of the tree `root` with `manifest` and `files` written in the directory `bundle`, or in the root itself for
/// none. Whatever else is there stays, so an edit writes only the files that it changes.
///
/// # Errors
///
/// [`AssetError::MissingFile`] at a file that a slot names and that is neither written nor there already, and
/// [`AssetError::Source`] when a path is no path, lies in a linked branch, or the store fails.
pub fn write_bundle<S>(
    store: &mut S,
    root: Ref<Tree>,
    bundle: Option<&TreePath>,
    manifest: &AssetManifest,
    files: &[BundleFile],
) -> Result<Ref<Tree>, AssetError>
where
    S: TreeWrite + TreeRead<Error: Display> + BlobWrite + BlobRead<Error: Display>,
{
    let manifest_bytes = encode_manifest(manifest)?;
    let mut root = write_file(store, root, &within(bundle, MANIFEST_FILE)?, manifest_bytes)?;
    for BundleFile { name, bytes } in files {
        root = write_file(store, root, &within(bundle, name)?, bytes.clone())?;
    }

    for name in manifest.slots.files() {
        if lookup(store, root, &within(bundle, name)?).map_err(failed)?.is_none() {
            return Err(AssetError::MissingFile.at(name));
        }
    }

    Ok(root)
}

/// The root of the tree `root` with a file of `bytes` at `path`.
fn write_file<S>(store: &mut S, root: Ref<Tree>, path: &TreePath, bytes: Vec<u8>) -> Result<Ref<Tree>, AssetError>
where
    S: TreeWrite + TreeRead<Error: Display> + BlobWrite + BlobRead<Error: Display>,
{
    let blob = store.write_blob(&Blob(bytes)).map_err(failed)?;

    write(store, root, path, Node::File(blob)).map_err(failed)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::samples::{Bundle, character_bundle, character_manifest, detail, form, materials, sculpt, spec};
    use crate::{AssetId, AssetSlots, MOST_SLOT_BYTES, RigBinding, SlotFile, decode_slot, encode_slot, load_character};
    use aethereal_bloomery_journal::Symbol;
    use aethereal_bloomery_tree::{BranchLink, LinkTarget, MemoryStore, put_link};
    use aethereal_data::{Budget, Digest, EnvelopeError, FrameError, from_bytes};
    use aethereal_ichor_render::Likeness;
    use aethereal_ichor_rig::{Intent, Rig, RigSpec};
    use aethereal_ichor_sdf::{Form, RigidPose};
    use aethereal_math::Vec3;
    use aethereal_substrate::Engine;
    use aethereal_substrate::harness::{Bench, Harness, Steps, Unheard};
    use alloc::boxed::Box;
    use alloc::collections::BTreeMap;
    use alloc::vec;
    use core::convert::Infallible;
    use core::num::NonZeroUsize;
    use std::error::Error;

    fn path(text: &str) -> TreePath {
        TreePath::parse(text).unwrap_or_else(|error| panic!("{text:?} is a path: {error}"))
    }

    fn walk() -> Intent {
        Intent { velocity: Vec3::Z, ..Intent::REST }
    }

    fn motion_bundle() -> Result<Bundle, AssetError> {
        let manifest = AssetManifest {
            id: AssetId(Digest::of(b"walk")),
            name: text!("Walk"),
            kind: AssetKind::Motion,
            tags: vec![text!("calm")],
            rig_family: RigBinding::Family(RigFamily::Humanoid),
            slots: AssetSlots { motion: SlotFile::File(text!("walk.bin")), ..AssetSlots::default() },
        };

        Ok((manifest, vec![(text!("walk.bin"), encode_slot(&walk())?)]))
    }

    /// A branch that holds `bundle` in the directory `at`, or in its root.
    fn branch(
        store: &mut MemoryStore,
        at: Option<&TreePath>,
        (manifest, files): Bundle,
    ) -> Result<Ref<Tree>, AssetError> {
        let empty = store.write_tree(&Tree::empty()).map_err(failed)?;
        let files: Vec<BundleFile> = files.into_iter().map(|(name, bytes)| BundleFile { name, bytes }).collect();

        write_bundle(store, empty, at, &manifest, &files)
    }

    fn linked(
        store: &mut MemoryStore,
        world: Ref<Tree>,
        at: &str,
        head: Symbol,
        target: Ref<Tree>,
    ) -> Result<Ref<Tree>, AssetError> {
        let link = BranchLink { target: LinkTarget::Tree(target), head, source_path: None, follow: true };

        put_link(store, world, &path(at), link).map_err(failed)
    }

    /// A world with a prop of its own, a branch linked whose root is a character, and one linked with a motion within.
    fn world(store: &mut MemoryStore) -> Result<Ref<Tree>, AssetError> {
        let characters = branch(store, None, character_bundle()?)?;
        let motions = branch(store, Some(&path("gaits/walk")), motion_bundle()?)?;
        let prop = AssetManifest {
            kind: AssetKind::Prop,
            rig_family: RigBinding::Unrigged,
            slots: AssetSlots::default(),
            ..character_manifest()
        };
        let world = branch(store, Some(&path("props/ball")), (prop, Vec::new()))?;

        let world = linked(store, world, "cast/ball", Symbol::new("project/characters"), characters)?;
        linked(store, world, "motions", Symbol::new("project/motions"), motions)
    }

    fn paths(found: &[DiscoveredAsset]) -> Vec<(&str, bool)> {
        found.iter().map(|asset| (asset.path.as_str(), asset.via_link)).collect()
    }

    #[test]
    fn a_world_finds_its_own_assets_and_those_of_the_branches_it_links() -> Result<(), AssetError> {
        // Catches a search that stops at a link or forgets having crossed one a directory further down, one that passes
        // over a bundle at a branch's root, and a condition of a query that is not asked.
        const BALL: (&str, bool) = ("cast/ball/ichor.asset.bin", true);
        const WALK: (&str, bool) = ("motions/gaits/walk/ichor.asset.bin", true);
        const PROP: (&str, bool) = ("props/ball/ichor.asset.bin", false);
        let mut store = MemoryStore::new();
        let world = world(&mut store)?;

        let every = AssetQuery::default();
        let queries = [
            (every.clone(), vec![BALL, WALK, PROP]),
            (every.clone().of_kind(AssetKind::Motion), vec![WALK]),
            (every.clone().tagged(text!("lead")), vec![BALL, PROP]),
            (every.clone().of_family(RigFamily::Humanoid), vec![BALL, WALK]),
            (every.clone().of_family(RigFamily::Quadruped), vec![]),
            (every.tagged(text!("lead")).of_family(RigFamily::Humanoid), vec![BALL]),
        ];
        for (query, expected) in queries {
            assert_eq!(paths(&discover_assets(&store, world, &query)?), expected, "{query:?}");
        }

        Ok(())
    }

    #[test]
    fn a_character_and_a_motion_load_through_the_links_that_found_them() -> Result<(), Box<dyn Error>> {
        // Catches documents put with the head of their slot's file still on, which a stage cannot read, one document
        // put in another's place, and a bundle's directory that its own source does not find.
        let mut store = MemoryStore::new();
        let world = world(&mut store)?;
        let found = discover_assets(&store, world, &AssetQuery::default())?;
        let [ball, walking, _] = &found[..] else {
            panic!("three assets: {found:?}");
        };

        let source = TreeAssetSource::new(&store, world, ball.bundle());
        let mut harness = engine().map_err(|unheard| text!("{unheard:?}")).map_err(AssetError::Source)?;
        let character = load_character(&source, detail(), |bytes| harness.host().engine().put_blob(bytes))?;
        assert_eq!((character.likeness, character.detail), (Likeness::PLAIN, detail()));
        assert_eq!(character.materials, materials().0);

        let mut read = |blob| harness.read(blob).map(<[u8]>::to_vec).unwrap_or_default();
        let read_form: Form = from_bytes(&read(&character.form), &mut Budget::new(MOST_SLOT_BYTES))?;
        let read_spec: RigSpec = from_bytes(&read(&character.rig), &mut Budget::new(MOST_SLOT_BYTES))?;
        let worn: Vec<Vec<u8>> = character.sculpts.iter().map(read).collect();
        assert_eq!((&read_form, &read_spec), (&form(), &spec()));
        assert_eq!(worn, [sculpt().to_file().map_err(AssetError::from)?]);
        assert!(Rig::new(&read_form, &read_spec, RigidPose::IDENTITY).is_ok(), "it stands");

        let source = TreeAssetSource::new(&store, world, walking.bundle());
        let kept = source.read("walk.bin")?.unwrap_or_default();
        assert_eq!(decode_slot::<Intent>(&kept, MOST_SLOT_BYTES)?, walk());

        Ok(())
    }

    fn engine() -> Result<Harness<Bench>, Unheard> {
        Harness::bare(Engine::new(NonZeroUsize::MIN, 1024, 1 << 20, 1 << 20, 0).ready())
    }

    #[test]
    fn a_bundle_is_written_whole_and_only_where_it_may_be() -> Result<(), AssetError> {
        // Catches a slot left naming nothing, an edit of one file that asks for all of them again, a name that leads
        // out of the bundle, and a write into another branch.
        let mut store = MemoryStore::new();
        let (mut manifest, mut files) = character_bundle()?;
        files.pop();
        let at = path("ball");
        let missing = AssetError::MissingFile.at(&text!("hair.sculpt"));
        assert_eq!(branch(&mut store, Some(&at), (manifest.clone(), files)), Err(missing));

        let whole = branch(&mut store, Some(&at), character_bundle()?)?;
        manifest.name = text!("Renamed");
        let renamed = write_bundle(&mut store, whole, Some(&at), &manifest, &[])?;
        let found = discover_assets(&store, renamed, &AssetQuery::default())?;
        assert_eq!(found.iter().map(|asset| &asset.manifest).collect::<Vec<_>>(), [&manifest]);

        manifest.slots.sculpts = vec![text!("../hair.sculpt")];
        let climbing = write_bundle(&mut store, whole, Some(&at), &manifest, &[]);
        assert!(matches!(climbing, Err(AssetError::Source(_))), "{climbing:?}");

        let world = world(&mut store)?;
        let fenced = write_bundle(&mut store, world, Some(&path("cast/ball")), &character_manifest(), &[]);
        assert!(matches!(fenced, Err(AssetError::Source(_))), "{fenced:?}");

        Ok(())
    }

    /// A store whose every tree holds itself, as none whose references are digests can.
    struct Coiled;

    impl TreeRead for Coiled {
        type Error = Infallible;

        fn read_tree(&self, tree: Ref<Tree>) -> Result<Tree, Infallible> {
            let name = Name::parse("again").unwrap_or_else(|error| panic!("a name: {error}"));
            Ok(Tree::new(BTreeMap::from([(name, Node::Directory(tree))])))
        }
    }

    impl BlobRead for Coiled {
        type Error = Infallible;

        fn read_blob(&self, _: Ref<Blob>) -> Result<Blob, Infallible> {
            Ok(Blob(Vec::new()))
        }
    }

    #[test]
    fn a_search_ends_in_a_tree_that_does_not() -> Result<(), AssetError> {
        // Catches a search with no end in a store that is broken, and one bounded a directory short or not at all.
        let mut store = MemoryStore::new();
        let empty = store.write_tree(&Tree::empty()).map_err(failed)?;
        let coiled = discover_assets(&Coiled, empty, &AssetQuery::default());
        assert_eq!(coiled, Err(AssetError::Nested.at(&text!("again"))));

        // The root is one of the directories a search is in.
        let deepest = path(&vec!["d"; MOST_DEPTH - 1].join("/"));
        let within_reach = branch(&mut store, Some(&deepest), motion_bundle()?)?;
        assert_eq!(discover_assets(&store, within_reach, &AssetQuery::default())?.len(), 1);

        let deeper = path(&vec!["d"; MOST_DEPTH].join("/"));
        let out_of_reach = branch(&mut store, Some(&deeper), motion_bundle()?)?;
        let nested = discover_assets(&store, out_of_reach, &AssetQuery::default());
        assert_eq!(nested, Err(AssetError::Nested.at(&text!("{deeper}"))));

        Ok(())
    }

    #[test]
    fn a_manifest_that_is_refused_is_named() -> Result<(), AssetError> {
        // Catches a broken manifest passed over, whose asset is then gone with nobody told.
        let mut store = MemoryStore::new();
        let world = world(&mut store)?;
        let broken = write_file(&mut store, world, &path("props/ball/ichor.asset.bin"), b"\xff".to_vec())?;
        let refused = discover_assets(&store, broken, &AssetQuery::default());
        assert_eq!(
            refused,
            Err(AssetError::Slot(EnvelopeError::Outer(FrameError::Truncated { length: 1 }))
                .at(&text!("props/ball/ichor.asset.bin")))
        );

        Ok(())
    }
}

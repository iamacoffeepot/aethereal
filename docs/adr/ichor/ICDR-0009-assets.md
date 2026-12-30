# ICDR-0009: Assets are bundles of files, found across linked branches

- **Status:** Proposed
- **Date:** 2026-12-29

## Context

A `Character` (ICDR-0001) is a form, a rig, a likeness, materials, and sculpts. Each is authored on its own, and until now each program that drew one built it in its own code. A figure made in one project could not be found, let alone drawn, from another.

What decides the shape:

- **Projects are branches of content-addressed trees, and a tree may link another branch** (ADR-0068: `Node::Link`, `BranchLink`). `lookup` reads through a link as through a directory.
- **Plain data does not describe itself** (ADR-0002). Bytes written for one layout may decode as another, and be nonsense.
- **A kind's id is computed from its name and its layout** (ADR-0006: `KindId`), so it changes whenever the layout does.
- **A `Character` holds its documents as blobs, and only an engine makes a blob** (ADR-0014: `Bytes`).

## Decision

**An asset is a directory with a manifest in it. `aethereal-ichor-asset` reads one from whatever holds files, and with its `bloomery` feature writes, reads, and finds them in Bloomery trees.** It depends on the four crates of ICDR-0001, and none of them on it. It is `no_std`, has no `host` feature, and builds into a guest.

### 1. The manifest is JSON

```text
ichor.asset.json    AssetManifest { id, name, kind, tags, rig_family, slots }
form.bin            named by slots.form, and so on
```

- **`ichor.asset.json` is an `AssetManifest` as `aethereal-data` lays JSON out for people** (ADR-0007: `to_json_pretty`, a `Json`), with a line's end after it. Each member is on a line of its own, in name order, so a change of one is one line of a diff. A slot that is left out is empty.
- **An asset is known by its `AssetId`**, a digest that its author picks once. A name and a path may change, and it does not.
- **What an asset is, and whom it fits, are types**: `AssetKind`, and `RigFamily`, whose `Custom` is the one name an author makes up.
- **`AssetSlots` names files from the bundle's own directory.** A name that leads out of it is refused by whoever reads the files (`AssetSource::read`). A tree does so because no `TreePath` holds `..`.

### 2. A slot says its kind

**A slot's file is `aethereal-data`'s typed blob, the same bytes as an artifact of the journal** (ADR-0063; `encode_slot`, `decode_slot`):

```text
[KindKey (8 bytes)][KindId (8 bytes)][Plain payload bytes]
```

- **A file of this kind laid out by another release is outdated** (`FrameError::OutdatedLayout`: the same `KindKey`, another `KindId`), and is made again from its source. There are no versions and no migrations: the source is kept, and what is made from it is not worth converting. `AssetError::is_outdated` is so of this alone, and of a sculpt of another layout.
- **A file of another kind is not** (`FrameError::WrongKind`). A `RigSpec` in the form's slot is a mistake in the bundle, and making it again would only repeat it. Neither is a file that is damaged.
- **A sculpt keeps the file it has** (`Sculpt::to_file`), whose head already says its layout. It is not wrapped again.
- **A bake says what it was made from.** `slots.baked_from` is the digest of the form's whole file, and `AssetManifest::is_bake_fresh` compares it with the file as it now is. A stale bake is passed over, and never refuses the asset.

### 3. Loading

`load_character` reads the manifest and every slot, refuses the first that is missing or of another kind and names its file, and only then puts the documents as blobs. The caller hands in what puts one: in a turn, `|bytes| turn.put(bytes)`. Whether the documents fit one another is still the stage's to say (`CharacterRefused`), so it is checked in one place.

### 4. Finding

`discover_assets` walks a tree from its root and reads each manifest it meets, through links as through directories.

- **What lies beneath a link is marked `via_link`.** It is another branch's: it can be drawn, and not written to. `write_bundle` refuses to, as `write` does.
- **The answer is in the order of the paths**, so the same tree gives the same list.
- **The walk keeps its own stack, and goes 64 directories deep.** Past that, or where a directory holds itself, it is refused (`AssetError::Nested`). No tree named by its digest can hold itself, but two branches that link each other nest a level deeper each time either is synced.
- **A manifest that is refused fails the search, and is named.** Passed over, its asset would be gone and nobody told.

## Consequences

- A viewer links the branches it wants to show, and has their characters and motions with nothing copied. A link that follows its branch shows an edit once it is synced.
- A search reads every directory it reaches. A branch linked at two paths is searched twice, and its assets are found at both.
- A change to the layout of `Form`, `RigSpec`, `Likeness`, or `Material` outdates every slot that holds one. Each bundle's source has to be at hand, so a bundle whose author keeps none is lost.
- **`is_bake_fresh` answers for the form alone.** A bake also depends on its `Detail` and on the baker's own revision, which the manifest does not record.
- **Nothing reads `baked` or `motion` yet.** A `BakedForm` holds blobs and is not plain data, and ICDR-0008 has no type for a performance so far. The slots are there for the kinds those will be, and `decode_slot` reads either.

## Reinvented or library gaps

None.

## Alternatives considered

- **One file for a whole asset.** An edit of a likeness would write the sculpts again, and two branches could not share a form by its digest.
- **A version number in each slot.** Somebody has to remember to raise it. The `KindId` changes with the layout by itself, and the `KindKey` beside it says that the kind is still the same.
- **An index of assets, kept beside the tree.** Quicker to search, and wrong whenever a link moves and the index does not.
- **Copying an asset into the branch that uses it.** It then has two authors, and an edit of one is not seen in the other.

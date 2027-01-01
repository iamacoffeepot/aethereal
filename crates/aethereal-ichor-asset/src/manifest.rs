//! What a bundle says of itself: distinct top-level binary [`aethereal_data::Envelope`] manifest kinds and their
//! unified [`AssetManifest`] projection (ICDR-0009, ADR-0063).

use crate::{AssetError, MOST_SLOT_BYTES, Materials, decode_slot, encode_slot, slot_to_json_pretty};
use aethereal_data::{Digest, Json, Key, Kind, KindKey, KindName, Migrate, Plain, Str, split_envelope};
use aethereal_ichor_mesh::SculptContents;
use aethereal_ichor_render::Likeness;
use aethereal_ichor_rig::{Intent, RigSpec};
use aethereal_ichor_sdf::{Form, Terrain};
use alloc::vec::Vec;

/// The name a bundle's binary `Envelope` manifest is kept under. A directory that holds one is a bundle.
pub const MANIFEST_FILE: &str = "ichor.asset.bin";

/// All persisted Ichor manifest and slot [`KindName`]s, used by viewers and file trees to render human-readable kind
/// badges from binary `Envelope` and `.sculpt` headers.
pub const KNOWN_KIND_NAMES: &[KindName] = &[
    CharacterManifest::NAME,
    PropManifest::NAME,
    RigManifest::NAME,
    MotionManifest::NAME,
    MaterialManifest::NAME,
    SceneManifest::NAME,
    TerrainManifest::NAME,
    Form::NAME,
    Terrain::NAME,
    RigSpec::NAME,
    Intent::NAME,
    Likeness::NAME,
    Materials::NAME,
    SculptContents::NAME,
];

/// What an asset is known by, whatever it is renamed to and wherever it is moved. Its author picks it once.
#[derive(Debug, Clone, Copy, Hash, Plain, Migrate, Key)]
#[kind(name = "ichor.asset.id")]
pub struct AssetId(pub Digest);

/// What an asset is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain, Migrate)]
#[kind(name = "ichor.asset.kind")]
pub enum AssetKind {
    /// Someone or something that moves by itself.
    Character,
    /// Something that is carried, worn, or stood upon.
    Prop,
    /// A rig, for the forms that share its bones.
    Rig,
    /// A motion, for the rigs of its family.
    Motion,
    /// Materials, for the forms that name them.
    Material,
    /// A place, and what stands in it.
    Scene,
    /// A heightfield ground surface and its painted cells.
    Terrain,
}

impl AssetKind {
    /// Top-level binary `Envelope` manifest [`KindName`] corresponding to this asset kind.
    #[must_use]
    pub const fn manifest_kind_name(self) -> KindName {
        match self {
            Self::Character => CharacterManifest::NAME,
            Self::Prop => PropManifest::NAME,
            Self::Rig => RigManifest::NAME,
            Self::Motion => MotionManifest::NAME,
            Self::Material => MaterialManifest::NAME,
            Self::Scene => SceneManifest::NAME,
            Self::Terrain => TerrainManifest::NAME,
        }
    }

    /// Top-level binary `Envelope` manifest [`KindKey`] corresponding to this asset kind.
    #[must_use]
    pub const fn manifest_kind_key(self) -> KindKey {
        match self {
            Self::Character => CharacterManifest::KEY,
            Self::Prop => PropManifest::KEY,
            Self::Rig => RigManifest::KEY,
            Self::Motion => MotionManifest::KEY,
            Self::Material => MaterialManifest::KEY,
            Self::Scene => SceneManifest::KEY,
            Self::Terrain => TerrainManifest::KEY,
        }
    }

    /// Resolves an inner `Envelope` [`KindKey`] back to its [`AssetKind`], or `None` for non-manifest kinds.
    #[must_use]
    pub fn from_manifest_key(key: KindKey) -> Option<Self> {
        if key == CharacterManifest::KEY {
            Some(Self::Character)
        } else if key == PropManifest::KEY {
            Some(Self::Prop)
        } else if key == RigManifest::KEY {
            Some(Self::Rig)
        } else if key == MotionManifest::KEY {
            Some(Self::Motion)
        } else if key == MaterialManifest::KEY {
            Some(Self::Material)
        } else if key == SceneManifest::KEY {
            Some(Self::Scene)
        } else if key == TerrainManifest::KEY {
            Some(Self::Terrain)
        } else {
            None
        }
    }
}

/// Which rigs a motion can move, and which motions a rig can play.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Plain, Migrate)]
#[kind(name = "ichor.asset.rig_family")]
pub enum RigFamily {
    /// Two legs, two arms, and a head.
    Humanoid,
    /// Four legs.
    Quadruped,
    /// A family that its author names.
    Custom(Str),
}

/// Whether an asset binds to a [`RigFamily`] or is unrigged.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Plain, Migrate)]
#[kind(name = "ichor.asset.rig_binding")]
pub enum RigBinding {
    /// Not bound to any rig family.
    #[default]
    Unrigged,
    /// Bound to this rig family.
    Family(#[migrate(nested)] RigFamily),
}

impl RigBinding {
    /// Returns the bound [`RigFamily`], or `None` when unrigged.
    #[must_use]
    pub const fn family(&self) -> Option<&RigFamily> {
        match self {
            Self::Unrigged => None,
            Self::Family(family) => Some(family),
        }
    }
}

/// A single optional slot file inside a bundle directory.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "ichor.asset.slot_file")]
pub enum SlotFile {
    /// No file is assigned to this slot.
    #[default]
    Empty,
    /// Relative path inside the bundle directory.
    File(Str),
}

impl SlotFile {
    /// Returns the relative filename when assigned, or `None` when empty.
    #[must_use]
    pub const fn as_str(&self) -> Option<&Str> {
        match self {
            Self::Empty => None,
            Self::File(file) => Some(file),
        }
    }

    /// Returns whether no file is assigned to this slot.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }
}

/// Cached bake state paired with the digest of the `form` file it was produced from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "ichor.asset.baked_slot")]
pub enum BakedSlot {
    /// No cached bake is stored in the bundle.
    #[default]
    Unbaked,
    /// Cached bake file produced from the `form` file whose whole-file digest equals `form_digest`.
    Baked {
        /// Relative path of the cached bake file within the bundle directory.
        file: Str,
        /// Whole-file digest of the `form` slot file this bake was generated from.
        form_digest: Digest,
    },
}

impl BakedSlot {
    /// Returns the cached bake filename when present.
    #[must_use]
    pub const fn file(&self) -> Option<&Str> {
        match self {
            Self::Unbaked => None,
            Self::Baked { file, .. } => Some(file),
        }
    }

    /// Whether this cached bake was generated from `form_bytes`.
    #[must_use]
    pub fn is_fresh(&self, form_bytes: &[u8]) -> bool {
        matches!(self, Self::Baked { form_digest, .. } if *form_digest == Digest::of(form_bytes))
    }
}

/// The files of a bundle. Each is named from the bundle's own directory, and none lies outside it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "ichor.asset.slots")]
pub struct AssetSlots {
    /// A `Form`.
    #[migrate(nested, default)]
    pub form: SlotFile,
    /// A `Terrain`.
    #[migrate(nested, default)]
    pub terrain: SlotFile,
    /// A `RigSpec`.
    #[migrate(nested, default)]
    pub rig: SlotFile,
    /// A `Likeness`.
    #[migrate(nested, default)]
    pub likeness: SlotFile,
    /// Its [`Materials`](crate::Materials).
    #[migrate(nested, default)]
    pub materials: SlotFile,
    /// `Sculpt`s worn with the form, each as [`Sculpt::to_file`](aethereal_ichor_mesh::Sculpt::to_file) writes it.
    #[migrate(default)]
    pub sculpts: Vec<Str>,
    /// How it moves.
    #[migrate(nested, default)]
    pub motion: SlotFile,
    /// What was baked of the form, paired with the form digest it was made from.
    #[migrate(nested, default)]
    pub baked: BakedSlot,
}

impl AssetSlots {
    /// Every file that is named, in the order of the slots.
    pub fn files(&self) -> impl Iterator<Item = &Str> {
        let authored = [
            self.form.as_str(),
            self.terrain.as_str(),
            self.rig.as_str(),
            self.likeness.as_str(),
            self.materials.as_str(),
        ]
        .into_iter()
        .flatten();
        let made = [self.motion.as_str(), self.baked.file()].into_iter().flatten();

        authored.chain(&self.sculpts).chain(made)
    }
}

macro_rules! define_manifest {
    ($(#[$meta:meta])* $name:ident, $kind_name:literal, $variant:ident) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
        #[kind(name = $kind_name)]
        pub struct $name {
            /// What it is known by.
            pub id: AssetId,
            /// What it is called.
            pub name: Str,
            /// What it may be looked for by.
            #[migrate(default)]
            pub tags: Vec<Str>,
            /// Whose motions it plays, or whom it moves.
            #[migrate(nested, default)]
            pub rig_family: RigBinding,
            /// Its files.
            #[migrate(nested, default)]
            pub slots: AssetSlots,
        }

        impl From<$name> for AssetManifest {
            fn from(manifest: $name) -> Self {
                Self {
                    id: manifest.id,
                    name: manifest.name,
                    kind: AssetKind::$variant,
                    tags: manifest.tags,
                    rig_family: manifest.rig_family,
                    slots: manifest.slots,
                }
            }
        }

        impl $name {
            /// Constructs this typed manifest from a unified [`AssetManifest`]'s shared fields.
            #[must_use]
            pub fn from_shared(manifest: &AssetManifest) -> Self {
                Self {
                    id: manifest.id,
                    name: manifest.name.clone(),
                    tags: manifest.tags.clone(),
                    rig_family: manifest.rig_family.clone(),
                    slots: manifest.slots.clone(),
                }
            }
        }
    };
}

define_manifest!(
    /// Top-level binary `Envelope` manifest for a Character asset bundle (`ichor.asset.character_manifest`).
    CharacterManifest,
    "ichor.asset.character_manifest",
    Character
);
define_manifest!(
    /// Top-level binary `Envelope` manifest for a Prop asset bundle (`ichor.asset.prop_manifest`).
    PropManifest,
    "ichor.asset.prop_manifest",
    Prop
);
define_manifest!(
    /// Top-level binary `Envelope` manifest for a Rig asset bundle (`ichor.asset.rig_manifest`).
    RigManifest,
    "ichor.asset.rig_manifest",
    Rig
);
define_manifest!(
    /// Top-level binary `Envelope` manifest for a Motion asset bundle (`ichor.asset.motion_manifest`).
    MotionManifest,
    "ichor.asset.motion_manifest",
    Motion
);
define_manifest!(
    /// Top-level binary `Envelope` manifest for a Material asset bundle (`ichor.asset.material_manifest`).
    MaterialManifest,
    "ichor.asset.material_manifest",
    Material
);
define_manifest!(
    /// Top-level binary `Envelope` manifest for a Scene asset bundle (`ichor.asset.scene_manifest`).
    SceneManifest,
    "ichor.asset.scene_manifest",
    Scene
);
define_manifest!(
    /// Top-level binary `Envelope` manifest for a Terrain asset bundle (`ichor.asset.terrain_manifest`).
    TerrainManifest,
    "ichor.asset.terrain_manifest",
    Terrain
);

/// Unified in-memory view of any decoded Ichor asset manifest.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "ichor.asset.manifest")]
pub struct AssetManifest {
    /// What it is known by.
    pub id: AssetId,
    /// What it is called.
    pub name: Str,
    /// What it is.
    #[migrate(nested)]
    pub kind: AssetKind,
    /// What it may be looked for by.
    #[migrate(default)]
    pub tags: Vec<Str>,
    /// Whose motions it plays, or whom it moves.
    #[migrate(nested, default)]
    pub rig_family: RigBinding,
    /// Its files.
    #[migrate(nested, default)]
    pub slots: AssetSlots,
}

impl AssetManifest {
    /// Whether what is baked was made from the form's file as it now is, whose bytes are `form_bytes`.
    #[must_use]
    pub fn is_bake_fresh(&self, form_bytes: &[u8]) -> bool {
        self.slots.baked.is_fresh(form_bytes)
    }
}

/// Encodes `manifest` into its per-kind self-describing binary [`aethereal_data::Envelope`] (ADR-0063, ICDR-0009).
///
/// # Errors
///
/// [`AssetError::Encode`] when the manifest or its schema exceeds plain-data count limits.
pub fn encode_manifest(manifest: &AssetManifest) -> Result<Vec<u8>, AssetError> {
    match manifest.kind {
        AssetKind::Character => encode_slot(&CharacterManifest::from_shared(manifest)),
        AssetKind::Prop => encode_slot(&PropManifest::from_shared(manifest)),
        AssetKind::Rig => encode_slot(&RigManifest::from_shared(manifest)),
        AssetKind::Motion => encode_slot(&MotionManifest::from_shared(manifest)),
        AssetKind::Material => encode_slot(&MaterialManifest::from_shared(manifest)),
        AssetKind::Scene => encode_slot(&SceneManifest::from_shared(manifest)),
        AssetKind::Terrain => encode_slot(&TerrainManifest::from_shared(manifest)),
    }
}

/// Decodes any Ichor binary [`aethereal_data::Envelope`] manifest into [`AssetManifest`], dispatching directly on the
/// inner `KindKey` header and automatically migrating compatible prior layouts (ADR-0063, ICDR-0009).
///
/// # Errors
///
/// - [`AssetError::Slot`] when the outer or inner envelope is malformed, truncated, exceeds [`MOST_SLOT_BYTES`], or
///   carries an unmigratable prior layout.
/// - [`AssetError::UnknownManifestKind`] when the envelope carries a valid non-manifest kind (such as `Form`).
pub fn decode_manifest(bytes: &[u8]) -> Result<AssetManifest, AssetError> {
    let parts = split_envelope(bytes)?;
    let Some(kind) = AssetKind::from_manifest_key(parts.head.key) else {
        return Err(AssetError::UnknownManifestKind(parts.head.key));
    };

    match kind {
        AssetKind::Character => decode_slot::<CharacterManifest>(bytes, MOST_SLOT_BYTES).map(AssetManifest::from),
        AssetKind::Prop => decode_slot::<PropManifest>(bytes, MOST_SLOT_BYTES).map(AssetManifest::from),
        AssetKind::Rig => decode_slot::<RigManifest>(bytes, MOST_SLOT_BYTES).map(AssetManifest::from),
        AssetKind::Motion => decode_slot::<MotionManifest>(bytes, MOST_SLOT_BYTES).map(AssetManifest::from),
        AssetKind::Material => decode_slot::<MaterialManifest>(bytes, MOST_SLOT_BYTES).map(AssetManifest::from),
        AssetKind::Scene => decode_slot::<SceneManifest>(bytes, MOST_SLOT_BYTES).map(AssetManifest::from),
        AssetKind::Terrain => decode_slot::<TerrainManifest>(bytes, MOST_SLOT_BYTES).map(AssetManifest::from),
    }
}

/// Renders any binary `Envelope` manifest to pretty-printed [`Json`] from its embedded schema alone, without requiring
/// its Rust type (ADR-0007, ADR-0063).
///
/// # Errors
///
/// [`AssetError::Slot`] when the envelope is malformed or exceeds `max_bytes`.
pub fn manifest_to_json(bytes: &[u8], max_bytes: usize) -> Result<Json, AssetError> {
    slot_to_json_pretty(bytes, max_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{character_manifest, form};
    use crate::{AssetError, encode_slot};
    use aethereal_data::{peek_envelope_kind, text};
    use alloc::vec;

    #[test]
    fn every_asset_kind_round_trips_through_its_own_envelope_kind_key() -> Result<(), AssetError> {
        // Catches two asset kinds colliding on one envelope KindKey, or decode_manifest failing to restore the exact
        // AssetKind and fields for every category.
        let kinds = [
            AssetKind::Character,
            AssetKind::Prop,
            AssetKind::Rig,
            AssetKind::Motion,
            AssetKind::Material,
            AssetKind::Scene,
            AssetKind::Terrain,
        ];
        for kind in kinds {
            let manifest = AssetManifest {
                id: AssetId(Digest::of(b"sample")),
                name: text!("Sample {kind:?}"),
                kind,
                tags: vec![text!("tag-a"), text!("tag-b")],
                rig_family: RigBinding::Family(RigFamily::Custom(text!("serpent"))),
                slots: AssetSlots { form: SlotFile::File(text!("form.bin")), ..AssetSlots::default() },
            };
            let bytes = encode_manifest(&manifest)?;
            let head = peek_envelope_kind(&bytes)?;
            assert_eq!(head.key, kind.manifest_kind_key());
            assert_eq!(AssetKind::from_manifest_key(head.key), Some(kind));
            assert_eq!(decode_manifest(&bytes)?, manifest);
        }

        let form_bytes = encode_slot(&form())?;
        assert_eq!(decode_manifest(&form_bytes), Err(AssetError::UnknownManifestKind(Form::KEY)));
        assert!(!AssetError::UnknownManifestKind(Form::KEY).is_outdated());

        Ok(())
    }

    #[test]
    fn manifest_to_json_renders_pretty_schema_driven_json() -> Result<(), AssetError> {
        // Catches manifest_to_json failing to render a binary Envelope manifest into human-readable JSON from its
        // embedded schema alone.
        let manifest = AssetManifest {
            id: AssetId(Digest::from_bytes([0; 32])),
            name: text!("ball"),
            kind: AssetKind::Prop,
            tags: vec![text!("round"), text!("small")],
            rig_family: RigBinding::Unrigged,
            slots: AssetSlots { form: SlotFile::File(text!("form.bin")), ..AssetSlots::default() },
        };
        let bytes = encode_manifest(&manifest)?;
        let json = manifest_to_json(&bytes, MOST_SLOT_BYTES)?;
        assert!(json.as_str().contains("\n  \"name\": \"ball\""));
        assert!(json.as_str().contains("\"form.bin\""));
        assert!(json.as_str().contains("\"round\""));

        Ok(())
    }

    #[test]
    fn a_bake_is_fresh_until_its_form_is_edited() -> Result<(), AssetError> {
        // Catches a bake that is drawn after its form has changed, or taken for fresh when unbaked.
        let mut edited = form();
        let before = encode_slot(&edited)?;
        edited.materials += 1;
        let after = encode_slot(&edited)?;

        let mut manifest = character_manifest();
        assert!(!manifest.is_bake_fresh(&before), "unbaked by default");
        manifest.slots.baked = BakedSlot::Baked { file: text!("baked.bin"), form_digest: Digest::of(&before) };
        assert!(manifest.is_bake_fresh(&before));
        assert!(!manifest.is_bake_fresh(&after), "the form was edited");
        manifest.slots.baked = BakedSlot::Unbaked;
        assert!(!manifest.is_bake_fresh(&before), "there is no bake");

        Ok(())
    }
}

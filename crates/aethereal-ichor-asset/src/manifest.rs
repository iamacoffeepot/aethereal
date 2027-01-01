//! What a bundle says of itself: the [`AssetManifest`], and its JSON.

use crate::AssetError;
use aethereal_data::{
    Budget, Digest, Key, Migrate, Plain, Schema, SchemaNodes, Str, from_bytes, from_json, text, to_bytes,
    to_json_pretty,
};
use alloc::vec::Vec;

/// The name a bundle's manifest is kept under. A directory that holds one is a bundle.
pub const MANIFEST_FILE: &str = "ichor.asset.json";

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

/// The files of a bundle. Each is named from the bundle's own directory, and none lies outside it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "ichor.asset.slots")]
pub struct AssetSlots {
    /// A `Form`.
    #[migrate(default)]
    pub form: Option<Str>,
    /// A `RigSpec`.
    #[migrate(default)]
    pub rig: Option<Str>,
    /// A `Likeness`.
    #[migrate(default)]
    pub likeness: Option<Str>,
    /// Its [`Materials`](crate::Materials).
    #[migrate(default)]
    pub materials: Option<Str>,
    /// `Sculpt`s worn with the form, each as [`Sculpt::to_file`](aethereal_ichor_mesh::Sculpt::to_file) writes it.
    #[migrate(default)]
    pub sculpts: Vec<Str>,
    /// How it moves.
    #[migrate(default)]
    pub motion: Option<Str>,
    /// What was baked of the form, kept to save baking it again.
    #[migrate(default)]
    pub baked: Option<Str>,
    /// The digest of the form's file that `baked` was made from.
    #[migrate(default)]
    pub baked_from: Option<Digest>,
}

impl AssetSlots {
    /// Every file that is named, in the order of the slots.
    pub fn files(&self) -> impl Iterator<Item = &Str> {
        let authored = [&self.form, &self.rig, &self.likeness, &self.materials].into_iter().flatten();
        let made = [&self.motion, &self.baked].into_iter().flatten();

        authored.chain(&self.sculpts).chain(made)
    }
}

/// What a bundle says of itself.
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
    #[migrate(default)]
    pub rig_family: Option<RigFamily>,
    /// Its files.
    #[migrate(nested, default)]
    pub slots: AssetSlots,
}

impl AssetManifest {
    /// Whether what is baked was made from the form's file as it now is, whose bytes are `form_bytes`. Nothing baked is
    /// not fresh, nor is a bake that does not say what it was made from.
    #[must_use]
    pub fn is_bake_fresh(&self, form_bytes: &[u8]) -> bool {
        let is_baked = self.slots.baked.is_some();
        is_baked && self.slots.baked_from == Some(Digest::of(form_bytes))
    }
}

/// The text a manifest is kept as: JSON laid out for people (ADR-0007), a member to a line, so that a change of one
/// shows as one line, and a line's end after the last.
///
/// # Errors
///
/// [`AssetError::Encode`] or [`AssetError::Json`] when the manifest holds more than plain data can count.
pub fn encode_manifest_json(manifest: &AssetManifest) -> Result<Str, AssetError> {
    let bytes = to_bytes(manifest)?;
    let schema = SchemaNodes::of(&AssetManifest::SHAPE);
    // The value is already in hand, and its text is no more than a few times as long.
    let json = to_json_pretty(&schema, &bytes, &mut Budget::new(usize::MAX))?;

    Ok(text!("{}\n", json.as_str()))
}

/// The manifest that `json` is the text of. A slot that is left out is empty.
///
/// # Errors
///
/// [`AssetError::Json`] saying where the text is not a manifest's.
pub fn decode_manifest_json(json: &str) -> Result<AssetManifest, AssetError> {
    let schema = SchemaNodes::of(&AssetManifest::SHAPE);
    let bytes = from_json(&schema, json, &mut Budget::for_json(json))?;

    Ok(from_bytes(&bytes, &mut Budget::for_json(json))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{character_manifest, form};
    use crate::{AssetError, encode_slot};
    use alloc::vec;

    #[test]
    fn a_manifest_comes_back_from_its_json_whatever_its_text_holds() -> Result<(), AssetError> {
        // Catches an indent put inside a string: one that holds brackets, commas, colons, an escaped quote, or a
        // backslash before its closing quote.
        let mut manifest = character_manifest();
        manifest.name = text!("a \"quoted\" {{name}}, [with]: marks\\");
        manifest.tags = vec![text!("\\\""), text!("lead"), text!("")];
        manifest.rig_family = Some(RigFamily::Custom(text!("ser{{pent")));

        assert_eq!(decode_manifest_json(&encode_manifest_json(&manifest)?)?, manifest);

        Ok(())
    }

    #[test]
    fn a_manifest_s_json_has_a_member_to_a_line() -> Result<(), AssetError> {
        // Catches a manifest written on one line, whose every change is a diff of the whole of it.
        // Tripwire: the text is kept in repositories, so a change of its layout rewrites every manifest there is.
        let manifest = AssetManifest {
            id: AssetId(Digest::from_bytes([0; 32])),
            name: text!("ball"),
            kind: AssetKind::Prop,
            tags: vec![text!("round"), text!("small")],
            rig_family: None,
            slots: AssetSlots { form: Some(text!("form.bin")), ..AssetSlots::default() },
        };
        let zeros = "0".repeat(64);
        let expected = [
            "{",
            &alloc::format!("  \"id\": \"{zeros}\","),
            "  \"kind\": \"Prop\",",
            "  \"name\": \"ball\",",
            "  \"rig_family\": null,",
            "  \"slots\": {",
            "    \"baked\": null,",
            "    \"baked_from\": null,",
            "    \"form\": \"form.bin\",",
            "    \"likeness\": null,",
            "    \"materials\": null,",
            "    \"motion\": null,",
            "    \"rig\": null,",
            "    \"sculpts\": []",
            "  },",
            "  \"tags\": [",
            "    \"round\",",
            "    \"small\"",
            "  ]",
            "}",
            "",
        ]
        .join("\n");

        assert_eq!(encode_manifest_json(&manifest)?.as_str(), expected);

        Ok(())
    }

    #[test]
    fn a_bake_is_fresh_until_its_form_is_edited() -> Result<(), AssetError> {
        // Catches a bake that is drawn after its form has changed, and one taken for fresh that says nothing of what it
        // was made from, or that is not there.
        let mut edited = form();
        let before = encode_slot(&edited)?;
        edited.materials += 1;
        let after = encode_slot(&edited)?;

        let mut manifest = character_manifest();
        manifest.slots.baked = Some(text!("baked.bin"));
        assert!(!manifest.is_bake_fresh(&before), "it does not say what it was made from");
        manifest.slots.baked_from = Some(Digest::of(&before));
        assert!(manifest.is_bake_fresh(&before));
        assert!(!manifest.is_bake_fresh(&after), "the form was edited");
        manifest.slots.baked = None;
        assert!(!manifest.is_bake_fresh(&before), "there is no bake");

        Ok(())
    }
}

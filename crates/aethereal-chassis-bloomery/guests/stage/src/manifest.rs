//! Typed stage inputs, the `bloomery.stages` WebAssembly custom section, manifest inspection, and deployed [`StageSet`]
//! (Bloomery ADR-0003).
//!
//! Mirroring `bloomery.programs`, `bloomery.views`, and `bloomery.reactors`, every stage crate compiles its exported
//! [`Stage`] declarations into the `bloomery.stages` custom section via [`crate::stages!`] without any external TOML
//! manifest. Hosts inspect [`StageBundleManifest`] directly from compiled `.wasm` bytes without instantiating the
//! module, cross-checking every declared stage against `aethereal.declared`.

use crate::{FileExtension, Stage, StagePlayback, ViewerMatcher, ViewerOrigin, ViewerSpec};
use aethereal_actor::section as declared;
use aethereal_bloomery_journal::{BYTES_PER_WRITTEN, Blob, Head, Ref, Symbol};
use aethereal_bloomery_program::{WasmError, read_wasm_section};
use aethereal_data::{
    Budget, DecodeError, EncodeError, FixedStr, IntoKinds, Kind, KindId, KindKey, KindName, Plain, Str, from_bytes,
    to_bytes,
};
use core::error::Error;
use core::fmt;
use core::marker::PhantomData;
use std::collections::{BTreeMap, BTreeSet};

/// The WebAssembly custom section holding a stage bundle's [`StageBundleManifest`] (Bloomery ADR-0003).
pub const STAGE_SECTION_NAME: &str = "bloomery.stages";

/// Maximum UTF-8 byte length of a [`Stage::LABEL`].
pub const MAX_STAGE_LABEL_BYTES: usize = 128;

/// Journal head pointing to the deployed [`StageSet`] (mirroring `reactors/active` for `ReactorSet`).
pub const ACTIVE_STAGES: Head<StageSet> = Head::new(Symbol::new("stages/active"));

/// Deployed stage `.wasm` bundles at [`ACTIVE_STAGES`] (Bloomery ADR-0003).
///
/// Stores only content-addressed `.wasm` [`Ref<Blob>`] entries; stage metadata is parsed directly from each module's
/// `bloomery.stages` and `aethereal.declared` custom sections so the set can never drift from its binaries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage_set")]
pub struct StageSet {
    /// Deployed stage `.wasm` bundles keyed by crate or bundle identifier.
    pub bundles: BTreeMap<FixedStr<64>, Ref<Blob>>,
}

/// Compile-time description of the typed input that launches a [`Stage`] (Bloomery ADR-0003).
///
/// Written into the `bloomery.stages` custom section by [`crate::stages!`] and decoded back as [`StageInputKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageInputSpec {
    /// Standalone stage (`type Input = ()`) launched directly from the Stages menu with no input target.
    Standalone,
    /// Opens any ADR-0063 framed or `Envelope`-wrapped typed blob whose header matches `KindKey::name(kind_name)`.
    BlobKind(&'static str),
    /// Opens any unframed file whose lowercase extension (without leading dot) matches.
    Extension(&'static str),
    /// Opens any self-describing ADR-0063 [`Envelope`](aethereal_data::Envelope) blob as a generic fallback.
    AnyEnvelope,
}

/// Marker trait for an unframed file extension used as [`Extension<T>`] in [`Stage::Input`].
pub trait ExtensionInput: 'static {
    /// Normalized lowercase file extension without a leading dot (for example `"wgsl"`).
    const EXTENSION: &'static str;
}

/// Zero-sized [`Stage::Input`] wrapper for an unframed file extension implementing [`ExtensionInput`].
pub struct Extension<T: ExtensionInput>(PhantomData<T>);

impl<T: ExtensionInput> IntoKinds for Extension<T> {
    type Kinds = Self;

    fn into_kinds(self) -> Self {
        self
    }
}

/// Zero-sized [`Stage::Input`] marker for a universal viewer matching any self-describing ADR-0063
/// [`Envelope`](aethereal_data::Envelope) blob (Bloomery ADR-0003, ADR-0004).
pub struct AnyEnvelope;

impl IntoKinds for AnyEnvelope {
    type Kinds = Self;

    fn into_kinds(self) -> Self {
        self
    }
}

mod sealed {
    use super::{AnyEnvelope, Extension, ExtensionInput};
    use aethereal_data::Kind;

    pub trait StageInputFormSealed {}

    impl StageInputFormSealed for () {}

    impl<K: Kind> StageInputFormSealed for (K,) {}

    impl<T: ExtensionInput> StageInputFormSealed for Extension<T> {}

    impl StageInputFormSealed for AnyEnvelope {}
}

/// Maps `<T as IntoKinds>::Kinds` onto its compile-time [`StageInputSpec`] (mirroring
/// `aethereal_bloomery_reactor::ConfigForm`):
/// - `type Input = ();` -> [`StageInputSpec::Standalone`]
/// - `type Input = MyBlob;` (any `Kind`) -> `StageInputSpec::BlobKind(MyBlob::NAME.as_str())`
/// - `type Input = Extension<MyExt>;` -> `StageInputSpec::Extension(MyExt::EXTENSION)`
/// - `type Input = AnyEnvelope;` -> [`StageInputSpec::AnyEnvelope`]
pub trait StageInputForm: sealed::StageInputFormSealed {
    /// Compile-time input trigger written into `bloomery.stages`.
    const SPEC: StageInputSpec;
}

impl StageInputForm for () {
    const SPEC: StageInputSpec = StageInputSpec::Standalone;
}

impl<K: Kind> StageInputForm for (K,) {
    const SPEC: StageInputSpec = StageInputSpec::BlobKind(KindName::of::<K>().as_str());
}

impl<T: ExtensionInput> StageInputForm for Extension<T> {
    const SPEC: StageInputSpec = StageInputSpec::Extension(T::EXTENSION);
}

impl StageInputForm for AnyEnvelope {
    const SPEC: StageInputSpec = StageInputSpec::AnyEnvelope;
}

/// Decoded input trigger declared by one stage in `bloomery.stages` (Bloomery ADR-0003).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.stage.input_kind")]
pub enum StageInputKind {
    /// Standalone launchable stage (`type Input = ()`).
    Standalone,
    /// ADR-0063 framed or `Envelope`-wrapped typed blob matching [`KindName`].
    BlobKind(KindName),
    /// Unframed file matching normalized lowercase [`FileExtension`].
    Extension(FileExtension),
    /// Any self-describing ADR-0063 [`Envelope`](aethereal_data::Envelope) blob.
    AnyEnvelope,
}

impl StageInputKind {
    /// Returns whether this stage launches standalone without a file target.
    #[must_use]
    pub const fn is_standalone(&self) -> bool {
        matches!(self, Self::Standalone)
    }

    /// Returns the 64-bit [`KindKey`] for a [`Self::BlobKind`] input, or `None` otherwise.
    #[must_use]
    pub fn blob_kind_key(&self) -> Option<KindKey> {
        match self {
            Self::BlobKind(name) => Some(KindKey::name(name)),
            Self::Standalone | Self::Extension(_) | Self::AnyEnvelope => None,
        }
    }

    /// Converts a file-backed input kind into its corresponding [`ViewerMatcher`], or `None` for
    /// [`StageInputKind::Standalone`].
    #[must_use]
    pub fn to_viewer_matcher(&self) -> Option<ViewerMatcher> {
        match self {
            Self::Standalone => None,
            Self::BlobKind(name) => Some(ViewerMatcher::Kind(KindKey::name(name))),
            Self::Extension(ext) => Some(ViewerMatcher::Extension(ext.clone())),
            Self::AnyEnvelope => Some(ViewerMatcher::AnyEnvelope),
        }
    }
}

/// Raw stage entry written into the `bloomery.stages` custom section by [`crate::stages!`].
///
/// Deliberately omits `supports_playback` so playback capability is always derived authoritatively from
/// `aethereal.declared` by [`read_stage_manifest`] and can never drift from actual actor behavior.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.section_entry")]
struct RawStageEntry {
    actor_kind: KindName,
    label: Str,
    input: StageInputKind,
    supports_probe_pin: bool,
}

/// Wire layout of the `bloomery.stages` WebAssembly custom section.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.section")]
struct RawStageSection {
    stages: Vec<RawStageEntry>,
}

/// Metadata for one exported [`Stage`] actor decoded from `bloomery.stages` and `aethereal.declared`
/// (Bloomery ADR-0003).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.manifest")]
pub struct StageManifest {
    /// Qualified Aethereal actor kind exported in the same module's `aethereal.declared` section.
    pub actor_kind: KindName,
    /// Human-readable display label shown in the Stages launcher and viewer pickers.
    pub label: Str,
    /// Typed input trigger determining how Bloomery launches this stage.
    pub input: StageInputKind,
    /// Whether this stage answers semantic [`ProbePin`](crate::ProbePin) requests on `:pin_N:` drops.
    pub supports_probe_pin: bool,
    /// Whether this stage declares a `#[tell]` handler for [`StagePlayback`] in `aethereal.declared`
    /// (Bloomery ADR-0003 §2.2, ADR-0007 §2.4).
    pub supports_playback: bool,
}

impl StageManifest {
    /// Returns whether this stage is a standalone launchable stage (`type Input = ()`).
    #[must_use]
    pub const fn is_standalone(&self) -> bool {
        self.input.is_standalone()
    }

    /// Converts a file- or bundle-backed stage manifest into a [`ViewerSpec`] for `origin`, returning `None` for
    /// standalone stages.
    #[must_use]
    pub fn to_viewer_spec(&self, origin: ViewerOrigin) -> Option<ViewerSpec> {
        let matcher = self.input.to_viewer_matcher()?;
        Some(ViewerSpec {
            actor_kind: self.actor_kind.clone(),
            label: self.label.clone(),
            matchers: vec![matcher],
            supports_probe_pin: self.supports_probe_pin,
            supports_playback: self.supports_playback,
            origin,
        })
    }
}

/// All stages declared by one compiled `.wasm` module's `bloomery.stages` section (Bloomery ADR-0003).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.stage.bundle_manifest")]
pub struct StageBundleManifest {
    /// Exported stages in declaration order.
    pub stages: Vec<StageManifest>,
}

impl StageBundleManifest {
    /// Finds the stage manifest matching `actor_kind`, if present.
    #[must_use]
    pub fn stage(&self, actor_kind: &KindName) -> Option<&StageManifest> {
        self.stages.iter().find(|entry| &entry.actor_kind == actor_kind)
    }

    /// Encodes the stage declarations in this manifest into the `bloomery.stages` custom-section wire payload.
    ///
    /// `supports_playback` is intentionally omitted from the section bytes because [`read_stage_manifest`] always
    /// derives it authoritatively from `aethereal.declared`.
    ///
    /// # Errors
    ///
    /// Returns [`EncodeError`] if plain encoding fails.
    pub fn to_section_bytes(&self) -> Result<Vec<u8>, EncodeError> {
        let raw = RawStageSection {
            stages: self
                .stages
                .iter()
                .map(|stage| RawStageEntry {
                    actor_kind: stage.actor_kind.clone(),
                    label: stage.label.clone(),
                    input: stage.input.clone(),
                    supports_probe_pin: stage.supports_probe_pin,
                })
                .collect(),
        };
        to_bytes(&raw)
    }
}

fn declared_handles_playback(made: &declared::Made) -> bool {
    let playback_id = KindId::of::<StagePlayback>();
    made.handlers.iter().any(|handled| {
        matches!(
            handled,
            declared::Handled::Kind { kind, name, answers: declared::Answers::Nothing }
                if *kind == playback_id && *name == StagePlayback::NAME
        )
    })
}

/// Why reading or validating a `.wasm` module's `bloomery.stages` section failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StageManifestError {
    /// The bytes are not a valid WebAssembly module or contain duplicate custom sections.
    Wasm(WasmError),
    /// The module has no `bloomery.stages` custom section.
    MissingSection,
    /// The `bloomery.stages` section bytes failed plain decoding.
    Decode(DecodeError),
    /// The module's `bloomery.stages` section lists zero stages.
    EmptyBundle,
    /// A declared stage has an empty or oversized label.
    InvalidLabel { actor_kind: KindName },
    /// A declared stage has an invalid unnormalized `Extension` input string.
    InvalidInput { actor_kind: KindName },
    /// Two stage entries in the same module share an `actor_kind`.
    RepeatedStage { actor_kind: KindName },
    /// The module has no `aethereal.declared` actor section.
    MissingDeclaredSection,
    /// The module's `aethereal.declared` section failed validation.
    InvalidDeclaredSection,
    /// A stage declared in `bloomery.stages` is not exported in `aethereal.declared`.
    UndeclaredActor { actor_kind: KindName },
}

impl fmt::Display for StageManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wasm(error) => write!(f, "invalid stage wasm module: {error}"),
            Self::MissingSection => write!(f, "wasm module is missing `{STAGE_SECTION_NAME}` custom section"),
            Self::Decode(error) => write!(f, "cannot decode `{STAGE_SECTION_NAME}` section: {error}"),
            Self::EmptyBundle => write!(f, "`{STAGE_SECTION_NAME}` section declares no stages"),
            Self::InvalidLabel { actor_kind } => {
                write!(f, "stage `{actor_kind}` has an empty or over-long label")
            }
            Self::InvalidInput { actor_kind } => {
                write!(f, "stage `{actor_kind}` declares an invalid input matcher")
            }
            Self::RepeatedStage { actor_kind } => {
                write!(f, "`{STAGE_SECTION_NAME}` declares stage `{actor_kind}` more than once")
            }
            Self::MissingDeclaredSection => {
                write!(f, "stage wasm module is missing `{}` section", declared::NAME)
            }
            Self::InvalidDeclaredSection => {
                write!(f, "stage wasm module has an invalid `{}` section", declared::NAME)
            }
            Self::UndeclaredActor { actor_kind } => {
                write!(f, "stage `{actor_kind}` in `{STAGE_SECTION_NAME}` is not exported in `{}`", declared::NAME)
            }
        }
    }
}

impl Error for StageManifestError {}

/// Reads and validates a `.wasm` module's `bloomery.stages` custom section without compiling or instantiating the
/// module, cross-checking every declared stage against `aethereal.declared` (Bloomery ADR-0003).
///
/// # Errors
///
/// Returns [`StageManifestError`] if the module is malformed, lacks `bloomery.stages` or `aethereal.declared`,
/// contains duplicate or invalid stage metadata, or names an actor not exported in `aethereal.declared`.
pub fn read_stage_manifest(wasm: &[u8]) -> Result<StageBundleManifest, StageManifestError> {
    let stage_bytes = read_wasm_section(wasm, STAGE_SECTION_NAME)
        .map_err(StageManifestError::Wasm)?
        .ok_or(StageManifestError::MissingSection)?;
    let mut stage_budget = Budget::new(stage_bytes.len().saturating_mul(BYTES_PER_WRITTEN).max(1024));
    let raw_section =
        from_bytes::<RawStageSection>(stage_bytes, &mut stage_budget).map_err(StageManifestError::Decode)?;

    if raw_section.stages.is_empty() {
        return Err(StageManifestError::EmptyBundle);
    }

    let declared_bytes = read_wasm_section(wasm, declared::NAME)
        .map_err(StageManifestError::Wasm)?
        .ok_or(StageManifestError::MissingDeclaredSection)?;
    let mut declared_budget = Budget::new(declared_bytes.len().saturating_mul(BYTES_PER_WRITTEN).max(4096));
    let declared_actors =
        declared::read(declared_bytes, &mut declared_budget).map_err(|_| StageManifestError::InvalidDeclaredSection)?;
    let declared_by_name: BTreeMap<&str, &declared::Made> =
        declared_actors.iter().map(|made| (made.name.as_str(), made)).collect();

    let mut seen = BTreeSet::new();
    let mut stages = Vec::with_capacity(raw_section.stages.len());
    for stage in raw_section.stages {
        if !seen.insert(stage.actor_kind.clone()) {
            return Err(StageManifestError::RepeatedStage { actor_kind: stage.actor_kind });
        }
        let label = stage.label.as_str().trim();
        if label.is_empty() || label.len() > MAX_STAGE_LABEL_BYTES {
            return Err(StageManifestError::InvalidLabel { actor_kind: stage.actor_kind });
        }
        match &stage.input {
            StageInputKind::Standalone | StageInputKind::BlobKind(_) | StageInputKind::AnyEnvelope => {}
            StageInputKind::Extension(ext) => {
                if FileExtension::parse(ext.as_str()).as_ref() != Some(ext) {
                    return Err(StageManifestError::InvalidInput { actor_kind: stage.actor_kind });
                }
            }
        }
        let Some(made) = declared_by_name.get(stage.actor_kind.as_str()) else {
            return Err(StageManifestError::UndeclaredActor { actor_kind: stage.actor_kind });
        };
        let supports_playback = declared_handles_playback(made);
        stages.push(StageManifest {
            actor_kind: stage.actor_kind,
            label: stage.label,
            input: stage.input,
            supports_probe_pin: stage.supports_probe_pin,
            supports_playback,
        });
    }

    Ok(StageBundleManifest { stages })
}

/// Compile-time `const` writer for the `bloomery.stages` WebAssembly custom section (invoked by [`crate::stages!`]).
#[doc(hidden)]
pub mod section {
    use super::{MAX_STAGE_LABEL_BYTES, Stage, StageInputForm, StageInputSpec};
    use crate::MAX_FILE_EXTENSION_BYTES;
    use aethereal_data::IntoKinds;
    use aethereal_data::KindName;
    use aethereal_data::constant::{count, put, same_text, text};

    /// Compile-time stage descriptor built from a concrete `S: Stage`.
    #[derive(Clone, Copy)]
    pub struct DeclaredStage {
        actor_kind: &'static str,
        label: &'static str,
        input: StageInputSpec,
        supports_probe_pin: bool,
    }

    impl DeclaredStage {
        /// Builds the compile-time stage descriptor for `S`.
        #[must_use]
        pub const fn of<S: Stage>() -> Self {
            Self {
                actor_kind: KindName::of::<S>().as_str(),
                label: S::LABEL,
                input: <<S::Input as IntoKinds>::Kinds as StageInputForm>::SPEC,
                supports_probe_pin: S::SUPPORTS_PROBE_PIN,
            }
        }
    }

    /// Returns whether no two declared stages share an `actor_kind`.
    #[must_use]
    pub const fn distinct(stages: &[&DeclaredStage]) -> bool {
        let mut one = 0;
        while one < stages.len() {
            let mut other = one + 1;
            while other < stages.len() {
                if same_text(stages[one].actor_kind, stages[other].actor_kind) {
                    return false;
                }
                other += 1;
            }
            one += 1;
        }
        true
    }

    const fn is_valid_lowercase_extension(raw: &str) -> bool {
        let bytes = raw.as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_FILE_EXTENSION_BYTES {
            return false;
        }
        let mut i = 0;
        while i < bytes.len() {
            let byte = bytes[i];
            if !(byte.is_ascii_lowercase() || byte.is_ascii_digit()) {
                return false;
            }
            i += 1;
        }
        true
    }

    const fn is_non_empty_trimmed(raw: &str) -> bool {
        let bytes = raw.as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_STAGE_LABEL_BYTES {
            return false;
        }
        let mut i = 0;
        while i < bytes.len() {
            if !bytes[i].is_ascii_whitespace() {
                return true;
            }
            i += 1;
        }
        false
    }

    /// Returns whether every declared stage has a valid label and valid normalized input trigger.
    #[must_use]
    pub const fn valid(stages: &[&DeclaredStage]) -> bool {
        if stages.is_empty() {
            return false;
        }
        let mut i = 0;
        while i < stages.len() {
            let stage = stages[i];
            if !is_non_empty_trimmed(stage.label) {
                return false;
            }
            let input_ok = match stage.input {
                StageInputSpec::Standalone | StageInputSpec::BlobKind(_) | StageInputSpec::AnyEnvelope => true,
                StageInputSpec::Extension(ext) => is_valid_lowercase_extension(ext),
            };
            if !input_ok {
                return false;
            }
            i += 1;
        }
        true
    }

    /// Exact byte length of the `bloomery.stages` section for `stages`.
    #[must_use]
    pub const fn len(stages: &[&DeclaredStage]) -> usize {
        write(stages, &mut [])
    }

    /// Encodes `stages` into a fixed-size `[u8; N]` matching [`super::StageBundleManifest`]'s plain layout.
    ///
    /// # Panics
    ///
    /// Panics at compile time when `N` does not equal [`len`].
    #[must_use]
    pub const fn bytes<const N: usize>(stages: &[&DeclaredStage]) -> [u8; N] {
        let mut out = [0; N];
        let written = write(stages, &mut out);
        assert!(written == N, "stage section bytes must match measured length");
        out
    }

    const fn write(stages: &[&DeclaredStage], out: &mut [u8]) -> usize {
        let mut at = count(out, 0, stages.len());
        let mut i = 0;
        while i < stages.len() {
            let stage = stages[i];
            at = text(out, at, stage.actor_kind);
            at = text(out, at, stage.label);
            at = match stage.input {
                StageInputSpec::Standalone => count(out, at, 0),
                StageInputSpec::BlobKind(name) => {
                    let at = count(out, at, 1);
                    text(out, at, name)
                }
                StageInputSpec::Extension(ext) => {
                    let at = count(out, at, 2);
                    text(out, at, ext)
                }
                StageInputSpec::AnyEnvelope => count(out, at, 3),
            };
            at = put(
                out,
                at,
                &[if stage.supports_probe_pin {
                    1
                } else {
                    0
                }],
            );
            i += 1;
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_actor::{Beginning, Declared, Fault, Turn, actor};
    use aethereal_data::{Plain, Str};

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage.test.sculpt_blob")]
    struct TestSculptBlob {
        vertices: u32,
    }

    struct WgslExtensionInput;
    impl ExtensionInput for WgslExtensionInput {
        const EXTENSION: &'static str = "wgsl";
    }

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.stage.test.standalone_cfg")]
    struct StandaloneCfg;

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.stage.test.standalone")]
    struct StandaloneStage;

    impl Stage for StandaloneStage {
        type Input = ();
        const LABEL: &'static str = "Standalone Test";

        fn title(&self) -> Str {
            Str::from_static(Self::LABEL)
        }
    }

    crate::stages!(StandaloneStage);

    #[actor(with(crate::stage))]
    impl StandaloneStage {
        fn begin(_: StandaloneCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            Ok(Self)
        }
    }

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.stage.test.sculpt_cfg")]
    struct SculptCfg;

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.stage.test.sculpt_stage")]
    struct SculptStage;

    impl Stage for SculptStage {
        type Input = TestSculptBlob;
        const LABEL: &'static str = "3D Sculpt";
        const SUPPORTS_PROBE_PIN: bool = true;

        fn title(&self) -> Str {
            Str::from_static(Self::LABEL)
        }
    }

    crate::stages!(SculptStage);

    #[actor(with(crate::stage))]
    impl SculptStage {
        fn begin(_: SculptCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            Ok(Self)
        }
    }

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.stage.test.wgsl_cfg")]
    struct WgslCfg;

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.stage.test.wgsl_stage")]
    struct WgslStage;

    impl Stage for WgslStage {
        type Input = Extension<WgslExtensionInput>;
        const LABEL: &'static str = "Shader Inspector";

        fn title(&self) -> Str {
            Str::from_static(Self::LABEL)
        }
    }

    crate::stages!(WgslStage);

    #[actor(with(crate::stage))]
    impl WgslStage {
        fn begin(_: WgslCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            Ok(Self)
        }
    }

    fn write_leb128(mut value: usize, out: &mut Vec<u8>) {
        loop {
            let mut byte = (value & 0x7f).to_le_bytes()[0];
            value >>= 7;
            if value != 0 {
                byte |= 0x80;
            }
            out.push(byte);
            if value == 0 {
                break;
            }
        }
    }

    fn append_custom_section(wasm: &mut Vec<u8>, name: &str, payload: &[u8]) {
        wasm.push(0); // custom section id
        let mut body = Vec::new();
        write_leb128(name.len(), &mut body);
        body.extend_from_slice(name.as_bytes());
        body.extend_from_slice(payload);
        write_leb128(body.len(), wasm);
        wasm.extend_from_slice(&body);
    }

    fn minimal_wasm_with_sections(sections: &[(&str, &[u8])]) -> Vec<u8> {
        let mut wasm = b"\0asm\x01\0\0\0".to_vec();
        for &(name, payload) in sections {
            append_custom_section(&mut wasm, name, payload);
        }
        wasm
    }

    #[test]
    fn const_stage_section_round_trips_all_input_variants_and_validates_against_declared() {
        // Catches wire-layout drift between `section::bytes` and `Plain` `StageBundleManifest`, missing
        // `aethereal.declared` cross-checks, or broken `to_viewer_spec` conversion (Bloomery ADR-0003).
        const STAGES: &[&section::DeclaredStage] = &[
            &section::DeclaredStage::of::<StandaloneStage>(),
            &section::DeclaredStage::of::<SculptStage>(),
            &section::DeclaredStage::of::<WgslStage>(),
        ];
        const STAGE_LEN: usize = section::len(STAGES);
        const STAGE_BYTES: [u8; STAGE_LEN] = section::bytes::<STAGE_LEN>(STAGES);

        const ACTORS: &[&Declared] =
            &[Declared::of::<StandaloneStage>(), Declared::of::<SculptStage>(), Declared::of::<WgslStage>()];
        const ROOM: usize = declared::room(ACTORS);
        const DECL_LEN: usize = declared::len::<ROOM>(ACTORS);
        const DECL_BYTES: [u8; DECL_LEN] = declared::bytes::<DECL_LEN, ROOM>(ACTORS);

        assert!(section::distinct(STAGES));
        assert!(section::valid(STAGES));
        let wasm = minimal_wasm_with_sections(&[(declared::NAME, &DECL_BYTES), (STAGE_SECTION_NAME, &STAGE_BYTES)]);
        let parsed = read_stage_manifest(&wasm).expect("valid stage bundle manifest");
        assert_eq!(parsed.stages.len(), 3);

        let standalone = parsed.stage(&StandaloneStage::NAME).expect("standalone stage");
        assert!(standalone.is_standalone());
        assert_eq!(standalone.label.as_str(), "Standalone Test");
        assert!(!standalone.supports_probe_pin);
        assert!(!standalone.supports_playback);
        assert!(standalone.to_viewer_spec(ViewerOrigin::Studio).is_none());

        let sculpt = parsed.stage(&SculptStage::NAME).expect("sculpt stage");
        assert_eq!(sculpt.input, StageInputKind::BlobKind(TestSculptBlob::NAME));
        assert_eq!(sculpt.input.blob_kind_key(), Some(TestSculptBlob::KEY));
        assert!(sculpt.supports_probe_pin);
        assert!(!sculpt.supports_playback);
        let sculpt_spec = sculpt.to_viewer_spec(ViewerOrigin::Studio).expect("viewer spec");
        assert_eq!(sculpt_spec.matchers, vec![ViewerMatcher::Kind(TestSculptBlob::KEY)]);
        assert!(!sculpt_spec.supports_playback);

        let wgsl = parsed.stage(&WgslStage::NAME).expect("wgsl stage");
        assert_eq!(wgsl.input, StageInputKind::Extension(FileExtension::parse("wgsl").expect("ext")));
        assert!(!wgsl.supports_probe_pin);
        assert!(!wgsl.supports_playback);
    }

    #[test]
    fn read_stage_manifest_rejects_undeclared_actor_duplicates_and_missing_sections() {
        // Catches a `.wasm` claiming a stage not exported in `aethereal.declared`, duplicate stage entries,
        // or missing custom sections passing silently (Bloomery ADR-0003).
        const STAGES: &[&section::DeclaredStage] =
            &[&section::DeclaredStage::of::<StandaloneStage>(), &section::DeclaredStage::of::<SculptStage>()];
        const STAGE_LEN: usize = section::len(STAGES);
        const STAGE_BYTES: [u8; STAGE_LEN] = section::bytes::<STAGE_LEN>(STAGES);

        const ONLY_ONE: &[&Declared] = &[Declared::of::<StandaloneStage>()];
        const ROOM: usize = declared::room(ONLY_ONE);
        const DECL_LEN: usize = declared::len::<ROOM>(ONLY_ONE);
        const DECL_BYTES: [u8; DECL_LEN] = declared::bytes::<DECL_LEN, ROOM>(ONLY_ONE);

        // Missing bloomery.stages section.
        let empty_wasm = minimal_wasm_with_sections(&[]);
        assert_eq!(read_stage_manifest(&empty_wasm), Err(StageManifestError::MissingSection));

        // Missing aethereal.declared section.
        let no_declared = minimal_wasm_with_sections(&[(STAGE_SECTION_NAME, &STAGE_BYTES)]);
        assert_eq!(read_stage_manifest(&no_declared), Err(StageManifestError::MissingDeclaredSection));

        // Only StandaloneStage declared in aethereal.declared -> SculptStage must be rejected as UndeclaredActor.
        let partial_wasm =
            minimal_wasm_with_sections(&[(declared::NAME, &DECL_BYTES), (STAGE_SECTION_NAME, &STAGE_BYTES)]);
        assert_eq!(
            read_stage_manifest(&partial_wasm),
            Err(StageManifestError::UndeclaredActor { actor_kind: SculptStage::NAME })
        );

        // Duplicate stage entries rejected.
        let dup_manifest = StageBundleManifest {
            stages: vec![
                StageManifest {
                    actor_kind: StandaloneStage::NAME,
                    label: Str::from_static("First"),
                    input: StageInputKind::Standalone,
                    supports_probe_pin: false,
                    supports_playback: false,
                },
                StageManifest {
                    actor_kind: StandaloneStage::NAME,
                    label: Str::from_static("Second"),
                    input: StageInputKind::Standalone,
                    supports_probe_pin: false,
                    supports_playback: false,
                },
            ],
        };
        let dup_bytes = dup_manifest.to_section_bytes().expect("encode dup manifest");
        let dup_wasm = minimal_wasm_with_sections(&[(declared::NAME, &DECL_BYTES), (STAGE_SECTION_NAME, &dup_bytes)]);
        assert_eq!(
            read_stage_manifest(&dup_wasm),
            Err(StageManifestError::RepeatedStage { actor_kind: StandaloneStage::NAME })
        );
    }

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.stage.test.stacked_cfg")]
    struct StackedCfg;

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.stage.test.stacked_stage")]
    struct StackedStage {
        active: bool,
    }

    #[crate::stage(crate = crate, label = "Stacked Sculpt", input = TestSculptBlob, probe_pin)]
    #[actor]
    impl StackedStage {
        fn begin(_: StackedCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            Ok(Self { active: false })
        }

        #[stage]
        fn active(&self) -> bool {
            self.active
        }

        #[stage]
        fn on_active(&mut self, active: bool) {
            self.active = active;
        }
    }

    #[test]
    fn stacked_stage_attribute_unifies_actor_stage_trait_and_section_declaration() {
        // Catches broken `#[stage(...)]` stacking over `#[actor]`, missing `with(stage)` injection,
        // or dropped `input` / `probe_pin` / `label` propagation (Bloomery ADR-0003).
        use crate::StageActor;
        use aethereal_actor::Conforms;

        fn assert_stage_actor<T: Conforms<StageActor>>() {}
        const STAGES: &[&section::DeclaredStage] = &[&section::DeclaredStage::of::<StackedStage>()];
        const STAGE_LEN: usize = section::len(STAGES);
        const STAGE_BYTES: [u8; STAGE_LEN] = section::bytes::<STAGE_LEN>(STAGES);

        const ACTORS: &[&Declared] = &[Declared::of::<StackedStage>()];
        const ROOM: usize = declared::room(ACTORS);
        const DECL_LEN: usize = declared::len::<ROOM>(ACTORS);
        const DECL_BYTES: [u8; DECL_LEN] = declared::bytes::<DECL_LEN, ROOM>(ACTORS);

        assert_stage_actor::<StackedStage>();
        let wasm = minimal_wasm_with_sections(&[(declared::NAME, &DECL_BYTES), (STAGE_SECTION_NAME, &STAGE_BYTES)]);
        let parsed = read_stage_manifest(&wasm).expect("stacked stage manifest decodes and validates");
        assert_eq!(parsed.stages.len(), 1);
        assert_eq!(parsed.stages[0].actor_kind, StackedStage::NAME);
        assert_eq!(parsed.stages[0].label.as_str(), "Stacked Sculpt");
        assert_eq!(parsed.stages[0].input, StageInputKind::BlobKind(TestSculptBlob::NAME));
        assert!(parsed.stages[0].supports_probe_pin);
        assert!(!parsed.stages[0].supports_playback);
    }

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.stage.test.playback_cfg")]
    struct PlaybackCfg;

    #[derive(Debug, Clone, Plain)]
    #[kind(name = "bloomery.stage.test.playback_stage")]
    struct PlaybackTestStage {
        paused: bool,
        ticks: u64,
    }

    #[crate::stage(crate = crate, label = "Playable Stage")]
    #[actor]
    impl PlaybackTestStage {
        fn begin(_: PlaybackCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            Ok(Self { paused: false, ticks: 0 })
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_playback(&mut self, playback: StagePlayback, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
            match playback {
                StagePlayback::SetPaused(paused) => self.paused = paused,
                StagePlayback::StepFrames(frames) => self.ticks = self.ticks.saturating_add(u64::from(frames)),
            }
            Ok(())
        }
    }

    #[test]
    fn read_stage_manifest_derives_supports_playback_strictly_from_aethereal_declared() {
        // Catches `read_stage_manifest` failing to inspect `aethereal.declared` for `StagePlayback` handlers or
        // allowing a forged `bloomery.stages` flag to override `aethereal.declared` (Bloomery ADR-0003 §2.2).
        use crate::PlaybackStage;
        use aethereal_actor::Conforms;

        fn assert_playback_stage<T: Conforms<PlaybackStage>>() {}
        assert_playback_stage::<PlaybackTestStage>();

        const STAGES: &[&section::DeclaredStage] =
            &[&section::DeclaredStage::of::<PlaybackTestStage>(), &section::DeclaredStage::of::<StandaloneStage>()];
        const STAGE_LEN: usize = section::len(STAGES);
        const STAGE_BYTES: [u8; STAGE_LEN] = section::bytes::<STAGE_LEN>(STAGES);

        const ACTORS: &[&Declared] = &[Declared::of::<PlaybackTestStage>(), Declared::of::<StandaloneStage>()];
        const ROOM: usize = declared::room(ACTORS);
        const DECL_LEN: usize = declared::len::<ROOM>(ACTORS);
        const DECL_BYTES: [u8; DECL_LEN] = declared::bytes::<DECL_LEN, ROOM>(ACTORS);

        let wasm = minimal_wasm_with_sections(&[(declared::NAME, &DECL_BYTES), (STAGE_SECTION_NAME, &STAGE_BYTES)]);
        let parsed = read_stage_manifest(&wasm).expect("valid mixed playback/static stage bundle");

        let playable = parsed.stage(&PlaybackTestStage::NAME).expect("playable stage");
        assert!(playable.supports_playback, "stage handling StagePlayback must report supports_playback = true");

        let static_stage = parsed.stage(&StandaloneStage::NAME).expect("static stage");
        assert!(!static_stage.supports_playback, "stage omitting StagePlayback must report supports_playback = false");

        // Even if a caller builds a `StageBundleManifest` claiming `supports_playback: true` for `StandaloneStage`,
        // `to_section_bytes` omits the boolean and `read_stage_manifest` always derives `false` from `aethereal.declared`.
        let forged = StageBundleManifest {
            stages: vec![StageManifest {
                actor_kind: StandaloneStage::NAME,
                label: Str::from_static("Claimed Playable"),
                input: StageInputKind::Standalone,
                supports_probe_pin: false,
                supports_playback: true,
            }],
        };
        let forged_bytes = forged.to_section_bytes().expect("encode section bytes");
        let forged_wasm =
            minimal_wasm_with_sections(&[(declared::NAME, &DECL_BYTES), (STAGE_SECTION_NAME, &forged_bytes)]);
        let decoded = read_stage_manifest(&forged_wasm).expect("forged section decodes cleanly");
        assert!(!decoded.stages[0].supports_playback, "supports_playback must come strictly from aethereal.declared");
    }
}

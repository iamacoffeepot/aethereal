//! A bundle's manifest: what each program in a compiled `.wasm` declares, read from its `mobius.programs` section
//! without compiling or instantiating it (ADR-0064, §5).

mod wasm;

pub use wasm::{WasmError, read_wasm_section};

use crate::{Mode, Program, ProgramName};
use aethereal_data::{Budget, DecodeError, KindKey, Plain, from_bytes};
use aethereal_mobius_journal::KindSchema;
use aethereal_mobius_journal::framing::BYTES_PER_WRITTEN;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// The name of the custom section a bundle's manifest is written in.
pub const SECTION_NAME: &str = "mobius.programs";

/// What a bundle declares: each program it holds (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct BundleManifest {
    /// Its programs, in the order its `bundle!` lists them.
    pub programs: Vec<ProgramManifest>,
}

impl BundleManifest {
    /// The program named `name`.
    #[must_use]
    pub fn program(&self, name: &ProgramName) -> Option<&ProgramManifest> {
        self.programs.iter().find(|program| program.name == *name)
    }
}

/// What one program declares: its name, its mode, what it does, the kinds it takes and makes (described so a reader
/// compiled without them reads them), and the request kind keys of the effects it may call (ADR-0064).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct ProgramManifest {
    /// Its name in its bundle.
    pub name: ProgramName,
    /// Its determinism contract.
    pub mode: Mode,
    /// What it does.
    pub doc: String,
    /// The kind it runs on.
    pub input: KindSchema,
    /// The kind it makes.
    pub result: KindSchema,
    /// The request [`KindKey`]s of the effects this program declares it may call (always empty for [`Mode::Pure`]).
    pub effects: Vec<KindKey>,
}

impl ProgramManifest {
    /// What `P` declares.
    #[must_use]
    pub fn of<P: Program>() -> Self {
        let mut effects = Vec::new();
        for &key in <P::Mode as crate::ProgramMode>::EFFECTS {
            if !effects.contains(&key) {
                effects.push(key);
            }
        }
        Self {
            name: P::NAME,
            mode: <P::Mode as crate::ProgramMode>::MODE,
            doc: String::from(P::DOC),
            input: KindSchema::of::<P::Input>(),
            result: KindSchema::of::<P::Result>(),
            effects,
        }
    }
}

/// The manifest the `.wasm` bytes `wasm` declare in their `mobius.programs` section: refused when the bytes are not
/// a module, the section is missing or does not read, a kind's description does not describe the kind it names, or two
/// programs share a name (ADR-0064).
///
/// # Errors
///
/// The first of those the bytes break.
pub fn read_manifest(wasm: &[u8]) -> Result<BundleManifest, ManifestError> {
    let section = read_wasm_section(wasm, SECTION_NAME)?.ok_or(ManifestError::Missing)?;
    let manifest =
        from_bytes::<BundleManifest>(section, &mut Budget::new(section.len().saturating_mul(BYTES_PER_WRITTEN)))
            .map_err(ManifestError::Undecodable)?;
    let misstated = manifest.programs.iter().find(|program| {
        let input_consistent = program.input.is_consistent();
        let result_consistent = program.result.is_consistent();
        let effects_consistent = program.mode != Mode::Pure || program.effects.is_empty();

        !(input_consistent && result_consistent && effects_consistent)
    });
    if let Some(program) = misstated {
        return Err(ManifestError::Misstated { program: program.name });
    }

    let mut named = BTreeSet::new();
    let repeated = manifest.programs.iter().find(|program| !named.insert(program.name));
    if let Some(program) = repeated {
        return Err(ManifestError::Repeated { program: program.name });
    }

    Ok(manifest)
}

/// Why a bundle's manifest is not read (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestError {
    /// The bytes are not a module, or its sections do not read.
    Wasm(WasmError),
    /// The module has no `mobius.programs` section.
    Missing,
    /// The section does not read as a manifest.
    Undecodable(DecodeError),
    /// A program's input or result description does not describe the kind it names, or a pure program declares effects.
    Misstated {
        /// The program.
        program: ProgramName,
    },
    /// Two programs share a name.
    Repeated {
        /// The name.
        program: ProgramName,
    },
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Wasm(error) => error.fmt(f),
            Self::Missing => write!(f, "the module has no `{SECTION_NAME}` section"),
            Self::Undecodable(error) => write!(f, "the `{SECTION_NAME}` section does not read: {error}"),
            Self::Misstated { program } => {
                write!(f, "program {program} describes a kind it takes or makes as another")
            }
            Self::Repeated { program } => write!(f, "two programs are named {program}"),
        }
    }
}

impl Error for ManifestError {}

impl From<WasmError> for ManifestError {
    fn from(error: WasmError) -> Self {
        Self::Wasm(error)
    }
}

#[cfg(test)]
mod tests;

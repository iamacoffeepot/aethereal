//! The libraries a crate of a plan is compiled and linked against.

use super::Plan;
use super::crates::CrateStage;
use crate::sabi::{Unready, library_set, one_library, to_sabi};
use aethereal_data::{Digest, Str, text};
use alloc::vec::Vec;
use sabi_contracts::{Library, LibraryCode, LibrarySet, Ref};

/// What a workspace library brings beside its metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Code {
    /// No objects, as a crate is compiled against it before its units are emitted: what a crate is compiled against
    /// does not hang on how far its libraries have got, as Sabi's own pipeline compiles it.
    Compiling,
    /// Its objects, as a crate is linked with it.
    Linking,
}

impl Plan {
    /// The set the crate at `position` is compiled, or linked as `code` says, against: every crate of the base layer,
    /// the prebuilt ones it names with the names it gives them, and every crate of the graph it reaches, those it names
    /// directly with theirs.
    pub(super) fn library_set(&self, position: usize, code: Code) -> Result<LibrarySet, Unready> {
        let krate = &self.crates[position];
        let mut libraries = Vec::new();
        for (crate_name, set) in &self.sysroot {
            libraries.push(self.prebuilt(crate_name, *set)?);
        }
        for (crate_name, set) in &self.prebuilt {
            let mut library = self.prebuilt(crate_name, *set)?;
            let named = krate.prebuilt_deps.iter().find(|(name, _)| name == crate_name);
            if let Some((_, extern_name)) = named {
                library.extern_name = Some(extern_name.as_str().into());
            }
            libraries.push(library);
        }
        for &reached in &krate.reaches {
            let reached = usize::try_from(reached).unwrap_or(usize::MAX);
            let named = krate.deps.iter().find(|(dep, _)| usize::try_from(*dep).ok() == Some(reached));
            libraries.push(self.workspace_library(reached, named.map(|(_, extern_name)| extern_name), code)?);
        }

        Ok(library_set(libraries))
    }

    /// The prebuilt library `crate_name`, alone in the framed set `set`.
    fn prebuilt(&self, crate_name: &Str, set: Digest) -> Result<Library, Unready> {
        let set = self.store.kind::<LibrarySet>(Ref::new(to_sabi(set)))?;

        one_library(set, crate_name).map_err(Unready::Broken)
    }

    /// The crate at `position` as a library, named `extern_name` by the crate using it.
    fn workspace_library(&self, position: usize, extern_name: Option<&Str>, code: Code) -> Result<Library, Unready> {
        let krate = &self.crates[position];
        let code = match (&krate.stage, code) {
            (CrateStage::Macro { program, .. }, _) => LibraryCode::ProcMacro { program: Ref::new(to_sabi(*program)) },
            (CrateStage::Packed { objects, .. }, Code::Linking) => {
                LibraryCode::Objects { objects: objects.iter().map(|object| Ref::new(to_sabi(*object))).collect() }
            }
            (_, Code::Compiling) => LibraryCode::Objects { objects: Vec::new() },
            (_, Code::Linking) => {
                return Err(Unready::Broken(text!("`{}` is linked before it is packed", krate.rustc_name)));
            }
        };
        let Some(compiled) = krate.stage.compiled() else {
            return Err(Unready::Broken(text!("`{}` is used before it compiled", krate.rustc_name)));
        };

        Ok(Library {
            crate_name: krate.rustc_name.as_str().into(),
            extern_name: extern_name.map(|name| name.as_str().into()),
            metadata: Ref::new(to_sabi(compiled.metadata)),
            code,
            source: Some(Ref::new(to_sabi(krate.source))),
        })
    }
}

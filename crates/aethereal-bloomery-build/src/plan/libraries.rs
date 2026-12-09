//! The libraries a crate of a plan is compiled and linked against.

use super::Plan;
use super::crates::CrateStage;
use crate::PrebuiltLibrary;
use crate::sabi::{Unready, library_set, one_library, to_sabi};
use aethereal_data::{Str, text};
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
    /// The set the crate at `position` is compiled, or linked as `code` says, against: every crate of the sysroot, every
    /// prebuilt crate no crate of the build shadows, those it names with the names it gives them, and every crate of the
    /// graph it reaches, those it names directly with theirs.
    ///
    /// A prebuilt crate it does not name is in the set unnamed, as rustc finds a crate its dependencies were compiled
    /// against by its metadata: two versions of one crate are told apart there, and only the libraries rustc says it
    /// linked are linked, so a procedural macro, whose program runs as a crate is analysed, brings no objects.
    pub(super) fn library_set(&self, position: usize, code: Code) -> Result<LibrarySet, Unready> {
        let krate = &self.crates[position];
        let mut libraries = Vec::new();
        for library in &self.sysroot {
            libraries.push(self.prebuilt(library)?);
        }
        for prebuilt in &self.prebuilt {
            let mut library = self.prebuilt(prebuilt)?;
            let named = krate.prebuilt_deps.iter().find(|(set, _)| *set == prebuilt.set);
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

    /// The prebuilt library `prebuilt`, alone in its framed set.
    fn prebuilt(&self, prebuilt: &PrebuiltLibrary) -> Result<Library, Unready> {
        let set = self.store.kind::<LibrarySet>(Ref::new(to_sabi(prebuilt.set)))?;

        one_library(set, &prebuilt.crate_name).map_err(Unready::Broken)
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

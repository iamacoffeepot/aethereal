//! The libraries a crate of a plan is compiled and linked against.

use super::Plan;
use super::crates::CrateStage;
use crate::sabi::{Unready, library_set, one_library, to_sabi};
use crate::{CrateType, PrebuiltLibrary, SabiBlob, TEST_HARNESS_CRATE_NAME, TestHarness};
use aethereal_data::{Str, text};
use alloc::vec::Vec;
use sabi_contracts::{Library, LibraryCode, LibrarySet, Ref};

/// What a library brings beside its metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Code {
    /// No objects, as a crate is compiled against it before its units are emitted: an analysis reads a library's
    /// metadata and runs a procedural macro's program, and never opens an object. What a crate is compiled against
    /// does not hang on how far its libraries have got, as Sabi's own pipeline compiles it, and a run's store holds
    /// none of the sysroot's or the prebuilt crates' objects, hundreds of mebibytes it would read and lay out for
    /// nothing.
    Compiling,
    /// Its objects, as a crate is linked with it.
    Linking,
}

/// The libraries of a set as they are read, and every artifact still in the journal that reading them needs, so all
/// are read at once rather than one round trip a library.
#[derive(Debug, Default)]
struct Gathered {
    libraries: Vec<Library>,
    fetch: Vec<SabiBlob>,
}

impl Gathered {
    /// Takes the library `read` came to, or what it needs fetched.
    ///
    /// # Errors
    ///
    /// [`Unready::Broken`] when it breaks Sabi's contract.
    fn take(&mut self, read: Result<Library, Unready>) -> Result<(), Unready> {
        match read {
            Ok(library) => self.libraries.push(library),
            Err(Unready::Fetch(fetch)) => self.fetch.extend(fetch),
            Err(Unready::Broken(detail)) => return Err(Unready::Broken(detail)),
        }

        Ok(())
    }

    /// The set of every library taken.
    ///
    /// # Errors
    ///
    /// [`Unready::Fetch`] naming every artifact any library needs read first.
    fn into_set(self) -> Result<LibrarySet, Unready> {
        if !self.fetch.is_empty() {
            return Err(Unready::Fetch(self.fetch));
        }

        Ok(library_set(self.libraries))
    }
}

impl Plan {
    /// The set the crate at `position` is compiled, or linked as `code` says, against: every crate of the sysroot, every
    /// prebuilt crate no crate of the build shadows, those it names with the names it gives them, and every crate of the
    /// graph it reaches, those it names directly with theirs. Compiled against, no library brings its objects.
    ///
    /// A prebuilt crate it does not name is in the set unnamed, as rustc finds a crate its dependencies were compiled
    /// against by its metadata: two versions of one crate are told apart there, and only the libraries rustc says it
    /// linked are linked, so a procedural macro, whose program runs as a crate is analysed, brings no objects.
    ///
    /// # Errors
    ///
    /// [`Unready::Fetch`] naming every prebuilt set still in the journal, all at once; [`Unready::Broken`] when a
    /// library breaks Sabi's contract or is used before it is ready.
    pub(super) fn library_set(&self, position: usize, code: Code) -> Result<LibrarySet, Unready> {
        let krate = &self.crates[position];
        let mut gathered = Gathered::default();
        let is_test = krate.crate_type == CrateType::Test;
        for library in &self.sysroot {
            if is_test && library.crate_name == TEST_HARNESS_CRATE_NAME {
                continue;
            }
            gathered.take(self.prebuilt(library, None, code))?;
        }
        if is_test {
            let TestHarness::Present(harness) = &self.test_harness else {
                return Err(Unready::Broken(text!("the base layer holds no wasm32 test harness (`test`)")));
            };
            gathered.take(self.prebuilt(harness, None, code))?;
        }
        for prebuilt in &self.prebuilt {
            let named = krate.prebuilt_deps.iter().find(|(set, _)| *set == prebuilt.set);
            gathered.take(self.prebuilt(prebuilt, named.map(|(_, extern_name)| extern_name), code))?;
        }
        for &reached in &krate.reaches {
            let reached = usize::try_from(reached).unwrap_or(usize::MAX);
            let named = krate.deps.iter().find(|(dep, _)| usize::try_from(*dep).ok() == Some(reached));
            gathered.take(self.workspace_library(reached, named.map(|(_, extern_name)| extern_name), code))?;
        }

        gathered.into_set()
    }

    /// The prebuilt library `prebuilt`, alone in its framed set, named `extern_name` by the crate using it, and
    /// bringing its objects only when `code` links with it: a procedural macro's program it brings either way.
    fn prebuilt(&self, prebuilt: &PrebuiltLibrary, extern_name: Option<&Str>, code: Code) -> Result<Library, Unready> {
        let set = self.store.kind::<LibrarySet>(Ref::new(to_sabi(prebuilt.set)))?;
        let mut library = one_library(set, &prebuilt.crate_name).map_err(Unready::Broken)?;
        if let Some(extern_name) = extern_name {
            library.extern_name = Some(extern_name.as_str().into());
        }

        if code == Code::Compiling
            && let LibraryCode::Objects { objects } = &mut library.code
        {
            objects.clear();
        }

        Ok(library)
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

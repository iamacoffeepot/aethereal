//! The libraries a crate is compiled and linked against, as Sabi's `LibrarySet`.

use aethereal_data::{Str, text};
use alloc::vec::Vec;
use sabi_contracts::{Library, LibrarySet};

/// The set of `libraries`, in the order Sabi's contract holds them: by crate name, then by metadata digest, with a
/// library given twice alike kept once.
#[must_use]
pub fn library_set(mut libraries: Vec<Library>) -> LibrarySet {
    libraries.sort_by(|first, second| {
        let first_key = (first.crate_name.as_bytes(), first.metadata.digest());
        first_key.cmp(&(second.crate_name.as_bytes(), second.metadata.digest()))
    });
    libraries.dedup();

    LibrarySet { libraries }
}

/// The library named `crate_name` that `set` holds alone, as a prebuilt crate is packed.
///
/// # Errors
///
/// Why the set is not that: it holds another number of libraries, or one of another name.
pub fn one_library(set: LibrarySet, crate_name: &str) -> Result<Library, Str> {
    let count = set.libraries.len();
    let Ok([library]) = <[Library; 1]>::try_from(set.libraries) else {
        return Err(text!("the set of the prebuilt `{crate_name}` holds {count} libraries, not one"));
    };
    if library.crate_name != crate_name {
        return Err(text!("the set of the prebuilt `{crate_name}` holds `{}`", library.crate_name));
    }

    Ok(library)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::library;
    use alloc::vec;
    use sabi_contracts::frame;

    #[test]
    fn a_set_is_sorted_as_sabi_refuses_otherwise_and_holds_a_repeated_library_once() {
        // Catches a set framed in the order its libraries were gathered, which Sabi's contract refuses, and a crate of
        // the sysroot that a build also names given twice.
        let set = library_set(vec![library("zeta", b"z"), library("alpha", b"a"), library("zeta", b"z")]);

        let names: Vec<&str> = set.libraries.iter().map(|library| library.crate_name.as_str()).collect();
        assert_eq!(names, ["alpha", "zeta"]);
        assert!(frame(&set).is_ok());
    }

    #[test]
    fn a_prebuilt_set_must_hold_its_crate_alone() {
        // Catches a base layer whose entry names a set of several crates, which would bring crates a graph never named.
        assert!(one_library(LibrarySet { libraries: vec![library("core", b"c")] }, "core").is_ok());
        assert!(one_library(LibrarySet { libraries: vec![library("core", b"c")] }, "alloc").is_err());
        let two = LibrarySet { libraries: vec![library("alloc", b"a"), library("core", b"c")] };
        assert!(one_library(two, "core").is_err());
    }
}

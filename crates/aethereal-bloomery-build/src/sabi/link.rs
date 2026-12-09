//! What a build hands `link.wasm`, and what it reads of its answer.

use super::SabiStore;
use super::store::Unready;
use alloc::string::String;
use alloc::vec::Vec;
use sabi_contracts::{
    LinkDirectives, LinkInput, LinkLibraries, LinkOutcome, LinkOutput, LinkResult, Module, Object, Options, Ref,
};

/// The input that links the crate whose units became `objects`, with `libraries`, as `directives` and `options` say.
///
/// The base layer holds no native library, so every one the directives name is missing: Sabi's link then fails with
/// rustc's own error for it, as natively a library not found does.
#[must_use]
pub fn link_input(
    output: LinkOutput,
    objects: Vec<Ref<Object>>,
    libraries: Ref<LinkLibraries>,
    directives: LinkDirectives,
    options: Ref<Options>,
) -> LinkInput {
    let missing_native = directives.native_libraries.iter().map(|library| library.name.clone()).collect();

    LinkInput {
        output,
        objects,
        libraries,
        directives,
        options,
        native: Vec::new(),
        named_native: Vec::new(),
        missing_native,
    }
}

/// What a link came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Linked {
    /// An error stopped it.
    Failed {
        /// Its diagnostics, each one JSON item.
        diagnostics: Vec<String>,
    },
    /// It linked.
    Module {
        /// Its diagnostics, each one JSON item.
        diagnostics: Vec<String>,
        /// The framed `Module`.
        module: Ref<Module>,
        /// The module's raw `.wasm`: the framed `Module` without its tag.
        wasm: Vec<u8>,
    },
}

/// What `result` says of a link, its diagnostics and module read from `store`.
///
/// # Errors
///
/// As [`SabiStore::kind`] for its diagnostics and its module.
pub fn read_linked(result: &LinkResult, store: &SabiStore) -> Result<Linked, Unready> {
    let diagnostics = store.kind(result.diagnostics)?.items;
    let linked = match &result.outcome {
        LinkOutcome::Failed {} => Linked::Failed { diagnostics },
        LinkOutcome::Linked { module } => Linked::Module { diagnostics, module: *module, wasm: store.kind(*module)?.0 },
    };

    Ok(linked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sabi_contracts::{Blob, Diagnostics, NamedNativeLibrary, frame, reference, unframe};

    #[test]
    fn a_native_library_the_directives_name_is_missing_from_the_link() {
        // Catches a native library dropped silently, so a link Sabi would fail as rustc does succeeds here.
        let directives = LinkDirectives {
            native_libraries: alloc::vec![NamedNativeLibrary {
                name: String::from("z"),
                kind: None,
                modifiers: Vec::new()
            }],
            ..LinkDirectives::default()
        };
        let input = link_input(
            LinkOutput::Component,
            alloc::vec![reference::<Object>(b"object")],
            reference::<LinkLibraries>(b"libraries"),
            directives,
            reference::<Options>(b"options"),
        );

        assert_eq!(input.missing_native, [String::from("z")]);
        let framed = frame(&input).unwrap_or_else(|error| panic!("the input frames: {error:?}"));
        assert_eq!(unframe::<LinkInput>(&framed).ok(), Some(input));
    }

    #[test]
    fn a_linked_module_reads_as_its_raw_wasm() {
        // Catches the module recorded with Sabi's tag in front, which no engine loads as a module.
        let mut store = SabiStore::default();
        let wasm = b"\0asm\x01\0\0\0".to_vec();
        let module = store.put_kind(&Module(wasm.clone())).unwrap_or_else(|_| panic!("frames"));
        let diagnostics = store.put_kind(&Diagnostics::default()).unwrap_or_else(|_| panic!("frames"));
        let standard_output = store.put_kind(&Blob(Vec::new())).unwrap_or_else(|_| panic!("frames"));
        let result = LinkResult { diagnostics, outcome: LinkOutcome::Linked { module }, standard_output };

        assert_eq!(read_linked(&result, &store), Ok(Linked::Module { diagnostics: Vec::new(), module, wasm }));
    }
}

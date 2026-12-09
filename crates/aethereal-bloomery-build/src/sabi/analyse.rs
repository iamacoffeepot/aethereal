//! What a build hands `analyse.wasm`, and what it reads of its answer.

use super::SabiStore;
use super::store::Unready;
use alloc::string::String;
use alloc::vec::Vec;
use sabi_contracts::{
    AnalyseInput, AnalyseOutcome, AnalyseResult, CrateMetadata, LibrarySet, LinkDirectives, Options, Ref, SourceTree,
    UnitIr,
};

/// The input that compiles the crate whose sources are `source`, rooted at `root`, with `options`, against `libraries`.
#[must_use]
pub fn analyse_input(
    source: Ref<SourceTree>,
    root: &str,
    options: Ref<Options>,
    libraries: Ref<LibrarySet>,
) -> AnalyseInput {
    AnalyseInput { source, root: String::from(root), options, libraries }
}

/// What a crate's analysis came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Analysed {
    /// An error stopped it.
    Failed {
        /// Its diagnostics, each one JSON item.
        diagnostics: Vec<String>,
    },
    /// rustc stopped before it made a crate, as an option asked: nothing is emitted or linked.
    Stopped {
        /// Its diagnostics, each one JSON item.
        diagnostics: Vec<String>,
    },
    /// It compiled.
    Compiled {
        /// Its diagnostics, each one JSON item: its warnings.
        diagnostics: Vec<String>,
        /// The crate's metadata.
        metadata: Ref<CrateMetadata>,
        /// Its codegen units, in order, each emitted on its own.
        units: Vec<Ref<UnitIr>>,
        /// What the linker must know.
        directives: LinkDirectives,
        /// The crates rustc links it with, as indexes into the set it was compiled against, in link order.
        linked_libraries: Vec<u32>,
    },
}

/// What `result` says of a crate, its diagnostics read from `store`.
///
/// # Errors
///
/// As [`SabiStore::kind`] for its diagnostics.
pub fn read_analysed(result: AnalyseResult, store: &SabiStore) -> Result<Analysed, Unready> {
    let diagnostics = store.kind(result.diagnostics)?.items;
    let analysed = match result.outcome {
        AnalyseOutcome::Failed {} => Analysed::Failed { diagnostics },
        AnalyseOutcome::Stopped {} => Analysed::Stopped { diagnostics },
        AnalyseOutcome::Compiled { metadata, units, link, linked_libraries, .. } => {
            Analysed::Compiled { diagnostics, metadata, units, directives: link, linked_libraries }
        }
    };

    Ok(analysed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sabi_contracts::{Blob, Diagnostics, citations, frame, reference, unframe};

    #[test]
    fn an_input_cites_its_sources_options_and_libraries_and_frames_as_sabi_reads_it() {
        // Catches an input whose closure leaves out what it cites, so a run would be laid out without its sources,
        // options, or libraries, and an input framed under another tag than analyse reads.
        let mut store = SabiStore::default();
        let source = store.put_kind(&SourceTree::default()).unwrap_or_else(|_| panic!("frames"));
        let options = reference::<Options>(b"options");
        let libraries = store.put_kind(&LibrarySet::default()).unwrap_or_else(|_| panic!("frames"));
        let input = analyse_input(source, "src/lib.rs", options, libraries);

        let framed = frame(&input).unwrap_or_else(|error| panic!("the input frames: {error:?}"));
        assert_eq!(unframe::<AnalyseInput>(&framed).ok(), Some(input));
        let cited: Vec<_> = citations(&framed).unwrap_or_default().iter().map(|cited| cited.digest).collect();
        assert_eq!(cited, [source.digest(), options.digest(), libraries.digest()]);
    }

    #[test]
    fn a_failed_analysis_reads_with_its_diagnostics() {
        // Catches a failed crate's diagnostics lost on the way to the build's failure, the one place they are shown.
        let mut store = SabiStore::default();
        let items = alloc::vec![String::from("{\"message\":\"boom\"}")];
        let diagnostics = store.put_kind(&Diagnostics { items: items.clone() }).unwrap_or_else(|_| panic!("frames"));
        let empty = store.put_kind(&Blob(Vec::new())).unwrap_or_else(|_| panic!("frames"));
        let result = AnalyseResult {
            diagnostics,
            outcome: AnalyseOutcome::Failed {},
            standard_output: empty,
            standard_error: empty,
            outputs: Vec::new(),
        };

        assert_eq!(read_analysed(result.clone(), &store), Ok(Analysed::Failed { diagnostics: items }));
        let bare = SabiStore::default();
        assert!(read_analysed(result, &bare).is_err());
    }
}

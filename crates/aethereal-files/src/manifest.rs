//! What a browser lists the program's modules from: a manifest of them, written when the page is built (ADR-0032,
//! ADR-0054).

use crate::{Code, Unlisted};
use aethereal_data::FilePath;
use std::str;

/// The modules a browser lists `Code` from. A fetch cannot list, so they are written beside them when the page is
/// built, at [`Manifest::PATH`] beneath the URL of `Code`, as text: each path on a line of its own. It holds what the
/// listing of `Code` holds ([`Code::modules`]), so a browser lists the files a native host finds in its directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// The paths it lists, sorted, each once.
    paths: Vec<FilePath>,
}

impl Manifest {
    /// Where the manifest is, within `Code`.
    pub const PATH: FilePath = FilePath::new("manifest");

    /// The manifest of `Code` whose files are `paths`: the modules among them.
    #[must_use]
    pub fn of(paths: impl IntoIterator<Item = FilePath>) -> Self {
        Self { paths: Code::modules(paths) }
    }

    /// The manifest written as `text`: the modules among the paths `text` names.
    ///
    /// # Errors
    ///
    /// [`Unlisted::Failed`] for text that is not UTF-8 or holds a line no path spells, as a page a server answers in
    /// place of a manifest does.
    pub fn read(text: &[u8]) -> Result<Self, Unlisted> {
        let paths = str::from_utf8(text)
            .map_err(|_| Unlisted::Failed)?
            .lines()
            .map(FilePath::parse)
            .collect::<Result<Vec<FilePath>, _>>()
            .map_err(|_| Unlisted::Failed)?;

        Ok(Self::of(paths))
    }

    /// Its text: each path, and a line break after it.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = String::new();
        for path in &self.paths {
            text.push_str(path.as_str());
            text.push('\n');
        }

        text
    }

    /// The paths it lists, sorted, each once.
    #[must_use]
    pub fn into_paths(self) -> Vec<FilePath> {
        self.paths
    }
}

#[cfg(test)]
mod tests {
    use super::Manifest;
    use crate::Unlisted;
    use aethereal_data::FilePath;

    #[test]
    fn a_manifest_holds_the_modules_it_is_written_with_and_reads_back_from_its_text() {
        // Catches a page's build and a browser that disagree on the text, a manifest listing what a native host would
        // not (a module beneath a directory, a file that is no module), and a listing in the order it was found.
        let found = ["b.wasm", "notes.txt", "deps/c.wasm", "a.wasm", "a.wasm"].map(FilePath::new);

        let manifest = Manifest::of(found);

        assert_eq!(manifest.text(), "a.wasm\nb.wasm\n");
        assert_eq!(Manifest::read(manifest.text().as_bytes()), Ok(manifest.clone()));
        assert_eq!(manifest.into_paths(), vec![FilePath::new("a.wasm"), FilePath::new("b.wasm")]);
        let written_by_hand = Manifest::read(b"z.wasm\nreadme.txt\nlib/y.wasm\nx.wasm");
        assert_eq!(
            written_by_hand.map(Manifest::into_paths),
            Ok(vec![FilePath::new("x.wasm"), FilePath::new("z.wasm")])
        );
    }

    #[test]
    fn text_that_is_no_manifest_fails_and_an_empty_one_lists_nothing() {
        // Catches a page a server answers in place of a missing manifest read as a listing of nothing, and a manifest
        // of a page with no modules failed.
        assert_eq!(Manifest::read(b"<!doctype html>\n<html>\n"), Err(Unlisted::Failed));
        assert_eq!(Manifest::read(&[0xFF, b'\n']), Err(Unlisted::Failed));

        assert_eq!(Manifest::read(b"").map(Manifest::into_paths), Ok(Vec::new()));
    }
}

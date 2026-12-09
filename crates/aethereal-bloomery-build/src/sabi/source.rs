//! A crate's sources as Sabi's `SourceTree`: each file a framed `Blob`, by its path from the crate's source root.

use super::from_sabi;
use aethereal_data::{Digest, Str, text};
use alloc::string::String;
use alloc::vec::Vec;
use sabi_contracts::{Blob, SourceTree, frame, reference};

/// A crate's sources framed: the `SourceTree`, and each file's framed `Blob` with its digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FramedSources {
    /// The framed `SourceTree`.
    pub tree: Vec<u8>,
    /// Each file's framed `Blob`, by its digest, in the order of their paths.
    pub blobs: Vec<(Digest, Vec<u8>)>,
}

/// Frames `files`, each a path relative to the crate's source root and its bytes, as a `SourceTree` and its blobs.
///
/// # Errors
///
/// Why the tree does not frame: a path Sabi refuses, empty or holding a `.` or `..` segment.
pub fn frame_sources(files: &[(Str, Vec<u8>)]) -> Result<FramedSources, Str> {
    let mut tree = SourceTree::default();
    let mut blobs = Vec::with_capacity(files.len());
    for (path, bytes) in files {
        let framed = frame(&Blob(bytes.clone())).map_err(|error| text!("{path} does not frame: {error:?}"))?;
        tree.files.insert(String::from(path.as_str()), reference::<Blob>(&framed));
        blobs.push((from_sabi(reference::<Blob>(&framed).digest()), framed));
    }
    let tree = frame(&tree).map_err(|error| text!("the sources do not frame: {error:?}"))?;

    Ok(FramedSources { tree, blobs })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sabi_contracts::{Kind, citations, unframe};

    #[test]
    fn each_file_is_a_framed_blob_the_tree_cites_by_its_path() {
        // Catches a file framed as raw bytes, which no Sabi program reads as a source, a tree citing a blob by another
        // digest than the one it is laid out under, and a path changed on its way in.
        let files = [(text!("src/lib.rs"), b"pub fn a() {}".to_vec()), (text!("src/b.rs"), b"// b".to_vec())];

        let framed = frame_sources(&files).unwrap_or_else(|error| panic!("the sources frame: {error}"));
        let tree = unframe::<SourceTree>(&framed.tree).unwrap_or_else(|error| panic!("a tree: {error:?}"));
        let paths: Vec<&str> = tree.files.keys().map(String::as_str).collect();
        assert_eq!(paths, ["src/b.rs", "src/lib.rs"]);
        for (digest, blob) in &framed.blobs {
            assert_eq!(*digest, Digest::of(blob));
            assert!(unframe::<Blob>(blob).is_ok());
        }
        let cited: Vec<Digest> =
            citations(&framed.tree).unwrap_or_default().iter().map(|cited| from_sabi(cited.digest)).collect();
        let mut held: Vec<Digest> = framed.blobs.iter().map(|(digest, _)| *digest).collect();
        held.sort();
        let mut cited_sorted = cited;
        cited_sorted.sort();
        assert_eq!(cited_sorted, held);
        assert_eq!(&framed.tree[..8], &SourceTree::TAG.bytes());
    }

    #[test]
    fn a_path_sabi_refuses_does_not_frame() {
        // Catches a tree handed to analyse that Sabi's own decode refuses, failing the run rather than the build.
        assert!(frame_sources(&[(text!("src/../lib.rs"), Vec::new())]).is_err());
    }
}

//! `WRB1` Sabi library bundles: reading, writing, closure assembly, and surgical library replacement shared between
//! `cargo xtask pack-sabi-base` and Bloomery's `SabiSeed` (ADR-0071).
//!
//! Layout: the four-byte magic `WRB1`, the 32-byte BLAKE3 digest of the root `LibrarySet`, a little-endian `u32`
//! artifact count, then each framed artifact as `(32-byte digest, u32 length, framed bytes)` ordered by digest.

use crate::TEST_HARNESS_CRATE_NAME;
use crate::sabi::{from_sabi, library_set};
use aethereal_data::{Digest, Str, text};
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use sabi_contracts::{Library, LibraryCode, LibrarySet, citations, frame, unframe};

/// The four bytes a raw `WRB1` bundle begins with.
pub const BUNDLE_MAGIC: &[u8; 4] = b"WRB1";

/// The bytes of a digest in a `WRB1` bundle.
const DIGEST_BYTES: usize = 32;

/// The bytes of a count or artifact length in a `WRB1` bundle: a little-endian `u32`.
const LENGTH_BYTES: usize = 4;

/// A `WRB1` bundle: the digest of its root `LibrarySet` and every framed artifact of its closure by digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    /// The bundle's root `LibrarySet` digest.
    pub set: Digest,
    /// Every framed artifact in the closure, checked against its digest.
    pub artifacts: BTreeMap<Digest, Vec<u8>>,
}

impl Bundle {
    /// Assembles a bundle for `set` by walking every transitive Sabi citation starting at `set`, reading missing
    /// artifacts through `lookup` and checking each returned slice against its digest.
    ///
    /// # Errors
    ///
    /// The set does not frame, an artifact cannot be walked, `lookup` fails, or an artifact's bytes do not match its
    /// digest.
    pub fn of(set: &LibrarySet, mut lookup: impl FnMut(Digest) -> Result<Vec<u8>, Str>) -> Result<Self, Str> {
        let framed = frame(set).map_err(|error| text!("the set does not frame: {error:?}"))?;
        let set_digest = Digest::of(&framed);
        let mut artifacts = BTreeMap::from([(set_digest, framed)]);
        let mut stack = vec![set_digest];

        while let Some(digest) = stack.pop() {
            let cited =
                citations(&artifacts[&digest]).map_err(|error| text!("refused artifact {digest}: {error:?}"))?;
            for cited_digest in cited.into_iter().map(|reference| from_sabi(reference.digest)) {
                if artifacts.contains_key(&cited_digest) {
                    continue;
                }
                let bytes = lookup(cited_digest)?;
                if Digest::of(&bytes) != cited_digest {
                    return Err(text!("refused artifact {cited_digest}: its bytes do not match its digest"));
                }
                artifacts.insert(cited_digest, bytes);
                stack.push(cited_digest);
            }
        }

        Ok(Self { set: set_digest, artifacts })
    }

    /// Encodes the bundle as raw `WRB1` bytes: magic, set digest, artifact count, then each `(digest, length, bytes)`
    /// ordered by digest.
    ///
    /// # Errors
    ///
    /// The artifact count or any artifact length exceeds `u32::MAX` bytes.
    pub fn write(&self) -> Result<Vec<u8>, Str> {
        let encode_len = |value: usize| {
            u32::try_from(value).map(u32::to_le_bytes).map_err(|_| text!("refused bundle: size exceeds u32 bytes"))
        };
        let mut bytes = BUNDLE_MAGIC.to_vec();
        bytes.extend_from_slice(&self.set.bytes());
        bytes.extend_from_slice(&encode_len(self.artifacts.len())?);
        for (digest, framed) in &self.artifacts {
            bytes.extend_from_slice(&digest.bytes());
            bytes.extend_from_slice(&encode_len(framed.len())?);
            bytes.extend_from_slice(framed);
        }

        Ok(bytes)
    }

    /// Reads raw (uncompressed) `WRB1` bytes, checking every artifact against its digest.
    ///
    /// # Errors
    ///
    /// Wrong magic, truncated header or artifact, bytes past the final artifact, or an artifact whose bytes do not
    /// match its digest.
    pub fn read(bytes: &[u8]) -> Result<Self, Str> {
        let Some(rest) = bytes.strip_prefix(BUNDLE_MAGIC) else {
            return Err(text!("the bundle does not begin `WRB1`; a gzipped bundle is unpacked first"));
        };
        let (set, rest) = digest_at(rest)?;
        let (count, mut rest) = length_at(rest)?;
        let mut artifacts = BTreeMap::new();
        for _ in 0..count {
            let (digest, after) = digest_at(rest)?;
            let (length, after) = length_at(after)?;
            let Some((framed, after)) = after.split_at_checked(length) else {
                return Err(text!("the bundle's artifact {digest} is cut short"));
            };
            if Digest::of(framed) != digest {
                return Err(text!("the bundle's artifact {digest} is not the bytes its digest names"));
            }
            artifacts.insert(digest, framed.to_vec());
            rest = after;
        }
        if !rest.is_empty() {
            return Err(text!("the bundle holds {} bytes past its last artifact", rest.len()));
        }

        Ok(Self { set, artifacts })
    }

    /// Unframes the bundle's root `LibrarySet`.
    ///
    /// # Errors
    ///
    /// The root set digest is absent from `self.artifacts` or does not unframe as a `LibrarySet`.
    pub fn library_set(&self) -> Result<LibrarySet, Str> {
        let Some(framed) = self.artifacts.get(&self.set) else {
            return Err(text!("the bundle does not hold its root set {}", self.set));
        };

        unframe::<LibrarySet>(framed).map_err(|error| text!("the bundle's set {} does not read: {error:?}", self.set))
    }

    /// Finds Bloomery's drop-in `wasm32` `--crate-name test` harness library in the bundle, when packed.
    ///
    /// # Errors
    ///
    /// The bundle's root `LibrarySet` does not read or contains multiple `test` libraries.
    pub fn find_test_harness(&self) -> Result<Option<Library>, Str> {
        let existing = self.library_set()?;
        let mut matches = existing.libraries.into_iter().filter(|lib| lib.crate_name == TEST_HARNESS_CRATE_NAME);
        match (matches.next(), matches.next()) {
            (None, _) => Ok(None),
            (Some(harness), None) => Ok(Some(harness)),
            (Some(_), Some(_)) => {
                Err(text!("the bundle holds multiple `{TEST_HARNESS_CRATE_NAME}` test harness libraries"))
            }
        }
    }

    /// Returns a new bundle with `harness` stored as the bundle's `--crate-name test` library, replacing any prior
    /// `test` entry while preserving all other libraries byte-for-byte.
    ///
    /// # Errors
    ///
    /// `harness.crate_name` is not `"test"`, the existing set does not read, or a cited artifact is missing from both
    /// `extra_artifacts` and `self.artifacts`.
    pub fn with_test_harness(
        &self,
        harness: Library,
        extra_artifacts: &BTreeMap<Digest, Vec<u8>>,
    ) -> Result<Self, Str> {
        if harness.crate_name != TEST_HARNESS_CRATE_NAME {
            return Err(text!(
                "refused test harness `{}`: expected crate name `{TEST_HARNESS_CRATE_NAME}`",
                harness.crate_name
            ));
        }
        let existing = self.library_set()?;
        let mut next_libraries: Vec<Library> =
            existing.libraries.into_iter().filter(|lib| lib.crate_name != TEST_HARNESS_CRATE_NAME).collect();
        next_libraries.push(Library { extern_name: None, ..harness });

        let new_set = library_set(next_libraries);
        Self::of(&new_set, |digest| {
            extra_artifacts
                .get(&digest)
                .or_else(|| self.artifacts.get(&digest))
                .cloned()
                .ok_or_else(|| text!("missing artifact {digest} while assembling bundle with test harness"))
        })
    }

    /// Builds a refreshed bundle by replacing each named non-proc-macro library in `replacements` while keeping every
    /// untouched library (third-party crates, proc-macros, and unchanged workspace crates) byte-for-byte from `self`,
    /// and garbage-collecting artifacts only cited by replaced versions.
    ///
    /// # Errors
    ///
    /// The existing set does not read, a replacement crate name is absent or matches a procedural macro or multiple
    /// libraries, or a cited artifact is missing from both `extra_artifacts` and `self.artifacts`.
    pub fn replace_libraries(
        &self,
        replacements: &BTreeMap<Str, Library>,
        extra_artifacts: &BTreeMap<Digest, Vec<u8>>,
    ) -> Result<Self, Str> {
        let existing = self.library_set()?;
        let mut matched_counts: BTreeMap<&str, usize> = BTreeMap::new();
        let mut next_libraries = Vec::with_capacity(existing.libraries.len());

        for library in existing.libraries {
            if let Some((key, replacement)) = replacements.get_key_value(library.crate_name.as_str()) {
                if matches!(library.code, LibraryCode::ProcMacro { .. }) {
                    return Err(text!(
                        "refused replacement for `{}`: procedural macros cannot be replaced incrementally",
                        library.crate_name
                    ));
                }
                let count = matched_counts.entry(key.as_str()).or_insert(0);
                *count += 1;
                if *count > 1 {
                    return Err(text!(
                        "refused replacement for `{}`: bundle contains multiple libraries with that name",
                        library.crate_name
                    ));
                }
                next_libraries.push(Library { extern_name: None, ..replacement.clone() });
            } else {
                next_libraries.push(library);
            }
        }

        for name in replacements.keys() {
            if !matched_counts.contains_key(name.as_str()) {
                return Err(text!("refused replacement for `{name}`: no such library exists in the base bundle"));
            }
        }

        let new_set = library_set(next_libraries);
        Self::of(&new_set, |digest| {
            extra_artifacts
                .get(&digest)
                .or_else(|| self.artifacts.get(&digest))
                .cloned()
                .ok_or_else(|| text!("missing artifact {digest} while assembling repacked bundle"))
        })
    }
}

/// The digest at the front of `bytes`, and what follows it.
fn digest_at(bytes: &[u8]) -> Result<(Digest, &[u8]), Str> {
    let Some((digest, rest)) = bytes.split_first_chunk::<DIGEST_BYTES>() else {
        return Err(text!("the bundle is cut short in a digest"));
    };

    Ok((Digest::from_bytes(*digest), rest))
}

/// The little-endian `u32` at the front of `bytes`, as a length, and what follows it.
fn length_at(bytes: &[u8]) -> Result<(usize, &[u8]), Str> {
    let Some((length, rest)) = bytes.split_first_chunk::<LENGTH_BYTES>() else {
        return Err(text!("the bundle is cut short in a length"));
    };
    let length = usize::try_from(u32::from_le_bytes(*length)).map_err(|_| text!("a length does not fit"))?;

    Ok((length, rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;
    use sabi_contracts::{CrateMetadata, Module, Object, SourceTree, reference};

    fn framed_lib(store: &mut BTreeMap<Digest, Vec<u8>>, name: &str, metadata: &[u8], object: &[u8]) -> Library {
        let meta = frame(&CrateMetadata(metadata.to_vec())).unwrap_or_else(|e| panic!("metadata frames: {e:?}"));
        let obj = frame(&Object(object.to_vec())).unwrap_or_else(|e| panic!("object frames: {e:?}"));
        let src = frame(&SourceTree::default()).unwrap_or_else(|e| panic!("source frames: {e:?}"));
        let meta_ref = reference::<CrateMetadata>(&meta);
        let obj_ref = reference::<Object>(&obj);
        let src_ref = reference::<SourceTree>(&src);
        store.insert(Digest::of(&meta), meta);
        store.insert(Digest::of(&obj), obj);
        store.insert(Digest::of(&src), src);

        Library {
            crate_name: String::from(name),
            extern_name: None,
            metadata: meta_ref,
            code: LibraryCode::Objects { objects: vec![obj_ref] },
            source: Some(src_ref),
        }
    }

    fn framed_macro(store: &mut BTreeMap<Digest, Vec<u8>>, name: &str, metadata: &[u8], wasm: &[u8]) -> Library {
        let meta = frame(&CrateMetadata(metadata.to_vec())).unwrap_or_else(|e| panic!("metadata frames: {e:?}"));
        let prog = frame(&Module(wasm.to_vec())).unwrap_or_else(|e| panic!("module frames: {e:?}"));
        let meta_ref = reference::<CrateMetadata>(&meta);
        let prog_ref = reference::<Module>(&prog);
        store.insert(Digest::of(&meta), meta);
        store.insert(Digest::of(&prog), prog);

        Library {
            crate_name: String::from(name),
            extern_name: None,
            metadata: meta_ref,
            code: LibraryCode::ProcMacro { program: prog_ref },
            source: None,
        }
    }

    #[test]
    fn bundle_round_trips_and_surgically_replaces_only_named_libraries() {
        // Catches WRB1 write/read framing bugs, surgical replacement mutating untouched third-party/proc-macro
        // artifacts, or orphaned old artifacts leaking into the repacked bundle.
        let mut store = BTreeMap::new();
        let third_party = framed_lib(&mut store, "blake3", b"blake3-meta", b"blake3-obj");
        let proc_macro = framed_macro(&mut store, "aethereal_data_derive", b"derive-meta", b"\0asm\x01\0\0\0");
        let old_leaf = framed_lib(&mut store, "aethereal_data", b"data-meta-v1", b"data-obj-v1");
        let sibling = framed_lib(&mut store, "aethereal_math", b"math-meta", b"math-obj");

        let old_leaf_meta = from_sabi(old_leaf.metadata.digest());
        let third_party_meta = from_sabi(third_party.metadata.digest());
        let proc_macro_meta = from_sabi(proc_macro.metadata.digest());
        let sibling_meta = from_sabi(sibling.metadata.digest());

        let set = library_set(vec![third_party.clone(), proc_macro.clone(), old_leaf, sibling.clone()]);
        let original = Bundle::of(&set, |digest| store.get(&digest).cloned().ok_or_else(|| text!("missing {digest}")))
            .unwrap_or_else(|error| panic!("original bundles: {error}"));
        let encoded = original.write().unwrap_or_else(|error| panic!("original writes: {error}"));
        let decoded = Bundle::read(&encoded).unwrap_or_else(|error| panic!("original reads: {error}"));
        assert_eq!(decoded, original);

        let mut extra = BTreeMap::new();
        let new_leaf = framed_lib(&mut extra, "aethereal_data", b"data-meta-v2", b"data-obj-v2");
        let new_leaf_meta = from_sabi(new_leaf.metadata.digest());
        let replacements = BTreeMap::from([(Str::from_static("aethereal_data"), new_leaf)]);

        let repacked = original
            .replace_libraries(&replacements, &extra)
            .unwrap_or_else(|error| panic!("repack succeeds: {error}"));
        assert_ne!(repacked.set, original.set);
        assert!(repacked.artifacts.contains_key(&new_leaf_meta), "new crate metadata included");
        assert!(!repacked.artifacts.contains_key(&old_leaf_meta), "replaced crate metadata garbage-collected");
        assert_eq!(
            repacked.artifacts.get(&third_party_meta),
            original.artifacts.get(&third_party_meta),
            "third-party artifact preserved byte-for-byte"
        );
        assert_eq!(
            repacked.artifacts.get(&proc_macro_meta),
            original.artifacts.get(&proc_macro_meta),
            "proc-macro artifact preserved byte-for-byte"
        );
        assert_eq!(
            repacked.artifacts.get(&sibling_meta),
            original.artifacts.get(&sibling_meta),
            "untouched workspace sibling preserved byte-for-byte"
        );

        let repacked_bytes = repacked.write().unwrap_or_else(|error| panic!("repacked writes: {error}"));
        assert_eq!(Bundle::read(&repacked_bytes), Ok(repacked));
    }

    #[test]
    fn surgical_replacement_refuses_proc_macros_missing_crates_and_ambiguous_multi_version_crates() {
        // Catches incremental repack accidentally overwriting a proc-macro, silently dropping an unknown replacement,
        // or picking one version of a multi-version third-party crate ambiguously.
        let mut store = BTreeMap::new();
        let old_miniz = framed_lib(&mut store, "miniz_oxide", b"miniz-0.8", b"obj-0.8");
        let new_miniz = framed_lib(&mut store, "miniz_oxide", b"miniz-0.9", b"obj-0.9");
        let proc_macro = framed_macro(&mut store, "derive_it", b"derive-meta", b"\0asm\x01\0\0\0");
        let set = library_set(vec![old_miniz, new_miniz, proc_macro]);
        let bundle = Bundle::of(&set, |digest| store.get(&digest).cloned().ok_or_else(|| text!("missing {digest}")))
            .unwrap_or_else(|error| panic!("bundles: {error}"));

        let mut extra = BTreeMap::new();
        let replacement = framed_lib(&mut extra, "derive_it", b"derive-v2", b"obj");
        assert!(
            bundle.replace_libraries(&BTreeMap::from([(Str::from_static("derive_it"), replacement)]), &extra).is_err()
        );

        let replacement = framed_lib(&mut extra, "miniz_oxide", b"miniz-1.0", b"obj");
        assert!(
            bundle
                .replace_libraries(&BTreeMap::from([(Str::from_static("miniz_oxide"), replacement)]), &extra)
                .is_err()
        );

        let replacement = framed_lib(&mut extra, "missing_crate", b"missing", b"obj");
        assert!(
            bundle
                .replace_libraries(&BTreeMap::from([(Str::from_static("missing_crate"), replacement)]), &extra)
                .is_err()
        );
    }

    #[test]
    fn bundle_round_trips_test_harness_and_preserves_it_across_unrelated_replacements() {
        // Catches `with_test_harness` / `find_test_harness` dropping harness artifacts or `replace_libraries` losing
        // the packed `test` crate when another workspace crate is repacked.
        let mut store = BTreeMap::new();
        let data = framed_lib(&mut store, "aethereal_data", b"data-v1", b"data-obj-v1");
        let base_set = library_set(vec![data]);
        let without = Bundle::of(&base_set, |d| store.get(&d).cloned().ok_or_else(|| text!("missing {d}")))
            .unwrap_or_else(|error| panic!("base bundle: {error}"));
        assert_eq!(without.find_test_harness(), Ok(None));

        let mut harness_artifacts = BTreeMap::new();
        let harness = framed_lib(&mut harness_artifacts, TEST_HARNESS_CRATE_NAME, b"test-meta", b"test-obj");
        let harness_meta = from_sabi(harness.metadata.digest());
        let with_harness = without
            .with_test_harness(harness.clone(), &harness_artifacts)
            .unwrap_or_else(|error| panic!("attaches harness: {error}"));
        let decoded = Bundle::read(&with_harness.write().unwrap_or_else(|e| panic!("writes: {e}")))
            .unwrap_or_else(|e| panic!("reads: {e}"));
        assert_eq!(decoded.find_test_harness(), Ok(Some(harness)));

        let mut extra = BTreeMap::new();
        let data_v2 = framed_lib(&mut extra, "aethereal_data", b"data-v2", b"data-obj-v2");
        let repacked = decoded
            .replace_libraries(&BTreeMap::from([(Str::from_static("aethereal_data"), data_v2)]), &extra)
            .unwrap_or_else(|error| panic!("repacks: {error}"));
        let kept = repacked.find_test_harness().unwrap_or_else(|error| panic!("reads harness: {error}"));
        assert_eq!(kept.map(|lib| from_sabi(lib.metadata.digest())), Some(harness_meta));
    }
}

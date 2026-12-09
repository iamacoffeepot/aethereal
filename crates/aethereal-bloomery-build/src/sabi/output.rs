//! What a run left, checked as Sabi's own runner checks it before its result is taken.

use super::{from_sabi, to_sabi};
use aethereal_data::{Digest, Str, text};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec;
use alloc::vec::Vec;
use sabi_contracts::{Tag, citations, kind_name, tag_of};

/// A run's checked output: its result, and each artifact it staged, framed, by digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    /// The result's digest and framed bytes.
    pub result: (Digest, Vec<u8>),
    /// Each staged artifact's digest and framed bytes, in the order of their digests.
    pub staged: Vec<(Digest, Vec<u8>)>,
}

/// Checks what a run of a program whose result is a `expected` left: `result` at `/out/result`, and `staged`, each
/// file in `/out/staged` by its name, against `closure`, the artifacts its input reached.
///
/// The result is an artifact of `expected`; each staged file is named by the digest of its bytes and is an artifact of
/// a kind of Sabi's contract; and every reference the result reaches, through staged artifacts, is staged or in the
/// input's closure, and every staged artifact is reached.
///
/// # Errors
///
/// What the run left that breaks the contract.
pub fn accept(
    expected: Tag,
    result: Vec<u8>,
    staged: Vec<(Str, Vec<u8>)>,
    closure: &BTreeSet<Digest>,
) -> Result<Output, Str> {
    let found = tag_of(&result).map_err(|error| text!("the result is no artifact: {error:?}"))?;
    if found != expected {
        let found = kind_name(found).unwrap_or("an unknown kind");
        return Err(text!("the result is {found}, not {}", kind_name(expected).unwrap_or("its kind")));
    }

    let mut held = BTreeMap::new();
    for (name, bytes) in staged {
        let digest = Digest::of(&bytes);
        if Digest::from_hex(&name) != Some(digest) {
            return Err(text!("the staged file `{name}` holds the bytes of {digest}"));
        }
        held.insert(digest, bytes);
    }

    let result_digest = Digest::of(&result);
    let mut reached = BTreeSet::new();
    let mut stack = vec![result_digest];
    while let Some(digest) = stack.pop() {
        let bytes = if digest == result_digest {
            Some(&result)
        } else {
            held.get(&digest)
        };
        let Some(bytes) = bytes else {
            if !closure.contains(&digest) {
                return Err(text!("the result reaches {digest}, neither staged nor in the input's closure"));
            }
            continue;
        };
        if !reached.insert(digest) {
            continue;
        }
        let cited = citations(bytes).map_err(|error| text!("{digest} is no artifact of Sabi's: {error:?}"))?;
        stack.extend(cited.into_iter().map(|reference| from_sabi(reference.digest)));
    }

    if let Some(orphan) = held.keys().find(|digest| !reached.contains(digest)) {
        return Err(text!("the staged {} is not reached from the result", to_sabi(*orphan)));
    }

    Ok(Output { result: (result_digest, result), staged: held.into_iter().collect() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::text;
    use sabi_contracts::{Blob, EmitOutcome, EmitResult, Kind, Object, frame, reference};

    /// A framed emit result citing `object`.
    fn emitted(object: &[u8]) -> Vec<u8> {
        let result = EmitResult { outcome: EmitOutcome::Emitted { object: reference::<Object>(object) } };
        frame(&result).unwrap_or_default()
    }

    /// `bytes` staged under its digest.
    fn named(bytes: &[u8]) -> (Str, Vec<u8>) {
        (text!("{}", Digest::of(bytes)), bytes.to_vec())
    }

    #[test]
    fn a_result_its_staged_artifacts_and_its_input_closure_account_for_every_reference() {
        // Catches a staged object taken that the result never names, a result whose object was never staged, and a
        // result of another program's kind, any of which would memoize an answer a later step cannot be laid out from.
        let object = frame(&Object(b"\0asm".to_vec())).unwrap_or_default();
        let closure = BTreeSet::new();

        let output = accept(EmitResult::TAG, emitted(&object), vec![named(&object)], &closure)
            .unwrap_or_else(|error| panic!("the output is whole: {error}"));
        assert_eq!(output.staged, [(Digest::of(&object), object.clone())]);

        assert!(accept(EmitResult::TAG, emitted(&object), Vec::new(), &closure).is_err());
        let stray = frame(&Blob(b"stray".to_vec())).unwrap_or_default();
        let staged = vec![named(&object), named(&stray)];
        assert!(accept(EmitResult::TAG, emitted(&object), staged, &closure).is_err());
        assert!(accept(Blob::TAG, emitted(&object), vec![named(&object)], &closure).is_err());
        let misnamed = vec![(text!("{}", Digest::of(b"other")), object.clone())];
        assert!(accept(EmitResult::TAG, emitted(&object), misnamed, &closure).is_err());

        let from_input = BTreeSet::from([Digest::of(&object)]);
        assert!(accept(EmitResult::TAG, emitted(&object), Vec::new(), &from_input).is_ok());
    }
}

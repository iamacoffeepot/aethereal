//! Bytes a run reads, shared rather than copied: a blob's own buffer, shared with the job that refers to it, or bytes
//! of the run's own, so a run's module, input, and store reach the executor's thread with no copy (ADR-0018, ADR-0071).

use aethereal_actor::Stored;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::Deref;

/// Bytes a run reads, which nobody changes: a blob's buffer, shared with the job that refers to it, or bytes of their
/// own. Two are equal when their bytes are, whichever holds them.
#[derive(Debug, Clone)]
pub enum SharedBytes {
    /// A blob's buffer, as the engine holds it, shared with the job that refers to it for as long as the run lasts
    /// (ADR-0018).
    Stored(Arc<Stored>),
    /// Bytes of their own, as a job that read no shared buffer hands them.
    Owned(Arc<[u8]>),
}

impl Deref for SharedBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Stored(stored) => stored.bytes(),
            Self::Owned(bytes) => bytes,
        }
    }
}

impl AsRef<[u8]> for SharedBytes {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl PartialEq for SharedBytes {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for SharedBytes {}

impl From<Arc<Stored>> for SharedBytes {
    fn from(stored: Arc<Stored>) -> Self {
        Self::Stored(stored)
    }
}

impl From<Arc<[u8]>> for SharedBytes {
    fn from(bytes: Arc<[u8]>) -> Self {
        Self::Owned(bytes)
    }
}

impl From<Vec<u8>> for SharedBytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Owned(bytes.into())
    }
}

impl From<&[u8]> for SharedBytes {
    fn from(bytes: &[u8]) -> Self {
        Self::Owned(bytes.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_equal_whichever_holds_them() {
        // Catches equality decided by which buffer holds the bytes, so a run's file shared from a blob would differ
        // from the same file handed as bytes of its own.
        let stored = SharedBytes::from(Arc::new(Stored::Bytes(Vec::from(*b"wasm"))));
        let text = SharedBytes::from(Arc::new(Stored::Text("wasm".into())));

        assert_eq!([&stored, &text], [&SharedBytes::from(b"wasm".as_slice()); 2]);
        assert_ne!(stored, SharedBytes::from(Vec::from(*b"wasi")));
    }
}

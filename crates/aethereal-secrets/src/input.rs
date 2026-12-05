//! A secret's bytes on their way into a store (ADR-0067, §2).

use crate::SecretError;
use aethereal_actor::Resource;
use core::fmt;
use zeroize::Zeroizing;

/// A secret's bytes on their way into a store: written once, and never read back out through mail. It is a resource
/// (ADR-0010), so it crosses to [`Secrets`](crate::Secrets) in a [`PutSecret`](crate::PutSecret) as a ticket and never
/// as bytes in mail, a blob, or a log. It is neither data, nor `Clone`, nor `Display`; its `Debug` shows only how many
/// bytes it holds; and its bytes are wiped as it is dropped, wherever that is.
pub struct SecretInput(Zeroizing<Vec<u8>>);

impl SecretInput {
    /// The secret `bytes`, held from here on in a buffer wiped as it is dropped. They are moved in, not copied, so a
    /// caller holds no other copy unless it made one.
    ///
    /// # Errors
    ///
    /// [`SecretError::Invalid`] when `bytes` is empty, which is no secret.
    pub fn new(bytes: Vec<u8>) -> Result<Self, SecretError> {
        let bytes = Zeroizing::new(bytes);
        if bytes.is_empty() {
            return Err(SecretError::Invalid);
        }

        Ok(Self(bytes))
    }

    /// How many bytes it holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether it holds none: never, as [`Self::new`] refuses none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Its bytes, still wiped as they are dropped: for the store that keeps them.
    #[must_use]
    pub fn into_zeroizing(self) -> Zeroizing<Vec<u8>> {
        self.0
    }
}

impl Resource for SecretInput {}

impl fmt::Debug for SecretInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretInput({} bytes)", self.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_shows_the_length_and_never_the_bytes() {
        // Catches a derived `Debug`, which would print a secret into any log, fault, or panic that formats it.
        let Ok(input) = SecretInput::new(b"sk-ant-very-secret".to_vec()) else {
            panic!("bytes make an input");
        };
        let shown = format!("{input:?}");

        assert_eq!(shown, "SecretInput(18 bytes)");
        assert!(!shown.contains("very-secret"));
    }

    #[test]
    fn no_bytes_are_no_secret() {
        // Catches an empty input kept as a secret, which a use would inject as an empty credential.
        assert!(matches!(SecretInput::new(Vec::new()), Err(SecretError::Invalid)));
    }
}

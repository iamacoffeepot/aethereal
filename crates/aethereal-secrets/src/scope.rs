//! Where a secret may be used (ADR-0067, §1).

use crate::SecretError;
use aethereal_data::{
    Boundary, BoundedStr, Decode, DecodeError, Element, Encode, EncodeError, Kind, KindName, Plain, Reader, Schema,
    Shape, Writer,
};
use core::fmt;

/// The most bytes a scope holds: a scheme, a 255-byte host name, and a port, as `https:<host>:65535` spells them.
pub const SECRET_SCOPE_BYTES: usize = 320;

/// The refusal of text that is not a scope, with the rule it breaks.
const REFUSED: DecodeError = DecodeError::Refused {
    name: "SecretScope",
    rule: "a secret's scope is 1 to 320 bytes of printable ASCII, with no space or control character",
};

/// Where a secret may be used, as the capability that uses it names its target: 1 to 320 bytes of printable ASCII
/// with no space or control character, such as `https:api.anthropic.com`, `https:internal.example:8443`,
/// `git:github.com`, or `sessions:claude`. A policy matches it exactly, so a capability names each target in one
/// canonical form. A scope that does not conform is refused where it is made and where it is read.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SecretScope(BoundedStr<SECRET_SCOPE_BYTES>);

impl SecretScope {
    /// The scope `text` spells.
    ///
    /// # Errors
    ///
    /// [`SecretError::Invalid`] when `text` does not conform.
    pub fn new(text: &str) -> Result<Self, SecretError> {
        let bounded = BoundedStr::try_from_str(text).map_err(|_| SecretError::Invalid)?;

        Self::checked(bounded).ok_or(SecretError::Invalid)
    }

    /// `bounded`, when it spells a scope.
    fn checked(bounded: BoundedStr<SECRET_SCOPE_BYTES>) -> Option<Self> {
        spells(bounded.as_bytes()).then_some(Self(bounded))
    }

    /// The scope's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }
}

/// Whether `bytes` spell a scope: the one statement of the rule.
fn spells(bytes: &[u8]) -> bool {
    let has_text = !bytes.is_empty();
    let fits = bytes.len() <= SECRET_SCOPE_BYTES;
    let is_printable = bytes.iter().all(u8::is_ascii_graphic);

    has_text && fits && is_printable
}

impl TryFrom<&str> for SecretScope {
    type Error = SecretError;

    fn try_from(text: &str) -> Result<Self, SecretError> {
        Self::new(text)
    }
}

impl fmt::Display for SecretScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Schema for SecretScope {
    const SHAPE: Shape = Shape::String;
}

impl Kind for SecretScope {
    const NAME: KindName = KindName::new("aether.secrets.scope");
}

impl<B: Boundary> Encode<B> for SecretScope {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.encode(out)
    }
}

impl<B: Boundary> Decode<B> for SecretScope {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        // Text past the most a scope holds is refused, as any scope that breaks the rule is, before anything is
        // allocated for it.
        let bounded = BoundedStr::<SECRET_SCOPE_BYTES>::decode(input).map_err(|error| match error {
            DecodeError::Refused { .. } => REFUSED,
            other => other,
        })?;

        Self::checked(bounded).ok_or(REFUSED)
    }
}

impl Plain for SecretScope {}

impl<B: Boundary> Element<B> for SecretScope {}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Budget, from_bytes, to_bytes};

    /// `text` written as a string and read back as a scope.
    fn decoded(text: &str) -> Result<SecretScope, DecodeError> {
        let Ok(bytes) = to_bytes(&String::from(text)) else {
            panic!("a string is written");
        };

        from_bytes(&bytes, &mut Budget::new(1 << 10))
    }

    #[test]
    fn a_scope_naming_the_longest_host_and_port_is_made_and_read() {
        // Catches a limit too small for a scheme, a 255-byte host name, and a port, which would leave a capability no
        // scope to name a real host by, and a decoder that disagrees with `new`.
        let longest = format!("https:{}:65535", "h".repeat(255));
        let full = "s".repeat(SECRET_SCOPE_BYTES);
        for good in ["https:api.anthropic.com", "https:internal.example:8443", "git:github.com", "!", &longest, &full] {
            assert_eq!(SecretScope::new(good).map(|scope| String::from(scope.as_str())), Ok(String::from(good)));
            assert_eq!(decoded(good).map(|scope| String::from(scope.as_str())), Ok(String::from(good)), "`{good}`");
        }
    }

    #[test]
    fn a_scope_that_does_not_conform_is_refused_where_it_is_made_and_read() {
        // Catches a check made only where a scope is made, so one read from mail could hold a space, a control
        // character, or text past the limit, which a policy would then never match as written.
        let too_long = "s".repeat(SECRET_SCOPE_BYTES + 1);
        for bad in ["", "https: x", "https:x\n", "\t", "a\u{7f}", "\u{e9}", too_long.as_str()] {
            assert_eq!(SecretScope::new(bad), Err(SecretError::Invalid), "`{bad:?}`");
            assert_eq!(decoded(bad), Err(REFUSED), "`{bad:?}`");
        }
    }
}

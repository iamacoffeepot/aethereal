//! An application protocol a client offers and a server picks in the handshake (RFC 7301), as plain data (ADR-0062).

use aethereal_data::{FixedStr, Plain};

/// The most bytes of an application protocol's name: the registered ones are under 20, as `http/1.1` and `h2` are.
pub const ALPN_PROTOCOL_BYTES: usize = 64;

/// An application protocol's name, as a client offers it and a server picks it in the handshake (RFC 7301): visible
/// ASCII, never empty, held inline (ADR-0062).
///
/// One made here is checked; one that came in mail was decoded, not made here, so the root checks it again before a
/// session offers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tls.alpn_protocol")]
pub struct AlpnProtocol {
    name: FixedStr<ALPN_PROTOCOL_BYTES>,
}

/// Why a name is no application protocol's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unnamed {
    /// It is empty, which the handshake cannot offer.
    Empty,
    /// It is past [`ALPN_PROTOCOL_BYTES`].
    TooLong,
    /// It holds a byte that is not visible ASCII.
    Invisible,
}

impl AlpnProtocol {
    /// HTTP/1.1, as an HTTP client offers it.
    pub const HTTP_1_1: Self = Self { name: FixedStr::from_static("http/1.1") };

    /// The protocol named `name`, or why it is none.
    ///
    /// # Errors
    ///
    /// Why `name` names no protocol: it is empty, too long, or holds a byte that is not visible ASCII.
    pub fn new(name: &str) -> Result<Self, Unnamed> {
        check(name)?;
        let name = FixedStr::try_from_str(name).map_err(|_| Unnamed::TooLong)?;

        Ok(Self { name })
    }

    /// The protocol named by `bytes`, as a session reports the one its server picked.
    ///
    /// # Errors
    ///
    /// Why `bytes` name no protocol, as [`new`](Self::new) says.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Unnamed> {
        let name = str::from_utf8(bytes).map_err(|_| Unnamed::Invisible)?;

        Self::new(name)
    }

    /// The protocol, checked again: it may have come in mail.
    ///
    /// # Errors
    ///
    /// Why it names no protocol.
    pub fn checked(self) -> Result<Self, Unnamed> {
        check(self.name.as_str())?;

        Ok(self)
    }

    /// The protocol's name.
    #[must_use]
    pub const fn as_str(&self) -> &str {
        self.name.as_str()
    }
}

/// Whether `name` can name a protocol, and if not, why not.
fn check(name: &str) -> Result<(), Unnamed> {
    if name.is_empty() {
        return Err(Unnamed::Empty);
    }
    if name.len() > ALPN_PROTOCOL_BYTES {
        return Err(Unnamed::TooLong);
    }
    if !name.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(Unnamed::Invisible);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{AlpnProtocol, Unnamed};

    #[test]
    fn a_name_is_refused_whole_when_it_is_empty_or_holds_what_a_handshake_would_not_carry() {
        // Catches an empty name offered, which a server reads as a broken hello, and a name with a space or a control
        // byte passed on to the session, where it names another protocol than the asker meant.
        assert_eq!(AlpnProtocol::new("h2").map(|protocol| protocol.as_str().len()), Ok(2));
        assert_eq!(AlpnProtocol::new(""), Err(Unnamed::Empty));
        assert_eq!(AlpnProtocol::new("http/1.1 "), Err(Unnamed::Invisible));
        assert_eq!(AlpnProtocol::new(&"a".repeat(65)), Err(Unnamed::TooLong));
    }
}

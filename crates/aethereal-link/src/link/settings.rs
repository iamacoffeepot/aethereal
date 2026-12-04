//! The engine end's settings (ADR-0028, ADR-0038, ADR-0040).

use crate::{PORT, Token};
use aethereal_data::{Plain, Str, TooLong};
use aethereal_tcp::HostName;
use core::error::Error;
use core::fmt;

/// The engine end's section, `link`: where its hub is, the name the hub shows, the token it links with, and its limit
/// (ADR-0038, ADR-0040). How many tools an engine holds is `Tools`'s setting (ADR-0053).
///
/// The token has no default: the kind's `Default` holds no bytes, which is no token, so an engine started without
/// `--hub-token` fails as it begins, naming the setting ([`NoToken`]).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "aether.link.settings")]
#[settings]
pub struct LinkSettings {
    /// The hub's host: a name, or an address written out.
    #[flag]
    pub hub: String,
    /// The hub's link port.
    #[flag]
    pub port: u16,
    /// What the hub shows the agent beside this engine; not an identity.
    #[flag]
    pub name: String,
    /// The token the hub minted for this engine, 16 bytes in hexadecimal: good for one link, and required.
    #[flag(long = "hub-token")]
    pub token: Vec<u8>,
    /// The most bytes of a frame, each way: past it, a set is not written and an answer is written as a refusal.
    #[flag]
    pub most_bytes: u32,
    /// Optional build identifier (such as a git commit) reported in `Hello` and shown in the hub's `list_engines`.
    /// Empty when the program does not report a build.
    pub build: String,
}

impl Default for LinkSettings {
    fn default() -> Self {
        Self {
            hub: String::from("127.0.0.1"),
            port: PORT,
            name: String::from("engine"),
            token: Vec::new(),
            most_bytes: 1 << 20,
            build: String::new(),
        }
    }
}

impl LinkSettings {
    /// What the root is made from, or why the settings name no hub it can link to.
    ///
    /// # Errors
    ///
    /// [`Unlinkable::NoToken`] when the settings hold no token, and [`Unlinkable::Hub`] when the hub's host is longer
    /// than any name `Tcp` dials.
    pub fn config(&self) -> Result<LinkConfig, Unlinkable> {
        let bytes = <[u8; 16]>::try_from(self.token.as_slice())
            .map_err(|_| Unlinkable::NoToken(NoToken { bytes: self.token.len() }))?;
        let hub = HostName::try_from_str(&self.hub).map_err(Unlinkable::Hub)?;

        let build = (!self.build.is_empty()).then(|| Str::copy_str(&self.build));

        Ok(LinkConfig {
            hub,
            port: self.port,
            name: Str::copy_str(&self.name),
            token: Token(bytes),
            most_bytes: self.most_bytes,
            build,
        })
    }
}

/// What the engine end's root is made from: its settings, the token read as one.
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "aether.link.config")]
pub struct LinkConfig {
    pub hub: HostName,
    pub port: u16,
    pub name: Str,
    pub token: Token,
    pub most_bytes: u32,
    pub build: Option<Str>,
}

/// Why `Link` did not start: its setting `token`, `--hub-token`, is not a token's 16 bytes. An engine links only with
/// a token its hub minted (ADR-0040).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoToken {
    /// The bytes the setting held.
    pub bytes: usize,
}

impl fmt::Display for NoToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { bytes } = self;
        write!(
            f,
            "`link`'s `token` (`--hub-token`) holds {bytes} bytes, and a token is 16: start the engine with the token \
             its hub minted"
        )
    }
}

impl Error for NoToken {}

/// Why `Link` did not start: its settings name no hub it can link to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unlinkable {
    /// The settings hold no token.
    NoToken(NoToken),
    /// The setting `hub` is longer than any name `Tcp` dials.
    Hub(TooLong),
}

impl fmt::Display for Unlinkable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoToken(why) => why.fmt(f),
            Self::Hub(why) => write!(f, "`link`'s `hub` is no host `Tcp` dials: {why}"),
        }
    }
}

impl Error for Unlinkable {}

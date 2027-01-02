//! A server's URL cut into its parts (RFC 3986, section 3): what an ACP agent's address and a Git remote's are read by,
//! so the two refuse the same text.

use core::fmt;

/// A server and a place on it, `scheme://host:port/path?query`, each part a slice of the text it was read from.
///
/// It names where to connect and nothing else: one that carries a credential before its host is refused, as the
/// credential would otherwise go wherever the host's name does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Url<'a> {
    /// As it is written: a scheme is the same in any case.
    pub scheme: &'a str,
    /// A name or an address, an IPv6 address without its brackets.
    pub host: &'a str,
    /// Never 0; none when the URL leaves it to its scheme.
    pub port: Option<u16>,
    /// From its first `/` on; empty when the URL has none.
    pub path: &'a str,
    /// What follows the `?`, when there is one.
    pub query: Option<&'a str>,
}

/// Why text is no URL of a server. It holds none of the text, which may hold a credential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlRefused {
    /// It holds a space or a control character.
    Blank,
    /// It does not begin with a scheme and `://`.
    Scheme,
    /// It has a credential, `user:password@` or `token@`, before its host.
    Credential,
    /// It names no host, or an IPv6 address without its brackets.
    Host,
    /// Its port is no number from 1 to 65535.
    Port,
    /// It has a fragment, which no server is sent.
    Fragment,
}

/// What the URL must be, said of the URL.
impl fmt::Display for UrlRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Blank => "must not hold a space or a control character",
            Self::Scheme => "must begin with a scheme, as in https://",
            Self::Credential => "must not carry a credential (user:token@) before its host",
            Self::Host => "must name a host",
            Self::Port => "must have a port from 1 to 65535, or none",
            Self::Fragment => "must not have a fragment",
        })
    }
}

impl core::error::Error for UrlRefused {}

impl<'a> Url<'a> {
    /// The parts of `text`.
    ///
    /// # Errors
    ///
    /// Why `text` is no URL of a server.
    pub fn parse(text: &'a str) -> Result<Self, UrlRefused> {
        if text.bytes().any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control()) {
            return Err(UrlRefused::Blank);
        }
        let (scheme, rest) = text.split_once("://").ok_or(UrlRefused::Scheme)?;
        if !is_scheme(scheme) {
            return Err(UrlRefused::Scheme);
        }

        // The authority ends at whichever comes first, so a query with no path before it is no part of the host.
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, place) = rest.split_at(end);
        if authority.contains('@') {
            return Err(UrlRefused::Credential);
        }
        if place.contains('#') {
            return Err(UrlRefused::Fragment);
        }

        let (host, port) = split_port(authority)?;
        let (path, query) = place.split_once('?').map_or((place, None), |(path, query)| (path, Some(query)));

        Ok(Self { scheme, host, port, path, query })
    }
}

/// Whether `text` is a scheme: a letter, then letters, digits, `+`, `-`, and `.`.
fn is_scheme(text: &str) -> bool {
    let begins = text.starts_with(|first: char| first.is_ascii_alphabetic());

    begins && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
}

/// The host and the port of `authority`, `host`, `host:port`, `[address]`, or `[address]:port`.
fn split_port(authority: &str) -> Result<(&str, Option<u16>), UrlRefused> {
    let (host, rest) = match authority.strip_prefix('[') {
        Some(bracketed) => bracketed.split_once(']').ok_or(UrlRefused::Host)?,
        None => authority.split_at(authority.rfind(':').unwrap_or(authority.len())),
    };
    let is_bare_address = !authority.starts_with('[') && host.contains(':');
    if host.is_empty() || is_bare_address {
        return Err(UrlRefused::Host);
    }
    if rest.is_empty() {
        return Ok((host, None));
    }

    // What follows an address's brackets is its port alone. `parse` would take a sign before the digits.
    let digits = rest.strip_prefix(':').ok_or(UrlRefused::Host)?;
    let is_number = digits.bytes().all(|byte| byte.is_ascii_digit());
    let port = digits.parse::<u16>().ok().filter(|port| is_number && *port != 0).ok_or(UrlRefused::Port)?;

    Ok((host, Some(port)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_url_is_cut_where_each_part_ends() {
        // Catches a query with no path before it read as part of the host, an address's brackets or its colons taken for
        // a port's, and a path that loses its slash.
        let parts = |text| Url::parse(text).map(|url| (url.scheme, url.host, url.port, url.path, url.query));

        assert_eq!(parts("https://a.example/acp?v=1"), Ok(("https", "a.example", None, "/acp", Some("v=1"))));
        assert_eq!(parts("WSS://a.example?v=/1"), Ok(("WSS", "a.example", None, "", Some("v=/1"))));
        assert_eq!(parts("http://[::1]:8080/"), Ok(("http", "::1", Some(8080), "/", None)));
        assert_eq!(parts("http://[::1]"), Ok(("http", "::1", None, "", None)));
        assert_eq!(parts("http://a.example/@me"), Ok(("http", "a.example", None, "/@me", None)));
    }

    #[test]
    fn what_names_no_server_is_refused() {
        // Catches a credential taken for the beginning of the host's name, and so looked up, and a port that is a sign
        // and a number, or 0, which no server listens on.
        let refused = |text| Url::parse(text).err();

        assert_eq!(refused("https://token@a.example/acp"), Some(UrlRefused::Credential));
        assert_eq!(refused("https://user:token@a.example"), Some(UrlRefused::Credential));
        assert_eq!(refused("https://a.example:0/"), Some(UrlRefused::Port));
        assert_eq!(refused("https://a.example:+443/"), Some(UrlRefused::Port));
        assert_eq!(refused("https://a.example:/"), Some(UrlRefused::Port));
        assert_eq!(refused("https://a:b:443/"), Some(UrlRefused::Host));
        assert_eq!(refused("https://::1/"), Some(UrlRefused::Host));
        assert_eq!(refused("https://[::1]443/"), Some(UrlRefused::Host));
        assert_eq!(refused("https:///acp"), Some(UrlRefused::Host));
        assert_eq!(refused("a.example/acp"), Some(UrlRefused::Scheme));
        assert_eq!(refused("https://a.example/acp#top"), Some(UrlRefused::Fragment));
        assert_eq!(refused("https://a.example/a b"), Some(UrlRefused::Blank));
    }
}

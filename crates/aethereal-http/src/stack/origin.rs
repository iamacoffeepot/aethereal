//! Whose page a request may come from: a server on the loopback takes a request from no page, or from one of this
//! machine's origins or one it lists, as a page in a browser on the machine may otherwise reach it (ADR-0035,
//! ADR-0037).

use aethereal_data::Str;

/// This machine's names, as an origin writes them.
const LOCAL: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];

/// Whether a request whose `Origin` header is `origin` is taken: one with none comes from no page, as a client that
/// is no browser sends it, and one with one is taken when [`is_allowed`] takes it.
#[must_use]
pub fn is_origin_allowed(origin: Option<&str>, extra: &[Str]) -> bool {
    origin.is_none_or(|origin| is_allowed(origin, extra))
}

/// Whether `origin` is this machine's or one of `extra`, each compared exactly.
#[must_use]
pub fn is_allowed(origin: &str, extra: &[Str]) -> bool {
    let is_listed = extra.iter().any(|listed| listed == origin);

    is_listed || is_local(origin)
}

/// Whether `origin` is `http` or `https` on one of this machine's names, on any port.
fn is_local(origin: &str) -> bool {
    let authority = origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://"));
    let Some(authority) = authority else {
        return false;
    };

    LOCAL.iter().any(|name| is_at(authority, name))
}

/// Whether `authority` is `name`, with a port or without.
fn is_at(authority: &str, name: &str) -> bool {
    let Some(rest) = authority.strip_prefix(name) else {
        return false;
    };
    let Some(port) = rest.strip_prefix(':') else {
        return rest.is_empty();
    };

    !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::{is_allowed, is_origin_allowed};
    use aethereal_data::text;

    #[test]
    fn only_this_machines_origins_and_those_listed_are_allowed() {
        // Catches a name matched by prefix, as a rebinding page's `localhost.evil.test` would be, and a scheme not
        // checked.
        let listed = [text!("https://tool.example")];

        assert!(is_allowed("http://localhost", &[]));
        assert!(is_allowed("http://localhost:3000", &[]));
        assert!(is_allowed("https://127.0.0.1:8890", &[]));
        assert!(is_allowed("http://[::1]:8890", &[]));
        assert!(is_allowed("https://tool.example", &listed));
        assert!(!is_allowed("http://localhost.evil.test", &[]));
        assert!(!is_allowed("http://localhost:", &[]));
        assert!(!is_allowed("file://localhost", &[]));
        assert!(!is_allowed("https://tool.example:1", &listed));
        assert!(!is_allowed("null", &[]));
    }

    #[test]
    fn a_request_from_no_page_is_taken_and_one_from_a_foreign_page_is_not() {
        // Catches an absent header refused, which would turn away every client that is no browser.
        assert!(is_origin_allowed(None, &[]));
        assert!(!is_origin_allowed(Some("https://evil.test"), &[]));
    }
}

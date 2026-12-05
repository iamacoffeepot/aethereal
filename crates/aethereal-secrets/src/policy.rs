//! What a secret may be used for (ADR-0067, §1).

use crate::SecretScope;
use aethereal_data::{Plain, Str};

/// The version of [`SecretPolicy::canonical_bytes`]'s layout, its first byte: a layout that changes takes the next.
const CANONICAL_LAYOUT: u8 = 1;

/// Where a secret may be used, and what it is for: the store checks a use's scope against it, and knows nothing of what
/// a scope means. Its scopes are matched exactly, with no wildcard, and a policy with none denies every use until it is
/// scoped.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.secrets.policy")]
pub struct SecretPolicy {
    /// The scopes the secret may be used in.
    pub allowed_scopes: Vec<SecretScope>,
    /// What the secret is for, as a person reads it.
    pub description: Str,
}

impl SecretPolicy {
    /// Whether the secret may be used in `scope`: one of its scopes is `scope`, byte for byte.
    #[must_use]
    pub fn allows(&self, scope: &SecretScope) -> bool {
        self.allowed_scopes.contains(scope)
    }

    /// The policy's one byte form, for a store that binds it to the secret it governs, as an encrypted vault binds it
    /// into each entry's authenticated data (ADR-0067, §4): two policies that allow the same scopes, in any order and
    /// however often each is listed, with the same description, have the same bytes, and any two that differ do not.
    ///
    /// It is the layout's version, one byte, then the count of distinct scopes and each scope in byte order, then the
    /// description, each count and length a little-endian `u32` before the bytes it counts. A scope is at most 320
    /// bytes, and a description is text a mail carries, so each length fits.
    #[must_use]
    pub fn canonical_bytes(&self) -> Vec<u8> {
        let mut scopes: Vec<&str> = self.allowed_scopes.iter().map(SecretScope::as_str).collect();
        scopes.sort_unstable();
        scopes.dedup();
        let description = self.description.as_bytes();
        let room = 1 + 4 + scopes.iter().map(|scope| 4 + scope.len()).sum::<usize>() + 4 + description.len();
        let mut bytes = Vec::with_capacity(room);
        bytes.push(CANONICAL_LAYOUT);
        push_counted(&mut bytes, scopes.len());
        for scope in scopes {
            push_counted(&mut bytes, scope.len());
            bytes.extend_from_slice(scope.as_bytes());
        }
        push_counted(&mut bytes, description.len());
        bytes.extend_from_slice(description);

        bytes
    }
}

/// Pushes `count` as a little-endian `u32`: a count past it, which no policy a mail carries reaches, as its most.
fn push_counted(bytes: &mut Vec<u8>, count: usize) {
    let count = u32::try_from(count).unwrap_or(u32::MAX);
    bytes.extend_from_slice(&count.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scope the test names.
    fn scope(text: &str) -> SecretScope {
        let Ok(scope) = SecretScope::new(text) else {
            panic!("`{text}` is a scope");
        };

        scope
    }

    /// A policy allowing `scopes`, described as `description`.
    fn policy(scopes: &[&str], description: &'static str) -> SecretPolicy {
        SecretPolicy {
            allowed_scopes: scopes.iter().map(|text| scope(text)).collect(),
            description: Str::from_static(description),
        }
    }

    #[test]
    fn a_policy_allows_only_its_scopes_exactly() {
        // Catches a match by prefix, by case, or by host alone, which would let a secret scoped to one host be sent to
        // another, or over another scheme or port; and an empty policy read as allowing everything.
        let anthropic = policy(&["https:api.anthropic.com"], "");

        assert!(anthropic.allows(&scope("https:api.anthropic.com")));
        for other in ["https:api.anthropic.com.evil", "https:API.anthropic.com", "http:api.anthropic.com", "https:api"]
        {
            assert!(!anthropic.allows(&scope(other)), "`{other}`");
        }
        assert!(!anthropic.allows(&scope("https:api.anthropic.com:8443")));
        assert!(!policy(&[], "").allows(&scope("https:api.anthropic.com")));
    }

    #[test]
    fn canonical_bytes_ignore_the_order_and_repeats_of_scopes() {
        // Catches bytes that follow the order the scopes were listed in, or count one listed twice, so a policy
        // rewritten as the same set reads as changed and fails the vault's authentication.
        let listed = policy(&["git:github.com", "https:a.example", "git:github.com"], "pat");
        let sorted = policy(&["https:a.example", "git:github.com"], "pat");

        assert_eq!(listed.canonical_bytes(), sorted.canonical_bytes());
    }

    #[test]
    fn canonical_bytes_tell_apart_policies_that_split_their_text_differently() {
        // Catches bytes that run scopes and description together with no lengths, so moving text between them, or
        // between two scopes, keeps the bytes and lets a forged policy pass as the one authenticated.
        let one = policy(&["ab", "c"], "d");
        let other = policy(&["a", "bc"], "d");
        let moved = policy(&["ab"], "cd");

        assert_ne!(one.canonical_bytes(), other.canonical_bytes());
        assert_ne!(one.canonical_bytes(), moved.canonical_bytes());
        assert_ne!(policy(&["a"], "").canonical_bytes(), policy(&[], "a").canonical_bytes());
    }

    #[test]
    fn canonical_bytes_are_laid_out_as_documented() {
        // Tripwire: the layout a vault binds into every entry's authenticated data; a change to it makes every entry
        // already written fail to open, so it changes only with `CANONICAL_LAYOUT`.
        let bytes = policy(&["h:b", "g:a"], "x").canonical_bytes();

        assert_eq!(bytes, b"\x01\x02\0\0\0\x03\0\0\0g:a\x03\0\0\0h:b\x01\0\0\0x");
    }
}

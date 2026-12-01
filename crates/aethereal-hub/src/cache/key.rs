//! Validated cache key captures for `sccache` `WebDAV` routes (`GET` / `HEAD` / `PUT`).

use aethereal_data::Plain;
use aethereal_http::Captures;

/// The health-check sentinel `sccache` probes on startup (`GET` / `PUT` `/sccache/.sccache_check`).
pub const CHECK_KEY: &str = ".sccache_check";

/// Path prefix `sccache` uses for C/C++ preprocessor cache entries.
const PREPROCESSOR_PREFIX: &str = "/sccache/preprocessor/";

/// Maximum length of the leaf hex key segment.
const MOST_KEY_LEN: usize = 128;

/// Typed path captures for `/{d0}/{d1}/{d2}/{key}` cache object routes: validated to ASCII hex digits in the router so
/// malformed paths or traversal segments never reach [`BuildCache`](super::BuildCache).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.sccache_key")]
pub struct CacheKey {
    pub d0: String,
    pub d1: String,
    pub d2: String,
    pub key: String,
}

impl CacheKey {
    /// The normalized relative path under the cache root for this captured key, preserving the `preprocessor/` prefix
    /// when `request_path` targets the preprocessor namespace.
    #[must_use]
    pub fn relative_path(&self, request_path: &str) -> String {
        let Self { d0, d1, d2, key } = self;
        if request_path.starts_with(PREPROCESSOR_PREFIX) {
            format!("preprocessor/{d0}/{d1}/{d2}/{key}")
        } else {
            format!("{d0}/{d1}/{d2}/{key}")
        }
    }
}

impl Captures for CacheKey {
    const NAMES: &'static [&'static str] = &["d0", "d1", "d2", "key"];

    fn read(slices: &[&str]) -> Option<Self> {
        let [d0, d1, d2, key] = slices else {
            return None;
        };
        let is_shard = |segment: &str| segment.len() == 1 && segment.bytes().all(|b| b.is_ascii_hexdigit());
        let is_key = !key.is_empty() && key.len() <= MOST_KEY_LEN && key.bytes().all(|b| b.is_ascii_hexdigit());
        let valid = is_shard(d0) && is_shard(d1) && is_shard(d2) && is_key;
        if !valid {
            return None;
        }

        Some(Self { d0: (*d0).to_owned(), d1: (*d1).to_owned(), d2: (*d2).to_owned(), key: (*key).to_owned() })
    }
}

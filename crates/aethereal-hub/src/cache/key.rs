//! Validated cache key captures for `sccache` `WebDAV` routes (`GET` / `HEAD` / `PUT`), and where each key is kept in
//! `Files`' `Cache` namespace.

use aethereal_data::{BoundedStr, DecodeError, FilePath, FixedStr, Plain};
use aethereal_http::Captures;

/// Where the health-check sentinel `sccache` probes on startup (`GET` / `PUT` `/sccache/.sccache_check`) is kept. Its
/// route's name begins with `.`, which a listing of the cache hides, so it is kept under a name a listing shows.
pub const CHECK_PATH: FilePath = FilePath::new("sccache_check");

/// The directories at the top of the cache each key is kept beneath: one for each first shard digit, and the
/// preprocessor's. A cache too large to list in one piece of mail is listed one of them at a time.
pub const SHARDS: [FilePath; 17] = [
    FilePath::new("0"),
    FilePath::new("1"),
    FilePath::new("2"),
    FilePath::new("3"),
    FilePath::new("4"),
    FilePath::new("5"),
    FilePath::new("6"),
    FilePath::new("7"),
    FilePath::new("8"),
    FilePath::new("9"),
    FilePath::new("a"),
    FilePath::new("b"),
    FilePath::new("c"),
    FilePath::new("d"),
    FilePath::new("e"),
    FilePath::new("f"),
    FilePath::new("preprocessor"),
];

/// Path prefix `sccache` uses for C/C++ preprocessor cache entries.
const PREPROCESSOR_PREFIX: &str = "/sccache/preprocessor/";

/// Maximum length of the leaf hex key segment.
const MOST_KEY_LEN: usize = 128;

/// One shard directory's name: a single hex digit.
type Shard = FixedStr<1>;

/// Typed path captures for `/{d0}/{d1}/{d2}/{key}` cache object routes: validated to ASCII hex digits in the router so
/// malformed paths or traversal segments never reach [`BuildCache`](super::BuildCache), and lower-cased, so a key in
/// either case names one entry, and its path is a [`FilePath`], which is lower case. Each shard is one digit, held
/// inline; the key is at most [`MOST_KEY_LEN`] digits, so one longer is refused as it is decoded.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.hub.sccache_key")]
pub struct CacheKey {
    pub d0: Shard,
    pub d1: Shard,
    pub d2: Shard,
    pub key: BoundedStr<MOST_KEY_LEN>,
}

impl CacheKey {
    /// Where this captured key is kept in the cache, beneath `preprocessor/` when `request_path` targets the
    /// preprocessor's entries.
    ///
    /// # Errors
    ///
    /// [`DecodeError::InvalidFilePath`] when the captures were not read by [`Captures::read`], which keeps them hex.
    pub fn relative_path(&self, request_path: &str) -> Result<FilePath, DecodeError> {
        let Self { d0, d1, d2, key } = self;
        let path = if request_path.starts_with(PREPROCESSOR_PREFIX) {
            format!("preprocessor/{d0}/{d1}/{d2}/{key}")
        } else {
            format!("{d0}/{d1}/{d2}/{key}")
        };

        FilePath::parse(path)
    }
}

impl Captures for CacheKey {
    const NAMES: &'static [&'static str] = &["d0", "d1", "d2", "key"];

    fn read(slices: &[&str]) -> Option<Self> {
        let [d0, d1, d2, key] = slices else {
            return None;
        };
        let is_key = !key.is_empty() && key.bytes().all(|b| b.is_ascii_hexdigit());
        if !is_key {
            return None;
        }

        Some(Self {
            d0: shard(d0)?,
            d1: shard(d1)?,
            d2: shard(d2)?,
            key: BoundedStr::try_from_str(key).ok()?.to_ascii_lowercase(),
        })
    }
}

/// The shard `segment` names, lower-cased: `None` unless it is one hex digit.
fn shard(segment: &str) -> Option<Shard> {
    let mut shard = Shard::try_from_str(segment).ok()?;
    let is_digit = !shard.is_empty() && shard.as_bytes().iter().all(u8::is_ascii_hexdigit);
    if !is_digit {
        return None;
    }
    shard.make_ascii_lowercase();

    Some(shard)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_in_either_case_is_kept_at_one_lower_case_path() {
        // Catches a key captured in upper case kept as it came, which is no `FilePath`, so `sccache`'s entry could be
        // neither stored nor found; and a preprocessor key kept among the compiler's.
        let Some(upper) = CacheKey::read(&["A", "b", "C", "DEADbeef"]) else {
            panic!("an upper-case hex key is captured");
        };
        let Some(lower) = CacheKey::read(&["a", "b", "c", "deadbeef"]) else {
            panic!("a lower-case hex key is captured");
        };

        assert_eq!(upper.relative_path("/sccache/A/b/C/DEADbeef"), Ok(FilePath::new("a/b/c/deadbeef")));
        assert_eq!(upper.relative_path("/sccache/A/b/C/DEADbeef"), lower.relative_path("/sccache/a/b/c/deadbeef"));
        let preprocessed = lower.relative_path("/sccache/preprocessor/a/b/c/deadbeef");
        assert_eq!(preprocessed, Ok(FilePath::new("preprocessor/a/b/c/deadbeef")));
    }

    #[test]
    fn a_segment_not_hex_or_of_the_wrong_length_is_refused() {
        // Catches a shard held as a one-byte string that lets an empty segment through, as `{d0}` matched by nothing
        // would be, and a key past its bound captured, which its mail could then not carry.
        let long = "a".repeat(MOST_KEY_LEN + 1);
        let longest = "a".repeat(MOST_KEY_LEN);

        assert_eq!(CacheKey::read(&["", "b", "c", "dead"]), None);
        assert_eq!(CacheKey::read(&["ab", "b", "c", "dead"]), None);
        assert_eq!(CacheKey::read(&["g", "b", "c", "dead"]), None);
        assert_eq!(CacheKey::read(&["a", "b", "c", ""]), None);
        assert_eq!(CacheKey::read(&["a", "b", "c", "dead/../beef"]), None);
        assert_eq!(CacheKey::read(&["a", "b", "c", &long]), None);
        assert!(CacheKey::read(&["a", "b", "c", &longest]).is_some(), "a key at its bound is captured");
    }
}

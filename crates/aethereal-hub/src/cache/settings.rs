//! Settings for the hub's shared HTTP build cache (ADR-0057).

use aethereal_data::Plain;

/// Default maximum total cache size on disk: 20 GiB.
const DEFAULT_MOST_BYTES: u64 = 20 << 30;

/// Default maximum size of one cached artifact: 256 MiB.
const DEFAULT_MOST_ENTRY_BYTES: u64 = 256 << 20;

/// Default chunk size streamed per read on `GET`: 256 KiB.
const DEFAULT_CHUNK_BYTES: u32 = 256 * 1024;

/// The `sccache` section: how much space the hub's cached compilation artifacts may take, and how they are streamed.
/// They are kept through `Files` in its `Cache` namespace, whose directory is `files.cache` (`--cache`). Configured
/// via `--set sccache.most_bytes=...`, etc.; setting `most_bytes` to `0` disables caching cleanly.
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "aether.hub.build_cache_settings")]
#[settings]
#[expect(clippy::struct_field_names, reason = "each counts bytes, its unit spelled out as every setting's is")]
pub struct BuildCacheSettings {
    /// Maximum total bytes kept in the cache before evicting least-recently-used entries: `0` disables the cache.
    pub most_bytes: u64,
    /// Maximum bytes allowed for a single cached object (`413` past this).
    pub most_entry_bytes: u64,
    /// Bytes read per chunk when streaming a cached object in a `GET` response.
    pub chunk_bytes: u32,
}

impl Default for BuildCacheSettings {
    fn default() -> Self {
        Self {
            most_bytes: DEFAULT_MOST_BYTES,
            most_entry_bytes: DEFAULT_MOST_ENTRY_BYTES,
            chunk_bytes: DEFAULT_CHUNK_BYTES,
        }
    }
}

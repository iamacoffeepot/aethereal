//! Read-only content-addressed cross-project mounts (`BranchLink` / `PinnedMount`, Bloomery ADR-0006 Phase 4).
//!
//! Every cross-project reference in a swarm graph pins an immutable BLAKE3 [`Digest`] (`follow = false` by default).
//! Live writable mounts across isolated projects are disallowed so one swarm can never mutate another project'''s tree.

use aethereal_bloomery_journal::ProjectId;
use aethereal_data::{Digest, Evolve, Plain, Str, text};

/// Whether a read-only [`PinnedMount`] links a directory `Tree` or a single `Blob`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.pinned_mount_kind")]
pub enum PinnedMountKind {
    /// Pinned Merkle `Tree` mounted as a read-only directory subtree.
    #[default]
    Tree,
    /// Pinned Merkle `Blob` mounted as a single read-only file.
    Blob,
}

/// Read-only content-addressed mount (`follow = false`) pinned into a swarm'''s isolated branch.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Evolve)]
#[kind(name = "bloomery.swarm.pinned_mount")]
pub struct PinnedMount {
    /// Relative destination path inside the requesting swarm'''s isolated branch (for example, `"mounts/character-a"`).
    pub mount_path: Str,
    /// Upstream isolated project owning the pinned artifact.
    pub source_project: ProjectId,
    /// Optional relative subpath inside the upstream project'''s tree (`None` mounts the branch root).
    pub source_path: Option<Str>,
    /// Content-addressed BLAKE3 digest pinning the immutable upstream `Tree` or `Blob`.
    pub pinned_digest: Digest,
    /// Whether `pinned_digest` targets a `Tree` or a single `Blob`.
    pub kind: PinnedMountKind,
}

impl PinnedMount {
    /// Creates a pinned directory/tree mount (`follow = false`) at `mount_path`.
    #[must_use]
    pub const fn tree(
        mount_path: Str,
        source_project: ProjectId,
        source_path: Option<Str>,
        pinned_digest: Digest,
    ) -> Self {
        Self { mount_path, source_project, source_path, pinned_digest, kind: PinnedMountKind::Tree }
    }

    /// Creates a pinned single-blob mount (`follow = false`) at `mount_path`.
    #[must_use]
    pub const fn blob(
        mount_path: Str,
        source_project: ProjectId,
        source_path: Option<Str>,
        pinned_digest: Digest,
    ) -> Self {
        Self { mount_path, source_project, source_path, pinned_digest, kind: PinnedMountKind::Blob }
    }

    /// Validates mount path hygiene without touching any host I/O.
    ///
    /// # Errors
    ///
    /// Returns a human-readable validation message if `mount_path` or `source_path` is empty or escapes via `.` / `..`.
    pub fn validate(&self) -> Result<(), Str> {
        validate_relative_mount_path(self.mount_path.as_str(), "mount_path")?;
        if let Some(source_path) = &self.source_path {
            validate_relative_mount_path(source_path.as_str(), "source_path")?;
        }
        Ok(())
    }
}

/// Validates a relative slash-separated mount path (non-empty, no leading `/`, no `.` or `..` segments).
///
/// # Errors
///
/// Returns a human-readable message describing the invalid path segment.
pub fn validate_relative_mount_path(path: &str, field: &'static str) -> Result<(), Str> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(text!("pinned mount `{field}` must not be empty"));
    }
    if trimmed.starts_with('/') || trimmed.ends_with('/') {
        return Err(text!("pinned mount `{field}` (`{trimmed}`) must be a clean relative path"));
    }
    for segment in trimmed.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(text!("pinned mount `{field}` (`{trimmed}`) contains invalid segment `{segment}`"));
        }
    }
    Ok(())
}

/// Formats the first 12 lowercase hex characters of `digest` for concise UI pills and logs.
#[must_use]
pub fn short_digest_hex(digest: Digest) -> Str {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 12];
    for (idx, byte) in digest.bytes().iter().take(6).enumerate() {
        buf[idx * 2] = HEX[usize::from(byte >> 4)];
        buf[idx * 2 + 1] = HEX[usize::from(byte & 0x0f)];
    }
    let slice = str::from_utf8(&buf).unwrap_or("000000000000");
    Str::copy_str(slice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_typed_pinned_mounts_and_formats_short_digest() {
        // Catches broken path traversal rejection or short digest hex truncation.
        let original = Digest::of(b"canon-pack-v1");
        let hex = text!("{original}");
        assert_eq!(short_digest_hex(original).as_str(), &hex.as_str()[..12]);

        let mount =
            PinnedMount::tree(text!("mounts/character-a"), ProjectId::new(3), Some(text!("exports/wren")), original);
        assert!(mount.validate().is_ok());

        let escaped = PinnedMount::tree(text!("../escape"), ProjectId::new(3), None, original);
        assert!(escaped.validate().is_err());
    }
}

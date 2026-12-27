//! Read-only BLAKE3-pinned cross-project artifact mount specifications (Bloomery ADR-0006 Phase 4, ADR-0068).
//!
//! Each [`PinnedMount`] maps directly onto `aethereal_bloomery_tree::Node::Link(BranchLink { follow: false, .. })`
//! on the host without inventing a second cross-project mount format or mutating the upstream project's tree.

use aethereal_data::{Digest, Evolve, Plain, Str, text};
use core::str;

/// Whether a [`PinnedMount`] pins an entire upstream directory/branch root (`Tree`) or a single file (`Blob`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Plain, Evolve)]
#[kind(name = "bloomery.swarm.pinned_mount_kind")]
pub enum PinnedMountKind {
    /// Whole branch root or subdirectory (`LinkTarget::Tree`).
    #[default]
    Tree,
    /// Single content-addressed file (`LinkTarget::Blob`).
    Blob,
}

/// Declarative read-only BLAKE3-pinned cross-project mount carried on [`crate::graph::SwarmGraph`] and `swarm.toml`.
///
/// Resolved by the host directly into `Node::Link(BranchLink { target, head, source_path, follow: false })` so writes
/// beneath `mount_path` fail closed with `ReadOnlyLink` and upstream project trees are never mutated.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Plain, Evolve)]
#[kind(name = "bloomery.swarm.pinned_mount")]
pub struct PinnedMount {
    /// Relative destination path inside the requesting swarm's isolated branch (for example, `"mounts/character-a"`).
    pub mount_path: Str,
    /// Upstream isolated project or Journal head symbol (for example, `"project/character-atelier"`).
    pub source_project: Str,
    /// Optional relative subpath inside the upstream project's tree (`None` mounts the branch root).
    pub source_path: Option<Str>,
    /// Content-addressed BLAKE3 digest pinning the immutable upstream `Tree` or `Blob`.
    pub pinned_digest: Digest,
    /// Whether `pinned_digest` targets a `Tree` or a single `Blob`.
    pub kind: PinnedMountKind,
}

impl PinnedMount {
    /// Creates a pinned directory/tree mount (`follow = false`) at `mount_path`.
    #[must_use]
    pub fn tree(mount_path: Str, source_project: Str, source_path: Option<Str>, pinned_digest: Digest) -> Self {
        Self { mount_path, source_project, source_path, pinned_digest, kind: PinnedMountKind::Tree }
    }

    /// Creates a pinned single-blob mount (`follow = false`) at `mount_path`.
    #[must_use]
    pub fn blob(mount_path: Str, source_project: Str, source_path: Option<Str>, pinned_digest: Digest) -> Self {
        Self { mount_path, source_project, source_path, pinned_digest, kind: PinnedMountKind::Blob }
    }

    /// Validates mount path hygiene and upstream project naming without touching any host I/O.
    pub fn validate(&self) -> Result<(), Str> {
        validate_relative_mount_path(self.mount_path.as_str(), "mount_path")?;
        if self.source_project.as_str().trim().is_empty() {
            return Err(Str::from_static("pinned mount `source_project` must not be empty"));
        }
        if let Some(source_path) = &self.source_path {
            validate_relative_mount_path(source_path.as_str(), "source_path")?;
        }
        Ok(())
    }
}

/// Validates a relative slash-separated mount path (non-empty, no leading `/`, no `.` or `..` segments).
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

/// Parses a 64-character hexadecimal BLAKE3 digest string (`no_std`-compatible).
pub fn parse_hex_digest(raw: &str) -> Result<Digest, Str> {
    let hex = raw.trim().strip_prefix("blake3:").unwrap_or_else(|| raw.trim());
    if hex.len() != 64 {
        return Err(text!("expected 64-char hex BLAKE3 digest, got {} bytes", hex.len()));
    }
    let bytes = hex.as_bytes();
    let mut out = [0u8; 32];
    for (idx, slot) in out.iter_mut().enumerate() {
        let hi = decode_nibble(bytes[idx * 2])?;
        let lo = decode_nibble(bytes[idx * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Ok(Digest::from_bytes(out))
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

fn decode_nibble(byte: u8) -> Result<u8, Str> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(text!("invalid hex character `{}` in digest", byte as char)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_digest_and_validates_mount_paths() {
        let original = Digest::of(b"canon-pack-v1");
        let hex = text!("{original}");
        let parsed = parse_hex_digest(hex.as_str()).expect("valid 64-hex digest must parse");
        assert_eq!(parsed, original);
        assert_eq!(short_digest_hex(original).as_str(), &hex.as_str()[..12]);

        let mount = PinnedMount::tree(
            text!("mounts/character-a"),
            text!("project/character-atelier"),
            Some(text!("exports/wren")),
            original,
        );
        assert!(mount.validate().is_ok());

        let escaped = PinnedMount::tree(text!("../escape"), text!("project/character-atelier"), None, original);
        assert!(escaped.validate().is_err());
    }
}

//! [`ReleaseVersion`]: a validated semantic version kind for Bloomery releases (`major.minor.patch[-pre]`).

use aethereal_data::{FixedStr, Plain};
use core::cmp::Ordering;
use core::error::Error;
use core::fmt;
use core::str::FromStr;

/// Why a string is not a valid [`ReleaseVersion`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionError {
    /// Expected `major.minor.patch` with optional `-pre`.
    Format,
    /// One of `major`, `minor`, or `patch` did not parse as a `u32`.
    Number,
    /// The pre-release label was empty, longer than 32 ASCII bytes, or held disallowed characters.
    PreRelease,
}

impl fmt::Display for VersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format => f.write_str("expected version in major.minor.patch[-pre] form"),
            Self::Number => f.write_str("version component is not a valid u32"),
            Self::PreRelease => f.write_str("pre-release tag must be 1..=32 ASCII letters, digits, dots, or hyphens"),
        }
    }
}

impl Error for VersionError {}

/// A validated Bloomery release version (`major.minor.patch` with an optional pre-release label).
///
/// Ordered per `SemVer`: `(major, minor, patch)`, then a final release (`pre: None`) sorts greater than any pre-release
/// (`pre: Some(...)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Plain)]
#[kind(name = "bloomery.release_version")]
pub struct ReleaseVersion {
    /// Major version component.
    pub major: u32,
    /// Minor version component.
    pub minor: u32,
    /// Patch version component.
    pub patch: u32,
    /// Optional pre-release tag (e.g. `alpha.1`), 1..=32 ASCII `[A-Za-z0-9.-]`.
    pub pre: Option<FixedStr<32>>,
}

impl ReleaseVersion {
    /// Constructs a final (non-prerelease) version.
    #[must_use]
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self { major, minor, patch, pre: None }
    }

    /// Parses a version string in `major.minor.patch[-pre]` form.
    ///
    /// # Errors
    ///
    /// [`VersionError`] when the text is malformed or the pre-release tag is invalid.
    pub fn parse(text: &str) -> Result<Self, VersionError> {
        let (core, pre) = match text.split_once('-') {
            Some((core, pre_text)) => {
                if pre_text.is_empty()
                    || !pre_text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
                {
                    return Err(VersionError::PreRelease);
                }
                let fixed = FixedStr::<32>::try_from(pre_text).map_err(|_| VersionError::PreRelease)?;
                (core, Some(fixed))
            }
            None => (text, None),
        };
        let mut parts = core.split('.');
        let (Some(maj), Some(min), Some(pat), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            return Err(VersionError::Format);
        };
        let major = maj.parse::<u32>().map_err(|_| VersionError::Number)?;
        let minor = min.parse::<u32>().map_err(|_| VersionError::Number)?;
        let patch = pat.parse::<u32>().map_err(|_| VersionError::Number)?;

        Ok(Self { major, minor, patch, pre })
    }

    /// The compiled package version of this Bloomery build (`CARGO_PKG_VERSION`).
    #[must_use]
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or_else(|_| Self::new(0, 1, 0))
    }
}

impl Ord for ReleaseVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)).then_with(|| {
            match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(left), Some(right)) => left.as_str().cmp(right.as_str()),
            }
        })
    }
}

impl PartialOrd for ReleaseVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for ReleaseVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(pre) = &self.pre {
            write!(f, "-{}", pre.as_str())?;
        }
        Ok(())
    }
}

impl FromStr for ReleaseVersion {
    type Err = VersionError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
    }
}

#[cfg(test)]
mod tests {
    use super::{ReleaseVersion, VersionError};

    #[test]
    fn parses_formats_and_orders_versions_per_semver() {
        let alpha = ReleaseVersion::parse("0.1.0-alpha.1").expect("alpha parses");
        let beta = ReleaseVersion::parse("0.1.0-beta.1").expect("beta parses");
        let final_rel = ReleaseVersion::parse("0.1.0").expect("final parses");
        let next = ReleaseVersion::parse("0.2.0").expect("next parses");

        assert!(alpha < beta);
        assert!(beta < final_rel);
        assert!(final_rel < next);
        assert_eq!(alpha.to_string(), "0.1.0-alpha.1");
        assert_eq!(final_rel.to_string(), "0.1.0");
    }

    #[test]
    fn rejects_invalid_versions_and_prerelease_tags() {
        assert_eq!(ReleaseVersion::parse("0.1"), Err(VersionError::Format));
        assert_eq!(ReleaseVersion::parse("0.1.0.0"), Err(VersionError::Format));
        assert_eq!(ReleaseVersion::parse("a.1.0"), Err(VersionError::Number));
        assert_eq!(ReleaseVersion::parse("0.1.0-"), Err(VersionError::PreRelease));
        assert_eq!(ReleaseVersion::parse("0.1.0-bad space"), Err(VersionError::PreRelease));
        let too_long = format!("0.1.0-{}", "a".repeat(33));
        assert_eq!(ReleaseVersion::parse(&too_long), Err(VersionError::PreRelease));
    }
}

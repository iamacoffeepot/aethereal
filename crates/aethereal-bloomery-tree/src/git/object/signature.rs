//! `GitSignature`: who made a Git commit and when, as its `author` and `committer` headers hold it (ADR-0068).

use super::GitObjectError;
use aethereal_data::{Plain, Str};
use alloc::string::{String, ToString};
use core::fmt;

/// The name a signature takes when a Bloomery commit names no author.
const DEFAULT_NAME: &str = "Bloomery";
/// The email a signature takes when a Bloomery commit's author names none.
const DEFAULT_EMAIL: &str = "bloomery@local";
/// The widest offset `+HHMM` holds: 99 hours and 59 minutes.
const MAX_OFFSET_MINUTES: i32 = 99 * 60 + 59;

/// Explicit Git author and committer identity (`Name` and `email`) applied when exporting commits (ADR-0068).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.git.identity")]
pub struct GitIdentity {
    /// The author and committer display name.
    pub name: Str,
    /// The author and committer email address.
    pub email: Str,
}

/// Who made a Git commit and when: `Name <email> <unix seconds> <+|-><HHMM>` (ADR-0068).
///
/// The fields are open, so a name or email may hold what a signature cannot: Git's own rule applies where one is
/// written, dropping every `<`, `>`, newline, and NUL from both, and an offset past ±99:59 is written at that bound.
///
/// ```
/// use aethereal_bloomery_tree::git::GitSignature;
///
/// let Ok(signature) = GitSignature::parse("Ada Lovelace <ada@example.com> 1700000000 -0700") else {
///     panic!("the signature is well formed");
/// };
/// assert_eq!(signature.utc_offset_minutes, -420);
/// assert_eq!(signature.format(), "Ada Lovelace <ada@example.com> 1700000000 -0700");
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitSignature {
    /// The person's name.
    pub name: Str,
    /// The person's email.
    pub email: Str,
    /// When, in seconds since the Unix epoch.
    pub timestamp_seconds: i64,
    /// The person's offset from UTC then, in minutes east.
    pub utc_offset_minutes: i16,
}

impl GitSignature {
    /// The signature Git writes for an explicit [`GitIdentity`], recorded at `recorded_at_millis` since the Unix
    /// epoch in UTC.
    #[must_use]
    pub fn from_identity(identity: &GitIdentity, recorded_at_millis: u64) -> Self {
        let name = sanitized(identity.name.as_str().trim(), DEFAULT_NAME);
        let email = sanitized(identity.email.as_str().trim(), DEFAULT_EMAIL);
        let timestamp_seconds = i64::try_from(recorded_at_millis / 1000).unwrap_or(i64::MAX);
        Self { name, email, timestamp_seconds, utc_offset_minutes: 0 }
    }

    /// The signature Git writes for a Bloomery commit by `author`, recorded at `recorded_at_millis` since the Unix
    /// epoch.
    ///
    /// An author written `Name <email>` gives both; any other author is a name alone, with every `<`, `>`, newline,
    /// and NUL dropped, and the email `bloomery@local`. No author, or an empty one, is `Bloomery`. The offset is UTC, as
    /// the journal records no zone.
    #[must_use]
    pub fn from_bloomery_author(author: Option<&str>, recorded_at_millis: u64) -> Self {
        let text = author.map_or("", str::trim);
        let (name, email) = split_identity(text).unwrap_or((text, ""));
        let name = sanitized(name.trim(), DEFAULT_NAME);
        let email = sanitized(email.trim(), DEFAULT_EMAIL);
        // A `u64` of millis divided into seconds always fits an `i64`.
        let timestamp_seconds = i64::try_from(recorded_at_millis / 1000).unwrap_or(i64::MAX);
        Self { name, email, timestamp_seconds, utc_offset_minutes: 0 }
    }

    /// The author a Bloomery commit records for this signature: `Name <email>`, as written.
    #[must_use]
    pub fn to_bloomery_author(&self) -> Str {
        Str::from_args(format_args!("{} <{}>", Clean(&self.name), Clean(&self.email)))
    }

    /// The signature as a commit's header holds it: `Name <email> <unix seconds> <+|-><HHMM>`.
    #[must_use]
    pub fn format(&self) -> String {
        self.to_string()
    }

    /// The signature `text` holds, read strictly: a name, one space, an email in `<>`, one space, the seconds in
    /// decimal, one space, and the offset as a sign and four digits whose minutes are below 60.
    pub fn parse(text: &str) -> Result<Self, GitObjectError> {
        let (identity, when) = text.rsplit_once("> ").ok_or(GitObjectError::InvalidSignature)?;
        let (name, email) = identity.split_once(" <").ok_or(GitObjectError::InvalidSignature)?;
        let (seconds, offset) = when.split_once(' ').ok_or(GitObjectError::InvalidSignature)?;
        let is_clean = !(name.contains(is_crud) || email.contains(is_crud));

        if !is_clean {
            return Err(GitObjectError::InvalidSignature);
        }

        Ok(Self {
            name: Str::copy_str(name),
            email: Str::copy_str(email),
            timestamp_seconds: parse_seconds(seconds).ok_or(GitObjectError::InvalidSignature)?,
            utc_offset_minutes: parse_offset(offset).ok_or(GitObjectError::InvalidSignature)?,
        })
    }
}

impl fmt::Display for GitSignature {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let minutes = i32::from(self.utc_offset_minutes).clamp(-MAX_OFFSET_MINUTES, MAX_OFFSET_MINUTES);
        let sign = if minutes < 0 {
            '-'
        } else {
            '+'
        };
        let (hours, minutes) = (minutes.unsigned_abs() / 60, minutes.unsigned_abs() % 60);
        let (name, email, seconds) = (Clean(&self.name), Clean(&self.email), self.timestamp_seconds);
        write!(f, "{name} <{email}> {seconds} {sign}{hours:02}{minutes:02}")
    }
}

/// A name or email written with every character a signature cannot hold dropped, as Git writes one.
struct Clean<'a>(&'a str);

impl fmt::Display for Clean<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.split(is_crud).try_for_each(|piece| f.write_str(piece))
    }
}

/// Whether `character` would end or break the name or email it is in.
const fn is_crud(character: char) -> bool {
    matches!(character, '<' | '>' | '\n' | '\0')
}

/// The name and email of `text` written `Name <email>`: none when it is not written so.
fn split_identity(text: &str) -> Option<(&str, &str)> {
    let (name, rest) = text.split_once('<')?;
    let email = rest.strip_suffix('>')?;
    let is_clean = !(name.contains(is_crud) || email.contains(is_crud));
    is_clean.then_some((name, email))
}

/// `text` with every character a signature cannot hold dropped, or `default` when nothing is left.
fn sanitized(text: &str, default: &'static str) -> Str {
    let clean = Str::from_args(format_args!("{}", Clean(text)));

    if clean.is_empty() {
        return Str::from_static(default);
    }

    clean
}

/// The seconds `text` spells in decimal, with an optional `-`: none for any other spelling.
fn parse_seconds(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let is_decimal = !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit());
    is_decimal.then(|| text.parse().ok()).flatten()
}

/// The minutes east of UTC `text` spells as `+HHMM` or `-HHMM`: none for any other spelling.
fn parse_offset(text: &str) -> Option<i16> {
    let (sign, digits) = text.split_at_checked(1)?;
    let negative = match sign {
        "+" => false,
        "-" => true,
        _ => return None,
    };
    let is_four_digits = digits.len() == 4 && digits.bytes().all(|byte| byte.is_ascii_digit());

    if !is_four_digits {
        return None;
    }

    let hours: i16 = digits[..2].parse().ok()?;
    let minutes: i16 = digits[2..].parse().ok()?;

    if minutes >= 60 {
        return None;
    }

    let total = hours * 60 + minutes;
    Some(if negative {
        -total
    } else {
        total
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signature(name: &'static str, email: &'static str, seconds: i64, offset_minutes: i16) -> GitSignature {
        GitSignature {
            name: Str::from_static(name),
            email: Str::from_static(email),
            timestamp_seconds: seconds,
            utc_offset_minutes: offset_minutes,
        }
    }

    #[test]
    fn offsets_east_and_west_round_trip() {
        // Catches an offset written as signed minutes rather than hours and minutes, a west offset that loses its
        // sign or its minutes, and a sign applied to the hours alone.
        for (text, minutes) in [("+0000", 0), ("-0700", -420), ("+0530", 330), ("-0930", -570), ("+1400", 840)] {
            let line = ["Ada <ada@example.com> 1700000000 ", text].concat();
            let expected = signature("Ada", "ada@example.com", 1_700_000_000, minutes);
            assert_eq!(GitSignature::parse(&line), Ok(expected.clone()), "{text}");
            assert_eq!(expected.format(), line);
        }
    }

    #[test]
    fn malformed_signatures_are_refused() {
        // Catches a lax parser that takes a missing space, a signed or empty timestamp, an offset without its sign or
        // with 60 or more minutes, or a name holding a bracket, any of which Git would not write.
        for text in [
            "Ada<ada@example.com> 1 +0000",
            "Ada <ada@example.com>1 +0000",
            "Ada <ada@example.com> +1 +0000",
            "Ada <ada@example.com>  +0000",
            "Ada <ada@example.com> 1 0000",
            "Ada <ada@example.com> 1 +000",
            "Ada <ada@example.com> 1 +0060",
            "Ada <ada@example.com> 1 +00a0",
            "A>da <ada@example.com> 1 +0000",
            "Ada <a<da@example.com> 1 +0000",
        ] {
            assert_eq!(GitSignature::parse(text), Err(GitObjectError::InvalidSignature), "{text}");
        }
        assert_eq!(GitSignature::parse("<a@b> 0 +0000"), Err(GitObjectError::InvalidSignature));
        assert_eq!(GitSignature::parse(" <a@b> 0 +0000"), Ok(signature("", "a@b", 0, 0)));
    }

    #[test]
    fn a_signature_holding_brackets_or_newlines_is_written_without_them() {
        // Catches a writer that copies a field verbatim, so a commit's `author` line ends early or spills a header.
        let signature = signature("Ada <x>\nparent", "a>da@example.com", 1, 0);
        assert_eq!(signature.format(), "Ada xparent <ada@example.com> 1 +0000");
    }

    #[test]
    fn a_bloomery_author_becomes_a_signature() {
        // Catches an author `Name <email>` written whole as a name, an empty or missing author written as an empty
        // name, a stray bracket kept, and millis written as seconds.
        let cases = [
            (Some("Ada Lovelace <ada@example.com>"), "Ada Lovelace", "ada@example.com"),
            (Some("  Ada  <ada@example.com>  "), "Ada", "ada@example.com"),
            (Some("an agent"), "an agent", DEFAULT_EMAIL),
            (Some("<ada@example.com>"), DEFAULT_NAME, "ada@example.com"),
            (Some("Ada <>"), "Ada", DEFAULT_EMAIL),
            (Some("Ada <a<b>"), "Ada ab", DEFAULT_EMAIL),
            (Some("<\n>"), DEFAULT_NAME, DEFAULT_EMAIL),
            (Some(""), DEFAULT_NAME, DEFAULT_EMAIL),
            (None, DEFAULT_NAME, DEFAULT_EMAIL),
        ];
        for (author, name, email) in cases {
            let signature = GitSignature::from_bloomery_author(author, 1_700_000_000_999);
            assert_eq!((signature.name.as_str(), signature.email.as_str()), (name, email), "{author:?}");
            assert_eq!((signature.timestamp_seconds, signature.utc_offset_minutes), (1_700_000_000, 0));
            assert_eq!(GitSignature::parse(&signature.format()), Ok(signature));
        }
    }
}

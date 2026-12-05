//! Who made a commit and when, as Git writes them (ADR-0068).

use alloc::format;
use alloc::string::String;

/// The name an exported commit carries when its author is not known, or names no one.
pub const DEFAULT_NAME: &str = "Mobius";
/// The email an exported commit carries when its author does not give one.
pub const DEFAULT_EMAIL: &str = "mobius@local";

/// The name and email Git writes for the author and committer of an exported commit (ADR-0068).
///
/// A [`Commit`](crate::Commit) holds its author as one optional text, which an import writes as `Name <email>`. An
/// export reads it back that way; text without `<email>` is a name alone, and the email is [`DEFAULT_EMAIL`]; no author,
/// or one that names no one, is [`DEFAULT_NAME`].
///
/// ```
/// use aethereal_mobius_tree::git::Signature;
///
/// let signature = Signature::of_author(Some("Ada Lovelace <ada@example.org>"));
/// assert_eq!((signature.name, signature.email), ("Ada Lovelace", "ada@example.org"));
/// let signature = Signature::of_author(Some("an agent"));
/// assert_eq!((signature.name, signature.email), ("an agent", "mobius@local"));
/// let signature = Signature::of_author(None);
/// assert_eq!((signature.name, signature.email), ("Mobius", "mobius@local"));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Signature<'a> {
    /// Who.
    pub name: &'a str,
    /// Their email.
    pub email: &'a str,
}

impl<'a> Signature<'a> {
    /// The signature of a commit by `author`.
    #[must_use]
    pub fn of_author(author: Option<&'a str>) -> Self {
        let text = author.map_or("", str::trim);
        let (name, email) = match text.strip_suffix('>').and_then(|bracketed| bracketed.split_once('<')) {
            Some((name, email)) => (name.trim_end(), email),
            None => (text, DEFAULT_EMAIL),
        };

        let name = if name.is_empty() {
            DEFAULT_NAME
        } else {
            name
        };
        Self { name, email }
    }
}

/// The date Git writes for a commit recorded at `recorded_at_millis` after the Unix epoch, as `GIT_AUTHOR_DATE` and
/// `GIT_COMMITTER_DATE` read it: whole seconds, in UTC.
///
/// The seconds are marked with `@`, Git's own spelling of a raw timestamp: without it, Git reads a count of fewer than
/// nine digits, a date before 1973, as some other date format and refuses it.
///
/// ```
/// use aethereal_mobius_tree::git::git_date;
///
/// assert_eq!(git_date(1_700_000_000_999), "@1700000000 +0000");
/// ```
#[must_use]
pub fn git_date(recorded_at_millis: u64) -> String {
    let seconds = recorded_at_millis / 1000;
    format!("@{seconds} +0000")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(author: Option<&str>) -> (&str, &str) {
        let signature = Signature::of_author(author);
        (signature.name, signature.email)
    }

    #[test]
    fn an_author_splits_into_name_and_email_as_an_import_writes_it() {
        // Catches an author written whole as the name, so an export round-trips `Name <email>` into
        // `Name <email> <mobius@local>`, and a split that keeps the space before `<`.
        assert_eq!(split(Some("Ada Lovelace <ada@example.org>")), ("Ada Lovelace", "ada@example.org"));
        assert_eq!(split(Some("  Ada <ada@example.org>  ")), ("Ada", "ada@example.org"));
        assert_eq!(split(Some("Ada <>")), ("Ada", ""));
    }

    #[test]
    fn a_missing_part_takes_its_default() {
        // Catches an empty name handed to Git, which refuses it, and a plain name with no email left empty.
        assert_eq!(split(None), (DEFAULT_NAME, DEFAULT_EMAIL));
        assert_eq!(split(Some("")), (DEFAULT_NAME, DEFAULT_EMAIL));
        assert_eq!(split(Some("   ")), (DEFAULT_NAME, DEFAULT_EMAIL));
        assert_eq!(split(Some("<bot@example.org>")), (DEFAULT_NAME, "bot@example.org"));
        assert_eq!(split(Some("an agent")), ("an agent", DEFAULT_EMAIL));
        assert_eq!(split(Some("half <open")), ("half <open", DEFAULT_EMAIL));
    }

    #[test]
    fn a_date_is_whole_seconds_marked_raw_in_utc() {
        // Tripwire: Git refuses an unmarked count of fewer than nine digits, so the epoch itself must carry `@`; and
        // millis are floored, never rounded into the next second.
        assert_eq!(git_date(0), "@0 +0000");
        assert_eq!(git_date(999), "@0 +0000");
        assert_eq!(git_date(1_700_000_000_999), "@1700000000 +0000");
    }
}

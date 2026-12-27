//! The text body of a Git commit: its headers, a blank line, and its message (ADR-0068).

use super::{GitIdentity, GitObjectError, GitSignature};
use crate::git::GitOid;
use crate::{Commit, Tree};
use aethereal_bloomery_journal::Ref;
use aethereal_data::Str;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;
use core::str::from_utf8;

/// A Git commit, as this edge reads and writes one: its tree, parents, author, committer, and message (ADR-0068).
///
/// Headers Git writes past these four (`gpgsig`, `mergetag`, `encoding`) are skipped where a commit is read, and never
/// written: a commit read and written again keeps its tree, history, and words, not its signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommit {
    /// The tree of the revision.
    pub tree: GitOid,
    /// The revisions it follows, the mainline first.
    pub parents: Vec<GitOid>,
    /// Who wrote the change, and when.
    pub author: GitSignature,
    /// Who made the commit, and when.
    pub committer: GitSignature,
    /// Why it was made, as written: Git ends it with a newline, which is kept.
    pub message: Str,
}

impl GitCommit {
    /// The Bloomery commit of this one, whose tree and parents are `tree` and `parents`, the commits this one's tree and
    /// parents were read into: its message, and its author written `Name <email>`. Times and the committer are the
    /// journal's to record, so they are not kept.
    #[must_use]
    pub fn to_bloomery(&self, tree: Ref<Tree>, parents: Vec<Ref<Commit>>) -> Commit {
        Commit { tree, parents, message: self.message.clone(), author: Some(self.author.to_bloomery_author()) }
    }

    /// The Git commit of the Bloomery `commit`, whose tree and parents Git names `tree_oid` and `parent_oids`, recorded
    /// at `recorded_at_millis` since the Unix epoch: its author both authors and commits it, at that time, in UTC.
    #[must_use]
    pub fn from_bloomery(commit: &Commit, tree_oid: GitOid, parent_oids: Vec<GitOid>, recorded_at_millis: u64) -> Self {
        Self::from_bloomery_with_identity(commit, tree_oid, parent_oids, recorded_at_millis, None)
    }

    /// The Git commit of the Bloomery `commit`, applying an explicit [`GitIdentity`] override when provided so exported
    /// commits carry clean author and committer attribution.
    #[must_use]
    pub fn from_bloomery_with_identity(
        commit: &Commit,
        tree_oid: GitOid,
        parent_oids: Vec<GitOid>,
        recorded_at_millis: u64,
        identity: Option<&GitIdentity>,
    ) -> Self {
        let author = identity.map_or_else(
            || GitSignature::from_bloomery_author(commit.author.as_deref(), recorded_at_millis),
            |explicit| GitSignature::from_identity(explicit, recorded_at_millis),
        );
        Self {
            tree: tree_oid,
            parents: parent_oids,
            committer: author.clone(),
            author,
            message: commit.message.clone(),
        }
    }
}

/// The body of `commit` as Git writes it: `tree`, each `parent`, `author`, and `committer` headers, a blank line, and
/// the message.
#[must_use]
pub fn encode_commit(commit: &GitCommit) -> Vec<u8> {
    let mut text = String::new();
    // Writing to a `String` does not fail.
    let _ = writeln!(text, "tree {}", commit.tree);
    for parent in &commit.parents {
        let _ = writeln!(text, "parent {parent}");
    }
    let _ = write!(text, "author {}\ncommitter {}\n\n{}", commit.author, commit.committer, commit.message);
    text.into_bytes()
}

/// The commit whose body is `body`, read strictly: UTF-8 throughout, `tree` first, then each `parent`, `author`, and
/// `committer`, each where Git puts it and none continued onto another line. Other headers after them are skipped
/// with their continuation lines (those starting with a space, as `gpgsig` and `mergetag` write theirs).
pub fn decode_commit(body: &[u8]) -> Result<GitCommit, GitObjectError> {
    let text = from_utf8(body).map_err(|_| GitObjectError::NonUtf8Commit)?;
    let (headers, message) = text.split_once("\n\n").ok_or(GitObjectError::MalformedHeader)?;
    let mut read = Headers::Tree;
    let mut lines = headers.split('\n').peekable();
    while let Some(line) = lines.next() {
        let (key, value) = line.split_once(' ').ok_or(GitObjectError::MalformedHeader)?;

        // A line starting with a space continues the header before it, so it has no key.
        if key.is_empty() {
            return Err(GitObjectError::MalformedHeader);
        }

        let mut continued = false;
        while lines.next_if(|line| line.starts_with(' ')).is_some() {
            continued = true;
        }
        read = read.next(key, value, continued)?;
    }
    read.into_commit(Str::copy_str(message))
}

/// How far a commit's headers have been read, and what they gave.
enum Headers {
    /// Nothing yet: `tree` comes next.
    Tree,
    /// The tree: each `parent`, then `author`, comes next.
    Parents { tree: GitOid, parents: Vec<GitOid> },
    /// Through the author: `committer` comes next.
    Committer { tree: GitOid, parents: Vec<GitOid>, author: GitSignature },
    /// Every header the commit must have: any others are skipped.
    Done { tree: GitOid, parents: Vec<GitOid>, author: GitSignature, committer: GitSignature },
}

impl Headers {
    /// What has been read once the header `key` with `value` is, continued onto further lines or not.
    fn next(self, key: &str, value: &str, continued: bool) -> Result<Self, GitObjectError> {
        let Some(header) = Header::parse(key) else {
            return self.skip();
        };

        if continued {
            return Err(GitObjectError::MalformedHeader);
        }

        // A header whose place is behind what has been read is one too many or late; one whose place is ahead means
        // the header expected now is missing.
        if header.stage() < self.stage() {
            return Err(GitObjectError::MisplacedHeader { header: header.as_str() });
        }

        if header.stage() > self.stage() {
            return Err(self.missing());
        }

        match self {
            Self::Tree => Ok(Self::Parents { tree: parse_oid(value)?, parents: Vec::new() }),
            Self::Parents { tree, mut parents } if header == Header::Parent => {
                parents.push(parse_oid(value)?);
                Ok(Self::Parents { tree, parents })
            }
            Self::Parents { tree, parents } => {
                Ok(Self::Committer { tree, parents, author: GitSignature::parse(value)? })
            }
            Self::Committer { tree, parents, author } => {
                Ok(Self::Done { tree, parents, author, committer: GitSignature::parse(value)? })
            }
            Self::Done { .. } => Err(GitObjectError::MisplacedHeader { header: header.as_str() }),
        }
    }

    /// Where reading stands, in the order of [`Header::stage`].
    const fn stage(&self) -> u8 {
        match self {
            Self::Tree => 0,
            Self::Parents { .. } => 1,
            Self::Committer { .. } => 2,
            Self::Done { .. } => 3,
        }
    }

    /// What has been read once a header this edge does not read is skipped: only after every header it must.
    fn skip(self) -> Result<Self, GitObjectError> {
        match self {
            Self::Done { .. } => Ok(self),
            Self::Tree | Self::Parents { .. } | Self::Committer { .. } => Err(self.missing()),
        }
    }

    /// The error for the header expected next not being there.
    fn missing(&self) -> GitObjectError {
        let header = match self {
            Self::Tree => Header::Tree,
            Self::Parents { .. } => Header::Author,
            Self::Committer { .. } | Self::Done { .. } => Header::Committer,
        };
        GitObjectError::MissingHeader { header: header.as_str() }
    }

    /// The commit read, with `message`: refused when a header it must have is missing.
    fn into_commit(self, message: Str) -> Result<GitCommit, GitObjectError> {
        match self {
            Self::Done { tree, parents, author, committer } => {
                Ok(GitCommit { tree, parents, author, committer, message })
            }
            Self::Tree | Self::Parents { .. } | Self::Committer { .. } => Err(self.missing()),
        }
    }
}

/// A header this edge reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Header {
    Tree,
    Parent,
    Author,
    Committer,
}

impl Header {
    /// The header keyed `key`: none for one this edge skips.
    fn parse(key: &str) -> Option<Self> {
        match key {
            "tree" => Some(Self::Tree),
            "parent" => Some(Self::Parent),
            "author" => Some(Self::Author),
            "committer" => Some(Self::Committer),
            _ => None,
        }
    }

    /// The header's key.
    const fn as_str(self) -> &'static str {
        match self {
            Self::Tree => "tree",
            Self::Parent => "parent",
            Self::Author => "author",
            Self::Committer => "committer",
        }
    }

    /// The stage of reading it is read at: `parent` and `author` share one, as any number of parents end at the
    /// author.
    const fn stage(self) -> u8 {
        match self {
            Self::Tree => 0,
            Self::Parent | Self::Author => 1,
            Self::Committer => 2,
        }
    }
}

/// The object name `text` spells.
fn parse_oid(text: &str) -> Result<GitOid, GitObjectError> {
    GitOid::parse_hex(text).map_err(GitObjectError::InvalidOid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{GitOidError, ObjectKind};
    use crate::{CommitWrite, MemoryStore, TreeWrite};
    use alloc::string::ToString;
    use alloc::vec;

    fn oid(text: &str) -> GitOid {
        let Ok(oid) = GitOid::parse_hex(text) else {
            panic!("{text} is an object name");
        };
        oid
    }

    fn signature(name: &'static str, email: &'static str, seconds: i64, offset_minutes: i16) -> GitSignature {
        GitSignature {
            name: Str::from_static(name),
            email: Str::from_static(email),
            timestamp_seconds: seconds,
            utc_offset_minutes: offset_minutes,
        }
    }

    /// `git commit-tree` of the nested tree vector, as a root commit made at a `-0700` offset.
    fn root_commit() -> GitCommit {
        let ada = signature("Ada Lovelace", "ada@example.com", 1_700_000_000, -420);
        GitCommit {
            tree: oid("0c9e1a661858894fb891f4e4c2c0b155d6b804da"),
            parents: vec![],
            author: ada.clone(),
            committer: ada,
            message: Str::from_static("Add a runner\n"),
        }
    }

    /// The body Git wrote for a child of [`root_commit`] with an author and committer in different zones.
    const CHILD: &[u8] = b"tree 5d90422423db5ef6b431e8b9e60e0baf04b8742a\n\
        parent ac12a3dda56f456ab53778118a3289309ec82176\n\
        author Ada Lovelace <ada@example.com> 1700003600 +0530\n\
        committer Grace Hopper <grace@example.com> 1700007200 -0700\n\
        \n\
        Second\n";

    #[test]
    fn commits_have_the_names_git_gives_them() {
        // Tripwire: `git commit-tree` of a root commit at `-0700` and its child. Catches a header out of Git's order,
        // a missing blank line before the message, a west offset written without its sign, and a parent written as
        // raw bytes rather than hex.
        let root = encode_commit(&root_commit());
        assert_eq!(
            GitOid::hash_object(ObjectKind::Commit, &root).to_string(),
            "ac12a3dda56f456ab53778118a3289309ec82176"
        );
        assert_eq!(
            GitOid::hash_object(ObjectKind::Commit, CHILD).to_string(),
            "48e50fb1f6a47521a65a5948317b0e046864623d"
        );
    }

    #[test]
    fn a_commit_round_trips_byte_for_byte() {
        // Catches a decoder that drops a parent, swaps author and committer, loses an offset's sign, or trims the
        // message's newline, so a commit read and written again is renamed.
        let Ok(child) = decode_commit(CHILD) else {
            panic!("the body is a commit");
        };
        assert_eq!(child.parents, [oid("ac12a3dda56f456ab53778118a3289309ec82176")]);
        assert_eq!(child.author, signature("Ada Lovelace", "ada@example.com", 1_700_003_600, 330));
        assert_eq!(child.committer, signature("Grace Hopper", "grace@example.com", 1_700_007_200, -420));
        assert_eq!(child.message, "Second\n");
        assert_eq!(encode_commit(&child), CHILD);
        assert_eq!(decode_commit(&encode_commit(&root_commit())), Ok(root_commit()));
    }

    #[test]
    fn signed_and_merge_tag_headers_are_skipped_with_their_continuation_lines() {
        // Catches a continuation line read as a header of its own (a signature's blank line, written as one space,
        // or a line of armour), so a signed commit is refused or its message starts inside the signature.
        let signed = b"tree 0c9e1a661858894fb891f4e4c2c0b155d6b804da\n\
            author Ada Lovelace <ada@example.com> 1700000000 -0700\n\
            committer Ada Lovelace <ada@example.com> 1700000000 -0700\n\
            mergetag object ac12a3dda56f456ab53778118a3289309ec82176\n type commit\n tag v1\n\
            encoding UTF-8\n\
            gpgsig -----BEGIN PGP SIGNATURE-----\n \n iQEzBAABCAAdFiEE\n =abcd\n -----END PGP SIGNATURE-----\n\
            \n\
            Add a runner\n";
        assert_eq!(decode_commit(signed), Ok(root_commit()));
    }

    #[test]
    fn headers_out_of_place_missing_or_malformed_are_refused() {
        // Catches a reader that takes headers in any order (two bodies for one commit), a second tree, a known
        // header continued onto a line it does not read, a missing blank line, and text that is not UTF-8.
        let tree = "tree 0c9e1a661858894fb891f4e4c2c0b155d6b804da\n";
        let parent = "parent ac12a3dda56f456ab53778118a3289309ec82176\n";
        let author = "author A <a@b> 0 +0000\n";
        let committer = "committer A <a@b> 0 +0000\n";
        let cases = [
            ([author, committer].concat(), GitObjectError::MissingHeader { header: "tree" }),
            ([tree, committer].concat(), GitObjectError::MissingHeader { header: "author" }),
            ([tree, author].concat(), GitObjectError::MissingHeader { header: "committer" }),
            ([tree, author, parent, committer].concat(), GitObjectError::MisplacedHeader { header: "parent" }),
            ([tree, tree, author, committer].concat(), GitObjectError::MisplacedHeader { header: "tree" }),
            ([tree, author, committer, committer].concat(), GitObjectError::MisplacedHeader { header: "committer" }),
            (
                [tree, "encoding UTF-8\n", author, committer].concat(),
                GitObjectError::MissingHeader { header: "author" },
            ),
            ([tree, author, committer, " stray\n"].concat(), GitObjectError::MalformedHeader),
            ([tree, author, " continued\n", committer].concat(), GitObjectError::MalformedHeader),
            ([tree, author, committer, "nokey\n"].concat(), GitObjectError::MalformedHeader),
            (
                ["tree 0C9E\n", author, committer].concat(),
                GitObjectError::InvalidOid(GitOidError::Length { length_bytes: 4 }),
            ),
        ];
        for (headers, error) in cases {
            let body = [headers.as_str(), "\nmessage"].concat();
            assert_eq!(decode_commit(body.as_bytes()), Err(error), "{headers}");
        }
        assert_eq!(decode_commit([tree, author, committer].concat().as_bytes()), Err(GitObjectError::MalformedHeader));
        assert_eq!(decode_commit(b"tree \xff\n\nmessage"), Err(GitObjectError::NonUtf8Commit));
    }

    #[test]
    fn a_bloomery_commit_converts_to_git_and_back() {
        // Catches a conversion that drops the message or author, reorders parents, writes the record time as millis,
        // or writes an author `Name <email>` as a name holding the brackets, which would not come back as it went.
        let mut store = MemoryStore::new();
        let Ok(tree) = store.write_tree(&Tree::empty()) else {
            panic!("the empty tree is written");
        };
        let root = Commit { tree, parents: vec![], message: Str::from_static("root\n"), author: None };
        let Ok(root) = store.write_commit(&root) else {
            panic!("the root is written");
        };
        let commit = Commit {
            tree,
            parents: vec![root, root],
            message: Str::from_static("Merge\n"),
            author: Some(Str::from_static("Ada Lovelace <ada@example.com>")),
        };
        let (tree_oid, mainline, merged) = (oid(&"1".repeat(40)), oid(&"2".repeat(40)), oid(&"3".repeat(40)));

        let git = GitCommit::from_bloomery(&commit, tree_oid, vec![mainline, merged], 1_700_000_000_999);
        let ada = signature("Ada Lovelace", "ada@example.com", 1_700_000_000, 0);
        assert_eq!(
            git,
            GitCommit {
                tree: tree_oid,
                parents: vec![mainline, merged],
                author: ada.clone(),
                committer: ada,
                message: Str::from_static("Merge\n"),
            }
        );
        assert_eq!(decode_commit(&encode_commit(&git)).as_ref(), Ok(&git));
        assert_eq!(git.to_bloomery(tree, vec![root, root]), commit);

        let anonymous = Commit { tree, parents: vec![], message: Str::empty(), author: None };
        let git = GitCommit::from_bloomery(&anonymous, tree_oid, vec![], 0);
        assert_eq!(git.author.format(), "Bloomery <bloomery@local> 0 +0000");
        assert_eq!(git.to_bloomery(tree, vec![]).author.as_deref(), Some("Bloomery <bloomery@local>"));
    }
}
